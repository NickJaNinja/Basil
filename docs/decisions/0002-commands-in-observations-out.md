# 0002. Commands in, observations out

- Status: Accepted
- Date: 2026-12-06 (recorded; in force since the first version)

## Context

A 4D engine is driven from many places: the browser, the desktop app, JavaScript users, tests,
and soon models. Each needs to change state and check the result without depending on how the
engine works inside.

## Decision

Every state change is a serializable `Command` (the engine in `basil-core`) or `Action`
(`basil-session`), and the engine is a deterministic reducer. Tests and bindings inspect
observations (`CameraObservation`, events, the session's descriptions), never internal state.

## Consequences

Undo, replay, logging and language-neutral fixtures (`conformance/fixtures/`) follow from this,
and implementations can be rewritten behind the same observations. Every new capability needs a
command or action with a serializable shape before a UI or a model can use it.
