//! The engine: a deterministic reducer over [`Command`]s.
//!
//! `dispatch(command)` either rejects the command (state untouched) or applies it and returns
//! the [`Event`]s describing what changed. A command that changes nothing emits no events and
//! requests no redraw (ENG-001), which is what makes render-on-demand work.

use crate::camera::{
    CameraCommand, CameraError, CameraModel, CameraObservation, TurntableCamera, Viewport,
};
use crate::coords::{Vec3, is_finite_vec};
use crate::geom::Aabb;
use crate::input::{DragMode, InputBindings, InputContext, InputEvent, InputMapper};
use crate::scene::{
    Entity, EntityId, EntityPatch, Group, GroupId, Pose, Predecessor, Scene, System,
    groups_form_forest, systems_are_valid, topological_order,
};
use crate::schedule::{self, DEFAULT_LAG};
use crate::time::Timestamp;
use glam::DQuat;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Every way to change engine state. Serializable, so commands can be logged, replayed, sent
/// over the wire, or stored as test fixtures.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    Camera {
        command: CameraCommand,
    },
    /// Set the 4D evaluation time.
    SetTime {
        time: Timestamp,
    },
    /// Resize the viewport (logical pixels).
    SetViewport {
        width: f64,
        height: f64,
    },
    /// Frame everything that exists at the current time (or the whole scene if nothing does).
    FrameAll,
    /// Insert or replace entities by id. Predecessors must exist (here or in the scene) and
    /// links must not form a cycle; dates are then pushed to satisfy them (SCH-001).
    UpsertEntities {
        entities: Vec<Entity>,
    },
    /// Delete entities, and every install link to them (other dates stay where they are).
    /// Unknown ids are ignored.
    RemoveEntities {
        ids: Vec<EntityId>,
    },
    /// Remove every entity and group.
    ClearScene,
    /// Change an entity's details: name, color, dates, properties.
    UpdateEntity {
        id: EntityId,
        patch: EntityPatch,
    },
    /// Install logic: `to` installs after `from`, at least `lag` seconds later (default one
    /// day). Re-linking changes the lag. Rejected if it would close a cycle (SCH-002). Dates
    /// downstream are pushed later as needed.
    Link {
        from: EntityId,
        to: EntityId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        lag: Option<i64>,
    },
    /// Remove a link. Dates stay where they are.
    Unlink {
        from: EntityId,
        to: EntityId,
    },
    /// Insert or replace groups by id. Parents must exist and groups must form a forest
    /// (GRP-001).
    UpsertGroups {
        groups: Vec<Group>,
    },
    /// Replace every group (for example to restore a snapshot).
    SetGroups {
        groups: Vec<Group>,
    },
    /// Add building systems, or recolor existing ones (matched by name, ignoring case; the
    /// existing spelling is kept). Names must be non-blank and colors within 0..1 (SYS-001).
    UpsertSystems {
        systems: Vec<System>,
    },
    /// Replace every building system (for example to restore a snapshot).
    SetSystems {
        systems: Vec<System>,
    },
    /// Delete groups. Their entities and child groups move up to the nearest surviving
    /// ancestor (or become ungrouped).
    RemoveGroups {
        ids: Vec<GroupId>,
    },
    /// Hide or show entities. Hidden entities aren't drawn, picked or framed; the scene itself
    /// doesn't change (VIS-001).
    SetHidden {
        ids: Vec<EntityId>,
        hidden: bool,
    },
    /// Show every hidden entity.
    ShowAll,
    /// Move entities into a group (`None`: ungrouped).
    SetGroup {
        ids: Vec<EntityId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        group: Option<GroupId>,
    },
    /// Set an entity's position, orientation and size exactly. Edit tools use this: they
    /// compute the target pose from where a drag started, so nothing accumulates.
    SetPose {
        id: EntityId,
        pose: Pose,
    },
    /// Translate entities by `delta` (world axes, meters).
    MoveEntities {
        ids: Vec<EntityId>,
        #[ts(type = "[number, number, number]")]
        delta: Vec3,
    },
    /// Rotate entities by `angle` radians about `axis` through `pivot` (right-hand rule).
    RotateEntities {
        ids: Vec<EntityId>,
        #[ts(type = "[number, number, number]")]
        axis: Vec3,
        angle: f64,
        #[ts(type = "[number, number, number]")]
        pivot: Vec3,
    },
    /// Multiply each entity's size along its own local axes; centers stay put.
    ScaleEntities {
        ids: Vec<EntityId>,
        #[ts(type = "[number, number, number]")]
        factors: Vec3,
    },
}

/// What changed as a result of a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    CameraChanged {
        observation: Box<CameraObservation>,
    },
    TimeChanged {
        time: Timestamp,
    },
    ViewportChanged {
        viewport: Viewport,
    },
    /// Entities were added or removed.
    SceneChanged {
        count: usize,
    },
    /// Existing entities changed (pose, details, group, links, or dates pushed by links).
    EntitiesChanged {
        ids: Vec<EntityId>,
    },
    /// Groups were added, renamed, moved or removed.
    /// The building systems changed.
    SystemsChanged {
        count: usize,
    },
    GroupsChanged {
        count: usize,
    },
    /// Entities were hidden or shown: every hidden entity, sorted.
    VisibilityChanged {
        hidden: Vec<EntityId>,
    },
}

#[derive(Clone, Debug, PartialEq, thiserror::Error, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum EngineError {
    #[error("camera rejected command: {error}")]
    Camera { error: CameraError },
    #[error("viewport must be finite and at least 1x1")]
    InvalidViewport,
    #[error("entity {id:?} is invalid (non-finite placement, size or color)")]
    InvalidEntity { id: EntityId },
    #[error("no entity with id {id:?}")]
    UnknownEntity { id: EntityId },
    #[error("invalid edit: {reason}")]
    InvalidEdit { reason: String },
}

fn invalid(reason: &str) -> EngineError {
    EngineError::InvalidEdit {
        reason: reason.into(),
    }
}

impl From<CameraError> for EngineError {
    fn from(error: CameraError) -> Self {
        EngineError::Camera { error }
    }
}

/// Bounds framed by [`Command::FrameAll`] when the scene is empty.
pub const DEFAULT_FRAME_BOUNDS: Aabb = Aabb {
    min: Vec3::new(-10.0, -10.0, 0.0),
    max: Vec3::new(10.0, 10.0, 5.0),
};

pub struct Engine<M: CameraModel = TurntableCamera> {
    model: M,
    camera: M::State,
    viewport: Viewport,
    scene: Scene,
    time: Timestamp,
    input: InputMapper,
    dirty: bool,
    /// View state, not scene data: entities not drawn, picked or framed.
    hidden: std::collections::BTreeSet<EntityId>,
}

impl Default for Engine<TurntableCamera> {
    fn default() -> Self {
        Engine::with_model(TurntableCamera::default())
    }
}

impl Engine<TurntableCamera> {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Borrowed view of the engine handed to the input mapper.
struct Ctx<'a, M: CameraModel> {
    model: &'a M,
    camera: &'a M::State,
    viewport: Viewport,
    scene: &'a Scene,
    time: Timestamp,
    hidden: &'a std::collections::BTreeSet<EntityId>,
}

impl<M: CameraModel> Ctx<'_, M> {
    fn pick(&self, x: f64, y: f64) -> Option<Vec3> {
        let ray = self
            .model
            .observe(self.camera, &self.viewport)
            .screen_ray(x, y, &self.viewport);
        self.scene
            .raycast_where(&ray, |e| {
                e.lifespan.contains(self.time) && !self.hidden.contains(&e.id)
            })
            .map(|(_, d)| ray.at(d))
            .or_else(|| ray.intersect_plane_z(0.0).map(|t| ray.at(t)))
    }
}

impl<M: CameraModel> InputContext for Ctx<'_, M> {
    fn observation(&self) -> CameraObservation {
        self.model.observe(self.camera, &self.viewport)
    }
    fn viewport(&self) -> Viewport {
        self.viewport
    }
    fn pick(&self, x: f64, y: f64) -> Option<Vec3> {
        Ctx::pick(self, x, y)
    }
}

impl<M: CameraModel> Engine<M> {
    pub fn with_model(model: M) -> Self {
        let camera = model.initial();
        Engine {
            model,
            camera,
            viewport: Viewport::default(),
            scene: Scene::new(),
            time: Timestamp::default(),
            input: InputMapper::default(),
            dirty: true,
            hidden: std::collections::BTreeSet::new(),
        }
    }

    pub fn model(&self) -> &M {
        &self.model
    }

    pub fn camera_state(&self) -> &M::State {
        &self.camera
    }

    pub fn observe(&self) -> CameraObservation {
        self.model.observe(&self.camera, &self.viewport)
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    pub fn time(&self) -> Timestamp {
        self.time
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn bindings(&self) -> &InputBindings {
        &self.input.bindings
    }

    pub fn set_bindings(&mut self, bindings: InputBindings) {
        self.input.bindings = bindings;
    }

    /// Entities that exist at the current time.
    pub fn visible_entities(&self) -> impl Iterator<Item = &Entity> {
        self.scene.visible_at(self.time)
    }

    /// True if state changed since the last [`Engine::mark_drawn`].
    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    pub fn mark_drawn(&mut self) {
        self.dirty = false;
    }

    /// Force a redraw for changes the engine cannot see (for example a device-pixel-ratio
    /// change, or a renderer option toggled by the host).
    pub fn request_redraw(&mut self) {
        self.dirty = true;
    }

    /// True while held keys need continuous `Tick` events.
    pub fn wants_ticks(&self) -> bool {
        self.input.is_moving()
    }

    /// The pivot marker is shown while the user is dragging.
    pub fn pivot_marker_visible(&self) -> bool {
        self.input.drag_mode().is_some()
    }

    pub fn drag_mode(&self) -> Option<DragMode> {
        self.input.drag_mode()
    }

    /// World point under a screen pixel: scene geometry first, then the ground plane z = 0.
    pub fn pick(&self, x: f64, y: f64) -> Option<Vec3> {
        self.ctx().pick(x, y)
    }

    /// Entity under a screen pixel. With `include_inactive`, entities that don't exist at the
    /// current time (for example ghosted future work) are pickable too. Hidden entities never
    /// are.
    pub fn pick_entity(&self, x: f64, y: f64, include_inactive: bool) -> Option<EntityId> {
        let ray = self.observe().screen_ray(x, y, &self.viewport);
        self.scene
            .raycast_where(&ray, |e| {
                !self.hidden.contains(&e.id) && (include_inactive || e.lifespan.contains(self.time))
            })
            .map(|(id, _)| id)
    }

    /// Hidden entities (view state: not drawn, picked or framed).
    pub fn hidden(&self) -> &std::collections::BTreeSet<EntityId> {
        &self.hidden
    }

    pub fn is_hidden(&self, id: EntityId) -> bool {
        self.hidden.contains(&id)
    }

    fn ctx(&self) -> Ctx<'_, M> {
        Ctx {
            model: &self.model,
            camera: &self.camera,
            viewport: self.viewport,
            scene: &self.scene,
            time: self.time,
            hidden: &self.hidden,
        }
    }

    fn camera_changed(&mut self, next: M::State) -> Vec<Event> {
        if next == self.camera {
            return vec![];
        }
        self.camera = next;
        self.dirty = true;
        vec![Event::CameraChanged {
            observation: Box::new(self.observe()),
        }]
    }

    /// Apply one command. On error the engine state is unchanged.
    pub fn dispatch(&mut self, command: &Command) -> Result<Vec<Event>, EngineError> {
        match command {
            Command::Camera { command } => {
                let next = self.model.apply(&self.camera, command, &self.viewport)?;
                Ok(self.camera_changed(next))
            }
            Command::SetTime { time } => {
                if *time == self.time {
                    return Ok(vec![]);
                }
                self.time = *time;
                self.dirty = true;
                Ok(vec![Event::TimeChanged { time: *time }])
            }
            Command::SetViewport { width, height } => {
                let viewport = Viewport::new(*width, *height);
                if !viewport.is_valid() {
                    return Err(EngineError::InvalidViewport);
                }
                if viewport == self.viewport {
                    return Ok(vec![]);
                }
                self.viewport = viewport;
                self.dirty = true;
                Ok(vec![
                    Event::ViewportChanged { viewport },
                    Event::CameraChanged {
                        observation: Box::new(self.observe()),
                    },
                ])
            }
            Command::FrameAll => {
                // What's shown now; else everything shown at any time; else a default.
                let shown = |all_times: bool| {
                    let mut it = self.scene.entities().iter().filter(|e| {
                        !self.hidden.contains(&e.id)
                            && (all_times || e.lifespan.contains(self.time))
                    });
                    let first = it.next()?.world_bounds();
                    Some(it.fold(first, |b, e| b.union(&e.world_bounds())))
                };
                let bounds = shown(false)
                    .or_else(|| shown(true))
                    .unwrap_or(DEFAULT_FRAME_BOUNDS);
                let next = self.model.apply(
                    &self.camera,
                    &CameraCommand::Frame { bounds },
                    &self.viewport,
                )?;
                Ok(self.camera_changed(next))
            }
            Command::UpsertEntities { entities } => {
                if let Some(bad) = entities.iter().find(|e| !e.is_valid()) {
                    return Err(EngineError::InvalidEntity { id: bad.id });
                }
                let mut next = self.scene.entities().to_vec();
                for e in entities {
                    match next.iter_mut().find(|x| x.id == e.id) {
                        Some(slot) => *slot = e.clone(),
                        None => next.push(e.clone()),
                    }
                }
                let ids: std::collections::HashSet<EntityId> = next.iter().map(|e| e.id).collect();
                if let Some(bad) = entities
                    .iter()
                    .find(|e| e.predecessors.iter().any(|p| !ids.contains(&p.id)))
                {
                    return Err(EngineError::InvalidEntity { id: bad.id });
                }
                if topological_order(&next).is_none() {
                    return Err(invalid("the install links would form a cycle"));
                }
                Ok(self.commit(next))
            }
            Command::RemoveEntities { ids } => {
                let gone: std::collections::HashSet<EntityId> = ids.iter().copied().collect();
                let next: Vec<Entity> = self
                    .scene
                    .entities()
                    .iter()
                    .filter(|e| !gone.contains(&e.id))
                    .map(|e| {
                        let mut e = e.clone();
                        e.predecessors.retain(|p| !gone.contains(&p.id));
                        e
                    })
                    .collect();
                self.hidden.retain(|id| !gone.contains(id));
                Ok(self.commit(next))
            }
            Command::ClearScene => {
                if self.scene.is_empty() && self.scene.groups().is_empty() {
                    return Ok(vec![]);
                }
                let had_groups = !self.scene.groups().is_empty();
                self.scene.clear();
                self.dirty = true;
                let mut events = vec![Event::SceneChanged { count: 0 }];
                if had_groups {
                    events.push(Event::GroupsChanged { count: 0 });
                }
                if !self.hidden.is_empty() {
                    self.hidden.clear();
                    events.push(Event::VisibilityChanged { hidden: vec![] });
                }
                Ok(events)
            }
            Command::UpdateEntity { id, patch } => {
                if !patch.is_valid() {
                    return Err(invalid(
                        "details must be finite, and removal must come after installation",
                    ));
                }
                let mut next = self.scene.entities().to_vec();
                let e = next
                    .iter_mut()
                    .find(|e| e.id == *id)
                    .ok_or(EngineError::UnknownEntity { id: *id })?;
                if !patch.apply(e) {
                    return Ok(vec![]);
                }
                Ok(self.commit(next))
            }
            Command::Link { from, to, lag } => {
                let lag = lag.unwrap_or(DEFAULT_LAG);
                if lag < 0 {
                    return Err(invalid("a link's lag can't be negative"));
                }
                for id in [from, to] {
                    if self.scene.get(*id).is_none() {
                        return Err(EngineError::UnknownEntity { id: *id });
                    }
                }
                if schedule::creates_cycle(self.scene.entities(), *from, *to) {
                    return Err(invalid(
                        "that link would make the sequence loop back on itself",
                    ));
                }
                let mut next = self.scene.entities().to_vec();
                let Some(e) = next.iter_mut().find(|e| e.id == *to) else {
                    return Err(EngineError::UnknownEntity { id: *to });
                };
                let link = Predecessor { id: *from, lag };
                match e.predecessors.iter_mut().find(|p| p.id == *from) {
                    Some(p) if *p == link => return Ok(vec![]),
                    Some(p) => *p = link,
                    None => e.predecessors.push(link),
                }
                Ok(self.commit(next))
            }
            Command::Unlink { from, to } => {
                let mut next = self.scene.entities().to_vec();
                let e = next
                    .iter_mut()
                    .find(|e| e.id == *to)
                    .ok_or(EngineError::UnknownEntity { id: *to })?;
                let before = e.predecessors.len();
                e.predecessors.retain(|p| p.id != *from);
                if e.predecessors.len() == before {
                    return Ok(vec![]);
                }
                Ok(self.commit(next))
            }
            Command::UpsertGroups { groups } => {
                let mut next = self.scene.groups().to_vec();
                for g in groups {
                    match next.iter_mut().find(|x| x.id == g.id) {
                        Some(slot) => *slot = g.clone(),
                        None => next.push(g.clone()),
                    }
                }
                self.set_groups(next)
            }
            Command::SetGroups { groups } => self.set_groups(groups.clone()),
            Command::UpsertSystems { systems } => {
                let mut next = self.scene.systems().to_vec();
                for s in systems {
                    let key = s.name.to_lowercase();
                    match next.iter_mut().find(|x| x.name.to_lowercase() == key) {
                        Some(slot) => slot.color = s.color,
                        None => next.push(s.clone()),
                    }
                }
                if !systems_are_valid(systems) {
                    return Err(invalid(
                        "systems need a name (no leading or trailing spaces, unique ignoring case) and a color within 0..1",
                    ));
                }
                self.set_systems(next)
            }
            Command::SetSystems { systems } => self.set_systems(systems.clone()),
            Command::RemoveGroups { ids } => {
                if let Some(id) = ids.iter().find(|id| self.scene.group(**id).is_none()) {
                    return Err(invalid(&format!("no group with id {}", id.0)));
                }
                if ids.is_empty() {
                    return Ok(vec![]);
                }
                // Members and children move up to the nearest ancestor that survives.
                let survivor = |mut g: Option<GroupId>| {
                    while let Some(id) = g.filter(|id| ids.contains(id)) {
                        g = self.scene.group(id).and_then(|x| x.parent);
                    }
                    g
                };
                let groups: Vec<Group> = self
                    .scene
                    .groups()
                    .iter()
                    .filter(|g| !ids.contains(&g.id))
                    .map(|g| Group {
                        parent: survivor(g.parent),
                        ..g.clone()
                    })
                    .collect();
                let entities: Vec<Entity> = self
                    .scene
                    .entities()
                    .iter()
                    .map(|e| Entity {
                        group: survivor(e.group),
                        ..e.clone()
                    })
                    .collect();
                let mut events = self.set_groups(groups)?;
                events.extend(self.commit(entities));
                Ok(events)
            }
            Command::SetHidden { ids, hidden } => {
                if let Some(id) = ids.iter().find(|id| self.scene.get(**id).is_none()) {
                    return Err(EngineError::UnknownEntity { id: *id });
                }
                let mut next = self.hidden.clone();
                for id in ids {
                    if *hidden {
                        next.insert(*id);
                    } else {
                        next.remove(id);
                    }
                }
                Ok(self.set_hidden(next))
            }
            Command::ShowAll => Ok(self.set_hidden(std::collections::BTreeSet::new())),
            Command::SetGroup { ids, group } => {
                if let Some(id) = ids.iter().find(|id| self.scene.get(**id).is_none()) {
                    return Err(EngineError::UnknownEntity { id: *id });
                }
                if let Some(g) = group
                    && self.scene.group(*g).is_none()
                {
                    return Err(invalid(&format!("no group with id {}", g.0)));
                }
                let mut next = self.scene.entities().to_vec();
                for e in next.iter_mut().filter(|e| ids.contains(&e.id)) {
                    e.group = *group;
                }
                Ok(self.commit(next))
            }
            Command::SetPose { id, pose } => {
                // Normalize only when needed: re-normalizing a unit quaternion can flip its last
                // bit, which would turn a repeated SetPose into a spurious edit.
                let rotation = if (pose.rotation.length() - 1.0).abs() < 1e-12 {
                    pose.rotation
                } else {
                    pose.rotation.normalize()
                };
                let pose = Pose { rotation, ..*pose };
                if !pose.is_valid() {
                    return Err(invalid(
                        "pose must be finite, with a non-zero rotation and non-negative size",
                    ));
                }
                let e = self
                    .scene
                    .get_mut(*id)
                    .ok_or(EngineError::UnknownEntity { id: *id })?;
                if e.pose() == pose {
                    return Ok(vec![]);
                }
                e.set_pose(pose);
                Ok(self.edited(vec![*id]))
            }
            Command::MoveEntities { ids, delta } => {
                if !is_finite_vec(*delta) {
                    return Err(invalid("delta must be finite"));
                }
                self.edit_each(ids, *delta == Vec3::ZERO, |p| Pose {
                    origin: p.origin + *delta,
                    ..p
                })
            }
            Command::RotateEntities {
                ids,
                axis,
                angle,
                pivot,
            } => {
                if !is_finite_vec(*axis)
                    || !angle.is_finite()
                    || !is_finite_vec(*pivot)
                    || axis.length() < 1e-12
                {
                    return Err(invalid(
                        "rotation needs a finite non-zero axis, angle and pivot",
                    ));
                }
                let q = DQuat::from_axis_angle(axis.normalize(), *angle);
                self.edit_each(ids, *angle == 0.0, |p| Pose {
                    origin: *pivot + q * (p.origin - *pivot),
                    rotation: (q * p.rotation).normalize(),
                    ..p
                })
            }
            Command::ScaleEntities { ids, factors } => {
                if !is_finite_vec(*factors) || factors.cmple(Vec3::ZERO).any() {
                    return Err(invalid("scale factors must be finite and > 0"));
                }
                self.edit_each(ids, *factors == Vec3::ONE, |p| Pose {
                    size: p.size * *factors,
                    ..p
                })
            }
        }
    }

    /// Apply `edit` to every entity in `ids` (all-or-nothing: unknown ids reject the command).
    fn edit_each(
        &mut self,
        ids: &[EntityId],
        noop: bool,
        edit: impl Fn(Pose) -> Pose,
    ) -> Result<Vec<Event>, EngineError> {
        let next = ids
            .iter()
            .map(|id| match self.scene.get(*id) {
                Some(e) => Ok((*id, edit(e.pose()))),
                None => Err(EngineError::UnknownEntity { id: *id }),
            })
            .collect::<Result<Vec<(EntityId, Pose)>, _>>()?;
        if next.iter().any(|(_, p)| !p.is_valid()) {
            return Err(invalid("the edit would produce a non-finite pose"));
        }
        if noop || ids.is_empty() {
            return Ok(vec![]);
        }
        for (id, pose) in &next {
            if let Some(e) = self.scene.get_mut(*id) {
                e.set_pose(*pose);
            }
        }
        Ok(self.edited(ids.to_vec()))
    }

    /// Replace the entities with `next` (already validated), after pushing dates to satisfy the
    /// install logic. Emits `SceneChanged` if entities were added and `EntitiesChanged` for the
    /// existing ones that differ (nothing if nothing changed).
    fn commit(&mut self, mut next: Vec<Entity>) -> Vec<Event> {
        schedule::reschedule(&mut next);
        let before: std::collections::HashMap<EntityId, &Entity> =
            self.scene.entities().iter().map(|e| (e.id, e)).collect();
        let kept = next.iter().filter(|e| before.contains_key(&e.id)).count();
        let added_or_removed = kept < next.len() || kept < before.len();
        let mut changed: Vec<EntityId> = next
            .iter()
            .filter(|e| before.get(&e.id).is_some_and(|b| *b != *e))
            .map(|e| e.id)
            .collect();
        changed.sort();
        if !added_or_removed && changed.is_empty() {
            return vec![];
        }
        self.scene.set_entities(next);
        self.dirty = true;
        let mut events = Vec::new();
        if added_or_removed {
            events.push(Event::SceneChanged {
                count: self.scene.len(),
            });
        }
        if !changed.is_empty() {
            events.push(Event::EntitiesChanged { ids: changed });
        }
        events
    }

    fn set_hidden(&mut self, next: std::collections::BTreeSet<EntityId>) -> Vec<Event> {
        if next == self.hidden {
            return vec![];
        }
        self.hidden = next;
        self.dirty = true;
        vec![Event::VisibilityChanged {
            hidden: self.hidden.iter().copied().collect(),
        }]
    }

    fn set_groups(&mut self, groups: Vec<Group>) -> Result<Vec<Event>, EngineError> {
        if !groups_form_forest(&groups) {
            return Err(invalid(
                "groups need unique ids and existing parents, and can't contain themselves",
            ));
        }
        if groups == self.scene.groups() {
            return Ok(vec![]);
        }
        self.scene.set_groups(groups);
        self.dirty = true;
        Ok(vec![Event::GroupsChanged {
            count: self.scene.groups().len(),
        }])
    }

    fn set_systems(&mut self, systems: Vec<System>) -> Result<Vec<Event>, EngineError> {
        if !systems_are_valid(&systems) {
            return Err(invalid(
                "systems need a name (no leading or trailing spaces, unique ignoring case) and a color within 0..1",
            ));
        }
        if systems == self.scene.systems() {
            return Ok(vec![]);
        }
        self.scene.set_systems(systems);
        self.dirty = true;
        Ok(vec![Event::SystemsChanged {
            count: self.scene.systems().len(),
        }])
    }

    fn edited(&mut self, ids: Vec<EntityId>) -> Vec<Event> {
        self.dirty = true;
        vec![Event::EntitiesChanged { ids }]
    }

    /// Map an input event through the bindings and dispatch the resulting commands.
    pub fn handle_input(&mut self, event: &InputEvent) -> Result<Vec<Event>, EngineError> {
        let drag_before = self.input.drag_mode();
        let ctx = Ctx {
            model: &self.model,
            camera: &self.camera,
            viewport: self.viewport,
            scene: &self.scene,
            time: self.time,
            hidden: &self.hidden,
        };
        let commands = self.input.map(event, &ctx);
        if self.input.drag_mode() != drag_before {
            // The pivot marker appears or disappears.
            self.dirty = true;
        }
        let mut events = Vec::new();
        for command in &commands {
            events.extend(self.dispatch(command)?);
        }
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Modifiers, PointerButton};

    #[test]
    fn noop_commands_emit_nothing() {
        let mut e = Engine::new();
        e.mark_drawn();
        let t = e.time();
        assert!(
            e.dispatch(&Command::SetTime { time: t })
                .unwrap()
                .is_empty()
        );
        let orbit = Command::Camera {
            command: CameraCommand::Orbit {
                yaw: 0.0,
                pitch: 0.0,
            },
        };
        assert!(e.dispatch(&orbit).unwrap().is_empty());
        assert!(!e.needs_redraw());
    }

    #[test]
    fn rejected_command_leaves_state() {
        let mut e = Engine::new();
        let before = *e.camera_state();
        let bad = Command::Camera {
            command: CameraCommand::Dolly { factor: -1.0 },
        };
        assert!(e.dispatch(&bad).is_err());
        assert_eq!(*e.camera_state(), before);
    }

    #[test]
    fn left_drag_orbits_with_constant_height() {
        let mut e = Engine::new();
        let z0 = e.observe().eye.z;
        let down = InputEvent::PointerDown {
            x: 100.0,
            y: 100.0,
            button: PointerButton::Primary,
            modifiers: Modifiers::default(),
        };
        e.handle_input(&down).unwrap();
        assert!(e.pivot_marker_visible());
        let ev = e
            .handle_input(&InputEvent::PointerMove {
                x: 160.0,
                y: 100.0,
                modifiers: Modifiers::default(),
            })
            .unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(e.observe().eye.z, z0);
        e.handle_input(&InputEvent::PointerUp {
            button: PointerButton::Primary,
        })
        .unwrap();
        assert!(!e.pivot_marker_visible());
    }

    fn key(e: &mut Engine, code: &str, down: bool) {
        let ev = if down {
            InputEvent::KeyDown {
                code: code.into(),
                modifiers: Modifiers::default(),
            }
        } else {
            InputEvent::KeyUp { code: code.into() }
        };
        e.handle_input(&ev).unwrap();
    }

    #[test]
    fn walking_while_turning_traces_a_closed_circle() {
        // Holding W + Q for exactly one full turn (2π / turn_speed seconds), sliced into uneven
        // ticks, must bring the camera back to where it started: the arc is integrated exactly.
        let mut e = Engine::new();
        let start = e.observe();
        key(&mut e, "KeyW", true);
        key(&mut e, "KeyQ", true);
        let full_turn = std::f64::consts::TAU / e.bindings().turn_speed;
        let slices = [0.13, 0.5, 0.07, 1.0, 0.3];
        let total: f64 = slices.iter().sum();
        let mut t = 0.0;
        for dt in slices.iter().cycle() {
            let dt = dt * full_turn / total;
            e.handle_input(&InputEvent::Tick {
                dt: dt.min(full_turn - t),
            })
            .unwrap();
            t += dt;
            if t >= full_turn - 1e-12 {
                break;
            }
        }
        let end = e.observe();
        assert!(
            (end.eye - start.eye).length() < 1e-9,
            "{:?} vs {:?}",
            end.eye,
            start.eye
        );
        assert!((end.forward - start.forward).length() < 1e-9);
        assert_eq!(end.eye.z, start.eye.z);
    }

    #[test]
    fn r_and_f_move_vertically_q_and_e_turn() {
        let mut e = Engine::new();
        let start = e.observe();
        key(&mut e, "KeyR", true);
        e.handle_input(&InputEvent::Tick { dt: 0.5 }).unwrap();
        key(&mut e, "KeyR", false);
        let up = e.observe();
        assert!(up.eye.z > start.eye.z);
        assert_eq!((up.eye.x, up.eye.y), (start.eye.x, start.eye.y));
        key(&mut e, "KeyE", true);
        e.handle_input(&InputEvent::Tick { dt: 0.5 }).unwrap();
        let turned = e.observe();
        assert_eq!(turned.eye, up.eye, "turning moved the eye");
        assert!(
            turned.yaw() < up.yaw(),
            "E should turn right (clockwise from above)"
        );
    }

    #[test]
    fn home_frames_all() {
        let mut e = Engine::new();
        let ev = e
            .handle_input(&InputEvent::KeyDown {
                code: "Home".into(),
                modifiers: Modifiers::default(),
            })
            .unwrap();
        assert!(!ev.is_empty());
        assert!((e.observe().pivot - DEFAULT_FRAME_BOUNDS.center()).length() < 1e-9);
    }

    #[test]
    fn frame_all_on_empty_scene_uses_default_bounds() {
        let mut e = Engine::new();
        e.dispatch(&Command::FrameAll).unwrap();
        let o = e.observe();
        assert!((o.pivot - DEFAULT_FRAME_BOUNDS.center()).length() < 1e-9);
    }

    #[test]
    fn command_json_shape() {
        let c = Command::Camera {
            command: CameraCommand::Orbit {
                yaw: 0.5,
                pitch: 0.0,
            },
        };
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(
            json,
            r#"{"type":"camera","command":{"type":"orbit","yaw":0.5,"pitch":0.0}}"#
        );
    }
}
