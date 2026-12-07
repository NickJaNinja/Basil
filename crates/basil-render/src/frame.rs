//! Turning engine state into backend-neutral, **camera-relative f32** frame data.
//!
//! This is the only place where world-space f64 becomes GPU f32. Each position is converted
//! *after* subtracting the eye in f64, so geometry near the camera keeps full precision even
//! at survey-scale coordinates (REN-003).

use basil_core::sketch::FlatTri;
use basil_core::{
    CameraModel, CameraObservation, Engine, Entity, EntityId, Geometry, Viewport, props,
};
use bytemuck::{Pod, Zeroable};
use glam::{DMat4, DQuat, DVec3, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// How entities are drawn. Every mode is a drawing on paper: ink outlines (heavier on the
/// silhouette, slightly overshooting the corners), washes of color, and a blue drafting grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    /// Pencil line drawing: visible edges solid, hidden edges dashed; optionally a wash of color
    /// by a property ([`ColorBy`]).
    Wireframe,
    /// Ink outlines over washes of each entity's display color. Entities that don't exist at
    /// the current time are drawn as faint dashed "future work", so everything stays visible
    /// and hoverable.
    #[default]
    Inspect,
    /// A shaded drawing: material washes ([`Appearance`](basil_core::Appearance)) shaded by
    /// the sun, with cast shadows hatched in pencil.
    Render,
}

impl ViewMode {
    pub const ALL: [ViewMode; 3] = [ViewMode::Wireframe, ViewMode::Inspect, ViewMode::Render];

    /// The next mode in cycling order (wraps around).
    #[must_use]
    pub fn next(self) -> ViewMode {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    #[must_use]
    pub fn prev(self) -> ViewMode {
        let i = Self::ALL.iter().position(|m| *m == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Wireframe => "Wireframe",
            ViewMode::Inspect => "Inspect",
            ViewMode::Render => "Render",
        }
    }
}

/// Color entities by the text value of one of their properties (for example `"system"`), in
/// every view mode. The key [`ColorBy::STATUS`] colors by install status at the current time
/// instead (see [`ColorBy::status`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct ColorBy {
    /// Property key to read, or [`ColorBy::STATUS`].
    pub key: String,
    /// sRGB color per property value.
    pub colors: BTreeMap<String, [f32; 3]>,
    /// Color for entities without the property or with an unlisted value.
    pub fallback: [f32; 3],
}

impl ColorBy {
    /// Pseudo-key: color by install status at the frame's time, with the values
    /// [`ColorBy::INSTALLED`], [`ColorBy::NEW`], [`ColorBy::UPCOMING`] and [`ColorBy::REMOVED`].
    pub const STATUS: &'static str = "@status";
    /// In place.
    pub const INSTALLED: &'static str = "installed";
    /// Installed within the last [`ColorBy::NEW_DAYS`] days: the work front.
    pub const NEW: &'static str = "new";
    /// Not installed yet (ghosted in Inspect).
    pub const UPCOMING: &'static str = "upcoming";
    /// Removed again (temporary works; ghosted in Inspect).
    pub const REMOVED: &'static str = "removed";
    pub const NEW_DAYS: i64 = 7;

    /// The install-status palette: in place green, the last week's work amber, upcoming
    /// blue-grey, removed muted red. Recomputed every frame, so 4D playback sweeps through it.
    pub fn status() -> ColorBy {
        ColorBy {
            key: ColorBy::STATUS.into(),
            colors: [
                (ColorBy::INSTALLED, [0.42, 0.68, 0.42]),
                (ColorBy::NEW, [0.97, 0.66, 0.16]),
                (ColorBy::UPCOMING, [0.56, 0.64, 0.80]),
                (ColorBy::REMOVED, [0.82, 0.45, 0.42]),
            ]
            .into_iter()
            .map(|(k, c)| (k.to_string(), c))
            .collect(),
            fallback: [0.55, 0.55, 0.55],
        }
    }

    /// The install status of `e` at `t`, as a [`ColorBy::STATUS`] value.
    pub fn status_of(e: &Entity, t: basil_core::Timestamp) -> &'static str {
        let l = &e.lifespan;
        if l.start.is_some_and(|s| t < s) {
            ColorBy::UPCOMING
        } else if l.end.is_some_and(|end| t >= end) {
            ColorBy::REMOVED
        } else if l
            .start
            .is_some_and(|s| t.0 - s.0 < ColorBy::NEW_DAYS * 86_400)
        {
            ColorBy::NEW
        } else {
            ColorBy::INSTALLED
        }
    }

    /// The conventional building-systems palette for [`props::SYSTEM`], following common MEP
    /// drawing colors (cold water blue, hot water red, waste brown, ...).
    pub fn systems() -> ColorBy {
        ColorBy::from_systems(&basil_core::System::conventional())
    }

    /// Color by [`props::SYSTEM`] with a scene's own systems.
    pub fn from_systems(systems: &[basil_core::System]) -> ColorBy {
        ColorBy {
            key: props::SYSTEM.into(),
            colors: systems.iter().map(|s| (s.name.clone(), s.color)).collect(),
            fallback: [0.55, 0.55, 0.55],
        }
    }

    /// The color of `e` at time `t` (only status coloring depends on time).
    pub fn color_of(&self, e: &Entity, t: basil_core::Timestamp) -> [f32; 3] {
        let value = if self.key == ColorBy::STATUS {
            Some(ColorBy::status_of(e, t))
        } else {
            e.text(&self.key)
        };
        value
            .and_then(|v| self.colors.get(v))
            .copied()
            .unwrap_or(self.fallback)
    }
}

/// Per-box instance data (matches the vertex layout in `shaders.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct BoxInstance {
    /// Box center relative to the eye (meters).
    pub offset: [f32; 3],
    pub size: [f32; 3],
    /// sRGB color.
    pub color: [f32; 3],
    /// `[roughness, metallic]` for lit rendering.
    pub surface: [f32; 2],
    /// Orientation, unit quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// `[seed, emphasis, opacity, 0]`: a stable per-entity random seed in 0..1 (for hand-drawn
    /// variation that doesn't swim as the camera moves); 0 = normal, 1 = hovered, 2 =
    /// selected; and 1 for opaque, less for glass.
    pub extra: [f32; 4],
}

/// A vertex of the flat overlay ("sketch"): camera-relative position and sRGB + opacity.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SketchVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
}

/// A screen-space ink stroke between two camera-relative points (matches `shaders.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct LineInstance {
    pub a: [f32; 3],
    pub b: [f32; 3],
    /// sRGB color and opacity.
    pub color: [f32; 4],
    /// `[width, overshoot, dash period, seed]`, lengths in logical pixels. Dash 0 = solid.
    /// A negative seed draws a precise drafting line (no hand-drawn wobble), for annotations.
    pub style: [f32; 4],
}

/// A world-space line drawn on top of everything (dimension lines, extension lines, ticks).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnnotationLine {
    pub a: DVec3,
    pub b: DVec3,
    /// sRGB.
    pub color: [f32; 3],
    /// Logical pixels.
    pub width: f32,
}

/// A convex hull drawn over the scene (the extent of a selected group): a translucent wash with
/// hand-drawn outline edges, dashed where they are on the far side.
#[derive(Clone, Debug, PartialEq)]
pub struct HullOverlay {
    pub hull: basil_core::Hull,
    /// sRGB.
    pub color: [f32; 3],
}

/// sRGB color of a selected group's hull.
pub const GROUP_COLOR: [f32; 3] = [0.10, 0.36, 0.72];

/// A world-space box drawn on top of everything (for example gizmo handles).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayBox {
    pub center: DVec3,
    pub size: DVec3,
    pub rotation: DQuat,
    /// sRGB.
    pub color: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridParams {
    /// Eye xy modulo the major spacing, so lines land on true world multiples.
    pub eye_mod: [f32; 2],
    /// Minor line spacing (meters); major lines are 10× this.
    pub minor: f32,
    /// Eye height above the ground plane z = 0.
    pub eye_height: f32,
    /// World origin relative to the eye (xy), for the X/Y axis lines.
    pub origin_rel: [f32; 2],
    /// Distance at which the grid has fully faded out.
    pub fade_distance: f32,
    /// Half-size of the grid quad.
    pub extent: f32,
    /// 0..1: fades minor lines out as the camera nears the next spacing level.
    pub lod_fade: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkerParams {
    /// Pivot relative to the eye.
    pub offset: [f32; 3],
    /// Half-size in world units at the pivot's depth (constant on screen).
    pub size: f32,
}

/// Sun and shadow map setup for [`ViewMode::Render`], in camera-relative space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowParams {
    /// Camera-relative position → shadow map clip space.
    pub light_view_proj: Mat4,
    /// Unit direction *toward* the sun.
    pub sun: Vec3,
}

/// Everything a backend needs to draw a frame. No f64, no world coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameData {
    pub mode: ViewMode,
    /// `proj × view_rotation`: camera-relative positions → clip space.
    pub view_proj: Mat4,
    pub inv_view_proj: Mat4,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    /// Entities that exist now: solid boxes, or wireframe boxes in [`ViewMode::Wireframe`].
    pub boxes: Vec<BoxInstance>,
    /// Entities that exist now and are see-through ([`Appearance::opacity`] below 1), farthest
    /// first: drawn translucent after everything opaque, hiding nothing behind them.
    ///
    /// [`Appearance::opacity`]: basil_core::Appearance::opacity
    pub glass: Vec<BoxInstance>,
    /// [`ViewMode::Inspect`] only: entities that don't exist now, drawn translucent.
    pub ghosts: Vec<BoxInstance>,
    /// Drawn last, always on top (tool handles).
    pub overlay: Vec<BoxInstance>,
    /// Ink outlines of `boxes`, depth-tested (hidden lines removed).
    pub edges: Vec<LineInstance>,
    /// [`ViewMode::Wireframe`] only: the same outlines, dashed, drawn where they are hidden.
    pub hidden_edges: Vec<LineInstance>,
    /// [`ViewMode::Inspect`] only: dashed outlines of `ghosts`.
    pub ghost_edges: Vec<LineInstance>,
    /// Always on top (dimensions).
    pub annotations: Vec<LineInstance>,
    /// Triangles of the hull overlay (three camera-relative vertices each), drawn translucent
    /// on top of the scene.
    pub hull: Vec<[f32; 3]>,
    /// sRGB color and opacity of the hull wash.
    pub hull_color: [f32; 4],
    /// The hull's outline edges, on top.
    pub hull_edges: Vec<LineInstance>,
    /// Flat triangles drawn last, unlit and on top of everything (tool handles, snap markers,
    /// placement previews): layer by layer, farthest triangle first within each layer.
    pub sketch: Vec<SketchVertex>,
    /// [`ViewMode::Wireframe`] only: fill faces translucently in the box color.
    pub wire_fill: bool,
    pub grid: Option<GridParams>,
    pub marker: Option<MarkerParams>,
    /// [`ViewMode::Render`] only.
    pub shadow: Option<ShadowParams>,
    /// Eye height above the ground plane (render-mode ground).
    pub eye_height: f32,
    /// sRGB paper color.
    pub background: [f32; 3],
    /// Viewport size in logical pixels (the renderer derives the pixel ratio from it, so line
    /// widths are in logical pixels on any display).
    pub viewport: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameOptions {
    pub mode: ViewMode,
    pub show_grid: bool,
    pub background: [f32; 3],
    /// Pivot marker radius in logical pixels.
    pub marker_px: f64,
    /// Entity drawn in the selection color.
    pub highlight: Option<EntityId>,
    /// Entity tinted as under the pointer (hover).
    pub hover: Option<EntityId>,
    /// Wireframe face coloring. `None` draws plain wireframe.
    pub color_by: Option<ColorBy>,
    /// Boxes drawn on top of the scene (gizmos).
    pub overlay: Vec<OverlayBox>,
    /// Lines drawn on top of the scene (dimensions).
    pub annotations: Vec<AnnotationLine>,
    /// A hull drawn over the scene (the selected group's extent).
    pub hull: Option<HullOverlay>,
    /// Flat overlay layers, drawn in order on top of everything (see [`basil_core::sketch`]).
    pub sketch: Vec<Vec<FlatTri>>,
}

/// sRGB paper color: the background of every view mode.
pub const PAPER_COLOR: [f32; 3] = [0.969, 0.969, 0.957];
/// sRGB ink for outlines.
pub const INK_COLOR: [f32; 3] = [0.16, 0.16, 0.19];
/// sRGB ink for dimensions and other annotations.
pub const ANNOTATION_COLOR: [f32; 3] = [0.10, 0.29, 0.62];
/// sRGB selection color (a magenta marker, distinct from every building-system color).
pub const HIGHLIGHT_COLOR: [f32; 3] = [0.86, 0.14, 0.60];
/// sRGB graphite for plain wireframe.
pub const WIRE_COLOR: [f32; 3] = [0.27, 0.27, 0.30];
/// Surface used in lit rendering when an entity has no appearance.
pub const DEFAULT_SURFACE: [f32; 2] = [0.8, 0.0];
/// Direction toward the sun (from the south-west, about 50° up). Normalized before use.
pub const SUN_DIRECTION: Vec3 = Vec3::new(-0.40, -0.48, 0.78);

impl Default for FrameOptions {
    fn default() -> Self {
        FrameOptions {
            mode: ViewMode::Inspect,
            show_grid: true,
            background: PAPER_COLOR,
            marker_px: 9.0,
            highlight: None,
            hover: None,
            color_by: None,
            overlay: Vec::new(),
            annotations: Vec::new(),
            hull: None,
            sketch: Vec::new(),
        }
    }
}

fn f32x3(v: DVec3) -> [f32; 3] {
    [v.x as f32, v.y as f32, v.z as f32]
}

fn f32q(q: DQuat) -> [f32; 4] {
    q.as_quat().to_array()
}

/// sRGB tint for the entity under the pointer (a yellow highlighter).
pub const HOVER_COLOR: [f32; 3] = [1.0, 0.84, 0.18];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// A stable pseudo-random number in 0..1 from integers (hand-drawn variation per entity/edge).
fn hash01(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// How a box edge relates to the viewer, from the two faces that meet there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgeKind {
    /// One face toward the viewer, one away: the outline.
    Silhouette,
    /// Both faces toward the viewer.
    Crease,
    /// Both faces away: hidden by the box itself.
    Back,
}

/// Pen settings for one set of outlines.
#[derive(Clone, Copy)]
struct Pen {
    color: [f32; 3],
    alpha: f32,
    /// Silhouette and crease widths (logical px).
    silhouette: f32,
    crease: f32,
    /// Maximum corner overshoot (logical px).
    overshoot: f32,
    dash: f32,
    back_edges: bool,
    /// Opacity kept on the smallest features (ink fades more than colored pencil, which must
    /// still read as its system color).
    faint: f32,
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The 12 edges of `e` as ink strokes, camera-relative.
///
/// Pen weight follows the size of the feature drawn, as in a hand drawing: an edge whose
/// neighbouring parallel edge is only a few pixels away on screen (a pipe, a slab edge, a column
/// far off) gets a finer, lighter stroke without overshoot, so close lines never merge into a
/// dark band.
fn box_edges(
    e: &Entity,
    obs: &CameraObservation,
    vp: &Viewport,
    pen: Pen,
    out: &mut Vec<LineInstance>,
) {
    let eye = obs.eye;
    let Geometry::Box { size } = e.geometry;
    let h = size * 0.5;
    let inv = e.rotation.inverse();
    let local_eye = inv * (eye - e.origin);
    // A face (axis, sign) faces the viewer when the eye is outside its plane.
    let front = |axis: usize, sign: f64| sign * local_eye[axis] > h[axis];
    let world = |p: DVec3| e.origin + e.rotation * p;
    let corner = |p: DVec3| f32x3(world(p) - eye);
    let screen = |p: DVec3| obs.project_to_screen(world(p), vp);
    let mut index = 0u32;
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            index += 1;
            let kind = match (front(u, su), front(v, sv)) {
                (true, true) => EdgeKind::Crease,
                (false, false) => EdgeKind::Back,
                _ => EdgeKind::Silhouette,
            };
            if kind == EdgeKind::Back && !pen.back_edges {
                continue;
            }
            let mut p = DVec3::ZERO;
            p[u] = su * h[u];
            p[v] = sv * h[v];
            let (mut a, mut b) = (p, p);
            a[axis] = -h[axis];
            b[axis] = h[axis];
            // Distance on screen to the parallel edge across each visible face beside this one
            // (across both faces if neither is visible).
            let mid = p;
            let across = |axis_across: usize| {
                let mut q = mid;
                q[axis_across] = -q[axis_across];
                match (screen(mid), screen(q)) {
                    (Some(a), Some(b)) => (a.0 - b.0).hypot(a.1 - b.1),
                    _ => f64::INFINITY,
                }
            };
            let faces = [(u, front(u, su), v), (v, front(v, sv), u)];
            let any_front = faces.iter().any(|f| f.1);
            let feature = faces
                .iter()
                .filter(|f| f.1 || !any_front)
                .map(|f| across(f.2))
                .fold(f64::INFINITY, f64::min);
            let fine = smoothstep(2.5, 18.0, feature) as f32;

            let r = hash01(e.id.0, index);
            let width = match kind {
                EdgeKind::Silhouette => pen.silhouette,
                _ => pen.crease,
            } * (0.85 + 0.3 * r)
                * (0.38 + 0.62 * fine);
            out.push(LineInstance {
                a: corner(a),
                b: corner(b),
                color: [
                    pen.color[0],
                    pen.color[1],
                    pen.color[2],
                    pen.alpha * (pen.faint + (1.0 - pen.faint) * fine),
                ],
                style: [
                    width,
                    pen.overshoot * (0.35 + 0.65 * hash01(index, e.id.0)) * fine,
                    pen.dash,
                    r,
                ],
            });
        }
    }
}

fn darken(c: [f32; 3], f: f32) -> [f32; 3] {
    c.map(|x| x * f)
}

impl FrameData {
    pub fn from_engine<M: CameraModel>(engine: &Engine<M>, options: &FrameOptions) -> FrameData {
        let obs = engine.observe();
        let viewport = engine.viewport();
        let eye = obs.eye;
        let mode = options.mode;

        // View rotation only: translation is removed because positions are already eye-relative.
        let mut view_rot = obs.view;
        view_rot.w_axis = glam::DVec4::W;
        let view_proj: DMat4 = obs.proj * view_rot;

        let emphasis = |e: &Entity| {
            if options.highlight == Some(e.id) {
                2.0
            } else if options.hover == Some(e.id) {
                1.0
            } else {
                0.0
            }
        };
        let opacity = |e: &Entity| e.appearance.map_or(1.0, |a| a.opacity.clamp(0.0, 1.0));
        // Coloring (by system, by status, ...) applies in every mode; without one, each mode
        // has its own: plain graphite, each element's color, or its material.
        let now = engine.time();
        let base_color = |e: &Entity| match (&options.color_by, mode) {
            (Some(c), _) => c.color_of(e, now),
            (None, ViewMode::Wireframe) => WIRE_COLOR,
            (None, ViewMode::Inspect) => e.color,
            (None, ViewMode::Render) => e.appearance.map_or(e.color, |a| a.color),
        };
        let instance = |e: &Entity| {
            let Geometry::Box { size } = e.geometry;
            let surface = match mode {
                ViewMode::Render => e
                    .appearance
                    .map_or(DEFAULT_SURFACE, |a| [a.roughness, a.metallic]),
                _ => DEFAULT_SURFACE,
            };
            let mut color = base_color(e);
            if options.hover == Some(e.id) {
                color = mix(color, HOVER_COLOR, 0.6);
            }
            if options.highlight == Some(e.id) {
                color = HIGHLIGHT_COLOR;
            }
            BoxInstance {
                offset: f32x3(e.origin - eye),
                size: f32x3(size),
                color,
                surface,
                rotation: f32q(e.rotation),
                extra: [hash01(e.id.0, 0x5eed), emphasis(e), opacity(e), 0.0],
            }
        };
        // Outline pens per mode; the selection is drawn in its own (magenta) ink.
        let pen_for = |e: &Entity| {
            let selected = options.highlight == Some(e.id);
            let mut pen = match mode {
                ViewMode::Inspect => Pen {
                    color: INK_COLOR,
                    alpha: 0.92,
                    silhouette: 2.1,
                    crease: 1.2,
                    overshoot: 9.0,
                    dash: 0.0,
                    back_edges: false,
                    faint: 0.5,
                },
                ViewMode::Render => Pen {
                    color: INK_COLOR,
                    alpha: 0.78,
                    silhouette: 1.7,
                    crease: 0.9,
                    overshoot: 7.0,
                    dash: 0.0,
                    back_edges: false,
                    faint: 0.5,
                },
                ViewMode::Wireframe => Pen {
                    color: match &options.color_by {
                        Some(c) => darken(c.color_of(e, now), 0.72),
                        None => WIRE_COLOR,
                    },
                    alpha: 0.9,
                    silhouette: 1.7,
                    crease: 1.1,
                    overshoot: 7.0,
                    dash: 0.0,
                    back_edges: true,
                    faint: if options.color_by.is_some() {
                        0.9
                    } else {
                        0.55
                    },
                },
            };
            if selected {
                pen.color = darken(HIGHLIGHT_COLOR, 0.78);
                pen.alpha = 1.0;
                pen.silhouette *= 1.3;
                pen.crease *= 1.3;
            }
            pen
        };

        let t = engine.time();
        let mut glass = Vec::new();
        let mut boxes = Vec::new();
        let mut ghosts = Vec::new();
        let mut edges = Vec::new();
        let mut hidden_edges = Vec::new();
        let mut ghost_edges = Vec::new();
        for e in engine.scene().entities() {
            if engine.is_hidden(e.id) {
                continue;
            }
            if e.lifespan.contains(t) {
                let see_through = opacity(e) < 1.0;
                if see_through {
                    glass.push(instance(e));
                } else {
                    boxes.push(instance(e));
                }
                let mut pen = pen_for(e);
                // Glass shows its far edges too.
                pen.back_edges |= see_through;
                box_edges(e, &obs, &viewport, pen, &mut edges);
                if mode == ViewMode::Wireframe {
                    let hidden = Pen {
                        alpha: 0.38,
                        silhouette: 1.0,
                        crease: 1.0,
                        overshoot: 0.0,
                        dash: 7.0,
                        ..pen
                    };
                    box_edges(e, &obs, &viewport, hidden, &mut hidden_edges);
                }
            } else if mode == ViewMode::Inspect {
                ghosts.push(instance(e));
                let selected = options.highlight == Some(e.id);
                let pen = Pen {
                    color: if selected {
                        darken(HIGHLIGHT_COLOR, 0.78)
                    } else {
                        [0.42, 0.42, 0.46]
                    },
                    alpha: if selected { 0.95 } else { 0.6 },
                    silhouette: 1.1,
                    crease: 0.9,
                    overshoot: 4.0,
                    dash: 6.0,
                    back_edges: false,
                    faint: 0.5,
                };
                box_edges(e, &obs, &viewport, pen, &mut ghost_edges);
            }
        }

        let grid = (options.show_grid && mode != ViewMode::Render).then(|| {
            let height = eye.z.abs().max(1.0);
            // 1 m minor lines from 10 m to 100 m height, 10 m lines from 100 m to 1 km, ...
            let level = (height * 0.1).log10();
            let minor = 10f64.powf(level.floor()).clamp(0.1, 1.0e6);
            let major = minor * 10.0;
            GridParams {
                eye_mod: [
                    eye.x.rem_euclid(major) as f32,
                    eye.y.rem_euclid(major) as f32,
                ],
                minor: minor as f32,
                eye_height: eye.z as f32,
                origin_rel: [(-eye.x) as f32, (-eye.y) as f32],
                fade_distance: (height.max(minor * 10.0) * 60.0) as f32,
                extent: (obs.far * 0.5) as f32,
                lod_fade: level.rem_euclid(1.0) as f32,
            }
        });

        let marker = engine.pivot_marker_visible().then(|| {
            let rel = obs.pivot - eye;
            let depth = rel.dot(obs.forward);
            (depth > 0.0).then(|| MarkerParams {
                offset: f32x3(rel),
                size: (depth * 2.0 * (obs.fov_y * 0.5).tan() * options.marker_px / viewport.height)
                    as f32,
            })
        });

        // Glass: farthest first, so panes blend in order.
        let depth = |b: &BoxInstance| Vec3::from(b.offset).dot(obs.forward.as_vec3());
        glass.sort_by(|a, b| depth(b).total_cmp(&depth(a)));

        let shadow = if mode == ViewMode::Render {
            shadow_params(&boxes)
        } else {
            None
        };
        let overlay = options
            .overlay
            .iter()
            .map(|o| BoxInstance {
                offset: f32x3(o.center - eye),
                size: f32x3(o.size),
                color: o.color,
                surface: DEFAULT_SURFACE,
                rotation: f32q(o.rotation),
                extra: [0.0, 0.0, 1.0, 0.0],
            })
            .collect();
        let annotations = options
            .annotations
            .iter()
            .map(|l| LineInstance {
                a: f32x3(l.a - eye),
                b: f32x3(l.b - eye),
                color: [l.color[0], l.color[1], l.color[2], 1.0],
                style: [l.width, 0.0, 0.0, -1.0],
            })
            .collect();

        let (hull, hull_color, hull_edges) = match &options.hull {
            Some(h) => hull_strokes(h, eye),
            None => (Vec::new(), [0.0; 4], Vec::new()),
        };

        let mut sketch = Vec::new();
        for layer in &options.sketch {
            let depth = |t: &FlatTri| (t.centroid() - eye).dot(obs.forward);
            let mut order: Vec<(f64, &FlatTri)> = layer.iter().map(|t| (depth(t), t)).collect();
            order.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, t) in order {
                for v in t.vertices {
                    sketch.push(SketchVertex {
                        pos: f32x3(v - eye),
                        color: t.color,
                    });
                }
            }
        }

        FrameData {
            mode,
            view_proj: view_proj.as_mat4(),
            inv_view_proj: view_proj.inverse().as_mat4(),
            forward: obs.forward.as_vec3(),
            right: obs.right.as_vec3(),
            up: obs.up.as_vec3(),
            boxes,
            glass,
            ghosts,
            overlay,
            edges,
            hidden_edges,
            ghost_edges,
            annotations,
            hull,
            hull_color,
            hull_edges,
            sketch,
            wire_fill: mode == ViewMode::Wireframe && options.color_by.is_some(),
            grid,
            marker: marker.flatten(),
            shadow,
            eye_height: eye.z as f32,
            background: options.background,
            viewport: [viewport.width as f32, viewport.height as f32],
        }
    }
}

/// Triangles, wash color and outline strokes of a hull overlay. Only creases are drawn (edges
/// between triangles of the same flat face are skipped); edges with both faces turned away from
/// the viewer are dashed and fainter.
fn hull_strokes(h: &HullOverlay, eye: DVec3) -> (Vec<[f32; 3]>, [f32; 4], Vec<LineInstance>) {
    let hull = &h.hull;
    let rel = |i: usize| f32x3(hull.vertices[i] - eye);
    let tris = hull.faces.iter().flat_map(|f| f.map(rel)).collect();
    let facing = |f: usize| {
        let c = hull.faces[f]
            .iter()
            .map(|&i| hull.vertices[i])
            .sum::<DVec3>()
            / 3.0;
        hull.normal(f).dot(c - eye) < 0.0
    };
    let mut edges = Vec::new();
    for (n, ((a, b), [f, g])) in hull.edges().into_iter().enumerate() {
        if hull.normal(f).dot(hull.normal(g)) > 0.9999 {
            continue;
        }
        let front = facing(f) || facing(g);
        let [r, gc, bc] = h.color;
        edges.push(LineInstance {
            a: rel(a),
            b: rel(b),
            color: [r, gc, bc, if front { 0.85 } else { 0.4 }],
            style: [
                if front { 1.6 } else { 1.0 },
                if front { 5.0 } else { 0.0 },
                if front { 0.0 } else { 6.0 },
                hash01(n as u32, 0x0411),
            ],
        });
    }
    let [r, g, b] = h.color;
    (tris, [r, g, b, 0.13], edges)
}

/// Fit an orthographic sun shadow map around the boxes' bounding sphere. Everything is
/// camera-relative, so shadows are as stable far from the origin as near it.
fn shadow_params(boxes: &[BoxInstance]) -> Option<ShadowParams> {
    let first = boxes.first()?;
    // World half-extents of a rotated box: |R| · (size / 2).
    let half = |b: &BoxInstance| {
        let r = Mat3::from_quat(Quat::from_array(b.rotation));
        let h = Vec3::from(b.size) * 0.5;
        Vec3::new(
            r.row(0).abs().dot(h),
            r.row(1).abs().dot(h),
            r.row(2).abs().dot(h),
        )
    };
    let mut min = Vec3::from(first.offset) - half(first);
    let mut max = Vec3::from(first.offset) + half(first);
    for b in boxes {
        min = min.min(Vec3::from(b.offset) - half(b));
        max = max.max(Vec3::from(b.offset) + half(b));
    }
    let center = (min + max) * 0.5;
    let radius = ((max - min).length() * 0.5).max(1.0);
    let sun = SUN_DIRECTION.normalize();
    let up = if sun.z.abs() > 0.99 { Vec3::Y } else { Vec3::Z };
    let view = glam::camera::rh::view::look_to_mat4(center + sun * (2.0 * radius), -sun, up);
    // Deep enough for shadows that fall well beyond the bounds.
    let proj = glam::camera::rh::proj::directx::orthographic(
        -radius,
        radius,
        -radius,
        radius,
        0.0,
        8.0 * radius,
    );
    Some(ShadowParams {
        light_view_proj: proj * view,
        sun,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_with(entities: Vec<Entity>, eye: DVec3) -> Engine {
        use basil_core::{CameraCommand, Command};
        let mut e = Engine::new();
        for c in [
            Command::SetViewport {
                width: 400.0,
                height: 300.0,
            },
            Command::Camera {
                command: CameraCommand::LookAt {
                    eye,
                    target: DVec3::ZERO,
                },
            },
            Command::UpsertEntities { entities },
        ] {
            e.dispatch(&c).unwrap();
        }
        e
    }

    #[test]
    fn outlines_classify_edges_by_the_viewer() {
        // A unit cube seen from a corner: 3 faces visible, so 6 silhouette edges, 3 creases,
        // and 3 edges hidden by the cube itself.
        let cube = Entity::boxed(1, "c", DVec3::ZERO, DVec3::ONE, [1.0; 3]);
        let e = engine_with(vec![cube], DVec3::new(5.0, -6.0, 4.0));
        let inspect = FrameData::from_engine(&e, &FrameOptions::default());
        assert_eq!(
            inspect.edges.len(),
            9,
            "back edges are left out in inspect mode"
        );
        let widths: Vec<f32> = inspect.edges.iter().map(|l| l.style[0]).collect();
        let heavy = widths.iter().filter(|w| **w > 1.6).count();
        assert_eq!(heavy, 6, "silhouette edges are drawn heavier: {widths:?}");
        let wire = FrameData::from_engine(
            &e,
            &FrameOptions {
                mode: ViewMode::Wireframe,
                ..FrameOptions::default()
            },
        );
        assert_eq!(wire.edges.len(), 12);
        assert_eq!(wire.hidden_edges.len(), 12);
        assert!(
            wire.hidden_edges.iter().all(|l| l.style[2] > 0.0),
            "hidden lines are dashed"
        );
    }

    #[test]
    fn close_strokes_get_a_finer_pen() {
        // A 10 m plate, 5 cm thick, seen from 40 m: its thickness is a couple of pixels on
        // screen. Edges along that thin face are drawn fine, light and without overshoot; the
        // edges across the broad top keep the full pen.
        let plate = Entity::boxed(1, "p", DVec3::ZERO, DVec3::new(10.0, 10.0, 0.05), [1.0; 3]);
        let e = engine_with(vec![plate], DVec3::new(25.0, -25.0, 20.0));
        let f = FrameData::from_engine(&e, &FrameOptions::default());
        let (fine, full): (Vec<&LineInstance>, Vec<&LineInstance>) =
            f.edges.iter().partition(|l| {
                // Thin-face edges run horizontally and come in pairs 5 cm apart.
                let (a, b) = (glam::Vec3::from(l.a), glam::Vec3::from(l.b));
                (a - b).z.abs() < 1e-3
                    && f.edges.iter().any(|m| {
                        let (c, d) = (glam::Vec3::from(m.a), glam::Vec3::from(m.b));
                        (a.z - c.z).abs() > 0.01
                            && ((a.x - c.x).abs()
                                + (a.y - c.y).abs()
                                + (b.x - d.x).abs()
                                + (b.y - d.y).abs())
                                < 1e-3
                    })
            });
        assert!(!fine.is_empty() && !full.is_empty());
        for l in &fine {
            assert!(
                l.style[0] < 1.0 && l.style[1] < 0.5,
                "thin-face stroke {:?}",
                l.style
            );
        }
        assert!(
            full.iter().any(|l| l.style[0] > 1.6),
            "the outline keeps its weight"
        );
    }

    #[test]
    fn hand_drawn_variation_is_stable() {
        // The same entity seen from the same place gets the same strokes, wherever it is.
        let at = |offset: DVec3| {
            let cube = Entity::boxed(7, "c", offset, DVec3::splat(2.0), [1.0; 3]);
            FrameData::from_engine(
                &engine_with(vec![cube], offset + DVec3::new(6.0, -8.0, 5.0)),
                &FrameOptions::default(),
            )
        };
        let (a, b) = (at(DVec3::ZERO), at(DVec3::new(5.0e6, -5.0e6, 10.0)));
        assert_eq!(a.edges.len(), b.edges.len());
        for (x, y) in a.edges.iter().zip(&b.edges) {
            assert_eq!(x.style, y.style);
            for i in 0..3 {
                assert!((x.a[i] - y.a[i]).abs() < 1e-3 && (x.b[i] - y.b[i]).abs() < 1e-3);
            }
        }
        assert_eq!(a.boxes[0].extra, b.boxes[0].extra);
    }

    #[test]
    fn modes_cycle_both_ways() {
        for m in ViewMode::ALL {
            assert_eq!(m.next().prev(), m);
        }
        assert_eq!(ViewMode::Render.next(), ViewMode::Wireframe);
    }

    #[test]
    fn shadow_frustum_contains_boxes() {
        let b = BoxInstance {
            offset: [5.0, -3.0, 2.0],
            size: [4.0, 4.0, 30.0],
            color: [1.0; 3],
            surface: DEFAULT_SURFACE,
            rotation: [0.0, 0.0, 0.0, 1.0],
            extra: [0.0, 0.0, 1.0, 0.0],
        };
        let s = shadow_params(&[b]).unwrap();
        for corner in [[3.0, -5.0, -13.0], [7.0, -1.0, 17.0], [3.0, -1.0, 17.0]] {
            let p = s.light_view_proj.project_point3(Vec3::from(corner));
            assert!(
                p.x.abs() <= 1.0 && p.y.abs() <= 1.0 && (0.0..=1.0).contains(&p.z),
                "{corner:?} -> {p:?}"
            );
        }
    }
}
