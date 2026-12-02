//! A theme's settings page shown inside the app (plan step I16, D5, D13): the helper process that
//! renders it, run off the UI thread, and the input that is forwarded to it.
//!
//! The Theme page (`ui/settings_view.rs`) owns one [`PageRunner`]. The UI thread only ever does
//! four things with it, none of which waits for anything: send a command (an unbounded channel),
//! read the state, take the newest picture, take the cursor. Everything that can take time lives
//! on the runner's own thread: starting the helper (resolving files, creating the shared memory,
//! spawning), reading frames out of the shared memory, and above all stopping it ([`Host`]'s drop
//! waits up to 3 s for the helper to exit). A page that hangs or floods costs that thread, never a
//! frame of the UI.
//!
//! Security: the page runs in the same helper, with the same restrictions, as the overlay page
//! (own files only, the network only with the per-theme grant, Chromium's sandbox); this module
//! adds only a channel *to* it, [`Input`], whose every number is validated again by the helper.
//! What comes back (pictures, the cursor, the selection) is untrusted and treated as data.
//! The design and the *why*: `docs/features/themes.md`, "The settings page in the Theme page (I16)".

use std::sync::{Arc, Mutex};
use std::time::Instant;

use smithay_client_toolkit::reexports::calloop::{channel, EventLoop};

pub use super::host::Layout;
use super::host::{Host, HostEvent, Page, PageCursor, PageFrame, READY_TIMEOUT};
use super::settings::Settings;
use crate::i18n::tr;

/// `cef_event_flags_t` bits of [`Input`]'s `mods` (the helper masks everything else away).
pub mod mods {
    pub const SHIFT: u32 = 1 << 1;
    pub const CTRL: u32 = 1 << 2;
    pub const ALT: u32 = 1 << 3;
    pub const LEFT_BUTTON: u32 = 1 << 4;
    pub const MIDDLE_BUTTON: u32 = 1 << 5;
    pub const RIGHT_BUTTON: u32 = 1 << 6;
    pub const REPEAT: u32 = 1 << 13;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// One event for the page. Coordinates are CSS px from the page's top left corner; `mods` as in
/// [`mods`]. [`Input::line`] is the helper's command line for it (`docs/features/themes.md`,
/// "Input for a settings page").
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    MouseMove { x: f32, y: f32, mods: u32 },
    MouseButton { x: f32, y: f32, button: Button, down: bool, clicks: u8, mods: u32 },
    MouseLeave { mods: u32 },
    /// Scroll by `dx`, `dy` CSS px; positive `dy` moves the content down (scrolls towards its top).
    Wheel { x: f32, y: f32, dx: f32, dy: f32, mods: u32 },
    /// `vk` is a Windows virtual-key code, `native` the platform scancode (0 = unknown).
    Key { down: bool, vk: u8, native: u16, mods: u32 },
    /// A typed character (after the key that made it).
    Char { ch: char, mods: u32 },
    /// The page gains or loses keyboard focus.
    Focus(bool),
    /// Ask for the selected text (answered by [`PageRunner::take_selection`]).
    Copy,
}

impl Input {
    /// The helper's stdin line. Numbers only ever come out of `{}` of a finite f32 here, never of text.
    pub fn line(&self) -> String {
        let n = |v: f32| if v.is_finite() { v } else { 0.0 };
        match *self {
            Input::MouseMove { x, y, mods } => format!(r#"{{"t":"mouse_move","x":{:.1},"y":{:.1},"m":{mods}}}"#, n(x), n(y)),
            Input::MouseButton { x, y, button, down, clicks, mods } => {
                let b = match button {
                    Button::Left => "left",
                    Button::Middle => "middle",
                    Button::Right => "right",
                };
                format!(r#"{{"t":"mouse_button","x":{:.1},"y":{:.1},"b":"{b}","down":{down},"n":{clicks},"m":{mods}}}"#, n(x), n(y))
            }
            Input::MouseLeave { mods } => format!(r#"{{"t":"mouse_leave","m":{mods}}}"#),
            Input::Wheel { x, y, dx, dy, mods } => format!(r#"{{"t":"wheel","x":{:.1},"y":{:.1},"dx":{:.1},"dy":{:.1},"m":{mods}}}"#, n(x), n(y), n(dx), n(dy)),
            Input::Key { down, vk, native, mods } => format!(r#"{{"t":"key","down":{down},"vk":{vk},"nat":{native},"m":{mods}}}"#),
            Input::Char { ch, mods } => format!(r#"{{"t":"char","ch":{},"m":{mods}}}"#, u32::from(ch)),
            Input::Focus(on) => format!(r#"{{"t":"focus","on":{on}}}"#),
            Input::Copy => r#"{"t":"copy"}"#.to_string(),
        }
    }
}

/// What the runner is doing, for the card's status line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PageState {
    /// Nothing wanted, nothing running.
    #[default]
    Off,
    /// The helper is starting; no picture yet.
    Starting,
    /// A picture has arrived. `no_sandbox` is the helper's reason when Chromium's sandbox is off.
    Running { no_sandbox: Option<String> },
    /// The page cannot be shown (the text is for the user, in English: the loader's or the helper's own).
    Failed(String),
}

/// What to run: the theme's settings page, with the view's size in CSS px and the device scale.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub theme: String,
    pub allow_network: bool,
    pub size: [u32; 2],
    pub scale: f32,
}

enum Ctl {
    /// Stop what runs and start this (also the way to retry).
    Start(Spec),
    Stop,
    Resize([u32; 2], f32),
    Input(Input),
    Quit,
}

#[derive(Default)]
struct Shared {
    st: Mutex<St>,
}

#[derive(Default)]
struct St {
    state: PageState,
    /// The newest picture the UI has not taken yet.
    frame: Option<PageFrame>,
    cursor: PageCursor,
    /// The answer to a `Copy`, until taken.
    selection: Option<String>,
    /// The helper refused the page's request for an address on the internet.
    blocked: bool,
    /// The page's newest layout report (content height, scroll room); `None` before the first.
    layout: Option<Layout>,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The settings page's helper and its thread. Dropping it stops both (and waits for them, a few
/// seconds at most).
pub struct PageRunner {
    shared: Arc<Shared>,
    tx: channel::Sender<Ctl>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl PageRunner {
    /// Start the runner's thread (it sleeps until there is something to do). `wake` is called, from
    /// that thread, whenever there is something new for the UI to look at (state, picture, cursor).
    pub fn new(wake: Wake) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = channel::channel::<Ctl>();
        let s = shared.clone();
        let join = std::thread::Builder::new().name("theme-page".into()).spawn(move || manage(s, rx, wake)).map_err(|e| format!("theme page thread: {e}"))?;
        Ok(Self { shared, tx, join: Some(join) })
    }

    /// Run `spec` (a running page is stopped first). Never blocks.
    pub fn start(&self, spec: Spec) {
        self.set(|st| {
            st.state = PageState::Starting;
            st.frame = None;
            st.cursor = PageCursor::Default;
            st.selection = None;
            st.blocked = false;
            st.layout = None;
        });
        let _ = self.tx.send(Ctl::Start(spec));
    }

    /// Stop the page. Never blocks (the helper is stopped on the runner's thread).
    pub fn stop(&self) {
        self.set(|st| *st = St::default());
        let _ = self.tx.send(Ctl::Stop);
    }

    pub fn resize(&self, size: [u32; 2], scale: f32) {
        let _ = self.tx.send(Ctl::Resize(size, scale));
    }

    pub fn input(&self, i: Input) {
        let _ = self.tx.send(Ctl::Input(i));
    }

    fn set(&self, f: impl FnOnce(&mut St)) {
        if let Ok(mut g) = self.shared.st.lock() {
            f(&mut g);
        }
    }

    fn read<T>(&self, f: impl FnOnce(&mut St) -> T, default: T) -> T {
        self.shared.st.lock().map_or(default, |mut g| f(&mut g))
    }

    pub fn state(&self) -> PageState {
        self.read(|st| st.state.clone(), PageState::Off)
    }

    /// The newest picture, once. The lock is held for a pointer swap only.
    pub fn take_frame(&self) -> Option<PageFrame> {
        self.read(|st| st.frame.take(), None)
    }

    pub fn cursor(&self) -> PageCursor {
        self.read(|st| st.cursor, PageCursor::Default)
    }

    /// The selected text the helper answered a [`Input::Copy`] with, once.
    pub fn take_selection(&self) -> Option<String> {
        self.read(|st| st.selection.take(), None)
    }

    /// The page's newest layout report (kept, not taken: the card compares it with what it used).
    pub fn layout(&self) -> Option<Layout> {
        self.read(|st| st.layout, None)
    }

    /// Did the helper refuse a request of the page for an address on the internet?
    pub fn blocked(&self) -> bool {
        self.read(|st| st.blocked, false)
    }
}

impl Drop for PageRunner {
    fn drop(&mut self) {
        let _ = self.tx.send(Ctl::Quit);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[derive(Default)]
struct Pending {
    cmds: Vec<Ctl>,
    events: Vec<(u64, HostEvent)>,
}

/// The one running helper and what the runner knows about it.
struct Run {
    host: Host,
    gen: u64,
    ready: bool,
    started: Instant,
    last_frame: u64,
    got_frame: bool,
}

/// The runner's thread: an event loop over the UI's commands and the helper's events.
fn manage(shared: Arc<Shared>, rx: channel::Channel<Ctl>, wake: Wake) {
    let set = |f: &mut dyn FnMut(&mut St)| {
        if let Ok(mut g) = shared.st.lock() {
            f(&mut g);
        }
        wake();
    };
    let Ok(mut el) = EventLoop::<Pending>::try_new() else {
        set(&mut |st| st.state = PageState::Failed(tr("could not start the page's event loop").into()));
        return;
    };
    let (ev_tx, ev_rx) = channel::channel::<(u64, HostEvent)>();
    let handle = el.handle();
    let _ = handle.insert_source(rx, |ev, _, p: &mut Pending| {
        if let channel::Event::Msg(c) = ev {
            p.cmds.push(c);
        }
    });
    let _ = handle.insert_source(ev_rx, |ev, _, p: &mut Pending| {
        if let channel::Event::Msg(m) = ev {
            p.events.push(m);
        }
    });
    let mut pending = Pending::default();
    let mut run: Option<Run> = None;
    let mut gen = 0u64;
    let fail = |run: &mut Option<Run>, why: String| {
        eprintln!("theme settings page: {why}");
        *run = None; // stops the helper (here, on this thread: it may take a moment)
        set(&mut |st| {
            st.state = PageState::Failed(why.clone());
            st.frame = None;
        });
    };
    'outer: loop {
        // Only a helper that has not said `ready` has a deadline.
        let timeout = run.as_ref().filter(|r| !r.ready).map(|r| READY_TIMEOUT.saturating_sub(r.started.elapsed()));
        if el.dispatch(timeout, &mut pending).is_err() {
            break;
        }
        for c in pending.cmds.drain(..) {
            match c {
                Ctl::Quit => break 'outer,
                Ctl::Stop => run = None,
                Ctl::Start(spec) => {
                    run = None;
                    gen += 1;
                    match start(gen, &spec, ev_tx.clone()) {
                        Ok(host) => run = Some(Run { host, gen, ready: false, started: Instant::now(), last_frame: 0, got_frame: false }),
                        Err(e) => fail(&mut run, e),
                    }
                }
                Ctl::Resize(size, scale) => {
                    if let Some(r) = run.as_mut() {
                        r.host.resize_scaled(size, scale);
                    }
                }
                Ctl::Input(i) => {
                    if let Some(r) = run.as_ref() {
                        match i {
                            Input::Copy => r.host.copy(),
                            i => r.host.send_line(i.line()),
                        }
                    }
                }
            }
        }
        for (g, ev) in pending.events.drain(..) {
            let Some(r) = run.as_mut().filter(|r| r.gen == g) else { continue }; // a helper that was stopped
            match ev {
                HostEvent::Ready => r.ready = true,
                HostEvent::Frame => {
                    if let Some(f) = r.host.read_frame(r.last_frame) {
                        r.last_frame = f.id;
                        let first = !std::mem::replace(&mut r.got_frame, true);
                        let no_sandbox = r.host.sandbox_off_reason();
                        let mut f = Some(f);
                        set(&mut |st| {
                            st.frame = f.take();
                            if first {
                                st.state = PageState::Running { no_sandbox: no_sandbox.clone() };
                            }
                        });
                    }
                }
                HostEvent::Loaded(status) if status >= 400 => fail(&mut run, page_status_reason(status)),
                HostEvent::Error { kind, msg } if kind == "load" => fail(&mut run, format!("{} {msg}", tr("the page did not load:"))),
                HostEvent::Error { msg, .. } => fail(&mut run, format!("{} {msg}", tr("the page's process stopped:"))),
                HostEvent::Eof => fail(&mut run, tr("the helper stopped").into()),
                HostEvent::Cursor(c) => set(&mut |st| st.cursor = c),
                HostEvent::Selection(text) => set(&mut |st| st.selection = Some(text.clone())),
                HostEvent::Blocked => set(&mut |st| st.blocked = true),
                HostEvent::Layout(l) => set(&mut |st| st.layout = Some(l)),
                HostEvent::Loaded(_) | HostEvent::Delivered(_) | HostEvent::Placement => {}
            }
        }
        if run.as_ref().is_some_and(|r| !r.ready && r.started.elapsed() >= READY_TIMEOUT) {
            fail(&mut run, tr("the helper did not say \"ready\" within {n} s").replace("{n}", &READY_TIMEOUT.as_secs().to_string()));
        }
    }
}

/// The reason the settings card shows when its page answers with an error status.
pub fn page_status_reason(status: i64) -> String {
    tr("the page did not load (status {status})").replace("{status}", &status.to_string())
}

/// Start the helper for `spec`'s settings page, on the theme's shared settings (so a change in the
/// page reaches the overlay at once).
fn start(gen: u64, spec: &Spec, tx: super::host::EventTx) -> Result<Host, String> {
    let theme = super::resolve(&spec.theme).map_err(|e| e.to_string())?;
    if !theme.settings_path().is_some_and(|p| p.is_file()) {
        return Err(tr("the theme \"{id}\" has no settings page").replace("{id}", &spec.theme));
    }
    let settings = Settings::shared(&theme.manifest.id)?;
    Host::start_page_at(gen, &theme, Page::Settings, settings, spec.allow_network, spec.size, spec.scale, tx, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(i: Input) -> serde_json::Value {
        serde_json::from_str(&i.line()).unwrap_or_else(|e| panic!("{e}: {}", i.line()))
    }

    #[test]
    fn every_input_is_one_line_of_valid_json_the_helper_understands() {
        let v = parsed(Input::MouseMove { x: 10.26, y: 3.0, mods: mods::LEFT_BUTTON });
        assert_eq!((v["t"].as_str(), v["x"].as_f64(), v["m"].as_u64()), (Some("mouse_move"), Some(10.3), Some(16)));
        let v = parsed(Input::MouseButton { x: 1.0, y: 2.0, button: Button::Middle, down: false, clicks: 2, mods: 0 });
        assert_eq!((v["b"].as_str(), v["down"].as_bool(), v["n"].as_u64()), (Some("middle"), Some(false), Some(2)));
        assert_eq!(parsed(Input::Wheel { x: 0.0, y: 0.0, dx: 0.0, dy: -53.5, mods: 0 })["dy"], -53.5);
        assert_eq!(parsed(Input::Key { down: true, vk: 0x41, native: 38, mods: mods::CTRL })["vk"], 65);
        assert_eq!(parsed(Input::Char { ch: '\u{fc}', mods: 0 })["ch"], 252);
        assert_eq!(parsed(Input::Char { ch: '\u{1F600}', mods: 0 })["ch"], 128512);
        assert_eq!(parsed(Input::Focus(true))["on"], true);
        assert_eq!(parsed(Input::MouseLeave { mods: 0 })["t"], "mouse_leave");
        assert_eq!(parsed(Input::Copy)["t"], "copy");
        // a number that is not finite never reaches the line
        assert_eq!(parsed(Input::MouseMove { x: f32::NAN, y: f32::INFINITY, mods: 0 })["x"], 0.0);
        for i in [Input::MouseLeave { mods: 1 }, Input::Focus(false), Input::Char { ch: '"', mods: 0 }, Input::Char { ch: '\\', mods: 0 }] {
            assert!(!i.line().contains('\n'), "{i:?}");
        }
    }
}
