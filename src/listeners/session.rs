//! Session stats and the car's name, measured where the overlay can read them.
//!
//! **Why here.** The Dashboard computes the maxima, the G-force stats and the sprint timer in
//! `ForzaApp::drain_packets`, i.e. on the window's thread, which stops while the game covers the
//! window (see `worker.rs`). An HTML theme lives exactly in that situation, so the listener thread
//! runs the same code per packet ([`SessionTracker`]) and stamps the result on every
//! [`HudSnapshot`](crate::overlay::snapshot::HudSnapshot) as [`SessionStats`].
//!
//! The definitions are the Dashboard's, copied 1:1 (thresholds, reset rule), so a theme and the
//! Dashboard agree: maxima and sprint reset when the car changes, the G stats never reset on a
//! car change but drop themselves 5 s after the last new peak ([`GForceStats`]).
//!
//! **Car name** ([`CarResolver`]): `gamedata::cars::CarDb` scans the game install (0.4 s cold) and
//! caches the table as JSON, so it loads once on its own thread and the packet path only does a
//! compare per loop. No game install = no name (`None`), never an error and never a path.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::i18n::Language;
use crate::listeners::power_capture::is_fi_boost;
use crate::listeners::sprint_timer::SprintTimer;
use crate::overlay::snapshot::{CarInfo, SessionStats};
use crate::packet::ForzaPacket;

// ---- G-force -------------------------------------------------------------------------------

/// Max / peak G-force and the traction-circle trail. Copied unchanged from `app.rs` (which still
/// has its own copy for the Dashboard); `update_at` takes the time so it can be tested.
#[derive(Default)]
pub struct GForceStats {
    pub max_lateral: f32,
    pub max_longitudinal: f32,
    pub max_vertical: f32,
    pub peak_lateral: f32,
    pub peak_longitudinal: f32,
    pub peak_reset_timer: Option<Instant>,
    /// Recent (lat, lon) samples for the traction-circle trail (~1.5 s window).
    pub g_history: VecDeque<(Instant, f32, f32)>,
}

impl GForceStats {
    #[allow(dead_code)] // the Dashboard's copy in app.rs uses its own `update` until it adopts this type
    pub fn update(&mut self, lat: f32, lon: f32, vert: f32) {
        self.update_at(Instant::now(), lat, lon, vert);
    }

    pub fn update_at(&mut self, now: Instant, lat: f32, lon: f32, vert: f32) {
        self.g_history.push_back((now, lat, lon));
        while let Some(&(t, _, _)) = self.g_history.front() {
            if now.saturating_duration_since(t) > Duration::from_millis(1500) {
                self.g_history.pop_front();
            } else {
                break;
            }
        }

        let cur_mag = (lat * lat + lon * lon).sqrt();
        let peak_mag = (self.peak_lateral.powi(2) + self.peak_longitudinal.powi(2)).sqrt();

        if cur_mag > peak_mag {
            self.peak_lateral = lat;
            self.peak_longitudinal = lon;
            self.peak_reset_timer = None;
        } else if peak_mag > 0.01 {
            let since = *self.peak_reset_timer.get_or_insert(now);
            if now.saturating_duration_since(since) >= Duration::from_secs(5) {
                *self = GForceStats::default();
                return;
            }
        }

        if lat.abs() >= 0.5 {
            self.max_lateral = self.max_lateral.max(lat.abs());
        }
        if lon.abs() >= 0.1 {
            self.max_longitudinal = self.max_longitudinal.max(lon.abs());
        }
        if vert.abs() >= 0.2 {
            self.max_vertical = self.max_vertical.max(vert.abs());
        }
    }
}

// ---- the tracker ---------------------------------------------------------------------------

/// Everything the Dashboard keeps per session that a theme gets (see [`SessionStats`]).
/// Not carried over: the suspension min/max (5 s window), the speed/RPM trace, the speed delta and
/// the power-curve / performance-test captures (a theme has the packet for the first three).
#[derive(Default)]
pub struct SessionTracker {
    car: i32,
    max_speed_kmh: f32,
    max_power_ps: f32,
    max_torque_nm: f32,
    max_boost_psi: f32,
    min_boost_psi: Option<f32>,
    forced_induction: Option<bool>,
    gforce: GForceStats,
    sprint: SprintTimer,
}

impl SessionTracker {
    /// One packet. `now` drives the G-force peak timer (wall clock on the worker).
    pub fn on_packet(&mut self, pkt: &ForzaPacket, now: Instant) {
        // New car: the sprint times and the maxima start over (the G stats do not).
        if pkt.car_ordinal != 0 && pkt.car_ordinal != self.car {
            self.car = pkt.car_ordinal;
            self.sprint.reset();
            self.max_speed_kmh = 0.0;
            self.max_power_ps = 0.0;
            self.max_torque_nm = 0.0;
            self.max_boost_psi = 0.0;
            self.min_boost_psi = None;
            self.forced_induction = None;
        }
        if pkt.is_race_on != 0 {
            // Latched like `PowerCapture::fi_detected` (same rule, but any race-on packet, and
            // it runs without a theme asking for the power curve).
            self.forced_induction = Some(self.forced_induction == Some(true) || is_fi_boost(pkt.boost));
            if pkt.speed >= 0.1 {
                self.max_power_ps = self.max_power_ps.max(pkt.power_ps());
                self.max_torque_nm = self.max_torque_nm.max(pkt.torque_nm());
                self.max_boost_psi = self.max_boost_psi.max(pkt.boost);
                if pkt.boost.is_finite() {
                    self.min_boost_psi = Some(self.min_boost_psi.map_or(pkt.boost, |m| m.min(pkt.boost)));
                }
                self.max_speed_kmh = self.max_speed_kmh.max(pkt.speed * 3.6);
            }
            self.gforce.update_at(
                now,
                pkt.acceleration_x / 9.81,
                pkt.acceleration_z / 9.81,
                pkt.acceleration_y / 9.81,
            );
        }
        self.sprint.update(pkt); // ignores race-off packets itself
    }

    pub fn stats(&self) -> SessionStats {
        let (g, s) = (&self.gforce, &self.sprint);
        SessionStats {
            max_speed_kmh: self.max_speed_kmh,
            max_power_ps: self.max_power_ps,
            max_torque_nm: self.max_torque_nm,
            max_boost_psi: self.max_boost_psi,
            min_boost_psi: self.min_boost_psi,
            forced_induction: self.forced_induction,
            max_lateral_g: g.max_lateral,
            max_longitudinal_g: g.max_longitudinal,
            max_vertical_g: g.max_vertical,
            peak_lateral_g: g.peak_lateral,
            peak_longitudinal_g: g.peak_longitudinal,
            sprint: [s.zero_to_hundred, s.hundred_to_two, s.two_to_three, s.three_to_four, s.four_to_five],
        }
    }
}

// ---- the car's name ------------------------------------------------------------------------

/// Every car of the game by ordinal.
type Names = HashMap<i32, CarInfo>;
/// `(language code, install folder override)` → the table. Blocking; runs on the loader thread.
type Loader = dyn Fn(&str, &str) -> Result<Names, String> + Send + Sync;

enum Db {
    /// Nothing asked for yet (no car seen).
    Idle,
    Loading(Receiver<Result<Names, String>>),
    Ready(Names),
    /// No install / unreadable: names stay `None` until the language or install setting changes.
    Failed,
}

/// Resolves the packet's car ordinal to a name, never on the packet path: the table loads once on
/// a thread of its own, a lookup happens only when the car (or the table) changes.
pub struct CarResolver {
    loader: Arc<Loader>,
    db: Db,
    /// The language and install folder the table was asked for.
    key: (Language, String),
    ordinal: i32,
    shown: Option<Arc<CarInfo>>,
}

fn language_code(l: Language) -> &'static str {
    match l {
        Language::English => "EN",
        Language::German => "DE",
    }
}

/// The game install's car table, in the user's language.
fn load_names(lang: &str, install: &str) -> Result<Names, String> {
    let over = Some(install.trim()).filter(|d| !d.is_empty()).map(std::path::PathBuf::from);
    let db = crate::gamedata::cars::CarDb::load_from(over.as_deref(), lang)?;
    Ok(db
        .iter()
        .map(|c| {
            let o = c.ordinal as i32;
            (o, CarInfo { ordinal: o, name: Some(c.display.clone()), make: c.make.clone(), model: c.display_name.clone() })
        })
        .collect())
}

impl CarResolver {
    pub fn new() -> Self {
        Self::with_loader(load_names)
    }

    pub fn with_loader(f: impl Fn(&str, &str) -> Result<Names, String> + Send + Sync + 'static) -> Self {
        Self { loader: Arc::new(f), db: Db::Idle, key: (Language::English, String::new()), ordinal: 0, shown: None }
    }

    /// Call once per worker loop with the last non-zero car ordinal, the user's language and
    /// `AppConfig::fh6_install_dir`. Does no I/O; an unchanged call is a few compares.
    pub fn update(&mut self, ordinal: i32, lang: Language, install: &str) {
        if ordinal == 0 {
            return; // no car seen yet: nothing to name, nothing to load
        }
        let mut dirty = ordinal != self.ordinal;
        self.ordinal = ordinal;
        if matches!(self.db, Db::Idle) || self.key.0 != lang || self.key.1 != install {
            self.key = (lang, install.to_string());
            let (tx, rx) = std::sync::mpsc::channel();
            let (loader, code, dir) = (self.loader.clone(), language_code(lang), install.to_string());
            std::thread::spawn(move || {
                let _ = tx.send(loader(code, &dir));
            });
            self.db = Db::Loading(rx);
        }
        if let Db::Loading(rx) = &self.db {
            match rx.try_recv() {
                Ok(Ok(names)) => self.db = Db::Ready(names),
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => self.db = Db::Failed,
                Err(TryRecvError::Empty) => {}
            }
            dirty |= !matches!(self.db, Db::Loading(_));
        }
        if dirty {
            let known = match &self.db {
                Db::Ready(names) => names.get(&ordinal).cloned(),
                _ => None,
            };
            self.shown = Some(Arc::new(known.unwrap_or(CarInfo { ordinal, name: None, make: None, model: None })));
        }
    }

    /// What the snapshot carries; `None` until a packet named a car.
    pub fn current(&self) -> Option<Arc<CarInfo>> {
        self.shown.clone()
    }
}

// ---- tests ---------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};

    const G: f32 = 9.81;

    fn pkt(speed_ms: f32) -> ForzaPacket {
        ForzaPacket { is_race_on: 1, car_ordinal: 100, speed: speed_ms, ..Default::default() }
    }

    fn feed(t: &mut SessionTracker, p: &ForzaPacket, t0: Instant, ms: u64) {
        t.on_packet(p, t0 + Duration::from_millis(ms));
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn maxima_follow_the_dashboard_rules() {
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        // Standing (< 0.1 m/s) records nothing, however much power it shows.
        feed(&mut t, &ForzaPacket { power: 735_499.0, torque: 500.0, boost: 20.0, ..pkt(0.05) }, t0, 0);
        assert_eq!(t.stats().max_power_ps, 0.0);
        // Moving: 100 PS / 300 Nm / 10 PSI / 36 km/h.
        feed(&mut t, &ForzaPacket { power: 73_549.9, torque: 300.0, boost: 10.0, ..pkt(10.0) }, t0, 16);
        let s = t.stats();
        assert!(near(s.max_power_ps, 100.0) && s.max_torque_nm == 300.0 && s.max_boost_psi == 10.0);
        assert!(near(s.max_speed_kmh, 36.0));
        // Lower values keep the maxima; higher ones raise them.
        feed(&mut t, &ForzaPacket { power: 1.0, torque: 1.0, boost: 1.0, ..pkt(5.0) }, t0, 32);
        assert_eq!(t.stats().max_torque_nm, 300.0);
        feed(&mut t, &ForzaPacket { torque: 400.0, ..pkt(20.0) }, t0, 48);
        assert!(t.stats().max_torque_nm == 400.0 && near(t.stats().max_speed_kmh, 72.0));
        // A race-off packet (menu) records nothing.
        feed(&mut t, &ForzaPacket { is_race_on: 0, torque: 999.0, ..pkt(90.0) }, t0, 64);
        assert_eq!(t.stats().max_torque_nm, 400.0);
    }

    #[test]
    fn lowest_boost_and_forced_induction_are_recorded_per_car() {
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        let s = t.stats();
        assert_eq!((s.min_boost_psi, s.forced_induction), (None, None), "nothing recorded, nothing known");
        // Standing records no boost, but a race-on packet already tells forced induction apart.
        feed(&mut t, &ForzaPacket { boost: -4.0, ..pkt(0.05) }, t0, 0);
        let s = t.stats();
        assert_eq!((s.min_boost_psi, s.forced_induction), (None, Some(false)));
        // Moving: the minimum is negative (vacuum) and follows the lowest value; non-finite is ignored.
        feed(&mut t, &ForzaPacket { boost: -3.0, ..pkt(10.0) }, t0, 16);
        feed(&mut t, &ForzaPacket { boost: -7.5, ..pkt(10.0) }, t0, 32);
        feed(&mut t, &ForzaPacket { boost: f32::NAN, ..pkt(10.0) }, t0, 40);
        feed(&mut t, &ForzaPacket { boost: -1.0, ..pkt(10.0) }, t0, 48);
        assert_eq!(t.stats().min_boost_psi, Some(-7.5));
        assert_eq!(t.stats().forced_induction, Some(false), "vacuum and 1 PSI or less is not forced induction");
        // Boost above 1 PSI latches forced induction, even standing, even if it drops again.
        feed(&mut t, &ForzaPacket { boost: 12.0, ..pkt(0.0) }, t0, 64);
        feed(&mut t, &ForzaPacket { boost: -2.0, ..pkt(10.0) }, t0, 80);
        assert_eq!(t.stats().forced_induction, Some(true));
        // A race-off packet (menu) changes nothing; a new car starts both over.
        feed(&mut t, &ForzaPacket { is_race_on: 0, boost: -50.0, ..pkt(10.0) }, t0, 96);
        assert_eq!(t.stats().min_boost_psi, Some(-7.5));
        feed(&mut t, &ForzaPacket { car_ordinal: 200, is_race_on: 0, ..pkt(0.0) }, t0, 112);
        let s = t.stats();
        assert_eq!((s.min_boost_psi, s.forced_induction), (None, None));
        feed(&mut t, &ForzaPacket { car_ordinal: 200, boost: 0.0, ..pkt(10.0) }, t0, 128);
        assert_eq!(t.stats().min_boost_psi, Some(0.0), "a recorded 0 is a value");
        assert_eq!(t.stats().forced_induction, Some(false));
    }

    #[test]
    fn a_new_car_resets_maxima_and_sprint_but_not_the_g_stats() {
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        feed(&mut t, &ForzaPacket { torque: 300.0, acceleration_x: 1.2 * G, ..pkt(10.0) }, t0, 0);
        assert!(t.stats().max_lateral_g > 1.1 && t.stats().max_torque_nm == 300.0);
        // Ordinal 0 (loading screen) is not a car change.
        feed(&mut t, &ForzaPacket { car_ordinal: 0, ..pkt(10.0) }, t0, 16);
        assert_eq!(t.stats().max_torque_nm, 300.0);
        feed(&mut t, &ForzaPacket { car_ordinal: 200, torque: 10.0, ..pkt(1.0) }, t0, 32);
        let s = t.stats();
        assert!(s.max_torque_nm == 10.0 && near(s.max_speed_kmh, 3.6), "per-car maxima start over");
        assert!(s.max_lateral_g > 1.1, "the G stats survive a car change: {}", s.max_lateral_g);
    }

    #[test]
    fn g_force_thresholds_peak_and_the_five_second_drop() {
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        // Below the thresholds nothing counts as a maximum (lat 0.4 < 0.5, lon 0.05 < 0.1, vert 0.1 < 0.2).
        feed(&mut t, &ForzaPacket { acceleration_x: 0.4 * G, acceleration_z: 0.05 * G, acceleration_y: 0.1 * G, ..pkt(10.0) }, t0, 0);
        let s = t.stats();
        assert_eq!((s.max_lateral_g, s.max_longitudinal_g, s.max_vertical_g), (0.0, 0.0, 0.0));
        // Signed peak (the strongest combined pull), absolute maxima.
        feed(&mut t, &ForzaPacket { acceleration_x: -1.5 * G, acceleration_z: 0.5 * G, acceleration_y: 0.3 * G, ..pkt(10.0) }, t0, 16);
        let s = t.stats();
        assert!(near(s.peak_lateral_g, -1.5) && near(s.peak_longitudinal_g, 0.5));
        assert!(near(s.max_lateral_g, 1.5) && near(s.max_vertical_g, 0.3));
        // A weaker pull does not move the peak; 5 s after the first weaker sample everything drops.
        let weak = ForzaPacket { acceleration_x: 0.6 * G, ..pkt(10.0) };
        feed(&mut t, &weak, t0, 1_000);
        assert!(near(t.stats().peak_lateral_g, -1.5));
        feed(&mut t, &weak, t0, 5_900);
        assert!(near(t.stats().max_lateral_g, 1.5), "4.9 s after the first weaker sample");
        feed(&mut t, &weak, t0, 6_000);
        let s = t.stats();
        assert_eq!((s.max_lateral_g, s.peak_lateral_g, s.peak_longitudinal_g), (0.0, 0.0, 0.0), "5 s without a new peak");
    }

    /// A packet at `kmh` at game time `ms`.
    fn at(kmh: f32, ms: u32) -> ForzaPacket {
        ForzaPacket { timestamp_ms: ms, ..pkt(kmh / 3.6) }
    }

    #[test]
    fn the_zero_to_hundred_timer_starts_stops_restarts_and_resets() {
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        for (kmh, ms) in [(0.0, 1000), (4.0, 1100), (10.0, 1200), (60.0, 2200), (99.0, 3000)] {
            feed(&mut t, &at(kmh, ms), t0, 0);
        }
        assert_eq!(t.stats().sprint[0], None, "not done at 99 km/h");
        feed(&mut t, &at(101.0, 4700), t0, 0);
        let s = t.stats().sprint;
        assert_eq!(s[0], Some(3.5), "armed at 10 km/h (1.2 s), done at 4.7 s");
        assert_eq!(s[1], None, "100→200 is armed now");
        // 100→200 completes with its own time, 0→100 keeps its value.
        feed(&mut t, &at(205.0, 9700), t0, 0);
        assert_eq!(t.stats().sprint[1], Some(5.0));
        assert_eq!(t.stats().sprint[0], Some(3.5));
        // Slowing below 5 km/h and starting again clears the old time and starts a new run.
        feed(&mut t, &at(0.0, 20_000), t0, 0);
        feed(&mut t, &at(8.0, 20_100), t0, 0);
        assert_eq!(t.stats().sprint[0], None, "a new run clears the last one");
        feed(&mut t, &at(101.0, 22_100), t0, 0);
        assert_eq!(t.stats().sprint[0], Some(2.0));
        // A race-off packet in the middle neither arms nor completes.
        feed(&mut t, &ForzaPacket { is_race_on: 0, ..at(300.0, 23_000) }, t0, 0);
        assert_eq!(t.stats().sprint[2], None);
        // A car change resets all of it.
        feed(&mut t, &ForzaPacket { car_ordinal: 7, ..at(0.0, 24_000) }, t0, 0);
        assert!(t.stats().sprint.iter().all(Option::is_none));
    }

    #[test]
    fn an_aborted_run_is_not_a_time() {
        // Armed at 8 km/h, then the car stops again: the next start re-arms, no time appears.
        let (mut t, t0) = (SessionTracker::default(), Instant::now());
        for (kmh, ms) in [(0.0, 0), (8.0, 100), (50.0, 1000), (2.0, 3000), (9.0, 3100), (60.0, 4000)] {
            feed(&mut t, &at(kmh, ms), t0, 0);
        }
        assert_eq!(t.stats().sprint[0], None);
        feed(&mut t, &at(101.0, 6100), t0, 0);
        assert_eq!(t.stats().sprint[0], Some(3.0), "timed from the second start, not the first");
    }

    // ---- the car name ----

    fn names() -> Names {
        let c = |o: i32, n: &str, m: &str| (o, CarInfo { ordinal: o, name: Some(format!("{m} {n}")), make: Some(m.into()), model: Some(n.into()) });
        [c(1, "One", "Acme"), c(2, "Two", "Acme")].into()
    }

    /// Call `update` until the loader thread's answer is in (it runs on its own thread).
    fn settle(r: &mut CarResolver, ord: i32, lang: Language, dir: &str) {
        for _ in 0..1000 {
            r.update(ord, lang, dir);
            if !matches!(r.db, Db::Loading(_)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("the loader did not finish");
    }

    #[test]
    fn car_names_resolve_off_the_packet_path_and_follow_the_ordinal() {
        let calls = Arc::new(AtomicU32::new(0));
        let c2 = calls.clone();
        let mut r = CarResolver::with_loader(move |lang, dir| {
            c2.fetch_add(1, SeqCst);
            assert_eq!((lang, dir), ("EN", ""));
            std::thread::sleep(Duration::from_millis(100)); // a slow disk
            Ok(names())
        });
        // No car yet: nothing loads.
        r.update(0, Language::English, "");
        assert!(r.current().is_none() && calls.load(SeqCst) == 0);
        // The first car: the answer is there at once (without a name); the loader runs once.
        let t = Instant::now();
        r.update(1, Language::English, "");
        assert!(t.elapsed() < Duration::from_millis(60), "update must not wait for the loader");
        let c = r.current().expect("a car is known");
        assert_eq!((c.ordinal, c.name.as_deref()), (1, None));
        settle(&mut r, 1, Language::English, "");
        assert_eq!(r.current().unwrap().name.as_deref(), Some("Acme One"));
        r.update(2, Language::English, "");
        let c = r.current().unwrap();
        assert_eq!((c.ordinal, c.name.as_deref(), c.make.as_deref(), c.model.as_deref()), (2, Some("Acme Two"), Some("Acme"), Some("Two")));
        // An unknown ordinal: no name, and still no second load.
        r.update(999, Language::English, "");
        assert_eq!((r.current().unwrap().ordinal, r.current().unwrap().name.clone()), (999, None));
        assert_eq!(calls.load(SeqCst), 1);
    }

    #[test]
    fn no_game_install_means_no_name_and_a_new_install_folder_retries() {
        let ok = Arc::new(AtomicBool::new(false));
        let ok2 = ok.clone();
        let mut r = CarResolver::with_loader(move |_, dir| {
            if ok2.load(SeqCst) && dir == "/games/fh6" { Ok(names()) } else { Err("not found".into()) }
        });
        settle(&mut r, 1, Language::English, "");
        assert!(matches!(r.db, Db::Failed));
        assert_eq!(r.current().unwrap().name, None, "the car is known by ordinal only");
        // Failed stays failed (no retry storm) until a setting changes.
        r.update(1, Language::English, "");
        assert!(matches!(r.db, Db::Failed));
        ok.store(true, SeqCst);
        settle(&mut r, 1, Language::English, "/games/fh6");
        assert_eq!(r.current().unwrap().name.as_deref(), Some("Acme One"));
    }

    #[test]
    fn a_language_change_reloads_the_table() {
        let mut r = CarResolver::with_loader(|lang, _| {
            let mut n = names();
            n.get_mut(&1).unwrap().name = Some(format!("One-{lang}"));
            Ok(n)
        });
        settle(&mut r, 1, Language::English, "");
        assert_eq!(r.current().unwrap().name.as_deref(), Some("One-EN"));
        settle(&mut r, 1, Language::German, "");
        assert_eq!(r.current().unwrap().name.as_deref(), Some("One-DE"));
    }
}
