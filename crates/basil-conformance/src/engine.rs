//! Engine, 4D, and input conformance checks.

#![expect(
    clippy::unwrap_used,
    reason = "conformance checks run inside tests: a panic is a failed check, like assert!"
)]

use crate::camera::{any_button, setup_engine};
use crate::strategies::{check, setup, vec3};
use crate::{close, close_f, fail, tol};
use basil_core::input::Modifiers;
use basil_core::{
    CameraCommand, CameraModel, Command, Engine, EngineError, Entity, EntityId, Event, InputEvent,
    Lifespan, MoveFrame, Pose, Scene, Timestamp,
};
use glam::{DQuat, DVec3};
use proptest::prelude::*;
use std::collections::BTreeSet;

type R = Result<(), TestCaseError>;

fn lifespan() -> impl Strategy<Value = Lifespan> {
    (
        proptest::option::of(-1000i64..1000),
        proptest::option::of(1i64..1000),
    )
        .prop_map(|(start, len)| Lifespan {
            start: start.map(Timestamp),
            end: len.map(|l| Timestamp(start.unwrap_or(0) + l)),
        })
}

pub fn entities() -> impl Strategy<Value = Vec<Entity>> {
    proptest::collection::vec(
        (vec3(500.0), (0.1..20.0, 0.1..20.0, 0.1..20.0), lifespan()),
        0..20,
    )
    .prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (origin, (sx, sy, sz), lifespan))| Entity {
                lifespan,
                ..Entity::boxed(
                    i as u32,
                    format!("e{i}"),
                    origin,
                    DVec3::new(sx, sy, sz),
                    [0.6; 3],
                )
            })
            .collect()
    })
}

fn ok<T>(r: Result<T, basil_core::EngineError>) -> Result<T, TestCaseError> {
    r.map_err(|e| fail(e.to_string()))
}

fn visible_ids<M: CameraModel>(e: &Engine<M>) -> BTreeSet<EntityId> {
    e.visible_entities().map(|e| e.id).collect()
}

pub fn time_001<M: CameraModel + Clone>(m: &M) {
    check((entities(), -2000i64..2000), |(ents, t)| {
        let mut e = Engine::with_model(m.clone());
        ok(e.dispatch(&Command::UpsertEntities {
            entities: ents.clone(),
        }))?;
        ok(e.dispatch(&Command::SetTime { time: Timestamp(t) }))?;
        // Independent restatement of the half-open rule.
        let expected: BTreeSet<_> = ents
            .iter()
            .filter(|x| {
                x.lifespan.start.is_none_or(|s| t >= s.0)
                    && x.lifespan.end.is_none_or(|end| t < end.0)
            })
            .map(|x| x.id)
            .collect();
        prop_assert_eq!(visible_ids(&e), expected);
        Ok(())
    });
}

pub fn time_002<M: CameraModel + Clone>(m: &M) {
    let times = proptest::collection::vec(-2000i64..2000, 1..12);
    check(
        (setup(0.0, m.limits()), entities(), times),
        |(s, ents, times)| {
            let mut e = Engine::with_model(m.clone());
            setup_engine(&mut e, &s)?;
            ok(e.dispatch(&Command::UpsertEntities {
                entities: ents.clone(),
            }))?;
            let cam0 = e.observe();
            let scene0 = e.scene().clone();
            for t in &times {
                ok(e.dispatch(&Command::SetTime {
                    time: Timestamp(*t),
                }))?;
                prop_assert_eq!(e.observe(), cam0, "camera changed by SetTime({})", t);
                prop_assert!(*e.scene() == scene0, "geometry changed by SetTime({t})");
            }
            let mut fresh = Engine::with_model(m.clone());
            ok(fresh.dispatch(&Command::UpsertEntities { entities: ents }))?;
            ok(fresh.dispatch(&Command::SetTime {
                time: Timestamp(*times.last().unwrap()),
            }))?;
            prop_assert_eq!(
                visible_ids(&e),
                visible_ids(&fresh),
                "visible set depends on time path"
            );
            Ok(())
        },
    );
}

pub fn eng_001<M: CameraModel + Clone>(m: &M) {
    check(setup(0.0, m.limits()), |s| {
        let mut e = Engine::with_model(m.clone());
        setup_engine(&mut e, &s)?;
        e.mark_drawn();
        let o = e.observe();
        let vp = e.viewport();
        let cam = |command| Command::Camera { command };
        let noops = [
            cam(CameraCommand::Orbit {
                yaw: 0.0,
                pitch: 0.0,
            }),
            cam(CameraCommand::Pan { dx: 0.0, dy: 0.0 }),
            cam(CameraCommand::Dolly { factor: 1.0 }),
            cam(CameraCommand::Translate {
                delta: DVec3::ZERO,
                frame: MoveFrame::World,
            }),
            cam(CameraCommand::Translate {
                delta: DVec3::ZERO,
                frame: MoveFrame::Camera,
            }),
            cam(CameraCommand::Translate {
                delta: DVec3::ZERO,
                frame: MoveFrame::Horizontal,
            }),
            cam(CameraCommand::SetPivot { point: o.pivot }),
            cam(CameraCommand::SetFov { fov: o.fov_y }),
            Command::SetTime { time: e.time() },
            Command::SetViewport {
                width: vp.width,
                height: vp.height,
            },
            Command::UpsertEntities { entities: vec![] },
            Command::ClearScene,
            Command::MoveEntities {
                ids: vec![],
                delta: DVec3::ZERO,
            },
            Command::RotateEntities {
                ids: vec![],
                axis: DVec3::Z,
                angle: 0.0,
                pivot: DVec3::ZERO,
            },
            Command::ScaleEntities {
                ids: vec![],
                factors: DVec3::ONE,
            },
        ];
        for c in &noops {
            let events = ok(e.dispatch(c))?;
            prop_assert!(events.is_empty(), "no-op {c:?} emitted {events:?}");
            prop_assert!(!e.needs_redraw(), "no-op {c:?} requested a redraw");
        }
        Ok(())
    });
}

pub fn inp_001<M: CameraModel + Clone>(m: &M) {
    check(
        (
            setup(0.0, m.limits()),
            0.0..2000.0,
            0.0..1500.0,
            any_button(),
            any::<bool>(),
        ),
        |(s, x, y, button, shift)| -> R {
            let mut e = Engine::with_model(m.clone());
            setup_engine(&mut e, &s)?;
            let before = e.observe();
            let mods = Modifiers {
                shift,
                ..Modifiers::default()
            };
            ok(e.handle_input(&InputEvent::PointerDown {
                x,
                y,
                button,
                modifiers: mods,
            }))?;
            let moved = ok(e.handle_input(&InputEvent::PointerMove {
                x,
                y,
                modifiers: Modifiers::default(),
            }))?;
            prop_assert!(moved.is_empty(), "zero-delta drag emitted {moved:?}");
            ok(e.handle_input(&InputEvent::PointerUp { button }))?;
            let wheel = ok(e.handle_input(&InputEvent::Wheel { x, y, delta: 0.0 }))?;
            prop_assert!(wheel.is_empty(), "zero wheel emitted {wheel:?}");
            prop_assert_eq!(e.observe(), before);
            Ok(())
        },
    );
}

// ---------------------------------------------------------------- editing (ENT)

pub fn rotation() -> impl Strategy<Value = DQuat> + Clone {
    (vec3(1.0), -std::f64::consts::TAU..std::f64::consts::TAU).prop_map(|(axis, angle)| {
        let axis = if axis.length() < 1e-3 {
            DVec3::Z
        } else {
            axis.normalize()
        };
        DQuat::from_axis_angle(axis, angle)
    })
}

/// Entities with arbitrary orientations.
pub fn posed_entities() -> impl Strategy<Value = Vec<Entity>> {
    proptest::collection::vec(
        (vec3(200.0), (0.1..20.0, 0.1..20.0, 0.1..20.0), rotation()),
        1..12,
    )
    .prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (origin, (sx, sy, sz), rotation))| Entity {
                rotation,
                ..Entity::boxed(
                    i as u32 + 1,
                    format!("e{i}"),
                    origin,
                    DVec3::new(sx, sy, sz),
                    [0.6; 3],
                )
            })
            .collect()
    })
}

fn editing_engine<M: CameraModel + Clone>(
    m: &M,
    ents: &[Entity],
) -> Result<Engine<M>, TestCaseError> {
    let mut e = Engine::with_model(m.clone());
    ok(e.dispatch(&Command::UpsertEntities {
        entities: ents.to_vec(),
    }))?;
    Ok(e)
}

fn selected(ents: &[Entity], mask: &[bool]) -> Vec<EntityId> {
    ents.iter()
        .zip(mask.iter().cycle())
        .filter(|(_, m)| **m)
        .map(|(e, _)| e.id)
        .collect()
}

fn get(s: &Scene, id: EntityId) -> &Entity {
    s.get(id).expect("entity exists")
}

fn untouched(before: &Scene, after: &Scene, ids: &[EntityId]) -> R {
    for e in before.entities().iter().filter(|e| !ids.contains(&e.id)) {
        prop_assert_eq!(get(after, e.id), e, "unselected entity {:?} changed", e.id);
    }
    Ok(())
}

fn rejected<M: CameraModel>(e: &mut Engine<M>, c: &Command) -> R {
    let before = e.scene().clone();
    prop_assert!(e.dispatch(c).is_err(), "accepted invalid edit {c:?}");
    prop_assert!(*e.scene() == before, "rejected edit changed the scene");
    Ok(())
}

pub fn ent_001<M: CameraModel + Clone>(m: &M) {
    let mask = proptest::collection::vec(any::<bool>(), 1..12);
    check(
        (posed_entities(), vec3(100.0), mask),
        |(ents, delta, mask)| {
            let mut e = editing_engine(m, &ents)?;
            let ids = selected(&ents, &mask);
            let before = e.scene().clone();
            let events = ok(e.dispatch(&Command::MoveEntities {
                ids: ids.clone(),
                delta,
            }))?;
            for id in &ids {
                let (a, b) = (get(&before, *id), get(e.scene(), *id));
                prop_assert_eq!(b.origin, a.origin + delta, "origin of {:?}", id);
                prop_assert_eq!((b.rotation, b.size()), (a.rotation, a.size()));
            }
            untouched(&before, e.scene(), &ids)?;
            let expected = if ids.is_empty() {
                vec![]
            } else {
                vec![Event::EntitiesChanged { ids: ids.clone() }]
            };
            prop_assert_eq!(events, expected);
            rejected(
                &mut e,
                &Command::MoveEntities {
                    ids: vec![EntityId(9999)],
                    delta,
                },
            )?;
            rejected(
                &mut e,
                &Command::MoveEntities {
                    ids,
                    delta: DVec3::new(f64::NAN, 0.0, 0.0),
                },
            )
        },
    );
}

pub fn ent_002<M: CameraModel + Clone>(m: &M) {
    let mask = proptest::collection::vec(any::<bool>(), 1..12);
    check(
        (
            posed_entities(),
            vec3(1.0),
            -std::f64::consts::TAU..std::f64::consts::TAU,
            vec3(200.0),
            mask,
        ),
        |(ents, axis, angle, pivot, mask)| {
            prop_assume!(axis.length() > 1e-3);
            let mut e = editing_engine(m, &ents)?;
            let ids = selected(&ents, &mask);
            let before = e.scene().clone();
            ok(e.dispatch(&Command::RotateEntities {
                ids: ids.clone(),
                axis,
                angle,
                pivot,
            }))?;
            let q = DQuat::from_axis_angle(axis.normalize(), angle);
            for id in &ids {
                let (a, b) = (get(&before, *id), get(e.scene(), *id));
                let t = tol(a.origin.abs().max_element()
                    + pivot.abs().max_element()
                    + a.size().length());
                prop_assert_eq!(b.size(), a.size(), "rotation changed the size");
                close_f(
                    b.rotation.length(),
                    1.0,
                    1e-12,
                    "rotation stays a unit quaternion",
                )?;
                close_f(
                    (b.origin - pivot).length(),
                    (a.origin - pivot).length(),
                    t,
                    "distance to pivot",
                )?;
                // A rigid motion: every corner moves exactly as the rotation says.
                for (ca, cb) in a.world_corners().iter().zip(b.world_corners()) {
                    close(cb, pivot + q * (*ca - pivot), t, "rotated corner")?;
                }
            }
            untouched(&before, e.scene(), &ids)?;
            // And it is reversible.
            ok(e.dispatch(&Command::RotateEntities {
                ids: ids.clone(),
                axis,
                angle: -angle,
                pivot,
            }))?;
            for id in &ids {
                let (a, b) = (get(&before, *id), get(e.scene(), *id));
                let t = tol(a.origin.abs().max_element()
                    + pivot.abs().max_element()
                    + a.size().length());
                for (ca, cb) in a.world_corners().iter().zip(b.world_corners()) {
                    close(cb, *ca, t, "corner after rotate + inverse")?;
                }
            }
            rejected(
                &mut e,
                &Command::RotateEntities {
                    ids,
                    axis: DVec3::ZERO,
                    angle,
                    pivot,
                },
            )
        },
    );
}

pub fn ent_003<M: CameraModel + Clone>(m: &M) {
    let mask = proptest::collection::vec(any::<bool>(), 1..12);
    let factor = || 0.05..20.0;
    check(
        (posed_entities(), (factor(), factor(), factor()), mask),
        |(ents, (fx, fy, fz), mask)| {
            let mut e = editing_engine(m, &ents)?;
            let ids = selected(&ents, &mask);
            let factors = DVec3::new(fx, fy, fz);
            let before = e.scene().clone();
            ok(e.dispatch(&Command::ScaleEntities {
                ids: ids.clone(),
                factors,
            }))?;
            for id in &ids {
                let (a, b) = (get(&before, *id), get(e.scene(), *id));
                prop_assert_eq!(b.size(), a.size() * factors, "size scales along local axes");
                prop_assert_eq!(
                    (b.origin, b.rotation),
                    (a.origin, a.rotation),
                    "scaling moved or turned the entity"
                );
            }
            untouched(&before, e.scene(), &ids)?;
            for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
                rejected(
                    &mut e,
                    &Command::ScaleEntities {
                        ids: ids.clone(),
                        factors: DVec3::new(1.0, bad, 1.0),
                    },
                )?;
            }
            Ok(())
        },
    );
}

pub fn ent_004<M: CameraModel + Clone>(m: &M) {
    let pose = (vec3(500.0), (0.0..30.0, 0.0..30.0, 0.0..30.0), rotation()).prop_map(
        |(origin, (x, y, z), rotation)| Pose {
            origin,
            rotation,
            size: DVec3::new(x, y, z),
        },
    );
    check(
        (posed_entities(), pose, any::<prop::sample::Index>()),
        |(ents, pose, pick)| {
            let mut e = editing_engine(m, &ents)?;
            let id = ents[pick.index(ents.len())].id;
            let before = e.scene().clone();
            let events = ok(e.dispatch(&Command::SetPose { id, pose }))?;
            prop_assert_eq!(events, vec![Event::EntitiesChanged { ids: vec![id] }]);
            let got = get(e.scene(), id).pose();
            prop_assert_eq!((got.origin, got.size), (pose.origin, pose.size));
            prop_assert!(
                same_rotation(got.rotation, pose.rotation),
                "rotation {:?} != {:?}",
                got.rotation,
                pose.rotation
            );
            untouched(&before, e.scene(), &[id])?;
            // Setting the same pose again changes nothing.
            let again = ok(e.dispatch(&Command::SetPose { id, pose: got }))?;
            prop_assert!(again.is_empty(), "repeating SetPose emitted {again:?}");
            let bad = [
                Pose {
                    origin: DVec3::new(f64::NAN, 0.0, 0.0),
                    ..pose
                },
                Pose {
                    rotation: DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0),
                    ..pose
                },
                Pose {
                    size: DVec3::new(-1.0, 1.0, 1.0),
                    ..pose
                },
            ];
            for p in bad {
                rejected(&mut e, &Command::SetPose { id, pose: p })?;
            }
            let err = e
                .dispatch(&Command::SetPose {
                    id: EntityId(9999),
                    pose,
                })
                .unwrap_err();
            prop_assert_eq!(err, EngineError::UnknownEntity { id: EntityId(9999) });
            Ok(())
        },
    );
}

/// Same orientation (q and -q are the same rotation). Robust where `acos` of a dot product
/// that rounds above 1 would give NaN.
fn same_rotation(a: DQuat, b: DQuat) -> bool {
    a.dot(b).abs() >= 1.0 - 1e-12
}

fn single(ent: &Entity) -> Scene {
    let mut s = Scene::new();
    s.upsert(ent.clone());
    s
}

pub fn ent_005<M: CameraModel + Clone>(_m: &M) {
    let unit = || -0.45..0.45;
    check(
        (posed_entities(), (unit(), unit(), unit()), vec3(1.0)),
        |(ents, (u, v, w), dir)| {
            prop_assume!(dir.length() > 1e-3);
            let ent = &ents[0];
            let s = single(ent);
            let dir = dir.normalize();
            // A ray aimed at any interior point of the oriented box hits it.
            let inside = ent.origin + ent.rotation * (DVec3::new(u, v, w) * ent.size());
            let ray = basil_core::Ray::new(inside - dir * 1000.0, dir);
            let hit = s.raycast_any(&ray);
            prop_assert!(
                hit.is_some_and(|(id, d)| id == ent.id && d <= 1000.0 + 1e-6),
                "missed interior point: {hit:?}"
            );
            // A ray passing farther from the center than the bounding sphere misses it.
            let side = dir.any_orthonormal_vector();
            let radius = ent.size().length() * 0.5;
            let ray = basil_core::Ray::new(ent.origin + side * (radius + 0.5) - dir * 1000.0, dir);
            prop_assert_eq!(s.raycast_any(&ray), None, "hit outside the bounding sphere");
            Ok(())
        },
    );
}

pub fn ent_006<M: CameraModel + Clone>(_m: &M) {
    check(posed_entities(), |ents| {
        for ent in &ents {
            let b = ent.world_bounds();
            let corners = ent.world_corners();
            let t = tol(ent.origin.abs().max_element() + ent.size().length());
            for c in corners {
                prop_assert!(
                    c.cmpge(b.min - DVec3::splat(t)).all()
                        && c.cmple(b.max + DVec3::splat(t)).all(),
                    "corner {c:?} outside bounds {b:?}"
                );
            }
            // Tight: every face of the bounds touches a corner.
            for axis in 0..3 {
                let lo = corners
                    .iter()
                    .map(|c| c[axis])
                    .fold(f64::INFINITY, f64::min);
                let hi = corners
                    .iter()
                    .map(|c| c[axis])
                    .fold(f64::NEG_INFINITY, f64::max);
                close_f(lo, b.min[axis], t, "bounds min")?;
                close_f(hi, b.max[axis], t, "bounds max")?;
            }
        }
        Ok(())
    });
}
