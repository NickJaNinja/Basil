//! The desktop workspace: a gpui view hosting a [`Session`] and an embedded 3D viewport.
//!
//! ## How the viewport is embedded (spike)
//!
//! Upstream gpui has no API for drawing custom GPU content into its scene. So the viewport is
//! rendered by `basil-render` into an offscreen wgpu texture (Metal on macOS), read back as
//! BGRA, and handed to gpui as a [`RenderImage`] that gpui uploads into its sprite atlas and
//! composites like any other image. It only happens when the session needs a redraw (render on
//! demand), and the previous frame's atlas entry is released each time.
//!
//! The cost is one GPU→CPU→GPU round trip per redraw; `BASIL_BENCH=<frames>` measures it. The
//! zero-copy alternative (sharing an IOSurface-backed texture with gpui's Metal renderer) needs
//! a gpui patch or fork, since gpui's `surface` primitive only accepts video-format buffers.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the desktop spike logs and reports benchmarks to the terminal it runs in"
)]

use crate::keys;
use basil_core::{CameraCommand, Command, InputEvent, Modifiers, PointerButton, Timestamp, Tool};
use basil_render::{PixelLayout, Renderer, ViewMode, WgpuRenderer};
use basil_sample::{PROJECT_END, PROJECT_START, reference_project};
use basil_session::{Action, Cursor, Session, describe};
use glam::DVec3;
use gpui::{
    App, Bounds, Context, Corners, CursorStyle, DispatchPhase, Entity, FocusHandle, FontWeight,
    Hitbox, HitboxBehavior, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollDelta,
    ScrollWheelEvent, SharedString, Subscription, Window, canvas, div, prelude::*, px, rgb, rgba,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

// Paper and ink, matching the renderer (and the browser app).
const BG: u32 = 0xf7f7f4;
const PANEL: u32 = 0xfbfbf9;
const BORDER: u32 = 0xd9dadc;
const TEXT: u32 = 0x1f2125;
const MUTED: u32 = 0x6b6f76;
const ACCENT: u32 = 0x3a3f47;
const ANNOTATION: u32 = 0x1a4a9e;

/// Timings of the most recent viewport redraw.
#[derive(Clone, Copy, Debug, Default)]
struct Stats {
    /// GPU render plus readback into CPU memory.
    draw: Duration,
    /// Wrapping the pixels as a gpui image.
    wrap: Duration,
    /// gpui uploading the image into its atlas (first paint of a new frame).
    upload: Duration,
    frames: u64,
    pixels: (u32, u32),
}

/// `BASIL_BENCH=<frames>`: orbit continuously, measure every redraw, print a report, quit.
struct Bench {
    target: usize,
    last: Option<Instant>,
    interval: Vec<Duration>,
    draw: Vec<Duration>,
    wrap: Vec<Duration>,
    upload: Vec<Duration>,
}

pub struct Workspace {
    session: Session,
    renderer: Result<WgpuRenderer, String>,
    focus: FocusHandle,
    /// The current viewport image, and images to release from gpui's atlas.
    frame: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    /// Viewport bounds (window coordinates) and scale factor at the last layout.
    viewport: Option<(Bounds<Pixels>, f32)>,
    framed: bool,
    last_tick: Option<Instant>,
    shift: bool,
    pointer_inside: bool,
    stats: Stats,
    bench: Option<Bench>,
    _activation: Subscription,
}

fn report<T>(what: &str, r: Result<T, impl std::fmt::Display>) {
    if let Err(e) = r {
        eprintln!("basil: {what} rejected: {e}");
    }
}

fn modifiers(m: gpui::Modifiers) -> Modifiers {
    Modifiers {
        shift: m.shift,
        ctrl: m.control,
        alt: m.alt,
        meta: m.platform,
    }
}

fn button(b: MouseButton) -> Option<PointerButton> {
    match b {
        MouseButton::Left => Some(PointerButton::Primary),
        MouseButton::Right => Some(PointerButton::Secondary),
        MouseButton::Middle => Some(PointerButton::Middle),
        MouseButton::Navigate(_) => None,
    }
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let mut session = Session::new();
        session.set_schedule_range(Some((Timestamp(PROJECT_START), Timestamp(PROJECT_END))));
        // Late in the schedule (crane still up), three-quarter view; framed once laid out.
        report(
            "setup",
            session.dispatch(&Command::SetTime {
                time: Timestamp(PROJECT_START + (PROJECT_END - PROJECT_START) * 4 / 5),
            }),
        );
        report(
            "setup",
            session.dispatch(&Command::Camera {
                command: CameraCommand::LookAt {
                    eye: DVec3::new(38.0, -46.0, 30.0),
                    target: DVec3::new(0.0, 0.0, 6.0),
                },
            }),
        );
        let project = reference_project(DVec3::ZERO);
        report(
            "setup",
            session.dispatch(&Command::UpsertGroups {
                groups: project.groups,
            }),
        );
        report(
            "setup",
            session.dispatch(&Command::UpsertEntities {
                entities: project.entities,
            }),
        );
        session.take_outbox();

        let renderer = pollster::block_on(WgpuRenderer::offscreen_with_layout(
            1,
            1,
            PixelLayout::Bgra8,
        ))
        .map_err(|e| e.to_string());
        if let Ok(r) = &renderer {
            eprintln!(
                "Basil renderer: {} · {}x MSAA",
                r.adapter_info(),
                r.sample_count()
            );
        }

        let focus = cx.focus_handle();
        focus.focus(window);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.shift = false;
                this.input(&InputEvent::Blur, cx);
            }
        });
        let bench = std::env::var("BASIL_BENCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(|target| Bench {
                target,
                last: None,
                interval: Vec::new(),
                draw: Vec::new(),
                wrap: Vec::new(),
                upload: Vec::new(),
            });
        Workspace {
            session,
            renderer,
            focus,
            frame: None,
            retired: Vec::new(),
            viewport: None,
            framed: false,
            last_tick: None,
            shift: false,
            pointer_inside: false,
            stats: Stats::default(),
            bench,
            _activation: activation,
        }
    }

    // ------------------------------------------------------------------ input

    /// Feed input to the session and redraw.
    fn input(&mut self, event: &InputEvent, cx: &mut Context<'_, Self>) {
        report("input", self.session.input(event));
        self.settle(cx);
    }

    fn perform(&mut self, action: &Action, cx: &mut Context<'_, Self>) {
        report("action", self.session.perform(action));
        self.settle(cx);
    }

    /// The UI renders straight from session state, so the outbox only says whether to redraw.
    fn settle(&mut self, cx: &mut Context<'_, Self>) {
        let outbox = self.session.take_outbox();
        if !outbox.is_empty() || self.session.needs_redraw() || self.session.wants_ticks() {
            cx.notify();
        }
    }

    fn local(&self, p: Point<Pixels>) -> (f64, f64) {
        let origin = self.viewport.map_or(Point::default(), |(b, _)| b.origin);
        (f64::from(p.x - origin.x), f64::from(p.y - origin.y))
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.focus.focus(window);
        let Some(button) = button(e.button) else {
            return;
        };
        let (x, y) = self.local(e.position);
        self.input(
            &InputEvent::PointerDown {
                x,
                y,
                button,
                modifiers: modifiers(e.modifiers),
            },
            cx,
        );
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<'_, Self>) {
        let Some(button) = button(e.button) else {
            return;
        };
        self.input(&InputEvent::PointerUp { button }, cx);
        if button == PointerButton::Primary && e.click_count == 2 {
            let (x, y) = self.local(e.position);
            self.input(&InputEvent::DoubleClick { x, y }, cx);
        }
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, inside: bool, cx: &mut Context<'_, Self>) {
        if !inside && e.pressed_button.is_none() {
            // Outside the viewport and not dragging: only report leaving.
            if std::mem::replace(&mut self.pointer_inside, false) {
                self.session.pointer_left();
                self.settle(cx);
            }
            return;
        }
        self.pointer_inside = inside;
        let (x, y) = self.local(e.position);
        self.input(
            &InputEvent::PointerMove {
                x,
                y,
                modifiers: modifiers(e.modifiers),
            },
            cx,
        );
    }

    fn scroll(&mut self, e: &ScrollWheelEvent, cx: &mut Context<'_, Self>) {
        // gpui: positive y scrolls content down (toward the top). DOM wheel deltaY is the
        // opposite sign, which is what the camera bindings expect (positive = zoom out).
        let delta = match e.delta {
            ScrollDelta::Pixels(p) => -f64::from(p.y),
            ScrollDelta::Lines(l) => -f64::from(l.y) * 16.0,
        };
        if delta == 0.0 {
            return;
        }
        let (x, y) = self.local(e.position);
        let pinch = if e.modifiers.control { 4.0 } else { 1.0 };
        self.input(
            &InputEvent::Wheel {
                x,
                y,
                delta: delta * pinch,
            },
            cx,
        );
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(code) = keys::dom_code(&e.keystroke.key) else {
            return;
        };
        let m = modifiers(e.keystroke.modifiers);
        // App actions first (Space, V, G, ⌘Z, ...); everything else is camera navigation.
        if let Some(action) = self.session.key_action(&code, m, e.is_held) {
            self.perform(&action, cx);
        } else if !e.is_held {
            self.input(&InputEvent::KeyDown { code, modifiers: m }, cx);
        }
    }

    fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(code) = keys::dom_code(&e.keystroke.key) {
            self.input(&InputEvent::KeyUp { code }, cx);
        }
    }

    /// Shift alone arrives as a modifier change; the camera treats a held Shift key as "fast".
    fn modifiers_changed(
        &mut self,
        e: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if e.modifiers.shift == self.shift {
            return;
        }
        self.shift = e.modifiers.shift;
        let code = "ShiftLeft".to_string();
        let event = if self.shift {
            InputEvent::KeyDown {
                code,
                modifiers: modifiers(e.modifiers),
            }
        } else {
            InputEvent::KeyUp { code }
        };
        self.input(&event, cx);
    }

    // ------------------------------------------------------------------ viewport

    /// Layout is known: size the camera and render target, advance animation, and redraw the
    /// 3D frame if anything changed. Returns the image to paint.
    fn prepaint_viewport(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<Arc<RenderImage>> {
        let scale = window.scale_factor();
        if self.viewport != Some((bounds, scale)) {
            let (w, h) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
            report("resize", self.session.set_viewport(w.max(1.0), h.max(1.0)));
            if let Ok(r) = &mut self.renderer {
                let px = |css: f64| (css * scale as f64).round().max(1.0) as u32;
                r.resize(px(w), px(h));
            }
            self.session.request_redraw();
            if !self.framed {
                report("frame", self.session.dispatch(&Command::FrameAll));
                self.framed = true;
            }
        }
        self.viewport = Some((bounds, scale));

        if self.bench.is_some() {
            report(
                "bench",
                self.session.dispatch(&Command::Camera {
                    command: CameraCommand::Orbit {
                        yaw: 0.01,
                        pitch: 0.0,
                    },
                }),
            );
        }
        if self.session.wants_ticks() {
            let now = Instant::now();
            let dt = self
                .last_tick
                .map_or(1.0 / 60.0, |t| (now - t).as_secs_f64().min(0.1));
            self.last_tick = Some(now);
            report("tick", self.session.tick(dt));
        } else {
            self.last_tick = None;
        }

        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        if self.session.needs_redraw() {
            self.draw();
        }
        // Ticks and redraws may have changed what the panels show (time, playback state).
        if !self.session.take_outbox().is_empty() || self.bench.is_some() {
            cx.notify();
        }
        self.frame.clone()
    }

    fn draw(&mut self) {
        let Ok(renderer) = &mut self.renderer else {
            return;
        };
        let t0 = Instant::now();
        let frame = self.session.frame();
        let pixels = renderer
            .render(&frame)
            .and_then(|()| renderer.read_pixels());
        let t1 = Instant::now();
        let pixels = match pixels {
            Ok(p) => p,
            Err(e) => {
                eprintln!("basil: render failed: {e}");
                return;
            }
        };
        let (w, h) = renderer.size();
        // gpui images are BGRA; the renderer was created to read back in that order.
        let Some(buffer) = image::RgbaImage::from_raw(w, h, pixels) else {
            return;
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        if let Some(old) = self.frame.replace(image) {
            self.retired.push(old);
        }
        self.session.mark_drawn();
        let t2 = Instant::now();
        self.stats.draw = t1 - t0;
        self.stats.wrap = t2 - t1;
        self.stats.frames += 1;
        self.stats.pixels = (w, h);
        if let Some(b) = &mut self.bench {
            b.draw.push(self.stats.draw);
            b.wrap.push(self.stats.wrap);
        }
    }

    fn painted(&mut self, upload: Duration, cx: &mut Context<'_, Self>) {
        self.stats.upload = upload;
        let Some(b) = &mut self.bench else {
            return;
        };
        let now = Instant::now();
        if let Some(last) = b.last.replace(now) {
            b.interval.push(now - last);
        }
        b.upload.push(upload);
        if b.interval.len() >= b.target {
            print_bench(b, self.stats.pixels);
            cx.quit();
        }
    }

    fn cursor(&self) -> CursorStyle {
        match self.session.cursor() {
            Cursor::Default => CursorStyle::Arrow,
            Cursor::Handle => CursorStyle::OpenHand,
            Cursor::Dragging => CursorStyle::ClosedHand,
            Cursor::Place => CursorStyle::Crosshair,
        }
    }

    // ------------------------------------------------------------------ chrome

    fn top_bar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mode = self.session.view_mode();
        let has_selection = self.session.selection().is_some();
        let tool = self.session.tool();
        let chip = |label: SharedString, on: bool| {
            div()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(if on { ACCENT } else { BORDER }))
                .text_color(rgb(if on { TEXT } else { MUTED }))
                .child(label)
        };
        let mut bar = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(36.))
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                chip(format!("View: {}", mode.label()).into(), true)
                    .id("view-mode")
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, _, cx| this.perform(&Action::NextViewMode, cx)),
                    ),
            );
        if mode == ViewMode::Wireframe {
            bar = bar.child(
                chip("Systems".into(), self.session.color_by().is_some())
                    .id("systems")
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, _, cx| this.perform(&Action::ToggleSystemColors, cx)),
                    ),
            );
        }
        for t in Tool::ALL {
            let on = has_selection && t == tool;
            let mut c = chip(t.label().into(), on).id(t.label());
            if has_selection {
                c = c
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.perform(&Action::SetTool { tool: t }, cx);
                    }));
            } else {
                c = c.opacity(0.4);
            }
            bar = bar.child(c);
        }
        let s = self.stats;
        bar.child(div().flex_1())
            .child(div().text_color(rgb(MUTED)).text_xs().child(format!(
                "{}×{} px · render+readback {:.1} ms · wrap {:.1} ms · upload {:.1} ms · {} frames",
                s.pixels.0,
                s.pixels.1,
                ms(s.draw),
                ms(s.wrap),
                ms(s.upload),
                s.frames
            )))
    }

    fn bottom_bar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let engine = self.session.engine();
        let selected = self
            .session
            .selection()
            .and_then(|id| engine.scene().get(id))
            .map(|e| e.name.clone());
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(36.))
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .id("play")
                    .w(px(28.))
                    .cursor_pointer()
                    .text_color(rgb(ACCENT))
                    .child(if self.session.is_playing() { "❚❚" } else { "▶" })
                    .on_click(cx.listener(|this, _, _, cx| this.perform(&Action::TogglePlayback, cx))),
            )
            .child(describe::date(engine.time()))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child(describe::Summary::of(engine).text()),
            )
            .child(div().flex_1())
            .child(div().text_color(rgb(MUTED)).child(match selected {
                Some(name) => format!("Selected: {name} · G tool · ⌘Z undo · Esc clear"),
                None => "Drag orbit · Shift/right-drag pan · wheel zoom · WASD QE RF · click select · V view · Space play".into(),
            }))
    }

    fn tooltip(&self) -> Option<impl IntoElement> {
        let id = self.session.hover()?;
        let (x, y) = self.session.hover_point()?;
        let t = describe::tooltip(self.session.engine(), id)?;
        // Beside the element and its dimensions, not on top of them.
        let card_w = 250.0;
        let (vw, vh) = self.viewport.map_or((f64::MAX, f64::MAX), |(b, _)| {
            (f64::from(b.size.width), f64::from(b.size.height))
        });
        let (left, top) = match self.session.hover_extent() {
            Some([_, y0, x1, _]) if x1 + 14.0 + card_w <= vw => (x1 + 14.0, y0),
            Some([x0, y0, _, _]) if x0 - 14.0 - card_w >= 0.0 => (x0 - 14.0 - card_w, y0),
            _ => (x + 16.0, y + 18.0),
        };
        let top = top.clamp(4.0, (vh - 90.0).max(4.0));
        Some(
            div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .flex()
                .flex_col()
                .gap_0p5()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgba(0xfffffff2))
                .border_1()
                .border_color(rgb(BORDER))
                .text_xs()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t.name))
                .children(t.system.map(|s| div().text_color(rgb(MUTED)).child(s)))
                .child(t.cost)
                .child(div().text_color(rgb(MUTED)).child(t.status)),
        )
    }

    /// Dimension text centered on each dimension line's label anchor. (gpui can't rotate
    /// text, so labels stay horizontal here; the browser runs them along the line.)
    fn dimension_labels(&self) -> Vec<impl IntoElement + use<>> {
        self.session
            .dimension_labels()
            .into_iter()
            .map(|l| {
                let w = 8.0 + 7.2 * l.text.chars().count() as f32;
                div()
                    .absolute()
                    .left(px(l.x as f32 - w / 2.))
                    .top(px(l.y as f32 - 9.))
                    .w(px(w))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .bg(rgba(0xf7f7f4dd))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ANNOTATION))
                    .child(l.text)
            })
            .collect()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.session.wants_ticks() || self.bench.is_some() {
            window.request_animation_frame();
        }
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .child(self.top_bar(cx));
        let stage = match &self.renderer {
            Ok(_) => div()
                .flex_1()
                .relative()
                .overflow_hidden()
                .child(viewport(cx.entity(), self.cursor()))
                .children(self.dimension_labels())
                .children(self.tooltip()),
            Err(e) => div()
                .flex_1()
                .p_4()
                .text_color(rgb(0xa8322d))
                .child(format!("Basil could not start the renderer: {e}")),
        };
        root.child(stage).child(self.bottom_bar(cx))
    }
}

/// The 3D viewport element: renders in prepaint, paints the frame as an image, and listens for
/// pointer input window-wide (so drags continue outside the viewport).
fn viewport(this: Entity<Workspace>, cursor: CursorStyle) -> impl IntoElement {
    let paint_this = this.clone();
    canvas(
        move |bounds, window, cx| {
            let image = this.update(cx, |ws, cx| ws.prepaint_viewport(bounds, window, cx));
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            (image, hitbox)
        },
        move |bounds, (image, hitbox): (Option<Arc<RenderImage>>, Hitbox), window, cx| {
            let started = Instant::now();
            if let Some(image) = image {
                let _ = window.paint_image(bounds, Corners::default(), image, 0, false);
            }
            let upload = started.elapsed();
            paint_this.update(cx, |ws, cx| ws.painted(upload, cx));
            window.set_cursor_style(cursor, &hitbox);
            listen(paint_this, bounds, window);
        },
    )
    .size_full()
}

fn listen(this: Entity<Workspace>, bounds: Bounds<Pixels>, window: &mut Window) {
    let bubble = |phase: DispatchPhase| phase == DispatchPhase::Bubble;
    let t = this.clone();
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx: &mut App| {
        if bubble(phase) && bounds.contains(&e.position) {
            t.update(cx, |ws, cx| ws.mouse_down(e, window, cx));
        }
    });
    let t = this.clone();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx: &mut App| {
        if bubble(phase) {
            t.update(cx, |ws, cx| ws.mouse_up(e, cx));
        }
    });
    let t = this.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx: &mut App| {
        if bubble(phase) {
            let inside = bounds.contains(&e.position);
            t.update(cx, |ws, cx| ws.mouse_move(e, inside, cx));
        }
    });
    window.on_mouse_event(move |e: &ScrollWheelEvent, phase, _, cx: &mut App| {
        if bubble(phase) && bounds.contains(&e.position) {
            this.update(cx, |ws, cx| ws.scroll(e, cx));
        }
    });
}

// ------------------------------------------------------------------ bench report

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(samples: &[Duration], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut s: Vec<f64> = samples.iter().copied().map(ms).collect();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * p).round() as usize]
}

fn print_bench(b: &Bench, (w, h): (u32, u32)) {
    // Skip warm-up frames (pipeline creation, first atlas allocation).
    let skip = |v: &[Duration]| {
        v.iter()
            .skip(10.min(v.len() / 4))
            .copied()
            .collect::<Vec<_>>()
    };
    let row = |name: &str, v: &[Duration]| {
        let v = skip(v);
        println!(
            "  {name:<26} p50 {:>6.2} ms   p95 {:>6.2} ms   max {:>6.2} ms",
            percentile(&v, 0.5),
            percentile(&v, 0.95),
            percentile(&v, 1.0)
        );
    };
    let mb = (w as f64 * h as f64 * 4.0) / 1_048_576.0;
    println!(
        "basil-desktop bench: {} frames, {w}×{h} px ({mb:.1} MB per frame)",
        b.interval.len()
    );
    row("frame interval", &b.interval);
    row("render + readback (wgpu)", &b.draw);
    row("wrap as gpui image", &b.wrap);
    row("atlas upload (gpui)", &b.upload);
    let fps = 1000.0 / percentile(&skip(&b.interval), 0.5).max(0.001);
    println!("  ≈ {fps:.0} fps sustained while orbiting");
}
