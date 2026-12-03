//! The theme test mode (`--test-overlay [theme]`, plan step I8, D2 / D16): the normal app, run
//! with a fake game and a theme chosen on the command line. Docs: `docs/features/themes.md`
//! ("Test mode") and, for theme authors, `docs/themes/testing.md`.
//!
//! What lives here:
//!
//! * [`Session`]: the one process-wide record of "we are in test mode" (scenario, theme). Asked
//!   by the few places that behave differently: `app.rs` (no UDP socket, the fake feeder, the
//!   overlay switched on in memory), `listeners/worker.rs` (fake notifications; no synthetic
//!   key presses, no co-op relay), `overlay/web.rs` (fake navigation and co-op) and
//!   `htmltheme::resolve` (a theme run from a folder).
//! * [`resolve_arg`]: which theme a command-line argument names (an installed id, a folder, or
//!   the embedded example).
//! * [`Feeder`]: the thread that plays [`fake::frame`] into the app's packet channel at 60 Hz.
//! * [`Watcher`]: mtime polling of the theme folder, for the reload on change.
//!
//! **No config writes:** [`start`] sets `config::set_read_only(true)` before anything loads the
//! config; every writer of the config, profiles and calibrations checks it (`config.rs`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use super::fake::{self, Scenario};
use super::{LoadError, Manifest, Theme};
use crate::config::{AppConfig, OverlayRenderer};
use crate::overlay::snapshot::{HudSnapshot, Notification};
use crate::packet::ForzaPacket;

// ---- which theme -------------------------------------------------------------------------------

/// A theme the command line named, checked.
#[derive(Debug, Clone)]
pub struct Resolved {
    /// The theme's id (`theme.json`).
    pub id: String,
    /// `Some` = run straight from this folder (a path argument, or the embedded example when it
    /// is not installed); `None` = the installed theme `id`.
    pub dir: Option<PathBuf>,
}

impl Resolved {
    /// Remove the folder the embedded example was unpacked into (nothing else is ever deleted).
    pub fn cleanup(&self) {
        if self.dir.as_deref() == Some(example_dir().as_path()) {
            let _ = std::fs::remove_dir_all(example_dir());
        }
    }

    /// The validated theme (the manifest is read again each call: it may have been edited).
    pub fn theme(&self) -> Result<Theme, LoadError> {
        match &self.dir {
            Some(dir) => Manifest::load(dir).map(|manifest| Theme { dir: dir.clone(), manifest }).map_err(LoadError::Invalid),
            None => super::load(&self.id),
        }
    }
}

/// An argument that has a path separator (or is `.` / `..`) is a folder; anything else is an id.
/// *Why not "a folder of that name exists":* `--test-overlay example` must not change meaning
/// because the current directory happens to have a folder called `example`.
fn is_path(arg: &str) -> bool {
    arg.contains('/') || arg.contains('\\') || arg == "." || arg == ".."
}

/// Where the embedded example is unpacked when it is not installed: a per-process folder under
/// the helper's profile root, so a killed run is swept by the next helper start
/// (`host::remove_stale_profiles` removes `web-profile/<pid>-*` of dead processes).
fn example_dir() -> PathBuf {
    crate::config::app_data_dir().join("web-profile").join(format!("{}-example", std::process::id()))
}

/// Delete what [`resolve_arg`] unpacked, for the session's theme. Call when the process is done.
pub fn cleanup() {
    if let Some(s) = SESSION.get() {
        s.theme.cleanup();
    }
}

/// Resolve the theme argument: `None` = `example`; a path = that folder, validated; an id = the
/// installed theme (or, for the embedded `example`, `example-minimap` and `example-data`, the copy in the app when it is not installed).
/// *Why the embedded example is unpacked to a throwaway folder and not installed:* the test mode
/// promises to leave the data folder alone, and "run a theme" must work on a machine where
/// nothing was ever installed.
pub fn resolve_arg(arg: Option<&str>) -> Result<Resolved, String> {
    let arg = arg.unwrap_or(super::EXAMPLE_ID);
    if is_path(arg) {
        let dir = std::fs::canonicalize(arg).map_err(|e| format!("cannot read the theme folder \"{arg}\": {e}"))?;
        if !dir.is_dir() {
            return Err(format!("\"{arg}\" is not a folder (--test-overlay and --screenshot run a theme folder; a .zip has to be installed first)"));
        }
        // `Manifest::load` also checks that the pages named in it exist.
        return Ok(Resolved { id: Manifest::load(&dir).map_err(|e| format!("\"{arg}\": {e}"))?.id, dir: Some(dir) });
    }
    match super::load(arg) {
        Ok(_) => Ok(Resolved { id: arg.to_string(), dir: None }),
        Err(LoadError::NotInstalled(_)) if super::embedded_files(arg).is_some() => {
            let dir = example_dir();
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).map_err(|e| format!("cannot unpack the example theme into {}: {e}", dir.display()))?;
            for (name, bytes) in super::embedded_files(arg).unwrap_or_default() {
                std::fs::write(dir.join(name), bytes).map_err(|e| format!("cannot unpack the example theme into {}: {e}", dir.display()))?;
            }
            Ok(Resolved { id: arg.to_string(), dir: Some(dir) })
        }
        Err(LoadError::NotInstalled(id)) => {
            let hint = if Path::new(arg).is_dir() {
                format!("; to run the folder \"{arg}\" write ./{arg}")
            } else {
                String::from("; to run a folder give its path (./my-theme), or install it with --install-theme")
            };
            Err(format!("no theme with the id \"{id}\" is installed{hint}"))
        }
        Err(e) => Err(format!("theme \"{arg}\": {e}")),
    }
}

// ---- the session -------------------------------------------------------------------------------

pub struct Session {
    pub scenario: Scenario,
    pub theme: Resolved,
}

static SESSION: OnceLock<Session> = OnceLock::new();
static PAGE_LOG: AtomicBool = AtomicBool::new(false);

/// Log what a theme page prints (`console`), what was blocked and every page load to stderr: on
/// in the test mode and for `--screenshot`, where the person running it is the theme's author.
pub fn set_page_log(on: bool) {
    PAGE_LOG.store(on, Ordering::Relaxed);
}

static REAL_MAP: AtomicBool = AtomicBool::new(false);

/// `--real-map`: themes that ask for roads, POIs or race lines get the user's real game data in
/// test mode and for `--screenshot`, not the built-in sample (the sample is the default because
/// it is the same on every machine: the screenshot hash and the docs depend on it, D19).
pub fn set_real_map(on: bool) {
    REAL_MAP.store(on, Ordering::Relaxed);
}

/// Does this run use the real game data (for the fake car's road, the minimap and the data on
/// request alike)? `--real-map`, unless the real loop could not be made (no game files): then
/// the whole run falls back to the sample together, never a mix (see [`fake::real_map_fell_back`]).
///
/// *Order:* with `--real-map` the first reader (the fake feeder, the overlay thread or the data
/// poll, whichever comes first) chooses the fake car's course here and waits for it (the real
/// road loop needs the game data to be loaded, a second or two), so the answer never changes
/// afterwards and nothing is sent as real that then turns out to be the sample.
pub fn real_map() -> bool {
    REAL_MAP.load(Ordering::Relaxed) && {
        fake::choose_course();
        !fake::real_map_fell_back()
    }
}

/// `--real-map` as given, whatever came of it (what the fake car's course is chosen by).
pub(super) fn real_map_asked() -> bool {
    REAL_MAP.load(Ordering::Relaxed)
}

pub fn page_log() -> bool {
    PAGE_LOG.load(Ordering::Relaxed)
}

/// Enter test mode for the rest of the process: remember the scenario and theme and make the
/// config read-only. Call before the config is loaded.
pub fn start(scenario: Scenario, theme: Resolved) {
    crate::config::set_read_only(true);
    set_page_log(true);
    let _ = SESSION.set(Session { scenario, theme });
}

/// The session, while the app runs in test mode.
pub fn active() -> Option<&'static Session> {
    SESSION.get()
}

impl Session {
    /// The script time of a snapshot: its packet's `timestamp_ms` (the fake packets carry the
    /// script time there, never folded back), so navigation, co-op and notifications are exactly
    /// in step with the packet they belong to.
    pub fn script_time(&self, snap: &HudSnapshot) -> f64 {
        f64::from(snap.pkt.timestamp_ms) / 1000.0
    }

    /// What the test mode forces on the config **in memory** (it is never saved): the overlay on,
    /// drawn by the chosen theme, and shown without the game window having focus.
    pub fn apply(&self, cfg: &mut AppConfig) {
        cfg.overlay.enabled = true;
        cfg.overlay.renderer = OverlayRenderer::Html;
        cfg.overlay.theme = self.theme.id.clone();
        cfg.overlay.focus_only = false;
    }

    /// The fake notifications for `snap` (replacing the listener's real ones), on the HUD clock
    /// of `now`.
    pub fn notifications(&self, snap: &HudSnapshot, now: f64) -> Vec<Notification> {
        let t = self.script_time(snap);
        fake::notifications_at(self.scenario, t, now - t)
    }

    /// The folder to watch for changes while `id` runs, if it is the session's theme.
    pub fn watch_dir(&self, id: &str) -> Option<&Path> {
        self.theme.dir.as_deref().filter(|_| id == self.theme.id)
    }

    /// The session's theme loaded from its folder, when `id` is the session theme and it runs
    /// from a folder. `None` = not ours: the caller loads from the store.
    pub fn folder_theme(&self, id: &str) -> Option<Result<Theme, LoadError>> {
        self.watch_dir(id).map(|_| self.theme.theme())
    }
}

// ---- the fake game -----------------------------------------------------------------------------

/// The thread that plays the script into the packet channel, 60 packets per second of real time.
/// Dropping it stops the thread.
pub struct Feeder {
    stop: Arc<AtomicBool>,
}

impl Feeder {
    pub fn spawn(scenario: Scenario, tx: Sender<ForzaPacket>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let spawned = std::thread::Builder::new().name("fake-feed".into()).spawn(move || {
            let start = Instant::now();
            let hz = f64::from(fake::FRAME_HZ);
            let mut n = 0u64;
            while !s.load(Ordering::Relaxed) {
                let due = (start.elapsed().as_secs_f64() * hz).floor() as u64;
                // A stalled machine skips ahead instead of replaying seconds of backlog.
                if due > n + hz as u64 {
                    n = due;
                }
                while n <= due {
                    if tx.send(fake::frame(scenario, n)).is_err() {
                        return; // the app is gone
                    }
                    n += 1;
                }
                std::thread::sleep(Duration::from_secs_f64(n as f64 / hz).saturating_sub(start.elapsed()));
            }
        });
        if let Err(e) = spawned {
            eprintln!("test mode: the fake data thread did not start: {e}");
        }
        Self { stop }
    }
}

impl Drop for Feeder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

// ---- reload on change --------------------------------------------------------------------------

/// How often the theme folder is looked at.
pub const POLL: Duration = Duration::from_secs(1);
/// A theme folder with more files than this is not scanned further (a runaway symlink-free tree
/// is still bounded), and one nested deeper is cut off.
const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 16;

type Snapshot = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// Every file under `dir` (relative path) with its modification time and size. Symbolic links
/// are not followed (a theme must not have any; this also rules out a loop).
fn scan(dir: &Path) -> Snapshot {
    fn walk(base: &Path, rel: &Path, depth: usize, out: &mut Snapshot) {
        let Ok(rd) = std::fs::read_dir(base.join(rel)) else { return };
        for e in rd.flatten() {
            if out.len() >= MAX_FILES {
                return;
            }
            let r = rel.join(e.file_name());
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    walk(base, &r, depth + 1, out);
                }
            } else if ft.is_file() {
                if let Ok(m) = e.metadata() {
                    out.insert(r, (m.modified().ok(), m.len()));
                }
            }
        }
    }
    let mut out = Snapshot::new();
    walk(dir, Path::new(""), 0, &mut out);
    out
}

/// Polls a folder for added, removed and changed files (modification time and size, recursive).
pub struct Watcher {
    dir: PathBuf,
    seen: Snapshot,
    next: Instant,
}

impl Watcher {
    pub fn new(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf(), seen: scan(dir), next: Instant::now() + POLL }
    }

    /// Look at the folder if the poll is due; true = something differs from the last look.
    /// Cheap to call often: between polls it only compares two clocks.
    pub fn changed(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + POLL;
        let cur = scan(&self.dir);
        std::mem::replace(&mut self.seen, cur) != self.seen
    }

    /// Time until the next poll is due.
    pub fn next_in(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("forza-testmode-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn paths_and_ids_are_told_apart() {
        for p in ["./x", "../x", "a/b", "/abs", "x\\y", ".", ".."] {
            assert!(is_path(p), "{p}");
        }
        for id in ["example", "my-theme", "x1"] {
            assert!(!is_path(id), "{id}");
        }
    }

    #[test]
    fn a_theme_folder_is_validated() {
        let d = temp("resolve");
        let arg = d.to_string_lossy().into_owned();
        // not a theme: no theme.json
        assert!(resolve_arg(Some(&arg)).unwrap_err().contains("theme.json"));
        std::fs::write(d.join("theme.json"), r#"{"id":"mine","name":"Mine","version":"1","author":"a","pages":{"overlay":"index.html"}}"#).unwrap();
        // valid manifest, page missing
        assert!(resolve_arg(Some(&arg)).unwrap_err().contains("index.html"));
        std::fs::write(d.join("index.html"), "<html></html>").unwrap();
        let r = resolve_arg(Some(&arg)).unwrap();
        assert_eq!(r.id, "mine"); // the id comes from theme.json, not from the folder's name
        assert!(r.dir.is_some());
        assert!(resolve_arg(Some("/no/such/folder")).unwrap_err().contains("cannot read the theme folder"));
        // an id that is not installed names the way out
        let e = resolve_arg(Some("not-installed-for-the-test")).unwrap_err();
        assert!(e.contains("no theme with the id \"not-installed-for-the-test\" is installed"), "{e}");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn the_watcher_sees_changes_additions_and_removals() {
        let d = temp("watch");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a.txt"), "1").unwrap();
        let mut w = Watcher::new(&d);
        let mut t = Instant::now();
        fn step(w: &mut Watcher, t: &mut Instant) -> bool {
            *t += POLL + Duration::from_millis(1);
            w.changed(*t)
        }
        assert!(!w.changed(t), "not due yet: no look at all");
        assert!(!step(&mut w, &mut t), "nothing changed");
        std::fs::write(d.join("a.txt"), "12").unwrap(); // size differs even with an equal mtime
        assert!(step(&mut w, &mut t), "changed file");
        assert!(!step(&mut w, &mut t), "and quiet again");
        std::fs::write(d.join("sub").join("b.css"), "x").unwrap();
        assert!(step(&mut w, &mut t), "added file, in a subfolder");
        std::fs::remove_file(d.join("sub").join("b.css")).unwrap();
        assert!(step(&mut w, &mut t), "removed file");
        assert!(w.next_in(t) <= POLL);
        std::fs::remove_dir_all(&d).ok();
    }
}
