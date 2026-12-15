# IFC-01 spike: reading IFC with ifc-lite

Throwaway code for [ADR 0009](https://github.com/JackFratto/Basil/blob/main/docs/decisions/0009-read-ifc-with-ifc-lite.md).
It lives on the `spike/ifc-01-library` branch and is never merged. Each directory is its own
Cargo workspace, outside Basil's.

- `src/`: list the products in an IFC file (GlobalId, name, class) with `ifc-lite-core`, and
  tessellate them with `ifc-lite-geometry`.
- `tests/wasm.rs`: the same in headless Chrome.
- `oxideav/`: the product listing with `oxideav-ifc` (MIT), for comparison.
- `samples/`: buildingSMART's
  [Sample-Test-Files](https://github.com/buildingSMART/Sample-Test-Files), (C) buildingSMART
  International Ltd., licensed CC BY 4.0.

```sh
cargo run --release -- samples/*.ifc                                   # native
cargo build --release --lib --target wasm32-unknown-unknown            # WASM size (core + geometry)
cargo build --release --lib --target wasm32-unknown-unknown --no-default-features  # core only
CHROMEDRIVER=... cargo test --release --target wasm32-unknown-unknown --test wasm -- --include-ignored
(cd oxideav && cargo run --release -- ../samples/*.ifc)
```

The results are in the ADR.
