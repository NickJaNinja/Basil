//! The Insert button's catalog: ready-made construction elements, by category. Choosing one
//! starts the Insert tool with it; the I key repeats the last one.

use crate::ui::{append, create, el, hex, html, on_click, report, target_closest, window, with};
use basil_web::session::catalog::{CATALOG, Category};
use basil_web::{Action, Listener, WebViewer};
use web_sys::{Element, HtmlElement};

/// Fill the popover from the catalog (once, at startup).
fn build(root: &Element) {
    root.set_inner_html("");
    for category in Category::ALL {
        let assets: Vec<_> = CATALOG.iter().filter(|a| a.category == category).collect();
        if assets.is_empty() {
            continue;
        }
        let _ = root.append_child(&create("h3", "", category.label()));
        let grid = create("div", "catalog-grid", "");
        for a in assets {
            let item = with(
                create("button", "asset", ""),
                &[
                    ("type", "button"),
                    ("role", "menuitem"),
                    ("data-asset", a.id),
                    ("title", &format!("{} — {}", a.material, a.dimensions())),
                ],
            );
            // A swatch in the element's own proportions (front view), leaning like it does.
            let [w, _, h] = a.size;
            let k = 22.0 / w.max(h);
            let swatch = html(create("i", "", ""));
            let style = swatch.style();
            let _ = style.set_property("width", &format!("{:.0}px", (w * k).max(3.0)));
            let _ = style.set_property("height", &format!("{:.0}px", (h * k).max(3.0)));
            let _ = style.set_property("background", &hex(a.appearance.color));
            if a.lean != 0.0 {
                let _ = style.set_property("transform", &format!("rotate({}deg)", a.lean));
            }
            let figure = create("span", "figure", "");
            let _ = figure.append_child(&swatch);
            let text = create("span", "text", "");
            append(
                &text,
                &[
                    &create("span", "name", a.name),
                    &create("span", "dims", &a.dimensions()),
                ],
            );
            append(&item, &[&figure, &text]);
            let _ = grid.append_child(&item);
        }
        let _ = root.append_child(&grid);
    }
}

pub fn set_open(open: bool) {
    let root: HtmlElement = el("catalog");
    root.set_hidden(!open);
    let _ = el::<Element>("insert").set_attribute("aria-expanded", &open.to_string());
}

pub fn is_open() -> bool {
    !el::<HtmlElement>("catalog").hidden()
}

/// Wire the Insert button and the popover.
pub fn install(viewer: &WebViewer) -> Vec<Listener> {
    let root: HtmlElement = el("catalog");
    build(&root);
    let mut out = Vec::new();
    {
        // Insert: open the catalog, or cancel a placement in progress.
        let v = viewer.clone();
        out.push(on_click("insert", move || {
            if v.session().is_inserting() {
                report(v.perform(&Action::Insert));
                set_open(false);
            } else {
                set_open(!is_open());
            }
        }));
    }
    {
        let v = viewer.clone();
        out.push(Listener::new(root.as_ref(), "click", None, move |e| {
            if let Some(item) = target_closest(&e, "[data-asset]") {
                let asset = item.get_attribute("data-asset").unwrap_or_default();
                set_open(false);
                report(v.perform(&Action::InsertAsset { asset }));
            }
        }));
    }
    {
        // A click anywhere else closes it.
        let window = window();
        out.push(Listener::new(
            window.as_ref(),
            "pointerdown",
            None,
            move |e| {
                if is_open() && target_closest(&e, "#catalog, #insert").is_none() {
                    set_open(false);
                }
            },
        ));
    }
    out
}
