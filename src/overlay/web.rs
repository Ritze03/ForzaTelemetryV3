//! The HTML theme on the overlay (Linux; the Wayland and X11 backends share this file, plan step
//! I7): [`WebHub`] sits in the overlay thread next to the built-in renderer and, while the
//! settings ask for a theme, replaces it. It owns
//!
//! * the [`Supervisor`] of the `forza-web` helper (`htmltheme::host`: start, restart, fall back),
//! * the **one place** the theme's inputs are gathered ([`Feed::json`]),
//! * the GL side: a texture the size of the surface and one premultiplied-alpha quad, with the
//!   HUD's show/hide fade applied to the whole picture.
//!
//! The backends only call in at the points their own loops already have: a packet (`on_packet`),
//! a helper wake-up (`on_event`), a draw (`draw`), the surface appearing and going
//! (`surface_shown` / `surface_hidden`). Pacing and ordering: `docs/features/themes.md`,
//! "The theme on the overlay".

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_glow::glow::{self, HasContext};
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{LoopHandle, RegistrationToken};

use super::snapshot::{hud_clock, HudSnapshot};
use crate::config::OverlayRenderer;
use crate::coop::CoopReader;
use crate::htmltheme::data::{ThemeFrame, ThemeInputs, UserSettings};
use crate::htmltheme::host::{proto, EventTx, HostEvent, Supervisor, Want};
use crate::htmltheme::ThemeStatus;
use crate::hud::minimap::CoopInput;

fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain syscall into a valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Where a theme frame's inputs come from. **The single place** they are gathered, so the test
/// mode (`--test-overlay`) can feed fake navigation and co-op state here without touching the
/// drawing code (the snapshot is the real pipeline's, fed fake packets; the worker swaps in the
/// fake notifications).
struct Feed {
    coop: Option<CoopReader>,
}

impl Feed {
    /// The `data` payload for one packet: the listener's snapshot, the route (`nav::view()`) and
    /// the co-op players, read here on the overlay thread because the UI loop stops while the game
    /// covers the window. Empty when it cannot be serialised (nothing is sent then).
    fn json(&self, snap: &HudSnapshot, now: f64) -> String {
        let (nav, coop) = match crate::htmltheme::testmode::active() {
            // Test mode: the script's route and teammates for the packet's own script time.
            Some(s) => {
                let t = s.script_time(snap);
                (crate::htmltheme::fake::nav_at(s.scenario, t), crate::htmltheme::fake::coop_at(s.scenario, t))
            }
            None => (
                crate::nav::view(),
                match &self.coop {
                    Some(c) => super::render::coop_input(c),
                    None => CoopInput { in_session: false, remotes: Vec::new(), waypoints: Vec::new() },
                },
            ),
        };
        let u = snap.user;
        let settings = UserSettings { use_mph: snap.use_mph, use_fahrenheit: u.use_fahrenheit, use_bar: u.use_bar, language: u.language };
        serde_json::to_string(&ThemeFrame::build(&ThemeInputs { snapshot: snap, nav: &nav, coop: &coop, settings, now })).unwrap_or_default()
    }
}

/// What [`WebHub::draw`] did.
/// After a show (or a helper start) no picture is presented until this long after the first data
/// line that followed: the helper's first frame after a `resume` is the page as it was before the
/// hide, painted before it had seen any new data (measured: 4 s old values). The page needs the
/// data's IPC hop, its handler, and the helper's next 60 Hz frame (about 20 ms at most) to show
/// them; three frames is that with margin. A page that does not change with data (a static one)
/// then shows its resume frame, which is right for it. The show's fade-in (160 ms) hides the wait.
const SETTLE: Duration = Duration::from_millis(50);

pub enum Draw {
    /// Nothing to show yet (the helper is starting, or no frame newer than the show has arrived,
    /// or the upload was torn): the caller neither swaps nor asks for a frame callback, and keeps
    /// the redraw wanted.
    NotYet,
    /// A frame (the picture, or a cleared surface) was drawn; swap it. `animating` = the fade is
    /// still running and needs frames without new pictures.
    Drew { animating: bool },
}

/// Dev measurement (`FORZA_OVERLAY_THEME_STATS=1`, `=probe` for the end-to-end latency): one log
/// line per 5 s with the frame and packet rates and the stage timings in microseconds.
#[derive(Default)]
struct Stats {
    on: bool,
    /// `probe`: the page paints the packet's `time` (µs, 24 bits) into pixel (0, 0) as an opaque
    /// colour (R high byte); the overlay reads it back from the shared memory at the swap.
    probe: bool,
    finish: bool,
    total: Vec<u32>,
    copy: Vec<u32>,
    upload: Vec<u32>,
    swap: Vec<u32>,
    pkt: Vec<u32>,
    frames: u64,
    packets: u64,
    skipped: u64,
    torn: u64,
    window: Option<(Instant, u64)>,
}

impl Stats {
    fn from_env() -> Self {
        let v = std::env::var("FORZA_OVERLAY_THEME_STATS").unwrap_or_default();
        Self {
            on: !v.is_empty() && v != "0",
            probe: v == "probe",
            finish: std::env::var("FORZA_OVERLAY_THEME_FINISH").is_ok_and(|v| !v.is_empty() && v != "0"),
            ..Self::default()
        }
    }

    fn report(&mut self) {
        let Some((t0, c0)) = self.window else { return };
        let secs = t0.elapsed().as_secs_f64();
        if secs < 5.0 {
            return;
        }
        fn q(v: &mut [u32]) -> String {
            if v.is_empty() {
                return "-".into();
            }
            v.sort_unstable();
            let at = |f: f64| v[((v.len() - 1) as f64 * f).round() as usize];
            format!("{}/{}/{}/{}", v[0], at(0.5), at(0.95), v[v.len() - 1])
        }
        let cpu = 100.0 * (thread_cpu_ns() - c0) as f64 / (secs * 1e9);
        eprintln!(
            "overlay: theme stats: {:.1} s, {} frames presented ({:.1}/s), {} data lines sent ({:.1}/s), skipped {}, torn {}, us min/med/p95/max: paint->swap {} | copy {} | upload {} | swap {} | packet->swap {}, overlay thread cpu {cpu:.1}%",
            secs,
            self.frames,
            self.frames as f64 / secs,
            self.packets,
            self.packets as f64 / secs,
            self.skipped,
            self.torn,
            q(&mut self.total),
            q(&mut self.copy),
            q(&mut self.upload),
            q(&mut self.swap),
            q(&mut self.pkt),
        );
        for v in [&mut self.total, &mut self.copy, &mut self.upload, &mut self.swap, &mut self.pkt] {
            v.clear();
        }
        (self.frames, self.packets, self.skipped, self.torn) = (0, 0, 0, 0);
        self.window = Some((Instant::now(), thread_cpu_ns()));
    }
}

/// Timestamps of the frame being drawn (ns, `CLOCK_MONOTONIC`), for [`Stats`].
struct Pending {
    paint: u64,
    copied: u64,
    uploaded_in_us: u32,
    drawn: u64,
    probe: Option<u32>,
    /// The first frame presented after the surface was shown.
    first: bool,
}

/// The GL side: one texture, one program, an empty VAO.
struct GlParts {
    program: glow::Program,
    vao: glow::VertexArray,
    tex: glow::Texture,
    tex_size: [u32; 2],
    alpha: Option<glow::UniformLocation>,
}

pub struct WebHub {
    sup: Supervisor,
    feed: Feed,
    gl: Option<GlParts>,
    /// The helper whose frames the bookkeeping below belongs to (its frame counter restarts at 1).
    seen_host: Option<u64>,
    /// Frame number last uploaded into the texture.
    last_frame: u64,
    /// Only frames newer than this are shown: the newest frame at the moment of the last show, so
    /// the picture of before the hide is never presented ("no stale flash").
    fresh_after: u64,
    /// The texture holds a good frame newer than `fresh_after`.
    have_fresh: bool,
    /// The texture holds a torn upload and must not be drawn.
    tex_torn: bool,
    /// A transparent frame was presented since the picture went away (the helper died or was
    /// replaced), so the old picture does not stay frozen on the screen.
    cleared: bool,
    /// The surface exists (data is sent, the helper paints).
    up: bool,
    /// The next frame to be uploaded is the first since the surface was shown (for the probe log).
    first_after_show: bool,
    /// Shown (or a new helper started) and no data line sent since: nothing may be presented yet.
    awaiting_data: bool,
    /// The helper whose start `awaiting_data` was last armed for.
    data_gen: Option<u64>,
    /// No picture before this: the first data line after the show, plus [`SETTLE`].
    settle_until: Option<Instant>,
    /// The target visibility of the last wake (to notice the change that starts a fade).
    last_visible: bool,
    /// The HUD's show/hide fade, applied to the whole picture (`hud::anim::fade_step`, the built-in
    /// HUD's own function and duration).
    fade: f32,
    last_now: Option<f64>,
    stats: Stats,
    pending: Option<Pending>,
    /// The supervisor's deadline timer (ready timeout, restart backoff).
    timer: Option<RegistrationToken>,
}

impl WebHub {
    pub fn new(coop: Option<CoopReader>, status: ThemeStatus, tx: EventTx) -> Self {
        Self {
            sup: Supervisor::new(status, tx),
            feed: Feed { coop },
            gl: None,
            seen_host: None,
            last_frame: 0,
            fresh_after: 0,
            have_fresh: false,
            tex_torn: false,
            cleared: true,
            up: false,
            first_after_show: false,
            awaiting_data: true,
            data_gen: None,
            settle_until: None,
            last_visible: false,
            fade: 0.0,
            last_now: None,
            stats: Stats::from_env(),
            pending: None,
            timer: None,
        }
    }

    /// The settings ask for a theme and it was not given up: the overlay draws it (or nothing while
    /// it starts) instead of the built-in HUD.
    pub fn draws_theme(&self) -> bool {
        self.sup.draws_theme()
    }

    /// Follow the settings (renderer, theme, network permission) of the latest snapshot. `size` is
    /// the surface's size while there is one. Cheap; called on every wake.
    pub fn sync(&mut self, snap: Option<&HudSnapshot>, size: Option<[u32; 2]>) {
        let want = snap
            .filter(|s| s.cfg.renderer == OverlayRenderer::Html)
            .map(|s| Want { theme: s.cfg.theme.clone(), allow_network: s.user.theme_network });
        self.sup.sync(want, size);
    }

    /// The surface was created: wake the helper (and wait for a frame newer than now).
    pub fn surface_shown(&mut self) {
        self.up = true;
        self.fresh_after = self.sup.surface_shown();
        self.have_fresh = false;
        self.first_after_show = true;
        self.awaiting_data = true;
        self.settle_until = None;
        self.cleared = true; // a new surface has nothing committed on it
    }

    /// The surface is gone: the helper pauses (0 % CPU) but stays alive.
    pub fn surface_hidden(&mut self) {
        self.up = false;
        self.sup.surface_hidden();
    }

    /// One telemetry packet: build the theme frame and hand it to the helper. **First thing the
    /// packet's wake does** (before anything else), because the picture it will produce is only
    /// presented when the helper reports it, a few ms later. Never blocks.
    pub fn on_packet(&mut self, snap: &HudSnapshot) {
        if !self.up || self.sup.shm().is_none() {
            return; // hidden (the helper would drop it) or nothing running
        }
        let json = self.feed.json(snap, hud_clock());
        if !json.is_empty() {
            self.sup.send_data(&json);
            self.stats.packets += 1;
            let gen = Some(self.sup.generation());
            if self.data_gen != gen {
                self.data_gen = gen; // a new helper: its first picture is held back like after a show
                self.awaiting_data = true;
                self.settle_until = None;
            }
            if std::mem::take(&mut self.awaiting_data) {
                self.settle_until = Some(Instant::now() + SETTLE);
            }
        }
    }

    /// Holding the picture back (see [`SETTLE`]): no frame of this show / helper may be presented yet.
    fn holding(&self) -> bool {
        !self.have_fresh && (self.awaiting_data || self.settle_until.is_some_and(|t| Instant::now() < t))
    }

    /// When the overlay must try again although no helper frame will wake it: the end of the hold.
    pub fn wake_in(&self) -> Option<Duration> {
        if self.have_fresh {
            return None;
        }
        self.settle_until.map(|t| t.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero())
    }

    /// The snapshot's target visibility differs from the one of the last wake: a fade starts, and
    /// without a new picture nothing else would draw its first step.
    pub fn visibility_changed(&mut self, visible: bool) -> bool {
        std::mem::replace(&mut self.last_visible, visible) != visible
    }

    /// The picture of a helper that is gone is still on the surface: it must be cleared.
    pub fn picture_lost(&self) -> bool {
        !self.cleared && self.sup.shm().is_none()
    }

    /// The helper said something. True = a picture newer than the last presented one is waiting.
    pub fn on_event(&mut self, gen: u64, ev: HostEvent) -> bool {
        let frame = self.sup.on_event(gen, ev);
        frame && self.sup.shm().and_then(|s| s.latest()).is_some_and(|m| m.frame > self.last_frame)
    }

    /// Check the supervisor's clocks and (re)arm its timer on the loop. `fire` is the backend's
    /// callback for the timer (it must call [`Self::timer_fired`], then sync and render).
    pub fn rearm<D: 'static>(&mut self, handle: &LoopHandle<'static, D>, fire: fn(&mut D)) {
        let due = self.sup.tick();
        match (due, self.timer) {
            (Some(after), None) => {
                self.timer = handle.insert_source(Timer::from_duration(after), move |_, _, d: &mut D| {
                    fire(d);
                    TimeoutAction::Drop
                }).ok();
            }
            (None, Some(t)) => {
                handle.remove(t);
                self.timer = None;
            }
            _ => {}
        }
    }

    /// The timer's callback: its source is gone now, so forget the token.
    pub fn timer_fired(&mut self) {
        self.timer = None;
    }

    /// Drop the picture bookkeeping when the helper behind it changed.
    fn follow_host(&mut self) {
        let cur = self.sup.shm().is_some().then(|| self.sup.generation());
        if cur != self.seen_host {
            self.seen_host = cur;
            self.last_frame = 0;
            self.fresh_after = 0;
            self.have_fresh = false;
            self.tex_torn = false;
            self.cleared = false;
        }
    }

    /// Upload the newest frame (if there is a new one) and draw it over the whole surface with the
    /// fade as alpha. Needs the context current with the window surface bound. After a `Drew`, GL
    /// state is left as `GlParts::draw` documents.
    pub fn draw(&mut self, gl: &Arc<glow::Context>, size: [u32; 2], snap: Option<&HudSnapshot>) -> Draw {
        let draw0 = proto::now_ns();
        self.follow_host();
        if self.gl.is_none() {
            match GlParts::new(gl) {
                Ok(p) => self.gl = Some(p),
                Err(e) => {
                    eprintln!("overlay: theme: GL setup failed: {e}");
                    return Draw::NotYet;
                }
            }
        }
        let attempts = if self.holding() { 0 } else { 2 };
        let Some(parts) = self.gl.as_mut() else { return Draw::NotYet };
        let Some(shm) = self.sup.shm() else {
            // No helper (starting again after a failure): show nothing rather than a frozen picture.
            return clear_once(&mut self.cleared, parts, gl, size);
        };
        let mut fresh = None;
        // Two attempts: a torn read (the helper reused the slot during the upload) means it has
        // published a newer frame meanwhile, so one immediate retry usually gets a good one.
        for _attempt in 0..attempts {
            let Some(m) = shm.latest().filter(|m| m.frame != self.last_frame && m.frame > self.fresh_after) else { break };
            if [m.w, m.h] != size {
                break; // the helper is still rendering at the old size; keep the old picture
            }
            parts.ensure_tex(gl, size);
            // SAFETY: the context is current; the slice is exactly w*h*4 bytes of the mapped slot.
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(parts.tex));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    m.w as i32,
                    m.h as i32,
                    glow::RGBA, // BGRA bytes, swizzled in the shader (no BGRA extension needed)
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(shm.pixels(&m))),
                );
                if self.stats.finish {
                    gl.finish();
                }
            }
            if shm.still_valid(&m) {
                if m.frame > self.last_frame + 1 && self.last_frame != 0 {
                    self.stats.skipped += m.frame - self.last_frame - 1;
                }
                self.last_frame = m.frame;
                self.tex_torn = false;
                self.have_fresh = true;
                let probe = self.stats.probe.then(|| {
                    let p = &shm.pixels(&m)[..4];
                    (u32::from(p[2]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[0])
                });
                fresh = Some((m, probe));
                break;
            }
            self.stats.torn += 1;
            self.tex_torn = true; // the texture now holds a mix of two frames
        }
        if !self.have_fresh {
            // The helper has no picture for us yet: clear what is on the surface (the built-in HUD
            // of before the theme took over, or an old picture), once.
            return clear_once(&mut self.cleared, parts, gl, size);
        }
        if self.tex_torn || parts.tex_size == [0, 0] {
            return Draw::NotYet;
        }
        let uploaded = proto::now_ns();
        // The HUD's fade, on the whole picture (a theme fades exactly like the built-in HUD).
        let (visible, fade_on) = snap.map_or((true, false), |s| (s.visible, s.cfg.fade));
        let now = hud_clock();
        let dt = self.last_now.map_or(0.0, |t| (now - t).clamp(0.0, 0.1) as f32);
        self.last_now = Some(now);
        let target = if visible { 1.0 } else { 0.0 };
        self.fade = crate::hud::anim::fade_step(self.fade, target, dt, fade_on);
        let animating = self.fade != target;
        if self.fade <= 0.0 && target == 0.0 {
            self.last_now = None; // fully hidden: the next show starts its fade from 0 again
        }
        parts.draw(gl, size, self.fade);
        if self.stats.finish {
            // SAFETY: the context is current.
            unsafe { gl.finish() };
        }
        self.cleared = false;
        self.pending = fresh.map(|(m, probe)| Pending {
            paint: m.paint_ns,
            copied: m.copied_ns,
            uploaded_in_us: (uploaded.saturating_sub(draw0) / 1000) as u32,
            drawn: proto::now_ns(),
            probe,
            first: std::mem::take(&mut self.first_after_show),
        });
        Draw::Drew { animating }
    }

    /// The swap for the frame drawn by [`Self::draw`] returned: record its timings.
    pub fn presented(&mut self) {
        if !self.stats.on {
            return;
        }
        let swapped = proto::now_ns();
        let Some(p) = self.pending.take() else { return };
        let st = &mut self.stats;
        st.window.get_or_insert_with(|| (Instant::now(), thread_cpu_ns()));
        let us = |a: u64, b: u64| (b.saturating_sub(a) / 1000) as u32;
        st.frames += 1;
        st.total.push(us(p.paint, swapped));
        st.copy.push(us(p.paint, p.copied));
        st.upload.push(p.uploaded_in_us);
        st.swap.push(us(p.drawn, swapped));
        if let Some(v) = p.probe {
            // The page painted the packet's time in µs (24 bits); the same clock now, in µs.
            let now_us = (hud_clock() * 1e6).round() as u64;
            let age = (now_us.wrapping_sub(u64::from(v)) & 0xFF_FFFF) as u32;
            st.pkt.push(age);
            if p.first {
                eprintln!("overlay: theme probe: the first frame after the show was painted from data {} ms old", age / 1000);
            }
        }
        st.report();
    }

    /// Free the GL objects. The context must be current (surfaceless is fine).
    pub fn free_gl(&mut self, gl: &glow::Context) {
        if let Some(p) = self.gl.take() {
            // SAFETY: the context is current; the objects were made on it.
            unsafe {
                gl.delete_texture(p.tex);
                gl.delete_vertex_array(p.vao);
                gl.delete_program(p.program);
            }
        }
    }
}

/// Present one transparent frame unless one was already presented since the picture went away.
fn clear_once(cleared: &mut bool, parts: &GlParts, gl: &glow::Context, size: [u32; 2]) -> Draw {
    if std::mem::replace(cleared, true) {
        return Draw::NotYet;
    }
    parts.clear(gl, size);
    Draw::Drew { animating: false }
}

impl GlParts {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let v = gl.version();
        if v.major < 3 {
            return Err(format!("needs GL 3.0 / GLES 3.0, got {}.{}", v.major, v.minor));
        }
        let head = if v.is_embedded { "#version 300 es\nprecision highp float;\n" } else { "#version 330 core\n" };
        // A full-surface triangle strip from gl_VertexID, no buffers. The page's row 0 is its top.
        let vs = "out vec2 uv;
            void main() {
                vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
                uv = vec2(p.x, 1.0 - p.y);
                gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
            }";
        // CEF delivers premultiplied BGRA; the texture holds those bytes as RGBA. `alpha` is the
        // HUD fade: scaling all four channels keeps the result premultiplied.
        let fs = "in vec2 uv;
            uniform sampler2D tex;
            uniform float alpha;
            out vec4 color;
            void main() { color = texture(tex, uv).bgra * alpha; }";
        // SAFETY: the context is current (the caller holds it for the frame).
        unsafe {
            let program = gl.create_program()?;
            let mut shaders = Vec::new();
            for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
                let sh = gl.create_shader(kind)?;
                gl.shader_source(sh, &format!("{head}{src}"));
                gl.compile_shader(sh);
                if !gl.get_shader_compile_status(sh) {
                    return Err(format!("shader: {}", gl.get_shader_info_log(sh)));
                }
                gl.attach_shader(program, sh);
                shaders.push(sh);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(format!("program: {}", gl.get_program_info_log(program)));
            }
            for sh in shaders {
                gl.detach_shader(program, sh);
                gl.delete_shader(sh);
            }
            let vao = gl.create_vertex_array()?;
            let tex = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            // The sampler is texture unit 0 for good: set once (a program keeps its uniforms).
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "tex").as_ref(), 0);
            let alpha = gl.get_uniform_location(program, "alpha");
            gl.use_program(None);
            Ok(Self { program, vao, tex, tex_size: [0, 0], alpha })
        }
    }

    /// (Re)allocate the texture storage when the surface size changed; the same size is never
    /// reallocated (frames are uploaded with `glTexSubImage2D`).
    fn ensure_tex(&mut self, gl: &glow::Context, size: [u32; 2]) {
        if self.tex_size == size {
            return;
        }
        // SAFETY: the context is current.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size[0] as i32,
                size[1] as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        self.tex_size = size;
    }

    /// Set the state every clear and draw here depends on, so whatever the egui painter left
    /// behind does not matter.
    fn prepare(gl: &glow::Context, [w, h]: [u32; 2]) {
        // SAFETY: the context is current.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.viewport(0, 0, w as i32, h as i32);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
        }
    }

    /// A transparent frame.
    fn clear(&self, gl: &glow::Context, size: [u32; 2]) {
        Self::prepare(gl, size);
    }

    /// Draw the texture over the whole surface, scaled by `alpha` (the fade).
    ///
    /// **State left changed** (not restored, on purpose: the egui painter sets its own before it
    /// draws, and a restore would need a state query per frame): BLEND is enabled with
    /// `ONE, ONE_MINUS_SRC_ALPHA`, the viewport is `0,0,w,h`, the clear colour is transparent
    /// black, SCISSOR_TEST / DEPTH_TEST / CULL_FACE are disabled, framebuffer 0 is bound and
    /// texture unit 0 has our texture bound. A caller that draws something else in the same frame
    /// (the later phases layer egui's minimap over or under this quad) must set what it needs first.
    fn draw(&self, gl: &glow::Context, size: [u32; 2], alpha: f32) {
        Self::prepare(gl, size);
        // SAFETY: the context is current; every state the quad depends on is set here or in `prepare`.
        unsafe {
            // Premultiplied alpha, as Wayland expects.
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.uniform_1_f32(self.alpha.as_ref(), alpha.clamp(0.0, 1.0));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tex));
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }
}

/// The wake the helper reader thread sends: the channel's receiver is a calloop source in each
/// backend. Kept here so both create it the same way.
pub fn event_channel() -> (EventTx, smithay_client_toolkit::reexports::calloop::channel::Channel<(u64, HostEvent)>) {
    smithay_client_toolkit::reexports::calloop::channel::channel()
}
