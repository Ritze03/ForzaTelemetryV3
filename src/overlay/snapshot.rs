//! What the overlay thread draws from. The listener thread (`listeners/worker.rs`, via
//! `listeners/hud.rs`) builds a [`HudSnapshot`] per packet, overwrites it in a
//! [`SnapshotSlot`] (latest wins) and calls [`HudSink::wake`].
//!
//! Platform-neutral on purpose: the listener compiles on Windows too, so nothing here may
//! name the Linux-only overlay types. `app.rs` wraps `OverlayHandle::{slot, waker}` into a
//! [`HudSink`] and hands it to `ListenerHandle::set_hud_sink`.
//!
//! **Clock.** Every time in here is seconds on [`hud_clock`], one process-wide monotonic
//! clock (an `Instant` epoch taken on first use). The renderer compares event times with
//! `hud_clock()` for "now"; tests and the PNG harness can pin `now` to any value.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::config::{GearboxMode, OverlayConfig};
use crate::packet::ForzaPacket;

/// Seconds since the first call in this process. Monotonic; shared by the listener (event
/// stamps) and the overlay (animation "now").
pub fn hud_clock() -> f64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Which block fills the race/drift slot (D25/D27), detected from how `current_lap` behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudMode {
    /// `current_lap` is a lap timer → race block (R1′).
    #[default]
    Race,
    /// `current_lap` is a drift score → drift counter (X1′).
    Drift,
}

/// A race-position change (D15 backdrop, 3 s on the HUD side).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceChange {
    /// When it happened, [`hud_clock`] seconds.
    pub at: f64,
    /// True = moved up (green), false = dropped back (red).
    pub gained: bool,
}

/// Latest time each animated event happened, [`hud_clock`] seconds. `None` = not seen since
/// the overlay was enabled. The HUD decides how long each one animates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HudEvents {
    /// Last race-position change (both old and new position non-zero).
    pub place_change: Option<PlaceChange>,
    /// Last lap completion (`lap_number` stepped up by one). The finished lap's time is
    /// `pkt.last_lap`; D21 holds it for 4 s.
    pub lap_completed_at: Option<f64>,
    /// Last gear change (gear-change pulse).
    pub gear_changed_at: Option<f64>,
    /// Start of the current pause (`listeners::hud::hud_paused`: race off, max rpm 0
    /// (menus), or 0/0/0 orientation (loading screens));
    /// `None` while running.
    pub paused_since: Option<f64>,
}

/// One finished drift gain window: the "+N" chip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriftChip {
    /// Score gained over the window. Never negative (a score reset restarts the window);
    /// may be 0 — the HUD decides whether a "+0" chip shows.
    pub gain: f32,
    /// When the window closed, [`hud_clock`] seconds.
    pub at: f64,
}

/// Drift counter data (D10/D27). Meaningful while [`HudSnapshot::mode`] is `Drift`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DriftInfo {
    /// Live drift score (`pkt.current_lap` read as a score).
    pub score: f32,
    /// Event high score (`pkt.best_lap` read as a score).
    pub best: f32,
    /// Start of the running gain window, [`hud_clock`] seconds; `None` while not drifting
    /// or paused. Progress bar = `(now − window_start) / interval`.
    pub window_start: Option<f64>,
    /// Window length, seconds (`OverlayConfig::drift_chip_secs`).
    pub interval: f32,
    /// The most recently closed window.
    pub chip: Option<DriftChip>,
    /// [`hud_clock`] time of the last score increase; `None` before the first. X1′'s live
    /// dot is amber while this is recent (`hud::drift::DRIFT_ACTIVE_SECS`).
    pub last_rise_at: Option<f64>,
}

/// The auto gearbox's drive mode, for the gear letter. Mirrors [`GearboxMode`], which isn't
/// `Debug` (and lives in the shared config).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveMode {
    Street,
    Sport,
    Race,
}

impl From<GearboxMode> for DriveMode {
    fn from(m: GearboxMode) -> Self {
        match m {
            // Manual is never shown (the HUD treats it as the gearbox off); see `dsg_resolved_mode`.
            GearboxMode::Street | GearboxMode::Manual => Self::Street,
            GearboxMode::Sport => Self::Sport,
            GearboxMode::Race => Self::Race,
        }
    }
}

/// World → map-image transform from the app config (the Dashboard map's calibration):
/// `px = (x − origin_x) · px_per_m`, `py = (origin_z − z) · px_per_m`. The season image is
/// time-based (`crate::minimap::current_season`), so the overlay picks it itself.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MinimapCalib {
    pub px_per_m: f32,
    pub origin_x: f32,
    pub origin_z: f32,
}

/// How a notification looks (the dot colour). Not a severity: it says what happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifKind {
    /// Something switched on (green dot).
    On,
    /// Something switched off (red dot).
    Off,
    /// A change or a status (blue dot).
    Info,
    /// A nudge to do something (yellow dot): "Shift at redline".
    Hint,
}

/// What a notification is about. A new notification replaces the live one of the same group
/// (same pill, new text) instead of stacking next to it. See `listeners::notify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifGroup {
    /// Calibration started / Shift at redline / Calibration done: one story, one pill.
    Calibration,
    /// Gearbox ON / OFF.
    Gearbox,
    /// Gearbox mode changes.
    GearboxMode,
    /// Backfire ON / OFF.
    Backfire,
}

/// One short on-HUD message (D26). Created on the listener thread, which sees every source
/// (hotkeys, config pushed from the UI, the gearbox/calibration state); the HUD only draws
/// it while `hud_clock() − created < hud::notify::TTL_SECS`.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// Unique per process, rising. It is the pill's **slot**: a replacement keeps it, so the
    /// stack order (by id) and the other pills never move; text/kind/`created` change in place.
    pub id: u64,
    pub group: NotifGroup,
    pub text: String,
    pub kind: NotifKind,
    /// [`hud_clock`] seconds of the latest (re)write: the TTL and the fade-out run from here.
    pub created: f64,
    /// When the pill started fading in. Equals `created` for a fresh pill; a replacement
    /// keeps the pill's old fade-in (backdated if it was mid fade-out) so it neither blinks
    /// out nor re-fades from zero.
    pub born: f64,
}

/// The user's choices that only an HTML theme reads (the built-in HUD needs none of them besides
/// `use_mph`). Stamped on every snapshot by the listener, which owns the `AppConfig`: the overlay
/// thread never touches it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserPrefs {
    /// Tyre temperatures in °F instead of °C (`AppConfig::use_fahrenheit`).
    pub use_fahrenheit: bool,
    /// Boost in bar instead of PSI (`AppConfig::use_bar`).
    pub use_bar: bool,
    pub language: crate::i18n::Language,
    /// The user allowed network access for the theme `OverlayConfig::theme` names
    /// (`AppConfig::theme_network`, D15). Computed where the snapshot is built, so a theme id
    /// that changes cannot keep an old permission.
    pub theme_network: bool,
}

impl Default for UserPrefs {
    /// The app's defaults: °C, bar, English, no network.
    fn default() -> Self {
        Self { use_fahrenheit: false, use_bar: true, language: crate::i18n::Language::English, theme_network: false }
    }
}

impl UserPrefs {
    pub fn of(app: &crate::config::AppConfig, overlay: &OverlayConfig) -> Self {
        Self {
            use_fahrenheit: app.use_fahrenheit,
            use_bar: app.use_bar,
            language: app.language,
            theme_network: app.theme_network.contains(&overlay.theme),
        }
    }
}

/// The session stats an HTML theme reads (`htmltheme::data::Session`), measured per packet on the
/// listener thread (`listeners::session`) so they keep running while the app window is covered.
/// Raw units (km/h, PS, Nm, PSI, g, seconds); `0` = nothing recorded yet, the theme data turns
/// that into `null`. The definitions are the Dashboard's (`app.rs` `drain_packets`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SessionStats {
    /// Per-car maxima, taken while the car moves (speed ≥ 0.1 m/s) on race-on packets.
    pub max_speed_kmh: f32,
    pub max_power_ps: f32,
    pub max_torque_nm: f32,
    pub max_boost_psi: f32,
    /// Lowest boost of this car (PSI, negative = vacuum); `None` until recorded (same rule as
    /// the maxima). Not `0 = nothing`: a vacuum reading and a recorded 0 are both real values.
    pub min_boost_psi: Option<f32>,
    /// Forced induction latched for this car: a race-on packet showed boost above
    /// `power_capture::FI_BOOST_THRESHOLD_PSI`. `None` until a race-on packet of the car came,
    /// `Some(false)` = not seen yet (a turbo car that has not been on boost reads that too).
    pub forced_induction: Option<bool>,
    /// G-force maxima (absolute): lateral ≥ 0.5 g, longitudinal ≥ 0.1 g, vertical ≥ 0.2 g count.
    pub max_lateral_g: f32,
    pub max_longitudinal_g: f32,
    pub max_vertical_g: f32,
    /// Signed lateral / longitudinal G at the moment of the strongest combined pull.
    pub peak_lateral_g: f32,
    pub peak_longitudinal_g: f32,
    /// Sprint splits in seconds, `None` until done: 0→100, 100→200, 200→300, 300→400, 400→500 km/h.
    pub sprint: [Option<f32>; 5],
}

/// Values an HTML theme gets that need the packets before this one (`listeners::smooth`, kept by
/// `HudTracker`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Smoothed {
    /// The last gear that was not neutral, as in the packet: 0 = reverse, 1..=10. `1` before any.
    pub gear_held: u8,
    /// `current_engine_rpm` through an adaptive low-pass; finite and `>= 0`.
    pub rpm: f32,
}

impl Default for Smoothed {
    fn default() -> Self {
        Self { gear_held: 1, rpm: 0.0 }
    }
}

/// The car the packets belong to, for an HTML theme. Resolved off the packet path
/// (`listeners::session::CarResolver`); never holds a file path.
#[derive(Debug, Clone, PartialEq)]
pub struct CarInfo {
    /// The last non-zero `car_ordinal` (a menu or loading screen sends 0).
    pub ordinal: i32,
    /// "Make model" as the game names it; `None` without a game install or for an unknown car.
    pub name: Option<String>,
    pub make: Option<String>,
    /// The model alone.
    pub model: Option<String>,
}

/// Everything the HUD draws from. Cheap to clone (the packet is ~200 B, the config an Arc).
#[derive(Debug, Clone, Default)]
pub struct HudSnapshot {
    /// The latest packet (kept after packets stop, for the fade-out). Note `lap_number` is
    /// 0-based: the HUD displays `lap_number + 1` (D21).
    pub pkt: ForzaPacket,
    /// [`hud_clock`] when this snapshot was built.
    pub built_at: f64,
    /// **Target** visibility: overlay enabled, Hide HUD off, not paused for ≥ 300 ms,
    /// a packet within 2 s, and — with `focus_only` — the game focused. The overlay
    /// shows/hides (with its fade) to follow it.
    pub visible: bool,
    /// A packet arrived within the last 2 s.
    pub connected: bool,
    /// The latest packet is paused (`listeners::hud::hud_paused`: race off, max rpm 0
    /// (menus), or 0/0/0 orientation (loading screens); raw, no 300 ms delay).
    pub paused: bool,
    /// Hide HUD hotkey state (raw; already folded into `visible`).
    pub hud_hidden: bool,
    /// `redline_frac ×` the gearbox's calibrated max rpm (`engine_max_rpm` before one
    /// exists). See `listeners::hud::cue_rpms`.
    pub redline_rpm: f32,
    /// The gearbox's full-throttle upshift rpm (`dsg_shift_rpm_pct ×` calibrated max rpm);
    /// `shift_frac × engine_max_rpm` before a calibration exists.
    pub shift_rpm: f32,
    /// Race block or drift counter.
    pub mode: HudMode,
    /// Current lap time minus the best lap's time at the same distance into the lap
    /// (negative = ahead). `None` without a best lap, past the best lap's distance, or in
    /// drift mode.
    pub lap_delta: Option<f32>,
    pub drift: DriftInfo,
    pub events: HudEvents,
    /// Held gear and smoothed rpm (stamped by `HudTracker`; only a theme reads them).
    pub smooth: Smoothed,
    /// The overlay settings (styles, cells, scale, module toggles, …).
    pub cfg: Arc<OverlayConfig>,
    /// `AppConfig::use_mph` — speed unit for the cluster.
    pub use_mph: bool,
    /// Units, language and the network permission, for an HTML theme.
    pub user: UserPrefs,
    /// `Some(mode)` while the auto gearbox (DSG) is switched on: the cluster prefixes the
    /// forward gear with D/S/R. The mode is the one in effect (Race when auto-switched in a
    /// race).
    pub auto_gear: Option<DriveMode>,
    pub minimap: MinimapCalib,
    /// `AppConfig::coop_hue`: the own identity colour (hue, degrees) the Minimap draws the own
    /// arrow and trail in while in a co-op session, as the Dashboard map does.
    pub coop_hue: f32,
    /// Right-stick vector (x right, y up, post-deadzone) for the Minimap's look-around; set
    /// by [`HudSink::publish`], `(0, 0)` without a pad. Only used with `map_look_stick`.
    pub look_stick: (f32, f32),
    /// Recent notifications, oldest first (bounded; the HUD ignores expired ones).
    pub notifications: Vec<Notification>,
    /// Session maxima, G-force and sprint times (stamped by the worker; only a theme reads them).
    pub session: SessionStats,
    /// The car, once a packet named one (stamped by the worker; only a theme reads it).
    pub car: Option<Arc<CarInfo>>,
}

/// Latest-wins mailbox. Writer `lock`s and overwrites; the overlay `try_lock`s and clones,
/// keeping its previous copy on a miss (same pattern as the listener ↔ UI mailboxes).
pub type SnapshotSlot = Arc<Mutex<Option<HudSnapshot>>>;

/// Where the listener publishes: the overlay's slot plus a wake callback. Built by `app.rs`
/// from `OverlayHandle::{slot, waker}` (e.g. `HudSink::new(h.slot(), move || w.wake())`)
/// so the listener never names the Linux-only `Waker`.
pub struct HudSink {
    pub slot: SnapshotSlot,
    /// Wakes the overlay to draw one frame. Must be cheap and non-blocking.
    pub wake: Box<dyn Fn() + Send>,
    /// Source of `HudSnapshot::look_stick` (the listener thread has no gamepad of its own).
    pub stick: Option<crate::gamepad::Gamepad>,
}

impl HudSink {
    pub fn new(slot: SnapshotSlot, wake: impl Fn() + Send + 'static) -> Self {
        Self { slot, wake: Box::new(wake), stick: None }
    }

    /// Stamp every published snapshot with this pad's right stick.
    pub fn with_stick(mut self, pad: crate::gamepad::Gamepad) -> Self {
        self.stick = Some(pad);
        self
    }

    /// Overwrite the slot (latest wins), then wake the overlay. The lock is held only for
    /// the move.
    pub fn publish(&self, mut snap: HudSnapshot) {
        snap.look_stick = self.stick.as_ref().map_or((0.0, 0.0), |g| g.right_stick());
        if let Ok(mut s) = self.slot.lock() {
            *s = Some(snap);
        }
        (self.wake)();
    }
}
