//! The window: input, resizing and deciding when to draw.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Ime, KeyEvent, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::wayland::{EventLoopBuilderExtWayland, WindowAttributesExtWayland};
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11};
use winit::window::{UserAttentionType, Window, WindowId};

use crate::cli::{Backend, Options};
use crate::config::Config;
use crate::font::Fonts;
use crate::gl::{GlWindow, renderer_name};
use crate::keys;
use crate::pty::{self, Event, Session, Shell};
use crate::render::Renderer;
use crate::term::{Frame, Size, Term};

const DEFAULT_COLS: f64 = 100.0;
const DEFAULT_ROWS: f64 = 30.0;

/// Prints how long each startup step took when CINDER_TIMING is set.
struct Timing(Option<Instant>);

impl Timing {
    fn mark(&self, step: &str) {
        if let Some(start) = self.0 {
            eprintln!(
                "cinder: {:7.1} ms  {step}",
                start.elapsed().as_secs_f64() * 1e3
            );
        }
    }
}

pub fn run(options: Options, started: Instant) -> Result<(), Box<dyn Error>> {
    let timing = Timing(std::env::var_os("CINDER_TIMING").map(|_| started));
    let config = Config::default();

    // Finding fonts takes a while; do it while connecting to the display.
    let (family, px) = (
        config.font_family.clone(),
        points_to_pixels(config.font_size, 1.0),
    );
    let fonts = std::thread::spawn(move || Fonts::new(&family, px));

    let mut builder = EventLoop::<Event>::with_user_event();
    match pick_backend(options.backend)? {
        Backend::Wayland => EventLoopBuilderExtWayland::with_wayland(&mut builder),
        _ => EventLoopBuilderExtX11::with_x11(&mut builder),
    };
    let event_loop = builder.build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    timing.mark("connected to the display");

    let mut app = App {
        proxy: event_loop.create_proxy(),
        config,
        options,
        fonts: Some(fonts),
        timing,
        state: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

/// Prefers Wayland if its compositor really answers, so that a stale
/// WAYLAND_DISPLAY still leaves X11 as a fallback.
fn pick_backend(wanted: Backend) -> Result<Backend, String> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let wayland = || {
        if set("WAYLAND_SOCKET").is_some() {
            return true;
        }
        let Some(name) = set("WAYLAND_DISPLAY") else {
            return false;
        };
        let dir = set("XDG_RUNTIME_DIR").unwrap_or_default();
        std::os::unix::net::UnixStream::connect(Path::new(&dir).join(name)).is_ok()
    };
    match wanted {
        Backend::Auto if wayland() => Ok(Backend::Wayland),
        Backend::Auto if set("DISPLAY").is_some() => Ok(Backend::X11),
        Backend::Auto => Err("no display found: neither Wayland nor X11 is available".into()),
        Backend::Wayland if !wayland() => {
            Err("cannot reach a Wayland compositor; check WAYLAND_DISPLAY".into())
        }
        Backend::X11 if set("DISPLAY").is_none() => {
            Err("cannot use X11: DISPLAY is not set".into())
        }
        forced => Ok(forced),
    }
}

fn points_to_pixels(points: f32, scale: f64) -> f32 {
    (points as f64 * scale * 96.0 / 72.0) as f32
}

struct App {
    proxy: EventLoopProxy<Event>,
    config: Config,
    options: Options,
    fonts: Option<JoinHandle<std::io::Result<Fonts>>>,
    timing: Timing,
    state: Option<State>,
    error: Option<Box<dyn Error>>,
}

/// What exists once the window is open.
struct State {
    renderer: Renderer,
    session: Arc<Session>,
    frame: Frame,
    mods: ModifiersState,
    focused: bool,
    occluded: bool,
    /// Something other than the terminal changed, so draw even without a new frame.
    dirty: bool,
    drawn_once: bool,
    /// Fractions of a line left over from smooth scrolling.
    scroll_rest: f64,
    gl_window: GlWindow,
}

impl App {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<State, Box<dyn Error>> {
        let fonts = self.fonts.take().ok_or("window opened twice")?;
        let fonts = fonts.join().map_err(|_| "loading fonts failed")??;
        self.timing.mark("fonts loaded");

        let m = fonts.metrics();
        let pad = 2.0 * self.config.padding as f64;
        let size = LogicalSize::new(
            DEFAULT_COLS * m.cell_w as f64 + pad,
            DEFAULT_ROWS * m.cell_h as f64 + pad,
        );
        let title = self.options.title.as_deref().unwrap_or("Cinder");
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(size);
        let attributes = WindowAttributesExtWayland::with_name(attributes, "cinder", "cinder");
        let attributes = WindowAttributesExtX11::with_name(attributes, "cinder", "cinder");
        let (gl_window, gl) = GlWindow::new(event_loop, attributes)?;
        gl_window.window.set_ime_allowed(true);
        let mut renderer = Renderer::new(gl, fonts)?;
        if self.timing.0.is_some() {
            let name = renderer_name(renderer.gl());
            self.timing.mark(&format!(
                "window and OpenGL ready ({})",
                name.to_string_lossy()
            ));
        }

        let scale = gl_window.window.scale_factor();
        self.apply_scale(&mut renderer, scale);
        let inner = gl_window.window.inner_size();
        renderer.set_viewport(inner.width, inner.height);

        let shell = Shell {
            command: self.options.command.clone(),
            working_directory: self.options.working_directory.clone(),
            term: self.config.term.clone(),
        };
        let term = Term::new(term_size(&renderer), &self.config);
        let proxy = self.proxy.clone();
        let session = pty::spawn(&shell, term, move |event| {
            // Fails only once the window is gone, when nobody needs it.
            let _ = proxy.send_event(event);
        })?;
        self.timing.mark("shell started");

        gl_window.window.request_redraw();
        Ok(State {
            renderer,
            session,
            frame: Frame::default(),
            mods: ModifiersState::empty(),
            focused: true,
            occluded: false,
            dirty: true,
            drawn_once: false,
            scroll_rest: 0.0,
            gl_window,
        })
    }

    fn apply_scale(&self, renderer: &mut Renderer, scale: f64) {
        let padding = (self.config.padding as f64 * scale).round() as i32;
        renderer.set_font_size(points_to_pixels(self.config.font_size, scale), padding);
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() {
            match self.open(event_loop) {
                Ok(state) => self.state = Some(state),
                Err(e) => self.fail(event_loop, e),
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Redraw => {
                if let Some(state) = &self.state {
                    state.gl_window.window.request_redraw();
                }
            }
            Event::Exit => event_loop.exit(),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
            if let Some(mut state) = self.state.take() {
                self.apply_scale(&mut state.renderer, scale_factor);
                state.resized();
                self.state = Some(state);
            }
            return;
        }
        let Some(state) = &mut self.state else { return };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                state.gl_window.resize(size.width, size.height);
                state.renderer.set_viewport(size.width, size.height);
                state.resized();
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = state.redraw() {
                    return self.fail(event_loop, e.into());
                }
                if !state.drawn_once {
                    state.drawn_once = true;
                    self.timing.mark("first frame drawn");
                }
            }
            WindowEvent::Occluded(occluded) => {
                state.occluded = occluded;
                state.refresh();
            }
            WindowEvent::Focused(focused) => {
                state.focused = focused;
                if state.session.term().modes().focus_events {
                    state
                        .session
                        .write(if focused { b"\x1b[I" } else { b"\x1b[O" });
                }
                state.refresh();
            }
            WindowEvent::ModifiersChanged(mods) => state.mods = mods.state(),
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                state.key(&event);
            }
            WindowEvent::Ime(Ime::Commit(text)) => state.send(text.as_bytes()),
            WindowEvent::MouseWheel { delta, .. } => {
                state.wheel(delta, self.config.scroll_lines);
            }
            _ => {}
        }
    }
}

impl State {
    /// Draws even if the terminal's contents did not change.
    fn refresh(&mut self) {
        self.dirty = true;
        self.gl_window.window.request_redraw();
    }

    fn resized(&mut self) {
        self.session.resize(term_size(&self.renderer));
        self.refresh();
    }

    fn redraw(&mut self) -> Result<(), glutin::error::Error> {
        if self.occluded {
            return Ok(());
        }
        self.session.redraw_started();
        let (new_frame, title, bell) = {
            let mut term = self.session.term();
            (
                term.draw_frame(&mut self.frame),
                term.take_title(),
                term.take_bell(),
            )
        };
        if let Some(title) = title {
            self.gl_window
                .window
                .set_title(if title.is_empty() { "Cinder" } else { &title });
        }
        if bell && !self.focused {
            self.gl_window
                .window
                .request_user_attention(Some(UserAttentionType::Informational));
        }
        if !new_frame && !self.dirty {
            return Ok(());
        }
        self.dirty = false;
        self.renderer.draw(&self.frame, self.focused);
        self.gl_window.present()
    }

    /// Sends typed input, jumping back to the prompt if scrolled away.
    fn send(&mut self, bytes: &[u8]) {
        let scrolled = {
            let mut term = self.session.term();
            let scrolled = term.view_offset() > 0;
            term.scroll_to_bottom();
            scrolled
        };
        if scrolled {
            self.refresh();
        }
        self.session.write(bytes);
    }

    fn key(&mut self, event: &KeyEvent) {
        let app_cursor = {
            let mut term = self.session.term();
            if self.mods == ModifiersState::SHIFT && !term.is_alt() {
                let page = term.size().rows.saturating_sub(1).max(1) as isize;
                let lines = match event.logical_key {
                    Key::Named(NamedKey::PageUp) => Some(page),
                    Key::Named(NamedKey::PageDown) => Some(-page),
                    Key::Named(NamedKey::Home) => Some(isize::MAX),
                    Key::Named(NamedKey::End) => Some(isize::MIN),
                    _ => None,
                };
                if let Some(lines) = lines {
                    term.scroll_view(lines);
                    drop(term);
                    return self.refresh();
                }
            }
            term.modes().app_cursor
        };
        let bytes = keys::encode(
            &event.logical_key,
            event.text.as_deref(),
            self.mods,
            app_cursor,
        );
        if let Some(bytes) = bytes {
            self.send(&bytes);
        }
    }

    fn wheel(&mut self, delta: MouseScrollDelta, lines_per_notch: usize) {
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y as f64 * lines_per_notch as f64,
            MouseScrollDelta::PixelDelta(p) => p.y / self.renderer.metrics().cell_h as f64,
        };
        if self.scroll_rest * lines < 0.0 {
            self.scroll_rest = 0.0;
        }
        self.scroll_rest += lines;
        let whole = self.scroll_rest.trunc();
        self.scroll_rest -= whole;
        let whole = whole as isize;
        if whole == 0 {
            return;
        }
        let mut term = self.session.term();
        let modes = term.modes();
        if !term.is_alt() {
            term.scroll_view(whole);
            drop(term);
            self.refresh();
        } else if modes.alternate_scroll && modes.mouse == 0 {
            // Pagers and the like don't know about the wheel, but do arrows.
            drop(term);
            let key = match (whole > 0, modes.app_cursor) {
                (true, false) => "\x1b[A",
                (true, true) => "\x1bOA",
                (false, false) => "\x1b[B",
                (false, true) => "\x1bOB",
            };
            self.session
                .write(key.repeat(whole.unsigned_abs()).as_bytes());
        }
    }
}

fn term_size(renderer: &Renderer) -> Size {
    let (cols, rows) = renderer.grid_size();
    let m = renderer.metrics();
    Size {
        cols,
        rows,
        cell_w: m.cell_w as usize,
        cell_h: m.cell_h as usize,
    }
}
