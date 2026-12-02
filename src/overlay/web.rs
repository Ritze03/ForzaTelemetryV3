//! The HTML theme on the overlay (the Wayland and X11 backends share this file, plan step I7, and
//! so does the Windows one, I19): [`WebHub`] sits in the overlay thread next to the built-in renderer and, while the
//! settings ask for a theme, replaces it. It owns
//!
//! * the [`Supervisor`] of the `forza-web` helper (`htmltheme::host`: start, restart, fall back),
//! * the **one place** the theme's inputs are gathered ([`Feed::json`]),
//! * the GL side: a texture the size of the surface and one premultiplied-alpha quad, with the
//!   HUD's show/hide fade applied to the whole picture.
//!
//! The backends only call in at the points their own loops already have: a packet (`on_packet`),
//! a helper wake-up (`on_event`), a draw (`draw`), the surface appearing and going
//! (`surface_shown` / `surface_hidden`). The Windows backend draws into an offscreen framebuffer
//! instead of the window's own: it says which ([`WebHub::set_target`]). Pacing and ordering: `docs/features/themes.md`,
//! "The theme on the overlay".

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_glow::glow::{self, HasContext};
#[cfg(target_os = "linux")]
use crate::htmltheme::calloop::timer::{TimeoutAction, Timer};
#[cfg(target_os = "linux")]
use crate::htmltheme::calloop::{LoopHandle, RegistrationToken};

use super::pacing::{next_wake, ANIM_FRAME};
use super::render::{Renderer, ThemeMap};
use super::snapshot::{hud_clock, HudSnapshot};
use crate::config::{OverlayConfig, OverlayRenderer};
use crate::coop::CoopReader;
use crate::htmltheme::data::{RaceGuess, ThemeFrame, ThemeInputs, UserSettings};
use crate::htmltheme::host::{proto, EventTx, HostEvent, Supervisor, Want};
use crate::htmltheme::manifest::DataKind;
use crate::htmltheme::statics::{MapState, PowerState, Sources, Statics, POWER_STEP_RPM};
use crate::htmltheme::{testmode, ThemeStatus};
use crate::listeners::power_capture::{PowerCapture, PowerCurveSnapshot};
use crate::maprender::cfg::{RaceCfg, RaceLineMode};
use crate::maprender::RaceSel;
use crate::hud::minimap::CoopInput;
use crate::hud::placement::{Layer, Placement, Shape, Style};
use crate::nav::NavView;

#[cfg(target_os = "linux")]
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain syscall into a valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// This thread's CPU time (kernel + user) in ns; `GetThreadTimes` counts in 100 ns.
#[cfg(target_os = "windows")]
fn thread_cpu_ns() -> u64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut c, mut e, mut k, mut u) = (z, z, z, z);
    // SAFETY: plain call into four valid FILETIMEs for the calling thread.
    unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
    let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    (t(k) + t(u)) * 100
}

/// Where a theme frame's inputs come from. **The single place** they are gathered, so the test
/// mode (`--test-overlay`) can feed fake navigation and co-op state here without touching the
/// drawing code (the snapshot is the real pipeline's, fed fake packets; the worker swaps in the
/// fake notifications).
struct Feed {
    coop: Option<CoopReader>,
    /// The route and the co-op players the **last** data frame was built from: the minimap a
    /// theme placed is drawn from the same state, so the page and the map never disagree (and in
    /// test mode the map shows the fake route and players too).
    last: Option<(NavView, CoopInput)>,
    /// Data on request (I18), worked out here because the UI loop stops while the game covers the
    /// window: the race the car is in (`data.race`, for a theme that asked for `raceLines`), and
    /// the power curve of the current car (for `powerCurves`), recorded from the packets with the
    /// app's own `PowerCapture` rules. Both are only touched for a theme that asked.
    race: RaceSel,
    race_cfg: RaceCfg,
    power: PowerCapture,
    power_car: Option<i32>,
    sample_curve: Option<PowerCurveSnapshot>,
    /// Boost unit of the last frame (for the power curve's `boostUnit`).
    use_bar: bool,
}

impl Feed {
    fn new(coop: Option<CoopReader>) -> Self {
        Self {
            coop,
            last: None,
            race: RaceSel::default(),
            race_cfg: RaceCfg { mode: RaceLineMode::Current, ..RaceCfg::default() },
            power: PowerCapture::new(),
            power_car: None,
            sample_curve: None,
            use_bar: true,
        }
    }

    /// Record the packet in the power curve (a theme that asked for `powerCurves`; not in test
    /// mode, which has a fixed sample curve). A new car starts a new curve, as in the app.
    fn observe(&mut self, snap: &HudSnapshot, kinds: &[DataKind]) {
        if !kinds.contains(&DataKind::PowerCurves) || testmode::active().is_some() {
            return;
        }
        let car = snap.car.as_ref().map(|c| c.ordinal);
        if car != self.power_car {
            self.power.on_car_changed();
            self.power_car = car;
        }
        self.power.update(&snap.pkt, POWER_STEP_RPM as f32);
    }

    /// The power curve state for a poll.
    fn power_state(&mut self) -> PowerState {
        if testmode::active().is_some() {
            let curve = self.sample_curve.get_or_insert_with(crate::htmltheme::fake::power_curve).clone();
            return PowerState { ordinal: Some(crate::htmltheme::fake::car_ordinal()), curve, forced_induction: true, sample: true };
        }
        PowerState { ordinal: self.power_car, curve: self.power.snapshot(), forced_induction: self.power.fi_detected(), sample: false }
    }

    /// `data.race` for a theme that asked for `raceLines`: the selector (the one the maps use, on
    /// the map's race lines) follows the car. No map yet: no route, not certain.
    fn race_guess(&mut self, snap: &HudSnapshot, map: &MapState) -> RaceGuess {
        let Some(layers) = map.layers() else { return RaceGuess { route: None, certain: false } };
        let p = &snap.pkt;
        self.race.update(&layers.races, &self.race_cfg, (p.position_x, p.position_z), p.yaw, p.race_position != 0);
        RaceGuess::of(&self.race, &layers.races)
    }

    /// The `data` payload for one packet: the listener's snapshot, the route (`nav::view()`) and
    /// the co-op players, read here on the overlay thread because the UI loop stops while the game
    /// covers the window. Empty when it cannot be serialised (nothing is sent then).
    fn json(&mut self, snap: &HudSnapshot, now: f64, race: Option<RaceGuess>) -> String {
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
        self.use_bar = u.use_bar;
        let settings = UserSettings { use_mph: snap.use_mph, use_fahrenheit: u.use_fahrenheit, use_bar: u.use_bar, language: u.language };
        let json = serde_json::to_string(&ThemeFrame::build(&ThemeInputs { snapshot: snap, nav: &nav, coop: &coop, settings, race, now })).unwrap_or_default();
        self.last = Some((nav, coop));
        json
    }
}

/// A packet's wake may redraw the minimap only this soon after the last drawn frame (a picture
/// of the page drawn just before it already used nearly the same data).
const MAP_MIN_GAP: Duration = Duration::from_millis(8);
/// How long after a packet the page may take to answer it with a picture. Past it, the page is
/// taken not to answer data with pictures (a static page), and the minimap is redrawn on every
/// packet by itself. The helper paints within about 20 ms of data (measured, "Latency").
const MAP_CHECK: Duration = Duration::from_millis(25);

/// The user's config with the theme's minimap choices on top, kept while neither changed
/// (`hud::placement::Style::apply`), so a moving rectangle clones nothing.
struct Merged {
    style: Arc<Style>,
    user: Arc<OverlayConfig>,
    cfg: Arc<OverlayConfig>,
}

fn merged_cfg(cache: &mut Option<Merged>, style: &Arc<Style>, user: &Arc<OverlayConfig>) -> Arc<OverlayConfig> {
    if let Some(m) = cache.as_ref().filter(|m| Arc::ptr_eq(&m.style, style) && Arc::ptr_eq(&m.user, user)) {
        return m.cfg.clone();
    }
    let mut c = (**user).clone();
    style.apply(&mut c);
    let cfg = Arc::new(c);
    *cache = Some(Merged { style: style.clone(), user: user.clone(), cfg: cfg.clone() });
    cfg
}

/// Where on the surface a placement is drawn: its rectangle, a circle as the biggest centred
/// square of it. `None` = nothing of it is on the surface.
fn map_rect(p: &Placement, [sw, sh]: [u32; 2]) -> Option<egui::Rect> {
    let r = p.rect;
    let (x, y, w, h) = if p.style.shape == Shape::Circle {
        let d = r.w.min(r.h);
        (r.x + (r.w - d) / 2.0, r.y + (r.h - d) / 2.0, d, d)
    } else {
        (r.x, r.y, r.w, r.h)
    };
    let rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h));
    rect.intersects(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(sw as f32, sh as f32))).then_some(rect)
}

/// After a show (or a helper start) no picture is presented until this long after the first data
/// line that followed: the helper's first frame after a `resume` is the page as it was before the
/// hide, painted before it had seen any new data (measured: 4 s old values). The page needs the
/// data's IPC hop, its handler, and the helper's next 60 Hz frame (about 20 ms at most) to show
/// them; three frames is that with margin. A page that does not change with data (a static one)
/// then shows its resume frame, which is right for it. The show's fade-in (160 ms) hides the wait.
const SETTLE: Duration = Duration::from_millis(50);

/// What [`WebHub::draw`] did.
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
    /// Draws without a new picture of the page (the minimap alone, on a packet).
    map_only: u64,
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
            "overlay: theme stats: {:.1} s, {} frames presented ({:.1}/s), {} minimap-only draws ({:.1}/s), {} data lines sent ({:.1}/s), skipped {}, torn {}, us min/med/p95/max: paint->swap {} | copy {} | upload {} | swap {} | packet->swap {}, overlay thread cpu {cpu:.1}%",
            secs,
            self.frames,
            self.frames as f64 / secs,
            self.map_only,
            self.map_only as f64 / secs,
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
        (self.frames, self.map_only, self.packets, self.skipped, self.torn) = (0, 0, 0, 0, 0);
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
    /// What was sent of the data on request (I18), and the helper whose page loaded last (a page
    /// that has not loaded yet cannot take it): [`Statics::reset`] on every load.
    statics: Statics,
    static_ready: Option<u64>,
    /// Counts the files of the dev knob `FORZA_THEME_STATIC_DUMP`.
    dumped: u32,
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
    /// The supervisor's deadline timer (ready timeout, restart backoff), on a calloop loop (Linux;
    /// the Windows loop keeps its own deadline, see [`Self::next_tick`]).
    #[cfg(target_os = "linux")]
    timer: Option<RegistrationToken>,
    /// The framebuffer the quad and the clears go to: `None` = the window's own (Wayland, X11),
    /// `Some` = the offscreen target of the Windows backend (set per frame, see [`Self::set_target`]).
    target: Option<glow::Framebuffer>,
    // ---- the minimap the page placed (`hud::placement`) ----
    /// The merged config of the minimap drawn last ([`merged_cfg`]).
    merged: Option<Merged>,
    /// A placement was drawn on the last frame (so its GPU objects have to go when it is not).
    map_on: bool,
    /// The last minimap pass was still easing or waiting for 3D data: frames are wanted.
    map_busy: bool,
    /// When the minimap is drawn: on the page's pictures, or on packets ([`Pace`]).
    pace: Pace,
}

/// The minimap moves with every packet, and a static page produces no picture for it. Pictures
/// of the page are the usual pace (a page that shows data changes with every packet), and a page
/// that does not answer a packet with a picture within [`MAP_CHECK`] is taken to be static: then
/// the minimap is drawn on each packet by itself. A picture arriving after a packet flips back.
#[derive(Default)]
struct Pace {
    /// When a packet last came while a placement existed (to tell if the page answered it).
    last_packet: Option<Instant>,
    /// The page does not answer data with pictures: the minimap is drawn on each packet.
    per_packet: bool,
    /// After this, a packet that no picture answered flips `per_packet` on.
    check_due: Option<Instant>,
    last_draw: Option<Instant>,
}

impl Pace {
    /// Learn from a draw whether the page answers data with pictures (`new_frame` = this draw
    /// uploaded a picture): one within [`MAP_CHECK`] of a packet says yes (pictures carry the
    /// minimap again), the check running out with none says no (packets do).
    fn observe(&mut self, new_frame: bool, now: Instant) {
        if new_frame && self.last_packet.is_some_and(|t| now.duration_since(t) < MAP_CHECK) {
            self.per_packet = false;
            self.check_due = None;
        } else if !new_frame && self.check_due.is_some_and(|t| now >= t) {
            self.per_packet = true;
            self.check_due = None;
        }
    }
}

impl WebHub {
    pub fn new(coop: Option<CoopReader>, status: ThemeStatus, tx: EventTx) -> Self {
        Self {
            sup: Supervisor::new(status, tx),
            feed: Feed::new(coop),
            statics: Statics::default(),
            static_ready: None,
            dumped: 0,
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
            #[cfg(target_os = "linux")]
            timer: None,
            target: None,
            merged: None,
            map_on: false,
            map_busy: false,
            pace: Pace::default(),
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
    ///
    /// Returns true when the overlay should draw **now**, for the minimap's sake: the page placed
    /// one, and the page does not answer data with pictures (a static page), so no helper frame
    /// will carry this packet's minimap (see "The minimap for themes" in `docs/features/themes.md`).
    pub fn on_packet(&mut self, snap: &HudSnapshot) -> bool {
        // Data on request (I18): only for the kinds the running theme asked for.
        let kinds = self.sup.kinds();
        self.feed.observe(snap, kinds); // the curve is recorded also while the HUD is hidden
        if !self.up || self.sup.shm().is_none() {
            return false; // hidden (the helper would drop it) or nothing running
        }
        let map = crate::htmltheme::statics::map_state(kinds, testmode::active().is_some());
        let race = kinds.contains(&DataKind::RaceLines).then(|| self.feed.race_guess(snap, &map));
        let json = self.feed.json(snap, hud_clock(), race);
        if json.is_empty() {
            return false;
        }
        self.sup.send_data(&json);
        self.send_statics(map);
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
        if self.sup.placement().is_none() {
            self.pace.last_packet = None;
            self.pace.check_due = None;
            return false;
        }
        let now = Instant::now();
        self.pace.last_packet = Some(now);
        if self.pace.per_packet {
            return self.have_fresh && self.pace.last_draw.is_none_or(|t| now.duration_since(t) >= MAP_MIN_GAP);
        }
        // The page is taken to answer with a picture; if none comes in time, it does not.
        self.pace.check_due.get_or_insert(now + MAP_CHECK);
        false
    }

    /// Send what the page is due of its data on request: each kind once after the page loaded, and
    /// again only when its content changed (`Statics`). Nothing before the page's first load, and
    /// nothing at all for a theme that asked for nothing.
    fn send_statics(&mut self, map: MapState) {
        let kinds = self.sup.kinds();
        let now = Instant::now();
        if kinds.is_empty() || self.static_ready != Some(self.sup.generation()) || !self.statics.due(kinds, now) {
            return;
        }
        let power = self.feed.power_state();
        let Some((nav, _)) = &self.feed.last else { return };
        let src = Sources { map: &map, nav, power: &power, use_bar: self.feed.use_bar, route_sample: testmode::active().is_some() };
        let t0 = Instant::now();
        let due = self.statics.poll(kinds, &src, now);
        let built = t0.elapsed();
        let log = crate::htmltheme::testmode::page_log() || self.stats.on;
        // Dev knob: `FORZA_THEME_STATIC_DUMP=<existing folder>` writes every message to
        // `<folder>/<kind>-<n>.json`, to check the whole text for what must not be in it.
        let dump = std::env::var_os("FORZA_THEME_STATIC_DUMP").map(std::path::PathBuf::from);
        for (kind, json) in due {
            if let Some(dir) = &dump {
                self.dumped += 1;
                let _ = std::fs::write(dir.join(format!("{}-{}.json", kind.as_str(), self.dumped)), &json);
            }
            let t1 = Instant::now();
            if self.sup.send_static(kind, &json) && log {
                // The epoch time lets a page that logs `Date.now()` on arrival measure the delivery.
                let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                eprintln!(
                    "theme: sent {} ({} bytes; all due kinds built in {:.1} ms, this one queued in {:.2} ms) at {epoch}",
                    kind.as_str(),
                    json.len(),
                    built.as_secs_f64() * 1000.0,
                    t1.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
    }

    /// Holding the picture back (see [`SETTLE`]): no frame of this show / helper may be presented yet.
    fn holding(&self) -> bool {
        !self.have_fresh && (self.awaiting_data || self.settle_until.is_some_and(|t| Instant::now() < t))
    }

    /// When the overlay must try again although no helper frame will wake it: the end of the hold,
    /// or the end of the wait for a picture that answers a packet (minimap only).
    pub fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let hold = if self.have_fresh { None } else { self.settle_until.map(|t| t.saturating_duration_since(now)).filter(|d| !d.is_zero()) };
        let check = self.pace.check_due.map(|t| t.saturating_duration_since(now));
        match (hold, check) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// When the overlay must draw again after a frame although no picture or packet may come: the
    /// fade is running, the minimap is easing (as the built-in HUD's pacing: only when packets
    /// stopped), or [`Self::wake_in`]. `since_ping` = time since the last packet's wake.
    pub fn wake(&self, fading: bool, since_ping: Option<Duration>) -> Option<Duration> {
        [fading.then_some(ANIM_FRAME), next_wake(self.map_busy, since_ping), self.wake_in()].into_iter().flatten().min()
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
        // A page loaded (the first time, or again after a reload): it has none of its data on
        // request, so every kind is due again with the next packet.
        if let HostEvent::Loaded(status) = ev {
            if gen == self.sup.generation() && status < 400 {
                self.statics.reset();
                self.static_ready = Some(gen);
            }
        }
        if ev == HostEvent::Placement {
            return self.sup.on_placement(gen); // the minimap appeared, vanished or changed: draw
        }
        let frame = self.sup.on_event(gen, ev);
        frame && self.sup.shm().and_then(|s| s.latest()).is_some_and(|m| m.frame > self.last_frame)
    }

    /// Check the supervisor's clocks: when it next needs to be looked at (the ready timeout, the
    /// restart backoff), or `None`. Cheap; call it after anything that can change the supervisor
    /// (a sync, a helper event, its own timer) and wake again at that time.
    pub fn next_tick(&mut self) -> Option<Duration> {
        self.sup.tick()
    }

    /// The offscreen framebuffer to draw into (the Windows backend, whose target changes with the
    /// monitor's size); `None` = the window's own. Call before [`Self::draw`].
    #[cfg(target_os = "windows")]
    pub fn set_target(&mut self, fbo: Option<glow::Framebuffer>) {
        self.target = fbo;
    }

    /// [`Self::next_tick`] and (re)arm the supervisor's timer on the calloop loop. `fire` is the
    /// backend's callback for the timer (it must call [`Self::timer_fired`], then sync and render).
    #[cfg(target_os = "linux")]
    pub fn rearm<D: 'static>(&mut self, handle: &LoopHandle<'static, D>, fire: fn(&mut D)) {
        let due = self.next_tick();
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
    #[cfg(target_os = "linux")]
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
    pub fn draw(&mut self, gl: &Arc<glow::Context>, rend: &mut Renderer, size: [u32; 2], snap: Option<&HudSnapshot>) -> Draw {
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
            return clear_once(&mut self.cleared, parts, gl, size, self.target);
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
        self.pace.observe(fresh.is_some(), Instant::now());
        if !self.have_fresh {
            // The helper has no picture for us yet: clear what is on the surface (the built-in HUD
            // of before the theme took over, or an old picture), once.
            return clear_once(&mut self.cleared, parts, gl, size, self.target);
        }
        if self.tex_torn || parts.tex_size == [0, 0] {
            return Draw::NotYet;
        }
        let uploaded = proto::now_ns();
        let animating = self.compose(gl, rend, size, snap);
        self.pace.last_draw = Some(Instant::now());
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

    /// The frame after the picture is uploaded: the page's picture (the HUD's fade on the whole
    /// thing), the minimap the page placed (under or over it), then **the built-in notifications on
    /// top of everything**. Returns true while a fade, or a notification, still needs frames.
    /// Split from [`Self::draw`] so a test can run it without a helper.
    fn compose(&mut self, gl: &Arc<glow::Context>, rend: &mut Renderer, size: [u32; 2], snap: Option<&HudSnapshot>) -> bool {
        let Some(parts) = self.gl.take() else { return false };
        // The HUD's fade, on the whole picture (a theme fades exactly like the built-in HUD).
        let (visible, fade_on) = snap.map_or((true, false), |s| (s.visible, s.cfg.fade));
        let now = hud_clock();
        let dt = self.last_now.map_or(0.0, |t| (now - t).clamp(0.0, 0.1) as f32);
        self.last_now = Some(now);
        let target = if visible { 1.0 } else { 0.0 };
        self.fade = crate::hud::anim::fade_step(self.fade, target, dt, fade_on);
        let mut animating = self.fade != target;
        if self.fade <= 0.0 && target == 0.0 {
            self.last_now = None; // fully hidden: the next show starts its fade from 0 again
        }
        // The minimap the page placed (`hud::placement`), under or over the page's picture. Both
        // are drawn by the same code as the built-in HUD's minimap; the passes share the surface,
        // so the one that comes first clears it and the other draws over what is there.
        let placed = self.sup.placement();
        if placed.is_none() && std::mem::take(&mut self.map_on) {
            rend.theme_map_off(); // the page took its minimap away: free its GPU objects
        }
        let map = placed.as_ref().zip(snap).filter(|_| self.fade > 0.0).and_then(|(p, s)| map_rect(p, size).map(|r| (p, s, r)));
        match map {
            None => {
                parts.draw(gl, size, self.fade, true, self.target);
                self.map_busy = false;
            }
            Some((p, snap, rect)) => {
                self.map_on = true;
                let cfg = merged_cfg(&mut self.merged, &p.style, &snap.cfg);
                let themed = HudSnapshot { cfg, ..snap.clone() };
                let (nav, coop) = self.feed.last.clone().unwrap_or_else(|| (NavView::default(), CoopInput { in_session: false, remotes: Vec::new(), waypoints: Vec::new() }));
                let m = ThemeMap { snap: &themed, rect, alpha: self.fade * p.style.settings.opacity(), nav, coop };
                self.map_busy = match p.style.layer {
                    Layer::Below => {
                        let out = rend.frame_theme_map(size, m, true);
                        parts.draw(gl, size, self.fade, false, self.target);
                        out.busy
                    }
                    Layer::Above => {
                        parts.draw(gl, size, self.fade, true, self.target);
                        rend.frame_theme_map(size, m, false).busy
                    }
                };
            }
        }
        // The built-in notifications, last: over the picture and over the minimap, whichever layer
        // that one is on. The theme gets them as data too (`hud.notifications`), the app draws them
        // itself with either renderer. A running toast is not state of this renderer (it lives in
        // the snapshot: `created` / `born`), so a switch to the built-in HUD and back neither
        // restarts nor doubles it: only one path draws per frame.
        if let Some(s) = snap {
            animating |= rend.frame_notifications(size, s, now, self.fade, None);
        }
        self.gl = Some(parts);
        animating
    }

    /// The swap for the frame drawn by [`Self::draw`] returned: record its timings.
    pub fn presented(&mut self) {
        if !self.stats.on {
            return;
        }
        let swapped = proto::now_ns();
        let map_only = self.pending.is_none() && self.map_on;
        let Some(p) = self.pending.take() else {
            if map_only {
                self.stats.window.get_or_insert_with(|| (Instant::now(), thread_cpu_ns()));
                self.stats.map_only += 1;
                self.stats.report();
            }
            return;
        };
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
fn clear_once(cleared: &mut bool, parts: &GlParts, gl: &glow::Context, size: [u32; 2], fbo: Option<glow::Framebuffer>) -> Draw {
    if std::mem::replace(cleared, true) {
        return Draw::NotYet;
    }
    parts.clear(gl, size, fbo);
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
    ///
    /// `fbo` = the framebuffer drawn into (`None`: the window's own).
    ///
    /// `clear` = also clear the surface to transparent; false when something was drawn on it before
    /// this pass (the minimap under the page's picture). Besides what the quad itself needs, it
    /// undoes what the passes of the minimap leave behind: `egui_glow` leaves the scissor test on
    /// and the 3D scene (`maprender::gl3d`) can leave the depth mask, the stencil test and the
    /// blend equation changed. The reverse direction needs nothing: `egui_glow` sets all of its
    /// own state at the start of its pass, and only needs framebuffer 0 bound, which this does.
    fn prepare(gl: &glow::Context, [w, h]: [u32; 2], clear: bool, fbo: Option<glow::Framebuffer>) {
        // SAFETY: the context is current.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::STENCIL_TEST);
            gl.disable(glow::CULL_FACE);
            gl.depth_mask(true);
            gl.color_mask(true, true, true, true);
            gl.blend_equation(glow::FUNC_ADD);
            gl.active_texture(glow::TEXTURE0);
            gl.viewport(0, 0, w as i32, h as i32);
            if clear {
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
        }
    }

    /// A transparent frame.
    fn clear(&self, gl: &glow::Context, size: [u32; 2], fbo: Option<glow::Framebuffer>) {
        Self::prepare(gl, size, true, fbo);
    }

    /// Draw the texture over the whole surface, scaled by `alpha` (the fade). `clear` = on a
    /// cleared surface (the usual); false = over what an earlier pass of this frame drew (the
    /// minimap under the page's picture).
    ///
    /// **State left changed** (not restored, on purpose: the egui painter sets its own before it
    /// draws, and a restore would need a state query per frame): BLEND is enabled with
    /// `ONE, ONE_MINUS_SRC_ALPHA`, the viewport is `0,0,w,h`, the clear colour is transparent
    /// black, SCISSOR_TEST / DEPTH_TEST / CULL_FACE are disabled, framebuffer 0 is bound and
    /// texture unit 0 has our texture bound. A pass that follows (the minimap over the picture:
    /// `egui_glow`) sets all of its own state, see [`Self::prepare`].
    fn draw(&self, gl: &glow::Context, size: [u32; 2], alpha: f32, clear: bool, fbo: Option<glow::Framebuffer>) {
        Self::prepare(gl, size, clear, fbo);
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
/// Linux backend (the Windows one forwards it into its own loop, see `win32.rs`). Kept here so
/// all create it the same way.
pub fn event_channel() -> (EventTx, crate::htmltheme::calloop::channel::Channel<(u64, HostEvent)>) {
    crate::htmltheme::calloop::channel::channel()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement(v: serde_json::Value) -> Placement {
        let p = crate::hud::placement::parse(&v).unwrap();
        Placement { rect: p.rect, style: Arc::new(p.style) }
    }

    #[test]
    fn a_circle_is_the_biggest_centred_square_and_a_rect_off_the_surface_is_nothing() {
        let c = placement(serde_json::json!({"x": 100, "y": 50, "width": 300, "height": 200, "shape": "circle"}));
        assert_eq!(map_rect(&c, [1920, 1080]).unwrap(), egui::Rect::from_min_size(egui::pos2(150.0, 50.0), egui::vec2(200.0, 200.0)));
        let r = placement(serde_json::json!({"x": 100, "y": 50, "width": 300, "height": 200}));
        assert_eq!(map_rect(&r, [1920, 1080]).unwrap().size(), egui::vec2(300.0, 200.0));
        let off = placement(serde_json::json!({"x": 5000, "y": 50, "width": 300, "height": 200}));
        assert!(map_rect(&off, [1920, 1080]).is_none());
        let partly = placement(serde_json::json!({"x": -100, "y": 50, "width": 300, "height": 200}));
        assert!(map_rect(&partly, [1920, 1080]).is_some(), "partly off: still drawn, the surface clips it");
    }

    #[test]
    fn the_merged_config_is_made_once_while_neither_the_style_nor_the_users_config_changed() {
        let user = Arc::new(OverlayConfig::default());
        let a = placement(serde_json::json!({"x": 1, "y": 1, "width": 100, "height": 100, "settings": {"zoom": 400}}));
        let mut cache = None;
        let c1 = merged_cfg(&mut cache, &a.style, &user);
        assert!(c1.minimap_on);
        // a moved rectangle keeps the style Arc (the slot's rule): the same config comes back
        let c2 = merged_cfg(&mut cache, &a.style, &user);
        assert!(Arc::ptr_eq(&c1, &c2));
        // a new style, or a changed user config, makes a new one
        let b = placement(serde_json::json!({"x": 1, "y": 1, "width": 100, "height": 100, "settings": {"zoom": 500}}));
        assert!(!Arc::ptr_eq(&c1, &merged_cfg(&mut cache, &b.style, &user)));
        let user2 = Arc::new(OverlayConfig::default());
        assert!(!Arc::ptr_eq(&c1, &merged_cfg(&mut cache, &b.style, &user2)));
    }

    #[test]
    fn a_page_that_answers_packets_with_pictures_keeps_the_pictures_pace_and_a_static_one_gets_packets() {
        let t0 = Instant::now();
        // a picture 10 ms after the packet: the page answers; the check is over
        let mut p = Pace { last_packet: Some(t0), check_due: Some(t0 + MAP_CHECK), ..Pace::default() };
        p.observe(true, t0 + Duration::from_millis(10));
        assert!(!p.per_packet && p.check_due.is_none());
        // no picture, and the check has run out: static page
        let mut p = Pace { last_packet: Some(t0), check_due: Some(t0 + MAP_CHECK), ..Pace::default() };
        p.observe(false, t0 + Duration::from_millis(10));
        assert!(!p.per_packet, "too early to tell");
        p.observe(false, t0 + MAP_CHECK);
        assert!(p.per_packet && p.check_due.is_none());
        // the page starts answering again (an animation began): back to the pictures' pace
        p.last_packet = Some(t0);
        p.observe(true, t0 + Duration::from_millis(5));
        assert!(!p.per_packet);
        // a picture long after the last packet says nothing
        let mut q = Pace { per_packet: true, last_packet: Some(t0), ..Pace::default() };
        q.observe(true, t0 + Duration::from_millis(500));
        assert!(q.per_packet);
    }

    /// The HTML renderer lays the built-in notifications over the theme's picture: `compose` (the
    /// frame after the picture is uploaded) draws the toast, once, on top of a transparent picture,
    /// follows the user's Notifications settings, and still wants frames while a toast is alive.
    /// Needs an EGL device (skipped without one, like the 3D tests).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_html_renderer_draws_the_built_in_notifications_over_the_picture() {
        use super::super::render::notif_tests::{snap_with_toast, SIZE};
        let Ok(headless) = super::super::gl::Headless::new() else {
            eprintln!("SKIP: no EGL device");
            return;
        };
        let gl = headless.glow.clone();
        let (fbo, rb) = super::super::render::offscreen_target(&gl, SIZE).unwrap();
        let mut rend = Renderer::new(gl.clone(), None).unwrap();
        let (tx, _rx) = event_channel();
        let mut hub = WebHub::new(None, ThemeStatus::default(), tx);
        let mut parts = GlParts::new(&gl).unwrap();
        parts.ensure_tex(&gl, SIZE);
        // The theme's picture: fully transparent (the toast is then all that is on the surface).
        // SAFETY: the context is current; the slice is exactly w*h*4 bytes.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(parts.tex));
            let zeros = vec![0u8; SIZE[0] as usize * SIZE[1] as usize * 4];
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, SIZE[0] as i32, SIZE[1] as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&zeros)));
        }
        hub.gl = Some(parts);
        hub.target = Some(fbo);
        let lit = |gl: &glow::Context| {
            let mut px = vec![0u8; SIZE[0] as usize * SIZE[1] as usize * 4];
            // SAFETY: a plain readback of the bound framebuffer into a buffer of exactly w*h*4 bytes.
            unsafe { gl.read_pixels(0, 0, SIZE[0] as i32, SIZE[1] as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px))) };
            px.chunks_exact(4).filter(|p| p[3] != 0).count()
        };

        let now = hud_clock();
        let snap = snap_with_toast(OverlayConfig { renderer: OverlayRenderer::Html, ..OverlayConfig::default() }, now);
        assert!(hub.compose(&gl, &mut rend, SIZE, Some(&snap)), "a live toast keeps the frames coming");
        let with = lit(&gl);
        assert!(with > 500, "the toast is drawn over the theme's picture ({with} lit pixels)");

        // Off in the settings: only the (transparent) picture.
        let off = snap_with_toast(OverlayConfig { renderer: OverlayRenderer::Html, notif_on: false, ..OverlayConfig::default() }, now);
        assert!(!hub.compose(&gl, &mut rend, SIZE, Some(&off)));
        assert_eq!(lit(&gl), 0, "notif_on = false: no toast with a theme either");

        // The HUD hidden (pause, menus, Hide HUD, focus-only: `visible = false`): no toast.
        let mut hidden = snap.clone();
        hidden.visible = false;
        hub.compose(&gl, &mut rend, SIZE, Some(&hidden));
        assert_eq!(lit(&gl), 0, "a hidden HUD shows no toast over a theme");

        drop(rend);
        // SAFETY: made on this context; the painter and the hub's GL objects are freed first.
        unsafe {
            hub.free_gl(&gl);
            gl.delete_framebuffer(fbo);
            gl.delete_renderbuffer(rb);
        }
    }
}
