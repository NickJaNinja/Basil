//! wasm-bindgen tests, run inside headless Chrome (`cargo xtask test --browser`, or
//! `cargo test -p basil-wasm --target wasm32-unknown-unknown` with `CHROMEDRIVER` set).
//!
//! Values enter through `JSON.parse`, exactly as a JavaScript caller would send them, so these
//! tests hold the JS boundary to the same contract as the native engine.

#![cfg(target_arch = "wasm32")]
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helpers: a panic is a failed test"
)]

use basil_conformance::fixtures::{Step, embedded};
use basil_core::{CameraObservation, Entity, Event};
use basil_wasm::{BasilEngine, Viewer};
use serde::Serialize;
use wasm_bindgen::{JsCast, JsError, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

/// A value as JavaScript would pass it: parsed from JSON text.
fn js<T: Serialize>(value: &T) -> JsValue {
    js_sys::JSON::parse(&serde_json::to_string(value).unwrap()).unwrap()
}

fn ok(r: Result<JsValue, JsError>) -> JsValue {
    r.unwrap_or_else(|e| panic!("JS API threw: {:?}", JsValue::from(e)))
}

fn observation(v: JsValue) -> CameraObservation {
    serde_wasm_bindgen::from_value(v).expect("observe() returns a CameraObservation")
}

#[wasm_bindgen_test]
fn fixtures_replay_through_the_js_api() {
    let fixtures = embedded();
    assert!(
        fixtures.len() >= 12,
        "expected the conformance fixtures to be embedded"
    );
    for f in &fixtures {
        let engine = BasilEngine::new();
        for c in f.initial_commands() {
            ok(engine.dispatch(js(&c)));
        }
        for step in &f.steps {
            match step {
                Step::Command(c) => ok(engine.dispatch(js(c))),
                Step::Input(e) => ok(engine.handle_input(js(e))),
            };
        }
        let obs = observation(ok(engine.observe()));
        f.compare(&obs)
            .unwrap_or_else(|e| panic!("through WASM + JS API: {e}"));
    }
}

#[wasm_bindgen_test]
fn rejected_commands_throw_and_leave_state_unchanged() {
    let engine = BasilEngine::new();
    let before = observation(ok(engine.observe()));
    let bad =
        js_sys::JSON::parse(r#"{"type":"camera","command":{"type":"dolly","factor":-2}}"#).unwrap();
    assert!(engine.dispatch(bad).is_err());
    let malformed = js_sys::JSON::parse(r#"{"type":"teleport"}"#).unwrap();
    assert!(engine.dispatch(malformed).is_err());
    assert_eq!(observation(ok(engine.observe())), before);
}

#[wasm_bindgen_test]
fn events_cross_the_boundary_typed() {
    let engine = BasilEngine::new();
    let events: Vec<Event> = serde_wasm_bindgen::from_value(ok(
        engine.camera(js_sys::JSON::parse(r#"{"type":"orbit","yaw":0.5,"pitch":0}"#).unwrap())
    ))
    .unwrap();
    assert!(matches!(events.as_slice(), [Event::CameraChanged { .. }]));
}

async fn next_frame() {
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        web_sys::window()
            .unwrap()
            .request_animation_frame(&resolve)
            .unwrap();
    });
    JsFuture::from(promise).await.unwrap();
}

async fn frames(n: usize) {
    for _ in 0..n {
        next_frame().await;
    }
}

#[wasm_bindgen_test]
async fn viewer_renders_on_a_canvas_only_when_something_changes() {
    let document = web_sys::window().unwrap().document().unwrap();
    let canvas: web_sys::HtmlCanvasElement = document
        .create_element("canvas")
        .unwrap()
        .dyn_into()
        .unwrap();
    canvas.style().set_property("width", "320px").unwrap();
    canvas.style().set_property("height", "200px").unwrap();
    document.body().unwrap().append_child(&canvas).unwrap();

    let viewer = Viewer::create(canvas.clone(), JsValue::UNDEFINED)
        .await
        .unwrap_or_else(|e| panic!("Viewer.create failed: {:?}", JsValue::from(e)));
    assert!(viewer.adapter_info().len() > 3);
    let column = Entity::boxed(
        1,
        "column",
        glam::DVec3::new(0.0, 0.0, 2.0),
        glam::DVec3::new(0.5, 0.5, 4.0),
        [0.8, 0.5, 0.3],
    );
    ok(viewer.upsert_entities(js(&vec![column])));
    ok(viewer.frame_all());

    frames(4).await;
    let drawn = viewer.frames_drawn();
    assert!(drawn >= 1.0, "viewer never drew a frame");
    assert_eq!(
        canvas.width(),
        (320.0 * web_sys::window().unwrap().device_pixel_ratio()).round() as u32
    );

    frames(6).await;
    assert_eq!(
        viewer.frames_drawn(),
        drawn,
        "idle viewer kept drawing (ENG-001 render-on-demand)"
    );

    ok(viewer.camera(js_sys::JSON::parse(r#"{"type":"orbit","yaw":0.3,"pitch":0}"#).unwrap()));
    frames(3).await;
    assert_eq!(
        viewer.frames_drawn(),
        drawn + 1.0,
        "one change should draw exactly one frame"
    );
    viewer.dispose();
}
