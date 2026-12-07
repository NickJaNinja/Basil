//! End-to-end tests: WebDriver drives the real demo app (Rust → WASM → WebGL2) in Chrome with
//! real mouse, wheel and keyboard input.
//!
//! These are `#[ignore]`d in plain `cargo test` because they need a built app and a browser.
//! Run them with `cargo xtask test` (or `--browser`), which builds `dist/` with Trunk and
//! provides a chromedriver matching the local Chrome.

#![cfg(not(target_arch = "wasm32"))]
#![expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "test helpers: a panic is a failed test"
)]

use basil_core::CameraObservation;
use glam::DVec3;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use thirtyfour::common::command::{Actions, Command};
use thirtyfour::manager::{BrowserKind, WebDriverManager};
use thirtyfour::prelude::*;

// ------------------------------------------------------------------ static file server

fn dist() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("dist")
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css",
        _ => "application/octet-stream",
    }
}

fn serve(mut stream: TcpStream, root: &Path) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/");
    let rel = if path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let file = root.join(rel);
    let ok = !rel.contains("..") && file.is_file();
    let (status, body, ty) = if ok {
        (
            "200 OK",
            std::fs::read(&file).unwrap_or_default(),
            content_type(&file),
        )
    } else {
        ("404 Not Found", b"not found".to_vec(), "text/plain")
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream
        .write_all(header.as_bytes())
        .and_then(|()| stream.write_all(&body));
}

/// Serve `dist/` on a free port for the lifetime of the test process.
fn base_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let root = dist();
        assert!(
            root.join("index.html").is_file(),
            "apps/viewer/dist is missing. Build it with `trunk build` (or run `cargo xtask test --browser`)."
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let root = root.clone();
                std::thread::spawn(move || serve(stream, &root));
            }
        });
        format!("http://127.0.0.1:{port}/")
    })
}

// ------------------------------------------------------------------ page driver

struct Page {
    driver: WebDriver,
}

async fn open() -> Page {
    let mut builder = WebDriverManager::builder()
        .match_local()
        .cache_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/webdriver"));
    if let Some(path) = std::env::var_os("CHROMEDRIVER") {
        builder = builder.driver_binary(BrowserKind::Chrome, PathBuf::from(path));
    }
    let manager = builder.build();
    let mut caps = DesiredCapabilities::chrome();
    for arg in [
        "--headless=new",
        "--window-size=1280,720",
        "--enable-unsafe-swiftshader",
        "--ignore-gpu-blocklist",
        // A desktop with a mouse, which is what these tests drive. Chrome takes `hover` and
        // `pointer` from the input devices it finds, and a headless Linux machine (CI) has none,
        // so it would match `(hover: none)` and style the page for touch.
        "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4",
    ] {
        caps.add_arg(arg).unwrap();
    }
    let driver = manager
        .launch(caps)
        .await
        .expect("could not start Chrome via chromedriver");
    driver.goto(base_url()).await.unwrap();
    let page = Page { driver };
    assert_eq!(
        page.js("return matchMedia('(hover: hover) and (pointer: fine)').matches")
            .await,
        json!(true),
        "the page does not see a mouse (did Chrome drop --blink-settings?)"
    );
    for _ in 0..200 {
        if page
            .js("return !!(window.__basil && window.__basil.ready)")
            .await
            == json!(true)
        {
            // Let the first frame land.
            page.frames(2).await;
            return page;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let error = page
        .js("return document.getElementById('error').textContent")
        .await;
    panic!("viewer never became ready (error panel: {error})");
}

impl Page {
    async fn js(&self, script: &str) -> Value {
        self.driver
            .execute(script, vec![])
            .await
            .unwrap()
            .json()
            .clone()
    }

    async fn observe(&self) -> CameraObservation {
        serde_json::from_value(self.js("return window.__basil.observe()").await).unwrap()
    }

    async fn count(&self) -> usize {
        self.js("return window.__basil.visibleCount()")
            .await
            .as_u64()
            .unwrap() as usize
    }

    async fn frames_drawn(&self) -> u64 {
        self.js("return window.__basil.framesDrawn()")
            .await
            .as_u64()
            .unwrap()
    }

    /// Wait for `n` animation frames in the page.
    async fn frames(&self, n: u32) {
        let script = format!(
            "const done = arguments[0]; let n = {n}; const f = () => (--n <= 0 ? done() : requestAnimationFrame(f)); requestAnimationFrame(f);"
        );
        self.driver.execute_async(script, vec![]).await.unwrap();
    }

    /// Canvas center in viewport CSS pixels.
    async fn center(&self) -> (i64, i64) {
        let v = self.js("const r = document.getElementById('viewport').getBoundingClientRect(); return [Math.round(r.left + r.width / 2), Math.round(r.top + r.height / 2)]").await;
        (v[0].as_i64().unwrap(), v[1].as_i64().unwrap())
    }

    /// Perform raw W3C WebDriver input actions (pointer, wheel and key sources).
    async fn actions(&self, sources: Value) {
        self.driver
            .cmd(Command::PerformActions(Actions::from(sources)))
            .await
            .unwrap();
        self.frames(2).await;
    }

    async fn drag(&self, button: u8, from: (i64, i64), by: (i64, i64)) {
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": from.0, "y": from.1, "origin": "viewport" },
                { "type": "pointerDown", "button": button },
                { "type": "pointerMove", "x": from.0 + by.0, "y": from.1 + by.1, "origin": "viewport", "duration": 200 },
                { "type": "pointerUp", "button": button }
            ]
        }]))
        .await;
    }

    async fn canvas_rgba(&self) -> (u32, u32, Vec<u8>) {
        let png_bytes = self
            .driver
            .find(By::Id("viewport"))
            .await
            .unwrap()
            .screenshot_as_png()
            .await
            .unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png_bytes))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        let channels = info.color_type.samples();
        let rgba = buf
            .chunks(channels)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        (info.width, info.height, rgba)
    }

    async fn close(self) {
        self.driver.quit().await.unwrap();
    }
}

fn dist3(a: glam::DVec3, b: glam::DVec3) -> f64 {
    (a - b).length()
}

fn yaw(o: &CameraObservation) -> f64 {
    o.forward.y.atan2(o.forward.x)
}

fn angle_delta(a: f64, b: f64) -> f64 {
    (a - b).sin().atan2((a - b).cos())
}

// ------------------------------------------------------------------ tests
//
// The tests run on a multi-thread runtime. A test that panics drops its `Page` without
// `close()`, and thirtyfour then ends the session synchronously, blocking the thread it runs on.
// On a single-thread runtime nothing else can drive the WebDriver connection, so the teardown
// waits out a 120 s timeout. With spare worker threads it takes about a second.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn boots_and_renders_a_non_blank_frame() {
    let page = open().await;
    assert!(page.frames_drawn().await >= 1, "no frame drawn");
    assert_eq!(
        page.js("return document.getElementById('error').hidden")
            .await,
        json!(true)
    );
    let (_, _, rgba) = page.canvas_rgba().await;
    let colors: std::collections::HashSet<u32> = rgba
        .chunks(4)
        .step_by(7)
        .map(|p| ((p[0] as u32 >> 3) << 10) | ((p[1] as u32 >> 3) << 5) | (p[2] as u32 >> 3))
        .collect();
    assert!(
        colors.len() > 40,
        "viewport looks blank ({} distinct colors)",
        colors.len()
    );
    // Keep a full-page screenshot as a CI artifact / for eyeballing.
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(
        out.join("viewer.png"),
        page.driver.screenshot_as_png().await.unwrap(),
    )
    .unwrap();
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn left_drag_orbits_at_constant_height() {
    // CAM-001 through the real input path.
    let page = open().await;
    let c = page.center().await;
    let before = page.observe().await;
    page.drag(0, c, (150, 0)).await;
    let after = page.observe().await;
    assert!(
        (after.eye.z - before.eye.z).abs() < 1e-9,
        "height changed: {} -> {}",
        before.eye.z,
        after.eye.z
    );
    // 150 px × 0.006 rad/px; content follows the cursor, so the camera yaws the other way.
    let d = angle_delta(yaw(&after), yaw(&before));
    assert!((d + 0.9).abs() < 1e-6, "yaw changed by {d}, expected -0.9");
    assert!((after.pivot_distance() - before.pivot_distance()).abs() < 1e-9);
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn right_drag_pans_without_rotating() {
    let page = open().await;
    let c = page.center().await;
    let before = page.observe().await;
    page.drag(2, c, (-80, 40)).await;
    let after = page.observe().await;
    let d_eye = after.eye - before.eye;
    assert!(
        (d_eye - (after.pivot - before.pivot)).length() < 1e-9,
        "eye and pivot moved differently"
    );
    assert!(d_eye.length() > 0.1, "pan did not move the camera");
    assert!(
        (after.forward - before.forward).length() < 1e-12,
        "pan rotated the view"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn wheel_zooms_toward_the_point_under_the_cursor() {
    let page = open().await;
    let (cx, cy) = page.center().await;
    let (x, y) = (cx - 200, cy + 120);
    let (ox, oy) = page.canvas_origin().await;
    let target: [f64; 3] = serde_json::from_value(
        page.js(&format!(
            "return window.__basil.pick({}, {})",
            x as f64 - ox,
            y as f64 - oy
        ))
        .await,
    )
    .unwrap();
    let target = glam::DVec3::from(target);
    let before = page.observe().await;
    page.actions(json!([{
        "type": "wheel", "id": "wheel",
        "actions": [{ "type": "scroll", "x": x, "y": y, "deltaX": 0, "deltaY": -400, "origin": "viewport" }]
    }]))
    .await;
    let after = page.observe().await;
    // The cursor point becomes the pivot and the eye moves straight toward it (CAM-010).
    assert!(
        dist3(after.pivot, target) < 1e-6,
        "pivot {:?} != picked point {target:?}",
        after.pivot
    );
    assert!(
        dist3(after.eye, target) < dist3(before.eye, target) * 0.8,
        "did not zoom in"
    );
    let dir_before = (before.eye - target).normalize();
    let dir_after = (after.eye - target).normalize();
    assert!(
        (dir_after - dir_before).length() < 1e-9,
        "zoom did not move straight toward the cursor point"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn double_click_sets_the_pivot_without_moving_the_camera() {
    let page = open().await;
    let (cx, cy) = page.center().await;
    let (ox, oy) = page.canvas_origin().await;
    let picked: [f64; 3] = serde_json::from_value(
        page.js(&format!(
            "return window.__basil.pick({}, {})",
            cx as f64 - ox,
            cy as f64 - oy
        ))
        .await,
    )
    .unwrap();
    // Select the element first (a click selects it and pivots on its center). ChromeDriver
    // counts a second click as a double-click only if it is dispatched soon after the first,
    // and on a slow software-rendered page the work of selecting can delay it past that window.
    // With the element already selected, the double-click itself changes nothing until it lands.
    page.focus_canvas().await;
    let before = page.observe().await;
    assert!(
        dist3(before.pivot, glam::DVec3::from(picked)) > 1e-3,
        "the selection pivot is already the picked point; the test would prove nothing"
    );
    // Even so, a busy CI runner sometimes delivers the two clicks as single clicks, which change
    // nothing here. Count the browser's own `dblclick` events so a double-click that never arrived
    // is retried, while one that arrived and was handled wrong still fails below.
    page.js(
        "window.__dblclicks = 0; document.getElementById('viewport') \
         .addEventListener('dblclick', () => window.__dblclicks++)",
    )
    .await;
    let click = |kind: &str| json!({ "type": kind, "button": 0 });
    for attempt in 1..=3 {
        page.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": cx, "y": cy, "origin": "viewport" },
                click("pointerDown"), click("pointerUp"), click("pointerDown"), click("pointerUp")
            ]
        }]))
        .await;
        if page.js("return window.__dblclicks").await.as_u64() > Some(0) {
            break;
        }
        assert!(
            attempt < 3,
            "the browser delivered no double-click in 3 tries"
        );
    }
    let after = page.observe().await;
    assert!(dist3(after.pivot, glam::DVec3::from(picked)) < 1e-6);
    assert!(
        dist3(after.eye, before.eye) < 1e-9,
        "double-click moved the camera"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn wasd_walks_at_constant_height() {
    let page = open().await;
    let (cx, cy) = page.center().await;
    // Click to focus the canvas, then hold W.
    page.actions(json!([{
        "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
        "actions": [
            { "type": "pointerMove", "x": cx, "y": cy, "origin": "viewport" },
            { "type": "pointerDown", "button": 0 }, { "type": "pointerUp", "button": 0 }
        ]
    }]))
    .await;
    let before = page.observe().await;
    page.hold("w", 12).await;
    let after = page.observe().await;
    assert!(
        (after.eye.z - before.eye.z).abs() < 1e-9,
        "walking changed height"
    );
    let walked = (after.eye - before.eye).truncate().length();
    assert!(walked > 1.0, "W did not move the camera (moved {walked} m)");
    page.close().await;
}

impl Page {
    async fn focus_canvas(&self) {
        let (cx, cy) = self.center().await;
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": cx, "y": cy, "origin": "viewport" },
                { "type": "pointerDown", "button": 0 }, { "type": "pointerUp", "button": 0 }
            ]
        }]))
        .await;
    }

    /// Hold `key` for at least `frames` animation frames, then release it.
    ///
    /// Counted in frames, not milliseconds: held-key motion advances by each frame's time
    /// capped at 0.1 s (so a stalled tab doesn't teleport the camera). Headless Chrome rendering
    /// in software on a CI runner stalls for 100-300 ms at times, so a 300 ms hold can get just
    /// one or two frames' worth of motion. A frame count gives about `frames` / 60 s of motion
    /// or more. There is no upper bound: the key stays down through WebDriver round trips, which
    /// can take seconds on a busy machine (see [`Page::track_turn`]).
    async fn hold(&self, key: &str, frames: u32) {
        let key_action = |kind: &str| {
            json!([{
                "type": "key", "id": "keyboard",
                "actions": [{ "type": kind, "value": key }]
            }])
        };
        self.actions(key_action("keyDown")).await;
        self.frames(frames).await;
        self.actions(key_action("keyUp")).await;
    }

    /// Start (or restart) summing the camera's yaw change frame by frame, read by
    /// [`Page::turned`]. Comparing yaw before and after can't tell a 200° left turn from a 160°
    /// right one, and a held key can turn that far; one frame turns at most 0.1 s × 90°/s.
    async fn track_turn(&self) {
        self.js("const yaw = () => { const f = window.__basil.observe().forward; return Math.atan2(f[1], f[0]); }; \
                 if (!window.__turn) { \
                   const t = window.__turn = { sample() { \
                     const y = yaw(); t.total += Math.atan2(Math.sin(y - t.last), Math.cos(y - t.last)); t.last = y; \
                   } }; \
                   requestAnimationFrame(function step() { t.sample(); requestAnimationFrame(step); }); \
                 } \
                 window.__turn.total = 0; window.__turn.last = yaw(); return 0")
            .await;
    }

    /// Radians turned (counterclockwise positive) since the last [`Page::track_turn`].
    async fn turned(&self) -> f64 {
        self.js("window.__turn.sample(); return window.__turn.total")
            .await
            .as_f64()
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn q_and_e_turn_in_place() {
    // CAM-019 through the real keyboard path.
    let page = open().await;
    page.focus_canvas().await;
    let before = page.observe().await;
    page.track_turn().await;
    page.hold("q", 12).await;
    let d = page.turned().await;
    let left = page.observe().await;
    assert!(dist3(left.eye, before.eye) < 1e-9, "turning moved the eye");
    assert!(
        d > 0.2,
        "Q should turn left (counterclockwise), turned {d} rad"
    );
    assert!(
        (left.pivot.z - before.pivot.z).abs() < 1e-9,
        "turning changed the pivot height"
    );
    page.track_turn().await;
    page.hold("e", 12).await;
    let d = page.turned().await;
    assert!(d < -0.2, "E should turn right, turned {d} rad");
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn r_and_f_move_vertically_and_home_frames_all() {
    let page = open().await;
    page.focus_canvas().await;
    let framed = page.observe().await;
    page.hold("r", 12).await;
    let up = page.observe().await;
    assert!(up.eye.z > framed.eye.z + 1.0, "R should rise");
    assert!(
        (up.eye.truncate() - framed.eye.truncate()).length() < 1e-9,
        "R moved horizontally"
    );
    page.hold("f", 24).await;
    assert!(
        page.observe().await.eye.z < up.eye.z - 1.0,
        "F should descend"
    );
    // The app starts framed, and orientation is unchanged, so Home returns to the initial view.
    page.press("\u{E011}").await;
    let again = page.observe().await;
    assert!(
        dist3(again.eye, framed.eye) < 1e-6 && dist3(again.pivot, framed.pivot) < 1e-6,
        "Home did not frame all"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn timeline_scrubbing_changes_what_exists() {
    // 4D: the sequence drawer is the timeline. Its ruler scrubs: Home/End jump to the ends of
    // the schedule. Then TIME-002 (time never moves the camera).
    let page = open().await;
    assert_eq!(
        page.js("return [document.querySelector('.panel.bar'), document.querySelector('.panel.help'), document.getElementById('time')].every(e => e === null)")
            .await,
        json!(true),
        "no separate timeline bar or cheat-sheet"
    );
    let slider = page.ruler().await;
    slider.send_keys(Key::Home).await.unwrap();
    page.frames(1).await;
    assert_eq!(page.count().await, 1, "only the foundation exists on day 0");
    let upcoming = page
        .js("return document.querySelectorAll('#entity-list li.upcoming').length")
        .await;
    assert_eq!(
        upcoming,
        json!(72),
        "panel should mark everything else as not yet installed"
    );
    slider.send_keys(Key::End).await.unwrap();
    page.frames(1).await;
    assert_eq!(
        page.count().await,
        71,
        "everything except the dismantled crane at the end"
    );
    let camera = page.observe().await;
    for _ in 0..5 {
        slider.send_keys(Key::PageDown).await.unwrap();
    }
    // Clicking the ruler jumps to the day under the pointer.
    let day = page
        .js("const r = document.querySelector('#seq-canvas .seq-ruler').getBoundingClientRect(); return [r.left + 260, r.top + r.height / 2]")
        .await;
    let before = page.js("return window.__basil.time()").await;
    page.click_client((day[0].as_f64().unwrap(), day[1].as_f64().unwrap()))
        .await;
    assert_ne!(
        page.js("return window.__basil.time()").await,
        before,
        "the ruler scrubs"
    );
    page.frames(1).await;
    assert_eq!(
        page.observe().await,
        camera,
        "changing time moved the camera"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn idle_viewer_draws_no_frames() {
    let page = open().await;
    page.frames(5).await;
    let a = page.frames_drawn().await;
    page.frames(30).await;
    assert_eq!(page.frames_drawn().await, a, "idle viewer kept rendering");
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn survey_scale_coordinates_render_identically() {
    // REN-003 and CAM-017 end to end: move the project to UTM coordinates.
    let page = open().await;
    page.driver
        .find(By::Id("toggle-grid"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap(); // axes exist only near the origin
    let hide = "document.querySelectorAll('.panel').forEach(p => p.style.visibility = 'hidden')";
    let show = "document.querySelectorAll('.panel').forEach(p => p.style.visibility = '')";
    page.js(hide).await;
    page.frames(3).await;
    let (_, _, local) = page.canvas_rgba().await;
    page.js(show).await;
    page.driver
        .find(By::Id("toggle-coords"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.js(hide).await;
    page.frames(3).await;
    let (_, _, utm) = page.canvas_rgba().await;
    let o = page.observe().await;
    assert!(
        o.eye.x > 600_000.0 && o.eye.y > 4_000_000.0,
        "not at UTM coordinates: {:?}",
        o.eye
    );
    let changed = local
        .chunks(4)
        .zip(utm.chunks(4))
        .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 3))
        .count();
    let fraction = changed as f64 / (local.len() / 4) as f64;
    assert!(
        fraction < 0.001,
        "{:.3}% of pixels changed when moving to UTM",
        fraction * 100.0
    );

    let c = page.center().await;
    page.drag(0, c, (-220, 0)).await;
    assert_eq!(
        page.observe().await.eye.z,
        o.eye.z,
        "orbit changed height at survey scale"
    );
    page.close().await;
}

impl Page {
    async fn text(&self, id: &str) -> String {
        self.js(&format!(
            "return document.getElementById('{id}').textContent"
        ))
        .await
        .as_str()
        .unwrap_or_default()
        .to_string()
    }

    /// Pixels close to the 3D selection color.
    /// Pixels in the selection's magenta (wash or ink), a hue nothing else in the scene uses.
    /// Texts of the visible dimension labels over the viewport.
    async fn dimension_labels(&self) -> Value {
        self.js("return [...document.querySelectorAll('#dimensions .dim-label')].filter(e => !e.hidden).map(e => e.textContent)")
            .await
    }

    async fn highlighted_pixels(&self) -> usize {
        let (_, _, rgba) = self.canvas_rgba().await;
        rgba.chunks(4)
            .filter(|p| {
                let (r, g, b) = (p[0] as i32, p[1] as i32, p[2] as i32);
                r > 120 && r > g + 60 && b > g + 30
            })
            .count()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn entity_panel_lists_selects_and_highlights() {
    let page = open().await;
    let names = page
        .js("return [...document.querySelectorAll('#entity-list .name')].map(n => n.textContent)")
        .await;
    let names: Vec<String> = serde_json::from_value(names).unwrap();
    assert_eq!(names.len(), 73);
    assert_eq!(
        names[0], "Foundation slab",
        "groups and rows are in installation order"
    );
    assert_eq!(names.last().unwrap(), "Supply air shaft");
    // Each row leads with its type's icon: no install numbers, status dots or summary line.
    let kinds = page
        .js("return [...document.querySelectorAll('#entity-list li[data-id] .kind')].map(k => k.dataset.kind)")
        .await;
    let kinds: Vec<String> = serde_json::from_value(kinds).unwrap();
    assert_eq!(kinds.len(), 73, "every row shows its type");
    assert_eq!(kinds[0], "footing");
    assert_eq!(kinds.last().unwrap(), "duct");
    assert_eq!(
        page.js("return document.querySelectorAll('#entity-list .seq, #entity-list .dot, #entity-summary').length")
            .await,
        json!(0)
    );
    let colors = page
        .js("return new Set([...document.querySelectorAll('#entity-list .kind')].map(k => getComputedStyle(k).color)).size")
        .await;
    assert!(
        colors.as_u64().unwrap() >= 10,
        "types differ by color: {colors}"
    );
    let width = page
        .js("return document.querySelector('#entity-list .kind svg').getBoundingClientRect().width")
        .await;
    assert!(
        width.as_f64().unwrap() >= 12.0,
        "the icon is drawn: {width}"
    );
    assert_eq!(page.highlighted_pixels().await, 0, "nothing selected yet");

    // Select the roof plant by clicking its row.
    let row = page
        .driver
        .find(By::XPath(
            "//ol[@id='entity-list']//li[.//span[@class='name' and text()='Roof plant']]//button",
        ))
        .await
        .unwrap();
    row.click().await.unwrap();
    page.frames(3).await;
    assert_eq!(
        page.js("return document.getElementById('entity-detail').hidden")
            .await,
        json!(false)
    );
    let detail = page.text("entity-detail").await;
    for expected in ["Roof plant", "of 73", "In place"] {
        assert!(
            detail.contains(expected),
            "detail is missing {expected:?}: {detail}"
        );
    }
    // Details are editable fields.
    assert_eq!(page.field("material").await, "Packaged rooftop air handler");
    assert_eq!(page.field("cost").await, "85000");
    assert_eq!(
        page.js("return window.__basil.highlight()").await,
        json!(46)
    );
    assert!(
        page.highlighted_pixels().await > 100,
        "selected entity is not highlighted in 3D"
    );
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e");
    std::fs::create_dir_all(&out).unwrap();
    let shot = page.driver.screenshot_as_png().await.unwrap();
    std::fs::write(out.join("entity-panel.png"), shot).unwrap();
    // Selecting moves the orbit pivot to the entity, without moving the camera.
    let center = glam::DVec3::new(-6.0, -2.0, 0.1 + 12.0 + 1.25);
    let selected = page.observe().await;
    assert!(
        dist3(selected.pivot, center) < 1e-9,
        "pivot {:?} is not the roof plant center",
        selected.pivot
    );

    // Zoom to frames it.
    page.driver
        .find(By::Id("detail-zoom"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(2).await;
    let zoomed = page.observe().await;
    assert!(
        zoomed.pivot_distance() < selected.pivot_distance() / 2.0,
        "zoom-to did not move closer"
    );

    // Clearing the selection removes the highlight.
    page.driver
        .find(By::Id("detail-close"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(3).await;
    assert_eq!(
        page.js("return window.__basil.highlight()").await,
        Value::Null
    );
    assert_eq!(
        page.js("return document.getElementById('entity-detail').hidden")
            .await,
        json!(true)
    );
    assert_eq!(page.highlighted_pixels().await, 0);
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn space_plays_and_pauses_the_schedule() {
    let page = open().await;
    let time = || async {
        page.js("return window.__basil.time()")
            .await
            .as_f64()
            .unwrap()
    };
    let space = json!([{
        "type": "key", "id": "keyboard",
        "actions": [{ "type": "keyDown", "value": " " }, { "type": "keyUp", "value": " " }]
    }]);

    // Start from day 0. The viewer opens 40 schedule days (2 s of playback) before the end, and
    // each frame plays its own duration (up to 0.1 s). Headless Chrome rendering in software
    // plays back at 10-20 fps, slower on a busy CI runner, so the ~22 frames below could reach
    // the end, which stops playback by design.
    page.ruler().await.send_keys(Key::Home).await.unwrap();
    page.frames(1).await;

    // Give a button keyboard focus first: Space must play, not "click" that button too.
    let grid = page.driver.find(By::Id("toggle-grid")).await.unwrap();
    grid.click().await.unwrap();
    let grid_state = grid.attr("aria-pressed").await.unwrap();

    let t0 = time().await;
    page.actions(space.clone()).await;
    page.frames(20).await;
    let t1 = time().await;
    assert!(t1 > t0, "Space did not start playback ({t0} -> {t1})");
    assert_eq!(page.text("play").await, "❚❚");
    assert_eq!(
        grid.attr("aria-pressed").await.unwrap(),
        grid_state,
        "Space also clicked the focused button"
    );

    page.actions(space).await;
    let t2 = time().await;
    page.frames(20).await;
    assert_eq!(time().await, t2, "Space did not pause playback");
    assert_eq!(page.text("play").await, "▶");
    page.close().await;
}

impl Page {
    async fn press(&self, key: &str) {
        self.actions(json!([{
            "type": "key", "id": "keyboard",
            "actions": [{ "type": "keyDown", "value": key }, { "type": "keyUp", "value": key }]
        }]))
        .await;
    }

    /// Move the pointer (no buttons) to a canvas-relative CSS position.
    async fn hover(&self, x: f64, y: f64) {
        let origin = self.js("const r = document.getElementById('viewport').getBoundingClientRect(); return [r.left, r.top]").await;
        let (ox, oy) = (origin[0].as_f64().unwrap(), origin[1].as_f64().unwrap());
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [{ "type": "pointerMove", "x": (ox + x).round() as i64, "y": (oy + y).round() as i64, "origin": "viewport" }]
        }]))
        .await;
    }

    async fn view_mode(&self) -> String {
        self.js("return window.__basil.viewMode()")
            .await
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn save_screenshot(&self, name: &str) {
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(
            out.join(name),
            self.driver.screenshot_as_png().await.unwrap(),
        )
        .unwrap();
    }

    /// Pixels with clearly saturated color (not grays).
    async fn saturated_pixels(&self) -> usize {
        let (_, _, rgba) = self.canvas_rgba().await;
        rgba.chunks(4)
            .filter(|p| p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap() > 60)
            .count()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn display_switcher_and_hotkeys_select_modes() {
    let page = open().await;
    assert_eq!(page.view_mode().await, "inspect");
    for want in ["render", "wireframe", "inspect"] {
        page.click_css(&format!("#display [data-mode={want}]"))
            .await;
        assert_eq!(page.view_mode().await, want, "the switcher picks {want}");
        assert_eq!(
            page.js(&format!(
                "return document.querySelector('#display [data-mode={want}]').getAttribute('aria-pressed')"
            ))
            .await,
            json!("true"),
            "and shows it"
        );
    }
    for (key, want) in [
        ("1", "wireframe"),
        ("3", "render"),
        ("2", "inspect"),
        ("v", "render"),
        ("v", "wireframe"),
    ] {
        page.press(key).await;
        assert_eq!(page.view_mode().await, want, "after pressing {key}");
    }
    assert_eq!(
        page.js("return document.querySelector('#display [data-mode=wireframe]').getAttribute('aria-pressed')")
            .await,
        json!("true")
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn wireframe_colors_faces_by_system() {
    let page = open().await;
    page.press("1").await;
    assert_eq!(
        page.js("return document.getElementById('legend').hidden")
            .await,
        json!(true)
    );
    page.save_screenshot("wireframe.png").await;
    let plain = page.saturated_pixels().await;

    page.press("c").await;
    page.frames(2).await;
    assert_eq!(
        page.js("return window.__basil.colorBy()").await,
        json!(true)
    );
    let legend = page.text("legend").await;
    for system in [
        "Structural",
        "Domestic cold water",
        "Domestic hot water",
        "Sanitary waste",
        "HVAC",
        "Electrical",
        "Architectural",
        "Temporary works",
    ] {
        assert!(
            legend.contains(system),
            "legend is missing {system}: {legend}"
        );
    }
    page.save_screenshot("wireframe-systems.png").await;
    let colored = page.saturated_pixels().await;
    assert!(
        colored > plain * 2 + 500,
        "system colors not visible: {plain} -> {colored} saturated pixels"
    );

    // C again returns to plain wireframe.
    page.press("c").await;
    assert_eq!(
        page.js("return document.getElementById('legend').hidden")
            .await,
        json!(true)
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn inspect_hover_shows_cost_and_placement_order() {
    let page = open().await;
    // Collapse the timeline for a taller viewport and step in toward the roof plant: from the
    // default view, its 2.5 m height is otherwise too short on screen to be dimensioned
    // (dimensions under 16 px are left out).
    page.press("l").await;
    page.zoom_toward("Roof plant").await;
    let at = page
        .js("return window.__basil.screenOf('Roof plant')")
        .await;
    let (x, y, id) = (
        at[0].as_f64().unwrap(),
        at[1].as_f64().unwrap(),
        at[2].clone(),
    );
    page.hover(x, y).await;
    assert_eq!(
        page.js("return window.__basil.hover()").await,
        id,
        "hovered entity"
    );
    assert_eq!(
        page.js("return document.getElementById('tooltip').hidden")
            .await,
        json!(false)
    );
    let tip = page.text("tooltip").await;
    for expected in [
        "Roof plant",
        "HVAC",
        "Cost $85,000",
        "Placement #",
        "of 73",
        "In place",
    ] {
        assert!(
            tip.contains(expected),
            "tooltip is missing {expected:?}: {tip}"
        );
    }
    let row = page.js("return document.querySelector('#entity-list li[data-hovered=\"true\"] .name').textContent").await;
    assert_eq!(row, json!("Roof plant"), "the panel row follows the hover");
    // The roof plant is dimensioned: width, depth, height, drawn in 3D and labeled.
    let dims = json!(["6.00 m", "5.00 m", "2.50 m"]);
    assert_eq!(page.js("return window.__basil.dimensions()").await, dims);
    page.frames(2).await;
    assert_eq!(
        page.dimension_labels().await,
        dims,
        "dimension text on screen"
    );
    page.save_screenshot("inspect-hover.png").await;

    // Ghosted (not yet installed) entities are hoverable too.
    page.press("l").await; // expand the timeline to scrub it
    page.ruler().await.send_keys(Key::Home).await.unwrap();
    let at = page
        .js("return window.__basil.screenOf('Roof plant')")
        .await;
    let (x, y) = (at[0].as_f64().unwrap(), at[1].as_f64().unwrap());
    page.hover(x, y).await;
    let tip = page.text("tooltip").await;
    assert!(
        tip.contains("Roof plant") && tip.contains("Not yet installed"),
        "ghost tooltip: {tip}"
    );

    // Leaving the viewport (onto the entity panel) clears it.
    let width = page
        .js("return document.getElementById('viewport').clientWidth")
        .await
        .as_f64()
        .unwrap();
    page.hover(width + 100.0, y).await;
    assert_eq!(
        page.js("return document.getElementById('tooltip').hidden")
            .await,
        json!(true)
    );
    assert_eq!(page.js("return window.__basil.hover()").await, Value::Null);
    page.frames(2).await;
    assert_eq!(
        page.dimension_labels().await,
        json!([]),
        "dimensions go with the hover"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn hover_dimensions_in_every_mode() {
    let page = open().await;
    page.press("l").await; // a taller viewport (see inspect_hover_shows_cost_and_placement_order)
    page.zoom_toward("Roof plant").await;
    let at = page
        .js("return window.__basil.screenOf('Roof plant')")
        .await;
    let (x, y) = (at[0].as_f64().unwrap(), at[1].as_f64().unwrap());
    for (key, mode) in [("1", "wireframe"), ("3", "render")] {
        page.press(key).await;
        page.hover(x, y).await;
        page.frames(2).await;
        assert_eq!(page.view_mode().await, mode);
        assert_eq!(
            page.js("return document.getElementById('tooltip').hidden")
                .await,
            json!(false),
            "{mode}: hovering shows the details"
        );
        assert!(page.text("tooltip").await.contains("Roof plant"));
        assert_eq!(
            page.dimension_labels().await,
            json!(["6.00 m", "5.00 m", "2.50 m"]),
            "{mode}: hovering dimensions the element"
        );
        page.save_screenshot(&format!("{mode}-hover.png")).await;
        page.hover(x + 400.0, 8.0).await;
    }
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn render_mode_is_a_shaded_drawing_on_paper() {
    let page = open().await;
    let (w, h, inspect) = page.canvas_rgba().await;
    page.press("3").await;
    page.frames(3).await;
    page.save_screenshot("render.png").await;
    let (_, _, lit) = page.canvas_rgba().await;
    let px = |img: &[u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [img[i], img[i + 1], img[i + 2]]
    };
    // Still paper at the top: warm off-white, no sky.
    let top = px(&lit, w / 2, 2);
    assert!(
        top.iter().all(|c| *c > 200) && top[0] >= top[2],
        "top of the frame should be paper, got {top:?}"
    );
    // Shading and hatching make it differ from the inspect drawing.
    let changed = inspect
        .chunks(4)
        .zip(lit.chunks(4))
        .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 12))
        .count();
    assert!(
        changed > (w * h / 50) as usize,
        "render mode should look different from inspect ({changed} pixels changed)"
    );
    page.close().await;
}

// ------------------------------------------------------------------ edit tools

const CONTROL: &str = "\u{E009}";
const SHIFT: &str = "\u{E008}";
const ALT: &str = "\u{E00A}";
const ESCAPE: &str = "\u{E00C}";

impl Page {
    /// One wheel step in toward an element (the cursor point becomes the pivot).
    async fn zoom_toward(&self, name: &str) {
        let at = self
            .js(&format!("return window.__basil.screenOf('{name}')"))
            .await;
        let (ox, oy) = self.canvas_origin().await;
        let (x, y) = (
            (ox + at[0].as_f64().unwrap()).round() as i64,
            (oy + at[1].as_f64().unwrap()).round() as i64,
        );
        self.actions(json!([{
            "type": "wheel", "id": "wheel",
            "actions": [{ "type": "scroll", "x": x, "y": y, "deltaX": 0, "deltaY": -120, "origin": "viewport" }]
        }]))
        .await;
    }

    async fn canvas_origin(&self) -> (f64, f64) {
        let o = self.js("const r = document.getElementById('viewport').getBoundingClientRect(); return [r.left, r.top]").await;
        (o[0].as_f64().unwrap(), o[1].as_f64().unwrap())
    }

    async fn pose(&self, name: &str) -> basil_core::Pose {
        serde_json::from_value(
            self.js(&format!("return window.__basil.pose('{name}')"))
                .await,
        )
        .unwrap()
    }

    /// Canvas-relative screen point on the selected entity's gizmo, plus the arm length.
    /// Whether the element with this id is hidden.
    async fn hidden(&self, id: &str) -> bool {
        self.js(&format!("return document.getElementById('{id}').hidden"))
            .await
            .as_bool()
            .unwrap()
    }

    async fn handle_point(&self, handle: &str, along: f64) -> (f64, f64, f64) {
        let v = self
            .js(&format!(
                "return window.__basil.handlePoint('{handle}', {along})"
            ))
            .await;
        (
            v[0].as_f64().unwrap(),
            v[1].as_f64().unwrap(),
            v[2].as_f64().unwrap(),
        )
    }

    async fn click_canvas(&self, x: f64, y: f64) {
        let (ox, oy) = self.canvas_origin().await;
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": (ox + x).round() as i64, "y": (oy + y).round() as i64, "origin": "viewport" },
                { "type": "pointerDown", "button": 0 }, { "type": "pointerUp", "button": 0 }
            ]
        }]))
        .await;
    }

    /// Drag with the primary button between canvas-relative points, optionally holding Shift.
    /// Drag on the canvas. `free` holds Alt (no snapping).
    async fn drag_canvas(&self, from: (f64, f64), to: (f64, f64), free: bool) {
        let (ox, oy) = self.canvas_origin().await;
        let at = |p: (f64, f64)| ((ox + p.0).round() as i64, (oy + p.1).round() as i64);
        let (a, b) = (at(from), at(to));
        let pointer = json!({
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": a.0, "y": a.1, "origin": "viewport" },
                { "type": "pointerDown", "button": 0 },
                { "type": "pointerMove", "x": b.0, "y": b.1, "origin": "viewport", "duration": 250 },
                { "type": "pointerUp", "button": 0 }
            ]
        });
        if free {
            // Key and pointer sources advance tick by tick: Alt is held across the drag.
            let keys = json!({
                "type": "key", "id": "keyboard",
                "actions": [
                    { "type": "keyDown", "value": ALT }, { "type": "pause" }, { "type": "pause" },
                    { "type": "keyUp", "value": ALT }
                ]
            });
            self.actions(json!([keys, pointer])).await;
        } else {
            self.actions(json!([pointer])).await;
        }
    }

    /// Press on the canvas and leave the button down (finish with `release`).
    async fn press_canvas(&self, at: (f64, f64)) {
        let (ox, oy) = self.canvas_origin().await;
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": (ox + at.0).round() as i64, "y": (oy + at.1).round() as i64, "origin": "viewport" },
                { "type": "pointerDown", "button": 0 }
            ]
        }]))
        .await;
    }

    /// Move the pointer over the canvas (buttons as they are).
    async fn move_canvas(&self, to: (f64, f64)) {
        let (ox, oy) = self.canvas_origin().await;
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": (ox + to.0).round() as i64, "y": (oy + to.1).round() as i64, "origin": "viewport", "duration": 30 }
            ]
        }]))
        .await;
    }

    async fn release(&self) {
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [{ "type": "pointerUp", "button": 0 }]
        }]))
        .await;
    }

    async fn click_css(&self, css: &str) {
        self.driver
            .find(By::Css(css))
            .await
            .unwrap_or_else(|e| panic!("{css}: {e}"))
            .click()
            .await
            .unwrap();
        self.frames(1).await;
    }

    async fn screen_of_point(&self, p: DVec3) -> (f64, f64) {
        let v = self
            .hook(&format!("screenOfPoint({}, {}, {})", p.x, p.y, p.z))
            .await;
        (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
    }

    async fn chord(&self, keys: &[&str]) {
        let mut actions: Vec<Value> = keys
            .iter()
            .map(|k| json!({ "type": "keyDown", "value": k }))
            .collect();
        actions.extend(
            keys.iter()
                .rev()
                .map(|k| json!({ "type": "keyUp", "value": k })),
        );
        self.actions(json!([{ "type": "key", "id": "keyboard", "actions": actions }]))
            .await;
    }

    async fn select_by_click(&self, name: &str) {
        let at = self
            .js(&format!("return window.__basil.screenOf('{name}')"))
            .await;
        self.click_canvas(at[0].as_f64().unwrap(), at[1].as_f64().unwrap())
            .await;
    }

    async fn disabled(&self, id: &str) -> bool {
        self.js(&format!("return document.getElementById('{id}').disabled"))
            .await
            == json!(true)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn click_selects_in_the_viewport_and_escape_clears() {
    let page = open().await;
    assert!(page.disabled("tool-move").await, "tools need a selection");
    page.select_by_click("Roof plant").await;
    assert_eq!(
        page.js("return window.__basil.highlight()").await,
        json!(46)
    );
    assert!(page.text("entity-detail").await.contains("Roof plant"));
    assert!(!page.disabled("tool-move").await);
    page.press(ESCAPE).await;
    assert_eq!(
        page.js("return window.__basil.highlight()").await,
        Value::Null
    );
    assert!(page.disabled("tool-move").await);
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn move_tool_drags_along_an_axis_with_undo_and_snapping() {
    let page = open().await;
    page.select_by_click("Roof plant").await;
    let before = page.pose("Roof plant").await;
    let from = page.handle_point("x", 0.0).await;
    let to = page.handle_point("x", 3.0).await;
    page.drag_canvas((from.0, from.1), (to.0, to.1), true).await;
    let after = page.pose("Roof plant").await;
    let dx = after.origin.x - before.origin.x;
    assert!((dx - 3.0).abs() < 0.3, "moved {dx} m along X, expected ~3");
    assert_eq!(
        (after.origin.y, after.origin.z),
        (before.origin.y, before.origin.z),
        "X arrow moved off-axis"
    );
    assert_eq!((after.rotation, after.size), (before.rotation, before.size));
    page.save_screenshot("move-tool.png").await;

    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.pose("Roof plant").await,
        before,
        "undo restores the exact pose"
    );
    page.chord(&[CONTROL, SHIFT, "z"]).await;
    assert_eq!(page.pose("Roof plant").await, after, "redo re-applies it");

    // Without Alt, a move snaps: onto another element's snap point if one is in reach, else
    // to 0.1 m steps.
    let from = page.handle_point("y", 0.0).await;
    let to = page.handle_point("y", 1.87).await;
    page.press_canvas((from.0, from.1)).await;
    page.move_canvas((to.0, to.1)).await;
    let object_snap = page.hook("snap()").await;
    // Mid-drag, the readout beside the pointer says how far it has gone.
    page.frames(2).await;
    let readout = page.hook("readout()").await;
    let shown = !page.hidden("gizmo-readout").await;
    page.release().await;
    page.frames(2).await;
    assert!(
        readout.as_str().is_some_and(|t| t.starts_with("Y ")),
        "readout {readout}"
    );
    assert!(shown, "the readout is shown while dragging");
    assert!(page.hook("readout()").await.is_null());
    assert!(page.hidden("gizmo-readout").await, "and hidden after");
    let snapped = page.pose("Roof plant").await;
    let dy = (snapped.origin.y - after.origin.y) * 10.0;
    assert!(
        !object_snap.is_null() || ((dy - dy.round()).abs() < 1e-6 && dy.abs() > 0.5),
        "snapped move {} m is not a multiple of 0.1",
        dy / 10.0
    );
    assert_eq!(
        (snapped.origin.x, snapped.origin.z),
        (after.origin.x, after.origin.z),
        "Y arrow moved off-axis"
    );

    // The XY square drags in two axes at once.
    let from = page.handle_point("plane-z", 0.0).await;
    let to = (from.0 + 60.0, from.1 + 25.0);
    page.drag_canvas((from.0, from.1), to, true).await;
    let planar = page.pose("Roof plant").await;
    assert_eq!(
        planar.origin.z, snapped.origin.z,
        "the XY square keeps the height"
    );
    assert!(
        (planar.origin.x - snapped.origin.x).abs() > 0.1
            && (planar.origin.y - snapped.origin.y).abs() > 0.1,
        "moved in X and Y: {:?}",
        planar.origin - snapped.origin
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn rotate_and_scale_tools() {
    let page = open().await;
    page.select_by_click("Roof plant").await;
    let before = page.pose("Roof plant").await;

    page.press("g").await;
    assert_eq!(
        page.js("return window.__basil.tool()").await,
        json!("Rotate")
    );
    assert_eq!(
        page.js("return document.getElementById('tool-rotate').getAttribute('aria-pressed')")
            .await,
        json!("true")
    );
    page.save_screenshot("rotate-tool.png").await;
    let from = page.handle_point("ring-z", 0.0).await;
    let to = page.handle_point("ring-z", 0.6).await;
    page.drag_canvas((from.0, from.1), (to.0, to.1), false)
        .await;
    let turned = page.pose("Roof plant").await;
    let (yaw0, _, _) = before.rotation.to_euler(glam::EulerRot::ZYX);
    let (yaw1, pitch, roll) = turned.rotation.to_euler(glam::EulerRot::ZYX);
    // A ~0.6 rad drag snaps to 30°.
    assert!(
        (yaw1 - yaw0 - std::f64::consts::FRAC_PI_6).abs() < 1e-9,
        "turned {} rad about Z, expected 30° exactly",
        yaw1 - yaw0
    );
    assert!(
        pitch.abs() < 1e-9 && roll.abs() < 1e-9,
        "the Z ring tilted the element"
    );
    assert_eq!(
        (turned.origin, turned.size),
        (before.origin, before.size),
        "rotation is about the center"
    );

    page.press("g").await;
    assert_eq!(
        page.js("return window.__basil.tool()").await,
        json!("Scale")
    );
    let (cx, cy, arm) = page.handle_point("center", 0.0).await;
    let stage = page.screen_of_point(turned.origin).await;
    assert!(
        (stage.0 - cx).hypot(stage.1 - cy) < 1.0,
        "the center point is the element's middle"
    );
    // There is no uniform scaling: dragging the middle orbits the view and leaves the size.
    page.drag_canvas((cx, cy), (cx + 50.0, cy + 20.0), false)
        .await;
    assert_eq!(page.pose("Roof plant").await.size, turned.size);
    // The +X handle moves the +X face only: the -X face stays where it was.
    let x_face = |p: &basil_core::Pose, side: f64| {
        p.origin + p.rotation * DVec3::X * (side * p.size.x / 2.0)
    };
    let from = page.handle_point("face+x", 0.0).await;
    // A third of an arm (tens of pixels, so whole-pixel pointer positions hardly matter).
    let to = page.handle_point("face+x", 0.3 * arm).await;
    page.drag_canvas((from.0, from.1), (to.0, to.1), true).await;
    let scaled = page.pose("Roof plant").await;
    assert!(
        (scaled.size.x - turned.size.x - 0.3 * arm).abs() < 0.06 * arm,
        "stretched X by {}, expected ~{}",
        scaled.size.x - turned.size.x,
        0.3 * arm
    );
    assert_eq!(
        (scaled.size.y, scaled.size.z, scaled.rotation),
        (turned.size.y, turned.size.z, turned.rotation),
        "scale changed other axes"
    );
    assert!(
        (x_face(&scaled, -1.0) - x_face(&turned, -1.0)).length() < 1e-9,
        "the opposite face moved"
    );
    // And the -X handle the -X face, leaving +X where it is.
    let from = page.handle_point("face-x", 0.0).await;
    let to = page.handle_point("face-x", 0.3 * arm).await;
    page.drag_canvas((from.0, from.1), (to.0, to.1), true).await;
    let both = page.pose("Roof plant").await;
    assert!(
        (both.size.x - scaled.size.x - 0.3 * arm).abs() < 0.06 * arm,
        "{:?}",
        both.size
    );
    assert!((x_face(&both, 1.0) - x_face(&scaled, 1.0)).length() < 1e-9);
    let shown = page
        .js("return document.querySelector('#entity-detail [data-field=size][data-axis=\"0\"]').value")
        .await;
    assert!(
        (shown.as_str().unwrap().parse::<f64>().unwrap() - both.size.x).abs() < 1e-3,
        "details show the new size: {shown}"
    );
    page.save_screenshot("scale-tool.png").await;
    page.close().await;
}

// ------------------------------------------------------------------ groups, editing, sequence

impl Page {
    /// The value of a property field in the detail editor.
    async fn field(&self, key: &str) -> String {
        self.js(&format!(
            "return document.querySelector('#entity-detail [data-key=\"{key}\"][data-field=prop]').value"
        ))
        .await
        .as_str()
        .unwrap_or_default()
        .to_string()
    }

    /// Replace a detail-editor input's text and commit it with Enter.
    async fn type_into(&self, css: &str, text: &str) {
        // Like a person: focus the field, select what's there, type over it. (WebDriver's
        // clear() blurs the field, which would commit an empty value.)
        self.js(&format!(
            "const i = document.querySelector('{css}'); i.focus(); i.select();"
        ))
        .await;
        let input = self.driver.find(By::Css(css)).await.unwrap();
        input.send_keys(text).await.unwrap();
        input.send_keys(Key::Enter).await.unwrap();
        self.frames(2).await;
    }

    async fn click_row(&self, name: &str) {
        self.driver
            .find(By::XPath(format!(
                "//ol[@id='entity-list']//li[.//span[@class='name' and text()='{name}']]/button"
            )))
            .await
            .unwrap()
            .click()
            .await
            .unwrap();
        self.frames(2).await;
    }

    async fn group_names(&self) -> Vec<String> {
        serde_json::from_value(
            self.js("return [...document.querySelectorAll('#entity-list li.group .group-name')].map(n => n.textContent)")
                .await,
        )
        .unwrap()
    }

    async fn visible_rows(&self) -> u64 {
        self.js("return [...document.querySelectorAll('#entity-list li[data-id]')].filter(r => !r.hidden).length")
            .await
            .as_u64()
            .unwrap()
    }

    async fn hook(&self, call: &str) -> Value {
        self.js(&format!("return window.__basil.{call}")).await
    }

    /// Drag between two client (page) positions with the primary button.
    async fn drag_client(&self, from: (f64, f64), to: (f64, f64)) {
        let r = |v: f64| v.round() as i64;
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": r(from.0), "y": r(from.1), "origin": "viewport" },
                { "type": "pointerDown", "button": 0 },
                { "type": "pointerMove", "x": r((from.0 + to.0) / 2.0), "y": r((from.1 + to.1) / 2.0), "origin": "viewport", "duration": 120 },
                { "type": "pointerMove", "x": r(to.0), "y": r(to.1), "origin": "viewport", "duration": 120 },
                { "type": "pointerUp", "button": 0 }
            ]
        }]))
        .await;
    }

    async fn click_client(&self, at: (f64, f64)) {
        self.actions(json!([{
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pointerMove", "x": at.0.round() as i64, "y": at.1.round() as i64, "origin": "viewport" },
                { "type": "pointerDown", "button": 0 }, { "type": "pointerUp", "button": 0 }
            ]
        }]))
        .await;
    }

    /// The timeline's ruler (the scrubber), focused.
    async fn ruler(&self) -> WebElement {
        self.js("document.querySelector('#seq-canvas .seq-ruler').focus()")
            .await;
        self.driver
            .find(By::Css("#seq-canvas .seq-ruler"))
            .await
            .unwrap()
    }

    async fn seq_point(&self, name: &str, part: &str) -> (f64, f64) {
        let p = self.hook(&format!("seqPoint('{name}', '{part}')")).await;
        (p[0].as_f64().unwrap(), p[1].as_f64().unwrap())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn groups_nest_and_elements_move_between_them() {
    let page = open().await;
    let groups = page.group_names().await;
    assert_eq!(
        groups[..7],
        [
            "Substructure",
            "Temporary works",
            "Level 1",
            "Structure",
            "Services",
            "Finishes",
            "Level 2"
        ],
        "nested groups in installation order: {groups:?}"
    );
    assert_eq!(page.visible_rows().await, 73);

    // Collapsing Level 1 hides everything in it (and in its nested groups).
    let caret = "//li[contains(@class,'group')][.//span[@class='group-name' and text()='Level 1']]/button[@class='caret']";
    page.driver
        .find(By::XPath(caret))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(1).await;
    assert_eq!(page.visible_rows().await, 73 - 21);
    page.driver
        .find(By::XPath(caret))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(1).await;
    assert_eq!(page.visible_rows().await, 73);

    // A new group, named in place.
    page.driver
        .find(By::Id("new-group"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(1).await;
    page.type_into("#entity-detail [data-field=group-name]", "Facade")
        .await;
    assert!(page.group_names().await.contains(&"Facade".to_string()));

    // Move the lobby wall into it with the editor's group picker.
    page.click_row("Lobby feature wall").await;
    let picker = page
        .driver
        .find(By::Css("#entity-detail select[data-field=group]"))
        .await
        .unwrap();
    thirtyfour::components::SelectElement::new(&picker)
        .await
        .unwrap()
        .select_by_visible_text("Facade")
        .await
        .unwrap();
    page.frames(2).await;
    assert_eq!(
        page.hook("groupOf('Lobby feature wall')").await,
        json!("Facade")
    );
    page.save_screenshot("groups.png").await;

    // One undo puts it back.
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.hook("groupOf('Lobby feature wall')").await,
        json!("Level 1 › Finishes")
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn details_are_editable_and_undoable() {
    let page = open().await;
    page.click_row("Roof plant").await;
    page.type_into(
        "#entity-detail [data-key=material][data-field=prop]",
        "Packaged rooftop unit, 40 t",
    )
    .await;
    assert_eq!(
        page.hook("property('Roof plant', 'material')").await,
        json!("Packaged rooftop unit, 40 t")
    );
    page.type_into("#entity-detail [data-key=cost][data-field=prop]", "90000")
        .await;
    assert_eq!(
        page.hook("property('Roof plant', 'cost')").await,
        json!("$90,000")
    );
    let total = page
        .js("return [...document.querySelectorAll('#entity-list li.group')].find(g => g.querySelector('.group-name').textContent === 'Roof').querySelector('.cost').textContent")
        .await;
    assert_eq!(
        total,
        json!("$153k"),
        "the group total follows the new cost"
    );

    // A new property.
    page.type_into("#entity-detail [data-field=new-key]", "Supplier")
        .await;
    page.type_into("#entity-detail [data-field=new-value]", "Carrier")
        .await;
    assert_eq!(
        page.hook("property('Roof plant', 'supplier')").await,
        json!("Carrier")
    );
    page.save_screenshot("details.png").await;

    // Undo walks back one edit at a time: the new property, then the cost, then the material.
    page.chord(&[CONTROL, "z"]).await;
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.hook("property('Roof plant', 'supplier')").await,
        Value::Null
    );
    assert_eq!(
        page.hook("property('Roof plant', 'cost')").await,
        json!("$85,000")
    );
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.hook("property('Roof plant', 'material')").await,
        json!("Packaged rooftop air handler")
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn sequence_editor_links_reschedules_and_unlinks() {
    let page = open().await;
    // Open by default: it's the timeline. L collapses it to its header and back.
    let collapsed = "return document.getElementById('sequence').classList.contains('collapsed')";
    assert_eq!(page.js(collapsed).await, json!(false));
    page.press("l").await;
    assert_eq!(page.js(collapsed).await, json!(true));
    page.press("l").await;
    assert_eq!(page.js(collapsed).await, json!(false));
    let nodes = page
        .js("return document.querySelectorAll('#seq-canvas .seq-node').length")
        .await;
    assert_eq!(nodes, json!(73));
    // A grid of day cells under the nodes, each node colored by its system, with a legend.
    let cells = page
        .js("return document.querySelectorAll('#seq-canvas .seq-ruler .day').length")
        .await
        .as_f64()
        .unwrap();
    assert!(cells > 60.0, "{cells} day cells");
    assert_eq!(
        page.js("return document.querySelectorAll('#seq-canvas .seq-ruler .day.today').length")
            .await,
        json!(1),
        "today's cell is marked"
    );
    let colors = page
        .js("return new Set([...document.querySelectorAll('#seq-canvas .seq-node')].map(n => getComputedStyle(n.querySelector('.cell')).backgroundColor)).size")
        .await
        .as_f64()
        .unwrap();
    assert!(colors >= 4.0, "nodes in {colors} system colors");
    let legend = page
        .js("return [...document.querySelectorAll('#seq-legend .chip')].map(c => c.textContent)")
        .await;
    assert!(
        legend
            .as_array()
            .is_some_and(|l| l.contains(&json!("Structural")) && l.contains(&json!("HVAC"))),
        "legend {legend}"
    );
    let links = page.hook("links()").await.as_f64().unwrap();
    assert_eq!(
        page.js("return document.querySelectorAll('#seq-canvas .seq-link').length")
            .await
            .as_f64(),
        Some(links)
    );
    let day = 86_400.0;
    let start = |name: &'static str| {
        let page = &page;
        async move {
            page.hook(&format!("startOf('{name}')"))
                .await
                .as_f64()
                .unwrap()
        }
    };

    // Many to one: the cold water riser now also waits for the supply air shaft, so it moves to
    // the day after the shaft.
    let shaft = start("Supply air shaft").await;
    assert!(start("Cold water riser").await < shaft);
    page.hook("seqFocus('Supply air shaft', 'Cold water riser')")
        .await;
    let to = page.seq_point("Cold water riser", "center").await;
    let from = page.seq_point("Supply air shaft", "out").await;
    page.drag_client(from, to).await;
    assert_eq!(page.hook("links()").await.as_f64().unwrap(), links + 1.0);
    assert_eq!(
        start("Cold water riser").await,
        shaft + day,
        "pushed by the new link"
    );
    assert!(page.text("seq-message").await.contains("installs after"));
    page.save_screenshot("sequence-link.png").await;
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(page.hook("links()").await.as_f64().unwrap(), links);
    assert!(
        start("Cold water riser").await < shaft,
        "undo restores the date"
    );

    // A link that loops back is refused.
    page.hook("seqFocus('Roof plant', 'Roof slab')").await;
    let to = page.seq_point("Roof slab", "center").await;
    let from = page.seq_point("Roof plant", "out").await;
    page.drag_client(from, to).await;
    assert_eq!(page.hook("links()").await.as_f64().unwrap(), links);
    assert!(page.text("seq-message").await.contains("loop"));

    // Dragging a node reschedules it, by whole days.
    let before = start("Roof plant").await;
    page.hook("seqFocus('Roof plant', 'Roof plant')").await;
    let at = page.seq_point("Roof plant", "center").await;
    let day_px = page
        .js("return parseFloat(document.getElementById('seq-canvas').style.getPropertyValue('--day'))")
        .await
        .as_f64()
        .unwrap();
    page.drag_client(at, (at.0 + day_px * 10.0, at.1)).await;
    assert_eq!(start("Roof plant").await, before + 10.0 * day);

    // Click a link, then Delete.
    let mid = page.hook("linkPoint('Roof slab', 'Roof plant')").await;
    page.click_client((mid[0].as_f64().unwrap(), mid[1].as_f64().unwrap()))
        .await;
    page.press("\u{E017}").await; // Delete
    assert_eq!(page.hook("links()").await.as_f64().unwrap(), links - 1.0);
    page.close().await;
}

// ------------------------------------------------------------------ group box, blackprint, panels

impl Page {
    /// Fraction of canvas pixels in the group box's blue.
    async fn hull_blue(&self) -> f64 {
        let (w, h, rgba) = self.canvas_rgba().await;
        let blue = rgba
            .chunks(4)
            .filter(|p| p[2] as i32 > p[0] as i32 + 45 && p[2] as i32 > p[1] as i32 + 12)
            .count();
        blue as f64 / (w * h) as f64
    }

    async fn rect(&self, id: &str) -> (f64, f64, f64, f64) {
        let r = self
            .js(&format!(
                "const r = document.getElementById('{id}').getBoundingClientRect(); return [r.left, r.top, r.width, r.height]"
            ))
            .await;
        let n = |i: usize| r[i].as_f64().unwrap();
        (n(0), n(1), n(2), n(3))
    }

    async fn wait_ready(&self) {
        for _ in 0..200 {
            if self
                .js("return !!(window.__basil && window.__basil.ready)")
                .await
                == json!(true)
            {
                self.frames(2).await;
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("viewer never became ready after reload");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn clicking_a_group_shows_its_box_and_blackprint() {
    let page = open().await;
    let before = page.hull_blue().await;
    page.driver
        .find(By::XPath(
            "//li[contains(@class,'group')][.//span[@class='group-name' and text()='Level 2']]/button[@class='group-head']",
        ))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(3).await;
    assert_eq!(page.hook("selectedGroup()").await, json!("Level 2"));
    assert_eq!(
        page.hook("groupBoxFaces()").await.as_f64(),
        Some(12.0),
        "a box"
    );
    let after = page.hull_blue().await;
    assert!(
        after > before + 0.001,
        "the box is drawn: {before:.4} -> {after:.4} of the canvas is box-blue"
    );

    // The blueprint opens beside the viewport: Level 2's 21 elements in three views.
    assert_eq!(
        page.js("return document.getElementById('blueprint').hidden")
            .await,
        json!(false)
    );
    let polygons = page
        .js("return document.querySelectorAll('#blueprint-sheet polygon[data-id]').length")
        .await;
    assert_eq!(polygons, json!(21 * 3));
    assert!(page.text("blueprint-title").await.contains("Level 2"));
    page.save_screenshot("group-blueprint.png").await;

    // Hovering a component on the sheet highlights it in 3D; clicking selects it.
    let target = page
        .js("const all = document.querySelectorAll('#blueprint-sheet .view[data-view=\"1\"] polygon[data-id]'); const p = all[all.length - 1]; const r = p.getBoundingClientRect(); return [p.getAttribute('data-id') * 1, r.left + r.width / 2, r.top + r.height / 2]")
        .await;
    let (id, at) = (
        target[0].clone(),
        (target[1].as_f64().unwrap(), target[2].as_f64().unwrap()),
    );
    page.actions(json!([{
        "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
        "actions": [{ "type": "pointerMove", "x": at.0.round() as i64, "y": at.1.round() as i64, "origin": "viewport" }]
    }]))
    .await;
    assert_eq!(page.hook("hover()").await, id, "hovered on the sheet");
    page.click_client(at).await;
    assert_eq!(
        page.hook("highlight()").await,
        id,
        "selected from the sheet"
    );
    assert_eq!(page.hook("selectedGroup()").await, Value::Null);
    assert_eq!(
        page.js("return document.getElementById('blueprint').hidden")
            .await,
        json!(false),
        "the sheet stays open"
    );
    let marked = page
        .js("return document.querySelectorAll('#blueprint-sheet .selected').length")
        .await;
    assert_eq!(
        marked,
        json!(4),
        "the selection is marked in 3 views and the schedule"
    );

    page.driver
        .find(By::Id("blueprint-close"))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    assert_eq!(
        page.js("return document.getElementById('blueprint').hidden")
            .await,
        json!(true)
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn panels_resize_and_remember_their_size() {
    let page = open().await;
    let (_, _, sidebar0, _) = page.rect("sidebar").await;
    let (_, _, canvas0, _) = page.rect("viewport").await;
    let (x, y, w, h) = page.rect("split-sidebar").await;
    page.drag_client(
        (x + w / 2.0, y + h / 2.0),
        (x + w / 2.0 - 120.0, y + h / 2.0),
    )
    .await;
    page.frames(2).await;
    let (_, _, sidebar1, _) = page.rect("sidebar").await;
    let (_, _, canvas1, _) = page.rect("viewport").await;
    assert!(
        (sidebar1 - sidebar0 - 120.0).abs() < 3.0,
        "sidebar {sidebar0} -> {sidebar1}"
    );
    assert!(
        (canvas0 - canvas1 - 120.0).abs() < 3.0,
        "viewport {canvas0} -> {canvas1}"
    );

    // The sequence drawer.
    let (_, _, _, drawer0) = page.rect("sequence").await;
    let (x, y, w, h) = page.rect("split-drawer").await;
    page.drag_client(
        (x + w / 2.0, y + h / 2.0),
        (x + w / 2.0, y + h / 2.0 - 80.0),
    )
    .await;
    let (_, _, _, drawer1) = page.rect("sequence").await;
    assert!(
        (drawer1 - drawer0 - 80.0).abs() < 3.0,
        "drawer {drawer0} -> {drawer1}"
    );
    page.save_screenshot("resized.png").await;

    // Sizes are remembered.
    page.driver.refresh().await.unwrap();
    page.wait_ready().await;
    let (_, _, sidebar2, _) = page.rect("sidebar").await;
    assert!(
        (sidebar2 - sidebar1).abs() < 2.0,
        "after reload: {sidebar2}"
    );
    page.close().await;
}

/// Resizing the viewport never paints it blank. Setting a canvas's size clears it, and a resize
/// is noticed after layout, just before the browser paints; so the viewer must draw right away
/// rather than on the next animation frame, or every frame of a drag shows an empty canvas.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn resizing_never_paints_the_viewport_blank() {
    let page = open().await;
    page.frames(2).await;
    // Several sizes in a row, like a drag: each sampled in a resize callback that runs after the
    // viewer's (observers are notified in creation order), i.e. what is about to be painted.
    for step in [40, -80, 25, 60] {
        let sample = page
            .driver
            .execute_async(
                format!(
                    "const done = arguments[0]; \
                     const canvas = document.getElementById('viewport'); \
                     const before = canvas.width; \
                     const ro = new ResizeObserver(() => {{ \
                       ro.disconnect(); \
                       const c = document.createElement('canvas'); c.width = canvas.width; c.height = canvas.height; \
                       const ctx = c.getContext('2d'); ctx.drawImage(canvas, 0, 0); \
                       const d = ctx.getImageData(0, 0, c.width, c.height).data; \
                       let drawn = 0, n = 0; \
                       for (let i = 0; i < d.length; i += 4 * 101) {{ n++; if (d[i + 3] > 0) drawn++; }} \
                       done([before, canvas.width, drawn / n]); \
                     }}); \
                     ro.observe(canvas); \
                     const side = document.getElementById('sidebar'); \
                     side.style.flex = 'none'; side.style.width = (side.offsetWidth + {step}) + 'px';"
                ),
                vec![],
            )
            .await
            .unwrap()
            .json()
            .clone();
        let (before, after, drawn) = (
            sample[0].as_u64().unwrap(),
            sample[1].as_u64().unwrap(),
            sample[2].as_f64().unwrap(),
        );
        assert_ne!(before, after, "the canvas changed size ({step} px)");
        assert!(
            drawn > 0.95,
            "the resized canvas is drawn before it is painted: {:.0}% of it has content",
            drawn * 100.0
        );
    }
    page.close().await;
}

// ------------------------------------------------------------------ show / hide, timeline collapse

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn elements_and_groups_hide_and_show() {
    let page = open().await;
    let hidden = || async { page.hook("hiddenCount()").await.as_f64().unwrap() };
    // Element rows show no cost (group rows keep their totals), and the eye only appears on hover.
    assert_eq!(
        page.js("return document.querySelectorAll('#entity-list li[data-id] .cost').length")
            .await,
        json!(0)
    );
    assert!(
        page.js("return document.querySelectorAll('#entity-list li.group .cost').length")
            .await
            .as_u64()
            .unwrap()
            > 0
    );
    let eye_opacity = "return getComputedStyle(document.querySelector('#entity-list li[data-id=\"46\"] > .eye')).opacity";
    assert_eq!(
        page.js(eye_opacity).await,
        json!("0"),
        "no eye until hovered"
    );
    // The eye on a row hides that element: no longer hoverable where it was.
    page.driver
        .find(By::XPath(
            "//li[@data-id][.//span[@class='name' and text()='Roof plant']]/button[contains(@class,'eye')]",
        ))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(2).await;
    assert_eq!(hidden().await, 1.0);
    assert_eq!(
        page.js("return document.querySelector('#entity-list li[data-id=\"46\"]').dataset.hidden")
            .await,
        json!("true")
    );
    let at = page.hook("screenOf('Roof plant')").await;
    page.hover(at[0].as_f64().unwrap(), at[1].as_f64().unwrap())
        .await;
    assert_ne!(
        page.hook("hover()").await,
        json!(46),
        "a hidden element can't be hovered"
    );
    page.frames(6).await; // let the fade finish
    assert_eq!(
        page.js(eye_opacity).await,
        json!("1"),
        "a hidden element's eye stays visible without hovering"
    );

    // A group's eye hides everything in it.
    page.driver
        .find(By::XPath(
            "//li[contains(@class,'group')][.//span[@class='group-name' and text()='Level 1']]/button[contains(@class,'eye')]",
        ))
        .await
        .unwrap()
        .click()
        .await
        .unwrap();
    page.frames(2).await;
    assert_eq!(hidden().await, 22.0);
    page.save_screenshot("hidden.png").await;

    // Shift+H shows everything; H hides the selection.
    page.chord(&[SHIFT, "h"]).await;
    assert_eq!(hidden().await, 0.0);
    page.click_row("Roof plant").await;
    page.press("h").await;
    assert_eq!(hidden().await, 1.0);
    assert_eq!(
        page.hook("highlight()").await,
        Value::Null,
        "hiding deselects"
    );
    // No count beside group costs any more.
    assert_eq!(
        page.js("return document.querySelectorAll('#entity-list li.group .count').length")
            .await,
        json!(0)
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn timeline_collapses_when_dragged_too_small() {
    let page = open().await;
    let collapsed = "return document.getElementById('sequence').classList.contains('collapsed')";
    let (_, _, _, h0) = page.rect("sequence").await;
    let (x, y, w, h) = page.rect("split-drawer").await;
    page.drag_client(
        (x + w / 2.0, y + h / 2.0),
        (x + w / 2.0, y + h / 2.0 + h0 - 40.0),
    )
    .await;
    assert_eq!(page.js(collapsed).await, json!(true), "collapsed");
    page.press("l").await;
    assert_eq!(page.js(collapsed).await, json!(false));
    let (_, _, _, h1) = page.rect("sequence").await;
    assert!(
        (h1 - h0).abs() < 3.0,
        "reopens at its size before the drag: {h0} -> {h1}"
    );
    page.close().await;
}

// ------------------------------------------------------------------ snapping, nudging, insert

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn moves_snap_onto_other_elements_and_arrow_keys_nudge() {
    let page = open().await;
    page.select_by_click("Roof plant").await;
    let before = page.pose("Roof plant").await;
    let (_, _, arm) = page.handle_point("center", 0.0).await;
    // Slide along X a little at a time until something snaps (hold is taken 0.6 arms out).
    let grab = page.handle_point("x", 0.0).await;
    page.press_canvas((grab.0, grab.1)).await;
    let mut snap = Value::Null;
    // Out to +8 m, then back past the start to -8 m (the gizmo moves with the element, so
    // positions are from where the drag started).
    let steps = (1..=40)
        .map(|i| i as f64 * 0.2)
        .chain((-40..=40).rev().map(|i| i as f64 * 0.2));
    for along in steps {
        let to = page
            .screen_of_point(before.origin + DVec3::X * (0.6 * arm + along))
            .await;
        page.move_canvas(to).await;
        snap = page.hook("snap()").await;
        if !snap.is_null() {
            break;
        }
    }
    assert!(
        !snap.is_null(),
        "sliding the roof plant ±8 m along X never snapped"
    );
    page.frames(2).await;
    assert!(
        page.js("return !document.getElementById('snap-label').hidden")
            .await
            == json!(true),
        "the snap is labelled"
    );
    let label = page.text("snap-label").await;
    assert!(
        ["Corner", "Midpoint", "Face center"].contains(&label.as_str()),
        "{label}"
    );
    page.save_screenshot("snap.png").await;
    page.release().await;
    assert!(
        page.hook("snap()").await.is_null(),
        "the marker goes with the drag"
    );
    // Flush: one of the plant's snap points has the target's X exactly.
    let moved = page.pose("Roof plant").await;
    let target_x = snap["point"][0].as_f64().unwrap();
    let points = basil_core::snap::snap_points(&moved);
    assert!(
        points.iter().any(|p| (p.point.x - target_x).abs() < 1e-6),
        "no snap point of the plant lines up with x = {target_x}"
    );
    assert_eq!(
        (moved.origin.y, moved.origin.z),
        (before.origin.y, before.origin.z)
    );

    // Arrow keys nudge (0.1 m, Shift 1 m, Page Up/Down vertically) as one undo step.
    for _ in 0..3 {
        page.press("\u{E014}").await; // ArrowRight
    }
    page.chord(&[SHIFT, "\u{E013}"]).await; // Shift+ArrowUp
    page.press("\u{E00E}").await; // PageUp
    let nudged = page.pose("Roof plant").await;
    let d = nudged.origin - moved.origin;
    let mut horizontal = [d.x.abs(), d.y.abs()];
    horizontal.sort_by(f64::total_cmp);
    assert!(
        (horizontal[0] - 0.3).abs() < 1e-9
            && (horizontal[1] - 1.0).abs() < 1e-9
            && (d.z - 0.1).abs() < 1e-9,
        "nudged by {d:?}"
    );
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.pose("Roof plant").await,
        moved,
        "one undo reverts the nudges"
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn insert_places_an_element_and_delete_removes_it() {
    let page = open().await;
    let count = page.hook("entityCount()").await.as_f64().unwrap();
    // Insert opens the catalog; pick the plain block.
    page.click_css("#insert").await;
    assert_eq!(
        page.js("return document.getElementById('catalog').hidden")
            .await,
        json!(false)
    );
    page.click_css("#catalog [data-asset=block]").await;
    assert_eq!(
        page.js("return document.getElementById('catalog').hidden")
            .await,
        json!(true)
    );
    assert_eq!(page.hook("inserting()").await, json!(true));
    assert_eq!(
        page.js("return document.getElementById('insert').getAttribute('aria-pressed')")
            .await,
        json!("true")
    );
    // Over the roof slab, toward a corner away from the plant.
    let slab = page.pose("Roof slab").await;
    let top = slab.origin.z + slab.size.z / 2.0;
    let spot = DVec3::new(
        slab.origin.x - slab.size.x * 0.33,
        slab.origin.y - slab.size.y * 0.31,
        top,
    );
    let at = page.screen_of_point(spot).await;
    page.move_canvas(at).await;
    page.frames(2).await;
    assert_eq!(
        page.js("return document.getElementById('viewport').style.cursor")
            .await,
        json!("crosshair")
    );
    page.save_screenshot("insert.png").await;
    page.click_canvas(at.0, at.1).await;
    assert_eq!(
        page.hook("entityCount()").await.as_f64().unwrap(),
        count + 1.0
    );
    assert_eq!(page.hook("inserting()").await, json!(false));
    assert_eq!(page.hook("selectionName()").await, json!("Block 1"));
    assert_eq!(page.hook("tool()").await, json!("Move"));
    let e = page.pose("Block 1").await;
    assert!(
        (e.origin.z - e.size.z / 2.0 - top).abs() < 1e-6,
        "rests on the slab: bottom {} vs top {top}",
        e.origin.z - e.size.z / 2.0
    );
    assert_eq!(
        page.hook("groupOf('Block 1')").await,
        page.hook("groupOf('Roof slab')").await,
        "joins the group of what it was placed on"
    );

    // Ctrl/⌘+D duplicates it beside itself.
    page.chord(&[CONTROL, "d"]).await;
    assert_eq!(
        page.hook("entityCount()").await.as_f64().unwrap(),
        count + 2.0
    );
    assert_eq!(page.hook("selectionName()").await, json!("Block 2"));
    let copy = page.pose("Block 2").await;
    assert_eq!(copy.size, e.size);
    assert!(
        (copy.origin - e.origin).length() > 0.99,
        "beside it, not on top of it"
    );
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.hook("entityCount()").await.as_f64().unwrap(),
        count + 1.0
    );
    page.click_row("Block 1").await;

    // Its size is editable; it stays resting on the slab.
    page.js(
        "const i = document.querySelector('#entity-detail [data-field=size][data-axis=\"2\"]'); \
         i.focus(); i.value = '2.5'; i.dispatchEvent(new Event('change', { bubbles: true })); i.blur();",
    )
    .await;
    page.frames(2).await;
    let tall = page.pose("Block 1").await;
    assert!((tall.size.z - 2.5).abs() < 1e-9, "{:?}", tall.size);
    assert!((tall.origin.z - tall.size.z / 2.0 - top).abs() < 1e-6);

    // Delete removes it; undo brings it back.
    page.js("document.activeElement && document.activeElement.blur()")
        .await;
    page.press("\u{E017}").await; // Delete
    assert_eq!(page.hook("entityCount()").await.as_f64().unwrap(), count);
    page.chord(&[CONTROL, "z"]).await;
    assert_eq!(
        page.hook("entityCount()").await.as_f64().unwrap(),
        count + 1.0
    );
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn catalog_assets_and_new_systems() {
    let page = open().await;
    // The catalog lists ready-made elements by category.
    page.click_css("#insert").await;
    let ids = page
        .js("return [...document.querySelectorAll('#catalog [data-asset]')].map(b => b.dataset.asset)")
        .await;
    for id in [
        "doorway", "strut", "column", "beam", "duct", "window", "scaffold",
    ] {
        assert!(
            ids.as_array().unwrap().contains(&json!(id)),
            "{id} missing from {ids}"
        );
    }
    page.save_screenshot("catalog.png").await;
    page.click_css("#catalog [data-asset=doorway]").await;
    assert_eq!(page.hook("insertingAsset()").await, json!("doorway"));
    assert_eq!(
        page.text("insert").await.trim(),
        "Doorway",
        "the button names it"
    );

    let slab = page.pose("Roof slab").await;
    let top = slab.origin.z + slab.size.z / 2.0;
    let spot = |fx: f64, fy: f64| {
        DVec3::new(
            slab.origin.x + slab.size.x * fx,
            slab.origin.y + slab.size.y * fy,
            top,
        )
    };
    let at = page.screen_of_point(spot(-0.33, -0.31)).await;
    page.move_canvas(at).await;
    page.click_canvas(at.0, at.1).await;
    assert_eq!(page.hook("selectionName()").await, json!("Doorway 1"));
    let door = page.pose("Doorway 1").await;
    assert_eq!(door.size, DVec3::new(1.0, 0.15, 2.2));
    assert_eq!(
        page.hook("property('Doorway 1', 'system')").await,
        json!("Architectural")
    );
    assert_eq!(
        page.hook("property('Doorway 1', 'cost')").await,
        json!("$1,450")
    );

    // I repeats the last asset; a strut leans.
    page.press("i").await;
    assert_eq!(page.hook("insertingAsset()").await, json!("doorway"));
    page.press(ESCAPE).await;
    page.click_css("#insert").await;
    page.click_css("#catalog [data-asset=strut]").await;
    let at = page.screen_of_point(spot(0.3, -0.31)).await;
    page.move_canvas(at).await;
    page.click_canvas(at.0, at.1).await;
    let strut = page.pose("Steel strut 1").await;
    assert!(
        strut.rotation.angle_between(glam::DQuat::IDENTITY) > 0.7,
        "leans"
    );
    page.save_screenshot("assets.png").await;

    // Placed elements carry their type; the inspector's Type menu changes it (undoably).
    let row_kind = "return document.querySelector(\"#entity-list li[aria-selected='true'] .kind\").dataset.kind";
    let menu = "document.querySelector('#entity-detail [data-field=kind]')";
    assert_eq!(page.js(row_kind).await, json!("brace"));
    assert_eq!(
        page.js(&format!("return {menu}.value")).await,
        json!("brace")
    );
    page.js(&format!(
        "const s = {menu}; s.value = 'column'; s.dispatchEvent(new Event('change', {{ bubbles: true }}));"
    ))
    .await;
    page.frames(1).await;
    assert_eq!(
        page.hook("property('Steel strut 1', 'type')").await,
        json!("Column")
    );
    assert_eq!(page.js(row_kind).await, json!("column"));
    page.click_css("#undo").await;
    page.frames(1).await;
    assert_eq!(page.js(row_kind).await, json!("brace"));

    // A new system, from the element's System menu: added and assigned in one step.
    page.js(
        "const s = document.querySelector('#entity-detail [data-field=system]'); \
         s.value = '\\u0001new'; s.dispatchEvent(new Event('change', { bubbles: true }));",
    )
    .await;
    page.frames(1).await;
    let name = page
        .driver
        .find(By::Css("#entity-detail [data-field=new-system-name]"))
        .await
        .unwrap();
    name.send_keys("Fire protection").await.unwrap();
    page.js(
        "const c = document.querySelector('#entity-detail [data-field=new-system-color]'); \
         c.value = '#d02020';",
    )
    .await;
    page.click_css("#entity-detail [data-action=add-system]")
        .await;
    assert_eq!(
        page.hook("property('Steel strut 1', 'system')").await,
        json!("Fire protection")
    );
    assert!(
        page.hook("systems()")
            .await
            .as_array()
            .unwrap()
            .contains(&json!("Fire protection"))
    );
    assert_eq!(
        page.hook("systemColor('Fire protection')").await,
        json!("#d02020")
    );
    assert_eq!(
        page.js("return document.querySelector('#entity-detail [data-field=system]').value")
            .await,
        json!("Fire protection"),
        "the menu shows it"
    );

    // The legend lists it, and adds and recolors systems too.
    page.press("c").await;
    assert!(page.text("legend").await.contains("Fire protection"));
    page.js(
        "const a = document.querySelector('#legend [data-field=add-system]'); \
         a.value = 'Data'; a.dispatchEvent(new Event('change', { bubbles: true }));",
    )
    .await;
    page.frames(1).await;
    assert!(
        page.hook("systems()")
            .await
            .as_array()
            .unwrap()
            .contains(&json!("Data"))
    );
    page.js(
        "const w = document.querySelector('#legend [data-system=\"Data\"]'); \
         w.value = '#00aa55'; w.dispatchEvent(new Event('change', { bubbles: true }));",
    )
    .await;
    assert_eq!(page.hook("systemColor('Data')").await, json!("#00aa55"));
    page.save_screenshot("systems.png").await;
    // Undo takes back the recolor.
    page.js("document.activeElement && document.activeElement.blur()")
        .await;
    page.chord(&[CONTROL, "z"]).await;
    assert_ne!(page.hook("systemColor('Data')").await, json!("#00aa55"));
    page.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "browser e2e: run with `cargo xtask test --browser`"]
async fn z_opens_the_display_wheel() {
    let page = open().await;
    let (_, _, w, h) = page.rect("viewport").await;
    let at = (w * 0.45, h * 0.55);
    page.move_canvas(at).await;
    let item = |choice: &str| {
        format!(
            "const r = document.querySelector('#wheel [data-choice=\"{choice}\"]').getBoundingClientRect(); \
             const o = document.getElementById('viewport').getBoundingClientRect(); \
             return [r.left + r.width / 2 - o.left, r.top + r.height / 2 - o.top]"
        )
    };
    let point = |v: Value| (v[0].as_f64().unwrap(), v[1].as_f64().unwrap());

    // Z opens it under the pointer, showing what's current.
    page.press("z").await;
    assert_eq!(page.hook("wheelOpen()").await, json!(true));
    let hub = page
        .js(
            "const r = document.querySelector('#wheel .wheel-hub').getBoundingClientRect(); \
             const o = document.getElementById('viewport').getBoundingClientRect(); \
             return [r.left + r.width / 2 - o.left, r.top + r.height / 2 - o.top]",
        )
        .await;
    let hub = point(hub);
    assert!(
        (hub.0 - at.0).abs() < 2.0 && (hub.1 - at.1).abs() < 2.0,
        "centered on the pointer: {hub:?} vs {at:?}"
    );
    assert_eq!(
        page.js("return document.querySelector('#wheel [data-choice=inspect]').getAttribute('aria-pressed')")
            .await,
        json!("true")
    );
    page.save_screenshot("wheel.png").await;
    // Click a choice: Render.
    let render = point(page.js(&item("render")).await);
    page.click_canvas(render.0, render.1).await;
    assert_eq!(page.view_mode().await, "render");
    assert_eq!(page.hook("wheelOpen()").await, json!(false));

    // Colorings work in any mode: install status, in Render.
    page.move_canvas(at).await;
    page.press("z").await;
    let status = point(page.js(&item("install status")).await);
    page.click_canvas(status.0, status.1).await;
    assert_eq!(page.hook("coloring()").await, json!("status"));
    assert_eq!(page.view_mode().await, "render");
    let legend = page.text("legend").await;
    assert!(
        legend.contains("In place") && legend.contains("Not yet installed"),
        "{legend}"
    );
    let swatch = page
        .js("return document.querySelector('#legend i.swatch').getBoundingClientRect().width")
        .await;
    assert_eq!(
        swatch.as_f64().unwrap().round(),
        14.0,
        "status swatches are drawn"
    );
    page.save_screenshot("render-status.png").await;

    // Z again, or Esc, closes it without changing anything.
    page.move_canvas(at).await;
    page.press("z").await;
    page.press("z").await;
    assert_eq!(page.hook("wheelOpen()").await, json!(false));
    page.press("z").await;
    page.press(ESCAPE).await;
    assert_eq!(page.hook("wheelOpen()").await, json!(false));
    assert_eq!(page.view_mode().await, "render");

    // Hold Z, point at Wireframe, let go.
    page.press("z").await;
    let wire = point(page.js(&item("wireframe")).await);
    page.press(ESCAPE).await;
    let (ox, oy) = page.canvas_origin().await;
    page.actions(json!([
        {
            "type": "key", "id": "keyboard",
            "actions": [
                { "type": "keyDown", "value": "z" },
                { "type": "pause", "duration": 350 },
                { "type": "keyUp", "value": "z" }
            ]
        },
        {
            "type": "pointer", "id": "mouse", "parameters": { "pointerType": "mouse" },
            "actions": [
                { "type": "pause" },
                { "type": "pointerMove", "x": (ox + wire.0).round() as i64, "y": (oy + wire.1).round() as i64, "origin": "viewport", "duration": 300 },
                { "type": "pause" }
            ]
        }
    ]))
    .await;
    page.frames(1).await;
    assert_eq!(page.view_mode().await, "wireframe", "hold, point, release");
    assert_eq!(page.hook("wheelOpen()").await, json!(false));

    // The switcher on the right does the same, in any mode.
    page.click_css("#display [data-coloring=systems]").await;
    assert_eq!(page.hook("coloring()").await, json!("systems"));
    page.click_css("#display [data-mode=inspect]").await;
    assert_eq!(
        page.hook("coloring()").await,
        json!("systems"),
        "the coloring stays"
    );
    assert!(
        page.text("legend").await.contains("HVAC"),
        "the systems legend shows in Inspect"
    );
    page.click_css("#display [data-coloring=element]").await;
    assert_eq!(
        page.js("return document.getElementById('legend').hidden")
            .await,
        json!(true)
    );
    page.close().await;
}
