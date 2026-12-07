# AGENTS.md

Basil is a 4D (3D + time) construction engine in Rust: a deterministic core, a WebAssembly
viewer for the browser and a native desktop spike. It is for architects, to shorten the months
between a design draft and the start of construction ([vision](docs/vision.md)). This file is
the map for coding agents and people alike. Details live in the docs it links to.

## Before you finish

A change is done when these pass:

| Check | Command | When |
|---|---|---|
| Lint | `cargo xtask lint` | Always. fmt, clippy on native and wasm32 with every warning denied, and `docs-check` |
| Tests | `cargo xtask test --native` | Always. Core, conformance suite, fixtures, render invariants, generated-file drift |
| Browser | `cargo xtask test --browser` | When you touch `basil-web`, `basil-wasm` or `apps/viewer` (needs Chrome) |

`cargo xtask ci` runs all three. The git pre-commit hook runs `lint`. If a fixture changes on
purpose, re-record it with `cargo xtask bless` and say why in the PR.

## Map

| Path | What it is | Depends on |
|---|---|---|
| `crates/basil-core` | Pure Rust: camera, input, 4D scene, schedule, the engine reducer | glam, serde, thiserror, ts-rs only |
| `crates/basil-render` | `FrameData` (f64 to camera-relative f32), the `Renderer` trait, wgpu | core |
| `crates/basil-session` | Everything a person does with a model: selection, gizmos, undo, playback, `Action`s, UI text | core, render |
| `crates/basil-web` | `WebViewer`: a session on a canvas with DOM input | session, render, core |
| `crates/basil-wasm` | JavaScript bindings and the generated `types.d.ts` | web, session, render, core |
| `crates/basil-conformance` | The spec: invariant registry, property suites, fixture replay | core |
| `crates/basil-sample` | The demo project | core |
| `apps/viewer` | Browser demo (Trunk) and its WebDriver tests | web, sample, core |
| `apps/desktop` | Native demo (gpui, macOS only) | session, render, sample, core |
| `xtask` | All automation (`cargo xtask help`) | |

Dependencies point down this table, never up, and nothing depends on an app.

## Rules

1. **Commands in, observations out.** Every state change is a serializable `Command` (engine)
   or `Action` (session). Tests and bindings check observations, never internals
   ([ADR 0002](docs/decisions/0002-commands-in-observations-out.md)).
2. **Pure core, thin hosts.** No GPU, web or I/O code in `basil-core`. Behavior lives in
   `basil-session`; apps translate platform input and draw session state.
3. **f64 in the core, camera-relative f32 on the GPU**
   ([ADR 0003](docs/decisions/0003-f64-core-camera-relative-f32.md)). The world is
   right-handed, Z-up, in meters; time is UTC seconds
   ([ADR 0004](docs/decisions/0004-z-up-meters-utc-seconds.md)).
4. **Everything is Rust.** No hand-written JavaScript and no Node
   ([ADR 0005](docs/decisions/0005-everything-in-rust.md)).
5. **The invariants are the spec.** [docs/invariants.md](docs/invariants.md) is generated from
   `crates/basil-conformance/src/registry.rs`. Adding tests is free. Changing an invariant, or
   a fixture's expected values, is a spec change: say so in the PR, and a person approves it.
6. **The lints are the style guide** ([ADR 0006](docs/decisions/0006-one-lint-gate.md)). No
   `unwrap` or `panic!` outside tests: use `?`, or `expect("why this can't fail")`. To silence
   a lint, put `#[expect(lint, reason = "...")]` on the smallest item. Never loosen
   `[workspace.lints]` to get a change through.
7. **Generated files are not edited by hand:** `docs/invariants.md`,
   `crates/basil-wasm/src/types.d.ts` and `conformance/fixtures/*.json`.

## How work flows

1. **Research:** read the code and docs the change touches.
2. **Plan** anything bigger than a small fix in `docs/plans/active/`, from the
   [template](docs/plans/TEMPLATE.md): the goal as checks you can observe, then steps, each with
   its test. A person approves the plan before the code.
3. **Implement** in small commits that each pass `cargo xtask lint`.
4. **Verify** with the checks above. In the PR, list the invariants touched and show the
   evidence: test output, and screenshots for viewer changes.
5. **Record** a decision that outlives the change as an ADR
   ([how](docs/decisions/README.md)), and move a finished plan to `docs/plans/done/`.

## Docs

- [docs/vision.md](docs/vision.md): who Basil is for and where it is going
- [docs/glossary.md](docs/glossary.md): lifespan, predecessor, lag, status, system and more
- [docs/decisions/](docs/decisions/README.md): architecture decision records
- [docs/plans/](docs/plans/README.md): plans in progress and finished
- [docs/tech-debt.md](docs/tech-debt.md): known debt, worst first
- [README.md](README.md): the user guide, viewer controls, and the Rust and JavaScript APIs

`cargo xtask docs-check` (part of `lint`) fails on a broken link, an unknown invariant ID, or an
ADR missing from the index.

## Agents and models

Any coding agent can work here. This file is the shared instructions ([agents.md](https://agents.md)),
and `CLAUDE.md` imports it for Claude Code. The agent hooks are plain commands, so any agent can
run them: `cargo xtask agent-hook post-edit` formats after an edit, and
`cargo xtask agent-hook stop` checks the work before the agent finishes.
`.claude/settings.json` wires them up for Claude Code.
