//! Small DOM helpers shared by the app's panels.

use basil_core::Timestamp;
use basil_web::Listener;
use basil_web::session::describe;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement, Window};

pub fn window() -> Window {
    web_sys::window().expect("the viewer runs in a browser window")
}

pub fn document() -> Document {
    window()
        .document()
        .expect("a browser window has a document")
}

/// The element `#id` from index.html, as `T`.
#[expect(
    clippy::panic,
    reason = "index.html ships with this code: a missing or mistyped element is a build bug, and the message names it"
)]
pub fn el<T: JsCast>(id: &str) -> T {
    document()
        .get_element_by_id(id)
        .unwrap_or_else(|| panic!("#{id} missing from index.html"))
        .dyn_into()
        .unwrap_or_else(|_| panic!("#{id} has an unexpected element type"))
}

pub fn set_text(id: &str, text: &str) {
    el::<HtmlElement>(id).set_text_content(Some(text));
}

pub fn create(tag: &str, class: &str, text: &str) -> Element {
    let e = document()
        .create_element(tag)
        .expect("tag names in this app are valid");
    if !class.is_empty() {
        e.set_class_name(class);
    }
    if !text.is_empty() {
        e.set_text_content(Some(text));
    }
    e
}

/// An element with attributes, e.g. `with(create("input", "", ""), &[("type", "date")])`.
pub fn with(e: Element, attrs: &[(&str, &str)]) -> Element {
    for (k, v) in attrs {
        let _ = e.set_attribute(k, v);
    }
    e
}

/// An SVG element (`svg`, `path`, ...).
pub fn svg(tag: &str) -> Element {
    document()
        .create_element_ns(Some("http://www.w3.org/2000/svg"), tag)
        .expect("SVG tag names in this app are valid")
}

/// `e` as an [`HtmlElement`]; for elements this app creates from HTML tags.
pub fn html(e: Element) -> HtmlElement {
    e.dyn_into()
        .expect("an element created from an HTML tag is an HtmlElement")
}

pub fn append(parent: &Element, children: &[&Element]) {
    for c in children {
        let _ = parent.append_child(c);
    }
}

pub fn set_pressed(e: &Element, on: bool) {
    let _ = e.set_attribute("aria-pressed", &on.to_string());
}

pub fn report<T>(r: Result<T, impl std::fmt::Display>) {
    if let Err(e) = r {
        web_sys::console::error_1(&format!("basil: {e}").into());
    }
}

pub fn on_click(id: &str, f: impl FnMut() + 'static) -> Listener {
    let mut f = f;
    Listener::new(el::<HtmlElement>(id).as_ref(), "click", None, move |_| f())
}

/// The element (or nearest ancestor) matching `selector` that an event happened on.
pub fn target_closest(e: &web_sys::Event, selector: &str) -> Option<Element> {
    e.target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|t| t.closest(selector).ok().flatten())
}

/// A numeric `data-*` attribute.
pub fn data_u32(e: &Element, name: &str) -> Option<u32> {
    e.get_attribute(&format!("data-{name}"))?.parse().ok()
}

/// `YYYY-MM-DD` for `<input type="date">`.
pub fn date_value(t: Option<Timestamp>) -> String {
    t.map_or(String::new(), describe::date)
}

/// Parse `YYYY-MM-DD` (UTC midnight).
pub fn parse_date(s: &str) -> Option<Timestamp> {
    let mut parts = s.trim().splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d))
        .then(|| Timestamp(describe::days_from_civil(y, m, d) * 86_400))
}

// ------------------------------------------------------------------ resizable panels

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// Which way a splitter resizes its panel.
#[derive(Clone, Copy)]
pub enum Resize {
    /// A vertical bar changing the panel's width; `grow` is +1 if dragging right grows it.
    Width { grow: f64 },
    /// A horizontal bar changing the panel's height; `grow` is +1 if dragging down grows it.
    Height { grow: f64 },
}

fn apply_size(panel: &HtmlElement, resize: Resize, px: f64) {
    let style = panel.style();
    let prop = match resize {
        Resize::Width { .. } => "width",
        Resize::Height { .. } => "height",
    };
    let _ = style.set_property(prop, &format!("{px:.0}px"));
    let _ = style.set_property("flex", "none");
    let _ = style.set_property("max-height", "none");
}

/// Make `handle` a drag bar that resizes `panel` (remembered per viewer; double-click resets).
/// Sizes stay between `min` px and `max` of the parent's size. With `collapse`, dragging below
/// `min` calls it instead (and the panel keeps its size from before the drag, to reopen at).
pub fn splitter(
    handle: &str,
    panel: &str,
    resize: Resize,
    min: f64,
    max: f64,
    collapse: Option<std::rc::Rc<dyn Fn()>>,
) -> Vec<Listener> {
    let handle: HtmlElement = el(handle);
    let panel: HtmlElement = el(panel);
    let key = format!("basil.size.{}", panel.id());
    if let Some(px) = storage()
        .and_then(|s| s.get_item(&key).ok().flatten())
        .and_then(|v| v.parse::<f64>().ok())
    {
        apply_size(&panel, resize, px);
    }
    let start = std::rc::Rc::new(std::cell::Cell::new(None::<(f64, f64)>));
    let mut out = Vec::new();
    {
        let (start, panel, h) = (start.clone(), panel.clone(), handle.clone());
        out.push(Listener::typed(
            handle.as_ref(),
            "pointerdown",
            None,
            move |e: web_sys::PointerEvent| {
                if e.button() != 0 {
                    return;
                }
                e.prevent_default();
                let _ = h.set_pointer_capture(e.pointer_id());
                let _ = h.class_list().add_1("dragging");
                let r = panel.get_bounding_client_rect();
                let (pos, size) = match resize {
                    Resize::Width { .. } => (e.client_x() as f64, r.width()),
                    Resize::Height { .. } => (e.client_y() as f64, r.height()),
                };
                start.set(Some((pos, size)));
            },
        ));
    }
    {
        let (start, panel, h) = (start.clone(), panel.clone(), handle.clone());
        out.push(Listener::typed(
            handle.as_ref(),
            "pointermove",
            None,
            move |e: web_sys::PointerEvent| {
                let Some((pos0, size0)) = start.get() else {
                    return;
                };
                let parent = panel.parent_element().map(|p| p.get_bounding_client_rect());
                let (delta, grow, room) = match resize {
                    Resize::Width { grow } => (
                        e.client_x() as f64 - pos0,
                        grow,
                        parent.map_or(f64::MAX, |r| r.width()),
                    ),
                    Resize::Height { grow } => (
                        e.client_y() as f64 - pos0,
                        grow,
                        parent.map_or(f64::MAX, |r| r.height()),
                    ),
                };
                let wanted = size0 + grow * delta;
                if wanted < min
                    && let Some(collapse) = &collapse
                {
                    start.set(None);
                    let _ = h.class_list().remove_1("dragging");
                    let _ = h.release_pointer_capture(e.pointer_id());
                    apply_size(&panel, resize, size0.max(min));
                    collapse();
                    return;
                }
                let px = wanted.clamp(min, (room * max).max(min));
                apply_size(&panel, resize, px);
            },
        ));
    }
    {
        let (start, panel, h, key) = (start.clone(), panel.clone(), handle.clone(), key.clone());
        out.push(Listener::typed(
            handle.as_ref(),
            "pointerup",
            None,
            move |_: web_sys::PointerEvent| {
                if start.take().is_some() {
                    let _ = h.class_list().remove_1("dragging");
                    let r = panel.get_bounding_client_rect();
                    let px = match resize {
                        Resize::Width { .. } => r.width(),
                        Resize::Height { .. } => r.height(),
                    };
                    if let Some(s) = storage() {
                        let _ = s.set_item(&key, &format!("{px:.0}"));
                    }
                }
            },
        ));
    }
    {
        let (panel, key) = (panel.clone(), key.clone());
        out.push(Listener::new(
            handle.as_ref(),
            "dblclick",
            None,
            move |_| {
                let style = panel.style();
                for prop in ["width", "height", "flex", "max-height"] {
                    let _ = style.remove_property(prop);
                }
                if let Some(s) = storage() {
                    let _ = s.remove_item(&key);
                }
            },
        ));
    }
    out
}

// ------------------------------------------------------------------ colors

/// `#rrggbb` for `<input type="color">`.
pub fn hex(c: [f32; 3]) -> String {
    let [r, g, b] = c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Parse `#rrggbb`.
pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let s = s.trim().strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    // `get`, not `s[i..i + 2]`: six bytes can still hold a multi-byte character ("aé123").
    let c = |i: usize| {
        u8::from_str_radix(s.get(i..i + 2)?, 16)
            .ok()
            .map(|v| v as f32 / 255.0)
    };
    Some([c(0)?, c(2)?, c(4)?])
}
