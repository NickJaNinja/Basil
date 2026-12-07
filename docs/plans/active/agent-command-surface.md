# Agent command surface

- Status: Draft
- Owner: unassigned
- Links: [ADR 0007](../../decisions/0007-ai-acts-through-commands.md) (proposed), [vision](../../vision.md)

## Goal

Any model can drive Basil: load a project, ask what is in it, edit it, reschedule it and undo,
through tools generated from the Rust types, with no model provider's SDK in the core. Done
when an MCP client can load the sample project, list its entities, move one and undo the move,
and the conformance fixtures replay through the same path.

## Research

What already exists:

- `Command` (`crates/basil-core/src/engine.rs`) and `Action` (`crates/basil-session/src/action.rs`)
  are serializable, so a tool call can be one of them as JSON.
- `conformance/fixtures/*.json` are command sequences with expected observations, replayed
  natively and through the WASM bindings. A third host can replay them too.
- `BasilEngine` is a headless JavaScript API, and `types.d.ts` is generated from the Rust types
  with ts-rs.
- [SolidCraft](https://github.com/tangency-labs/solidcraft) runs one set of commands behind its
  desktop app, browser app, headless CLI and MCP server.

## Steps

1. Generate JSON Schemas for `Command` and `Action` from the Rust types, commit them, and check
   them for drift the way `types.d.ts` is checked. Test: a drift test like `docs_in_sync`.
2. Add a headless native host, `apps/cli`, that runs a session: `basil run <fixture>` and
   `basil commands`. Test: every fixture replays through it.
3. Add `basil mcp`, an MCP server over stdio. Its tools are the commands and actions, plus
   read-only queries (the outline, observations). Test: the goal's load, list, move and undo
   scenario, scripted.
4. Later, and only after a decision: a viewer panel that connects to a model the user picks.

## Risks and open questions

- Tools at the session level (selection, undo) or the engine level, or both?
- Keeping the tool list small enough for models to choose well.
- How a change records that a model made it, so people can see and undo it.
- Where keys live when the browser talks to a hosted model.
