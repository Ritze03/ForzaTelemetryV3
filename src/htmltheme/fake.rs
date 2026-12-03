//! The fake data source of the theme test mode (D2, D16): a looping, **deterministic** script
//! that stands in for the game. Everything here is a pure function of the script time `t`
//! (seconds since the start, `f64`): no randomness, no clock, no I/O, so the same `t` always
//! gives the same output and a screenshot at a fixed time is reproducible.
//!
//! What the script provides:
//! - **packets** ([`packet_at`], [`frame`]): complete `ForzaPacket`s at any time, 60 per second
//!   when fed with [`frame`]; the app's normal pipeline (worker → `HudTracker` → snapshot)
//!   derives mode, events and pause from them exactly as with the game;
//! - what does **not** come from packets, in the exact types the overlay and the theme data
//!   use: [`notifications_at`], [`nav_at`], [`coop_at`];
//! - [`state_at`]: all of it at once for one time (snapshot built by replaying the packets
//!   through the real `HudTracker` and `SessionTracker`), for screenshots, which need no
//!   real-time pipeline;
//! - [`car`]: the fake car, a fixed name that never looks at the game install.
//!
//! **The loop** ([`Scenario::All`], 120 s): free roam 0–30 s, race 30–78 s, drift 78–108 s,
//! pause 108–120 s; then it starts again. Each part can be played alone ([`Scenario`]). Parts
//! start and end with the car standing still, and the whole loop covers a whole number of laps
//! of the fake track, so the car ends where it started: nothing jumps at the wrap. (A part
//! played alone restarts at its own start point, so the car jumps there once per round.)
//!
//! **The track** is a closed curve of about 650 m near the map position `tools/sim.py` uses
//! (world x −8540, z 6738), ellipse-like, driven counter-clockwise. It follows no road. The car
//! speed in a packet is the real speed of the position along it.
//!
//! Why precomputed (`Course`) and not closed formulas: the speed script is hand-drawn
//! (keyframes), the distance is its integral and the part lengths are scaled so the laps close;
//! a table built once on first use does that in a few lines. It is still a pure function of
//! `t` (the table depends on constants only).

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::config::{AppConfig, GearboxMode, OverlayConfig};
use crate::coop::PlayerInfo;
use crate::hud::minimap::CoopInput;
use crate::listeners::hud::{HudTracker, PauseRule, VisFacts};
use crate::listeners::notify::{Event, Notifier};
use crate::listeners::session::SessionTracker;
use crate::gamedata::icons::RaceClass;
use crate::gamedata::poi::{Poi, PoiKind};
use crate::gamedata::racelines::RaceLine;
use crate::listeners::power_capture::PowerCurveSnapshot;
use crate::maprender::cfg::RaceCfg;
use crate::maprender::data::{Chain, MapLayers, PoiLayer, RaceLayer, RoadLayer};
use crate::maprender::racesel::RaceSel;
use crate::nav::{Dest, DestSource, NavLine, NavProgress, NavStatus, NavView};
use crate::overlay::snapshot::{CarInfo, HudSnapshot, Notification};
use crate::packet::ForzaPacket;

// ---- public API ----------------------------------------------------------------------------

/// Packets per second of [`frame`] (the game sends about 60).
pub const FRAME_HZ: u32 = 60;

/// Length of the full loop, seconds.
pub const LOOP_SECS: f64 = 120.0;

/// Which part of the script plays (`--scenario <name>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// All four parts one after another, repeating (the default).
    All,
    /// Driving with acceleration, braking and gear changes; no race (position 0).
    Freeroam,
    /// A three-lap race with a countdown, lap times, and position changes up and down.
    Race,
    /// A drift event: the lap fields carry a drift score that rises in bursts.
    Drift,
    /// The game paused (menu), then a loading screen, then driving again.
    Pause,
}

impl Scenario {
    /// Every scenario, in the order of [`Scenario::NAMES`].
    pub const LIST: [Scenario; 5] =
        [Scenario::All, Scenario::Freeroam, Scenario::Race, Scenario::Drift, Scenario::Pause];

    /// The names `--scenario` accepts (for `--help` and error messages).
    pub const NAMES: [&'static str; 5] = ["all", "freeroam", "race", "drift", "pause"];

    pub fn name(self) -> &'static str {
        match self {
            Scenario::All => "all",
            Scenario::Freeroam => "freeroam",
            Scenario::Race => "race",
            Scenario::Drift => "drift",
            Scenario::Pause => "pause",
        }
    }

    /// Case-insensitive; `None` for an unknown name.
    pub fn from_name(s: &str) -> Option<Scenario> {
        let s = s.trim().to_ascii_lowercase();
        Self::LIST.into_iter().find(|sc| sc.name() == s)
    }

    /// Seconds after which the scenario starts over.
    pub fn len_secs(self) -> f64 {
        match self.part() {
            Some(p) => LEN[p as usize],
            None => LOOP_SECS,
        }
    }

    /// Where this scenario starts inside the full loop, seconds (0 for `All`).
    pub fn start_secs(self) -> f64 {
        self.part().map_or(0.0, |p| START[p as usize])
    }

    fn part(self) -> Option<Part> {
        match self {
            Scenario::All => None,
            Scenario::Freeroam => Some(Part::Freeroam),
            Scenario::Race => Some(Part::Race),
            Scenario::Drift => Some(Part::Drift),
            Scenario::Pause => Some(Part::Pause),
        }
    }
}

/// Packet number `n` of a 60 Hz stream: `packet_at(sc, n / 60)`. Send these in order to feed
/// the app's normal pipeline.
pub fn frame(sc: Scenario, n: u64) -> ForzaPacket {
    packet_at(sc, n as f64 / f64::from(FRAME_HZ))
}

/// The packet at script time `t` (seconds, `t < 0` counts as 0). Complete: every field is
/// set to a plausible value. `timestamp_ms` is `t` in milliseconds (it never folds back, so
/// the HUD's classifier sees a steady clock across rounds); `distance_traveled` and `fuel`
/// follow the driven distance and also never fold.
pub fn packet_at(sc: Scenario, t: f64) -> ForzaPacket {
    let c = course();
    let loc = locate(sc, t);
    let timestamp_ms = (loc.t * 1000.0).round() as u64 as u32;
    let odo = ODO0 + loc.repeats as f64 * loc.period_d + (c.s_at(loc.loop_t) - loc.base_s);
    // Paused game: what the real game sends (see `docs/features/overlay.md`, pause rule).
    if loc.part == Part::Pause && (3.0..10.0).contains(&loc.lt) {
        let mut p = driving_packet(loc.part, 3.0, odo);
        p.timestamp_ms = timestamp_ms;
        if loc.lt >= 8.0 {
            // Loading screen: everything zero (position and rotation 0/0/0).
            return ForzaPacket { timestamp_ms, ..ForzaPacket::default() };
        }
        // Pause menu: engine data gone (max rpm 0), the car stands where it was, rotation kept.
        p.is_race_on = 0;
        p.engine_max_rpm = 0.0;
        p.engine_idle_rpm = 0.0;
        p.current_engine_rpm = 0.0;
        p.speed = 0.0;
        p.power = 0.0;
        p.torque = 0.0;
        p.boost = 0.0;
        p.accel = 0;
        p.brake = 0;
        for f in [&mut p.velocity_x, &mut p.velocity_z, &mut p.acceleration_x, &mut p.acceleration_z, &mut p.angular_velocity_y] {
            *f = 0.0;
        }
        return p;
    }
    ForzaPacket { timestamp_ms, ..driving_packet(loc.part, loc.lt, odo) }
}

/// Fake notifications for script time `t`, as the app's `Notifier` would hold them (it is the
/// real `Notifier`, replayed with the scripted events of the part: real texts, groups and
/// replacement rules). `created` and `born` are in the same time base as the snapshot's other
/// times: pass `clock_offset = hud_clock_now − t` (0 if `t` already is on that clock).
pub fn notifications_at(sc: Scenario, t: f64, clock_offset: f64) -> Vec<Notification> {
    let loc = locate(sc, t);
    let cfg = OverlayConfig { notif_gearbox_mode: true, ..OverlayConfig::default() };
    let mut n = Notifier::default();
    for &(at, ev) in notif_script(loc.part) {
        if at <= loc.lt {
            n.push(&cfg, ev, at);
        }
    }
    let shift = (loc.t - loc.lt) + clock_offset;
    n.items()
        .iter()
        .map(|i| Notification { created: i.created + shift, born: i.born + shift, ..i.clone() })
        .collect()
}

/// Fake navigation for script time `t`: a local route in the first half of free roam (distance
/// counting down, ETA, arrival), then one a teammate set (`dest.source` shared by "Player 2");
/// "paused in a race" during the race; no destination in drift and pause (except "waiting for
/// the car" in the loading screen). Built from public fields only, no private constructor
/// needed.
pub fn nav_at(sc: Scenario, t: f64) -> NavView {
    let loc = locate(sc, t);
    let lt = loc.lt;
    let base = |phase: u64| NavView { rev: 1 + loc.part as u64 * 10 + phase, ..NavView::default() };
    match loc.part {
        Part::Freeroam => match lt {
            lt if lt < 1.0 => NavView { status: NavStatus::Routing, dest: Some(dest(0)), ..base(0) },
            lt if lt < 13.0 => route_view(0, (lt - 1.0) / 12.0, base(1)),
            lt if lt < 15.0 => NavView { status: NavStatus::Arrived, local_cleared_seq: 1, ..base(2) },
            lt if lt < 16.0 => NavView { status: NavStatus::Routing, dest: Some(dest(1)), ..base(3) },
            lt if lt < 28.0 => route_view(1, (lt - 16.0) / 12.0, base(4)),
            _ => NavView { status: NavStatus::Arrived, dest: Some(dest(1)), ..base(5) },
        },
        Part::Race => NavView { status: NavStatus::PausedRace, dest: Some(dest(0)), ..base(0) },
        Part::Drift => base(0),
        Part::Pause if (8.0..10.0).contains(&lt) => {
            NavView { status: NavStatus::WaitingForCar, dest: Some(dest(0)), ..base(1) }
        }
        Part::Pause => base(0),
    }
}

/// Fake co-op teammates for script time `t`: "Player 2", "Player 3" and "Player 4", distinct
/// hues, cruising on the same track as the own car (their motion repeats every
/// [`LOOP_SECS`], whatever the scenario). In the pause part "Player 4" pauses for a while
/// (their packet is all zero), and in free roam a shared waypoint shows with the route a
/// teammate set. Ids are made up (`fake-2`), no codes.
pub fn coop_at(sc: Scenario, t: f64) -> CoopInput {
    let loc = locate(sc, t);
    let paused4 = loc.part == Part::Pause && (4.0..9.0).contains(&loc.lt);
    let remotes = MATES
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let info = PlayerInfo { id: format!("fake-{}", i + 2), name: format!("Player {}", i + 2), hue: m.hue };
            let pkt = if i == 2 && paused4 {
                ForzaPacket { timestamp_ms: (loc.t * 1000.0) as u64 as u32, ..ForzaPacket::default() }
            } else {
                mate_packet(i, loc.t)
            };
            (info, pkt)
        })
        .collect();
    let waypoints = if loc.part == Part::Freeroam && (15.0..28.0).contains(&loc.lt) {
        let d = dest(1);
        vec![(d.x, d.z, 140.0)]
    } else {
        Vec::new()
    };
    CoopInput { in_session: true, remotes, waypoints }
}

/// The fake packets' car.
const FAKE_CAR_ORDINAL: i32 = 1731;

/// The fake car of test mode and screenshots. A fixed name that belongs to no real car and does
/// not look at the game install: the same picture on every machine (the screenshot guarantee).
pub fn car() -> Arc<CarInfo> {
    Arc::new(CarInfo {
        ordinal: FAKE_CAR_ORDINAL,
        name: Some("Example Test Coupe".into()),
        make: Some("Example".into()),
        model: Some("Test Coupe".into()),
    })
}

/// Everything the theme data frame is built from, for one script time.
pub struct FakeState {
    pub snapshot: HudSnapshot,
    pub nav: NavView,
    pub coop: CoopInput,
}

impl FakeState {
    /// The inputs of `ThemeFrame::build`; `now` is the time of this state.
    pub fn inputs(&self, settings: super::data::UserSettings) -> super::data::ThemeInputs<'_> {
        super::data::ThemeInputs {
            snapshot: &self.snapshot,
            nav: &self.nav,
            coop: &self.coop,
            settings,
            race: None,
            now: self.snapshot.built_at,
        }
    }
}

/// The whole state at script time `t`, with no real-time pipeline: the packets from the start
/// of the current round up to `t` (60 per second) run through the real `HudTracker`, so mode,
/// events, lap delta, drift window and pause come out as in the app. `t` is folded into the
/// scenario's round (`t mod len_secs`); the snapshot's own times are on that script clock
/// (`built_at = t`). Cost: one `on_packet` per 1/60 s of `t`, a few milliseconds at most.
pub fn state_at(sc: Scenario, t: f64, overlay: &Arc<OverlayConfig>, app: &AppConfig) -> FakeState {
    let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
    let tf = t % sc.len_secs();
    let mut tracker = HudTracker::new();
    let mut session = SessionTracker::default();
    let rule = PauseRule { experimental: false, houses: &[] };
    let n = (tf * f64::from(FRAME_HZ)).floor() as u64;
    let t0 = Instant::now(); // only differences are used: the stats depend on the script alone
    for i in 0..=n {
        let now = i as f64 / f64::from(FRAME_HZ);
        let pkt = frame(sc, i);
        tracker.on_packet(&pkt, overlay, rule, now);
        session.on_packet(&pkt, t0 + Duration::from_secs_f64(now));
    }
    let facts = VisFacts { enabled: true, ..VisFacts::default() };
    let mut snapshot = tracker.snapshot(facts, overlay, app, 0.0, tf);
    snapshot.notifications = notifications_at(sc, tf, 0.0);
    snapshot.session = session.stats();
    snapshot.car = Some(car());
    FakeState { snapshot, nav: nav_at(sc, tf), coop: coop_at(sc, tf) }
}

// ---- the loop's layout ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Freeroam = 0,
    Race = 1,
    Drift = 2,
    Pause = 3,
}

const LEN: [f64; 4] = [30.0, 48.0, 30.0, 12.0];
const START: [f64; 4] = [0.0, 30.0, 78.0, 108.0];

/// Race: the lights go out and the timer starts here, and the cars brake after the finish.
const RACE_GO: f64 = 3.0;
/// The results hold until here; then the race is over (position 0, lap fields 0).
const RACE_RESULTS_END: f64 = 44.0;
/// Start value of `distance_traveled`.
const ODO0: f64 = 2500.0;

/// Hand-drawn speed scripts, `(local seconds, m/s)`, smoothstep between keys (before the
/// per-part scale that closes the laps). Every part starts and ends at 0.
const FREE_KEYS: &[(f64, f64)] = &[
    (0.0, 0.0), (3.0, 20.0), (6.0, 36.0), (8.0, 24.0), (10.0, 44.0), (14.0, 66.0), (16.0, 40.0),
    (18.0, 12.0), (20.0, 30.0), (24.0, 52.0), (27.0, 40.0), (30.0, 0.0),
];
const RACE_KEYS: &[(f64, f64)] = &[
    (0.0, 0.0), (3.0, 0.0), (7.0, 40.0), (10.0, 52.0), (14.0, 46.0), (17.0, 56.0), (20.0, 60.0),
    (24.0, 50.0), (28.0, 62.0), (32.0, 54.0), (36.0, 58.0), (42.0, 50.0), (46.0, 0.0),
];
const DRIFT_KEYS: &[(f64, f64)] =
    &[(0.0, 0.0), (3.0, 14.0), (6.0, 24.0), (12.0, 18.0), (18.0, 24.0), (22.0, 16.0), (25.0, 12.0), (30.0, 0.0)];
/// Pause part: rolls away, freezes at 3 s (menu 3–8, loading 8–10), resumes and stops.
const PAUSE_KEYS: &[(f64, f64)] = &[(0.0, 0.0), (3.0, 12.0), (10.0, 12.0), (12.0, 0.0)];

/// Drift bursts: `(start, end, points/s at the start, points/s at the end)`, part-local.
const BURSTS: &[(f64, f64, f64, f64)] =
    &[(4.0, 7.0, 300.0, 900.0), (9.0, 11.5, 500.0, 1400.0), (13.5, 18.5, 400.0, 2200.0), (20.0, 21.5, 700.0, 1000.0)];
/// The drift event is over (score back to 0, free roam) from here.
const DRIFT_END: f64 = 25.0;
/// The previous event's high score the fake event starts below.
const DRIFT_PREV_BEST: f64 = 3800.0;

fn keys(k: &[(f64, f64)], t: f64) -> f64 {
    if t <= k[0].0 {
        return k[0].1;
    }
    for w in k.windows(2) {
        if t < w[1].0 {
            let e = smooth((t - w[0].0) / (w[1].0 - w[0].0));
            return w[0].1 + (w[1].1 - w[0].1) * e;
        }
    }
    k[k.len() - 1].1
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn part_keys(p: Part) -> &'static [(f64, f64)] {
    match p {
        Part::Freeroam => FREE_KEYS,
        Part::Race => RACE_KEYS,
        Part::Drift => DRIFT_KEYS,
        Part::Pause => PAUSE_KEYS,
    }
}

/// Where script time `t` is: the part, its local time, the loop time (index into the
/// distance table), and the bookkeeping for the odometer.
struct Loc {
    part: Part,
    /// Seconds into the part.
    lt: f64,
    /// Seconds into the full loop (`START[part] + lt`).
    loop_t: f64,
    /// The script time itself, sanitised (finite, ≥ 0).
    t: f64,
    /// Finished rounds of the scenario.
    repeats: u64,
    /// Distance driven in one round of the scenario, and the table distance at its start.
    period_d: f64,
    base_s: f64,
}

fn locate(sc: Scenario, t: f64) -> Loc {
    let c = course();
    let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
    let period = sc.len_secs();
    let repeats = (t / period).floor();
    let tf = (t - repeats * period).clamp(0.0, period);
    let (part, lt, period_start) = match sc.part() {
        Some(p) => (p, tf, START[p as usize]),
        None => {
            let p = (0..4).rev().find(|&i| tf >= START[i]).unwrap_or(0);
            let part = [Part::Freeroam, Part::Race, Part::Drift, Part::Pause][p];
            (part, tf - START[p], 0.0)
        }
    };
    let (base_s, end_s) = (c.s_at(period_start), c.s_at(period_start + period));
    Loc { part, lt, loop_t: START[part as usize] + lt, t, repeats: repeats as u64, period_d: end_s - base_s, base_s }
}

// ---- the track and the distance table ------------------------------------------------------

const TRACK_CX: f64 = -8540.0;
const TRACK_CZ: f64 = 6738.0;
const TRACK_R: f64 = 100.0;
const ARC_N: usize = 4096;
/// Distance table resolution, steps per second.
const STEPS: f64 = 240.0;

/// The curve at parameter `u` (radians, one turn = a closed lap): world x, z.
fn curve(u: f64) -> (f64, f64) {
    let r = radius(u);
    (TRACK_CX + r * u.cos(), TRACK_CZ + 0.8 * r * u.sin())
}

fn radius(u: f64) -> f64 {
    TRACK_R * (1.0 + 0.16 * (2.0 * u + 0.5).cos() + 0.06 * (3.0 * u + 1.0).sin())
}

/// Heading at `u`, radians as in the packet's yaw: 0 = +z, growing toward +x.
fn heading_u(u: f64) -> f64 {
    let r = radius(u);
    let dr = TRACK_R * (-0.32 * (2.0 * u + 0.5).sin() + 0.18 * (3.0 * u + 1.0).cos());
    let dx = dr * u.cos() - r * u.sin();
    let dz = 0.8 * (dr * u.sin() + r * u.cos());
    dx.atan2(dz)
}

fn wrap_pi(a: f64) -> f64 {
    a.sin().atan2(a.cos())
}

struct Course {
    /// Cumulative curve length at `u = 2π i / ARC_N`.
    arc: Vec<f64>,
    /// One lap, metres.
    lap: f64,
    /// Distance driven at loop time `i / STEPS`.
    cum: Vec<f64>,
    /// Speed scale per part (the closing factors).
    scale: [f64; 4],
    /// Race-local seconds at which laps 1, 2 and 3 end (the third is the finish).
    lap_end: [f64; 3],
}

fn course() -> &'static Course {
    static C: OnceLock<Course> = OnceLock::new();
    C.get_or_init(Course::build)
}

impl Course {
    fn build() -> Course {
        let mut arc = Vec::with_capacity(ARC_N + 1);
        let mut acc = 0.0;
        let mut prev = curve(0.0);
        arc.push(0.0);
        for i in 1..=ARC_N {
            let p = curve(std::f64::consts::TAU * i as f64 / ARC_N as f64);
            acc += (p.0 - prev.0).hypot(p.1 - prev.1);
            arc.push(acc);
            prev = p;
        }
        let lap = acc;

        // Trapezoid integral on the table's grid, so the pieces add up exactly to the table.
        let integral = |f: &dyn Fn(f64) -> f64, t0: f64, t1: f64| -> f64 {
            let n = ((t1 - t0) * STEPS).round() as usize;
            (0..n).map(|i| 0.5 * (f(t0 + i as f64 / STEPS) + f(t0 + (i + 1) as f64 / STEPS)) / STEPS).sum()
        };
        let raw = |p: Part| move |lt: f64| keys(part_keys(p), lt);
        let pause_raw = |lt: f64| if (3.0..10.0).contains(&lt) { 0.0 } else { keys(PAUSE_KEYS, lt) };
        // Race: the three timed laps are exactly 3 laps of track.
        let race_scale = 3.0 * lap / integral(&raw(Part::Race), RACE_GO, 42.0);
        // Free roam closes the loop: the whole loop is a whole number of laps.
        let d_other = race_scale * integral(&raw(Part::Race), 0.0, LEN[1])
            + integral(&raw(Part::Drift), 0.0, LEN[2])
            + integral(&pause_raw, 0.0, LEN[3]);
        let d_free = integral(&raw(Part::Freeroam), 0.0, LEN[0]);
        let laps = ((d_other + d_free) / lap).round().max(1.0);
        let scale = [(laps * lap - d_other) / d_free, race_scale, 1.0, 1.0];

        let n = (LOOP_SECS * STEPS) as usize;
        let speed = |loop_t: f64| -> f64 {
            let p = (0..4).rev().find(|&i| loop_t >= START[i]).unwrap_or(0);
            let (part, lt) = ([Part::Freeroam, Part::Race, Part::Drift, Part::Pause][p], loop_t - START[p]);
            if part == Part::Pause && (3.0..10.0).contains(&lt) {
                0.0
            } else {
                keys(part_keys(part), lt) * scale[p]
            }
        };
        let mut cum = Vec::with_capacity(n + 1);
        cum.push(0.0);
        for i in 0..n {
            let (a, b) = (speed(i as f64 / STEPS), speed((i + 1) as f64 / STEPS));
            cum.push(cum[i] + 0.5 * (a + b) / STEPS);
        }

        let mut c = Course { arc, lap, cum, scale, lap_end: [0.0; 3] };
        let s0 = c.s_at(START[1] + RACE_GO);
        for k in 0..3 {
            c.lap_end[k] = c.time_at(s0 + (k + 1) as f64 * lap) - START[1];
        }
        c
    }

    /// Distance driven at loop time `t` (clamped to the loop).
    fn s_at(&self, t: f64) -> f64 {
        let x = (t * STEPS).clamp(0.0, (self.cum.len() - 1) as f64);
        let i = (x.floor() as usize).min(self.cum.len() - 2);
        self.cum[i] + (self.cum[i + 1] - self.cum[i]) * (x - i as f64)
    }

    /// Loop time at which the distance `s` is first reached.
    fn time_at(&self, s: f64) -> f64 {
        let i = self.cum.partition_point(|&d| d < s).clamp(1, self.cum.len() - 1);
        let (a, b) = (self.cum[i - 1], self.cum[i]);
        let f = if b > a { (s - a) / (b - a) } else { 0.0 };
        (i as f64 - 1.0 + f) / STEPS
    }

    /// Curve parameter at distance `s` along the track (any `s ≥ 0`, laps wrap).
    fn u_at(&self, s: f64) -> f64 {
        let d = s.rem_euclid(self.lap);
        let i = self.arc.partition_point(|&a| a < d).clamp(1, ARC_N);
        let (a, b) = (self.arc[i - 1], self.arc[i]);
        let f = if b > a { (d - a) / (b - a) } else { 0.0 };
        std::f64::consts::TAU * (i as f64 - 1.0 + f) / ARC_N as f64
    }

    fn pos(&self, s: f64) -> (f64, f64) {
        curve(self.u_at(s))
    }

    fn heading(&self, s: f64) -> f64 {
        heading_u(self.u_at(s))
    }
}

// ---- the own car ---------------------------------------------------------------------------

const IDLE_RPM: f64 = 900.0;
const MAX_RPM: f64 = 8200.0;
/// Speed (m/s) at max rpm in gears 1..=6.
const GEAR_TOP: [f64; 6] = [20.0, 32.0, 45.0, 58.0, 72.0, 90.0];

/// The fake driver upshifts at this fraction of a gear's top speed, i.e. at this fraction of
/// `MAX_RPM`. It must lie above the shift cue the HUD derives for this car (93 % of
/// `engine_max_rpm`, `listeners::hud::cue_rpms`), so a theme's shift light (`rpm >= shiftRpm`)
/// comes on shortly before every upshift (the old 92 % stopped 82 rpm short of it).
const UPSHIFT_AT: f64 = 0.95;

fn gear_for(v: f64) -> usize {
    (0..6).find(|&g| v <= UPSHIFT_AT * GEAR_TOP[g]).map_or(6, |g| g + 1)
}

fn rpm_for(v: f64, gear: usize) -> f64 {
    (MAX_RPM * v / GEAR_TOP[gear - 1]).max(IDLE_RPM)
}

/// Drift slip angle (radians, signed) and its intensity (0..1) at part time `lt`: each burst
/// swings the nose out, alternating sides.
fn drift_slip(part: Part, lt: f64) -> (f64, f64) {
    if part != Part::Drift {
        return (0.0, 0.0);
    }
    let (mut signed, mut mag) = (0.0, 0.0f64);
    for (i, b) in BURSTS.iter().enumerate() {
        let e = smooth((lt - (b.0 - 0.2)) / 0.6) - smooth((lt - b.1) / 0.6);
        signed += if i % 2 == 0 { e } else { -e };
        mag = mag.max(e);
    }
    (0.5 * signed, mag)
}

fn drift_score(lt: f64) -> f64 {
    if lt >= DRIFT_END {
        return 0.0;
    }
    BURSTS
        .iter()
        .map(|&(t0, t1, r0, r1)| {
            let d = t1 - t0;
            let tau = (lt - t0).clamp(0.0, d);
            r0 * tau + (r1 - r0) * tau * tau / (2.0 * d)
        })
        .sum()
}

/// Race position as the packet carries it, by race-local time; 0 once the race is over.
fn race_position(lt: f64) -> u8 {
    const POS: &[(f64, u8)] = &[(0.0, 4), (11.0, 3), (19.0, 4), (26.0, 3), (32.0, 2), (37.0, 3), (40.0, 2)];
    if lt >= RACE_RESULTS_END {
        return 0;
    }
    POS.iter().rev().find(|&&(at, _)| lt >= at).map_or(4, |&(_, p)| p)
}

fn drift_position(lt: f64) -> u8 {
    match lt {
        lt if !(4.0..DRIFT_END).contains(&lt) => 0,
        lt if lt < 15.0 => 3,
        lt if lt < 19.0 => 2,
        _ => 1,
    }
}

struct Laps {
    number: u16,
    current: f64,
    last: f64,
    best: f64,
    race_time: f64,
}

fn race_laps(lt: f64) -> Laps {
    let le = &course().lap_end;
    let start = |j: usize| if j == 0 { RACE_GO } else { le[j - 1] };
    let times = [le[0] - start(0), le[1] - start(1), le[2] - start(2)];
    if lt < RACE_GO || lt >= RACE_RESULTS_END {
        return Laps { number: 0, current: 0.0, last: 0.0, best: 0.0, race_time: 0.0 };
    }
    if lt >= le[2] {
        // Results: the finished race's numbers hold.
        let best = times.iter().cloned().fold(f64::MAX, f64::min);
        return Laps { number: 2, current: times[2], last: times[2], best, race_time: le[2] - RACE_GO };
    }
    let j = le[..2].iter().filter(|&&e| lt >= e).count();
    let best = times[..j].iter().cloned().fold(f64::MAX, f64::min);
    Laps {
        number: j as u16,
        current: lt - start(j),
        last: if j > 0 { times[j - 1] } else { 0.0 },
        best: if j > 0 { best } else { 0.0 },
        race_time: lt - RACE_GO,
    }
}

/// Kinematics of the own car at part time `lt` (the driving model; the pause packets are
/// built on top of it).
struct Car {
    s: f64,
    v: f64,
    /// Longitudinal acceleration, m/s².
    a: f64,
    /// Lateral acceleration, m/s², right positive.
    lat: f64,
    yaw: f64,
    yaw_rate: f64,
    slip: f64,
    slip_mag: f64,
    /// Path curvature, 1/m, signed (right positive).
    kappa: f64,
}

impl Car {
    fn at(part: Part, lt: f64) -> Car {
        let c = course();
        let speed = |lt: f64| keys(part_keys(part), lt) * c.scale[part as usize];
        let s_of = |lt: f64| c.s_at(START[part as usize] + lt);
        let s = s_of(lt);
        let v = speed(lt);
        let h = 1.0 / 120.0;
        let a = (speed(lt + h) - speed(lt - h)) / (2.0 * h);
        let kappa = wrap_pi(c.heading(s + 1.0) - c.heading(s - 1.0)) / 2.0;
        let (slip, slip_mag) = drift_slip(part, lt);
        let yaw_at = |lt: f64| wrap_pi(c.heading(s_of(lt)) + drift_slip(part, lt).0);
        let yaw = yaw_at(lt);
        let yaw_rate = wrap_pi(yaw_at(lt + h) - yaw_at(lt - h)) / (2.0 * h);
        Car { s, v, a, lat: v * v * kappa, yaw, yaw_rate, slip, slip_mag, kappa }
    }
}

fn q(x: f64) -> f32 {
    x as f32
}

/// A full driving packet for part time `lt`. Timestamp left 0; the caller sets it.
fn driving_packet(part: Part, lt: f64, odo: f64) -> ForzaPacket {
    let c = course();
    let car = Car::at(part, lt);
    let (x, z) = c.pos(car.s);
    let y = 20.0 + 1.2 * (car.s / 60.0).sin() + 0.8 * (car.s / 23.0).sin();
    let v = car.v;
    let gear = gear_for(v);
    let in_launch = part == Part::Race && (RACE_GO - 1.5..RACE_GO).contains(&lt);
    let rpm = if in_launch {
        // Launch control at the start line: revs build up while the car holds.
        IDLE_RPM + (4500.0 - IDLE_RPM) * smooth((lt - (RACE_GO - 1.5)) / 1.2)
    } else if v < 0.5 {
        IDLE_RPM + 25.0 * (lt * 7.0).sin()
    } else {
        rpm_for(v, gear)
    };
    let r = (rpm / MAX_RPM).min(1.0);
    let thr = if in_launch {
        1.0
    } else if car.a > -0.5 {
        (0.3 + car.a / 5.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let brk = if in_launch { 1.0 } else { (-car.a / 7.0).clamp(0.0, 1.0) };
    // Power curve: rises to its peak at 85 % of max rpm (~390 kW), falls off after it.
    let curve = if r < 0.85 { (std::f64::consts::FRAC_PI_2 * r / 0.85).sin().powf(1.6) } else { 1.0 - 1.5 * (r - 0.85) };
    let power = 390_000.0 * curve.max(0.03) * thr;
    let torque = power / (rpm.max(IDLE_RPM) * std::f64::consts::TAU / 60.0);
    let boost = (-6.0 * r * (1.0 - thr) + 22.0 * r.powf(1.5) * thr).max(-8.0);

    let (slip, mag) = (car.slip, car.slip_mag);
    let lat = car.lat;
    let latn = (lat / 20.0).clamp(-1.0, 1.0);
    let pitchn = (-car.a / 10.0).clamp(-1.0, 1.0);
    let sr_rear = (0.02 * car.a / 3.0 + 0.7 * mag * (lt * 11.0).sin().signum()).clamp(-1.5, 1.5);
    let sr_front = (-0.01 * car.a / 3.0).clamp(-0.2, 0.2);
    let sa_front = lat * 0.012 + 0.8 * slip;
    let sa_rear = lat * 0.012 + 2.0 * slip;
    let comb = |sr: f64, sa: f64| sr.hypot(sa);
    let wheel = |sr: f64| v / 0.34 * (1.0 + sr);
    let bump = |i: f64| 0.04 * (car.s * 0.9 + i * 1.7).sin();
    let susp = |side: f64, front: bool, i: f64| {
        (0.5 + 0.2 * latn * side + if front { 0.15 } else { -0.15 } * pitchn + bump(i)).clamp(0.05, 0.95)
    };
    let (sfl, sfr, srl, srr) = (susp(1.0, true, 0.0), susp(-1.0, true, 1.0), susp(1.0, false, 2.0), susp(-1.0, false, 3.0));
    // Tyre temperatures in °F: the loaded (outside) tyres run hotter, brakes heat the front,
    // power the rear, a drift all of the rear.
    let heat = |side: f64, front: bool| {
        let load = (latn * side).max(0.0) * 45.0;
        let axle = if front { 22.0 * brk } else { 18.0 * thr + 40.0 * mag };
        (150.0 + 35.0 * (v / 70.0).min(1.0) + load + axle).clamp(120.0, 300.0)
    };
    let steer = ((2.7 * car.kappa * 2.0 - 0.8 * slip) / 0.45 * 127.0).clamp(-127.0, 127.0);
    let pitch = 0.012 - 0.03 * (car.a / 10.0).clamp(-1.0, 1.0);
    let roll = 0.002 - 0.05 * latn;

    let (pos_race, laps) = match part {
        Part::Race => (race_position(lt), race_laps(lt)),
        Part::Drift => {
            let score = drift_score(lt);
            let best = if lt < DRIFT_END { score.max(DRIFT_PREV_BEST) } else { 0.0 };
            (drift_position(lt), Laps { number: 0, current: score, last: 0.0, best, race_time: (lt - 2.0).max(0.0).min(DRIFT_END) })
        }
        _ => (0, Laps { number: 0, current: 0.0, last: 0.0, best: 0.0, race_time: 0.0 }),
    };
    let hand_brake = BURSTS.iter().any(|b| part == Part::Drift && (b.0 - 0.2..b.0 + 0.4).contains(&lt));
    let line = if part == Part::Race { (40.0 * (car.s / 37.0).sin()).round() as i8 } else { 0 };

    ForzaPacket {
        is_race_on: 1,
        timestamp_ms: 0,
        engine_max_rpm: q(MAX_RPM),
        engine_idle_rpm: q(IDLE_RPM),
        current_engine_rpm: q(rpm),
        acceleration_x: q(lat),
        acceleration_y: q(0.6 * (car.s / 9.0).sin()),
        acceleration_z: q(car.a),
        velocity_x: q(-v * slip.sin()),
        velocity_y: q(0.1 * (car.s / 9.0).cos()),
        velocity_z: q(v * slip.cos()),
        angular_velocity_x: 0.0,
        angular_velocity_y: q(car.yaw_rate),
        angular_velocity_z: 0.0,
        yaw: q(car.yaw),
        pitch: q(pitch),
        roll: q(roll),
        normalized_suspension_travel_fl: q(sfl),
        normalized_suspension_travel_fr: q(sfr),
        normalized_suspension_travel_rl: q(srl),
        normalized_suspension_travel_rr: q(srr),
        tire_slip_ratio_fl: q(sr_front),
        tire_slip_ratio_fr: q(sr_front),
        tire_slip_ratio_rl: q(sr_rear),
        tire_slip_ratio_rr: q(sr_rear),
        wheel_rotation_speed_fl: q(wheel(sr_front)),
        wheel_rotation_speed_fr: q(wheel(sr_front)),
        wheel_rotation_speed_rl: q(wheel(sr_rear)),
        wheel_rotation_speed_rr: q(wheel(sr_rear)),
        surface_rumble_fl: q(0.05 + 0.1 * (car.s * 0.7).sin().abs()),
        surface_rumble_fr: q(0.05 + 0.1 * (car.s * 0.7 + 1.0).sin().abs()),
        surface_rumble_rl: q(0.05 + 0.1 * (car.s * 0.7 + 2.0).sin().abs()),
        surface_rumble_rr: q(0.05 + 0.1 * (car.s * 0.7 + 3.0).sin().abs()),
        tire_slip_angle_fl: q(sa_front),
        tire_slip_angle_fr: q(sa_front),
        tire_slip_angle_rl: q(sa_rear),
        tire_slip_angle_rr: q(sa_rear),
        tire_combined_slip_fl: q(comb(sr_front, sa_front)),
        tire_combined_slip_fr: q(comb(sr_front, sa_front)),
        tire_combined_slip_rl: q(comb(sr_rear, sa_rear)),
        tire_combined_slip_rr: q(comb(sr_rear, sa_rear)),
        suspension_travel_meters_fl: q(sfl * 0.15),
        suspension_travel_meters_fr: q(sfr * 0.15),
        suspension_travel_meters_rl: q(srl * 0.15),
        suspension_travel_meters_rr: q(srr * 0.15),
        car_ordinal: FAKE_CAR_ORDINAL,
        car_class: 4,
        car_performance_index: 812,
        drivetrain_type: 2,
        num_cylinders: 6,
        car_group: 1,
        position_x: q(x),
        position_y: q(y),
        position_z: q(z),
        speed: q(v),
        power: q(power),
        torque: q(torque),
        tire_temp_fl: q(heat(1.0, true)),
        tire_temp_fr: q(heat(-1.0, true)),
        tire_temp_rl: q(heat(1.0, false)),
        tire_temp_rr: q(heat(-1.0, false)),
        boost: q(boost),
        fuel: q((0.95 - odo * 1e-5).max(0.1)),
        distance_traveled: q(odo),
        best_lap: q(laps.best),
        last_lap: q(laps.last),
        current_lap: q(laps.current),
        current_race_time: q(laps.race_time),
        lap_number: laps.number,
        race_position: pos_race,
        accel: (thr * 255.0).round() as u8,
        brake: (brk * 255.0).round() as u8,
        clutch: 0,
        hand_brake: if hand_brake { 255 } else { 0 },
        gear: gear as u8,
        steer: steer.round() as i8,
        normalized_driving_line: line,
        normalized_ai_brake_difference: 0,
        ..ForzaPacket::default()
    }
}

// ---- notifications -------------------------------------------------------------------------

/// Scripted events per part, `(part-local seconds, event)`.
fn notif_script(part: Part) -> &'static [(f64, Event)] {
    match part {
        Part::Freeroam => &[
            (2.0, Event::GearboxToggle(true)),
            (2.6, Event::Backfire(true)),
            (9.0, Event::GearboxMode(GearboxMode::Sport)),
            (20.0, Event::CalibrationStarted),
            (22.0, Event::ShiftAtRedline),
            (24.4, Event::CalibrationDone(7480.0)),
        ],
        Part::Race => &[(3.5, Event::GearboxMode(GearboxMode::Race)), (18.0, Event::Backfire(false))],
        Part::Drift => &[(5.0, Event::GearboxToggle(false)), (5.6, Event::GearboxMode(GearboxMode::Street))],
        Part::Pause => &[(9.8, Event::Backfire(false))],
    }
}

// ---- navigation ----------------------------------------------------------------------------

/// The polyline of route `kind` (0 local, 1 shared): 24 points, a gently winding line
/// starting on the track.
fn route_pts(kind: u8) -> Vec<[f32; 2]> {
    let (dx, dz) = if kind == 0 { (1.0, 0.35) } else { (-0.8, 0.9) };
    let n = (-dz, dx);
    (0..24)
        .map(|i| {
            let f = i as f64 / 23.0;
            let wob = 35.0 * (f * 7.0).sin();
            [q(TRACK_CX + 1000.0 * dx * f + wob * n.0), q(TRACK_CZ + 1000.0 * dz * f + wob * n.1)]
        })
        .collect()
}

fn route_len(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum()
}

fn dest(kind: u8) -> Dest {
    let p = *route_pts(kind).last().unwrap_or(&[0.0, 0.0]);
    let source = if kind == 0 { DestSource::Local } else { DestSource::Shared { setter: "Player 2".into(), hue: 140.0 } };
    Dest { x: p[0], z: p[1], source, prefs: Default::default() }
}

/// A followed route, `frac` (0..1) of it driven.
fn route_view(kind: u8, frac: f64, base: NavView) -> NavView {
    let pts = route_pts(kind);
    let total = route_len(&pts);
    let frac = frac.clamp(0.0, 1.0) as f32;
    let segs = (pts.len() - 1) as f32;
    let seg = (frac * segs).floor().min(segs - 1.0);
    let remaining = total * (1.0 - frac);
    NavView {
        status: NavStatus::Ok,
        dest: Some(dest(kind)),
        line: Some(Arc::new(NavLine {
            rev: 1 + u64::from(kind),
            y: vec![20.0; pts.len()],
            seg_kind: vec![0; pts.len() - 1],
            pts,
        })),
        progress: NavProgress { seg: seg as u32, t: frac * segs - seg, along_m: total - remaining },
        remaining_m: remaining,
        total_m: total,
        // The nav's own estimate uses assumed road speeds; ~90 km/h is plain enough.
        eta_s: remaining / 25.0,
        ..base
    }
}

// ---- on-request data: the sample map and the sample power curve ----------------------------

/// The route id of the sample race line (the real ones are the game's route numbers, up to a few
/// thousand; this one is made up and the same everywhere).
pub const SAMPLE_RACE_ID: u32 = 9001;

fn rel(dx: f64, dz: f64) -> [f32; 2] {
    [q(TRACK_CX + dx), q(TRACK_CZ + dz)]
}

/// A gently rolling height for the sample roads, metres.
fn sample_y(p: [f32; 2]) -> f32 {
    20.0 + 4.0 * ((f64::from(p[0]) * 0.011).sin() * (f64::from(p[1]) * 0.007).cos()) as f32
}

fn chain(pts: Vec<[f32; 2]>) -> Chain {
    let y = pts.iter().map(|&p| sample_y(p)).collect();
    Chain::new(pts, y)
}

/// The sample map of the test mode when no real map is asked for: a few roads of every type around
/// the fake track, a handful of POIs and one race line (the fake track itself), in world
/// coordinates next to the fake car (x -8540, z 6738), built with the types of the real data so the
/// page gets exactly the shape the real data has (`source` says `"sample"`). The fake routes
/// (`nav_at`) run along two of its roads. Pure and deterministic: the same on every machine.
pub fn sample_map() -> Arc<MapLayers> {
    static M: OnceLock<Arc<MapLayers>> = OnceLock::new();
    M.get_or_init(build_sample_map).clone()
}

fn track_pts(n: usize) -> Vec<[f32; 2]> {
    (0..=n)
        .map(|i| {
            let (x, z) = curve(std::f64::consts::TAU * (i % n) as f64 / n as f64);
            [q(x), q(z)]
        })
        .collect()
}

#[cfg(test)]
pub fn build_sample_map_for_test() -> Arc<MapLayers> {
    build_sample_map()
}

fn build_sample_map() -> Arc<MapLayers> {
    use crate::gamedata::roadtypes::RoadType as T;
    let slot = |t: T| t.index() as usize;
    let mut roads = RoadLayer::default();
    let ring = track_pts(96);
    roads.by_type[slot(T::Road)].push(chain(ring.clone()));
    // A highway straight through, with a tunnel under the middle of it.
    let hw = |from: f64, to: f64| -> Vec<[f32; 2]> {
        (0..=24).map(|i| {
            let x = from + (to - from) * f64::from(i) / 24.0;
            rel(x, -190.0 + 30.0 * (x / 260.0).sin())
        }).collect()
    };
    roads.by_type[slot(T::Highway)].push(chain(hw(-1100.0, -200.0)));
    roads.by_type[slot(T::Tunnel)].push(chain(hw(-200.0, 200.0)));
    roads.by_type[slot(T::Highway)].push(chain(hw(200.0, 1100.0)));
    // A road across the track from north to south, and the two roads the fake routes follow.
    roads.by_type[slot(T::Road)].push(chain((0..=24).map(|i| {
        let z = -620.0 + 1240.0 * f64::from(i) / 24.0;
        rel(60.0 + 25.0 * (z / 190.0).sin(), z)
    }).collect()));
    roads.by_type[slot(T::Road)].push(chain(route_pts(0)));
    roads.by_type[slot(T::Road)].push(chain(route_pts(1)));
    // Dirt, a trail, a cross-country line and a service road.
    roads.by_type[slot(T::Offroad)].push(chain((0..=20).map(|i| {
        let a = (130.0 + 200.0 * f64::from(i) / 20.0).to_radians();
        rel(-160.0 + 260.0 * a.cos(), 210.0 + 260.0 * a.sin())
    }).collect()));
    roads.by_type[slot(T::Trail)].push(chain(vec![rel(150.0, -60.0), rel(210.0, -20.0), rel(250.0, 40.0), rel(330.0, 60.0), rel(380.0, 130.0)]));
    roads.by_type[slot(T::Crosscountry)].push(chain(vec![rel(-120.0, 120.0), rel(-300.0, 330.0), rel(-420.0, 380.0)]));
    roads.by_type[slot(T::Other)].push(chain(vec![rel(-100.0, -90.0), rel(-170.0, -150.0), rel(-250.0, -190.0)]));
    // One jump line, take-off to landing.
    roads.jumps.push([rel(-420.0, -60.0)[0], rel(-420.0, -60.0)[1], 24.0, rel(-350.0, -60.0)[0], rel(-350.0, -60.0)[1], 19.0]);

    let poi = |kind, name: &str, n: u32, p: [f32; 2], gate: Option<[[f32; 2]; 2]>| Poi { kind, x: p[0], z: p[1], y: sample_y(p), name: name.into(), n, gate };
    let pois = PoiLayer::from_items([
        poi(PoiKind::CarMeet, "carmeet_sample", 0, rel(-250.0, 40.0), None),
        poi(PoiKind::FastTravel, "fasttravel_sample", 0, rel(40.0, -170.0), None),
        poi(PoiKind::BarnFind, "barnfind_sample", 0, rel(310.0, 150.0), None),
        poi(PoiKind::House, "house_sample", 0, rel(-90.0, 250.0), None),
        poi(PoiKind::RacePin, "race_pin_sample", SAMPLE_RACE_ID, rel(0.0, 0.0), None),
        poi(PoiKind::SpeedTrap, "speedcamera_sample", 1, rel(520.0, -190.0), Some([rel(510.0, -184.0), rel(530.0, -196.0)])),
        poi(PoiKind::DriftZone, "driftzone_sample", 1, rel(-380.0, 300.0), Some([rel(-390.0, 295.0), rel(-370.0, 305.0)])),
        poi(PoiKind::XpBoard, "xpboard_sample", 1, rel(190.0, 300.0), None),
        poi(PoiKind::Landmark, "landmark_sample", 0, rel(120.0, 480.0), None),
    ]);

    // The race: one lap of the track, counter-clockwise like the fake car, 12 m wide.
    let n = ring.len() - 1;
    let half = (0..=n)
        .map(|i| {
            let u = std::f64::consts::TAU * (i % n) as f64 / n as f64;
            let h = heading_u(u);
            // The left of the heading (yaw 0 = +z, growing toward +x): (-cos, sin).
            [q(-6.0 * h.cos()), q(6.0 * h.sin())]
        })
        .collect();
    let y: Vec<f32> = ring.iter().map(|&p| sample_y(p)).collect();
    let length_m = ring.windows(2).map(|w| f64::from((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))).sum();
    let at = |p: [f32; 2]| [p[0], sample_y(p), p[1]];
    let line = RaceLine {
        route: SAMPLE_RACE_ID,
        circuit: true,
        start: at(ring[0]),
        finish: at(ring[0]),
        bbox: ring.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]),
        pts: ring,
        y,
        half,
        length_m,
        closed: true,
        n_sections: 1,
    };
    let races = RaceLayer::new(vec![line]);
    Arc::new(MapLayers {
        rev: 1,
        roads: Arc::new(roads),
        pois: Arc::new(pois),
        races: Arc::new(races),
        race_class: Arc::new([(SAMPLE_RACE_ID, RaceClass::AsphaltCircuit)].into_iter().collect()),
        ..MapLayers::default()
    })
}

/// The app's guess which race the car is in at script time `t`, as the real selector makes it:
/// the packets of the round up to `t` (60 per second) go through a `RaceSel` over `races`, so the
/// answer depends on the script alone. For `--screenshot`, which has no running overlay.
pub fn race_guess_at(sc: Scenario, t: f64, races: &RaceLayer) -> super::data::RaceGuess {
    let tf = if t.is_finite() { t.max(0.0) % sc.len_secs() } else { 0.0 };
    let cfg = RaceCfg { mode: crate::maprender::cfg::RaceLineMode::Current, ..RaceCfg::default() };
    let mut sel = RaceSel::default();
    for i in 0..=((tf * f64::from(FRAME_HZ)).floor() as u64) {
        let p = frame(sc, i);
        sel.update(races, &cfg, (p.position_x, p.position_z), p.yaw, p.race_position != 0);
    }
    super::data::RaceGuess::of(&sel, races)
}

/// The power curve of the fake car (ordinal 1731): the curve its packets have at full throttle
/// (`driving_packet`: the same formulas), one point per 100 rpm bucket from 1000 to 8100 rpm, in
/// the shape of a recording (`PowerCapture`): `[rpm, PS]`, `[rpm, Nm]`, `[rpm, PSI]`.
pub fn power_curve() -> PowerCurveSnapshot {
    let mut c = PowerCurveSnapshot::default();
    let mut rpm = 1000.0;
    while rpm < MAX_RPM {
        let r = (rpm / MAX_RPM).min(1.0);
        let shape = if r < 0.85 { (std::f64::consts::FRAC_PI_2 * r / 0.85).sin().powf(1.6) } else { 1.0 - 1.5 * (r - 0.85) };
        let watts = 390_000.0 * shape.max(0.03);
        c.power_series.push([rpm, watts / 735.499]);
        c.torque_series.push([rpm, watts / (rpm * std::f64::consts::TAU / 60.0)]);
        c.boost_series.push([rpm, 22.0 * r.powf(1.5)]);
        rpm += 100.0;
    }
    c
}

/// The fake car's id, for `PowerState::ordinal`.
pub fn car_ordinal() -> i32 {
    FAKE_CAR_ORDINAL
}

// ---- co-op teammates -----------------------------------------------------------------------

struct Mate {
    hue: f32,
    /// Laps per 120 s (so the motion repeats exactly), start offset along the track (m), and
    /// lane offset (m, right positive).
    laps: f64,
    ahead: f64,
    lane: f64,
}

const MATES: [Mate; 3] = [
    Mate { hue: 25.0, laps: 4.0, ahead: 40.0, lane: 5.0 },
    Mate { hue: 200.0, laps: 5.0, ahead: -70.0, lane: -6.0 },
    Mate { hue: 300.0, laps: 6.0, ahead: 150.0, lane: 2.0 },
];

fn mate_packet(i: usize, t: f64) -> ForzaPacket {
    let c = course();
    let m = &MATES[i];
    let v = m.laps * c.lap / LOOP_SECS;
    let s = m.ahead + v * (t % LOOP_SECS);
    let heading = c.heading(s);
    let (x, z) = c.pos(s);
    let (rx, rz) = (heading.cos(), -heading.sin());
    let lane = m.lane + 2.0 * (std::f64::consts::TAU * (i as f64 + 2.0) * t / LOOP_SECS).sin();
    let gear = gear_for(v);
    ForzaPacket {
        is_race_on: 1,
        timestamp_ms: (t * 1000.0) as u64 as u32,
        engine_max_rpm: 8000.0,
        engine_idle_rpm: 850.0,
        current_engine_rpm: q(rpm_for(v, gear).min(7500.0)),
        yaw: q(heading),
        pitch: 0.01,
        roll: 0.002,
        velocity_z: q(v),
        car_ordinal: 2000 + i as i32,
        car_class: 3 + i as i32,
        car_performance_index: 700 + 40 * i as i32,
        drivetrain_type: i as i32 % 3,
        num_cylinders: 6,
        position_x: q(x + rx * lane),
        position_y: 20.0,
        position_z: q(z + rz * lane),
        speed: q(v),
        gear: gear as u8,
        ..ForzaPacket::default()
    }
}

// ---- tests ---------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htmltheme::data::{ThemeFrame, UserSettings};
    use crate::overlay::snapshot::HudMode;
    use serde_json::Value;

    const DT: f64 = 1.0 / FRAME_HZ as f64;

    fn cfgs() -> (Arc<OverlayConfig>, AppConfig) {
        (Arc::new(OverlayConfig::default()), AppConfig::default())
    }

    /// Run `secs` seconds of `sc` through the real tracker; the snapshot at every packet.
    fn run(sc: Scenario, secs: f64) -> Vec<HudSnapshot> {
        let (cfg, app) = cfgs();
        let rule = PauseRule { experimental: false, houses: &[] };
        let mut tr = HudTracker::new();
        let facts = VisFacts { enabled: true, ..VisFacts::default() };
        (0..(secs * 60.0) as u64)
            .map(|n| {
                let now = n as f64 * DT;
                tr.on_packet(&frame(sc, n), &cfg, rule, now);
                tr.snapshot(facts, &cfg, &app, 0.0, now)
            })
            .collect()
    }

    #[test]
    fn names_roundtrip_and_unknown_is_none() {
        for (sc, name) in Scenario::LIST.into_iter().zip(Scenario::NAMES) {
            assert_eq!(sc.name(), name);
            assert_eq!(Scenario::from_name(name), Some(sc));
            assert_eq!(Scenario::from_name(&name.to_uppercase()), Some(sc));
        }
        assert_eq!(Scenario::from_name("bogus"), None);
        assert_eq!(Scenario::from_name(""), None);
        let sum: f64 = Scenario::LIST[1..].iter().map(|s| s.len_secs()).sum();
        assert_eq!(sum, LOOP_SECS);
        // Parts sit back to back in the loop.
        let mut at = 0.0;
        for sc in &Scenario::LIST[1..] {
            assert_eq!(sc.start_secs(), at);
            at += sc.len_secs();
        }
    }

    #[test]
    fn the_course_closes_with_sane_scales() {
        let c = course();
        assert!(c.lap > 500.0 && c.lap < 800.0, "lap {}", c.lap);
        assert!((0.6..1.5).contains(&c.scale[0]), "free-roam scale {}", c.scale[0]);
        assert!((0.8..1.25).contains(&c.scale[1]), "race scale {}", c.scale[1]);
        let end = c.s_at(LOOP_SECS);
        assert!(((end / c.lap).round() * c.lap - end).abs() < 1e-6, "loop is {} laps", end / c.lap);
        // Three timed laps, lap 1 (standing start) the slowest, increasing finish times.
        let le = c.lap_end;
        assert!(le[0] > RACE_GO && le[0] < le[1] && le[1] < le[2], "{le:?}");
        assert!((le[2] - 42.0).abs() < 0.05, "finish {}", le[2]);
        let times = [le[0] - RACE_GO, le[1] - le[0], le[2] - le[1]];
        assert!(times.iter().all(|t| (10.0..16.0).contains(t)), "{times:?}");
        assert!(times[0] > times[1] && times[1] != times[2], "lap times must differ: {times:?}");
        // Speeds stay in a believable range everywhere.
        let vmax = (0..(LOOP_SECS * 60.0) as u64).map(|n| packet_at(Scenario::All, n as f64 * DT).speed).fold(0.0, f32::max);
        assert!((50.0..90.0).contains(&vmax), "top speed {vmax} m/s");
    }

    #[test]
    fn same_time_same_packet_byte_for_byte() {
        for sc in Scenario::LIST {
            for i in 0..400 {
                let t = i as f64 * 0.37 + 0.001;
                assert_eq!(packet_at(sc, t).to_bytes(), packet_at(sc, t).to_bytes(), "{sc:?} t={t}");
            }
        }
        // Frames are packets at n/60, and a packet survives the wire format.
        assert_eq!(frame(Scenario::All, 600).to_bytes(), packet_at(Scenario::All, 10.0).to_bytes());
        let b = packet_at(Scenario::Race, 20.0).to_bytes();
        assert_eq!(ForzaPacket::from_bytes(&b).map(|p| p.to_bytes()), Some(b));
        // Bad input never panics.
        for t in [f64::NAN, f64::INFINITY, -5.0, 1e9] {
            let _ = packet_at(Scenario::All, t);
            let _ = nav_at(Scenario::All, t);
            let _ = coop_at(Scenario::All, t);
            let _ = notifications_at(Scenario::All, t, 0.0);
        }
    }

    #[test]
    fn the_loop_has_no_jump_anywhere_including_the_wrap() {
        // 3 rounds of the loop, packet by packet: position never jumps (the loading screen
        // zeroes it by design), time moves 16-17 ms per frame, nothing is NaN.
        let mut prev = frame(Scenario::All, 0);
        let max_step = 90.0 / 60.0 + 0.5;
        for n in 1..(3.0 * LOOP_SECS * 60.0) as u64 {
            let p = frame(Scenario::All, n);
            let dt_ms = p.timestamp_ms.wrapping_sub(prev.timestamp_ms);
            assert!((16..=17).contains(&dt_ms), "frame {n}: timestamp step {dt_ms} ms");
            if !prev.is_paused() && !p.is_paused() {
                let d = f64::from(p.position_x - prev.position_x).hypot(f64::from(p.position_z - prev.position_z));
                assert!(d < max_step, "frame {n} (t={:.3}): position jumped {d} m", n as f64 * DT);
                assert!(p.distance_traveled >= prev.distance_traveled - 0.01, "odometer went back at frame {n}");
                let dyaw = wrap_pi(f64::from(p.yaw - prev.yaw)).abs();
                assert!(dyaw < 0.25, "frame {n}: yaw jumped {dyaw} rad");
            }
            for v in [p.position_x, p.current_engine_rpm, p.speed, p.power, p.torque, p.boost, p.yaw] {
                assert!(v.is_finite(), "frame {n}: non-finite value");
            }
            prev = p;
        }
        // The seam itself: the last frame of a round and the first of the next.
        let (a, b) = (packet_at(Scenario::All, LOOP_SECS - DT), packet_at(Scenario::All, LOOP_SECS));
        assert!(a.speed < 0.1 && b.speed < 0.1, "standing at the seam: {} / {}", a.speed, b.speed);
        assert!((a.position_x - b.position_x).abs() < 0.5 && (a.position_z - b.position_z).abs() < 0.5);
        // The state is the same one round later (apart from the clock and the odometer).
        let (c, d) = (packet_at(Scenario::All, 17.3), packet_at(Scenario::All, 17.3 + LOOP_SECS));
        assert_eq!((c.position_x, c.speed, c.gear, c.yaw), (d.position_x, d.speed, d.gear, d.yaw));
    }

    #[test]
    fn freeroam_drives_through_the_gears_without_a_race() {
        let snaps = run(Scenario::Freeroam, 30.0);
        assert!(snaps.iter().all(|s| s.pkt.race_position == 0 && !s.paused && s.mode == HudMode::Race));
        let gears: std::collections::BTreeSet<u8> = snaps.iter().map(|s| s.pkt.gear).collect();
        assert!(gears.is_superset(&(1..=6).collect()), "gears seen {gears:?}");
        let changes = snaps.windows(2).filter(|w| w[0].pkt.gear != w[1].pkt.gear).count();
        assert!((6..60).contains(&changes), "{changes} gear changes");
        assert!(snaps.last().is_some_and(|s| s.events.gear_changed_at.is_some()));
        let p = |f: &dyn Fn(&ForzaPacket) -> f32| snaps.iter().map(|s| f(&s.pkt)).fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        let (lo, hi) = p(&|p| p.current_engine_rpm);
        assert!(lo >= 890.0 && hi <= 8200.0 && hi > 7000.0, "rpm {lo}..{hi}");
        assert!(snaps.iter().any(|s| s.pkt.brake > 100) && snaps.iter().any(|s| s.pkt.accel > 200));
        assert!(snaps.iter().all(|s| s.pkt.lap_number == 0 && s.pkt.current_lap == 0.0));
    }

    /// The shift light of a theme (`rpm >= hud.shiftRpm`) must be seen working: in every driving
    /// scenario the engine is at or above the shift point shortly before each upshift, and the
    /// HUD's own redline (below it, with the defaults) is crossed on the way.
    #[test]
    fn the_engine_crosses_the_shift_point_just_before_every_upshift() {
        for sc in [Scenario::Freeroam, Scenario::Race, Scenario::Drift] {
            let snaps = run(sc, sc.len_secs());
            let (mut upshifts, mut lit) = (0, 0);
            for (i, w) in snaps.windows(2).enumerate() {
                if w[1].pkt.gear > w[0].pkt.gear && w[0].pkt.gear >= 1 {
                    upshifts += 1;
                    let from = i.saturating_sub(36); // the 0.6 s before
                    if snaps[from..=i].iter().any(|s| s.shift_rpm > 0.0 && s.pkt.current_engine_rpm >= s.shift_rpm) {
                        lit += 1;
                    }
                }
            }
            assert!(upshifts >= 1, "{}: no upshift at all", sc.name());
            assert_eq!(lit, upshifts, "{}: the shift point was not reached before every upshift", sc.name());
            assert!(snaps.iter().any(|s| s.redline_rpm > 0.0 && s.pkt.current_engine_rpm >= s.redline_rpm));
        }
    }

    #[test]
    fn race_laps_are_consistent_and_events_fire() {
        let snaps = run(Scenario::Race, 48.0);
        // Lap-completed events: two (lap 1 and 2 end; the finish ends the race instead).
        let mut laps_done = Vec::new();
        let mut gained = (false, false);
        let mut last = (None, None);
        for s in &snaps {
            if s.events.lap_completed_at != last.0 {
                laps_done.push((s.built_at, s.pkt.last_lap, s.pkt.best_lap, s.pkt.lap_number));
                last.0 = s.events.lap_completed_at;
            }
            if s.events.place_change != last.1 {
                if let Some(pc) = s.events.place_change {
                    if pc.gained {
                        gained.0 = true;
                    } else {
                        gained.1 = true;
                    }
                }
                last.1 = s.events.place_change;
            }
        }
        assert_eq!(laps_done.len(), 2, "{laps_done:?}");
        assert_eq!(laps_done.iter().map(|l| l.3).collect::<Vec<_>>(), [1, 2]);
        assert!(gained.0 && gained.1, "place changes must go up and down: {gained:?}");
        // Lap times consistent: the finished lap's time is `last_lap`, equal to the timer
        // just before the wrap; best is the minimum so far; the timer restarts near 0.
        let le = course().lap_end;
        for (i, &(at, last_lap, best, _)) in laps_done.iter().enumerate() {
            let want = if i == 0 { le[0] - RACE_GO } else { le[1] - le[0] };
            assert!((f64::from(last_lap) - want).abs() < 1e-3, "lap {i}: last {last_lap} vs {want}");
            assert!(best > 0.0 && best <= last_lap + 1e-6);
            let before = &snaps[((at * 60.0).round() as usize).saturating_sub(2)].pkt;
            assert!((f64::from(before.current_lap) - want).abs() < 0.05, "timer before the wrap {} vs {want}", before.current_lap);
        }
        let p = |t: f64| snaps[(t * 60.0) as usize].clone();
        // Countdown: standing at the line, timer 0, a position on the grid, mode still Race.
        let s = p(1.0);
        assert!(s.pkt.speed < 0.1 && s.pkt.current_lap == 0.0 && s.pkt.race_position == 4);
        // Mid-race: timer rises at 1 s/s, lap number advances, delta known from lap 2 on.
        assert_eq!(p(20.0).pkt.lap_number, 1);
        assert!(p(20.0).lap_delta.is_some() && p(5.0).lap_delta.is_none());
        assert!(snaps.iter().all(|s| s.mode == HudMode::Race));
        // Race over: results hold, then free roam (position 0, laps back to 0).
        assert_eq!(p(43.0).pkt.race_position, 2);
        assert_eq!((p(46.0).pkt.race_position, p(46.0).pkt.current_lap, p(46.0).pkt.lap_number), (0, 0.0, 0));
        // The current lap time is the packet's, and it is the one the theme gets.
        let j = frame_json(&p(20.0));
        assert!(j["extras"]["currentLapTime"].is_number() && j["extras"]["lap"] == 2);
    }

    /// The theme frame of a bare snapshot (no navigation, no co-op), as JSON.
    fn frame_json(s: &HudSnapshot) -> serde_json::Value {
        let (nav, coop) = (NavView::default(), CoopInput { in_session: false, remotes: vec![], waypoints: vec![] });
        let inputs = crate::htmltheme::data::ThemeInputs { snapshot: s, nav: &nav, coop: &coop, settings: UserSettings::default(), race: None, now: s.built_at };
        serde_json::to_value(ThemeFrame::build(&inputs)).unwrap()
    }

    #[test]
    fn drift_is_detected_and_the_score_rises_in_bursts() {
        let snaps = run(Scenario::Drift, 30.0);
        let first = snaps.iter().position(|s| s.mode == HudMode::Drift).expect("drift mode never detected");
        let t_first = snaps[first].built_at;
        assert!((4.0..8.0).contains(&t_first), "drift detected at {t_first}");
        assert!(snaps[..first].iter().all(|s| s.mode == HudMode::Race));
        // From detection to the event's end the score never falls and rises in bursts: flat
        // stretches in between, and well past the previous best.
        let scores: Vec<f32> = snaps.iter().filter(|s| s.built_at >= t_first && s.built_at < DRIFT_END).map(|s| s.drift.score).collect();
        assert!(scores.windows(2).all(|w| w[1] >= w[0]), "score fell");
        assert!(scores.last().copied().unwrap_or(0.0) > 5000.0);
        let flat = scores.windows(2).filter(|w| w[1] == w[0]).count();
        let rising = scores.windows(2).filter(|w| w[1] > w[0]).count();
        assert!(flat > 100 && rising > 100, "flat {flat}, rising {rising}");
        // Drift chip (gain window) closed at least once, last rise recorded, best >= score.
        let end = &snaps[(DRIFT_END * 60.0) as usize - 2];
        assert!(end.drift.chip.is_some_and(|c| c.gain > 0.0) && end.drift.last_rise_at.is_some());
        assert!(end.drift.best >= end.drift.score && end.drift.best > 5000.0);
        // The position (the event's standing) changes in the drift.
        assert!(snaps.iter().any(|s| s.events.place_change.is_some_and(|c| c.gained)));
        // After the event: score back to 0, the drift counter has nothing to show.
        let after = &snaps[(DRIFT_END * 60.0) as usize + 30];
        assert_eq!((after.drift.score, after.drift.best, after.pkt.race_position), (0.0, 0.0, 0));
        // The car really slides: yaw differs from the direction of travel during a burst.
        let mid = &snaps[(16.0 * 60.0) as usize].pkt;
        assert!(mid.velocity_x.abs() > 2.0 && mid.hand_brake == 0, "vx {}", mid.velocity_x);
        assert!(snaps.iter().any(|s| s.pkt.hand_brake == 255));
    }

    #[test]
    fn pause_hides_the_hud_and_resumes() {
        let snaps = run(Scenario::Pause, 12.0);
        let at = |t: f64| &snaps[(t * 60.0) as usize];
        // Driving at first: visible, not paused.
        assert!(at(1.0).visible && !at(1.0).paused && at(1.0).connected);
        // Pause menu: paused at once, hidden after 0.3 s, engine data gone, car frozen.
        assert!(at(3.1).paused && at(3.1).visible, "not hidden within 300 ms");
        assert!(at(3.5).paused && !at(3.5).visible);
        assert_eq!((at(5.0).pkt.is_race_on, at(5.0).pkt.engine_max_rpm), (0, 0.0));
        assert_eq!((at(3.5).pkt.position_x, at(3.5).pkt.position_z), (at(7.5).pkt.position_x, at(7.5).pkt.position_z));
        assert!(at(5.0).pkt.yaw != 0.0 && at(5.0).pkt.position_x != 0.0, "the pause menu keeps position and rotation");
        // Loading screen: all zero, as the real game sends it.
        let l = &at(9.0).pkt;
        assert!(l.is_paused() && l.is_race_on == 0 && l.engine_max_rpm == 0.0 && at(9.0).paused && !at(9.0).visible);
        // Back to driving: shown on the first packet, the car moves on from where it stood.
        assert!(at(10.5).visible && !at(10.5).paused && at(10.5).pkt.speed > 5.0);
        let (a, b) = (&at(2.99).pkt, &at(10.0).pkt);
        let d = f64::from(a.position_x - b.position_x).hypot(f64::from(a.position_z - b.position_z));
        assert!(d < 1.0, "resumed {d} m away from where it paused");
        // The pause events feed the theme: `paused_since` set while paused, cleared after.
        assert!(at(5.0).events.paused_since.is_some() && at(10.5).events.paused_since.is_none());
    }

    #[test]
    fn the_whole_loop_goes_through_every_derivation_in_order() {
        let snaps = run(Scenario::All, LOOP_SECS);
        let mode_at = |t: f64| snaps[(t * 60.0) as usize].mode;
        assert_eq!(mode_at(20.0), HudMode::Race); // free roam
        assert_eq!(mode_at(60.0), HudMode::Race); // race
        assert_eq!(mode_at(100.0), HudMode::Drift); // drift
        assert!(snaps[(112.0 * 60.0) as usize].paused);
        // The race's events are all there once more in the loop.
        assert!(snaps.iter().filter(|s| s.built_at > 30.0 && s.built_at < 78.0).any(|s| s.events.lap_completed_at.is_some()));
        // A second round: the drift mode holds into free roam (no timer yet), then the
        // race timer brings Race back, as the classifier does with the real game.
        let snaps = run(Scenario::All, 2.0 * LOOP_SECS);
        let m = |t: f64| snaps[(t * 60.0) as usize].mode;
        assert_eq!(m(LOOP_SECS + 20.0), HudMode::Drift);
        assert_eq!(m(LOOP_SECS + 60.0), HudMode::Race);
    }

    #[test]
    fn notifications_nav_and_coop_follow_the_script() {
        // Notifications: real Notifier texts, stacking and replacing, with ids and timing.
        let n = notifications_at(Scenario::Freeroam, 3.0, 0.0);
        assert_eq!(n.len(), 2, "{n:?}");
        assert!(n[0].id < n[1].id && n.iter().all(|x| x.created <= 3.0 && !x.text.is_empty()));
        let calib = |t: f64| -> Vec<Notification> {
            notifications_at(Scenario::Freeroam, t, 0.0).into_iter().filter(|x| x.group == crate::overlay::snapshot::NotifGroup::Calibration).collect()
        };
        let (a, b) = (calib(20.5), calib(24.8));
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_eq!(a[0].id, b[0].id, "same group rewrites the same pill");
        assert_ne!(a[0].text, b[0].text);
        // The clock offset moves the times.
        let s = notifications_at(Scenario::Freeroam, 3.0, 100.0);
        assert!((s[0].created - (n[0].created + 100.0)).abs() < 1e-9);
        // Later rounds repeat the same pills, shifted by a whole round.
        let later = notifications_at(Scenario::Freeroam, 3.0 + 30.0, 0.0);
        assert_eq!(later.len(), 2);
        assert!((later[0].created - (n[0].created + 30.0)).abs() < 1e-9);
        // Every part shows at least one pill at some point.
        for sc in &Scenario::LIST[1..] {
            let any = (0..(sc.len_secs() * 4.0) as u32).any(|i| {
                let t = f64::from(i) / 4.0;
                notifications_at(*sc, t, 0.0).iter().any(|n| crate::hud::notify::is_live(n, t))
            });
            assert!(any, "{sc:?} has no notification");
        }

        // Navigation: counting down in free roam, hidden in the race.
        let (v1, v2) = (nav_at(Scenario::Freeroam, 4.0), nav_at(Scenario::Freeroam, 8.0));
        assert_eq!((v1.status, v2.status), (NavStatus::Ok, NavStatus::Ok));
        assert!(v1.remaining_m > v2.remaining_m && v2.remaining_m > 0.0 && v1.total_m > 500.0 && v2.eta_s > 0.0);
        assert!(v1.line.is_some() && matches!(v1.dest.as_ref().map(|d| &d.source), Some(DestSource::Local)));
        assert_eq!(nav_at(Scenario::Freeroam, 14.0).status, NavStatus::Arrived);
        let shared = nav_at(Scenario::Freeroam, 20.0);
        assert!(matches!(shared.dest.as_ref().map(|d| &d.source), Some(DestSource::Shared { setter, .. }) if setter == "Player 2"));
        assert_eq!(nav_at(Scenario::Race, 10.0).status, NavStatus::PausedRace);
        assert_eq!(nav_at(Scenario::Drift, 10.0).status, NavStatus::Idle);
        assert_eq!(nav_at(Scenario::Pause, 9.0).status, NavStatus::WaitingForCar);
        let v = nav_at(Scenario::Freeroam, 6.0);
        assert_eq!(v, nav_at(Scenario::Freeroam, 6.0));

        // Co-op: three teammates with distinct hues near the own car; one pauses in the pause.
        let c = coop_at(Scenario::Freeroam, 10.0);
        assert!(c.in_session && c.remotes.len() == 3);
        let hues: std::collections::BTreeSet<u32> = c.remotes.iter().map(|(i, _)| i.hue as u32).collect();
        assert_eq!(hues.len(), 3);
        let me = packet_at(Scenario::Freeroam, 10.0);
        for (info, p) in &c.remotes {
            assert!(info.name.starts_with("Player ") && info.id.starts_with("fake-"));
            let d = f64::from(p.position_x - me.position_x).hypot(f64::from(p.position_z - me.position_z));
            assert!(d < 600.0 && !p.is_paused() && p.speed > 5.0, "{} is {d} m away", info.name);
        }
        assert!(coop_at(Scenario::Pause, 6.0).remotes[2].1.is_paused());
        assert!(!coop_at(Scenario::Pause, 6.0).remotes[0].1.is_paused());
        assert!(!coop_at(Scenario::Freeroam, 20.0).waypoints.is_empty() && coop_at(Scenario::Race, 20.0).waypoints.is_empty());
        // The mates' motion repeats exactly every loop and never jumps at a seam.
        let (a, b) = (mate_packet(1, 33.3), mate_packet(1, 33.3 + LOOP_SECS));
        assert_eq!((a.position_x, a.position_z, a.yaw), (b.position_x, b.position_z, b.yaw));
        let (a, b) = (mate_packet(2, LOOP_SECS - 0.01), mate_packet(2, LOOP_SECS + 0.01));
        assert!(f64::from(a.position_x - b.position_x).hypot(f64::from(a.position_z - b.position_z)) < 2.0);
    }

    #[test]
    fn session_stats_and_the_car_come_out_of_the_replay_deterministically() {
        let (cfg, app) = cfgs();
        let j = |sc, t| serde_json::to_value(ThemeFrame::build(&state_at(sc, t, &cfg, &app).inputs(UserSettings::default()))).unwrap();
        // Before the car moves nothing is recorded and no 0→100 run is done.
        let start = j(Scenario::Freeroam, 0.0);
        assert!(start["session"]["maxSpeed"].is_null() && start["session"]["sprint"]["zeroToHundred"].is_null());
        // Ten seconds of free roam: standstill → 100 km/h is one finished run (the script reaches
        // 27.8 m/s in about 4.5 s), and every maximum has a plausible value.
        let free = j(Scenario::Freeroam, 10.0);
        let se = &free["session"];
        let run = se["sprint"]["zeroToHundred"].as_f64().expect("a completed 0-100 run");
        assert!((2.0..8.0).contains(&run), "0-100 in {run} s");
        assert!(se["sprint"]["hundredToTwoHundred"].is_null(), "the script never reaches 200 km/h");
        let top = se["maxSpeed"].as_f64().unwrap();
        assert!(top >= 100.0, "max speed {top}");
        assert!(se["maxPower"].as_f64().unwrap() > 50.0 && se["maxTorque"].as_f64().unwrap() > 50.0, "{se}");
        assert!(se["gForce"]["max"]["lateral"].is_number() || se["gForce"]["max"]["longitudinal"].is_number(), "{se}");
        // The fake car is turbocharged and goes into vacuum off throttle: both new values are plausible.
        assert!(se["minBoost"].as_f64().unwrap() < 0.0 && se["maxBoost"].as_f64().unwrap() > 0.0, "{se}");
        assert_eq!(free["extras"]["forcedInduction"], Value::Bool(true));
        assert_eq!(free["extras"]["gearHeld"], free["extras"]["gear"], "the fake car never shows neutral");
        let (raw, smooth) = (free["packet"]["currentEngineRpm"].as_f64().unwrap(), free["extras"]["rpmSmooth"].as_f64().unwrap());
        assert!(smooth > 0.0 && (raw - smooth).abs() < 0.2 * raw, "raw {raw}, smoothed {smooth}");
        // Later in the loop the maximum is at least what it was (same car, no reset).
        assert!(j(Scenario::Freeroam, 20.0)["session"]["maxSpeed"].as_f64().unwrap() >= top);
        // The fake car does not depend on the game install; its name is fixed.
        let car = &free["car"];
        assert_eq!((&car["ordinal"], &car["name"], &car["make"]), (&Value::from(1731), &Value::from("Example Test Coupe"), &Value::from("Example")));
        assert_eq!(free["car"]["ordinal"], free["packet"]["carOrdinal"], "the car belongs to the fake packets");
        // Same time, same values (the screenshot guarantee), whatever the wall clock does.
        assert_eq!(j(Scenario::All, 50.0), j(Scenario::All, 50.0));
    }

    #[test]
    fn the_real_session_tracker_fed_the_fake_loop_agrees_with_state_at() {
        // The test-mode pipeline (worker → SessionTracker) sees the same packets as state_at.
        let (cfg, app) = cfgs();
        let mut tr = SessionTracker::default();
        let t0 = Instant::now();
        for i in 0..=(25.0 * 60.0) as u64 {
            tr.on_packet(&frame(Scenario::All, i), t0 + Duration::from_secs_f64(i as f64 / 60.0));
        }
        assert_eq!(tr.stats(), state_at(Scenario::All, 25.0, &cfg, &app).snapshot.session);
        assert!(tr.stats().sprint[0].is_some() && tr.stats().max_speed_kmh > 100.0);
    }

    #[test]
    fn the_theme_frame_builds_and_serialises_across_the_whole_loop() {
        let (cfg, app) = cfgs();
        let settings = UserSettings::default();
        let mut times = 0;
        for sc in Scenario::LIST {
            let len = sc.len_secs();
            let step = if sc == Scenario::All { 3.7 } else { 2.3 };
            let mut t = 0.0;
            while t < len * 1.05 {
                let st = state_at(sc, t, &cfg, &app);
                let frame = ThemeFrame::build(&st.inputs(settings));
                let json = serde_json::to_string(&frame).unwrap_or_else(|e| panic!("{sc:?} t={t}: {e}"));
                assert!(json.contains("\"packet\"") && json.contains("\"coop\""));
                times += 1;
                t += step;
            }
        }
        assert!(times > 60);
        // The values a theme author sees at known times.
        let j = |sc, t| serde_json::to_value(ThemeFrame::build(&state_at(sc, t, &cfg, &app).inputs(settings))).unwrap();
        let free = j(Scenario::Freeroam, 3.0);
        assert!(free["extras"]["position"].is_null() && free["nav"]["active"] == true && free["hud"]["visible"] == true);
        assert_eq!(free["coop"]["players"].as_array().map(Vec::len), Some(3));
        assert!(free["hud"]["notifications"].as_array().is_some_and(|n| !n.is_empty()));
        let race = j(Scenario::Race, 25.0);
        assert!(race["extras"]["position"].is_number() && race["hud"]["mode"] == "race" && race["nav"]["status"] == "pausedRace");
        let drift = j(Scenario::Drift, 16.0);
        assert!(drift["hud"]["mode"] == "drift" && drift["hud"]["drift"]["score"].as_f64().unwrap_or(0.0) > 1000.0);
        assert!(drift["extras"]["currentLapTime"].is_null());
        let pause = j(Scenario::Pause, 5.0);
        assert!(pause["hud"]["paused"] == true && pause["hud"]["visible"] == false && pause["extras"]["maxRpm"].is_null());
        // Same time, same frame (the screenshot guarantee), time folded into the round.
        assert_eq!(j(Scenario::All, 77.3), j(Scenario::All, 77.3));
        assert_eq!(j(Scenario::Pause, 5.0)["packet"]["positionX"], j(Scenario::Pause, 17.0)["packet"]["positionX"]);
    }
}
