//! `forza-web`: Chromium (CEF) in offscreen mode, as a helper process of the overlay.
//!
//! Spike (board #261). The app starts this binary with `--forza-shm=PATH --forza-size=WxH`;
//! it renders a page with a transparent background and publishes every finished frame
//! (premultiplied BGRA) into the shared file `PATH` (layout: `proto.rs`), then writes one byte to
//! its stdout so the app wakes up. The app writes `size W H` / `quit` lines to our stdin.
//!
//! The same binary is also CEF's sub-process (`--type=renderer`, `--type=gpu-process`, ...):
//! on Linux CEF re-executes the browser executable for them, `execute_process` handles that.

#[allow(dead_code)] // the reader half is the app's
mod proto;

use std::cell::RefCell;
use std::ffi::c_int;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cef::{args::Args, rc::Rc, *};

const TEST_PAGE: &str = include_str!("testpage.html");

/// What the app asked for on the command line (browser process only).
struct Opts {
    shm: PathBuf,
    size: (i32, i32),
    url: Option<String>,
    /// Folder holding the CEF runtime (`.pak` files, `icudtl.dat`, `locales/`, ...). Default: next
    /// to this executable.
    runtime: Option<PathBuf>,
    /// Extra `--switch[=value]` flags for Chromium, comma separated in `--forza-chromium-flags`.
    chromium_flags: Vec<String>,
}

fn arg(name: &str) -> Option<String> {
    let prefix = format!("--{name}=");
    std::env::args().find_map(|a| a.strip_prefix(&prefix).map(str::to_owned))
}

fn parse_opts() -> Option<Opts> {
    let shm = PathBuf::from(arg("forza-shm")?);
    let (w, h) = arg("forza-size")?.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))?;
    Some(Opts {
        shm,
        size: (w, h),
        url: arg("forza-url"),
        runtime: arg("forza-runtime").map(PathBuf::from),
        chromium_flags: arg("forza-chromium-flags").map(|s| s.split(',').filter(|f| !f.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
    })
}

/// `data:` URL of the built-in test page (percent-encoded; no base64 needed).
fn data_url(html: &str) -> String {
    let mut out = String::from("data:text/html;charset=utf-8,");
    for b in html.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// State shared between CEF's callbacks (UI thread) and the stdin reader thread.
struct State {
    shm: Mutex<proto::Shm>,
    /// Current view size in px (CSS px, device scale is 1).
    size: Mutex<(i32, i32)>,
    /// The app's wake-up pipe (our original stdout), non-blocking. -1 = none.
    notify_fd: c_int,
}

impl State {
    fn notify(&self) {
        if self.notify_fd >= 0 {
            // SAFETY: a one-byte write to a valid fd; EAGAIN (pipe full: the app is behind) is fine.
            unsafe { libc::write(self.notify_fd, [1u8].as_ptr().cast(), 1) };
        }
    }
}

thread_local! {
    /// The browser, on the UI thread only.
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
}

wrap_render_handler! {
    struct WebRenderHandler {
        state: Arc<State>,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (w, h) = *self.state.size.lock().unwrap();
                rect.x = 0;
                rect.y = 0;
                rect.width = w;
                rect.height = h;
            }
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
            if type_ != PaintElementType::default() || buffer.is_null() || width <= 0 || height <= 0 {
                return; // popups (<select> lists) are not part of the overlay
            }
            // SAFETY: CEF guarantees width * height * 4 bytes (BGRA, premultiplied) for the call.
            let px = unsafe { std::slice::from_raw_parts(buffer, width as usize * height as usize * 4) };
            if self.state.shm.lock().unwrap().publish(px, width as u32, height as u32, paint_ns) {
                self.state.notify();
            }
        }
    }
}

wrap_life_span_handler! {
    struct WebLifeSpan;

    impl LifeSpanHandler {
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            quit_message_loop();
        }
    }
}

wrap_client! {
    struct WebClient {
        render: RenderHandler,
        life: LifeSpanHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life.clone())
        }
    }
}

wrap_task! {
    struct ResizeTask;

    impl Task {
        fn execute(&self) {
            BROWSER.with_borrow(|b| {
                if let Some(host) = b.as_ref().and_then(|b| b.host()) {
                    host.was_resized();
                }
            });
        }
    }
}

wrap_task! {
    struct CloseTask;

    impl Task {
        fn execute(&self) {
            let closed = BROWSER.with_borrow_mut(|b| match b.take().and_then(|b| b.host()) {
                Some(host) => {
                    host.close_browser(true as _); // on_before_close quits the loop
                    true
                }
                None => false,
            });
            if !closed {
                quit_message_loop();
            }
        }
    }
}

wrap_app! {
    struct WebApp {
        flags: Vec<String>,
    }

    impl App {
        fn on_before_command_line_processing(&self, _process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            let Some(cl) = command_line else { return };
            cl.append_switch(Some(&"noerrdialogs".into()));
            cl.append_switch(Some(&"enable-logging=stderr".into()));
            for f in &self.flags {
                match f.split_once('=') {
                    Some((k, v)) => cl.append_switch_with_value(Some(&k.into()), Some(&v.into())),
                    None => cl.append_switch(Some(&f.as_str().into())),
                }
            }
        }
    }
}

/// stdin: `size W H` resizes the view, `quit` or EOF (the app is gone) closes the browser.
fn spawn_command_reader(state: Arc<State>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let mut it = line.split_whitespace();
            match it.next() {
                Some("size") => {
                    let (w, h) = (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.parse().ok()));
                    if let (Some(w), Some(h)) = (w, h) {
                        *state.size.lock().unwrap() = (w, h);
                        post_task(ThreadId::UI, Some(&mut ResizeTask::new()));
                    }
                }
                Some("quit") => break,
                _ => {}
            }
        }
        post_task(ThreadId::UI, Some(&mut CloseTask::new()));
    });
}

fn main() -> std::process::ExitCode {
    // CEF's API version must be pinned before any other call.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = Args::new();
    let cmd = args.as_cmd_line().expect("command line");
    let is_browser = cmd.has_switch(Some(&"type".into())) != 1;
    let opts = if is_browser { parse_opts() } else { None };

    let mut app = WebApp::new(opts.as_ref().map(|o| o.chromium_flags.clone()).unwrap_or_default());
    let ret = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if !is_browser {
        // A sub-process (renderer, gpu, ...): done when execute_process returns.
        return std::process::ExitCode::from(ret.clamp(0, 255) as u8);
    }
    let Some(opts) = opts else {
        eprintln!("forza-web: usage: forza-web --forza-shm=PATH --forza-size=WxH [--forza-url=URL] [--forza-runtime=DIR] [--forza-chromium-flags=a,b=c]");
        return std::process::ExitCode::from(2);
    };

    // Our stdout is the wake-up pipe to the app: keep a private non-blocking copy and send
    // everything else (CEF logging, panics) to stderr.
    // SAFETY: plain fd juggling at start-up, before any thread exists.
    let notify_fd = unsafe {
        let fd = libc::dup(1);
        if fd >= 0 {
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        libc::dup2(2, 1);
        fd
    };

    let file = match std::fs::OpenOptions::new().read(true).write(true).open(&opts.shm) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("forza-web: can't open shared memory {}: {e}", opts.shm.display());
            return std::process::ExitCode::from(3);
        }
    };
    // SAFETY: the app created the file with `proto::FILE_SIZE` bytes and keeps it until we exit.
    let mut map = match unsafe { memmap2::MmapOptions::new().len(proto::FILE_SIZE).map_mut(&file) } {
        Ok(m) => m,
        Err(e) => {
            eprintln!("forza-web: can't map shared memory: {e}");
            return std::process::ExitCode::from(3);
        }
    };
    // Both sides have it mapped now: unlink the name so nothing is left in /dev/shm whatever
    // happens to either process (a crash, a SIGKILL of the app).
    let _ = std::fs::remove_file(&opts.shm);
    // SAFETY: the mapping lives until the end of main, after CEF has shut down.
    let shm = unsafe { proto::Shm::from_ptr(map.as_mut_ptr()) };
    shm.init(std::process::id());
    let state = Arc::new(State { shm: Mutex::new(shm), size: Mutex::new(opts.size), notify_fd });

    let path = |p: &Option<PathBuf>| p.as_ref().map(|p| CefString::from(p.to_string_lossy().as_ref())).unwrap_or_default();
    let settings = Settings {
        // Needed for offscreen rendering.
        windowless_rendering_enabled: true as _,
        // The chrome-sandbox helper needs setuid root or user namespaces; the page is our own
        // theme, not the open web. (Documented in docs/features/themes.md.)
        no_sandbox: true as _,
        resources_dir_path: path(&opts.runtime),
        locales_dir_path: path(&opts.runtime.as_ref().map(|r| r.join("locales"))),
        // Transparent until the page paints (alpha must be 0x00 or 0xFF).
        background_color: 0,
        ..Default::default()
    };
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!("forza-web: CEF initialize failed (is the runtime next to the binary, or --forza-runtime=DIR given?)");
        return std::process::ExitCode::from(4);
    }

    spawn_command_reader(state.clone());

    let window_info = WindowInfo { windowless_rendering_enabled: true as _, ..Default::default() };
    let browser_settings = BrowserSettings { windowless_frame_rate: 60, background_color: 0, ..Default::default() };
    let mut client = WebClient::new(WebRenderHandler::new(state.clone()), WebLifeSpan::new());
    let url = opts.url.clone().unwrap_or_else(|| data_url(TEST_PAGE));
    let browser = browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&CefString::from(url.as_str())),
        Some(&browser_settings),
        None,
        None,
    );
    let Some(browser) = browser else {
        eprintln!("forza-web: couldn't create the browser");
        shutdown();
        return std::process::ExitCode::from(5);
    };
    BROWSER.with_borrow_mut(|b| *b = Some(browser));

    run_message_loop();
    shutdown();
    drop(map);
    std::process::ExitCode::SUCCESS
}
