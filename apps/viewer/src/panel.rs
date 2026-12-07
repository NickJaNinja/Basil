//! The docked entity panel: the project as a tree of groups (collapse them; drag elements or
//! groups onto a group to move them), and an editor for the selected element or group. Every
//! edit goes through the session, so it is undoable.

use crate::ui::{
    append, create, data_u32, date_value, document, el, hex, on_click, parse_date, parse_hex,
    report, set_pressed, set_text, target_closest, with,
};
use basil_core::props;
use basil_core::schedule::creates_cycle;
use basil_core::{EngineError, EntityId, EntityPatch, GroupId, Lifespan, PropertyValue, Tool};
use basil_web::session::describe::{self, OutlineRow, Status};
use basil_web::session::{Kind, Visibility};
use basil_web::{Action, Listener, WebViewer};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{
    DragEvent, Element, FocusEvent, HtmlButtonElement, HtmlElement, HtmlInputElement,
    HtmlSelectElement,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Group(GroupId),
    Entity(EntityId),
}

struct RowEl {
    row: Row,
    el: Element,
    /// Groups containing the row, outermost first (collapsing any of them hides it).
    ancestors: Vec<GroupId>,
}

pub struct Panel {
    viewer: WebViewer,
    pub list: Element,
    rows: RefCell<Vec<RowEl>>,
    collapsed: RefCell<HashSet<GroupId>>,
    hovered: Cell<Option<EntityId>>,
    /// The editor is out of date but has focus; re-render when focus leaves it.
    stale: Cell<bool>,
    /// The editor shows the "new system" form.
    new_system: Cell<bool>,
}

const CONVENTIONAL: [&str; 4] = [props::SYSTEM, props::MATERIAL, props::QUANTITY, props::COST];

/// The System menu's "+ New system…" entry.
const NEW_SYSTEM: &str = "\u{1}new";

const EYE: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z"/><circle cx="12" cy="12" r="2.6"/></svg>"#;
const EYE_OFF: &str = r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z"/><path d="M4 4l16 16"/></svg>"#;

/// The element type's duotone glyph, in its color.
fn kind_icon(kind: Kind) -> Element {
    let icon = with(
        create("span", "kind", ""),
        &[
            ("data-kind", &kind.id()),
            ("style", &format!("--kind: {}", kind.css_color())),
            ("role", "img"),
            ("aria-label", kind.label()),
            ("title", kind.label()),
        ],
    );
    icon.set_inner_html(&kind.glyph().svg("currentColor", 16));
    icon
}

/// Show/hide toggle for a row.
fn eye_button(name: &str, hidden: bool) -> Element {
    let b = with(
        create("button", "eye", ""),
        &[
            ("type", "button"),
            ("aria-pressed", &hidden.to_string()),
            (
                "aria-label",
                &format!("{} {name}", if hidden { "Show" } else { "Hide" }),
            ),
            (
                "title",
                if hidden {
                    "Show (Shift+H shows all)"
                } else {
                    "Hide (H)"
                },
            ),
        ],
    );
    b.set_inner_html(if hidden { EYE_OFF } else { EYE });
    b
}

pub fn tool_button(tool: Tool) -> &'static str {
    match tool {
        Tool::Move => "tool-move",
        Tool::Rotate => "tool-rotate",
        Tool::Scale => "tool-scale",
    }
}

fn option(value: &str, text: &str, selected: bool) -> Element {
    let o = with(create("option", "", text), &[("value", value)]);
    if selected {
        let _ = o.set_attribute("selected", "");
    }
    o
}

fn field(label: &str, controls: &[&Element]) -> Element {
    let row = create("div", "field", "");
    let l = create("label", "", label);
    let c = create("div", "controls", "");
    append(&c, controls);
    append(&row, &[&l, &c]);
    row
}

/// An element's current size (zero if it's gone).
fn id_size(v: &WebViewer, id: EntityId) -> glam::DVec3 {
    v.engine()
        .scene()
        .get(id)
        .map_or(glam::DVec3::ZERO, |e| e.size())
}

fn value_of(e: &Element) -> String {
    if let Some(i) = e.dyn_ref::<HtmlInputElement>() {
        i.value()
    } else if let Some(s) = e.dyn_ref::<HtmlSelectElement>() {
        s.value()
    } else {
        String::new()
    }
}

impl Panel {
    pub fn new(viewer: WebViewer) -> Rc<Panel> {
        Rc::new(Panel {
            viewer,
            list: el("entity-list"),
            rows: RefCell::new(Vec::new()),
            collapsed: RefCell::new(HashSet::new()),
            hovered: Cell::new(None),
            stale: Cell::new(false),
            new_system: Cell::new(false),
        })
    }

    // ------------------------------------------------------------------ tree

    /// Rebuild the tree from the scene (after entities or groups change).
    pub fn rebuild(&self) {
        self.list.set_inner_html("");
        let outline = describe::outline(&self.viewer.engine());
        let mut stack: Vec<GroupId> = Vec::new();
        let mut rows = Vec::new();
        for r in outline {
            match r {
                OutlineRow::Group {
                    id,
                    name,
                    depth,
                    cost,
                    visibility,
                    ..
                } => {
                    stack.truncate(depth);
                    let ancestors = stack.clone();
                    stack.push(id);
                    let li = with(
                        create("li", "group", ""),
                        &[
                            ("data-group", &id.0.to_string()),
                            ("draggable", "true"),
                            ("style", &format!("--depth: {depth}")),
                            (
                                "data-hidden",
                                match visibility {
                                    Visibility::Shown => "false",
                                    Visibility::Mixed => "mixed",
                                    Visibility::Hidden => "true",
                                },
                            ),
                        ],
                    );
                    let open = !self.collapsed.borrow().contains(&id);
                    let caret = with(
                        create("button", "caret", if open { "▾" } else { "▸" }),
                        &[
                            ("type", "button"),
                            ("aria-expanded", &open.to_string()),
                            ("aria-label", &format!("Collapse {name}")),
                        ],
                    );
                    let head = with(create("button", "group-head", ""), &[("type", "button")]);
                    append(
                        &head,
                        &[
                            &create("span", "group-name", &name),
                            &create("span", "cost", &cost),
                        ],
                    );
                    let eye = eye_button(&name, visibility != Visibility::Shown);
                    append(&li, &[&caret, &head, &eye]);
                    let _ = self.list.append_child(&li);
                    rows.push(RowEl {
                        row: Row::Group(id),
                        el: li,
                        ancestors,
                    });
                }
                OutlineRow::Entity { row, depth } => {
                    stack.truncate(depth);
                    let li = with(
                        create("li", "", ""),
                        &[
                            ("data-id", &row.id.0.to_string()),
                            ("draggable", "true"),
                            ("style", &format!("--depth: {depth}")),
                            ("data-hidden", &row.hidden.to_string()),
                        ],
                    );
                    let button = with(create("button", "row", ""), &[("type", "button")]);
                    append(
                        &button,
                        &[&kind_icon(row.kind), &create("span", "name", &row.name)],
                    );
                    let eye = eye_button(&row.name, row.hidden);
                    append(&li, &[&button, &eye]);
                    let _ = self.list.append_child(&li);
                    rows.push(RowEl {
                        row: Row::Entity(row.id),
                        el: li,
                        ancestors: stack.clone(),
                    });
                }
            }
        }
        *self.rows.borrow_mut() = rows;
        self.hovered.set(None);
        self.refresh();
    }

    /// Statuses, selection, collapsed groups, and the editor.
    pub fn refresh(&self) {
        {
            let engine = self.viewer.engine();
            let t = engine.time();
            let selected = self.viewer.selection();
            let collapsed = self.collapsed.borrow();
            for r in self.rows.borrow().iter() {
                let hidden = r.ancestors.iter().any(|g| collapsed.contains(g));
                if let Some(h) = r.el.dyn_ref::<HtmlElement>() {
                    h.set_hidden(hidden);
                }
                match r.row {
                    Row::Entity(id) => {
                        if let Some(e) = engine.scene().get(id) {
                            r.el.set_class_name(Status::of(e, t).id());
                        }
                        let _ = r
                            .el
                            .set_attribute("aria-selected", &(selected == Some(id)).to_string());
                    }
                    Row::Group(g) => {
                        let on = selected.is_none() && self.group() == Some(g);
                        let _ = r.el.set_attribute("aria-selected", &on.to_string());
                    }
                }
            }
        }
        self.render_detail();
    }

    fn toggle(&self, g: GroupId) {
        {
            let mut c = self.collapsed.borrow_mut();
            if !c.remove(&g) {
                c.insert(g);
            }
        }
        self.rebuild();
    }

    /// Keep the selected row visible: expand its groups and scroll to it.
    pub fn reveal_selection(&self) {
        let Some(id) = self.viewer.selection() else {
            return;
        };
        let ancestors = self
            .rows
            .borrow()
            .iter()
            .find(|r| r.row == Row::Entity(id))
            .map(|r| r.ancestors.clone())
            .unwrap_or_default();
        if ancestors
            .iter()
            .any(|g| self.collapsed.borrow_mut().remove(g))
        {
            self.rebuild();
        }
        let row = self
            .rows
            .borrow()
            .iter()
            .find(|r| r.row == Row::Entity(id))
            .map(|r| r.el.clone());
        if let Some(row) = row {
            let opts = web_sys::ScrollIntoViewOptions::new();
            opts.set_block(web_sys::ScrollLogicalPosition::Nearest);
            row.scroll_into_view_with_scroll_into_view_options(&opts);
        }
    }

    /// Mark the row of the entity under the pointer.
    pub fn set_hovered(&self, id: Option<EntityId>) {
        if self.hovered.replace(id) == id {
            return;
        }
        for r in self.rows.borrow().iter() {
            if r.row == Row::Entity(id.unwrap_or(EntityId(u32::MAX))) {
                let _ = r.el.set_attribute("data-hovered", "true");
            } else {
                let _ = r.el.remove_attribute("data-hovered");
            }
        }
    }

    /// Tool buttons: enabled with a selection, pressed for the active tool.
    pub fn update_tools(&self) {
        let has = self.viewer.selection().is_some();
        let tool = self.viewer.tool();
        let inserting = self.viewer.session().is_inserting();
        for t in Tool::ALL {
            let b: HtmlButtonElement = el(tool_button(t));
            b.set_disabled(!has);
            set_pressed(&b, t == tool && !inserting);
        }
        let insert: HtmlButtonElement = el("insert");
        set_pressed(&insert, inserting);
        // While placing, the button names what's being placed.
        let label = self
            .viewer
            .session()
            .inserting_asset()
            .map_or("Insert", |a| a.name);
        if let Ok(Some(span)) = insert.query_selector("span") {
            span.set_text_content(Some(label));
        }
    }

    /// Undo/redo buttons, labeled with what they'd do.
    pub fn update_history(&self) {
        let s = self.viewer.session();
        for (id, label, verb) in [
            ("undo", s.undo_label(), "Undo"),
            ("redo", s.redo_label(), "Redo"),
        ] {
            let b: HtmlButtonElement = el(id);
            b.set_disabled(label.is_none());
            b.set_title(&label.map_or(verb.to_string(), |l| format!("{verb} {l}")));
        }
    }

    /// The selected group (the session draws its hull; the editor shows it).
    fn group(&self) -> Option<GroupId> {
        self.viewer.session().selected_group()
    }

    /// Select a group (refreshes through the change listener).
    fn select_group(&self, g: Option<GroupId>) {
        self.viewer.update(|s| s.select_group(g));
    }

    /// The selection changed (element or group): the tree and editor follow it.
    pub fn selection_changed(&self) {
        self.new_system.set(false);
        self.refresh();
        self.reveal_selection();
    }

    // ------------------------------------------------------------------ editor

    fn error(&self, r: Result<(), EngineError>) {
        set_text(
            "detail-error",
            &r.err().map_or(String::new(), |e| e.to_string()),
        );
    }

    pub fn render_detail(&self) {
        let detail: HtmlElement = el("entity-detail");
        let active = document().active_element();
        if active
            .as_ref()
            .is_some_and(|a| detail.contains(Some(a.as_ref())) && a.tag_name() == "INPUT")
        {
            self.stale.set(true);
            return;
        }
        self.stale.set(false);
        let body: Element = el("detail-body");
        body.set_inner_html("");
        let zoom: HtmlElement = el("detail-zoom");
        if let Some(id) = self.viewer.selection() {
            self.entity_editor(id, &body);
            zoom.set_hidden(false);
            detail.set_hidden(false);
        } else if let Some(g) = self.group() {
            self.group_editor(g, &body);
            zoom.set_hidden(true);
            detail.set_hidden(false);
        } else {
            detail.set_hidden(true);
        }
    }

    /// The group picker: every group, indented by depth, optionally excluding a subtree.
    fn group_select(
        &self,
        field_name: &str,
        current: Option<GroupId>,
        exclude: Option<GroupId>,
    ) -> Element {
        let select = with(create("select", "", ""), &[("data-field", field_name)]);
        let _ = select.append_child(&option("", "— None —", current.is_none()));
        let engine = self.viewer.engine();
        for row in describe::outline(&engine) {
            if let OutlineRow::Group {
                id, name, depth, ..
            } = row
            {
                if exclude.is_some_and(|x| engine.scene().is_within(id, x)) {
                    continue;
                }
                let text = format!("{}{name}", "  ".repeat(depth));
                let _ = select.append_child(&option(&id.0.to_string(), &text, current == Some(id)));
            }
        }
        select
    }

    fn entity_editor(&self, id: EntityId, body: &Element) {
        let engine = self.viewer.engine();
        let scene = engine.scene();
        let Some(e) = scene.get(id) else {
            return;
        };
        set_text("detail-name", &e.name);
        let input = |field: &str, kind: &str, value: &str| {
            with(
                create("input", "", ""),
                &[("data-field", field), ("type", kind), ("value", value)],
            )
        };
        append(
            body,
            &[
                &field("Name", &[&input("name", "text", &e.name)]),
                &field("Group", &[&self.group_select("group", e.group, None)]),
                &field(
                    "Installed",
                    &[&input("start", "date", &date_value(e.lifespan.start))],
                ),
                &field(
                    "Removed",
                    &[&input("end", "date", &date_value(e.lifespan.end))],
                ),
            ],
        );
        // Size (m): width, depth, height along the element's own axes.
        let size = e.size();
        let sizes: Vec<Element> = ["Width", "Depth", "Height"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                with(
                    create("input", "", ""),
                    &[
                        ("data-field", "size"),
                        ("data-axis", &i.to_string()),
                        ("type", "number"),
                        ("step", "0.05"),
                        ("min", "0.01"),
                        ("value", &format!("{:.3}", size[i])),
                        ("aria-label", &format!("{name} (m)")),
                        ("title", &format!("{name} (m)")),
                    ],
                )
            })
            .collect();
        let row = field(
            "Size",
            &[
                &sizes[0],
                &sizes[1],
                &sizes[2],
                &create("span", "unit muted", "m"),
            ],
        );
        if let Ok(Some(c)) = row.query_selector(".controls") {
            let _ = c.class_list().add_1("size");
        }
        let _ = body.append_child(&row);

        // Install logic: the entities this one installs after.
        let preds = create("div", "preds", "");
        for p in &e.predecessors {
            let Some(from) = scene.get(p.id) else {
                continue;
            };
            let chip = create("span", "pred", "");
            let lag = if p.lag % 86_400 == 0 {
                format!("+{}d", p.lag / 86_400)
            } else {
                format!("+{}h", p.lag / 3600)
            };
            append(
                &chip,
                &[
                    &create("span", "", &from.name),
                    &create("span", "muted", &lag),
                    &with(
                        create("button", "icon", "×"),
                        &[
                            ("type", "button"),
                            ("data-action", "unlink"),
                            ("data-from", &p.id.0.to_string()),
                            ("aria-label", &format!("Remove link from {}", from.name)),
                        ],
                    ),
                ],
            );
            let _ = preds.append_child(&chip);
        }
        let add = with(create("select", "", ""), &[("data-field", "add-pred")]);
        let _ = add.append_child(&option("", "+ Installs after…", true));
        for other in scene.installation_order() {
            if other.id == id
                || e.predecessor(other.id).is_some()
                || creates_cycle(scene.entities(), other.id, id)
            {
                continue;
            }
            let group = other
                .group
                .and_then(|g| scene.group_label(g))
                .map_or(String::new(), |g| format!("{g} › "));
            let _ = add.append_child(&option(
                &other.id.0.to_string(),
                &format!("{group}{}", other.name),
                false,
            ));
        }
        let _ = preds.append_child(&add);
        let _ = body.append_child(&field("After", &[&preds]));

        // Properties: the type and the building system first (always shown), then the
        // conventional ones.
        let _ = body.append_child(&create("h4", "", "Properties"));
        let kind = Kind::of(e);
        let select = with(create("select", "", ""), &[("data-field", "kind")]);
        for k in std::iter::once(Kind::Generic)
            .chain(Kind::ALL.into_iter().filter(|k| *k != Kind::Generic))
        {
            let text = if k == Kind::Generic {
                "— None —"
            } else {
                k.label()
            };
            let _ = select.append_child(&option(&k.id(), text, k == kind));
        }
        let _ = body.append_child(&field("Type", &[&kind_icon(kind), &select]));
        let current = e.text(props::SYSTEM);
        let system = with(create("select", "", ""), &[("data-field", "system")]);
        let _ = system.append_child(&option("", "— None —", current.is_none()));
        let mut known: Vec<&str> = scene.systems().iter().map(|s| s.name.as_str()).collect();
        if let Some(c) = current.filter(|c| !known.contains(c)) {
            known.push(c);
        }
        for name in known {
            let _ = system.append_child(&option(name, name, Some(name) == current));
        }
        let _ = system.append_child(&option(NEW_SYSTEM, "+ New system…", false));
        let _ = body.append_child(&field("System", &[&system]));
        if self.new_system.get() {
            let name = with(
                create("input", "", ""),
                &[
                    ("data-field", "new-system-name"),
                    ("type", "text"),
                    ("placeholder", "System name"),
                    ("aria-label", "New system name"),
                ],
            );
            let color = with(
                create("input", "swatch", ""),
                &[
                    ("data-field", "new-system-color"),
                    ("type", "color"),
                    ("value", &hex(self.viewer.session().suggest_system_color())),
                    ("aria-label", "New system color"),
                ],
            );
            let add = with(
                create("button", "chip", "Add"),
                &[("type", "button"), ("data-action", "add-system")],
            );
            let cancel = with(
                create("button", "icon", "×"),
                &[
                    ("type", "button"),
                    ("data-action", "cancel-system"),
                    ("aria-label", "Cancel"),
                ],
            );
            let row = field("New", &[&name, &color, &add, &cancel]);
            let _ = row.class_list().add_1("new-system");
            let _ = body.append_child(&row);
        }
        let mut keys: Vec<&String> = e.properties.keys().collect();
        keys.sort_by_key(|k| {
            (
                CONVENTIONAL.iter().position(|c| c == k).unwrap_or(99),
                (*k).clone(),
            )
        });
        // A type the menu doesn't know stays editable as text.
        let typed = kind != Kind::Generic;
        for key in keys
            .into_iter()
            .filter(|k| *k != props::SYSTEM && !(typed && *k == props::TYPE))
        {
            let value = &e.properties[key];
            let remove = with(
                create("button", "icon", "×"),
                &[
                    ("type", "button"),
                    ("data-action", "remove-prop"),
                    ("data-key", key),
                    ("aria-label", &format!("Remove {key}")),
                ],
            );
            let prop = |kind: &str, input_type: &str, v: &str| {
                with(
                    create("input", "", ""),
                    &[
                        ("data-field", "prop"),
                        ("data-key", key),
                        ("data-kind", kind),
                        ("type", input_type),
                        ("value", v),
                        ("step", "any"),
                    ],
                )
            };
            let controls: Vec<Element> = match value {
                PropertyValue::Text { value } => vec![prop("text", "text", value)],
                PropertyValue::Number { value, unit } => vec![
                    prop("number", "number", &value.to_string()),
                    with(
                        create("input", "unit", ""),
                        &[
                            ("data-field", "prop-unit"),
                            ("data-key", key),
                            ("type", "text"),
                            ("value", unit.as_deref().unwrap_or("")),
                            ("aria-label", "Unit"),
                        ],
                    ),
                ],
                PropertyValue::Money { amount, currency } => vec![
                    with(
                        prop("money", "number", &amount.to_string()),
                        &[("data-currency", currency)],
                    ),
                    create("span", "unit muted", currency),
                ],
            };
            let mut refs: Vec<&Element> = controls.iter().collect();
            refs.push(&remove);
            let _ = body.append_child(&field(&describe::label(key), &refs));
        }
        let new_key = with(
            create("input", "", ""),
            &[
                ("data-field", "new-key"),
                ("type", "text"),
                ("placeholder", "New property"),
            ],
        );
        let new_value = with(
            create("input", "", ""),
            &[
                ("data-field", "new-value"),
                ("type", "text"),
                ("placeholder", "Value"),
            ],
        );
        let _ = body.append_child(&field("Add", &[&new_key, &new_value]));

        // Read-only facts.
        if let Some(d) = describe::details(&engine, id) {
            let dl = create("dl", "", "");
            for (k, v) in d.rows {
                if ["Status", "Install order", "Position", "Rotation"].contains(&k.as_str()) {
                    append(&dl, &[&create("dt", "", &k), &create("dd", "", &v)]);
                }
            }
            let _ = body.append_child(&dl);
        }
    }

    fn group_editor(&self, g: GroupId, body: &Element) {
        let engine = self.viewer.engine();
        let scene = engine.scene();
        let Some(group) = scene.group(g) else {
            return;
        };
        set_text("detail-name", &group.name);
        let name = with(
            create("input", "", ""),
            &[
                ("data-field", "group-name"),
                ("type", "text"),
                ("value", &group.name),
            ],
        );
        let count = scene.members(g).count();
        append(
            body,
            &[
                &field("Name", &[&name]),
                &field(
                    "Inside",
                    &[&self.group_select("group-parent", group.parent, Some(g))],
                ),
                &field(
                    "Contains",
                    &[&create(
                        "span",
                        "",
                        &format!("{count} element{}", if count == 1 { "" } else { "s" }),
                    )],
                ),
                &with(
                    create("button", "danger", "Delete group"),
                    &[
                        ("type", "button"),
                        ("data-action", "delete-group"),
                        (
                            "title",
                            "Delete the group; what it contains moves up a level",
                        ),
                    ],
                ),
            ],
        );
    }

    /// An editor field changed.
    fn on_change(&self, target: &Element) {
        let Some(field) = target.get_attribute("data-field") else {
            return;
        };
        let value = value_of(target);
        let key = target.get_attribute("data-key").unwrap_or_default();
        let v = &self.viewer;
        let patch = |p: EntityPatch| move |id: EntityId| v.update(|s| s.update_entity(id, p));
        let entity = v.selection();
        let result = match (field.as_str(), entity, self.group()) {
            ("name", Some(id), _) if !value.trim().is_empty() => patch(EntityPatch {
                name: Some(value.trim().to_string()),
                ..EntityPatch::default()
            })(id),
            ("group", Some(id), _) => {
                let g = value.parse().ok().map(GroupId);
                v.update(|s| s.move_to_group(&[id], g))
            }
            ("start", Some(id), _) => match parse_date(&value) {
                Some(t) => v.update(|s| s.set_install_date(id, t)),
                None => self.set_lifespan(id, |l| Lifespan { start: None, ..l }),
            },
            ("end", Some(id), _) => {
                let end = parse_date(&value);
                self.set_lifespan(id, |l| Lifespan { end, ..l })
            }
            ("size", Some(id), _) => {
                let mut size = id_size(v, id);
                for input in document()
                    .query_selector_all("#entity-detail [data-field=size]")
                    .ok()
                    .into_iter()
                    .flat_map(|l| (0..l.length()).filter_map(move |i| l.item(i)))
                {
                    let Some(input) = input.dyn_ref::<Element>() else {
                        continue;
                    };
                    let axis = data_u32(input, "axis").unwrap_or(0) as usize;
                    if let Ok(x) = value_of(input).trim().parse::<f64>() {
                        size[axis.min(2)] = x;
                    }
                }
                v.update(|s| s.set_size(id, size))
                    .map_err(|_| EngineError::InvalidEdit {
                        reason: "sizes must be more than 0 m".into(),
                    })
            }
            ("system", Some(_), _) if value == NEW_SYSTEM => {
                self.new_system.set(true);
                self.render_detail();
                if let Ok(Some(input)) =
                    document().query_selector("#entity-detail [data-field=new-system-name]")
                    && let Ok(input) = input.dyn_into::<HtmlInputElement>()
                {
                    let _ = input.focus();
                }
                return;
            }
            ("kind", Some(id), _) => {
                let kind = Kind::ALL
                    .into_iter()
                    .find(|k| k.id() == value)
                    .unwrap_or(Kind::Generic);
                v.update(|s| s.set_kind(id, kind))
            }
            ("system", Some(id), _) => {
                let name = value.trim();
                v.update(|s| s.set_system(id, (!name.is_empty()).then_some(name)))
            }
            ("new-system-name" | "new-system-color", _, _) => return,
            ("add-pred", Some(id), _) => match value.parse() {
                Ok(from) => v.update(|s| s.link(EntityId(from), id)),
                Err(_) => Ok(()),
            },
            ("prop" | "prop-unit", Some(id), _) => match self.property_value(&key) {
                Some(p) => patch(EntityPatch {
                    properties: [(key, Some(p))].into(),
                    ..EntityPatch::default()
                })(id),
                None => Err(EngineError::InvalidEdit {
                    reason: "enter a number".into(),
                }),
            },
            ("new-value", Some(id), _) => {
                let key_el = document().query_selector("#entity-detail [data-field=new-key]");
                let new_key = key_el
                    .ok()
                    .flatten()
                    .map(|k| value_of(&k).trim().to_lowercase())
                    .unwrap_or_default();
                if new_key.is_empty() || value.trim().is_empty() {
                    Ok(())
                } else {
                    patch(EntityPatch {
                        properties: [(new_key, Some(PropertyValue::text(value.trim())))].into(),
                        ..EntityPatch::default()
                    })(id)
                }
            }
            ("group-name", None, Some(g)) if !value.trim().is_empty() => {
                v.update(|s| s.rename_group(g, value.trim()))
            }
            ("group-parent", None, Some(g)) => {
                let parent = value.parse().ok().map(GroupId);
                v.update(|s| s.move_group(g, parent))
            }
            _ => Ok(()),
        };
        let failed = result.is_err();
        self.error(result);
        // Pickers and dates commit at once: show the outcome (dates may have been pushed by
        // install logic). Text fields re-render when focus leaves the editor.
        if failed
            || target.tag_name() == "SELECT"
            || target.get_attribute("type").as_deref() == Some("date")
        {
            let msg = el::<HtmlElement>("detail-error").text_content();
            self.stale.set(false);
            if let Some(a) = document()
                .active_element()
                .and_then(|a| a.dyn_into::<HtmlElement>().ok())
            {
                let _ = a.blur();
            }
            self.render_detail();
            set_text("detail-error", &msg.unwrap_or_default());
        }
    }

    fn set_lifespan(
        &self,
        id: EntityId,
        f: impl FnOnce(Lifespan) -> Lifespan,
    ) -> Result<(), EngineError> {
        let Some(old) = self.viewer.engine().scene().get(id).map(|e| e.lifespan) else {
            return Ok(());
        };
        let lifespan = f(old);
        self.viewer.update(|s| {
            s.update_entity(
                id,
                EntityPatch {
                    lifespan: Some(lifespan),
                    ..EntityPatch::default()
                },
            )
        })
    }

    /// The property value the editor currently shows for `key`.
    fn property_value(&self, key: &str) -> Option<PropertyValue> {
        let q = |field: &str| {
            document()
                .query_selector(&format!(
                    "#entity-detail [data-field={field}][data-key=\"{key}\"]"
                ))
                .ok()
                .flatten()
        };
        let input = q("prop")?;
        let value = value_of(&input);
        match input.get_attribute("data-kind").as_deref() {
            Some("number") => {
                let n: f64 = value.trim().parse().ok()?;
                let unit = q("prop-unit").map(|u| value_of(&u)).unwrap_or_default();
                Some(PropertyValue::Number {
                    value: n,
                    unit: (!unit.trim().is_empty()).then(|| unit.trim().to_string()),
                })
            }
            Some("money") => {
                let n: f64 = value.trim().parse().ok()?;
                let currency = input.get_attribute("data-currency").unwrap_or("USD".into());
                Some(PropertyValue::money(n, currency))
            }
            _ => Some(PropertyValue::text(value.trim())),
        }
    }

    fn on_action(&self, target: &Element) {
        let Some(action) = target.get_attribute("data-action") else {
            return;
        };
        let v = &self.viewer;
        let result = match (action.as_str(), v.selection(), self.group()) {
            ("unlink", Some(id), _) => match data_u32(target, "from") {
                Some(from) => v.update(|s| s.unlink(EntityId(from), id)),
                None => Ok(()),
            },
            ("remove-prop", Some(id), _) => {
                let key = target.get_attribute("data-key").unwrap_or_default();
                v.update(|s| {
                    s.update_entity(
                        id,
                        EntityPatch {
                            properties: [(key, None)].into(),
                            ..EntityPatch::default()
                        },
                    )
                })
            }
            ("delete-group", None, Some(g)) => v.update(|s| s.delete_group(g)),
            ("add-system", Some(_), _) => return self.add_system(),
            ("cancel-system", _, _) => {
                self.new_system.set(false);
                Ok(())
            }
            _ => Ok(()),
        };
        self.error(result);
        self.render_detail();
    }

    /// Add the system typed into the "new system" form and put the element in it.
    fn add_system(&self) {
        let Some(id) = self.viewer.selection() else {
            return;
        };
        let get = |field: &str| {
            document()
                .query_selector(&format!("#entity-detail [data-field={field}]"))
                .ok()
                .flatten()
                .map(|e| value_of(&e))
                .unwrap_or_default()
        };
        let (name, color) = (get("new-system-name"), get("new-system-color"));
        if name.trim().is_empty() {
            self.error(Err(EngineError::InvalidEdit {
                reason: "name the system".into(),
            }));
            return;
        }
        let color =
            parse_hex(&color).unwrap_or_else(|| self.viewer.session().suggest_system_color());
        let result = self
            .viewer
            .update(|s| s.add_system_for(id, &name, color))
            .map(drop);
        if result.is_ok() {
            self.new_system.set(false);
        }
        self.error(result);
        if let Some(a) = document().active_element()
            && let Ok(a) = a.dyn_into::<HtmlElement>()
        {
            let _ = a.blur();
        }
        self.render_detail();
    }

    /// Create a group inside the selected group (or the selected element's group), select it,
    /// and put the cursor in its name.
    pub fn new_group(&self) {
        let parent = self.group().or_else(|| {
            self.viewer
                .selection()
                .and_then(|id| self.viewer.engine().scene().get(id).and_then(|e| e.group))
        });
        match self.viewer.update(|s| s.create_group("New group", parent)) {
            Ok(g) => {
                self.select_group(Some(g));
                if let Ok(Some(input)) =
                    document().query_selector("#entity-detail [data-field=group-name]")
                    && let Ok(input) = input.dyn_into::<HtmlInputElement>()
                {
                    let _ = input.focus();
                    input.select();
                }
            }
            Err(e) => self.error(Err(e)),
        }
    }

    // ------------------------------------------------------------------ events

    pub fn install(self: &Rc<Self>) -> Vec<Listener> {
        let mut out = Vec::new();
        let list: &web_sys::EventTarget = self.list.as_ref();
        {
            // Click: caret toggles, group selects the group, element selects (or deselects).
            let p = self.clone();
            out.push(Listener::new(list, "click", None, move |e| {
                // The eye: show or hide (a group hides or shows everything in it).
                if target_closest(&e, ".eye").is_some() {
                    let result = if let Some(group) = target_closest(&e, "li.group") {
                        match data_u32(&group, "group") {
                            Some(g) => p.viewer.update(|s| s.toggle_group_hidden(GroupId(g))),
                            None => Ok(()),
                        }
                    } else {
                        match target_closest(&e, "li[data-id]").and_then(|r| data_u32(&r, "id")) {
                            Some(id) => p.viewer.update(|s| s.toggle_hidden(EntityId(id))),
                            None => Ok(()),
                        }
                    };
                    p.error(result);
                    return;
                }
                if let Some(group) = target_closest(&e, "li.group") {
                    let Some(g) = data_u32(&group, "group").map(GroupId) else {
                        return;
                    };
                    if target_closest(&e, ".caret").is_some() {
                        p.toggle(g);
                    } else {
                        let again = p.group() == Some(g);
                        p.select_group((!again).then_some(g));
                    }
                } else if let Some(row) = target_closest(&e, "li[data-id]")
                    && let Some(id) = data_u32(&row, "id").map(EntityId)
                {
                    p.viewer
                        .select((p.viewer.selection() != Some(id)).then_some(id));
                }
            }));
        }
        {
            out.push(Listener::typed(
                list,
                "dragstart",
                None,
                move |e: DragEvent| {
                    let payload = if let Some(g) = target_closest(&e, "li.group") {
                        data_u32(&g, "group").map(|g| format!("group:{g}"))
                    } else {
                        target_closest(&e, "li[data-id]")
                            .and_then(|r| data_u32(&r, "id"))
                            .map(|id| format!("entity:{id}"))
                    };
                    if let (Some(payload), Some(dt)) = (payload, e.data_transfer()) {
                        let _ = dt.set_data("text/plain", &payload);
                        dt.set_effect_allowed("move");
                    }
                },
            ));
        }
        let clear_drop = |list: &Element| {
            if let Ok(nodes) = list.query_selector_all(".drop-target") {
                for i in 0..nodes.length() {
                    if let Some(n) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        let _ = n.class_list().remove_1("drop-target");
                    }
                }
            }
        };
        {
            let l = self.list.clone();
            out.push(Listener::typed(
                list,
                "dragover",
                None,
                move |e: DragEvent| {
                    e.prevent_default();
                    clear_drop(&l);
                    let target = target_closest(&e, "li.group").unwrap_or(l.clone());
                    let _ = target.class_list().add_1("drop-target");
                },
            ));
        }
        {
            let l = self.list.clone();
            out.push(Listener::typed(
                list,
                "dragleave",
                None,
                move |_: DragEvent| {
                    clear_drop(&l);
                },
            ));
        }
        {
            let p = self.clone();
            out.push(Listener::typed(list, "drop", None, move |e: DragEvent| {
                e.prevent_default();
                clear_drop(&p.list);
                let Some(payload) = e
                    .data_transfer()
                    .and_then(|dt| dt.get_data("text/plain").ok())
                else {
                    return;
                };
                let into = target_closest(&e, "li.group")
                    .and_then(|g| data_u32(&g, "group"))
                    .map(GroupId);
                let result = match payload.split_once(':') {
                    Some(("entity", id)) => match id.parse() {
                        Ok(id) => p.viewer.update(|s| s.move_to_group(&[EntityId(id)], into)),
                        Err(_) => Ok(()),
                    },
                    Some(("group", g)) => match g.parse::<u32>() {
                        Ok(g) if Some(GroupId(g)) != into => {
                            p.viewer.update(|s| s.move_group(GroupId(g), into))
                        }
                        _ => Ok(()),
                    },
                    _ => Ok(()),
                };
                p.error(result);
            }));
        }
        let detail: HtmlElement = el("entity-detail");
        {
            let p = self.clone();
            out.push(Listener::new(detail.as_ref(), "change", None, move |e| {
                if let Some(t) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                    p.on_change(&t);
                }
            }));
        }
        {
            let p = self.clone();
            out.push(Listener::new(detail.as_ref(), "click", None, move |e| {
                if let Some(t) = target_closest(&e, "[data-action]") {
                    p.on_action(&t);
                }
            }));
        }
        {
            // Enter commits a text field (by leaving it), or adds the new system.
            let p = self.clone();
            out.push(Listener::typed(
                detail.as_ref(),
                "keydown",
                None,
                move |e: web_sys::KeyboardEvent| {
                    if e.key() == "Enter"
                        && let Some(t) = e
                            .target()
                            .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                    {
                        if t.get_attribute("data-field").as_deref() == Some("new-system-name") {
                            p.add_system();
                        } else {
                            let _ = t.blur();
                        }
                    }
                },
            ));
        }
        {
            let (p, d) = (self.clone(), detail.clone());
            out.push(Listener::typed(
                detail.as_ref(),
                "focusout",
                None,
                move |e: FocusEvent| {
                    let inside = e
                        .related_target()
                        .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
                        .is_some_and(|n| d.contains(Some(&n)));
                    if !inside && p.stale.get() {
                        p.render_detail();
                    }
                },
            ));
        }
        {
            let p = self.clone();
            out.push(on_click("new-group", move || p.new_group()));
        }
        {
            let p = self.clone();
            out.push(on_click("detail-close", move || {
                report(p.viewer.perform(&Action::ClearSelection));
            }));
        }
        out
    }

    /// Esc: deselect the group too.
    pub fn clear_group(&self) {
        self.select_group(None);
    }
}
