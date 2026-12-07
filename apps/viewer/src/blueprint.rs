//! The blueprint pane, split to the left of the viewport: the selected group's blueprint sheet
//! (from `basil-session`). Hovering a component highlights it in 3D; clicking selects it. The
//! pane follows group selection and stays open until closed.

use crate::ui::{data_u32, el, on_click, set_text, target_closest};
use basil_core::{EntityId, GroupId};
use basil_web::{Listener, WebViewer};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};

pub struct Blueprint {
    viewer: WebViewer,
    root: HtmlElement,
    split: HtmlElement,
    sheet: HtmlElement,
    group: Cell<Option<GroupId>>,
    hot: Cell<Option<EntityId>>,
}

impl Blueprint {
    pub fn new(viewer: WebViewer) -> Rc<Blueprint> {
        Rc::new(Blueprint {
            viewer,
            root: el("blueprint"),
            split: el("split-blueprint"),
            sheet: el("blueprint-sheet"),
            group: Cell::new(None),
            hot: Cell::new(None),
        })
    }

    pub fn is_open(&self) -> bool {
        !self.root.hidden()
    }

    /// Open (or switch) to `group`'s sheet.
    pub fn show(&self, group: GroupId) {
        self.group.set(Some(group));
        self.root.set_hidden(false);
        self.split.set_hidden(false);
        self.render();
    }

    pub fn close(&self) {
        self.group.set(None);
        self.root.set_hidden(true);
        self.split.set_hidden(true);
        self.sheet.set_inner_html("");
    }

    /// Redraw the sheet (after the group, its members, the date or the selection change).
    pub fn render(&self) {
        let Some(g) = self.group.get().filter(|_| self.is_open()) else {
            return;
        };
        let sheet = self.viewer.session().blueprint(g);
        match sheet {
            Some(sheet) => {
                self.sheet.set_inner_html(&sheet.svg);
                let label = self
                    .viewer
                    .engine()
                    .scene()
                    .group_label(g)
                    .unwrap_or_default();
                set_text("blueprint-title", &label);
                self.sync_hover(self.hot.get());
            }
            None => self.close(),
        }
    }

    /// Mark the component hovered in 3D (or here) on the sheet.
    pub fn sync_hover(&self, id: Option<EntityId>) {
        self.hot.set(id);
        if !self.is_open() {
            return;
        }
        if let Ok(hot) = self.sheet.query_selector_all(".hot") {
            for i in 0..hot.length() {
                if let Some(e) = hot.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = e.class_list().remove_1("hot");
                }
            }
        }
        if let Some(id) = id
            && let Ok(all) = self
                .sheet
                .query_selector_all(&format!("[data-id=\"{}\"]", id.0))
        {
            for i in 0..all.length() {
                if let Some(e) = all.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                    let _ = e.class_list().add_1("hot");
                }
            }
        }
    }

    pub fn install(self: &Rc<Self>) -> Vec<Listener> {
        let mut out = Vec::new();
        let sheet: &web_sys::EventTarget = self.sheet.as_ref();
        {
            let b = self.clone();
            out.push(Listener::new(sheet, "pointermove", None, move |e| {
                let id = target_closest(&e, "[data-id]")
                    .and_then(|t| data_u32(&t, "id"))
                    .map(EntityId);
                if id != b.viewer.hover() {
                    b.viewer.set_hover(id);
                }
            }));
        }
        {
            let b = self.clone();
            out.push(Listener::new(sheet, "pointerleave", None, move |_| {
                b.viewer.set_hover(None);
            }));
        }
        {
            let b = self.clone();
            out.push(Listener::new(sheet, "click", None, move |e| {
                if let Some(id) = target_closest(&e, "[data-id]")
                    .and_then(|t| data_u32(&t, "id"))
                    .map(EntityId)
                {
                    let v = &b.viewer;
                    v.select((v.selection() != Some(id)).then_some(id));
                }
            }));
        }
        {
            let b = self.clone();
            out.push(on_click("blueprint-close", move || b.close()));
        }
        out
    }
}
