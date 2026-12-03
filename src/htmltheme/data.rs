//! The data a theme receives: one JSON object per telemetry packet ("theme data frame"),
//! reachable in the page as `forza.data` / `forza.onData(cb)`. Reference for theme authors:
//! `docs/themes/data.md` — **every field here must be documented there** (the test
//! `every_field_is_documented` fails otherwise).
//!
//! This module is the pure part: [`ThemeInputs`] (what the overlay thread holds per packet) →
//! [`ThemeFrame`] (serialisable). No I/O, no locks, no clock reads: `now` is an input so a
//! fake data source and screenshot runs get reproducible frames.
//!
//! Why a mirror of the packet ([`PacketJson`]) instead of `derive(Serialize)` on
//! `ForzaPacket`: the packet type is shared with the wire code and co-op relay; the theme
//! contract (camelCase names, raw game units) should not change when that struct does.
//!
//! Layout rule: top-level objects are independent groups (`packet`, `extras`, `units`, `hud`,
//! `nav`, `race`, `coop`, `session`, `car`), so a later group is one more field on [`ThemeFrame`]. Missing or unknown values are `null`, never a magic number; a NaN or
//! infinite float serialises as `null` (serde_json does that for floats).
//!
//! Never in a frame (D11): co-op join codes, room codes, addresses, player ids, file paths,
//! the satellite image, terrain, the icon atlas. The types below simply have no field for
//! them; `no_secrets_in_the_frame` pins that.

use serde::Serialize;

use crate::config::AppConfig;
use crate::hud::cluster::gear_label;
use crate::hud::minimap::CoopInput;
use crate::hud::notify;
use crate::i18n::Language;
use crate::nav::{DestSource, NavStatus, NavView};
use crate::overlay::snapshot::{DriveMode, HudMode, HudSnapshot, NotifGroup, NotifKind};
use crate::packet::ForzaPacket;

/// Frame format version (`v`). Bump only for a change that can break an existing theme.
pub const FRAME_VERSION: u32 = 1;

/// `1 PSI` in bar; the same factor the Dashboard uses (`ui/dashboard.rs`, private there).
const PSI_TO_BAR: f32 = 0.068_947_6;

/// The user's unit and language choices. The overlay's `HudSnapshot` only carries
/// `use_mph`; the other three live in `AppConfig`, so the caller supplies all four.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UserSettings {
    pub use_mph: bool,
    pub use_fahrenheit: bool,
    /// Boost in bar (true) or PSI (false).
    pub use_bar: bool,
    pub language: Language,
}

impl UserSettings {
    #[allow(dead_code)] // the test mode builds its settings from the config (plan step I8)
    pub fn from_config(c: &AppConfig) -> Self {
        Self { use_mph: c.use_mph, use_fahrenheit: c.use_fahrenheit, use_bar: c.use_bar, language: c.language }
    }
}

impl Default for UserSettings {
    /// The app's defaults: km/h, °C, bar, English.
    fn default() -> Self {
        Self { use_mph: false, use_fahrenheit: false, use_bar: true, language: Language::English }
    }
}

/// Everything one frame is computed from: what the overlay thread has per packet.
#[derive(Clone, Copy)]
pub struct ThemeInputs<'a> {
    /// The listener's per-packet snapshot (carries the packet in `pkt`).
    pub snapshot: &'a HudSnapshot,
    /// `nav::view()`.
    pub nav: &'a NavView,
    /// Co-op teammates, as the overlay already reads them (`render::coop_input`).
    pub coop: &'a CoopInput,
    pub settings: UserSettings,
    /// The app's guess which race the car is in; `Some` only for a theme that asked for
    /// `raceLines` (the guess needs the map data, which a theme that did not ask must not make the
    /// app load). `None` = not worked out, the frame's `race` is `null`.
    pub race: Option<RaceGuess>,
    /// Seconds on `hud_clock()`; event ages are `now − event time`.
    pub now: f64,
}

/// What the race selector (`maprender::RaceSel`) made of the packets so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaceGuess {
    /// The route id of its pick (the same number as `raceLines.items[].id`).
    pub route: Option<u32>,
    /// The selector is sure of it (one route fits, or the rest are the same road to the finish).
    pub certain: bool,
}

impl RaceGuess {
    /// What a selector that followed the car over `races` has picked: its pick's route id, and
    /// whether it is certain (no part of the line is left out as shared by several routes).
    pub fn of(sel: &crate::maprender::RaceSel, races: &crate::maprender::data::RaceLayer) -> Self {
        match sel.picked().first().and_then(|&i| races.lines.get(i).map(|l| (i, l.route))) {
            Some((i, route)) => Self { route: Some(route), certain: sel.span(i).is_none() },
            None => Self { route: None, certain: false },
        }
    }
}

// ---- the frame ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeFrame<'a> {
    /// Frame format version, [`FRAME_VERSION`].
    pub v: u32,
    /// Seconds on the app's monotonic clock; only differences are meaningful.
    pub time: f64,
    pub packet: PacketJson,
    pub extras: Extras,
    pub units: Units,
    /// UI language code, lowercase (`"en"`, `"de"`).
    pub language: &'static str,
    pub hud: Hud<'a>,
    pub nav: Nav<'a>,
    /// `null` unless the theme asked for `raceLines`.
    pub race: Option<Race>,
    pub coop: Coop<'a>,
    pub session: Session,
    pub car: Car<'a>,
}

impl<'a> ThemeFrame<'a> {
    /// Build one frame. Cheap: copies the packet (~350 B) and borrows the strings.
    pub fn build(i: &ThemeInputs<'a>) -> Self {
        let s = i.snapshot;
        let p = &s.pkt;
        let u = i.settings;
        Self {
            v: FRAME_VERSION,
            time: i.now,
            packet: PacketJson::from(p),
            extras: Extras::build(s, &u),
            units: Units::of(&u),
            language: match u.language {
                Language::English => "en",
                Language::German => "de",
            },
            hud: Hud::build(s, i.now),
            nav: Nav::build(i.nav),
            race: i.race.map(|r| Race { route: r.route, certain: r.certain }),
            coop: Coop::build(i.coop),
            session: Session::build(s, &u),
            car: Car::build(s),
        }
    }
}

/// Every field of the telemetry packet, raw, in the game's own units (names: the Rust field
/// names in camelCase, e.g. `tire_temp_fl` → `tireTempFl`).
macro_rules! packet_json {
    ($($f:ident: $t:ty),* $(,)?) => {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct PacketJson { $(pub $f: $t),* }

        impl From<&ForzaPacket> for PacketJson {
            fn from(p: &ForzaPacket) -> Self {
                Self { $($f: p.$f),* }
            }
        }
    };
}

packet_json! {
    is_race_on: i32, timestamp_ms: u32,
    engine_max_rpm: f32, engine_idle_rpm: f32, current_engine_rpm: f32,
    acceleration_x: f32, acceleration_y: f32, acceleration_z: f32,
    velocity_x: f32, velocity_y: f32, velocity_z: f32,
    angular_velocity_x: f32, angular_velocity_y: f32, angular_velocity_z: f32,
    yaw: f32, pitch: f32, roll: f32,
    normalized_suspension_travel_fl: f32, normalized_suspension_travel_fr: f32,
    normalized_suspension_travel_rl: f32, normalized_suspension_travel_rr: f32,
    tire_slip_ratio_fl: f32, tire_slip_ratio_fr: f32, tire_slip_ratio_rl: f32, tire_slip_ratio_rr: f32,
    wheel_rotation_speed_fl: f32, wheel_rotation_speed_fr: f32,
    wheel_rotation_speed_rl: f32, wheel_rotation_speed_rr: f32,
    wheel_on_rumble_strip_fl: i32, wheel_on_rumble_strip_fr: i32,
    wheel_on_rumble_strip_rl: i32, wheel_on_rumble_strip_rr: i32,
    wheel_in_puddle_fl: i32, wheel_in_puddle_fr: i32, wheel_in_puddle_rl: i32, wheel_in_puddle_rr: i32,
    surface_rumble_fl: f32, surface_rumble_fr: f32, surface_rumble_rl: f32, surface_rumble_rr: f32,
    tire_slip_angle_fl: f32, tire_slip_angle_fr: f32, tire_slip_angle_rl: f32, tire_slip_angle_rr: f32,
    tire_combined_slip_fl: f32, tire_combined_slip_fr: f32, tire_combined_slip_rl: f32, tire_combined_slip_rr: f32,
    suspension_travel_meters_fl: f32, suspension_travel_meters_fr: f32,
    suspension_travel_meters_rl: f32, suspension_travel_meters_rr: f32,
    car_ordinal: i32, car_class: i32, car_performance_index: i32, drivetrain_type: i32, num_cylinders: i32,
    car_group: u32, smashable_vel_diff: f32, smashable_mass: f32,
    position_x: f32, position_y: f32, position_z: f32,
    speed: f32, power: f32, torque: f32,
    tire_temp_fl: f32, tire_temp_fr: f32, tire_temp_rl: f32, tire_temp_rr: f32,
    boost: f32, fuel: f32, distance_traveled: f32,
    best_lap: f32, last_lap: f32, current_lap: f32, current_race_time: f32,
    lap_number: u16, race_position: u8,
    accel: u8, brake: u8, clutch: u8, hand_brake: u8, gear: u8,
    steer: i8, normalized_driving_line: i8, normalized_ai_brake_difference: i8,
}

/// The packet's quirks solved: values in the user's units, 1-based lap, free roam as
/// `null`, lap times that are really drift scores withheld.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extras {
    /// Lap number counted from 1 (`packet.lapNumber + 1`).
    pub lap: u32,
    /// Race position, 1 = first; `null` in free roam (the packet says 0).
    pub position: Option<u8>,
    /// Gear as the HUD writes it: `"R"`, `"N"` or `"1"`..`"10"`.
    pub gear: String,
    /// The last gear that was not neutral: `"R"` or `"1"`..`"10"`, never `"N"` (the game reports
    /// neutral for a moment in every shift). `"1"` before any gear was seen.
    pub gear_held: String,
    /// `packet.currentEngineRpm` smoothed by an adaptive low-pass (calm when steady, no lag on a
    /// rev); finite and never below 0.
    pub rpm_smooth: f32,
    /// Engine's maximum rpm; `null` when the game reports 0 (menus, pause).
    pub max_rpm: Option<f32>,
    /// Speed in `units.speed`.
    pub speed: f32,
    /// Tyre temperatures in `units.temperature`.
    pub tire_temp: Corners,
    /// Engine power in `units.power` (PS).
    pub power: f32,
    /// Engine power in kilowatts.
    pub power_kw: f32,
    /// Boost in `units.boost`.
    pub boost: f32,
    /// The car has a turbo or supercharger: boost above 1 PSI was seen for this car. `null`
    /// until a race packet of the car came; `false` can still turn `true` later.
    pub forced_induction: Option<bool>,
    /// Seconds; `null` in a drift event (the packet field is a score there) and when the
    /// game reports 0.
    pub current_lap_time: Option<f32>,
    pub best_lap_time: Option<f32>,
    pub last_lap_time: Option<f32>,
    /// Class letter (`"D"`..`"X"`); `null` for an unknown class.
    pub car_class: Option<&'static str>,
    /// `"FWD"`, `"RWD"` or `"AWD"`; `null` if unknown.
    pub drivetrain: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Corners {
    pub fl: f32,
    pub fr: f32,
    pub rl: f32,
    pub rr: f32,
}

impl Extras {
    fn build(s: &HudSnapshot, u: &UserSettings) -> Self {
        let p = &s.pkt;
        let temp = |f: f32| if u.use_fahrenheit { f } else { ForzaPacket::tire_temp_celsius(f) };
        // Lap fields are scores in a drift event; and 0 means "not applicable".
        let time = |t: f32| (s.mode == HudMode::Race && t > 0.0).then_some(t);
        Self {
            lap: p.lap_number as u32 + 1,
            position: (p.race_position != 0).then_some(p.race_position),
            gear: gear_label(p.gear, None).1,
            gear_held: gear_label(s.smooth.gear_held, None).1,
            rpm_smooth: s.smooth.rpm,
            max_rpm: (p.engine_max_rpm > 0.0).then_some(p.engine_max_rpm),
            speed: if u.use_mph { p.speed_mph() } else { p.speed_kmh() },
            tire_temp: Corners {
                fl: temp(p.tire_temp_fl),
                fr: temp(p.tire_temp_fr),
                rl: temp(p.tire_temp_rl),
                rr: temp(p.tire_temp_rr),
            },
            power: p.power_ps(),
            power_kw: p.power / 1000.0,
            boost: if u.use_bar { p.boost * PSI_TO_BAR } else { p.boost },
            forced_induction: s.session.forced_induction,
            current_lap_time: time(p.current_lap),
            best_lap_time: time(p.best_lap),
            last_lap_time: time(p.last_lap),
            car_class: Some(p.car_class_str()).filter(|c| *c != "?"),
            drivetrain: Some(p.drivetrain_str()).filter(|d| *d != "?"),
        }
    }
}

/// Unit names for the values in `extras`.
#[derive(Serialize)]
pub struct Units {
    pub speed: &'static str,
    pub temperature: &'static str,
    pub boost: &'static str,
    /// Always `"PS"`: the app has no power unit setting.
    pub power: &'static str,
    /// Always `"Nm"`: the app has no torque unit setting, `packet.torque` is already Nm.
    pub torque: &'static str,
}

impl Units {
    fn of(u: &UserSettings) -> Self {
        Self {
            speed: if u.use_mph { "mph" } else { "km/h" },
            temperature: if u.use_fahrenheit { "°F" } else { "°C" },
            boost: if u.use_bar { "bar" } else { "PSI" },
            power: "PS",
            torque: "Nm",
        }
    }
}

// ---- HUD state ---------------------------------------------------------------------------

/// The built-in HUD's derived state.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hud<'a> {
    /// `"race"` or `"drift"`: what `packet.currentLap` / `bestLap` mean.
    pub mode: &'static str,
    /// Whether the HUD should be on screen now.
    pub visible: bool,
    /// A packet arrived within the last 2 seconds.
    pub connected: bool,
    pub paused: bool,
    /// The Hide HUD hotkey is on.
    pub hidden: bool,
    pub redline_rpm: f32,
    pub shift_rpm: f32,
    /// Seconds behind (positive) or ahead (negative) of the best lap; `null` if unknown.
    pub lap_delta: Option<f32>,
    /// `"street"`, `"sport"` or `"race"` while the auto gearbox is on, else `null`.
    pub gearbox_mode: Option<&'static str>,
    /// Only in drift mode, else `null`.
    pub drift: Option<Drift>,
    pub events: Events,
    /// Notifications still showing, oldest first.
    pub notifications: Vec<Notif<'a>>,
    /// How long a notification shows, seconds.
    pub notification_ttl_seconds: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Drift {
    pub score: f32,
    pub best: f32,
    /// Age of the running gain window; `null` while not drifting or paused.
    pub window_age_seconds: Option<f64>,
    pub interval_seconds: f32,
    /// The most recently closed gain window; `null` before the first.
    pub chip: Option<Chip>,
    /// Seconds since the score last rose; `null` before the first rise.
    pub last_rise_age_seconds: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chip {
    pub gain: f32,
    pub age_seconds: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Events {
    pub place_change: Option<PlaceChange>,
    pub lap_completed_age_seconds: Option<f64>,
    pub gear_changed_age_seconds: Option<f64>,
    /// How long the current pause has lasted; `null` while running.
    pub paused_for_seconds: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceChange {
    /// True = moved up.
    pub gained: bool,
    pub age_seconds: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notif<'a> {
    /// Rising number; a replacement of the same group keeps it.
    pub id: u64,
    pub group: &'static str,
    pub text: &'a str,
    /// `"on"`, `"off"`, `"info"` or `"hint"`.
    pub kind: &'static str,
    /// Seconds since the latest write.
    pub age_seconds: f64,
}

impl<'a> Hud<'a> {
    fn build(s: &'a HudSnapshot, now: f64) -> Self {
        let age = |at: f64| (now - at).max(0.0);
        let drift = (s.mode == HudMode::Drift).then(|| Drift {
            score: s.drift.score,
            best: s.drift.best,
            window_age_seconds: s.drift.window_start.map(age),
            interval_seconds: s.drift.interval,
            chip: s.drift.chip.map(|c| Chip { gain: c.gain, age_seconds: age(c.at) }),
            last_rise_age_seconds: s.drift.last_rise_at.map(age),
        });
        Self {
            mode: match s.mode {
                HudMode::Race => "race",
                HudMode::Drift => "drift",
            },
            visible: s.visible,
            connected: s.connected,
            paused: s.paused,
            hidden: s.hud_hidden,
            redline_rpm: s.redline_rpm,
            shift_rpm: s.shift_rpm,
            lap_delta: s.lap_delta,
            gearbox_mode: s.auto_gear.map(|m| match m {
                DriveMode::Street => "street",
                DriveMode::Sport => "sport",
                DriveMode::Race => "race",
            }),
            drift,
            events: Events {
                place_change: s.events.place_change.map(|c| PlaceChange { gained: c.gained, age_seconds: age(c.at) }),
                lap_completed_age_seconds: s.events.lap_completed_at.map(age),
                gear_changed_age_seconds: s.events.gear_changed_at.map(age),
                paused_for_seconds: s.events.paused_since.map(age),
            },
            notifications: notify::live(&s.notifications, now)
                .into_iter()
                .map(|n| Notif {
                    id: n.id,
                    group: match n.group {
                        NotifGroup::Calibration => "calibration",
                        NotifGroup::Gearbox => "gearbox",
                        NotifGroup::GearboxMode => "gearboxMode",
                        NotifGroup::Backfire => "backfire",
                    },
                    text: &n.text,
                    kind: match n.kind {
                        NotifKind::On => "on",
                        NotifKind::Off => "off",
                        NotifKind::Info => "info",
                        NotifKind::Hint => "hint",
                    },
                    age_seconds: age(n.created),
                })
                .collect(),
            notification_ttl_seconds: notify::TTL_SECS,
        }
    }
}

// ---- navigation --------------------------------------------------------------------------

/// Navigation status, plus where the car is on the route. The route's shape itself is on-request
/// data (`route`, `statics::route_json`), sent once; `route_rev` and `progress` tie every frame to it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Nav<'a> {
    /// A route is being followed (`status == "ok"`).
    pub active: bool,
    pub status: &'static str,
    /// Metres still to drive; `null` without a route.
    pub remaining_meters: Option<f32>,
    pub total_meters: Option<f32>,
    /// Estimated seconds left at assumed speeds; `null` without a route.
    pub eta_seconds: Option<f32>,
    /// A teammate's destination is being followed: their name, else `null`.
    pub shared_by: Option<&'a str>,
    /// The number of the route this frame's `progress` belongs to (`route.rev`); `null` without a route.
    pub route_rev: Option<u64>,
    /// Where the route still to be drawn starts; `null` without a route.
    pub progress: Option<RouteProgress>,
}

#[derive(Serialize)]
pub struct RouteProgress {
    /// The route's point `points[segment]` ...
    pub segment: u32,
    /// ... and how far along towards the next one, 0 to 1.
    pub t: f32,
}

/// The app's guess which race the car is in (`maprender::racesel`); the telemetry has no race id.
#[derive(Serialize)]
pub struct Race {
    /// The route id (`raceLines.items[].id`) of the pick; `null` outside a race and when none fits.
    pub route: Option<u32>,
    /// `true` once the app is sure of it; `false` while it is a guess among routes that share
    /// their first stretch, or when `route` is `null`.
    pub certain: bool,
}

impl<'a> Nav<'a> {
    fn build(v: &'a NavView) -> Self {
        let status = match v.status {
            NavStatus::Idle => "idle",
            NavStatus::WaitingForCar => "waitingForCar",
            NavStatus::Routing => "routing",
            NavStatus::Ok => "ok",
            NavStatus::NoRoadNear(_) => "noRoadNear",
            NavStatus::Unreachable => "unreachable",
            NavStatus::NoRoadData => "noRoadData",
            NavStatus::PausedRace => "pausedRace",
            NavStatus::Arrived => "arrived",
        };
        let has_route = v.line.is_some();
        Self {
            active: v.status == NavStatus::Ok,
            status,
            remaining_meters: has_route.then_some(v.remaining_m),
            total_meters: has_route.then_some(v.total_m),
            eta_seconds: has_route.then_some(v.eta_s),
            shared_by: match v.dest.as_ref().map(|d| &d.source) {
                Some(DestSource::Shared { setter, .. }) => Some(setter.as_str()),
                _ => None,
            },
            route_rev: v.line.as_ref().map(|l| l.rev),
            progress: has_route.then_some(RouteProgress { segment: v.progress.seg, t: v.progress.t }),
        }
    }
}

// ---- co-op -------------------------------------------------------------------------------

/// Teammates. Never ids, join or room codes, or addresses.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coop<'a> {
    pub in_session: bool,
    pub players: Vec<Player<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Player<'a> {
    pub name: &'a str,
    /// Identity colour, hue in degrees 0..360.
    pub hue: f32,
    /// The same colour as CSS `#rrggbb`, as the app's maps draw it.
    pub color: String,
    /// World position, metres.
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Heading, radians (the packet's yaw).
    pub heading: f32,
    /// The teammate's game is paused (their position is then meaningless).
    pub paused: bool,
}

impl<'a> Coop<'a> {
    fn build(c: &'a CoopInput) -> Self {
        Self {
            in_session: c.in_session,
            players: c
                .remotes
                .iter()
                .map(|(info, p)| {
                    let [r, g, b, _] = crate::ui::coop::hue_color(info.hue).to_array();
                    Player {
                        name: &info.name,
                        hue: info.hue,
                        color: format!("#{r:02x}{g:02x}{b:02x}"),
                        x: p.position_x,
                        y: p.position_y,
                        z: p.position_z,
                        heading: p.yaw,
                        paused: p.is_paused(),
                    }
                })
                .collect(),
        }
    }
}

// ---- session stats and the car -----------------------------------------------------------

/// What the app measures over a session (`listeners::session`, the Dashboard's definitions),
/// measured on the listener thread so it is current while the app window is covered. Every
/// maximum is `null` until something was recorded.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Highest speed of this car, in `units.speed`.
    pub max_speed: Option<f32>,
    /// Highest engine power of this car, in PS and in kW.
    pub max_power: Option<f32>,
    pub max_power_kw: Option<f32>,
    /// Highest torque of this car, Nm.
    pub max_torque: Option<f32>,
    /// Highest boost of this car, in `units.boost`.
    pub max_boost: Option<f32>,
    /// Lowest boost of this car, in `units.boost`; negative = vacuum.
    pub min_boost: Option<f32>,
    pub g_force: GForce,
    pub sprint: Sprint,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GForce {
    /// G-force right now, from the packet's acceleration (÷ 9.81).
    pub current: GCurrent,
    /// The strongest combined pull lately; `null` while nothing was recorded.
    pub peak: Option<GPeak>,
    /// Largest absolute value; each `null` until it passed its noise threshold.
    pub max: GMax,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GCurrent {
    /// Positive to the right.
    pub lateral: f32,
    /// Positive forward (accelerating).
    pub longitudinal: f32,
    /// Positive up.
    pub vertical: f32,
}

#[derive(Serialize)]
pub struct GPeak {
    pub lateral: f32,
    pub longitudinal: f32,
}

#[derive(Serialize)]
pub struct GMax {
    pub lateral: Option<f32>,
    pub longitudinal: Option<f32>,
    pub vertical: Option<f32>,
}

/// Sprint split times, seconds; `null` until done. Always measured in km/h.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sprint {
    pub zero_to_hundred: Option<f32>,
    pub hundred_to_two_hundred: Option<f32>,
    pub two_hundred_to_three_hundred: Option<f32>,
    pub three_hundred_to_four_hundred: Option<f32>,
    pub four_hundred_to_five_hundred: Option<f32>,
}

impl Session {
    fn build(s: &HudSnapshot, u: &UserSettings) -> Self {
        let m = &s.session;
        let p = &s.pkt;
        let some = |v: f32| (v > 0.0).then_some(v);
        let g = |v: f32| v / 9.81;
        Self {
            max_speed: some(if u.use_mph { m.max_speed_kmh / 1.609_34 } else { m.max_speed_kmh }),
            max_power: some(m.max_power_ps),
            max_power_kw: some(m.max_power_ps * 0.735_499),
            max_torque: some(m.max_torque_nm),
            max_boost: some(if u.use_bar { m.max_boost_psi * PSI_TO_BAR } else { m.max_boost_psi }),
            min_boost: m.min_boost_psi.map(|v| if u.use_bar { v * PSI_TO_BAR } else { v }),
            g_force: GForce {
                current: GCurrent { lateral: g(p.acceleration_x), longitudinal: g(p.acceleration_z), vertical: g(p.acceleration_y) },
                peak: (m.peak_lateral_g != 0.0 || m.peak_longitudinal_g != 0.0)
                    .then_some(GPeak { lateral: m.peak_lateral_g, longitudinal: m.peak_longitudinal_g }),
                max: GMax { lateral: some(m.max_lateral_g), longitudinal: some(m.max_longitudinal_g), vertical: some(m.max_vertical_g) },
            },
            sprint: Sprint {
                zero_to_hundred: m.sprint[0],
                hundred_to_two_hundred: m.sprint[1],
                two_hundred_to_three_hundred: m.sprint[2],
                three_hundred_to_four_hundred: m.sprint[3],
                four_hundred_to_five_hundred: m.sprint[4],
            },
        }
    }
}

/// The car, resolved off the packet path. Never a file path.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Car<'a> {
    /// The game's id of the car; stays on the last car through menus; `null` before the first.
    pub ordinal: Option<i32>,
    /// Make and model as the game names it, in the user's language; `null` without a game
    /// install or for a car the game's list does not have.
    pub name: Option<&'a str>,
    pub make: Option<&'a str>,
    /// The model alone.
    pub model: Option<&'a str>,
}

impl<'a> Car<'a> {
    fn build(s: &'a HudSnapshot) -> Self {
        match s.car.as_deref() {
            Some(c) => Self { ordinal: Some(c.ordinal), name: c.name.as_deref(), make: c.make.as_deref(), model: c.model.as_deref() },
            None => Self { ordinal: None, name: None, make: None, model: None },
        }
    }
}

// ---- tests -------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coop::PlayerInfo;
    use crate::nav::{Dest, NavLine, NavProgress};
    use crate::overlay::snapshot::{CarInfo, DriftChip, DriftInfo, Notification, PlaceChange as SnapPlace, SessionStats};
    use serde_json::Value;
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use crate::htmltheme::doc_check::{documented_rows, named_paths, paths, DOC};

    fn driving() -> ForzaPacket {
        ForzaPacket {
            is_race_on: 1,
            engine_max_rpm: 8000.0,
            current_engine_rpm: 6100.0,
            yaw: 1.0,
            pitch: 0.02,
            roll: 0.01,
            speed: 30.0,
            power: 147_099.8,
            tire_temp_fl: 212.0,
            tire_temp_fr: 32.0,
            boost: 10.0,
            car_class: 3,
            drivetrain_type: 2,
            lap_number: 0,
            gear: 3,
            ..Default::default()
        }
    }

    fn snap(pkt: ForzaPacket) -> HudSnapshot {
        HudSnapshot { pkt, ..Default::default() }
    }

    fn frame_of(s: &HudSnapshot, settings: UserSettings) -> Value {
        let (nav, coop) = (NavView::default(), CoopInput { in_session: false, remotes: vec![], waypoints: vec![] });
        let f = ThemeFrame::build(&ThemeInputs { snapshot: s, nav: &nav, coop: &coop, settings, race: None, now: 100.0 });
        serde_json::to_value(&f).unwrap()
    }

    fn near(v: &Value, want: f64) {
        let got = v.as_f64().unwrap_or_else(|| panic!("{v} is not a number"));
        assert!((got - want).abs() < 1e-3 * want.abs().max(1.0), "{got} != {want}");
    }

    #[test]
    fn lap_counts_from_one_and_position_zero_is_null() {
        let mut p = driving();
        p.lap_number = 2;
        let f = frame_of(&snap(p.clone()), UserSettings::default());
        assert_eq!(f["extras"]["lap"], 3);
        assert_eq!(f["packet"]["lapNumber"], 2, "the packet stays raw");
        assert_eq!(f["extras"]["position"], Value::Null, "0 = free roam");
        p.race_position = 4;
        assert_eq!(frame_of(&snap(p), UserSettings::default())["extras"]["position"], 4);
    }

    #[test]
    fn speed_units() {
        let s = snap(driving());
        let kmh = frame_of(&s, UserSettings::default());
        near(&kmh["extras"]["speed"], 108.0);
        assert_eq!(kmh["units"]["speed"], "km/h");
        let mph = frame_of(&s, UserSettings { use_mph: true, ..Default::default() });
        near(&mph["extras"]["speed"], 67.1082);
        assert_eq!(mph["units"]["speed"], "mph");
        near(&mph["packet"]["speed"], 30.0);
    }

    #[test]
    fn temperature_units() {
        let s = snap(driving());
        let c = frame_of(&s, UserSettings::default());
        near(&c["extras"]["tireTemp"]["fl"], 100.0);
        near(&c["extras"]["tireTemp"]["fr"], 0.0);
        assert_eq!(c["units"]["temperature"], "°C");
        let f = frame_of(&s, UserSettings { use_fahrenheit: true, ..Default::default() });
        near(&f["extras"]["tireTemp"]["fl"], 212.0);
        assert_eq!(f["units"]["temperature"], "°F");
        near(&f["packet"]["tireTempFl"], 212.0);
    }

    #[test]
    fn boost_and_power_units() {
        let s = snap(driving());
        let bar = frame_of(&s, UserSettings::default());
        near(&bar["extras"]["boost"], 0.689476);
        assert_eq!(bar["units"]["boost"], "bar");
        let psi = frame_of(&s, UserSettings { use_bar: false, ..Default::default() });
        near(&psi["extras"]["boost"], 10.0);
        assert_eq!(psi["units"]["boost"], "PSI");
        // 147 099.8 W = 200 PS = 147.0998 kW, whatever the unit settings.
        near(&bar["extras"]["power"], 200.0);
        near(&bar["extras"]["powerKw"], 147.0998);
        assert_eq!(bar["units"]["power"], "PS");
    }

    #[test]
    fn language_code() {
        let s = snap(driving());
        assert_eq!(frame_of(&s, UserSettings::default())["language"], "en");
        assert_eq!(frame_of(&s, UserSettings { language: Language::German, ..Default::default() })["language"], "de");
    }

    #[test]
    fn max_rpm_zero_in_menus_is_null() {
        let mut p = driving();
        assert_eq!(frame_of(&snap(p.clone()), UserSettings::default())["extras"]["maxRpm"], 8000.0);
        p.engine_max_rpm = 0.0;
        let f = frame_of(&snap(p), UserSettings::default());
        assert_eq!(f["extras"]["maxRpm"], Value::Null);
        assert_eq!(f["packet"]["engineMaxRpm"], 0.0);
    }

    #[test]
    fn gear_and_car_labels() {
        let gear = |g: u8| {
            let mut p = driving();
            p.gear = g;
            frame_of(&snap(p), UserSettings::default())["extras"]["gear"].clone()
        };
        assert_eq!((gear(0), gear(1), gear(10), gear(11)), ("R".into(), "1".into(), "10".into(), "N".into()));
        let f = frame_of(&snap(driving()), UserSettings::default());
        assert_eq!((&f["extras"]["carClass"], &f["extras"]["drivetrain"]), (&Value::from("A"), &Value::from("AWD")));
        let mut p = driving();
        (p.car_class, p.drivetrain_type) = (99, 9);
        let f = frame_of(&snap(p), UserSettings::default());
        assert_eq!((&f["extras"]["carClass"], &f["extras"]["drivetrain"]), (&Value::Null, &Value::Null));
    }

    #[test]
    fn held_gear_never_says_neutral_and_starts_at_1() {
        let held = |gear: u8, held: u8| {
            let mut s = snap(ForzaPacket { gear, ..driving() });
            s.smooth.gear_held = held;
            let e = frame_of(&s, UserSettings::default())["extras"].clone();
            (e["gear"].clone(), e["gearHeld"].clone())
        };
        // Mid-shift: the packet says neutral, the held gear is the one before.
        assert_eq!(held(11, 3), (Value::from("N"), Value::from("3")));
        assert_eq!(held(0, 0), (Value::from("R"), Value::from("R")));
        assert_eq!(held(10, 10), (Value::from("10"), Value::from("10")));
        // A snapshot that never held anything (before the first packet): 1, not "N".
        let f = frame_of(&snap(ForzaPacket { gear: 11, ..driving() }), UserSettings::default());
        assert_eq!((&f["extras"]["gear"], &f["extras"]["gearHeld"]), (&Value::from("N"), &Value::from("1")));
    }

    #[test]
    fn smoothed_rpm_and_forced_induction_pass_through() {
        let mut s = snap(driving());
        let f = frame_of(&s, UserSettings::default());
        assert_eq!(f["extras"]["forcedInduction"], Value::Null, "unknown until a race packet of the car");
        assert_eq!(f["extras"]["rpmSmooth"], 0.0);
        s.smooth.rpm = 6050.5;
        s.session.forced_induction = Some(false);
        let f = frame_of(&s, UserSettings::default());
        near(&f["extras"]["rpmSmooth"], 6050.5);
        assert_eq!(f["extras"]["forcedInduction"], Value::Bool(false));
        s.session.forced_induction = Some(true);
        assert_eq!(frame_of(&s, UserSettings::default())["extras"]["forcedInduction"], Value::Bool(true));
    }

    #[test]
    fn lowest_boost_is_null_then_negative_in_bar_and_psi() {
        let mut s = snap(driving());
        assert_eq!(frame_of(&s, UserSettings::default())["session"]["minBoost"], Value::Null);
        s.session.min_boost_psi = Some(-10.0);
        near(&frame_of(&s, UserSettings::default())["session"]["minBoost"], -10.0 * 0.068_947_6);
        near(&frame_of(&s, UserSettings { use_bar: false, ..Default::default() })["session"]["minBoost"], -10.0);
        // A recorded 0 is a value, not "nothing": unlike the maxima, the minimum has its own state.
        s.session.min_boost_psi = Some(0.0);
        near(&frame_of(&s, UserSettings::default())["session"]["minBoost"], 0.0);
    }

    #[test]
    fn lap_times_in_race_and_scores_in_drift() {
        let mut p = driving();
        (p.current_lap, p.best_lap, p.last_lap) = (42.5, 80.25, 0.0);
        let mut s = snap(p);
        let f = frame_of(&s, UserSettings::default());
        near(&f["extras"]["currentLapTime"], 42.5);
        near(&f["extras"]["bestLapTime"], 80.25);
        assert_eq!(f["extras"]["lastLapTime"], Value::Null, "0 = not applicable");
        assert_eq!(f["hud"]["mode"], "race");
        assert_eq!(f["hud"]["drift"], Value::Null);

        // Drift event: the fields are scores. No lap times; the score is under hud.drift.
        s.mode = HudMode::Drift;
        s.drift = DriftInfo { score: 42.5, best: 80.25, interval: 3.0, ..Default::default() };
        let f = frame_of(&s, UserSettings::default());
        for k in ["currentLapTime", "bestLapTime", "lastLapTime"] {
            assert_eq!(f["extras"][k], Value::Null, "{k}");
        }
        assert_eq!(f["hud"]["mode"], "drift");
        near(&f["hud"]["drift"]["score"], 42.5);
        near(&f["hud"]["drift"]["best"], 80.25);
        assert_eq!(f["hud"]["drift"]["windowAgeSeconds"], Value::Null);
        assert_eq!(f["packet"]["currentLap"], 42.5, "the packet stays raw");
    }

    #[test]
    fn non_finite_floats_serialise_as_null() {
        let mut p = driving();
        p.speed = f32::NAN;
        p.current_engine_rpm = f32::INFINITY;
        p.tire_temp_rl = f32::NEG_INFINITY;
        let mut s = snap(p);
        s.lap_delta = Some(f32::NAN);
        let (nav, coop) = (NavView::default(), CoopInput { in_session: false, remotes: vec![], waypoints: vec![] });
        let f = ThemeFrame::build(&ThemeInputs { snapshot: &s, nav: &nav, coop: &coop, settings: UserSettings::default(), race: None, now: 1.0 });
        // The real wire form (a string), not just the Value.
        let text = serde_json::to_string(&f).expect("NaN must not break serialisation");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["packet"]["speed"], Value::Null);
        assert_eq!(v["packet"]["currentEngineRpm"], Value::Null);
        assert_eq!(v["extras"]["speed"], Value::Null);
        assert_eq!(v["extras"]["tireTemp"]["rl"], Value::Null);
        assert_eq!(v["hud"]["lapDelta"], Value::Null);
        assert!(!text.contains("NaN") && !text.contains("inf"), "{text}");
    }

    #[test]
    fn event_ages_are_relative_to_now() {
        let mut s = snap(driving());
        s.events.lap_completed_at = Some(97.5);
        s.events.gear_changed_at = Some(100.5); // "in the future" clamps to 0
        let f = frame_of(&s, UserSettings::default());
        near(&f["hud"]["events"]["lapCompletedAgeSeconds"], 2.5);
        near(&f["hud"]["events"]["gearChangedAgeSeconds"], 0.0);
        assert_eq!(f["hud"]["events"]["placeChange"], Value::Null);
    }

    #[test]
    fn expired_notifications_are_left_out() {
        let n = |id, created| Notification {
            id,
            group: NotifGroup::Gearbox,
            text: format!("n{id}"),
            kind: NotifKind::On,
            created,
            born: created,
        };
        let mut s = snap(driving());
        s.notifications = vec![n(1, 90.0), n(2, 99.0)];
        let f = frame_of(&s, UserSettings::default());
        let list = f["hud"]["notifications"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], 2);
        near(&list[0]["ageSeconds"], 1.0);
    }

    fn full_session() -> SessionStats {
        SessionStats {
            max_speed_kmh: 216.0,
            max_power_ps: 424.0,
            max_torque_nm: 520.0,
            max_boost_psi: 14.5,
            min_boost_psi: Some(-6.0),
            forced_induction: Some(true),
            max_lateral_g: 1.4,
            max_longitudinal_g: 0.9,
            max_vertical_g: 0.5,
            peak_lateral_g: -1.2,
            peak_longitudinal_g: 0.3,
            sprint: [Some(3.4), Some(5.5), Some(9.0), Some(14.0), Some(21.5)],
        }
    }

    fn car_info() -> Arc<CarInfo> {
        Arc::new(CarInfo { ordinal: 3114, name: Some("Acme Roadster".into()), make: Some("Acme".into()), model: Some("Roadster".into()) })
    }

    #[test]
    fn session_stats_and_the_car_reach_the_frame_in_the_users_units() {
        let mut s = snap(ForzaPacket { acceleration_x: 9.81 * 0.5, acceleration_z: -9.81 * 1.5, acceleration_y: 9.81 * 0.25, ..driving() });
        s.session = full_session();
        s.car = Some(car_info());
        let f = frame_of(&s, UserSettings::default());
        let (se, g) = (&f["session"], &f["session"]["gForce"]);
        near(&se["maxSpeed"], 216.0);
        near(&se["maxPower"], 424.0);
        near(&se["maxPowerKw"], 311.8);
        near(&se["maxTorque"], 520.0);
        near(&se["maxBoost"], 14.5 * 0.068_947_6);
        near(&se["minBoost"], -6.0 * 0.068_947_6);
        assert_eq!(f["extras"]["forcedInduction"], Value::Bool(true));
        near(&g["current"]["lateral"], 0.5);
        near(&g["current"]["longitudinal"], -1.5);
        near(&g["current"]["vertical"], 0.25);
        near(&g["peak"]["lateral"], -1.2);
        near(&g["max"]["longitudinal"], 0.9);
        near(&se["sprint"]["zeroToHundred"], 3.4);
        near(&se["sprint"]["fourHundredToFiveHundred"], 21.5);
        assert_eq!(f["car"]["ordinal"], 3114);
        assert_eq!((&f["car"]["name"], &f["car"]["make"], &f["car"]["model"]), (&Value::from("Acme Roadster"), &Value::from("Acme"), &Value::from("Roadster")));
        // The user's imperial units.
        let f = frame_of(&s, UserSettings { use_mph: true, use_bar: false, ..Default::default() });
        near(&f["session"]["maxSpeed"], 216.0 / 1.609_34);
        near(&f["session"]["maxBoost"], 14.5);
        near(&f["session"]["minBoost"], -6.0);
    }

    #[test]
    fn nothing_recorded_and_no_car_are_null_not_zero() {
        let f = frame_of(&snap(driving()), UserSettings::default());
        let se = &f["session"];
        for k in ["maxSpeed", "maxPower", "maxPowerKw", "maxTorque", "maxBoost", "minBoost"] {
            assert_eq!(se[k], Value::Null, "{k}");
        }
        assert_eq!(se["gForce"]["peak"], Value::Null);
        for k in ["lateral", "longitudinal", "vertical"] {
            assert_eq!(se["gForce"]["max"][k], Value::Null, "{k}");
        }
        assert!(se["sprint"].as_object().unwrap().values().all(Value::is_null));
        assert!(se["gForce"]["current"]["lateral"].is_number(), "the current G always has a value");
        // No car seen yet, and a car without a known name (no game install).
        for k in ["ordinal", "name", "make", "model"] {
            assert_eq!(f["car"][k], Value::Null, "{k}");
        }
        let mut s = snap(driving());
        s.car = Some(Arc::new(CarInfo { ordinal: 77, name: None, make: None, model: None }));
        let f = frame_of(&s, UserSettings::default());
        assert_eq!((&f["car"]["ordinal"], &f["car"]["name"]), (&Value::from(77), &Value::Null));
    }

    /// A frame with every optional part present, to walk its whole shape.
    fn full_frame_json() -> Value {
        let mut s = snap(driving());
        s.mode = HudMode::Drift;
        s.drift = DriftInfo {
            score: 1.0,
            best: 2.0,
            window_start: Some(99.0),
            interval: 3.0,
            chip: Some(DriftChip { gain: 5.0, at: 98.0 }),
            last_rise_at: Some(99.5),
        };
        s.auto_gear = Some(DriveMode::Sport);
        s.session = full_session();
        s.car = Some(car_info());
        s.lap_delta = Some(-0.5);
        s.events.place_change = Some(SnapPlace { at: 99.0, gained: true });
        s.events.lap_completed_at = Some(95.0);
        s.events.gear_changed_at = Some(99.9);
        s.events.paused_since = Some(99.0);
        s.notifications = vec![Notification {
            id: 7,
            group: NotifGroup::Backfire,
            text: "Backfire ON".into(),
            kind: NotifKind::Info,
            created: 99.5,
            born: 99.5,
        }];
        let nav = NavView {
            status: NavStatus::Ok,
            dest: Some(Dest {
                x: 1.0,
                z: 2.0,
                source: DestSource::Shared { setter: "Mate".into(), hue: 10.0 },
                prefs: Default::default(),
            }),
            line: Some(Arc::new(NavLine { rev: 1, pts: vec![[0.0, 0.0], [1.0, 1.0]], y: vec![0.0; 2], seg_kind: vec![0] })),
            progress: NavProgress::default(),
            remaining_m: 500.0,
            total_m: 900.0,
            eta_s: 40.0,
            ..Default::default()
        };
        let coop = CoopInput {
            in_session: true,
            remotes: vec![(PlayerInfo { id: "x".into(), name: "Mate".into(), hue: 200.0 }, driving())],
            waypoints: vec![],
        };
        let f = ThemeFrame::build(&ThemeInputs { snapshot: &s, nav: &nav, coop: &coop, settings: UserSettings::default(), race: Some(RaceGuess { route: Some(9001), certain: true }), now: 100.0 });
        serde_json::to_value(&f).unwrap()
    }

    fn frame_paths() -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        paths(&full_frame_json(), "", &mut out);
        // Array paths themselves (`hud.notifications`) are keys already; the element shape
        // is `hud.notifications[].id` etc. Nothing else to add.
        out
    }

    #[test]
    fn packet_has_all_88_fields() {
        let n = full_frame_json()["packet"].as_object().unwrap().len();
        assert_eq!(n, 88, "the wire packet has 88 fields; PacketJson must mirror ForzaPacket");
    }

    /// Phase B acceptance: a field sent to themes but missing from `docs/themes/data.md`
    /// fails here. Each field needs its own row in a field table (`` | `path` | ... ``); naming
    /// it somewhere in the prose is not enough.
    #[test]
    fn every_field_is_documented() {
        let rows = documented_rows();
        let missing: Vec<String> = frame_paths().into_iter().filter(|p| !rows.contains(p)).collect();
        assert!(missing.is_empty(), "fields without a table row in docs/themes/data.md (first cell `path`): {missing:#?}");
    }

    /// The other direction: a documented path that no longer exists fails too.
    #[test]
    fn documented_paths_exist() {
        let real = frame_paths();
        let roots = ["packet", "extras", "units", "hud", "nav", "race", "coop", "session", "car"];
        let stale: Vec<String> = named_paths(&roots).into_iter().filter(|p| !real.contains(p)).collect();
        assert!(stale.is_empty(), "docs/themes/data.md names fields that are not in the frame: {stale:#?}");
    }

    /// The example object in the doc parses, and names only fields that exist.
    #[test]
    fn doc_example_is_valid() {
        let after = DOC.split("## Example object").nth(1).expect("example section");
        let json = after.split("```json").nth(1).and_then(|b| b.split("```").next()).expect("json block");
        let v: Value = serde_json::from_str(json).expect("the example in docs/themes/data.md is not valid JSON");
        assert_eq!(v["v"], 1);
        let (mut got, real) = (BTreeSet::new(), frame_paths());
        paths(&v, "", &mut got);
        let unknown: Vec<_> = got.difference(&real).collect();
        assert!(unknown.is_empty(), "example names fields that are not in the frame: {unknown:?}");
        assert_eq!(v["packet"].as_object().unwrap().len(), 88);
    }

    #[test]
    fn player_colour_is_css_hex() {
        let v = full_frame_json();
        assert_eq!(v["coop"]["players"][0]["color"], "#6bdafd", "the doc's example uses this value");
    }

    #[test]
    fn top_level_has_version_and_groups() {
        let v = full_frame_json();
        assert_eq!(v["v"], 1);
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["car", "coop", "extras", "hud", "language", "nav", "packet", "race", "session", "time", "units", "v"]);
    }

    #[test]
    fn no_secrets_in_the_frame() {
        let mut s = snap(driving());
        s.notifications.clear();
        s.session = full_session();
        s.car = Some(car_info());
        let nav = NavView::default();
        // The co-op player's id is where a room/join code could ride along in the roster.
        let info = PlayerInfo { id: "JOINCODE-correct-horse-battery".into(), name: "Mate".into(), hue: 120.0 };
        let coop = CoopInput { in_session: true, remotes: vec![(info, driving())], waypoints: vec![(1.0, 2.0, 3.0)] };
        let f = ThemeFrame::build(&ThemeInputs { snapshot: &s, nav: &nav, coop: &coop, settings: UserSettings::default(), race: None, now: 1.0 });
        let text = serde_json::to_string(&f).unwrap();
        assert!(text.contains("Mate"), "the player's name is meant to be there");
        assert!(text.contains("Acme Roadster"), "the car's name is meant to be there");
        for marker in ["JOINCODE", "correct-horse", "/home/", "ws://", "wss://", "http", "127.0.0.1", ".json", "AppData"] {
            assert!(!text.contains(marker), "{marker} leaked into the frame: {text}");
        }
        // Structural: no string value in the frame looks like a path or an address.
        fn walk(v: &Value, bad: &mut Vec<String>) {
            match v {
                Value::String(t) if t.starts_with('/') || t.contains(":\\") || t.contains("://") => bad.push(t.clone()),
                Value::Array(a) => a.iter().for_each(|x| walk(x, bad)),
                Value::Object(m) => m.values().for_each(|x| walk(x, bad)),
                _ => {}
            }
        }
        let mut bad = Vec::new();
        walk(&full_frame_json(), &mut bad);
        assert!(bad.is_empty(), "{bad:?}");
    }
}
