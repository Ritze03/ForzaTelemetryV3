//! Browser-process side of the helper: the control channel to the app (stdout lines), the
//! commands from the app (stdin), the theme scheme, and the handlers that refuse everything a
//! theme page may not do (D15). The protocol is described in `docs/features/themes.md`,
//! "Helper protocol". Everything that touches CEF objects runs on the UI thread (the main
//! thread); the stdin reader and the stdout writer are plain threads that hand work over with
//! [`post_ui`].

use std::cell::RefCell;
use std::ffi::c_int;
use std::io::Write;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use cef::*;

use crate::ctl::{self, Budget, Cmd, Take};
use crate::{popup, proto, proxy, theme};

// ---- the channel to the app ---------------------------------------------------------------

pub enum Msg {
    Line(String),
    Frame,
}

/// Where the helper talks to the app. Phase A (no theme): one byte per frame on a non-blocking
/// pipe, exactly as the spike did. Theme mode: JSON lines, written by one thread so a line is
/// never interleaved with another; the queue is bounded and a full queue drops the line, so
/// Chromium's threads never wait for the app. Frame notices are coalesced: at most one is queued.
pub enum Out {
    /// Linux only (the Windows helper has theme mode only).
    #[cfg(unix)]
    Bytes(RawFd),
    Lines { tx: SyncSender<Msg>, frame_queued: Arc<AtomicBool> },
}

impl Out {
    /// `file` is a private copy of the original stdout (not inheritable, so no Chromium child has it).
    pub fn lines(file: std::fs::File) -> Self {
        let (tx, rx) = sync_channel(1024);
        let frame_queued = Arc::new(AtomicBool::new(false));
        let q = frame_queued.clone();
        std::thread::spawn(move || writer(rx, file, q));
        Out::Lines { tx, frame_queued }
    }

    /// A frame was published into the shared memory.
    pub fn frame(&self) {
        match self {
            // SAFETY: a one-byte write to a valid fd; EAGAIN (pipe full: the app is behind) is fine.
            #[cfg(unix)]
            Out::Bytes(fd) => unsafe {
                if *fd >= 0 {
                    libc::write(*fd, [1u8].as_ptr().cast(), 1);
                }
            },
            Out::Lines { tx, frame_queued } => {
                if !frame_queued.swap(true, Ordering::AcqRel) && tx.try_send(Msg::Frame).is_err() {
                    frame_queued.store(false, Ordering::Release);
                }
            }
        }
    }

    /// One message line (no-op in phase A mode, where the pipe is not a protocol).
    pub fn line(&self, line: String) {
        match self {
            Out::Lines { tx, .. } => {
                let _ = tx.try_send(Msg::Line(line));
            }
            #[cfg(unix)]
            Out::Bytes(_) => {}
        }
    }
}

fn writer(rx: Receiver<Msg>, mut file: std::fs::File, frame_queued: Arc<AtomicBool>) {
    for msg in rx {
        let r = match msg {
            Msg::Frame => {
                frame_queued.store(false, Ordering::Release);
                file.write_all(b"{\"t\":\"frame\"}\n")
            }
            Msg::Line(mut s) => {
                s.push('\n');
                file.write_all(s.as_bytes())
            }
        };
        if r.is_err() {
            // The app closed its end: nobody is listening any more.
            eprintln!("forza-web: the control channel is closed, shutting down");
            close();
            return;
        }
    }
}

// ---- shared state --------------------------------------------------------------------------

pub struct ThemeCfg {
    /// Canonical path of the theme folder.
    pub root: PathBuf,
    pub policy: theme::Policy,
    /// With the network granted: what the page asked for, which the proxy then lets through.
    pub gate: Option<Arc<proxy::Gate>>,
}

pub struct State {
    pub shm: Mutex<proto::Shm>,
    /// Current view: width and height in CSS px (what the page lays out in) and the device scale.
    /// The picture CEF paints is `ctl::picture_size` of it; at scale 1 (the overlay) it is the
    /// size itself. One lock, so a paint never sees a new size with the old scale.
    pub size: Mutex<(i32, i32, f32)>,
    /// The picture size a `resize` asked for until its first frame is published, which reports
    /// `resized`. (A size, not a flag: a frame of the old size that was already being painted when
    /// the command arrived must not report the new resize; a test caught this.)
    pub resize_pending: Mutex<Option<(i32, i32)>>,
    /// The cursor last reported to the app (a `cursor` line goes out when it changes).
    cursor: Mutex<&'static str>,
    /// The page's selected text as CEF last reported it (what `copy` answers with).
    selection: Mutex<String>,
    /// The popup layer (`<select>` list ...) while one is open, see `popup.rs`. Lock order: this
    /// one, then `shm`.
    popup: Mutex<popup::Popup>,
    pub out: Out,
    pub theme: Option<ThemeCfg>,
    /// Tell the app (`delivered`) when a data frame has reached the page. Off in the overlay, where it
    /// would be 60 useless lines a second; the screenshot mode needs it to know the page has seen data.
    pub report_delivery: bool,
    /// The newest data text not yet handed to the renderer (latest wins).
    pending: Mutex<Option<String>>,
    pump_scheduled: AtomicBool,
    /// The newest `settings` text the app sent (`{"rev":N,"s":{...}}`), kept for good: the first
    /// page is created with it (`wait_for_settings`), a page that reloads gets it again.
    settings: Mutex<Option<String>>,
    settings_cv: Condvar,
    settings_scheduled: AtomicBool,
    console: Mutex<Budget>,
    blocked: Mutex<Budget>,
    calls: Mutex<Budget>,
    layouts: Mutex<Budget>,
    /// A settings page in the app: its `layout` reports are passed on (else they are dropped).
    report_layout: bool,
}

impl State {
    /// Publish one picture (BGRA, `w` x `h` px) into the shared memory and tell the app. A picture
    /// of an earlier size (painted before a `resize` took effect) is never published.
    fn publish(&self, px: &[u8], w: c_int, h: c_int, paint_ns: u64) {
        let (vw, vh, scale) = *self.size.lock().unwrap();
        if (w, h) != ctl::picture_size(vw, vh, scale) {
            return;
        }
        if self.shm.lock().unwrap().publish(px, w as u32, h as u32, paint_ns) {
            let mut pending = self.resize_pending.lock().unwrap();
            if *pending == Some((w, h)) {
                *pending = None;
                self.out.line(ctl::resized_line(w, h));
            }
            drop(pending);
            self.out.frame();
        }
    }

    pub fn new(shm: proto::Shm, size: (i32, i32), scale: f32, out: Out, theme: Option<ThemeCfg>, report_delivery: bool, report_layout: bool) -> Self {
        let now = Instant::now();
        Self {
            shm: Mutex::new(shm),
            size: Mutex::new((size.0, size.1, scale)),
            resize_pending: Mutex::new(None),
            cursor: Mutex::new("default"),
            selection: Mutex::new(String::new()),
            popup: Mutex::new(popup::Popup::default()),
            out,
            theme,
            report_delivery,
            pending: Mutex::new(None),
            pump_scheduled: AtomicBool::new(false),
            settings: Mutex::new(None),
            settings_cv: Condvar::new(),
            settings_scheduled: AtomicBool::new(false),
            console: Mutex::new(Budget::new(200, now)),
            blocked: Mutex::new(Budget::new(50, now)),
            calls: Mutex::new(Budget::new(500, now)),
            layouts: Mutex::new(Budget::new(40, now)),
            report_layout,
        }
    }

    /// Wait (at most `max`) for the app's first `settings` line and return its text, or `None` when
    /// none came. Called before the first page is created (`--forza-wait-settings`): the app sends
    /// it as its first line, so the wait is a pipe read, and the page then starts with the
    /// settings in `forza.settings.values` before any of its own scripts run.
    pub fn wait_for_settings(&self, max: Duration) -> Option<String> {
        let end = Instant::now() + max;
        let mut g = self.settings.lock().unwrap();
        while g.is_none() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            g = self.settings_cv.wait_timeout(g, left).unwrap().0;
        }
        g.clone()
    }

    /// Send a message line, unless the budget for its kind is used up (then it is counted and
    /// reported with the next one that gets through).
    fn limited(&self, budget: &Mutex<Budget>, what: &str, line: impl FnOnce() -> String) {
        match budget.lock().unwrap().take(Instant::now()) {
            Take::Deny => {}
            Take::Allow { suppressed } => {
                if suppressed > 0 {
                    self.out.line(ctl::suppressed_line(what, suppressed));
                }
                self.out.line(line());
            }
        }
    }

    pub(crate) fn blocked(&self, url: &str, why: &str, nav: bool) {
        self.limited(&self.blocked, "blocked", || ctl::blocked_line(url, why, nav));
    }

    /// Is the page allowed to load `url`? Reports a refusal on the channel. `nav`: a frame's
    /// document; `main`: in the top frame. A web address that passes is also handed to the proxy,
    /// which tunnels only to what the page asked for (`proxy.rs`).
    fn allow(&self, url: &str, nav: bool, main: bool) -> bool {
        let Some(t) = &self.theme else { return true };
        match t.policy.check(url, nav, main) {
            Ok(()) => {
                if let Some(g) = &t.gate {
                    g.allow_url(url);
                }
                true
            }
            Err(why) => {
                self.blocked(url, why, nav);
                false
            }
        }
    }
}

// ---- UI-thread helpers ---------------------------------------------------------------------

type Job = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

wrap_task! {
    struct UiJob {
        job: Job,
    }

    impl Task {
        fn execute(&self) {
            if let Some(f) = self.job.lock().unwrap().take() {
                f();
            }
        }
    }
}

/// Run `f` on CEF's UI thread (callable from any thread).
pub fn post_ui(f: impl FnOnce() + Send + 'static) {
    let job: Job = Arc::new(Mutex::new(Some(Box::new(f))));
    post_task(ThreadId::UI, Some(&mut UiJob::new(job)));
}

#[derive(Default)]
struct Ui {
    browser: Option<Browser>,
    /// A data frame is on its way to the renderer and not yet acknowledged.
    in_flight: Option<Instant>,
    paused: bool,
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
}

/// Set by [`close`]: the only close of the browser the helper wants. A close the page asked for
/// (`window.close()`) is refused in `do_close`.
static CLOSE_ASKED: AtomicBool = AtomicBool::new(false);

pub fn set_browser(b: Browser) {
    UI.with_borrow_mut(|ui| ui.browser = Some(b));
}

fn host() -> Option<BrowserHost> {
    UI.with_borrow(|ui| ui.browser.as_ref().and_then(|b| b.host()))
}

/// Close the browser (its `on_before_close` ends the message loop). Any thread.
pub fn close() {
    CLOSE_ASKED.store(true, Ordering::SeqCst);
    post_ui(|| {
        let closed = UI.with_borrow_mut(|ui| match ui.browser.take().and_then(|b| b.host()) {
            Some(host) => {
                host.close_browser(true as _);
                true
            }
            None => false,
        });
        if !closed {
            quit_message_loop();
        }
    });
}

/// Send `forza.msg [kind, payload]` to the renderer of the main frame.
fn send_to_renderer(kind: &str, payload: &str) -> bool {
    let Some(frame) = UI.with_borrow(|ui| ui.browser.as_ref().and_then(|b| b.main_frame())) else { return false };
    let Some(mut msg) = process_message_create(Some(&CefString::from("forza.msg"))) else { return false };
    let Some(args) = msg.argument_list() else { return false };
    args.set_string(0, Some(&CefString::from(kind)));
    args.set_string(1, Some(&CefString::from(payload)));
    frame.send_process_message(ProcessId::RENDERER, Some(&mut msg));
    true
}

/// Hand the newest settings text to the renderer (kind `settings`). UI thread. Not tied to the
/// pause: a hidden page still keeps its settings current (it is a few bytes, and shown again it
/// must be right at once).
fn send_settings(state: &State) {
    if let Some(text) = state.settings.lock().unwrap().clone() {
        send_to_renderer("settings", &text);
    }
}

/// How long a data frame may stay unacknowledged before the next one is sent anyway (a renderer
/// that never answers, for example one that was reloaded in between, must not stall the data).
const ACK_TIMEOUT: Duration = Duration::from_secs(1);

/// Hand the newest pending data text to the renderer if none is in flight. UI thread.
fn pump(state: &State) {
    let json = UI.with_borrow_mut(|ui| {
        if ui.paused {
            state.pending.lock().unwrap().take(); // hidden: nobody looks at it
            return None;
        }
        if ui.in_flight.is_some_and(|t| t.elapsed() < ACK_TIMEOUT) {
            return None; // the ack (or the next data command) pumps again
        }
        state.pending.lock().unwrap().take()
    });
    if let Some(json) = json {
        if send_to_renderer("data", &json) {
            UI.with_borrow_mut(|ui| ui.in_flight = Some(Instant::now()));
        }
    }
}

/// Run one command from the app. Called on the stdin thread.
pub fn handle(state: &Arc<State>, cmd: Cmd) {
    match cmd {
        Cmd::Data(json) => {
            *state.pending.lock().unwrap() = Some(json);
            if !state.pump_scheduled.swap(true, Ordering::AcqRel) {
                let s = state.clone();
                post_ui(move || {
                    s.pump_scheduled.store(false, Ordering::Release);
                    pump(&s);
                });
            }
        }
        Cmd::Settings(text) => {
            *state.settings.lock().unwrap() = Some(text);
            state.settings_cv.notify_all();
            // One UI task at a time, and it sends whatever is newest by then: a burst of settings
            // lines costs the page one message, not one each (the app throttles them as well).
            if !state.settings_scheduled.swap(true, Ordering::AcqRel) {
                let s = state.clone();
                post_ui(move || {
                    s.settings_scheduled.store(false, Ordering::Release);
                    send_settings(&s);
                });
            }
        }
        Cmd::Static { kind, json } => {
            // In order, once, whatever the pause (like the settings: a hidden page must be right
            // when it is shown). The renderer takes the kind from the message's name.
            post_ui(move || {
                send_to_renderer(&format!("static:{kind}"), &json);
            });
        }
        Cmd::Resize(w, h, scale) => {
            let old = std::mem::replace(&mut *state.size.lock().unwrap(), (w, h, scale));
            *state.resize_pending.lock().unwrap() = Some(ctl::picture_size(w, h, scale));
            post_ui(move || {
                if let Some(host) = host() {
                    if old.2 != scale {
                        host.notify_screen_info_changed(); // the device scale factor is read again
                    }
                    host.was_resized();
                }
            });
        }
        Cmd::Input(i) => post_ui(move || deliver_input(i)),
        Cmd::Copy => {
            let text = state.selection.lock().unwrap().clone();
            state.out.line(ctl::selection_line(&text));
        }
        Cmd::Pause => {
            let s = state.clone();
            post_ui(move || {
                UI.with_borrow_mut(|ui| ui.paused = true);
                s.pending.lock().unwrap().take();
                if let Some(h) = host() {
                    h.was_hidden(true as _);
                }
                s.out.line(ctl::state_line(true));
            });
        }
        Cmd::Resume => {
            let s = state.clone();
            post_ui(move || {
                UI.with_borrow_mut(|ui| ui.paused = false);
                if let Some(h) = host() {
                    h.was_hidden(false as _);
                    h.invalidate(PaintElementType::VIEW); // a fresh frame at once, whatever the page does
                }
                s.out.line(ctl::state_line(false));
            });
        }
        Cmd::Reload => post_ui(|| {
            UI.with_borrow_mut(|ui| ui.in_flight = None);
            if let Some(b) = UI.with_borrow(|ui| ui.browser.clone()) {
                b.reload();
            }
        }),
        Cmd::Reply { line, .. } => post_ui(move || {
            send_to_renderer("reply", &line);
        }),
        Cmd::Quit => close(),
    }
}

// ---- input from the app (the Theme page's settings page, I16) ---------------------------------

/// `EVENTFLAG_IS_REPEAT`: a key that is held down and repeats.
const MOD_REPEAT: u32 = 1 << 13;

/// Hand one validated input event to the page. UI thread. CEF reads the coordinates in the
/// view's own units (CSS px, whatever the device scale), which is what the app sends.
fn deliver_input(i: ctl::Input) {
    use ctl::Input;
    let Some(host) = host() else { return };
    let mouse = |x: i32, y: i32, modifiers: u32| MouseEvent { x, y, modifiers };
    match i {
        Input::MouseMove { x, y, mods } => host.send_mouse_move_event(Some(&mouse(x, y, mods)), 0),
        Input::MouseLeave { mods } => host.send_mouse_move_event(Some(&mouse(-1, -1, mods)), 1),
        Input::MouseButton { x, y, button, down, clicks, mods } => {
            let b = match button {
                ctl::Button::Left => MouseButtonType::LEFT,
                ctl::Button::Middle => MouseButtonType::MIDDLE,
                ctl::Button::Right => MouseButtonType::RIGHT,
            };
            host.send_mouse_click_event(Some(&mouse(x, y, mods)), b, (!down) as c_int, clicks);
        }
        Input::Wheel { x, y, dx, dy, mods } => host.send_mouse_wheel_event(Some(&mouse(x, y, mods)), dx, dy),
        Input::Key { down, vk, native, mods } => {
            let ev = KeyEvent {
                type_: if down { KeyEventType::RAWKEYDOWN } else { KeyEventType::KEYUP },
                modifiers: mods,
                windows_key_code: vk,
                native_key_code: native,
                // Alt (and no Ctrl) makes a "system" key, which Chromium does not turn into text.
                is_system_key: (mods & (1 << 3) != 0 && mods & (1 << 2) == 0) as c_int,
                ..Default::default()
            };
            host.send_key_event(Some(&ev));
        }
        Input::Char { ch, mods } => {
            // A character outside the first plane is two UTF-16 units, sent as two events.
            let mut units = [0u16; 2];
            for &u in ch.encode_utf16(&mut units).iter() {
                let ev = KeyEvent { type_: KeyEventType::CHAR, modifiers: mods & !MOD_REPEAT, windows_key_code: u as c_int, character: u, unmodified_character: u, ..Default::default() };
                host.send_key_event(Some(&ev));
            }
        }
        Input::Focus(on) => {
            host.set_focus(on as c_int);
            if !on {
                // Nothing may stay pressed or hovered in a page that has no focus any more.
                host.send_capture_lost_event();
                host.send_mouse_move_event(Some(&mouse(-1, -1, 0)), 1);
            }
        }
    }
}

/// The cursor a page asked for, as one of `ctl::CURSORS`.
fn cursor_name(t: CursorType) -> &'static str {
    if t == CursorType::POINTER {
        "default"
    } else if t == CursorType::HAND {
        "pointer"
    } else if t == CursorType::IBEAM || t == CursorType::VERTICALTEXT {
        "text"
    } else if t == CursorType::GRAB {
        "grab"
    } else if t == CursorType::GRABBING {
        "grabbing"
    } else if t == CursorType::NOTALLOWED || t == CursorType::NODROP {
        "not-allowed"
    } else if t == CursorType::WAIT {
        "wait"
    } else if t == CursorType::PROGRESS {
        "progress"
    } else if t == CursorType::HELP {
        "help"
    } else if t == CursorType::CROSS || t == CursorType::CELL {
        "crosshair"
    } else if t == CursorType::MOVE || t == CursorType::MIDDLEPANNING {
        "move"
    } else if t == CursorType::EASTWESTRESIZE || t == CursorType::EASTRESIZE || t == CursorType::WESTRESIZE || t == CursorType::COLUMNRESIZE {
        "ew-resize"
    } else if t == CursorType::NORTHSOUTHRESIZE || t == CursorType::NORTHRESIZE || t == CursorType::SOUTHRESIZE || t == CursorType::ROWRESIZE {
        "ns-resize"
    } else if t == CursorType::NORTHEASTSOUTHWESTRESIZE || t == CursorType::NORTHEASTRESIZE || t == CursorType::SOUTHWESTRESIZE {
        "nesw-resize"
    } else if t == CursorType::NORTHWESTSOUTHEASTRESIZE || t == CursorType::NORTHWESTRESIZE || t == CursorType::SOUTHEASTRESIZE {
        "nwse-resize"
    } else if t == CursorType::NONE {
        "none"
    } else {
        "default" // custom bitmaps, drag and drop, zoom, ...: the plain arrow
    }
}

// ---- scheme: the theme's files -------------------------------------------------------------

/// CSP sent with every theme response while the network is off: a second layer behind the request
/// handlers (it also covers WebSocket and other loads the handlers might not see).
const CSP_NO_NETWORK: &str = "default-src 'self' data: blob: 'unsafe-inline' 'unsafe-eval'";

fn serve(state: &State, cfg: &ThemeCfg, url: &str) -> ResourceHandler {
    let not_found = |why: &str| {
        state.limited(&state.blocked, "blocked", || ctl::error_line("not-found", &format!("{url}: {why}")));
        (404, "Not Found", "text/plain", Some(b"not found".to_vec()))
    };
    let (status, status_text, mime, body) = match theme::theme_path(url) {
        None => not_found("not a theme URL"),
        Some(p) => match theme::resolve(&cfg.root, p) {
            Err(why) => not_found(why),
            Ok(file) => match std::fs::read(&file) {
                Ok(b) => (200, "OK", theme::mime_for(&file), Some(b)),
                Err(e) => not_found(&e.to_string()),
            },
        },
    };
    let mut headers = vec![("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff")];
    if !cfg.policy.allow_network {
        headers.push(("Content-Security-Policy", CSP_NO_NETWORK));
    }
    ThemeResponse::new(status, status_text.to_owned(), mime.to_owned(), theme::is_text(mime), headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), Arc::new(body.unwrap_or_default()), Arc::new(Mutex::new(0)))
}

// One response of the theme scheme, served from memory. Not CEF's `StreamResourceHandler`: that
// one cannot set the charset, and a header map with `Content-Type` is ignored by the renderer, so
// without `set_charset` the page would be decoded as windows-1252.
wrap_resource_handler! {
    struct ThemeResponse {
        status: i32,
        status_text: String,
        mime: String,
        text: bool,
        headers: Vec<(String, String)>,
        body: Arc<Vec<u8>>,
        pos: Arc<Mutex<usize>>,
    }

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle_request: Option<&mut c_int>, _callback: Option<&mut Callback>) -> c_int {
            if let Some(h) = handle_request {
                *h = 1; // nothing to wait for
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            let Some(response) = response else { return };
            for (k, v) in &self.headers {
                response.set_header_by_name(Some(&CefString::from(k.as_str())), Some(&CefString::from(v.as_str())), 1);
            }
            response.set_status(self.status);
            response.set_status_text(Some(&CefString::from(self.status_text.as_str())));
            response.set_mime_type(Some(&CefString::from(self.mime.as_str())));
            if self.text {
                response.set_charset(Some(&CefString::from("utf-8")));
            }
            if let Some(len) = response_length {
                *len = self.body.len() as i64;
            }
        }

        fn read(&self, data_out: *mut u8, bytes_to_read: c_int, bytes_read: Option<&mut c_int>, _callback: Option<&mut ResourceReadCallback>) -> c_int {
            let Some(bytes_read) = bytes_read else { return 0 };
            let mut pos = self.pos.lock().unwrap();
            let n = (self.body.len() - *pos).min(bytes_to_read.max(0) as usize);
            if n > 0 {
                // SAFETY: CEF gives a buffer of `bytes_to_read` bytes; `n` is at most that.
                unsafe { std::ptr::copy_nonoverlapping(self.body.as_ptr().add(*pos), data_out, n) };
                *pos += n;
            }
            *bytes_read = n as c_int;
            (n > 0) as c_int // 0 = end of the response
        }
    }
}

wrap_scheme_handler_factory! {
    pub struct ThemeFactory {
        state: Arc<State>,
    }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _scheme_name: Option<&CefString>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let cfg = self.state.theme.as_ref()?;
            let url = url_of(request);
            Some(serve(&self.state, cfg, &url))
        }
    }
}

/// Is this the page's top frame? (No frame, as with a worker's request, counts as not.)
fn is_main(frame: Option<&mut Frame>) -> bool {
    frame.is_some_and(|f| f.is_main() == 1)
}

fn url_of(request: Option<&mut Request>) -> String {
    request.map(|r| CefString::from(&r.url()).to_string()).unwrap_or_default()
}

// ---- the handlers that keep a theme page in its box ------------------------------------------

wrap_render_handler! {
    pub struct WebRenderHandler {
        state: Arc<State>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (w, h, _) = *self.state.size.lock().unwrap();
                rect.x = 0;
                rect.y = 0;
                rect.width = w;
                rect.height = h;
            }
        }

        // The device scale. Only answered when it is not 1: the overlay (scale 1 always) keeps
        // the defaults it has always had. `rect` / `available_rect` are the view, in CSS px.
        fn screen_info(&self, _browser: Option<&mut Browser>, screen_info: Option<&mut ScreenInfo>) -> c_int {
            let (w, h, scale) = *self.state.size.lock().unwrap();
            let Some(si) = screen_info.filter(|_| scale != 1.0) else { return 0 };
            let rect = Rect { x: 0, y: 0, width: w, height: h };
            si.device_scale_factor = scale;
            si.depth = 24;
            si.depth_per_component = 8;
            si.rect = rect.clone();
            si.available_rect = rect;
            1
        }

        // The page's selected text, kept for the app's `copy` (Ctrl+C / Ctrl+X on the Theme page).
        fn on_text_selection_changed(&self, _browser: Option<&mut Browser>, selected_text: Option<&CefString>, _selected_range: Option<&Range>) {
            let text = selected_text.map(|t| t.to_string()).unwrap_or_default();
            *self.state.selection.lock().unwrap() = text.chars().take(ctl::MAX_SELECTION).collect();
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: c_int,
            height: c_int,
        ) {
            let paint_ns = proto::now_ns();
            if buffer.is_null() || width <= 0 || height <= 0 {
                return;
            }
            // SAFETY: CEF guarantees width * height * 4 bytes (BGRA, premultiplied) for the call.
            let px = unsafe { std::slice::from_raw_parts(buffer, width as usize * height as usize * 4) };
            let (w, h) = (width as usize, height as usize);
            let scale = self.state.size.lock().unwrap().2;
            let mut pop = self.state.popup.lock().unwrap();
            if type_ == PaintElementType::POPUP {
                // The list of a `<select>` & co. is a layer of its own, laid over the page here
                // (`popup.rs`). Without an open popup there is nothing to lay it on.
                if pop.shown {
                    pop.set_buffer(px, w, h);
                    if let Some((c, cw, ch)) = pop.composite(scale) {
                        self.state.publish(c, cw as c_int, ch as c_int, paint_ns);
                    }
                }
                return;
            }
            if type_ != PaintElementType::default() {
                return;
            }
            if pop.shown {
                // The page repainted under an open list: it is the new clean page.
                pop.set_clean(Some((px, w, h)));
                if let Some((c, cw, ch)) = pop.composite(scale) {
                    self.state.publish(c, cw as c_int, ch as c_int, paint_ns);
                }
            } else {
                // The usual case, and as cheap as it was: CEF's buffer goes straight to the shared memory.
                drop(pop);
                self.state.publish(px, width, height, paint_ns);
            }
        }

        // A popup widget opens or closes; it is painted as its own layer (`on_paint`, POPUP).
        fn on_popup_show(&self, _browser: Option<&mut Browser>, show: c_int) {
            let mut pop = self.state.popup.lock().unwrap();
            if show != 0 {
                if pop.shown {
                    return;
                }
                // The picture published last is the clean page (no popup has been in it): the list
                // is laid over a copy of it, so the page need not repaint for the list to show.
                let shm = self.state.shm.lock().unwrap();
                let clean = shm.latest().map(|m| (shm.pixels(&m), m.w as usize, m.h as usize));
                pop.open(clean);
                if clean.is_none() {
                    drop(shm);
                    if let Some(h) = host() {
                        h.invalidate(PaintElementType::VIEW);
                    }
                }
            } else if pop.shown {
                // Gone at once: the clean page goes out now, and the page repaints anyway so that
                // nothing stale (a resize while the list was open) stays.
                if let Some((c, cw, ch)) = pop.close() {
                    self.state.publish(c, cw as c_int, ch as c_int, proto::now_ns());
                }
                post_ui(|| {
                    if let Some(h) = host() {
                        h.invalidate(PaintElementType::VIEW);
                    }
                });
            }
        }

        // Where the popup sits in the view (CSS px); its size is that of its own buffer.
        fn on_popup_size(&self, _browser: Option<&mut Browser>, rect: Option<&Rect>) {
            if let Some(r) = rect {
                self.state.popup.lock().unwrap().set_pos(popup::CssPos { x: r.x, y: r.y });
            }
        }
    }
}

wrap_life_span_handler! {
    pub struct WebLifeSpan {
        theme: bool,
    }

    impl LifeSpanHandler {
        // A theme may not open windows (window.open, target=_blank): cancel.
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            self.theme as c_int
        }

        // A close the page started (`window.close()`, in a variant the script hardening missed)
        // is refused (1 = cancel); the helper's own `close()` goes through.
        fn do_close(&self, _browser: Option<&mut Browser>) -> c_int {
            (self.theme && !CLOSE_ASKED.load(Ordering::SeqCst)) as c_int
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            quit_message_loop();
        }
    }
}

wrap_display_handler! {
    struct ThemeDisplay {
        state: Arc<State>,
    }

    impl DisplayHandler {
        // The page's console goes to the app, not to stderr (return 1 = handled).
        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            level: LogSeverity,
            message: Option<&CefString>,
            source: Option<&CefString>,
            line: c_int,
        ) -> c_int {
            let level = if level == LogSeverity::VERBOSE {
                "debug"
            } else if level == LogSeverity::WARNING {
                "warning"
            } else if level == LogSeverity::ERROR || level == LogSeverity::FATAL {
                "error"
            } else {
                "info"
            };
            let msg = message.map(|m| m.to_string()).unwrap_or_default();
            let src = source.map(|m| m.to_string()).unwrap_or_default();
            self.state.limited(&self.state.console, "console", || ctl::console_line(level, &msg, &src, line));
            1
        }

        // The cursor the page wants, as one of a few names (the app draws its own pointer). A line
        // goes out only when it changes. Handled (1): CEF has no window to set it on anyway.
        fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: sys::cef_cursor_handle_t, type_: CursorType, _custom_cursor_info: Option<&CursorInfo>) -> c_int {
            let name = cursor_name(type_);
            let mut cur = self.state.cursor.lock().unwrap();
            if *cur != name {
                *cur = name;
                self.state.out.line(ctl::cursor_line(name));
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    struct NoContextMenu;

    impl ContextMenuHandler {
        // No context menu, ever (right click, long press, the menu key): the model is emptied and
        // `run_context_menu` says it was handled without showing anything.
        fn on_before_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if let Some(m) = model {
                m.clear();
            }
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> c_int {
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }
    }
}

wrap_dialog_handler! {
    struct NoFileDialogs;

    impl DialogHandler {
        // `<input type=file>` and the file pickers of the page: answered "cancelled" at once, so
        // no dialog ever opens on the user's desktop.
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _default_file_path: Option<&CefString>,
            _accept_filters: Option<&mut CefStringList>,
            _accept_extensions: Option<&mut CefStringList>,
            _accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> c_int {
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }
    }
}

wrap_print_handler! {
    struct NoPrinting;

    impl PrintHandler {
        // `window.print()`: cancelled, nothing is printed and no print dialog opens.
        fn on_print_dialog(&self, _browser: Option<&mut Browser>, _has_selection: c_int, callback: Option<&mut PrintDialogCallback>) -> c_int {
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }
    }
}

wrap_load_handler! {
    struct ThemeLoad {
        state: Arc<State>,
    }

    impl LoadHandler {
        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if frame.is_some_and(|f| f.is_main() == 1) {
                // A new document: an unacknowledged frame belonged to the old one, and so does
                // whatever the old page asked of the app (the minimap's place).
                UI.with_borrow_mut(|ui| ui.in_flight = None);
                self.state.out.line(ctl::loading_line());
            }
        }

        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, http_status_code: c_int) {
            if let Some(f) = frame.filter(|f| f.is_main() == 1) {
                self.state.out.line(ctl::loaded_line(&CefString::from(&f.url()).to_string(), http_status_code));
                // Belt and braces: the renderer already has the newest settings (it keeps every
                // one it is sent, and the first page is created with them); a page that loaded in
                // the instant a push was in flight still ends up with the right ones.
                send_settings(&self.state);
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let Some(f) = frame.filter(|f| f.is_main() == 1) else { return };
            if error_code == Errorcode::ABORTED {
                return; // superseded or refused by us
            }
            let text = error_text.map(|t| t.to_string()).unwrap_or_default();
            let url = failed_url.map(|t| t.to_string()).unwrap_or_default();
            self.state.out.line(ctl::error_line("load", &format!("{url}: {text}")));
            // Show nothing rather than Chromium's error page over the game.
            f.load_url(Some(&CefString::from("about:blank")));
        }
    }
}

wrap_resource_request_handler! {
    struct ThemeResources {
        state: Arc<State>,
        nav: bool,
    }

    impl ResourceRequestHandler {
        // Every request of the page, including the theme's own and ones that go to the network
        // stack (fetch, XHR, images, scripts, styles, fonts, workers ...).
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            if self.state.allow(&url_of(request), self.nav, is_main(frame)) { ReturnValue::CONTINUE } else { ReturnValue::CANCEL }
        }

        // A redirect to somewhere the page may not go ends at a 404 of our own scheme.
        fn on_resource_redirect(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _response: Option<&mut Response>,
            new_url: Option<&mut CefString>,
        ) {
            let main = is_main(frame);
            if let Some(u) = new_url {
                if !self.state.allow(&u.to_string(), self.nav, main) {
                    *u = CefString::from("forza-theme://theme/.blocked-redirect");
                }
            }
        }
    }
}

wrap_request_handler! {
    struct ThemeRequests {
        state: Arc<State>,
    }

    impl RequestHandler {
        // Navigation of any frame.
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            (!self.state.allow(&url_of(request), true, is_main(frame))) as c_int
        }

        fn on_open_urlfrom_tab(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _target_url: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: c_int,
        ) -> c_int {
            1
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            is_navigation: c_int,
            _is_download: c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(ThemeResources::new(self.state.clone(), is_navigation != 0))
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            status: TerminationStatus,
            error_code: c_int,
            error_string: Option<&CefString>,
        ) {
            UI.with_borrow_mut(|ui| ui.in_flight = None);
            let why = error_string.map(|s| s.to_string()).unwrap_or_default();
            self.state.out.line(ctl::error_line("renderer-terminated", &format!("{status:?} ({error_code}) {why}")));
        }
    }
}

wrap_download_handler! {
    struct NoDownloads;

    impl DownloadHandler {
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> c_int {
            0
        }
    }
}

wrap_permission_handler! {
    struct DenyPermissions;

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            if let Some(cb) = callback {
                cb.cancel();
            }
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            if let Some(cb) = callback {
                cb.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

wrap_jsdialog_handler! {
    struct NoDialogs;

    impl JsdialogHandler {
        // alert / confirm / prompt: suppressed (never shown, never waiting for an answer).
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            _origin_url: Option<&CefString>,
            _dialog_type: JsdialogType,
            _message_text: Option<&CefString>,
            _default_prompt_text: Option<&CefString>,
            _callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut c_int>,
        ) -> c_int {
            if let Some(s) = suppress_message {
                *s = 1;
            }
            0
        }

        fn on_before_unload_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _message_text: Option<&CefString>,
            _is_reload: c_int,
            callback: Option<&mut JsdialogCallback>,
        ) -> c_int {
            if let Some(cb) = callback {
                cb.cont(1, None);
            }
            1
        }
    }
}

/// The handlers of theme mode (phase A leaves all of them out).
#[derive(Clone)]
pub struct ThemeHandlers {
    display: DisplayHandler,
    load: LoadHandler,
    request: RequestHandler,
    download: DownloadHandler,
    permission: PermissionHandler,
    jsdialog: JsdialogHandler,
    context_menu: ContextMenuHandler,
    dialog: DialogHandler,
    print: PrintHandler,
}

impl ThemeHandlers {
    pub fn new(state: &Arc<State>) -> Self {
        Self {
            display: ThemeDisplay::new(state.clone()),
            load: ThemeLoad::new(state.clone()),
            request: ThemeRequests::new(state.clone()),
            download: NoDownloads::new(),
            permission: DenyPermissions::new(),
            jsdialog: NoDialogs::new(),
            context_menu: NoContextMenu::new(),
            dialog: NoFileDialogs::new(),
            print: NoPrinting::new(),
        }
    }
}

wrap_client! {
    pub struct WebClient {
        state: Arc<State>,
        render: RenderHandler,
        life: LifeSpanHandler,
        extra: Option<ThemeHandlers>,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life.clone())
        }

        fn display_handler(&self) -> Option<DisplayHandler> {
            self.extra.as_ref().map(|e| e.display.clone())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            self.extra.as_ref().map(|e| e.load.clone())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            self.extra.as_ref().map(|e| e.request.clone())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            self.extra.as_ref().map(|e| e.download.clone())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            self.extra.as_ref().map(|e| e.permission.clone())
        }

        fn jsdialog_handler(&self) -> Option<JsdialogHandler> {
            self.extra.as_ref().map(|e| e.jsdialog.clone())
        }

        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            self.extra.as_ref().map(|e| e.context_menu.clone())
        }

        fn dialog_handler(&self) -> Option<DialogHandler> {
            self.extra.as_ref().map(|e| e.dialog.clone())
        }

        fn print_handler(&self) -> Option<PrintHandler> {
            self.extra.as_ref().map(|e| e.print.clone())
        }

        // Messages from the renderer: `forza.ack` (a data frame arrived) and `forza.call`.
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> c_int {
            if self.extra.is_none() {
                return 0;
            }
            let Some(message) = message else { return 0 };
            match CefString::from(&message.name()).to_string().as_str() {
                "forza.ack" => {
                    if self.state.report_delivery {
                        self.state.out.line(ctl::delivered_line(proto::now_ns()));
                    }
                    UI.with_borrow_mut(|ui| ui.in_flight = None);
                    pump(&self.state);
                    1
                }
                "forza.layout" => {
                    let body = message.argument_list().map(|a| CefString::from(&a.string(0)).to_string()).unwrap_or_default();
                    self.layout(&body);
                    1
                }
                "forza.call" => {
                    let body = message.argument_list().map(|a| CefString::from(&a.string(0)).to_string()).unwrap_or_default();
                    self.call(&body);
                    1
                }
                _ => 0,
            }
        }
    }
}

impl WebClient {
    /// The settings page's layout report (`forza.js`'s reporter, only when the app asked for it):
    /// parse it strictly again (the renderer is not trusted), apply the rate limit, pass it on.
    fn layout(&self, body: &str) {
        let s = &self.state;
        if !s.report_layout {
            return;
        }
        if let Ok(line) = ctl::layout_line(body) {
            if matches!(s.layouts.lock().unwrap().take(Instant::now()), Take::Allow { .. }) {
                s.out.line(line);
            }
        }
    }

    /// A page call: check it again (the renderer is not trusted), apply the rate limit, pass it on.
    fn call(&self, body: &str) {
        let s = &self.state;
        match ctl::call_line(body) {
            Err(e) => {
                s.limited(&s.blocked, "blocked", || ctl::error_line("call", &e));
                // The page's Promise gets the reason now, not after its timeout. Bounded like the
                // rate-limit reply: one reply per message the renderer sent.
                if let Some(id) = ctl::call_id(body) {
                    send_to_renderer("reply", &ctl::error_reply(id, &e));
                }
            }
            Ok((id, line)) => match s.calls.lock().unwrap().take(Instant::now()) {
                Take::Allow { .. } => s.out.line(line),
                Take::Deny => {
                    send_to_renderer("reply", &ctl::error_reply(id, "rate limited: too many forza.call messages"));
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cursor_maps_to_a_name_the_app_knows() {
        for t in [
            CursorType::POINTER,
            CursorType::HAND,
            CursorType::IBEAM,
            CursorType::GRAB,
            CursorType::GRABBING,
            CursorType::NOTALLOWED,
            CursorType::WAIT,
            CursorType::PROGRESS,
            CursorType::HELP,
            CursorType::CROSS,
            CursorType::MOVE,
            CursorType::EASTWESTRESIZE,
            CursorType::NORTHSOUTHRESIZE,
            CursorType::NORTHEASTSOUTHWESTRESIZE,
            CursorType::NORTHWESTSOUTHEASTRESIZE,
            CursorType::NONE,
            CursorType::CUSTOM,
            CursorType::ZOOMIN,
        ] {
            assert!(ctl::CURSORS.contains(&cursor_name(t)), "{t:?}");
        }
        assert_eq!(cursor_name(CursorType::HAND), "pointer");
        assert_eq!(cursor_name(CursorType::IBEAM), "text");
        assert_eq!(cursor_name(CursorType::POINTER), "default");
    }
}
