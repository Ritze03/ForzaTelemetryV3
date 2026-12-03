//! `forza-web`: Chromium (CEF) in offscreen mode, as a helper process of the overlay.
//!
//! The app starts this binary with `--forza-shm=PATH --forza-size=WxH --forza-profile=DIR`;
//! it renders a page with a transparent background and publishes every finished frame
//! (premultiplied BGRA) into the shared file `PATH` (layout: `proto.rs`) and tells the app on its
//! stdout. Two modes:
//!
//! * **Phase A / dev** (no `--forza-theme-dir`): the built-in test page or `--forza-url`; stdout
//!   carries one byte per frame, stdin `size W H` / `quit` lines. Unchanged since the spike.
//! * **Theme mode** (`--forza-theme-dir=DIR [--forza-page=REL] [--forza-allow-network]`): the
//!   folder is served under the `forza-theme://theme/` scheme, every other address is refused
//!   (D15), the `forza` script API is injected, and stdin / stdout carry the JSON-line control
//!   protocol. See `docs/features/themes.md`, "Helper protocol".
//!
//! `--forza-profile=DIR` is this instance's own Chromium profile folder (CEF's `root_cache_path`);
//! the app creates it per helper and removes it afterwards (see "Profile directory" in the doc).
//!
//! The same binary is also CEF's sub-process (`--type=renderer`, `--type=gpu-process`, ...):
//! on Linux CEF re-executes the browser executable for them, `execute_process` handles that.

// Windows (release): a GUI-subsystem program, so no console window can ever appear for the helper
// or for the Chromium processes that run this same executable. The control channel is the stdin /
// stdout pipes the app gave it, which work without a console.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod browser;
mod ctl;
#[allow(dead_code)] // the reader half is the app's
mod popup;
mod proto;
mod proxy;
mod renderer;
mod sandbox;
mod theme;

use std::ffi::c_int;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;

use cef::{args::Args, rc::Rc, *};

use browser::{State, ThemeCfg, ThemeHandlers, WebClient, WebLifeSpan, WebRenderHandler};

const TEST_PAGE: &str = include_str!("testpage.html");

/// The longest the helper waits for the app's first `settings` line before it creates the page.
const SETTINGS_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What the app asked for on the command line (browser process only).
struct Opts {
    shm: PathBuf,
    /// The view's size in CSS px.
    size: (i32, i32),
    /// The device scale (`--forza-scale`, default 1): the pictures are `size` times this.
    scale: f32,
    /// This instance's own profile folder. Never shared between two helpers: CEF's singleton lock
    /// lives in it.
    profile: PathBuf,
    /// Phase A only: load this URL instead of the built-in test page.
    url: Option<String>,
    /// Folder holding the CEF runtime (`.pak` files, `icudtl.dat`, `locales/`, ...). Default: next
    /// to this executable.
    runtime: Option<PathBuf>,
    /// Extra `--switch[=value]` flags for Chromium, comma separated in `--forza-chromium-flags`.
    chromium_flags: Vec<String>,
    /// Theme mode: the installed theme's folder, and the page inside it.
    theme_dir: Option<PathBuf>,
    page: String,
    allow_network: bool,
    /// Send a `delivered` line when a data frame reached the page (the app's screenshot mode).
    report_delivery: bool,
    /// A settings page shown inside the app: its script reports the content height and the scroll
    /// room (`layout` lines), see `ctl::layout_line`.
    report_layout: bool,
    /// The app sends a `settings` line first: wait for it before creating the page (theme mode).
    wait_settings: bool,
}

fn arg(name: &str) -> Option<String> {
    let prefix = format!("--{name}=");
    std::env::args().find_map(|a| a.strip_prefix(&prefix).map(str::to_owned))
}

fn flag(name: &str) -> bool {
    let want = format!("--{name}");
    std::env::args().any(|a| a == want)
}

fn parse_opts() -> Option<Opts> {
    let shm = PathBuf::from(arg("forza-shm")?);
    let (w, h) = arg("forza-size")?.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))?;
    let scale = match arg("forza-scale") {
        None => 1.0,
        Some(s) => s.parse::<f32>().ok().filter(|v| (ctl::SCALE_MIN..=ctl::SCALE_MAX).contains(v))?,
    };
    // The first picture must fit the shared memory, like every later one.
    let (pw, ph) = ctl::picture_size(w, h, scale);
    if w < 1 || h < 1 || pw as usize > proto::MAX_W || ph as usize > proto::MAX_H {
        return None;
    }
    Some(Opts {
        shm,
        size: (w, h),
        scale,
        profile: PathBuf::from(arg("forza-profile")?),
        url: arg("forza-url"),
        runtime: arg("forza-runtime").map(PathBuf::from),
        chromium_flags: arg("forza-chromium-flags").map(|s| s.split(',').filter(|f| !f.is_empty()).map(str::to_owned).collect()).unwrap_or_default(),
        theme_dir: arg("forza-theme-dir").map(PathBuf::from),
        page: arg("forza-page").unwrap_or_else(|| "index.html".to_owned()),
        allow_network: flag("forza-allow-network"),
        report_delivery: flag("forza-report-delivery"),
        report_layout: flag("forza-report-layout"),
        wait_settings: flag("forza-wait-settings"),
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

wrap_browser_process_handler! {
    struct WebProcessHandler;

    impl BrowserProcessHandler {
        /// A second process that finds our profile folder locked would hand its command line to
        /// us, and Chromium would open a "New Tab" window for it. Handled = do nothing. (Each
        /// helper has its own profile, so this should never fire: belt and braces.)
        fn on_already_running_app_relaunch(&self, _command_line: Option<&mut CommandLine>, _current_directory: Option<&CefString>) -> c_int {
            1
        }
    }
}

/// Switches every helper process gets, before the user's `--forza-chromium-flags`. Why each:
/// `no-first-run` / `no-default-browser-check`: no first-run page or "make me the default"
/// prompt; `disable-extensions`: nothing here uses extensions, and with the extension system up
/// Chromium creates an empty `extensions` folder next to the executable (its external-extensions
/// path); the rest switch off background work that writes into the profile or uses the network
/// (none of it is needed to render a local page).
///
/// `disable-features` names two Chromium services that talked to Google by themselves in a helper
/// whose page made no request at all (found with a net log; `disable-background-networking` does
/// not cover them): the **network time check** (`NetworkTimeServiceQuerying`, a request to
/// `clients2.google.com/time/1/current`) and the **search "AI mode" eligibility request**
/// (`AimServerRequestOnStartupEnabled`, to `www.google.com/async/folae`). Each name was verified
/// alone: with only the other one the request still left. They are the quiet-by-default layer;
/// the proxy (`proxy.rs`) is what holds when a Chromium update adds the next one.
const FIXED_SWITCHES: &[&str] = &[
    "disable-extensions",
    "noerrdialogs",
    "enable-logging=stderr",
    "no-first-run",
    "no-default-browser-check",
    "disable-background-networking",
    "disable-component-update",
    "disable-sync",
    "disable-features=NetworkTimeServiceQuerying,AimServerRequestOnStartupEnabled,PreconnectToSearch",
];

/// Browser-process switches of theme mode with the network off (D15). The request handlers and
/// the CSP header of the theme scheme (`browser::CSP_NO_NETWORK`) are the first blocks; these are
/// the backstop for what they do not see:
/// * `proxy-server` to a port nothing listens on, and `proxy-bypass-list=<-loopback>` (which
///   removes Chromium's built-in "localhost is never proxied" rule): every http, https, ws and
///   wss connection of the page, including to 127.0.0.1, fails at connect time.
/// * `host-resolver-rules`: no host name resolves, so nothing (a `<link rel=dns-prefetch>`, a
///   preconnect) can leak data through DNS lookups.
///
/// Neither covers WebRTC (UDP): see `renderer::HARDEN_JS`. Chromium's own settings for it, the
/// `force-webrtc-ip-handling-policy=disable_non_proxied_udp` switch and the preferences
/// `webrtc.ip_handling_policy` and `webrtc.udp_port_range=1-1`, were tried and did NOT stop a
/// page's STUN packets (11 packets reached a local UDP listener with all three set).
fn no_network_switches() -> Vec<String> {
    ["proxy-server=http://127.0.0.1:9", "proxy-bypass-list=<-loopback>", "host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1"].map(str::to_owned).to_vec()
}

/// Browser-process switches of theme mode with the network granted: all of Chromium's connections
/// go through the allow-list proxy on `port` (`proxy.rs`), loopback too (`<-loopback>`). No name
/// is resolved by Chromium itself (the proxy resolves, and judges the answer), so DNS prefetch
/// and preconnect leak no names either: `host-resolver-rules` maps every name to "not found".
fn proxied_switches(port: u16) -> Vec<String> {
    vec![
        format!("proxy-server=http://127.0.0.1:{port}"),
        "proxy-bypass-list=<-loopback>".to_owned(),
        "host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1".to_owned(),
    ]
}

wrap_app! {
    struct WebApp {
        flags: Vec<String>,
        // Switches only the browser process gets: the network rules of theme mode (empty in phase A).
        net_switches: Vec<String>,
    }

    impl App {
        // Called in every process, and must register the same schemes in all of them.
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            let Some(registrar) = registrar else { return };
            // standard: normal relative URLs; secure: counts as a secure context; CORS + fetch:
            // ES modules and fetch() work.
            let opts = SchemeOptions::STANDARD.get_raw() | SchemeOptions::SECURE.get_raw() | SchemeOptions::CORS_ENABLED.get_raw() | SchemeOptions::FETCH_ENABLED.get_raw();
            registrar.add_custom_scheme(Some(&CefString::from(theme::SCHEME)), opts as c_int);
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(WebProcessHandler::new())
        }

        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(renderer::ThemeRenderHandler::new())
        }

        fn on_before_command_line_processing(&self, process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            let Some(cl) = command_line else { return };
            // Only the browser process (empty process type) gets the network rules.
            let browser = process_type.is_none_or(|t| t.to_string().is_empty());
            let net: &[String] = if browser { &self.net_switches } else { &[] };
            let all = FIXED_SWITCHES.iter().copied().chain(self.flags.iter().chain(net).map(String::as_str));
            // `disable-features` is one switch: a second one (from `--forza-chromium-flags`) would
            // replace the first, so the values are joined.
            let mut features: Vec<&str> = Vec::new();
            for f in all {
                match f.split_once('=') {
                    Some(("disable-features", v)) => features.push(v),
                    Some((k, v)) => cl.append_switch_with_value(Some(&k.into()), Some(&v.into())),
                    None => cl.append_switch(Some(&f.into())),
                }
            }
            if !features.is_empty() {
                cl.append_switch_with_value(Some(&"disable-features".into()), Some(&features.join(",").as_str().into()));
            }
        }
    }
}

/// stdin: the app's commands (`ctl::parse_line`); `quit` or EOF (the app is gone) closes the browser.
fn spawn_command_reader(state: Arc<State>, theme_mode: bool) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            match ctl::parse_line(&line) {
                Ok(Some(ctl::Cmd::Quit)) => break,
                Ok(Some(cmd)) => browser::handle(&state, cmd),
                Ok(None) => {}
                Err(e) => {
                    eprintln!("forza-web: bad command: {e}");
                    if theme_mode {
                        state.out.line(ctl::error_line("command", &e));
                    }
                }
            }
        }
        browser::close();
    });
}

fn main() -> std::process::ExitCode {
    // CEF's API version must be pinned before any other call.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);

    let args = Args::new();
    let cmd = args.as_cmd_line().expect("command line");
    let is_browser = cmd.has_switch(Some(&"type".into())) != 1;
    let opts = if is_browser { parse_opts() } else { None };

    let flags = opts.as_ref().map(|o| o.chromium_flags.clone()).unwrap_or_default();
    // Chromium's own sandbox (D24): decided here, in the browser process and before anything else
    // starts (the probe forks), because Chromium itself dies on a system that can't provide it.
    let sandbox = if is_browser { sandbox::decide(&flags) } else { sandbox::Decision { kind: sandbox::Kind::Namespace, why: String::new() } };
    // This app is for `execute_process`, which in a sub-process is all that runs. The browser
    // process makes its own below, once the network rules (and the proxy's port) are known.
    let mut app = WebApp::new(flags.clone(), Vec::new());
    let ret = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if !is_browser {
        // A sub-process (renderer, gpu, ...): done when execute_process returns.
        return std::process::ExitCode::from(ret.clamp(0, 255) as u8);
    }
    let Some(opts) = opts else {
        eprintln!(
            "forza-web: usage: forza-web --forza-shm=PATH --forza-size=WxH [--forza-scale=F] --forza-profile=DIR [--forza-runtime=DIR] [--forza-chromium-flags=a,b=c]\n  \
             dev:   [--forza-url=URL]\n  theme: [--forza-theme-dir=DIR [--forza-page=REL] [--forza-allow-network] [--forza-report-delivery] [--forza-wait-settings] [--forza-report-layout]]"
        );
        return std::process::ExitCode::from(2);
    };

    // Theme mode: the folder must exist, and the page name must not leave it.
    let theme_cfg = match &opts.theme_dir {
        None => None,
        Some(dir) => {
            let root = match std::fs::canonicalize(dir) {
                Ok(r) if r.is_dir() => r,
                _ => {
                    eprintln!("forza-web: --forza-theme-dir {} is not a folder", dir.display());
                    return std::process::ExitCode::from(2);
                }
            };
            if !theme::page_is_sane(&opts.page) {
                eprintln!("forza-web: --forza-page {:?} is not a path inside the theme folder", opts.page);
                return std::process::ExitCode::from(2);
            }
            let gate = opts.allow_network.then(|| Arc::new(proxy::Gate::default()));
            Some(ThemeCfg { root, policy: theme::Policy { allow_network: opts.allow_network }, gate })
        }
    };
    let theme_mode = theme_cfg.is_some();

    // Our stdout is the channel to the app: keep a private copy that no Chromium child inherits and
    // send everything else (CEF logging, panics, children) to stderr. Linux phase A: a non-blocking
    // byte pipe. Theme mode: JSON lines written by a thread (blocking). Windows: theme mode only.
    #[cfg(windows)]
    if !theme_mode {
        eprintln!("forza-web: on Windows only theme mode (--forza-theme-dir) is available");
        return std::process::ExitCode::from(2);
    }
    #[cfg(unix)]
    let out = {
        use std::os::fd::FromRawFd;
        // SAFETY: plain fd juggling at start-up, before any thread exists.
        let notify_fd = unsafe {
            let fd = libc::dup(1);
            if fd >= 0 {
                if !theme_mode {
                    libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
                }
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            libc::dup2(2, 1);
            fd
        };
        // SAFETY: `notify_fd` is ours alone (the dup made above) and is handed to the file.
        if theme_mode && notify_fd >= 0 { browser::Out::lines(unsafe { std::fs::File::from_raw_fd(notify_fd) }) } else { browser::Out::Bytes(notify_fd) }
    };
    #[cfg(windows)]
    let out = match take_stdout() {
        Some(file) => browser::Out::lines(file),
        None => {
            eprintln!("forza-web: no usable stdout pipe to the app");
            return std::process::ExitCode::from(3);
        }
    };

    // The shared memory the app made: Linux a file in /dev/shm (unlinked once both sides have it
    // mapped, so nothing stays whatever happens to either process), Windows a named file mapping
    // (gone when the last handle closes).
    #[cfg(unix)]
    let mut map = {
        let file = match std::fs::OpenOptions::new().read(true).write(true).open(&opts.shm) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("forza-web: can't open shared memory {}: {e}", opts.shm.display());
                return std::process::ExitCode::from(3);
            }
        };
        // SAFETY: the app created the file with `proto::FILE_SIZE` bytes and keeps it until we exit.
        let map = match unsafe { memmap2::MmapOptions::new().len(proto::FILE_SIZE).map_mut(&file) } {
            Ok(m) => m,
            Err(e) => {
                eprintln!("forza-web: can't map shared memory: {e}");
                return std::process::ExitCode::from(3);
            }
        };
        let _ = std::fs::remove_file(&opts.shm);
        map
    };
    #[cfg(windows)]
    let mut map = match proto::win::Mapping::open(&opts.shm.to_string_lossy()) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("forza-web: can't open shared memory {}: {e}", opts.shm.display());
            return std::process::ExitCode::from(3);
        }
    };
    // SAFETY: the mapping lives until the end of main, after CEF has shut down.
    let shm = unsafe { proto::Shm::from_ptr(map.as_mut_ptr()) };
    shm.init(std::process::id());
    let state = Arc::new(State::new(shm, opts.size, opts.scale, out, theme_cfg, opts.report_delivery, opts.report_layout));

    let path = |p: &Option<PathBuf>| p.as_ref().map(|p| CefString::from(p.to_string_lossy().as_ref())).unwrap_or_default();
    if let Err(e) = std::fs::create_dir_all(&opts.profile) {
        eprintln!("forza-web: can't create the profile folder {}: {e}", opts.profile.display());
        return std::process::ExitCode::from(3);
    }
    let profile = path(&Some(opts.profile.clone()));
    let settings = Settings {
        // Needed for offscreen rendering.
        windowless_rendering_enabled: true as _,
        // Chromium's sandbox is on unless `sandbox::decide` found the system can't provide it or
        // the no-sandbox flag was given (docs/features/themes.md, "The sandbox (I23)").
        no_sandbox: (sandbox.kind == sandbox::Kind::Off) as _,
        // Both set, to our own folder: without them CEF uses `~/.config/cef_user_data`, shared by
        // every instance (a second helper then hands its URL to the first, which opens a real
        // window). `cache_path` = `root_cache_path` puts the default profile in that folder.
        root_cache_path: profile.clone(),
        cache_path: profile,
        resources_dir_path: path(&opts.runtime),
        locales_dir_path: path(&opts.runtime.as_ref().map(|r| r.join("locales"))),
        // Transparent until the page paints (alpha must be 0x00 or 0xFF).
        background_color: 0,
        ..Default::default()
    };
    // The network rules of theme mode. Granted: every connection goes through the allow-list
    // proxy, started here (a thread, so after the fd juggling above). The helper must not run
    // with an open network because the proxy could not start.
    let net_switches = match state.theme.as_ref() {
        None => Vec::new(),
        Some(t) => match &t.gate {
            None => no_network_switches(),
            Some(gate) => {
                gate.attach(&state);
                match proxy::start(gate.clone()) {
                    Ok(port) => proxied_switches(port),
                    Err(e) => {
                        eprintln!("forza-web: can't start the proxy for the network access: {e}");
                        return std::process::ExitCode::from(5);
                    }
                }
            }
        },
    };
    let mut app = WebApp::new(flags, net_switches);
    if initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!("forza-web: CEF initialize failed (is the runtime next to the binary, or --forza-runtime=DIR given?)");
        return std::process::ExitCode::from(4);
    }

    if theme_mode {
        let mut factory = browser::ThemeFactory::new(state.clone());
        if register_scheme_handler_factory(Some(&CefString::from(theme::SCHEME)), Some(&CefString::from(theme::HOST)), Some(&mut factory)) != 1 {
            eprintln!("forza-web: couldn't register the {} scheme", theme::SCHEME);
            shutdown();
            return std::process::ExitCode::from(5);
        }
    }

    spawn_command_reader(state.clone(), theme_mode);

    let window_info = WindowInfo { windowless_rendering_enabled: true as _, ..Default::default() };
    let browser_settings = BrowserSettings { windowless_frame_rate: 60, background_color: 0, ..Default::default() };
    let extra = theme_mode.then(|| ThemeHandlers::new(&state));
    let mut client = WebClient::new(state.clone(), WebRenderHandler::new(state.clone()), WebLifeSpan::new(theme_mode), extra);
    let url = if theme_mode {
        theme::page_url(&opts.page)
    } else {
        opts.url.clone().unwrap_or_else(|| data_url(TEST_PAGE))
    };
    // The theme's settings travel with the browser's creation (`extra_info`), so the renderer has
    // them before the first page's scripts run. The app sends them as its first stdin line; waiting
    // for it is a pipe read (CEF's own start took far longer already), with a limit so a caller that
    // never sends one costs a delay, not a hang.
    let mut extra_info = None;
    if theme_mode && opts.wait_settings {
        match state.wait_for_settings(SETTINGS_WAIT) {
            Some(text) => {
                extra_info = dictionary_value_create();
                if let Some(d) = extra_info.as_mut() {
                    d.set_string(Some(&CefString::from(renderer::EXTRA_SETTINGS)), Some(&CefString::from(text.as_str())));
                }
            }
            None => eprintln!("forza-web: no settings line from the app within {} s; the page starts without them", SETTINGS_WAIT.as_secs()),
        }
    }
    // A settings page in the app: tell the renderer to give the page's script the layout reporter.
    if theme_mode && opts.report_layout {
        if extra_info.is_none() {
            extra_info = dictionary_value_create();
        }
        if let Some(d) = extra_info.as_mut() {
            d.set_string(Some(&CefString::from(renderer::EXTRA_LAYOUT)), Some(&CefString::from("1")));
        }
    }
    let browser = browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&CefString::from(url.as_str())),
        Some(&browser_settings),
        extra_info.as_mut(),
        None,
    );
    let Some(browser) = browser else {
        eprintln!("forza-web: couldn't create the browser");
        shutdown();
        return std::process::ExitCode::from(5);
    };
    browser::set_browser(browser);
    state.out.line(ctl::ready_line(sandbox.kind.as_str(), &sandbox.why));
    if !theme_mode {
        eprintln!("forza-web: Chromium sandbox: {} {}", sandbox.kind.as_str(), sandbox.why);
    }

    run_message_loop();
    shutdown();
    drop(map);
    // The folder is ours alone; the app removes it too (and sweeps those of dead apps). Only a
    // folder inside a `web-profile` directory is deleted, so a stray argument cannot cost files.
    if opts.profile.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "web-profile") {
        let _ = std::fs::remove_dir_all(&opts.profile);
    }
    std::process::ExitCode::SUCCESS
}

/// Windows: a private, non-inheritable copy of the stdout pipe (the channel to the app); the
/// process's own stdout becomes stderr, so what Chromium or a panic prints never lands in the
/// protocol, and the original handle is closed so the copy is the only one holding the pipe.
#[cfg(windows)]
fn take_stdout() -> Option<std::fs::File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain handle calls at start-up, before any thread exists; the duplicate is ours alone.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out == INVALID_HANDLE_VALUE {
            return None;
        }
        let me = GetCurrentProcess();
        let mut dup: HANDLE = std::ptr::null_mut();
        if DuplicateHandle(me, out, me, &mut dup, 0, 0, DUPLICATE_SAME_ACCESS) == 0 || dup.is_null() {
            return None;
        }
        let err = GetStdHandle(STD_ERROR_HANDLE);
        SetStdHandle(STD_OUTPUT_HANDLE, err);
        if err != out {
            CloseHandle(out);
        }
        Some(std::fs::File::from_raw_handle(dup))
    }
}
