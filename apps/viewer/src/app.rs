//! The page around the viewer: entity panel (groups and editors), sequence drawer (node
//! editor), view controls, timeline, tooltip and hotkeys.
//!
//! Interaction logic (selection, gizmo, editing and undo, playback, hover, key bindings, the
//! sequence layout) lives in `basil-session`; this file and its modules render session state
//! into the DOM and turn DOM events into session calls.

use crate::blueprint::Blueprint;
use crate::panel::{Panel, tool_button};
use crate::sequence::Sequence;
use crate::ui::{
    Resize, create, document, el, hex, html, on_click, parse_hex, report, set_pressed, set_text,
    splitter, window, with,
};
use basil_core::manipulator::{Axis, Handle};
use basil_core::{
    CameraCommand, CameraObservation, Command, Event, Modifiers, MoveFrame, Timestamp,
};
use basil_sample::{PROJECT_END, PROJECT_START, SURVEY_OFFSET, reference_project};
use basil_web::session::describe;
use basil_web::{Action, Changes, ColorBy, Listener, ViewMode, ViewerOptions, WebViewer};
use glam::DVec3;
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{
    HtmlCanvasElement, HtmlElement, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement,
    KeyboardEvent,
};

pub fn show_error(message: &str) {
    web_sys::console::error_1(&message.into());
    let e = el::<HtmlElement>("error");
    e.set_hidden(false);
    e.set_text_content(Some(&format!("Basil could not start: {message}")));
}

// ------------------------------------------------------------------ view controls

/// Render view state: the display switcher, the legend, and the grid button.
fn sync_view(viewer: &WebViewer) {
    let mode = viewer.view_mode();
    crate::wheel::sync_display(viewer);
    // Render mode has its own ground; the grid toggle doesn't apply there.
    let grid: web_sys::HtmlButtonElement = el("toggle-grid");
    set_pressed(&grid, viewer.show_grid());
    grid.set_disabled(mode == ViewMode::Render);
    grid.set_title(if mode == ViewMode::Render {
        "The grid is hidden in Render mode"
    } else {
        ""
    });
    update_legend(viewer);
}

/// Legend of the systems present in the scene, shown with wireframe system colors.
fn update_legend(viewer: &WebViewer) {
    let legend: HtmlElement = el("legend");
    let Some(palette) = viewer.color_by() else {
        legend.set_hidden(true);
        return;
    };
    // Install status (or a custom palette): a plain key.
    if palette.key != basil_core::props::SYSTEM {
        legend.set_inner_html("");
        let entries: Vec<(String, [f32; 3])> = if palette.key == ColorBy::STATUS {
            [
                (ColorBy::INSTALLED, "In place"),
                (ColorBy::NEW, "Installed this week"),
                (ColorBy::UPCOMING, "Not yet installed"),
                (ColorBy::REMOVED, "Removed"),
            ]
            .into_iter()
            .filter_map(|(k, label)| Some((label.to_string(), *palette.colors.get(k)?)))
            .collect()
        } else {
            palette
                .colors
                .iter()
                .map(|(k, c)| (k.clone(), *c))
                .collect()
        };
        for (label, color) in entries {
            let item = create("label", "", "");
            let swatch = html(create("i", "swatch", ""));
            let _ = swatch.style().set_property("background", &hex(color));
            let _ = item.append_child(&swatch);
            let _ = item.append_child(&document().create_text_node(&label));
            let _ = legend.append_child(&item);
        }
        legend.set_hidden(false);
        return;
    }
    // Every system in the project (unused ones muted): click a swatch to recolor it, or add
    // one at the bottom.
    let engine = viewer.engine();
    let present: std::collections::BTreeSet<&str> = engine
        .scene()
        .entities()
        .iter()
        .filter_map(|e| e.text(&palette.key))
        .collect();
    legend.set_inner_html("");
    for system in engine.scene().systems() {
        let used = present.contains(system.name.as_str());
        let item = create("label", if used { "" } else { "unused" }, "");
        let swatch = with(
            create("input", "swatch", ""),
            &[
                ("type", "color"),
                ("value", &hex(system.color)),
                ("data-system", &system.name),
                ("aria-label", &format!("{} color", system.name)),
                ("title", "Change the color"),
            ],
        );
        let _ = item.append_child(&swatch);
        let _ = item.append_child(&document().create_text_node(&system.name));
        let _ = legend.append_child(&item);
    }
    let add = with(
        create("input", "legend-add", ""),
        &[
            ("type", "text"),
            ("data-field", "add-system"),
            ("placeholder", "+ Add system"),
            ("aria-label", "Add a building system"),
        ],
    );
    let _ = legend.append_child(&add);
    legend.set_hidden(false);
}

/// Describe the entity under the pointer beside it and its dimensions.
fn sync_hover(viewer: &WebViewer, panel: &Panel, sequence: &Sequence, blueprint: &Blueprint) {
    let (id, at) = {
        let s = viewer.session();
        (s.hover(), s.hover_point())
    };
    panel.set_hovered(id);
    sequence.sync_hover(id);
    blueprint.sync_hover(id);
    let tip: HtmlElement = el("tooltip");
    let content = id.and_then(|id| Some((id, describe::tooltip(&viewer.engine(), id)?)));
    let (Some((id, t)), Some((x, y))) = (content, at) else {
        tip.set_hidden(true);
        return;
    };
    tip.set_inner_html("");
    let _ = tip.append_child(&create("strong", "", &t.name));
    if let Some(group) = &t.group {
        let _ = tip.append_child(&create("div", "muted", group));
    }
    if let Some(system) = &t.system {
        let _ = tip.append_child(&create("div", "muted", system));
    }
    let _ = tip.append_child(&create("div", "", &t.cost));
    let _ = tip.append_child(&create("div", "muted", &t.status));
    tip.set_hidden(false);
    // Beside the element and its dimensions (right, else left), never on top of them; near the
    // pointer if neither side has room. Always inside the viewport.
    let stage = viewer.canvas();
    let (w, h) = (stage.client_width() as f64, stage.client_height() as f64);
    let (tw, th) = (tip.offset_width() as f64, tip.offset_height() as f64);
    let extent = viewer.session().hover_extent();
    let (left, top) = match extent {
        Some([_, y0, x1, _]) if x1 + 14.0 + tw <= w => (x1 + 14.0, y0),
        Some([x0, y0, _, _]) if x0 - 14.0 - tw >= 0.0 => (x0 - 14.0 - tw, y0),
        _ => (
            if x + 16.0 + tw > w {
                x - 16.0 - tw
            } else {
                x + 16.0
            },
            if y + 18.0 + th > h {
                y - 12.0 - th
            } else {
                y + 18.0
            },
        ),
    };
    let top = top.min(h - th - 4.0);
    let style = tip.style();
    let _ = style.set_property("left", &format!("{}px", left.max(4.0)));
    let _ = style.set_property("top", &format!("{}px", top.max(4.0)));
    let _ = tip.set_attribute("data-entity", &id.0.to_string());
}

/// "Corner" / "Midpoint" / "Face center" beside the snap marker drawn in 3D.
fn sync_snap(viewer: &WebViewer) {
    let label: HtmlElement = el("snap-label");
    match viewer.session().snap_indicator() {
        Some(s) => {
            label.set_text_content(Some(s.kind.label()));
            let style = label.style();
            let _ = style.set_property(
                "transform",
                &format!("translate({:.1}px, {:.1}px)", s.x + 11.0, s.y + 9.0),
            );
            label.set_hidden(false);
        }
        None => label.set_hidden(true),
    }
}

/// "X +1.20 m" / "Z +30°" beside the pointer while a gizmo drag is under way: above and to
/// the right, flipped to stay inside the viewport (and clear of the snap label below it).
fn sync_readout(viewer: &WebViewer) {
    let label: HtmlElement = el("gizmo-readout");
    let Some(r) = viewer.session().gizmo_readout() else {
        label.set_hidden(true);
        return;
    };
    if label.text_content().as_deref() != Some(r.text.as_str()) {
        label.set_text_content(Some(&r.text));
    }
    match r.axis {
        Some(a) => {
            let _ = label.set_attribute("data-axis", ["x", "y", "z"][a.min(2)]);
        }
        None => {
            let _ = label.remove_attribute("data-axis");
        }
    }
    label.set_hidden(false);
    let stage = viewer.canvas();
    let w = stage.client_width() as f64;
    let (lw, lh) = (label.offset_width() as f64, label.offset_height() as f64);
    let left = if r.x + 16.0 + lw > w - 4.0 {
        r.x - 16.0 - lw
    } else {
        r.x + 16.0
    };
    let top = if r.y - 14.0 - lh < 4.0 {
        r.y + 26.0
    } else {
        r.y - 14.0 - lh
    };
    let _ = label.style().set_property(
        "transform",
        &format!("translate({:.1}px, {:.1}px)", left.max(4.0), top),
    );
}

/// Dimension text over the viewport, along the dimension lines drawn in 3D. Elements are
/// reused between frames (there are at most three).
fn sync_dimensions(viewer: &WebViewer) {
    let layer: HtmlElement = el("dimensions");
    let labels = viewer.session().dimension_labels();
    let children = layer.children();
    while children.length() < labels.len() as u32 {
        let _ = layer.append_child(&create("span", "dim-label", ""));
    }
    for i in 0..children.length() {
        let Some(span) = children
            .item(i)
            .and_then(|c| c.dyn_into::<HtmlElement>().ok())
        else {
            continue;
        };
        match labels.get(i as usize) {
            Some(l) => {
                span.set_hidden(false);
                if span.text_content().as_deref() != Some(l.text.as_str()) {
                    span.set_text_content(Some(&l.text));
                }
                let _ = span.set_attribute("data-axis", ["x", "y", "z"][l.axis.min(2)]);
                // Centered on the anchor, running along the dimension line.
                let _ = span.style().set_property(
                    "transform",
                    &format!(
                        "translate({:.1}px, {:.1}px) rotate({:.2}rad) translate(-50%, -50%)",
                        l.x, l.y, l.angle
                    ),
                );
            }
            None => span.set_hidden(true),
        }
    }
}

// ------------------------------------------------------------------ app

/// Load the sample project (groups first: entities reference them).
fn load_project(viewer: &WebViewer, offset: DVec3) {
    let project = reference_project(offset);
    report(viewer.dispatch(&Command::UpsertGroups {
        groups: project.groups,
    }));
    report(viewer.upsert_entities(project.entities));
}

pub async fn run() -> Result<(), String> {
    let canvas: HtmlCanvasElement = el("viewport");
    let viewer = WebViewer::create(canvas, ViewerOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    web_sys::console::info_1(&format!("Basil renderer: {}", viewer.adapter_info()).into());

    let panel = Panel::new(viewer.clone());
    let sequence = Sequence::new(viewer.clone());
    let blueprint = Blueprint::new(viewer.clone());

    {
        let (panel, sequence, blueprint, v) = (
            panel.clone(),
            sequence.clone(),
            blueprint.clone(),
            viewer.clone(),
        );
        viewer.on_event(move |e| match e {
            Event::TimeChanged { time } => {
                set_text("date", &describe::date(*time));
                panel.refresh();
                sequence.time_changed();
                // Statuses on the sheet: not every frame of playback.
                if !v.session().is_playing() {
                    blueprint.render();
                }
            }
            Event::SceneChanged { .. }
            | Event::EntitiesChanged { .. }
            | Event::GroupsChanged { .. } => {
                panel.rebuild();
                sequence.render();
                blueprint.render();
                update_legend(&v);
            }
            Event::VisibilityChanged { .. } => {
                panel.rebuild();
                sequence.render();
            }
            Event::SystemsChanged { .. } => {
                panel.render_detail();
                update_legend(&v);
            }
            _ => {}
        });
    }
    {
        let v = viewer.clone();
        viewer.on_frame(move || {
            sync_dimensions(&v);
            sync_snap(&v);
            sync_readout(&v);
        });
    }
    {
        let (panel, sequence, blueprint, v) = (
            panel.clone(),
            sequence.clone(),
            blueprint.clone(),
            viewer.clone(),
        );
        viewer.on_change(move |c: &Changes| {
            if c.selection {
                panel.selection_changed();
                sequence.sync_selection();
                // Selecting a group opens its blueprint; the pane stays until closed.
                let group = v.session().selected_group();
                match group {
                    Some(g) => blueprint.show(g),
                    None => blueprint.render(),
                }
            }
            if c.selection || c.tool {
                panel.update_tools();
            }
            if c.history {
                panel.update_history();
            }
            if c.view {
                sync_view(&v);
            }
            if c.hover || c.view {
                sync_hover(&v, &panel, &sequence, &blueprint);
            }
            if c.playback && !v.session().is_playing() {
                blueprint.render();
            }
            if c.playback {
                set_text(
                    "play",
                    if v.session().is_playing() {
                        "❚❚"
                    } else {
                        "▶"
                    },
                );
            }
        });
    }

    // Initial state: late in the schedule (crane still up), three-quarter view, everything framed.
    let offset = Rc::new(Cell::new(DVec3::ZERO));
    viewer
        .update(|s| s.set_schedule_range(Some((Timestamp(PROJECT_START), Timestamp(PROJECT_END)))));
    report(viewer.set_time(Timestamp(
        PROJECT_START + (PROJECT_END - PROJECT_START) * 4 / 5,
    )));
    report(viewer.camera(CameraCommand::LookAt {
        eye: DVec3::new(38.0, -46.0, 30.0),
        target: DVec3::new(0.0, 0.0, 6.0),
    }));
    load_project(&viewer, offset.get());
    report(viewer.frame_all());
    sync_view(&viewer);
    panel.update_tools();
    panel.update_history();

    let mut listeners = Vec::new();
    let perform = |action: Action| {
        let v = viewer.clone();
        move || report(v.perform(&action))
    };

    listeners.extend(panel.install());
    listeners.extend(sequence.install());
    listeners.extend(blueprint.install());
    listeners.extend(splitter(
        "split-sidebar",
        "sidebar",
        Resize::Width { grow: -1.0 },
        220.0,
        0.6,
        None,
    ));
    listeners.extend(splitter(
        "split-blueprint",
        "blueprint",
        Resize::Width { grow: 1.0 },
        240.0,
        0.7,
        None,
    ));
    {
        // Dragged too small, the timeline collapses to its header (L or ▴ reopens it).
        let s = sequence.clone();
        listeners.extend(splitter(
            "split-drawer",
            "sequence",
            Resize::Height { grow: -1.0 },
            crate::sequence::COLLAPSE_BELOW,
            0.8,
            Some(Rc::new(move || s.set_open(false))),
        ));
        // ... and so does a window too short for it.
        let s = sequence.clone();
        let window = window();
        listeners.push(Listener::new(window.as_ref(), "resize", None, move |_| {
            s.collapse_if_cramped();
        }));
        sequence.collapse_if_cramped();
    }
    listeners.extend(splitter(
        "split-detail",
        "entity-detail",
        Resize::Height { grow: -1.0 },
        120.0,
        0.85,
        None,
    ));
    listeners.push(on_click("detail-zoom", perform(Action::FrameSelection)));
    listeners.push(on_click("frame-all", perform(Action::FrameAll)));
    listeners.extend(crate::catalog::install(&viewer));
    {
        // The legend: recolor a system from its swatch, or type a name to add one.
        let v = viewer.clone();
        let legend: HtmlElement = el("legend");
        listeners.push(Listener::new(legend.as_ref(), "change", None, move |e| {
            let Some(t) = e
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
            else {
                return;
            };
            if let Some(name) = t.get_attribute("data-system") {
                if let Some(color) = parse_hex(&t.value()) {
                    report(v.update(|s| s.set_system_color(&name, color)));
                }
            } else if t.get_attribute("data-field").as_deref() == Some("add-system") {
                let name = t.value();
                if !name.trim().is_empty() {
                    let color = v.session().suggest_system_color();
                    report(v.update(|s| s.add_system(&name, color)));
                }
            }
        }));
    }
    listeners.push(on_click("toggle-grid", perform(Action::ToggleGrid)));
    listeners.push(on_click("play", perform(Action::TogglePlayback)));
    listeners.push(on_click("undo", perform(Action::Undo)));
    listeners.push(on_click("redo", perform(Action::Redo)));
    for tool in basil_core::Tool::ALL {
        listeners.push(on_click(
            tool_button(tool),
            perform(Action::SetTool { tool }),
        ));
    }
    {
        let (v, offset) = (viewer.clone(), offset.clone());
        listeners.push(on_click("toggle-coords", move || {
            let utm = offset.get() == DVec3::ZERO;
            offset.set(if utm { SURVEY_OFFSET } else { DVec3::ZERO });
            let btn: HtmlElement = el("toggle-coords");
            btn.set_text_content(Some(if utm { "UTM" } else { "Local" }));
            set_pressed(&btn, utm);
            // Carry the camera along so the view is unchanged; only the coordinates differ.
            let delta = if utm { SURVEY_OFFSET } else { -SURVEY_OFFSET };
            report(v.camera(CameraCommand::Translate {
                delta,
                frame: MoveFrame::World,
            }));
            // Only positions change: keep any edits made to details, groups or logic.
            let moved: Vec<_> = v
                .engine()
                .scene()
                .entities()
                .iter()
                .map(|e| basil_core::Entity {
                    origin: e.origin + delta,
                    ..e.clone()
                })
                .collect();
            report(v.upsert_entities(moved));
        }));
    }
    let wheel = crate::wheel::Wheel::new(viewer.clone());
    listeners.extend(wheel.install());
    listeners.extend(crate::wheel::install_display(&viewer, &wheel));
    listeners.extend(hotkeys(
        viewer.clone(),
        panel.clone(),
        sequence.clone(),
        wheel.clone(),
    ));

    install_test_hook(&viewer, &sequence);
    install_wheel_hook(&wheel);
    // The page lives as long as the tab: keep listeners and panels alive.
    std::mem::forget(listeners);
    std::mem::forget(panel);
    std::mem::forget(sequence);
    std::mem::forget(blueprint);
    Ok(())
}

/// True when a key event is aimed at a field that takes keys (text, dates, pickers).
/// Whether a key event is aimed at a side panel (the timeline, the element list, the
/// blackprint) rather than the viewport.
fn in_panel(e: &KeyboardEvent) -> bool {
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|t| t.closest("#sequence, #sidebar, #blueprint").ok().flatten())
        .is_some()
}

fn typing(e: &KeyboardEvent) -> bool {
    let Some(target) = e.target() else {
        return false;
    };
    if let Some(input) = target.dyn_ref::<HtmlInputElement>() {
        return !matches!(
            input.type_().as_str(),
            "range" | "checkbox" | "radio" | "button" | "submit" | "color"
        );
    }
    target.dyn_ref::<HtmlTextAreaElement>().is_some()
        || target.dyn_ref::<HtmlSelectElement>().is_some()
        || target
            .dyn_ref::<HtmlElement>()
            .is_some_and(|el| el.is_content_editable())
}

fn modifiers(e: &KeyboardEvent) -> Modifiers {
    Modifiers {
        shift: e.shift_key(),
        ctrl: e.ctrl_key(),
        alt: e.alt_key(),
        meta: e.meta_key(),
    }
}

/// App hotkeys from anywhere on the page (except fields), bound by the session's keymap, plus
/// the page's own: L toggles the sequence drawer, Delete removes the selected link.
fn hotkeys(
    viewer: WebViewer,
    panel: Rc<Panel>,
    sequence: Rc<Sequence>,
    wheel: Rc<crate::wheel::Wheel>,
) -> Vec<Listener> {
    let window = window();
    let release = wheel.clone();
    vec![
        Listener::typed(window.as_ref(), "keydown", None, move |e: KeyboardEvent| {
            if typing(&e) {
                return;
            }
            let plain = !e.ctrl_key() && !e.meta_key() && !e.alt_key();
            match e.code().as_str() {
                // Z: the display wheel under the pointer (Z again closes it).
                "KeyZ" if plain => {
                    e.prevent_default();
                    if !e.repeat() {
                        wheel.toggle();
                    }
                    return;
                }
                "Escape" if wheel.is_open() => {
                    e.prevent_default();
                    wheel.close();
                    return;
                }
                "KeyL" if plain && !e.repeat() => {
                    e.prevent_default();
                    sequence.toggle();
                    return;
                }
                // A selected link in the timeline goes first; otherwise the selected element.
                "Delete" | "Backspace" if plain && sequence.delete_selected_link() => {
                    e.prevent_default();
                    return;
                }
                // Arrow keys belong to whatever panel has focus (the timeline ruler, a list);
                // over the viewport they nudge the selection.
                "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown"
                    if in_panel(&e) =>
                {
                    return;
                }
                "Escape" => {
                    sequence.clear_link();
                    panel.clear_group();
                    if crate::catalog::is_open() {
                        crate::catalog::set_open(false);
                        e.prevent_default();
                        return;
                    }
                }
                _ => {}
            }
            let action = viewer
                .session()
                .key_action(&e.code(), modifiers(&e), e.repeat());
            if let Some(action) = action {
                // No page scroll, and no click on whatever button has focus.
                e.prevent_default();
                report(viewer.perform(&action));
            } else if e.code() == "Space" && e.repeat() {
                e.prevent_default();
            }
        }),
        // Buttons activate on Space *keyup*; suppress that too.
        Listener::typed(window.as_ref(), "keyup", None, move |e: KeyboardEvent| {
            if e.code() == "KeyZ" {
                release.release();
            }
            let plain = !e.ctrl_key() && !e.meta_key() && !e.alt_key();
            if e.code() == "Space" && plain && !typing(&e) {
                e.prevent_default();
            }
        }),
    ]
}

/// `window.__basil`: read-only state for the WebDriver end-to-end tests and console use.
fn install_test_hook(viewer: &WebViewer, sequence: &Rc<Sequence>) {
    let hook = js_sys::Object::new();
    let set = |k: &str, v: JsValue| {
        let _ = js_sys::Reflect::set(&hook, &k.into(), &v);
    };
    let to_js = |o: &CameraObservation| {
        serde::Serialize::serialize(o, &serde_wasm_bindgen::Serializer::json_compatible())
            .unwrap_or(JsValue::NULL)
    };
    let v = viewer.clone();
    set(
        "observe",
        Closure::<dyn Fn() -> JsValue>::new(move || to_js(&v.observe())).into_js_value(),
    );
    let v = viewer.clone();
    set(
        "pick",
        Closure::<dyn Fn(f64, f64) -> JsValue>::new(move |x, y| {
            v.pick(x, y).map_or(JsValue::NULL, |p| {
                js_sys::Array::of3(&p.x.into(), &p.y.into(), &p.z.into()).into()
            })
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "visibleCount",
        Closure::<dyn Fn() -> f64>::new(move || v.visible_entity_ids().len() as f64)
            .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "framesDrawn",
        Closure::<dyn Fn() -> f64>::new(move || v.frames_drawn() as f64).into_js_value(),
    );
    let v = viewer.clone();
    set(
        "time",
        Closure::<dyn Fn() -> f64>::new(move || v.time().0 as f64).into_js_value(),
    );
    let v = viewer.clone();
    set(
        "highlight",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.selection().map_or(JsValue::NULL, |id| id.0.into())
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "viewMode",
        Closure::<dyn Fn() -> String>::new(move || {
            crate::wheel::mode_id(v.view_mode()).to_string()
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "hover",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.hover().map_or(JsValue::NULL, |id| id.0.into())
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "colorBy",
        Closure::<dyn Fn() -> bool>::new(move || v.color_by().is_some()).into_js_value(),
    );
    // Screen position (CSS px, canvas-relative) of an entity's center, by name.
    let v = viewer.clone();
    set(
        "screenOf",
        Closure::<dyn Fn(String) -> JsValue>::new(move |name: String| {
            let engine = v.engine();
            let Some(e) = engine.scene().entities().iter().find(|e| e.name == name) else {
                return JsValue::NULL;
            };
            let vp = engine.viewport();
            engine
                .observe()
                .project_to_screen(e.world_bounds().center(), &vp)
                .map_or(JsValue::NULL, |(x, y)| {
                    js_sys::Array::of3(&x.into(), &y.into(), &e.id.0.into()).into()
                })
        })
        .into_js_value(),
    );
    // Pose of an entity by name: { origin, rotation, size }.
    let v = viewer.clone();
    set(
        "pose",
        Closure::<dyn Fn(String) -> JsValue>::new(move |name: String| {
            let engine = v.engine();
            engine
                .scene()
                .entities()
                .iter()
                .find(|e| e.name == name)
                .and_then(|e| {
                    serde::Serialize::serialize(
                        &e.pose(),
                        &serde_wasm_bindgen::Serializer::json_compatible(),
                    )
                    .ok()
                })
                .unwrap_or(JsValue::NULL)
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "tool",
        Closure::<dyn Fn() -> String>::new(move || v.tool().label().to_string()).into_js_value(),
    );
    // Screen position for grabbing a handle of the selected entity's gizmo, and dragging it:
    // "x" | "y" | "z" (move arrows), "plane-x" | ... (the square across that axis),
    // "ring-x" | ... (rotate rings), "face+x" | "face-x" | ... (scale grips) or "center" (the
    // element's middle, in any tool), moved by `along` (meters, or radians around a ring; 0 is where to take hold). Returns
    // [x, y, armLength], or null if that handle can't be grabbed from here.
    let v = viewer.clone();
    set(
        "handlePoint",
        Closure::<dyn Fn(String, f64) -> JsValue>::new(move |handle: String, along: f64| {
            let s = v.session();
            let Some(m) = s.gizmo() else {
                return JsValue::NULL;
            };
            let axis = |c: Option<char>| match c {
                Some('x') => Axis::X,
                Some('y') => Axis::Y,
                _ => Axis::Z,
            };
            let last = handle.chars().last();
            let h = match handle.as_str() {
                "center" => Handle::Center,
                h if h.starts_with("plane-") => Handle::Plane(axis(last)),
                h if h.starts_with("face") => Handle::Face {
                    axis: axis(last),
                    positive: !h.starts_with("face-"),
                },
                _ => Handle::Axis(axis(last)),
            };
            let (obs, vp) = (s.engine().observe(), s.engine().viewport());
            // "center" is the element's middle in any tool (a handle only for Move).
            let world = match h {
                Handle::Center => Some(m.pose.origin + obs.right * along),
                h => m.drag_point(h, &obs, &vp, along),
            };
            world
                .and_then(|p| obs.project_to_screen(p, &vp))
                .map_or(JsValue::NULL, |(x, y)| {
                    js_sys::Array::of3(&x.into(), &y.into(), &m.length.into()).into()
                })
        })
        .into_js_value(),
    );
    // The gizmo drag readout ("X +1.20 m"), or null.
    let v = viewer.clone();
    set(
        "readout",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.session()
                .gizmo_readout()
                .map_or(JsValue::NULL, |r| r.text.into())
        })
        .into_js_value(),
    );
    // Dimension texts currently shown (from the session, as drawn).
    let v = viewer.clone();
    set(
        "dimensions",
        Closure::<dyn Fn() -> js_sys::Array>::new(move || {
            v.session()
                .dimension_labels()
                .into_iter()
                .map(|l| JsValue::from(l.text))
                .collect()
        })
        .into_js_value(),
    );
    // Install logic and groups, by entity name (unique names in these tests).
    let id_of = |v: &WebViewer, name: &str| {
        v.engine()
            .scene()
            .entities()
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.id)
    };
    let v = viewer.clone();
    set(
        "startOf",
        Closure::<dyn Fn(String) -> JsValue>::new(move |name: String| {
            id_of(&v, &name)
                .and_then(|id| v.engine().scene().get(id).and_then(|e| e.lifespan.start))
                .map_or(JsValue::NULL, |t| JsValue::from(t.0 as f64))
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "property",
        Closure::<dyn Fn(String, String) -> JsValue>::new(move |name: String, key: String| {
            id_of(&v, &name)
                .and_then(|id| {
                    v.engine()
                        .scene()
                        .get(id)
                        .and_then(|e| e.property(&key).map(describe::property))
                })
                .map_or(JsValue::NULL, JsValue::from)
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "groupOf",
        Closure::<dyn Fn(String) -> JsValue>::new(move |name: String| {
            id_of(&v, &name)
                .and_then(|id| {
                    let engine = v.engine();
                    let g = engine.scene().get(id)?.group?;
                    engine.scene().group_label(g)
                })
                .map_or(JsValue::NULL, JsValue::from)
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "links",
        Closure::<dyn Fn() -> f64>::new(move || {
            v.engine()
                .scene()
                .entities()
                .iter()
                .map(|e| e.predecessors.len())
                .sum::<usize>() as f64
        })
        .into_js_value(),
    );
    let (v, sq) = (viewer.clone(), sequence.clone());
    set(
        "seqPoint",
        Closure::<dyn Fn(String, String) -> JsValue>::new(move |name: String, part: String| {
            id_of(&v, &name)
                .and_then(|id| sq.point(id, &part))
                .map_or(JsValue::NULL, |(x, y)| {
                    js_sys::Array::of2(&x.into(), &y.into()).into()
                })
        })
        .into_js_value(),
    );
    let (v, sq) = (viewer.clone(), sequence.clone());
    set(
        "seqFocus",
        Closure::<dyn Fn(String, String)>::new(move |a: String, b: String| {
            let ids: Vec<_> = [a, b].iter().filter_map(|n| id_of(&v, n)).collect();
            sq.focus(&ids);
        })
        .into_js_value(),
    );
    let (v, sq) = (viewer.clone(), sequence.clone());
    set(
        "linkPoint",
        Closure::<dyn Fn(String, String) -> JsValue>::new(move |from: String, to: String| {
            id_of(&v, &from)
                .zip(id_of(&v, &to))
                .and_then(|(a, b)| sq.link_point(a, b))
                .map_or(JsValue::NULL, |(x, y)| {
                    js_sys::Array::of2(&x.into(), &y.into()).into()
                })
        })
        .into_js_value(),
    );
    // The selected group's label, and its box's triangle count (0 without one).
    let v = viewer.clone();
    set(
        "selectedGroup",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            let s = v.session();
            s.selected_group()
                .and_then(|g| s.engine().scene().group_label(g))
                .map_or(JsValue::NULL, JsValue::from)
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "groupBoxFaces",
        Closure::<dyn Fn() -> f64>::new(move || {
            v.session()
                .group_box()
                .map_or(0.0, |h| h.faces.len() as f64)
        })
        .into_js_value(),
    );
    // Insert tool and snapping.
    let v = viewer.clone();
    set(
        "snap",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.session().snap_indicator().map_or(JsValue::NULL, |s| {
                let o = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&o, &"kind".into(), &s.kind.label().into());
                let _ = js_sys::Reflect::set(&o, &"x".into(), &s.x.into());
                let _ = js_sys::Reflect::set(&o, &"y".into(), &s.y.into());
                let p = js_sys::Array::of3(&s.point.x.into(), &s.point.y.into(), &s.point.z.into());
                let _ = js_sys::Reflect::set(&o, &"point".into(), &p);
                o.into()
            })
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "inserting",
        Closure::<dyn Fn() -> bool>::new(move || v.session().is_inserting()).into_js_value(),
    );
    let v = viewer.clone();
    set(
        "insertingAsset",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.session()
                .inserting_asset()
                .map_or(JsValue::NULL, |a| a.id.into())
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "systems",
        Closure::<dyn Fn() -> js_sys::Array>::new(move || {
            v.session()
                .systems()
                .iter()
                .map(|s| JsValue::from(s.name.clone()))
                .collect()
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "systemColor",
        Closure::<dyn Fn(String) -> JsValue>::new(move |name: String| {
            v.engine()
                .scene()
                .system(&name)
                .map_or(JsValue::NULL, |s| hex(s.color).into())
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "entityCount",
        Closure::<dyn Fn() -> f64>::new(move || v.engine().scene().len() as f64).into_js_value(),
    );
    let v = viewer.clone();
    set(
        "selectionName",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            let engine = v.engine();
            v.selection()
                .and_then(|id| engine.scene().get(id))
                .map_or(JsValue::NULL, |e| e.name.clone().into())
        })
        .into_js_value(),
    );
    // Screen position of a world point (relative to the shown origin).
    let v = viewer.clone();
    set(
        "screenOfPoint",
        Closure::<dyn Fn(f64, f64, f64) -> JsValue>::new(move |x: f64, y: f64, z: f64| {
            let engine = v.engine();
            engine
                .observe()
                .project_to_screen(DVec3::new(x, y, z), &engine.viewport())
                .map_or(JsValue::NULL, |(x, y)| {
                    js_sys::Array::of2(&x.into(), &y.into()).into()
                })
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "coloring",
        Closure::<dyn Fn() -> JsValue>::new(move || {
            v.session()
                .coloring()
                .map_or(JsValue::NULL, |c| c.id().into())
        })
        .into_js_value(),
    );
    let v = viewer.clone();
    set(
        "hiddenCount",
        Closure::<dyn Fn() -> f64>::new(move || v.engine().hidden().len() as f64).into_js_value(),
    );
    set("ready", JsValue::TRUE);
    let _ = js_sys::Reflect::set(&window(), &"__basil".into(), &hook);
}

/// Test hook: whether the display wheel is open.
fn install_wheel_hook(wheel: &Rc<crate::wheel::Wheel>) {
    let Some(hook) = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &"__basil".into()).ok())
        .filter(|h| h.is_object())
    else {
        return;
    };
    let w = wheel.clone();
    let _ = js_sys::Reflect::set(
        &hook,
        &"wheelOpen".into(),
        &Closure::<dyn Fn() -> bool>::new(move || w.is_open()).into_js_value(),
    );
}
