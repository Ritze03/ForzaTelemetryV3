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
//! of the course (the closed path below), so the car ends where it started: nothing jumps at the
//! wrap. (A part played alone restarts at its own start point, so the car jumps there once per
//! round.)
//!
//! **The course** is a closed path of about 3.8 km on a road, and the car's position, heading
//! (tangent of the road), height and the speed in a packet (the real speed of the position along
//! it) all come from it. Which path depends on `--real-map`, decided once for the whole run
//! (`testmode::real_map`): without it the **sample loop** (an oval of 1.7 x 0.7 km at world x
//! −8540, z 6738 with a highway, a tunnel, dirt and plain road, drawn by [`sample_map`] exactly
//! under the car); with it a **loop through the real road network** (three fixed places joined
//! by the app's router), and with no game data the sample for everything. *Why the old 650 m
//! track was wrong:* it lay west of the island (the real roads span x −8052..6717), so on the
//! real map it was in the sea, and on the sample map it was a ring driven six times a loop.
//!
//! Why precomputed (`Course`) and not closed formulas: the speed script is hand-drawn
//! (keyframes), the distance is its integral and the free-roam speed is scaled so the loop closes
//! on the path; a table built once on first use does that in a few lines. It is still a pure
//! function of `t` (the table depends on constants and the chosen path only).

use std::sync::atomic::{AtomicBool, Ordering};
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
            lt if lt < 13.0 => route_view(0, lt, base(1)),
            lt if lt < 15.0 => NavView { status: NavStatus::Arrived, local_cleared_seq: 1, ..base(2) },
            lt if lt < 16.0 => NavView { status: NavStatus::Routing, dest: Some(dest(1)), ..base(3) },
            lt if lt < 28.0 => route_view(1, lt, base(4)),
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

// ---- the course: a closed path on the map and the distance table ---------------------------

/// Where the sample map is: the sample loop's centre. (It lies west of the real island, so no
/// real road is near it: the sample must never be shown with the real map.)
const TRACK_CX: f64 = -8540.0;
const TRACK_CZ: f64 = 6738.0;
/// Distance table resolution, steps per second.
const STEPS: f64 = 240.0;

/// A closed path the fake car drives along, 1-2 m between points (`pts[last] == pts[0]`), with
/// the height and the road type (`RoadType::index`) of the piece that starts at each point.
/// *Why a table of points and not a formula:* the sample loop is a formula, the real one is a
/// routed polyline, and everything below (speed integral, heading, odometer) only needs "position
/// at distance `s`" for either.
struct Path {
    pts: Vec<[f64; 2]>,
    y: Vec<f64>,
    kind: Vec<u8>,
    /// Cumulative length at each point.
    cum: Vec<f64>,
}

impl Path {
    fn new(pts: Vec<[f64; 2]>, y: Vec<f64>, kind: Vec<u8>) -> Path {
        let mut cum = Vec::with_capacity(pts.len());
        let mut acc = 0.0;
        for (i, p) in pts.iter().enumerate() {
            if i > 0 {
                acc += (p[0] - pts[i - 1][0]).hypot(p[1] - pts[i - 1][1]);
            }
            cum.push(acc);
        }
        Path { pts, y, kind, cum }
    }

    /// One lap, metres.
    fn len(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// The segment at distance `s` (any `s`, laps wrap) and the fraction along it.
    fn at(&self, s: f64) -> (usize, f64) {
        let d = s.rem_euclid(self.len());
        let i = self.cum.partition_point(|&a| a < d).clamp(1, self.pts.len() - 1);
        let (a, b) = (self.cum[i - 1], self.cum[i]);
        (i - 1, if b > a { ((d - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 })
    }

    fn pos(&self, s: f64) -> (f64, f64) {
        let (i, f) = self.at(s);
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        (a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f)
    }

    fn height(&self, s: f64) -> f64 {
        let (i, f) = self.at(s);
        self.y[i] + (self.y[i + 1] - self.y[i]) * f
    }

    /// Heading at `s`, radians as in the packet's yaw (0 = +z, growing toward +x): the direction
    /// of the chord over 2 m either side, so a corner of the polyline does not make the yaw jump.
    fn heading(&self, s: f64) -> f64 {
        let (a, b) = (self.pos(s - 2.0), self.pos(s + 2.0));
        (b.0 - a.0).atan2(b.1 - a.1)
    }

    /// The path from `s0` to `s1` as a polyline of about `step` m (ends included), for drawing it
    /// as a road: `[x, z]` as the map data has it.
    fn polyline(&self, s0: f64, s1: f64, step: f64) -> Vec<[f32; 2]> {
        let n = (((s1 - s0) / step).ceil() as usize).max(1);
        (0..=n)
            .map(|i| {
                let p = self.pos(s0 + (s1 - s0) * i as f64 / n as f64);
                [q(p.0), q(p.1)]
            })
            .collect()
    }

    /// The path cut into runs of one road type, each as a polyline of about `step` m: what the
    /// sample map draws, so the roads are exactly under the car.
    fn typed_runs(&self, step: f64) -> Vec<(u8, Vec<[f32; 2]>)> {
        let n = self.pts.len() - 1;
        let mut runs = Vec::new();
        let mut start = 0;
        for i in 1..=n {
            if i == n || self.kind[i] != self.kind[start] {
                runs.push((self.kind[start], self.polyline(self.cum[start], self.cum[i], step)));
                start = i;
            }
        }
        runs
    }
}

fn wrap_pi(a: f64) -> f64 {
    a.sin().atan2(a.cos())
}

// ---- the sample loop ----

/// The sample loop at parameter `u` (radians, one turn = a closed lap), world x, z: a rounded
/// oval of about 1.7 km by 0.7 km with a dent and a bulge, driven counter-clockwise, ~3.8 km
/// round. Long enough that the free-roam, race and drift scripts of 2 minutes cover it about
/// once at their own speeds (so nothing is driven round and round), and with enough turns that
/// the heading changes all the time.
fn sample_loop(u: f64) -> (f64, f64) {
    (TRACK_CX + 820.0 * u.cos() - 60.0 * (3.0 * u).cos(), TRACK_CZ + 360.0 * u.sin() + 45.0 * (2.0 * u).sin())
}

/// Position on the sample loop `deg` degrees round, as map data.
fn loop_pt(deg: f64) -> [f32; 2] {
    let p = sample_loop(deg.to_radians());
    [q(p.0), q(p.1)]
}

/// The sample loop with its road types: highway on the south side with a tunnel under the
/// middle of it, a dirt stretch in the north-west, plain road everywhere else.
fn sample_path() -> &'static Path {
    use crate::gamedata::roadtypes::RoadType as T;
    static P: OnceLock<Path> = OnceLock::new();
    P.get_or_init(|| {
        const N: usize = 4096;
        let kind_at = |deg: f64| match deg {
            d if (240.0..262.0).contains(&d) => T::Tunnel,
            d if (195.0..300.0).contains(&d) => T::Highway,
            d if (118.0..158.0).contains(&d) => T::Offroad,
            _ => T::Road,
        };
        let deg = |i: usize| 360.0 * (i % N) as f64 / N as f64;
        let pts: Vec<[f64; 2]> = (0..=N).map(|i| sample_loop(deg(i).to_radians())).map(|p| [p.0, p.1]).collect();
        let y = pts.iter().map(|p| f64::from(sample_y([q(p[0]), q(p[1])]))).collect();
        let kind = (0..=N).map(|i| kind_at(deg(i)).index() as u8).collect();
        Path::new(pts, y, kind)
    })
}

// ---- the real loop ----

/// Three places of the real island, far enough apart to give a loop of a few km and joined by
/// routes of the app's own router (`RouteGraph::route`, default road filters): the fake car drives
/// from one to the next and back. World coordinates, not node ids, on purpose: the game's road
/// network file changes between updates (nodes are renumbered, 2026-11-30), a coordinate on a
/// main road is still near a road afterwards. See [`real_path_through`] for what happens when it
/// is not.
const REAL_WAYPOINTS: [(f32, f32); 3] = [(-100.0, 2200.0), (100.0, 3000.0), (-600.0, 3000.0)];

/// The loop through `way` on `g`: the cheapest route from each place to the next (the last back
/// to the first), joined, resampled every 2 m, corners rounded and heights filled in. `None`
/// when a place has no road near it, two places are not connected, a route would use a jump, the
/// loop has a U-turn in it (the cheapest way back from a place is often the way there: the
/// heading would flip, so such a loop is refused) or it is too short to be worth driving.
/// Never panics, whatever the graph is.
fn real_path_through(g: &crate::nav::RouteGraph, way: &[(f32, f32)]) -> Option<Path> {
    use crate::maprender::mesh3d::known_y;
    let prefs = crate::nav::RoutePrefs::default();
    let snaps = way.iter().map(|&(x, z)| g.snap(x, z, None, &prefs.filters)).collect::<Option<Vec<_>>>()?;
    let jump = crate::gamedata::roadtypes::RoadType::Jump.index() as u8;
    let (mut pts, mut y, mut kind): (Vec<[f64; 2]>, Vec<f32>, Vec<u8>) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..snaps.len() {
        let r = g.route(&snaps[i], &snaps[(i + 1) % snaps.len()], &prefs).ok()?;
        if r.seg_kind.contains(&jump) || r.pts.len() < 2 {
            return None;
        }
        for (k, p) in r.pts.iter().enumerate() {
            // The next route starts where this one ends: one point, not two.
            if k == 0 && pts.last().is_some_and(|l| (l[0] - f64::from(p[0])).hypot(l[1] - f64::from(p[1])) < 0.01) {
                continue;
            }
            pts.push([f64::from(p[0]), f64::from(p[1])]);
            y.push(r.y[k]);
            kind.push(r.seg_kind.get(k).or(r.seg_kind.last()).copied().unwrap_or(0));
        }
    }
    // Closed: the last point is the first.
    if pts.len() > 2 && (pts[0][0] - pts[pts.len() - 1][0]).hypot(pts[0][1] - pts[pts.len() - 1][1]) < 0.01 {
        pts.pop();
        y.pop();
        kind.pop();
    }
    if pts.len() < 4 {
        return None;
    }
    // Unknown heights (0) take the last known one; before the first known, the first known; no
    // height at all: a level 20 m.
    let first = y.iter().copied().find_map(known_y).unwrap_or(20.0);
    let mut last = first;
    let y: Vec<f64> = y
        .iter()
        .map(|&v| {
            last = known_y(v).unwrap_or(last);
            f64::from(last)
        })
        .collect();

    // Resample every ~2 m along the closed polyline.
    let n = pts.len();
    let seg = |i: usize| -> ([f64; 2], [f64; 2], f64) {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        (a, b, (b[0] - a[0]).hypot(b[1] - a[1]))
    };
    let total: f64 = (0..n).map(|i| seg(i).2).sum();
    if total < 800.0 || !total.is_finite() {
        return None;
    }
    let m = (total / 2.0).round() as usize;
    let (mut rp, mut ry, mut rk) = (Vec::with_capacity(m + 1), Vec::with_capacity(m + 1), Vec::with_capacity(m + 1));
    let (mut i, mut before) = (0usize, 0.0);
    for k in 0..m {
        let d = total * k as f64 / m as f64;
        while i + 1 < n && before + seg(i).2 <= d {
            before += seg(i).2;
            i += 1;
        }
        let (a, b, l) = seg(i);
        let f = if l > 0.0 { (d - before) / l } else { 0.0 };
        rp.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
        ry.push([y[i] + (y[(i + 1) % n] - y[i]) * f, 0.0]);
        rk.push(kind[i]);
    }
    // Round the corners (the road's junctions are sharp, a car's heading is not): a moving
    // average over +-20 m, twice (a triangular window), round the loop. Heights too.
    let w = 10i64;
    let avg = |v: &[[f64; 2]]| -> Vec<[f64; 2]> {
        (0..m as i64)
            .map(|i| {
                let (mut sx, mut sz) = (0.0, 0.0);
                for d in -w..=w {
                    let p = v[(i + d).rem_euclid(m as i64) as usize];
                    sx += p[0];
                    sz += p[1];
                }
                [sx / (2 * w + 1) as f64, sz / (2 * w + 1) as f64]
            })
            .collect()
    };
    for _ in 0..2 {
        rp = avg(&rp);
        ry = avg(&ry);
    }
    let mut ry: Vec<f64> = ry.iter().map(|p| p[0]).collect();
    rp.push(rp[0]);
    ry.push(ry[0]);
    rk.push(rk[0]);
    let path = Path::new(rp, ry, rk);
    // A U-turn (the heading turns round within 30 m) means the loop doubled back on itself.
    let len = path.len();
    let uturn = (0..m).any(|k| {
        let s = len * k as f64 / m as f64;
        wrap_pi(path.heading(s + 15.0) - path.heading(s - 15.0)).abs() > 2.3
    });
    if uturn {
        return None;
    }
    Some(path)
}

/// The real map's route graph, waiting for the loader (it runs on its own thread, a second or
/// two with the files in the OS cache). `None` without an install or when the load failed.
fn real_graph() -> Option<Arc<crate::nav::RouteGraph>> {
    use crate::maprender::LayerStatus;
    let t0 = Instant::now();
    loop {
        let l = crate::maprender::layers();
        match (l.data, l.status) {
            (Some(d), _) => return Some(d.route_graph.clone()),
            (None, LayerStatus::Loading) if t0.elapsed() < Duration::from_secs(60) => std::thread::sleep(Duration::from_millis(25)),
            (None, _) => return None,
        }
    }
}

static FELL_BACK: AtomicBool = AtomicBool::new(false);

/// `--real-map` was asked for but the real loop could not be made (no game files, or the road
/// network has nothing near the places): the whole run uses the sample, for the car, the minimap
/// and the data on request alike (`testmode::real_map` says false from then on). Only true once
/// the course has been chosen, i.e. after the first packet.
pub fn real_map_fell_back() -> bool {
    FELL_BACK.load(Ordering::Relaxed)
}

// ---- the distance table ----

struct Course {
    path: Path,
    /// One lap of the race, metres: a third of what the car drives from the lights to the finish.
    /// (The race is three timed laps by the clock, whatever the road does.)
    lap: f64,
    /// Distance driven at loop time `i / STEPS`.
    cum: Vec<f64>,
    /// Speed scale per part (only free roam is scaled: it closes the loop).
    scale: [f64; 4],
    /// Race-local seconds at which laps 1, 2 and 3 end (the third is the finish).
    lap_end: [f64; 3],
}

fn course() -> &'static Course {
    static C: OnceLock<Course> = OnceLock::new();
    C.get_or_init(|| {
        if super::testmode::real_map_asked() {
            let why = match real_graph() {
                None => "the game data could not be read (no install?)",
                Some(g) => match real_path_through(&g, &REAL_WAYPOINTS).and_then(Course::build) {
                    Some(c) => return c,
                    None => "the road network has no usable loop through the places the test mode drives",
                },
            };
            eprintln!("test mode: --real-map: {why}; the car, the minimap and the map data use the built-in sample instead");
            FELL_BACK.store(true, Ordering::Relaxed);
        }
        sample_course()
    })
}

/// Choose the course now (and wait for it): `testmode::real_map` calls this before it answers,
/// so the answer is final from the first read on.
pub fn choose_course() {
    let _ = course();
}

/// The sample course, on its own (the tests use it whatever `--real-map` says).
fn sample_course() -> Course {
    let p = sample_path();
    // ponytail: the sample loop is a constant, so this only fails when someone edits the speed
    // script or the loop; a test pins that it does not.
    Course::build(Path::new(p.pts.clone(), p.y.clone(), p.kind.clone())).expect("the speed script closes on the sample loop")
}

impl Course {
    /// The distance table for `path`. `None` when the loop cannot be closed with a free-roam speed
    /// scale between 0.6 and 1.5 (the path is much shorter or longer than the script drives in
    /// one or more whole laps).
    fn build(path: Path) -> Option<Course> {
        let len = path.len();
        // Trapezoid integral on the table's grid, so the pieces add up exactly to the table.
        let integral = |f: &dyn Fn(f64) -> f64, t0: f64, t1: f64| -> f64 {
            let n = ((t1 - t0) * STEPS).round() as usize;
            (0..n).map(|i| 0.5 * (f(t0 + i as f64 / STEPS) + f(t0 + (i + 1) as f64 / STEPS)) / STEPS).sum()
        };
        let raw = |p: Part| move |lt: f64| keys(part_keys(p), lt);
        let pause_raw = |lt: f64| if (3.0..10.0).contains(&lt) { 0.0 } else { keys(PAUSE_KEYS, lt) };
        // Free roam closes the loop: the whole loop is a whole number of laps of the path.
        let d_other = integral(&raw(Part::Race), 0.0, LEN[1]) + integral(&raw(Part::Drift), 0.0, LEN[2]) + integral(&pause_raw, 0.0, LEN[3]);
        let d_free = integral(&raw(Part::Freeroam), 0.0, LEN[0]);
        let laps = ((d_other + d_free) / len).round().max(1.0);
        let free_scale = (laps * len - d_other) / d_free;
        if !(0.6..1.5).contains(&free_scale) {
            return None;
        }
        let scale = [free_scale, 1.0, 1.0, 1.0];
        let lap = integral(&raw(Part::Race), RACE_GO, 42.0) / 3.0;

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

        let mut c = Course { path, lap, cum, scale, lap_end: [0.0; 3] };
        let s0 = c.s_at(START[1] + RACE_GO);
        for k in 0..3 {
            c.lap_end[k] = c.time_at(s0 + (k + 1) as f64 * lap) - START[1];
        }
        Some(c)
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

    fn pos(&self, s: f64) -> (f64, f64) {
        self.path.pos(s)
    }

    fn heading(&self, s: f64) -> f64 {
        self.path.heading(s)
    }
}

// ---- the own car ---------------------------------------------------------------------------

const IDLE_RPM: f64 = 900.0;
const MAX_RPM: f64 = 8200.0;
/// Speed (m/s) at max rpm in gears 1..=6.
const GEAR_TOP: [f64; 6] = [20.0, 32.0, 45.0, 58.0, 72.0, 90.0];
/// Cap of the lateral acceleration in a packet, m/s^2 (about 2.5 g): a real road's tight corner at
/// the scripted speed would give several times that, which no car (and no theme's g-meter) shows.
const LAT_MAX: f64 = 25.0;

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
        Car { s, v, a, lat: (v * v * kappa).clamp(-LAT_MAX, LAT_MAX), yaw, yaw_rate, slip, slip_mag, kappa }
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
    let y = c.path.height(car.s);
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

/// Free-roam seconds the two fake routes are driven in (the local one, the shared one).
const ROUTE_T: [(f64, f64); 2] = [(1.0, 13.0), (16.0, 28.0)];

/// The polyline of route `kind` (0 local, 1 shared) and its heights: **the stretch of the course
/// the car drives in that time**, about every 25 m. *Why:* the route the minimap draws must be
/// the road the car is on, or it points off into the fields; and with the car's own distance
/// driving the progress (`route_view`) the remaining distance and the arrival agree with where
/// the car really is.
fn route_pts(kind: u8) -> (Vec<[f32; 2]>, Vec<f32>) {
    let c = course();
    let (t0, t1) = ROUTE_T[usize::from(kind.min(1))];
    let (s0, s1) = (c.s_at(t0), c.s_at(t1));
    let n = (((s1 - s0) / 25.0).ceil() as usize).max(23);
    (0..=n)
        .map(|i| {
            let s = s0 + (s1 - s0) * i as f64 / n as f64;
            let p = c.pos(s);
            ([q(p.0), q(p.1)], q(c.path.height(s)))
        })
        .unzip()
}

fn route_len(pts: &[[f32; 2]]) -> f32 {
    pts.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum()
}

fn dest(kind: u8) -> Dest {
    let p = *route_pts(kind).0.last().unwrap_or(&[0.0, 0.0]);
    let source = if kind == 0 { DestSource::Local } else { DestSource::Shared { setter: "Player 2".into(), hue: 140.0 } };
    Dest { x: p[0], z: p[1], source, prefs: Default::default() }
}

/// A followed route at free-roam time `lt`: the part of it driven is the part of the course the
/// car has covered by then.
fn route_view(kind: u8, lt: f64, base: NavView) -> NavView {
    let (pts, y) = route_pts(kind);
    let c = course();
    let (t0, t1) = ROUTE_T[usize::from(kind.min(1))];
    let (s0, s1) = (c.s_at(t0), c.s_at(t1));
    let total = route_len(&pts);
    let frac = if s1 > s0 { ((c.s_at(lt) - s0) / (s1 - s0)).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let segs = (pts.len() - 1) as f32;
    let seg = (frac * segs).floor().min(segs - 1.0);
    let remaining = total * (1.0 - frac);
    NavView {
        status: NavStatus::Ok,
        dest: Some(dest(kind)),
        line: Some(Arc::new(NavLine { rev: 1 + u64::from(kind), y, seg_kind: vec![0; pts.len() - 1], pts })),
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

/// A gently rolling height for the sample roads, metres, 105..111. *Why not the 20 m it was:* the
/// 3D minimap shows open sea (which the sample lies in) as flat ground at y 100, so roads at 20 m
/// would be 80 m under it and not seen at all.
fn sample_y(p: [f32; 2]) -> f32 {
    108.0 + 3.0 * ((f64::from(p[0]) * 0.011).sin() * (f64::from(p[1]) * 0.007).cos()) as f32
}

fn chain(pts: Vec<[f32; 2]>) -> Chain {
    let y = pts.iter().map(|&p| sample_y(p)).collect();
    Chain::new(pts, y)
}

/// The sample map of the test mode when no real map is asked for: **the loop the fake car drives**
/// (highway, tunnel, dirt and plain road, in runs of one type, exactly under the car), two cross
/// roads and a diagonal that meet it in junctions, the highway going on past both ends of its
/// stretch, a service road, dirt, a trail and a cross-country line leaving it, one jump line, nine
/// POIs beside it and one race line (the loop itself), in world coordinates (the car starts at
/// x -8540 + 820, z 6738), built with the types of the real data so the page gets exactly the
/// shape the real data has (`source` says `"sample"`). The fake routes (`nav_at`) are stretches of
/// the loop. Pure and deterministic: the same on every machine. *Why this much:* the app-drawn
/// minimap shows only this map in a sample run, so it must never be empty around the car, with
/// junctions and more than one road type to show the type colours and casings.
pub fn sample_map() -> Arc<MapLayers> {
    static M: OnceLock<Arc<MapLayers>> = OnceLock::new();
    M.get_or_init(build_sample_map).clone()
}

#[cfg(test)]
pub fn build_sample_map_for_test() -> Arc<MapLayers> {
    build_sample_map()
}

/// A point `d` metres from `p` along the direction `p - from` (an extension of a road).
fn beyond(p: [f32; 2], from: [f32; 2], d: f32) -> [f32; 2] {
    let (dx, dz) = (p[0] - from[0], p[1] - from[1]);
    let l = dx.hypot(dz).max(1e-3);
    [p[0] + dx / l * d, p[1] + dz / l * d]
}

/// The two ends of a gate across the sample loop at `deg` degrees round (a speed trap or drift
/// zone stands across the road): 10 m either side of the road.
fn gate_at(deg: f64) -> [[f32; 2]; 2] {
    let (a, b) = (loop_pt(deg - 0.2), loop_pt(deg + 0.2));
    let (p, l) = (loop_pt(deg), (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-3));
    let n = [-(b[1] - a[1]) / l * 10.0, (b[0] - a[0]) / l * 10.0];
    [[p[0] - n[0], p[1] - n[1]], [p[0] + n[0], p[1] + n[1]]]
}

fn build_sample_map() -> Arc<MapLayers> {
    use crate::gamedata::roadtypes::RoadType as T;
    let slot = |t: T| t.index() as usize;
    let path = sample_path();
    let mut roads = RoadLayer::default();
    // The loop the fake car drives, with its road types: exactly under the car.
    for (kind, pts) in path.typed_runs(12.0) {
        roads.by_type[kind as usize].push(chain(pts));
    }
    // A road across the loop from north to south (two junctions with it).
    roads.by_type[slot(T::Road)].push(chain((0..=24).map(|i| {
        let z = -520.0 + 1040.0 * f64::from(i) / 24.0;
        rel(440.0 + 30.0 * (z / 170.0).sin(), z)
    }).collect()));
    // A road through the middle from the north-west of the loop to the south-east of it (a
    // junction with the road above, and two where it meets the loop).
    let (from, to) = (loop_pt(105.0), loop_pt(335.0));
    roads.by_type[slot(T::Road)].push(chain((0..=24).map(|i| {
        let f = f64::from(i) / 24.0;
        let wob = 25.0 * (f * std::f64::consts::TAU).sin();
        [q(f64::from(from[0]) + f64::from(to[0] - from[0]) * f + wob), q(f64::from(from[1]) + f64::from(to[1] - from[1]) * f - wob)]
    }).collect()));
    // The highway goes on beyond both ends of its stretch of the loop.
    for (at, before) in [(195.0, 190.0), (300.0, 296.0)] {
        let (p, b) = (loop_pt(at), loop_pt(before));
        roads.by_type[slot(T::Highway)].push(chain((0..=12).map(|i| beyond(p, b, 50.0 * i as f32)).collect()));
    }
    // A service road, dirt, a trail and a cross-country line leaving the loop.
    let p = loop_pt(180.0);
    roads.by_type[slot(T::Other)].push(chain(vec![p, [p[0] - 120.0, p[1] - 30.0], [p[0] - 260.0, p[1] - 20.0], [p[0] - 400.0, p[1] + 50.0]]));
    let p = loop_pt(140.0);
    roads.by_type[slot(T::Offroad)].push(chain(vec![p, [p[0] - 50.0, p[1] + 60.0], [p[0] - 110.0, p[1] + 90.0], [p[0] - 200.0, p[1] + 100.0], [p[0] - 300.0, p[1] + 170.0]]));
    let p = loop_pt(25.0);
    roads.by_type[slot(T::Trail)].push(chain(vec![p, [p[0] + 60.0, p[1] + 40.0], [p[0] + 110.0, p[1] + 100.0], [p[0] + 190.0, p[1] + 120.0], [p[0] + 260.0, p[1] + 190.0]]));
    let p = loop_pt(75.0);
    roads.by_type[slot(T::Crosscountry)].push(chain(vec![p, [p[0], p[1] + 60.0], [p[0] + 40.0, p[1] + 130.0], [p[0] - 20.0, p[1] + 210.0], [p[0] - 90.0, p[1] + 260.0]]));
    // One jump line, take-off to landing, inside the loop.
    let (a, b) = (rel(-300.0, 40.0), rel(-230.0, 40.0));
    roads.jumps.push([a[0], a[1], 112.0, b[0], b[1], 106.0]);

    let poi = |kind, name: &str, n: u32, p: [f32; 2], gate: Option<[[f32; 2]; 2]>| Poi { kind, x: p[0], z: p[1], y: sample_y(p), name: name.into(), n, gate };
    let near = |deg: f64, dx: f32, dz: f32| {
        let p = loop_pt(deg);
        [p[0] + dx, p[1] + dz]
    };
    let pois = PoiLayer::from_items([
        poi(PoiKind::CarMeet, "carmeet_sample", 0, rel(-250.0, 40.0), None),
        poi(PoiKind::FastTravel, "fasttravel_sample", 0, near(230.0, 0.0, 60.0), None),
        poi(PoiKind::BarnFind, "barnfind_sample", 0, rel(310.0, 150.0), None),
        poi(PoiKind::House, "house_sample", 0, near(100.0, 20.0, -50.0), None),
        poi(PoiKind::RacePin, "race_pin_sample", SAMPLE_RACE_ID, loop_pt(0.0), None),
        poi(PoiKind::SpeedTrap, "speedcamera_sample", 1, loop_pt(215.0), Some(gate_at(215.0))),
        poi(PoiKind::DriftZone, "driftzone_sample", 1, loop_pt(145.0), Some(gate_at(145.0))),
        poi(PoiKind::XpBoard, "xpboard_sample", 1, near(60.0, 30.0, 40.0), None),
        poi(PoiKind::Landmark, "landmark_sample", 0, near(90.0, 0.0, 200.0), None),
    ]);

    // The race: the loop, counter-clockwise like the fake car, 12 m wide, starting at the pin
    // where free roam starts too.
    let len = path.len();
    let n = (len / 12.0).ceil() as usize;
    let at_s = |i: usize| len * i as f64 / n as f64;
    let ring: Vec<[f32; 2]> = (0..=n).map(|i| { let p = path.pos(at_s(i)); [q(p.0), q(p.1)] }).collect();
    let half = (0..=n)
        .map(|i| {
            let h = path.heading(at_s(i));
            // The left of the heading (yaw 0 = +z, growing toward +x): (-cos, sin).
            [q(-6.0 * h.cos()), q(6.0 * h.sin())]
        })
        .collect();
    let y: Vec<f32> = ring.iter().map(|&p| sample_y(p)).collect();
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
        length_m: len,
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

/// What the app-drawn minimap gets as its map layers in test mode **without `--real-map`**
/// (`overlay::render`): the sample map as a finished load, so the minimap, the data on request
/// and the fake car all use the same made-up roads. It has no satellite image and no game icons
/// (the minimap then draws a plain background and coloured markers).
pub fn sample_layers() -> crate::maprender::store::Layers {
    crate::maprender::store::Layers { status: crate::maprender::LayerStatus::Ready, data: Some(sample_map()) }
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
    /// Wanted speed (m/s; the real one is the nearest that makes a whole number of laps of the
    /// course per 120 s, so the motion repeats exactly), start offset along the course (m), and
    /// lane offset (m, right positive).
    speed: f64,
    ahead: f64,
    lane: f64,
}

const MATES: [Mate; 3] = [
    Mate { hue: 25.0, speed: 21.7, ahead: 40.0, lane: 5.0 },
    Mate { hue: 200.0, speed: 27.0, ahead: -70.0, lane: -6.0 },
    Mate { hue: 300.0, speed: 32.0, ahead: 150.0, lane: 2.0 },
];

fn mate_packet(i: usize, t: f64) -> ForzaPacket {
    let c = course();
    let m = &MATES[i];
    let len = c.path.len();
    let v = (m.speed * LOOP_SECS / len).round().max(1.0) * len / LOOP_SECS;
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
        position_y: q(c.path.height(s)),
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
        assert_eq!(c.scale[1], 1.0, "the race runs at its scripted speeds");
        let (end, len) = (c.s_at(LOOP_SECS), c.path.len());
        assert!(((end / len).round() * len - end).abs() < 1e-6, "loop is {} laps of the path", end / len);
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
        assert!(v1.remaining_m > v2.remaining_m && v2.remaining_m > 0.0 && v1.total_m > 300.0 && v2.eta_s > 0.0);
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

    // ---- the car on the road (task 308) ----------------------------------------------------

    /// Distance from (x, z) to the nearest road of `m`, metres.
    fn dist_to_roads(m: &MapLayers, x: f64, z: f64) -> f64 {
        let mut best = f64::MAX;
        for ch in m.roads.by_type.iter().flatten() {
            for w in ch.pts.windows(2) {
                let (a, b) = ((f64::from(w[0][0]), f64::from(w[0][1])), (f64::from(w[1][0]), f64::from(w[1][1])));
                let (dx, dz) = (b.0 - a.0, b.1 - a.1);
                let l2 = dx * dx + dz * dz;
                let t = if l2 > 0.0 { (((x - a.0) * dx + (z - a.1) * dz) / l2).clamp(0.0, 1.0) } else { 0.0 };
                best = best.min((x - (a.0 + dx * t)).hypot(z - (a.1 + dz * t)));
            }
        }
        best
    }

    #[test]
    fn the_sample_loop_is_one_clean_closed_road_with_several_types() {
        use crate::gamedata::roadtypes::RoadType as T;
        let p = sample_path();
        assert_eq!(p.pts.first(), p.pts.last(), "closed");
        assert!((3500.0..4100.0).contains(&p.len()), "length {}", p.len());
        // Fine enough for the heading, and never crossing itself (the loop is one road you can
        // drive once round without meeting yourself).
        assert!(p.pts.windows(2).all(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) < 2.0));
        let n = p.pts.len() - 1;
        for i in (0..n).step_by(8) {
            for j in (i..n).step_by(8) {
                let arc = (p.cum[j] - p.cum[i]).min(p.len() - (p.cum[j] - p.cum[i]));
                if arc > 150.0 {
                    let d = (p.pts[i][0] - p.pts[j][0]).hypot(p.pts[i][1] - p.pts[j][1]);
                    assert!(d > 15.0, "the loop passes itself at {i} / {j}: {d} m");
                }
            }
        }
        let kinds: std::collections::BTreeSet<u8> = p.kind.iter().copied().collect();
        for t in [T::Road, T::Highway, T::Tunnel, T::Offroad] {
            assert!(kinds.contains(&(t.index() as u8)), "no {t:?} on the loop");
        }
        // The map draws exactly this, in runs of one type.
        let m = sample_map();
        for t in [T::Road, T::Highway, T::Tunnel, T::Offroad, T::Trail, T::Crosscountry, T::Other] {
            assert!(!m.roads.by_type[t.index() as usize].is_empty(), "the sample map has no {t:?}");
        }
        // Junctions: the two cross roads (the only 25-point chains) cross the loop.
        let crossings = |chain: &[[f32; 2]]| {
            let mut c = 0;
            for w in chain.windows(2) {
                for i in 0..n {
                    let (a, b, p0, p1) = (w[0], w[1], p.pts[i], p.pts[i + 1]);
                    let side = |o: [f64; 2], d: [f64; 2], x: [f64; 2]| (d[0] - o[0]) * (x[1] - o[1]) - (d[1] - o[1]) * (x[0] - o[0]);
                    let (a, b) = ([f64::from(a[0]), f64::from(a[1])], [f64::from(b[0]), f64::from(b[1])]);
                    if side(a, b, p0) * side(a, b, p1) < 0.0 && side(p0, p1, a) * side(p0, p1, b) < 0.0 {
                        c += 1;
                    }
                }
            }
            c
        };
        let cross: Vec<&Chain> = m.roads.by_type[T::Road.index() as usize].iter().filter(|c| c.pts.len() == 25).collect();
        assert_eq!(cross.len(), 2, "the two cross roads");
        assert!(cross.iter().all(|c| crossings(&c.pts) >= 2), "a cross road must meet the loop at least twice");
    }

    #[test]
    fn the_default_run_drives_the_sample_course() {
        assert!(!crate::htmltheme::testmode::real_map() && !real_map_fell_back());
        let sc = sample_course();
        assert!((1.05..1.4).contains(&sc.scale[0]), "free-roam scale {}", sc.scale[0]);
        assert!(sample_layers().data.is_some_and(|d| d.rev == sample_map().rev));
        assert_eq!(sample_layers().status, crate::maprender::LayerStatus::Ready);
    }

    #[test]
    fn the_car_stays_on_the_sample_roads_and_moves_along_them() {
        let m = sample_map();
        let (mut checked, mut worst) = (0, 0.0f64);
        let mut t = 0.131;
        while t < 2.0 * LOOP_SECS {
            let p = packet_at(Scenario::All, t);
            let (a, b) = (packet_at(Scenario::All, t - 0.05), packet_at(Scenario::All, t + 0.05));
            if [&p, &a, &b].iter().all(|x| x.is_race_on == 1 && !x.is_paused()) {
                // On a road of the sample map: the map draws the loop in 12 m chords (0.2 m off
                // the true curve in the tightest bend) and the packet has f32 positions.
                let d = dist_to_roads(&m, f64::from(p.position_x), f64::from(p.position_z));
                worst = worst.max(d);
                assert!(d < 0.5, "t={t:.2}: {d} m from the nearest road");
                checked += 1;
                // Heading is the tangent of the road and speed the distance covered per time,
                // outside the drift part (there the nose points off the direction of travel).
                let lt = t % LOOP_SECS;
                let (dx, dz) = (f64::from(b.position_x - a.position_x), f64::from(b.position_z - a.position_z));
                let v = dx.hypot(dz) / 0.1;
                assert!((v - f64::from(p.speed)).abs() < 0.03 * f64::from(p.speed) + 0.2, "t={t:.2}: speed {} but it moved {v} m/s", p.speed);
                if p.speed > 3.0 && !(START[2]..START[3]).contains(&lt) {
                    let tangent = dx.atan2(dz);
                    assert!(wrap_pi(f64::from(p.yaw) - tangent).abs() < 0.06, "t={t:.2}: yaw {} vs the road's {tangent}", p.yaw);
                    // The velocity vector points along the nose (no slip outside the drift).
                    assert!(f64::from(p.velocity_x).abs() < 0.02 * f64::from(p.speed) + 0.05, "t={t:.2}: vx {}", p.velocity_x);
                }
            }
            t += 0.131;
        }
        assert!(checked > 1500 && worst < 0.5, "{checked} checked, worst {worst}");
        // The car goes through every road type of the loop.
        let c = course();
        let seen: std::collections::BTreeSet<u8> = (0..LOOP_SECS as u32 * 10).map(|i| c.path.kind[c.path.at(c.s_at(f64::from(i) / 10.0)).0]).collect();
        assert!(seen.len() >= 4, "road types driven: {seen:?}");
    }

    #[test]
    fn the_car_is_the_same_height_as_the_road_and_the_route_runs_ahead_of_it() {
        let c = course();
        for s in [0.0, 300.0, 1234.5, 2500.0, 3700.0] {
            let p = c.pos(s);
            assert!((c.path.height(s) - f64::from(sample_y([q(p.0), q(p.1)]))).abs() < 0.2);
        }
        // The fake route is the stretch of the course the car drives next: it starts at the car and
        // ends where the car arrives (and the shared one likewise).
        for (lt, kind) in [(1.0, 0u8), (16.0, 1)] {
            let (pts, y) = route_pts(kind);
            assert_eq!(pts.len(), y.len());
            let me = packet_at(Scenario::Freeroam, lt);
            assert!(f64::from(pts[0][0] - me.position_x).hypot(f64::from(pts[0][1] - me.position_z)) < 0.5, "route {kind} starts off the car");
        }
        let end = packet_at(Scenario::Freeroam, 13.0);
        let d = dest(0);
        assert!(f64::from(d.x - end.position_x).hypot(f64::from(d.z - end.position_z)) < 0.5, "the local route ends where the car arrives");
        // Driven distance and the nav's progress agree: halfway through the time is not halfway
        // along the road (the car accelerates), the remaining metres follow the car.
        let (v1, v2) = (nav_at(Scenario::Freeroam, 5.0), nav_at(Scenario::Freeroam, 9.0));
        let driven = |lt: f64| c.s_at(lt) - c.s_at(1.0);
        assert!((f64::from(v1.total_m - v1.remaining_m) - driven(5.0)).abs() < 8.0, "{} vs {}", v1.total_m - v1.remaining_m, driven(5.0));
        assert!((f64::from(v2.total_m - v2.remaining_m) - driven(9.0)).abs() < 8.0);
    }

    // ---- the real loop (on a made-up road network, so no install is needed) ----------------

    /// A rectangle of roads, 1500 x 300 m (3.6 km round), a node every 20 m.
    fn rectangle_graph() -> crate::nav::RouteGraph {
        use crate::gamedata::nav::{Nav, NavVert};
        use crate::gamedata::roadtypes::RoadTypes;
        let mut id = 0;
        let mut poly = |a: (f32, f32), b: (f32, f32)| -> Vec<NavVert> {
            let n = ((b.0 - a.0).hypot(b.1 - a.1) / 20.0).round() as usize;
            (0..=n)
                .map(|i| {
                    let f = i as f32 / n as f32;
                    id += 1;
                    NavVert { id, x: a.0 + (b.0 - a.0) * f, z: a.1 + (b.1 - a.1) * f, y: 100.0 + a.0 * 0.01 }
                })
                .collect()
        };
        let mut polys = vec![poly((0.0, 0.0), (1500.0, 0.0)), poly((1500.0, 0.0), (1500.0, 300.0)), poly((1500.0, 300.0), (0.0, 300.0)), poly((0.0, 300.0), (0.0, 0.0))];
        // Join the corners: the end of one road is the start of the next.
        for i in 0..4 {
            let first = polys[(i + 1) % 4][0].id;
            let last = polys[i].len() - 1;
            polys[i][last].id = first;
        }
        let nav = Nav { sha1: String::new(), nodes: 0, cls: vec![0; 4], hi: vec![0; 4], polys, orphans: vec![] };
        let rt = RoadTypes::raw();
        crate::nav::RouteGraph::build(&nav, &rt, &crate::maprender::data::node_positions(&nav, &rt))
    }

    #[test]
    fn a_loop_through_three_places_of_a_road_network_is_a_smooth_closed_path() {
        let g = rectangle_graph();
        let p = real_path_through(&g, &[(400.0, 0.0), (1500.0, 150.0), (300.0, 300.0)]).expect("a loop");
        assert!((3400.0..3650.0).contains(&p.len()), "length {}", p.len());
        assert_eq!(p.pts.first(), p.pts.last());
        // Heights of the nodes (100..115 m), not 0 and not the sample's.
        assert!(p.y.iter().all(|&y| (99.0..116.0).contains(&y)), "{:?}", p.y.iter().cloned().fold(f64::NAN, f64::min));
        // Every point lies within a few metres of a road (the corners are cut by the rounding).
        let on_road = |q: [f64; 2]| {
            let (dx, dz) = ((q[0] - 0.0).min(1500.0 - q[0]).min(1e9), (q[1]).min(300.0 - q[1]));
            let inside = q[0] > -1.0 && q[0] < 1501.0 && q[1] > -1.0 && q[1] < 301.0;
            inside && (dx.min(dz) < 10.0)
        };
        let off = p.pts.iter().filter(|&&q| !on_road(q)).count();
        assert_eq!(off, 0, "{off} points left the roads");
        // The heading never jumps: a 90 degree corner is spread over some 40 m.
        let n = (p.len() / 1.0) as usize;
        let mut worst = 0.0f64;
        for i in 0..n {
            worst = worst.max(wrap_pi(p.heading(i as f64 + 1.0) - p.heading(i as f64)).abs());
        }
        assert!(worst < 0.08, "heading step {worst} rad per metre");
        // The speed script closes on it: the course is made, and drives it consistently.
        let c = Course::build(p).expect("the script fits a 3.6 km loop");
        assert!((0.9..1.1).contains(&c.scale[0]), "free-roam scale {}", c.scale[0]);
        let mut t = 0.0;
        while t < LOOP_SECS - 0.2 {
            let (s0, s1) = (c.s_at(t - 0.05), c.s_at(t + 0.05));
            let (a, b) = (c.pos(s0), c.pos(s1));
            let (chord, arc) = ((b.0 - a.0).hypot(b.1 - a.1), s1 - s0);
            assert!((chord - arc).abs() <= 0.01 * arc + 1e-6, "t={t}: moved {chord} m for {arc} m of road");
            t += 0.07;
        }
    }

    #[test]
    fn a_loop_that_doubles_back_or_has_no_road_is_refused_without_a_panic() {
        let g = rectangle_graph();
        // Out and back on the same road: the heading would flip at the far end.
        assert!(real_path_through(&g, &[(400.0, 0.0), (1400.0, 0.0)]).is_none());
        // A place with no road within 300 m, an empty list, one place.
        assert!(real_path_through(&g, &[(400.0, 0.0), (5000.0, 5000.0), (300.0, 300.0)]).is_none());
        assert!(real_path_through(&g, &[]).is_none() && real_path_through(&g, &[(400.0, 0.0)]).is_none());
        // No roads at all (no game data).
        assert!(real_path_through(&crate::nav::RouteGraph::default(), &[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]).is_none());
        // A loop too short for the script to close on is not a course.
        let short = real_path_through(&g, &[(400.0, 0.0), (500.0, 0.0), (600.0, 0.0)]);
        assert!(short.is_none_or(|p| Course::build(p).is_none()));
    }

    /// With the install: the real loop through `REAL_WAYPOINTS` exists, is long enough, mixes
    /// road types, and the script closes on it. `cargo test --release real_install_loop --
    /// --ignored --nocapture` (reads the game files; the road types are the project file's).
    #[test]
    #[ignore]
    fn real_install_loop() {
        use crate::gamedata::roadtypes::RoadTypes;
        let Some(media) = crate::gamedata::install::find_media(None) else {
            eprintln!("SKIP: FH6 install not found");
            return;
        };
        let g = crate::maprender::data::GameData::load(&media).expect("game data");
        let cur = RoadTypes::current_with(RoadTypes::project(), &RoadTypes::project_sha1(), std::path::Path::new("/nonexistent"), &g.nav);
        let l = g.layers(&cur, 1);
        let p = real_path_through(&l.route_graph, &REAL_WAYPOINTS).expect("the real loop");
        let mut by_kind = std::collections::BTreeMap::new();
        for (i, k) in p.kind[..p.kind.len() - 1].iter().enumerate() {
            *by_kind.entry(*k).or_insert(0.0) += p.cum[i + 1] - p.cum[i];
        }
        let (ymin, ymax) = p.y.iter().fold((f64::MAX, f64::MIN), |(a, b), &y| (a.min(y), b.max(y)));
        eprintln!("real loop: {} m, {} points, metres by road type index {by_kind:?}, heights {ymin:.0}..{ymax:.0} m", p.len(), p.pts.len());
        assert!(by_kind.len() >= 2, "one road type only: {by_kind:?}");
        let mut worst = 0.0f64;
        for i in 0..p.len() as usize {
            worst = worst.max(wrap_pi(p.heading(i as f64 + 1.0) - p.heading(i as f64)).abs());
        }
        eprintln!("worst heading step {worst:.3} rad per metre");
        let c = Course::build(p).expect("the script closes on the real loop");
        eprintln!("free-roam scale {:.3}", c.scale[0]);
    }
}
