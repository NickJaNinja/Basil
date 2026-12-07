# 0006. One lint gate for people and agents

- Status: Accepted
- Date: 2026-12-06

## Context

Agents will write most of Basil's code. Style rules that exist only in prose get skipped, and a
check that runs in one place (CI) but not another (a laptop, an agent's turn) reports failures
late.

## Decision

`[workspace.lints]` in `Cargo.toml` is the one lint policy: clippy pedantic, plus no `unwrap`,
`panic!`, `todo!`, `dbg!` or stray prints outside tests. Exceptions are
`#[expect(lint, reason = "...")]`, which fail once they no longer apply. `cargo xtask lint`
runs fmt, clippy on native and wasm32 with every warning denied, and `docs-check`. CI, the git
pre-commit hook and the agent hooks all run that same command.

## Consequences

Agents get the same failures, with the same fixes, wherever they run. Changing the policy is a
deliberate change of its own, never a way to get another change through. The macOS-only
desktop code is linted only in CI's macOS job.
