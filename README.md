# Basil

A Virtual Design & Construction (VDC) engine: 3D + time (4D), written in Rust, running in the
browser as WebAssembly on WebGL2 (and natively on the desktop), and built as a platform for
other developers.

```
apps/viewer  (browser, Trunk) ─► crates/basil-web  (canvas, DOM input, rAF loop) ─┐
crates/basil-wasm (JS bindings) ─► crates/basil-web                               ├► crates/basil-session (selection, gizmo, undo, playback, actions)
apps/desktop (native, gpui)  ─────── window, native input, embedded viewport ─────┘        ├► crates/basil-render (Renderer trait + wgpu)
                                                                                           └► crates/basil-core   (pure Rust: camera, input, 4D scene, engine)
crates/basil-conformance ─► basil-core   (the migration contract: invariants + fixtures)
crates/basil-sample      ─  the demo 4D project (shared by both apps and tests)
xtask (cargo xtask) ─ project automation
```

Hosts are thin: everything a person does with a model (select, edit, undo, play, switch views,
hover) lives in the platform-neutral `basil-session` and is unit-tested natively. The browser
and desktop apps only translate platform input into session input and draw session state.

**Everything is Rust.** The only JavaScript is the loader glue that wasm-bindgen generates
(browsers can only start WASM from JS); there is no Node, npm, or hand-written JS anywhere in
the build, the app, or the tests.

## Conventions

| | |
|---|---|
| World axes | Right-handed, **Z-up** (+X east, +Y north), the same as IFC/Revit/Navisworks |
| Units | Meters |
| Precision | `f64` everywhere in the core. GPUs only see camera-relative `f32` (no jitter at survey coordinates) |
| Time | `Timestamp` = seconds since the Unix epoch (UTC). Entities have a half-open `Lifespan [start, end)` |
| Screen | Logical (CSS) pixels, origin top-left, +y down |
| Depth | wgpu/WebGPU convention: clip depth in `[0, 1]` |

## Design principles

1. **Commands in, observations out.** Every state change is a serializable `Command`, and the
   engine is a deterministic reducer. That gives replay, undo, collaboration, logging, and
   language-neutral test fixtures.
2. **The contract is observables.** Tests and bindings inspect `CameraObservation`, never
   internal state, so implementations can be rewritten freely.
3. **Pure core.** `basil-core` has no GPU, web, or I/O dependencies. It runs natively, in WASM,
   in a worker, or headless in Node.
4. **Swappable layers.** Renderers implement `Renderer`, cameras implement `CameraModel`, and
   input bindings and keymaps are plain data (`InputBindings`, `Keymap`). App actions (undo,
   play, set view mode, ...) are serializable `Action`s, so buttons, keys, menus and plugins all
   go through the same path.
5. **Render on demand.** Commands that change nothing emit no events and request no redraw, so an
   idle viewer uses no GPU.
6. **Types flow from Rust.** For JavaScript consumers, `crates/basil-wasm/src/types.d.ts` is
   generated from the Rust types (ts-rs) and compiled into the npm package's `.d.ts`, so the JS
   API cannot drift from the engine.

## The migration contract

> A change is a valid migration **if and only if** it passes the conformance suite.

- **[`docs/invariants.md`](docs/invariants.md)** lists every rule (CAM-001 … REN-013) with its
  rationale. It is generated from `crates/basil-conformance/src/registry.rs`, and a test fails if
  the two drift apart.
- **Property tests**: `camera_conformance!(Model)` and `engine_conformance!(Model)` expand to one
  test per invariant and run deterministic, randomized command sequences against *any*
  `CameraModel`. Validating a new camera model takes one line:

  ```rust
  // tests/conformance.rs
  basil_conformance::camera_conformance!(my_crate::OrthoCamera::default());
  basil_conformance::engine_conformance!(my_crate::OrthoCamera::default());
  ```

- **Fixtures**: `conformance/fixtures/*.json` are language-neutral command/input sequences with
  expected observations. They are replayed natively in Rust **and** inside headless Chrome
  through the real WASM build and its JS API (wasm-bindgen-test), so the binding layer is held to
  the same behavior.
- **Render invariants**: `crates/basil-render/tests/render_invariants.rs` renders headlessly
  (Metal/Vulkan/DX12; Mesa lavapipe in CI) and checks pixels, including that a scene 5×10⁶ m from
  the origin renders identically to one at the origin.

For example, the turntable rule "orbiting can only move the camera in a horizontal plane" is
**CAM-001**: a yaw orbit preserves the eye's height exactly. It is checked by property tests,
by a fixture, and by a WebDriver test that drags the real canvas.

Two tiers:
- **Invariants** must always hold. Changing one is a spec change: edit the registry, regenerate
  the doc, and explain why.
- **Fixtures** are behavioral snapshots. If a change is intentional, re-record them with
  `cargo xtask bless` and review the diff.

The suite is deterministic by default (fixed seed). Use `BASIL_PROPTEST_RANDOM=1
PROPTEST_CASES=5000 cargo test -p basil-conformance` to explore new cases.

## Getting started

Prerequisites: Rust (stable, pinned by `rust-toolchain.toml`) and Google Chrome (for browser tests).

```sh
cargo xtask setup   # installs wasm-bindgen-cli (matching Cargo.lock) and trunk; fetches a matching
                    # chromedriver; installs the git pre-commit hook
cargo xtask dev     # http://localhost:5173 with live reload
```

### Viewer controls

| Input | Action |
|---|---|
| Left-drag | Orbit around the pivot (turntable: no roll, pitch clamped) |
| Right/middle-drag, Shift+left-drag | Pan (content follows the cursor) |
| Wheel / pinch | Zoom toward the point under the cursor |
| Double-click | Set the pivot to the point under the cursor |
| W A S D | Walk: forward/back, strafe (height never changes) |
| Q / E | Turn left / right in place (the eye stays put) |
| R / F | Move up / down |
| Shift | Move faster (turning speed is unchanged) |
| Home | Frame everything that exists at the current time ("zoom extents") |
| Z | The display wheel under the pointer: Wireframe / Inspect / Render on top, Element / Systems / Install status colors below. Click a choice (or anywhere toward it), or hold Z, point and let go; Z again or Esc closes it |
| Space | Play / pause the 4D schedule |
| V / Shift+V | Next / previous view mode (or use the display switcher, top right) |
| 1 / 2 / 3 | Wireframe / Inspect / Render |
| C | Color by building system, or back to element colors (any mode) |
| Hover | Highlight an element, show its details and dimensions |
| Click | Select the element under the pointer (click empty space to clear) |
| G | With a selection: cycle Move → Rotate → Scale (or click the tool icons, top-left) |
| Drag a handle | Move along an arrow, or in two axes with a square (XY, YZ, XZ), or the center disc in the view plane; rotate on a ring; scale by dragging a face's handle (every face has one): that face moves, the opposite face stays put, and only that dimension changes |
| (while dragging) | Snaps on: moves (and stretched faces) click onto other elements' corners, edge midpoints and face centers, else 0.1 m steps; rotations 15°, sizes 0.1 m. Hold **Alt** to drag freely |
| ← → ↑ ↓ / Page Up, Page Down | Nudge the selection 0.1 m (Shift: 1 m) across the view / up and down |
| I | Insert another of the last element chosen from the Insert catalog (a 1 m block at first); click to place it (Esc cancels) |
| Delete / Backspace | Delete the selected element (in the sequence: the selected link) |
| ⌘D / Ctrl+D | Duplicate the selected element beside itself (again for a row); the copy is selected |
| Ctrl/⌘+Z, Ctrl/⌘+Shift+Z | Undo / redo an edit (one whole drag, or one run of nudges, per step) |
| Esc | Cancel Insert, else clear the selection |
| L | Collapse / expand the timeline (the install sequence) |
| H / Shift+H | Hide the selection (element or group) / show everything |

**The viewport is a drawing on paper** in every mode: natural white paper with a faint blue drafting grid,
ink outlines that are heavier on the silhouette, vary slightly in weight and overshoot the
corners, and washes of color like marker or watercolor. All hand-drawn variation is seeded per
element and lives in object space, so nothing shimmers as the camera moves.

**Display: how it's drawn, and how it's colored**, chosen independently from the switcher at the
top right of the viewport or the **Z** wheel under the pointer.

How it's drawn (1 / 2 / 3, or V to cycle):

- **Wireframe**: a pencil line drawing; edges hidden behind other elements are dashed and
  lighter.
- **Inspect**: ink outlines over washes of each element's display color, shaded like a marker
  drawing. Elements not installed at the current date are faint dashed "future work", so
  everything is visible.
- **Render**: a shaded drawing; material washes from each entity's optional `appearance`, lit by
  the sun, with shade and cast shadows hatched in pencil.

How it's colored, in any of those modes (REN-018):

- **Element**: each mode's own (graphite lines, each element's color, its material).
- **Systems** (C): by building system (structural, cold water, hot water, sanitary waste, HVAC,
  electrical, architectural, temporary works, and any you add), with an editable legend.
- **Install status**: in place green, installed this week amber, upcoming blue-grey, removed
  muted red, at the timeline's current date, so 4D playback sweeps the work front across the
  model (`ColorBy::status`).

**Hover** any element (in any mode) to see its details (name, system, cost, placement order,
4D status) and its **dimensions**: width, depth and height drawn as architectural dimension
strings (extension lines, slash ticks, labels) on the sides facing you. While you drag the gizmo,
the selection's dimensions update live. Dimension geometry comes from `basil-session`
(`Session::dimensions`, `dimension_labels`), so every host shows the same numbers.

**Groups.** The entity panel shows the project as a tree of nested groups (Level 2 › Structure,
Level 2 › Services, ...) instead of naming conventions, each with its total cost, ordered by
installation. Collapse groups, create them (**+ Group**, inside the selected one),
rename or nest them in the editor, and drag elements or groups onto a group to move them.
Deleting a group keeps what it held, one level up. Groups are scene data (`Group`, `GroupId`;
`upsertGroups`, `removeGroups`, `setGroup` commands), so every host and plugin sees the same tree.

**Element types.** Each row leads with a duotone icon for the element's type (column, beam, slab,
wall, door, window, duct, pipe, cable tray, crane, ...): a line drawing over its body filled at
20%, both in the type's color, in the spirit of Phosphor's duotone set. Colors group by
discipline: structure in blues, finishes in warm tones, services in teals, greens and golds,
temporary works in orange. The type is the `type` property (`props::TYPE`, matched
case-insensitively against `props::types`); change it from the editor's **Type** menu. Catalog
assets and the sample project set it; anything without a known type shows a plain box. The glyphs
(`Kind::glyph`) and colors live in `basil_session::Kind`, so every host draws the same ones.

**Clicking a group** draws a box around everything it captures (nested groups included) as a
translucent blue wash with hand-drawn edges (far edges dashed), and opens its **blackprint** in a
split pane to the left: plan, front and side elevations at a standard scale, numbered tags, a
component schedule (material, size, cost), overall dimensions and a title block, as crisp SVG in
white on black. Hover a component on the sheet to highlight it in 3D; click to select it.
Clicking a lane title in the sequence drawer selects its group too. Group boxes
(`Session::group_box`) and sheets (`basil_session::blueprint`) are platform-neutral and covered
by GRP-002 and BLU-001.

**Panels are tiles**, after Omarchy's Hyprland look: the blueprint, viewport, sequence drawer and
entity panel float on the page with even 10 px gaps and rounded corners, and the tile under the
pointer shows a blue border (focus follows the mouse). **Every panel resizes**: drag the gap
between two tiles (or the bar between the entity list and the editor). Sizes are remembered per
browser; double-click a gap to reset it.

**Show and hide** with the eye on any element or group row (a group hides or shows everything
in it), **H** for the selection, **Shift+H** to show everything. Hidden elements aren't drawn,
hovered, picked or framed, and are dimmed in the panel and timeline; the model itself doesn't
change and undo history is kept (`setHidden` / `showAll` commands; VIS-001, REN-016).

**Editing details.** Selecting an element (in the panel or by clicking it) highlights it, makes
it the orbit pivot, attaches the edit gizmo, and opens an editor: name, group, install and removal
dates, what it installs after, and every property (material, system, quantity with unit, cost,
or anything else; add and remove properties too). Edits are `updateEntity` commands with an
`EntityPatch`.

**Install logic and the sequence editor** (the timeline drawer; **L** collapses it, and it collapses by itself when dragged or squeezed too small). Each element lists the
elements it installs after (`predecessors`: many to one, each with a lag, default one day). The
bottom drawer is a node editor: every element is a node, left to right by install date (a
time-scaled logic diagram), in lanes by group, with links from each predecessor's out-port ● to
its successor. It's drawn as a grid of day cells (weekends shaded, week and month lines,
today's column in red pencil), a row per node in each lane. Each node starts on its install
day's cell, filled in its building system's color (hatched until it's installed), with the
system legend underneath (`sequence::Layout::days`, `Node::color`, `Layout::systems`). Drag
from ● onto an element to link them; drag an element sideways to reschedule it, a whole day at
a time; click a link and press Delete to remove it. **Logic drives the dates**, as in P6 or MS
Project: an element is pushed later if a predecessor requires it, and moving one later ripples
downstream (never earlier). Loops are refused. The engine enforces this for every command (SCH
invariants), so imports, scripts and plugins can't break it either.

**The edit gizmo** (Move, Rotate, Scale; G cycles) follows one visual language. Hue is
identity: X red, Y green, Z blue, always; a hovered or held handle gets heavier, never another
color. Every stroke sits on a thin paper halo, so handles read over any element. A handle
turning to point at you fades out (and stops being grabbable) instead of popping. The far half
of each rotate ring thins to a hairline, so you can see which side faces you, and scale grips
on faces turned away are small and hollow. While you drag, only the handle you hold stays, with
a dashed ghost of where the element started, a guide along the constraint, and a readout beside
the pointer (`X +1.20 m`, `Z +30°`, `W +450 mm`; `Session::gizmo_readout`). Move has arrows
with cone heads, squares between them for moving in a plane, and a center disc for moving in
the view plane. Rotate has a ring per axis; dragging one shows the swept wedge and its 15°
stops. Scale puts a grip just outside the middle of each face: hover one and that face lights
up. Tests and scripts can find any handle with `Manipulator::grab_point` / `drag_point`.

**Moving and snapping.** While an element moves, its **snap points** (corners,
edge midpoints, face centers) click onto any other element's within 10 px on screen: exactly for
a free move, flush along the arrow or square otherwise. An orange marker (square = corner,
triangle = midpoint, circle = face center) and a label show what it caught, and a guide line
runs along the arrow being dragged. With nothing in reach, the move steps by 0.1 m. Hold Alt to
move freely. The arrow keys nudge the selection 0.1 m (1 m with Shift) along the horizontal axes
closest to the view, Page Up / Page Down vertically (SNP invariants).

**Insert** (the button next to the tools) opens a catalog of ready-made construction elements:
concrete and steel columns, steel beams, a diagonal steel strut, concrete walls, slab panels, pad
footings and stair flights; doorways, double doorways, windows and stud partitions; supply duct,
air handlers, water and waste pipe, cable tray and electrical panels; scaffold bays, shoring props
and site hoarding (plus a plain 1 m block). Each comes with a typical size, building system,
material, render material and unit rate, so its quantity (each, m, m² or m³) and cost follow from
its size (`basil_session::catalog`, or `{ type: "insertAsset", asset: "doorway" }` from
scripts). The chosen element follows the pointer, resting on whatever surface is under it (any
face of an element, or the ground; a leaning strut rests on its lowest corner), sliding onto snap
points and the 0.1 m grid as it goes; I places another of the same. Click to place it; it's
numbered after its kind ("Doorway 2"), installs on the current date, joins the selected group (or
the group of what it was placed on), and is selected with the move tool, so its size (W × D × H,
which keeps it resting where it is), system, material, dates and group are right there in the
editor.

**Scaling stretches one face** (SCL-001): the Scale tool has a grip on each of the six faces,
along the element's own axes. Dragging one moves that face only; the opposite face stays exactly
where it was, so a beam stretched to meet a column doesn't pull away from the one it already
meets, and a column stretched upward keeps its base. The dragged face snaps flush to other
elements' snap points, else the size steps by 0.1 m. There is no uniform scaling.

**Glass** is see-through: an appearance with `opacity` below 1 (the catalog's windows, for
example) is drawn as a light tint over everything opaque, with its far edges outlined, so the
elements and lines behind it stay visible; it casts no shadow (REN-017).

**Building systems** belong to the project (`upsertSystems` / `setSystems`; SYS-001). Every
project starts with the conventional eight (structural, cold water, hot water, sanitary waste,
HVAC, electrical, architectural, temporary works) in MEP drawing colors. Add one from an
element's System menu ("+ New system…": name and color, assigned to the element in the same
step) or by typing a name at the bottom of the systems legend (C), where each swatch also
recolors its system. Names are unique ignoring case; system coloring follows any change; all of
it is undoable. **Delete** removes the selected element and its install links
(`removeEntities`; SCH-005). Both are undoable.

**Undo** (⌘Z / ⌘⇧Z, or ↶ ↷ in the panel) covers every edit: gizmo drags, details, groups, links
and rescheduling (including dates that moved downstream). From code, `Session::edit(label,
commands)` (JS: `viewer.edit(label, commands)`) applies any commands as one undoable step.

**Editing** is a set of engine commands, so tools, scripts, plugins and collaborators all edit the
same way: `setPose` (exact position, rotation and size — what the gizmo sends), plus
`moveEntities`, `rotateEntities` and `scaleEntities` for relative edits. Entities carry a full 3D
rotation; picking, bounds, shadows and rendering all honor it. Edits are covered by the ENT
invariants (exact moves, rigid reversible rotations, size-only scaling, oriented picking).

**The install sequence is the 4D timeline.** It's docked under the viewport: ▶ and the date in
its header, the date ruler as the scrubber (drag it, or focus it and use Home/End/arrows), and the
playhead running down through the lanes, so playback sweeps through the sequence while elements
appear in 3D. **Frame all**, **Grid** and **Local/UTM** (move the whole project to UTM-scale
coordinates to show that precision holds) are in the top-left toolbar.

## Commands

All automation is `cargo xtask <command>` (`xtask/src/main.rs`).

| Command | What it does |
|---|---|
| `cargo xtask test` | Every tier below |
| `cargo xtask test --native` | 1. Native: core unit tests, conformance suite, fixtures, render invariants (headless GPU), docs/types drift checks. Same as `cargo test --workspace --exclude basil-desktop` (the gpui app's tests run in CI's macOS job, or with `cargo test -p basil-desktop`) |
| `cargo xtask test --browser` | 2. wasm-bindgen tests in headless Chrome: fixture replay through the WASM JS API, the canvas viewer. 3. WebDriver tests (thirtyfour) driving the demo app with real mouse, wheel and keyboard input |
| `cargo xtask lint` | `docs-check`, fmt check and clippy (native and wasm32) with every warning denied: what CI and the pre-commit hook run (see [Checks](#checks)) |
| `cargo xtask docs-check` | Links in `AGENTS.md`, this README and `docs/` resolve, invariant IDs exist, every ADR is indexed and has a status, every plan has a status |
| `cargo xtask ci` | `lint`, then every test tier |
| `cargo xtask bless` | Re-record fixture expectations; regenerate `docs/invariants.md` and `types.d.ts` |
| `cargo xtask build` | Release demo build (`apps/viewer/dist`) and the npm package |
| `cargo xtask package` | Generate the typed npm package into `target/npm/basil` |
| `cargo xtask desktop` | Run the native desktop app (gpui, macOS). `BASIL_BENCH=300 cargo xtask desktop` orbits for 300 frames and prints frame costs |

## Checks

`cargo xtask lint` is the gate. CI runs it, the git pre-commit hook runs it on commits that touch
Rust or Cargo files (and runs `docs-check` alone on commits that touch only Markdown), and a
change isn't done until it passes. [AGENTS.md](AGENTS.md) is the short version for agents.

- **One lint policy**, `[workspace.lints]` in `Cargo.toml`, with the reason for each choice next
  to it. Clippy's pedantic group is on. Outside tests there is no `unwrap`, `panic!`, `todo!`,
  `dbg!` or stray `print!`: use `?`, a default, or `expect("why this can't fail")`.
- **Exceptions are explicit**: `#[expect(clippy::<lint>, reason = "...")]` on the smallest item.
  Unlike `#[allow]`, an `#[expect]` fails once it no longer applies, so it can't outlive its
  reason.
- **Every warning fails**, rustc's, clippy's and cargo's own (`CARGO_BUILD_WARNINGS=deny`), and one
  run reports them all.
- **The hook** is `.githooks/pre-commit`, installed by `cargo xtask setup` (or `cargo xtask hooks`
  alone).
- **The docs are checked too**: `docs-check` fails on a broken link, an invariant ID that
  doesn't exist, or an architecture decision record missing from its index.
- **Coding agents** get the same gate before they hand work back. For Claude Code,
  `.claude/settings.json` formats after every edit and, when Claude finishes with uncommitted
  changes, runs the check they need and sends any findings back to fix
  (`cargo xtask agent-hook`). Turn hooks off for yourself with `"disableAllHooks": true` in
  `.claude/settings.local.json`.

## Layout

```
crates/basil-core            camera (CameraModel, TurntableCamera), input mapping, scene (groups, install logic) + 4D,
                             schedule (logic drives dates), engine reducer
crates/basil-conformance     invariant registry, generic property suites, fixture replay (embedded for wasm)
crates/basil-render          FrameData (f64 → camera-relative f32), Renderer trait, wgpu backend + WGSL
crates/basil-session         Session: selection, gizmo drags, editing with undo/redo, playback, hover, dimensions,
                             view state, Action + Keymap; `describe` (outline tree, status, costs, dates, inspector
                             text) and `sequence` (node editor layout) for every host UI
crates/basil-sample          the demo project: nested groups, install logic, schedule, costs, materials
crates/basil-web             WebViewer: a Session on a canvas + DOM input + resize + on-demand rAF loop (web-sys)
crates/basil-wasm            generated JS bindings (BasilEngine, Viewer) + types.d.ts + in-browser tests
apps/viewer                  browser demo in Rust (Trunk): entity panel, view controls, timeline + WebDriver tests
apps/desktop                 native demo (gpui, macOS; spike): the same Session with the viewport embedded
xtask                        cargo xtask: setup, hooks, lint, docs-check, precommit, agent-hook, dev, desktop,
                             build, package, test, ci, bless
.githooks/pre-commit         runs `cargo xtask precommit` (installed by `cargo xtask setup`)
.claude/settings.json        Claude Code hooks: format on edit, check before finishing (`cargo xtask agent-hook`)
AGENTS.md                    the map for coding agents (CLAUDE.md imports it)
conformance/fixtures         language-neutral replay fixtures
docs/invariants.md           generated contract
docs/vision.md               who Basil is for and where it is going
docs/decisions/              architecture decision records
docs/plans/                  plans in progress (active/) and finished (done/)
docs/glossary.md             the domain's words
docs/tech-debt.md            known debt, worst first
```

## Using Basil

From Rust (in a wasm32 crate), use `basil-web` directly:

```rust
use basil_web::{ViewerOptions, WebViewer};
use basil_core::{CameraCommand, Event};

let viewer = WebViewer::create(canvas, ViewerOptions::default()).await?;
viewer.upsert_entities(entities)?;
viewer.frame_all()?;
viewer.camera(CameraCommand::Orbit { yaw: std::f64::consts::FRAC_PI_4, pitch: 0.0 })?;
viewer.on_event(|e| if let Event::CameraChanged { observation } = e { /* ... */ });
```

From JavaScript, use the package generated by `cargo xtask package` (fully typed `.d.ts`):

```js
import init, { Viewer, BasilEngine } from "@basil/engine";
await init();
const viewer = await Viewer.create(canvas);
viewer.dispatch({ type: "camera", command: { type: "orbit", yaw: Math.PI / 4, pitch: 0 } });
viewer.on((event) => console.log(event.type));
const engine = new BasilEngine(); // headless: same API, no GPU

viewer.select(12);                                   // highlight, gizmo, orbit pivot
viewer.perform({ type: "setTool", tool: "rotate" });
viewer.perform({ type: "undo" });
const action = viewer.keyAction("KeyV", {}, false);  // { type: "nextViewMode" }
```

### Desktop (spike)

`apps/desktop` runs the same session in a native [gpui](https://gpui.rs) window. Upstream gpui
has no API for embedding custom GPU rendering, so the viewport is rendered offscreen by
`basil-render` (wgpu → Metal), read back as BGRA (`PixelLayout::Bgra8`, guaranteed identical
to RGBA by REN-013), and painted by gpui as an image, only when something changed. On an M2 Pro
at 2560×1498 px that costs ≈3.3 ms (render + readback) + ≈2 ms (gpui upload) per redraw and
sustains 120 fps while orbiting. A zero-copy path (sharing an IOSurface-backed texture with
gpui's Metal renderer) would need a gpui patch.
