//! Run with `cargo test --target wasm32-unknown-unknown` (headless Chrome via wasm-bindgen-test).
#![cfg(target_arch = "wasm32")]
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};
wasm_bindgen_test_configure!(run_in_browser);

fn now() -> f64 {
    web_sys::window().expect("window").performance().expect("performance").now()
}

#[wasm_bindgen_test]
fn parses_and_tessellates_in_the_browser() {
    for (name, bytes) in [
        ("arch-ifc2x3", &include_bytes!("../samples/arch-ifc2x3.ifc")[..]),
        ("arch-ifc4", &include_bytes!("../samples/arch-ifc4.ifc")[..]),
        ("arch-ifc4x3", &include_bytes!("../samples/arch-ifc4x3.ifc")[..]),
        ("bridge-ifc4", &include_bytes!("../samples/bridge-ifc4.ifc")[..]),
    ] {
        let t = now();
        let (schema, ps) = ifc_spike::products(bytes);
        let list = now() - t;
        let t = now();
        let (meshed, tris, failed) = ifc_spike::tessellate(bytes, &ps);
        let mesh = now() - t;
        console_log!(
            "{name}: schema {schema:?}, {} products, list {list:.1} ms; meshed {meshed}, {tris} triangles, failed {failed}, tessellate {mesh:.1} ms",
            ps.len()
        );
        assert!(!ps.is_empty() && tris > 0 && failed == 0);
    }
}

/// Reports the timings by failing: wasm-bindgen-test shows output only for failed tests.
#[wasm_bindgen_test]
#[ignore = "run with --include-ignored to see the browser timings"]
fn report_timings() {
    let mut report = String::new();
    for (name, bytes) in [
        ("arch-ifc4", &include_bytes!("../samples/arch-ifc4.ifc")[..]),
        ("bridge-ifc4", &include_bytes!("../samples/bridge-ifc4.ifc")[..]),
    ] {
        let t = now();
        let (_, ps) = ifc_spike::products(bytes);
        let list = now() - t;
        let t = now();
        let (meshed, tris, _) = ifc_spike::tessellate(bytes, &ps);
        let mesh = now() - t;
        report += &format!("\n{name}: {} products, list {list:.1} ms; {meshed} meshed, {tris} triangles, tessellate {mesh:.1} ms", ps.len());
    }
    panic!("{report}");
}
