//! The Chromium (CEF) runtime that renders HTML themes: download, verify, unpack, strip, swap in.
//! Nothing here starts Chromium (that is `host.rs`); the Theme page (plan step I12) calls
//! [`status`], [`install`] and [`remove`] and shows the [`Progress`]. Design and measured numbers:
//! `docs/features/themes.md`, "The runtime download (I10)".
//!
//! The runtime lives in `<app data>/web-runtime/` (the folder `host::find_runtime` looks in) and
//! is installed **atomically**: everything is built in `web-runtime.staging/` next to it, the
//! version marker [`MARKER`] is written last, and one rename puts the folder in place. An
//! interrupted install therefore never looks like a good runtime. Every `*_in(base)` function
//! takes the app-data folder (tests use a temp one); the plain-named ones supply
//! `config::app_data_dir()`, like the rest of `htmltheme`.

// The Theme page (I12) is the first caller.
#![allow(dead_code)]

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

// ── The pinned runtime ───────────────────────────────────────────────────────────────────────
//
// Everything that names a specific CEF build is in this block. TO BUMP the `cef` crate (in
// `crates/forza-web/Cargo.toml`): take the new version's CEF release from `Cargo.lock` (the `cef`
// entry reads `158.0.0+158.0.6`; the part after `+` is the CEF version) and find its
// `linux64_minimal` archive in `https://cef-builds.spotifycdn.com/index.json` (the entry for
// platform `linuxx64`, `minimal` file: `name`, `sha1`). Download it once, then fill in
// `CEF_VERSION`, `ARCHIVE_URL`, `ARCHIVE_SIZE` (bytes) and `ARCHIVE_SHA256` (`sha256sum`; check
// that `sha1sum` equals the published sha1, then the sha256 is of the archive the CEF project
// itself published). `pinned_matches_the_helper` fails until they agree with `Cargo.lock`.

/// The CEF release the helper is built against; the runtime must be exactly this one.
pub const CEF_VERSION: &str = "158.0.6";

// Linux: the `linux64_minimal` archive.
const LINUX_URL: &str = "https://cef-builds.spotifycdn.com/cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_linux64_minimal.tar.bz2";
const LINUX_SIZE: u64 = 339_902_305;
/// SHA-256 of the archive, computed from the archive downloaded in the spike (whose SHA-1,
/// `ec558d6b418d5e31c8ee630f53c3983128d1cbe0`, equals the one in the CEF build index).
const LINUX_SHA256: &str = "c0bac72cf0bc15e49940d5e59768c6c83f5a0b883e7ae01b025bf3bb6963db07";
/// Free space needed on top of the archive itself: the unstripped `libcef.so` (1.49 GB) plus the
/// small files, with room for the stripped copy being written. Measured peak: see the docs.
const LINUX_UNPACK_PEAK_BYTES: u64 = 1_600_000_000;

// Windows (I19): the `windows64_minimal` archive of the SAME build. Downloaded once and read, not
// run (nobody could run it): its SHA-1, `2abb78fcd3b07ea0fb2014e3867a0902f19f1731`, equals the
// `<archive>.sha1` the CEF server publishes next to it. Its `libcef.dll` carries no debug info (a
// 302 MB file; the symbols are not in the minimal archive), so there is nothing to strip.
const WINDOWS_URL: &str = "https://cef-builds.spotifycdn.com/cef_binary_158.0.6+g23f1736+chromium-158.0.8127.89_windows64_minimal.tar.bz2";
const WINDOWS_SIZE: u64 = 180_965_986;
const WINDOWS_SHA256: &str = "1da0b9fe0e915bd41448939f944003d848f8d9e4d15c7d85d7a17cce656b1a9a";
/// What the kept files add up to (349 MB) with room: no strip step, so no second copy of the library.
const WINDOWS_UNPACK_PEAK_BYTES: u64 = 400_000_000;

/// The pins of this platform. (Both sets are always compiled so a test on either platform can check
/// both.)
const ARCHIVE_URL: &str = if cfg!(windows) { WINDOWS_URL } else { LINUX_URL };
const ARCHIVE_SIZE: u64 = if cfg!(windows) { WINDOWS_SIZE } else { LINUX_SIZE };
const ARCHIVE_SHA256: &str = if cfg!(windows) { WINDOWS_SHA256 } else { LINUX_SHA256 };
const UNPACK_PEAK_BYTES: u64 = if cfg!(windows) { WINDOWS_UNPACK_PEAK_BYTES } else { LINUX_UNPACK_PEAK_BYTES };
/// The runtime's main library: what `host::find_runtime` and `status` look for.
pub const LIB_NAME: &str = if cfg!(windows) { "libcef.dll" } else { "libcef.so" };

/// Which files of the archive the helper needs, and where they go in the runtime folder (the
/// layout the helper is started with: everything flat, `locales/` below). Tested one by one in
/// the spike; `chrome-sandbox` is kept for the sandbox step (I23), the rest (swiftshader, the 200 %
/// pak, 219 other locales, `include/`, ...) is skipped without being written.
const LINUX_NEEDED: &[(&str, &str, bool)] = &[
    ("Release/libcef.so", "libcef.so", true),
    ("Release/chrome-sandbox", "chrome-sandbox", true),
    ("Release/v8_context_snapshot.bin", "v8_context_snapshot.bin", false),
    ("Resources/icudtl.dat", "icudtl.dat", false),
    ("Resources/resources.pak", "resources.pak", false),
    ("Resources/chrome_100_percent.pak", "chrome_100_percent.pak", false),
    ("Resources/locales/en-US.pak", "locales/en-US.pak", false),
];

/// Windows: the same set by the same rule (what the README of the archive calls required, plus the
/// resource files), `chrome_elf.dll` instead of `chrome-sandbox`, and `d3dcompiler_47.dll` (the
/// README advises the bundled one over the system's, for the day someone runs the helper with the
/// GPU on). Skipped, as on Linux: SwANGLE (`vk_swiftshader.dll`, `vulkan-1.dll`), the 200 % pak,
/// `dxcompiler.dll` (WebGPU), the other locales, `libcef.lib`, `bootstrap*.exe`, the headers.
const WINDOWS_NEEDED: &[(&str, &str, bool)] = &[
    ("Release/libcef.dll", "libcef.dll", true),
    ("Release/chrome_elf.dll", "chrome_elf.dll", true),
    ("Release/d3dcompiler_47.dll", "d3dcompiler_47.dll", true),
    ("Release/v8_context_snapshot.bin", "v8_context_snapshot.bin", false),
    ("Resources/icudtl.dat", "icudtl.dat", false),
    ("Resources/resources.pak", "resources.pak", false),
    ("Resources/chrome_100_percent.pak", "chrome_100_percent.pak", false),
    ("Resources/locales/en-US.pak", "locales/en-US.pak", false),
];
const NEEDED: &[(&str, &str, bool)] = if cfg!(windows) { WINDOWS_NEEDED } else { LINUX_NEEDED };

/// Written last into the runtime folder; its presence (with the right version) is what "Ready" means.
pub const MARKER: &str = "forza-runtime.json";
const USER_AGENT: &str = "forza-telemetry-runtime-installer";

// ── Public types ─────────────────────────────────────────────────────────────────────────────

/// What is on disk, as far as the app can tell without running Chromium.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Nothing, not even a leftover.
    Missing,
    /// An interrupted or unverifiable install: a half download, a staging folder, or a runtime
    /// folder without a (readable) version marker. `install` recovers from it.
    Partial,
    /// A complete runtime of the pinned version.
    Ready { version: String },
    /// A complete runtime of another version (the helper would not start with it); `install`
    /// replaces it.
    WrongVersion { found: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Downloading,
    Verifying,
    Unpacking,
    Stripping,
    Done,
}

/// A progress report. `done` / `total` are bytes of the phase (downloaded, hashed, bytes of the
/// archive read while unpacking); `total` 0 means unknown (stripping is one step of unknown length).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
}

impl Progress {
    /// 0..=1 for the progress bar, `None` when the phase has no known length.
    pub fn fraction(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).min(1.0) as f32)
    }
}

/// The result of a successful install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    /// `false` when no strip tool worked and the 1.5 GB `libcef.so` with debug info was kept
    /// (the runtime works the same; the UI can say that installing binutils and reinstalling
    /// would save about 1.2 GB).
    pub stripped: bool,
    pub size_on_disk: u64,
}

/// Why an install failed. `Display` is a complete English sentence for the user (the UI passes
/// it through `tr()` as a whole or shows it as detail).
#[derive(Debug)]
pub enum InstallError {
    Cancelled,
    /// Neither `curl` nor `wget` could be started.
    NoDownloader,
    /// The download failed (no network, server error, stalled, ended early). The partial file is
    /// kept, so the next `install` resumes.
    Network(String),
    DiskFull { needed: u64, free: Option<u64> },
    /// The download is complete but is not the pinned archive; deleted, nothing was unpacked.
    ChecksumMismatch { expected: String, got: String },
    /// The archive could not be unpacked (unsafe entry path, missing file, damaged archive).
    Unpack(String),
    /// Any other file operation (`what` says which).
    Io { what: String, error: io::Error },
    /// A second install was started in this process while one is running.
    AlreadyRunning,
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::Cancelled => write!(f, "The installation was cancelled."),
            InstallError::NoDownloader => write!(f, "Neither curl nor wget was found, so the Chromium runtime can't be downloaded. Install curl and try again."),
            InstallError::Network(m) => write!(f, "The download failed: {m}"),
            InstallError::DiskFull { needed, free: Some(free) } => write!(f, "There is not enough free disk space for the Chromium runtime: about {} are needed while installing, {} are free.", mb(*needed), mb(*free)),
            InstallError::DiskFull { needed, free: None } => write!(f, "The disk is full: the Chromium runtime needs about {} while installing.", mb(*needed)),
            InstallError::ChecksumMismatch { .. } => write!(f, "The downloaded file is not the expected one (its checksum does not match), so it was deleted and nothing was installed. Try again."),
            InstallError::Unpack(m) => write!(f, "The downloaded archive could not be unpacked: {m}"),
            InstallError::Io { what, error } => write!(f, "{what}: {error}"),
            InstallError::AlreadyRunning => write!(f, "The Chromium runtime is already being installed."),
        }
    }
}

impl std::error::Error for InstallError {}

fn mb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", bytes / 1_000_000)
    }
}

// ── Paths and state ──────────────────────────────────────────────────────────────────────────

/// The runtime folder, `<app data>/web-runtime`.
pub fn runtime_dir() -> PathBuf {
    runtime_dir_in(&crate::config::app_data_dir())
}
pub fn runtime_dir_in(base: &Path) -> PathBuf {
    base.join("web-runtime")
}
/// The archive being downloaded; kept after a network failure so the next install resumes.
fn part_path(base: &Path) -> PathBuf {
    base.join("web-runtime.part")
}
fn staging_dir(base: &Path) -> PathBuf {
    base.join("web-runtime.staging")
}
/// The previous runtime while the new one is being swapped in.
fn old_dir(base: &Path) -> PathBuf {
    base.join("web-runtime.old")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Marker {
    version: String,
    stripped: bool,
    archive_sha256: String,
}

fn read_marker(dir: &Path) -> Option<Marker> {
    serde_json::from_slice(&fs::read(dir.join(MARKER)).ok()?).ok()
}

pub fn status() -> Status {
    status_in(&crate::config::app_data_dir())
}
pub fn status_in(base: &Path) -> Status {
    status_for(base, CEF_VERSION)
}

fn status_for(base: &Path, version: &str) -> Status {
    let dir = runtime_dir_in(base);
    if dir.exists() {
        return match read_marker(&dir) {
            Some(m) if m.version != version => Status::WrongVersion { found: m.version },
            Some(m) if dir.join(LIB_NAME).is_file() || !cfg!(any(target_os = "linux", windows)) => Status::Ready { version: m.version },
            _ => Status::Partial,
        };
    }
    if [part_path(base), staging_dir(base), old_dir(base)].iter().any(|p| p.exists()) {
        Status::Partial
    } else {
        Status::Missing
    }
}

/// Delete the runtime and every leftover of an install (for a "remove runtime" button, and tests).
/// The helper must not be running on it.
pub fn remove() -> io::Result<()> {
    remove_in(&crate::config::app_data_dir())
}
pub fn remove_in(base: &Path) -> io::Result<()> {
    for d in [runtime_dir_in(base), staging_dir(base), old_dir(base)] {
        remove_dir(&d)?;
    }
    match fs::remove_file(part_path(base)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn remove_dir(d: &Path) -> io::Result<()> {
    match fs::remove_dir_all(d) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn dir_size(d: &Path) -> u64 {
    let Ok(rd) = fs::read_dir(d) else { return 0 };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// What the install would put on disk if run now: the folder is `Ready`.
fn installed_info(base: &Path) -> Installed {
    let dir = runtime_dir_in(base);
    let m = read_marker(&dir);
    Installed { version: m.as_ref().map(|m| m.version.clone()).unwrap_or_default(), stripped: m.map(|m| m.stripped).unwrap_or(false), size_on_disk: dir_size(&dir) }
}

// ── Install ──────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Downloader {
    Curl,
    Wget,
}

/// Everything an install depends on, so tests can point it at a local server and a fake archive.
pub(crate) struct Source {
    version: String,
    url: String,
    sha256: String,
    size: u64,
    /// (path in the archive below its top folder, path in the runtime folder, executable).
    files: Vec<(String, String, bool)>,
    /// The file (in the runtime folder) to strip, if any.
    strip: Option<String>,
    /// Strip programs to try in order; `{in}` and `{out}` in the arguments are replaced.
    strip_tools: Vec<(String, Vec<String>)>,
    downloaders: Vec<Downloader>,
    /// Tests only: allow plain `http` (the real source is `https` only, also after redirects).
    allow_http: bool,
    /// Free space needed beyond the archive.
    unpack_peak: u64,
}

impl Source {
    pub(crate) fn pinned() -> Source {
        let tool = |p: &str, a: &[&str]| (p.to_string(), a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        Source {
            version: CEF_VERSION.into(),
            url: ARCHIVE_URL.into(),
            sha256: ARCHIVE_SHA256.into(),
            size: ARCHIVE_SIZE,
            files: NEEDED.iter().map(|(a, d, x)| (a.to_string(), d.to_string(), *x)).collect(),
            strip: cfg!(target_os = "linux").then(|| "libcef.so".to_string()),
            // GNU binutils, LLVM's, and objcopy (binutils too, but sometimes present alone).
            strip_tools: if cfg!(target_os = "linux") {
                vec![tool("strip", &["--strip-unneeded", "-o", "{out}", "{in}"]), tool("llvm-strip", &["--strip-unneeded", "-o", "{out}", "{in}"]), tool("objcopy", &["--strip-unneeded", "{in}", "{out}"])]
            } else {
                Vec::new()
            },
            downloaders: vec![Downloader::Curl, Downloader::Wget],
            allow_http: false,
            unpack_peak: UNPACK_PEAK_BYTES,
        }
    }
}

impl Source {
    /// The pinned source, except that with `dev == Some("1")` and a `url` the archive comes from
    /// that URL over plain `http` (a local server, to try the Theme page's download without 340 MB
    /// of traffic). Checksum, size and file list stay the pinned ones, so a wrong archive is still
    /// refused. Without the dev flag the URL is ignored.
    fn with_dev_override(dev: Option<&str>, url: Option<&str>) -> Source {
        let mut src = Source::pinned();
        if let (Some("1"), Some(url)) = (dev, url.filter(|u| !u.is_empty())) {
            eprintln!("runtime: FORZA_WEB_RUNTIME_DEV is set, downloading the runtime from {url} instead of the official server (checksum still checked)");
            (src.url, src.allow_http) = (url.to_string(), true);
        }
        src
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);

struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Install the pinned runtime into `<app data>/web-runtime`. **Blocking** (minutes): call it on
/// a thread of your own. `progress` is called from that thread, at most about ten times a
/// second; `cancel` is checked about every 100 ms (and between the steps). On any failure or
/// cancel the staging folder is removed and an existing runtime is left as it was; a network
/// failure keeps the partly downloaded archive so the next call resumes. Already `Ready`: does
/// nothing and returns at once.
pub fn install(progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Installed, InstallError> {
    install_in(&crate::config::app_data_dir(), progress, cancel)
}

pub fn install_in(base: &Path, progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Installed, InstallError> {
    if BUSY.swap(true, Ordering::SeqCst) {
        return Err(InstallError::AlreadyRunning);
    }
    let _busy = Busy;
    let src = Source::with_dev_override(std::env::var("FORZA_WEB_RUNTIME_DEV").ok().as_deref(), std::env::var("FORZA_WEB_RUNTIME_URL").ok().as_deref());
    install_with(base, &src, progress, cancel)
}

/// Removes a folder when dropped (every `?` between creating the staging folder and the swap).
struct RemoveOnDrop(PathBuf);
impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn io_err(what: impl Into<String>) -> impl FnOnce(io::Error) -> InstallError {
    let what = what.into();
    move |error| InstallError::Io { what, error }
}

/// A failed read or write mid-step: cancel (the readers return an error when the flag is set),
/// full disk, or the generic `fallback`.
fn step_err(e: io::Error, cancel: &AtomicBool, base: &Path, src: &Source, fallback: impl FnOnce(io::Error) -> InstallError) -> InstallError {
    if cancel.load(Ordering::Relaxed) {
        InstallError::Cancelled
    } else if e.kind() == io::ErrorKind::StorageFull {
        InstallError::DiskFull { needed: src.unpack_peak, free: free_bytes(base) }
    } else {
        fallback(e)
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), InstallError> {
    if cancel.load(Ordering::Relaxed) {
        Err(InstallError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn install_with(base: &Path, src: &Source, progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<Installed, InstallError> {
    let say = |phase, done, total| progress(Progress { phase, done, total });
    if let Status::Ready { .. } = status_for(base, &src.version) {
        say(Phase::Done, 1, 1);
        return Ok(installed_info(base));
    }
    fs::create_dir_all(base).map_err(io_err(format!("creating {}", base.display())))?;
    // Leftovers of an earlier run. The half download stays (it resumes).
    let (staging, old, live, part) = (staging_dir(base), old_dir(base), runtime_dir_in(base), part_path(base));
    remove_dir(&staging).map_err(io_err("removing the old staging folder"))?;
    remove_dir(&old).map_err(io_err("removing the previous runtime"))?;

    // 1. Download (resumes a partial file).
    let have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let have = if have > src.size {
        let _ = fs::remove_file(&part);
        0
    } else {
        have
    };
    if let Some(free) = free_bytes(base) {
        let needed = src.size - have + src.unpack_peak;
        if free < needed {
            return Err(InstallError::DiskFull { needed, free: Some(free) });
        }
    }
    if have < src.size {
        download(base, src, &part, progress, cancel)?;
    }
    check_cancel(cancel)?;

    // 2. Verify before anything is unpacked.
    let got = sha256_file(&part, src.size, progress, cancel).map_err(|e| step_err(e, cancel, base, src, io_err("reading the download")))?;
    if got != src.sha256 {
        let _ = fs::remove_file(&part);
        return Err(InstallError::ChecksumMismatch { expected: src.sha256.clone(), got });
    }

    // 3. Unpack only the needed files into the staging folder.
    let _staging_guard = RemoveOnDrop(staging.clone());
    unpack(base, src, &part, &staging, progress, cancel)?;
    let _ = fs::remove_file(&part); // frees 340 MB before the strip needs room for its output

    // 4. Strip the library; if no tool works the unstripped one stays.
    say(Phase::Stripping, 0, 0);
    let stripped = match &src.strip {
        Some(rel) => strip(&staging.join(rel), &src.strip_tools, cancel, base, src)?,
        None => false,
    };

    // 5. Marker last, then the swap.
    let marker = Marker { version: src.version.clone(), stripped, archive_sha256: src.sha256.clone() };
    let json = serde_json::to_vec_pretty(&marker).unwrap_or_default();
    fs::write(staging.join(MARKER), json).map_err(|e| step_err(e, cancel, base, src, io_err("writing the version marker")))?;
    check_cancel(cancel)?;
    let had_old = live.exists();
    if had_old {
        fs::rename(&live, &old).map_err(io_err("moving the previous runtime aside"))?;
    }
    if let Err(e) = fs::rename(&staging, &live) {
        if had_old {
            let _ = fs::rename(&old, &live);
        }
        return Err(io_err("putting the new runtime in place")(e));
    }
    let _ = fs::remove_dir_all(&old); // a leftover (Windows: file in use) is swept by the next install
    say(Phase::Done, 1, 1);
    Ok(installed_info(base))
}

/// Run `curl` (or `wget`) into `part`, resuming it, polling its size for progress and the cancel flag.
fn download(base: &Path, src: &Source, part: &Path, progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<(), InstallError> {
    for attempt in 0..2 {
        let mut child = None;
        for d in &src.downloaders {
            match spawn_downloader(*d, src, part) {
                Ok(c) => {
                    child = Some((c, *d));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io_err("starting the download")(e)),
            }
        }
        let Some((mut child, which)) = child else { return Err(InstallError::NoDownloader) };
        let status = loop {
            if let Some(st) = child.try_wait().map_err(io_err("waiting for the download"))? {
                break st;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(part); // a cancel is "I don't want it": nothing stays
                return Err(InstallError::Cancelled);
            }
            let done = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
            progress(Progress { phase: Phase::Downloading, done, total: src.size });
            std::thread::sleep(Duration::from_millis(100));
        };
        let got = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        progress(Progress { phase: Phase::Downloading, done: got, total: src.size });
        if status.success() {
            if got == src.size {
                return Ok(());
            }
            if got > src.size {
                let _ = fs::remove_file(part);
            }
            return Err(InstallError::Network(format!("the file has {got} bytes, expected {}", src.size)));
        }
        let mut detail = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = e.by_ref().take(4096).read_to_string(&mut detail);
        }
        let detail = detail.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        let code = status.code();
        // curl 33 / wget: the server refuses a range. Start over once.
        if which == Downloader::Curl && code == Some(33) && attempt == 0 {
            let _ = fs::remove_file(part);
            continue;
        }
        if which == Downloader::Curl && code == Some(23) {
            return Err(InstallError::DiskFull { needed: src.size - got + src.unpack_peak, free: free_bytes(base) });
        }
        let name = if which == Downloader::Curl { "curl" } else { "wget" };
        return Err(InstallError::Network(if detail.is_empty() { format!("{name} ended with {status}") } else { detail }));
    }
    unreachable!("the second attempt always returns")
}

fn spawn_downloader(d: Downloader, src: &Source, part: &Path) -> io::Result<Child> {
    let mut c;
    match d {
        Downloader::Curl => {
            c = command("curl");
            c.args(["--fail", "--silent", "--show-error", "--location", "--max-redirs", "5", "--connect-timeout", "30"]);
            // Give up on a connection that has stalled for a minute (the file stays, resumable).
            c.args(["--speed-limit", "1000", "--speed-time", "60", "--continue-at", "-", "--user-agent", USER_AGENT]);
            if !src.allow_http {
                c.args(["--proto", "=https", "--proto-redir", "=https"]);
            }
            c.arg("--output").arg(part).arg(&src.url);
        }
        Downloader::Wget => {
            c = command("wget");
            c.args(["--quiet", "--continue", "--tries=1", "--timeout=30", "--user-agent", USER_AGENT]);
            if !src.allow_http {
                c.arg("--https-only");
            }
            c.arg("--output-document").arg(part).arg(&src.url);
        }
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
}

/// A command without a console window on Windows (the app has no console there).
#[cfg_attr(not(windows), allow(unused_mut))]
fn command(program: &str) -> Command {
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Rate limit for progress callbacks: at most one per 100 ms.
struct Throttle(Option<Instant>);
impl Throttle {
    fn ready(&mut self) -> bool {
        let now = Instant::now();
        if self.0.map(|t| now.duration_since(t) >= Duration::from_millis(100)).unwrap_or(true) {
            self.0 = Some(now);
            true
        } else {
            false
        }
    }
}

/// A reader that reports its position as progress and fails (with an error the caller turns into
/// `Cancelled`) as soon as the cancel flag is set. Not `Interrupted`: `read_exact` and `copy` retry that.
struct Meter<'a, R> {
    inner: R,
    done: u64,
    total: u64,
    phase: Phase,
    cancel: &'a AtomicBool,
    progress: &'a dyn Fn(Progress),
    throttle: Throttle,
}

impl<R: Read> Read for Meter<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if self.throttle.ready() {
            (self.progress)(Progress { phase: self.phase, done: self.done, total: self.total });
        }
        Ok(n)
    }
}

fn meter<'a, R>(inner: R, total: u64, phase: Phase, cancel: &'a AtomicBool, progress: &'a dyn Fn(Progress)) -> Meter<'a, R> {
    Meter { inner, done: 0, total, phase, cancel, progress, throttle: Throttle(None) }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path, size: u64, progress: &dyn Fn(Progress), cancel: &AtomicBool) -> io::Result<String> {
    let mut r = meter(File::open(path)?, size, Phase::Verifying, cancel, progress);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    progress(Progress { phase: Phase::Verifying, done: size, total: size });
    Ok(hex(&h.finalize()))
}

/// Why an archive entry path is refused, or its components below the top folder.
fn entry_components(path: &Path) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err(format!("the entry \"{}\" would end up outside the runtime folder", path.display())),
        }
    }
    Ok(parts)
}

/// Stream the archive once and write only the needed files, flat into `staging`. Every entry's
/// path is checked (no `..`, no absolute path) even though only a few are written, and an entry is
/// never written anywhere but at the fixed destination from the file list. Stops reading as soon
/// as all files are there: the checksum already vouches for the rest.
fn unpack(base: &Path, src: &Source, archive: &Path, staging: &Path, progress: &dyn Fn(Progress), cancel: &AtomicBool) -> Result<(), InstallError> {
    let fail = |e: io::Error| step_err(e, cancel, base, src, |e| InstallError::Unpack(e.to_string()));
    fs::create_dir_all(staging).map_err(|e| step_err(e, cancel, base, src, io_err("creating the staging folder")))?;
    let total = fs::metadata(archive).map_err(io_err("reading the download"))?.len();
    let file = File::open(archive).map_err(io_err("reading the download"))?;
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(meter(file, total, Phase::Unpacking, cancel, progress)));
    let mut found = vec![false; src.files.len()];
    for entry in tar.entries().map_err(fail)? {
        let mut entry = entry.map_err(fail)?;
        let path = entry.path().map_err(fail)?.into_owned();
        let parts = entry_components(&path).map_err(InstallError::Unpack)?;
        if parts.len() < 2 || !entry.header().entry_type().is_file() {
            continue; // the top folder, other folders, links: never extracted
        }
        let rel = parts[1..].join("/");
        let Some(i) = src.files.iter().position(|(a, _, _)| *a == rel) else { continue };
        let dest = staging.join(&src.files[i].1);
        if let Some(dir) = dest.parent() {
            fs::create_dir_all(dir).map_err(|e| step_err(e, cancel, base, src, io_err("creating a folder in the staging area")))?;
        }
        let mut out = File::create(&dest).map_err(|e| step_err(e, cancel, base, src, io_err(format!("creating {}", src.files[i].1))))?;
        let n = io::copy(&mut entry, &mut out).map_err(fail)?;
        out.flush().map_err(fail)?;
        if n != entry.header().size().unwrap_or(n) {
            return Err(InstallError::Unpack(format!("{rel} is cut short")));
        }
        set_mode(&dest, src.files[i].2);
        found[i] = true;
        if found.iter().all(|f| *f) {
            break;
        }
    }
    if let Some(i) = found.iter().position(|f| !f) {
        return Err(InstallError::Unpack(format!("the archive does not contain {}", src.files[i].0)));
    }
    Ok(())
}

fn set_mode(path: &Path, exec: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(if exec { 0o755 } else { 0o644 }));
    }
    #[cfg(not(unix))]
    let _ = (path, exec);
}

/// Strip `lib` with the first tool that works, writing to a new file and renaming it over the
/// original so a failing tool never leaves a half-written library. Returns whether it was stripped.
/// A missing tool is not an error: the unstripped library works the same, only bigger.
fn strip(lib: &Path, tools: &[(String, Vec<String>)], cancel: &AtomicBool, base: &Path, src: &Source) -> Result<bool, InstallError> {
    let before = fs::metadata(lib).map(|m| m.len()).unwrap_or(0);
    let out = lib.with_extension("stripped");
    for (program, args) in tools {
        let mut c = command(program);
        for a in args {
            match a.as_str() {
                "{in}" => c.arg(lib),
                "{out}" => c.arg(&out),
                a => c.arg(a),
            };
        }
        let mut child = match c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(c) => c,
            Err(_) => continue, // not installed (or not runnable): next one
        };
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if cancel.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&out);
                    return Err(InstallError::Cancelled);
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(_) => break None,
            }
        };
        let after = fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        let is_elf = File::open(&out).ok().and_then(|mut f| {
            let mut m = [0u8; 4];
            f.read_exact(&mut m).ok().map(|_| m == *b"\x7fELF")
        });
        if status.map(|s| s.success()).unwrap_or(false) && is_elf == Some(true) && after > 0 && after < before {
            set_mode(&out, true);
            fs::rename(&out, lib).map_err(|e| step_err(e, cancel, base, src, io_err("replacing the library with the stripped one")))?;
            return Ok(true);
        }
        let _ = fs::remove_file(&out);
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c` is a valid NUL-terminated path and `s` a plain-data out parameter.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
}

/// Free bytes where the runtime goes; only measured on Linux (`None` = unknown, no check).
#[cfg(not(target_os = "linux"))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

// ── System libraries ─────────────────────────────────────────────────────────────────────────

/// The shared libraries `libcef.so` in `runtime_dir` needs that this system does not have (names
/// like `libnss3.so`, sorted), found with `ldd`. Empty means "none missing" and also "could not
/// tell" (no `ldd`, no `libcef.so`, not Linux): the helper's own start failure then still
/// applies. *Why `ldd`:* it uses the real loader's search (ld.so.cache, `LD_LIBRARY_PATH`,
/// multiarch folders), which is exactly what the helper will hit; `dlopen`ing 27 names would
/// load libraries (NSS, CUPS, ...) into the app itself, and reading `DT_NEEDED` ourselves would
/// not resolve them.
pub fn missing_system_libs(runtime_dir: &Path) -> Vec<String> {
    let lib = runtime_dir.join("libcef.so");
    if !cfg!(target_os = "linux") || !lib.is_file() {
        return Vec::new();
    }
    let Ok(out) = command("ldd").arg(&lib).env("LC_ALL", "C").stdin(Stdio::null()).output() else { return Vec::new() };
    parse_ldd_missing(&String::from_utf8_lossy(&out.stdout))
}

/// Names on `\tlibX.so.1 => not found` lines.
fn parse_ldd_missing(output: &str) -> Vec<String> {
    let mut v: Vec<String> = output
        .lines()
        .filter(|l| l.trim_end().ends_with("=> not found"))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect();
    v.sort();
    v.dedup();
    v
}

// ── Tests ────────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Mutex};

    static N: AtomicUsize = AtomicUsize::new(0);

    /// A temp folder removed afterwards. `std::env::temp_dir()` follows `TMPDIR` (never /tmp: RAM).
    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Tmp {
            let p = std::env::temp_dir().join(format!("forza-runtime-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn base(&self) -> PathBuf {
            self.0.join("data")
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn have(tool: &str) -> bool {
        Command::new(tool).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
    }

    /// A deterministic incompressible blob.
    fn noise(len: usize) -> Vec<u8> {
        let mut x = 0x9e3779b97f4a7c15u64;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// A `.tar.bz2`: (path, content). A path is written verbatim into the header, so `..` and
    /// absolute paths can be built (the tar crate's own `set_path` refuses them).
    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast()));
        for (path, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_size(data.len() as u64);
            h.set_mode(0o600);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn good_entries() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("top/", vec![]),
            ("top/Release/libcef.so", b"\x7fELF-fake-library-with-debug-info".to_vec()),
            ("top/Release/skipped.bin", noise(5000)),
            ("top/Resources/resources.pak", b"pak".to_vec()),
            ("top/Resources/locales/en-US.pak", b"loc".to_vec()),
            ("top/Resources/locales/de.pak", b"de".to_vec()),
        ]
    }

    fn pack(entries: &[(&'static str, Vec<u8>)]) -> Vec<u8> {
        let e: Vec<(&str, &[u8])> = entries.iter().map(|(p, d)| (*p, d.as_slice())).collect();
        archive(&e)
    }

    struct Server {
        port: u16,
        /// The start offset of each request's `Range` header (`None` = no range).
        ranges: Arc<Mutex<Vec<Option<u64>>>>,
    }

    /// Serve `body` on 127.0.0.1 with Range support. `chunk`/`delay` slow it down; `cut_first`
    /// closes the first connection after that many body bytes (an interrupted download).
    fn serve(body: Vec<u8>, chunk: usize, delay_ms: u64, cut_first: Option<usize>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let (r2, body) = (ranges.clone(), Arc::new(body));
        std::thread::spawn(move || {
            let n = AtomicUsize::new(0);
            for conn in listener.incoming().flatten() {
                let (body, ranges) = (body.clone(), r2.clone());
                let first = n.fetch_add(1, Ordering::Relaxed) == 0;
                std::thread::spawn(move || {
                    let mut rd = io::BufReader::new(&conn);
                    let mut range = None;
                    loop {
                        let mut line = String::new();
                        if rd.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            range = v.trim().trim_end_matches('-').parse::<u64>().ok();
                        }
                    }
                    ranges.lock().unwrap().push(range);
                    let start = range.unwrap_or(0) as usize;
                    let mut w = &conn;
                    let head = if range.is_some() {
                        format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n", body.len() - start, body.len() - 1, body.len())
                    } else {
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n", body.len())
                    };
                    let _ = w.write_all(head.as_bytes());
                    let mut sent = 0;
                    for c in body[start..].chunks(chunk) {
                        if first && cut_first.map(|k| sent >= k).unwrap_or(false) {
                            return; // drop the connection mid-body
                        }
                        if w.write_all(c).is_err() {
                            return;
                        }
                        sent += c.len();
                        if delay_ms > 0 {
                            std::thread::sleep(Duration::from_millis(delay_ms));
                        }
                    }
                });
            }
        });
        Server { port, ranges }
    }

    fn source(server: &Server, body: &[u8]) -> Source {
        Source {
            version: "9.9.9".into(),
            url: format!("http://127.0.0.1:{}/runtime.tar.bz2", server.port),
            sha256: hex(&Sha256::digest(body)),
            size: body.len() as u64,
            files: vec![
                ("Release/libcef.so".into(), "libcef.so".into(), true),
                ("Resources/resources.pak".into(), "resources.pak".into(), false),
                ("Resources/locales/en-US.pak".into(), "locales/en-US.pak".into(), false),
            ],
            strip: None,
            strip_tools: Vec::new(),
            downloaders: vec![Downloader::Curl],
            allow_http: true,
            unpack_peak: 0,
        }
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn leftovers(base: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(base).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn pinned_matches_the_helper() {
        // The `cef` entry in Cargo.lock reads `158.0.0+158.0.6`: crate version + CEF release.
        let lock = include_str!("../../Cargo.lock");
        let at = lock.find("name = \"cef\"\nversion = \"").expect("cef in Cargo.lock");
        let line = lock[at..].lines().nth(1).unwrap();
        let v = line.trim_start_matches("version = \"").trim_end_matches('"');
        assert_eq!(v.split_once('+').map(|(_, c)| c), Some(CEF_VERSION), "Cargo.lock has cef {v}");
        let toml = include_str!("../../crates/forza-web/Cargo.toml");
        assert!(toml.contains("cef = { version = \"="), "the helper pins an exact cef version");
        // Both platforms' pins, whichever this build is for.
        for (url, suffix, sha, size, needed, lib) in [
            (LINUX_URL, "_linux64_minimal.tar.bz2", LINUX_SHA256, LINUX_SIZE, LINUX_NEEDED, "libcef.so"),
            (WINDOWS_URL, "_windows64_minimal.tar.bz2", WINDOWS_SHA256, WINDOWS_SIZE, WINDOWS_NEEDED, "libcef.dll"),
        ] {
            assert!(url.starts_with("https://cef-builds.spotifycdn.com/") && url.contains(&format!("cef_binary_{CEF_VERSION}+")) && url.ends_with(suffix), "{url}");
            assert_eq!(sha.len(), 64);
            assert!(sha.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(size > 100_000_000 && size < 1_000_000_000);
            assert!(needed.iter().any(|(a, d, _)| *a == format!("Release/{lib}") && *d == lib), "{lib} must be kept");
            assert!(needed.iter().any(|(_, d, _)| *d == "locales/en-US.pak") && needed.iter().any(|(_, d, _)| *d == "icudtl.dat"));
            assert!(needed.iter().all(|(a, d, _)| a.starts_with("Release/") || a.starts_with("Resources/") && !d.starts_with('/') && !d.contains("..")));
        }
        // The same build: both URLs name the same CEF + Chromium version.
        let stem = |u: &str| u.split_once("cef_binary_").and_then(|(_, r)| r.split_once('_')).map(|(v, _)| v.to_string());
        assert_eq!(stem(LINUX_URL), stem(WINDOWS_URL));
        assert_ne!(LINUX_SHA256, WINDOWS_SHA256);
        assert_eq!((ARCHIVE_URL, ARCHIVE_SIZE, ARCHIVE_SHA256, LIB_NAME), if cfg!(windows) { (WINDOWS_URL, WINDOWS_SIZE, WINDOWS_SHA256, "libcef.dll") } else { (LINUX_URL, LINUX_SIZE, LINUX_SHA256, "libcef.so") });
    }

    #[test]
    fn good_archive_installs() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        let src = source(&server, &body);
        let seen = RefCell::new(Vec::new());
        let r = install_with(&t.base(), &src, &|p| seen.borrow_mut().push(p), &no_cancel()).unwrap();
        assert_eq!(r, Installed { version: "9.9.9".into(), stripped: false, size_on_disk: r.size_on_disk });
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Ready { version: "9.9.9".into() });
        assert_eq!(status_for(&t.base(), "1.0.0"), Status::WrongVersion { found: "9.9.9".into() });
        let rt = runtime_dir_in(&t.base());
        assert_eq!(fs::read(rt.join("resources.pak")).unwrap(), b"pak");
        assert_eq!(fs::read(rt.join("locales/en-US.pak")).unwrap(), b"loc");
        assert!(rt.join("libcef.so").is_file() && rt.join(MARKER).is_file());
        // Only the needed files: not the skipped one, not the other locale.
        assert!(!rt.join("skipped.bin").exists() && !rt.join("locales/de.pak").exists());
        // No leftovers: the archive and the staging folder are gone.
        assert_eq!(leftovers(&t.base()), vec!["web-runtime"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(rt.join("libcef.so")).unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(fs::metadata(rt.join("resources.pak")).unwrap().permissions().mode() & 0o777, 0o644);
        }
        // Phases arrive in order, each at least once, ending with Done at 1/1.
        let seen = seen.into_inner();
        let phases: Vec<Phase> = seen.iter().map(|p| p.phase).collect();
        assert!(phases.windows(2).all(|w| w[0] <= w[1]), "{phases:?}");
        for p in [Phase::Downloading, Phase::Verifying, Phase::Stripping, Phase::Done] {
            assert!(phases.contains(&p), "{p:?} missing in {phases:?}");
        }
        assert_eq!(*seen.last().unwrap(), Progress { phase: Phase::Done, done: 1, total: 1 });
        assert!(seen.iter().filter(|p| p.phase == Phase::Downloading).any(|p| p.done == body.len() as u64 && p.fraction() == Some(1.0)));
        // Installing again does nothing (no new request).
        let requests = server.ranges.lock().unwrap().len();
        install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap();
        assert_eq!(server.ranges.lock().unwrap().len(), requests);
    }

    #[test]
    fn wrong_checksum_is_refused_and_nothing_is_unpacked() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        let mut src = source(&server, &body);
        src.sha256 = hex(&Sha256::digest(b"something else"));
        let seen = RefCell::new(Vec::new());
        let e = install_with(&t.base(), &src, &|p| seen.borrow_mut().push(p.phase), &no_cancel()).unwrap_err();
        assert!(matches!(e, InstallError::ChecksumMismatch { .. }), "{e}");
        assert!(e.to_string().contains("checksum"));
        assert!(!seen.borrow().contains(&Phase::Unpacking), "unpacking started before the checksum was right");
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Missing);
        assert_eq!(leftovers(&t.base()), Vec::<String>::new(), "the bad download must be deleted");
    }

    #[test]
    fn unsafe_entries_are_refused() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        for bad in ["top/../../escape.txt", "/abs-escape.txt", "../x/escape.txt"] {
            let t = Tmp::new();
            // The bad entry comes first, so it is seen before the needed files are complete.
            let mut e = vec![(bad, b"evil".to_vec())];
            e.extend(good_entries());
            let body = pack(&e);
            let server = serve(body.clone(), 8192, 0, None);
            let err = install_with(&t.base(), &source(&server, &body), &|_| {}, &no_cancel()).unwrap_err();
            assert!(matches!(&err, InstallError::Unpack(m) if m.contains("outside the runtime folder")), "{bad}: {err}");
            assert_eq!(status_for(&t.base(), "9.9.9"), Status::Partial, "only the (verified) download is left");
            assert!(!t.0.join("escape.txt").exists() && !t.base().join("escape.txt").exists() && !Path::new("/abs-escape.txt").exists());
            assert!(!staging_dir(&t.base()).exists() && !runtime_dir_in(&t.base()).exists());
        }
    }

    #[test]
    fn archive_without_a_needed_file_is_refused() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&[("top/Release/libcef.so", b"x".to_vec()), ("top/Resources/resources.pak", b"y".to_vec())]);
        let server = serve(body.clone(), 8192, 0, None);
        let err = install_with(&t.base(), &source(&server, &body), &|_| {}, &no_cancel()).unwrap_err();
        assert!(matches!(&err, InstallError::Unpack(m) if m.contains("en-US.pak")), "{err}");
        assert!(!staging_dir(&t.base()).exists() && !runtime_dir_in(&t.base()).exists());
    }

    #[test]
    fn cancel_mid_download_leaves_nothing() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&[("top/Release/libcef.so", noise(2_000_000))]);
        let server = serve(body.clone(), 8192, 8, None); // about 2 s
        let src = source(&server, &body);
        let cancel = no_cancel();
        let r = install_with(
            &t.base(),
            &src,
            &|p| {
                if p.phase == Phase::Downloading && p.done > 0 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        );
        assert!(matches!(r, Err(InstallError::Cancelled)), "{r:?}");
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Missing);
        assert_eq!(leftovers(&t.base()), Vec::<String>::new());
    }

    #[test]
    fn cancel_while_unpacking_cleans_staging_and_keeps_the_download() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&[("top/Release/libcef.so", noise(1_000_000)), ("top/Resources/resources.pak", b"y".to_vec())]);
        let server = serve(body.clone(), 65536, 0, None);
        let cancel = no_cancel();
        let r = install_with(&t.base(), &source(&server, &body), &|p| cancel.store(p.phase == Phase::Unpacking, Ordering::Relaxed), &cancel);
        assert!(matches!(r, Err(InstallError::Cancelled)), "{r:?}");
        assert!(!staging_dir(&t.base()).exists() && !runtime_dir_in(&t.base()).exists());
    }

    #[test]
    fn interrupted_download_resumes_with_a_range_request() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&[("top/Release/libcef.so", noise(400_000)), ("top/Resources/resources.pak", b"y".to_vec()), ("top/Resources/locales/en-US.pak", b"z".to_vec())]);
        let server = serve(body.clone(), 4096, 0, Some(150_000));
        let src = source(&server, &body);
        let e = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap_err();
        assert!(matches!(e, InstallError::Network(_)), "{e}");
        let part = fs::metadata(part_path(&t.base())).unwrap().len();
        assert!(part > 0 && part < body.len() as u64, "partial file kept: {part}");
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Partial);
        install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap();
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Ready { version: "9.9.9".into() });
        let r = server.ranges.lock().unwrap().clone();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], None);
        assert!(r[1].unwrap() > 0, "second request resumed: {r:?}");
        assert_eq!(leftovers(&t.base()), vec!["web-runtime"]);
    }

    #[test]
    fn download_failure_is_a_network_error() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        let mut src = source(&server, &body);
        src.url = format!("http://127.0.0.1:{}/x", 1); // nothing listens on port 1
        let e = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap_err();
        assert!(matches!(&e, InstallError::Network(m) if !m.is_empty()), "{e}");
        assert!(e.to_string().starts_with("The download failed: "));
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Missing);
    }

    #[test]
    fn no_downloader_is_reported() {
        let t = Tmp::new();
        let mut src = Source::pinned();
        (src.downloaders, src.size, src.unpack_peak) = (vec![], 1000, 0);
        let e = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap_err();
        assert!(matches!(e, InstallError::NoDownloader), "{e}");
    }

    #[test]
    fn not_enough_disk_space_is_refused_up_front() {
        let t = Tmp::new();
        let mut src = Source::pinned();
        src.unpack_peak = u64::MAX / 2;
        let e = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap_err();
        if free_bytes(&t.0).is_some() {
            assert!(matches!(&e, InstallError::DiskFull { free: Some(_), .. }), "{e}");
            assert!(e.to_string().contains("not enough free disk space"));
        }
        assert_eq!(status_for(&t.base(), CEF_VERSION), Status::Missing);
    }

    #[test]
    fn states_and_recovery_from_an_interrupted_install() {
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let t = Tmp::new();
        let base = t.base();
        assert_eq!(status_for(&base, "9.9.9"), Status::Missing);
        // An interrupted install: staging folder with files but no marker, a stale .old folder.
        fs::create_dir_all(staging_dir(&base).join("locales")).unwrap();
        fs::write(staging_dir(&base).join("libcef.so"), b"half").unwrap();
        fs::create_dir_all(old_dir(&base)).unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::Partial);
        // A runtime folder with no marker (e.g. copied by hand) is not Ready either.
        fs::create_dir_all(runtime_dir_in(&base)).unwrap();
        fs::write(runtime_dir_in(&base).join("libcef.so"), b"x").unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::Partial);
        // A damaged marker is Partial, a marker of another version is WrongVersion.
        fs::write(runtime_dir_in(&base).join(MARKER), b"{not json").unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::Partial);
        fs::write(runtime_dir_in(&base).join(MARKER), br#"{"version":"1.2.3","stripped":true,"archive_sha256":""}"#).unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::WrongVersion { found: "1.2.3".into() });

        // The next install recovers: the wrong runtime is replaced, every leftover gone.
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        install_with(&base, &source(&server, &body), &|_| {}, &no_cancel()).unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::Ready { version: "9.9.9".into() });
        assert_eq!(leftovers(&base), vec!["web-runtime"]);
        assert_eq!(fs::read(runtime_dir_in(&base).join("resources.pak")).unwrap(), b"pak");

        // remove() deletes everything.
        fs::create_dir_all(staging_dir(&base)).unwrap();
        fs::write(part_path(&base), b"x").unwrap();
        remove_in(&base).unwrap();
        assert_eq!(status_for(&base, "9.9.9"), Status::Missing);
        assert_eq!(leftovers(&base), Vec::<String>::new());
        remove_in(&base).unwrap(); // nothing there: fine
    }

    #[cfg(unix)]
    #[test]
    fn strip_uses_the_first_working_tool_and_falls_back_to_unstripped() {
        use std::os::unix::fs::PermissionsExt;
        if !have("curl") {
            return eprintln!("skipped: no curl");
        }
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        let script = |dir: &Path, name: &str, text: &str| {
            let p = dir.join(name);
            fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p.to_string_lossy().into_owned()
        };
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        // A tool that works (writes a shorter ELF), after one that fails and one that is missing.
        let t = Tmp::new();
        let mut src = source(&server, &body);
        src.strip = Some("libcef.so".into());
        let fails = script(&t.0, "fails", "echo 'file format not recognized' >&2; exit 1");
        let works = script(&t.0, "works", "printf '\\177ELF' > \"$1\"");
        src.strip_tools = vec![("/nonexistent/strip".into(), args(&["{in}"])), (fails, args(&["{out}", "{in}"])), (works, args(&["{out}", "{in}"]))];
        let r = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap();
        assert!(r.stripped);
        assert_eq!(fs::read(runtime_dir_in(&t.base()).join("libcef.so")).unwrap(), b"\x7fELF");
        assert!(!runtime_dir_in(&t.base()).join("libcef.stripped").exists());
        assert!(read_marker(&runtime_dir_in(&t.base())).unwrap().stripped);

        // A tool that "succeeds" without producing an ELF, and one that makes it bigger, are not
        // trusted; with nothing left the unstripped library stays and the install still succeeds.
        let t = Tmp::new();
        let mut src = source(&server, &body);
        src.strip = Some("libcef.so".into());
        let junk = script(&t.0, "junk", "echo nonsense > \"$1\"");
        let bigger = script(&t.0, "bigger", "printf '\\177ELF%01000d' 0 > \"$1\"");
        src.strip_tools = vec![(junk, args(&["{out}"])), (bigger, args(&["{out}"]))];
        let r = install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap();
        assert!(!r.stripped);
        assert_eq!(fs::read(runtime_dir_in(&t.base()).join("libcef.so")).unwrap(), b"\x7fELF-fake-library-with-debug-info");
        assert!(!read_marker(&runtime_dir_in(&t.base())).unwrap().stripped);
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Ready { version: "9.9.9".into() });
    }

    #[test]
    fn wget_works_as_the_fallback_downloader() {
        if !have("wget") {
            return eprintln!("skipped: no wget");
        }
        let t = Tmp::new();
        let body = pack(&good_entries());
        let server = serve(body.clone(), 8192, 0, None);
        let mut src = source(&server, &body);
        src.downloaders = vec![Downloader::Wget];
        install_with(&t.base(), &src, &|_| {}, &no_cancel()).unwrap();
        assert_eq!(status_for(&t.base(), "9.9.9"), Status::Ready { version: "9.9.9".into() });
    }

    #[test]
    fn the_url_override_needs_the_dev_flag() {
        let url = Some("http://127.0.0.1:1/x.tar.bz2");
        for dev in [None, Some(""), Some("0"), Some("yes")] {
            let s = Source::with_dev_override(dev, url);
            assert_eq!(s.url, ARCHIVE_URL, "dev flag {dev:?} must not change the URL");
            assert!(!s.allow_http);
        }
        let s = Source::with_dev_override(Some("1"), url);
        assert_eq!((s.url.as_str(), s.allow_http), ("http://127.0.0.1:1/x.tar.bz2", true));
        assert_eq!((s.sha256.as_str(), s.size), (ARCHIVE_SHA256, ARCHIVE_SIZE)); // still the pinned checksum
        assert_eq!(Source::with_dev_override(Some("1"), None).url, ARCHIVE_URL);
    }

    #[test]
    fn ldd_output_is_parsed() {
        let out = "\tlinux-vdso.so.1 (0x00007ffc)\n\tlibnss3.so => not found\n\tlibc.so.6 => /usr/lib/libc.so.6 (0x1)\n\tlibatk-1.0.so.0 => not found\n\tlibnss3.so => not found\n";
        assert_eq!(parse_ldd_missing(out), vec!["libatk-1.0.so.0", "libnss3.so"]);
        assert!(parse_ldd_missing("\tstatically linked\n").is_empty());
        assert!(missing_system_libs(Path::new("/nonexistent")).is_empty());
    }

    /// The one real download, by hand: `FORZA_RUNTIME_E2E_DIR=<scratch app data> cargo test
    /// --release real_install -- --ignored --nocapture`. Prints times, peak disk use and sizes.
    #[test]
    #[ignore]
    fn real_install() {
        let base = PathBuf::from(std::env::var_os("FORZA_RUNTIME_E2E_DIR").expect("FORZA_RUNTIME_E2E_DIR"));
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sampler = {
            let (base, stop, peak) = (base.clone(), stop.clone(), peak.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    peak.fetch_max(dir_size(&base), Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(300));
                }
            })
        };
        let t0 = Instant::now();
        let last = RefCell::new((Phase::Downloading, t0));
        let report = |p: Progress| {
            let mut l = last.borrow_mut();
            if p.phase != l.0 {
                eprintln!("[{:>6.1?}] {:?} took {:.1?}", t0.elapsed(), l.0, l.1.elapsed());
                *l = (p.phase, Instant::now());
            }
        };
        // FORZA_RUNTIME_E2E_URL: the same pinned archive (so the same checksum) from a local server,
        // to try the unpack and strip path without the 340 MB download.
        let r = match std::env::var("FORZA_RUNTIME_E2E_URL") {
            Ok(url) => {
                let mut src = Source::pinned();
                (src.url, src.allow_http) = (url, true);
                install_with(&base, &src, &report, &AtomicBool::new(false))
            }
            Err(_) => install_in(&base, &report, &AtomicBool::new(false)),
        };
        stop.store(true, Ordering::Relaxed);
        sampler.join().unwrap();
        eprintln!("result: {r:?}\ntotal {:.1?}; peak disk use {} bytes; status {:?}", t0.elapsed(), peak.load(Ordering::Relaxed), status_in(&base));
        eprintln!("missing system libs: {:?}", missing_system_libs(&runtime_dir_in(&base)));
        r.unwrap();
    }
}
