//! Basil desktop (spike): the same [`Session`](basil_session::Session) as the browser
//! viewer, in a native gpui window. macOS for now (gpui's Linux and Windows backends need
//! system libraries this repo's CI doesn't install yet).
//!
//! ```text
//! cargo xtask desktop                      # run
//! BASIL_BENCH=300 cargo xtask desktop    # orbit for 300 frames and report frame costs
//! ```

#[cfg(target_os = "macos")]
mod app;
// Pure key mapping, tested on every platform.
#[cfg_attr(
    not(any(target_os = "macos", test)),
    expect(
        dead_code,
        reason = "only the macOS app uses the key map; its tests run everywhere"
    )
)]
mod keys;

#[cfg(target_os = "macos")]
fn main() {
    use gpui::{
        App, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds,
        WindowOptions, actions, prelude::*, px, size,
    };

    actions!(basil, [Quit]);

    Application::new().run(|cx: &mut App| {
        cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus(vec![Menu {
            name: "Basil".into(),
            items: vec![MenuItem::action("Quit Basil", Quit)],
        }]);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Basil".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| app::Workspace::new(window, cx)),
        )
        .expect("could not open the Basil window");
        cx.activate(true);
    });
}

#[cfg(not(target_os = "macos"))]
#[expect(
    clippy::print_stderr,
    reason = "tells a user on another OS where Basil runs"
)]
fn main() {
    eprintln!(
        "basil-desktop currently runs on macOS only; use the browser viewer (`cargo xtask dev`)."
    );
}
