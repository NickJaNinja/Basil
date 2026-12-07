//! The transform gizmo (manipulator): handle geometry, screen-space hit testing, and the drag
//! math that turns pointer motion into a new [`Pose`]. Pure functions of the camera
//! observation, so every behavior is testable without a browser.
//!
//! Drags are **absolute**: the target pose is computed from the pose and pointer position when
//! the drag started, never by accumulating increments, so a drag can't drift.
//!
//! One visual language for all three tools:
//!
//! - **Hue is identity.** X red, Y green, Z blue, always. A hovered or held handle gets
//!   heavier, never another color, so you can always tell which axis you have.
//! - **Paper halos.** Every stroke sits on a thin paper outline ([`Inked`]), so handles read
//!   over any drawing, element color or each other.
//! - **Depth without shading.** The far half of a rotate ring thins to a faint hairline; scale
//!   grips on faces turned away from you are hollow.
//! - **Fade, don't pop.** A handle turning to point at you fades out (and stops being
//!   grabbable) instead of vanishing at a threshold.
//! - **One thing at a time.** While dragging, only the held handle stays, with feedback
//!   ([`Manipulator::sketch_drag`]): a dashed ghost of where the element started, a guide along
//!   the constraint, and for rotations the swept wedge with its 15° stops.

use crate::camera::{CameraObservation, Viewport};
use crate::coords::Vec3;
use crate::geom::Ray;
use crate::scene::Pose;
use crate::sketch::{Inked, PAPER, pixel_size, rgba};
use crate::snap::Freedom;
use glam::{DQuat, DVec2};
use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_4, TAU};
use ts_rs::TS;

/// Which edit the gizmo performs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Tool {
    /// Arrows along world X/Y/Z, squares that drag in the XY / YZ / XZ planes; the center drags
    /// in the screen plane.
    #[default]
    Move,
    /// Rings about world X/Y/Z through the entity center.
    Rotate,
    /// A grip just outside each face, along the entity's own axes: dragging one moves that face
    /// only, stretching that one dimension while the opposite face stays put (there is no
    /// uniform scaling: a column made fatter isn't the same column).
    Scale,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::Move, Tool::Rotate, Tool::Scale];

    #[must_use]
    pub fn next(self) -> Tool {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "Move",
            Tool::Rotate => "Rotate",
            Tool::Scale => "Scale",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const ALL: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

    pub fn unit(self) -> Vec3 {
        match self {
            Axis::X => Vec3::X,
            Axis::Y => Vec3::Y,
            Axis::Z => Vec3::Z,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn letter(self) -> &'static str {
        ["X", "Y", "Z"][self.index()]
    }

    /// Conventional axis colors (sRGB): X red, Y green, Z blue, in drafting-ink tones.
    pub fn color(self) -> [f32; 3] {
        match self {
            Axis::X => [0.86, 0.22, 0.20],
            Axis::Y => [0.27, 0.62, 0.22],
            Axis::Z => [0.18, 0.42, 0.86],
        }
    }

    /// The other two axes, in cyclic order.
    pub fn others(self) -> (Axis, Axis) {
        match self {
            Axis::X => (Axis::Y, Axis::Z),
            Axis::Y => (Axis::Z, Axis::X),
            Axis::Z => (Axis::X, Axis::Y),
        }
    }
}

/// A grabbable part of the gizmo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    /// A move arrow, or a rotate ring about this axis.
    Axis(Axis),
    /// Move only: drag within the plane perpendicular to this axis (`Plane(Z)` is the XY plane).
    Plane(Axis),
    /// Scale only: the face on the `positive` (or negative) side of this local axis.
    Face { axis: Axis, positive: bool },
    /// Move only: free drag in the screen plane. (Rotate and Scale have none.)
    Center,
}

/// What the pointer is doing with the gizmo, which decides how it is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Idle,
    /// The pointer is over this handle: it gets heavier.
    Hover(Handle),
    /// This handle is being dragged: it is the only one drawn.
    Drag(Handle),
}

impl Focus {
    fn hot(self) -> Option<Handle> {
        match self {
            Focus::Hover(h) | Focus::Drag(h) => Some(h),
            Focus::Idle => None,
        }
    }

    fn shows(self, h: Handle) -> bool {
        !matches!(self, Focus::Drag(held) if held != h)
    }
}

/// A completed edit-tool drag: what one entity's pose was before and after. Hosts use these
/// for undo/redo (re-apply `before` with `Command::SetPose`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Edit {
    pub id: crate::scene::EntityId,
    pub before: Pose,
    pub after: Pose,
}

/// Snapping steps (snapping is on unless the host turns it off, Alt in the viewer).
pub const MOVE_SNAP: f64 = 0.1;
pub const ROTATE_SNAP: f64 = std::f64::consts::PI / 12.0; // 15°
pub const SIZE_SNAP: f64 = 0.1;
/// Smallest size a scale drag can produce (meters).
pub const MIN_SIZE: f64 = 0.01;
/// Gizmo arm length / ring radius on screen (logical px).
pub const GIZMO_PX: f64 = 115.0;
/// Pointer tolerance for grabbing a handle (logical px).
pub const PICK_PX: f64 = 11.0;
/// Radius of the center handle (logical px).
pub const CENTER_PX: f64 = 7.0;
/// Scale grips sit this far outside the middle of their face (logical px)...
pub const GRIP_GAP_PX: f64 = 18.0;
/// ...and are squares this many px from center to side.
pub const GRIP_PX: f64 = 5.0;

const INK: [f32; 3] = [0.16, 0.16, 0.19];
/// Stroke widths (px): at rest, and hovered or held.
const STROKE: f64 = 2.25;
const STROKE_HOT: f64 = 3.5;
const RING_SEGMENTS: usize = 96;
/// Move arrow proportions (fractions of the arm length).
const SHAFT_FROM: f64 = 0.17;
const HEAD_BASE: f64 = 0.78;
const HEAD_RADIUS: f64 = 0.062;
/// Plane squares span this range along both of their axes.
const PLANE_SPAN: (f64, f64) = (0.24, 0.46);
/// A handle along a direction fades out as |cos| to the viewer goes across this range...
const FACING_FADE: (f64, f64) = (0.93, 0.99);
/// ...a plane square fades in as its normal turns toward the viewer across this one...
const EDGE_ON_FADE: (f64, f64) = (0.12, 0.3);
/// ...and either can be grabbed only while at least this visible.
const GRABBABLE: f64 = 0.25;

/// A gizmo anchored on an entity's pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Manipulator {
    pub tool: Tool,
    pub pose: Pose,
    /// Arm length / ring radius in world units (constant size on screen).
    pub length: f64,
}

fn dist_to_segment(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// Parameter `t` of the point on the line `c + t·u` (u unit) closest to `ray`.
fn line_param(c: Vec3, u: Vec3, ray: &Ray) -> Option<f64> {
    let w0 = c - ray.origin;
    let b = u.dot(ray.dir);
    let denom = 1.0 - b * b;
    (denom > 1e-6).then(|| (b * ray.dir.dot(w0) - u.dot(w0)) / denom)
}

/// Where `ray` meets the plane through `c` with normal `n`.
fn plane_hit(c: Vec3, n: Vec3, ray: &Ray) -> Option<Vec3> {
    let denom = n.dot(ray.dir);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = n.dot(c - ray.origin) / denom;
    (t >= 0.0).then(|| ray.at(t))
}

/// `pose` with its dimension along local `axis` set to `size` by moving the face on the
/// `positive` (or negative) side, the opposite face staying exactly where it was.
pub fn stretch(pose: Pose, axis: Axis, positive: bool, size: f64) -> Pose {
    let i = axis.index();
    let grow = size - pose.size[i];
    let mut size3 = pose.size;
    size3[i] = size;
    let u = (pose.rotation * axis.unit()).normalize() * if positive { 1.0 } else { -1.0 };
    Pose {
        origin: pose.origin + u * (grow * 0.5),
        size: size3,
        ..pose
    }
}

/// The eight corners of a pose's box, indexed by bits (x = 1, y = 2, z = 4 set: + side).
fn box_corners(pose: &Pose) -> [Vec3; 8] {
    std::array::from_fn(|i| {
        let s = |bit: usize| if i & bit != 0 { 0.5 } else { -0.5 };
        pose.origin + pose.rotation * (pose.size * Vec3::new(s(1), s(2), s(4)))
    })
}

/// The twelve edges of [`box_corners`].
const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

/// Whether `p` is inside the convex polygon `poly` (either winding), or within `margin` px of it.
fn inside_convex(p: DVec2, poly: &[DVec2], margin: f64) -> bool {
    let n = poly.len();
    let cross = |i: usize| {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        (b - a).perp_dot(p - a)
    };
    let inside = (0..n).all(|i| cross(i) >= 0.0) || (0..n).all(|i| cross(i) <= 0.0);
    inside || (0..n).any(|i| dist_to_segment(p, poly[i], poly[(i + 1) % n]) <= margin)
}

fn snap(v: f64, step: f64, on: bool) -> f64 {
    if on { (v / step).round() * step } else { v }
}

fn wrap_angle(a: f64) -> f64 {
    (a + std::f64::consts::PI).rem_euclid(TAU) - std::f64::consts::PI
}

fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Any unit vector perpendicular to unit `u`.
fn perpendicular(u: Vec3) -> Vec3 {
    let helper = if u.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    u.cross(helper).normalize()
}

/// The basis a ring about `u` is parameterized in: angle 0 along the first, π/2 the second.
fn ring_basis(u: Vec3) -> (Vec3, Vec3) {
    let b1 = perpendicular(u);
    (b1, u.cross(b1))
}

impl Manipulator {
    /// A gizmo for `pose`, sized to [`GIZMO_PX`] on screen.
    pub fn new(
        tool: Tool,
        pose: Pose,
        obs: &CameraObservation,
        viewport: &Viewport,
    ) -> Manipulator {
        let depth = (pose.origin - obs.eye).dot(obs.forward).max(obs.near * 2.0);
        let length = depth * 2.0 * (obs.fov_y * 0.5).tan() * GIZMO_PX / viewport.height;
        Manipulator { tool, pose, length }
    }

    /// Outward direction of the face handle on `axis` (its local axis, for Scale).
    pub fn face_dir(&self, axis: Axis, positive: bool) -> Vec3 {
        let u = (self.pose.rotation * axis.unit()).normalize();
        if positive { u } else { -u }
    }

    /// Direction of an axis handle: world axes for Move/Rotate, local axes for Scale.
    pub fn axis_dir(&self, a: Axis) -> Vec3 {
        match self.tool {
            Tool::Scale => (self.pose.rotation * a.unit()).normalize(),
            _ => a.unit(),
        }
    }

    /// How a move handle constrains the element (`None` for rotate and scale handles).
    pub fn freedom(&self, handle: Handle) -> Option<Freedom> {
        if self.tool != Tool::Move {
            return None;
        }
        match handle {
            Handle::Axis(a) => Some(Freedom::Line(a.unit())),
            Handle::Plane(a) => Some(Freedom::Plane(a.unit())),
            Handle::Center => Some(Freedom::Free),
            Handle::Face { .. } => None,
        }
    }

    fn toward_viewer(&self, obs: &CameraObservation) -> Vec3 {
        (obs.eye - self.pose.origin).normalize_or_zero()
    }

    /// How visible a handle along `dir` is: 1 across the view, fading to 0 as it turns to point
    /// at the viewer (where dragging along it would be meaningless).
    pub fn facing_alpha(&self, dir: Vec3, obs: &CameraObservation) -> f64 {
        let f = dir.dot(self.toward_viewer(obs)).abs();
        1.0 - smoothstep(FACING_FADE.0, FACING_FADE.1, f)
    }

    /// How visible the plane square across `normal` is: 0 edge-on, 1 once turned toward you.
    fn plane_alpha(&self, normal: Axis, obs: &CameraObservation) -> f64 {
        let f = normal.unit().dot(self.toward_viewer(obs)).abs();
        smoothstep(EDGE_ON_FADE.0, EDGE_ON_FADE.1, f)
    }

    /// The square of a plane handle, or `None` when it is seen edge-on (not grabbable).
    pub fn plane_quad(&self, normal: Axis, obs: &CameraObservation) -> Option<[Vec3; 4]> {
        if self.plane_alpha(normal, obs) < GRABBABLE {
            return None;
        }
        Some(self.plane_corners(normal))
    }

    fn plane_corners(&self, normal: Axis) -> [Vec3; 4] {
        let c = self.pose.origin;
        let (u, v) = normal.others();
        let (u, v) = (u.unit() * self.length, v.unit() * self.length);
        let (lo, hi) = PLANE_SPAN;
        [
            c + u * lo + v * lo,
            c + u * hi + v * lo,
            c + u * hi + v * hi,
            c + u * lo + v * hi,
        ]
    }

    /// The middle of the face on `axis` (`positive` side), and its scale grip just outside it.
    pub fn grip(
        &self,
        axis: Axis,
        positive: bool,
        obs: &CameraObservation,
        vp: &Viewport,
    ) -> (Vec3, Vec3) {
        let u = self.face_dir(axis, positive);
        let face = self.pose.origin + u * (self.pose.size[axis.index()] * 0.5);
        (face, face + u * (GRIP_GAP_PX * pixel_size(obs, vp, face)))
    }

    /// The corners of the face on `axis` (`positive` side), in order.
    fn face_corners(&self, axis: Axis, positive: bool) -> [Vec3; 4] {
        let (a, b) = axis.others();
        let half = self.pose.size * 0.5;
        let r = self.pose.rotation;
        let mid = self.pose.origin + self.face_dir(axis, positive) * half[axis.index()];
        let (ua, ub) = (
            r * a.unit() * half[a.index()],
            r * b.unit() * half[b.index()],
        );
        [mid - ua - ub, mid + ua - ub, mid + ua + ub, mid - ua + ub]
    }

    /// The point `t` meters along an axis handle from the center.
    pub fn axis_point(&self, a: Axis, t: f64) -> Vec3 {
        self.pose.origin + self.axis_dir(a) * t
    }

    /// The point at `angle` radians around a rotate ring.
    pub fn ring_point(&self, a: Axis, angle: f64) -> Vec3 {
        let (b1, b2) = ring_basis(a.unit());
        self.pose.origin + (b1 * angle.cos() + b2 * angle.sin()) * self.length
    }

    fn ring_points(&self, a: Axis) -> Vec<Vec3> {
        (0..=RING_SEGMENTS)
            .map(|i| self.ring_point(a, i as f64 * TAU / RING_SEGMENTS as f64))
            .collect()
    }

    /// 1 for a point on the near side of the gizmo's sphere, easing to 0 on the far side.
    fn nearness(&self, p: Vec3, obs: &CameraObservation) -> f64 {
        let w = (p - self.pose.origin).dot(self.toward_viewer(obs)) / self.length;
        smoothstep(-0.35, 0.05, w)
    }

    /// Where on the ring about `a` the screen point lies (radians, as [`Self::ring_point`]).
    pub fn ring_angle(
        &self,
        a: Axis,
        obs: &CameraObservation,
        vp: &Viewport,
        (x, y): (f64, f64),
    ) -> Option<f64> {
        let (u, c) = (a.unit(), self.pose.origin);
        let (b1, b2) = ring_basis(u);
        let ray = obs.screen_ray(x, y, vp);
        if ray.dir.dot(u).abs() > 0.2
            && let Some(hit) = plane_hit(c, u, &ray)
            && (hit - c).length() > 1e-9
        {
            let v = hit - c;
            return Some(v.dot(b2).atan2(v.dot(b1)));
        }
        // Grazing: the ring sample nearest on screen.
        let p = DVec2::new(x, y);
        (0..RING_SEGMENTS)
            .filter_map(|i| {
                let th = i as f64 * TAU / RING_SEGMENTS as f64;
                let (sx, sy) = obs.project_to_screen(self.ring_point(a, th), vp)?;
                Some((th, (DVec2::new(sx, sy) - p).length()))
            })
            .min_by(|l, r| l.1.total_cmp(&r.1))
            .map(|(th, _)| th)
    }

    /// The signed angle about world `a` that turns this gizmo's pose into `now` (radians, in
    /// (−π, π]; counter-clockwise looking down the axis is positive).
    pub fn rotation_delta(&self, a: Axis, now: &Pose) -> f64 {
        let (axis, angle) = (now.rotation * self.pose.rotation.inverse())
            .normalize()
            .to_axis_angle();
        wrap_angle(angle * axis.dot(a.unit()))
    }

    /// Draw the gizmo with `pen`, as `focus` says: a hovered handle heavier, a held one alone.
    pub fn sketch(&self, focus: Focus, pen: &mut Inked<'_>) {
        let obs = *pen.ink.observation();
        let vp = *pen.ink.viewport();
        let (c, l) = (self.pose.origin, self.length);
        let hot = |h: Handle| focus.hot() == Some(h);
        match self.tool {
            Tool::Move => {
                for a in Axis::ALL {
                    let h = Handle::Plane(a);
                    let alpha = self.plane_alpha(a, &obs) as f32;
                    if !focus.shows(h) || alpha <= 0.0 {
                        continue;
                    }
                    let q = self.plane_corners(a);
                    let (fill, width) = if hot(h) { (0.42, 2.0) } else { (0.16, 1.25) };
                    pen.ink.quad(q, rgba(a.color(), alpha * fill));
                    pen.polyline(&q, true, width, rgba(a.color(), alpha * 0.95));
                }
                for a in Axis::ALL {
                    let h = Handle::Axis(a);
                    let u = a.unit();
                    let alpha = self.facing_alpha(u, &obs) as f32;
                    if !focus.shows(h) || alpha <= 0.0 {
                        continue;
                    }
                    let col = rgba(a.color(), alpha);
                    let (width, head) = if hot(h) {
                        (STROKE_HOT, HEAD_RADIUS * 1.3)
                    } else {
                        (STROKE, HEAD_RADIUS)
                    };
                    pen.line(
                        c + u * (SHAFT_FROM * l),
                        c + u * (HEAD_BASE * l),
                        width,
                        col,
                    );
                    pen.cone(c + u * (HEAD_BASE * l), c + u * l, head * l, col);
                }
                if focus.shows(Handle::Center) {
                    if hot(Handle::Center) {
                        pen.disc(c, CENTER_PX + 1.0, rgba(INK, 0.92));
                    } else {
                        pen.disc(c, CENTER_PX, rgba(PAPER, 0.96));
                        pen.ink.outline(c, CENTER_PX, 28, 0.0, 1.5, rgba(INK, 0.85));
                    }
                }
            }
            Tool::Rotate => {
                if focus == Focus::Idle || matches!(focus, Focus::Hover(_)) {
                    // The sphere the rings lie on, as a faint silhouette.
                    let r = l / pen.ink.pixel(c);
                    pen.ink
                        .outline(c, r, RING_SEGMENTS, 0.0, 1.0, rgba(INK, 0.14));
                }
                for a in Axis::ALL {
                    let h = Handle::Axis(a);
                    if !focus.shows(h) {
                        continue;
                    }
                    let (near_w, far_alpha) = if hot(h) {
                        (STROKE_HOT, 0.5)
                    } else {
                        (STROKE, 0.28)
                    };
                    for w in self.ring_points(a).windows(2) {
                        let k = self.nearness((w[0] + w[1]) * 0.5, &obs);
                        let col = rgba(a.color(), lerp(far_alpha, 1.0, k) as f32);
                        let width = lerp(1.0, near_w, k);
                        if k > 0.5 {
                            pen.line(w[0], w[1], width, col);
                        } else {
                            pen.ink.line(w[0], w[1], width, col);
                        }
                    }
                }
            }
            Tool::Scale => {
                // The face the hot grip moves, washed in its axis color.
                if let Some(Handle::Face { axis, positive }) = focus.hot() {
                    let q = self.face_corners(axis, positive);
                    pen.ink.quad(q, rgba(axis.color(), 0.3));
                    pen.ink.polyline(&q, true, 2.0, rgba(axis.color(), 0.95));
                }
                for a in Axis::ALL {
                    for positive in [true, false] {
                        let h = Handle::Face { axis: a, positive };
                        let u = self.face_dir(a, positive);
                        let alpha = self.facing_alpha(u, &obs) as f32;
                        if !focus.shows(h) || alpha <= 0.0 {
                            continue;
                        }
                        let (face, grip) = self.grip(a, positive, &obs, &vp);
                        let facing_you = (obs.eye - face).dot(u) > 0.0;
                        // Grips on faces turned away: smaller, lighter and hollow.
                        let (stem, size, alpha) = if hot(h) {
                            (2.0, GRIP_PX + 1.5, alpha)
                        } else if facing_you {
                            (1.25, GRIP_PX, alpha)
                        } else {
                            (1.0, GRIP_PX - 1.0, alpha * 0.7)
                        };
                        let col = rgba(a.color(), alpha);
                        let corner = size * std::f64::consts::SQRT_2;
                        pen.line(face, grip, stem, col);
                        if facing_you || hot(h) {
                            pen.polygon(grip, corner, 4, FRAC_PI_4, col);
                        } else {
                            pen.polygon(grip, corner, 4, FRAC_PI_4, rgba(PAPER, alpha));
                            pen.ink
                                .outline(grip, corner - 0.75, 4, FRAC_PI_4, 1.25, col);
                        }
                    }
                }
            }
        }
    }

    /// Feedback while `handle` of this gizmo (as it was when the drag started) is dragged and
    /// the element is now at `now`: a dashed ghost of where it started, a guide along the
    /// constraint, and for rotations the swept wedge with its snap stops.
    pub fn sketch_drag(&self, handle: Handle, now: &Pose, from: (f64, f64), pen: &mut Inked<'_>) {
        let obs = *pen.ink.observation();
        let vp = *pen.ink.viewport();
        let start = self.pose;
        let c = start.origin;
        let k = box_corners(&start);
        for (i, j) in BOX_EDGES {
            pen.ink.dashed(k[i], k[j], 1.0, (5.0, 4.0), rgba(INK, 0.45));
        }
        let reach = self.length * 60.0;
        let travel = |pen: &mut Inked<'_>| {
            if (now.origin - c).length() > 1e-9 {
                pen.ink
                    .dashed(c, now.origin, 1.25, (4.0, 3.0), rgba(INK, 0.7));
                pen.disc(c, 2.5, rgba(INK, 0.8));
            }
        };
        match (self.tool, handle) {
            (Tool::Move, Handle::Axis(a)) => {
                let u = a.unit();
                pen.ink
                    .line(c - u * reach, c + u * reach, 1.0, rgba(a.color(), 0.5));
                travel(pen);
            }
            (Tool::Move, Handle::Plane(n)) => {
                let (u, v) = n.others();
                for a in [u, v] {
                    let d = a.unit() * reach;
                    pen.ink.line(c - d, c + d, 1.0, rgba(a.color(), 0.35));
                }
                travel(pen);
            }
            (Tool::Move, Handle::Center) => travel(pen),
            (Tool::Rotate, Handle::Axis(a)) => {
                let Some(start_angle) = self.ring_angle(a, &obs, &vp, from) else {
                    return;
                };
                let swept = self.rotation_delta(a, now);
                let col = a.color();
                // The snap stops, from where the drag started: longer every 90°.
                for i in 0..24 {
                    let p = self.ring_point(a, start_angle + i as f64 * ROTATE_SNAP);
                    let out = (p - c).normalize() * pen.ink.pixel(p);
                    let len = if i % 6 == 0 { 9.0 } else { 5.0 };
                    pen.ink.line(p, p + out * len, 1.25, rgba(col, 0.75));
                }
                // The wedge swept so far.
                let n = ((swept.abs() / (TAU / RING_SEGMENTS as f64)).ceil() as usize).max(1);
                let at = |i: usize| self.ring_point(a, start_angle + swept * i as f64 / n as f64);
                for i in 0..n {
                    pen.ink.tri(c, at(i), at(i + 1), rgba(col, 0.16));
                }
                pen.ink.dashed(c, at(0), 1.0, (4.0, 3.0), rgba(INK, 0.6));
                pen.line(c, at(n), 1.75, rgba(col, 1.0));
                pen.disc(c, 2.5, rgba(INK, 0.8));
            }
            (Tool::Scale, Handle::Face { axis, positive }) => {
                let u = self.face_dir(axis, positive);
                let face = c + u * (start.size[axis.index()] * 0.5);
                pen.ink.line(
                    face - u * reach,
                    face + u * reach,
                    1.0,
                    rgba(axis.color(), 0.5),
                );
            }
            _ => {}
        }
    }

    /// The handle under a screen position (logical px), if any.
    pub fn hit_test(
        &self,
        obs: &CameraObservation,
        vp: &Viewport,
        x: f64,
        y: f64,
    ) -> Option<Handle> {
        let screen = |p: Vec3| obs.project_to_screen(p, vp).map(|(x, y)| DVec2::new(x, y));
        let p = DVec2::new(x, y);
        let origin = self.pose.origin;
        let c = screen(origin)?;
        // Nearest within reach wins; `penalty` px is added to handles that should lose ties.
        let mut best: Option<(Handle, f64)> = None;
        let mut consider = |h: Handle, d: f64, penalty: f64| {
            if d <= PICK_PX && best.is_none_or(|(_, b)| d + penalty < b) {
                best = Some((h, d + penalty));
            }
        };
        match self.tool {
            Tool::Move => {
                if (p - c).length() <= CENTER_PX + 4.0 {
                    return Some(Handle::Center);
                }
                for a in Axis::ALL {
                    let u = a.unit();
                    if self.facing_alpha(u, obs) < GRABBABLE {
                        continue;
                    }
                    let (Some(base), Some(end)) = (
                        screen(origin + u * (SHAFT_FROM * self.length)),
                        screen(origin + u * self.length),
                    ) else {
                        continue;
                    };
                    consider(Handle::Axis(a), dist_to_segment(p, base, end), 0.0);
                }
                // Plane squares can overlap arrows on screen: right on an arrow, the arrow
                // wins; elsewhere inside a square, the square.
                let quads: Vec<(Axis, Vec<DVec2>)> = Axis::ALL
                    .iter()
                    .filter_map(|&a| {
                        let q = self.plane_quad(a, obs)?;
                        Some((a, q.into_iter().map(screen).collect::<Option<Vec<_>>>()?))
                    })
                    .collect();
                let inside = |margin: f64| {
                    quads
                        .iter()
                        .find(|(_, q)| inside_convex(p, q, margin))
                        .map(|(a, _)| Handle::Plane(*a))
                };
                let on_arrow = best.is_some_and(|(_, d)| d <= 5.0);
                if !on_arrow && let Some(plane) = inside(0.0) {
                    return Some(plane);
                }
                if best.is_none() {
                    return inside(3.0);
                }
            }
            Tool::Rotate => {
                // The near half of a ring wins over the far half of another where they cross.
                for a in Axis::ALL {
                    for w in self.ring_points(a).windows(2) {
                        let (Some(s0), Some(s1)) = (screen(w[0]), screen(w[1])) else {
                            continue;
                        };
                        let k = self.nearness((w[0] + w[1]) * 0.5, obs);
                        consider(Handle::Axis(a), dist_to_segment(p, s0, s1), (1.0 - k) * 8.0);
                    }
                }
            }
            Tool::Scale => {
                // The middle is no handle (there is no uniform scaling).
                if (p - c).length() <= 4.0 {
                    return None;
                }
                for a in Axis::ALL {
                    for positive in [true, false] {
                        let u = self.face_dir(a, positive);
                        if self.facing_alpha(u, obs) < GRABBABLE {
                            continue;
                        }
                        let (face, grip) = self.grip(a, positive, obs, vp);
                        let Some(g) = screen(grip) else { continue };
                        // Distance to the square's outline (0 inside it).
                        let d = ((p - g).abs().max_element() - GRIP_PX).max(0.0);
                        let facing_you = (obs.eye - face).dot(u) > 0.0;
                        let h = Handle::Face { axis: a, positive };
                        consider(h, d, if facing_you { 0.0 } else { 1.5 });
                    }
                }
            }
        }
        best.map(|(h, _)| h)
    }

    /// A point on `handle` that grabs it (its hit test says so), for tests, demos and scripts;
    /// `None` if it can't be grabbed from this view.
    pub fn grab_point(
        &self,
        handle: Handle,
        obs: &CameraObservation,
        vp: &Viewport,
    ) -> Option<Vec3> {
        let (c, l) = (self.pose.origin, self.length);
        let candidates: Vec<Vec3> = match (self.tool, handle) {
            (_, Handle::Center) => vec![c],
            (Tool::Rotate, Handle::Axis(a)) => {
                // Nearest the viewer first: the most natural place to take hold.
                let mut pts = self.ring_points(a);
                let toward = self.toward_viewer(obs);
                pts.sort_by(|p, q| (*q - c).dot(toward).total_cmp(&(*p - c).dot(toward)));
                pts
            }
            (_, Handle::Axis(a)) => [0.6, 0.5, 0.7, 0.4, 0.85]
                .iter()
                .map(|t| self.axis_point(a, t * l))
                .collect(),
            (_, Handle::Plane(n)) => {
                let q = self.plane_corners(n);
                let mid = (q[0] + q[1] + q[2] + q[3]) * 0.25;
                vec![mid, (mid + q[0]) * 0.5, (mid + q[2]) * 0.5]
            }
            (_, Handle::Face { axis, positive }) => vec![self.grip(axis, positive, obs, vp).1],
        };
        candidates.into_iter().find(|p| {
            obs.project_to_screen(*p, vp)
                .is_some_and(|(x, y)| self.hit_test(obs, vp, x, y) == Some(handle))
        })
    }

    /// Where to drag [`Self::grab_point`] to for a change of `along`: meters along an arrow,
    /// face or the screen's right (center), meters along both axes of a plane square, or
    /// radians around a ring.
    pub fn drag_point(
        &self,
        handle: Handle,
        obs: &CameraObservation,
        vp: &Viewport,
        along: f64,
    ) -> Option<Vec3> {
        let g = self.grab_point(handle, obs, vp)?;
        let c = self.pose.origin;
        Some(match (self.tool, handle) {
            (Tool::Rotate, Handle::Axis(a)) => {
                c + DQuat::from_axis_angle(a.unit(), along) * (g - c)
            }
            (_, Handle::Axis(a)) => g + self.axis_dir(a) * along,
            (_, Handle::Plane(n)) => {
                let (u, v) = n.others();
                g + (u.unit() + v.unit()) * along
            }
            (_, Handle::Face { axis, positive }) => g + self.face_dir(axis, positive) * along,
            (_, Handle::Center) => g + obs.right * along,
        })
    }

    /// The pose produced by dragging `handle` from screen point `from` to `to`, starting from
    /// [`Manipulator::pose`]. For Scale, `Axis(a)` means the positive face of `a`. `snap` rounds to [`MOVE_SNAP`] / [`ROTATE_SNAP`] / [`SIZE_SNAP`].
    #[expect(
        clippy::match_same_arms,
        reason = "each no-op arm is a different unsupported tool and handle pair, kept in order"
    )]
    pub fn drag(
        &self,
        handle: Handle,
        obs: &CameraObservation,
        vp: &Viewport,
        from: (f64, f64),
        to: (f64, f64),
        snapping: bool,
    ) -> Pose {
        let start = self.pose;
        let c = start.origin;
        let ray = |p: (f64, f64)| obs.screen_ray(p.0, p.1, vp);
        match (self.tool, handle) {
            (Tool::Move, Handle::Axis(a)) => {
                let u = self.axis_dir(a);
                match (line_param(c, u, &ray(from)), line_param(c, u, &ray(to))) {
                    (Some(t0), Some(t1)) => Pose {
                        origin: c + u * snap(t1 - t0, MOVE_SNAP, snapping),
                        ..start
                    },
                    _ => start,
                }
            }
            (Tool::Move, Handle::Center) => {
                match (
                    plane_hit(c, obs.forward, &ray(from)),
                    plane_hit(c, obs.forward, &ray(to)),
                ) {
                    (Some(p0), Some(p1)) => {
                        let d = (p1 - p0).to_array().map(|v| snap(v, MOVE_SNAP, snapping));
                        Pose {
                            origin: c + Vec3::from(d),
                            ..start
                        }
                    }
                    _ => start,
                }
            }
            (Tool::Move, Handle::Plane(a)) => {
                let n = a.unit();
                match (plane_hit(c, n, &ray(from)), plane_hit(c, n, &ray(to))) {
                    (Some(p0), Some(p1)) => {
                        let d = Freedom::Plane(n).constrain(p1 - p0);
                        let d = if snapping {
                            Freedom::Plane(n).round(d)
                        } else {
                            d
                        };
                        Pose {
                            origin: c + d,
                            ..start
                        }
                    }
                    _ => start,
                }
            }
            (_, Handle::Plane(_)) => start,
            (Tool::Rotate, Handle::Axis(a)) => {
                let u = a.unit();
                let angle = snap(
                    self.rotation_angle(u, obs, vp, from, to),
                    ROTATE_SNAP,
                    snapping,
                );
                Pose {
                    rotation: (DQuat::from_axis_angle(u, angle) * start.rotation).normalize(),
                    ..start
                }
            }
            (Tool::Rotate, Handle::Center) => start,
            (Tool::Scale, Handle::Axis(axis) | Handle::Face { axis, .. }) => {
                let positive = !matches!(
                    handle,
                    Handle::Face {
                        positive: false,
                        ..
                    }
                );
                let u = self.face_dir(axis, positive);
                match (line_param(c, u, &ray(from)), line_param(c, u, &ray(to))) {
                    (Some(t0), Some(t1)) => {
                        let i = axis.index();
                        let size =
                            snap(start.size[i] + (t1 - t0), SIZE_SNAP, snapping).max(MIN_SIZE);
                        stretch(start, axis, positive, size)
                    }
                    _ => start,
                }
            }
            (_, Handle::Face { .. }) => start,
            // One dimension at a time: no uniform scaling.
            (Tool::Scale, Handle::Center) => start,
        }
    }

    /// Signed rotation about `u` (through the center) implied by dragging `from` → `to`.
    fn rotation_angle(
        &self,
        u: Vec3,
        obs: &CameraObservation,
        vp: &Viewport,
        from: (f64, f64),
        to: (f64, f64),
    ) -> f64 {
        let c = self.pose.origin;
        let (r0, r1) = (
            obs.screen_ray(from.0, from.1, vp),
            obs.screen_ray(to.0, to.1, vp),
        );
        // Precise: intersect both rays with the ring's plane and measure the angle between.
        let facing = r0.dir.dot(u).abs() > 0.2 && r1.dir.dot(u).abs() > 0.2;
        if let (true, Some(p0), Some(p1)) = (facing, plane_hit(c, u, &r0), plane_hit(c, u, &r1)) {
            let (v0, v1) = (p0 - c, p1 - c);
            if v0.length() > 1e-9 && v1.length() > 1e-9 {
                return u.dot(v0.cross(v1)).atan2(v0.dot(v1));
            }
        }
        // Grazing view of the ring: use the screen-space angle around the projected center,
        // signed by how a small positive rotation appears on screen.
        let screen = |p: Vec3| obs.project_to_screen(p, vp).map(|(x, y)| DVec2::new(x, y));
        let Some(cs) = screen(c) else { return 0.0 };
        let ang = |p: DVec2| (p.y - cs.y).atan2(p.x - cs.x);
        let d = wrap_angle(ang(DVec2::from(to)) - ang(DVec2::from(from)));
        let b = perpendicular(u) * self.length;
        let sign = match (
            screen(c + b),
            screen(c + DQuat::from_axis_angle(u, 0.1) * b),
        ) {
            (Some(p), Some(q)) => wrap_angle(ang(q) - ang(p)).signum(),
            _ => 1.0,
        };
        d * sign
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{CameraCommand, CameraModel, TurntableCamera};
    use crate::sketch::{FlatTri, Sketch};

    fn camera_at(eye: Vec3) -> (CameraObservation, Viewport) {
        let m = TurntableCamera::default();
        let vp = Viewport::new(1200.0, 800.0);
        let s = m
            .apply(
                &m.initial(),
                &CameraCommand::LookAt {
                    eye,
                    target: Vec3::new(1.0, 2.0, 1.5),
                },
                &vp,
            )
            .unwrap();
        (m.observe(&s, &vp), vp)
    }

    fn camera() -> (CameraObservation, Viewport) {
        camera_at(Vec3::new(14.0, -18.0, 11.0))
    }

    fn pose() -> Pose {
        Pose {
            origin: Vec3::new(1.0, 2.0, 1.5),
            rotation: DQuat::from_rotation_z(0.3),
            size: Vec3::new(2.0, 1.0, 3.0),
        }
    }

    fn px(obs: &CameraObservation, vp: &Viewport, p: Vec3) -> (f64, f64) {
        obs.project_to_screen(p, vp).unwrap()
    }

    fn handles(tool: Tool) -> Vec<Handle> {
        match tool {
            Tool::Move => Axis::ALL
                .iter()
                .flat_map(|&a| [Handle::Axis(a), Handle::Plane(a)])
                .chain([Handle::Center])
                .collect(),
            Tool::Rotate => Axis::ALL.iter().map(|&a| Handle::Axis(a)).collect(),
            Tool::Scale => Axis::ALL
                .iter()
                .flat_map(|&axis| [true, false].map(|positive| Handle::Face { axis, positive }))
                .collect(),
        }
    }

    /// Both layers of a drawing.
    fn draw(m: &Manipulator, focus: Focus) -> Vec<FlatTri> {
        let (obs, vp) = camera();
        let mut pen = Inked::new(&obs, &vp);
        m.sketch(focus, &mut pen);
        pen.layers().concat()
    }

    /// Screen area (px²) of the triangles drawn exactly in `rgb` at full opacity.
    fn area(tris: &[FlatTri], rgb: [f32; 3]) -> f64 {
        let (obs, vp) = camera();
        tris.iter()
            .filter(|t| t.color == rgba(rgb, 1.0))
            .map(|t| {
                let [a, b, c] = t.vertices.map(|v| DVec2::from(px(&obs, &vp, v)));
                (b - a).perp_dot(c - a).abs() * 0.5
            })
            .sum()
    }

    #[test]
    fn move_along_axis_is_exact() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        let c = m.pose.origin;
        let from = px(&obs, &vp, c + Vec3::X * (0.6 * m.length));
        let to = px(&obs, &vp, c + Vec3::X * (0.6 * m.length + 2.5));
        let p = m.drag(Handle::Axis(Axis::X), &obs, &vp, from, to, false);
        assert!(
            (p.origin - (c + Vec3::X * 2.5)).length() < 1e-6,
            "{:?}",
            p.origin
        );
        assert_eq!((p.rotation, p.size), (m.pose.rotation, m.pose.size));
        let snapped = m.drag(
            Handle::Axis(Axis::X),
            &obs,
            &vp,
            from,
            px(&obs, &vp, c + Vec3::X * (0.6 * m.length + 1.234)),
            true,
        );
        assert!((snapped.origin.x - (c.x + 1.2)).abs() < 1e-9);
    }

    #[test]
    fn move_center_stays_in_view_plane() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        let c0 = px(&obs, &vp, m.pose.origin);
        let p = m.drag(
            Handle::Center,
            &obs,
            &vp,
            c0,
            (c0.0 + 40.0, c0.1 - 25.0),
            false,
        );
        assert!((p.origin - m.pose.origin).dot(obs.forward).abs() < 1e-9);
        let moved = px(&obs, &vp, p.origin);
        assert!((moved.0 - (c0.0 + 40.0)).abs() < 1e-6 && (moved.1 - (c0.1 - 25.0)).abs() < 1e-6);
    }

    #[test]
    fn rotate_ring_drag_gives_the_swept_angle() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Rotate, pose(), &obs, &vp);
        let (c, r) = (m.pose.origin, m.length);
        let b = perpendicular(Vec3::Z) * r;
        let from = px(&obs, &vp, c + b);
        let to = px(&obs, &vp, c + DQuat::from_rotation_z(0.5) * b);
        let p = m.drag(Handle::Axis(Axis::Z), &obs, &vp, from, to, false);
        let expected = (DQuat::from_rotation_z(0.5) * m.pose.rotation).normalize();
        assert!(p.rotation.angle_between(expected) < 1e-6);
        assert_eq!(
            p.origin, m.pose.origin,
            "rotation is about the entity center"
        );
        assert!((m.rotation_delta(Axis::Z, &p) - 0.5).abs() < 1e-9);
        assert!(
            m.rotation_delta(Axis::X, &p).abs() < 1e-9,
            "no turn about X"
        );
        let snapped = m.drag(Handle::Axis(Axis::Z), &obs, &vp, from, to, true);
        // 0.5 rad ≈ 28.6° snaps to 30°.
        let want = (DQuat::from_rotation_z(ROTATE_SNAP * 2.0) * m.pose.rotation).normalize();
        assert!(snapped.rotation.angle_between(want) < 1e-6);
        // Where the pointer took hold of the ring, as a ring angle.
        let at = m.ring_angle(Axis::Z, &obs, &vp, from).unwrap();
        assert!(wrap_angle(at).abs() < 1e-6, "{at}");
    }

    #[test]
    fn scale_handles_move_one_face_only() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Scale, pose(), &obs, &vp);
        let u = m.axis_dir(Axis::X);
        let c = m.pose.origin;
        let l = m.length;
        // Center of the +X (s = 1) or -X (s = -1) face.
        let face = |p: &Pose, s: f64| p.origin + (p.rotation * Vec3::X) * (s * p.size.x * 0.5);
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-6;
        let pos = Handle::Face {
            axis: Axis::X,
            positive: true,
        };
        let neg = Handle::Face {
            axis: Axis::X,
            positive: false,
        };
        let from = px(&obs, &vp, c + u * (0.9 * l));
        let to = px(&obs, &vp, c + u * (0.9 * l + 1.5));
        let p = m.drag(pos, &obs, &vp, from, to, false);
        assert!((p.size.x - 3.5).abs() < 1e-6, "{:?}", p.size);
        assert_eq!(
            (p.size.y, p.size.z, p.rotation),
            (1.0, 3.0, m.pose.rotation)
        );
        assert!(
            close(face(&p, -1.0), face(&m.pose, -1.0)),
            "the far face stays put"
        );
        assert!(
            close(face(&p, 1.0), face(&m.pose, 1.0) + u * 1.5),
            "the dragged face follows"
        );
        // The other face, the other way.
        let from = px(&obs, &vp, c - u * (0.9 * l));
        let to = px(&obs, &vp, c - u * (0.9 * l + 0.5));
        let n = m.drag(neg, &obs, &vp, from, to, false);
        assert!((n.size.x - 2.5).abs() < 1e-6, "{:?}", n.size);
        assert!(close(face(&n, 1.0), face(&m.pose, 1.0)));
        // Dragging a face past the opposite one never inverts or zeroes the box, which stays
        // anchored on that face.
        let from = px(&obs, &vp, c + u * (0.9 * l));
        let past = m.drag(pos, &obs, &vp, from, px(&obs, &vp, c - u * l), false);
        assert_eq!(past.size.x, MIN_SIZE);
        assert!(close(face(&past, -1.0), face(&m.pose, -1.0)));
        // Snapping rounds the size, still from the anchored face.
        let to = px(&obs, &vp, c + u * (0.9 * l + 1.234));
        let snapped = m.drag(pos, &obs, &vp, from, to, true);
        assert!((snapped.size.x - 3.2).abs() < 1e-9);
        assert!(close(face(&snapped, -1.0), face(&m.pose, -1.0)));
    }

    #[test]
    fn hit_testing_finds_handles() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        let c = m.pose.origin;
        let (x, y) = px(&obs, &vp, c + Vec3::Y * (0.7 * m.length));
        assert_eq!(m.hit_test(&obs, &vp, x, y), Some(Handle::Axis(Axis::Y)));
        let (x, y) = px(&obs, &vp, c);
        assert_eq!(m.hit_test(&obs, &vp, x, y), Some(Handle::Center));
        assert_eq!(m.hit_test(&obs, &vp, x + 300.0, y + 300.0), None);
        // Scale has no center handle (one dimension at a time); its grips sit just outside
        // the middle of each face.
        let scale = Manipulator {
            tool: Tool::Scale,
            ..m
        };
        assert_eq!(scale.hit_test(&obs, &vp, x, y), None);
        for positive in [true, false] {
            let (face, grip) = scale.grip(Axis::Z, positive, &obs, &vp);
            let want = Handle::Face {
                axis: Axis::Z,
                positive,
            };
            assert!(
                (face - (c + scale.face_dir(Axis::Z, positive) * 1.5)).length() < 1e-9,
                "on the face"
            );
            let (gx, gy) = px(&obs, &vp, grip);
            assert_eq!(scale.hit_test(&obs, &vp, gx, gy), Some(want));
            assert_eq!(
                scale.hit_test(&obs, &vp, gx + GRIP_PX + 2.0, gy),
                Some(want),
                "a little outside the square still grabs it"
            );
        }
        assert_eq!(
            scale.drag(
                Handle::Center,
                &obs,
                &vp,
                (x, y),
                (x + 80.0, y + 40.0),
                false
            ),
            m.pose,
            "dragging the center never scales"
        );
        let r = Manipulator {
            tool: Tool::Rotate,
            ..m
        };
        // 45° around the Z ring: away from where the rings cross each other.
        let on_z_ring =
            DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4) * perpendicular(Vec3::Z) * r.length;
        let (x, y) = px(&obs, &vp, c + on_z_ring);
        assert_eq!(r.hit_test(&obs, &vp, x, y), Some(Handle::Axis(Axis::Z)));
    }

    #[test]
    fn every_handle_can_be_grabbed_and_dragged_exactly() {
        let (obs, vp) = camera();
        for tool in Tool::ALL {
            let m = Manipulator::new(tool, pose(), &obs, &vp);
            for h in handles(tool) {
                let grab = m.grab_point(h, &obs, &vp);
                let to = m.drag_point(h, &obs, &vp, 0.4);
                let (Some(grab), Some(to)) = (grab, to) else {
                    panic!("{tool:?} {h:?} can't be grabbed");
                };
                let (from, to) = (px(&obs, &vp, grab), px(&obs, &vp, to));
                let p = m.drag(h, &obs, &vp, from, to, false);
                let moved = p.origin - m.pose.origin;
                let ok = match (tool, h) {
                    (Tool::Move, Handle::Axis(a)) => (moved - a.unit() * 0.4).length() < 1e-6,
                    (Tool::Move, Handle::Plane(n)) => {
                        let (u, v) = n.others();
                        (moved - (u.unit() + v.unit()) * 0.4).length() < 1e-6
                    }
                    (Tool::Move, Handle::Center) => (moved - obs.right * 0.4).length() < 1e-6,
                    (Tool::Rotate, Handle::Axis(a)) => (m.rotation_delta(a, &p) - 0.4).abs() < 1e-6,
                    (Tool::Scale, Handle::Face { axis, .. }) => {
                        (p.size[axis.index()] - m.pose.size[axis.index()] - 0.4).abs() < 1e-6
                    }
                    _ => false,
                };
                assert!(ok, "{tool:?} {h:?}: {p:?}");
            }
        }
    }

    #[test]
    fn handles_pointing_at_the_viewer_fade_out_and_cannot_be_grabbed() {
        // Looking (almost) straight down.
        let (obs, vp) = camera_at(Vec3::new(1.0, 2.0, 40.0));
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        assert!(m.facing_alpha(Vec3::Z, &obs) < 1e-3);
        assert!(m.facing_alpha(Vec3::X, &obs) > 0.999);
        assert_eq!(m.grab_point(Handle::Axis(Axis::Z), &obs, &vp), None);
        assert!(m.grab_point(Handle::Axis(Axis::X), &obs, &vp).is_some());
        // The squares seen edge-on go too; the one facing up stays.
        assert!(m.plane_quad(Axis::X, &obs).is_none());
        assert!(m.plane_quad(Axis::Z, &obs).is_some());
        let s = Manipulator {
            tool: Tool::Scale,
            ..m
        };
        let top = Handle::Face {
            axis: Axis::Z,
            positive: true,
        };
        assert_eq!(s.grab_point(top, &obs, &vp), None);
        // Partly turned: faded, still drawn.
        let (obs, _) = camera();
        let a = m.facing_alpha(
            (m.toward_viewer(&obs) * 0.96 + Vec3::X * 0.28).normalize(),
            &obs,
        );
        assert!(a > 0.0 && a < 1.0, "{a}");
    }

    #[test]
    fn hover_makes_a_handle_heavier_in_its_own_color() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        let (x, y, z) = (Axis::X.color(), Axis::Y.color(), Axis::Z.color());
        let idle = draw(&m, Focus::Idle);
        let hover = draw(&m, Focus::Hover(Handle::Axis(Axis::X)));
        assert!(
            area(&hover, x) > area(&idle, x) * 1.3,
            "the X arrow got heavier"
        );
        assert!(
            (area(&hover, y) - area(&idle, y)).abs() < 1e-6,
            "Y is untouched"
        );
        assert!(
            idle.iter().any(|t| t.color[..3] == PAPER),
            "marks have a paper halo"
        );
        // While dragging, only the held handle remains.
        let held = draw(&m, Focus::Drag(Handle::Axis(Axis::X)));
        assert!(area(&held, x) > 0.0);
        assert_eq!((area(&held, y), area(&held, z)), (0.0, 0.0));
        for tool in [Tool::Rotate, Tool::Scale] {
            let m = Manipulator { tool, ..m };
            let h = handles(tool)[0];
            let held = draw(&m, Focus::Drag(h));
            assert!(area(&held, x) > 0.0, "{tool:?}");
            assert_eq!((area(&held, y), area(&held, z)), (0.0, 0.0), "{tool:?}");
            let idle = draw(&m, Focus::Idle);
            assert!(area(&idle, y) > 0.0 && area(&idle, z) > 0.0, "{tool:?}");
        }
    }

    #[test]
    fn far_halves_of_rings_are_hairlines() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Rotate, pose(), &obs, &vp);
        let mut pen = Inked::new(&obs, &vp);
        m.sketch(Focus::Idle, &mut pen);
        let opacities: Vec<f32> = pen
            .ink
            .tris
            .iter()
            .filter(|t| t.color[..3] == Axis::X.color())
            .map(|t| t.color[3])
            .collect();
        let (lo, hi) = opacities
            .iter()
            .fold((1.0f32, 0.0f32), |(lo, hi), a| (lo.min(*a), hi.max(*a)));
        assert!(hi > 0.99 && lo < 0.4, "near {hi}, far {lo}");
    }

    #[test]
    fn dragging_shows_where_it_started_and_what_it_swept() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Rotate, pose(), &obs, &vp);
        let h = Handle::Axis(Axis::Z);
        let from = px(&obs, &vp, m.grab_point(h, &obs, &vp).unwrap());
        let to = px(&obs, &vp, m.drag_point(h, &obs, &vp, 0.5).unwrap());
        let now = m.drag(h, &obs, &vp, from, to, false);
        let mut pen = Inked::new(&obs, &vp);
        m.sketch_drag(h, &now, from, &mut pen);
        let wedge = rgba(Axis::Z.color(), 0.16);
        let tris = pen.layers().concat();
        let swept: Vec<&FlatTri> = tris.iter().filter(|t| t.color == wedge).collect();
        assert!(swept.len() >= 8, "a wedge of {} tris", swept.len());
        // The wedge spans the swept angle about the center.
        let angle = |p: Vec3| m.ring_angle(Axis::Z, &obs, &vp, px(&obs, &vp, p)).unwrap();
        let start = m.ring_angle(Axis::Z, &obs, &vp, from).unwrap();
        let far = swept
            .iter()
            .map(|t| wrap_angle(angle(t.vertices[2]) - start))
            .fold(0.0, f64::max);
        assert!((far - 0.5).abs() < 1e-6, "{far}");
        assert!(
            tris.iter().any(|t| t.color == rgba(INK, 0.45)),
            "a dashed ghost of the start pose"
        );
        // Plain sketches draw nothing extra.
        let mut s = Sketch::new(&obs, &vp);
        s.dashed(
            m.pose.origin,
            m.pose.origin + Vec3::X * 3.0,
            1.0,
            (5.0, 4.0),
            [0.0; 4],
        );
        assert!(s.tris.len() > 4, "dashes");
    }

    #[test]
    fn plane_handles_drag_within_their_plane() {
        let (obs, vp) = camera();
        let m = Manipulator::new(Tool::Move, pose(), &obs, &vp);
        let c = m.pose.origin;
        let mid = (PLANE_SPAN.0 + PLANE_SPAN.1) * 0.5 * m.length;
        let (x, y) = px(&obs, &vp, c + (Vec3::X + Vec3::Y) * mid);
        assert_eq!(m.hit_test(&obs, &vp, x, y), Some(Handle::Plane(Axis::Z)));
        let from = (x, y);
        let to = px(
            &obs,
            &vp,
            c + (Vec3::X + Vec3::Y) * mid + Vec3::new(1.5, -0.75, 0.0),
        );
        let p = m.drag(Handle::Plane(Axis::Z), &obs, &vp, from, to, false);
        assert!(
            (p.origin - (c + Vec3::new(1.5, -0.75, 0.0))).length() < 1e-6,
            "{:?}",
            p.origin - c
        );
        assert_eq!(
            m.freedom(Handle::Plane(Axis::Z)),
            Some(Freedom::Plane(Vec3::Z))
        );
        assert_eq!(
            Manipulator {
                tool: Tool::Scale,
                ..m
            }
            .freedom(Handle::Center),
            None
        );
    }
}
