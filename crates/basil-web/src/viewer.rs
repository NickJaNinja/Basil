use crate::dom::Listener;
use crate::input;
use basil_core::{
    Aabb, CameraCommand, CameraObservation, Command, Edit, Engine, EngineError, Entity, EntityId,
    Event, InputBindings, InputEvent, Timestamp, Tool, Vec3,
};
use basil_render::{ColorBy, RenderError, Renderer, ViewMode, WgpuRenderer, wgpu};
use basil_session::{Action, Changes, Cursor, Session};
use std::cell::{Cell, Ref, RefCell};
use std::rc::{Rc, Weak};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{HtmlCanvasElement, ResizeObserver};

#[derive(Debug, thiserror::Error)]
pub enum ViewerError {
    #[error("no browser window (Basil must run on the main thread)")]
    NoWindow,
    #[error("could not create a WebGL2 surface: {0}")]
    Surface(String),
    #[error(transparent)]
    Render(#[from] RenderError),
}

#[derive(Clone, Copy, Debug)]
pub struct ViewerOptions {
    /// Attach mouse/keyboard navigation to the canvas.
    pub input: bool,
    /// Show the ground grid.
    pub grid: bool,
}

impl Default for ViewerOptions {
    fn default() -> Self {
        ViewerOptions {
            input: true,
            grid: true,
        }
    }
}

/// Handle returned by [`WebViewer::on_event`], used to unsubscribe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ListenerId(pub u32);

type EventListener = Rc<dyn Fn(&Event)>;
type Listeners = RefCell<Vec<(ListenerId, EventListener)>>;
type FrameCallback = RefCell<Option<Closure<dyn FnMut(f64)>>>;
type ResizeHook = RefCell<Option<(ResizeObserver, Closure<dyn FnMut(js_sys::Array)>)>>;
type EditListener = Rc<dyn Fn(&Edit)>;
type ChangeListener = Rc<dyn Fn(&Changes)>;
type FrameListener = Rc<dyn Fn()>;

struct Inner {
    canvas: HtmlCanvasElement,
    session: RefCell<Session>,
    renderer: RefCell<WgpuRenderer>,
    listeners: Listeners,
    next_listener: Cell<u32>,
    edit_listeners: RefCell<Vec<EditListener>>,
    change_listeners: RefCell<Vec<ChangeListener>>,
    frame_listeners: RefCell<Vec<FrameListener>>,
    frame_requested: Cell<bool>,
    /// The frame loop is running continuously (held keys, playback).
    ticking: Cell<bool>,
    last_frame: Cell<f64>,
    frames_drawn: Cell<u64>,
    disposed: Cell<bool>,
    raf: FrameCallback,
    dom: RefCell<Vec<Listener>>,
    resize: ResizeHook,
}

/// A [`Session`] bound to a canvas: WebGL2 rendering, DOM input, resize handling, and an
/// on-demand render loop. Cheap to clone (shared handle).
///
/// Listeners run after the session has finished applying a change, so they may call back into
/// the viewer freely.
#[derive(Clone)]
pub struct WebViewer {
    inner: Rc<Inner>,
}

fn window() -> Result<web_sys::Window, ViewerError> {
    web_sys::window().ok_or(ViewerError::NoWindow)
}

fn log_error(msg: &str) {
    web_sys::console::error_1(&msg.into());
}

impl WebViewer {
    /// Create a viewer on `canvas`, sized to the canvas's CSS box.
    pub async fn create(
        canvas: HtmlCanvasElement,
        options: ViewerOptions,
    ) -> Result<WebViewer, ViewerError> {
        let dpr = window()?.device_pixel_ratio();
        let (css_w, css_h) = css_size(&canvas);
        let (w, h) = physical(css_w, css_h, dpr);
        canvas.set_width(w);
        canvas.set_height(h);

        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::GL;
        let instance = wgpu::Instance::new(desc);
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| ViewerError::Surface(e.to_string()))?;
        let renderer = WgpuRenderer::with_surface(&instance, surface, w, h).await?;

        let mut session = Session::new();
        session.set_show_grid(options.grid);
        session.take_outbox();
        let inner = Rc::new(Inner {
            canvas: canvas.clone(),
            session: RefCell::new(session),
            renderer: RefCell::new(renderer),
            listeners: RefCell::new(Vec::new()),
            next_listener: Cell::new(1),
            edit_listeners: RefCell::new(Vec::new()),
            change_listeners: RefCell::new(Vec::new()),
            frame_listeners: RefCell::new(Vec::new()),
            frame_requested: Cell::new(false),
            ticking: Cell::new(false),
            last_frame: Cell::new(0.0),
            frames_drawn: Cell::new(0),
            disposed: Cell::new(false),
            raf: RefCell::new(None),
            dom: RefCell::new(Vec::new()),
            resize: RefCell::new(None),
        });
        let viewer = WebViewer { inner };
        viewer.install(options)?;
        viewer.sync_size();
        Ok(viewer)
    }

    fn weak(&self) -> Weak<Inner> {
        Rc::downgrade(&self.inner)
    }

    /// Run `f` with a live viewer if it still exists (callbacks hold weak references).
    fn with(weak: &Weak<Inner>, f: impl FnOnce(WebViewer)) {
        if let Some(inner) = weak.upgrade() {
            f(WebViewer { inner });
        }
    }

    fn install(&self, options: ViewerOptions) -> Result<(), ViewerError> {
        let i = &self.inner;
        let weak = self.weak();
        *i.raf.borrow_mut() = Some(Closure::new(move |t: f64| Self::with(&weak, |v| v.tick(t))));

        if options.input {
            let weak = self.weak();
            let listeners =
                input::attach(&i.canvas, move |e| Self::with(&weak, |v| v.on_input(&e)));
            i.dom.borrow_mut().extend(listeners);
            let weak = self.weak();
            i.dom.borrow_mut().push(Listener::new(
                i.canvas.as_ref(),
                "pointerleave",
                None,
                move |_| Self::with(&weak, |v| v.update(Session::pointer_left)),
            ));
        }

        // Size changes of the canvas box, and (via window resize) device-pixel-ratio changes.
        let weak = self.weak();
        let on_resize =
            Closure::<dyn FnMut(js_sys::Array)>::new(move |_| Self::with(&weak, |v| v.sync_size()));
        let observer = ResizeObserver::new(on_resize.as_ref().unchecked_ref())
            .map_err(|_| ViewerError::Surface("ResizeObserver unavailable".into()))?;
        observer.observe(&i.canvas);
        *i.resize.borrow_mut() = Some((observer, on_resize));
        let weak = self.weak();
        let win = window()?;
        i.dom
            .borrow_mut()
            .push(Listener::new(win.as_ref(), "resize", None, move |_| {
                Self::with(&weak, |v| v.sync_size());
            }));
        Ok(())
    }

    // ------------------------------------------------------------------ session access

    /// Read access to the session. Do not hold the returned borrow across calls that change the
    /// viewer.
    pub fn session(&self) -> Ref<'_, Session> {
        self.inner.session.borrow()
    }

    /// Change the session, then notify listeners and schedule a frame as needed. Every mutation
    /// of the viewer goes through here.
    pub fn update<R>(&self, f: impl FnOnce(&mut Session) -> R) -> R {
        let result = f(&mut self.inner.session.borrow_mut());
        self.flush();
        result
    }

    /// Deliver the session's outbox to listeners and keep the frame loop going.
    fn flush(&self) {
        let i = &self.inner;
        let (outbox, cursor, wants_ticks, needs_redraw) = {
            let mut s = i.session.borrow_mut();
            (
                s.take_outbox(),
                s.cursor(),
                s.wants_ticks(),
                s.needs_redraw(),
            )
        };
        if outbox.changes.cursor {
            let css = match cursor {
                Cursor::Default => "",
                Cursor::Handle => "grab",
                Cursor::Dragging => "grabbing",
                Cursor::Place => "crosshair",
            };
            let _ = i.canvas.style().set_property("cursor", css);
        }
        // Snapshot listeners first: they may subscribe, unsubscribe, or call back in.
        if !outbox.events.is_empty() {
            let listeners: Vec<EventListener> = i
                .listeners
                .borrow()
                .iter()
                .map(|(_, l)| l.clone())
                .collect();
            for e in &outbox.events {
                for l in &listeners {
                    l(e);
                }
            }
        }
        if !outbox.edits.is_empty() {
            let listeners: Vec<EditListener> = i.edit_listeners.borrow().clone();
            for e in &outbox.edits {
                for l in &listeners {
                    l(e);
                }
            }
        }
        if outbox.changes.any() {
            let listeners: Vec<ChangeListener> = i.change_listeners.borrow().clone();
            for l in &listeners {
                l(&outbox.changes);
            }
        }
        if wants_ticks && !i.ticking.get() {
            // Starting to animate: the first step uses a nominal dt, not the time since the
            // last (possibly long-ago) frame.
            i.ticking.set(true);
            i.last_frame.set(0.0);
            self.request_frame();
        }
        if needs_redraw {
            self.request_frame();
        }
    }

    fn report<T>(&self, what: &str, r: Result<T, EngineError>) {
        if let Err(e) = r {
            log_error(&format!("basil: {what} rejected: {e}"));
        }
    }

    // ------------------------------------------------------------------ commands & input

    /// Apply a command. On error the engine state is unchanged.
    pub fn dispatch(&self, command: &Command) -> Result<Vec<Event>, EngineError> {
        self.update(|s| s.dispatch(command))
    }

    pub fn camera(&self, command: CameraCommand) -> Result<Vec<Event>, EngineError> {
        self.dispatch(&Command::Camera { command })
    }

    pub fn set_time(&self, time: Timestamp) -> Result<Vec<Event>, EngineError> {
        self.dispatch(&Command::SetTime { time })
    }

    pub fn upsert_entities(&self, entities: Vec<Entity>) -> Result<Vec<Event>, EngineError> {
        self.dispatch(&Command::UpsertEntities { entities })
    }

    pub fn clear_scene(&self) -> Result<Vec<Event>, EngineError> {
        self.dispatch(&Command::ClearScene)
    }

    pub fn frame_all(&self) -> Result<Vec<Event>, EngineError> {
        self.dispatch(&Command::FrameAll)
    }

    /// Feed a normalized input event straight to camera navigation (no gizmo or selection).
    pub fn handle_input(&self, event: &InputEvent) -> Result<Vec<Event>, EngineError> {
        self.update(|s| s.navigate(event))
    }

    fn on_input(&self, event: &InputEvent) {
        let r = self.update(|s| s.input(event));
        self.report("input", r);
    }

    /// Perform an app action (undo, play, switch view mode, ...).
    pub fn perform(&self, action: &Action) -> Result<(), EngineError> {
        self.update(|s| s.perform(action))
    }

    // ------------------------------------------------------------------ selection & edit tools

    /// Select an entity (or clear with `None`): highlighted, with the transform gizmo, and the
    /// orbit pivot.
    pub fn select(&self, id: Option<EntityId>) {
        self.update(|s| s.select(id));
    }

    pub fn selection(&self) -> Option<EntityId> {
        self.session().selection()
    }

    pub fn set_tool(&self, tool: Tool) {
        self.update(|s| s.set_tool(tool));
    }

    pub fn tool(&self) -> Tool {
        self.session().tool()
    }

    /// True while an edit-tool drag is in progress.
    pub fn is_editing(&self) -> bool {
        self.session().is_editing()
    }

    /// Called when an edit-tool drag finishes and changed the entity.
    pub fn on_edit(&self, listener: impl Fn(&Edit) + 'static) {
        self.inner
            .edit_listeners
            .borrow_mut()
            .push(Rc::new(listener));
    }

    /// Called when session state changes: selection, tool, view, hover, playback, history.
    pub fn on_change(&self, listener: impl Fn(&Changes) + 'static) {
        self.inner
            .change_listeners
            .borrow_mut()
            .push(Rc::new(listener));
    }

    /// Called after each frame is drawn, for UI that must line up with the 3D image (for
    /// example dimension text from [`Session::dimension_labels`]).
    pub fn on_frame(&self, listener: impl Fn() + 'static) {
        self.inner
            .frame_listeners
            .borrow_mut()
            .push(Rc::new(listener));
    }

    // ------------------------------------------------------------------ queries

    /// Read access to the engine. Do not hold the returned borrow across calls that change
    /// the viewer (`dispatch`, `handle_input`, ...).
    pub fn engine(&self) -> Ref<'_, Engine> {
        Ref::map(self.session(), Session::engine)
    }

    pub fn observe(&self) -> CameraObservation {
        self.engine().observe()
    }

    pub fn time(&self) -> Timestamp {
        self.engine().time()
    }

    pub fn pick(&self, x: f64, y: f64) -> Option<Vec3> {
        self.engine().pick(x, y)
    }

    pub fn visible_entity_ids(&self) -> Vec<u32> {
        self.engine().visible_entities().map(|e| e.id.0).collect()
    }

    pub fn scene_bounds(&self) -> Option<Aabb> {
        self.engine().scene().bounds()
    }

    pub fn needs_redraw(&self) -> bool {
        self.session().needs_redraw()
    }

    /// True while something animates (held movement keys, playback).
    pub fn wants_ticks(&self) -> bool {
        self.session().wants_ticks()
    }

    pub fn bindings(&self) -> InputBindings {
        self.engine().bindings().clone()
    }

    pub fn set_bindings(&self, bindings: InputBindings) {
        self.update(|s| s.set_bindings(bindings));
    }

    pub fn canvas(&self) -> &HtmlCanvasElement {
        &self.inner.canvas
    }

    /// Frames actually drawn. Useful to verify render-on-demand.
    pub fn frames_drawn(&self) -> u64 {
        self.inner.frames_drawn.get()
    }

    pub fn adapter_info(&self) -> String {
        let r = self.inner.renderer.borrow();
        format!("{} · {}x MSAA", r.adapter_info(), r.sample_count())
    }

    // ------------------------------------------------------------------ presentation

    pub fn set_show_grid(&self, show: bool) {
        self.update(|s| s.set_show_grid(show));
    }

    pub fn show_grid(&self) -> bool {
        self.session().show_grid()
    }

    /// Tint `entity` as under the pointer (or nothing, with `None`).
    pub fn set_hover(&self, entity: Option<EntityId>) {
        self.update(|s| s.set_hover_entity(entity));
    }

    pub fn hover(&self) -> Option<EntityId> {
        self.session().hover()
    }

    pub fn set_view_mode(&self, mode: ViewMode) {
        self.update(|s| s.set_view_mode(mode));
    }

    pub fn view_mode(&self) -> ViewMode {
        self.session().view_mode()
    }

    /// Wireframe face coloring by an entity property (`None` = plain wireframe).
    pub fn set_color_by(&self, color_by: Option<ColorBy>) {
        self.update(|s| s.set_color_by(color_by));
    }

    pub fn color_by(&self) -> Option<ColorBy> {
        self.session().color_by().cloned()
    }

    /// Entity under a CSS-pixel position. `include_inactive` also considers entities that don't
    /// exist at the current time (inspect mode shows them as ghosts).
    pub fn pick_entity(&self, x: f64, y: f64, include_inactive: bool) -> Option<EntityId> {
        self.engine().pick_entity(x, y, include_inactive)
    }

    /// Background color, sRGB components in 0..1.
    pub fn set_background(&self, rgb: [f32; 3]) {
        self.update(|s| s.set_background(rgb));
    }

    // ------------------------------------------------------------------ events

    /// Subscribe to engine events.
    pub fn on_event(&self, listener: impl Fn(&Event) + 'static) -> ListenerId {
        let id = ListenerId(self.inner.next_listener.get());
        self.inner.next_listener.set(id.0 + 1);
        self.inner
            .listeners
            .borrow_mut()
            .push((id, Rc::new(listener)));
        id
    }

    pub fn off(&self, id: ListenerId) {
        self.inner.listeners.borrow_mut().retain(|(l, _)| *l != id);
    }

    // ------------------------------------------------------------------ frame loop

    /// Schedule a render on the next animation frame (drawn only if something changed).
    pub fn request_frame(&self) {
        let i = &self.inner;
        if i.frame_requested.get() || i.disposed.get() {
            return;
        }
        let (Ok(win), Some(cb)) = (
            window(),
            i.raf.borrow().as_ref().map(|c| c.as_ref().clone()),
        ) else {
            return;
        };
        if win.request_animation_frame(cb.unchecked_ref()).is_ok() {
            i.frame_requested.set(true);
        }
    }

    fn tick(&self, now: f64) {
        let i = &self.inner;
        i.frame_requested.set(false);
        if i.disposed.get() {
            return;
        }
        if self.wants_ticks() {
            let last = i.last_frame.get();
            // Clamp dt so a backgrounded tab doesn't teleport the camera when it returns.
            let dt = if last > 0.0 {
                ((now - last) / 1000.0).min(0.1)
            } else {
                1.0 / 60.0
            };
            let r = self.update(|s| s.tick(dt));
            self.report("tick", r);
        }
        i.last_frame.set(now);
        self.draw();
        let animating = self.wants_ticks();
        i.ticking.set(animating);
        if animating {
            self.request_frame();
        }
    }

    /// Render now if anything changed since the last frame.
    fn draw(&self) {
        let i = &self.inner;
        if !self.needs_redraw() {
            return;
        }
        let frame = i.session.borrow_mut().frame();
        let result = i.renderer.borrow_mut().render(&frame);
        match result {
            Ok(()) => {
                i.session.borrow_mut().mark_drawn();
                i.frames_drawn.set(i.frames_drawn.get() + 1);
                let listeners: Vec<FrameListener> = i.frame_listeners.borrow().clone();
                for l in listeners {
                    l();
                }
            }
            // Nothing was drawn; still needs a redraw, so try again next frame.
            Err(RenderError::NotReady) => self.request_frame(),
            Err(e) => log_error(&format!("basil: render failed: {e}")),
        }
    }

    fn sync_size(&self) {
        let i = &self.inner;
        if i.disposed.get() {
            return;
        }
        let dpr = window().map_or(1.0, |w| w.device_pixel_ratio());
        let (css_w, css_h) = css_size(&i.canvas);
        let (w, h) = physical(css_w, css_h, dpr);
        // Assigning canvas.width clears it, even to the same value, so only assign on change.
        if i.canvas.width() != w {
            i.canvas.set_width(w);
        }
        if i.canvas.height() != h {
            i.canvas.set_height(h);
        }
        let resized = {
            let mut r = i.renderer.borrow_mut();
            let before = r.size();
            r.resize(w, h);
            r.size() != before
        };
        let r = self.update(|s| {
            if resized {
                s.request_redraw();
            }
            s.set_viewport(css_w, css_h)
        });
        self.report("resize", r);
        // Resizes are noticed after layout, right before the browser paints, and resizing the
        // canvas cleared it: draw now, or this frame (every frame of a drag) paints it blank.
        if resized {
            self.draw();
        }
        self.request_frame();
    }

    /// Detach input and observers and stop rendering. The canvas is left as-is.
    pub fn dispose(&self) {
        let i = &self.inner;
        if i.disposed.replace(true) {
            return;
        }
        i.dom.borrow_mut().clear();
        if let Some((observer, _cb)) = i.resize.borrow_mut().take() {
            observer.disconnect();
        }
        i.listeners.borrow_mut().clear();
        i.edit_listeners.borrow_mut().clear();
        i.change_listeners.borrow_mut().clear();
        i.frame_listeners.borrow_mut().clear();
        // A frame callback may still be pending; keep its closure alive so it can no-op.
        if let Some(cb) = i.raf.borrow_mut().take() {
            cb.forget();
        }
    }
}

fn css_size(canvas: &HtmlCanvasElement) -> (f64, f64) {
    (
        canvas.client_width().max(1) as f64,
        canvas.client_height().max(1) as f64,
    )
}

fn physical(css_w: f64, css_h: f64, dpr: f64) -> (u32, u32) {
    let px = |css: f64| (css * dpr).round().max(1.0) as u32;
    (px(css_w), px(css_h))
}
