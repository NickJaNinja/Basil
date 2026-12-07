//! Blueprint sheets: an orthographic schematic of a group's members — plan, front elevation
//! and side elevation in third-angle arrangement — with numbered tags, a component schedule,
//! overall dimensions and a title block, drawn as SVG in the "blackprint" style (white lines on
//! black).
//!
//! Platform-neutral: hosts insert the SVG as-is. Every member drawing and schedule row carries
//! `data-id="<entity id>"`, so hosts can link hover and clicks back to the model.

use crate::annotate::format_length;
use crate::describe::{self, Status};
use basil_core::{Engine, Entity, EntityId, GroupId};
use glam::{DVec2, DVec3};
use std::fmt::Write;

const W: f64 = 1200.0;
const H: f64 = 820.0;
const MARGIN: f64 = 26.0;
/// The right-hand column: schedule above, title block below.
const COLUMN_X: f64 = 820.0;
const TITLE_H: f64 = 104.0;
/// Space between views, for dimension strings and view titles.
const GAP: f64 = 84.0;
/// A3 landscape is 420 mm wide: sheet units per millimetre when printed.
const UNITS_PER_MM: f64 = W / 420.0;

pub struct Sheet {
    pub svg: String,
    /// The group's entities, in installation order (tag 1 first).
    pub members: Vec<EntityId>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

/// Convex hull of 2D points (monotone chain), counter-clockwise.
fn hull2(mut pts: Vec<DVec2>) -> Vec<DVec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| (*a - *b).length() < 1e-9);
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: DVec2, a: DVec2, b: DVec2| (a - o).perp_dot(b - o);
    let mut lower: Vec<DVec2> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<DVec2> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// The nearest standard drawing scale at or above `ratio` (1:ratio).
fn standard_scale(ratio: f64) -> u32 {
    [
        1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 1250, 2000, 2500, 5000, 10_000,
    ]
    .into_iter()
    .find(|s| *s as f64 >= ratio * 0.999)
    .unwrap_or(10_000)
}

struct View {
    title: &'static str,
    /// Sheet position of the view's top-left corner.
    origin: DVec2,
    /// World → sheet (relative to `origin`).
    project: fn(DVec3, &Frame) -> DVec2,
    /// Larger is nearer the viewer (drawn later).
    nearness: fn(&Entity) -> f64,
}

struct Frame {
    min: DVec3,
    max: DVec3,
    scale: f64,
}

fn plan(p: DVec3, f: &Frame) -> DVec2 {
    DVec2::new(p.x - f.min.x, f.max.y - p.y) * f.scale
}

fn front(p: DVec3, f: &Frame) -> DVec2 {
    DVec2::new(p.x - f.min.x, f.max.z - p.z) * f.scale
}

/// Seen from the east (+X), looking west: north (+Y) is to the right.
fn side(p: DVec3, f: &Frame) -> DVec2 {
    DVec2::new(p.y - f.min.y, f.max.z - p.z) * f.scale
}

const STYLE: &str = r#"
.sheet { font-family: "Bahnschrift", "DIN Alternate", "Arial Narrow", "Helvetica Neue", sans-serif; }
.paper { fill: #101113; }
.grid { stroke: #1d1f23; stroke-width: 0.5; }
.frame { fill: none; stroke: #e9ebee; stroke-width: 1.6; }
.rule { stroke: #e9ebee; stroke-width: 0.8; }
.m { fill: #15171a; stroke: #eceef1; stroke-width: 1.1; stroke-linejoin: round; vector-effect: non-scaling-stroke; cursor: pointer; }
.m.upcoming { stroke-dasharray: 4 3; stroke-opacity: 0.7; fill: #121316; }
.m.removed { stroke-opacity: 0.4; }
.m:hover, .m.hot { fill: #272b31; stroke: #ffffff; stroke-width: 1.8; }
.m.selected { stroke: #ff86d6; stroke-width: 2.2; }
.ground { stroke: #eceef1; stroke-width: 2; }
text { fill: #eceef1; }
.t-view { font-size: 13px; letter-spacing: 0.16em; font-weight: 600; }
.t-scale { font-size: 10px; letter-spacing: 0.08em; fill: #9ea4ad; }
.dim line { stroke: #b9bec6; stroke-width: 0.8; }
.dim .tick { stroke-width: 1.6; }
.dim text { font-size: 11px; letter-spacing: 0.04em; fill: #d5d9de; }
.tag circle { fill: #101113; stroke: #eceef1; stroke-width: 0.9; }
.tag text { font-size: 9px; text-anchor: middle; dominant-baseline: central; }
.row { cursor: pointer; }
.row:hover rect, .row.hot rect { fill: #272b31; }
.row.selected text { fill: #ff9fe0; }
.row rect { fill: transparent; }
.sch { font-size: 10px; letter-spacing: 0.03em; }
.sch-h { font-size: 9px; letter-spacing: 0.12em; fill: #9ea4ad; }
.tb-title { font-size: 18px; letter-spacing: 0.06em; font-weight: 600; }
.tb { font-size: 10.5px; letter-spacing: 0.06em; fill: #d5d9de; }
.north path { fill: #eceef1; }
"#;

/// The blueprint of everything in `group` (nested groups included), or `None` if it holds
/// nothing. `selected` is drawn highlighted.
pub fn sheet(engine: &Engine, group: GroupId, selected: Option<EntityId>) -> Option<Sheet> {
    let scene = engine.scene();
    let label = scene.group_label(group)?;
    let order: Vec<EntityId> = scene.installation_order().iter().map(|e| e.id).collect();
    let mut members: Vec<&Entity> = scene.members(group).collect();
    if members.is_empty() {
        return None;
    }
    members.sort_by_key(|e| order.iter().position(|id| *id == e.id));
    let tag = |id: EntityId| {
        members
            .iter()
            .position(|e| e.id == id)
            .expect("only members are tagged")
            + 1
    };
    let t = engine.time();

    // Extent and scale: plan above front elevation, side elevation to the right of it.
    let corners: Vec<DVec3> = members.iter().flat_map(|e| e.world_corners()).collect();
    let min = corners
        .iter()
        .copied()
        .fold(DVec3::splat(f64::MAX), DVec3::min);
    let max = corners
        .iter()
        .copied()
        .fold(DVec3::splat(f64::MIN), DVec3::max);
    let size = (max - min).max(DVec3::splat(0.05));
    let area_w = COLUMN_X - MARGIN * 2.0 - 40.0;
    let area_h = H - MARGIN * 2.0 - 40.0;
    let fit = ((area_w - GAP) / (size.x + size.y)).min((area_h - GAP) / (size.y + size.z));
    let ratio = 1000.0 / (fit / UNITS_PER_MM);
    let paper_scale = standard_scale(ratio);
    let scale = 1000.0 * UNITS_PER_MM / paper_scale as f64;
    let f = Frame { min, max, scale };
    let used_w = (size.x + size.y) * scale + GAP;
    let used_h = (size.y + size.z) * scale + GAP;
    let x0 = MARGIN + 40.0 + (area_w - used_w).max(0.0) / 2.0;
    let y0 = MARGIN + 16.0 + (area_h - used_h).max(0.0) / 2.0;
    let views = [
        View {
            title: "PLAN",
            origin: DVec2::new(x0, y0),
            project: plan,
            nearness: |e| e.world_bounds().max.z,
        },
        View {
            title: "FRONT ELEVATION",
            origin: DVec2::new(x0, y0 + size.y * scale + GAP),
            project: front,
            nearness: |e| -e.world_bounds().min.y,
        },
        View {
            title: "SIDE ELEVATION",
            origin: DVec2::new(x0 + size.x * scale + GAP, y0 + size.y * scale + GAP),
            project: side,
            nearness: |e| e.world_bounds().max.x,
        },
    ];

    let mut svg = String::new();
    let _ = write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" class="sheet" viewBox="0 0 {W} {H}" preserveAspectRatio="xMidYMid meet"><style>{STYLE}</style><rect class="paper" width="{W}" height="{H}"/>"#
    );
    // Blueprint paper grid, then the border.
    svg.push_str(r#"<g class="grid">"#);
    let mut x = 0.0;
    while x <= W {
        let _ = write!(svg, r#"<line x1="{x}" y1="0" x2="{x}" y2="{H}"/>"#);
        x += 20.0;
    }
    let mut y = 0.0;
    while y <= H {
        let _ = write!(svg, r#"<line x1="0" y1="{y}" x2="{W}" y2="{y}"/>"#);
        y += 20.0;
    }
    svg.push_str("</g>");
    let _ = write!(
        svg,
        r#"<rect class="frame" x="{m}" y="{m}" width="{w}" height="{h}"/>"#,
        m = MARGIN / 2.0,
        w = W - MARGIN,
        h = H - MARGIN
    );

    // The three views: members far to near, each the outline of its projected box.
    for (vi, view) in views.iter().enumerate() {
        let mut drawn: Vec<&&Entity> = members.iter().collect();
        drawn.sort_by(|a, b| (view.nearness)(a).total_cmp(&(view.nearness)(b)));
        let _ = write!(svg, r#"<g class="view" data-view="{vi}">"#);
        for e in drawn {
            let outline = hull2(
                e.world_corners()
                    .iter()
                    .map(|c| view.origin + (view.project)(*c, &f))
                    .collect(),
            );
            let points: Vec<String> = outline
                .iter()
                .map(|p| format!("{:.1},{:.1}", p.x, p.y))
                .collect();
            let status = Status::of(e, t).id();
            let sel = if selected == Some(e.id) {
                " selected"
            } else {
                ""
            };
            let _ = write!(
                svg,
                r#"<polygon class="m {status}{sel}" data-id="{}" points="{}"><title>{} {}</title></polygon>"#,
                e.id.0,
                points.join(" "),
                tag(e.id),
                esc(&e.name)
            );
        }
        svg.push_str("</g>");
    }
    // Ground line under the elevations.
    for view in &views[1..] {
        let w = if view.title == "FRONT ELEVATION" {
            size.x
        } else {
            size.y
        } * scale;
        let base = view.origin.y + size.z * scale;
        let _ = write!(
            svg,
            r#"<line class="ground" x1="{:.1}" y1="{base:.1}" x2="{:.1}" y2="{base:.1}"/>"#,
            view.origin.x - 14.0,
            view.origin.x + w + 14.0
        );
    }
    // Tags in plan: one per member, unless it would sit on another tag.
    svg.push_str(r#"<g class="tag">"#);
    let mut placed = Vec::new();
    for e in &members {
        let outline = hull2(
            e.world_corners()
                .iter()
                .map(|c| views[0].origin + plan(*c, &f))
                .collect(),
        );
        let c = outline.iter().copied().sum::<DVec2>() / outline.len().max(1) as f64;
        if placed.iter().all(|p: &DVec2| (*p - c).length() > 15.0) {
            placed.push(c);
            let _ = write!(
                svg,
                r#"<g data-id="{}"><circle cx="{:.1}" cy="{:.1}" r="7"/><text x="{:.1}" y="{:.1}">{}</text></g>"#,
                e.id.0,
                c.x,
                c.y,
                c.x,
                c.y,
                tag(e.id)
            );
        }
    }
    svg.push_str("</g>");

    // Overall dimensions: width under the front elevation, height to its left, depth under
    // the side elevation.
    let dim = |svg: &mut String, a: DVec2, b: DVec2, offset: DVec2, text: &str| {
        let (a2, b2) = (a + offset, b + offset);
        let along = (b - a).normalize_or_zero();
        let out = offset.normalize_or_zero();
        let tick = (along + out).normalize_or_zero() * 5.0;
        let mid = (a2 + b2) * 0.5 + out * 12.0;
        let angle = if along.x.abs() < 0.5 { -90.0 } else { 0.0 };
        let _ = write!(
            svg,
            r#"<g class="dim"><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/><line x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/><line class="tick" x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/><line class="tick" x1="{:.1}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/><text x="{:.1}" y="{:.1}" text-anchor="middle" dominant-baseline="central" transform="rotate({angle} {:.1} {:.1})">{}</text></g>"#,
            a.x + out.x * 4.0,
            a.y + out.y * 4.0,
            a2.x + out.x * 5.0,
            a2.y + out.y * 5.0,
            b.x + out.x * 4.0,
            b.y + out.y * 4.0,
            b2.x + out.x * 5.0,
            b2.y + out.y * 5.0,
            a2.x - along.x * 5.0,
            a2.y - along.y * 5.0,
            b2.x + along.x * 5.0,
            b2.y + along.y * 5.0,
            a2.x - tick.x,
            a2.y - tick.y,
            a2.x + tick.x,
            a2.y + tick.y,
            b2.x - tick.x,
            b2.y - tick.y,
            b2.x + tick.x,
            b2.y + tick.y,
            mid.x,
            mid.y,
            mid.x,
            mid.y,
            text
        );
    };
    let fo = views[1].origin;
    let so = views[2].origin;
    let (fw, fh, sw) = (size.x * scale, size.z * scale, size.y * scale);
    dim(
        &mut svg,
        DVec2::new(fo.x, fo.y + fh),
        DVec2::new(fo.x + fw, fo.y + fh),
        DVec2::new(0.0, 24.0),
        &format_length(size.x),
    );
    dim(
        &mut svg,
        DVec2::new(fo.x, fo.y + fh),
        DVec2::new(fo.x, fo.y),
        DVec2::new(-24.0, 0.0),
        &format_length(size.z),
    );
    dim(
        &mut svg,
        DVec2::new(so.x, so.y + fh),
        DVec2::new(so.x + sw, so.y + fh),
        DVec2::new(0.0, 24.0),
        &format_length(size.y),
    );

    // View titles.
    for (view, (w, h)) in views.iter().zip([
        (size.x * scale, size.y * scale),
        (size.x * scale, size.z * scale),
        (size.y * scale, size.z * scale),
    ]) {
        let below = if view.title == "PLAN" { 22.0 } else { 58.0 };
        let (cx, ty) = (view.origin.x + w / 2.0, view.origin.y + h + below);
        let _ = write!(
            svg,
            r#"<text class="t-view" x="{cx:.1}" y="{ty:.1}" text-anchor="middle">{}</text><text class="t-scale" x="{cx:.1}" y="{:.1}" text-anchor="middle">SCALE 1:{paper_scale}</text>"#,
            view.title,
            ty + 14.0
        );
    }
    // North arrow beside the plan.
    let n = views[0].origin + DVec2::new(size.x * scale + 26.0, 14.0);
    let _ = write!(
        svg,
        r#"<g class="north"><path d="M{:.1},{:.1} l7,18 l-7,-5 l-7,5 z"/><text x="{:.1}" y="{:.1}" text-anchor="middle" class="t-scale">N</text></g>"#,
        n.x,
        n.y,
        n.x,
        n.y + 32.0
    );

    // Component schedule.
    let sx = COLUMN_X + 6.0;
    let col = [sx, sx + 26.0, sx + 132.0, sx + 236.0, sx + 336.0];
    let _ = write!(
        svg,
        r#"<text class="t-view" x="{sx}" y="{:.1}">COMPONENT SCHEDULE</text><line class="rule" x1="{sx}" y1="{:.1}" x2="{:.1}" y2="{:.1}"/>"#,
        MARGIN + 20.0,
        MARGIN + 28.0,
        W - MARGIN,
        MARGIN + 28.0
    );
    for (i, h) in ["TAG", "ELEMENT", "MATERIAL", "SIZE (M)", "COST"]
        .iter()
        .enumerate()
    {
        let anchor = if i == 4 { "end" } else { "start" };
        let x = if i == 4 { W - MARGIN } else { col[i] };
        let _ = write!(
            svg,
            r#"<text class="sch-h" x="{x:.1}" y="{:.1}" text-anchor="{anchor}">{h}</text>"#,
            MARGIN + 42.0
        );
    }
    let row_h = 15.0;
    let first_row = MARGIN + 58.0;
    let last_row = H - MARGIN - TITLE_H - 26.0;
    let fits = ((last_row - first_row) / row_h).floor().max(1.0) as usize;
    let shown = if members.len() > fits {
        fits - 1
    } else {
        members.len()
    };
    for (i, e) in members.iter().take(shown).enumerate() {
        let y = first_row + i as f64 * row_h;
        let s = e.size();
        let material = e
            .text(basil_core::props::MATERIAL)
            .unwrap_or("—")
            .to_string();
        let cost = describe::cost(e).map_or("—".into(), |(a, c)| describe::money_short(a, c));
        let sel = if selected == Some(e.id) {
            " selected"
        } else {
            ""
        };
        let _ = write!(
            svg,
            r#"<g class="row{sel}" data-id="{id}"><rect x="{rx:.1}" y="{ry:.1}" width="{rw:.1}" height="{row_h}"/><text class="sch" x="{c0:.1}" y="{y:.1}">{tag}</text><text class="sch" x="{c1:.1}" y="{y:.1}">{name}</text><text class="sch" x="{c2:.1}" y="{y:.1}">{mat}</text><text class="sch" x="{c3:.1}" y="{y:.1}">{w:.1}×{d:.1}×{h:.1}</text><text class="sch" x="{c4:.1}" y="{y:.1}" text-anchor="end">{cost}</text></g>"#,
            id = e.id.0,
            rx = sx - 4.0,
            ry = y - 11.0,
            rw = W - MARGIN - sx + 6.0,
            c0 = col[0],
            c1 = col[1],
            c2 = col[2],
            c3 = col[3],
            c4 = W - MARGIN,
            tag = tag(e.id),
            name = esc(&clip(&e.name, 19)),
            mat = esc(&clip(&material, 17)),
            w = s.x,
            d = s.y,
            h = s.z,
            cost = esc(&cost),
        );
    }
    if shown < members.len() {
        let _ = write!(
            svg,
            r#"<text class="sch-h" x="{:.1}" y="{:.1}">+ {} MORE</text>"#,
            col[1],
            first_row + shown as f64 * row_h,
            members.len() - shown
        );
    }

    // Title block.
    let tb = DVec2::new(COLUMN_X, H - MARGIN - TITLE_H);
    let tw = W - MARGIN - COLUMN_X;
    let total: f64 = members
        .iter()
        .filter_map(|e| describe::cost(e))
        .map(|(a, _)| a)
        .sum();
    let currency = members
        .iter()
        .find_map(|e| describe::cost(e))
        .map_or("USD".to_string(), |(_, c)| c.to_string());
    let in_place = members
        .iter()
        .filter(|e| Status::of(e, t) == Status::Installed)
        .count();
    let _ = write!(
        svg,
        r#"<rect class="frame" x="{x:.1}" y="{y:.1}" width="{tw:.1}" height="{TITLE_H}"/><line class="rule" x1="{x:.1}" y1="{l1:.1}" x2="{x2:.1}" y2="{l1:.1}"/><line class="rule" x1="{x:.1}" y1="{l2:.1}" x2="{x2:.1}" y2="{l2:.1}"/><line class="rule" x1="{xm:.1}" y1="{l2:.1}" x2="{xm:.1}" y2="{y2:.1}"/><text class="tb-title" x="{tx:.1}" y="{t1:.1}">{title}</text><text class="tb" x="{tx:.1}" y="{t2:.1}">{count} ELEMENTS · {in_place} IN PLACE · {cost}</text><text class="tb" x="{tx:.1}" y="{t3:.1}">SCALE 1:{paper_scale} @ A3</text><text class="tb" x="{txm:.1}" y="{t3:.1}">{date} · BASIL</text></svg>"#,
        x = tb.x,
        y = tb.y,
        x2 = tb.x + tw,
        xm = tb.x + tw / 2.0,
        y2 = tb.y + TITLE_H,
        l1 = tb.y + 44.0,
        l2 = tb.y + 70.0,
        tx = tb.x + 12.0,
        txm = tb.x + tw / 2.0 + 12.0,
        t1 = tb.y + 28.0,
        t2 = tb.y + 61.0,
        t3 = tb.y + 90.0,
        title = esc(&label.to_uppercase()),
        count = members.len(),
        cost = esc(&describe::money(total, &currency)),
        date = describe::date(t),
    );
    Some(Sheet {
        svg,
        members: members.iter().map(|e| e.id).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_round_up_to_standard_ones() {
        assert_eq!(standard_scale(180.0), 200);
        assert_eq!(standard_scale(200.0), 200);
        assert_eq!(standard_scale(61.0), 100);
    }

    #[test]
    fn hull_of_a_rotated_square() {
        let h = hull2(vec![
            DVec2::new(0.0, 1.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, -1.0),
            DVec2::new(-1.0, 0.0),
            DVec2::new(0.0, 0.0),
        ]);
        assert_eq!(h.len(), 4);
    }
}
