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

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use serde_json::json;

use crate::htmltheme::page::{Input, PageRunner, PageState, Spec};
use crate::htmltheme::settings::{self, Settings};
use crate::ui::settings_view::{Forwarder, FrameIn};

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
}

impl Rig {
    /// Feed one frame's events the way the Theme page does.
    fn frame(&mut self, events: Vec<Event>, pointer: Pos2) {
        self.t += 0.1;
        let rect = self.rect;
        let mut out = Vec::new();
        let o = self.fw.translate(&FrameIn { events: &events, rect, pointer: Some(pointer), time: self.t }, &|p| rect.contains(p), &mut out);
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
    let mut rig = Rig { runner, fw: Forwarder::default(), rect: Rect::from_min_size(Pos2::new(40.0, 60.0), vec2(360.0, 300.0)), settings: Settings::shared(ID).unwrap(), t: 0.0 };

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
