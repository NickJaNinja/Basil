//! Human-readable descriptions of the scene for inspector panels, lists and tooltips: 4D status,
//! installation order, costs, dates and properties. Every host UI renders the same text.

use crate::kind::Kind;
use basil_core::{Engine, Entity, EntityId, GroupId, PropertyValue, Timestamp, props};
use std::collections::HashMap;

// ------------------------------------------------------------------ formatting

/// `YYYY-MM-DD` (UTC) for a timestamp.
pub fn date(t: Timestamp) -> String {
    let (y, m, d) = civil_from_days(t.0.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a timestamp (UTC).
pub fn civil(t: Timestamp) -> (i64, u32, u32) {
    civil_from_days(t.0.div_euclid(86_400))
}

/// Proleptic Gregorian date from days since 1970-01-01 (H. Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// `1234567.8` → `"1,234,568"`.
pub fn thousands(n: f64) -> String {
    let digits = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0.0 && digits != "0" {
        format!("-{out}")
    } else {
        out
    }
}

fn currency_symbol(code: &str) -> Option<&'static str> {
    match code {
        "USD" => Some("$"),
        "EUR" => Some("€"),
        "GBP" => Some("£"),
        _ => None,
    }
}

/// `"$12,400"`, or `"12,400 CHF"` for currencies without a symbol here.
pub fn money(amount: f64, currency: &str) -> String {
    match currency_symbol(currency) {
        Some(sym) => format!("{sym}{}", thousands(amount)),
        None => format!("{} {currency}", thousands(amount)),
    }
}

/// Compact money: `"$12.4k"`, `"$707k"`, `"$1.2M"`.
pub fn money_short(amount: f64, currency: &str) -> String {
    let (value, suffix) = match amount.abs() {
        a if a >= 1e6 => (amount / 1e6, "M"),
        a if a >= 1e3 => (amount / 1e3, "k"),
        _ => (amount, ""),
    };
    #[expect(
        clippy::bool_to_int_with_if,
        reason = "a choice of 0 or 1 decimal places reads better than usize::from(bool)"
    )]
    let digits = if suffix.is_empty() || value.abs() >= 100.0 {
        0
    } else {
        1
    };
    let sym = currency_symbol(currency).unwrap_or("");
    format!("{sym}{value:.digits$}{suffix}")
}

pub fn property(v: &PropertyValue) -> String {
    match v {
        PropertyValue::Text { value } => value.clone(),
        PropertyValue::Number { value, unit } => {
            let n = if value.fract() == 0.0 {
                thousands(*value)
            } else {
                // Up to three decimals (0.48 m³ of concrete is not 0.5).
                let s = format!("{value:.3}");
                s.trim_end_matches('0').to_string()
            };
            unit.as_deref().map_or(n.clone(), |u| format!("{n} {u}"))
        }
        PropertyValue::Money { amount, currency } => money(*amount, currency),
    }
}

/// Property key → label: `"material"` → `"Material"`.
pub fn label(key: &str) -> String {
    let mut c = key.chars();
    c.next()
        .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The entity's cost property, if it has one.
pub fn cost(e: &Entity) -> Option<(f64, &str)> {
    match e.property(props::COST)? {
        PropertyValue::Money { amount, currency } => Some((*amount, currency.as_str())),
        _ => None,
    }
}

// ------------------------------------------------------------------ 4D status

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Upcoming,
    Installed,
    Removed,
}

impl Status {
    pub fn of(e: &Entity, t: Timestamp) -> Status {
        if e.lifespan.start.is_some_and(|s| t < s) {
            Status::Upcoming
        } else if e.lifespan.end.is_some_and(|end| t >= end) {
            Status::Removed
        } else {
            Status::Installed
        }
    }

    /// Stable identifier (`"upcoming"`, `"installed"`, `"removed"`), e.g. for CSS classes.
    pub fn id(self) -> &'static str {
        match self {
            Status::Upcoming => "upcoming",
            Status::Installed => "installed",
            Status::Removed => "removed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Upcoming => "Not yet installed",
            Status::Installed => "In place",
            Status::Removed => "Removed",
        }
    }
}

// ------------------------------------------------------------------ views of the scene

/// One row of the entity list, in installation order.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRow {
    pub id: EntityId,
    /// 1-based installation order.
    pub order: usize,
    pub name: String,
    /// Element type, for its icon.
    pub kind: Kind,
    /// Compact cost (`"$12.4k"`), or empty.
    pub cost: String,
    pub status: Status,
    /// Hidden from view.
    pub hidden: bool,
}

/// The scene in installation order with each entity's status at the current time.
pub fn entity_list(engine: &Engine) -> Vec<ListRow> {
    let t = engine.time();
    engine
        .scene()
        .installation_order()
        .into_iter()
        .enumerate()
        .map(|(i, e)| ListRow {
            id: e.id,
            order: i + 1,
            name: e.name.clone(),
            kind: Kind::of(e),
            cost: cost(e).map_or(String::new(), |(a, c)| money_short(a, c)),
            status: Status::of(e, t),
            hidden: engine.is_hidden(e.id),
        })
        .collect()
}

/// A row of the grouped entity list: groups (with totals) and the entities in them.
#[derive(Clone, Debug, PartialEq)]
pub enum OutlineRow {
    Group {
        id: GroupId,
        name: String,
        /// Nesting depth (0 = top level).
        depth: usize,
        /// Entities in the group, nested groups included.
        count: usize,
        /// Of those, how many are in place at the current time.
        in_place: usize,
        /// Compact total cost, or empty.
        cost: String,
        /// Whether its entities are shown.
        visibility: crate::Visibility,
    },
    Entity {
        row: ListRow,
        depth: usize,
    },
}

/// The scene as a tree: groups nest, and within each level groups and entities are ordered by
/// when they (first) install. Entities without a group (or with a missing one) sit at the top.
pub fn outline(engine: &Engine) -> Vec<OutlineRow> {
    let scene = engine.scene();
    let rows: HashMap<EntityId, ListRow> =
        entity_list(engine).into_iter().map(|r| (r.id, r)).collect();
    let exists = |g: Option<GroupId>| g.filter(|g| scene.group(*g).is_some());
    let mut child_groups: HashMap<Option<GroupId>, Vec<GroupId>> = HashMap::new();
    for g in scene.groups() {
        child_groups.entry(exists(g.parent)).or_default().push(g.id);
    }
    let mut child_entities: HashMap<Option<GroupId>, Vec<EntityId>> = HashMap::new();
    for e in scene.entities() {
        child_entities
            .entry(exists(e.group))
            .or_default()
            .push(e.id);
    }
    // Members (recursive) of each group, for ordering and totals.
    let members = |g: GroupId| -> Vec<&ListRow> {
        scene.members(g).filter_map(|e| rows.get(&e.id)).collect()
    };
    let first = |g: GroupId| {
        members(g)
            .iter()
            .map(|r| r.order)
            .min()
            .unwrap_or(usize::MAX)
    };

    // Iterative depth-first walk (groups form a forest, so this terminates).
    let mut out = Vec::new();
    #[derive(Clone, Copy)]
    enum Item {
        Group(GroupId, usize),
        Entity(EntityId, usize),
    }
    let items_of = |parent: Option<GroupId>| -> Vec<Item> {
        let mut items: Vec<(usize, u8, u32, Item)> = Vec::new();
        for g in child_groups.get(&parent).into_iter().flatten() {
            items.push((first(*g), 0, g.0, Item::Group(*g, 0)));
        }
        for e in child_entities.get(&parent).into_iter().flatten() {
            let order = rows.get(e).map_or(usize::MAX, |r| r.order);
            items.push((order, 1, e.0, Item::Entity(*e, 0)));
        }
        items.sort_by_key(|(order, kind, id, _)| (*order, *kind, *id));
        items.into_iter().map(|(.., i)| i).collect()
    };
    let mut work: Vec<Item> = items_of(None).into_iter().rev().collect();
    while let Some(item) = work.pop() {
        match item {
            Item::Group(id, depth) => {
                let g = scene
                    .group(id)
                    .expect("child_groups lists only groups in the scene");
                let m = members(id);
                let currency = m
                    .iter()
                    .filter_map(|r| scene.get(r.id).and_then(cost))
                    .map(|(_, c)| c.to_string())
                    .next()
                    .unwrap_or_else(|| "USD".into());
                let total: f64 = m
                    .iter()
                    .filter_map(|r| scene.get(r.id).and_then(cost))
                    .map(|(a, _)| a)
                    .sum();
                let hidden = m.iter().filter(|r| r.hidden).count();
                out.push(OutlineRow::Group {
                    id,
                    name: g.name.clone(),
                    depth,
                    count: m.len(),
                    visibility: match hidden {
                        0 => crate::Visibility::Shown,
                        h if h == m.len() => crate::Visibility::Hidden,
                        _ => crate::Visibility::Mixed,
                    },
                    in_place: m.iter().filter(|r| r.status == Status::Installed).count(),
                    cost: if total > 0.0 {
                        money_short(total, &currency)
                    } else {
                        String::new()
                    },
                });
                for child in items_of(Some(id)).into_iter().rev() {
                    work.push(match child {
                        Item::Group(g, _) => Item::Group(g, depth + 1),
                        Item::Entity(e, _) => Item::Entity(e, depth + 1),
                    });
                }
            }
            Item::Entity(id, depth) => {
                if let Some(row) = rows.get(&id) {
                    out.push(OutlineRow::Entity {
                        row: row.clone(),
                        depth,
                    });
                }
            }
        }
    }
    out
}

/// Progress at the current time.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub in_place: usize,
    pub count: usize,
    pub spent: f64,
    pub total: f64,
    pub currency: String,
}

impl Summary {
    pub fn of(engine: &Engine) -> Summary {
        let t = engine.time();
        let entities = engine.scene().entities();
        let sum = |pred: &dyn Fn(&Entity) -> bool| -> f64 {
            entities
                .iter()
                .filter(|e| pred(e))
                .filter_map(cost)
                .map(|(a, _)| a)
                .sum()
        };
        Summary {
            in_place: entities
                .iter()
                .filter(|e| Status::of(e, t) == Status::Installed)
                .count(),
            count: entities.len(),
            spent: sum(&|e| Status::of(e, t) != Status::Upcoming),
            total: sum(&|_| true),
            currency: entities
                .iter()
                .find_map(cost)
                .map_or("USD", |(_, c)| c)
                .to_string(),
        }
    }

    /// `"46 of 73 in place · $512k of $707k installed"`.
    pub fn text(&self) -> String {
        format!(
            "{} of {} in place · {} of {} installed",
            self.in_place,
            self.count,
            money_short(self.spent, &self.currency),
            money_short(self.total, &self.currency)
        )
    }
}

fn install_order(engine: &Engine, id: EntityId) -> usize {
    engine
        .scene()
        .installation_order()
        .iter()
        .position(|e| e.id == id)
        .map_or(0, |i| i + 1)
}

/// Inspector content for one entity: label/value rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub id: EntityId,
    pub name: String,
    pub rows: Vec<(String, String)>,
}

pub fn details(engine: &Engine, id: EntityId) -> Option<Details> {
    let e = engine.scene().get(id)?;
    let t = engine.time();
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut row = |k: &str, v: String| rows.push((k.to_string(), v));
    row("Status", Status::of(e, t).label().into());
    row(
        "Install order",
        format!("#{} of {}", install_order(engine, id), engine.scene().len()),
    );
    if let Some(group) = e.group.and_then(|g| engine.scene().group_label(g)) {
        row("Group", group);
    }
    let after: Vec<&str> = e
        .predecessors
        .iter()
        .filter_map(|p| engine.scene().get(p.id))
        .map(|p| p.name.as_str())
        .collect();
    if !after.is_empty() {
        row("Installs after", after.join(", "));
    }
    if let Some(s) = e.lifespan.start {
        row("Installed", date(s));
    }
    if let Some(end) = e.lifespan.end {
        row("Removed", date(end));
    }
    // Conventional properties first, then anything else the data carries.
    let conventional = [props::MATERIAL, props::QUANTITY, props::COST];
    for key in conventional {
        if let Some(v) = e.property(key) {
            row(&label(key), property(v));
        }
    }
    for (key, v) in &e.properties {
        if !conventional.contains(&key.as_str()) {
            row(&label(key), property(v));
        }
    }
    let (p, size) = (e.origin, e.size());
    row("Position", format!("{:.2}, {:.2}, {:.2}", p.x, p.y, p.z));
    let (yaw, pitch, roll) = e.rotation.to_euler(glam::EulerRot::ZYX);
    // Round before formatting so tiny negatives don't print as "-0.0".
    let deg = |r: f64| (r.to_degrees() * 10.0).round() / 10.0 + 0.0;
    row(
        "Rotation",
        format!("{:.1}° · {:.1}° · {:.1}°", deg(yaw), deg(pitch), deg(roll)),
    );
    row(
        "Size",
        format!("{:.2} × {:.2} × {:.2} m", size.x, size.y, size.z),
    );
    Some(Details {
        id,
        name: e.name.clone(),
        rows,
    })
}

/// Hover tooltip content: name, system, cost and placement, and 4D status.
#[derive(Clone, Debug, PartialEq)]
pub struct Tooltip {
    pub name: String,
    /// `"Level 2 › Services"`.
    pub group: Option<String>,
    pub system: Option<String>,
    /// `"Cost $12,400 · Placement #12 of 73"`.
    pub cost: String,
    /// `"In place · installed 2027-05-10"`.
    pub status: String,
}

pub fn tooltip(engine: &Engine, id: EntityId) -> Option<Tooltip> {
    let e = engine.scene().get(id)?;
    let price = cost(e).map_or("–".into(), |(a, c)| money(a, c));
    let when = e.lifespan.start.map_or(String::new(), date);
    let status = Status::of(e, engine.time());
    let verb = match status {
        Status::Upcoming => "installs",
        _ => "installed",
    };
    Some(Tooltip {
        name: e.name.clone(),
        group: e.group.and_then(|g| engine.scene().group_label(g)),
        system: e.text(props::SYSTEM).map(str::to_string),
        cost: format!(
            "Cost {price} · Placement #{} of {}",
            install_order(engine, id),
            engine.scene().len()
        ),
        status: format!("{} · {verb} {when}", status.label()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for days in [-1000, 0, 19_000, 20_878, 60_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(days_from_civil(2027, 3, 1) * 86_400, 1_803_859_200);
    }

    #[test]
    fn outline_nests_groups_in_install_order() {
        let mut e = Engine::new();
        let p = basil_sample_like();
        e.dispatch(&basil_core::Command::UpsertGroups { groups: p.0 })
            .unwrap();
        e.dispatch(&basil_core::Command::UpsertEntities { entities: p.1 })
            .unwrap();
        let rows: Vec<String> = outline(&e)
            .iter()
            .map(|r| match r {
                OutlineRow::Group {
                    name, depth, count, ..
                } => {
                    format!("{}{name} ({count})", "  ".repeat(*depth))
                }
                OutlineRow::Entity { row, depth } => format!("{}{}", "  ".repeat(*depth), row.name),
            })
            .collect();
        assert_eq!(rows, ["first", "Level (2)", "  Inner (1)", "    a", "  b"]);
    }

    /// Groups Level > Inner; `first` ungrouped (day 1), `a` in Inner (day 2), `b` in Level (day 3).
    fn basil_sample_like() -> (Vec<basil_core::Group>, Vec<Entity>) {
        use basil_core::{Group, Lifespan};
        let g = |id, name: &str, parent: Option<u32>| Group {
            id: GroupId(id),
            name: name.into(),
            parent: parent.map(GroupId),
        };
        let e = |id, name: &str, day: i64, group: Option<u32>| Entity {
            lifespan: Lifespan::from(Timestamp(day * 86_400)),
            group: group.map(GroupId),
            ..Entity::boxed(id, name, glam::DVec3::ZERO, glam::DVec3::ONE, [1.0; 3])
        };
        (
            vec![g(1, "Level", None), g(2, "Inner", Some(1))],
            vec![
                e(1, "b", 3, Some(1)),
                e(2, "a", 2, Some(2)),
                e(3, "first", 1, None),
            ],
        )
    }

    #[test]
    fn dates() {
        assert_eq!(date(Timestamp(0)), "1970-01-01");
        assert_eq!(date(Timestamp(1_803_859_200)), "2027-03-01");
        assert_eq!(date(Timestamp(951_782_400)), "2000-02-29");
        assert_eq!(date(Timestamp(-86_400)), "1969-12-31");
        assert_eq!(date(Timestamp(4_102_444_799)), "2099-12-31");
    }

    #[test]
    fn numbers() {
        assert_eq!(thousands(1_234_567.8), "1,234,568");
        assert_eq!(thousands(-1200.0), "-1,200");
        assert_eq!(thousands(-0.2), "0");
        assert_eq!(money(12_400.0, "USD"), "$12,400");
        assert_eq!(money(5.0, "CHF"), "5 CHF");
        assert_eq!(money_short(707_193.0, "USD"), "$707k");
        assert_eq!(money_short(12_400.0, "EUR"), "€12.4k");
        assert_eq!(money_short(1_260_000.0, "USD"), "$1.3M");
        assert_eq!(money_short(950.0, "USD"), "$950");
        assert_eq!(label("material"), "Material");
    }
}
