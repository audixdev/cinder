//! Creating the OpenGL context and window surface.

use std::error::Error;
use std::ffi::CString;
use std::num::NonZeroU32;

use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext, Version,
};
use glutin::display::{Display, DisplayApiPreference};
use glutin::platform::x11::X11GlConfigExt;
use glutin::prelude::*;
use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle};
use winit::event_loop::ActiveEventLoop;
use winit::platform::x11::WindowAttributesExtX11;
use winit::window::{Window, WindowAttributes};

pub struct GlWindow {
    // The surface must go before the window it draws to.
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    pub window: Window,
}

impl GlWindow {
    pub fn new(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
    ) -> Result<(Self, glow::Context), Box<dyn Error>> {
        let raw_display = event_loop.display_handle()?.as_raw();
        let wayland = matches!(raw_display, RawDisplayHandle::Wayland(_));
        let preference = if wayland {
            DisplayApiPreference::Egl
        } else {
            DisplayApiPreference::EglThenGlx(Box::new(
                winit::platform::x11::register_xlib_error_hook,
            ))
        };
        // SAFETY: the event loop keeps the display connection open.
        let display = unsafe { Display::new(raw_display, preference)? };

        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_transparency(true)
            .with_depth_size(0)
            .with_stencil_size(0)
            .build();
        // SAFETY: the template refers to no native window.
        let config = unsafe { display.find_configs(template)? }.next();
        // Without a see-through format, make do with any.
        let any = ConfigTemplateBuilder::new()
            .with_alpha_size(0)
            .with_depth_size(0)
            .with_stencil_size(0)
            .build();
        // SAFETY: as above.
        let config = config
            .or_else(|| unsafe { display.find_configs(any) }.ok()?.next())
            .ok_or("the graphics driver offers no usable window format")?;

        let attributes = match config.x11_visual() {
            Some(visual) if !wayland => attributes.with_x11_visual(visual.visual_id() as _),
            _ => attributes,
        };
        let window = event_loop.create_window(attributes)?;
        let raw_window = window.window_handle()?.as_raw();
        let context = create_context(&display, &config, raw_window)?;

        let size = window.inner_size();
        let surface_attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw_window,
            NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN),
            NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN),
        );
        // SAFETY: the window outlives the surface (see the field order).
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
        let context = context.make_current(&surface)?;

        // On Wayland winit paces drawing with frame callbacks. Waiting in the
        // driver too would freeze us while the window is hidden.
        let interval = if wayland {
            SwapInterval::DontWait
        } else {
            SwapInterval::Wait(NonZeroU32::MIN)
        };
        let _ = surface.set_swap_interval(&context, interval);

        // SAFETY: the context is current and the loader belongs to it.
        let gl = unsafe {
            glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name))
        };
        Ok((
            GlWindow {
                surface,
                context,
                window,
            },
            gl,
        ))
    }

    pub fn resize(&self, width: u32, height: u32) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            self.surface.resize(&self.context, w, h);
        }
    }

    pub fn present(&self) -> Result<(), glutin::error::Error> {
        self.window.pre_present_notify();
        self.surface.swap_buffers(&self.context)
    }
}

fn create_context(
    display: &Display,
    config: &Config,
    window: raw_window_handle::RawWindowHandle,
) -> Result<NotCurrentContext, glutin::error::Error> {
    let create = |api| {
        let attributes = ContextAttributesBuilder::new()
            .with_context_api(api)
            .build(Some(window));
        // SAFETY: the window handle is valid while this runs.
        unsafe { display.create_context(config, &attributes) }
    };
    create(ContextApi::OpenGl(Some(Version::new(3, 3))))
        .or_else(|_| create(ContextApi::Gles(Some(Version::new(3, 0)))))
}

/// Which driver is in use, for diagnostics.
pub fn renderer_name(gl: &glow::Context) -> CString {
    use glow::HasContext;
    // SAFETY: called with the context current.
    let name = unsafe { gl.get_parameter_string(glow::RENDERER) };
    CString::new(name).unwrap_or_default()
}
