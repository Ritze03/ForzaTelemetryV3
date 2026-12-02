//! The helper process of an HTML theme, as the app sees it (plan step I7; Linux only for now).
//!
//! Two layers, both owned by the overlay thread:
//!
//! * [`Host`] is **one** `forza-web` process: its shared-memory file, its Chromium profile
//!   folder, a reader thread for the helper's stdout and a writer thread for its stdin. Dropping
//!   it stops the helper, reaps it and removes the file and the folder.
//! * [`Supervisor`] decides *which* theme runs, starts and restarts the host with a backoff,
//!   gives up for the session after repeated failures, and keeps the [`ThemeState`] the UI reads.
//!
//! Nothing in here touches GL or the Wayland/X11 surface: the overlay glue (`overlay/web.rs`)
//! calls in, and gets woken through a calloop channel when the helper says something.
//! The protocol is in `docs/features/themes.md`, "Helper protocol".
//!
//! **Everything the helper sends is untrusted text** (the page behind it is someone else's
//! JavaScript): lines are capped before they are parsed, texts are capped and stripped of control
//! characters before they are logged or shown, and nothing from a line is ever used as a path or a
//! command.

use std::collections::VecDeque;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::calloop::channel::Sender;

use super::manifest::DataKind;
use super::settings::{self, Settings};
use super::testmode::{self, Watcher};
use super::{Theme, ThemeState, ThemeStatus};
use crate::hud::placement::{self, MapSlot, Placement};
use crate::i18n::tr;

/// The shared-memory wire format, included from the helper's crate by path so the app needs no
/// `cef` dependency and the two sides cannot drift.
#[path = "../../crates/forza-web/src/proto.rs"]
#[allow(dead_code)]
pub mod proto;

/// How long a started helper may take to say `ready` (a cold start of the 1.4 GB runtime took 3 s
/// once). Past it the start counts as failed.
pub const READY_TIMEOUT: Duration = Duration::from_secs(15);
/// Starts in a row that may fail before the theme is given up for the session.
pub const MAX_ATTEMPTS: u8 = 3;
/// A helper that delivered frames for this long before it failed starts the count over: a crash
/// after hours is not "3 crashes in a row".
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
/// Longest helper line that is parsed (a page call is at most 256 KiB, the helper enforces it).
const MAX_LINE: usize = 512 * 1024;
/// Longest text taken from a helper message into a log line or a reason.
const MAX_TEXT: usize = 300;
/// Queued commands (everything but data) waiting for the writer thread. A theme cannot make it
/// grow: its calls are rate limited by the helper, and each costs one reply here.
const MAX_QUEUED_CMDS: usize = 1024;
/// Page problems (`not-found`, `call`, `command` errors) logged per helper, then counted only.
const MAX_LOGGED_ERRORS: u32 = 20;

/// What the helper said that the overlay thread must act on. Everything else (`console`,
/// `blocked`, `resized`, ...) is handled on the reader thread.
#[derive(Debug, PartialEq)]
pub enum HostEvent {
    Ready,
    /// A new picture is in the shared memory. Coalesced: at most one is queued at a time.
    Frame,
    /// A page finished loading; `status` is the main document's HTTP-like status.
    Loaded(i64),
    /// The page's minimap placement appeared, vanished or changed its style (`hud::placement`).
    /// Coalesced like `Frame`. A moved rectangle sends nothing: the next frame uses it.
    Placement,
    /// A data frame reached the page and its handlers ran; `ns` is `CLOCK_MONOTONIC` then, the
    /// clock of a frame's `paint_ns`. Only sent when the host was started with `screenshot`.
    Delivered(u64),
    Error { kind: String, msg: String },
    /// The helper's stdout closed: it is gone (or going).
    Eof,
    /// The pointer the page asks for (a settings page shown in the app, I16). Only when it changes.
    Cursor(PageCursor),
    /// The page's selected text, the answer to [`Host::copy`]; already capped and stripped of control characters.
    Selection(String),
    /// The helper refused the page's first request to an address on the internet (once per helper):
    /// the Theme page tells the user the network is off for this theme.
    Blocked,
    /// A settings page's layout report (see [`Layout`]); only when the host was started for a page shown in the app.
    Layout(Layout),
}

/// What a settings page shown in the app tells it about itself (the helper's `layout` line, from the
/// reporter in `assets/theme-api/forza.js`): the content height in CSS px (already clamped by the
/// helper, clamped again here) and whether the wheel can still scroll something under the pointer
/// up / down. The Theme page sizes the card from `h` and lets the wheel through to the tab when
/// there is no room (`ui/settings_view.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub h: u32,
    pub up: bool,
    pub down: bool,
}

/// The tallest content height taken from a report (CSS px).
pub const MAX_LAYOUT_H: f64 = 100_000.0;

impl Layout {
    /// From the helper's `{"t":"layout","h":N,"up":b,"down":b}`; `None` when a member is missing or
    /// the wrong type or the height is not a finite number. The height is clamped to `0..=MAX_LAYOUT_H`.
    fn parse(m: &serde_json::Map<String, serde_json::Value>) -> Option<Self> {
        let h = m.get("h")?.as_f64().filter(|h| h.is_finite())?;
        Some(Self { h: h.clamp(0.0, MAX_LAYOUT_H) as u32, up: m.get("up")?.as_bool()?, down: m.get("down")?.as_bool()? })
    }
}

/// The pointer shape a page asked for, the helper's small set of names (`ctl::CURSORS` in
/// `crates/forza-web`); anything else the helper reports is `Default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageCursor {
    #[default]
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
    NotAllowed,
    Wait,
    Progress,
    Help,
    Crosshair,
    Move,
    ResizeH,
    ResizeV,
    ResizeNesw,
    ResizeNwse,
    None,
}

impl PageCursor {
    fn parse(name: &str) -> Self {
        match name {
            "pointer" => Self::Pointer,
            "text" => Self::Text,
            "grab" => Self::Grab,
            "grabbing" => Self::Grabbing,
            "not-allowed" => Self::NotAllowed,
            "wait" => Self::Wait,
            "progress" => Self::Progress,
            "help" => Self::Help,
            "crosshair" => Self::Crosshair,
            "move" => Self::Move,
            "ew-resize" => Self::ResizeH,
            "ns-resize" => Self::ResizeV,
            "nesw-resize" => Self::ResizeNesw,
            "nwse-resize" => Self::ResizeNwse,
            "none" => Self::None,
            _ => Self::Default,
        }
    }
}

/// One picture of a page, copied out of the shared memory: `w` x `h` px, RGBA, premultiplied
/// alpha (what egui textures take). `id` is the helper's frame counter.
pub struct PageFrame {
    pub id: u64,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Longest selection taken from the helper (characters); the helper caps it too.
const MAX_SELECTION: usize = 16 * 1024;

/// Which Chromium sandbox the helper's processes run in (`sandbox` of its `ready` line, D24).
/// `Namespace` = unprivileged user, pid and net namespaces plus seccomp-bpf; `Setuid` = the
/// setuid-root `chrome-sandbox`; `Off` = none (the system can't provide one, or `no-sandbox` was
/// passed in `FORZA_WEB_FLAGS`). See `docs/features/themes.md`, "The sandbox (I23)".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandbox {
    Namespace,
    Setuid,
    Off,
}

impl Sandbox {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "namespace" => Some(Self::Namespace),
            "setuid" => Some(Self::Setuid),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// The one log line about the sandbox, per helper start: `sandbox` and `why` are the helper's
/// `ready` members (`why` is already cleaned).
fn sandbox_line(sandbox: Option<Sandbox>, why: &str) -> String {
    match sandbox {
        Some(Sandbox::Off) => format!("overlay: theme helper: Chromium's sandbox is OFF, the theme runs without it: {why}"),
        Some(k) => format!("overlay: theme helper: Chromium's sandbox is on ({})", if k == Sandbox::Setuid { "setuid helper" } else { "namespaces" }),
        None => "overlay: theme helper: the helper did not say whether Chromium's sandbox is on".to_string(),
    }
}

/// Events carry the generation of the host that produced them, so what a stopped host's reader
/// still sends is recognised and dropped.
pub type EventTx = Sender<(u64, HostEvent)>;

// ---- resolving the files -----------------------------------------------------------------------

/// The helper binary: `FORZA_WEB_BIN`, else `forza-web` next to the app's executable, else
/// `../release/forza-web` (a dev checkout builds the app in debug and the helper in release).
pub fn find_helper() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("FORZA_WEB_BIN").filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() { Ok(p) } else { Err(tr("FORZA_WEB_BIN={path} does not exist").replace("{path}", &p.display().to_string())) };
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let dir = exe.parent().ok_or("no exe dir")?;
    // `forza-web.exe` on Windows (`EXE_SUFFIX`).
    let name = format!("forza-web{}", std::env::consts::EXE_SUFFIX);
    [dir.join(&name), dir.join("../release").join(&name)]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| helper_not_found(&exe))
}

/// The reason `find_helper` gives (one place, so the Theme page's test pictures show the real text):
/// what is missing and, on Linux, what to do. *Why the second sentence:* the user can act on it
/// (the installer builds the helper when cmake, ninja and a C++ compiler are there).
pub fn helper_not_found(exe: &std::path::Path) -> String {
    let what = tr("the forza-web helper was not found next to {path}").replace("{path}", &exe.display().to_string());
    if cfg!(target_os = "linux") {
        format!("{what}. {}", tr("Install cmake, ninja and a C++ compiler, then update or reinstall the app; it builds the helper then."))
    } else {
        what
    }
}

/// The reason the overlay falls back to the built-in HUD when the helper reports a load error.
pub fn page_load_failed(msg: &str) -> String {
    format!("{} {msg}", tr("the theme's page did not load:"))
}

/// The Chromium runtime folder: `FORZA_WEB_RUNTIME` (exactly that folder, no further search, so a
/// wrong path is an error and not a silent other runtime), else `<app data>/web-runtime`, where
/// the download puts it. An explicit folder must hold `libcef.so` (a development folder has no
/// version marker); the default folder must be one `runtime::status()` calls `Ready`, the rule the
/// Theme page applies too. *Why:* `libcef.so` alone is there while an unpack is half done (or
/// after a failed one), and `--screenshot` / `--test-overlay` would then start a helper on it and
/// fail with a Chromium error instead of saying the runtime is not installed.
pub fn find_runtime() -> Result<PathBuf, String> {
    let explicit = std::env::var_os("FORZA_WEB_RUNTIME").filter(|p| !p.is_empty()).map(PathBuf::from);
    resolve_runtime(explicit, &crate::config::app_data_dir())
}

fn resolve_runtime(explicit: Option<PathBuf>, base: &std::path::Path) -> Result<PathBuf, String> {
    use super::runtime::{self, Status};
    let dir = match explicit {
        Some(dir) => dir,
        None => {
            let dir = runtime::runtime_dir_in(base);
            return match runtime::status_in(base) {
                Status::Ready { .. } => Ok(dir),
                Status::WrongVersion { found } => Err(tr("the Chromium runtime in {dir} is version {found}, not {want}; install the current one on the Overlay tab, Renderer, System")
                    .replace("{dir}", &dir.display().to_string())
                    .replace("{found}", &found)
                    .replace("{want}", runtime::CEF_VERSION)),
                Status::Missing | Status::Partial => Err(tr("the Chromium runtime is not installed (no complete install in {dir}); install it on the Overlay tab, Renderer, System").replace("{dir}", &dir.display().to_string())),
            };
        }
    };
    if dir.join(runtime::LIB_NAME).is_file() {
        Ok(dir)
    } else {
        // The translated sentence names `libcef.so`; on Windows the file is `libcef.dll`.
        Err(tr("the Chromium runtime is missing (no libcef.so in {dir})").replace("libcef.so", runtime::LIB_NAME).replace("{dir}", &dir.display().to_string()))
    }
}

/// Extra Chromium switches for every helper process: `FORZA_WEB_FLAGS` if set (even empty), else
/// `disable-gpu`. *Why the default:* it halves the helper's CPU and keeps it off the GPU the game
/// is using (measured in the spike, "Flags and settings the helper ends up with").
///
/// On Linux `ozone-platform=headless` is added unless `FORZA_WEB_FLAGS` names a platform itself: the helper
/// draws offscreen and needs no display connection (the screenshot mode has none to give). *Why for
/// the overlay too (I23):* with the Wayland platform Chromium leaves the **GPU process without its
/// seccomp filter** (measured: `Seccomp: 0`, against `2` with the headless platform), so the
/// default keeps every process of the helper inside the sandbox. Picture and CPU are the same
/// (spike: "no effect"; I23: same pixels in headless sway).
fn chromium_flags() -> String {
    let flags = std::env::var("FORZA_WEB_FLAGS").unwrap_or_else(|_| "disable-gpu".to_string());
    // Windows has no ozone platform to choose (Chromium draws with its own, windowless here).
    #[cfg(target_os = "linux")]
    let flags = with_headless_ozone(flags);
    flags
}

#[cfg(target_os = "linux")]
fn with_headless_ozone(flags: String) -> String {
    if flags.split(',').any(|f| f.starts_with("ozone-platform=")) {
        flags
    } else if flags.is_empty() {
        "ozone-platform=headless".to_string()
    } else {
        format!("{flags},ozone-platform=headless")
    }
}

/// Second part of a profile folder / shm name (`<app pid>-<n>`): one per helper this process starts.
static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Parent of the helpers' profile folders (on disk on purpose: /tmp and /dev/shm are RAM).
fn profile_root() -> PathBuf {
    crate::config::app_data_dir().join("web-profile")
}

#[cfg(unix)]
pub(super) fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists. EPERM = it exists, but is not ours.
    unsafe { libc::kill(pid, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Windows: the process can be opened and has not exited (a reused pid reads as alive, which only
/// costs a stale folder, like on Linux). Access denied = it exists, but is not ours.
#[cfg(windows)]
pub(super) fn pid_alive(pid: i32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: plain calls; the handle is closed again.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        !ok || code == STILL_ACTIVE
    }
}

/// Windows: one job object for every helper this process starts, set to kill all its processes when
/// the last handle closes (which is when the app ends, however it ends). Chromium's own child
/// processes join their parent's job, so none can outlive the app: the Windows counterpart of the
/// helper noticing its stdin close, for the case that nobody gets to say `quit` (a crash, a kill).
#[cfg(windows)]
fn assign_to_kill_job(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // The handle is kept for the life of the process (an address, so the static is `Send`); 0 = could not be made.
    static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let job = *JOB.get_or_init(|| {
        // SAFETY: plain calls; `info` is a zeroed plain-data struct of the size passed.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return 0;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            if SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), size) == 0 {
                return 0;
            }
            job as usize
        }
    });
    if job == 0 {
        eprintln!("overlay: theme helper: no job object, the helper is not tied to the app's lifetime (it still ends when its stdin closes)");
        return;
    }
    // SAFETY: the job handle is valid for the process's life; the child handle is held by `child`.
    if unsafe { AssignProcessToJobObject(job as *mut std::ffi::c_void, child.as_raw_handle()) } == 0 {
        eprintln!("overlay: theme helper: could not put the helper in the job object: {}", io::Error::last_os_error());
    }
}

/// The shared memory of one helper, as the app holds it: on Linux a file in `/dev/shm` mapped with
/// `memmap2` (the helper unlinks it once it has mapped it too), on Windows a named file mapping
/// backed by the page file (`proto::win`). Both are `FILE_SIZE` bytes and carry the same layout.
#[cfg(unix)]
type Mapped = memmap2::MmapMut;
#[cfg(windows)]
type Mapped = proto::win::Mapping;

/// The name the helper is given (`--forza-shm=`): a path on Linux, a mapping name on Windows (`Local\`
/// = this login session only).
#[cfg(unix)]
fn shm_name(n: u32) -> String {
    format!("/dev/shm/forza-web-{}-{n}", std::process::id())
}
#[cfg(windows)]
fn shm_name(n: u32) -> String {
    format!("Local\\forza-web-{}-{n}", std::process::id())
}

#[cfg(unix)]
fn create_shm(name: &str) -> Result<Mapped, String> {
    let shm_path = PathBuf::from(name);
    // `create_new` (O_EXCL) + O_NOFOLLOW: the name is predictable and /dev/shm is a
    // world-writable sticky directory, so never open something somebody else put there. A
    // leftover of ours (an app with the same pid that was SIGKILLed before the helper
    // unlinked it) is removed once and the creation retried.
    let open_new = || OpenOptions::new().read(true).write(true).create_new(true).custom_flags(libc::O_NOFOLLOW).mode(0o600).open(&shm_path);
    let file = match open_new() {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&shm_path);
            open_new()
        }
        r => r,
    }
    .map_err(|e| format!("{} {}: {e}", tr("shared memory"), shm_path.display()))?;
    let cleanup = |e: String| {
        let _ = std::fs::remove_file(&shm_path);
        e
    };
    file.set_len(proto::FILE_SIZE as u64).map_err(|e| cleanup(format!("{}: {e}", tr("shared memory size"))))?;
    // SAFETY: a file we just created and sized, only ever accessed through `proto`'s atomics.
    unsafe { memmap2::MmapOptions::new().len(proto::FILE_SIZE).map_mut(&file) }.map_err(|e| cleanup(format!("mmap: {e}")))
}

#[cfg(windows)]
fn create_shm(name: &str) -> Result<Mapped, String> {
    proto::win::Mapping::create(name).map_err(|e| format!("{} {name}: {e}", tr("shared memory")))
}

/// Remove `web-profile/<pid>-<n>` folders of apps that are gone (a SIGKILLed app cannot clean up
/// after itself, and the helper's own cleanup only runs on a clean exit). A reused pid keeps its
/// stale folder until that process ends; that costs disk space only.
fn remove_stale_profiles() {
    let Ok(dir) = std::fs::read_dir(profile_root()) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.split_once('-')).and_then(|(pid, _)| pid.parse::<i32>().ok());
        if let Some(pid) = pid.filter(|&p| p > 0 && !pid_alive(p)) {
            eprintln!("overlay: theme: removing the profile folder {} of the dead process {pid}", entry.path().display());
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

// ---- text from the helper ------------------------------------------------------------------------

/// A helper text made safe to log or show: control characters become `?`, cut to [`MAX_TEXT`] chars.
fn clean(s: &str) -> String {
    s.chars().take(MAX_TEXT).map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// Read one `\n`-terminated line into `buf` (without the newline), keeping at most `max` bytes.
/// `Ok(None)` = end of stream; `Ok(Some(false))` = the line was longer than `max` and is dropped
/// (the rest of it is consumed, so the next call starts on the next line).
fn read_capped<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> io::Result<Option<bool>> {
    buf.clear();
    let mut overflow = false;
    let mut any = false;
    loop {
        let avail = match r.fill_buf() {
            Ok(a) => a,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if avail.is_empty() {
            return Ok(if any { Some(!overflow) } else { None });
        }
        any = true;
        let (take, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i, true),
            None => (avail.len(), false),
        };
        if !overflow {
            if buf.len() + take > max {
                overflow = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&avail[..take]);
            }
        }
        r.consume(take + usize::from(done));
        if done {
            return Ok(Some(!overflow));
        }
    }
}

/// The helper command for one kind of data on request: `{"t":"static","k":"roads","d":{...}}`.
/// `json` is the text of an object made by `statics`.
fn static_line(kind: DataKind, json: &str) -> String {
    format!("{{\"t\":\"static\",\"k\":\"{}\",\"d\":{json}}}", kind.as_str())
}

// ---- the writer side ---------------------------------------------------------------------------

/// Everything bound for the helper's stdin. Commands are queued in order; `data` is a single slot
/// where a newer frame replaces an older one the writer has not sent yet (the helper keeps only
/// the newest anyway). Nothing here blocks: the overlay thread only ever locks it for a push.
#[derive(Default)]
struct Outbox {
    q: Mutex<OutQ>,
    cv: Condvar,
}

#[derive(Default)]
struct OutQ {
    cmds: VecDeque<String>,
    data: Option<String>,
    /// The newest settings not yet sent (latest wins, like `data`), and the revision of the newest
    /// one ever put here: an older one that arrives late (two threads changed the settings at
    /// once) is dropped.
    settings: Option<settings::Snapshot>,
    settings_rev: u64,
    /// The earliest the next `settings` line may go out ([`SETTINGS_EVERY`]).
    settings_not_before: Option<Instant>,
    closed: bool,
}

/// At most one `settings` line per this long, whatever the pages do: each one is parsed by the
/// helper and by the page's script, and can be up to 256 KiB. The first after a pause goes at once.
const SETTINGS_EVERY: Duration = Duration::from_millis(33);

impl Outbox {
    /// Newest-wins slot for the settings; never blocks.
    fn settings(&self, snap: &settings::Snapshot) {
        if let Ok(mut q) = self.q.lock() {
            if snap.rev > q.settings_rev {
                q.settings_rev = snap.rev;
                q.settings = Some(snap.clone());
            }
        }
        self.cv.notify_one();
    }

    fn cmd(&self, line: String) {
        if let Ok(mut q) = self.q.lock() {
            if q.cmds.len() < MAX_QUEUED_CMDS {
                q.cmds.push_back(line);
            }
        }
        self.cv.notify_one();
    }

    fn data(&self, line: String) {
        if let Ok(mut q) = self.q.lock() {
            q.data = Some(line);
        }
        self.cv.notify_one();
    }

    /// No more input: the writer sends what is queued, then closes the helper's stdin.
    fn close(&self) {
        if let Ok(mut q) = self.q.lock() {
            q.closed = true;
        }
        self.cv.notify_one();
    }
}

/// The writer thread: commands first (in order), then the newest data. A blocked `write` (a helper
/// that stopped reading) only blocks this thread; stopping the host kills the helper, which breaks
/// the pipe and ends the thread.
fn writer(mut stdin: ChildStdin, out: Arc<Outbox>) {
    loop {
        let (settings, cmds, data, closed) = {
            let Ok(mut q) = out.q.lock() else { return };
            loop {
                let now = Instant::now();
                let wait = match (&q.settings, q.settings_not_before) {
                    (Some(_), Some(t)) if t > now => Some(t - now),
                    _ => None,
                };
                let settings_due = q.settings.is_some() && wait.is_none();
                if settings_due || !q.cmds.is_empty() || q.data.is_some() || q.closed {
                    break;
                }
                q = match wait {
                    Some(w) => match out.cv.wait_timeout(q, w) {
                        Ok((q, _)) => q,
                        Err(_) => return,
                    },
                    None => match out.cv.wait(q) {
                        Ok(q) => q,
                        Err(_) => return,
                    },
                };
            }
            let due = q.settings.is_some() && q.settings_not_before.is_none_or(|t| t <= Instant::now());
            let settings = if due {
                q.settings_not_before = Some(Instant::now() + SETTINGS_EVERY);
                q.settings.take()
            } else {
                None
            };
            (settings, std::mem::take(&mut q.cmds), q.data.take(), q.closed)
        };
        // The settings first (a reply queued with them then finds the page already up to date),
        // then commands before data: a `resume` queued before a frame reaches the helper before
        // it, and a `pause` queued after a frame is not undone by that frame (the helper drops
        // data while paused anyway).
        let mut ok = true;
        let settings_line = settings.map(|s| s.line());
        for line in settings_line.iter().map(String::as_str).chain(cmds.iter().map(String::as_str)).chain(data.as_deref()) {
            ok &= stdin.write_all(line.as_bytes()).and_then(|()| stdin.write_all(b"\n")).is_ok();
        }
        if !ok || stdin.flush().is_err() || closed {
            return; // dropping `stdin` is the EOF the helper takes as "quit"
        }
    }
}

// ---- one helper process ------------------------------------------------------------------------

/// Counts for one helper's page problems, shared with its reader thread.
struct Shared {
    /// A `Frame` event is queued and the overlay has not looked at it yet (coalescing).
    frame_queued: AtomicBool,
    /// The helper's `ready` said this, kind and reason (set before the `Ready` event is sent); `None` until then.
    sandbox: Mutex<Option<(Sandbox, String)>>,
    /// Where the page put the app's minimap (`forza.minimap.set`): written by the reader thread,
    /// read by the overlay thread per drawn frame. Dies with the helper, so a restarted helper or
    /// another theme starts without one.
    map: MapSlot,
    /// A `Placement` event is queued and the overlay has not looked at it yet (coalescing).
    place_queued: AtomicBool,
    /// The settings of THE theme this helper shows, and nothing else: the page's `settings.*`
    /// calls act on exactly this, the page cannot name another theme.
    settings: Arc<Settings>,
    /// Which page the helper shows (only the overlay page may place the minimap).
    page: Page,
    /// A [`HostEvent::Blocked`] was sent already (once per helper).
    blocked_seen: AtomicBool,
}

/// One running `forza-web`. See the module doc.
pub struct Host {
    child: Child,
    /// The shared file in `/dev/shm`, removed on drop (Linux; a Windows mapping has no file).
    #[cfg(unix)]
    shm_path: PathBuf,
    profile: PathBuf,
    _map: Mapped,
    pub shm: proto::Shm,
    out: Arc<Outbox>,
    shared: Arc<Shared>,
    /// Keeps this host's page told about every change of the theme's settings; dropped with it.
    _settings_sub: settings::Subscription,
    started: Instant,
    /// The size the helper was last told (the surface's, or the settings page's in CSS px) and the
    /// device scale it was told with (1 for the overlay).
    size: [u32; 2],
    scale: f32,
    paused: bool,
    exited: bool,
    /// The data on request the theme's manifest lists (the overlay page only: a settings page
    /// shown in the app gets none, D11); nothing else is ever sent to the page.
    kinds: Vec<DataKind>,
}

/// Which of a theme's two pages a [`Host`] shows (`pages.overlay` / `pages.settings` of `theme.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Overlay,
    /// Started by the Theme page (I16, `page::PageRunner`).
    Settings,
}

impl Page {
    /// The page's file inside the theme folder; `Err` when the theme has no such page.
    fn rel(self, theme: &Theme) -> Result<&str, String> {
        match self {
            Page::Overlay => Ok(&theme.manifest.pages.overlay),
            Page::Settings => theme.manifest.pages.settings.as_deref().ok_or_else(|| tr("the theme \"{id}\" has no settings page (no pages.settings in theme.json)").replace("{id}", &theme.manifest.id)),
        }
    }
}

impl Host {
    /// Start the helper for `theme`'s overlay page with a view of `size` px, on the theme's shared
    /// settings. Fast (a spawn); the helper's own start is announced later by [`HostEvent::Ready`]
    /// on `tx`.
    pub fn start(gen: u64, theme: &Theme, allow_network: bool, size: [u32; 2], tx: EventTx) -> Result<Self, String> {
        Self::start_with(gen, theme, allow_network, size, tx, false)
    }

    /// [`Self::start`]; `screenshot` = the helper reports [`HostEvent::Delivered`] (it is headless
    /// in every mode, see [`chromium_flags`]).
    pub fn start_with(gen: u64, theme: &Theme, allow_network: bool, size: [u32; 2], tx: EventTx, screenshot: bool) -> Result<Self, String> {
        let settings = Settings::shared(&theme.manifest.id)?;
        Self::start_page(gen, theme, Page::Overlay, settings, allow_network, size, tx, screenshot)
    }

    /// The general start: `page` of `theme`, on `settings`. **The settings page of a theme (the
    /// Theme page under Renderer in the Overlay tab, plan step I16) is a second `Host` started with
    /// [`Page::Settings`] and the same `Arc<Settings>` (`Settings::shared(id)`) as the overlay's:
    /// a change made in either page then reaches the other at once.** `settings` must be the
    /// settings of `theme` (the page may only ever reach those); [`Settings::in_memory`] makes a
    /// private set for a screenshot or a test.
    #[allow(clippy::too_many_arguments)]
    pub fn start_page(gen: u64, theme: &Theme, page: Page, settings: Arc<Settings>, allow_network: bool, size: [u32; 2], tx: EventTx, screenshot: bool) -> Result<Self, String> {
        Self::start_page_at(gen, theme, page, settings, allow_network, size, 1.0, tx, screenshot)
    }

    /// [`Self::start_page`] with a device scale: `size` is in CSS px (what the page lays out in) and
    /// the pictures are `size * scale` px (a settings page on a HiDPI screen, so its text is sharp).
    #[allow(clippy::too_many_arguments)]
    pub fn start_page_at(gen: u64, theme: &Theme, page: Page, settings: Arc<Settings>, allow_network: bool, size: [u32; 2], scale: f32, tx: EventTx, screenshot: bool) -> Result<Self, String> {
        if settings.id() != theme.manifest.id {
            return Err(format!("the settings of \"{}\" cannot serve the theme \"{}\"", settings.id(), theme.manifest.id));
        }
        let page_rel = page.rel(theme)?.to_owned();
        let helper = find_helper()?;
        let runtime = find_runtime()?;
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let shm_name = shm_name(n);
        #[cfg(unix)]
        let shm_path = PathBuf::from(&shm_name);
        let mut map = create_shm(&shm_name)?;
        let profile = profile_root().join(format!("{}-{n}", std::process::id()));
        let cleanup = |e: String| {
            #[cfg(unix)]
            let _ = std::fs::remove_file(&shm_path);
            let _ = std::fs::remove_dir_all(&profile);
            e
        };
        remove_stale_profiles();
        std::fs::create_dir_all(&profile).map_err(|e| cleanup(format!("{} {}: {e}", tr("profile folder"), profile.display())))?;
        // SAFETY: `map` lives as long as `shm` (both are fields of the host; the map is never moved out).
        let shm = unsafe { proto::Shm::from_ptr(map.as_mut_ptr()) };

        let mut cmd = Command::new(&helper);
        cmd.arg(format!("--forza-shm={shm_name}"))
            .arg(format!("--forza-size={}x{}", size[0], size[1]))
            .arg(format!("--forza-profile={}", profile.display()))
            .arg(format!("--forza-runtime={}", runtime.display()))
            .arg(format!("--forza-chromium-flags={}", chromium_flags()))
            .arg(format!("--forza-theme-dir={}", theme.dir.display()))
            .arg(format!("--forza-page={page_rel}"))
            // The app sends the current settings as the first line; the helper waits for it
            // before it creates the page, so the page has them before its own scripts run.
            .arg("--forza-wait-settings")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if scale != 1.0 {
            cmd.arg(format!("--forza-scale={scale}"));
        }
        if allow_network {
            cmd.arg("--forza-allow-network");
        }
        // A settings page in the app reports its content height and scroll room (`HostEvent::Layout`).
        if page == Page::Settings {
            cmd.arg("--forza-report-layout");
        }
        if screenshot {
            cmd.arg("--forza-report-delivery");
        }
        // libcef is linked at build time, so the loader must find it: the runtime folder first
        // (`LD_LIBRARY_PATH` on Linux; on Windows the DLL search includes `PATH`, and this puts the
        // folder in front, so `libcef.dll` and `chrome_elf.dll` are found without being next to the
        // helper).
        #[cfg(unix)]
        {
            let mut ld = runtime.clone().into_os_string();
            if let Some(old) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
                ld.push(":");
                ld.push(old);
            }
            cmd.env("LD_LIBRARY_PATH", ld);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let old = std::env::var_os("PATH").unwrap_or_default();
            let path = std::env::join_paths(std::iter::once(runtime.clone()).chain(std::env::split_paths(&old))).unwrap_or(old);
            cmd.env("PATH", path);
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: the app has no console, and none may pop up
        }
        let mut child = cmd.spawn().map_err(|e| cleanup(format!("{} {}: {e}", tr("starting"), helper.display())))?;
        #[cfg(windows)]
        assign_to_kill_job(&child);
        let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cleanup(tr("no helper pipes").into()));
        };
        eprintln!(
            "overlay: theme \"{}\": helper pid {} started for {}x{}{}, runtime {}",
            theme.manifest.id,
            child.id(),
            size[0],
            size[1],
            if allow_network { ", network allowed" } else { "" },
            runtime.display()
        );
        let out = Arc::new(Outbox::default());
        // The first line of the helper's stdin is the current settings (the subscription calls
        // back at once), and every later change replaces it until the writer has sent it.
        let sink = out.clone();
        let sub = settings.subscribe(Arc::new(move |snap| sink.settings(snap)));
        let shared = Arc::new(Shared { frame_queued: AtomicBool::new(false), sandbox: Mutex::new(None), map: MapSlot::default(), place_queued: AtomicBool::new(false), settings, page, blocked_seen: AtomicBool::new(false) });
        let (o, s) = (out.clone(), shared.clone());
        // Detached on purpose: both end by themselves once the helper is gone (EOF / broken pipe /
        // the closed flag), and a joined reader could wait on a pipe some Chromium child still holds.
        let spawned = std::thread::Builder::new()
            .name("theme-read".into())
            .spawn(move || reader(stdout, gen, tx, o, s, screenshot))
            .and_then(|_| {
                let o = out.clone();
                std::thread::Builder::new().name("theme-write".into()).spawn(move || writer(stdin, o))
            });
        if let Err(e) = spawned {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cleanup(format!("helper threads: {e}")));
        }
        Ok(Self {
            child,
            #[cfg(unix)]
            shm_path,
            profile,
            _map: map,
            shm,
            out,
            shared,
            _settings_sub: sub,
            started: Instant::now(),
            size,
            scale,
            paused: false,
            exited: false,
            kinds: if page == Page::Overlay { theme.manifest.data.clone() } else { Vec::new() },
        })
    }

    /// The minimap placement the page asked for, if any (a style change that waited its turn is
    /// applied here). One lock and an `Arc` clone: called once per drawn frame.
    pub fn placement(&self) -> Option<Arc<Placement>> {
        self.shared.map.get(Instant::now())
    }

    /// The sandbox the helper reported in `ready`; `None` before that (or from a helper that says nothing).
    pub fn sandbox(&self) -> Option<Sandbox> {
        self.shared.sandbox.lock().ok().and_then(|g| g.as_ref().map(|s| s.0))
    }

    /// The helper's reason (cleaned, capped) when it runs without Chromium's sandbox, else `None`.
    pub fn sandbox_off_reason(&self) -> Option<String> {
        self.shared.sandbox.lock().ok().and_then(|g| g.as_ref().filter(|s| s.0 == Sandbox::Off).map(|s| s.1.clone()))
    }

    /// Latest-wins: the newest `data` line replaces one the writer has not sent yet. `json` is the
    /// serialised theme frame. Never blocks.
    pub fn send_data(&self, json: &str) {
        self.out.data(format!("{{\"t\":\"data\",\"d\":{json}}}"));
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        self.resize_scaled(size, 1.0);
    }

    /// The view is `size` CSS px at device scale `scale` (pictures of `size * scale` px).
    pub fn resize_scaled(&mut self, size: [u32; 2], scale: f32) {
        if (size != self.size || scale != self.scale) && size[0] > 0 && size[1] > 0 {
            self.size = size;
            self.scale = scale;
            if scale == 1.0 {
                self.out.cmd(format!("{{\"t\":\"resize\",\"w\":{},\"h\":{}}}", size[0], size[1]));
            } else {
                self.out.cmd(format!("{{\"t\":\"resize\",\"w\":{},\"h\":{},\"scale\":{scale}}}", size[0], size[1]));
            }
        }
    }

    /// The kinds of data on request this host may be sent ([`Self::send_static`]): the theme's
    /// manifest `data`, for the overlay page.
    pub fn kinds(&self) -> &[DataKind] {
        &self.kinds
    }

    /// Send one kind of data on request (`statics::Statics::poll` decides when). **Refuses a kind
    /// the theme did not list**, whoever asks: the manifest read at start is the only authority and
    /// the page can change nothing about it. Queued in order with the commands; never blocks.
    pub fn send_static(&self, kind: DataKind, json: &str) -> bool {
        if !self.kinds.contains(&kind) {
            return false;
        }
        self.out.cmd(static_line(kind, json));
        true
    }

    /// One input command line (`mouse_move`, `key`, ... , see `page::Input::line`), queued in
    /// order with the other commands. Never blocks; a full queue drops it.
    pub fn send_line(&self, line: String) {
        self.out.cmd(line);
    }

    /// Ask the helper for the page's selected text; it answers with [`HostEvent::Selection`].
    pub fn copy(&self) {
        self.out.cmd(r#"{"t":"copy"}"#.into());
    }

    /// The newest picture, if it is newer than frame `after`: copied out of the shared memory and
    /// converted to premultiplied RGBA. `None` = nothing new (or the writer was in the slot: the
    /// next `Frame` event comes). Reads a few MB at most and never waits. The picture is untrusted
    /// pixels: its size comes from the slot header and is checked against the slot's capacity.
    pub fn read_frame(&self, after: u64) -> Option<PageFrame> {
        self.shared.frame_queued.store(false, Ordering::Release);
        for _ in 0..3 {
            let m = self.shm.latest()?;
            if m.frame <= after {
                return None;
            }
            let (w, h) = (m.w as usize, m.h as usize);
            if w == 0 || h == 0 || w > proto::MAX_W || h > proto::MAX_H {
                return None;
            }
            let mut rgba = Vec::with_capacity(w * h * 4);
            for p in self.shm.pixels(&m).chunks_exact(4) {
                rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]); // BGRA -> RGBA
            }
            if self.shm.still_valid(&m) && rgba.len() == w * h * 4 {
                return Some(PageFrame { id: m.frame, w: m.w, h: m.h, rgba });
            }
        }
        None
    }

    /// The theme's files changed (test mode): load the page again.
    pub fn reload(&self) {
        self.out.cmd(r#"{"t":"reload"}"#.into());
    }

    /// The overlay is hidden: the helper stops painting (measured: 0.00 % CPU for its whole tree).
    pub fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            self.out.cmd(r#"{"t":"pause"}"#.into());
        }
    }

    /// The overlay is shown again: the helper paints a fresh frame at once.
    pub fn resume(&mut self) {
        if self.paused {
            self.paused = false;
            self.out.cmd(r#"{"t":"resume"}"#.into());
        }
    }

    /// The helper has exited or its stdout closed. Wait (at most 0.5 s: the overlay thread must not
    /// stall) for the exit status, and kill a helper that closed its pipe but lives on.
    fn reap(&mut self) -> String {
        self.exited = true;
        let end = Instant::now() + Duration::from_millis(500);
        let mut status = self.child.try_wait();
        while matches!(status, Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            status = self.child.try_wait();
        }
        match status {
            Ok(Some(s)) => s.to_string(),
            _ => {
                let _ = self.child.kill();
                match self.child.wait() {
                    Ok(s) => format!("still running 0.5 s after its pipe closed, killed: {s}"),
                    Err(e) => format!("could not reap it: {e}"),
                }
            }
        }
    }
}

impl Drop for Host {
    /// Stop the helper: `quit`, then its stdin closes; one that does not exit within 3 s is killed.
    /// Always reaped (no zombie); the shared file and the profile folder go.
    fn drop(&mut self) {
        if !self.exited {
            self.out.cmd(r#"{"t":"quit"}"#.into());
            self.out.close();
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(10));
            }
            if matches!(self.child.try_wait(), Ok(None)) {
                eprintln!("overlay: theme helper did not exit in 3 s, killing it");
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        } else {
            self.out.close();
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.shm_path);
        // The helper removes its profile folder itself on a clean exit; a killed one cannot.
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// `FORZA_OVERLAY_DEBUG=1` (the overlay's existing developer switch): also log what a page prints
/// to its console and what the helper blocked. Both are the page's text: capped and cleaned first.
fn debug_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("FORZA_OVERLAY_DEBUG").is_ok_and(|v| !v.is_empty() && v != "0"))
}

/// The theme test mode (`--test-overlay`) and `--screenshot`: what a page prints, what was blocked
/// and every page load go to stderr, because the person running it is the theme's author.
fn testing() -> bool {
    testmode::page_log()
}

/// Is `url` an address on the internet (what the network switch is about), as the helper wrote it?
fn is_web_url(url: &str) -> bool {
    ["http://", "https://", "ws://", "wss://"].iter().any(|p| url.len() >= p.len() && url[..p.len()].eq_ignore_ascii_case(p))
}

/// A page's own file name for a log line: the `forza-theme://theme/` prefix is noise.
fn short_src(src: &str) -> &str {
    src.strip_prefix("forza-theme://theme/").unwrap_or(src)
}

/// Answer one page call. The calls are the minimap's (`minimap.set`, `minimap.clear`, overlay page
/// only) and the settings' (`settings.set`, `settings.remove`, `settings.reset`, on the settings of
/// the page's own theme); anything else is refused. **The page gets back `{"ok":true}` (plus
/// warnings about its own input, or the new revision and the names that changed), or an error
/// text about its own input, and nothing else** (D11): no pixels, no map data, no paths, no other
/// theme's settings. Returns the `reply` line for the helper; `noted` = the screenshot note about
/// the minimap was already printed.
#[allow(clippy::too_many_arguments)]
fn answer_call(id: u64, name: &str, payload: &serde_json::Value, shared: &Shared, gen: u64, tx: &EventTx, screenshot: bool, noted: &mut bool) -> String {
    let wake = |changed: bool| {
        if changed && !shared.place_queued.swap(true, Ordering::AcqRel) {
            let _ = tx.send((gen, HostEvent::Placement));
        }
    };
    let ok = |warnings: Vec<String>| if warnings.is_empty() { serde_json::json!({"ok": true}) } else { serde_json::json!({"ok": true, "warnings": warnings}) };
    let overlay_only = || if shared.page == Page::Overlay { Ok(()) } else { Err("forza.minimap works on the overlay page only".to_string()) };
    let result = match name {
        "minimap.set" => overlay_only().and_then(|()| placement::parse(payload)).map(|p| {
            if screenshot && !std::mem::replace(noted, true) {
                eprintln!(
                    "note: the page placed the app's minimap at x {}, y {}, {} x {}. The screenshot has no minimap: the app draws it on the overlay, not the page, so that area shows only what the page itself painted there.",
                    p.rect.x, p.rect.y, p.rect.w, p.rect.h
                );
            }
            wake(shared.map.set(p.rect, p.style, Instant::now()));
            ok(p.warnings)
        }),
        "minimap.clear" => overlay_only().map(|()| {
            wake(shared.map.clear());
            ok(Vec::new())
        }),
        _ => match settings::parse_call(name, payload) {
            Some(op) => op.and_then(|op| shared.settings.apply(op)).map(|a| serde_json::json!({"ok": true, "rev": a.rev, "changed": a.changed})),
            None => Err("unknown call".to_string()),
        },
    };
    match result {
        Ok(result) => serde_json::json!({"t": "reply", "id": id, "ok": true, "result": result}),
        Err(e) => serde_json::json!({"t": "reply", "id": id, "ok": false, "error": e}),
    }
    .to_string()
}

/// The reader thread: one JSON line at a time from the helper's stdout. Page calls are answered
/// here ([`answer_call`]), `console` and `blocked` are logged, the rest becomes a [`HostEvent`]
/// for the overlay thread.
fn reader(stdout: ChildStdout, gen: u64, tx: EventTx, out: Arc<Outbox>, shared: Arc<Shared>, screenshot: bool) {
    let mut noted = false;
    let mut r = BufReader::with_capacity(64 * 1024, stdout);
    let mut buf = Vec::new();
    let mut page_errors = 0u32;
    let send = |ev: HostEvent| tx.send((gen, ev)).is_ok();
    loop {
        match read_capped(&mut r, &mut buf, MAX_LINE) {
            Ok(Some(true)) => {}
            Ok(Some(false)) => {
                eprintln!("overlay: theme: dropped a helper line longer than {MAX_LINE} bytes");
                continue;
            }
            Ok(None) | Err(_) => {
                let _ = send(HostEvent::Eof);
                return;
            }
        }
        let Ok(serde_json::Value::Object(m)) = serde_json::from_slice::<serde_json::Value>(&buf) else { continue };
        let text = |k: &str| m.get(k).and_then(|v| v.as_str()).map(clean).unwrap_or_default();
        let ev = match m.get("t").and_then(|v| v.as_str()) {
            Some("ready") => {
                let kind = m.get("sandbox").and_then(|v| v.as_str()).and_then(Sandbox::parse);
                eprintln!("{}", sandbox_line(kind, &text("sandbox_why")));
                if let Ok(mut g) = shared.sandbox.lock() {
                    *g = kind.map(|k| (k, text("sandbox_why")));
                }
                HostEvent::Ready
            }
            Some("frame") => {
                if shared.frame_queued.swap(true, Ordering::AcqRel) {
                    continue; // one is already waiting for the overlay thread
                }
                HostEvent::Frame
            }
            Some("loaded") => {
                let status = m.get("status").and_then(|v| v.as_i64()).unwrap_or(0);
                if testing() {
                    eprintln!("theme: page loaded (status {status})");
                }
                HostEvent::Loaded(status)
            }
            Some("delivered") => HostEvent::Delivered(m.get("ns").and_then(|v| v.as_u64()).unwrap_or(0)),
            Some("error") => {
                let (kind, msg) = (text("kind"), text("msg"));
                if matches!(kind.as_str(), "renderer-terminated" | "load") {
                    HostEvent::Error { kind, msg }
                } else {
                    // `command` / `call` / `not-found`: a page or helper problem that does not stop it.
                    page_errors += 1;
                    if page_errors <= MAX_LOGGED_ERRORS {
                        eprintln!("overlay: theme: helper reports {kind}: {msg}");
                    }
                    continue;
                }
            }
            Some("call") => {
                // Every call gets an answer, so the page's promise does not wait for its 30 s timeout.
                if let (Some(id), Some(name)) = (m.get("id").and_then(|v| v.as_u64()), m.get("name").and_then(|v| v.as_str())) {
                    let payload = m.get("payload").unwrap_or(&serde_json::Value::Null);
                    out.cmd(answer_call(id, name, payload, &shared, gen, &tx, screenshot, &mut noted));
                }
                continue;
            }
            Some("loading") => {
                // A page (re)loads: the placement of the one before is gone; the new page sets its
                // own while it runs.
                if shared.map.clear() && !shared.place_queued.swap(true, Ordering::AcqRel) {
                    HostEvent::Placement
                } else {
                    continue;
                }
            }
            Some(kind @ ("console" | "blocked")) => {
                if debug_on() || testing() {
                    let what = if kind == "console" {
                        format!("[{}] {} ({}:{})", text("level"), text("msg"), short_src(&text("src")), m.get("line").and_then(|v| v.as_i64()).unwrap_or(0))
                    } else {
                        format!("{} ({})", text("url"), text("why"))
                    };
                    eprintln!("{} theme {kind} {what}", if testing() { "theme:" } else { "overlay:" });
                }
                // The first request for an address on the internet: the Theme page says so (once).
                if kind == "blocked" && is_web_url(&text("url")) && !shared.blocked_seen.swap(true, Ordering::AcqRel) {
                    HostEvent::Blocked
                } else {
                    continue;
                }
            }
            Some("cursor") => HostEvent::Cursor(PageCursor::parse(&text("c"))),
            Some("selection") => {
                // The page's own text: capped, and no control characters except line breaks and tabs.
                let sel = m.get("text").and_then(|v| v.as_str()).unwrap_or("");
                HostEvent::Selection(sel.chars().take(MAX_SELECTION).filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
            }
            Some("layout") => match Layout::parse(&m) {
                Some(l) => HostEvent::Layout(l),
                None => continue,
            },
            _ => continue, // resized, paused, resumed, suppressed: nothing to do
        };
        if !send(ev) {
            return; // the overlay is gone
        }
    }
}

// ---- which theme runs, restarts, giving up -------------------------------------------------------

/// What the overlay wants running: the theme and whether the user allowed it the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub theme: String,
    pub allow_network: bool,
}

/// Owns the [`Host`] of the chosen theme and the rules around it. Called by the overlay glue
/// (`overlay/web.rs`); see the module doc.
pub struct Supervisor {
    status: ThemeStatus,
    tx: EventTx,
    want: Option<Want>,
    host: Option<Host>,
    gen: u64,
    /// Failed starts in a row (reset by a healthy run or a different `want`).
    failures: u8,
    /// Set = this `want` is given up for the session; the string is the reason (also in the status).
    gave_up: Option<String>,
    retry_at: Option<Instant>,
    ready: bool,
    got_frame: bool,
    first_frame_at: Option<Instant>,
    /// The surface exists (shown); false = the helper should be paused.
    shown: bool,
    /// Test mode: the theme folder being watched for changes (`testmode::Watcher`).
    watch: Option<Watcher>,
    /// The page the running helper was started with (a changed `pages.overlay` needs a new helper).
    page: String,
    /// What the running helper said about Chromium's sandbox (kept for the Theme page, I12).
    sandbox: Option<Sandbox>,
}

impl Supervisor {
    pub fn new(status: ThemeStatus, tx: EventTx) -> Self {
        Self {
            status,
            tx,
            want: None,
            host: None,
            gen: 0,
            failures: 0,
            gave_up: None,
            retry_at: None,
            ready: false,
            got_frame: false,
            first_frame_at: None,
            shown: false,
            watch: None,
            page: String::new(),
            sandbox: None,
        }
    }

    fn set(&self, s: ThemeState) {
        if let Ok(mut g) = self.status.lock() {
            if *g != s {
                *g = s;
            }
        }
    }

    /// The overlay should draw the theme (or nothing while it starts): a theme is wanted and it
    /// was not given up. False = the built-in HUD draws (Internal, or the fallback).
    pub fn draws_theme(&self) -> bool {
        self.want.is_some() && self.gave_up.is_none()
    }

    /// Follow the settings, once per wake. `want` = what the settings ask for (`None` = Internal);
    /// `size` = the surface size when there is one (a helper starts only with a surface, because its
    /// view must have the surface's size from its first frame).
    pub fn sync(&mut self, want: Option<Want>, size: Option<[u32; 2]>) {
        if self.want != want {
            self.stop_host();
            self.want = want;
            self.failures = 0;
            self.gave_up = None;
            self.retry_at = None;
            self.watch = self
                .want
                .as_ref()
                .and_then(|w| testmode::active().and_then(|s| s.watch_dir(&w.theme)))
                .map(Watcher::new);
            self.set(if self.want.is_some() { ThemeState::Starting } else { ThemeState::Off });
        }
        if self.host.is_none() && self.gave_up.is_none() && self.retry_at.is_none_or(|t| Instant::now() >= t) {
            if let (Some(w), Some(size)) = (self.want.clone(), size) {
                self.retry_at = None;
                self.start(&w, size);
            }
        }
        if let (Some(h), Some(size)) = (self.host.as_mut(), size) {
            h.resize(size);
        }
    }

    fn start(&mut self, w: &Want, size: [u32; 2]) {
        let theme = match super::resolve(&w.theme) {
            Ok(t) if t.overlay_path().is_file() => t,
            Ok(t) => return self.give_up(tr("the theme's page {page} does not exist").replace("{page}", &t.manifest.pages.overlay)),
            Err(e) => return self.give_up(e.to_string()),
        };
        self.gen += 1;
        match Host::start(self.gen, &theme, w.allow_network, size, self.tx.clone()) {
            Ok(mut h) => {
                self.page = theme.manifest.pages.overlay.clone();
                if !self.shown {
                    h.pause();
                }
                self.host = Some(h);
                self.ready = false;
                self.got_frame = false;
                self.first_frame_at = None;
                self.set(ThemeState::Starting);
            }
            // Missing binary / runtime, no shared memory ...: restarting changes nothing.
            Err(e) => self.give_up(e),
        }
    }

    fn give_up(&mut self, reason: String) {
        self.stop_host();
        let id = self.want.as_ref().map_or("?", |w| w.theme.as_str());
        eprintln!("overlay: theme \"{id}\" can't be used: {reason}; drawing the built-in HUD instead");
        self.set(ThemeState::Fallback(reason.clone()));
        self.gave_up = Some(reason);
    }

    /// The running host failed: restart it after a backoff, or give up after [`MAX_ATTEMPTS`] in a row.
    fn fail(&mut self, reason: String) {
        let healthy = self.first_frame_at.is_some_and(|t| t.elapsed() >= HEALTHY_AFTER);
        self.stop_host();
        self.failures = if healthy { 1 } else { self.failures + 1 };
        if self.failures >= MAX_ATTEMPTS {
            return self.give_up(tr("{reason} ({n} starts in a row failed)").replace("{reason}", &reason).replace("{n}", &self.failures.to_string()));
        }
        let wait = Duration::from_secs(u64::from(self.failures)); // 1 s, then 2 s
        eprintln!("overlay: theme helper failed ({reason}); starting it again in {} s", wait.as_secs());
        self.retry_at = Some(Instant::now() + wait);
        self.set(ThemeState::Starting);
    }

    /// Chromium's sandbox in the running helper (`None` = no helper yet, or it has not said).
    #[allow(dead_code)] // read by the Theme page (I12)
    pub fn sandbox(&self) -> Option<Sandbox> {
        self.sandbox
    }

    fn stop_host(&mut self) {
        self.host = None; // Drop: quit, reap, remove the shared file and the profile folder
        self.ready = false;
        self.sandbox = None;
        self.got_frame = false;
    }

    /// Something happened on the helper. Returns true when a new picture is there to draw.
    pub fn on_event(&mut self, gen: u64, ev: HostEvent) -> bool {
        if gen != self.gen || self.host.is_none() {
            return false; // a host that was stopped or replaced
        }
        match ev {
            HostEvent::Ready => {
                self.ready = true;
                self.sandbox = self.host.as_ref().and_then(Host::sandbox);
            }
            HostEvent::Frame => {
                if let Some(h) = &self.host {
                    h.shared.frame_queued.store(false, Ordering::Release);
                }
                if !self.got_frame {
                    self.got_frame = true;
                    self.first_frame_at = Some(Instant::now());
                    self.set(ThemeState::Running { no_sandbox: self.host.as_ref().and_then(Host::sandbox_off_reason) });
                    if let Some(h) = &self.host {
                        eprintln!("overlay: theme helper: first frame {} ms after the start", h.started.elapsed().as_millis());
                    }
                }
                return true;
            }
            HostEvent::Loaded(status) if status >= 400 => {
                self.give_up(tr("the theme's page did not load (status {status})").replace("{status}", &status.to_string()));
            }
            HostEvent::Loaded(_) | HostEvent::Delivered(_) | HostEvent::Placement | HostEvent::Cursor(_) | HostEvent::Selection(_) | HostEvent::Blocked | HostEvent::Layout(_) => {}
            HostEvent::Error { kind, msg } if kind == "load" => self.give_up(page_load_failed(&msg)),
            HostEvent::Error { kind, msg } => self.fail(format!("{kind}: {msg}")),
            HostEvent::Eof => {
                let status = self.host.as_mut().map_or_else(String::new, Host::reap);
                self.fail(tr("the helper stopped ({status})").replace("{status}", &status));
            }
        }
        false
    }

    /// Time-based checks. Call when the deadline from the previous call has passed (or on any wake);
    /// returns when the next check is due, `None` = nothing is waiting.
    pub fn tick(&mut self) -> Option<Duration> {
        let now = Instant::now();
        let watch = self.watch_tick(now);
        let other = self.deadlines(now);
        match (watch, other) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Test mode: look at the theme folder when its poll is due; act on a change. Returns when the
    /// next look is due.
    fn watch_tick(&mut self, now: Instant) -> Option<Duration> {
        let changed = self.watch.as_mut()?.changed(now);
        if changed {
            self.files_changed();
        }
        self.watch.as_ref().map(|w| w.next_in(now))
    }

    /// Files of the theme folder changed (test mode). A manifest or page that is broken is
    /// reported on stderr and what is shown stays; the next change that makes it valid again
    /// reloads the page (or starts a helper again after a give-up, or when the page file named
    /// in `theme.json` changed, which the running helper was not started with).
    fn files_changed(&mut self) {
        let Some(want) = self.want.clone() else { return };
        let theme = match super::resolve(&want.theme) {
            Ok(t) if t.overlay_path().is_file() => t,
            Ok(t) => {
                eprintln!("theme: the page {} does not exist; what is shown stays until it is back", t.manifest.pages.overlay);
                return;
            }
            Err(e) => {
                eprintln!("theme: the theme is not valid: {e}; what is shown stays until it is fixed");
                return;
            }
        };
        match &self.host {
            // The kinds of data on request are read from `theme.json` when the helper starts, so a
            // changed list needs a new helper (like a changed page file).
            Some(h) if self.gave_up.is_none() && self.page == theme.manifest.pages.overlay && h.kinds() == theme.manifest.data.as_slice() => {
                eprintln!("theme: files changed, reloading");
                h.reload();
            }
            _ => {
                eprintln!("theme: files changed, starting the theme again");
                self.stop_host();
                self.failures = 0;
                self.gave_up = None;
                self.retry_at = None;
                self.set(ThemeState::Starting);
            }
        }
    }

    /// The deadlines of the supervisor itself (ready timeout, restart backoff).
    fn deadlines(&mut self, now: Instant) -> Option<Duration> {
        if let Some(h) = &self.host {
            if !self.ready {
                let left = READY_TIMEOUT.saturating_sub(h.started.elapsed());
                if left.is_zero() {
                    self.fail(tr("no \"ready\" from the helper within {n} s").replace("{n}", &READY_TIMEOUT.as_secs().to_string()));
                } else {
                    return Some(left);
                }
            }
        }
        match self.retry_at {
            Some(t) if self.host.is_none() && self.gave_up.is_none() => Some(t.saturating_duration_since(now)),
            _ => None,
        }
    }

    /// The surface exists: the helper paints again. Returns the newest frame number, so the caller
    /// can wait for one that is newer ("no stale picture after a show").
    pub fn surface_shown(&mut self) -> u64 {
        self.shown = true;
        match self.host.as_mut() {
            Some(h) => {
                h.resume();
                h.shm.latest().map_or(0, |m| m.frame)
            }
            None => 0,
        }
    }

    /// The surface is gone: the helper stops painting (it stays alive: its start costs seconds).
    pub fn surface_hidden(&mut self) {
        self.shown = false;
        if let Some(h) = self.host.as_mut() {
            h.pause();
        }
    }

    /// Which host is running (starts at 1, counts up per start): the drawing code resets its
    /// frame bookkeeping when it changes, because a new helper's frame numbers start over.
    pub fn generation(&self) -> u64 {
        self.gen
    }

    /// A `Placement` event was seen: the next one may be queued. True = it belongs to the running
    /// helper, so the overlay should draw (the minimap appeared, vanished or changed its style).
    pub fn on_placement(&mut self, gen: u64) -> bool {
        match &self.host {
            Some(h) if gen == self.gen => {
                h.shared.place_queued.store(false, Ordering::Release);
                true
            }
            _ => false,
        }
    }

    /// The minimap the page placed, for the drawing code (`None` = no host, or none placed).
    pub fn placement(&self) -> Option<Arc<Placement>> {
        self.host.as_ref().and_then(Host::placement)
    }

    /// The helper's shared memory for the drawing code, while there is a host.
    pub fn shm(&self) -> Option<&proto::Shm> {
        self.host.as_ref().map(|h| &h.shm)
    }

    pub fn send_data(&self, json: &str) {
        if let Some(h) = &self.host {
            h.send_data(json);
        }
    }

    /// The kinds of data on request the running theme asked for (none without a host).
    pub fn kinds(&self) -> &[DataKind] {
        self.host.as_ref().map_or(&[], Host::kinds)
    }

    /// See [`Host::send_static`].
    pub fn send_static(&self, kind: DataKind, json: &str) -> bool {
        self.host.as_ref().is_some_and(|h| h.send_static(kind, json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn a_layout_report_is_validated_and_clamped() {
        let p = |s: &str| Layout::parse(serde_json::from_str::<serde_json::Value>(s).unwrap().as_object().unwrap());
        assert_eq!(p(r#"{"t":"layout","h":331,"up":false,"down":true}"#), Some(Layout { h: 331, up: false, down: true }));
        assert_eq!(p(r#"{"t":"layout","h":-5,"up":true,"down":true}"#).map(|l| l.h), Some(0));
        assert_eq!(p(r#"{"t":"layout","h":1e30,"up":true,"down":true}"#).map(|l| l.h), Some(100_000));
        for bad in [r#"{"h":1,"up":true}"#, r#"{"h":"1","up":true,"down":true}"#, r#"{"h":1,"up":1,"down":true}"#, r#"{"up":true,"down":true}"#, r#"{"h":null,"up":true,"down":true}"#] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn read_capped_splits_lines_and_drops_long_ones() {
        let mut r = Cursor::new(b"abc\n0123456789ABCDEF\nlast".to_vec());
        let mut buf = Vec::new();
        assert_eq!(read_capped(&mut r, &mut buf, 8).unwrap(), Some(true));
        assert_eq!(buf, b"abc");
        // longer than the cap: dropped, and the next call is on the next line
        assert_eq!(read_capped(&mut r, &mut buf, 8).unwrap(), Some(false));
        // a final line without newline still counts
        assert_eq!(read_capped(&mut r, &mut buf, 8).unwrap(), Some(true));
        assert_eq!(buf, b"last");
        assert_eq!(read_capped(&mut r, &mut buf, 8).unwrap(), None);
    }

    /// A temp folder removed afterwards (`temp_dir()` follows `TMPDIR`, never /tmp: RAM).
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("forza-host-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("web-runtime")).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn default_runtime_must_be_complete_but_an_explicit_folder_only_needs_libcef() {
        let t = Tmp::new("runtime");
        let dir = t.0.join("web-runtime");
        let marker = |version: &str| format!(r#"{{"version":"{version}","stripped":true,"archive_sha256":""}}"#);
        // nothing at all, and a folder with only libcef.so (a half unpack): not installed
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(resolve_runtime(None, &t.0).unwrap_err().contains("is not installed"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(super::super::runtime::LIB_NAME), b"x").unwrap();
        let e = resolve_runtime(None, &t.0).unwrap_err();
        assert!(e.contains("the Chromium runtime is not installed") && e.contains("web-runtime"), "{e}");
        // the same folder named explicitly is taken as it is (a development folder has no marker)
        assert_eq!(resolve_runtime(Some(dir.clone()), &t.0).unwrap(), dir);
        assert!(resolve_runtime(Some(t.0.clone()), &t.0).unwrap_err().contains(&format!("no {}", super::super::runtime::LIB_NAME)));
        // a marker of another version is refused, with that version named
        std::fs::write(dir.join(super::super::runtime::MARKER), marker("1.2.3")).unwrap();
        assert!(resolve_runtime(None, &t.0).unwrap_err().contains("is version 1.2.3"));
        // the marker of the pinned version makes it ready
        std::fs::write(dir.join(super::super::runtime::MARKER), marker(super::super::runtime::CEF_VERSION)).unwrap();
        assert_eq!(resolve_runtime(None, &t.0).unwrap(), dir);
    }

    fn shared() -> Shared {
        shared_for(Page::Overlay, Settings::in_memory("mine", settings::Values::new()))
    }

    fn shared_for(page: Page, settings: Arc<Settings>) -> Shared {
        Shared { frame_queued: AtomicBool::new(false), sandbox: Mutex::new(None), map: MapSlot::default(), place_queued: AtomicBool::new(false), settings, page, blocked_seen: AtomicBool::new(false) }
    }

    #[test]
    fn settings_calls_act_on_the_pages_own_theme_and_answer_with_rev_and_changes() {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let mine = Settings::in_memory("mine", settings::Values::new());
        let theirs = Settings::in_memory("theirs", serde_json::json!({"secret": 1}).as_object().unwrap().clone());
        let sh = shared_for(Page::Overlay, mine.clone());
        let r = call(&sh, "settings.set", serde_json::json!({"values": {"accent": "#f00", "n": 1}}), &tx);
        assert_eq!(r, serde_json::json!({"t": "reply", "id": 7, "ok": true, "result": {"ok": true, "rev": 2, "changed": ["accent", "n"]}}));
        assert_eq!(mine.snapshot().values["accent"], "#f00");
        // a page cannot name another theme: an id in the payload is an error, and the other theme is untouched
        let r = call(&sh, "settings.set", serde_json::json!({"theme": "theirs", "values": {"secret": 2}}), &tx);
        assert!(r["error"].as_str().unwrap().contains("unknown member \"theme\""), "{r}");
        let r = call(&sh, "settings.set", serde_json::json!({"values": {"theme": "theirs", "id": "theirs"}}), &tx);
        assert_eq!(r["ok"], true);
        assert_eq!(theirs.snapshot().values["secret"], 1, "the other theme's settings were never reachable");
        assert_eq!(theirs.snapshot().rev, 1);
        // a no-op change keeps the revision and reports nothing changed
        let r = call(&sh, "settings.set", serde_json::json!({"values": {"n": 1}}), &tx);
        assert_eq!((r["result"]["rev"].clone(), r["result"]["changed"].clone()), (serde_json::json!(3), serde_json::json!([])));
        let r = call(&sh, "settings.remove", serde_json::json!({"keys": ["n"]}), &tx);
        assert_eq!(r["result"]["changed"], serde_json::json!(["n"]));
        let r = call(&sh, "settings.reset", serde_json::json!(null), &tx);
        assert_eq!(r["ok"], true);
        assert!(mine.snapshot().values.is_empty());
        // refused: an error text, nothing changed
        let r = call(&sh, "settings.set", serde_json::json!({"values": {"": 1}}), &tx);
        assert_eq!((r["ok"].clone(), r.get("result")), (serde_json::json!(false), None));
        assert!(r["error"].as_str().unwrap().contains("must not be empty"));
        let r = call(&sh, "settings.get", serde_json::json!(null), &tx);
        assert_eq!(r["error"], "unknown call");
    }

    #[test]
    fn only_the_overlay_page_places_the_minimap() {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let sh = shared_for(Page::Settings, Settings::in_memory("mine", settings::Values::new()));
        let r = call(&sh, "minimap.set", serde_json::json!({"x": 1, "y": 2, "width": 300, "height": 200}), &tx);
        assert_eq!(r["error"], "forza.minimap works on the overlay page only");
        assert!(sh.map.get(Instant::now()).is_none());
        assert_eq!(call(&sh, "minimap.clear", serde_json::json!(null), &tx)["ok"], false);
    }

    #[test]
    fn the_settings_slot_is_newest_wins_by_revision_and_throttled() {
        let o = Outbox::default();
        let snap = |rev| settings::Snapshot { rev, values: Arc::new(settings::Values::new()) };
        o.settings(&snap(3));
        o.settings(&snap(5));
        o.settings(&snap(4)); // arrives late (another thread): dropped
        assert_eq!(o.q.lock().unwrap().settings.as_ref().unwrap().rev, 5);
        assert!(snap(5).line().starts_with(r#"{"t":"settings","rev":5,"s":{}"#));
    }

    fn call(sh: &Shared, name: &str, payload: serde_json::Value, tx: &EventTx) -> serde_json::Value {
        let mut noted = false;
        serde_json::from_str(&answer_call(7, name, &payload, sh, 3, tx, false, &mut noted)).unwrap()
    }

    #[test]
    fn a_minimap_call_is_answered_with_ok_or_an_error_and_nothing_else() {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let sh = shared();
        let r = call(&sh, "minimap.set", serde_json::json!({"x": 1, "y": 2, "width": 300, "height": 200}), &tx);
        assert_eq!(r, serde_json::json!({"t": "reply", "id": 7, "ok": true, "result": {"ok": true}}));
        assert!(sh.map.get(Instant::now()).is_some());
        // clamped input: still ok, with the page's own numbers in the warnings
        let r = call(&sh, "minimap.set", serde_json::json!({"x": 1, "y": 2, "width": 5000, "height": 200}), &tx);
        assert_eq!(r["ok"], true);
        assert!(r["result"]["warnings"][0].as_str().unwrap().contains("5000"));
        assert_eq!(r["result"].as_object().unwrap().len(), 2, "only ok and warnings: {r}");
        // refused: an error text, no result
        let r = call(&sh, "minimap.set", serde_json::json!({"x": null, "y": 2, "width": 300, "height": 200}), &tx);
        assert_eq!((r["ok"].clone(), r.get("result")), (serde_json::json!(false), None));
        assert!(r["error"].as_str().unwrap().contains("x must be a number"));
        let r = call(&sh, "minimap.clear", serde_json::json!(null), &tx);
        assert_eq!(r["result"], serde_json::json!({"ok": true}));
        assert!(sh.map.get(Instant::now()).is_none());
        // anything else is refused, and a refused set does not touch what is placed
        let r = call(&sh, "minimap.get", serde_json::json!({}), &tx);
        assert_eq!((r["ok"].clone(), r["error"].clone()), (serde_json::json!(false), serde_json::json!("unknown call")));
    }

    /// Data on request only ever goes app -> page (`Host::send_static`, from the manifest's list):
    /// no call, however it is spelled, returns any of it.
    #[test]
    fn no_call_returns_data_on_request() {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let sh = shared();
        for kind in super::super::manifest::DataKind::ALL.map(|k| k.as_str()) {
            for name in [kind.to_string(), format!("static:{kind}"), format!("static.{kind}"), format!("data.{kind}"), format!("{kind}.get"), format!("forza.{kind}"), kind.to_uppercase()] {
                let r = call(&sh, &name, serde_json::json!({}), &tx);
                assert_eq!((r["ok"].clone(), r["error"].clone()), (serde_json::json!(false), serde_json::json!("unknown call")), "{name}");
                assert!(r.get("result").is_none(), "{name}");
            }
        }
    }

    #[test]
    fn the_static_command_line_is_what_the_helper_parses() {
        let line = static_line(DataKind::RaceLines, r#"{"source":"sample","items":[]}"#);
        assert_eq!(line, r#"{"t":"static","k":"raceLines","d":{"source":"sample","items":[]}}"#);
        assert!(serde_json::from_str::<serde_json::Value>(&line).is_ok());
    }

    #[test]
    fn a_placement_wake_up_is_queued_once_and_only_for_what_the_overlay_must_look_at() {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let sh = shared();
        let p = |x: u32| serde_json::json!({"x": x, "y": 2, "width": 300, "height": 200});
        call(&sh, "minimap.set", p(1), &tx);
        assert!(sh.place_queued.load(Ordering::Acquire), "a new placement wakes the overlay");
        sh.place_queued.store(false, Ordering::Release); // what `Supervisor::on_placement` does
        for x in 0..50 {
            call(&sh, "minimap.set", p(x), &tx);
        }
        assert!(!sh.place_queued.load(Ordering::Acquire), "a moving rectangle wakes nobody: it is read at the next draw");
        call(&sh, "minimap.clear", serde_json::json!(null), &tx);
        assert!(sh.place_queued.load(Ordering::Acquire), "taking it away does");
    }

    #[test]
    fn clean_strips_control_characters_and_caps() {
        assert_eq!(clean("a\u{1b}[31mb\nc"), "a?[31mb?c");
        assert_eq!(clean(&"x".repeat(1000)).len(), MAX_TEXT);
    }

    #[test]
    fn the_sandbox_member_of_ready_is_parsed_and_logged_once_per_start() {
        assert_eq!(Sandbox::parse("namespace"), Some(Sandbox::Namespace));
        assert_eq!(Sandbox::parse("setuid"), Some(Sandbox::Setuid));
        assert_eq!(Sandbox::parse("off"), Some(Sandbox::Off));
        assert_eq!(Sandbox::parse("maybe"), None);
        assert!(sandbox_line(Some(Sandbox::Off), "no user namespaces").contains("OFF, the theme runs without it: no user namespaces"));
        assert!(sandbox_line(Some(Sandbox::Namespace), "").contains("is on"));
        assert!(sandbox_line(None, "").contains("did not say"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_helper_is_headless_unless_a_platform_is_named() {
        assert_eq!(with_headless_ozone("disable-gpu".into()), "disable-gpu,ozone-platform=headless");
        assert_eq!(with_headless_ozone(String::new()), "ozone-platform=headless");
        assert_eq!(with_headless_ozone("a,ozone-platform=wayland".into()), "a,ozone-platform=wayland");
    }

    #[test]
    fn outbox_data_is_latest_wins_and_commands_keep_order() {
        let o = Outbox::default();
        o.data("1".into());
        o.cmd("a".into());
        o.data("2".into());
        o.cmd("b".into());
        let q = o.q.lock().unwrap();
        assert_eq!(q.cmds, ["a", "b"]);
        assert_eq!(q.data.as_deref(), Some("2"));
    }

    #[test]
    fn outbox_commands_are_capped() {
        let o = Outbox::default();
        for i in 0..MAX_QUEUED_CMDS + 10 {
            o.cmd(i.to_string());
        }
        assert_eq!(o.q.lock().unwrap().cmds.len(), MAX_QUEUED_CMDS);
    }

    fn sup() -> (Supervisor, ThemeStatus) {
        let (tx, _rx) = crate::htmltheme::calloop::channel::channel();
        let st = ThemeStatus::default();
        (Supervisor::new(st.clone(), tx), st)
    }

    fn state(st: &ThemeStatus) -> ThemeState {
        st.lock().unwrap().clone()
    }

    #[test]
    fn missing_theme_falls_back_with_a_reason_and_internal_is_off() {
        let (mut s, st) = sup();
        s.sync(None, Some([100, 100]));
        assert_eq!(state(&st), ThemeState::Off);
        assert!(!s.draws_theme());
        // A theme id that is not installed: given up at once (no restart helps), built-in HUD draws.
        s.sync(Some(Want { theme: "no-such-theme-for-the-test".into(), allow_network: false }), Some([100, 100]));
        assert!(matches!(state(&st), ThemeState::Fallback(r) if r.contains("no-such-theme-for-the-test")));
        assert!(!s.draws_theme());
        // Back to Internal: reset.
        s.sync(None, Some([100, 100]));
        assert_eq!(state(&st), ThemeState::Off);
    }

    #[test]
    fn starts_wait_for_a_surface() {
        let (mut s, st) = sup();
        s.sync(Some(Want { theme: "no-such-theme-for-the-test".into(), allow_network: false }), None);
        assert_eq!(state(&st), ThemeState::Starting);
        assert!(s.draws_theme()); // wanted, not given up: the overlay draws nothing yet, not the built-in HUD
    }
}
