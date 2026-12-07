# 0005. Everything is Rust

- Status: Accepted
- Date: 2026-12-06 (recorded; in force since the first version)

## Context

A web viewer usually means a TypeScript app, Node tooling and a second test stack, with types
that drift from the engine's.

## Decision

The engine, the browser app, the desktop app, the bindings, the tests and the automation
(`xtask`) are all Rust. The only JavaScript is the loader glue that wasm-bindgen generates. The
TypeScript types for JavaScript users are generated from the Rust types (`types.d.ts`, through
ts-rs) and checked for drift.

## Consequences

One language, one toolchain and one test runner, and the JavaScript API can't drift from the
engine. Browser UI is written with web-sys, which is wordier than a JavaScript framework.
