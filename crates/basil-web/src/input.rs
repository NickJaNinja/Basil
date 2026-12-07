//! DOM events → normalized [`InputEvent`]s (CSS pixels relative to the canvas).

use crate::dom::Listener;
use basil_core::{InputEvent, Modifiers, PointerButton};
use std::rc::Rc;
use web_sys::{Event, HtmlElement, KeyboardEvent, MouseEvent, PointerEvent, WheelEvent};

fn button(code: i16) -> Option<PointerButton> {
    match code {
        0 => Some(PointerButton::Primary),
        1 => Some(PointerButton::Middle),
        2 => Some(PointerButton::Secondary),
        _ => None,
    }
}

fn mouse_modifiers(e: &MouseEvent) -> Modifiers {
    Modifiers {
        shift: e.shift_key(),
        ctrl: e.ctrl_key(),
        alt: e.alt_key(),
        meta: e.meta_key(),
    }
}

fn key_modifiers(e: &KeyboardEvent) -> Modifiers {
    Modifiers {
        shift: e.shift_key(),
        ctrl: e.ctrl_key(),
        alt: e.alt_key(),
        meta: e.meta_key(),
    }
}

/// Wheel delta in pixels, whatever unit the device reports. Positive = zoom out.
pub fn wheel_pixels(delta_y: f64, delta_mode: u32, page_height: f64, pinch: bool) -> f64 {
    let unit = match delta_mode {
        1 => 16.0,        // lines
        2 => page_height, // pages
        _ => 1.0,         // pixels
    };
    // Trackpad pinch arrives as ctrl+wheel with small deltas.
    delta_y * unit * if pinch { 4.0 } else { 1.0 }
}

/// Keys whose browser default (scrolling, find-as-you-type) navigation should suppress.
fn is_navigation_key(code: &str) -> bool {
    matches!(
        code,
        "KeyW" | "KeyA" | "KeyS" | "KeyD" | "KeyQ" | "KeyE" | "KeyR" | "KeyF" | "Home"
    )
}

/// Attach navigation input to `element`. The returned listeners detach when dropped.
pub fn attach(element: &HtmlElement, sink: impl Fn(InputEvent) + 'static) -> Vec<Listener> {
    let sink: Rc<dyn Fn(InputEvent)> = Rc::new(sink);
    if element.tab_index() < 0 {
        element.set_tab_index(0);
    }
    let _ = element.style().set_property("touch-action", "none");

    let local = {
        let el = element.clone();
        move |e: &MouseEvent| {
            let r = el.get_bounding_client_rect();
            (
                e.client_x() as f64 - r.left(),
                e.client_y() as f64 - r.top(),
            )
        }
    };

    let target: &web_sys::EventTarget = element.as_ref();
    let mut out = Vec::new();

    {
        let (sink, local, el) = (sink.clone(), local.clone(), element.clone());
        out.push(Listener::typed(
            target,
            "pointerdown",
            None,
            move |e: PointerEvent| {
                let Some(button) = button(e.button()) else {
                    return;
                };
                let _ = el.focus();
                let _ = el.set_pointer_capture(e.pointer_id());
                let (x, y) = local(&e);
                sink(InputEvent::PointerDown {
                    x,
                    y,
                    button,
                    modifiers: mouse_modifiers(&e),
                });
            },
        ));
    }
    {
        let (sink, local) = (sink.clone(), local.clone());
        out.push(Listener::typed(
            target,
            "pointermove",
            None,
            move |e: PointerEvent| {
                let (x, y) = local(&e);
                sink(InputEvent::PointerMove {
                    x,
                    y,
                    modifiers: mouse_modifiers(&e),
                });
            },
        ));
    }
    {
        let sink = sink.clone();
        out.push(Listener::typed(
            target,
            "pointerup",
            None,
            move |e: PointerEvent| {
                if let Some(button) = button(e.button()) {
                    sink(InputEvent::PointerUp { button });
                }
            },
        ));
    }
    {
        let sink = sink.clone();
        out.push(Listener::new(target, "pointercancel", None, move |_| {
            sink(InputEvent::Blur);
        }));
    }
    {
        let (sink, local) = (sink.clone(), local.clone());
        out.push(Listener::typed(
            target,
            "dblclick",
            None,
            move |e: MouseEvent| {
                let (x, y) = local(&e);
                sink(InputEvent::DoubleClick { x, y });
            },
        ));
    }
    out.push(Listener::new(target, "contextmenu", None, |e: Event| {
        e.prevent_default();
    }));
    {
        let (sink, local, el) = (sink.clone(), local.clone(), element.clone());
        out.push(Listener::typed(
            target,
            "wheel",
            Some(false),
            move |e: WheelEvent| {
                e.prevent_default();
                let (x, y) = local(&e);
                let delta = wheel_pixels(
                    e.delta_y(),
                    e.delta_mode(),
                    el.client_height() as f64,
                    e.ctrl_key(),
                );
                sink(InputEvent::Wheel { x, y, delta });
            },
        ));
    }
    {
        let sink = sink.clone();
        out.push(Listener::typed(
            target,
            "keydown",
            None,
            move |e: KeyboardEvent| {
                if e.repeat() {
                    return;
                }
                let code = e.code();
                if !e.ctrl_key() && !e.meta_key() && is_navigation_key(&code) {
                    e.prevent_default();
                }
                sink(InputEvent::KeyDown {
                    code,
                    modifiers: key_modifiers(&e),
                });
            },
        ));
    }
    {
        let sink = sink.clone();
        out.push(Listener::typed(
            target,
            "keyup",
            None,
            move |e: KeyboardEvent| {
                sink(InputEvent::KeyUp { code: e.code() });
            },
        ));
    }
    out.push(Listener::new(target, "blur", None, move |_| {
        sink(InputEvent::Blur);
    }));
    out
}
