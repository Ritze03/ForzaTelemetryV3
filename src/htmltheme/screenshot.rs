//! `--screenshot <file.png>`: one picture of a theme, with **no display at all** (plan step I8,
//! D16). Docs: `docs/features/themes.md` ("Test mode", "The screenshot's frame rule"),
//! `docs/themes/testing.md`.
//!
//! No window, no Wayland / X connection (the helper runs `ozone-platform=headless`), no UDP, no
//! config load (the data comes from the defaults, so a screenshot does not depend on the machine's
//! settings), nothing written but the PNG. It drives [`Host`] directly: start the helper, wait for
//! the page, send **one** data frame built from [`fake::state_at`], wait until the page has
//! processed it and has stopped repainting, read the picture from the shared memory.
//!
//! **The frame rule** (what "the picture" is), in order:
//!
//! 1. `ready`, then `loaded` (status below 400) from the helper;
//! 2. the data frame is sent, and the helper answers `delivered` once the page's `onData`
//!    handlers have run (`--forza-report-delivery`; stamped with the monotonic clock of the frames);
//! 3. the picture is the newest frame once nothing was painted for [`QUIET`] after the later of
//!    the delivery and the last frame (a page reacting to data paints within a frame or two; the
//!    quiet time also lets a CSS transition end), at most [`SETTLE_MAX`] after the delivery (a page
//!    that animates for ever never goes quiet: its picture is a moment of the animation, and a
//!    warning says so);
//! 4. the whole run has a hard limit of [`HARD_LIMIT`].
//!
//! *Why not "the first frame after the data":* Chromium's pipeline is a frame or two deep, so a
//! frame painted just after the delivery can still show the page as it was before. *Why not just
//! sleep:* a fixed sleep is either too short on a slow machine or wastes seconds on every run.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::calloop::{channel, EventLoop};

use super::data::{ThemeFrame, UserSettings};
use super::fake::{self, Scenario};
use super::host::{Host, HostEvent, Page, READY_TIMEOUT};
use super::manifest::DataKind;
use super::statics::{self, MapState, PowerState, Sources, Statics};
use super::{settings, testmode};
use crate::config::{AppConfig, OverlayConfig};

/// No frame for this long after the data = the page is done painting.
const QUIET: Duration = Duration::from_millis(400);
/// Longest wait for the quiet after the data was delivered.
const SETTLE_MAX: Duration = Duration::from_secs(3);
/// The page must have taken the data this soon after it was sent.
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
/// The whole run, from starting the helper.
const HARD_LIMIT: Duration = Duration::from_secs(40);

pub struct Opts {
    /// An installed id or a folder; `None` = the example.
    pub theme: Option<String>,
    pub scenario: Scenario,
    pub file: PathBuf,
    /// Script time in seconds; `None` = [`default_at`].
    pub at: Option<f64>,
    pub size: (u32, u32),
}

/// Where in a scenario a picture shows something: free roam at 14 s (66 m/s, route running),
/// the race 20 s in (racing, a position and a lap), the drift 16 s in (inside a score burst), the
/// pause in its menu at 5 s; the full loop at its race (50 s).
pub fn default_at(sc: Scenario) -> f64 {
    match sc {
        Scenario::All => Scenario::Race.start_secs() + 20.0,
        Scenario::Freeroam => 14.0,
        Scenario::Race => 20.0,
        Scenario::Drift => 16.0,
        Scenario::Pause => 5.0,
    }
}

#[derive(Default)]
struct Events(Vec<HostEvent>);

/// The data on request the theme asked for goes to the page first (each kind once; the sample, or
/// with `--real-map` the user's own data), then this returns the one data frame (with the race the
/// car is in when the race lines were asked for). Both come from the script time `t` alone.
fn frame_and_statics(host: &Host, state: &fake::FakeState, o: &Opts, t: f64, kinds: &[DataKind], map: &MapState) -> Result<String, String> {
    let mut inputs = state.inputs(UserSettings::default());
    if kinds.contains(&DataKind::RaceLines) {
        inputs.race = Some(match map.layers() {
            Some(l) => fake::race_guess_at(o.scenario, t, &l.races),
            None => super::data::RaceGuess { route: None, certain: false },
        });
    }
    if !kinds.is_empty() {
        let power = PowerState { ordinal: Some(fake::car_ordinal()), curve: fake::power_curve(), forced_induction: true, sample: true };
        let src = Sources { map, nav: &state.nav, power: &power, use_bar: UserSettings::default().use_bar, route_sample: true };
        for (kind, json) in Statics::default().poll(kinds, &src, Instant::now()) {
            host.send_static(kind, &json);
        }
    }
    serde_json::to_string(&ThemeFrame::build(&inputs)).map_err(|e| format!("the data frame: {e}"))
}

/// Take the picture and write the PNG. `Ok` = a summary line for the user.
pub fn run(o: &Opts) -> Result<String, String> {
    crate::config::set_read_only(true);
    testmode::set_page_log(true); // a theme's console output and errors are what the author wants to see
    check_output(&o.file)?;
    let resolved = testmode::resolve_arg(o.theme.as_deref())?;
    let result = take(o, &resolved);
    resolved.cleanup(); // the embedded example's folder, if it was unpacked
    result
}

fn take(o: &Opts, resolved: &testmode::Resolved) -> Result<String, String> {
    let theme = resolved.theme().map_err(|e| e.to_string())?;
    let t = o.at.unwrap_or_else(|| default_at(o.scenario));

    // The data frame, computed up front: it needs nothing from the helper. (With `--real-map` and
    // a theme that asks for the race lines it waits for the map, see `frame_and_statics`.)
    let overlay = Arc::new(OverlayConfig::default());
    let state = fake::state_at(o.scenario, t, &overlay, &AppConfig::default());
    let kinds = theme.manifest.data.clone();
    let mut map = statics::map_state(&kinds, true);
    // The built-in notifications, drawn over the page's picture as the overlay does (see `toasts`).
    let toasts = toasts(&state.snapshot, [o.size.0, o.size.1]);

    let mut el: EventLoop<Events> = EventLoop::try_new().map_err(|e| format!("event loop: {e}"))?;
    let (tx, rx) = channel::channel::<(u64, HostEvent)>();
    el.handle()
        .insert_source(rx, |ev, _, st: &mut Events| {
            if let channel::Event::Msg((_, ev)) = ev {
                st.0.push(ev);
            }
        })
        .map_err(|e| format!("event loop: {}", e.error))?;
    let size = [o.size.0, o.size.1];
    // `host` is dropped on every way out of this function: the helper gets `quit`, is reaped, and
    // its shared memory and profile folder are removed.
    // The theme's settings for the picture: none (its own defaults) or exactly `--settings FILE`,
    // in memory only, so the picture never depends on the machine's saved settings (like the data).
    let initial = match settings::cli_file() {
        Some(p) => settings::read_file(p).map_err(|e| format!("--settings {}: {e}", p.display()))?.unwrap_or_default(),
        None => settings::Values::new(),
    };
    let theme_settings = settings::Settings::in_memory(&theme.manifest.id, initial);
    let host = Host::start_page(1, &theme, Page::Overlay, theme_settings, false, size, tx, true)?;

    let t0 = Instant::now();
    let mut st = Events::default();
    let (mut ready, mut loaded, mut sent) = (false, false, None::<Instant>);
    let mut delivered: Option<Instant> = None;
    let (mut last_frame, mut last_frame_at) = (0u64, Instant::now());
    let mut warned = false;
    loop {
        let now = Instant::now();
        let phase = if !ready {
            "the helper to start"
        } else if !loaded {
            "the page to load"
        } else if delivered.is_none() {
            "the page to take the data"
        } else {
            "the page to settle"
        };
        if now.duration_since(t0) > HARD_LIMIT {
            return Err(format!("gave up after {} s waiting for {phase}", HARD_LIMIT.as_secs()));
        }
        if !ready && now.duration_since(t0) > READY_TIMEOUT {
            return Err(format!("the helper did not start within {} s", READY_TIMEOUT.as_secs()));
        }
        if sent.is_some_and(|s| delivered.is_none() && now.duration_since(s) > DELIVERY_TIMEOUT) {
            return Err(format!("the page did not take the data within {} s", DELIVERY_TIMEOUT.as_secs()));
        }
        el.dispatch(Some(Duration::from_millis(5)), &mut st).map_err(|e| format!("event loop: {e}"))?;
        for ev in st.0.drain(..) {
            match ev {
                HostEvent::Ready => ready = true,
                HostEvent::Loaded(s) if s >= 400 => return Err(format!("the theme's page did not load (status {s})")),
                HostEvent::Loaded(_) => loaded = true,
                HostEvent::Delivered(_) if delivered.is_none() => delivered = Some(Instant::now()),
                HostEvent::Error { kind, msg } => return Err(format!("the page did not run ({kind}: {msg})")),
                HostEvent::Eof => return Err("the helper stopped unexpectedly (see its messages above)".into()),
                HostEvent::Frame | HostEvent::Delivered(_) | HostEvent::Placement | HostEvent::Cursor(_) | HostEvent::Selection(_) | HostEvent::Blocked | HostEvent::Layout(_) => {}
            }
        }
        if loaded && sent.is_none() {
            if matches!(map, MapState::Loading) {
                map = statics::map_state(&kinds, true); // `--real-map`: the game data is still being read
            }
            if !matches!(map, MapState::Loading) {
                let json = frame_and_statics(&host, &state, o, t, &kinds, &map)?;
                host.send_data(&json);
                sent = Some(Instant::now());
            }
        }
        if let Some(m) = host.shm.latest() {
            if m.frame != last_frame {
                last_frame = m.frame;
                last_frame_at = Instant::now();
            }
        }
        let Some(d) = delivered else { continue };
        let since = now.duration_since(d.max(last_frame_at));
        let waited = now.duration_since(d);
        if last_frame != 0 && (since >= QUIET || waited >= SETTLE_MAX) {
            if since < QUIET && !std::mem::replace(&mut warned, true) {
                eprintln!(
                    "warning: the page was still repainting {} s after it got the data (an animation?); the picture is a moment of it",
                    SETTLE_MAX.as_secs()
                );
            }
            let m = host.shm.latest().ok_or("no picture")?;
            if [m.w, m.h] != size {
                continue; // a frame of another size cannot be (the size is fixed), but never write one
            }
            // Copy the bytes first, convert after: the copy is quick enough that a page that still
            // repaints rarely tears it, and a torn one is simply tried again with the next frame.
            let mut raw = host.shm.pixels(&m).to_vec();
            if !host.shm.still_valid(&m) {
                continue;
            }
            if let Some(t) = &toasts {
                over_premultiplied(&mut raw, t);
            }
            let rgba = to_rgba(&raw);
            write_png(&o.file, m.w, m.h, &rgba)?;
            return Ok(format!(
                "Wrote {} ({}x{}, theme \"{}\", scenario {}, at {t:.1} s)",
                o.file.display(),
                m.w,
                m.h,
                theme.manifest.id,
                o.scenario.name()
            ));
        }
    }
}

/// The built-in notifications of the scenario at the script time of `snap`, as the overlay draws
/// them over a theme (`overlay::notifications_picture`: premultiplied RGBA, same top-down rows as
/// the page's picture, which is BGRA). `None` = none are showing, or this machine has no GL (the
/// picture is then the theme alone and a warning says so). *Why here and not in the page:* the
/// picture is what the game would show, and the app draws the notifications itself with either
/// renderer.
#[cfg(target_os = "linux")]
fn toasts(snap: &crate::overlay::snapshot::HudSnapshot, size: [u32; 2]) -> Option<Vec<u8>> {
    match crate::overlay::notifications_picture(size, snap, snap.built_at) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("warning: the app's own notifications are left out of the picture (no GL for them: {e})");
            None
        }
    }
}

/// Windows has no `--screenshot` run with GL here: the theme's picture alone.
#[cfg(not(target_os = "linux"))]
fn toasts(_: &crate::overlay::snapshot::HudSnapshot, _: [u32; 2]) -> Option<Vec<u8>> {
    None
}

/// `over` (premultiplied RGBA) laid over `page` (premultiplied BGRA, the helper's bytes), in
/// place: `out = over + page * (1 - over alpha)` per channel, which stays premultiplied.
fn over_premultiplied(page: &mut [u8], over: &[u8]) {
    for (p, o) in page.chunks_exact_mut(4).zip(over.chunks_exact(4)) {
        let a = u32::from(o[3]);
        if a == 0 {
            continue;
        }
        let mix = |page: u8, over: u8| (u32::from(over) + (u32::from(page) * (255 - a) + 127) / 255).min(255) as u8;
        // page is B, G, R, A; over is R, G, B, A
        (p[0], p[1], p[2], p[3]) = (mix(p[0], o[2]), mix(p[1], o[1]), mix(p[2], o[0]), mix(p[3], o[3]));
    }
}

/// The folder of the output file must exist, and the file must not be a folder (the `.png` name is
/// checked by the command-line parser).
fn check_output(file: &Path) -> Result<(), String> {
    if file.is_dir() {
        return Err(format!("\"{}\" is a folder", file.display()));
    }
    let parent = match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(format!("the folder \"{}\" does not exist", parent.display()));
    }
    Ok(())
}

/// Chromium's premultiplied BGRA to the straight RGBA a PNG holds: each colour channel divided by
/// the alpha (rounded), a fully transparent pixel is all zero.
fn to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bgra.len());
    for p in bgra.chunks_exact(4) {
        let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
        match a {
            0 => out.extend_from_slice(&[0, 0, 0, 0]),
            255 => out.extend_from_slice(&[r, g, b, 255]),
            a => {
                let un = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                out.extend_from_slice(&[un(r), un(g), un(b), a]);
            }
        }
    }
    out
}

/// Write beside the target and rename, so a failure never leaves a half-written file.
fn write_png(file: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let r = image::save_buffer_with_format(&tmp, rgba, w, h, image::ColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|e| format!("cannot write {}: {e}", file.display()))
        .and_then(|()| std::fs::rename(&tmp, file).map_err(|e| format!("cannot write {}: {e}", file.display())));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_bgra_becomes_straight_rgba() {
        // opaque, transparent, half-transparent (premultiplied g 100 at alpha 128 = 199 straight, b 50 = 100, r 25 = 50)
        let bgra = [10, 20, 30, 255, 7, 7, 7, 0, 50, 100, 25, 128];
        assert_eq!(to_rgba(&bgra), [30, 20, 10, 255, 0, 0, 0, 0, 50, 199, 100, 128]);
        // never above 255, even for an inconsistent premultiplied value
        assert_eq!(to_rgba(&[255, 0, 0, 10]), [0, 0, 255, 10]);
    }

    #[test]
    fn a_notification_is_laid_over_the_page_picture() {
        // page: opaque blue, transparent, half-transparent red (BGRA, premultiplied)
        let mut page = [255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 100, 200];
        // over: transparent, opaque green, half-transparent white (RGBA, premultiplied)
        let over = [0, 0, 0, 0, 0, 255, 0, 255, 128, 128, 128, 128];
        over_premultiplied(&mut page, &over);
        assert_eq!(page[..4], [255, 0, 0, 255], "nothing over it: unchanged");
        assert_eq!(page[4..8], [0, 255, 0, 255], "opaque: replaces the page");
        // 128 + 0 * 0.5, 128 + 0, 128 + 100 * 127 / 255 = 178, alpha 128 + 200 * 127 / 255 = 228
        assert_eq!(page[8..], [128, 128, 178, 228]);
    }

    #[test]
    fn output_path_is_checked_before_anything_starts() {
        assert!(check_output(Path::new("/no/such/dir/a.png")).unwrap_err().contains("does not exist"));
        assert!(check_output(Path::new("/")).is_err());
        assert!(check_output(Path::new("a.PNG")).is_ok());
    }

    #[test]
    fn the_default_times_show_something_in_every_scenario() {
        let (overlay, app) = (Arc::new(OverlayConfig::default()), AppConfig::default());
        for sc in Scenario::LIST {
            let st = fake::state_at(sc, default_at(sc), &overlay, &app);
            let v = serde_json::to_value(ThemeFrame::build(&st.inputs(UserSettings::default()))).unwrap();
            match sc {
                Scenario::Freeroam => assert!(v["extras"]["speed"].as_f64().unwrap() > 100.0, "{sc:?}"),
                Scenario::Race | Scenario::All => {
                    assert!(v["extras"]["position"].as_i64().unwrap_or(0) > 0, "{sc:?}");
                    assert!(v["extras"]["speed"].as_f64().unwrap() > 100.0, "{sc:?}");
                }
                Scenario::Drift => {
                    assert_eq!(v["hud"]["mode"], "drift");
                    assert!(v["hud"]["drift"]["score"].as_f64().unwrap() > 0.0);
                }
                Scenario::Pause => {}
            }
        }
    }
}
