//! Basil demo viewer. Pure Rust: the page is `index.html` + `style.css`, and everything
//! dynamic is wired here with `web-sys`. Build and serve with Trunk (`cargo xtask dev`).

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(target_arch = "wasm32")]
mod blueprint;
#[cfg(target_arch = "wasm32")]
mod catalog;
#[cfg(target_arch = "wasm32")]
mod panel;
#[cfg(target_arch = "wasm32")]
mod sequence;
#[cfg(target_arch = "wasm32")]
mod ui;
#[cfg(target_arch = "wasm32")]
mod wheel;

#[cfg(target_arch = "wasm32")]
fn main() {
    console_error_panic_hook::set_once();
    wasm_bindgen_futures::spawn_local(async {
        if let Err(e) = app::run().await {
            app::show_error(&e);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[expect(
    clippy::print_stderr,
    reason = "tells a native user that the viewer runs in a browser"
)]
fn main() {
    eprintln!("basil-viewer runs in the browser: use `cargo xtask dev`.");
}
