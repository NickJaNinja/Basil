//! The display wheel (Z) and the display switcher (top right).
//!
//! Z opens a pie under the pointer: the top half picks how the model is drawn (wireframe,
//! inspect, render), the bottom half how it's colored (element, systems, install status). Move
//! toward a choice and click, or hold Z, point and let go. Z again, Esc or a click in the middle
//! closes it. The switcher offers the same choices as buttons, in any mode.

use crate::ui::{
    append, create, data_u32, document, el, html, on_click, report, set_pressed, target_closest,
    with,
};
use basil_web::session::Coloring;
use basil_web::{Action, Listener, ViewMode, WebViewer};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, PointerEvent};

#[derive(Clone, Copy, PartialEq)]
enum Choice {
    Mode(ViewMode),
    Coloring(Coloring),
}

/// Choices and their directions (degrees, screen space: 0 = right, 90 = down).
const ITEMS: [(Choice, f64); 6] = [
    (Choice::Mode(ViewMode::Wireframe), -150.0),
    (Choice::Mode(ViewMode::Inspect), -90.0),
    (Choice::Mode(ViewMode::Render), -30.0),
    (Choice::Coloring(Coloring::Status), 30.0),
    (Choice::Coloring(Coloring::Systems), 90.0),
    (Choice::Coloring(Coloring::Element), 150.0),
];
/// Distance of the choices from the center (px).
const RADIUS: f64 = 98.0;
/// Pointer this close to the center picks nothing.
const DEAD_ZONE: f64 = 24.0;
/// Holding Z at least this long (ms) then letting go picks what's pointed at.
const HOLD_MS: f64 = 260.0;

const ICON_WIREFRAME: &str = r#"<path d="M12 3 4 7.5v9L12 21l8-4.5v-9z M4 7.5 12 12l8-4.5 M12 12v9" /><path d="M4 16.5 12 12 M12 3v9" stroke-dasharray="2 2" />"#;
const ICON_INSPECT: &str = r#"<path d="M10 3 3 7v8l7 4 7-4V7z" /><path d="m13.5 13.5 4 9 1.6-3.4 3.4-1.6z" class="filled" />"#;
const ICON_RENDER: &str = r#"<circle cx="12" cy="12" r="4.2" class="filled" /><path d="M12 2.5v2.4M12 19.1v2.4M2.5 12h2.4M19.1 12h2.4M5.3 5.3l1.7 1.7M17 17l1.7 1.7M5.3 18.7 7 17M17 7l1.7-1.7" />"#;
const ICON_ELEMENT: &str = r#"<rect x="4" y="4" width="7" height="7" rx="1.5" class="filled" /><rect x="13" y="4" width="7" height="7" rx="1.5" /><rect x="4" y="13" width="7" height="7" rx="1.5" /><rect x="13" y="13" width="7" height="7" rx="1.5" class="filled" />"#;
const ICON_SYSTEMS: &str = r#"<path d="M3 6.5h18M3 12h18M3 17.5h18" /><circle cx="8" cy="6.5" r="1.8" class="filled" /><circle cx="15" cy="12" r="1.8" class="filled" /><circle cx="10" cy="17.5" r="1.8" class="filled" />"#;
const ICON_STATUS: &str = r#"<rect x="3.5" y="5" width="17" height="15.5" rx="2" /><path d="M3.5 10h17M8 3v4M16 3v4" /><path d="m8.5 15 2.3 2.2 4.7-4.6" />"#;

impl Choice {
    fn label(self) -> &'static str {
        match self {
            Choice::Mode(m) => m.label(),
            Choice::Coloring(c) => c.label(),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Choice::Mode(ViewMode::Wireframe) => ICON_WIREFRAME,
            Choice::Mode(ViewMode::Inspect) => ICON_INSPECT,
            Choice::Mode(ViewMode::Render) => ICON_RENDER,
            Choice::Coloring(Coloring::Element) => ICON_ELEMENT,
            Choice::Coloring(Coloring::Systems) => ICON_SYSTEMS,
            Choice::Coloring(Coloring::Status) => ICON_STATUS,
        }
    }

    fn action(self) -> Action {
        match self {
            Choice::Mode(mode) => Action::SetViewMode { mode },
            Choice::Coloring(coloring) => Action::SetColoring { coloring },
        }
    }

    fn is_current(self, viewer: &WebViewer) -> bool {
        match self {
            Choice::Mode(m) => viewer.view_mode() == m,
            Choice::Coloring(c) => viewer.session().coloring() == Some(c),
        }
    }
}

pub fn mode_id(mode: ViewMode) -> &'static str {
    match mode {
        ViewMode::Wireframe => "wireframe",
        ViewMode::Inspect => "inspect",
        ViewMode::Render => "render",
    }
}

pub struct Wheel {
    viewer: WebViewer,
    /// Covers the viewport while open, so pointing doesn't orbit the camera.
    root: HtmlElement,
    ring: HtmlElement,
    needle: HtmlElement,
    items: Vec<HtmlElement>,
    center: Cell<(f64, f64)>,
    hot: Cell<Option<usize>>,
    opened_at: Cell<f64>,
    /// Last pointer position over the viewport (stage-relative).
    pointer: Cell<Option<(f64, f64)>>,
}

fn now() -> f64 {
    js_sys::Date::now()
}

impl Wheel {
    pub fn new(viewer: WebViewer) -> Rc<Wheel> {
        let root: HtmlElement = el("wheel");
        root.set_inner_html("");
        let ring = html(create("div", "wheel-ring", ""));
        let hub = create("div", "wheel-hub", "");
        append(
            &hub,
            &[&create("span", "", "Draw"), &create("span", "", "Color")],
        );
        let needle = html(create("div", "wheel-needle", ""));
        let mut items = Vec::new();
        for (i, (choice, angle)) in ITEMS.iter().enumerate() {
            let b = html(with(
                create("button", "wheel-item", ""),
                &[
                    ("type", "button"),
                    ("data-index", &i.to_string()),
                    ("data-choice", &choice.label().to_lowercase()),
                    ("aria-pressed", "false"),
                ],
            ));
            b.set_inner_html(&format!(
                r#"<svg viewBox="0 0 24 24" aria-hidden="true">{}</svg><span>{}</span>"#,
                choice.icon(),
                choice.label()
            ));
            // Around the circle; side choices pushed out a little so the pills clear the hub.
            let a = angle.to_radians();
            let (x, y) = (a.cos() * RADIUS, a.sin() * RADIUS);
            let x = x + a.cos().signum() * if a.cos().abs() > 0.3 { 18.0 } else { 0.0 };
            let _ = b.style().set_property(
                "transform",
                &format!("translate({x:.1}px, {y:.1}px) translate(-50%, -50%)"),
            );
            items.push(b);
        }
        let _ = ring.append_child(&hub);
        let _ = ring.append_child(&needle);
        for b in &items {
            let _ = ring.append_child(b);
        }
        let _ = root.append_child(&ring);
        Rc::new(Wheel {
            viewer,
            root,
            ring,
            needle,
            items,
            center: Cell::new((0.0, 0.0)),
            hot: Cell::new(None),
            opened_at: Cell::new(0.0),
            pointer: Cell::new(None),
        })
    }

    pub fn is_open(&self) -> bool {
        !self.root.hidden()
    }

    fn stage(&self) -> HtmlElement {
        self.root
            .parent_element()
            .map(html)
            .expect("the wheel is mounted inside the stage")
    }

    /// Open under the pointer (or in the middle of the viewport), kept fully on screen.
    pub fn open(&self) {
        let stage = self.stage();
        let (w, h) = (stage.client_width() as f64, stage.client_height() as f64);
        let (x, y) = self.pointer.get().unwrap_or((w / 2.0, h / 2.0));
        let (mx, my) = (RADIUS + 95.0, RADIUS + 30.0);
        let clamp = |v: f64, m: f64, size: f64| {
            if size < 2.0 * m {
                size / 2.0
            } else {
                v.clamp(m, size - m)
            }
        };
        let c = (clamp(x, mx, w), clamp(y, my, h));
        self.center.set(c);
        let style = self.ring.style();
        let _ = style.set_property("left", &format!("{:.0}px", c.0));
        let _ = style.set_property("top", &format!("{:.0}px", c.1));
        for (b, (choice, _)) in self.items.iter().zip(ITEMS) {
            set_pressed(b, choice.is_current(&self.viewer));
        }
        self.set_hot(None);
        self.opened_at.set(now());
        self.root.set_hidden(false);
    }

    pub fn close(&self) {
        self.root.set_hidden(true);
        self.set_hot(None);
    }

    /// Z pressed: open, or close if open.
    pub fn toggle(&self) {
        if self.is_open() {
            self.close();
        } else {
            self.open();
        }
    }

    /// Z released: after a hold, pick what's pointed at.
    pub fn release(&self) {
        if self.is_open()
            && now() - self.opened_at.get() >= HOLD_MS
            && let Some(i) = self.hot.get()
        {
            self.choose(i);
        }
    }

    fn set_hot(&self, hot: Option<usize>) {
        self.hot.set(hot);
        for (i, b) in self.items.iter().enumerate() {
            let _ = b.class_list().toggle_with_force("hot", hot == Some(i));
        }
        let _ = self
            .needle
            .class_list()
            .toggle_with_force("on", hot.is_some());
        if let Some(i) = hot {
            let _ = self
                .needle
                .style()
                .set_property("transform", &format!("rotate({}deg)", ITEMS[i].1));
        }
    }

    /// The choice in the direction of (`x`, `y`) from the center, if outside the dead zone.
    fn aim(&self, x: f64, y: f64) -> Option<usize> {
        let (cx, cy) = self.center.get();
        let (dx, dy) = (x - cx, y - cy);
        if dx.hypot(dy) < DEAD_ZONE {
            return None;
        }
        let angle = dy.atan2(dx).to_degrees();
        let off = |a: f64| ((angle - a + 540.0).rem_euclid(360.0) - 180.0).abs();
        (0..ITEMS.len()).min_by(|&a, &b| off(ITEMS[a].1).total_cmp(&off(ITEMS[b].1)))
    }

    fn choose(&self, i: usize) {
        self.close();
        report(self.viewer.perform(&ITEMS[i].0.action()));
    }

    /// The pointer in the stage's padding box, where the wheel is positioned (inside its border).
    fn local(&self, e: &PointerEvent) -> (f64, f64) {
        let stage = self.stage();
        let r = stage.get_bounding_client_rect();
        (
            e.client_x() as f64 - r.left() - stage.client_left() as f64,
            e.client_y() as f64 - r.top() - stage.client_top() as f64,
        )
    }

    pub fn install(self: &Rc<Self>) -> Vec<Listener> {
        let mut out = Vec::new();
        {
            // Remember where the pointer is over the viewport, to open there.
            let w = self.clone();
            let stage = self.stage();
            out.push(Listener::typed(
                stage.as_ref(),
                "pointermove",
                None,
                move |e: PointerEvent| w.pointer.set(Some(w.local(&e))),
            ));
            let w = self.clone();
            out.push(Listener::new(
                stage.as_ref(),
                "pointerleave",
                None,
                move |_| w.pointer.set(None),
            ));
        }
        {
            let w = self.clone();
            out.push(Listener::typed(
                self.root.as_ref(),
                "pointermove",
                None,
                move |e: PointerEvent| {
                    let (x, y) = w.local(&e);
                    w.set_hot(w.aim(x, y));
                },
            ));
        }
        {
            // Click a choice, or anywhere in its direction; in the middle, close.
            let w = self.clone();
            out.push(Listener::typed(
                self.root.as_ref(),
                "pointerup",
                None,
                move |e: PointerEvent| {
                    e.prevent_default();
                    let on_item = e
                        .target()
                        .and_then(|t| t.dyn_into::<Element>().ok())
                        .and_then(|t| t.closest(".wheel-item").ok().flatten())
                        .and_then(|b| data_u32(&b, "index"))
                        .map(|i| i as usize);
                    let (x, y) = w.local(&e);
                    match on_item.or_else(|| w.aim(x, y)) {
                        Some(i) => w.choose(i),
                        None => w.close(),
                    }
                },
            ));
            out.push(Listener::new(
                self.root.as_ref(),
                "contextmenu",
                None,
                |e| e.prevent_default(),
            ));
        }
        out
    }
}

/// Reflect the view mode and coloring on the switcher.
pub fn sync_display(viewer: &WebViewer) {
    let mode = mode_id(viewer.view_mode());
    let coloring = viewer.session().coloring().map(|c| c.id());
    let buttons = document()
        .query_selector_all("#display button")
        .expect("the selector is valid CSS");
    for i in 0..buttons.length() {
        let Some(b) = buttons.item(i).and_then(|b| b.dyn_into::<Element>().ok()) else {
            continue;
        };
        if let Some(m) = b.get_attribute("data-mode") {
            set_pressed(&b, m == mode);
        } else if let Some(c) = b.get_attribute("data-coloring") {
            set_pressed(&b, Some(c.as_str()) == coloring);
        }
    }
}

/// Wire the switcher's buttons.
pub fn install_display(viewer: &WebViewer, wheel: &Rc<Wheel>) -> Vec<Listener> {
    let display: HtmlElement = el("display");
    let v = viewer.clone();
    let mut out = vec![Listener::new(display.as_ref(), "click", None, move |e| {
        let Some(b) = target_closest(&e, "button") else {
            return;
        };
        let action = match (
            b.get_attribute("data-mode"),
            b.get_attribute("data-coloring"),
        ) {
            (Some(m), _) => ViewMode::ALL
                .into_iter()
                .find(|x| mode_id(*x) == m)
                .map(|mode| Action::SetViewMode { mode }),
            (_, Some(c)) => Coloring::ALL
                .into_iter()
                .find(|x| x.id() == c)
                .map(|coloring| Action::SetColoring { coloring }),
            _ => None,
        };
        if let Some(a) = action {
            report(v.perform(&a));
        }
    })];
    let w = wheel.clone();
    out.push(on_click("open-wheel", move || {
        w.pointer.set(None);
        w.open();
    }));
    out
}
