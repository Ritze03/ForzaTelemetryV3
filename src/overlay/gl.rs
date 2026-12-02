//! EGL through glutin. The display, config and context live as long as the overlay thread;
//! window surfaces come and go with the layer surface / X window (see `wayland.rs`,
//! `x11.rs`), and between them
//! the context is current *surfaceless*, so fonts and textures never need a re-upload.

use std::any::Any;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::num::NonZeroU32;
use std::ptr::NonNull;
use std::sync::Arc;

use egui_glow::glow::{self, HasContext};
use glutin::api::egl::{config::Config, context::PossiblyCurrentContext, display::Display, surface::Surface};
use glutin::config::{ColorBufferType, ConfigSurfaceTypes, ConfigTemplateBuilder, GlConfig};
use glutin::context::{ContextAttributesBuilder, PossiblyCurrentGlContext};
use glutin::display::GlDisplay;
use glutin::surface::{GlSurface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle};
use smithay_client_toolkit::reexports::client::{protocol::wl_surface::WlSurface, Connection, Proxy};

pub type WinSurface = Surface<WindowSurface>;

/// Dropping it tears EGL down in the only safe order (see `Drop`), on every path: normal
/// shutdown, an `init` error or a panic.
pub struct Gl {
    pub glow: Arc<glow::Context>,
    context: ManuallyDrop<PossiblyCurrentContext>,
    config: Config,
    display: ManuallyDrop<Display>,
    /// Keeps the native display (our `wl_display`, or the X11 backend's xcb connection) alive
    /// until after `eglTerminate`. Must stay the *last* field: fields drop after `Drop::drop`
    /// and in declaration order.
    _native: Box<dyn Any>,
}

impl Gl {
    /// EGL display on our own `wl_display`, an explicit 8-bit RGBA config and a context made
    /// current surfaceless (there is no surface until the first show).
    pub fn new(conn: &Connection) -> Result<Self, String> {
        let ptr = NonNull::new(conn.backend().display_ptr().cast::<c_void>())
            .ok_or("no wl_display pointer")?;
        let raw = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(ptr));
        // SAFETY: `ptr` is the live wl_display of `conn`, and `native` keeps a clone of it.
        let gl = unsafe { Self::with_native(raw, &|_| true, Box::new(conn.clone())) }?;
        gl.log_info();
        Ok(gl)
    }

    /// EGL on any native display. `accept` narrows the config choice (the X11 backend needs
    /// one whose native visual is 32-bit ARGB).
    ///
    /// # Safety
    /// `raw` must stay valid for as long as `native` lives. `Gl` holds `native` as its last
    /// field, so the display outlives the EGLDisplay's teardown in `Drop` (and the error path
    /// below terminates before `native` can go).
    pub unsafe fn with_native(
        raw: RawDisplayHandle,
        accept: &dyn Fn(&Config) -> bool,
        native: Box<dyn Any>,
    ) -> Result<Self, String> {
        // SAFETY: the caller's contract.
        let display = unsafe { Display::new(raw) }.map_err(|e| format!("EGL display: {e}"))?;
        match Self::init(&display, ConfigSurfaceTypes::WINDOW, accept) {
            Ok((glow, context, config)) => Ok(Self {
                glow: Arc::new(glow),
                context: ManuallyDrop::new(context),
                config,
                display: ManuallyDrop::new(display),
                _native: native,
            }),
            Err(e) => {
                // SAFETY: nothing created from this display survived `init`'s failure.
                unsafe { display.terminate() };
                Err(e)
            }
        }
    }

    /// `surfaces`: what the config must support (`WINDOW` for the overlay; nothing for the
    /// headless harness, which renders into an FBO).
    fn init(
        display: &Display,
        surfaces: ConfigSurfaceTypes,
        accept: &dyn Fn(&Config) -> bool,
    ) -> Result<(glow::Context, PossiblyCurrentContext, Config), String> {
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_transparency(true)
            .with_surface_type(surfaces)
            .build();
        // SAFETY: plain config query on a valid display.
        let configs = unsafe { display.find_configs(template) }.map_err(|e| format!("EGL configs: {e}"))?;
        // Filtered by hand: `with_transparency` only asks for alpha != 0, and on a 10-bit output
        // Mesa may offer 2101010 (2-bit alpha), which would wreck every fade. No MSAA: epaint
        // feathers every edge already.
        let rgba8 = Some(ColorBufferType::Rgb { r_size: 8, g_size: 8, b_size: 8 });
        let config = configs
            .into_iter()
            .find(|c| c.alpha_size() == 8 && c.num_samples() == 0 && c.color_buffer_type() == rgba8 && accept(c))
            .ok_or("no 8-bit RGBA EGL config")?;

        // SAFETY: config comes from this display; no window handle needed for EGL contexts.
        let context = unsafe { display.create_context(&config, &ContextAttributesBuilder::new().build(None)) }
            .map_err(|e| format!("EGL context: {e}"))?
            .make_current_surfaceless()
            .map_err(|e| format!("EGL surfaceless context (EGL_KHR_surfaceless_context): {e}"))?;

        // SAFETY: the context is current on this thread and stays so for the thread's lifetime.
        let glow = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        Ok((glow, context, config))
    }

    /// EGL window surface (`wl_egl_window`) on `wl_surface`, made current, swap interval 0.
    /// The caller must drop it (after `release`) before the `wl_surface` is destroyed.
    pub fn create_surface(&self, wl_surface: &WlSurface, w: u32, h: u32) -> Result<WinSurface, String> {
        let ptr = NonNull::new(wl_surface.id().as_ptr().cast::<c_void>()).ok_or("dead wl_surface")?;
        // SAFETY: the wl_surface outlives the EGL surface (wayland.rs drops this first).
        unsafe { self.create_window_surface(RawWindowHandle::Wayland(WaylandWindowHandle::new(ptr)), w, h) }
    }

    /// [`Self::create_surface`] for any native window.
    ///
    /// # Safety
    /// The native window must outlive the returned surface (drop it, after `release`, first).
    pub unsafe fn create_window_surface(&self, window: RawWindowHandle, w: u32, h: u32) -> Result<WinSurface, String> {
        let (w, h) = (NonZeroU32::new(w).ok_or("zero width")?, NonZeroU32::new(h).ok_or("zero height")?);
        let attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(window, w, h);
        // SAFETY: the caller's contract.
        let surface = unsafe { self.display.create_window_surface(&self.config, &attrs) }
            .map_err(|e| format!("EGL window surface: {e}"))?;
        self.make_current(&surface)?;
        // Interval 0: we pace with our own frame callbacks (Wayland) or pings/timer (X11). With
        // 1, Mesa blocks the next swap on vblank, which throttles twice. Not fatal if refused.
        if let Err(e) = surface.set_swap_interval(&self.context, SwapInterval::DontWait) {
            eprintln!("overlay: swap interval 0 refused: {e}");
        }
        Ok(surface)
    }

    /// The chosen config's `EGL_NATIVE_VISUAL_ID` (the X visual on X11).
    pub fn native_visual(&self) -> u32 {
        self.config.native_visual()
    }

    /// Binds `surface` and points the default framebuffer's draw/read buffer at its back buffer.
    /// Why: the context was first made current *surfaceless*, and per the GL spec that leaves
    /// `GL_DRAW_BUFFER`/`GL_READ_BUFFER` at `GL_NONE`, which binding a window later doesn't
    /// reset. Mesa re-initialises them per drawable, NVIDIA follows the spec: every frame was
    /// drawn into nothing (a mapped, fully transparent overlay; measured on an RTX 4080 SUPER,
    /// driver 615). Two state calls per frame.
    pub fn make_current(&self, surface: &WinSurface) -> Result<(), String> {
        self.context.make_current(surface).map_err(|e| format!("EGL make current: {e}"))?;
        let v = self.glow.version();
        // SAFETY: the context is current on this thread (just above).
        unsafe {
            if !v.is_embedded {
                self.glow.draw_buffer(glow::BACK);
                self.glow.read_buffer(glow::BACK);
            } else if v.major >= 3 {
                // GLES 3 only takes BACK through glDrawBuffers; GLES 2 has no draw buffer state.
                self.glow.draw_buffers(&[glow::BACK]);
                self.glow.read_buffer(glow::BACK);
            }
        }
        Ok(())
    }

    /// Detach from any window surface (call before dropping one).
    pub fn release(&self) {
        if let Err(e) = self.context.make_current_surfaceless() {
            eprintln!("overlay: EGL surfaceless make current failed: {e}");
        }
    }

    pub fn resize(&self, surface: &WinSurface, w: u32, h: u32) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) {
            surface.resize(&self.context, w, h);
        }
    }

    /// Swap (which also commits the wl_surface).
    ///
    /// Plain `eglSwapBuffers`, i.e. the whole surface is damaged. Not
    /// `swap_buffers_with_damage(&[])`: that passes `n_rects = 0`, which Mesa reads as "all
    /// damaged" but which a driver may read as "nothing damaged" (the compositor then has no
    /// reason to show the new buffer). Why: the HUD stayed invisible on a friend's NVIDIA machine
    /// and an empty damage list was the one NVIDIA-dependent thing in the present path; full
    /// damage is what this called for anyway, so plain swap loses nothing.
    // ponytail: full-surface damage. Upgrade: have the draw hook return widget rects, union
    // them with last frame's (plus outline margin), flip y (EGL damage is bottom-left origin)
    // and pass them to `swap_buffers_with_damage`, only if it shows up in a profile.
    pub fn swap(&self, surface: &WinSurface) -> Result<(), String> {
        surface.swap_buffers(&self.context).map_err(|e| format!("EGL swap: {e}"))
    }

    /// One log line naming the stack (EGL / GL vendor, renderer, version, the default
    /// framebuffer's bit depths), for bug reports: the HUD's behaviour differs between Mesa and
    /// NVIDIA's egl-wayland. Needs the context current (it is, surfaceless, after `new`).
    pub fn log_info(&self) {
        use glow::HasContext;
        let gl = &self.glow;
        // SAFETY: plain state queries on the current context.
        let (vendor, renderer, version) = unsafe {
            (gl.get_parameter_string(glow::VENDOR), gl.get_parameter_string(glow::RENDERER), gl.get_parameter_string(glow::VERSION))
        };
        let egl_ver = self.display.version_string();
        let c = &self.config;
        eprintln!(
            "overlay: EGL {egl_ver}; GL {vendor} / {renderer} / {version}; config rgb888 alpha {} samples {}",
            c.alpha_size(),
            c.num_samples()
        );
    }
}

impl Drop for Gl {
    /// Context before display, then `eglTerminate`: our EGLDisplay belongs to our own
    /// wl_display / xcb connection, and this Mesa lacks `EGL_KHR_display_reference`, so nothing
    /// else would terminate it; a stale initialised one could be handed back by Mesa if a later
    /// connection reuses the same pointer. `_native` drops after this body.
    /// Callers must have dropped every window surface first (`Live` goes before `Gl`).
    fn drop(&mut self) {
        // SAFETY: each field is taken exactly once, here, and never touched again.
        let (context, display) = unsafe { (ManuallyDrop::take(&mut self.context), ManuallyDrop::take(&mut self.display)) };
        // Not current first, or eglDestroyContext only defers the destruction.
        drop(context.make_not_current());
        // SAFETY: every surface and the context from this display are gone, and no other
        // library uses this EGLDisplay (it wraps our private wl_display). `config` still holds
        // a display handle, but dropping it after terminate only releases an Arc.
        unsafe { display.terminate() };
    }
}


/// Which GL the headless harness asks EGL for (the phase-K tests run the 3D renderer on each).
#[cfg_attr(not(test), allow(dead_code))] // outside tests only `Default` is used (`--screenshot`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flavour {
    /// What the overlay and eframe do today: `ContextAttributesBuilder::new().build(None)`
    /// (desktop Core 4.6 on Mesa).
    Default,
    /// An explicit OpenGL ES 3.0 context (`MESA_GLES_VERSION_OVERRIDE=3.0` makes Mesa give
    /// exactly 3.0 instead of its 3.2).
    Gles3,
}

/// Headless EGL for the offscreen PNG harness: a GPU device display (`EGL_EXT_device_*`,
/// no Wayland, no window) with the overlay's context setup, current surfaceless. Render into
/// an FBO; `Drop` tears down in `Gl`'s order.
pub struct Headless {
    pub glow: Arc<glow::Context>,
    context: ManuallyDrop<PossiblyCurrentContext>,
    display: ManuallyDrop<Display>,
    /// The EGL device's name, for test logs (Mesa's software rasteriser shows up as a device).
    #[cfg_attr(not(test), allow(dead_code))]
    pub device: String,
}

impl Headless {
    /// The overlay's own recipe on the first device that works.
    pub fn new() -> Result<Self, String> {
        Self::new_with(Flavour::Default, None)
    }

    /// `flavour` picks the context kind; `device` = index into [`Headless::devices`] (`None` =
    /// the first that works). On a machine with a GPU, device 0 is the GPU and a later one is
    /// usually Mesa's software rasteriser (llvmpipe): the no-GPU case.
    pub fn new_with(flavour: Flavour, device: Option<usize>) -> Result<Self, String> {
        use glutin::api::egl::device::Device;
        use glutin::config::Api;
        use glutin::context::{ContextApi, Version};
        let mut last = String::from("no EGL device");
        let devices = Device::query_devices().map_err(|e| format!("EGL device query: {e}"))?;
        for (i, dev) in devices.enumerate() {
            if device.is_some_and(|d| d != i) {
                continue;
            }
            // SAFETY: no native display handle; the device outlives the EGL library.
            let display = match unsafe { Display::with_device(&dev, None) } {
                Ok(d) => d,
                Err(e) => {
                    last = format!("EGL device display: {e}");
                    continue;
                }
            };
            let name = format!("{:?}", dev.name());
            let (api, attrs) = match flavour {
                Flavour::Default => (Api::OPENGL | Api::GLES3, ContextAttributesBuilder::new().build(None)),
                Flavour::Gles3 => (Api::GLES3, ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(3, 0)))).build(None)),
            };
            match Self::open(&display, api, &attrs) {
                Ok((glow, context)) => {
                    return Ok(Self { glow: Arc::new(glow), context: ManuallyDrop::new(context), display: ManuallyDrop::new(display), device: name })
                }
                Err(e) => {
                    last = e;
                    // SAFETY: nothing created from this display survived the failure.
                    unsafe { display.terminate() };
                }
            }
        }
        Err(last)
    }

    /// The names of the EGL devices, in the order `new_with` indexes them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn devices() -> Vec<String> {
        use glutin::api::egl::device::Device;
        Device::query_devices().map(|d| d.map(|d| format!("{:?}", d.name())).collect()).unwrap_or_default()
    }

    /// Explicit 8-bit RGBA config (as `Gl::init`), the context, current surfaceless.
    fn open(display: &Display, api: glutin::config::Api, attrs: &glutin::context::ContextAttributes) -> Result<(glow::Context, PossiblyCurrentContext), String> {
        let template = ConfigTemplateBuilder::new().with_alpha_size(8).with_transparency(true).with_surface_type(ConfigSurfaceTypes::empty()).with_api(api).build();
        // SAFETY: plain config query on a valid display.
        let configs = unsafe { display.find_configs(template) }.map_err(|e| format!("EGL configs: {e}"))?;
        let rgba8 = Some(ColorBufferType::Rgb { r_size: 8, g_size: 8, b_size: 8 });
        let config = configs.into_iter().find(|c| c.alpha_size() == 8 && c.num_samples() == 0 && c.color_buffer_type() == rgba8).ok_or("no 8-bit RGBA EGL config")?;
        // SAFETY: config comes from this display.
        let context = unsafe { display.create_context(&config, attrs) }
            .map_err(|e| format!("EGL context: {e}"))?
            .make_current_surfaceless()
            .map_err(|e| format!("EGL surfaceless context: {e}"))?;
        // SAFETY: the context is current on this thread and stays so.
        let glow = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        Ok((glow, context))
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        // SAFETY: as `Gl::drop`: each field taken once; the caller dropped the painter first.
        let (context, display) = unsafe { (ManuallyDrop::take(&mut self.context), ManuallyDrop::take(&mut self.display)) };
        drop(context.make_not_current());
        // SAFETY: the context from this display is gone.
        unsafe { display.terminate() };
    }
}
