//! Ready-made construction elements for the Insert tool. Each has a typical size, building
//! system, material, render material and unit rate, so a placed element arrives described and
//! priced: quantity and cost follow from its size (per each, per meter, per m² or per m³).

use crate::kind::Kind;
use basil_core::props::{self, systems};
use basil_core::{Appearance, Entity, EntityId, Pose, PropertyValue, Vec3};
use glam::DQuat;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    General,
    Structure,
    Architecture,
    Services,
    Temporary,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::General,
        Category::Structure,
        Category::Architecture,
        Category::Services,
        Category::Temporary,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::General => "General",
            Category::Structure => "Structure",
            Category::Architecture => "Architecture",
            Category::Services => "Services",
            Category::Temporary => "Temporary works",
        }
    }
}

/// How an asset's quantity (and so its cost) is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// Per piece.
    Each,
    /// Per meter of its longest side.
    Length,
    /// Per m² of its two longest sides (walls, partitions).
    Area,
    /// Per m³ (concrete).
    Volume,
}

/// A ready-made element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Asset {
    /// Stable identifier (`"doorway"`), for actions and scripts.
    pub id: &'static str,
    /// Display name; placed elements are numbered from it ("Doorway 2").
    pub name: &'static str,
    pub category: Category,
    /// What it is (sets [`props::TYPE`] on placed elements).
    pub kind: Kind,
    /// Width × depth × height along its own axes (meters).
    pub size: [f64; 3],
    /// Lean about its own Y axis (degrees): struts and braces are diagonal.
    pub lean: f64,
    pub system: Option<&'static str>,
    pub material: &'static str,
    /// Installed cost per unit of `measure` (USD).
    pub rate: f64,
    pub measure: Measure,
    pub appearance: Appearance,
}

const CONCRETE: Appearance = Appearance::new([0.66, 0.65, 0.62], 0.9, 0.0);
const STEEL: Appearance = Appearance::new([0.58, 0.27, 0.17], 0.55, 0.15);
const GALVANIZED: Appearance = Appearance::new([0.78, 0.80, 0.83], 0.4, 1.0);
const COPPER: Appearance = Appearance::new([0.93, 0.62, 0.52], 0.35, 1.0);
const PVC: Appearance = Appearance::new([0.86, 0.86, 0.84], 0.55, 0.0);
const GYPSUM: Appearance = Appearance::new([0.92, 0.91, 0.88], 0.95, 0.0);
const TIMBER: Appearance = Appearance::new([0.62, 0.42, 0.25], 0.7, 0.0);
const GLAZING: Appearance = Appearance::glass([0.78, 0.88, 0.92], 0.1);
const ENCLOSURE: Appearance = Appearance::new([0.52, 0.55, 0.58], 0.5, 0.6);
const SAFETY: Appearance = Appearance::new([0.95, 0.74, 0.12], 0.45, 0.1);
const PLAIN: Appearance = Appearance::new([0.74, 0.73, 0.70], 0.8, 0.0);

/// One catalog row.
#[expect(clippy::too_many_arguments, reason = "one argument per catalog column")]
const fn asset(
    id: &'static str,
    name: &'static str,
    category: Category,
    kind: Kind,
    size: [f64; 3],
    system: Option<&'static str>,
    material: &'static str,
    rate: f64,
    measure: Measure,
    appearance: Appearance,
) -> Asset {
    Asset {
        id,
        name,
        category,
        kind,
        size,
        lean: 0.0,
        system,
        material,
        rate,
        measure,
        appearance,
    }
}

use Category::{Architecture, General, Services, Structure, Temporary};
use Measure::{Area, Each, Length, Volume};

/// Everything the Insert tool offers, by category.
pub const CATALOG: &[Asset] = &[
    asset(
        "block",
        "Block",
        General,
        Kind::Generic,
        [1.0, 1.0, 1.0],
        None,
        "Unspecified",
        0.0,
        Each,
        PLAIN,
    ),
    // Structure
    asset(
        "column",
        "Concrete column",
        Structure,
        Kind::Column,
        [0.4, 0.4, 3.0],
        Some(systems::STRUCTURAL),
        "C40/50 concrete, 400 × 400",
        3300.0,
        Volume,
        CONCRETE,
    ),
    asset(
        "steel-column",
        "Steel column",
        Structure,
        Kind::Column,
        [0.31, 0.31, 3.6],
        Some(systems::STRUCTURAL),
        "W310×97, S355 steel",
        420.0,
        Length,
        STEEL,
    ),
    asset(
        "beam",
        "Steel beam",
        Structure,
        Kind::Beam,
        [6.0, 0.18, 0.41],
        Some(systems::STRUCTURAL),
        "W410×60, S355 steel",
        380.0,
        Length,
        STEEL,
    ),
    Asset {
        lean: 45.0,
        ..asset(
            "strut",
            "Steel strut",
            Structure,
            Kind::Brace,
            [0.15, 0.15, 4.24],
            Some(systems::STRUCTURAL),
            "HSS 152×152×9.5 brace",
            260.0,
            Length,
            STEEL,
        )
    },
    asset(
        "wall",
        "Concrete wall",
        Structure,
        Kind::Wall,
        [4.0, 0.2, 3.0],
        Some(systems::STRUCTURAL),
        "C32/40 concrete, 200 mm",
        2800.0,
        Volume,
        CONCRETE,
    ),
    asset(
        "slab",
        "Slab panel",
        Structure,
        Kind::Slab,
        [6.0, 6.0, 0.25],
        Some(systems::STRUCTURAL),
        "C32/40 post-tensioned slab, 250 mm",
        2600.0,
        Volume,
        CONCRETE,
    ),
    asset(
        "footing",
        "Pad footing",
        Structure,
        Kind::Footing,
        [1.8, 1.8, 0.6],
        Some(systems::STRUCTURAL),
        "C30/37 reinforced concrete",
        2400.0,
        Volume,
        CONCRETE,
    ),
    asset(
        "stair",
        "Stair flight",
        Structure,
        Kind::Stair,
        [1.2, 3.6, 1.8],
        Some(systems::STRUCTURAL),
        "Precast concrete stair, 1200 wide",
        6200.0,
        Each,
        CONCRETE,
    ),
    // Architecture
    asset(
        "doorway",
        "Doorway",
        Architecture,
        Kind::Door,
        [1.0, 0.15, 2.2],
        Some(systems::ARCHITECTURAL),
        "Hollow metal frame, solid-core door",
        1450.0,
        Each,
        TIMBER,
    ),
    asset(
        "double-doorway",
        "Double doorway",
        Architecture,
        Kind::Door,
        [1.8, 0.15, 2.2],
        Some(systems::ARCHITECTURAL),
        "Hollow metal frame, pair of solid-core doors",
        2600.0,
        Each,
        TIMBER,
    ),
    asset(
        "window",
        "Window",
        Architecture,
        Kind::Window,
        [1.5, 0.12, 1.2],
        Some(systems::ARCHITECTURAL),
        "Aluminum frame, double glazing",
        980.0,
        Each,
        GLAZING,
    ),
    asset(
        "partition",
        "Stud partition",
        Architecture,
        Kind::Partition,
        [3.0, 0.12, 3.0],
        Some(systems::ARCHITECTURAL),
        "Metal stud, two layers of gypsum board",
        95.0,
        Area,
        GYPSUM,
    ),
    // Services
    asset(
        "duct",
        "Supply duct",
        Services,
        Kind::Duct,
        [3.0, 0.6, 0.4],
        Some(systems::HVAC),
        "Galvanized steel duct, 600 × 400",
        210.0,
        Length,
        GALVANIZED,
    ),
    asset(
        "air-handler",
        "Air handler",
        Services,
        Kind::Equipment,
        [3.0, 1.5, 1.8],
        Some(systems::HVAC),
        "Packaged air handler, 10,000 m³/h",
        38000.0,
        Each,
        GALVANIZED,
    ),
    asset(
        "water-pipe",
        "Water pipe",
        Services,
        Kind::Pipe,
        [3.0, 0.1, 0.1],
        Some(systems::COLD_WATER),
        "Copper type L, 100 mm",
        120.0,
        Length,
        COPPER,
    ),
    asset(
        "waste-pipe",
        "Waste pipe",
        Services,
        Kind::Pipe,
        [3.0, 0.15, 0.15],
        Some(systems::WASTE),
        "PVC DWV, 150 mm",
        85.0,
        Length,
        PVC,
    ),
    asset(
        "cable-tray",
        "Cable tray",
        Services,
        Kind::CableTray,
        [3.0, 0.3, 0.1],
        Some(systems::ELECTRICAL),
        "Galvanized ladder tray, 300 mm",
        70.0,
        Length,
        GALVANIZED,
    ),
    asset(
        "electrical-panel",
        "Electrical panel",
        Services,
        Kind::Panel,
        [0.6, 0.25, 1.2],
        Some(systems::ELECTRICAL),
        "400 A distribution board",
        4800.0,
        Each,
        ENCLOSURE,
    ),
    // Temporary works
    asset(
        "scaffold",
        "Scaffold bay",
        Temporary,
        Kind::Scaffold,
        [2.5, 1.0, 2.0],
        Some(systems::TEMPORARY),
        "System scaffold, one lift",
        340.0,
        Each,
        GALVANIZED,
    ),
    asset(
        "shoring-prop",
        "Shoring prop",
        Temporary,
        Kind::Shoring,
        [0.12, 0.12, 3.0],
        Some(systems::TEMPORARY),
        "Adjustable steel prop",
        45.0,
        Each,
        SAFETY,
    ),
    asset(
        "hoarding",
        "Site hoarding",
        Temporary,
        Kind::Hoarding,
        [3.6, 0.05, 2.4],
        Some(systems::TEMPORARY),
        "Plywood hoarding panel",
        180.0,
        Each,
        TIMBER,
    ),
];

/// The asset with this id.
pub fn asset_by_id(id: &str) -> Option<&'static Asset> {
    CATALOG.iter().find(|a| a.id == id)
}

/// The plain 1 m block.
pub fn block() -> &'static Asset {
    &CATALOG[0]
}

impl Asset {
    pub fn size(&self) -> Vec3 {
        Vec3::from(self.size)
    }

    pub fn rotation(&self) -> DQuat {
        DQuat::from_rotation_y(self.lean.to_radians())
    }

    /// "0.4 × 0.4 × 3.0 m".
    pub fn dimensions(&self) -> String {
        let [w, d, h] = self.size;
        format!("{} × {} × {} m", trim(w), trim(d), trim(h))
    }

    /// Quantity (with unit) and cost of one placed at `size`.
    pub fn quantity(&self, size: Vec3) -> (f64, &'static str) {
        let mut s = size.to_array();
        s.sort_by(|a, b| b.total_cmp(a));
        let round = |v: f64, places: i32| {
            let k = 10f64.powi(places);
            (v * k).round() / k
        };
        match self.measure {
            Each => (1.0, "ea"),
            Length => (round(s[0], 2), "m"),
            Area => (round(s[0] * s[1], 2), "m²"),
            Volume => (round(size.x * size.y * size.z, 3), "m³"),
        }
    }

    /// A new element of this kind with `pose` (its size may differ from the catalog's).
    pub fn entity(&self, id: EntityId, name: &str, pose: Pose) -> Entity {
        let mut e = Entity::boxed(id.0, name, pose.origin, pose.size, self.appearance.color);
        e.set_pose(pose);
        if self.id != "block" {
            e.appearance = Some(self.appearance);
            let (quantity, unit) = self.quantity(pose.size);
            let mut p = BTreeMap::new();
            if let Some(system) = self.system {
                p.insert(props::SYSTEM.into(), PropertyValue::text(system));
            }
            p.insert(props::MATERIAL.into(), PropertyValue::text(self.material));
            p.insert(
                props::QUANTITY.into(),
                PropertyValue::number(quantity, unit),
            );
            let cost = if self.measure == Each {
                self.rate
            } else {
                (self.rate * quantity).round()
            };
            p.insert(props::COST.into(), PropertyValue::money(cost, "USD"));
            if self.kind != Kind::Generic {
                p.insert(props::TYPE.into(), PropertyValue::text(self.kind.label()));
            }
            e.properties = p;
        }
        e
    }
}

fn trim(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0');
    s.strip_suffix('.')
        .map_or(s.to_string(), |s| format!("{s}.0"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_is_valid_and_unique() {
        let mut ids = std::collections::HashSet::new();
        for a in CATALOG {
            assert!(ids.insert(a.id), "duplicate id {}", a.id);
            assert!(a.size.iter().all(|s| *s > 0.0), "{}", a.id);
            let pose = Pose {
                origin: Vec3::new(1.0, 2.0, 3.0),
                rotation: a.rotation(),
                size: a.size(),
            };
            let e = a.entity(EntityId(7), a.name, pose);
            assert!(e.is_valid(), "{}", a.id);
            assert_eq!(Kind::of(&e), a.kind, "{} is placed as its type", a.id);
            assert!(
                a.kind != Kind::Generic || a.id == "block",
                "{} has a type",
                a.id
            );
            if let Some(system) = a.system {
                assert!(
                    basil_core::System::conventional()
                        .iter()
                        .any(|s| s.name == system),
                    "{}: unknown system",
                    a.id
                );
            }
        }
        assert!(CATALOG.iter().any(|a| a.id == "doorway"));
        assert!(CATALOG.iter().any(|a| a.id == "strut" && a.lean != 0.0));
    }

    #[test]
    fn quantities_and_costs_follow_the_size() {
        let column = asset_by_id("column").unwrap();
        assert_eq!(column.quantity(column.size()), (0.48, "m³"));
        let e = column.entity(
            EntityId(1),
            "Concrete column 1",
            Pose {
                origin: Vec3::ZERO,
                rotation: DQuat::IDENTITY,
                size: Vec3::new(0.4, 0.4, 6.0),
            },
        );
        assert_eq!(
            e.properties.get(props::COST),
            Some(&PropertyValue::money(3168.0, "USD")),
            "twice as tall, twice the concrete"
        );
        let door = asset_by_id("doorway").unwrap();
        assert_eq!(door.quantity(door.size()), (1.0, "ea"));
        assert_eq!(door.dimensions(), "1.0 × 0.15 × 2.2 m");
        assert_eq!(
            asset_by_id("partition")
                .unwrap()
                .quantity(Vec3::new(3.0, 0.12, 3.0)),
            (9.0, "m²")
        );
        assert!(
            block()
                .entity(
                    EntityId(1),
                    "Block 1",
                    Pose {
                        origin: Vec3::ZERO,
                        rotation: DQuat::IDENTITY,
                        size: Vec3::ONE,
                    }
                )
                .properties
                .is_empty()
        );
    }
}
