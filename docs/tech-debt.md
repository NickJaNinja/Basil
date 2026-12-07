# Tech debt

Known debt, worst first. Add a row when you find debt you aren't fixing now; delete it when it
is paid off. A row says what is wrong, why it matters, and the next step.

| Debt | Why it matters | Next step |
|---|---|---|
| 13 Rust files over 800 lines; the largest are `apps/viewer/tests/browser.rs` (2,770) and `crates/basil-session/src/lib.rs` (2,156) | Big files cost agents context and attract more code | Split by responsibility, then add a file-size check with a shrinking allowlist |
| The dependency rules in AGENTS.md are prose only | Nothing stops a GPU, web or I/O dependency from entering `basil-core` | `cargo xtask check-arch`, reading `cargo metadata` |
| No supply-chain checks | Security advisories and license conflicts in dependencies go unnoticed | Add cargo-deny: advisories, licenses, banned crates |
| The README mixes the user guide, the architecture and the contributor guide | Agents and readers load far more than they need | Move the architecture and layout into `docs/architecture.md` |
| CI checks aren't required before merging | A red change can still merge | Turn on branch protection for `main` (repository owner) |
| The desktop viewport copies every frame through the CPU (about 2 ms of upload per redraw on an M2 Pro) | Costs frame time; a zero-copy path needs a gpui patch | See "Desktop (spike)" in the README |
