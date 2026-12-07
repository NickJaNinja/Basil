# Architecture decision records

An ADR records one decision that shapes the code, with why it was made and what it costs. Write
one when a choice will outlive the change that makes it: a new dependency direction, a
convention, a protocol, a rule that `cargo xtask lint` or the invariants enforce.

- Copy [TEMPLATE.md](TEMPLATE.md) to the next number, `NNNN-short-title.md`, and add it to the
  index below. `cargo xtask docs-check` fails if a record is missing from the index or has no
  status.
- A new record starts as **Proposed**. A person accepts it; agents may draft records but don't
  accept them.
- Don't rewrite an accepted record. To change a decision, write a new one and mark the old one
  **Superseded by NNNN**.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-commands-in-observations-out.md) | Commands in, observations out | Accepted |
| [0003](0003-f64-core-camera-relative-f32.md) | f64 in the core, camera-relative f32 on the GPU | Accepted |
| [0004](0004-z-up-meters-utc-seconds.md) | Z-up, meters, UTC seconds | Accepted |
| [0005](0005-everything-in-rust.md) | Everything is Rust | Accepted |
| [0006](0006-one-lint-gate.md) | One lint gate for people and agents | Accepted |
| [0007](0007-ai-acts-through-commands.md) | AI acts through commands; models are pluggable | Proposed |
