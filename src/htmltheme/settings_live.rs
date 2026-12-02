//! Live checks of the theme settings against the real helper (plan step I15). They are `#[ignore]`d
//! because they need the `forza-web` helper and a Chromium runtime. Run them with
//!
//! ```text
//! FORZA_WEB_BIN=<target>/release/forza-web FORZA_WEB_RUNTIME=<runtime folder> \
//! FORZA_DATA_DIR=<a scratch folder> TMPDIR=<not /tmp> \
//!   cargo test settings_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The page's pictures are the probes: a probe theme paints solid colours that depend on what
//! `forza.settings` told it, and the test reads pixels from the helper's shared memory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use smithay_client_toolkit::reexports::calloop::{channel, EventLoop};

use super::host::{Host, HostEvent, Page};
use super::settings::{self, Settings};
use super::Theme;

const W: u32 = 200;
const H: u32 = 120;

/// A throw-away theme folder with an overlay and a settings page.
struct Probe {
    dir: PathBuf,
}

impl Probe {
    fn new(tag: &str, id: &str, overlay: &str, settings_page: &str) -> Probe {
        let dir = std::env::temp_dir().join(format!("forza-i15-probe-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = json!({"id": id, "name": "Probe", "version": "1", "author": "test", "pages": {"overlay": "index.html", "settings": "settings.html"}, "data": []});
        std::fs::write(dir.join("theme.json"), manifest.to_string()).unwrap();
        std::fs::write(dir.join("index.html"), overlay).unwrap();
        std::fs::write(dir.join("settings.html"), settings_page).unwrap();
        Probe { dir }
    }

    fn theme(&self) -> Theme {
        Theme { dir: self.dir.clone(), manifest: super::Manifest::load(&self.dir).unwrap() }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Three horizontal bands, each as a `div` of a third of the height, filled by `script`.
fn page(script: &str) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><style>html,body{{margin:0;background:transparent}}div{{height:40px;width:100%}}</style>\
         <div id=a style='background:rgb(40,40,40)'></div><div id=b style='background:rgb(40,40,40)'></div><div id=c style='background:rgb(40,40,40)'></div>\
         <script>{script}</script>"
    )
}

#[derive(Default)]
struct Events(Vec<(u64, HostEvent)>);

struct Rig {
    el: EventLoop<'static, Events>,
    st: Events,
    tx: channel::Sender<(u64, HostEvent)>,
    shutting_down: bool,
}

impl Rig {
    fn new() -> Rig {
        let el: EventLoop<'static, Events> = EventLoop::try_new().unwrap();
        let (tx, rx) = channel::channel::<(u64, HostEvent)>();
        el.handle()
            .insert_source(rx, |ev, _, st: &mut Events| {
                if let channel::Event::Msg(m) = ev {
                    st.0.push(m);
                }
            })
            .unwrap();
        Rig { el, st: Events::default(), tx, shutting_down: false }
    }

    fn start(&self, gen: u64, theme: &Theme, page: Page, s: &Arc<Settings>) -> Host {
        Host::start_page(gen, theme, page, s.clone(), false, [W, H], self.tx.clone(), false).unwrap_or_else(|e| panic!("start: {e}"))
    }

    /// Run the event loop for `ms`; panics when a helper dies (unless the test is shutting down).
    fn pump(&mut self, ms: u64) {
        self.el.dispatch(Some(Duration::from_millis(ms)), &mut self.st).unwrap();
        for (gen, ev) in self.st.0.drain(..) {
            if matches!(ev, HostEvent::Loaded(_)) {
                println!("host {gen}: {ev:?}");
            }
            assert!(self.shutting_down || !matches!(ev, HostEvent::Eof | HostEvent::Error { .. }), "the helper failed: {ev:?}");
        }
    }

    /// Pump until `f` is true; the time it took.
    fn until(&mut self, what: &str, limit: Duration, mut f: impl FnMut() -> bool) -> Duration {
        let t0 = Instant::now();
        while !f() {
            assert!(t0.elapsed() < limit, "timed out after {limit:?} waiting for {what}");
            self.pump(10);
        }
        t0.elapsed()
    }
}

/// The colour `(r, g, b, a)` of a pixel of the helper's newest frame.
fn px(h: &Host, x: u32, y: u32) -> Option<(u8, u8, u8, u8)> {
    let m = h.shm.latest()?;
    if m.w != W || m.h != H {
        return None;
    }
    let p = h.shm.pixels(&m);
    let i = ((y * m.w + x) * 4) as usize;
    let c = (p[i + 2], p[i + 1], p[i], p[i + 3]); // BGRA, premultiplied; every probe colour is opaque
    h.shm.still_valid(&m).then_some(c)
}

fn rgb(r: u8, g: u8, b: u8) -> Option<(u8, u8, u8, u8)> {
    Some((r, g, b, 255))
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("forza-i15-data-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn file_value(base: &Path, id: &str, key: &str) -> Option<serde_json::Value> {
    settings::read_file(&settings::settings_path_in(base, id).unwrap()).ok().flatten().and_then(|v| v.get(key).cloned())
}

/// Overlay page: band a = `values.color`, band b = blue by the number of names `onChange` reported.
const OVERLAY: &str = "
const a = document.getElementById('a'), b = document.getElementById('b');
a.style.background = forza.settings.values.color || 'rgb(0,0,255)';   // the first paint already has the saved colour
b.style.background = 'rgb(0,0,0)';
forza.settings.onChange((values, changed) => {
  a.style.background = values.color || 'rgb(0,0,255)';
  b.style.background = 'rgb(0,0,' + (40 * changed.length) + ')';
});
";

/// Settings page: band a mirrors `values.color`; after one second it sets the colour to red and
/// band b says (white / black) whether `values` was already up to date when the Promise resolved.
const SETTINGS_PAGE: &str = "
const a = document.getElementById('a'), b = document.getElementById('b');
a.style.background = forza.settings.values.color || 'rgb(0,0,255)';
forza.settings.onChange((values) => { a.style.background = values.color || 'rgb(0,0,255)'; });
setTimeout(async () => {
  const r = await forza.settings.set({ color: 'rgb(255,0,0)' });
  b.style.background = forza.settings.values.color === 'rgb(255,0,0)' && r.changed[0] === 'color' ? 'rgb(255,255,255)' : 'rgb(0,0,0)';
}, 4000);
";

#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn two_pages_of_one_theme_see_each_others_changes_and_the_file_follows() {
    let base = scratch("two-pages");
    let probe = Probe::new("two", "i15probe", &page(OVERLAY), &page(SETTINGS_PAGE));
    let theme = probe.theme();
    // The saved settings are read when the handle is made: a green page from the first paint.
    std::fs::create_dir_all(settings::settings_dir_in(&base)).unwrap();
    std::fs::write(settings::settings_path_in(&base, "i15probe").unwrap(), r#"{"color":"rgb(0,200,0)"}"#).unwrap();
    let s = Settings::shared_in(&base, "i15probe", false).unwrap();
    let mut rig = Rig::new();
    let overlay = rig.start(1, &theme, Page::Overlay, &s);
    let settings_host = rig.start(2, &theme, Page::Settings, &s);
    let t0 = Instant::now();
    // Both pages' FIRST frame already has the colour (no blue flash first).
    let (mut seen_o, mut seen_s) = (Vec::new(), Vec::new());
    let note = |seen: &mut Vec<_>, c| {
        if let Some(c) = c {
            if seen.last() != Some(&c) {
                seen.push(c);
            }
        }
    };
    rig.until("both pages to show the saved colour", Duration::from_secs(20), || {
        note(&mut seen_o, px(&overlay, 5, 20));
        note(&mut seen_s, px(&settings_host, 5, 20));
        seen_o.contains(&(0, 200, 0, 255)) && seen_s.contains(&(0, 200, 0, 255))
    });
    println!("saved colour on both pages after {:?}; every colour the overlay page showed: {seen_o:?}, the settings page: {seen_s:?}", t0.elapsed());
    let default_blue = (0, 0, 255, 255);
    assert!(!seen_o.contains(&default_blue) && !seen_s.contains(&default_blue), "no frame with the default colour before the saved one");

    // The settings page changes the colour 1 s after it loaded: the OVERLAY page (another helper
    // process) turns red through `onChange`, with one changed name; the Promise resolved after the
    // settings page's own `values` was current (band b white).
    let took = rig.until("the overlay page to turn red", Duration::from_secs(10), || px(&overlay, 5, 20) == rgb(255, 0, 0));
    println!("overlay page red {took:?} after it was seen green");
    rig.until("the settings page's own bands", Duration::from_secs(5), || px(&settings_host, 5, 60) == rgb(255, 255, 255));
    assert_eq!(px(&settings_host, 5, 20), rgb(255, 0, 0));
    assert_eq!(px(&overlay, 5, 60), rgb(0, 0, 40), "onChange got ONE changed name");
    // ... and the file follows, within the save interval.
    rig.until("the file to say red", Duration::from_secs(3), || file_value(&base, "i15probe", "color") == Some(json!("rgb(255,0,0)")));

    // An edit by hand (not by a page): the running overlay follows within about a second.
    let path = settings::settings_path_in(&base, "i15probe").unwrap();
    std::thread::sleep(Duration::from_millis(1100)); // a later mtime than our own save
    let t = Instant::now();
    std::fs::write(&path, r#"{"color":"rgb(0,0,255)","extra":1}"#).unwrap();
    let hand = rig.until("the hand edit to reach the overlay page", Duration::from_secs(5), || px(&overlay, 5, 20) == rgb(0, 0, 255));
    println!("hand edit visible in the overlay page after {hand:?} (poll {:?})", settings::POLL);
    assert!(hand < Duration::from_millis(2500), "{hand:?}");
    rig.until("the settings page too", Duration::from_secs(3), || px(&settings_host, 5, 20) == rgb(0, 0, 255));
    assert_eq!(px(&overlay, 5, 60), rgb(0, 0, 80), "both names changed (color, extra)");
    let _ = t;

    // A page reload (what the test mode does when a theme file changes) keeps the settings.
    overlay.reload();
    let mut shown = Vec::new();
    rig.until("the reloaded overlay page to paint", Duration::from_secs(10), || {
        let c = (px(&overlay, 5, 20), px(&overlay, 5, 60));
        let f = overlay.shm.latest().map(|m| m.frame);
        if shown.last() != Some(&(c, f)) {
            shown.push((c, f));
            println!("after the reload: frame {f:?}, bands a, b = {c:?}");
        }
        c == (rgb(0, 0, 255), rgb(0, 0, 0))
    });

    // Quit: the last value is on disk.
    rig.shutting_down = true;
    drop(overlay);
    drop(settings_host);
    rig.until("the hosts' threads to let go", Duration::from_secs(5), || Arc::strong_count(&s) == 1);
    drop(s);
    assert_eq!(file_value(&base, "i15probe", "color"), Some(json!("rgb(0,0,255)")));
    let _ = std::fs::remove_dir_all(&base);
}

/// A page that floods `settings.set` at about 1000 a second for ten seconds. The app must stay
/// responsive (the event loop keeps answering), write the file only a few times a second, and have
/// the last value on disk after the end.
const FLOOD: &str = "
let n = 0, ok = 0, refused = 0;
const t0 = performance.now();
const tick = setInterval(() => {
  for (let i = 0; i < 10; i++) forza.settings.set('slider', ++n).then(() => ok++, () => refused++);
  if (performance.now() - t0 > 10000) { clearInterval(tick); setTimeout(() => forza.settings.set('final', n).then(() => console.log('FLOOD done n=' + n + ' ok=' + ok + ' refused=' + refused)), 500); }
}, 10);
";

#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn a_flood_of_sets_is_coalesced_and_the_last_value_is_saved() {
    let base = scratch("flood");
    let probe = Probe::new("flood", "i15flood", &page(FLOOD), &page(""));
    let theme = probe.theme();
    let s = Settings::shared_in(&base, "i15flood", false).unwrap();
    let path = settings::settings_path_in(&base, "i15flood").unwrap();
    let mut rig = Rig::new();
    let host = rig.start(1, &theme, Page::Overlay, &s);
    rig.until("the page to run", Duration::from_secs(20), || host.shm.latest().is_some());
    // Watch for ten-odd seconds: count the saves (a save is a rename, so the file's inode changes)
    // and the longest time one turn of the event loop (the overlay thread's job) took.
    let (mut saves, mut last_ino, mut worst_turn) = (0u32, 0u64, Duration::ZERO);
    let start = Instant::now();
    let mut final_seen = false;
    while start.elapsed() < Duration::from_secs(14) {
        let turn = Instant::now();
        rig.pump(5);
        worst_turn = worst_turn.max(turn.elapsed().saturating_sub(Duration::from_millis(5)));
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(&path) {
            if m.ino() != last_ino {
                last_ino = m.ino();
                saves += 1;
            }
        }
        if s.snapshot().values.contains_key("final") {
            final_seen = true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(final_seen, "the flood ended and the page said so");
    let snap = s.snapshot();
    let last = snap.values["slider"].as_u64().unwrap();
    println!("flood: {} revisions in {:?}; saves seen: {saves} ({:.1}/s); worst extra time of one event-loop turn: {worst_turn:?}; last slider value {last}", snap.rev, start.elapsed(), f64::from(saves) / start.elapsed().as_secs_f64());
    assert!(f64::from(saves) / start.elapsed().as_secs_f64() <= 6.0, "at most a handful of writes a second: {saves}");
    assert!(worst_turn < Duration::from_millis(250), "the event loop stayed responsive: {worst_turn:?}");
    rig.shutting_down = true;
    drop(host);
    // The helper's reader thread lets go of the settings a moment after the host: the drop of the
    // last handle is the final save.
    rig.until("the host's threads to let go", Duration::from_secs(5), || Arc::strong_count(&s) == 1);
    drop(s);
    let on_disk = settings::read_file(&path).unwrap().unwrap();
    assert_eq!(on_disk["slider"].as_u64().unwrap(), last, "the last value is on disk after the quit");
    assert_eq!(on_disk["final"], on_disk["slider"], "and so is the last change of all");
    let _ = std::fs::remove_dir_all(&base);
}

/// `window.close()` (and its variants) on the OVERLAY page must not end the helper either: the
/// page calls them, then paints band a green; the rig panics on an `Eof`.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn window_close_on_the_overlay_page_does_not_end_the_helper() {
    let base = scratch("close");
    let script = "const a = document.getElementById('a'); window.close(); self.close(); top.close(); \
                  const i = document.createElement('iframe'); document.body.appendChild(i); i.contentWindow.close(); \
                  setTimeout(() => { window.close(); a.style.background = 'rgb(0,200,0)'; }, 1500);";
    let probe = Probe::new("close", "f286overlayclose", &page(script), &page(""));
    let theme = probe.theme();
    let s = Settings::shared_in(&base, "f286overlayclose", false).unwrap();
    let mut rig = Rig::new();
    let overlay = rig.start(1, &theme, Page::Overlay, &s);
    rig.until("the page to paint green after its close calls", Duration::from_secs(20), || px(&overlay, 5, 20) == rgb(0, 200, 0));
    rig.shutting_down = true;
    drop(overlay);
    drop(s);
    let _ = std::fs::remove_dir_all(&base);
}
