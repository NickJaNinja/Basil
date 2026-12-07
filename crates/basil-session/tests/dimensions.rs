//! DIM invariants: dimension strings shown on hover (registered in `basil-conformance`).

#![expect(clippy::unwrap_used, reason = "test helpers: a panic is a failed test")]

use basil_core::manipulator::{Axis, Handle};
use basil_core::{
    CameraCommand, Command, Entity, EntityId, InputEvent, Modifiers, PointerButton, Tool,
};
use basil_render::ViewMode;
use basil_session::Session;
use basil_session::annotate::{OFFSET_PX, format_length};
use glam::{DQuat, DVec3};

const W: f64 = 900.0;
const H: f64 = 600.0;

fn session(entity: Entity, eye: DVec3) -> Session {
    let mut s = Session::new();
    let target = entity.origin;
    for c in [
        Command::SetViewport {
            width: W,
            height: H,
        },
        Command::UpsertEntities {
            entities: vec![entity],
        },
        Command::Camera {
            command: CameraCommand::LookAt { eye, target },
        },
    ] {
        s.dispatch(&c).unwrap();
    }
    s.take_outbox();
    s
}

fn hover_center(s: &mut Session, id: u32) {
    let e = s.engine().scene().get(EntityId(id)).unwrap();
    let (x, y) = s
        .engine()
        .observe()
        .project_to_screen(e.world_bounds().center(), &s.engine().viewport())
        .unwrap();
    s.input(&InputEvent::PointerMove {
        x,
        y,
        modifiers: Modifiers::default(),
    })
    .unwrap();
}

/// Elements of different shapes and orientations, seen from different sides.
fn cases() -> Vec<(Entity, DVec3)> {
    let mut out = Vec::new();
    let shapes = [
        DVec3::new(4.2, 1.5, 3.0),
        DVec3::new(12.0, 0.3, 0.6),
        DVec3::new(0.45, 0.45, 9.0),
    ];
    let turns = [
        DQuat::IDENTITY,
        DQuat::from_rotation_z(0.6),
        DQuat::from_rotation_z(2.4) * DQuat::from_rotation_x(0.2),
    ];
    let eyes = [
        DVec3::new(14.0, -18.0, 10.0),
        DVec3::new(-16.0, 9.0, 6.0),
        DVec3::new(3.0, 20.0, 15.0),
        DVec3::new(-9.0, -12.0, -6.0),
    ];
    let mut id = 1;
    for size in shapes {
        for rotation in turns {
            for eye in eyes {
                let origin = DVec3::new(612_300.0, 4_123_400.0, 30.0);
                let e = Entity {
                    rotation,
                    ..Entity::boxed(id, "e", origin, size, [1.0; 3])
                };
                out.push((e, origin + eye));
                id += 1;
            }
        }
    }
    out
}

/// Whether `p` is inside the element or on its surface (covering it), within `tol` meters.
fn covers(e: &Entity, p: DVec3, tol: f64) -> bool {
    let local = e.rotation.inverse() * (p - e.origin);
    let h = e.size() * 0.5;
    (0..3).all(|i| local[i].abs() <= h[i] + tol)
}

#[test]
fn dim_001_dimensions_measure_the_entity() {
    for (e, eye) in cases() {
        let id = e.id.0;
        let mut s = session(e.clone(), eye);
        hover_center(&mut s, id);
        let dims = s.dimensions();
        assert!(
            !dims.is_empty(),
            "entity {id} seen from {eye:?} has no dimensions"
        );
        let labels = s.dimension_labels();
        assert_eq!(labels.len(), dims.len());
        for (d, label) in dims.iter().zip(&labels) {
            let size = e.size()[d.axis];
            assert_eq!(d.length, size, "axis {} of entity {id}", d.axis);
            assert_eq!(label.text, format_length(size));
            let edge = d.to - d.from;
            assert!((edge.length() - size).abs() < 1e-6 * size.max(1.0));
            let axis = e.rotation * DVec3::AXES[d.axis];
            assert!(
                edge.normalize().cross(axis).length() < 1e-9,
                "measured edge runs along the entity's own axis"
            );
        }
        let axes: Vec<usize> = dims.iter().map(|d| d.axis).collect();
        let mut unique = axes.clone();
        unique.dedup();
        assert_eq!(axes, unique, "each extent is dimensioned once");
    }
}

#[test]
fn dim_002_dimension_strings_sit_outside_the_entity() {
    for (e, eye) in cases() {
        let id = e.id.0;
        let mut s = session(e.clone(), eye);
        hover_center(&mut s, id);
        let (obs, vp) = (s.engine().observe(), s.engine().viewport());
        for d in s.dimensions() {
            let edge = (d.to - d.from).normalize();
            assert!(
                d.outward.dot(edge).abs() < 1e-9,
                "offset is square to the edge"
            );
            assert!((d.outward.length() - 1.0).abs() < 1e-9);
            let (a, b) = d.line();
            for p in [a, b, (a + b) * 0.5, d.label_anchor()] {
                assert!(
                    !covers(&e, p, 1e-6),
                    "entity {id}: dimension line point {p:?} lies on or inside the element"
                );
            }
            // The edge measured is on the element's surface, and the dimension line sits a
            // constant distance from it on screen.
            for p in [d.from, d.to] {
                assert!(
                    covers(&e, p, 1e-6) && !covers(&e, p, -1e-6),
                    "edge point off the surface"
                );
            }
            let mid = (d.from + d.to) * 0.5;
            let (ex, ey) = obs.project_to_screen(mid, &vp).unwrap();
            let (lx, ly) = obs.project_to_screen((a + b) * 0.5, &vp).unwrap();
            let px = (lx - ex).hypot(ly - ey);
            assert!(
                px <= OFFSET_PX + 0.5 && px > OFFSET_PX * 0.25,
                "entity {id}: dimension line is {px:.1} px from the element"
            );
        }
    }
}

#[test]
fn dim_003_dimensions_follow_hover_and_edits() {
    let e = Entity::boxed(
        1,
        "beam",
        DVec3::new(0.0, 0.0, 2.0),
        DVec3::new(6.0, 2.0, 3.0),
        [1.0; 3],
    );
    let mut s = session(e, DVec3::new(14.0, -18.0, 12.0));
    assert!(s.dimensions().is_empty(), "nothing hovered");
    for mode in ViewMode::ALL {
        s.set_view_mode(mode);
        hover_center(&mut s, 1);
        let texts: Vec<String> = s.dimension_labels().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["6.00 m", "2.00 m", "3.00 m"], "{mode:?}");
        assert!(
            !s.frame().annotations.is_empty(),
            "{mode:?}: dimension lines are drawn"
        );
    }
    s.pointer_left();
    assert!(s.dimensions().is_empty());
    assert!(s.frame().annotations.is_empty());

    // While the gizmo scales the selection, its dimensions follow live.
    s.set_view_mode(ViewMode::Inspect);
    s.select(Some(EntityId(1)));
    s.set_tool(Tool::Scale);
    let (obs, vp) = (s.engine().observe(), s.engine().viewport());
    let g = s.gizmo().unwrap();
    let x_face = Handle::Face {
        axis: Axis::X,
        positive: true,
    };
    let grab = obs
        .project_to_screen(g.drag_point(x_face, &obs, &vp, 0.0).unwrap(), &vp)
        .unwrap();
    let to = obs
        .project_to_screen(g.drag_point(x_face, &obs, &vp, 1.5).unwrap(), &vp)
        .unwrap();
    let pointer = |x: f64, y: f64| InputEvent::PointerMove {
        x,
        y,
        modifiers: Modifiers::default(),
    };
    s.input(&pointer(grab.0, grab.1)).unwrap();
    s.input(&InputEvent::PointerDown {
        x: grab.0,
        y: grab.1,
        button: PointerButton::Primary,
        modifiers: Modifiers::default(),
    })
    .unwrap();
    assert!(s.is_editing());
    s.input(&pointer(to.0, to.1)).unwrap();
    let width = s.engine().scene().get(EntityId(1)).unwrap().size().x;
    assert!(width > 6.5, "the drag scaled the beam: {width}");
    let first = &s.dimension_labels()[0];
    assert_eq!(first.axis, 0);
    assert_eq!(first.text, format_length(width), "the width label is live");
}

#[test]
fn the_hover_extent_covers_the_element_and_its_dimensions() {
    let e = Entity::boxed(1, "slab", DVec3::ZERO, DVec3::new(8.0, 5.0, 0.4), [1.0; 3]);
    let mut s = session(e.clone(), DVec3::new(12.0, -15.0, 9.0));
    assert_eq!(s.hover_extent(), None);
    hover_center(&mut s, 1);
    let [x0, y0, x1, y1] = s.hover_extent().unwrap();
    let (obs, vp) = (s.engine().observe(), s.engine().viewport());
    let mut inside = e
        .world_corners()
        .iter()
        .map(|c| obs.project_to_screen(*c, &vp).unwrap())
        .collect::<Vec<_>>();
    inside.extend(s.dimension_labels().iter().map(|l| (l.x, l.y)));
    for (x, y) in inside {
        assert!(
            x >= x0 && x <= x1 && y >= y0 && y <= y1,
            "({x}, {y}) outside the extent"
        );
    }
}
