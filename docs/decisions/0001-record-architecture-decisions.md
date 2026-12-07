# 0001. Record architecture decisions

- Status: Accepted
- Date: 2026-12-06

## Context

Basil is built by a small team working with coding agents. Nobody can ask the author of a
decision made months ago, and an agent starts every task without memory, so a decision that
lives only in someone's head gets undone.

## Decision

Record decisions that shape the code as short ADRs in `docs/decisions/`, numbered and with a
status, following the [README](README.md). Decisions already in force when this record was made
are written down as accepted records (0002 to 0006).

## Consequences

Agents and new contributors can find out why the code is the way it is. A record takes a few
minutes and must stay a decision, not a design. `cargo xtask docs-check` keeps the index and
the statuses honest.
