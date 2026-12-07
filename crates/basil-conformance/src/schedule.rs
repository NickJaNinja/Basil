//! Install logic (SCH) and group (GRP) conformance: random scenes, random link/date/group edits.

#![expect(
    clippy::unwrap_used,
    reason = "conformance checks run inside tests: a panic is a failed check, like assert!"
)]

use crate::fail;
use crate::strategies::check;
use basil_core::schedule::{depends_on, earliest_start};
use basil_core::{
    CameraModel, Command, Engine, Entity, EntityId, EntityPatch, Group, GroupId, Lifespan, Scene,
    Timestamp,
};
use glam::DVec3;
use proptest::prelude::*;
use std::collections::HashMap;

type R = Result<(), TestCaseError>;

const N: u32 = 9;

fn entities() -> impl Strategy<Value = Vec<Entity>> {
    proptest::collection::vec(
        (
            proptest::option::of(0i64..50_000),
            proptest::option::of(1i64..20_000),
        ),
        2..N as usize,
    )
    .prop_map(|v| {
        v.into_iter()
            .enumerate()
            .map(|(i, (start, len))| Entity {
                lifespan: Lifespan {
                    start: start.map(Timestamp),
                    end: len.map(|l| Timestamp(start.unwrap_or(0) + l)),
                },
                ..Entity::boxed(i as u32, format!("e{i}"), DVec3::ZERO, DVec3::ONE, [0.5; 3])
            })
            .collect()
    })
}

/// A random edit: link, unlink, or reschedule an entity.
#[derive(Clone, Debug)]
enum Op {
    Link(u32, u32, i64),
    Unlink(u32, u32),
    Start(u32, Option<i64>),
    Remove(u32),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let op = prop_oneof![
        4 => (0..N, 0..N, 0i64..10_000).prop_map(|(a, b, l)| Op::Link(a, b, l)),
        1 => (0..N, 0..N).prop_map(|(a, b)| Op::Unlink(a, b)),
        2 => (0..N, proptest::option::of(0i64..60_000)).prop_map(|(a, s)| Op::Start(a, s)),
        1 => (0..N).prop_map(Op::Remove),
    ];
    proptest::collection::vec(op, 1..30)
}

fn command(scene: &Scene, op: &Op) -> Command {
    match *op {
        Op::Link(a, b, lag) => Command::Link {
            from: EntityId(a),
            to: EntityId(b),
            lag: Some(lag),
        },
        Op::Unlink(a, b) => Command::Unlink {
            from: EntityId(a),
            to: EntityId(b),
        },
        Op::Remove(a) => Command::RemoveEntities {
            ids: vec![EntityId(a)],
        },
        Op::Start(a, start) => {
            let end = scene
                .get(EntityId(a))
                .and_then(|e| e.lifespan.end)
                .filter(|end| start.is_none_or(|s| end.0 > s));
            Command::UpdateEntity {
                id: EntityId(a),
                patch: EntityPatch {
                    lifespan: Some(Lifespan {
                        start: start.map(Timestamp),
                        end,
                    }),
                    ..EntityPatch::default()
                },
            }
        }
    }
}

/// The scene the op asks for, before the engine pushes any dates.
fn requested(scene: &Scene, op: &Op) -> HashMap<EntityId, Entity> {
    let mut next: HashMap<EntityId, Entity> =
        scene.entities().iter().map(|e| (e.id, e.clone())).collect();
    match *op {
        Op::Link(a, b, lag) => {
            if let Some(e) = next.get_mut(&EntityId(b)) {
                e.predecessors.retain(|p| p.id != EntityId(a));
                e.predecessors.push(basil_core::Predecessor {
                    id: EntityId(a),
                    lag,
                });
            }
        }
        Op::Unlink(a, b) => {
            if let Some(e) = next.get_mut(&EntityId(b)) {
                e.predecessors.retain(|p| p.id != EntityId(a));
            }
        }
        Op::Remove(a) => {
            next.remove(&EntityId(a));
            for e in next.values_mut() {
                e.predecessors.retain(|p| p.id != EntityId(a));
            }
        }
        Op::Start(..) => {
            if let Command::UpdateEntity { id, patch } = command(scene, op)
                && let Some(e) = next.get_mut(&id)
            {
                patch.apply(e);
            }
        }
    }
    next
}

fn start(scene: &Scene, id: EntityId) -> Option<Timestamp> {
    scene.get(id).and_then(|e| e.lifespan.start)
}

/// SCH-001: every entity starts no earlier than each dated predecessor plus the lag.
fn logic_holds(scene: &Scene) -> R {
    for e in scene.entities() {
        for p in &e.predecessors {
            if let Some(ps) = start(scene, p.id) {
                let ok = e.lifespan.start.is_some_and(|s| s.0 >= ps.0 + p.lag);
                prop_assert!(
                    ok,
                    "{:?} starts {:?}, before predecessor {:?} ({:?}) + lag {}",
                    e.id,
                    e.lifespan.start,
                    p.id,
                    ps,
                    p.lag
                );
            }
        }
    }
    Ok(())
}

fn run<M: CameraModel + Clone>(
    m: &M,
    ents: &[Entity],
    ops: &[Op],
    mut each: impl FnMut(&Scene, &Op, Result<(), String>, &Scene) -> R,
) -> R {
    let mut e = Engine::with_model(m.clone());
    e.dispatch(&Command::UpsertEntities {
        entities: ents.to_vec(),
    })
    .map_err(|x| fail(x.to_string()))?;
    for op in ops {
        let before = e.scene().clone();
        let r = e
            .dispatch(&command(&before, op))
            .map(drop)
            .map_err(|x| x.to_string());
        each(&before, op, r, e.scene())?;
    }
    Ok(())
}

pub fn sch_001<M: CameraModel + Clone>(m: &M) {
    check((entities(), ops()), |(ents, ops)| {
        run(m, &ents, &ops, |_, op, r, after| {
            if let (Op::Link(a, b, lag), Ok(())) = (op, &r) {
                let p = after
                    .get(EntityId(*b))
                    .and_then(|e| e.predecessor(EntityId(*a)));
                prop_assert_eq!(p.map(|p| p.lag), Some(*lag), "the link was recorded");
            }
            logic_holds(after)
        })
    });
}

pub fn sch_002<M: CameraModel + Clone>(m: &M) {
    check((entities(), ops()), |(ents, ops)| {
        run(m, &ents, &ops, |before, op, r, after| {
            if r.is_err() {
                prop_assert_eq!(before, after, "a rejected edit changes nothing");
            }
            if let (Op::Link(a, b, _), Err(_)) = (op, &r) {
                let (a, b) = (EntityId(*a), EntityId(*b));
                if a != b && before.get(a).is_some() && before.get(b).is_some() {
                    prop_assert!(
                        depends_on(before.entities(), a, b),
                        "{b:?} → {a:?} was rejected but closes no cycle"
                    );
                }
            }
            prop_assert!(
                basil_core::scene::topological_order(after.entities()).is_some(),
                "the links contain a cycle"
            );
            Ok(())
        })
    });
}

pub fn sch_003<M: CameraModel + Clone>(m: &M) {
    check((entities(), ops()), |(ents, ops)| {
        run(m, &ents, &ops, |before, op, r, after| {
            if r.is_err() {
                return Ok(());
            }
            // The result is the least fixpoint: each start is the later of what was asked for
            // and what its predecessors (as finally dated) require. Nothing moves further than
            // needed, and nothing moves earlier.
            let asked = requested(before, op);
            for e in after.entities() {
                let wanted = asked[&e.id].lifespan.start;
                let required = earliest_start(e, |id| start(after, id));
                let expected = match (wanted, required) {
                    (w, None) => w,
                    (None, r) => r,
                    (Some(w), Some(r)) => Some(w.max(r)),
                };
                prop_assert_eq!(e.lifespan.start, expected, "start of {:?}", e.id);
                let a = &asked[&e.id].lifespan;
                if let (Some(s0), Some(e0), Some(s1), Some(e1)) =
                    (a.start, a.end, e.lifespan.start, e.lifespan.end)
                {
                    prop_assert_eq!(e1.0 - s1.0, e0.0 - s0.0, "duration of {:?}", e.id);
                }
            }
            Ok(())
        })
    });
}

/// SCH-005: removing an element removes it and every link to it, and changes nothing else.
pub fn sch_005<M: CameraModel + Clone>(m: &M) {
    check((entities(), ops()), |(ents, ops)| {
        run(m, &ents, &ops, |before, op, r, after| {
            let Op::Remove(a) = op else { return Ok(()) };
            prop_assert!(r.is_ok(), "removal never fails: {r:?}");
            let gone = EntityId(*a);
            prop_assert!(after.get(gone).is_none());
            prop_assert_eq!(
                after.len(),
                before.len() - usize::from(before.get(gone).is_some())
            );
            for e in after.entities() {
                let mut was = before.get(e.id).cloned().unwrap();
                was.predecessors.retain(|p| p.id != gone);
                prop_assert_eq!(e, &was, "only links to the removed element go");
            }
            logic_holds(after)
        })
    });
}

pub fn sch_004<M: CameraModel + Clone>(m: &M) {
    check((entities(), ops()), |(ents, ops)| {
        run(m, &ents, &ops, |_, _, _, after| {
            let order: HashMap<EntityId, usize> = after
                .installation_order()
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id, i))
                .collect();
            prop_assert_eq!(order.len(), after.len());
            for e in after.entities() {
                for p in &e.predecessors {
                    prop_assert!(
                        order[&p.id] < order[&e.id],
                        "{:?} listed before {:?}",
                        e.id,
                        p.id
                    );
                }
            }
            Ok(())
        })
    });
}

/// GRP-001: random group edits (some nesting a group in itself or under a missing parent).
pub fn grp_001<M: CameraModel + Clone>(m: &M) {
    let edits = proptest::collection::vec(
        (0u32..6, proptest::option::of(0u32..7), any::<bool>()),
        1..25,
    );
    check(
        (edits, proptest::collection::vec(0u32..6, 6)),
        |(edits, homes)| {
            let mut e = Engine::with_model(m.clone());
            let ents: Vec<Entity> = homes
                .iter()
                .enumerate()
                .map(|(i, _)| Entity::boxed(i as u32, "e", DVec3::ZERO, DVec3::ONE, [0.5; 3]))
                .collect();
            e.dispatch(&Command::UpsertEntities { entities: ents })
                .map_err(|x| fail(x.to_string()))?;
            for (id, parent, remove) in edits {
                let before = e.scene().clone();
                if remove && before.group(GroupId(id)).is_some() {
                    e.dispatch(&Command::RemoveGroups {
                        ids: vec![GroupId(id)],
                    })
                    .map_err(|x| fail(x.to_string()))?;
                    let after = e.scene();
                    prop_assert_eq!(
                        after.len(),
                        before.len(),
                        "removing a group keeps its entities"
                    );
                    let removed = before.group(GroupId(id)).unwrap();
                    for x in after.entities() {
                        let old = before.get(x.id).unwrap().group;
                        let want = if old == Some(GroupId(id)) {
                            removed.parent
                        } else {
                            old
                        };
                        prop_assert_eq!(x.group, want, "members move up one level");
                    }
                    for g in after.groups() {
                        let old = before.group(g.id).unwrap().parent;
                        let want = if old == Some(GroupId(id)) {
                            removed.parent
                        } else {
                            old
                        };
                        prop_assert_eq!(g.parent, want, "child groups move up one level");
                    }
                } else {
                    let g = Group {
                        id: GroupId(id),
                        name: format!("g{id}"),
                        parent: parent.map(GroupId),
                    };
                    let r = e.dispatch(&Command::UpsertGroups { groups: vec![g] });
                    if r.is_err() {
                        prop_assert_eq!(&before, e.scene(), "a rejected edit changes nothing");
                    }
                    // Put an entity in the group when it exists.
                    if e.scene().group(GroupId(id)).is_some() {
                        e.dispatch(&Command::SetGroup {
                            ids: vec![EntityId(homes[id as usize % homes.len()])],
                            group: Some(GroupId(id)),
                        })
                        .map_err(|x| fail(x.to_string()))?;
                    }
                }
                prop_assert!(
                    basil_core::scene::groups_form_forest(e.scene().groups()),
                    "groups must form a forest"
                );
            }
            Ok(())
        },
    );
}
