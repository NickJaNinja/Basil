//! The scene: entities placed in world space (f64), each with a [`Lifespan`] for 4D, organized
//! in nested [`Group`]s and sequenced by install logic ([`Predecessor`]s).
//!
//! Geometry is a *descriptor* ([`Geometry`]); renderers decide how to tessellate it. New
//! geometry kinds (meshes, IFC solids, point clouds) become new variants.

use crate::coords::{Vec3, is_finite_vec};
use crate::geom::{Aabb, Ray};
use crate::time::{Lifespan, Timestamp};
use glam::{DMat3, DQuat};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct EntityId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct GroupId(pub u32);

/// A named collection of entities and other groups ("Level 2", "Level 2 › Services"). Groups
/// nest through `parent` and form a forest: no group is its own ancestor (GRP-001).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Group {
    pub id: GroupId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<GroupId>,
}

/// Install logic: the entity carrying this installs after entity `id`, at least `lag` seconds
/// later. An entity can have many predecessors; the engine keeps dates consistent with them
/// (SCH-001).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Predecessor {
    pub id: EntityId,
    /// Seconds, ≥ 0.
    #[serde(default)]
    #[ts(type = "number")]
    pub lag: i64,
}

/// A change to an entity's details. Absent fields are left as they are.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct EntityPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<[f32; 3]>,
    /// New install/removal dates. Predecessors still apply: a start earlier than they allow is
    /// pushed later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub lifespan: Option<Lifespan>,
    /// Properties to set; `null` removes one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(as = "Option<BTreeMap<String, Option<PropertyValue>>>", optional)]
    pub properties: BTreeMap<String, Option<PropertyValue>>,
}

impl EntityPatch {
    pub fn is_empty(&self) -> bool {
        *self == EntityPatch::default()
    }

    pub fn is_valid(&self) -> bool {
        self.color.is_none_or(|c| c.iter().all(|x| x.is_finite()))
            && self.lifespan.is_none_or(|l| l.is_valid())
            && self
                .properties
                .values()
                .all(|v| v.as_ref().is_none_or(PropertyValue::is_valid))
    }

    /// Apply to `e`. Returns false if nothing changed.
    pub fn apply(&self, e: &mut Entity) -> bool {
        let before = e.clone();
        if let Some(name) = &self.name {
            e.name.clone_from(name);
        }
        if let Some(color) = self.color {
            e.color = color;
        }
        if let Some(lifespan) = self.lifespan {
            e.lifespan = lifespan;
        }
        for (key, value) in &self.properties {
            match value {
                Some(v) => {
                    e.properties.insert(key.clone(), v.clone());
                }
                None => {
                    e.properties.remove(key);
                }
            }
        }
        *e != before
    }
}

/// A typed property value. Entities carry open-ended property maps (like IFC property sets),
/// so cost, material, trade, supplier, etc. need no engine changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PropertyValue {
    Text {
        value: String,
    },
    /// A quantity, optionally with a unit (`"m³"`, `"kg"`, ...).
    Number {
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        unit: Option<String>,
    },
    /// An amount of money in an ISO 4217 currency (`"USD"`).
    Money {
        amount: f64,
        currency: String,
    },
}

impl PropertyValue {
    pub fn text(value: impl Into<String>) -> Self {
        PropertyValue::Text {
            value: value.into(),
        }
    }

    pub fn number(value: f64, unit: impl Into<String>) -> Self {
        PropertyValue::Number {
            value,
            unit: Some(unit.into()),
        }
    }

    pub fn money(amount: f64, currency: impl Into<String>) -> Self {
        PropertyValue::Money {
            amount,
            currency: currency.into(),
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            PropertyValue::Text { .. } => true,
            PropertyValue::Number { value, .. } => value.is_finite(),
            PropertyValue::Money { amount, .. } => amount.is_finite(),
        }
    }
}

/// How an entity looks when rendered with lighting: a physically based surface description.
/// Optional; renderers fall back to the entity's display color.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Appearance {
    /// sRGB base color, 0..1.
    pub color: [f32; 3],
    /// 0 = mirror-smooth, 1 = fully rough.
    pub roughness: f32,
    /// 0 = dielectric (concrete, paint, plastic), 1 = bare metal.
    pub metallic: f32,
    /// 1 = opaque; less is see-through, like glass (drawn translucent in every view mode, and
    /// casting no shadow).
    #[serde(default = "opaque", skip_serializing_if = "is_opaque")]
    #[ts(as = "Option<f32>", optional)]
    pub opacity: f32,
}

fn opaque() -> f32 {
    1.0
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_opaque(v: &f32) -> bool {
    *v >= 1.0
}

impl Appearance {
    pub const fn new(color: [f32; 3], roughness: f32, metallic: f32) -> Self {
        Appearance {
            color,
            roughness,
            metallic,
            opacity: 1.0,
        }
    }

    /// A see-through material (glazing): `opacity` in 0..1.
    pub const fn glass(color: [f32; 3], opacity: f32) -> Self {
        Appearance {
            color,
            roughness: 0.05,
            metallic: 0.0,
            opacity,
        }
    }

    pub fn is_translucent(&self) -> bool {
        self.opacity < 1.0
    }

    pub fn is_valid(&self) -> bool {
        self.color.iter().all(|c| c.is_finite())
            && (0.0..=1.0).contains(&self.roughness)
            && (0.0..=1.0).contains(&self.metallic)
            && (0.0..=1.0).contains(&self.opacity)
    }
}

/// Property keys with conventional meaning. Hosts may use any other keys.
pub mod props {
    /// [`PropertyValue::Text`]: material or specification.
    pub const MATERIAL: &str = "material";
    /// [`PropertyValue::Money`]: installed cost.
    pub const COST: &str = "cost";
    /// [`PropertyValue::Number`]: quantity with unit (volume, mass, ...).
    pub const QUANTITY: &str = "quantity";
    /// [`PropertyValue::Text`]: building system the entity belongs to; see [`systems`].
    pub const SYSTEM: &str = "system";
    /// [`PropertyValue::Text`]: what kind of element it is; see [`types`].
    pub const TYPE: &str = "type";

    /// Conventional values for [`TYPE`] (matched case-insensitively).
    pub mod types {
        pub const FOOTING: &str = "Footing";
        pub const COLUMN: &str = "Column";
        pub const BEAM: &str = "Beam";
        pub const BRACE: &str = "Brace";
        pub const SLAB: &str = "Slab";
        pub const WALL: &str = "Wall";
        pub const STAIR: &str = "Stair";
        pub const DOOR: &str = "Door";
        pub const WINDOW: &str = "Window";
        pub const PARTITION: &str = "Partition";
        pub const CLADDING: &str = "Cladding";
        pub const DUCT: &str = "Duct";
        pub const PIPE: &str = "Pipe";
        pub const CABLE_TRAY: &str = "Cable tray";
        pub const BUSBAR: &str = "Busbar";
        pub const PANEL: &str = "Electrical panel";
        pub const EQUIPMENT: &str = "Equipment";
        pub const CRANE: &str = "Crane";
        pub const SCAFFOLD: &str = "Scaffold";
        pub const SHORING: &str = "Shoring";
        pub const HOARDING: &str = "Hoarding";
    }

    /// Conventional values for [`SYSTEM`].
    pub mod systems {
        pub const STRUCTURAL: &str = "Structural";
        pub const COLD_WATER: &str = "Domestic cold water";
        pub const HOT_WATER: &str = "Domestic hot water";
        pub const WASTE: &str = "Sanitary waste";
        pub const HVAC: &str = "HVAC";
        pub const ELECTRICAL: &str = "Electrical";
        pub const ARCHITECTURAL: &str = "Architectural";
        pub const TEMPORARY: &str = "Temporary works";
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Geometry {
    /// Axis-aligned box centered on the entity origin.
    Box {
        #[ts(type = "[number, number, number]")]
        size: Vec3,
    },
}

impl Geometry {
    /// Bounds relative to the entity origin.
    pub fn local_bounds(&self) -> Aabb {
        match *self {
            Geometry::Box { size } => Aabb::from_center_size(Vec3::ZERO, size),
        }
    }

    pub fn is_valid(&self) -> bool {
        match *self {
            Geometry::Box { size } => is_finite_vec(size) && size.cmpge(Vec3::ZERO).all(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Entity {
    pub id: EntityId,
    #[serde(default)]
    pub name: String,
    /// World-space placement (f64; may be survey-scale).
    #[ts(type = "[number, number, number]")]
    pub origin: Vec3,
    pub geometry: Geometry,
    /// sRGB color, 0..1.
    pub color: [f32; 3],
    #[serde(default)]
    pub lifespan: Lifespan,
    /// Open-ended typed properties; see [`props`] for conventional keys.
    #[serde(default)]
    pub properties: BTreeMap<String, PropertyValue>,
    /// Render material. Optional: without one, lit rendering uses `color`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub appearance: Option<Appearance>,
    /// Orientation about `origin` as a unit quaternion `[x, y, z, w]` (identity when omitted).
    #[serde(default = "identity", skip_serializing_if = "is_identity")]
    #[ts(as = "Option<[f64; 4]>", optional)]
    pub rotation: DQuat,
    /// The group this entity belongs to. A group that doesn't exist reads as ungrouped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub group: Option<GroupId>,
    /// Install logic: the entities this one installs after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<Predecessor>>", optional)]
    pub predecessors: Vec<Predecessor>,
}

fn identity() -> DQuat {
    DQuat::IDENTITY
}

fn is_identity(q: &DQuat) -> bool {
    *q == DQuat::IDENTITY
}

/// Where a box entity is and how big it is: the part of an entity that edit tools change.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct Pose {
    #[ts(type = "[number, number, number]")]
    pub origin: Vec3,
    /// Unit quaternion `[x, y, z, w]`.
    #[ts(type = "[number, number, number, number]")]
    pub rotation: DQuat,
    /// Box dimensions along the entity's local axes (meters).
    #[ts(type = "[number, number, number]")]
    pub size: Vec3,
}

impl Pose {
    pub fn is_valid(&self) -> bool {
        is_finite_vec(self.origin)
            && is_finite_vec(self.size)
            && self.size.cmpge(Vec3::ZERO).all()
            && self.rotation.is_finite()
            && (self.rotation.length() - 1.0).abs() < 1e-6
    }
}

impl Entity {
    /// A box entity with defaults: always exists, no properties, no material, no rotation.
    pub fn boxed(
        id: u32,
        name: impl Into<String>,
        origin: Vec3,
        size: Vec3,
        color: [f32; 3],
    ) -> Entity {
        Entity {
            id: EntityId(id),
            name: name.into(),
            origin,
            geometry: Geometry::Box { size },
            color,
            lifespan: Lifespan::ALWAYS,
            properties: BTreeMap::new(),
            appearance: None,
            rotation: DQuat::IDENTITY,
            group: None,
            predecessors: Vec::new(),
        }
    }

    /// Box dimensions along the local axes.
    pub fn size(&self) -> Vec3 {
        match self.geometry {
            Geometry::Box { size } => size,
        }
    }

    pub fn pose(&self) -> Pose {
        Pose {
            origin: self.origin,
            rotation: self.rotation,
            size: self.size(),
        }
    }

    pub fn set_pose(&mut self, pose: Pose) {
        self.origin = pose.origin;
        self.rotation = pose.rotation;
        self.geometry = Geometry::Box { size: pose.size };
    }

    /// Corners of the oriented box in world space.
    pub fn world_corners(&self) -> [Vec3; 8] {
        self.geometry
            .local_bounds()
            .corners()
            .map(|c| self.origin + self.rotation * c)
    }
    pub fn property(&self, key: &str) -> Option<&PropertyValue> {
        self.properties.get(key)
    }

    /// Axis-aligned bounds of the (possibly rotated) box.
    pub fn world_bounds(&self) -> Aabb {
        let half = self.size() * 0.5;
        // |R| · half: the AABB half-extents of a rotated box.
        let r = DMat3::from_quat(self.rotation);
        let ext = Vec3::new(
            r.row(0).abs().dot(half),
            r.row(1).abs().dot(half),
            r.row(2).abs().dot(half),
        );
        Aabb::new(self.origin - ext, self.origin + ext)
    }

    /// Distance along `ray` to the oriented box, if hit.
    pub fn intersect_ray(&self, ray: &Ray) -> Option<f64> {
        let inv = self.rotation.inverse();
        let local = Ray {
            origin: inv * (ray.origin - self.origin),
            dir: inv * ray.dir,
        };
        self.geometry.local_bounds().intersect_ray(&local)
    }

    pub fn is_valid(&self) -> bool {
        is_finite_vec(self.origin)
            && self.geometry.is_valid()
            && self.color.iter().all(|c| c.is_finite())
            && self.properties.values().all(PropertyValue::is_valid)
            && self.appearance.is_none_or(|a| a.is_valid())
            && self.rotation.is_finite()
            && (self.rotation.length() - 1.0).abs() < 1e-6
            && self.lifespan.is_valid()
            && self.predecessors_valid()
    }

    /// Lags are non-negative, and no entity is listed twice or as its own predecessor.
    fn predecessors_valid(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.predecessors
            .iter()
            .all(|p| p.lag >= 0 && p.id != self.id && seen.insert(p.id))
    }

    /// The link to `from`, if this entity installs after it.
    pub fn predecessor(&self, from: EntityId) -> Option<&Predecessor> {
        self.predecessors.iter().find(|p| p.id == from)
    }

    /// Text value of a property, if present and textual.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.properties.get(key)? {
            PropertyValue::Text { value } => Some(value),
            _ => None,
        }
    }
}

/// A building system (structure, HVAC, cold water, ...). Entities name theirs in the
/// [`props::SYSTEM`] property; the system gives it a color in system views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
pub struct System {
    pub name: String,
    /// sRGB, 0..1.
    pub color: [f32; 3],
}

impl System {
    pub fn new(name: impl Into<String>, color: [f32; 3]) -> Self {
        System {
            name: name.into(),
            color,
        }
    }

    /// A name with no leading or trailing space, and a color within 0..1.
    pub fn is_valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.trim() == self.name
            && self.color.iter().all(|c| (0.0..=1.0).contains(c))
    }

    /// The conventional systems, colored like common MEP drawings (cold water blue, hot water
    /// red, waste brown, ...). Every new scene starts with these.
    pub fn conventional() -> Vec<System> {
        use props::systems::{
            ARCHITECTURAL, COLD_WATER, ELECTRICAL, HOT_WATER, HVAC, STRUCTURAL, TEMPORARY, WASTE,
        };
        [
            (STRUCTURAL, [0.62, 0.66, 0.72]),
            (COLD_WATER, [0.20, 0.55, 1.00]),
            (HOT_WATER, [0.95, 0.27, 0.22]),
            (WASTE, [0.62, 0.45, 0.22]),
            (HVAC, [0.15, 0.80, 0.70]),
            (ELECTRICAL, [0.98, 0.82, 0.18]),
            (ARCHITECTURAL, [0.62, 0.48, 0.95]),
            (TEMPORARY, [0.98, 0.56, 0.12]),
        ]
        .into_iter()
        .map(|(name, color)| System::new(name, color))
        .collect()
    }
}

/// Whether `systems` are each valid and named uniquely, ignoring case (SYS-001).
pub fn systems_are_valid(systems: &[System]) -> bool {
    let mut seen = HashSet::new();
    systems
        .iter()
        .all(|s| s.is_valid() && seen.insert(s.name.to_lowercase()))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    entities: Vec<Entity>,
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default = "System::conventional")]
    systems: Vec<System>,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            entities: Vec::new(),
            groups: Vec::new(),
            systems: System::conventional(),
        }
    }
}

/// Whether `groups` form a forest: unique ids, parents that exist, and no group nested in
/// itself (GRP-001).
pub fn groups_form_forest(groups: &[Group]) -> bool {
    let parents: HashMap<GroupId, Option<GroupId>> =
        groups.iter().map(|g| (g.id, g.parent)).collect();
    if parents.len() != groups.len() {
        return false;
    }
    groups.iter().all(|g| {
        let mut at = g.parent;
        let mut steps = 0;
        while let Some(p) = at {
            if p == g.id || steps > groups.len() {
                return false;
            }
            match parents.get(&p) {
                Some(next) => at = *next,
                None => return false,
            }
            steps += 1;
        }
        true
    })
}

impl Scene {
    pub fn new() -> Self {
        Scene::default()
    }

    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    pub fn get(&self, id: EntityId) -> Option<&Entity> {
        self.entities.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: EntityId) -> Option<&mut Entity> {
        self.entities.iter_mut().find(|e| e.id == id)
    }

    /// Insert or replace an entity, matched by id.
    pub fn upsert(&mut self, entity: Entity) {
        match self.entities.iter_mut().find(|e| e.id == entity.id) {
            Some(slot) => *slot = entity,
            None => self.entities.push(entity),
        }
    }

    /// Replace every entity (the engine validates and reschedules first).
    pub fn set_entities(&mut self, entities: Vec<Entity>) {
        self.entities = entities;
    }

    pub fn clear(&mut self) {
        self.entities.clear();
        self.groups.clear();
    }

    // ------------------------------------------------------------------ systems

    pub fn systems(&self) -> &[System] {
        &self.systems
    }

    /// The system named `name` (ignoring case).
    pub fn system(&self, name: &str) -> Option<&System> {
        let name = name.trim().to_lowercase();
        self.systems.iter().find(|s| s.name.to_lowercase() == name)
    }

    /// Replace every system (the engine checks [`systems_are_valid`] first).
    pub fn set_systems(&mut self, systems: Vec<System>) {
        self.systems = systems;
    }

    // ------------------------------------------------------------------ groups

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// Replace every group (the engine checks [`groups_form_forest`] first).
    pub fn set_groups(&mut self, groups: Vec<Group>) {
        self.groups = groups;
    }

    /// The groups containing `id`, outermost first, ending with `id` itself. Empty for an
    /// unknown group.
    pub fn group_path(&self, id: GroupId) -> Vec<&Group> {
        let mut path = Vec::new();
        let mut at = self.group(id);
        while let Some(g) = at {
            if path.len() > self.groups.len() {
                break;
            }
            path.push(g);
            at = g.parent.and_then(|p| self.group(p));
        }
        path.reverse();
        path
    }

    /// `"Level 2 › Services"`, or `None` for an unknown group.
    pub fn group_label(&self, id: GroupId) -> Option<String> {
        let path = self.group_path(id);
        (!path.is_empty()).then(|| {
            path.iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(" › ")
        })
    }

    /// The entity's group, if it exists.
    pub fn group_of(&self, e: &Entity) -> Option<&Group> {
        e.group.and_then(|g| self.group(g))
    }

    /// Whether `group` is `ancestor` or nested (at any depth) inside it.
    pub fn is_within(&self, group: GroupId, ancestor: GroupId) -> bool {
        self.group_path(group).iter().any(|g| g.id == ancestor)
    }

    /// Entities whose group is `group` or nested inside it.
    pub fn members(&self, group: GroupId) -> impl Iterator<Item = &Entity> {
        self.entities
            .iter()
            .filter(move |e| e.group.is_some_and(|g| self.is_within(g, group)))
    }

    // ------------------------------------------------------------------ install logic

    /// Entities that install directly after `id`.
    pub fn successors(&self, id: EntityId) -> impl Iterator<Item = &Entity> {
        self.entities
            .iter()
            .filter(move |e| e.predecessor(id).is_some())
    }

    /// Entities that exist at `t`. A pure function of the scene and `t`.
    pub fn visible_at(&self, t: Timestamp) -> impl Iterator<Item = &Entity> {
        self.entities.iter().filter(move |e| e.lifespan.contains(t))
    }

    /// Bounds of every entity, regardless of time.
    pub fn bounds(&self) -> Option<Aabb> {
        Self::union_bounds(self.entities.iter())
    }

    /// Bounds of the entities that exist at `t`.
    pub fn bounds_at(&self, t: Timestamp) -> Option<Aabb> {
        Self::union_bounds(self.visible_at(t))
    }

    fn union_bounds<'a>(mut it: impl Iterator<Item = &'a Entity>) -> Option<Aabb> {
        let first = it.next()?.world_bounds();
        Some(it.fold(first, |acc, e| acc.union(&e.world_bounds())))
    }

    /// Installation order: every entity after its predecessors (SCH-003), otherwise by
    /// lifespan start (no start = existing, first), ties broken by id. Index 0 is installed
    /// first.
    pub fn installation_order(&self) -> Vec<&Entity> {
        match topological_order(&self.entities) {
            Some(order) => order.into_iter().map(|i| &self.entities[i]).collect(),
            None => {
                let mut v: Vec<&Entity> = self.entities.iter().collect();
                v.sort_by_key(|e| install_key(e));
                v
            }
        }
    }

    /// Nearest entity hit by `ray` among those that exist at `t`: `(id, distance)`.
    pub fn raycast(&self, ray: &Ray, t: Timestamp) -> Option<(EntityId, f64)> {
        Self::nearest_hit(self.visible_at(t), ray)
    }

    /// Nearest entity hit by `ray` among those `pick` accepts.
    pub fn raycast_where(
        &self,
        ray: &Ray,
        pick: impl Fn(&Entity) -> bool,
    ) -> Option<(EntityId, f64)> {
        Self::nearest_hit(self.entities.iter().filter(|e| pick(e)), ray)
    }

    /// Nearest entity hit by `ray`, regardless of time (for example ghosted future work).
    pub fn raycast_any(&self, ray: &Ray) -> Option<(EntityId, f64)> {
        Self::nearest_hit(self.entities.iter(), ray)
    }

    fn nearest_hit<'a>(it: impl Iterator<Item = &'a Entity>, ray: &Ray) -> Option<(EntityId, f64)> {
        it.filter_map(|e| e.intersect_ray(ray).map(|d| (e.id, d)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }
}

fn install_key(e: &Entity) -> (Timestamp, EntityId) {
    (e.lifespan.start.unwrap_or(Timestamp::MIN), e.id)
}

/// Indices of `entities` with every entity after its predecessors, otherwise earliest start
/// first (ties by id). `None` if the predecessor links contain a cycle. Links to entities that
/// aren't in the slice are ignored.
pub fn topological_order(entities: &[Entity]) -> Option<Vec<usize>> {
    let index: HashMap<EntityId, usize> = entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();
    let mut waiting = vec![0usize; entities.len()];
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); entities.len()];
    for (i, e) in entities.iter().enumerate() {
        for p in &e.predecessors {
            if let Some(&j) = index.get(&p.id) {
                waiting[i] += 1;
                successors[j].push(i);
            }
        }
    }
    let key = |i: usize| std::cmp::Reverse((install_key(&entities[i]), i));
    let mut ready: BinaryHeap<_> = (0..entities.len())
        .filter(|&i| waiting[i] == 0)
        .map(key)
        .collect();
    let mut order = Vec::with_capacity(entities.len());
    while let Some(std::cmp::Reverse((_, i))) = ready.pop() {
        order.push(i);
        for &s in &successors[i] {
            waiting[s] -= 1;
            if waiting[s] == 0 {
                ready.push(key(s));
            }
        }
    }
    (order.len() == entities.len()).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(id: u32, origin: Vec3, lifespan: Lifespan) -> Entity {
        Entity {
            lifespan,
            ..Entity::boxed(id, "", origin, Vec3::splat(2.0), [0.5; 3])
        }
    }

    #[test]
    fn rotated_box_bounds_and_picking() {
        // A 10 × 1 × 1 beam rotated 90° about Z lies along Y.
        let mut e = Entity::boxed(1, "beam", Vec3::ZERO, Vec3::new(10.0, 1.0, 1.0), [1.0; 3]);
        e.rotation = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let b = e.world_bounds();
        assert!(
            (b.size() - Vec3::new(1.0, 10.0, 1.0)).length() < 1e-9,
            "{:?}",
            b.size()
        );
        // A ray along X at y = 3 hits the rotated beam; at x-offset 3 along Y-ray... misses.
        assert!(
            e.intersect_ray(&Ray::new(Vec3::new(-20.0, 3.0, 0.0), Vec3::X))
                .is_some()
        );
        assert!(
            e.intersect_ray(&Ray::new(Vec3::new(3.0, -20.0, 0.0), Vec3::Y))
                .is_none()
        );
        // 45°: the AABB grows, and a ray through an AABB corner misses the box itself.
        e.rotation = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_4);
        let b = e.world_bounds();
        let corner = Vec3::new(b.max.x - 0.05, b.min.y + 0.05, 0.0);
        assert!(
            e.intersect_ray(&Ray::new(corner + Vec3::Z * 10.0, -Vec3::Z))
                .is_none()
        );
    }

    #[test]
    fn raycast_any_includes_inactive_entities() {
        let mut s = Scene::new();
        s.upsert(boxed(1, Vec3::X * 5.0, Lifespan::from(Timestamp(100))));
        let ray = Ray::new(Vec3::ZERO, Vec3::X);
        assert_eq!(s.raycast(&ray, Timestamp(0)), None);
        assert_eq!(s.raycast_any(&ray).map(|h| h.0), Some(EntityId(1)));
    }

    #[test]
    fn installation_order_follows_schedule() {
        let mut s = Scene::new();
        s.upsert(boxed(1, Vec3::ZERO, Lifespan::from(Timestamp(50))));
        s.upsert(boxed(2, Vec3::ZERO, Lifespan::ALWAYS));
        s.upsert(boxed(3, Vec3::ZERO, Lifespan::from(Timestamp(10))));
        s.upsert(boxed(4, Vec3::ZERO, Lifespan::from(Timestamp(10))));
        let ids: Vec<u32> = s.installation_order().iter().map(|e| e.id.0).collect();
        assert_eq!(ids, [2, 3, 4, 1]);
    }

    #[test]
    fn properties_round_trip_and_validate() {
        let mut e = boxed(1, Vec3::ZERO, Lifespan::ALWAYS);
        e.properties
            .insert(props::COST.into(), PropertyValue::money(1600.0, "USD"));
        e.properties
            .insert(props::QUANTITY.into(), PropertyValue::number(358.0, "kg"));
        let json = serde_json::to_string(&e).unwrap();
        assert!(
            json.contains(r#""cost":{"type":"money","amount":1600.0,"currency":"USD"}"#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<Entity>(&json).unwrap(), e);
        e.properties
            .insert("bad".into(), PropertyValue::money(f64::NAN, "USD"));
        assert!(!e.is_valid());
    }

    #[test]
    fn visibility_follows_lifespan() {
        let mut s = Scene::new();
        s.upsert(boxed(
            1,
            Vec3::ZERO,
            Lifespan::between(Timestamp(0), Timestamp(10)),
        ));
        s.upsert(boxed(2, Vec3::X * 5.0, Lifespan::ALWAYS));
        assert_eq!(s.visible_at(Timestamp(5)).count(), 2);
        assert_eq!(s.visible_at(Timestamp(10)).count(), 1);
    }

    #[test]
    fn raycast_picks_nearest_visible() {
        let mut s = Scene::new();
        s.upsert(boxed(1, Vec3::X * 5.0, Lifespan::ALWAYS));
        s.upsert(boxed(2, Vec3::X * 10.0, Lifespan::ALWAYS));
        let ray = Ray::new(Vec3::ZERO, Vec3::X);
        assert_eq!(
            s.raycast(&ray, Timestamp(0)).map(|h| h.0),
            Some(EntityId(1))
        );
        s.upsert(boxed(1, Vec3::X * 5.0, Lifespan::from(Timestamp(100))));
        assert_eq!(
            s.raycast(&ray, Timestamp(0)).map(|h| h.0),
            Some(EntityId(2))
        );
    }

    #[test]
    fn installation_order_puts_predecessors_first() {
        let mut s = Scene::new();
        // 1 installs after 3: both are dated day 10, and 1 has the lower id, but logic wins.
        s.upsert(Entity {
            predecessors: vec![Predecessor {
                id: EntityId(3),
                lag: 0,
            }],
            ..boxed(1, Vec3::ZERO, Lifespan::from(Timestamp(10)))
        });
        s.upsert(boxed(2, Vec3::ZERO, Lifespan::from(Timestamp(5))));
        s.upsert(boxed(3, Vec3::ZERO, Lifespan::from(Timestamp(10))));
        let ids: Vec<u32> = s.installation_order().iter().map(|e| e.id.0).collect();
        assert_eq!(ids, [2, 3, 1]);
    }

    #[test]
    fn groups_nest_and_label() {
        let mut s = Scene::new();
        let g = |id, name: &str, parent: Option<u32>| Group {
            id: GroupId(id),
            name: name.into(),
            parent: parent.map(GroupId),
        };
        let groups = vec![g(1, "Level 2", None), g(2, "Services", Some(1))];
        assert!(groups_form_forest(&groups));
        s.set_groups(groups);
        assert_eq!(s.group_label(GroupId(2)).unwrap(), "Level 2 › Services");
        assert!(s.is_within(GroupId(2), GroupId(1)));
        assert!(!s.is_within(GroupId(1), GroupId(2)));
        s.upsert(Entity {
            group: Some(GroupId(2)),
            ..boxed(1, Vec3::ZERO, Lifespan::ALWAYS)
        });
        assert_eq!(
            s.members(GroupId(1)).count(),
            1,
            "members include nested groups"
        );
        assert!(!groups_form_forest(&[
            g(1, "a", Some(2)),
            g(2, "b", Some(1))
        ]));
        assert!(!groups_form_forest(&[g(1, "a", Some(9))]));
        assert!(!groups_form_forest(&[g(1, "a", None), g(1, "b", None)]));
    }

    #[test]
    fn predecessor_lists_validate() {
        let link = |id, lag| Predecessor {
            id: EntityId(id),
            lag,
        };
        let with = |p: Vec<Predecessor>| Entity {
            predecessors: p,
            ..boxed(1, Vec3::ZERO, Lifespan::ALWAYS)
        };
        assert!(with(vec![link(2, 0), link(3, 86_400)]).is_valid());
        assert!(!with(vec![link(1, 0)]).is_valid(), "self link");
        assert!(!with(vec![link(2, 0), link(2, 5)]).is_valid(), "duplicate");
        assert!(!with(vec![link(2, -1)]).is_valid(), "negative lag");
    }

    #[test]
    fn upsert_replaces_by_id() {
        let mut s = Scene::new();
        s.upsert(boxed(1, Vec3::ZERO, Lifespan::ALWAYS));
        s.upsert(boxed(1, Vec3::ONE, Lifespan::ALWAYS));
        assert_eq!(s.len(), 1);
        assert_eq!(s.entities()[0].origin, Vec3::ONE);
    }
}
