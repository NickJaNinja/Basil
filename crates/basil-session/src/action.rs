//! App actions as data, and the keymap that binds keys to them.
//!
//! Hosts decide *where* keys are listened for (the whole page, a focused window) and skip text
//! fields; the session decides what a key does. Plugins and scripts can perform the same actions
//! directly ([`Session::perform`](crate::Session::perform)).

use basil_core::{Modifiers, Tool};
use basil_render::ViewMode;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Something the user can do from a button, a menu, or a key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Action {
    /// Play or pause the 4D schedule (restarting from the beginning at the end).
    TogglePlayback,
    NextViewMode,
    PreviousViewMode,
    SetViewMode {
        mode: ViewMode,
    },
    /// Color by building system, or back to element colors (any view mode).
    ToggleSystemColors,
    /// How elements are colored, in every view mode.
    SetColoring {
        coloring: Coloring,
    },
    ToggleGrid,
    /// Move → Rotate → Scale (only with a selection).
    NextTool,
    SetTool {
        tool: Tool,
    },
    ClearSelection,
    /// Hide the selected element (or everything in the selected group).
    HideSelection,
    /// Show every hidden element.
    ShowAll,
    /// Start (or cancel) the Insert tool with the last asset chosen: click in the view to
    /// place it.
    Insert,
    /// Start the Insert tool with a catalog asset (`"doorway"`, `"strut"`, ...).
    InsertAsset {
        asset: String,
    },
    /// Move the selection one step (Shift: a large step).
    Nudge {
        direction: NudgeDirection,
        large: bool,
    },
    /// Delete the selected element.
    DeleteSelection,
    /// Copy the selected element beside itself (and select the copy).
    DuplicateSelection,
    /// Undo the last edit-tool drag.
    Undo,
    Redo,
    FrameAll,
    /// Fit the selected entity to the view.
    FrameSelection,
}

impl Action {
    /// Whether holding the key down repeats the action. Toggles don't.
    pub fn repeats(&self) -> bool {
        !matches!(
            self,
            Action::TogglePlayback
                | Action::Insert
                | Action::InsertAsset { .. }
                | Action::DeleteSelection
                | Action::DuplicateSelection
        )
    }
}

/// How elements are colored, independent of the view mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Coloring {
    /// Each mode's own: plain wireframe, each element's color, or its material.
    Element,
    /// By building system (the project's systems and colors).
    Systems,
    /// By install status at the current time: in place, installed this week, upcoming, removed.
    Status,
}

impl Coloring {
    pub const ALL: [Coloring; 3] = [Coloring::Element, Coloring::Systems, Coloring::Status];

    pub fn label(self) -> &'static str {
        match self {
            Coloring::Element => "Element",
            Coloring::Systems => "Systems",
            Coloring::Status => "Install status",
        }
    }

    /// Stable identifier (`"element"`, `"systems"`, `"status"`).
    pub fn id(self) -> &'static str {
        match self {
            Coloring::Element => "element",
            Coloring::Systems => "systems",
            Coloring::Status => "status",
        }
    }
}

/// Which way a nudge moves, relative to the view (see
/// [`Session::nudge_direction`](crate::Session::nudge_direction)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum NudgeDirection {
    Left,
    Right,
    /// Into the screen (up the screen when looking down).
    Away,
    Toward,
    Up,
    Down,
}

/// A key press: a DOM `KeyboardEvent.code` (`"KeyV"`, `"Digit1"`, `"Space"`, ...) plus
/// modifiers. Codes name physical keys, so bindings work on any keyboard layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct KeyChord {
    pub code: String,
    /// Ctrl on Windows and Linux, ⌘ on macOS (either is accepted).
    #[serde(default)]
    pub command: bool,
    /// `true`/`false` require Shift to be down/up; absent matches either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shift: Option<bool>,
}

impl KeyChord {
    pub fn key(code: &str) -> Self {
        KeyChord {
            code: code.into(),
            command: false,
            shift: None,
        }
    }

    #[must_use]
    pub fn shift(mut self, down: bool) -> Self {
        self.shift = Some(down);
        self
    }

    #[must_use]
    pub fn command(mut self) -> Self {
        self.command = true;
        self
    }

    pub fn matches(&self, code: &str, modifiers: Modifiers) -> bool {
        !modifiers.alt
            && self.code == code
            && self.command == (modifiers.ctrl || modifiers.meta)
            && self.shift.is_none_or(|s| s == modifiers.shift)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct KeyBinding {
    pub key: KeyChord,
    pub action: Action,
}

/// Key bindings for app actions. The first matching binding wins. Navigation keys (WASD, Q/E,
/// R/F, Z) are separate: they are camera input, configured in
/// [`InputBindings`](basil_core::InputBindings).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Keymap {
    pub bindings: Vec<KeyBinding>,
}

impl Default for Keymap {
    /// Space play/pause · V / Shift+V cycle view mode · 1–3 pick a mode · C color by system ·
    /// (Z, the display wheel, is the host's) ·
    /// G cycle edit tool · I insert · arrows / Page Up / Page Down nudge the selection (Shift:
    /// 1 m) · Delete or Backspace delete it · Ctrl/⌘+D duplicate it · Esc deselect · H hide the
    /// selection · Shift+H
    /// show all · Ctrl/⌘+Z undo · Ctrl/⌘+Shift+Z or Ctrl/⌘+Y redo.
    fn default() -> Self {
        let bind = |key: KeyChord, action: Action| KeyBinding { key, action };
        let k = KeyChord::key;
        let nudges = [
            ("ArrowLeft", NudgeDirection::Left),
            ("ArrowRight", NudgeDirection::Right),
            ("ArrowUp", NudgeDirection::Away),
            ("ArrowDown", NudgeDirection::Toward),
            ("PageUp", NudgeDirection::Up),
            ("PageDown", NudgeDirection::Down),
        ]
        .into_iter()
        .flat_map(|(code, direction)| {
            [false, true]
                .map(|large| bind(k(code).shift(large), Action::Nudge { direction, large }))
        });
        Keymap {
            bindings: vec![
                bind(k("Space"), Action::TogglePlayback),
                bind(k("KeyV").shift(false), Action::NextViewMode),
                bind(k("KeyV").shift(true), Action::PreviousViewMode),
                bind(
                    k("Digit1"),
                    Action::SetViewMode {
                        mode: ViewMode::Wireframe,
                    },
                ),
                bind(
                    k("Digit2"),
                    Action::SetViewMode {
                        mode: ViewMode::Inspect,
                    },
                ),
                bind(
                    k("Digit3"),
                    Action::SetViewMode {
                        mode: ViewMode::Render,
                    },
                ),
                bind(k("KeyC"), Action::ToggleSystemColors),
                bind(k("KeyG"), Action::NextTool),
                bind(k("Escape"), Action::ClearSelection),
                bind(k("KeyH").shift(false), Action::HideSelection),
                bind(k("KeyH").shift(true), Action::ShowAll),
                bind(k("KeyI"), Action::Insert),
                bind(k("Delete"), Action::DeleteSelection),
                bind(k("Backspace"), Action::DeleteSelection),
                bind(k("KeyD").command(), Action::DuplicateSelection),
                bind(k("KeyZ").command().shift(false), Action::Undo),
                bind(k("KeyZ").command().shift(true), Action::Redo),
                bind(k("KeyY").command(), Action::Redo),
            ]
            .into_iter()
            .chain(nudges)
            .collect(),
        }
    }
}

impl Keymap {
    /// The action bound to a key press, if any. `repeat` is true for auto-repeated key events
    /// (key held down); non-repeating actions ignore those.
    pub fn lookup(&self, code: &str, modifiers: Modifiers, repeat: bool) -> Option<Action> {
        self.bindings
            .iter()
            .find(|b| b.key.matches(code, modifiers))
            .map(|b| b.action.clone())
            .filter(|a| !repeat || a.repeats())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers {
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
    };

    fn with(f: impl FnOnce(&mut Modifiers)) -> Modifiers {
        let mut m = NONE;
        f(&mut m);
        m
    }

    #[test]
    fn default_bindings() {
        let k = Keymap::default();
        assert_eq!(k.lookup("Space", NONE, false), Some(Action::TogglePlayback));
        assert_eq!(k.lookup("KeyV", NONE, false), Some(Action::NextViewMode));
        assert_eq!(
            k.lookup("KeyV", with(|m| m.shift = true), false),
            Some(Action::PreviousViewMode)
        );
        assert_eq!(
            k.lookup("KeyZ", with(|m| m.meta = true), false),
            Some(Action::Undo)
        );
        assert_eq!(
            k.lookup("KeyZ", with(|m| m.ctrl = true), false),
            Some(Action::Undo)
        );
        assert_eq!(
            k.lookup(
                "KeyZ",
                with(|m| {
                    m.ctrl = true;
                    m.shift = true;
                }),
                false
            ),
            Some(Action::Redo)
        );
        assert_eq!(
            k.lookup("KeyY", with(|m| m.ctrl = true), false),
            Some(Action::Redo)
        );
        // Plain Z is camera navigation (frame all), not undo; Alt chords are left to the OS.
        assert_eq!(k.lookup("KeyZ", NONE, false), None);
        assert_eq!(k.lookup("KeyV", with(|m| m.alt = true), false), None);
        // Shift-agnostic bindings accept Shift.
        assert_eq!(
            k.lookup("KeyG", with(|m| m.shift = true), false),
            Some(Action::NextTool)
        );
    }

    #[test]
    fn toggles_do_not_repeat() {
        let k = Keymap::default();
        assert_eq!(k.lookup("Space", NONE, true), None);
        assert_eq!(k.lookup("KeyV", NONE, true), Some(Action::NextViewMode));
    }

    #[test]
    fn keymaps_are_data() {
        let k = Keymap::default();
        let json = serde_json::to_string(&k).unwrap();
        assert!(json.contains(
            r#"{"key":{"code":"Space","command":false},"action":{"type":"togglePlayback"}}"#
        ));
        assert_eq!(serde_json::from_str::<Keymap>(&json).unwrap(), k);
    }
}
