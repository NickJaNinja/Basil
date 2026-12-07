//! Renders the sample project in every view mode, with an element hovered (dimensions and
//! tooltip anchor), into `target/gallery/` for review. Skips without a GPU.

#![cfg(not(target_arch = "wasm32"))]
#![expect(clippy::unwrap_used, reason = "test helpers: a panic is a failed test")]

use basil_core::manipulator::{Axis, Handle, Tool};
use basil_core::{CameraCommand, Command, InputEvent, Modifiers, PointerButton, Timestamp};
use basil_render::{Renderer, ViewMode, WgpuRenderer};
use basil_sample::{PROJECT_END, PROJECT_START, reference_scene};
use basil_session::Session;
use glam::DVec3;
use std::path::Path;

const W: u32 = 1280;
const H: u32 = 800;

fn save(name: &str, img: &[u8]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::create_dir_all(&dir).unwrap();
    let file = std::fs::File::create(dir.join(format!("{name}.png"))).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(img).unwrap();
}

#[test]
fn gallery() {
    let Ok(mut r) = pollster::block_on(WgpuRenderer::offscreen(W, H)) else {
        eprintln!("SKIPPED: no GPU adapter");
        return;
    };
    let mut s = Session::new();
    let project = basil_sample::reference_project(DVec3::ZERO);
    for c in [
        Command::SetViewport {
            width: W as f64,
            height: H as f64,
        },
        Command::UpsertGroups {
            groups: project.groups,
        },
        Command::SetTime {
            time: Timestamp(PROJECT_START + (PROJECT_END - PROJECT_START) * 4 / 5),
        },
        Command::Camera {
            command: CameraCommand::LookAt {
                eye: DVec3::new(38.0, -46.0, 30.0),
                target: DVec3::new(0.0, 0.0, 6.0),
            },
        },
        Command::UpsertEntities {
            entities: reference_scene(DVec3::ZERO),
        },
        Command::FrameAll,
    ] {
        s.dispatch(&c).unwrap();
    }
    let hovered = std::env::var("BASIL_GALLERY_HOVER").unwrap_or("Roof plant".into());
    let target = {
        let e = s.engine();
        let entity = e
            .scene()
            .entities()
            .iter()
            .find(|x| x.name == hovered)
            .expect("hovered entity exists");
        e.observe()
            .project_to_screen(entity.world_bounds().center(), &e.viewport())
            .unwrap()
    };
    for mode in ViewMode::ALL {
        s.set_view_mode(mode);
        s.input(&InputEvent::PointerMove {
            x: target.0,
            y: target.1,
            modifiers: Modifiers::default(),
        })
        .unwrap();
        r.render(&s.frame()).unwrap();
        let img = r.read_pixels().unwrap();
        save(&format!("{mode:?}"), &img);
        for l in s.dimension_labels() {
            eprintln!("{mode:?}: {} at ({:.0}, {:.0})", l.text, l.x, l.y);
        }
        assert!(!s.dimension_labels().is_empty());
    }
    // Close-up of the hovered element.
    s.set_view_mode(ViewMode::Inspect);
    let bounds = s
        .engine()
        .scene()
        .entities()
        .iter()
        .find(|x| x.name == hovered)
        .unwrap()
        .world_bounds();
    let margin = DVec3::splat(bounds.radius() * 1.2);
    s.dispatch(&Command::Camera {
        command: CameraCommand::Frame {
            bounds: basil_core::Aabb::new(bounds.min - margin, bounds.max + margin),
        },
    })
    .unwrap();
    let center = {
        let e = s.engine();
        e.observe()
            .project_to_screen(bounds.center(), &e.viewport())
            .unwrap()
    };
    s.input(&InputEvent::PointerMove {
        x: center.0,
        y: center.1,
        modifiers: Modifiers::default(),
    })
    .unwrap();
    r.render(&s.frame()).unwrap();
    save("CloseUp", &r.read_pixels().unwrap());

    // The edit gizmo on the close-up element, in each tool: at rest, with the pointer on a
    // handle, and part-way through a drag (then undone).
    let id = s
        .engine()
        .scene()
        .entities()
        .iter()
        .find(|x| x.name == hovered)
        .unwrap()
        .id;
    s.select(Some(id));
    let to_screen = |s: &Session, p: DVec3| {
        let e = s.engine();
        e.observe().project_to_screen(p, &e.viewport()).unwrap()
    };
    let pointer = |s: &mut Session, (x, y): (f64, f64)| {
        s.input(&InputEvent::PointerMove {
            x,
            y,
            modifiers: Modifiers::default(),
        })
        .unwrap();
    };
    for tool in Tool::ALL {
        s.set_tool(tool);
        let g = s.gizmo().unwrap();
        let (handle, along) = match tool {
            Tool::Move => (Handle::Axis(Axis::X), 1.2),
            Tool::Rotate => (Handle::Axis(Axis::Z), 0.8),
            Tool::Scale => (
                Handle::Face {
                    axis: Axis::X,
                    positive: true,
                },
                1.0,
            ),
        };
        let (grab, to) = {
            let e = s.engine();
            let (obs, vp) = (e.observe(), e.viewport());
            (
                g.grab_point(handle, &obs, &vp).unwrap(),
                g.drag_point(handle, &obs, &vp, along).unwrap(),
            )
        };
        let (grab, to) = (to_screen(&s, grab), to_screen(&s, to));
        let name = tool.label();
        pointer(&mut s, (4.0, 4.0));
        r.render(&s.frame()).unwrap();
        save(&format!("Gizmo{name}"), &r.read_pixels().unwrap());
        pointer(&mut s, grab);
        r.render(&s.frame()).unwrap();
        save(&format!("Gizmo{name}Hover"), &r.read_pixels().unwrap());
        s.input(&InputEvent::PointerDown {
            x: grab.0,
            y: grab.1,
            button: PointerButton::Primary,
            modifiers: Modifiers::default(),
        })
        .unwrap();
        pointer(&mut s, to);
        r.render(&s.frame()).unwrap();
        save(&format!("Gizmo{name}Drag"), &r.read_pixels().unwrap());
        if let Some(t) = s.gizmo_readout() {
            eprintln!(
                "{name} drag readout: {} at ({:.0}, {:.0})",
                t.text, t.x, t.y
            );
        }
        s.input(&InputEvent::PointerUp {
            button: PointerButton::Primary,
        })
        .unwrap();
        s.undo().unwrap();
    }
    s.set_tool(Tool::Move);
    s.select(None);

    // A big window between the camera and that element: it should still be seen through it.
    let toward = s.engine().observe().eye - bounds.center();
    let yaw = toward.y.atan2(toward.x) - std::f64::consts::FRAC_PI_2;
    let window = basil_session::catalog::asset_by_id("window").unwrap();
    let pose = basil_core::Pose {
        origin: bounds.center() + toward.normalize() * (bounds.radius() * 1.3),
        rotation: glam::DQuat::from_rotation_z(yaw),
        size: DVec3::new(bounds.radius() * 2.2, 0.12, bounds.radius() * 1.6),
    };
    let glass = s.insert(window, pose, None).unwrap();
    s.select(None);
    s.pointer_left();
    for mode in [ViewMode::Inspect, ViewMode::Render] {
        s.set_view_mode(mode);
        r.render(&s.frame()).unwrap();
        save(&format!("Glass{mode:?}"), &r.read_pixels().unwrap());
    }
    s.set_view_mode(ViewMode::Inspect);
    s.dispatch(&Command::RemoveEntities { ids: vec![glass] })
        .unwrap();

    // A selected group: its hull over the model, and its blueprint.
    s.pointer_left();
    s.dispatch(&Command::FrameAll).unwrap();
    let level = s
        .engine()
        .scene()
        .groups()
        .iter()
        .find(|g| g.name == "Level 2")
        .unwrap()
        .id;
    s.select_group(Some(level));
    r.render(&s.frame()).unwrap();
    save("GroupHull", &r.read_pixels().unwrap());
    let sheet = s.blueprint(level).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gallery");
    std::fs::write(dir.join("Blueprint.svg"), sheet.svg).unwrap();
    for l in s.dimension_labels() {
        eprintln!(
            "close-up: {} at ({:.0}, {:.0}) angle {:.0}°",
            l.text,
            l.x,
            l.y,
            l.angle.to_degrees()
        );
    }
}
