# 0007. AI acts through commands; models are pluggable

- Status: Proposed
- Date: 2026-12-06

## Context

Basil aims to be AI-native: a model does the work while a person steers and can still change
anything by hand ([vision](../vision.md)). Users should be able to bring their own model, hosted
or local. The options are to embed one provider's SDK, to build a custom agent runtime, or to
expose Basil's existing commands as tools that any model can call.

## Decision

1. A model changes Basil only through the same `Command`s and `Action`s as people, through the
   session. There is no side channel.
2. Basil describes its commands and actions as tools, with schemas generated from the Rust
   types and checked for drift like `types.d.ts`, and serves them over open protocols, MCP
   first.
3. No model provider's SDK goes into `basil-core`, `basil-render` or `basil-session`. A host
   may offer a model picker, and credentials stay with the user.

## Consequences

A model can do exactly what a user can, and no more. The invariants validate its changes, undo
reverts them, and they replay like fixtures. Doc comments on commands become the tools'
documentation, so they have to be written for that reader too. Still open: how a change records
that a model made it, and how to keep the tool list small enough for models to use well. The
[agent command surface plan](../plans/active/agent-command-surface.md) works through these.
