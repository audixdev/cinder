//! The window: input, resizing and deciding when to draw.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::platform::wayland::{EventLoopBuilderExtWayland, WindowAttributesExtWayland};
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11};
use winit::raw_window_handle::HasDisplayHandle;
use winit::window::{CursorIcon, Fullscreen, UserAttentionType, Window, WindowId};

use crate::bindings::Action;
use crate::cli::{Backend, Options};
use crate::clipboard::{Clipboard, Pasted, prepare_paste};
use crate::color::Rgb;
use crate::config::{self, Config, Shape};
use crate::font::Fonts;
use crate::gl::{GlWindow, renderer_name};
use crate::pty::{self, Session, Shell};
use crate::render::{Look, Renderer};
use crate::term::cell::{Cell, Color, flag};
use crate::term::selection::Unit;
use crate::term::{CursorShape, Events, Frame, Size, Term};
use crate::{keys, mouse, terminfo, watch};

/// Clicks closer together than this count as double or triple clicks.
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// How often the view moves while dragging beyond its edge.
const AUTOSCROLL: Duration = Duration::from_millis(40);

/// A decoded picture: width, height and RGBA pixels.
type Picture = (u32, u32, Vec<u8>);

#[derive(Debug)]
pub enum AppEvent {
    Session(pty::Event),
    Pasted(Pasted),
    ConfigChanged,
    Background(PathBuf, Result<Picture, String>),
}

/// Prints how long each startup step took when CINDER_TIMING is set.
struct Timing(Option<Instant>);

impl Timing {
    fn mark(&self, step: &str) {
        if let Some(start) = self.0 {
            let ms = start.elapsed().as_secs_f64() * 1e3;
            eprintln!("cinder: {ms:7.1} ms  {step}");
        }
    }
}

pub fn run(options: Options, started: Instant) -> Result<(), Box<dyn Error>> {
    let timing = Timing(std::env::var_os("CINDER_TIMING").map(|_| started));
    let config_dir = config::directory();
    let (config, problem) = match config_dir.as_deref().map(config::load) {
        Some(Ok(config)) => (config, None),
        Some(Err(e)) => (Config::default(), Some(e)),
        None => (Config::default(), None),
    };

    // Finding fonts takes a while; do it while connecting to the display.
    let (font, px) = (config.font.clone(), points_to_pixels(config.font.size, 1.0));
    let fonts = std::thread::spawn(move || Fonts::new(&font, px));

    let mut builder = EventLoop::<AppEvent>::with_user_event();
    match pick_backend(options.backend)? {
        Backend::Wayland => EventLoopBuilderExtWayland::with_wayland(&mut builder),
        _ => EventLoopBuilderExtX11::with_x11(&mut builder),
    };
    let event_loop = builder.build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    timing.mark("connected to the display");

    let proxy = event_loop.create_proxy();
    load_background(&config, &proxy);
    let mut app = App {
        proxy,
        config,
        config_dir,
        options,
        fonts: Some(fonts),
        timing,
        state: None,
        problem: None,
        error: None,
    };
    app.report(problem);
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

/// Decodes the background image, if there is one, without holding up the window.
fn load_background(config: &Config, proxy: &EventLoopProxy<AppEvent>) {
    let path = config.window.background_image.clone();
    if path.as_os_str().is_empty() {
        return;
    }
    let proxy = proxy.clone();
    std::thread::spawn(move || {
        let decode = || -> Result<Picture, String> {
            let reader = image::ImageReader::open(&path).map_err(|e| e.to_string())?;
            let reader = reader.with_guessed_format().map_err(|e| e.to_string())?;
            let mut picture = reader.decode().map_err(|e| e.to_string())?;
            // Larger than any screen only costs memory.
            if picture.width().max(picture.height()) > 4096 {
                picture = picture.thumbnail(4096, 4096);
            }
            let picture = picture.into_rgba8();
            Ok((picture.width(), picture.height(), picture.into_raw()))
        };
        let result = decode().map_err(|e| format!("window.background_image: {e}"));
        let _ = proxy.send_event(AppEvent::Background(path, result));
    });
}

struct App {
    proxy: EventLoopProxy<AppEvent>,
    config: Config,
    config_dir: Option<PathBuf>,
    options: Options,
    fonts: Option<JoinHandle<std::io::Result<Fonts>>>,
    timing: Timing,
    state: Option<State>,
    /// What is wrong with the configuration, shown in the window.
    problem: Option<String>,
    error: Option<Box<dyn Error>>,
}

/// A mouse button held down over the text.
struct Drag {
    /// The link under it, opened if the button is released there too.
    link: Option<String>,
    /// Where the button went down; moving away makes it a selection.
    start: (usize, usize),
}

/// What exists once the window is open.
struct State {
    renderer: Renderer,
    session: Arc<Session>,
    clipboard: Option<Clipboard>,
    frame: Frame,
    mods: ModifiersState,
    /// Points added to the configured font size.
    zoom: f32,
    focused: bool,
    occluded: bool,
    /// Something other than the terminal changed, so draw even without a new frame.
    dirty: bool,
    drawn_once: bool,
    /// Fractions of a line left over from smooth scrolling.
    scroll_rest: f64,
    /// The dark half of a cursor blink, and when that changes.
    cursor_off: bool,
    next_blink: Option<Instant>,
    /// Text being composed with an input method.
    preedit: String,
    ime_spot: Option<(usize, usize)>,
    pointer: PhysicalPosition<f64>,
    pointer_hidden: bool,
    icon: CursorIcon,
    /// Buttons whose press was reported to the program.
    reported: Vec<u16>,
    last_report: (usize, usize),
    drag: Option<Drag>,
    next_autoscroll: Option<Instant>,
    /// Time, cell and number of the last click, to recognise double clicks.
    last_click: Option<(Instant, (usize, usize), usize)>,
    /// Rows at the bottom taken up by the error message.
    banner_rows: usize,
    stats: Option<Stats>,
    gl_window: GlWindow,
}

/// Counted when CINDER_STATS is set, and printed at the end.
#[derive(Default)]
struct Stats {
    draws: u64,
    images: u64,
    drawing: Duration,
    longest: Duration,
}

impl App {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<State, Box<dyn Error>> {
        let fonts = self.fonts.take().ok_or("window opened twice")?;
        let fonts = fonts.join().map_err(|_| "loading fonts failed")??;
        self.timing.mark("fonts loaded");

        let (m, w) = (fonts.metrics(), &self.config.window);
        let size = LogicalSize::new(
            w.columns as f64 * m.cell_w as f64 + 2.0 * w.padding_x as f64,
            w.rows as f64 * m.cell_h as f64 + 2.0 * w.padding_y as f64,
        );
        let title = self.options.title.as_deref().unwrap_or("Cinder");
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(size)
            .with_decorations(w.decorations)
            .with_transparent(w.opacity < 1.0)
            .with_blur(w.blur);
        let attributes = WindowAttributesExtWayland::with_name(attributes, "cinder", "cinder");
        let attributes = WindowAttributesExtX11::with_name(attributes, "cinder", "cinder");
        let (gl_window, gl) = GlWindow::new(event_loop, attributes)?;
        gl_window.window.set_ime_allowed(true);
        gl_window.window.set_cursor(CursorIcon::Text);
        let renderer = Renderer::new(gl, fonts)?;
        if self.timing.0.is_some() {
            let name = renderer_name(renderer.gl());
            let name = name.to_string_lossy();
            self.timing
                .mark(&format!("window and OpenGL ready ({name})"));
        }

        let mut renderer = renderer;
        apply_scale(
            &self.config,
            0.0,
            &mut renderer,
            gl_window.window.scale_factor(),
        );
        let inner = gl_window.window.inner_size();
        renderer.set_viewport(inner.width, inner.height);

        let settings = &self.config.shell;
        let mut command = self.options.command.clone();
        if command.is_empty() && !settings.program.is_empty() {
            command.push(settings.program.clone());
        }
        if self.options.command.is_empty() && !settings.args.is_empty() {
            if command.is_empty() {
                command.push(pty::default_shell());
            }
            command.extend(settings.args.iter().cloned());
        }
        let configured = Some(&settings.working_directory).filter(|d| !d.as_os_str().is_empty());
        let mut env = terminfo::environment(&settings.term);
        env.extend(settings.env.clone());
        let shell = Shell {
            command,
            working_directory: self
                .options
                .working_directory
                .as_ref()
                .or(configured)
                .cloned(),
            env,
        };
        let term = Term::new(term_size(&renderer), &self.config);
        let proxy = self.proxy.clone();
        let session = pty::spawn(&shell, term, move |event| {
            // Fails only once the window is gone, when nobody needs it.
            let _ = proxy.send_event(AppEvent::Session(event));
        })?;
        self.timing.mark("shell started");

        gl_window.window.request_redraw();
        Ok(State {
            renderer,
            session,
            clipboard: None,
            frame: Frame::default(),
            mods: ModifiersState::empty(),
            zoom: 0.0,
            focused: true,
            occluded: false,
            dirty: true,
            drawn_once: false,
            scroll_rest: 0.0,
            cursor_off: false,
            next_blink: None,
            preedit: String::new(),
            ime_spot: None,
            pointer: PhysicalPosition::new(0.0, 0.0),
            pointer_hidden: false,
            icon: CursorIcon::Text,
            reported: Vec::new(),
            last_report: (usize::MAX, 0),
            drag: None,
            next_autoscroll: None,
            last_click: None,
            banner_rows: 0,
            stats: std::env::var_os("CINDER_STATS").map(|_| Stats::default()),
            gl_window,
        })
    }

    /// Starts what can wait until the first frame is on screen.
    fn opened(&mut self, event_loop: &ActiveEventLoop) {
        self.timing.mark("first frame drawn");
        let Some(state) = &mut self.state else { return };
        if let Ok(display) = event_loop.display_handle() {
            let proxy = self.proxy.clone();
            let deliver = move |pasted| drop(proxy.send_event(AppEvent::Pasted(pasted)));
            // SAFETY: `exiting` drops it before the event loop closes the display.
            state.clipboard = Some(unsafe { Clipboard::new(display.as_raw(), deliver) });
        }
        if let Some(dir) = self.config_dir.clone() {
            let proxy = self.proxy.clone();
            watch::start(dir, move || drop(proxy.send_event(AppEvent::ConfigChanged)));
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        self.error = Some(error);
        event_loop.exit();
    }

    /// Shows or takes away the message about the configuration.
    fn report(&mut self, problem: Option<String>) {
        if self.problem == problem {
            return;
        }
        if let Some(problem) = &problem {
            eprintln!("cinder: {problem}");
        }
        self.problem = problem;
        if let Some(state) = &mut self.state {
            state.refresh();
        }
    }

    /// Reads the configuration again and applies what changed.
    fn reload(&mut self) {
        let Some(dir) = &self.config_dir else { return };
        let new = match config::load(dir) {
            Ok(new) => new,
            Err(e) => return self.report(Some(e)),
        };
        self.report(None);
        let Some(state) = &mut self.state else { return };
        if new == self.config {
            return;
        }
        let window = &state.gl_window.window;
        let scale = window.scale_factor();
        if new.font != self.config.font {
            match Fonts::new(&new.font, points_to_pixels(new.font.size, scale)) {
                Ok(fonts) => state.renderer.set_fonts(fonts),
                Err(e) => return self.report(Some(format!("font: {e}"))),
            }
        }
        let (old, w) = (&self.config.window, &new.window);
        if w.opacity != old.opacity {
            window.set_transparent(w.opacity < 1.0);
        }
        if w.blur != old.blur {
            window.set_blur(w.blur);
        }
        if w.decorations != old.decorations {
            window.set_decorations(w.decorations);
        }
        if w.background_image != old.background_image {
            state.renderer.set_background(None);
            load_background(&new, &self.proxy);
        }
        state.session.term().configure(&new);
        apply_scale(&new, state.zoom, &mut state.renderer, scale);
        self.config = new;
        state.resized();
    }

    fn act(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        if action == Action::ReloadConfig {
            load_background(&self.config, &self.proxy);
            return self.reload();
        }
        let Some(state) = &mut self.state else { return };
        let clipboard = state.clipboard.as_ref();
        let page = state.session.term().size().rows.saturating_sub(1).max(1) as isize;
        match action {
            Action::Copy => {
                let text = state.session.term().selected_text();
                if let (Some(text), Some(clipboard)) = (text, clipboard) {
                    clipboard.copy(false, text);
                }
            }
            Action::Paste => clipboard.into_iter().for_each(|c| c.paste(false, false)),
            Action::PastePrimary => clipboard.into_iter().for_each(|c| c.paste(true, false)),
            Action::ScrollPageUp => state.scroll(page),
            Action::ScrollPageDown => state.scroll(-page),
            Action::ScrollLineUp => state.scroll(1),
            Action::ScrollLineDown => state.scroll(-1),
            Action::ScrollToTop => state.scroll(isize::MAX),
            Action::ScrollToBottom => state.scroll(isize::MIN),
            Action::IncreaseFontSize => self.zoom(|z| z + 1.0),
            Action::DecreaseFontSize => self.zoom(|z| z - 1.0),
            Action::ResetFontSize => self.zoom(|_| 0.0),
            Action::NewWindow => {
                let exe = std::env::current_exe().unwrap_or_else(|_| "cinder".into());
                // An update may have replaced the file we were started from.
                let exe = exe
                    .to_string_lossy()
                    .trim_end_matches(" (deleted)")
                    .to_owned();
                let mut command = Command::new(exe);
                match self.options.backend {
                    Backend::Auto => {}
                    Backend::Wayland => drop(command.arg("--backend=wayland")),
                    Backend::X11 => drop(command.arg("--backend=x11")),
                }
                if let Some(dir) = state.session.working_directory() {
                    command.arg("--working-directory").arg(dir);
                }
                launch(command);
            }
            Action::ToggleFullscreen => {
                let window = &state.gl_window.window;
                let full = window.fullscreen().is_none();
                window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
            }
            Action::Text(text) => state.send(text.as_bytes()),
            Action::ReloadConfig | Action::None => {}
        }
        let _ = event_loop;
    }

    fn zoom(&mut self, change: impl Fn(f32) -> f32) {
        let Some(state) = &mut self.state else { return };
        let size = self.config.font.size;
        state.zoom = (size + change(state.zoom)).clamp(4.0, 200.0) - size;
        let scale = state.gl_window.window.scale_factor();
        apply_scale(&self.config, state.zoom, &mut state.renderer, scale);
        state.resized();
    }

    fn key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        let Some(state) = &mut self.state else { return };
        if self.config.mouse.hide_when_typing && !state.pointer_hidden && event.text.is_some() {
            state.pointer_hidden = true;
            state.gl_window.window.set_cursor_visible(false);
        }
        state.restart_blink(&self.config);
        let (alt_screen, app_cursor) = {
            let term = state.session.term();
            (term.is_alt(), term.modes().app_cursor)
        };
        let plain = keys::for_shortcuts(event.key_without_modifiers(), event.physical_key);
        let typed = keys::for_shortcuts(event.logical_key.clone(), event.physical_key);
        let action = self
            .config
            .bindings
            .find(&plain, &typed, state.mods)
            .cloned();
        let scrolls = matches!(
            action,
            Some(
                Action::ScrollPageUp
                    | Action::ScrollPageDown
                    | Action::ScrollLineUp
                    | Action::ScrollLineDown
                    | Action::ScrollToTop
                    | Action::ScrollToBottom
            )
        );
        if let Some(action) = action.filter(|_| !(scrolls && alt_screen)) {
            return self.act(action, event_loop);
        }
        let key = if state.mods.control_key() {
            &typed
        } else {
            &event.logical_key
        };
        if let Some(bytes) = keys::encode(key, event.text.as_deref(), state.mods, app_cursor) {
            state.send(&bytes);
        }
    }

    fn mouse_button(&mut self, button: MouseButton, pressed: bool) {
        let Some(state) = &mut self.state else { return };
        let (cell, edge) = state.pointer_cell();
        if pressed && state.banner_rows > 0 {
            let rows = state.session.term().size().rows;
            if cell.1 >= rows - state.banner_rows.min(rows) {
                return self.report(None);
            }
        }
        let modes = state.session.term().modes();
        let code = mouse::button_code(button);
        let grabbed = modes.mouse != 0 && !state.mods.shift_key();
        let link = if pressed && button == MouseButton::Left {
            state.update_hover(&self.config);
            state.session.term().hovered().map(str::to_owned)
        } else {
            None
        };

        // A release goes wherever the press went.
        let was_reported = code.is_some_and(|c| state.reported.contains(&c));
        if let Some(code) = code
            && (if pressed {
                grabbed && link.is_none()
            } else {
                was_reported
            })
        {
            let kind = if pressed {
                mouse::Kind::Press
            } else {
                mouse::Kind::Release
            };
            state.reported.retain(|c| *c != code);
            if pressed {
                state.reported.push(code);
            }
            return state.report_mouse(kind, Some(code));
        }

        match (button, pressed) {
            (MouseButton::Left, true) => {
                let now = Instant::now();
                let count = match state.last_click {
                    Some((at, place, n)) if now - at < MULTI_CLICK && place == cell => n % 3 + 1,
                    _ => 1,
                };
                state.last_click = Some((now, cell, count));
                let mut term = state.session.term();
                let point = term.point(cell.1, cell.0, edge);
                if state.mods.shift_key() && modes.mouse == 0 && term.has_selection() {
                    term.extend_selection(point);
                } else {
                    let unit = [Unit::Character, Unit::Word, Unit::Line][count - 1];
                    term.select(point, unit);
                }
                drop(term);
                state.drag = Some(Drag { link, start: cell });
                state.refresh();
            }
            (MouseButton::Left, false) => {
                state.next_autoscroll = None;
                let Some(drag) = state.drag.take() else {
                    return;
                };
                let text = state.session.term().selected_text();
                if let Some(link) = drag.link.filter(|_| drag.start == cell && text.is_none()) {
                    let mut command = Command::new(&self.config.mouse.link_opener);
                    command.arg(link);
                    return launch(command);
                }
                if let (Some(text), Some(clipboard)) = (text, &state.clipboard) {
                    if self.config.mouse.copy_on_select {
                        clipboard.copy(false, text.clone());
                    }
                    clipboard.copy(true, text);
                }
            }
            (MouseButton::Middle, true) => {
                if let Some(clipboard) = &state.clipboard {
                    clipboard.paste(true, false);
                }
            }
            _ => {}
        }
    }

    /// Deals with what programs asked of the window.
    fn handle(&mut self, events: Events) {
        let Some(state) = &mut self.state else { return };
        let window = &state.gl_window.window;
        if let Some(title) = events.title {
            window.set_title(if title.is_empty() { "Cinder" } else { &title });
        }
        if events.bell && !state.focused && self.config.window.urgent_on_bell {
            window.request_user_attention(Some(UserAttentionType::Informational));
        }
        let Some(clipboard) = &state.clipboard else {
            return;
        };
        if self.config.clipboard.allow_write {
            for (primary, text) in events.copy {
                clipboard.copy(primary, text);
            }
        }
        if let Some(primary) = events.paste_request
            && self.config.clipboard.allow_read
        {
            clipboard.paste(primary, true);
        }
    }
}

/// Starts a program that lives on by itself.
fn launch(mut command: Command) {
    let name = command.get_program().to_string_lossy().into_owned();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        // Someone has to wait for it, or it stays around as a zombie.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => eprintln!("cinder: cannot start {name}: {e}"),
    }
}

fn apply_scale(config: &Config, zoom: f32, renderer: &mut Renderer, scale: f64) {
    let pixels = |v: u32| (v as f64 * scale).round() as i32;
    renderer.set_padding(
        pixels(config.window.padding_x),
        pixels(config.window.padding_y),
    );
    renderer.set_font_size(points_to_pixels(config.font.size + zoom, scale));
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_none() {
            match self.open(event_loop) {
                Ok(state) => self.state = Some(state),
                Err(e) => self.fail(event_loop, e),
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        let Some(state) = &mut self.state else { return };
        match event {
            AppEvent::Session(pty::Event::Redraw) => state.gl_window.window.request_redraw(),
            AppEvent::Session(pty::Event::News) => {
                state.session.news_started();
                let events = state.session.term().take_events();
                self.handle(events);
            }
            AppEvent::Session(pty::Event::Exit) => event_loop.exit(),
            AppEvent::Pasted(pasted) => state.pasted(pasted),
            AppEvent::ConfigChanged => self.reload(),
            AppEvent::Background(path, result) => {
                if path != self.config.window.background_image {
                    return;
                }
                match result {
                    Ok(picture) => {
                        state.renderer.set_background(Some(picture));
                        state.refresh();
                    }
                    Err(e) => self.report(Some(e)),
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(state) = &mut self.state else { return };
        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                apply_scale(&self.config, state.zoom, &mut state.renderer, scale_factor);
                state.resized();
            }
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) if size.width > 0 && size.height > 0 => {
                state.gl_window.resize(size.width, size.height);
                state.renderer.set_viewport(size.width, size.height);
                state.resized();
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = state.redraw(&self.config, self.problem.as_deref()) {
                    return self.fail(event_loop, e.into());
                }
                if !state.drawn_once && !state.occluded {
                    state.drawn_once = true;
                    self.opened(event_loop);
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
                state.restart_blink(&self.config);
                state.refresh();
            }
            WindowEvent::ModifiersChanged(mods) => {
                state.mods = mods.state();
                state.update_hover(&self.config);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state == ElementState::Pressed => {
                self.key(&event, event_loop);
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                state.preedit.clear();
                state.send(text.as_bytes());
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) if state.preedit != text => {
                state.preedit = text;
                state.refresh();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                state.wheel(delta, self.config.scrollback.wheel_lines);
            }
            WindowEvent::MouseInput { button, state, .. } => {
                self.mouse_button(button, state == ElementState::Pressed);
            }
            WindowEvent::CursorMoved { position, .. } => {
                state.pointer = position;
                state.moved(&self.config);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = &mut self.state else { return };
        let now = Instant::now();
        if state.next_blink.is_some_and(|at| at <= now) {
            state.cursor_off = !state.cursor_off;
            state.next_blink = Some(now + state.blink_interval(&self.config));
            state.refresh();
        }
        if state.next_autoscroll.is_some_and(|at| at <= now) {
            state.autoscroll();
        }
        let next = [state.next_blink, state.next_autoscroll]
            .into_iter()
            .flatten()
            .min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // The display closes right after this, so everything that uses it must
        // be gone.
        if let Some(state) = self.state.take()
            && let Some(stats) = &state.stats
        {
            eprintln!(
                "cinder: {} images received, {} shown; {} frames drawn in {:.2} ms on average, {:.2} ms at most",
                state.session.term().graphics().received,
                stats.images,
                stats.draws,
                stats.drawing.as_secs_f64() * 1e3 / stats.draws.max(1) as f64,
                stats.longest.as_secs_f64() * 1e3,
            );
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
        self.ime_spot = None;
        self.refresh();
    }

    fn redraw(
        &mut self,
        config: &Config,
        problem: Option<&str>,
    ) -> Result<(), glutin::error::Error> {
        if self.occluded {
            return Ok(());
        }
        self.session.redraw_started();
        let new_frame = self.session.term().draw_frame(&mut self.frame);
        if !new_frame && !self.dirty {
            return Ok(());
        }
        self.dirty = false;
        let started = Instant::now();
        self.place_ime();
        self.overlay_preedit();
        self.overlay_problem(problem);

        // Blinking may have been turned on or off by the program.
        let blinks = self.focused
            && self.frame.cursor.is_some()
            && self.frame.cursor_blink.unwrap_or(config.cursor.blink);
        if blinks != self.next_blink.is_some() {
            self.cursor_off = false;
            self.next_blink = blinks.then(|| started + self.blink_interval(config));
        }
        let look = Look {
            focused: self.focused,
            cursor_on: !self.cursor_off,
            cursor_shape: self
                .frame
                .cursor_shape
                .unwrap_or(match config.cursor.shape {
                    Shape::Block => CursorShape::Block,
                    Shape::Bar => CursorShape::Bar,
                    Shape::Underline => CursorShape::Underline,
                }),
            opacity: config.window.opacity,
            image_opacity: config.window.background_image_opacity,
            image_fit: config.window.background_image_fit,
        };
        let uploaded = self.renderer.draw(&mut self.frame, &look);
        if let Some(stats) = &mut self.stats {
            let took = started.elapsed();
            stats.draws += 1;
            stats.images += uploaded.len() as u64;
            stats.drawing += took;
            stats.longest = stats.longest.max(took);
        }
        self.gl_window.present()?;
        if !uploaded.is_empty() {
            let mut term = self.session.term();
            for (uid, data) in uploaded {
                term.graphics().uploaded(uid);
                if let Ok(buffer) = Arc::try_unwrap(data) {
                    term.graphics().recycle(buffer);
                }
            }
        }
        Ok(())
    }

    /// Tells the input method where to show its suggestions.
    fn place_ime(&mut self) {
        let Some(at) = self.frame.cursor.filter(|at| self.ime_spot != Some(*at)) else {
            return;
        };
        // Only matters while typing, so there is no hurry while output streams.
        if !self.focused {
            return;
        }
        self.ime_spot = Some(at);
        let (m, pad) = (self.renderer.metrics(), self.renderer.padding());
        let x = pad.0 + at.0 as i32 * m.cell_w;
        let y = pad.1 + at.1 as i32 * m.cell_h;
        self.gl_window.window.set_ime_cursor_area(
            PhysicalPosition::new(x, y),
            PhysicalSize::new(m.cell_w as u32, m.cell_h as u32),
        );
    }

    fn overlay_preedit(&mut self) {
        if let Some((x, y)) = self.frame.cursor
            && !self.preedit.is_empty()
        {
            let style = Cell {
                flags: 1 << flag::UNDERLINE_SHIFT,
                ..Cell::BLANK
            };
            let end = self.frame.overlay(x, y, &self.preedit, style);
            self.frame.cursor = Some((end.min(self.frame.cols - 1), y));
        }
    }

    /// Shows what is wrong with the configuration on the bottom rows.
    fn overlay_problem(&mut self, problem: Option<&str>) {
        self.banner_rows = 0;
        let Some(problem) = problem else { return };
        let (cols, rows) = (self.frame.cols, self.frame.rows);
        let text = format!(" Configuration error (click to hide): {problem}");
        let text: Vec<char> = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let lines: Vec<String> = text.chunks(cols).map(|l| l.iter().collect()).collect();
        self.banner_rows = lines.len().min(rows);
        let Rgb(r, g, b) = Rgb(0xb0, 0x2a, 0x2a);
        let style = Cell {
            fg: Color::rgb(255, 255, 255),
            bg: Color::rgb(r, g, b),
            ..Cell::BLANK
        };
        for (i, line) in lines.iter().take(rows).enumerate() {
            let y = rows - self.banner_rows + i;
            self.frame.overlay(0, y, &" ".repeat(cols), style);
            self.frame.overlay(0, y, line, style);
        }
        if self
            .frame
            .cursor
            .is_some_and(|(_, y)| y >= rows - self.banner_rows)
        {
            self.frame.cursor = None;
        }
    }

    fn blink_interval(&self, config: &Config) -> Duration {
        Duration::from_millis(config.cursor.blink_interval)
    }

    /// Keeps the cursor visible while typing.
    fn restart_blink(&mut self, config: &Config) {
        if self.next_blink.is_some() {
            self.next_blink = Some(Instant::now() + self.blink_interval(config));
            if std::mem::take(&mut self.cursor_off) {
                self.refresh();
            }
        }
    }

    /// Sends typed input, jumping back to the prompt if scrolled away.
    fn send(&mut self, bytes: &[u8]) {
        if self.session.term().view_offset() > 0 {
            self.scroll(isize::MIN);
        }
        self.session.write(bytes);
    }

    fn pasted(&mut self, pasted: Pasted) {
        if pasted.answer {
            use base64::Engine;
            let data = base64::engine::general_purpose::STANDARD.encode(&pasted.text);
            let which = if pasted.primary { 'p' } else { 'c' };
            self.session
                .write(format!("\x1b]52;{which};{data}\x1b\\").as_bytes());
        } else {
            let bracketed = self.session.term().modes().bracketed_paste;
            self.send(&prepare_paste(&pasted.text, bracketed));
        }
    }

    fn scroll(&mut self, lines: isize) {
        {
            let mut term = self.session.term();
            match lines {
                isize::MIN => term.scroll_to_bottom(),
                _ => term.scroll_view(lines),
            }
        }
        self.refresh();
    }

    // ---- Mouse ----

    /// The pointer's place inside the grid, in pixels.
    fn pointer_pixel(&self) -> (f64, f64) {
        let (pad, m) = (self.renderer.padding(), self.renderer.metrics());
        let (cols, rows) = self.renderer.grid_size();
        let clamp = |v: f64, pad: i32, total: i32| (v - pad as f64).clamp(0.0, total as f64 - 1.0);
        (
            clamp(self.pointer.x, pad.0, cols as i32 * m.cell_w),
            clamp(self.pointer.y, pad.1, rows as i32 * m.cell_h),
        )
    }

    /// The cell (column, row) under the pointer and the nearest edge between
    /// columns.
    fn pointer_cell(&self) -> ((usize, usize), usize) {
        let m = self.renderer.metrics();
        let (x, y) = self.pointer_pixel();
        let (x, y) = (x / m.cell_w as f64, y / m.cell_h as f64);
        ((x as usize, y as usize), x.round() as usize)
    }

    fn report_mouse(&mut self, kind: mouse::Kind, button: Option<u16>) {
        let modes = self.session.term().modes();
        let (x, y) = self.pointer_pixel();
        let (x, y) = (x as usize, y as usize);
        let cell = self.pointer_cell().0;
        if let Some(bytes) = mouse::encode(&modes, kind, button, self.mods, cell, (x, y)) {
            self.session.write(&bytes);
        }
    }

    fn moved(&mut self, config: &Config) {
        if std::mem::take(&mut self.pointer_hidden) {
            self.gl_window.window.set_cursor_visible(true);
        }
        let (cell, edge) = self.pointer_cell();
        if self.drag.is_some() {
            let mut term = self.session.term();
            let point = term.point(cell.1, cell.0, edge);
            term.extend_selection(point);
            drop(term);
            let beyond = self.beyond_edge() != 0;
            self.next_autoscroll =
                beyond.then(|| self.next_autoscroll.unwrap_or(Instant::now() + AUTOSCROLL));
            return self.refresh();
        }
        self.update_hover(config);
        let modes = self.session.term().modes();
        if modes.mouse >= 1002 && (!self.mods.shift_key() || !self.reported.is_empty()) {
            let (x, y) = self.pointer_pixel();
            let place = if modes.mouse_pixels {
                (x as usize, y as usize)
            } else {
                cell
            };
            if place != self.last_report {
                self.last_report = place;
                self.report_mouse(mouse::Kind::Motion, self.reported.last().copied());
            }
        }
    }

    /// 1 if the pointer is above the text, -1 if it is below.
    fn beyond_edge(&self) -> isize {
        let top = self.renderer.padding().1 as f64;
        let height = self.renderer.grid_size().1 as f64 * self.renderer.metrics().cell_h as f64;
        if self.pointer.y < top {
            1
        } else if self.pointer.y >= top + height {
            -1
        } else {
            0
        }
    }

    fn autoscroll(&mut self) {
        let direction = self.beyond_edge();
        let (cell, edge) = self.pointer_cell();
        let mut term = self.session.term();
        term.scroll_view(direction);
        let point = term.point(cell.1, cell.0, edge);
        term.extend_selection(point);
        drop(term);
        self.next_autoscroll = Some(Instant::now() + AUTOSCROLL);
        self.refresh();
    }

    /// Lights up the link under the pointer while the right key is held.
    fn update_hover(&mut self, config: &Config) {
        let wanted = config.link_modifier;
        let ((x, y), _) = self.pointer_cell();
        let mut term = self.session.term();
        // Without a modifier, clicks belong to programs that use the mouse.
        let grabbed = term.modes().mouse != 0 && !self.mods.shift_key();
        let active = if wanted.is_empty() {
            !grabbed
        } else {
            self.mods.contains(wanted)
        };
        let hover = if active { term.link_at(y, x) } else { None };
        let icon = if hover.is_some() {
            CursorIcon::Pointer
        } else {
            CursorIcon::Text
        };
        let changed = term.set_hover(hover);
        drop(term);
        if icon != self.icon {
            self.icon = icon;
            self.gl_window.window.set_cursor(icon);
        }
        if changed {
            self.refresh();
        }
    }

    fn wheel(&mut self, delta: MouseScrollDelta, lines_per_notch: usize) {
        let modes = self.session.term().modes();
        let grabbed = modes.mouse >= 1000 && !self.mods.shift_key();
        let lines = match delta {
            // Programs count in notches and decide for themselves.
            MouseScrollDelta::LineDelta(_, y) if grabbed => y as f64,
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
        if grabbed {
            let button = if whole > 0 {
                mouse::WHEEL_UP
            } else {
                mouse::WHEEL_DOWN
            };
            for _ in 0..whole.unsigned_abs().min(100) {
                self.report_mouse(mouse::Kind::Press, Some(button));
            }
        } else if !self.session.term().is_alt() {
            self.scroll(whole);
        } else if modes.alternate_scroll {
            // Pagers and the like don't know about the wheel, but do arrows.
            let key = match (whole > 0, modes.app_cursor) {
                (true, false) => "\x1b[A",
                (true, true) => "\x1bOA",
                (false, false) => "\x1b[B",
                (false, true) => "\x1bOB",
            };
            self.session
                .write(key.repeat(whole.unsigned_abs().min(1000)).as_bytes());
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
