//! The install-sequence drawer, which is also the 4D timeline: a node editor over the session's
//! [`sequence::layout`]. Every element is a node, left to right by install date in lanes by
//! group; links run from each predecessor's out-port (●, right) to its successor's in-port
//! (left). The playhead (the current date) runs down through the lanes, so playback sweeps
//! through the sequence and nodes turn from hatched (upcoming) to solid (installed) as it passes.
//!
//! It is drawn as a grid: a column per day (weekends shaded, week and month lines), rows in
//! each lane, today's column picked out, and each node starting on its install day with that
//! cell filled in its building system's color (the legend is under the grid).
//!
//! - Drag along the ruler (or focus it and use Home/End/arrows): scrub the schedule.
//! - Drag from a node's ● onto another node: that node installs after this one (dates follow).
//! - Drag a node sideways: reschedule it (successors follow).
//! - Click a link, then Delete: remove it.
//! - Hover or click a node: highlight or select the element in 3D.

use crate::ui::{
    append, create, data_u32, document, el, hex, on_click, report, set_text, svg, target_closest,
    with,
};
use basil_core::EntityId;
use basil_web::session::sequence::{self, LANE_TOP, LEFT, Layout, NODE_H, ROW, RULER_H};
use basil_web::{Listener, WebViewer};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, PointerEvent, WheelEvent};

/// The timeline collapses to its header below this height (px).
pub const COLLAPSE_BELOW: f64 = 120.0;

#[derive(Clone)]
enum Drag {
    /// Scrubbing the schedule along the ruler.
    Scrub,
    /// Drawing a new link from `from`'s out-port.
    Link { from: EntityId, start: (f64, f64) },
    /// Moving a node: `moved` once past the click slop.
    Node {
        id: EntityId,
        node: HtmlElement,
        grab: f64,
        x0: f64,
        moved: bool,
    },
}

pub struct Sequence {
    viewer: WebViewer,
    root: HtmlElement,
    canvas: HtmlElement,
    zoom: Cell<f64>,
    layout: RefCell<Option<Layout>>,
    link: Cell<Option<(EntityId, EntityId)>>,
    drag: RefCell<Option<Drag>>,
    hovered: Cell<Option<EntityId>>,
}

fn pointer_in(canvas: &HtmlElement, e: &web_sys::MouseEvent) -> (f64, f64) {
    let r = canvas.get_bounding_client_rect();
    (
        e.client_x() as f64 - r.left(),
        e.client_y() as f64 - r.top(),
    )
}

fn px(v: f64) -> String {
    format!("{v:.1}px")
}

impl Sequence {
    pub fn new(viewer: WebViewer) -> Rc<Sequence> {
        Rc::new(Sequence {
            viewer,
            root: el("sequence"),
            canvas: el("seq-canvas"),
            zoom: Cell::new(sequence::PX_PER_DAY),
            layout: RefCell::new(None),
            link: Cell::new(None),
            drag: RefCell::new(None),
            hovered: Cell::new(None),
        })
    }

    /// Expanded (collapsed shows just the header: play and the date).
    pub fn is_open(&self) -> bool {
        !self.root.class_list().contains("collapsed")
    }

    pub fn set_open(&self, open: bool) {
        let _ = self.root.class_list().toggle_with_force("collapsed", !open);
        let toggle: HtmlElement = el("toggle-sequence");
        toggle.set_text_content(Some(if open { "▾" } else { "▴" }));
        let _ = toggle.set_attribute("aria-expanded", &open.to_string());
        let _ = toggle.set_attribute(
            "aria-label",
            if open {
                "Collapse the timeline (L)"
            } else {
                "Expand the timeline (L)"
            },
        );
        if open {
            self.render();
            self.reveal(self.viewer.selection());
        }
    }

    /// Collapse if the open drawer has been squeezed below [`COLLAPSE_BELOW`] (a short window).
    pub fn collapse_if_cramped(&self) {
        if self.is_open() && self.root.get_bounding_client_rect().height() < COLLAPSE_BELOW {
            self.set_open(false);
        }
    }

    pub fn toggle(&self) {
        self.set_open(!self.is_open());
    }

    fn message(&self, text: &str, error: bool) {
        let m: HtmlElement = el("seq-message");
        m.set_text_content(Some(text));
        m.set_class_name(if error {
            "seq-message error"
        } else {
            "seq-message"
        });
    }

    /// Rebuild the drawer from the scene (after entities, groups or links change).
    pub fn render(&self) {
        if !self.is_open() || self.drag.borrow().is_some() {
            return;
        }
        let layout = sequence::layout(&self.viewer.engine(), self.zoom.get());
        let c = &self.canvas;
        c.set_inner_html("");
        let style = c.style();
        let _ = style.set_property("width", &px(layout.width));
        let _ = style.set_property("height", &px(layout.height));
        // The day grid is CSS gradients from these: a line per day, weekends shaded, a
        // stronger line on Mondays.
        let day = layout.px_per_day;
        let monday = layout
            .days
            .iter()
            .find(|d| d.weekday == 0)
            .map_or(LEFT, |d| d.x);
        for (k, v) in [
            ("--day", day),
            ("--grid-x", LEFT),
            ("--monday-x", monday),
            ("--weekend-x", monday + 5.0 * day),
            ("--row", ROW),
            ("--ruler", RULER_H),
        ] {
            let _ = style.set_property(k, &px(v));
        }
        let _ = c.toggle_attribute_with_force("data-cells", !layout.days.is_empty());

        for lane in &layout.lanes {
            let band = with(
                create("div", "seq-lane", ""),
                &[(
                    "style",
                    &format!("top:{};height:{}", px(lane.y), px(lane.height)),
                )],
            );
            let title = create("span", "seq-lane-title", &lane.title);
            if let Some(g) = lane.group {
                let _ = title.set_attribute("data-group", &g.0.to_string());
                let _ = title.set_attribute("title", "Select this group");
            }
            let rows = with(
                create("div", "seq-rows", ""),
                &[(
                    "style",
                    &format!("top:{};height:{}", px(LANE_TOP), px(lane.rows as f64 * ROW)),
                )],
            );
            append(&band, &[&title, &rows]);
            let _ = c.append_child(&band);
        }
        // Month lines down through the lanes, and today's column.
        for t in &layout.ticks {
            let _ = c.append_child(&with(
                create("div", "seq-month", ""),
                &[("style", &format!("left:{}", px(t.x)))],
            ));
        }
        let _ = c.append_child(&create("div", "seq-today", ""));
        // The ruler is the scrubber: a slider over the schedule.
        let (lo, hi) = self.range();
        let ruler = with(
            create("div", "seq-ruler", ""),
            &[
                ("role", "slider"),
                ("tabindex", "0"),
                ("aria-label", "Project date (drag, or Home/End/arrow keys)"),
                ("aria-valuemin", &lo.0.to_string()),
                ("aria-valuemax", &hi.0.to_string()),
            ],
        );
        for t in &layout.ticks {
            let tick = with(
                create(
                    "span",
                    if t.major { "tick major" } else { "tick" },
                    &t.label,
                ),
                &[("style", &format!("left:{}", px(t.x)))],
            );
            let _ = ruler.append_child(&tick);
        }
        // Under the months, a cell per day.
        for d in &layout.days {
            let class = match (d.is_weekend(), d.weekday == 0) {
                (true, _) => "day weekend",
                (false, true) => "day monday",
                _ => "day",
            };
            let cell = with(
                create("span", class, d.label.as_deref().unwrap_or("")),
                &[
                    ("style", &format!("left:{}", px(d.x))),
                    ("data-i", &d.index.to_string()),
                ],
            );
            let _ = ruler.append_child(&cell);
        }
        let _ = ruler.append_child(&create("span", "seq-playhead", ""));
        let _ = c.append_child(&ruler);
        let _ = c.append_child(&create("div", "seq-now", ""));

        let links = with(
            svg("svg"),
            &[
                ("class", "seq-links"),
                ("width", &layout.width.to_string()),
                ("height", &layout.height.to_string()),
            ],
        );
        let selected = self.link.get();
        for l in &layout.links {
            let on = selected == Some((l.from, l.to));
            let path = with(
                svg("path"),
                &[
                    ("d", &l.path),
                    ("class", if on { "seq-link selected" } else { "seq-link" }),
                    ("data-from", &l.from.0.to_string()),
                    ("data-to", &l.to.0.to_string()),
                ],
            );
            let _ = links.append_child(&path);
        }
        let _ = links.append_child(&with(
            svg("path"),
            &[("id", "seq-temp"), ("class", "seq-temp")],
        ));
        let _ = c.append_child(&links);

        let selection = self.viewer.selection();
        for n in &layout.nodes {
            let hidden = if n.hidden { " hidden-node" } else { "" };
            let system = n.system.as_deref().unwrap_or("No system");
            let node = with(
                create("div", &format!("seq-node {}{hidden}", n.status.id()), ""),
                &[
                    ("data-id", &n.id.0.to_string()),
                    (
                        "style",
                        &format!(
                            "left:{};top:{};width:{};--sys:{}",
                            px(n.x),
                            px(n.y),
                            px(n.w),
                            hex(n.color)
                        ),
                    ),
                    ("data-system", system),
                    ("aria-selected", &(selection == Some(n.id)).to_string()),
                    ("title", &format!("{} · {system} · {}", n.name, n.date)),
                ],
            );
            append(
                &node,
                &[
                    &create("span", "cell", ""),
                    &create("span", "port in", ""),
                    &create("span", "seq-name", &n.name),
                    &create("span", "seq-date", &n.short_date),
                    &with(
                        create("span", "port out", ""),
                        &[(
                            "title",
                            "Drag onto another element: it installs after this one",
                        )],
                    ),
                ],
            );
            let _ = c.append_child(&node);
        }
        // The legend: the systems the nodes are colored by.
        let legend: HtmlElement = el("seq-legend");
        legend.set_inner_html("");
        for (name, color) in &layout.systems {
            let chip = create("span", "chip", "");
            let swatch = with(
                create("i", "", ""),
                &[("style", &format!("--sys:{}", hex(*color)))],
            );
            append(&chip, &[&swatch, &create("span", "", name)]);
            let _ = legend.append_child(&chip);
        }
        set_text(
            "seq-count",
            &format!(
                "{} elements · {} links",
                layout.nodes.len(),
                layout.links.len()
            ),
        );
        *self.layout.borrow_mut() = Some(layout);
        self.sync_hover(self.hovered.get());
        self.time_changed();
    }

    /// The schedule the timeline covers.
    fn range(&self) -> (basil_core::Timestamp, basil_core::Timestamp) {
        let t = self.viewer.time();
        self.viewer.session().schedule_range().unwrap_or((t, t))
    }

    /// The 4D cursor moved: move the playhead and restyle statuses without a rebuild. During
    /// playback the playhead stays in view.
    pub fn time_changed(&self) {
        if !self.is_open() {
            return;
        }
        let playing = self.viewer.session().is_playing();
        let engine = self.viewer.engine();
        let t = engine.time();
        if let Some(layout) = self.layout.borrow().as_ref() {
            let x = layout.x_of(t);
            for sel in [".seq-now", ".seq-playhead"] {
                if let Ok(Some(e)) = self.canvas.query_selector(sel) {
                    let _ = e.set_attribute("style", &format!("left:{}", px(x)));
                }
            }
            // Today's column, and its cell on the ruler.
            let i = layout.day_index(t);
            let today_x = LEFT + i as f64 * layout.px_per_day;
            if let Ok(Some(e)) = self.canvas.query_selector(".seq-today") {
                let _ = e.set_attribute("style", &format!("left:{}", px(today_x)));
            }
            let current = format!(".day[data-i=\"{i}\"]");
            if let Ok(Some(old)) = self.canvas.query_selector(".day.today")
                && !old.matches(&current).unwrap_or(false)
            {
                let _ = old.class_list().remove_1("today");
            }
            if let Ok(Some(cell)) = self.canvas.query_selector(&current) {
                let _ = cell.class_list().add_1("today");
            }
            if let Ok(Some(ruler)) = self.canvas.query_selector(".seq-ruler") {
                let _ = ruler.set_attribute("aria-valuenow", &t.0.to_string());
                let _ =
                    ruler.set_attribute("aria-valuetext", &basil_web::session::describe::date(t));
            }
            if playing {
                let scroll: HtmlElement = el("seq-scroll");
                let (left, width) = (scroll.scroll_left() as f64, scroll.client_width() as f64);
                if x < left + 40.0 || x > left + width - 80.0 {
                    scroll.set_scroll_left((x - width * 0.3).max(0.0) as i32);
                }
            }
        }
        if let Ok(nodes) = self.canvas.query_selector_all(".seq-node") {
            for i in 0..nodes.length() {
                let Some(n) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                    continue;
                };
                if let Some(e) = data_u32(&n, "id").and_then(|id| engine.scene().get(EntityId(id)))
                {
                    let status = basil_web::session::describe::Status::of(e, t);
                    let hidden = if engine.is_hidden(e.id) {
                        " hidden-node"
                    } else {
                        ""
                    };
                    n.set_class_name(&format!("seq-node {}{hidden}", status.id()));
                }
            }
        }
    }

    pub fn sync_selection(&self) {
        let selection = self.viewer.selection();
        if let Ok(nodes) = self.canvas.query_selector_all(".seq-node") {
            for i in 0..nodes.length() {
                if let Some(n) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let on = data_u32(&n, "id") == selection.map(|s| s.0);
                    let _ = n.set_attribute("aria-selected", &on.to_string());
                }
            }
        }
        self.reveal(selection);
    }

    fn reveal(&self, id: Option<EntityId>) {
        let Some(id) = id else { return };
        if let Ok(Some(n)) = self
            .canvas
            .query_selector(&format!(".seq-node[data-id=\"{}\"]", id.0))
        {
            let opts = web_sys::ScrollIntoViewOptions::new();
            opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
            opts.set_inline(web_sys::ScrollLogicalPosition::Nearest);
            n.scroll_into_view_with_scroll_into_view_options(&opts);
        }
    }

    /// Mark the node of the entity hovered in 3D (or here).
    pub fn sync_hover(&self, id: Option<EntityId>) {
        self.hovered.set(id);
        if let Ok(nodes) = self.canvas.query_selector_all(".seq-node") {
            for i in 0..nodes.length() {
                if let Some(n) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    if id.is_some() && data_u32(&n, "id") == id.map(|s| s.0) {
                        let _ = n.set_attribute("data-hovered", "true");
                    } else {
                        let _ = n.remove_attribute("data-hovered");
                    }
                }
            }
        }
    }

    /// Delete or Backspace: remove the selected link. Returns true if there was one.
    pub fn delete_selected_link(&self) -> bool {
        if !self.is_open() {
            return false;
        }
        let Some((from, to)) = self.link.take() else {
            return false;
        };
        let r = self.viewer.update(|s| s.unlink(from, to));
        match r {
            Ok(()) => self.message("Link removed (⌘Z to undo)", false),
            Err(e) => self.message(&e.to_string(), true),
        }
        self.render();
        true
    }

    pub fn clear_link(&self) {
        if self.link.take().is_some() {
            self.render();
        }
    }

    fn name(&self, id: EntityId) -> String {
        self.viewer
            .engine()
            .scene()
            .get(id)
            .map_or(String::new(), |e| e.name.clone())
    }

    /// Install dates of every entity, to report how many a change moved.
    fn starts(&self) -> Vec<(EntityId, Option<basil_core::Timestamp>)> {
        self.viewer
            .engine()
            .scene()
            .entities()
            .iter()
            .map(|e| (e.id, e.lifespan.start))
            .collect()
    }

    fn moved_since(&self, before: &[(EntityId, Option<basil_core::Timestamp>)]) -> usize {
        let after = self.starts();
        before.iter().zip(&after).filter(|(a, b)| a != b).count()
    }

    fn on_down(&self, e: &PointerEvent) {
        if e.button() != 0 {
            return;
        }
        let at = pointer_in(&self.canvas, e);
        if target_closest(e, ".seq-ruler").is_some() {
            let _ = self.canvas.set_pointer_capture(e.pointer_id());
            *self.drag.borrow_mut() = Some(Drag::Scrub);
            self.scrub_to(at.0);
            return;
        }
        if let Some(port) = target_closest(e, ".port.out") {
            let Some(node) = port.closest(".seq-node").ok().flatten() else {
                return;
            };
            if let Some(from) = data_u32(&node, "id").map(EntityId)
                && let Some(n) = self
                    .layout
                    .borrow()
                    .as_ref()
                    .and_then(|l| l.node(from).cloned())
            {
                e.prevent_default();
                let _ = self.canvas.set_pointer_capture(e.pointer_id());
                *self.drag.borrow_mut() = Some(Drag::Link {
                    from,
                    start: n.out_port(),
                });
                self.message("Drop on the element that installs after this one", false);
            }
            return;
        }
        if let Some(node) = target_closest(e, ".seq-node") {
            if let (Some(id), Ok(node)) = (
                data_u32(&node, "id").map(EntityId),
                node.dyn_into::<HtmlElement>(),
            ) {
                let x0 = self
                    .layout
                    .borrow()
                    .as_ref()
                    .and_then(|l| l.node(id).map(|n| n.x))
                    .unwrap_or(0.0);
                let _ = self.canvas.set_pointer_capture(e.pointer_id());
                *self.drag.borrow_mut() = Some(Drag::Node {
                    id,
                    node,
                    grab: at.0,
                    x0,
                    moved: false,
                });
            }
            return;
        }
        if let Some(title) = target_closest(e, ".seq-lane-title[data-group]") {
            let g = data_u32(&title, "group").map(basil_core::GroupId);
            self.viewer.update(|s| s.select_group(g));
            return;
        }
        if let Some(path) = target_closest(e, ".seq-link") {
            let link = data_u32(&path, "from").zip(data_u32(&path, "to"));
            self.link.set(link.map(|(a, b)| (EntityId(a), EntityId(b))));
            if let Some((a, b)) = self.link.get() {
                self.message(
                    &format!(
                        "{} installs after {} · Delete to remove",
                        self.name(b),
                        self.name(a)
                    ),
                    false,
                );
            }
            self.render();
            return;
        }
        self.clear_link();
    }

    fn on_move(&self, e: &PointerEvent) {
        let at = pointer_in(&self.canvas, e);
        let mut drag = self.drag.borrow_mut();
        match drag.as_mut() {
            Some(Drag::Scrub) => {
                drop(drag);
                self.scrub_to(at.0);
            }
            Some(Drag::Link { start, .. }) => {
                let (a, b) = (*start, at);
                let dx = ((b.0 - a.0).abs() * 0.5).max(36.0);
                if let Ok(Some(temp)) = self.canvas.query_selector("#seq-temp") {
                    let _ = temp.set_attribute(
                        "d",
                        &format!(
                            "M{:.1},{:.1} C{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}",
                            a.0,
                            a.1,
                            a.0 + dx,
                            a.1,
                            b.0 - dx,
                            b.1,
                            b.0,
                            b.1
                        ),
                    );
                }
            }
            Some(Drag::Node {
                node,
                grab,
                x0,
                moved,
                ..
            }) => {
                let dx = at.0 - *grab;
                *moved |= dx.abs() > 3.0;
                if *moved && let Some(layout) = self.layout.borrow().as_ref() {
                    // Snap to whole days, and show the date it would move to.
                    let t = layout.date_at(*x0 + dx);
                    let _ = node.style().set_property("left", &px(layout.x_of(t)));
                    let _ = node.class_list().add_1("dragging");
                    if let Ok(Some(date)) = node.query_selector(".seq-date") {
                        date.set_text_content(Some(&sequence::short_date(t)));
                    }
                }
            }
            None => {
                drop(drag);
                let id = target_closest(e, ".seq-node")
                    .and_then(|n| data_u32(&n, "id"))
                    .map(EntityId);
                if id != self.hovered.get() {
                    self.viewer.set_hover(id);
                }
            }
        }
    }

    fn on_up(&self, e: &PointerEvent) {
        let Some(drag) = self.drag.borrow_mut().take() else {
            return;
        };
        let before = self.starts();
        match drag {
            // Scrubbing changes only the date: nothing to rebuild.
            Drag::Scrub => return,
            Drag::Link { from, .. } => {
                let target = document()
                    .element_from_point(e.client_x() as f32, e.client_y() as f32)
                    .and_then(|t| t.closest(".seq-node").ok().flatten())
                    .and_then(|n| data_u32(&n, "id"))
                    .map(EntityId);
                match target {
                    Some(to) if to != from => {
                        let r = self.viewer.update(|s| s.link(from, to));
                        match r {
                            Ok(()) => {
                                let moved = self.moved_since(&before);
                                let note = match moved {
                                    0 => String::new(),
                                    1 => " · 1 date moved".into(),
                                    n => format!(" · {n} dates moved"),
                                };
                                self.message(
                                    &format!(
                                        "{} now installs after {}{note}",
                                        self.name(to),
                                        self.name(from)
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.message(&format!("Can't link: {err}"), true),
                        }
                    }
                    _ => self.message("", false),
                }
            }
            Drag::Node {
                id,
                grab,
                x0,
                moved,
                ..
            } => {
                if moved {
                    let dx = pointer_in(&self.canvas, e).0 - grab;
                    let t = self.layout.borrow().as_ref().map(|l| l.date_at(x0 + dx));
                    if let Some(t) = t {
                        let r = self.viewer.update(|s| s.set_install_date(id, t));
                        match r {
                            Ok(()) => {
                                let moved = self.moved_since(&before);
                                let start = self
                                    .viewer
                                    .engine()
                                    .scene()
                                    .get(id)
                                    .and_then(|e| e.lifespan.start)
                                    .map_or(String::new(), basil_web::session::describe::date);
                                let others = moved.saturating_sub(1);
                                self.message(
                                    &format!(
                                        "{} installs {start}{}",
                                        self.name(id),
                                        if others > 0 {
                                            format!(" · {others} after it moved too")
                                        } else {
                                            String::new()
                                        }
                                    ),
                                    false,
                                );
                            }
                            Err(err) => self.message(&err.to_string(), true),
                        }
                    }
                } else {
                    self.viewer
                        .select((self.viewer.selection() != Some(id)).then_some(id));
                }
            }
        }
        self.render();
    }

    /// Set the date to the day under drawer x-position `x`.
    fn scrub_to(&self, x: f64) {
        let t = self.layout.borrow().as_ref().map(|l| l.date_at(x));
        if let Some(t) = t {
            report(self.viewer.set_time(t));
        }
    }

    /// Keyboard on the focused ruler: Home/End jump to the ends of the schedule, arrows step a
    /// day, Page Up/Down a week. Returns true if the key was used.
    fn on_key(&self, key: &str) -> bool {
        use basil_core::schedule::DAY;
        let (lo, hi) = self.range();
        let now = self.viewer.time().0;
        let t = match key {
            "Home" => lo.0,
            "End" => hi.0,
            "ArrowLeft" | "ArrowDown" => now - DAY,
            "ArrowRight" | "ArrowUp" => now + DAY,
            "PageDown" => now - 7 * DAY,
            "PageUp" => now + 7 * DAY,
            _ => return false,
        };
        report(
            self.viewer
                .set_time(basil_core::Timestamp(t.clamp(lo.0, hi.0.max(lo.0)))),
        );
        true
    }

    fn zoom_by(&self, factor: f64) {
        self.zoom.set((self.zoom.get() * factor).clamp(2.0, 80.0));
        self.render();
    }

    pub fn install(self: &Rc<Self>) -> Vec<Listener> {
        let mut out = Vec::new();
        let canvas: &web_sys::EventTarget = self.canvas.as_ref();
        {
            let s = self.clone();
            out.push(Listener::typed(
                canvas,
                "pointerdown",
                None,
                move |e: PointerEvent| s.on_down(&e),
            ));
        }
        {
            let s = self.clone();
            out.push(Listener::typed(
                canvas,
                "pointermove",
                None,
                move |e: PointerEvent| s.on_move(&e),
            ));
        }
        {
            let s = self.clone();
            out.push(Listener::typed(
                canvas,
                "pointerup",
                None,
                move |e: PointerEvent| s.on_up(&e),
            ));
        }
        {
            let s = self.clone();
            out.push(Listener::typed(
                canvas,
                "pointercancel",
                None,
                move |_: PointerEvent| {
                    s.drag.borrow_mut().take();
                    s.render();
                },
            ));
        }
        {
            let s = self.clone();
            out.push(Listener::new(canvas, "pointerleave", None, move |_| {
                if s.drag.borrow().is_none() && s.hovered.get().is_some() {
                    s.viewer.set_hover(None);
                }
            }));
        }
        {
            // Ctrl/⌘ + wheel zooms the time axis.
            let s = self.clone();
            let scroll: HtmlElement = el("seq-scroll");
            out.push(Listener::typed(
                scroll.as_ref(),
                "wheel",
                Some(false),
                move |e: WheelEvent| {
                    if e.ctrl_key() || e.meta_key() {
                        e.prevent_default();
                        s.zoom_by(if e.delta_y() > 0.0 { 1.0 / 1.25 } else { 1.25 });
                    }
                },
            ));
        }
        {
            let s = self.clone();
            out.push(on_click("seq-zoom-in", move || s.zoom_by(1.4)));
        }
        {
            let s = self.clone();
            out.push(on_click("seq-zoom-out", move || s.zoom_by(1.0 / 1.4)));
        }
        {
            let s = self.clone();
            out.push(Listener::typed(
                canvas,
                "keydown",
                None,
                move |e: web_sys::KeyboardEvent| {
                    if target_closest(&e, ".seq-ruler").is_some() && s.on_key(&e.key()) {
                        e.prevent_default();
                        e.stop_propagation();
                    }
                },
            ));
        }
        {
            let s = self.clone();
            out.push(on_click("toggle-sequence", move || s.toggle()));
        }
        out
    }

    /// Scroll so the drawer's content point `(x, y)` is centered.
    fn center_on(&self, x: f64, y: f64) {
        let scroll: HtmlElement = el("seq-scroll");
        scroll.set_scroll_left((x - scroll.client_width() as f64 / 2.0).max(0.0) as i32);
        scroll.set_scroll_top((y - scroll.client_height() as f64 / 2.0).max(0.0) as i32);
    }

    /// Scroll so the given nodes' midpoint is in the middle of the drawer.
    pub fn focus(&self, ids: &[EntityId]) {
        let centers: Vec<(f64, f64)> = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            ids.iter()
                .filter_map(|id| layout.node(*id))
                .map(|n| (n.x + n.w * 0.5, n.y + NODE_H * 0.5))
                .collect()
        };
        if centers.is_empty() {
            return;
        }
        let k = centers.len() as f64;
        let (x, y) = centers
            .iter()
            .fold((0.0, 0.0), |(ax, ay), (x, y)| (ax + x / k, ay + y / k));
        self.center_on(x, y);
    }

    /// For tests: the client position of a node's out-port, in-port or center.
    pub fn point(&self, id: EntityId, part: &str) -> Option<(f64, f64)> {
        let (x, y) = {
            let layout = self.layout.borrow();
            let n = layout.as_ref()?.node(id)?;
            match part {
                "in" => n.in_port(),
                "out" => (n.x + n.w - 2.0, n.y + NODE_H * 0.5),
                _ => (n.x + n.w * 0.5, n.y + NODE_H * 0.5),
            }
        };
        let r = self.canvas.get_bounding_client_rect();
        Some((r.left() + x, r.top() + y))
    }

    /// For tests: scroll a link's midpoint into view and return its client position.
    pub fn link_point(&self, from: EntityId, to: EntityId) -> Option<(f64, f64)> {
        let mid = {
            let layout = self.layout.borrow();
            layout
                .as_ref()?
                .links
                .iter()
                .find(|l| l.from == from && l.to == to)?
                .mid
        };
        self.center_on(mid.0, mid.1);
        let r = self.canvas.get_bounding_client_rect();
        Some((r.left() + mid.0, r.top() + mid.1))
    }
}
