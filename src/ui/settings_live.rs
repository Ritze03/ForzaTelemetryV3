//! Live check of the forwarding into a theme's settings page (plan step I16), against the real
//! helper (`#[ignore]`: needs `forza-web` and a Chromium runtime). The events go through
//! [`Forwarder::translate`] and [`PageRunner`], the code the Theme page uses; a probe page of fixed
//! layout reports what it received into the theme's settings, which the test reads from the shared
//! handle and from the file. Run:
//!
//! ```text
//! FORZA_WEB_BIN=<target>/debug/forza-web FORZA_WEB_RUNTIME=<runtime folder> \
//! FORZA_DATA_DIR=<a scratch folder> TMPDIR=<not /tmp> \
//!   cargo test settings_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Also here (F286): the REAL example theme's settings page (swatch click, typed hex), the
//! `window.close()` variants, and a page stuck in `while (true) {}` while the runner is dropped.
//! `FORZA_LIVE_PNG_DIR=<folder>` makes the example test write pictures of the page there.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use serde_json::json;

use crate::htmltheme::host::PageFrame;
use crate::htmltheme::page::{Input, Layout, PageRunner, PageState, Spec};
use crate::htmltheme::settings::{self, Settings};
use crate::ui::settings_view::{follow_height, Forwarder, FrameIn, Room};

const ID: &str = "i16probe";

/// Fixed layout, CSS px from the page's top left: checkbox (20,20) 30x30, swatch button
/// (240,20) 60x30, range (20,70) 200x24 (0..100), text field (20,110) 200x28, a 1500 px tall body.
const PAGE: &str = "<!doctype html><meta charset=utf-8><style>
  html,body{margin:0;background:#191c1f;color:#eee;font:14px sans-serif} body{height:1500px;position:relative}
  #c,#sw,#r,#t{position:absolute;margin:0;box-sizing:border-box}
  #c{left:20px;top:20px;width:30px;height:30px} #sw{left:240px;top:20px;width:60px;height:30px}
  #r{left:20px;top:70px;width:200px;height:24px} #t{left:20px;top:110px;width:200px;height:28px}
  </style>
  <input id=c type=checkbox><button id=sw>red</button><input id=r type=range min=0 max=100 value=0><input id=t type=text>
  <script>
  const set = (k, v) => forza.settings.set(k, v);
  c.oninput = () => set('check', c.checked);
  sw.onclick = () => set('color', 'red');
  r.oninput = () => set('range', Number(r.value));
  t.oninput = () => set('text', t.value);
  c.onmouseenter = () => set('hover', true); c.onmouseleave = () => set('hover', false);
  onscroll = () => set('scrolled', Math.round(scrollY));
  </script>";

struct Rig {
    runner: PageRunner,
    fw: Forwarder,
    rect: Rect,
    settings: Arc<Settings>,
    t: f64,
    /// The newest picture seen by [`Rig::grab`].
    last: Option<PageFrame>,
}

impl Rig {
    /// Feed one frame's events the way the Theme page does.
    fn frame(&mut self, events: Vec<Event>, pointer: Pos2) {
        self.t += 0.1;
        let rect = self.rect;
        let mut out = Vec::new();
        // The scroll room is the page's own newest report, as in the Theme page.
        let room = self.runner.layout().map(|l| Room { up: l.up, down: l.down });
        let o = self.fw.translate(&FrameIn { events: &events, rect, pointer: Some(pointer), time: self.t, room }, &|p| rect.contains(p), &mut out);
        for i in out {
            self.runner.input(i);
        }
        if o.copy.is_some() {
            self.runner.input(Input::Copy);
        }
        std::thread::sleep(Duration::from_millis(60));
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + vec2(x, y)
    }

    fn click(&mut self, x: f32, y: f32) {
        let p = self.at(x, y);
        let b = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![Event::PointerMoved(p)], p);
        self.frame(vec![b(true)], p);
        self.frame(vec![b(false)], p);
    }

    /// Take the pictures the page paints for a moment and keep the newest.
    fn grab(&mut self) {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(500) {
            if let Some(f) = self.runner.take_frame() {
                self.last = Some(f);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// The middle (CSS px, scale 1) of the pixels of exactly this colour in the newest picture.
    fn find(&self, rgb: [u8; 3]) -> Option<(f32, f32)> {
        let f = self.last.as_ref()?;
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for (i, p) in f.rgba.chunks_exact(4).enumerate() {
            if p[..3] == rgb {
                let (x, y) = (i as u32 % f.w, i as u32 / f.w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x0 != u32::MAX).then(|| ((x0 + x1) as f32 / 2.0, (y0 + y1) as f32 / 2.0))
    }

    fn save_png(&self, name: &str) {
        let (Some(f), Some(dir)) = (&self.last, std::env::var_os("FORZA_LIVE_PNG_DIR")) else { return };
        let _ = std::fs::create_dir_all(&dir);
        let file = std::path::Path::new(&dir).join(name);
        image::save_buffer(&file, &f.rgba, f.w, f.h, image::ColorType::Rgba8).unwrap();
        println!("picture: {}", file.display());
    }

    fn key(&mut self, k: Key) {
        let p = self.fw_pointer();
        let ev = |pressed| Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: Modifiers::NONE };
        self.frame(vec![ev(true), ev(false)], p);
    }

    fn fw_pointer(&self) -> Pos2 {
        self.rect.center()
    }

    fn value(&self, key: &str) -> Option<serde_json::Value> {
        self.settings.snapshot().values.get(key).cloned()
    }

    fn until(&self, what: &str, f: impl Fn(&Rig) -> bool) {
        let t0 = Instant::now();
        while !f(self) {
            assert!(t0.elapsed() < Duration::from_secs(8), "timed out waiting for {what}; settings now: {:?}", self.settings.snapshot().values);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Remove the probe theme when the test ends, however it ends.
struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn clicks_wheel_and_typing_forwarded_to_the_settings_page_change_settings() {
    let dir = crate::htmltheme::themes_dir().join(ID);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("theme.json"), json!({"id": ID, "name": "Probe", "version": "1", "pages": {"overlay": "index.html", "settings": "settings.html"}, "data": []}).to_string()).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><title>o</title>").unwrap();
    std::fs::write(dir.join("settings.html"), PAGE).unwrap();
    let _cleanup = Cleanup(dir.clone());

    let runner = PageRunner::new(Arc::new(|| {})).unwrap();
    runner.start(Spec { theme: ID.into(), allow_network: false, size: [360, 300], scale: 1.0 });
    let t0 = Instant::now();
    let mut got_frame = false;
    while !got_frame {
        assert!(t0.elapsed() < Duration::from_secs(25), "no picture; state {:?}", runner.state());
        if let PageState::Failed(why) = runner.state() {
            panic!("the page failed: {why}");
        }
        got_frame = runner.take_frame().is_some_and(|f| (f.w, f.h) == (360, 300));
        std::thread::sleep(Duration::from_millis(20));
    }
    println!("first picture after {:?}", t0.elapsed());
    let mut rig = Rig { runner, fw: Forwarder::default(), rect: Rect::from_min_size(Pos2::new(40.0, 60.0), vec2(360.0, 300.0)), settings: Settings::shared(ID).unwrap(), t: 0.0, last: None };

    // Hover: entering and leaving the checkbox (the page's mouseenter / mouseleave).
    let on_c = rig.at(35.0, 35.0);
    rig.frame(vec![Event::PointerMoved(on_c)], on_c);
    rig.until("hover on", |r| r.value("hover") == Some(json!(true)));
    let off = rig.at(150.0, 200.0);
    rig.frame(vec![Event::PointerMoved(off)], off);
    rig.until("hover off", |r| r.value("hover") == Some(json!(false)));

    // A click on the checkbox toggles it, and gives the page the keyboard.
    rig.click(35.0, 35.0);
    rig.until("checkbox", |r| r.value("check") == Some(json!(true)));
    assert!(rig.fw.focused);
    // A click on the button.
    rig.click(270.0, 35.0);
    rig.until("button", |r| r.value("color") == Some(json!("red")));
    // A click in the middle of the range sets about half (the thumb is 16 px wide).
    rig.click(120.0, 82.0);
    rig.until("range", |r| r.value("range").and_then(|v| v.as_f64()).is_some_and(|v| (40.0..=60.0).contains(&v)));
    println!("range value after one click in the middle: {:?}", rig.value("range"));

    // Typing: click into the text field, type with umlauts and euro, then one Backspace.
    rig.click(100.0, 124.0);
    let p = rig.at(100.0, 124.0);
    let key = |k: Key, pressed| Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers: Modifiers::NONE };
    rig.frame(vec![key(Key::A, true), Event::Text("a".into()), key(Key::A, false)], p);
    rig.frame(vec![Event::Text("Gr\u{f6}\u{df}e \u{20ac}".into())], p);
    rig.until("typed text", |r| r.value("text") == Some(json!("aGr\u{f6}\u{df}e \u{20ac}")));
    rig.frame(vec![key(Key::Backspace, true), key(Key::Backspace, false)], p);
    rig.until("backspace", |r| r.value("text") == Some(json!("aGr\u{f6}\u{df}e ")));
    // A paste is typed in.
    rig.frame(vec![Event::Paste("Paste".into())], p);
    rig.until("paste", |r| r.value("text") == Some(json!("aGr\u{f6}\u{df}e Paste")));
    // Escape gives the keys back and is not typed or forwarded; later typing does not arrive.
    rig.frame(vec![key(Key::Escape, true), key(Key::Escape, false)], p);
    assert!(!rig.fw.focused);
    rig.frame(vec![Event::Text("NOPE".into())], p);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.value("text"), Some(json!("aGr\u{f6}\u{df}e Paste")), "typing after Escape must not reach the page");

    // The wheel over the page scrolls it: 3 notches down is about 180 px.
    let w = rig.at(150.0, 250.0);
    rig.frame(vec![Event::PointerMoved(w)], w);
    rig.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -3.0), modifiers: Modifiers::NONE }], w);
    rig.until("scroll", |r| r.value("scrolled").and_then(|v| v.as_f64()).is_some_and(|v| v > 50.0));
    println!("scrolled to {:?}", rig.value("scrolled"));
    // A wheel with the pointer outside the page goes nowhere (Chromium's scroll animation ends first).
    std::thread::sleep(Duration::from_millis(800));
    println!("scrolled to {:?} when it came to rest", rig.value("scrolled"));
    let before = rig.value("scrolled");
    let out = Pos2::new(5.0, 5.0);
    rig.frame(vec![Event::PointerMoved(out), Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -3.0), modifiers: Modifiers::NONE }], out);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.value("scrolled"), before);

    // The file has the last values.
    rig.settings.flush();
    let path = rig.settings.path().expect("a settings file").to_path_buf();
    let file = settings::read_file(&path).unwrap().unwrap();
    assert_eq!(file.get("text"), Some(&json!("aGr\u{f6}\u{df}e Paste")));
    assert_eq!(file.get("check"), Some(&json!(true)));
    assert_eq!(file.get("color"), Some(&json!("red")));
    // Dropping the runner stops the helper; the probe's settings file goes with the test.
    drop(rig);
    let _ = std::fs::remove_file(path);
}

/// Start the settings page of the theme `id` (already in the themes folder) and wait for its first picture.
fn start(id: &str, size: [u32; 2]) -> Rig {
    let runner = PageRunner::new(Arc::new(|| {})).unwrap();
    runner.start(Spec { theme: id.into(), allow_network: false, size, scale: 1.0 });
    let t0 = Instant::now();
    let mut first = None;
    loop {
        assert!(t0.elapsed() < Duration::from_secs(25), "no picture; state {:?}", runner.state());
        if let PageState::Failed(why) = runner.state() {
            panic!("the page failed: {why}");
        }
        match runner.take_frame() {
            Some(f) if (f.w, f.h) == (size[0], size[1]) => {
                first = Some(f);
                break;
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let rect = Rect::from_min_size(Pos2::new(40.0, 60.0), vec2(size[0] as f32, size[1] as f32));
    Rig { runner, fw: Forwarder::default(), rect, settings: Settings::shared(id).unwrap(), t: 0.0, last: first }
}

/// Install a throw-away theme whose settings page is `page`.
fn probe_theme(id: &str, page: &str) -> Cleanup {
    let dir = crate::htmltheme::themes_dir().join(id);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("theme.json"), json!({"id": id, "name": "Probe", "version": "1", "pages": {"overlay": "index.html", "settings": "settings.html"}, "data": []}).to_string()).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><title>o</title>").unwrap();
    std::fs::write(dir.join("settings.html"), page).unwrap();
    Cleanup(dir)
}

/// The REAL example theme's settings page (the embedded files, as installed by the app): a click on
/// a colour swatch changes the `accent` setting, a hex value typed into the field is validated and
/// saved only when valid. Set `FORZA_LIVE_PNG_DIR` to also get pictures of the page.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn the_example_page_sets_its_colour_by_swatch_and_by_typed_hex() {
    crate::htmltheme::install_example().unwrap_or_else(|e| panic!("install the example: {e}"));
    let _cleanup = Cleanup(crate::htmltheme::themes_dir().join("example"));
    let mut rig = start("example", [520, 420]);
    rig.grab();
    rig.save_png("example-settings-default.png");
    // The swatches are plain buttons: find the red one by its colour and click it.
    let (x, y) = rig.find([0xe5, 0x53, 0x4b]).expect("the red swatch is in the picture");
    println!("red swatch at ({x}, {y})");
    rig.click(x, y);
    rig.until("the red swatch to set the accent", |r| r.value("accent") == Some(json!("#e5534b")));
    rig.grab();
    rig.save_png("example-settings-red.png");
    // Tab moves the keyboard focus on to the next swatch (purple): its ring shows.
    rig.key(Key::Tab);
    rig.grab();
    rig.save_png("example-settings-focus.png");
    // The purple swatch is the last one: Tab moves on from it to the hex field, which then has
    // its text selected.
    let (px, py) = rig.find([0xc6, 0x78, 0xdd]).expect("the purple swatch");
    rig.click(px, py);
    rig.until("the purple swatch", |r| r.value("accent") == Some(json!("#c678dd")));
    rig.key(Key::Tab);
    rig.frame(vec![Event::Text("#0f0".into())], rig.fw_pointer());
    rig.until("a typed #rgb to be saved as #rrggbb", |r| r.value("accent") == Some(json!("#00ff00")));
    // An invalid value is not saved: the setting stays, the field shows it as invalid.
    rig.frame(vec![Event::Text("x".into())], rig.fw_pointer());
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(rig.value("accent"), Some(json!("#00ff00")), "'#0f0x' must not be saved");
    rig.grab();
    rig.save_png("example-settings-invalid.png");
    // Another colour typed over it (select all, then type); upper case is stored in one spelling.
    let p = rig.fw_pointer();
    let ctrl_a = |pressed| Event::Key { key: Key::A, physical_key: Some(Key::A), pressed, repeat: false, modifiers: Modifiers::CTRL };
    rig.frame(vec![ctrl_a(true), ctrl_a(false)], p);
    rig.frame(vec![Event::Text("#ABCDEF".into())], p);
    rig.until("an upper-case hex", |r| r.value("accent") == Some(json!("#abcdef")));
    rig.grab();
    rig.save_png("example-settings-typed.png");
    // The page is still alive and the file has the last value.
    assert!(matches!(rig.runner.state(), PageState::Running { .. }), "{:?}", rig.runner.state());
    rig.settings.flush();
    let path = rig.settings.path().expect("a settings file").to_path_buf();
    let file = settings::read_file(&path).unwrap().unwrap();
    assert_eq!(file.get("accent"), Some(&json!("#abcdef")));
    drop(rig);
    let _ = std::fs::remove_file(path);
}

/// `window.close()` in every variant must not end the helper. The page calls them all, then sets
/// `closed`; the test then clicks a button of the page: it still answers.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn window_close_in_a_page_does_not_end_the_helper() {
    let id = "f286close";
    let _cleanup = probe_theme(
        id,
        "<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#191c1f}button{position:absolute;left:20px;top:20px;width:80px;height:30px}</style>
         <button id=b>ok</button>
         <iframe id=f style='position:absolute;left:0;top:100px;width:50px;height:50px'></iframe>
         <script>
         const r = {};
         const t = (n, f) => { try { f(); r[n] = 'ran'; } catch (e) { r[n] = 'threw ' + e; } };
         t('window.close', () => window.close());
         t('self.close', () => self.close());
         t('top.close', () => top.close());
         t('parent.close', () => parent.close());
         t('iframe', () => f.contentWindow.close());
         t('fresh iframe', () => { const i = document.createElement('iframe'); document.body.appendChild(i); i.contentWindow.close(); });
         t('prototype', () => Window.prototype.close.call(window));
         t('delete then call', () => { delete window.close; window.close(); });
         t('overwritten', () => { window.close = () => {}; });
         setTimeout(() => forza.settings.set({ closed: JSON.stringify(r) }), 500);
         b.onclick = () => forza.settings.set({ answered: 1 });
         </script>",
    );
    let mut rig = start(id, [300, 200]);
    rig.until("the page to report", |r| r.value("closed").is_some());
    println!("close variants: {:?}", rig.value("closed"));
    std::thread::sleep(Duration::from_millis(1500)); // a close that worked would have ended the helper by now
    rig.click(60.0, 35.0);
    rig.until("the page to answer a click after the close calls", |r| r.value("answered") == Some(json!(1)));
    assert!(matches!(rig.runner.state(), PageState::Running { .. }), "the helper is still there: {:?}", rig.runner.state());
    let path = rig.settings.path().expect("a settings file").to_path_buf();
    drop(rig);
    let _ = std::fs::remove_file(path);
}

/// A page stuck in `while (true) {}`: dropping the runner (the app quitting, or the card leaving
/// the screen for good) must not wait for it.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn a_hung_page_does_not_hold_up_stopping_the_runner() {
    let id = "f286hung";
    let _cleanup = probe_theme(
        id,
        "<!doctype html><meta charset=utf-8><body style='background:#191c1f'><script>setTimeout(() => { forza.settings.set({ hung: 1 }); while (true) {} }, 500);</script>",
    );
    let rig = start(id, [300, 200]);
    rig.until("the page to hang", |r| r.value("hung") == Some(json!(1)));
    std::thread::sleep(Duration::from_millis(500));
    let path = rig.settings.path().expect("a settings file").to_path_buf();
    let t = Instant::now();
    drop(rig);
    let took = t.elapsed();
    println!("dropping the runner of a hung page took {took:?}");
    let _ = std::fs::remove_file(path);
    assert!(took < Duration::from_millis(1500), "stopping waited for the page: {took:?}");
}

// ---- the page's height and the wheel (row 288) -----------------------------------------------

/// Wait until the page's layout report satisfies `f`, and return it.
fn wait_layout(rig: &Rig, what: &str, f: impl Fn(Layout) -> bool) -> Layout {
    let t0 = Instant::now();
    loop {
        if let Some(l) = rig.runner.layout().filter(|l| f(*l)) {
            return l;
        }
        assert!(t0.elapsed() < Duration::from_secs(8), "timed out waiting for {what}; the newest report: {:?}", rig.runner.layout());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Resize the page the way the Theme page does after it chose another height.
fn resize(rig: &mut Rig, size: [u32; 2]) {
    rig.runner.resize(size, 1.0);
    rig.rect = Rect::from_min_size(rig.rect.min, vec2(size[0] as f32, size[1] as f32));
}

/// A wheel turn of `notches` lines (positive = down: the content moves up) over the page.
fn wheel(rig: &mut Rig, notches: f32) {
    let p = rig.at(150.0, 150.0);
    rig.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -notches), modifiers: Modifiers::NONE }], p);
}

/// Remove the settings file a probe page made.
fn finish(rig: Rig) {
    let path = rig.settings.path().map(|p| p.to_path_buf());
    drop(rig);
    if let Some(p) = path {
        let _ = std::fs::remove_file(p);
    }
}

/// A short page reports its own height, the card uses it, and at that height the page reports it again
/// (so nothing more changes); a page with no room to scroll says so and the wheel is left to the tab.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn a_short_page_reports_its_height_and_leaves_the_wheel_to_the_tab() {
    let id = "c288short";
    let _cleanup = probe_theme(id, "<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#191c1f}</style><div style='height:300px'></div><script>onscroll = () => forza.settings.set('scrolled', 1);</script>");
    let mut rig = start(id, [400, 360]);
    let l = wait_layout(&rig, "the first report", |l| l.h > 0);
    println!("short page report: {l:?}");
    assert_eq!((l.h, l.up, l.down), (300, false, false));
    let mut grown = 0;
    assert_eq!(follow_height(360, l.h, 630, &mut grown), 300, "the card shrinks to the page");
    // At the new height the page reports 300 again: the rule has nothing to do.
    resize(&mut rig, [400, 300]);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.runner.layout().map(|l| l.h), Some(300));
    assert_eq!(follow_height(300, 300, 630, &mut grown), 300);
    // The wheel: no room either way, so nothing is forwarded and the tab keeps the turn.
    let room = rig.runner.layout().map(|l| Room { up: l.up, down: l.down });
    assert_eq!(room, Some(Room { up: false, down: false }));
    wheel(&mut rig, 3.0);
    assert!(rig.fw.pass_wheel, "a page that cannot scroll leaves the wheel to the tab");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rig.value("scrolled"), None, "the page did not get the wheel");
    finish(rig);
}

/// A tall page: the report is its full height, the card caps it, the wheel scrolls inside while there
/// is room and is left to the tab at the end (and at the top for a turn up).
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn a_tall_page_is_capped_and_the_wheel_scrolls_inside_until_its_end() {
    let id = "c288tall";
    let _cleanup = probe_theme(id, "<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#191c1f}body{height:1000px}</style><script>onscroll = () => forza.settings.set('scrolled', Math.round(scrollY));</script>");
    let mut rig = start(id, [400, 360]);
    let l = wait_layout(&rig, "the first report", |l| l.h > 0);
    println!("tall page report: {l:?}");
    assert_eq!((l.h, l.up, l.down), (1000, false, true));
    let mut grown = 0;
    assert_eq!(follow_height(360, l.h, 500, &mut grown), 500, "capped at the maximum");
    resize(&mut rig, [400, 500]);
    // Room down: the wheel goes to the page and scrolls it.
    wheel(&mut rig, 3.0);
    assert!(!rig.fw.pass_wheel);
    rig.until("the page to scroll", |r| r.value("scrolled").and_then(|v| v.as_f64()).is_some_and(|v| v > 50.0));
    // Scrolled to the end: no room down any more (the report follows), the next turn down is the tab's.
    for _ in 0..12 {
        wheel(&mut rig, 5.0);
    }
    let l = wait_layout(&rig, "the page at its end", |l| !l.down && l.up);
    println!("report at the end: {l:?}");
    assert_eq!(l.h, 1000, "scrolling does not change the content height");
    std::thread::sleep(Duration::from_millis(900));
    let at_end = rig.value("scrolled").and_then(|v| v.as_f64());
    wheel(&mut rig, 3.0);
    assert!(rig.fw.pass_wheel, "at its end the page leaves a turn down to the tab");
    // ... while a turn up is still the page's.
    wheel(&mut rig, -3.0);
    assert!(!rig.fw.pass_wheel);
    rig.until("the page to scroll back up", |r| r.value("scrolled").and_then(|v| v.as_f64()) < at_end);
    finish(rig);
}

/// A page that fills its view (`min-height: 100vh`) reports the view's height whatever it is: the rule
/// never raises the card from that, so the two do not chase each other.
#[test]
#[ignore = "needs the forza-web helper and a Chromium runtime (see the module doc)"]
fn a_page_that_fills_its_view_does_not_make_the_card_grow() {
    let id = "c288fill";
    let _cleanup = probe_theme(id, "<!doctype html><meta charset=utf-8><style>html,body{margin:0;background:#191c1f}body{min-height:100vh}</style><div style='height:200px'></div><script>forza.settings.set('x', 1);</script>");
    let mut rig = start(id, [400, 360]);
    let l = wait_layout(&rig, "the first report", |l| l.h > 0);
    println!("100vh page report at 360: {l:?}");
    assert_eq!(l.h, 360);
    let mut grown = 0;
    assert_eq!(follow_height(360, l.h, 630, &mut grown), 360);
    // Whatever height the card has, the report equals it: no growth, however often.
    let mut h = 360;
    for next in [420, 500, 300] {
        resize(&mut rig, [400, next]);
        wait_layout(&rig, "the report at the new height", |l| l.h == next);
        h = follow_height(h, next, 630, &mut grown);
    }
    assert_eq!(h, 300, "it follows the card; it never asks for more");
    assert_eq!(grown, 0);
    finish(rig);
}
