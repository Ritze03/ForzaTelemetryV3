//! Web test layer (spike, board #261; Wayland backend, Linux only): draws the frames of the
//! `forza-web` helper (Chromium, offscreen) on the overlay surface instead of the HUD.
//! `FORZA_OVERLAY_WEBTEST=1`, see `docs/features/themes.md`.
//!
//! The helper is a child process; the app never links Chromium. Frames come through a shared
//! file ([`proto`]), wake-ups through the helper's stdout pipe (a calloop source in
//! `wayland.rs`), resizes and shutdown through its stdin.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_glow::glow::{self, HasContext};

/// The wire format, shared with the helper by path so the app needs no `cef` dependency.
#[path = "../../crates/forza-web/src/proto.rs"]
#[allow(dead_code)]
mod proto;

/// Where the helper binary is looked for: `FORZA_WEB_BIN`, then next to this executable, then
/// `target/release` of a dev checkout (the helper is built `--release`).
fn find_helper() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("FORZA_WEB_BIN").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() { Ok(p) } else { Err(format!("FORZA_WEB_BIN={} does not exist", p.display())) };
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let dir = exe.parent().ok_or("no exe dir")?;
    [dir.join("forza-web"), dir.join("../release/forza-web")]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| format!("forza-web helper not found next to {} (build it: cargo build --release -p forza-web)", exe.display()))
}

/// Second part of a profile folder name (`<app pid>-<n>`): one per helper started by this process.
static PROFILE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Parent of the helpers' profile folders: `<app data folder>/web-profile` (on disk on purpose:
/// /tmp and /dev/shm are RAM). The app data folder is the one `config::app_data_dir` resolves.
fn web_profile_root() -> PathBuf {
    crate::config::app_data_dir().join("web-profile")
}

fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists. EPERM = it exists, but is not ours.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Remove `web-profile/<pid>-<n>` folders of apps that are gone (a SIGKILLed app cannot clean up
/// after itself, and the helper's own cleanup only runs on a clean exit). A reused pid keeps its
/// stale folder until that process ends; that costs disk space only.
fn remove_stale_profiles() {
    let Ok(dir) = std::fs::read_dir(web_profile_root()) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.split_once('-')).and_then(|(pid, _)| pid.parse::<i32>().ok());
        if let Some(pid) = pid.filter(|&p| p > 0 && !pid_alive(p)) {
            eprintln!("overlay: webtest: removing the profile folder {} of the dead process {pid}", entry.path().display());
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain syscall into a valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// Per-frame timings in microseconds (see the doc of `Stats::report`).
#[derive(Default)]
struct Stats {
    total: Vec<u32>,
    copy: Vec<u32>,
    pipe: Vec<u32>,
    cbwait: Vec<u32>,
    upload: Vec<u32>,
    draw: Vec<u32>,
    swap: Vec<u32>,
    skipped: u64,
    torn: u64,
    window_start: Option<(Instant, u64)>,
}

impl Stats {
    fn report(&mut self, final_: bool) {
        if self.total.is_empty() {
            return;
        }
        fn q(v: &mut [u32]) -> String {
            v.sort_unstable();
            let at = |f: f64| v[((v.len() - 1) as f64 * f).round() as usize];
            format!("{}/{}/{}/{}", v[0], at(0.5), at(0.95), v[v.len() - 1])
        }
        let n = self.total.len();
        let cpu = self.window_start.map_or(String::new(), |(t, c)| {
            let wall = t.elapsed().as_nanos().max(1) as f64;
            format!(", overlay thread cpu {:.1}%", 100.0 * (thread_cpu_ns() - c) as f64 / wall)
        });
        eprintln!(
            "overlay: webtest{}: {n} frames (skipped {}, torn {}) us min/med/p95/max: total {} | copy {} | pipe {} | cbwait {} | upload {} | draw {} | swap {}{cpu}",
            if final_ { " FINAL" } else { "" },
            self.skipped,
            self.torn,
            q(&mut self.total),
            q(&mut self.copy),
            q(&mut self.pipe),
            q(&mut self.cbwait),
            q(&mut self.upload),
            q(&mut self.draw),
            q(&mut self.swap),
        );
        for v in [&mut self.total, &mut self.copy, &mut self.pipe, &mut self.cbwait, &mut self.upload, &mut self.draw, &mut self.swap] {
            v.clear();
        }
        self.window_start = Some((Instant::now(), thread_cpu_ns()));
    }
}

/// The GL side: one texture the size of the surface, one program, an empty VAO.
struct GlParts {
    program: glow::Program,
    vao: glow::VertexArray,
    tex: glow::Texture,
    tex_size: [u32; 2],
}

pub struct WebLayer {
    child: Child,
    stdin: Option<ChildStdin>,
    shm_path: PathBuf,
    /// This helper's Chromium profile folder, `<app data>/web-profile/<app pid>-<n>`; removed when
    /// the helper is gone.
    profile: PathBuf,
    /// The helper exited: draw nothing (a transparent surface) instead of its last frame.
    gone: bool,
    /// The texture holds a torn upload; it must not be drawn until a good frame replaced it.
    tex_torn: bool,
    _map: memmap2::MmapMut,
    shm: proto::Shm,
    gl: Option<GlParts>,
    last_frame: u64,
    size: [u32; 2],
    /// `glFinish` after the upload and after the draw, to see their real GPU cost (changes the
    /// pipelining, so it is off for the latency numbers).
    finish: bool,
    stats: Stats,
    /// Timestamps of the frame being drawn (ns, CLOCK_MONOTONIC).
    pending: Option<Pending>,
    notified_ns: u64,
    pub first_frame_logged: bool,
    notified_logged: bool,
    started: Instant,
}

struct Pending {
    paint: u64,
    copied: u64,
    notified: u64,
    draw0: u64,
    uploaded: u64,
    drawn: u64,
}

impl WebLayer {
    /// Start the helper for a surface of `size` px. Returns the layer and the pipe the helper
    /// writes a byte to per frame (to be polled by the event loop).
    pub fn spawn(size: [u32; 2]) -> Result<(Self, ChildStdout), String> {
        let helper = find_helper()?;
        let runtime = std::env::var_os("FORZA_WEB_RUNTIME")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| helper.parent().map(Path::to_path_buf).unwrap_or_default());
        let shm_path = PathBuf::from(format!("/dev/shm/forza-web-{}", std::process::id()));
        // `create_new` (O_EXCL) + O_NOFOLLOW: the name is predictable and /dev/shm is a
        // world-writable sticky directory, so never open something somebody else put there. A
        // leftover of ours (an earlier app with the same pid that was SIGKILLed before the helper
        // unlinked it) is removed once and the creation retried.
        let open_new = || {
            OpenOptions::new().read(true).write(true).create_new(true).custom_flags(libc::O_NOFOLLOW).mode(0o600).open(&shm_path)
        };
        let file = match open_new() {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&shm_path);
                open_new()
            }
            r => r,
        }
        .map_err(|e| format!("shared memory {}: {e}", shm_path.display()))?;
        // This helper's own Chromium profile folder (see `web_profile_root`).
        let profile = web_profile_root().join(format!("{}-{}", std::process::id(), PROFILE_COUNTER.fetch_add(1, Ordering::Relaxed)));
        let cleanup = |e: String| {
            let _ = std::fs::remove_file(&shm_path);
            let _ = std::fs::remove_dir_all(&profile);
            e
        };
        remove_stale_profiles();
        std::fs::create_dir_all(&profile).map_err(|e| cleanup(format!("profile folder {}: {e}", profile.display())))?;
        file.set_len(proto::FILE_SIZE as u64).map_err(|e| cleanup(format!("shared memory size: {e}")))?;
        // SAFETY: a file we just created and sized, only ever accessed through `proto`'s atomics.
        let mut map = unsafe { memmap2::MmapOptions::new().len(proto::FILE_SIZE).map_mut(&file) }
            .map_err(|e| cleanup(format!("mmap: {e}")))?;
        // SAFETY: `map` lives as long as `shm` (both are fields of the layer, map is never moved out).
        let shm = unsafe { proto::Shm::from_ptr(map.as_mut_ptr()) };

        let mut cmd = Command::new(&helper);
        cmd.arg(format!("--forza-shm={}", shm_path.display()))
            .arg(format!("--forza-size={}x{}", size[0], size[1]))
            .arg(format!("--forza-profile={}", profile.display()))
            .arg(format!("--forza-runtime={}", runtime.display()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Ok(flags) = std::env::var("FORZA_WEB_FLAGS") {
            cmd.arg(format!("--forza-chromium-flags={flags}"));
        }
        if let Ok(url) = std::env::var("FORZA_WEB_URL") {
            cmd.arg(format!("--forza-url={url}"));
        }
        // libcef.so is linked at build time, so the loader must find it: the runtime folder first.
        let mut ld = runtime.clone().into_os_string();
        if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
            ld.push(":");
            ld.push(old);
        }
        cmd.env("LD_LIBRARY_PATH", ld);
        let mut child = cmd.spawn().map_err(|e| cleanup(format!("starting {}: {e}", helper.display())))?;
        let stdout = child.stdout.take().ok_or_else(|| cleanup("no helper stdout".into()))?;
        let stdin = child.stdin.take();
        eprintln!(
            "overlay: webtest: helper {} (pid {}) started for {}x{}, runtime {}, profile {}",
            helper.display(),
            child.id(),
            size[0],
            size[1],
            runtime.display(),
            profile.display()
        );
        let layer = Self {
            child,
            stdin,
            shm_path,
            profile,
            gone: false,
            tex_torn: false,
            _map: map,
            shm,
            gl: None,
            last_frame: 0,
            size,
            finish: std::env::var("FORZA_OVERLAY_WEBTEST_FINISH").is_ok_and(|v| !v.is_empty() && v != "0"),
            stats: Stats::default(),
            pending: None,
            notified_ns: 0,
            first_frame_logged: false,
            notified_logged: false,
            started: Instant::now(),
        };
        Ok((layer, stdout))
    }

    /// The surface changed size: tell the helper (frames of the old size are dropped meanwhile).
    pub fn resize(&mut self, size: [u32; 2]) {
        if size == self.size {
            return;
        }
        self.size = size;
        if let Some(stdin) = &mut self.stdin {
            let _ = writeln!(stdin, "size {} {}", size[0], size[1]);
            let _ = stdin.flush();
        }
    }

    /// The helper wrote to its pipe (called from the event loop right after the read).
    pub fn on_notify(&mut self) {
        self.notified_ns = proto::now_ns();
        if !self.notified_logged {
            self.notified_logged = true;
            eprintln!("overlay: webtest: first wake-up from the helper {} ms after it was started", self.started.elapsed().as_millis());
        }
    }

    /// The helper's pipe hit EOF (crash or quit): reap it, log what happened. EOF comes a moment
    /// before the exit status is available, so wait for it (at most 0.5 s: the overlay thread must
    /// not stall); a helper that closed the pipe but lives on is killed. From now on [`Self::draw`]
    /// clears the surface instead of showing the last frame.
    pub fn helper_gone(&mut self) -> String {
        // A helper that died before mapping the file (missing runtime) never unlinked it.
        let _ = std::fs::remove_file(&self.shm_path);
        self.gone = true;
        drop(self.stdin.take());
        let end = Instant::now() + Duration::from_millis(500);
        let mut status = self.child.try_wait();
        while matches!(status, Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            status = self.child.try_wait();
        }
        let status = match status {
            Ok(Some(s)) => s.to_string(),
            _ => {
                let _ = self.child.kill();
                match self.child.wait() {
                    Ok(s) => format!("still running 0.5 s after its pipe closed, killed: {s}"),
                    Err(e) => format!("could not reap it: {e}"),
                }
            }
        };
        let _ = std::fs::remove_dir_all(&self.profile);
        let shown = if self.last_frame == 0 { "no frame was ever shown, the surface stays empty" } else { "the surface is cleared (transparent) from now on" };
        format!("helper pipe closed ({status}); {shown}")
    }

    /// Upload the newest helper frame (if there is one) and draw it over the whole surface.
    /// Needs the context current with the window surface bound. Returns false while no frame
    /// has arrived yet, or the upload was torn (nothing was drawn: the caller must neither swap
    /// nor request a frame callback, and keeps the layer dirty so the next wake-up retries).
    /// Once the helper is gone the surface is cleared to transparent instead.
    /// After a `true`, GL state is left as `GlParts::draw` documents.
    pub fn draw(&mut self, gl: &Arc<glow::Context>, size: [u32; 2]) -> bool {
        let draw0 = proto::now_ns();
        if self.gone {
            // SAFETY: the context is current.
            unsafe {
                gl.disable(glow::SCISSOR_TEST);
                gl.color_mask(true, true, true, true);
                gl.viewport(0, 0, size[0] as i32, size[1] as i32);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            self.pending = None;
            return true;
        }
        if self.gl.is_none() {
            match GlParts::new(gl) {
                Ok(parts) => self.gl = Some(parts),
                Err(e) => {
                    eprintln!("overlay: webtest: GL setup failed: {e}");
                    return false;
                }
            }
        }
        let Some(parts) = self.gl.as_mut() else { return false };
        let mut fresh = None;
        // Two attempts: a torn read (the helper reused the slot during the upload) means it has
        // published a newer frame meanwhile, so one immediate retry usually gets a good one.
        for _attempt in 0..2 {
            let Some(m) = self.shm.latest().filter(|m| m.frame != self.last_frame) else { break };
            if [m.w, m.h] != size {
                break; // the helper is still rendering at the old size; keep drawing the old texture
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
                    glow::PixelUnpackData::Slice(Some(self.shm.pixels(&m))),
                );
                if self.finish {
                    gl.finish();
                }
            }
            if self.shm.still_valid(&m) {
                if m.frame > self.last_frame + 1 && self.last_frame != 0 {
                    self.stats.skipped += m.frame - self.last_frame - 1;
                }
                self.last_frame = m.frame;
                self.tex_torn = false;
                fresh = Some(m);
                break;
            }
            self.stats.torn += 1;
            self.tex_torn = true; // the texture now holds a mix of two frames
        }
        let uploaded = proto::now_ns();
        if parts.tex_size == [0, 0] || self.tex_torn {
            return false; // nothing (good) to show yet; `dirty` stays set in the caller
        }
        parts.draw(gl, size);
        if self.finish {
            // SAFETY: the context is current.
            unsafe { gl.finish() };
        }
        let drawn = proto::now_ns();
        self.pending = fresh.map(|m| Pending { paint: m.paint_ns, copied: m.copied_ns, notified: self.notified_ns, draw0, uploaded, drawn });
        true
    }

    /// The swap for the frame drawn by [`Self::draw`] returned: record its timings.
    pub fn presented(&mut self) {
        let swapped = proto::now_ns();
        let Some(p) = self.pending.take() else { return };
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            eprintln!("overlay: webtest: first web frame presented {} ms after the helper was started", self.started.elapsed().as_millis());
        }
        let us = |a: u64, b: u64| (b.saturating_sub(a) / 1000) as u32;
        let notified = p.notified.max(p.copied).min(p.draw0);
        let st = &mut self.stats;
        st.window_start.get_or_insert_with(|| (Instant::now(), thread_cpu_ns()));
        st.total.push(us(p.paint, swapped));
        st.copy.push(us(p.paint, p.copied));
        st.pipe.push(us(p.copied, notified));
        st.cbwait.push(us(notified, p.draw0));
        st.upload.push(us(p.draw0, p.uploaded));
        st.draw.push(us(p.uploaded, p.drawn));
        st.swap.push(us(p.drawn, swapped));
        if st.total.len() >= 600 {
            st.report(false);
        }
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

impl Drop for WebLayer {
    /// Stop the helper: closing its stdin is the "quit" (it also does that when the app dies);
    /// a helper that does not exit within 3 s is killed. Then the shared file and the profile
    /// folder go.
    fn drop(&mut self) {
        self.stats.report(true);
        drop(self.stdin.take());
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            eprintln!("overlay: webtest: helper did not exit in 3 s, killing it");
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_file(&self.shm_path);
        // The helper removes its profile folder itself on a clean exit; a killed one cannot.
        let _ = std::fs::remove_dir_all(&self.profile);
    }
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
        // CEF delivers premultiplied BGRA; the texture holds those bytes as RGBA.
        let fs = "in vec2 uv;
            uniform sampler2D tex;
            out vec4 color;
            void main() { color = texture(tex, uv).bgra; }";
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
            // The sampler is texture unit 0 for good: set once (a program keeps its uniforms), not
            // looked up and set on every frame.
            gl.use_program(Some(program));
            gl.uniform_1_i32(gl.get_uniform_location(program, "tex").as_ref(), 0);
            gl.use_program(None);
            Ok(Self { program, vao, tex, tex_size: [0, 0] })
        }
    }

    /// (Re)allocate the texture storage when the surface size changed.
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

    /// Draw the texture over the whole surface.
    ///
    /// **State left changed** (not restored, on purpose: the egui painter sets its own before it
    /// draws, and a restore would need a state query per frame): BLEND is enabled with
    /// `ONE, ONE_MINUS_SRC_ALPHA`, the viewport is `0,0,w,h`, the clear colour is transparent
    /// black, SCISSOR_TEST / DEPTH_TEST / CULL_FACE are disabled, texture unit 0 has our texture
    /// bound. A caller that draws something else in the same frame (the later phases layer egui's
    /// minimap over or under this quad) must set what it needs first.
    fn draw(&self, gl: &glow::Context, [w, h]: [u32; 2]) {
        // SAFETY: the context is current; every state the quad depends on is set here, so
        // whatever the HUD painter left behind does not matter.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.viewport(0, 0, w as i32, h as i32);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            // Premultiplied alpha, as Wayland expects (a no-op over the transparent clear, but it
            // is the blend a later layer stack will need).
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.tex));
            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }
}
