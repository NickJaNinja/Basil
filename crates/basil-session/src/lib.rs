//! # basil-session
//!
//! An interactive editing session over the [`Engine`]: what a person does with a model, as
//! opposed to what the model is. It owns
//!
//! - **selection** (highlighted in 3D, orbit pivot moves to it) and **click-to-select**,
//! - the **transform gizmo** on the selection (move / rotate / scale drags), with **object
//!   snaps** (corners, edge midpoints, face centers) and grid snapping unless Alt is held, and
//!   arrow-key **nudges**,
//! - the **Insert** tool: a ready-made element from the [`catalog`] (doorway, column, strut,
//!   duct, ...) follows the pointer over surfaces, snapping, until a click places it,
//! - **building systems**: adding and recoloring them, and coloring the model by them,
//! - **editing** with **undo/redo**: gizmo drags (one whole drag per step), details, groups and
//!   install logic, each recorded as the commands that revert and re-apply it,
//! - **4D playback** of the schedule,
//! - **view state**: mode, system colors, grid, hover highlighting,
//! - **dimensions** of the hovered entity (and of the selection while dragging the gizmo),
//! - **app actions** as data, and the [`Keymap`] that binds keys to them.
//!
//! It is platform-neutral (no browser, no windowing, no GPU). A host — `basil-web` in the
//! browser, `apps/desktop` with gpui — feeds it normalized [`InputEvent`]s and time steps,
//! renders [`Session::frame`], and drains the [`Outbox`] after each call to update its UI:
//! engine [`Event`]s, finished [`Edit`]s, and which session state [`Changes`]d.

pub mod action;
pub mod annotate;
pub mod blueprint;
pub mod catalog;
pub mod describe;
pub mod kind;
pub mod sequence;

pub use action::{Action, Coloring, KeyBinding, KeyChord, Keymap, NudgeDirection};
pub use annotate::{Dimension, DimensionLabel};
pub use basil_core::snap::SnapKind;
pub use kind::Kind;

use basil_core::input::PointerButton;
use basil_core::manipulator::{Axis, Focus, Handle, MOVE_SNAP, Manipulator};
use basil_core::sketch::{FlatTri, Inked, Sketch, rgba};
use basil_core::snap::{self, Freedom, Snap, SnapPoint};
use basil_core::{
    CameraCommand, Command, Edit, Engine, EngineError, Entity, EntityId, EntityPatch, Event, Group,
    GroupId, InputBindings, InputEvent, Lifespan, Modifiers, Pose, PropertyValue, Scene, System,
    Timestamp, Tool, props,
};
use basil_render::{ColorBy, FrameData, FrameOptions, ViewMode};
use catalog::Asset;

/// Pointer travel (CSS px) under which a press and release counts as a click, not a drag.
pub const CLICK_SLOP: f64 = 4.0;

/// Arrow-key nudge (meters); with Shift, [`NUDGE_LARGE`].
pub const NUDGE_STEP: f64 = 0.1;
pub const NUDGE_LARGE: f64 = 1.0;
/// sRGB of snap markers.
const SNAP_COLOR: [f32; 3] = [0.92, 0.40, 0.06];

/// Default 4D playback speed: 20 schedule days per second.
pub const DEFAULT_PLAYBACK_RATE: f64 = 20.0 * 86_400.0;

/// Which parts of the session's own state changed (engine changes arrive as [`Event`]s).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub selection: bool,
    pub tool: bool,
    /// View mode, system colors, grid or background.
    pub view: bool,
    /// Hovered entity or its pointer position (tooltips follow the pointer), and with it the
    /// dimensions shown.
    pub hover: bool,
    pub playback: bool,
    /// Undo/redo availability.
    pub history: bool,
    /// [`Session::cursor`].
    pub cursor: bool,
    /// Entities hidden or shown.
    pub visibility: bool,
    /// [`Session::snap_indicator`].
    pub snap: bool,
}

impl Changes {
    pub fn any(&self) -> bool {
        *self != Changes::default()
    }
}

/// Everything that happened since the host last looked. See [`Session::take_outbox`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outbox {
    pub events: Vec<Event>,
    /// Gizmo drags that finished and changed an entity.
    pub edits: Vec<Edit>,
    pub changes: Changes,
}

impl Outbox {
    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.edits.is_empty() && !self.changes.any()
    }
}

/// Whether a group's entities are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Shown,
    /// Some shown, some hidden.
    Mixed,
    Hidden,
}

/// The pointer cursor the host should show over the viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Default,
    /// Over a gizmo handle.
    Handle,
    /// Dragging a gizmo handle.
    Dragging,
    /// Placing a new element.
    Place,
}

/// An object snap the pointer is using, for the host to label ("Corner") beside its marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapIndicator {
    pub kind: SnapKind,
    /// The snapped-to point (world).
    pub point: basil_core::Vec3,
    /// Where it is on screen (logical px).
    pub x: f64,
    pub y: f64,
}

/// What a gizmo drag has done so far ([`Session::gizmo_readout`]).
#[derive(Clone, Debug, PartialEq)]
pub struct GizmoReadout {
    pub text: String,
    /// The axis it is about (0 = X, 1 = Y, 2 = Z) for coloring, if just one.
    pub axis: Option<usize>,
    /// The pointer (logical px): show the readout beside it.
    pub x: f64,
    pub y: f64,
}

/// "+1.20 m", "\u{2212}450 mm" (a true minus sign).
fn signed_length(meters: f64) -> String {
    let sign = if meters < -5e-4 { '\u{2212}' } else { '+' };
    format!("{sign}{}", annotate::format_length(meters.abs()))
}

/// The Insert tool in progress.
#[derive(Clone, Copy, Debug)]
struct Placement {
    asset: &'static Asset,
    /// Where the new element would go now, if the pointer is over somewhere it can.
    preview: Option<Pose>,
    /// The element it would rest on.
    host: Option<EntityId>,
}

/// A gizmo drag in progress.
#[derive(Clone, Copy, Debug)]
struct Drag {
    handle: Handle,
    /// The gizmo as it was when the drag started (drags are absolute from here: no drift).
    gizmo: Manipulator,
    from: (f64, f64),
    before: Pose,
}

#[derive(Debug, Default)]
struct Pointer {
    at: Option<(f64, f64)>,
    /// Buttons held, as a bit set.
    buttons: u8,
    /// Where a primary press that may become a click started.
    press: Option<(f64, f64)>,
    /// Alt held at the last pointer event (turns snapping off).
    alt: bool,
}

fn bit(button: PointerButton) -> u8 {
    match button {
        PointerButton::Primary => 1,
        PointerButton::Secondary => 2,
        PointerButton::Middle => 4,
    }
}

/// One undoable step: the commands that revert it and the commands that re-apply it.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// What the step did, for menus and tooltips ("Move Roof plant", "Edit material").
    pub label: String,
    pub undo: Vec<Command>,
    pub redo: Vec<Command>,
}

impl Change {
    /// The step that turns `before` into `after`: groups replaced wholesale, changed entities
    /// restored by id. `None` if nothing changed.
    fn between(label: &str, before: &Scene, after: &Scene) -> Option<Change> {
        let (mut undo, mut redo) = (Vec::new(), Vec::new());
        if before.systems() != after.systems() {
            undo.push(Command::SetSystems {
                systems: before.systems().to_vec(),
            });
            redo.push(Command::SetSystems {
                systems: after.systems().to_vec(),
            });
        }
        if before.groups() != after.groups() {
            undo.push(Command::SetGroups {
                groups: before.groups().to_vec(),
            });
            redo.push(Command::SetGroups {
                groups: after.groups().to_vec(),
            });
        }
        let ids = |scene: &Scene, other: &Scene| -> Vec<EntityId> {
            scene
                .entities()
                .iter()
                .filter(|e| other.get(e.id).is_none())
                .map(|e| e.id)
                .collect()
        };
        let (added, removed) = (ids(after, before), ids(before, after));
        let changed: Vec<EntityId> = before
            .entities()
            .iter()
            .filter(|e| after.get(e.id).is_some_and(|a| a != *e))
            .map(|e| e.id)
            .collect();
        let pick = |scene: &Scene, ids: &[&[EntityId]]| -> Vec<Entity> {
            ids.iter()
                .flat_map(|ids| ids.iter())
                .filter_map(|id| scene.get(*id).cloned())
                .collect()
        };
        // Removals first, then one upsert (so restored links find their elements).
        if !added.is_empty() {
            undo.push(Command::RemoveEntities { ids: added.clone() });
        }
        if !removed.is_empty() {
            redo.push(Command::RemoveEntities {
                ids: removed.clone(),
            });
        }
        if !changed.is_empty() || !removed.is_empty() {
            undo.push(Command::UpsertEntities {
                entities: pick(before, &[&removed, &changed]),
            });
        }
        if !changed.is_empty() || !added.is_empty() {
            redo.push(Command::UpsertEntities {
                entities: pick(after, &[&added, &changed]),
            });
        }
        (!undo.is_empty()).then(|| Change {
            label: label.into(),
            undo,
            redo,
        })
    }
}

#[derive(Debug, Default)]
struct History {
    undo: Vec<Change>,
    redo: Vec<Change>,
}

#[derive(Debug)]
struct Playback {
    playing: bool,
    /// Schedule seconds per real second.
    rate: f64,
    range: Option<(Timestamp, Timestamp)>,
    /// Sub-second remainder carried between ticks.
    carry: f64,
}

/// See the [crate docs](crate).
pub struct Session {
    engine: Engine,
    view: FrameOptions,
    selection: Option<EntityId>,
    /// The selected group (shown as the box around its members).
    group: Option<GroupId>,
    /// The selected group's box, computed when first drawn after a change.
    hull: Option<basil_core::Hull>,
    tool: Tool,
    handle_hover: Option<Handle>,
    drag: Option<Drag>,
    pointer: Pointer,
    hover_point: Option<(f64, f64)>,
    history: History,
    playback: Playback,
    keymap: Keymap,
    outbox: Outbox,
    /// True while applying a recorded edit (which mustn't invalidate history).
    recording: bool,
    /// The object snap in use by a drag or placement.
    snap: Option<Snap>,
    placing: Option<Placement>,
    /// The element the last undo step nudged (arrow keys), so held keys make one step.
    nudging: Option<EntityId>,
    /// What the Insert key places (the last asset chosen).
    last_asset: &'static Asset,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self::with_engine(Engine::new())
    }

    pub fn with_engine(engine: Engine) -> Self {
        Session {
            engine,
            view: FrameOptions::default(),
            selection: None,
            group: None,
            hull: None,
            tool: Tool::default(),
            handle_hover: None,
            drag: None,
            pointer: Pointer::default(),
            hover_point: None,
            history: History::default(),
            playback: Playback {
                playing: false,
                rate: DEFAULT_PLAYBACK_RATE,
                range: None,
                carry: 0.0,
            },
            keymap: Keymap::default(),
            outbox: Outbox::default(),
            recording: false,
            snap: None,
            placing: None,
            nudging: None,
            last_asset: catalog::block(),
        }
    }

    // ------------------------------------------------------------------ engine

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Apply an engine command. On error nothing changes. Edits made this way aren't undoable
    /// and clear the undo history (it may no longer apply); use [`Session::edit`] for undoable
    /// edits.
    pub fn dispatch(&mut self, command: &Command) -> Result<Vec<Event>, EngineError> {
        let events = self.engine.dispatch(command)?;
        self.absorb(&events);
        Ok(events)
    }

    /// Dispatch as part of a recorded edit, undo or redo.
    fn apply(&mut self, command: &Command) -> Result<Vec<Event>, EngineError> {
        let was = std::mem::replace(&mut self.recording, true);
        let result = self.dispatch(command);
        self.recording = was;
        result
    }

    /// Feed input straight to camera navigation, bypassing the gizmo, selection and hover.
    /// This is the conformance-tested input path; interactive hosts use [`Session::input`].
    pub fn navigate(&mut self, event: &InputEvent) -> Result<Vec<Event>, EngineError> {
        let events = self.engine.handle_input(event)?;
        self.absorb(&events);
        Ok(events)
    }

    pub fn set_viewport(&mut self, width: f64, height: f64) -> Result<(), EngineError> {
        self.dispatch(&Command::SetViewport { width, height })
            .map(drop)
    }

    pub fn set_bindings(&mut self, bindings: InputBindings) {
        self.engine.set_bindings(bindings);
    }

    fn absorb(&mut self, events: &[Event]) {
        let edited = events.iter().any(|e| {
            matches!(
                e,
                Event::SceneChanged { .. }
                    | Event::EntitiesChanged { .. }
                    | Event::GroupsChanged { .. }
                    | Event::SystemsChanged { .. }
            )
        });
        if events
            .iter()
            .any(|e| matches!(e, Event::SystemsChanged { .. }))
            && self
                .view
                .color_by
                .as_ref()
                .is_some_and(|c| c.key == props::SYSTEM)
        {
            // Coloring by system follows the systems' colors.
            self.view.color_by = Some(ColorBy::from_systems(self.engine.scene().systems()));
            self.view_changed();
        }
        self.outbox.events.extend_from_slice(events);
        if events
            .iter()
            .any(|e| matches!(e, Event::VisibilityChanged { .. }))
        {
            // Hidden things can't stay selected or hovered.
            if self.selection.is_some_and(|id| self.engine.is_hidden(id)) {
                self.finish_drag();
                self.set_selection(None);
            }
            if self.view.hover.is_some_and(|id| self.engine.is_hidden(id)) {
                self.set_hover(None, None);
            }
            self.outbox.changes.visibility = true;
        }
        if edited {
            if !self.recording && (!self.history.undo.is_empty() || !self.history.redo.is_empty()) {
                self.history = History::default();
                self.outbox.changes.history = true;
            }
            self.reconcile();
        }
    }

    /// After entities changed: drop references to entities that are gone.
    fn reconcile(&mut self) {
        let gone = |s: &Self, id: Option<EntityId>| {
            id.is_some_and(|id| s.engine.scene().get(id).is_none())
        };
        if gone(self, self.selection) {
            self.drag = None;
            self.set_selection(None);
        }
        if gone(self, self.view.hover) {
            self.set_hover(None, None);
        }
        // Members may have moved, joined or left the selected group.
        self.hull = None;
        if self
            .group
            .is_some_and(|g| self.engine.scene().group(g).is_none())
        {
            self.group = None;
            self.outbox.changes.selection = true;
        }
    }

    // ------------------------------------------------------------------ interactive input

    /// Route pointer and key input: gizmo handles first, then click-to-select and hover, then
    /// camera navigation. Engine events go to the [`Outbox`].
    pub fn input(&mut self, event: &InputEvent) -> Result<(), EngineError> {
        self.track_pointer(event);
        if let InputEvent::PointerDown { .. } = event {
            self.set_hover(None, None);
        }
        if self.placing.is_none()
            && let Some(result) = self.manipulate(event)
        {
            return result;
        }
        match *event {
            InputEvent::PointerDown {
                x,
                y,
                button,
                modifiers,
            } => {
                let clickable = button == PointerButton::Primary && !modifiers.shift;
                self.pointer.press = clickable.then_some((x, y));
            }
            InputEvent::PointerMove { x, y, .. }
                if self.pointer.buttons == 0 && self.placing.is_none() =>
            {
                self.hover_at(x, y);
            }
            _ => {}
        }
        self.navigate(event)?;
        if let InputEvent::PointerUp {
            button: PointerButton::Primary,
        } = event
        {
            let press = self.pointer.press.take();
            if let (Some((x0, y0)), Some((x, y))) = (press, self.pointer.at)
                && (x - x0).hypot(y - y0) <= CLICK_SLOP
            {
                if self.placing.is_some() {
                    self.insert_at(x, y)?;
                } else {
                    let ghosts = self.view.mode == ViewMode::Inspect;
                    let hit = self.engine.pick_entity(x, y, ghosts);
                    self.select(hit);
                }
            }
        }
        // The pointer, or the camera under it, moved: follow with the placement preview.
        if self.placing.is_some() && self.pointer.buttons == 0 {
            self.update_placement();
        }
        Ok(())
    }

    fn track_pointer(&mut self, event: &InputEvent) {
        let p = &mut self.pointer;
        match *event {
            InputEvent::PointerDown {
                x,
                y,
                button,
                modifiers,
            } => {
                p.buttons |= bit(button);
                p.at = Some((x, y));
                p.alt = modifiers.alt;
            }
            InputEvent::PointerMove { x, y, modifiers } => {
                p.at = Some((x, y));
                p.alt = modifiers.alt;
            }
            InputEvent::PointerUp { button } => p.buttons &= !bit(button),
            InputEvent::Blur => {
                p.buttons = 0;
                p.press = None;
            }
            _ => {}
        }
    }

    /// The pointer left the viewport: clear hover highlighting.
    pub fn pointer_left(&mut self) {
        self.set_hover(None, None);
        self.pointer.at = None;
        if self.placing.is_some() {
            self.update_placement();
        }
        if self.handle_hover.take().is_some() {
            self.outbox.changes.cursor = true;
            self.engine.request_redraw();
        }
    }

    /// Advance continuous motion (held navigation keys) and playback by `dt` seconds.
    pub fn tick(&mut self, dt: f64) -> Result<(), EngineError> {
        if self.engine.wants_ticks() {
            self.navigate(&InputEvent::Tick { dt })?;
            if self.placing.is_some() {
                self.update_placement();
            }
        }
        if self.playback.playing {
            let Some((_, end)) = self.schedule_range() else {
                return self.set_playing(false);
            };
            if dt.is_finite() && dt > 0.0 {
                let advance = dt * self.playback.rate + self.playback.carry;
                let whole = advance.floor();
                self.playback.carry = advance - whole;
                let now = self.engine.time();
                let t = Timestamp(now.0.saturating_add(whole as i64).min(end.0));
                if t != now {
                    self.dispatch(&Command::SetTime { time: t })?;
                }
            }
            if self.engine.time() >= end {
                self.set_playing(false)?;
            }
        }
        Ok(())
    }

    /// True while something animates (held navigation keys, playback): call [`Session::tick`]
    /// every frame.
    pub fn wants_ticks(&self) -> bool {
        self.engine.wants_ticks() || self.playback.playing
    }

    // ------------------------------------------------------------------ selection & tools

    pub fn selection(&self) -> Option<EntityId> {
        self.selection
    }

    /// Select an entity (or clear with `None`): it is highlighted, gets the gizmo, and becomes
    /// the orbit pivot. Unknown ids clear the selection.
    pub fn select(&mut self, id: Option<EntityId>) {
        let id = id.filter(|id| self.engine.scene().get(*id).is_some());
        if id == self.selection {
            return;
        }
        self.finish_drag();
        self.nudging = None;
        self.set_selection(id);
        let center = id
            .and_then(|id| self.engine.scene().get(id))
            .map(|e| e.world_bounds().center());
        if let Some(point) = center {
            // A finite entity center is always a valid pivot.
            let _ = self.dispatch(&Command::Camera {
                command: CameraCommand::SetPivot { point },
            });
        }
    }

    /// The selected group, if any. Selecting a group clears the entity selection and the
    /// other way around.
    pub fn selected_group(&self) -> Option<GroupId> {
        self.group
    }

    /// Select a group (or clear with `None`): the box around everything in it (nested groups
    /// included) is drawn over the scene, and its center becomes the orbit pivot.
    pub fn select_group(&mut self, group: Option<GroupId>) {
        let group = group.filter(|g| self.engine.scene().group(*g).is_some());
        if group == self.group {
            return;
        }
        if group.is_some() && self.selection.is_some() {
            self.finish_drag();
            self.set_selection(None);
        }
        self.group = group;
        self.hull = None;
        self.outbox.changes.selection = true;
        self.engine.request_redraw();
        if let Some(bounds) = group.and_then(|g| self.group_bounds(g)) {
            let _ = self.dispatch(&Command::Camera {
                command: CameraCommand::SetPivot {
                    point: bounds.center(),
                },
            });
        }
    }

    /// The blueprint sheet of a group (plan, elevations, schedule), with the selection
    /// highlighted.
    pub fn blueprint(&self, group: GroupId) -> Option<blueprint::Sheet> {
        blueprint::sheet(&self.engine, group, self.selection)
    }

    // ------------------------------------------------------------------ visibility

    /// Hide or show entities (not drawn, picked or framed; the model is unchanged). Hiding the
    /// selection deselects it.
    pub fn set_hidden(&mut self, ids: &[EntityId], hidden: bool) -> Result<(), EngineError> {
        self.dispatch_view(&Command::SetHidden {
            ids: ids.to_vec(),
            hidden,
        })
    }

    pub fn toggle_hidden(&mut self, id: EntityId) -> Result<(), EngineError> {
        let hidden = self.engine.is_hidden(id);
        self.set_hidden(&[id], !hidden)
    }

    pub fn show_all(&mut self) -> Result<(), EngineError> {
        self.dispatch_view(&Command::ShowAll)
    }

    /// Whether a group's entities (nested groups included) are all shown, all hidden, or mixed.
    pub fn group_visibility(&self, group: GroupId) -> Visibility {
        let mut members = self.engine.scene().members(group).peekable();
        if members.peek().is_none() {
            return Visibility::Shown;
        }
        let (mut shown, mut hidden) = (false, false);
        for e in members {
            if self.engine.is_hidden(e.id) {
                hidden = true;
            } else {
                shown = true;
            }
        }
        match (shown, hidden) {
            (true, true) => Visibility::Mixed,
            (false, true) => Visibility::Hidden,
            _ => Visibility::Shown,
        }
    }

    /// Hide or show everything in a group.
    pub fn set_group_hidden(&mut self, group: GroupId, hidden: bool) -> Result<(), EngineError> {
        let ids: Vec<EntityId> = self.engine.scene().members(group).map(|e| e.id).collect();
        self.set_hidden(&ids, hidden)
    }

    /// Hide a shown group, show a (partly) hidden one.
    pub fn toggle_group_hidden(&mut self, group: GroupId) -> Result<(), EngineError> {
        let hide = self.group_visibility(group) == Visibility::Shown;
        self.set_group_hidden(group, hide)
    }

    /// View commands (visibility) are not edits: they keep the undo history.
    fn dispatch_view(&mut self, command: &Command) -> Result<(), EngineError> {
        self.apply(command).map(drop)
    }

    /// Bounds of everything in a group.
    pub fn group_bounds(&self, group: GroupId) -> Option<basil_core::Aabb> {
        let mut members = self.engine.scene().members(group);
        let first = members.next()?.world_bounds();
        Some(members.fold(first, |b, e| b.union(&e.world_bounds())))
    }

    /// The box drawn around the selected group: its members' bounds, padded slightly so it
    /// reads as a container rather than sitting on their faces.
    pub fn group_box(&self) -> Option<basil_core::Hull> {
        let b = self.group_bounds(self.group?)?;
        let pad = (b.size().length() * 0.01).clamp(0.05, 0.5);
        Some(basil_core::Hull::cuboid(&basil_core::Aabb::new(
            b.min - basil_core::Vec3::splat(pad),
            b.max + basil_core::Vec3::splat(pad),
        )))
    }

    fn set_selection(&mut self, id: Option<EntityId>) {
        if id.is_some() && self.group.take().is_some() {
            self.hull = None;
        }
        self.selection = id;
        self.view.highlight = id;
        self.handle_hover = None;
        self.outbox.changes.selection = true;
        self.outbox.changes.cursor = true;
        self.engine.request_redraw();
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    pub fn set_tool(&mut self, tool: Tool) {
        if tool == self.tool {
            return;
        }
        self.finish_drag();
        self.tool = tool;
        self.handle_hover = None;
        self.outbox.changes.tool = true;
        self.outbox.changes.cursor = true;
        self.engine.request_redraw();
    }

    /// True while a gizmo drag is in progress.
    pub fn is_editing(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cursor(&self) -> Cursor {
        if self.placing.is_some() {
            Cursor::Place
        } else if self.drag.is_some() {
            Cursor::Dragging
        } else if self.handle_hover.is_some() {
            Cursor::Handle
        } else {
            Cursor::Default
        }
    }

    /// The gizmo on the selection, sized for the current camera.
    pub fn gizmo(&self) -> Option<Manipulator> {
        let pose = self.engine.scene().get(self.selection?)?.pose();
        Some(Manipulator::new(
            self.tool,
            pose,
            &self.engine.observe(),
            &self.engine.viewport(),
        ))
    }

    /// Route pointer input to the gizmo. `Some` if the event was consumed (so the camera doesn't
    /// also orbit, and the press doesn't select).
    fn manipulate(&mut self, event: &InputEvent) -> Option<Result<(), EngineError>> {
        let gizmo = self.gizmo()?;
        let (obs, vp) = (self.engine.observe(), self.engine.viewport());
        match *event {
            InputEvent::PointerDown {
                x,
                y,
                button: PointerButton::Primary,
                ..
            } if self.drag.is_none() => {
                let handle = gizmo.hit_test(&obs, &vp, x, y)?;
                self.drag = Some(Drag {
                    handle,
                    gizmo,
                    from: (x, y),
                    before: gizmo.pose,
                });
                self.handle_hover = Some(handle);
                self.pointer.press = None;
                self.outbox.changes.cursor = true;
                self.engine.request_redraw();
                Some(Ok(()))
            }
            InputEvent::PointerMove { x, y, modifiers } => match self.drag {
                Some(d) => {
                    let id = self.selection?;
                    // Snapping is on unless Alt is held: moves click onto other elements' snap
                    // points (else the 0.1 m grid); rotations and sizes round to their steps.
                    let snapping = !modifiers.alt;
                    let (pose, snap) = match d.gizmo.tool {
                        Tool::Move if snapping && d.gizmo.freedom(d.handle).is_some() => {
                            let raw = d.gizmo.drag(d.handle, &obs, &vp, d.from, (x, y), false);
                            let targets = self.snap_targets(Some(id));
                            snap::snap_move(&d.gizmo, d.handle, raw, &targets, &obs, &vp)
                        }
                        // Stretching: the dragged face clicks flush onto other elements.
                        Tool::Scale if snapping => {
                            let raw = d.gizmo.drag(d.handle, &obs, &vp, d.from, (x, y), false);
                            let targets = self.snap_targets(Some(id));
                            snap::snap_stretch(&d.gizmo, d.handle, raw, &targets, &obs, &vp)
                        }
                        _ => (
                            d.gizmo.drag(d.handle, &obs, &vp, d.from, (x, y), snapping),
                            None,
                        ),
                    };
                    self.set_snap(snap);
                    Some(self.apply(&Command::SetPose { id, pose }).map(drop))
                }
                None => {
                    let handle = gizmo.hit_test(&obs, &vp, x, y);
                    if std::mem::replace(&mut self.handle_hover, handle) != handle {
                        self.outbox.changes.cursor = true;
                        self.engine.request_redraw();
                    }
                    None
                }
            },
            InputEvent::PointerUp {
                button: PointerButton::Primary,
            } if self.drag.is_some() => {
                self.finish_drag();
                Some(Ok(()))
            }
            InputEvent::Blur if self.drag.is_some() => {
                self.finish_drag();
                None
            }
            _ => None,
        }
    }

    /// End a gizmo drag, recording it for undo if it changed the entity.
    fn finish_drag(&mut self) {
        let Some(d) = self.drag.take() else {
            return;
        };
        self.set_snap(None);
        self.outbox.changes.cursor = true;
        self.engine.request_redraw();
        let Some(id) = self.selection else {
            return;
        };
        let Some(after) = self.engine.scene().get(id).map(Entity::pose) else {
            return;
        };
        if after == d.before {
            return;
        }
        let edit = Edit {
            id,
            before: d.before,
            after,
        };
        let name = self
            .engine
            .scene()
            .get(id)
            .map_or(String::new(), |e| e.name.clone());
        self.record(Change {
            label: format!("{} {name}", self.tool.label()),
            undo: vec![Command::SetPose { id, pose: d.before }],
            redo: vec![Command::SetPose { id, pose: after }],
        });
        self.outbox.edits.push(edit);
    }

    // ------------------------------------------------------------------ editing & history

    fn record(&mut self, change: Change) {
        self.nudging = None;
        self.history.undo.push(change);
        self.history.redo.clear();
        self.outbox.changes.history = true;
    }

    /// Apply `commands` as one undoable step (shown as "Undo `label`"). All or nothing: if a
    /// command is rejected, the ones before it are reverted and the error is returned.
    pub fn edit(&mut self, label: &str, commands: &[Command]) -> Result<(), EngineError> {
        self.finish_drag();
        let before = self.engine.scene().clone();
        let mut result = Ok(());
        for c in commands {
            if let Err(e) = self.apply(c) {
                result = Err(e);
                break;
            }
        }
        let change = Change::between(label, &before, self.engine.scene());
        match (result, change) {
            (Err(e), Some(change)) => {
                for c in &change.undo {
                    self.apply(c)?;
                }
                Err(e)
            }
            (Err(e), None) => Err(e),
            (Ok(()), Some(change)) => {
                self.record(change);
                Ok(())
            }
            (Ok(()), None) => Ok(()),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    /// What undo would revert, for example `"Edit material"`.
    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo.last().map(|c| c.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo.last().map(|c| c.label.as_str())
    }

    /// Revert the last step. Returns false if there was nothing to undo.
    pub fn undo(&mut self) -> Result<bool, EngineError> {
        self.finish_drag();
        self.nudging = None;
        let Some(change) = self.history.undo.pop() else {
            return Ok(false);
        };
        self.outbox.changes.history = true;
        for c in &change.undo {
            self.apply(c)?;
        }
        self.history.redo.push(change);
        Ok(true)
    }

    /// Re-apply the last undone step. Returns false if there was nothing to redo.
    pub fn redo(&mut self) -> Result<bool, EngineError> {
        self.finish_drag();
        self.nudging = None;
        let Some(change) = self.history.redo.pop() else {
            return Ok(false);
        };
        self.outbox.changes.history = true;
        for c in &change.redo {
            self.apply(c)?;
        }
        self.history.undo.push(change);
        Ok(true)
    }

    /// Change an entity's details (name, dates, properties). Undoable.
    pub fn update_entity(&mut self, id: EntityId, patch: EntityPatch) -> Result<(), EngineError> {
        // The first two property keys tell none, exactly one, or more.
        let mut keys = patch.properties.keys();
        let label = match (&patch.name, &patch.lifespan, keys.next(), keys.next()) {
            (Some(_), None, None, _) => "Rename".to_string(),
            (None, Some(_), None, _) => "Reschedule".to_string(),
            (None, None, Some(key), None) => {
                format!("Edit {}", describe::label(key).to_lowercase())
            }
            _ => "Edit details".to_string(),
        };
        self.edit(&label, &[Command::UpdateEntity { id, patch }])
    }

    /// Move an entity's install date, keeping its duration (a removal date moves with it).
    /// Links still apply: successors are pushed later, and a date earlier than predecessors
    /// allow is pushed back. Undoable.
    pub fn set_install_date(&mut self, id: EntityId, start: Timestamp) -> Result<(), EngineError> {
        let e = self
            .engine
            .scene()
            .get(id)
            .ok_or(EngineError::UnknownEntity { id })?;
        let old = e.lifespan;
        let end = match (old.start, old.end) {
            (Some(s), Some(end)) => Some(Timestamp(end.0 + (start.0 - s.0))),
            (None, Some(end)) if end > start => Some(end),
            (None, Some(_)) | (_, None) => None,
        };
        self.edit(
            "Reschedule",
            &[Command::UpdateEntity {
                id,
                patch: EntityPatch {
                    lifespan: Some(Lifespan {
                        start: Some(start),
                        end,
                    }),
                    ..EntityPatch::default()
                },
            }],
        )
    }

    /// Install logic: `to` installs after `from` (the next day at the earliest). Undoable;
    /// rejected if it would close a loop.
    pub fn link(&mut self, from: EntityId, to: EntityId) -> Result<(), EngineError> {
        self.edit(
            "Link",
            &[Command::Link {
                from,
                to,
                lag: None,
            }],
        )
    }

    /// Change a link's lag (seconds). Undoable.
    pub fn set_lag(&mut self, from: EntityId, to: EntityId, lag: i64) -> Result<(), EngineError> {
        self.edit(
            "Change lag",
            &[Command::Link {
                from,
                to,
                lag: Some(lag),
            }],
        )
    }

    pub fn unlink(&mut self, from: EntityId, to: EntityId) -> Result<(), EngineError> {
        self.edit("Unlink", &[Command::Unlink { from, to }])
    }

    /// Create an empty group (inside `parent`, or at the top level). Undoable.
    pub fn create_group(
        &mut self,
        name: &str,
        parent: Option<GroupId>,
    ) -> Result<GroupId, EngineError> {
        let id = GroupId(
            self.engine
                .scene()
                .groups()
                .iter()
                .map(|g| g.id.0 + 1)
                .max()
                .unwrap_or(1),
        );
        self.edit(
            "New group",
            &[Command::UpsertGroups {
                groups: vec![Group {
                    id,
                    name: name.into(),
                    parent,
                }],
            }],
        )?;
        Ok(id)
    }

    pub fn rename_group(&mut self, id: GroupId, name: &str) -> Result<(), EngineError> {
        let g = self.group(id)?;
        self.edit(
            "Rename group",
            &[Command::UpsertGroups {
                groups: vec![Group {
                    name: name.into(),
                    ..g
                }],
            }],
        )
    }

    /// Nest a group inside another (or move it to the top level). Rejected if `parent` is
    /// inside `id`.
    pub fn move_group(&mut self, id: GroupId, parent: Option<GroupId>) -> Result<(), EngineError> {
        let g = self.group(id)?;
        self.edit(
            "Move group",
            &[Command::UpsertGroups {
                groups: vec![Group { parent, ..g }],
            }],
        )
    }

    /// Delete a group; its contents move up a level. Undoable.
    pub fn delete_group(&mut self, id: GroupId) -> Result<(), EngineError> {
        self.edit("Delete group", &[Command::RemoveGroups { ids: vec![id] }])
    }

    /// Move entities into a group (`None`: ungrouped). Undoable.
    pub fn move_to_group(
        &mut self,
        ids: &[EntityId],
        group: Option<GroupId>,
    ) -> Result<(), EngineError> {
        self.edit(
            "Move to group",
            &[Command::SetGroup {
                ids: ids.to_vec(),
                group,
            }],
        )
    }

    fn group(&self, id: GroupId) -> Result<Group, EngineError> {
        self.engine
            .scene()
            .group(id)
            .cloned()
            .ok_or_else(|| EngineError::InvalidEdit {
                reason: format!("no group with id {}", id.0),
            })
    }

    // ------------------------------------------------------------------ 4D playback

    /// The schedule playback runs over: set explicitly, or else from the earliest to the latest
    /// lifespan boundary in the scene.
    pub fn schedule_range(&self) -> Option<(Timestamp, Timestamp)> {
        self.playback.range.or_else(|| {
            let entities = self.engine.scene().entities();
            let start = entities.iter().filter_map(|e| e.lifespan.start).min()?;
            let end = entities
                .iter()
                .flat_map(|e| [e.lifespan.start, e.lifespan.end])
                .flatten()
                .max()?;
            (end > start).then_some((start, end))
        })
    }

    pub fn set_schedule_range(&mut self, range: Option<(Timestamp, Timestamp)>) {
        self.playback.range = range.filter(|(s, e)| e > s);
    }

    pub fn playback_rate(&self) -> f64 {
        self.playback.rate
    }

    /// Schedule seconds per real second (default [`DEFAULT_PLAYBACK_RATE`]).
    pub fn set_playback_rate(&mut self, rate: f64) {
        if rate.is_finite() && rate > 0.0 {
            self.playback.rate = rate;
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playback.playing
    }

    /// Start or stop playback. Starting at (or past) the end of the schedule rewinds first.
    pub fn set_playing(&mut self, playing: bool) -> Result<(), EngineError> {
        if playing == self.playback.playing {
            return Ok(());
        }
        if playing {
            let Some((start, end)) = self.schedule_range() else {
                return Ok(());
            };
            if self.engine.time() >= end {
                self.dispatch(&Command::SetTime { time: start })?;
            }
            self.playback.carry = 0.0;
        }
        self.playback.playing = playing;
        self.outbox.changes.playback = true;
        Ok(())
    }

    // ------------------------------------------------------------------ view

    pub fn view(&self) -> &FrameOptions {
        &self.view
    }

    pub fn view_mode(&self) -> ViewMode {
        self.view.mode
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        if mode == self.view.mode {
            return;
        }
        self.view.mode = mode;
        // Ghosts are only hoverable in inspect mode.
        if mode != ViewMode::Inspect
            && let Some(id) = self.view.hover
            && !self
                .engine
                .scene()
                .get(id)
                .is_some_and(|e| e.lifespan.contains(self.engine.time()))
        {
            self.set_hover(None, None);
        }
        self.view_changed();
    }

    pub fn color_by(&self) -> Option<&ColorBy> {
        self.view.color_by.as_ref()
    }

    /// Wireframe face coloring by an entity property (`None` = plain wireframe).
    pub fn set_color_by(&mut self, color_by: Option<ColorBy>) {
        if color_by == self.view.color_by {
            return;
        }
        self.view.color_by = color_by;
        self.view_changed();
    }

    /// Toggle between coloring by building system and element colors (any view mode).
    pub fn toggle_system_colors(&mut self) {
        let next = if self.coloring() == Some(Coloring::Systems) {
            Coloring::Element
        } else {
            Coloring::Systems
        };
        self.set_coloring(next);
    }

    /// How elements are colored now (`None` for a custom palette set with
    /// [`Session::set_color_by`]).
    pub fn coloring(&self) -> Option<Coloring> {
        match self.view.color_by.as_ref().map(|c| c.key.as_str()) {
            None => Some(Coloring::Element),
            Some(props::SYSTEM) => Some(Coloring::Systems),
            Some(ColorBy::STATUS) => Some(Coloring::Status),
            Some(_) => None,
        }
    }

    /// Color elements by system, by install status, or by their own colors, in every mode.
    pub fn set_coloring(&mut self, coloring: Coloring) {
        self.set_color_by(match coloring {
            Coloring::Element => None,
            Coloring::Systems => Some(ColorBy::from_systems(self.engine.scene().systems())),
            Coloring::Status => Some(ColorBy::status()),
        });
    }

    pub fn show_grid(&self) -> bool {
        self.view.show_grid
    }

    pub fn set_show_grid(&mut self, show: bool) {
        if show != self.view.show_grid {
            self.view.show_grid = show;
            self.view_changed();
        }
    }

    /// Background color, sRGB components in 0..1.
    pub fn set_background(&mut self, rgb: [f32; 3]) {
        if rgb != self.view.background {
            self.view.background = rgb;
            self.view_changed();
        }
    }

    fn view_changed(&mut self) {
        self.outbox.changes.view = true;
        self.engine.request_redraw();
    }

    /// The entity under the pointer, tinted in 3D.
    pub fn hover(&self) -> Option<EntityId> {
        self.view.hover
    }

    /// Where the pointer is over the hovered entity (viewport CSS px), for tooltips.
    pub fn hover_point(&self) -> Option<(f64, f64)> {
        self.hover_point
    }

    /// Tint an entity as hovered (or nothing). Pointer hover sets this too.
    pub fn set_hover_entity(&mut self, id: Option<EntityId>) {
        self.set_hover(id, None);
    }

    /// Hover works in every view mode; inspect mode also reaches entities that don't exist at
    /// the current time (it draws them, faintly).
    fn hover_at(&mut self, x: f64, y: f64) {
        let ghosts = self.view.mode == ViewMode::Inspect;
        let id = self.engine.pick_entity(x, y, ghosts);
        self.set_hover(id, Some((x, y)));
    }

    fn set_hover(&mut self, id: Option<EntityId>, at: Option<(f64, f64)>) {
        let at = id.and(at);
        if id != self.view.hover {
            self.engine.request_redraw();
            self.outbox.changes.hover = true;
        } else if at != self.hover_point {
            self.outbox.changes.hover = true;
        }
        self.view.hover = id;
        self.hover_point = at;
    }

    // ------------------------------------------------------------------ dimensions

    /// The entity whose dimensions are shown: the selection while it is being dragged (so they
    /// update live), otherwise the hovered entity.
    pub fn dimension_target(&self) -> Option<EntityId> {
        if self.drag.is_some() {
            self.selection
        } else {
            self.view.hover
        }
    }

    /// Width, depth and height of the [dimension target](Session::dimension_target), placed for
    /// the current camera.
    pub fn dimensions(&self) -> Vec<Dimension> {
        let Some(e) = self
            .dimension_target()
            .and_then(|id| self.engine.scene().get(id))
        else {
            return vec![];
        };
        annotate::dimensions(e, &self.engine.observe(), &self.engine.viewport())
    }

    /// The dimension texts and where to draw them (viewport logical px). Hosts draw these over
    /// the viewport after each frame; the lines themselves are part of the frame.
    pub fn dimension_labels(&self) -> Vec<DimensionLabel> {
        let (obs, vp) = (self.engine.observe(), self.engine.viewport());
        self.dimensions()
            .iter()
            .filter_map(|d| d.screen_label(&obs, &vp))
            .collect()
    }

    /// Screen-space box `[min_x, min_y, max_x, max_y]` (viewport px) around the hovered element
    /// and its dimension strings, so hosts can place a details card beside them, not on top.
    pub fn hover_extent(&self) -> Option<[f64; 4]> {
        let e = self.engine.scene().get(self.view.hover?)?;
        let (obs, vp) = (self.engine.observe(), self.engine.viewport());
        let mut points: Vec<(f64, f64)> = e
            .world_corners()
            .iter()
            .filter_map(|c| obs.project_to_screen(*c, &vp))
            .collect();
        for d in self.dimensions() {
            for stroke in d.strokes() {
                points.extend(obs.project_to_screen(stroke.a, &vp));
                points.extend(obs.project_to_screen(stroke.b, &vp));
            }
        }
        // Label text extends around its anchor.
        for l in self.dimension_labels() {
            let half = 4.0 * l.text.chars().count() as f64 + 6.0;
            points.extend([(l.x - half, l.y - half), (l.x + half, l.y + half)]);
        }
        let first = *points.first()?;
        Some(points.iter().fold(
            [first.0, first.1, first.0, first.1],
            |[x0, y0, x1, y1], &(x, y)| [x0.min(x), y0.min(y), x1.max(x), y1.max(y)],
        ))
    }

    // ------------------------------------------------------------------ actions

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
    }

    /// The action bound to a key press. Hosts call this for keys pressed anywhere in the app
    /// (except text fields) and [`perform`](Session::perform) the result.
    pub fn key_action(&self, code: &str, modifiers: Modifiers, repeat: bool) -> Option<Action> {
        self.keymap.lookup(code, modifiers, repeat)
    }

    pub fn perform(&mut self, action: &Action) -> Result<(), EngineError> {
        match action {
            Action::TogglePlayback => self.set_playing(!self.playback.playing)?,
            Action::NextViewMode => self.set_view_mode(self.view.mode.next()),
            Action::PreviousViewMode => self.set_view_mode(self.view.mode.prev()),
            Action::SetViewMode { mode } => self.set_view_mode(*mode),
            Action::ToggleSystemColors => self.toggle_system_colors(),
            Action::SetColoring { coloring } => self.set_coloring(*coloring),
            Action::ToggleGrid => self.set_show_grid(!self.view.show_grid),
            Action::NextTool => {
                if self.selection.is_some() {
                    self.set_tool(self.tool.next());
                }
            }
            Action::SetTool { tool } => self.set_tool(*tool),
            Action::ClearSelection => {
                if self.placing.is_some() {
                    self.cancel_insert();
                } else {
                    self.select(None);
                    self.select_group(None);
                }
            }
            Action::Insert => {
                if self.placing.is_some() {
                    self.cancel_insert();
                } else {
                    self.begin_insert();
                }
            }
            Action::InsertAsset { asset } => {
                if !self.begin_insert_asset(asset) {
                    return Err(EngineError::InvalidEdit {
                        reason: format!("no asset called {asset:?} in the catalog"),
                    });
                }
            }
            Action::Nudge { direction, large } => self.nudge(*direction, *large)?,
            Action::DeleteSelection => self.delete_selection()?,
            Action::DuplicateSelection => drop(self.duplicate_selection()?),
            Action::Undo => drop(self.undo()?),
            Action::Redo => drop(self.redo()?),
            Action::FrameAll => drop(self.dispatch(&Command::FrameAll)?),
            Action::HideSelection => match (self.selection, self.group) {
                (Some(id), _) => self.set_hidden(&[id], true)?,
                (None, Some(g)) => self.set_group_hidden(g, true)?,
                (None, None) => {}
            },
            Action::ShowAll => self.show_all()?,
            Action::FrameSelection => {
                let bounds = match (self.selection, self.group) {
                    (Some(id), _) => self.engine.scene().get(id).map(Entity::world_bounds),
                    (None, Some(g)) => self.group_bounds(g),
                    (None, None) => None,
                };
                if let Some(bounds) = bounds {
                    self.dispatch(&Command::Camera {
                        command: CameraCommand::Frame { bounds },
                    })?;
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ output

    /// Everything that happened since the last call: engine events, finished edits, and which
    /// session state changed.
    pub fn take_outbox(&mut self) -> Outbox {
        std::mem::take(&mut self.outbox)
    }

    pub fn needs_redraw(&self) -> bool {
        self.engine.needs_redraw()
    }

    pub fn request_redraw(&mut self) {
        self.engine.request_redraw();
    }

    pub fn mark_drawn(&mut self) {
        self.engine.mark_drawn();
    }

    /// What to draw now, including the gizmo, dimension lines, and the selected group's box.
    pub fn frame(&mut self) -> FrameData {
        if self.group.is_some() && self.hull.is_none() {
            self.hull = self.group_box();
        }
        self.view.hull = self
            .group
            .and(self.hull.clone())
            .map(|hull| basil_render::HullOverlay {
                hull,
                color: basil_render::GROUP_COLOR,
            });
        self.view.sketch = self.sketch();
        self.view.annotations = self
            .dimensions()
            .iter()
            .flat_map(Dimension::strokes)
            .collect();
        FrameData::from_engine(&self.engine, &self.view)
    }

    /// Flat overlay layers: placement preview, drag guide, gizmo, snap marker.
    fn sketch(&self) -> Vec<Vec<FlatTri>> {
        let (obs, vp) = (self.engine.observe(), self.engine.viewport());
        let mut layers = Vec::new();
        let layer = |layers: &mut Vec<Vec<FlatTri>>, f: &dyn Fn(&mut Sketch<'_>)| {
            let mut s = Sketch::new(&obs, &vp);
            f(&mut s);
            if !s.tris.is_empty() {
                layers.push(s.tris);
            }
        };
        if let Some(pose) = self.placing.and_then(|p| p.preview) {
            layer(&mut layers, &|s| preview_box(s, &pose));
        }
        if self.placing.is_none()
            && let Some(gizmo) = self.gizmo()
        {
            let mut pen = Inked::new(&obs, &vp);
            let focus = match (self.drag, self.handle_hover) {
                (Some(d), _) => Focus::Drag(d.handle),
                (None, Some(h)) => Focus::Hover(h),
                (None, None) => Focus::Idle,
            };
            // Dragging: where it started, the constraint, and what has been swept.
            if let Some(d) = self.drag {
                d.gizmo.sketch_drag(d.handle, &gizmo.pose, d.from, &mut pen);
            }
            gizmo.sketch(focus, &mut pen);
            layers.extend(pen.layers().into_iter().filter(|l| !l.is_empty()));
        }
        if let Some(snap) = self.snap {
            // A paper halo under the marker so it reads over any drawing.
            let paper = rgba(basil_render::PAPER_COLOR, 0.9);
            layer(&mut layers, &|s| snap_marker(s, &snap.target, paper, 4.5));
            layer(&mut layers, &|s| {
                snap_marker(s, &snap.target, rgba(SNAP_COLOR, 1.0), 2.0);
            });
        }
        layers
    }

    // ------------------------------------------------------------------ snapping

    /// Snap points of every element that exists now and is shown, except `exclude`.
    fn snap_targets(&self, exclude: Option<EntityId>) -> Vec<(EntityId, SnapPoint)> {
        let t = self.engine.time();
        self.engine
            .scene()
            .visible_at(t)
            .filter(|e| Some(e.id) != exclude && !self.engine.is_hidden(e.id))
            .flat_map(|e| {
                snap::snap_points(&e.pose())
                    .into_iter()
                    .map(move |p| (e.id, p))
            })
            .collect()
    }

    fn set_snap(&mut self, snap: Option<Snap>) {
        if snap != self.snap {
            self.snap = snap;
            self.outbox.changes.snap = true;
            self.engine.request_redraw();
        }
    }

    /// What the gizmo drag in progress has done so far, as text for a readout beside the
    /// pointer: "X +1.20 m" along an arrow, both axes for a plane square, "Z +30°" around a
    /// ring, "W +450 mm" for a stretched face (W, D, H: the element's own X, Y, Z sizes).
    pub fn gizmo_readout(&self) -> Option<GizmoReadout> {
        let d = self.drag?;
        let now = self.engine.scene().get(self.selection?)?.pose();
        let (x, y) = self.pointer.at?;
        let start = d.gizmo.pose;
        let moved = now.origin - start.origin;
        let along = |a: Axis| format!("{} {}", a.letter(), signed_length(moved[a.index()]));
        let (text, axis) = match (d.gizmo.tool, d.handle) {
            (Tool::Move, Handle::Axis(a)) => (along(a), Some(a)),
            (Tool::Move, Handle::Plane(n)) => {
                let (u, v) = n.others();
                let (u, v) = if u.index() < v.index() {
                    (u, v)
                } else {
                    (v, u)
                };
                (format!("{}  {}", along(u), along(v)), None)
            }
            (Tool::Move, Handle::Center) => (Axis::ALL.map(along).join("  "), None),
            (Tool::Rotate, Handle::Axis(a)) => {
                let deg = d.gizmo.rotation_delta(a, &now).to_degrees();
                let text = if (deg - deg.round()).abs() < 0.05 {
                    format!("{deg:+.0}°")
                } else {
                    format!("{deg:+.1}°")
                };
                (
                    format!("{} {}", a.letter(), text.replace('-', "\u{2212}")),
                    Some(a),
                )
            }
            (Tool::Scale, Handle::Face { axis, .. }) => {
                let i = axis.index();
                let grew = now.size[i] - start.size[i];
                (
                    format!("{} {}", ["W", "D", "H"][i], signed_length(grew)),
                    Some(axis),
                )
            }
            _ => return None,
        };
        Some(GizmoReadout {
            text,
            axis: axis.map(Axis::index),
            x,
            y,
        })
    }

    /// The object snap a drag or placement is using right now, if any.
    pub fn snap_indicator(&self) -> Option<SnapIndicator> {
        let snap = self.snap?;
        let (x, y) = self
            .engine
            .observe()
            .project_to_screen(snap.target.point, &self.engine.viewport())?;
        Some(SnapIndicator {
            kind: snap.target.kind,
            point: snap.target.point,
            x,
            y,
        })
    }

    // ------------------------------------------------------------------ nudge, insert, delete

    /// Move the selection one step with the keyboard: left/right and away/toward along the
    /// horizontal world axes closest to the view's, up/down along Z. Held keys make one undo step.
    pub fn nudge(&mut self, direction: NudgeDirection, large: bool) -> Result<(), EngineError> {
        let Some(id) = self.selection else {
            return Ok(());
        };
        let Some(e) = self.engine.scene().get(id) else {
            return Ok(());
        };
        let (before, label) = (e.pose(), format!("Move {}", e.name));
        let step = if large { NUDGE_LARGE } else { NUDGE_STEP };
        let after = Pose {
            origin: before.origin + self.nudge_direction(direction) * step,
            ..before
        };
        self.finish_drag();
        let continuing =
            self.nudging == Some(id) && self.history.undo.last().is_some_and(|c| c.label == label);
        self.apply(&Command::SetPose { id, pose: after })?;
        let redo = vec![Command::SetPose { id, pose: after }];
        match self.history.undo.last_mut() {
            Some(step) if continuing => step.redo = redo,
            _ => self.record(Change {
                label,
                undo: vec![Command::SetPose { id, pose: before }],
                redo,
            }),
        }
        self.nudging = Some(id);
        Ok(())
    }

    /// The world direction a nudge key moves in, for the current view.
    pub fn nudge_direction(&self, direction: NudgeDirection) -> basil_core::Vec3 {
        use basil_core::Vec3;
        let obs = self.engine.observe();
        let flat = |v: Vec3| Vec3::new(v.x, v.y, 0.0);
        let r = flat(obs.right);
        let right = if r.x.abs() >= r.y.abs() {
            Vec3::X * r.x.signum()
        } else {
            Vec3::Y * r.y.signum()
        };
        // "Away" is the other horizontal axis: into the screen, or up it when looking down.
        let other = if right.x == 0.0 { Vec3::X } else { Vec3::Y };
        let hint = flat(obs.forward) + flat(obs.up);
        let away = if hint.dot(other) >= 0.0 {
            other
        } else {
            -other
        };
        match direction {
            NudgeDirection::Left => -right,
            NudgeDirection::Right => right,
            NudgeDirection::Away => away,
            NudgeDirection::Toward => -away,
            NudgeDirection::Up => Vec3::Z,
            NudgeDirection::Down => -Vec3::Z,
        }
    }

    /// Start the Insert tool with the last asset chosen (a plain block at first): it follows
    /// the pointer until a click places it.
    pub fn begin_insert(&mut self) {
        if self.placing.is_none() {
            self.begin_insert_asset(self.last_asset.id);
        }
    }

    /// Start (or switch) the Insert tool to place a [`catalog`] asset. False if there's no
    /// asset with that id.
    pub fn begin_insert_asset(&mut self, id: &str) -> bool {
        let Some(asset) = catalog::asset_by_id(id) else {
            return false;
        };
        self.last_asset = asset;
        self.finish_drag();
        self.set_hover(None, None);
        self.handle_hover = None;
        self.placing = Some(Placement {
            asset,
            preview: None,
            host: None,
        });
        self.update_placement();
        self.outbox.changes.tool = true;
        self.outbox.changes.cursor = true;
        self.engine.request_redraw();
        true
    }

    /// The asset the Insert tool is placing.
    pub fn inserting_asset(&self) -> Option<&'static Asset> {
        self.placing.map(|p| p.asset)
    }

    pub fn cancel_insert(&mut self) {
        if self.placing.take().is_some() {
            self.set_snap(None);
            self.outbox.changes.tool = true;
            self.outbox.changes.cursor = true;
            self.engine.request_redraw();
        }
    }

    pub fn is_inserting(&self) -> bool {
        self.placing.is_some()
    }

    /// Where the Insert tool would put the new element now.
    pub fn placement(&self) -> Option<Pose> {
        self.placing?.preview
    }

    fn update_placement(&mut self) {
        let Some(mut p) = self.placing else {
            return;
        };
        let found = self
            .pointer
            .at
            .and_then(|(x, y)| self.placement_at(x, y, p.asset, !self.pointer.alt));
        let preview = found.map(|f| f.0);
        if preview != p.preview {
            self.engine.request_redraw();
        }
        p.preview = preview;
        p.host = found.and_then(|f| f.1);
        self.placing = Some(p);
        self.set_snap(found.and_then(|f| f.2));
    }

    /// Where a new `asset` goes for the pointer at (`x`, `y`): resting on the shown element
    /// under it (on whichever face), or on the ground. With `snapping`, it slides within that
    /// surface onto a nearby snap point, else onto the 0.1 m grid.
    fn placement_at(
        &self,
        x: f64,
        y: f64,
        asset: &Asset,
        snapping: bool,
    ) -> Option<(Pose, Option<EntityId>, Option<Snap>)> {
        let (size, rotation) = (asset.size(), asset.rotation());
        use basil_core::Vec3;
        let (obs, vp) = (self.engine.observe(), self.engine.viewport());
        let ray = obs.screen_ray(x, y, &vp);
        let (t, scene) = (self.engine.time(), self.engine.scene());
        let hit = scene
            .raycast_where(&ray, |e| {
                !self.engine.is_hidden(e.id) && e.lifespan.contains(t)
            })
            .and_then(|(id, d)| Some((scene.get(id)?, d)));
        let (point, normal, host) = match hit {
            Some((e, d)) => {
                let p = ray.at(d);
                (p, face_normal(&e.pose(), p), Some(e.id))
            }
            None => {
                // The ground plane, z = 0.
                if ray.dir.z.abs() < 1e-9 {
                    return None;
                }
                let d = -ray.origin.z / ray.dir.z;
                if d <= 0.0 {
                    return None;
                }
                (ray.at(d), Vec3::Z, None)
            }
        };
        // How far the (possibly leaning) box reaches out along the surface normal.
        let reach = (0..3)
            .map(|i| normal.dot(rotation * Vec3::AXES[i]).abs() * size[i] * 0.5)
            .sum::<f64>();
        let rest = |contact: Vec3| Pose {
            origin: contact + normal * reach,
            rotation,
            size,
        };
        let pose = rest(point);
        if !snapping {
            return Some((pose, host, None));
        }
        let targets = self.snap_targets(None);
        let sources = snap::snap_points(&pose);
        if let Some(s) = snap::find(&sources, &targets, Freedom::Plane(normal), &obs, &vp) {
            let snapped = Pose {
                origin: pose.origin + s.offset,
                ..pose
            };
            return Some((snapped, host, Some(s)));
        }
        let mut contact = point;
        for i in 0..3 {
            if normal[i].abs() < 1e-9 {
                contact[i] = (contact[i] / MOVE_SNAP).round() * MOVE_SNAP;
            }
        }
        Some((rest(contact), host, None))
    }

    /// Place the Insert tool's element for a click at (`x`, `y`). Returns its id, or `None`
    /// if there is nowhere to put it there (or the tool isn't active).
    pub fn insert_at(&mut self, x: f64, y: f64) -> Result<Option<EntityId>, EngineError> {
        let Some(p) = self.placing else {
            return Ok(None);
        };
        let Some((pose, host, _)) = self.placement_at(x, y, p.asset, !self.pointer.alt) else {
            return Ok(None);
        };
        self.insert(p.asset, pose, host).map(Some)
    }

    /// Add a new `asset` element with `pose` as one undoable step, select it and switch to the
    /// move tool. It's numbered after the asset ("Doorway 3"), installs on the current day, and
    /// joins the selected group, or else the group of `host` (what it was placed on).
    pub fn insert(
        &mut self,
        asset: &Asset,
        pose: Pose,
        host: Option<EntityId>,
    ) -> Result<EntityId, EngineError> {
        let scene = self.engine.scene();
        let id = EntityId(
            scene
                .entities()
                .iter()
                .map(|e| e.id.0 + 1)
                .max()
                .unwrap_or(1),
        );
        let name = (1..=scene.entities().len() + 1)
            .map(|n| format!("{} {n}", asset.name))
            .find(|n| !scene.entities().iter().any(|e| e.name == *n))
            .unwrap_or_default();
        let group = self
            .group
            .or_else(|| host.and_then(|h| scene.get(h)).and_then(|e| e.group));
        let now = self.engine.time().0;
        let mut e = asset.entity(id, &name, pose);
        e.group = group;
        e.lifespan = Lifespan {
            start: Some(Timestamp(now - now.rem_euclid(86_400))),
            end: None,
        };
        self.edit(
            &format!("Insert {name}"),
            &[Command::UpsertEntities { entities: vec![e] }],
        )?;
        self.cancel_insert();
        self.select(Some(id));
        self.set_tool(Tool::Move);
        Ok(id)
    }

    // ------------------------------------------------------------------ building systems

    pub fn systems(&self) -> &[System] {
        self.engine.scene().systems()
    }

    /// A color for a new system, well apart from the existing ones (golden-angle hues).
    pub fn suggest_system_color(&self) -> [f32; 3] {
        let hue = (self.systems().len() as f32 * 137.508 + 200.0) % 360.0;
        hsl(hue, 0.62, 0.52)
    }

    /// The name a new system would be stored under: an existing one with the same name
    /// (ignoring case) keeps its spelling.
    fn stored_name(&self, name: &str) -> String {
        let name = name.trim();
        self.engine
            .scene()
            .system(name)
            .map_or(name.to_string(), |s| s.name.clone())
    }

    /// Add a building system (undoable); an existing one with the same name, ignoring case, is
    /// recolored instead. Returns its name as stored.
    pub fn add_system(&mut self, name: &str, color: [f32; 3]) -> Result<String, EngineError> {
        let stored = self.stored_name(name);
        let systems = vec![System::new(name.trim(), color)];
        self.edit(
            &format!("Add system {stored}"),
            &[Command::UpsertSystems { systems }],
        )?;
        Ok(stored)
    }

    /// Recolor a building system (undoable).
    pub fn set_system_color(&mut self, name: &str, color: [f32; 3]) -> Result<(), EngineError> {
        let Some(system) = self.engine.scene().system(name).cloned() else {
            return Err(EngineError::InvalidEdit {
                reason: format!("no system called {name:?}"),
            });
        };
        let label = format!("Recolor {}", system.name);
        let systems = vec![System { color, ..system }];
        self.edit(&label, &[Command::UpsertSystems { systems }])
    }

    /// Set (or with `None`, clear) an element's building system (undoable).
    pub fn set_system(&mut self, id: EntityId, system: Option<&str>) -> Result<(), EngineError> {
        let value = system.map(|s| PropertyValue::text(s.trim()));
        let patch = EntityPatch {
            properties: [(props::SYSTEM.to_string(), value)].into(),
            ..EntityPatch::default()
        };
        self.edit("Edit system", &[Command::UpdateEntity { id, patch }])
    }

    /// Set an element's type ([`props::TYPE`]); [`Kind::Generic`] clears it.
    pub fn set_kind(&mut self, id: EntityId, kind: Kind) -> Result<(), EngineError> {
        let value = (kind != Kind::Generic).then(|| PropertyValue::text(kind.label()));
        let patch = EntityPatch {
            properties: [(props::TYPE.to_string(), value)].into(),
            ..EntityPatch::default()
        };
        self.edit("Edit type", &[Command::UpdateEntity { id, patch }])
    }

    /// Add a building system and put an element in it, as one undoable step. Returns the
    /// system's name as stored.
    pub fn add_system_for(
        &mut self,
        id: EntityId,
        name: &str,
        color: [f32; 3],
    ) -> Result<String, EngineError> {
        let stored = self.stored_name(name);
        let patch = EntityPatch {
            properties: [(
                props::SYSTEM.to_string(),
                Some(PropertyValue::text(stored.clone())),
            )]
            .into(),
            ..EntityPatch::default()
        };
        let commands = [
            Command::UpsertSystems {
                systems: vec![System::new(name.trim(), color)],
            },
            Command::UpdateEntity { id, patch },
        ];
        self.edit(&format!("Add system {stored}"), &commands)?;
        Ok(stored)
    }

    /// Copy the selected element (details, group, dates and install logic) and put the copy
    /// right beside it, flush along the view's right-hand axis; select the copy. Undoable.
    /// Copies are numbered ("Doorway 2"). Returns the copy's id.
    pub fn duplicate_selection(&mut self) -> Result<Option<EntityId>, EngineError> {
        let Some(source) = self
            .selection
            .and_then(|id| self.engine.scene().get(id))
            .cloned()
        else {
            return Ok(None);
        };
        let scene = self.engine.scene();
        let id = EntityId(
            scene
                .entities()
                .iter()
                .map(|e| e.id.0 + 1)
                .max()
                .unwrap_or(1),
        );
        // "Doorway 1" → "Doorway 2"; "Roof plant" → "Roof plant 2".
        let base = match source.name.rsplit_once(' ') {
            Some((b, n))
                if !b.is_empty() && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) =>
            {
                b
            }
            _ => source.name.as_str(),
        };
        let name = (2..=scene.entities().len() + 2)
            .map(|n| format!("{base} {n}"))
            .find(|n| !scene.entities().iter().any(|e| e.name == *n))
            .unwrap_or_default();
        let step = self.nudge_direction(NudgeDirection::Right);
        let b = source.world_bounds();
        let width = (b.max - b.min).dot(step.abs());
        let copy = Entity {
            id,
            name,
            origin: source.origin + step * width,
            ..source.clone()
        };
        self.edit(
            &format!("Duplicate {}", source.name),
            &[Command::UpsertEntities {
                entities: vec![copy],
            }],
        )?;
        self.select(Some(id));
        Ok(Some(id))
    }

    /// Delete the selected element (undoable).
    pub fn delete_selection(&mut self) -> Result<(), EngineError> {
        let Some(e) = self.selection.and_then(|id| self.engine.scene().get(id)) else {
            return Ok(());
        };
        let (id, label) = (e.id, format!("Delete {}", e.name));
        self.edit(&label, &[Command::RemoveEntities { ids: vec![id] }])
    }

    /// Resize an element, keeping its lowest point where it is (it stays resting on whatever
    /// it sits on). Undoable.
    pub fn set_size(&mut self, id: EntityId, size: basil_core::Vec3) -> Result<(), EngineError> {
        let Some(e) = self.engine.scene().get(id) else {
            return Err(EngineError::InvalidEntity { id });
        };
        if !(size.is_finite() && size.min_element() > 0.0) {
            return Err(EngineError::InvalidEntity { id });
        }
        let mut next = e.clone();
        next.set_pose(Pose { size, ..e.pose() });
        let lift = e.world_bounds().min.z - next.world_bounds().min.z;
        let pose = Pose {
            origin: next.origin + basil_core::Vec3::Z * lift,
            ..next.pose()
        };
        let label = format!("Resize {}", e.name);
        self.edit(&label, &[Command::SetPose { id, pose }])
    }
}

/// sRGB from hue (degrees), saturation and lightness (0..1).
fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [r + m, g + m, b + m].map(|v| v.clamp(0.0, 1.0))
}

/// The outward normal of the face of a box nearest to `p` (a point on its surface).
fn face_normal(pose: &Pose, p: basil_core::Vec3) -> basil_core::Vec3 {
    let local = pose.rotation.inverse() * (p - pose.origin);
    let h = (pose.size * 0.5).max(basil_core::Vec3::splat(1e-9));
    let r = local / h;
    let i = (0..3)
        .max_by(|&a, &b| r[a].abs().total_cmp(&r[b].abs()))
        .unwrap_or(2);
    let mut n = basil_core::Vec3::ZERO;
    n[i] = if r[i] < 0.0 { -1.0 } else { 1.0 };
    pose.rotation * n
}

/// A new element about to be placed: a light wash with crisp drafting edges.
fn preview_box(s: &mut Sketch<'_>, pose: &Pose) {
    use basil_core::Vec3;
    let h = pose.size * 0.5;
    let corner = |i: usize| {
        let sign = |bit: usize| if i & bit != 0 { 1.0 } else { -1.0 };
        pose.origin + pose.rotation * (Vec3::new(sign(1), sign(2), sign(4)) * h)
    };
    let c: Vec<Vec3> = (0..8).map(corner).collect();
    let ink = basil_render::ANNOTATION_COLOR;
    for q in [
        [0, 1, 3, 2],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [0, 2, 6, 4],
        [1, 3, 7, 5],
    ] {
        s.quad(q.map(|i| c[i]), rgba(ink, 0.12));
    }
    for (a, b) in [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ] {
        s.line(c[a], c[b], 1.6, rgba(ink, 0.95));
    }
}

/// CAD-style snap marker: a square on a corner, a triangle on a midpoint, a circle on a face
/// center.
fn snap_marker(s: &mut Sketch<'_>, target: &SnapPoint, color: [f32; 4], width: f64) {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
    let p = target.point;
    match target.kind {
        SnapKind::Corner => s.outline(p, 7.5, 4, FRAC_PI_4, width, color),
        SnapKind::Midpoint => s.outline(p, 8.5, 3, FRAC_PI_2, width, color),
        SnapKind::FaceCenter => s.outline(p, 6.5, 24, 0.0, width, color),
    }
}

#[cfg(test)]
mod tests;
