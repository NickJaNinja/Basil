//! `src/types.d.ts` holds the TypeScript declarations for every type that crosses the JS
//! boundary. It is generated from the Rust types (ts-rs) and compiled into the npm package's
//! `.d.ts`. This test fails if it is stale; `BASIL_BLESS=1` regenerates it.

#![cfg(not(target_arch = "wasm32"))]

use basil_core::camera::{CameraError, CameraLimits, CameraObservation};
use basil_core::input::{DragMode, KeyBindings};
use basil_core::manipulator::Edit;
use basil_core::*;
use basil_render::{ColorBy, ViewMode};
use basil_session::{Action, Coloring, KeyBinding, KeyChord, Keymap, NudgeDirection};
use ts_rs::{Config, TS};

fn render() -> String {
    let cfg = Config::default().with_large_int("number");
    let decls = [
        Aabb::decl(&cfg),
        Action::decl(&cfg),
        Appearance::decl(&cfg),
        CameraCommand::decl(&cfg),
        CameraError::decl(&cfg),
        CameraLimits::decl(&cfg),
        CameraObservation::decl(&cfg),
        ColorBy::decl(&cfg),
        Coloring::decl(&cfg),
        Command::decl(&cfg),
        DragMode::decl(&cfg),
        Edit::decl(&cfg),
        EngineError::decl(&cfg),
        Entity::decl(&cfg),
        EntityId::decl(&cfg),
        EntityPatch::decl(&cfg),
        Event::decl(&cfg),
        Geometry::decl(&cfg),
        Group::decl(&cfg),
        GroupId::decl(&cfg),
        InputBindings::decl(&cfg),
        InputEvent::decl(&cfg),
        KeyBinding::decl(&cfg),
        KeyBindings::decl(&cfg),
        KeyChord::decl(&cfg),
        Keymap::decl(&cfg),
        Lifespan::decl(&cfg),
        Modifiers::decl(&cfg),
        Pose::decl(&cfg),
        PropertyValue::decl(&cfg),
        MoveFrame::decl(&cfg),
        NudgeDirection::decl(&cfg),
        PointerButton::decl(&cfg),
        Predecessor::decl(&cfg),
        Ray::decl(&cfg),
        System::decl(&cfg),
        Timestamp::decl(&cfg),
        Tool::decl(&cfg),
        ViewMode::decl(&cfg),
        Viewport::decl(&cfg),
    ];
    let mut out = String::from(
        "// Generated from the Rust types in basil-core, basil-render and basil-session by ts-rs. Do not edit by hand.\n\
         // Regenerate: BASIL_BLESS=1 cargo test -p basil-wasm --test typescript\n\n\
         /** World-space vector [x, y, z] in meters. Z is up. */\n\
         export type Vec3 = [number, number, number];\n\n\
         /** Options for `Viewer.create`. */\n\
         export interface ViewerOptions {\n  /** Attach mouse/keyboard navigation (default true). */\n  input?: boolean;\n  /** Show the ground grid (default true). */\n  grid?: boolean;\n}\n",
    );
    for d in decls {
        out.push('\n');
        out.push_str("export ");
        out.push_str(d.trim());
        out.push('\n');
    }
    out
}

#[test]
fn typescript_declarations_in_sync() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/types.d.ts");
    let want = render();
    if std::env::var_os("BASIL_BLESS").is_some() {
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        have == want,
        "crates/basil-wasm/src/types.d.ts is stale.\nRun: BASIL_BLESS=1 cargo test -p basil-wasm --test typescript"
    );
}

/// Every type the declarations refer to is declared too (a type added to a command, event or
/// action must also be added to the list above, or JS sees an unknown name).
#[test]
fn typescript_declarations_are_complete() {
    let text = render();
    // Drop comments and string literals: only type expressions are left to scan.
    let mut code = String::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, after)| after);
        } else if let Some(r) = rest.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(r) = rest.strip_prefix('"') {
            rest = r.split_once('"').map_or("", |(_, after)| after);
        } else {
            let mut chars = rest.chars();
            let c = chars.next().unwrap();
            code.push(c);
            rest = chars.as_str();
        }
    }
    let words: Vec<&str> = code
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .collect();
    let declared: std::collections::BTreeSet<&str> = words
        .windows(2)
        .filter(|w| w[0] == "type" || w[0] == "interface")
        .map(|w| w[1])
        .collect();
    let builtin = ["Array", "Record", "Partial"];
    let missing: std::collections::BTreeSet<&str> = words
        .iter()
        .filter(|w| w.starts_with(|c: char| c.is_ascii_uppercase()))
        .filter(|w| !declared.contains(*w) && !builtin.contains(w))
        .copied()
        .collect();
    assert!(
        missing.is_empty(),
        "types.d.ts refers to undeclared types {missing:?}: add them to `render()`"
    );
}
