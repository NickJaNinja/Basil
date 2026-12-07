//! REN invariants: render-level contract for any `Renderer` backend, run headless against the
//! wgpu backend (Metal/Vulkan/DX12 natively; Mesa lavapipe in CI).
//!
//! Without a GPU adapter the tests skip with a message. Set `BASIL_REQUIRE_GPU=1` (as CI
//! does) to turn a missing adapter into a failure. Images are written to `tests/output/`
//! for inspection.

#![cfg(not(target_arch = "wasm32"))]
#![expect(
    clippy::panic,
    clippy::print_stderr,
    clippy::unwrap_used,
    reason = "test helpers: a panic is a failed test"
)]

use basil_core::sketch::FlatTri;
use basil_core::{CameraCommand, Command, Engine, Entity, EntityId, Lifespan, Timestamp};
use basil_render::{
    ANNOTATION_COLOR, AnnotationLine, ColorBy, FrameData, FrameOptions, HIGHLIGHT_COLOR,
    OverlayBox, PixelLayout, Renderer, ViewMode, WgpuRenderer,
};
use glam::DVec3;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard};

const W: u32 = 320;
const H: u32 = 200;
const BG: [f32; 3] = basil_render::PAPER_COLOR;

/// One test on the GPU at a time. Cargo runs tests on parallel threads, each with its own
/// device, and the Vulkan loader in Ubuntu 26.04 (1.4.341, as on CI's runner) segfaults in
/// `vkSetDebugUtilsObjectNameEXT` when several threads create and use devices at once (1.3.275
/// doesn't). The tests take a few seconds in a row; the app only ever has one renderer.
static GPU: Mutex<()> = Mutex::new(());

/// A renderer that holds [`GPU`] for as long as it lives.
struct Gpu {
    // Fields drop in order: the device goes before the lock is released.
    renderer: WgpuRenderer,
    _lock: MutexGuard<'static, ()>,
}

impl Deref for Gpu {
    type Target = WgpuRenderer;
    fn deref(&self) -> &WgpuRenderer {
        &self.renderer
    }
}

impl DerefMut for Gpu {
    fn deref_mut(&mut self) -> &mut WgpuRenderer {
        &mut self.renderer
    }
}

fn renderer(w: u32, h: u32) -> Option<Gpu> {
    // A failed test poisons the lock; the GPU is still fine for the next one.
    let lock = GPU.lock().unwrap_or_else(|e| e.into_inner());
    match pollster::block_on(WgpuRenderer::offscreen(w, h)) {
        Ok(renderer) => Some(Gpu {
            renderer,
            _lock: lock,
        }),
        Err(e) if std::env::var_os("BASIL_REQUIRE_GPU").is_none() => {
            eprintln!(
                "SKIPPED: no GPU adapter available ({e}). Set BASIL_REQUIRE_GPU=1 to fail instead."
            );
            None
        }
        Err(e) => panic!("GPU required but unavailable: {e}"),
    }
}

fn entity(id: u32, origin: DVec3, size: DVec3, color: [f32; 3], lifespan: Lifespan) -> Entity {
    Entity {
        lifespan,
        ..Entity::boxed(id, format!("e{id}"), origin, size, color)
    }
}

/// A small reference scene, shifted by `offset`.
fn scene(offset: DVec3) -> Vec<Entity> {
    vec![
        entity(
            1,
            offset + DVec3::new(0.0, 0.0, 2.0),
            DVec3::new(4.0, 4.0, 4.0),
            [0.85, 0.25, 0.2],
            Lifespan::ALWAYS,
        ),
        entity(
            2,
            offset + DVec3::new(8.0, 3.0, 1.5),
            DVec3::new(3.0, 6.0, 3.0),
            [0.25, 0.55, 0.85],
            Lifespan::ALWAYS,
        ),
        entity(
            3,
            offset + DVec3::new(-6.0, 6.0, 4.0),
            DVec3::new(2.0, 2.0, 8.0),
            [0.9, 0.75, 0.3],
            Lifespan::ALWAYS,
        ),
    ]
}

fn engine(offset: DVec3, entities: Vec<Entity>) -> Engine {
    let mut e = Engine::new();
    let cmds = [
        Command::SetViewport {
            width: W as f64,
            height: H as f64,
        },
        Command::Camera {
            command: CameraCommand::LookAt {
                eye: offset + DVec3::new(18.0, -24.0, 14.0),
                target: offset + DVec3::new(0.0, 0.0, 2.0),
            },
        },
        Command::UpsertEntities { entities },
    ];
    for c in &cmds {
        e.dispatch(c).unwrap();
    }
    e
}

fn draw(r: &mut WgpuRenderer, engine: &Engine, grid: bool) -> Vec<u8> {
    draw_mode(r, engine, ViewMode::Inspect, grid)
}

fn draw_mode(r: &mut WgpuRenderer, engine: &Engine, mode: ViewMode, grid: bool) -> Vec<u8> {
    let opts = FrameOptions {
        mode,
        show_grid: grid,
        background: BG,
        ..FrameOptions::default()
    };
    draw_with(r, engine, &opts)
}

fn draw_with(r: &mut WgpuRenderer, engine: &Engine, opts: &FrameOptions) -> Vec<u8> {
    r.render(&FrameData::from_engine(engine, opts)).unwrap();
    r.read_pixels().unwrap()
}

fn luminance(p: [u8; 3]) -> f32 {
    0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
}

fn pixel(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

fn bg8() -> [u8; 3] {
    BG.map(|c| (c * 255.0).round() as u8)
}

fn diff(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()
}

fn save(name: &str, img: &[u8], w: u32, h: u32) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/output");
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

#[test]
fn ren_001_empty_frame_is_blank_paper() {
    let Some(mut r) = renderer(W, H) else { return };
    for mode in ViewMode::ALL {
        let img = draw_mode(&mut r, &engine(DVec3::ZERO, vec![]), mode, false);
        save(&format!("ren_001_{mode:?}"), &img, W, H);
        let mut sum = [0u64; 3];
        for y in 0..H {
            for x in 0..W {
                let p = pixel(&img, W, x, y);
                assert!(
                    diff(p, bg8()) <= 12,
                    "{mode:?}: pixel ({x},{y}) = {p:?} is not paper {:?}",
                    bg8()
                );
                for i in 0..3 {
                    sum[i] += p[i] as u64;
                }
            }
        }
        let mean = sum.map(|v| (v / (W * H) as u64) as u8);
        assert!(
            diff(mean, bg8()) <= 2,
            "{mode:?}: the grain averages to {mean:?}, not the paper color {:?}",
            bg8()
        );
    }
}

#[test]
fn ren_002_entity_at_pivot_covers_center() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    let img = draw(&mut r, &e, true);
    save("ren_002_reference_scene", &img, W, H);
    let c = pixel(&img, W, W / 2, H / 2);
    assert!(
        diff(c, bg8()) > 40,
        "center pixel {c:?} looks like background"
    );
    assert!(
        c[0] > c[1] && c[0] > c[2],
        "center pixel {c:?} should be the red box"
    );
    // Lit rendering agrees on projection too (the red box faces the camera at the center).
    let lit = draw_mode(&mut r, &e, ViewMode::Render, false);
    save("ren_002_render_mode", &lit, W, H);
    let c = pixel(&lit, W, W / 2, H / 2);
    assert!(
        c[0] > c[1] && c[0] > c[2],
        "render mode: center pixel {c:?} should be the red box"
    );
}

#[test]
fn ren_003_translation_invariant() {
    let Some(mut r) = renderer(W, H) else { return };
    for mode in ViewMode::ALL {
        // Full 3D survey-scale offset. (Render mode has a ground plane at world z = 0, so its
        // offsets stay in the plane.)
        let near = DVec3::new(0.0, 0.0, 0.0);
        let far = match mode {
            ViewMode::Render => DVec3::new(5.0e6, -5.0e6, 0.0),
            _ => DVec3::new(5.0e6, -5.0e6, 1.0e3),
        };
        let a = draw_mode(&mut r, &engine(near, scene(near)), mode, false);
        let b = draw_mode(&mut r, &engine(far, scene(far)), mode, false);
        save(&format!("ren_003_far_{mode:?}"), &b, W, H);
        assert_images_match(&a, &b, &format!("{mode:?}: scene at 5e6 m offset"));
    }
    // With the ground grid: offsets along the plane, away from the world axes.
    let near = DVec3::new(2000.0, 3000.0, 0.0);
    let far = near + DVec3::new(5.0e6, 5.0e6, 0.0);
    let a = draw(&mut r, &engine(near, scene(near)), true);
    let b = draw(&mut r, &engine(far, scene(far)), true);
    save("ren_003_grid_far", &b, W, H);
    assert_images_match(&a, &b, "grid + boxes at 5e6 m offset");
}

fn assert_images_match(a: &[u8], b: &[u8], what: &str) {
    assert_eq!(a.len(), b.len());
    let bad = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 2))
        .count();
    let total = a.len() / 4;
    assert!(
        bad * 1000 <= total,
        "{what}: {bad} of {total} pixels differ by more than 2 levels"
    );
}

fn scheduled_box() -> Vec<Entity> {
    vec![entity(
        1,
        DVec3::new(0.0, 0.0, 2.0),
        DVec3::splat(4.0),
        [0.85, 0.25, 0.2],
        Lifespan::between(Timestamp(100), Timestamp(200)),
    )]
}

#[test]
fn ren_004_lifespan_respected() {
    // In wireframe and render modes, an entity outside its lifespan leaves no trace: the frame
    // is identical to one without the entity. (Inspect mode ghosts it instead: REN-009.)
    let Some(mut r) = renderer(W, H) else { return };
    let mut e = engine(DVec3::ZERO, scheduled_box());
    let mut empty = engine(DVec3::ZERO, vec![]);
    for mode in [ViewMode::Wireframe, ViewMode::Render] {
        for (t, present) in [(50, false), (100, true), (150, true), (200, false)] {
            for x in [&mut e, &mut empty] {
                x.dispatch(&Command::SetTime { time: Timestamp(t) })
                    .unwrap();
            }
            let with = draw_mode(&mut r, &e, mode, false);
            let without = draw_mode(&mut r, &empty, mode, false);
            let differs = with
                .chunks(4)
                .zip(without.chunks(4))
                .any(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 2));
            assert_eq!(differs, present, "{mode:?}, t = {t}");
        }
    }
}

#[test]
fn ren_005_resize_any_size() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    for (w, h) in [(1, 1), (3, 7), (257, 129), (1920, 1080), (W, H)] {
        r.resize(w, h);
        assert_eq!(r.size(), (w, h));
        let img = draw(&mut r, &e, true);
        assert_eq!(img.len(), (w * h * 4) as usize, "readback size for {w}x{h}");
    }
}

#[test]
fn ren_006_highlight_changes_only_that_entity() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    let plain = draw(&mut r, &e, false);
    let opts = FrameOptions {
        show_grid: false,
        background: BG,
        highlight: Some(EntityId(1)), // the red box at the center
        ..FrameOptions::default()
    };
    r.render(&FrameData::from_engine(&e, &opts)).unwrap();
    let lit = r.read_pixels().unwrap();
    save("ren_006_highlight", &lit, W, H);
    let (a, b) = (pixel(&plain, W, W / 2, H / 2), pixel(&lit, W, W / 2, H / 2));
    let magenta =
        b[0] as i32 > b[1] as i32 + 60 && b[2] as i32 > b[1] as i32 + 40 && diff(a, b) > 40;
    assert!(
        magenta,
        "center {a:?} -> {b:?}: expected the highlight color {HIGHLIGHT_COLOR:?}"
    );
    // Pixels of other entities and the background are untouched.
    let far = [(5, 5), (W - 5, 5), (W - 40, H / 2 + 20)];
    for (x, y) in far {
        assert_eq!(
            pixel(&plain, W, x, y),
            pixel(&lit, W, x, y),
            "pixel ({x},{y}) changed"
        );
    }
}

#[test]
fn ren_007_wireframe_draws_edges_not_faces() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    let img = draw_mode(&mut r, &e, ViewMode::Wireframe, false);
    save("ren_007_wireframe", &img, W, H);
    let empty = draw_mode(
        &mut r,
        &engine(DVec3::ZERO, vec![]),
        ViewMode::Wireframe,
        false,
    );
    // The center lies inside the red box's front face: the paper shows through, untouched.
    let c = pixel(&img, W, W / 2, H / 2);
    let paper = pixel(&empty, W, W / 2, H / 2);
    assert!(
        diff(c, paper) <= 2,
        "face interior {c:?} should be the paper behind it {paper:?}"
    );
    let drawn = img
        .chunks(4)
        .filter(|p| diff([p[0], p[1], p[2]], bg8()) > 20)
        .count();
    let total = (W * H) as usize;
    assert!(
        drawn > 200 && drawn < total / 8,
        "{drawn} edge pixels of {total}"
    );
}

#[test]
fn ren_008_wireframe_fill_colors_by_property() {
    let Some(mut r) = renderer(W, H) else { return };
    let mut entities = scene(DVec3::ZERO);
    entities[0].properties.insert(
        "system".into(),
        basil_core::PropertyValue::text("Domestic cold water"),
    );
    let e = engine(DVec3::ZERO, entities);
    let opts = FrameOptions {
        mode: ViewMode::Wireframe,
        show_grid: false,
        background: BG,
        color_by: Some(ColorBy::systems()),
        ..FrameOptions::default()
    };
    let img = draw_with(&mut r, &e, &opts);
    save("ren_008_wire_fill", &img, W, H);
    let c = pixel(&img, W, W / 2, H / 2);
    // Cold water is blue in the systems palette.
    assert!(
        c[2] > c[0] + 20 && c[2] > c[1] && diff(c, bg8()) > 15,
        "center {c:?} should be a translucent blue fill"
    );
}

#[test]
fn ren_009_inspect_ghosts_inactive_entities() {
    let Some(mut r) = renderer(W, H) else { return };
    let mut e = engine(DVec3::ZERO, scheduled_box());
    e.dispatch(&Command::SetTime {
        time: Timestamp(150),
    })
    .unwrap();
    let solid = pixel(&draw(&mut r, &e, false), W, W / 2, H / 2);
    e.dispatch(&Command::SetTime {
        time: Timestamp(50),
    })
    .unwrap();
    let img = draw(&mut r, &e, false);
    save("ren_009_ghost", &img, W, H);
    let ghost = pixel(&img, W, W / 2, H / 2);
    let (dg, ds) = (diff(ghost, bg8()), diff(solid, bg8()));
    assert!(
        dg > 3 && dg < ds / 2,
        "ghost {ghost:?} should be faint: background {:?}, solid {solid:?}",
        bg8()
    );
}

#[test]
fn ren_010_render_mode_casts_sun_shadows() {
    let Some(mut r) = renderer(W, H) else { return };
    let tower = || {
        vec![entity(
            1,
            DVec3::new(0.0, 0.0, 10.0),
            DVec3::new(2.0, 2.0, 20.0),
            [0.7, 0.7, 0.7],
            Lifespan::ALWAYS,
        )]
    };
    // The sun is south-west, so the tower's shadow falls north-east.
    let ground = DVec3::new(5.0, 6.0, 0.0);
    let look = |e: &mut Engine| {
        e.dispatch(&Command::Camera {
            command: CameraCommand::LookAt {
                eye: DVec3::new(30.0, -30.0, 25.0),
                target: ground,
            },
        })
        .unwrap();
    };
    let mut with = engine(DVec3::ZERO, tower());
    let mut without = engine(DVec3::ZERO, vec![]);
    look(&mut with);
    look(&mut without);
    let a = draw_mode(&mut r, &with, ViewMode::Render, false);
    let b = draw_mode(&mut r, &without, ViewMode::Render, false);
    save("ren_010_shadow", &a, W, H);
    // The look-at target is at the screen center. Average a patch: shadows are hatched.
    let patch = |img: &[u8]| {
        let mut sum = 0.0;
        for y in H / 2 - 4..=H / 2 + 4 {
            for x in W / 2 - 4..=W / 2 + 4 {
                sum += luminance(pixel(img, W, x, y));
            }
        }
        sum / 81.0
    };
    let (shadowed, lit) = (patch(&a), patch(&b));
    assert!(
        shadowed + 20.0 < lit,
        "ground in shadow (luminance {shadowed:.0}) should be darker than in sun ({lit:.0})"
    );
}

#[test]
fn ren_011_rotation_is_rendered() {
    let Some(mut r) = renderer(W, H) else { return };
    // A 12 m beam seen from above: along screen x, then, rotated 90° about Z, along screen y.
    let beam = |rotation| Entity {
        rotation,
        ..entity(
            1,
            DVec3::ZERO,
            DVec3::new(12.0, 1.0, 1.0),
            [0.85, 0.25, 0.2],
            Lifespan::ALWAYS,
        )
    };
    let from_above = |e: Entity| {
        let mut x = engine(DVec3::ZERO, vec![e]);
        x.dispatch(&Command::Camera {
            command: CameraCommand::LookAt {
                eye: DVec3::new(0.0, -0.01, 40.0),
                target: DVec3::ZERO,
            },
        })
        .unwrap();
        x
    };
    let a = draw(&mut r, &from_above(beam(glam::DQuat::IDENTITY)), false);
    let b = draw(
        &mut r,
        &from_above(beam(glam::DQuat::from_rotation_z(
            std::f64::consts::FRAC_PI_2,
        ))),
        false,
    );
    save("ren_011_rotated", &b, W, H);
    let drawn = |img: &[u8], x: u32, y: u32| diff(pixel(img, W, x, y), bg8()) > 30;
    // ~5.4 px per meter here: 20 px is inside the 6 m half-length, far outside the 0.5 m half-width.
    let (right, up) = ((W / 2 + 20, H / 2), (W / 2, H / 2 - 20));
    assert!(
        drawn(&a, right.0, right.1) && !drawn(&a, up.0, up.1),
        "unrotated beam should lie along screen x"
    );
    assert!(
        drawn(&b, up.0, up.1) && !drawn(&b, right.0, right.1),
        "rotated beam should lie along screen y"
    );
}

#[test]
fn ren_012_overlay_draws_on_top() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    let o = e.observe();
    // A handle hidden behind the red box (farther along the center ray) is still drawn.
    let behind = o.pivot + o.forward * 10.0;
    let green = [0.2, 0.9, 0.3];
    for mode in ViewMode::ALL {
        let opts = FrameOptions {
            mode,
            show_grid: false,
            background: BG,
            overlay: vec![OverlayBox {
                center: behind,
                size: DVec3::splat(1.5),
                rotation: glam::DQuat::IDENTITY,
                color: green,
            }],
            ..FrameOptions::default()
        };
        let img = draw_with(&mut r, &e, &opts);
        let c = pixel(&img, W, W / 2, H / 2);
        assert!(
            c[1] > c[0] + 60 && c[1] > c[2] + 60,
            "{mode:?}: center {c:?} should be the green overlay"
        );

        // Flat overlay: two squares across the center ray, both behind the box. The nearer
        // (blue) one covers the farther (green) one even though it comes first in the list.
        let square = |depth: f64, rgb: [f32; 3]| {
            let c = o.pivot + o.forward * depth;
            let (u, v) = (o.right * 0.8, o.up * 0.8);
            let q = [c - u - v, c + u - v, c + u + v, c - u + v];
            let color = [rgb[0], rgb[1], rgb[2], 1.0];
            [
                FlatTri {
                    vertices: [q[0], q[1], q[2]],
                    color,
                },
                FlatTri {
                    vertices: [q[0], q[2], q[3]],
                    color,
                },
            ]
        };
        let mut layer = square(8.0, [0.1, 0.2, 0.95]).to_vec();
        layer.extend(square(12.0, green));
        let opts = FrameOptions {
            mode,
            show_grid: false,
            background: BG,
            sketch: vec![layer],
            ..FrameOptions::default()
        };
        let img = draw_with(&mut r, &e, &opts);
        let c = pixel(&img, W, W / 2, H / 2);
        assert!(
            c[2] > c[0] + 60 && c[2] > c[1] + 60,
            "{mode:?}: center {c:?} should be the nearer, blue square"
        );
    }
}

#[test]
fn ren_013_pixel_layouts_agree() {
    let Some(mut rgba) = renderer(W, H) else {
        return;
    };
    let mut bgra = pollster::block_on(WgpuRenderer::offscreen_with_layout(
        W,
        H,
        PixelLayout::Bgra8,
    ))
    .unwrap();
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    for mode in ViewMode::ALL {
        let a = draw_mode(&mut rgba, &e, mode, true);
        let b = draw_mode(&mut bgra, &e, mode, true);
        assert_eq!(a.len(), b.len());
        let swapped: Vec<u8> = b
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect();
        let worst = a
            .iter()
            .zip(&swapped)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        // Same pipelines, same math: allow only MSAA resolve / rounding differences.
        assert!(
            worst <= 2,
            "{mode:?}: BGRA differs from RGBA by up to {worst}"
        );
    }
    // Resizing keeps the layout.
    bgra.resize(W / 2, H / 2);
    rgba.resize(W / 2, H / 2);
    let a = draw(&mut rgba, &e, false);
    let b = draw(&mut bgra, &e, false);
    assert_eq!(
        pixel(&a, W / 2, W / 4, H / 4)[0],
        pixel(&b, W / 2, W / 4, H / 4)[2]
    );
}

#[test]
fn ren_014_annotations_draw_on_top() {
    let Some(mut r) = renderer(W, H) else { return };
    let e = engine(DVec3::ZERO, scene(DVec3::ZERO));
    let o = e.observe();
    // A dimension line across the red box at the center of the frame.
    let line = AnnotationLine {
        a: o.pivot - o.right * 3.0,
        b: o.pivot + o.right * 3.0,
        color: ANNOTATION_COLOR,
        width: 3.0,
    };
    let ink = ANNOTATION_COLOR.map(|c| (c * 255.0).round() as u8);
    for mode in ViewMode::ALL {
        let opts = FrameOptions {
            mode,
            show_grid: false,
            annotations: vec![line],
            ..FrameOptions::default()
        };
        let img = draw_with(&mut r, &e, &opts);
        save(&format!("ren_014_{mode:?}"), &img, W, H);
        let c = pixel(&img, W, W / 2, H / 2);
        assert!(
            diff(c, ink) <= 24,
            "{mode:?}: center {c:?} should be the annotation ink {ink:?}"
        );
    }
}

/// Luminance drop of `img` against `base` at the darkest of the 3 pixels across a stroke.
fn ink_at(img: &[u8], base: &[u8], x: f64, y: f64, across: (i32, i32)) -> f32 {
    (-1..=1)
        .map(|k| {
            let px = (x.round() as i32 + across.0 * k).clamp(0, W as i32 - 1) as u32;
            let py = (y.round() as i32 + across.1 * k).clamp(0, H as i32 - 1) as u32;
            luminance(pixel(base, W, px, py)) - luminance(pixel(img, W, px, py))
        })
        .fold(f32::MIN, f32::max)
}

#[test]
fn ren_015_hidden_lines() {
    let Some(mut r) = renderer(W, H) else { return };
    // A wall facing the camera, and a block entirely hidden behind it.
    let wall = entity(
        1,
        DVec3::new(0.0, 0.0, 3.0),
        DVec3::new(8.0, 0.5, 6.0),
        [0.85, 0.85, 0.85],
        Lifespan::ALWAYS,
    );
    let block = entity(
        2,
        DVec3::new(0.0, 8.0, 3.0),
        DVec3::new(2.0, 2.0, 2.0),
        [0.25, 0.55, 0.85],
        Lifespan::ALWAYS,
    );
    let view = |entities: Vec<Entity>| {
        let mut e = engine(DVec3::ZERO, entities);
        e.dispatch(&Command::Camera {
            command: CameraCommand::LookAt {
                eye: DVec3::new(0.0, -30.0, 3.0),
                target: DVec3::new(0.0, 0.0, 3.0),
            },
        })
        .unwrap();
        e
    };
    let (both, front, empty) = (
        view(vec![wall.clone(), block.clone()]),
        view(vec![wall]),
        view(vec![]),
    );
    let (obs, vp) = (both.observe(), both.viewport());
    let screen = |p: DVec3| obs.project_to_screen(p, &vp).unwrap();
    // Sample points along an edge, away from its corners.
    let along = |a: DVec3, b: DVec3| {
        (3..=17)
            .map(|i| screen(a.lerp(b, i as f64 / 20.0)))
            .collect::<Vec<_>>()
    };
    let hidden = along(DVec3::new(-1.0, 7.0, 2.0), DVec3::new(-1.0, 7.0, 4.0));
    let visible = along(DVec3::new(-4.0, -0.25, 0.5), DVec3::new(-4.0, -0.25, 5.5));
    let vertical = (1, 0); // edges run up the screen: look across them in x

    for mode in [ViewMode::Inspect, ViewMode::Render] {
        let a = draw_mode(&mut r, &both, mode, false);
        let b = draw_mode(&mut r, &front, mode, false);
        save(&format!("ren_015_{mode:?}"), &a, W, H);
        assert_images_match(
            &a,
            &b,
            &format!("{mode:?}: a fully hidden block leaves no lines"),
        );
    }
    let a = draw_mode(&mut r, &both, ViewMode::Wireframe, false);
    let b = draw_mode(&mut r, &front, ViewMode::Wireframe, false);
    save("ren_015_Wireframe", &a, W, H);
    let hidden_ink: Vec<f32> = hidden
        .iter()
        .map(|&(x, y)| ink_at(&a, &b, x, y, vertical))
        .collect();
    let inked = hidden_ink.iter().filter(|d| **d > 8.0).count();
    assert!(
        inked >= 3 && inked <= hidden.len() - 3,
        "wireframe: the hidden edge should be dashed, {inked} of {} samples inked: {hidden_ink:?}",
        hidden.len()
    );
    for mode in ViewMode::ALL {
        let img = draw_mode(&mut r, &front, mode, false);
        let base = draw_mode(&mut r, &empty, mode, false);
        let ink: Vec<f32> = visible
            .iter()
            .map(|&(x, y)| ink_at(&img, &base, x, y, vertical))
            .collect();
        assert!(
            ink.iter().all(|d| *d > 40.0),
            "{mode:?}: the visible outline should be solid ink: {ink:?}"
        );
        if mode == ViewMode::Wireframe {
            let strongest_hidden = hidden_ink.iter().copied().fold(0.0, f32::max);
            let weakest_visible = ink.iter().copied().fold(f32::MAX, f32::min);
            assert!(
                strongest_hidden < weakest_visible,
                "hidden lines ({strongest_hidden}) should be fainter than visible ones ({weakest_visible})"
            );
        }
    }
}

#[test]
fn ren_016_hidden_entities_leave_no_trace() {
    let Some(mut r) = renderer(W, H) else { return };
    let all = scene(DVec3::ZERO);
    let mut hidden = engine(DVec3::ZERO, all.clone());
    hidden
        .dispatch(&Command::SetHidden {
            ids: vec![EntityId(1), EntityId(3)],
            hidden: true,
        })
        .unwrap();
    let without = engine(
        DVec3::ZERO,
        all.into_iter().filter(|e| e.id == EntityId(2)).collect(),
    );
    for mode in ViewMode::ALL {
        let a = draw_mode(&mut r, &hidden, mode, true);
        let b = draw_mode(&mut r, &without, mode, true);
        save(&format!("ren_016_{mode:?}"), &a, W, H);
        assert_images_match(&a, &b, &format!("{mode:?}: hidden entities"));
    }
}

#[test]
fn ren_017_glass_hides_nothing_behind_it() {
    let Some(mut r) = renderer(W, H) else { return };
    // A glass block between the camera and the red box.
    let toward_eye = DVec3::new(18.0, -24.0, 12.0).normalize();
    let pane = |opacity: f32| Entity {
        appearance: Some(basil_core::Appearance {
            opacity,
            ..basil_core::Appearance::glass([0.78, 0.88, 0.92], 0.1)
        }),
        ..entity(
            9,
            DVec3::new(0.0, 0.0, 2.0) + toward_eye * 9.0,
            DVec3::splat(3.0),
            [0.78, 0.88, 0.92],
            Lifespan::ALWAYS,
        )
    };
    let with = |extra: Option<Entity>| {
        let mut s = scene(DVec3::ZERO);
        s.extend(extra);
        engine(DVec3::ZERO, s)
    };
    let (clear, glazed, solid) = (with(None), with(Some(pane(0.1))), with(Some(pane(1.0))));
    let f = FrameData::from_engine(&glazed, &FrameOptions::default());
    assert_eq!(
        (f.glass.len(), f.boxes.len()),
        (1, 3),
        "glass is drawn apart from opaque boxes"
    );
    for mode in [ViewMode::Inspect, ViewMode::Render] {
        let at = |e: &Engine, r: &mut WgpuRenderer| {
            pixel(&draw_mode(r, e, mode, false), W, W / 2, H / 2)
        };
        let (behind, through, blocked) =
            (at(&clear, &mut r), at(&glazed, &mut r), at(&solid, &mut r));
        assert!(
            behind[0] as i32 > behind[2] as i32 + 40,
            "{mode:?}: the red box is at the center ({behind:?})"
        );
        // At least half the red box's contrast survives the glass.
        let red = |p: [u8; 3]| p[0] as i32 - p[2] as i32;
        assert!(
            red(through) * 2 >= red(behind),
            "{mode:?}: the red box shows through glass ({through:?}, without glass {behind:?})"
        );
        assert!(
            (0..3)
                .map(|i| through[i].abs_diff(behind[i]) as u32)
                .sum::<u32>()
                > 6,
            "{mode:?}: the glass itself is visible ({through:?} vs {behind:?})"
        );
        assert!(
            (blocked[0] as i32) < blocked[2] as i32 + 20,
            "{mode:?}: an opaque block would hide it ({blocked:?})"
        );
    }
}

#[test]
fn ren_018_colorings_apply_in_every_mode() {
    let Some(mut r) = renderer(W, H) else { return };
    // The red box at the center belongs to a system colored green.
    let mut s = scene(DVec3::ZERO);
    s[0].properties.insert(
        basil_core::props::SYSTEM.into(),
        basil_core::PropertyValue::text("Green system"),
    );
    let e = engine(DVec3::ZERO, s);
    let palette = ColorBy {
        key: basil_core::props::SYSTEM.into(),
        colors: [("Green system".to_string(), [0.15, 0.75, 0.25])].into(),
        fallback: [0.5; 3],
    };
    for mode in ViewMode::ALL {
        let draw = |r: &mut WgpuRenderer, color_by: Option<ColorBy>| {
            let opts = FrameOptions {
                mode,
                show_grid: false,
                background: BG,
                color_by,
                ..FrameOptions::default()
            };
            pixel(&draw_with(r, &e, &opts), W, W / 2, H / 2)
        };
        let (own, colored) = (draw(&mut r, None), draw(&mut r, Some(palette.clone())));
        assert!(
            colored[1] as i32 > colored[0] as i32 + 15
                && colored[1] as i32 > colored[2] as i32 + 15,
            "{mode:?}: the coloring shows ({colored:?}, own colors {own:?})"
        );
    }
}
