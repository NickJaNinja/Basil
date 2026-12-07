//! GRP-002 and BLU-001: a selected group's box and blueprint (registered in
//! `basil-conformance`).

#![expect(clippy::unwrap_used, reason = "test helpers: a panic is a failed test")]

use basil_core::{CameraCommand, Command, EntityId, GroupId};
use basil_session::Session;
use glam::DVec3;

fn sample(offset: DVec3) -> Session {
    let p = basil_sample::reference_project(offset);
    let mut s = Session::new();
    for c in [
        Command::SetViewport {
            width: 900.0,
            height: 600.0,
        },
        Command::UpsertGroups { groups: p.groups },
        Command::UpsertEntities {
            entities: p.entities,
        },
        Command::Camera {
            command: CameraCommand::LookAt {
                eye: offset + DVec3::new(38.0, -46.0, 30.0),
                target: offset + DVec3::new(0.0, 0.0, 6.0),
            },
        },
    ] {
        s.dispatch(&c).unwrap();
    }
    s
}

fn group(s: &Session, label: &str) -> GroupId {
    s.engine()
        .scene()
        .groups()
        .iter()
        .find(|g| s.engine().scene().group_label(g.id).as_deref() == Some(label))
        .unwrap()
        .id
}

#[test]
fn grp_002_group_box_contains_its_members() {
    for offset in [DVec3::ZERO, basil_sample::SURVEY_OFFSET] {
        let mut s = sample(offset);
        for label in [
            "Level 2",
            "Level 2 › Structure",
            "Level 1 › Services",
            "Risers & shafts",
            "Roof",
        ] {
            let g = group(&s, label);
            s.select_group(Some(g));
            assert_eq!(s.selected_group(), Some(g));
            let b = s.group_box().expect("a box");
            assert_eq!((b.vertices.len(), b.faces.len()), (8, 12), "{label}: a box");
            let corners: Vec<DVec3> = s
                .engine()
                .scene()
                .members(g)
                .flat_map(|e| e.world_corners())
                .collect();
            for c in &corners {
                assert!(
                    b.contains(*c, 1e-6),
                    "{label}: corner {c:?} outside the box"
                );
            }
            // Tight: each side is within the small padding of a member.
            let lo = corners
                .iter()
                .copied()
                .fold(DVec3::splat(f64::MAX), DVec3::min);
            let hi = corners
                .iter()
                .copied()
                .fold(DVec3::splat(f64::MIN), DVec3::max);
            let bmin = b
                .vertices
                .iter()
                .copied()
                .fold(DVec3::splat(f64::MAX), DVec3::min);
            let bmax = b
                .vertices
                .iter()
                .copied()
                .fold(DVec3::splat(f64::MIN), DVec3::max);
            for i in 0..3 {
                let (below, above) = (lo[i] - bmin[i], bmax[i] - hi[i]);
                assert!(
                    (0.0..=0.5 + 1e-9).contains(&below),
                    "{label}: axis {i} padding {below}"
                );
                assert!(
                    (0.0..=0.5 + 1e-9).contains(&above),
                    "{label}: axis {i} padding {above}"
                );
            }
            let frame = s.frame();
            assert_eq!(frame.hull.len(), 36, "{label}: twelve triangles drawn");
            assert_eq!(
                frame.hull_edges.len(),
                12,
                "{label}: twelve box edges, no diagonals"
            );
        }
        // Selecting an element (or nothing) drops the group and its box.
        s.select(Some(EntityId(1)));
        assert_eq!(s.selected_group(), None);
        assert!(s.frame().hull.is_empty());
    }
}

#[test]
fn blu_001_blueprint_draws_and_lists_every_member() {
    let mut s = sample(DVec3::ZERO);
    for label in ["Level 2 › Structure", "Level 1", "Roof"] {
        let g = group(&s, label);
        let members: Vec<EntityId> = s.engine().scene().members(g).map(|e| e.id).collect();
        s.select(Some(members[0]));
        let sheet = s.blueprint(g).unwrap();
        let svg = &sheet.svg;
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert_eq!(sheet.members.len(), members.len());
        assert_eq!(
            svg.matches("<polygon").count(),
            members.len() * 3,
            "{label}: three views"
        );
        for id in &members {
            let polygons = svg
                .matches(&format!(r#"data-id="{}" points="#, id.0))
                .count();
            assert_eq!(polygons, 3, "{label}: {id:?} in plan, front and side");
            assert!(
                svg.contains(&format!(r#"<g class="row" data-id="{}""#, id.0))
                    || svg.contains(&format!(r#"<g class="row selected" data-id="{}""#, id.0)),
                "{label}: {id:?} in the schedule"
            );
        }
        assert!(
            svg.contains(&label.to_uppercase().replace('&', "&amp;")),
            "title block"
        );
        assert_eq!(
            svg.matches(" selected\"").count(),
            4,
            "the selection, in 3 views + schedule"
        );
        for title in [
            "PLAN",
            "FRONT ELEVATION",
            "SIDE ELEVATION",
            "COMPONENT SCHEDULE",
        ] {
            assert!(svg.contains(title));
        }
        // Balanced markup: every group and text closes.
        assert_eq!(
            svg.matches("<g ").count() + svg.matches("<g>").count(),
            svg.matches("</g>").count()
        );
        assert_eq!(svg.matches("<text").count(), svg.matches("</text>").count());
    }
}
