//! A theme's own settings (plan step I15, D5 / D6 / D14): one JSON object per theme, saved apart
//! from the theme in `<app data>/theme-settings/<id>.json`, so reinstalling or updating a theme
//! keeps them, and never part of `config.json`, a profile or a preset. Theme-author docs:
//! `docs/themes/api.md` ("Settings"); design and message flow: `docs/features/themes.md`
//! ("Theme settings").
//!
//! One [`Settings`] per theme id and process is **the truth**: every [`super::host::Host`] of
//! that theme (the overlay page now, the settings page in the Overlay tab later) holds the same
//! `Arc` and subscribes to it, so a change made by any page reaches every page at once. A change
//! from outside the process (another app instance, a hand edit) is found by a poll of the file
//! once a second.
//!
//! * **Pages never touch the disk.** [`Settings::apply`] validates, merges and notifies; saving
//!   is done by this module's own thread, at most once per [`WRITE_EVERY`] with the newest value
//!   (a slider dragged at 60 Hz costs four writes a second) and once more when the last handle
//!   is dropped. The overlay thread never waits for the disk.
//! * **Atomic saves:** a temp file in the same folder, fsynced, then renamed over the real one.
//! * **User data is never silently thrown away:** a file that is not valid is read as `{}`, one
//!   log line says so, and before the first save over it the file is renamed to
//!   `<id>.json.broken-<time>`; the newest [`KEEP_BROKEN`] of those are kept, older ones deleted.
//!   A `.tmp-<pid>` left by a killed process is removed on the next load ([`remove_stale_temps`]).
//! * **Caps at the trust boundary** (the page is someone else's JavaScript): [`MAX_BYTES`],
//!   [`MAX_KEYS`], [`MAX_KEY_LEN`], [`MAX_DEPTH`]. Keys are plain strings and never become paths:
//!   the file name comes from the theme id alone (`manifest::check_id`).
//! * **Test mode** (`config::read_only`): the file is read and watched, never written; changes
//!   made by pages live in memory for the run. `--screenshot` uses no file at all
//!   ([`Settings::in_memory`]).

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use super::manifest;

/// The whole object, serialised without spaces. Equal to the size of one page call
/// (`forza.call` is capped at 256 KiB too), so one `set` can use it all but no more.
pub const MAX_BYTES: usize = 256 * 1024;
/// Top-level keys.
pub const MAX_KEYS: usize = 512;
/// One key, in bytes.
pub const MAX_KEY_LEN: usize = 128;
/// Nesting of arrays and objects inside one value (a value that is a plain number has depth 0).
pub const MAX_DEPTH: usize = 32;
/// The file is saved at most this often; the newest value always wins.
pub const WRITE_EVERY: Duration = Duration::from_millis(250);
/// How often the file is looked at for changes made from outside (one `stat`).
pub const POLL: Duration = Duration::from_secs(1);
/// A file bigger than this is not even read (the pretty-printed form of a full object is about
/// twice [`MAX_BYTES`]).
const MAX_FILE: u64 = 4 * MAX_BYTES as u64;

pub type Values = serde_json::Map<String, Value>;

// ---- paths ---------------------------------------------------------------------------------------

pub fn settings_dir_in(base: &Path) -> PathBuf {
    base.join("theme-settings")
}

/// `<base>/theme-settings/<id>.json`. The id is validated first (a-z, 0-9, `-`, `_`), so this can
/// not produce a path outside the folder whatever a caller passes.
pub fn settings_path_in(base: &Path, id: &str) -> Result<PathBuf, String> {
    manifest::check_id(id).map_err(|e| e.to_string())?;
    Ok(settings_dir_in(base).join(format!("{id}.json")))
}

// ---- validation (the trust boundary) -----------------------------------------------------------

fn check_key(k: &str) -> Result<(), String> {
    if k.is_empty() {
        return Err("a setting's name must not be empty".into());
    }
    if k.len() > MAX_KEY_LEN {
        return Err(format!("the setting name \"{}...\" is longer than {MAX_KEY_LEN} bytes", k.chars().take(20).collect::<String>()));
    }
    if k.chars().any(char::is_control) {
        return Err("a setting's name must not contain control characters".into());
    }
    if k == "__proto__" {
        return Err("\"__proto__\" is not allowed as a setting's name".into());
    }
    Ok(())
}

/// Nesting of arrays and objects in `v`, counting at most up to `limit + 1` (the walk stops there).
fn too_deep(v: &Value, limit: usize) -> bool {
    fn go(v: &Value, depth: usize, limit: usize) -> bool {
        match v {
            Value::Array(a) => depth >= limit || a.iter().any(|x| go(x, depth + 1, limit)),
            Value::Object(o) => depth >= limit || o.values().any(|x| go(x, depth + 1, limit)),
            _ => false,
        }
    }
    go(v, 0, limit)
}

/// Check a whole settings object against every cap.
pub fn validate(values: &Values) -> Result<(), String> {
    if values.len() > MAX_KEYS {
        return Err(format!("too many settings: {} (at most {MAX_KEYS})", values.len()));
    }
    for (k, v) in values {
        check_key(k)?;
        if too_deep(v, MAX_DEPTH) {
            return Err(format!("the value of \"{k}\" is nested deeper than {MAX_DEPTH} levels"));
        }
    }
    let size = serde_json::to_vec(values).map(|b| b.len()).unwrap_or(usize::MAX);
    if size > MAX_BYTES {
        return Err(format!("the settings would be {} KiB, more than the limit of {} KiB", size.div_ceil(1024), MAX_BYTES / 1024));
    }
    Ok(())
}

// ---- the calls a page makes ----------------------------------------------------------------------

/// A change a page asked for, parsed and shape-checked (the caps are checked by [`Settings::apply`]).
#[derive(Debug, PartialEq)]
pub enum Op {
    Set(Values),
    Remove(Vec<String>),
    Reset,
}

/// Parse the payload of `settings.set` / `settings.remove` / `settings.reset`. `None` = not a
/// settings call at all. The members are checked strictly (an unknown one is an error, so a typo
/// shows up instead of doing nothing).
pub fn parse_call(name: &str, payload: &Value) -> Option<Result<Op, String>> {
    fn members<'a>(name: &str, payload: &'a Value, allowed: &[&str]) -> Result<&'a serde_json::Map<String, Value>, String> {
        let o = payload.as_object().ok_or_else(|| format!("{name}: the payload must be an object"))?;
        if let Some(k) = o.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(format!("{name}: unknown member \"{k}\" (allowed: {})", allowed.join(", ")));
        }
        Ok(o)
    }
    Some(match name {
        "settings.set" => members(name, payload, &["values"]).and_then(|o| match o.get("values") {
            Some(Value::Object(v)) => Ok(Op::Set(v.clone())),
            _ => Err("settings.set: \"values\" must be an object of name: value".to_string()),
        }),
        "settings.remove" => members(name, payload, &["keys"]).and_then(|o| match o.get("keys") {
            Some(Value::Array(a)) if a.len() <= MAX_KEYS && a.iter().all(Value::is_string) => Ok(Op::Remove(a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())),
            _ => Err(format!("settings.remove: \"keys\" must be a list of at most {MAX_KEYS} names (strings)")),
        }),
        "settings.reset" => match payload {
            Value::Null => Ok(Op::Reset),
            Value::Object(o) if o.is_empty() => Ok(Op::Reset),
            _ => Err("settings.reset: takes no payload".to_string()),
        },
        _ => return None,
    })
}

// ---- reading and writing the file -----------------------------------------------------------------

/// What a file looked like when we last read or wrote it (a change shows as a difference).
type Seen = Option<(Option<SystemTime>, u64)>;

fn stat(path: &Path) -> Seen {
    std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()))
}

/// Parse and validate the text of a settings file.
pub fn parse_file_text(text: &str) -> Result<Values, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(o)) => validate(&o).map(|()| o),
        Ok(_) => Err("the top level must be an object".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Read the settings file at `path`: `Ok(None)` = there is none, `Err` = it cannot be used.
pub fn read_file(path: &Path) -> Result<Option<Values>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if meta.len() > MAX_FILE {
        return Err(format!("the file is {} KiB, more than the limit", meta.len() / 1024));
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse_file_text(&text).map(Some)
}

/// Write `values` to `path`: a temp file in the same folder, fsynced, renamed over the target.
fn write_atomic(path: &Path, values: &Values) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        let mut text = serde_json::to_vec_pretty(values).map_err(std::io::Error::other)?;
        text.push(b'\n');
        f.write_all(&text)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Rename a file we could not use out of the way: `<name>.broken-<unix seconds>` (a counter is
/// added when that name is taken). Returns where it went.
fn keep_aside(path: &Path) -> std::io::Result<PathBuf> {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    for n in 0..1000u32 {
        let mut name = path.as_os_str().to_owned();
        name.push(if n == 0 { format!(".broken-{secs}") } else { format!(".broken-{secs}-{n}") });
        let to = PathBuf::from(name);
        if !to.exists() {
            std::fs::rename(path, &to)?;
            prune_broken(path);
            return Ok(to);
        }
    }
    Err(std::io::Error::other("no free name for the broken file"))
}

/// How many `<id>.json.broken-*` files are kept per theme: the newest ones. *Why a few and not
/// none or all:* the person may want to get their values back from the last one; a theme whose
/// file is broken again and again (a hand edit gone wrong, a bad sync) must not fill the folder.
pub const KEEP_BROKEN: usize = 3;

/// A temp file ([`write_atomic`]) older than this is stale whatever process wrote it: one save
/// takes milliseconds.
const STALE_TMP: Duration = Duration::from_secs(60);

/// `(unix seconds, counter)` out of `<file>.broken-<secs>[-<n>]`, or `None` for another name.
fn broken_stamp(name: &str, file: &str) -> Option<(u64, u32)> {
    let rest = name.strip_prefix(file)?.strip_prefix(".broken-")?;
    let (secs, n) = match rest.split_once('-') {
        Some((secs, n)) => (secs, n.parse().ok()?),
        None => (rest, 0),
    };
    Some((secs.parse().ok()?, n))
}

/// Delete all but the newest [`KEEP_BROKEN`] `.broken-*` files of the settings file `path`.
fn prune_broken(path: &Path) {
    let (Some(dir), Some(file)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return };
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut aside: Vec<((u64, u32), PathBuf)> = rd.flatten().filter_map(|e| Some((broken_stamp(e.file_name().to_str()?, file)?, e.path()))).collect();
    aside.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in aside.into_iter().skip(KEEP_BROKEN) {
        let _ = std::fs::remove_file(old);
    }
}

fn pid_alive(pid: u32) -> bool {
    // Never `kill(0 | -1, 0)`: that names a whole group of processes.
    #[cfg(target_os = "linux")]
    return pid != 0 && pid <= i32::MAX as u32 && super::host::pid_alive(pid as i32);
    // Elsewhere there is no way to ask (and no HTML themes): only the age rule removes a temp file.
    #[cfg(not(target_os = "linux"))]
    return {
        let _ = pid;
        true
    };
}

/// Remove `<file>.tmp-<pid>` leftovers of the settings file `path` (a process killed between the
/// write and the rename). Removed: one whose process is gone, or one older than [`STALE_TMP`].
/// *Never* one a live process may still be writing: this process's own and a live other's are
/// kept while younger than a minute.
fn remove_stale_temps(path: &Path) {
    let (Some(dir), Some(file)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return };
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let prefix = format!("{file}.tmp-");
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.strip_prefix(&prefix)).and_then(|p| p.parse::<u32>().ok()) else { continue };
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= STALE_TMP);
        if old || (pid != std::process::id() && !pid_alive(pid)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---- the shared handle -----------------------------------------------------------------------------

/// The settings at one moment: what a page is told.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Counts up with every change this process makes or notices (the first state is 1). Pushes
    /// and call replies carry it, so a page can tell when it has seen its own change.
    pub rev: u64,
    pub values: Arc<Values>,
}

impl Snapshot {
    /// The `settings` line for the helper's stdin: `{"t":"settings","rev":N,"s":{...}}`.
    pub fn line(&self) -> String {
        format!("{{\"t\":\"settings\",\"rev\":{},\"s\":{}}}", self.rev, serde_json::to_string(&*self.values).unwrap_or_else(|_| "{}".into()))
    }
}

/// What a successful [`Settings::apply`] says.
#[derive(Debug, PartialEq)]
pub struct Applied {
    pub rev: u64,
    /// The names whose value actually changed (empty = the call changed nothing).
    pub changed: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Read, watch and save `<app data>/theme-settings/<id>.json`.
    Disk,
    /// Test mode: read and watch the file, never write it.
    ReadOnly,
    /// No file at all (`--screenshot`, tests).
    Memory,
}

struct Inner {
    values: Arc<Values>,
    rev: u64,
    /// Names changed here and not yet saved: a change from outside never overwrites them.
    pending: BTreeSet<String>,
    dirty: bool,
    /// The file as last read or written by us.
    seen: Seen,
    /// The file holds something we could not use; it is moved aside before the first save.
    broken: bool,
    last_write: Option<Instant>,
    last_poll: Instant,
}

/// A subscriber: called with the newest [`Snapshot`] after every change, on whichever thread made
/// it. It must be quick and must not block (a host just stores the snapshot for its writer thread).
pub type Callback = Arc<dyn Fn(&Snapshot) + Send + Sync>;

/// Wakes the saving thread. Separate from [`Settings`] so the thread holds no strong reference
/// while it waits (the last handle must be able to go away).
#[derive(Default)]
struct Wake {
    m: Mutex<bool>,
    cv: Condvar,
}

impl Wake {
    fn wake(&self) {
        if let Ok(mut g) = self.m.lock() {
            *g = true;
        }
        self.cv.notify_one();
    }

    fn wait(&self, timeout: Duration) {
        if let Ok(mut g) = self.m.lock() {
            if !*g {
                g = self.cv.wait_timeout(g, timeout).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
            }
            *g = false;
        }
    }
}

/// One theme's settings in this process. Get it with [`Settings::shared`]; every page of the
/// theme uses the same one.
pub struct Settings {
    id: String,
    mode: Mode,
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
    /// Held while a save runs (the thread, a drop and [`flush_all`] must not write at once).
    io: Mutex<()>,
    subs: Mutex<Vec<(u64, Callback)>>,
    next_sub: AtomicU64,
    wake: Arc<Wake>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Settings({}, {:?})", self.id, self.mode)
    }
}

type Registry = Mutex<Vec<(String, Weak<Settings>)>>;

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Vec::new()))
}

/// `--settings FILE` of the command line: the settings of the theme under test come from this
/// file instead of the app data folder (and are never written back).
static CLI_FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn set_cli_file(path: PathBuf) {
    let _ = CLI_FILE.set(path);
}

pub fn cli_file() -> Option<&'static Path> {
    CLI_FILE.get().map(PathBuf::as_path)
}

impl Settings {
    /// The settings of theme `id` in this process, shared by every page and helper of the theme
    /// (the same `Arc` for as long as any of them lives). Where they come from follows the run:
    /// the app data folder normally, the same folder read-only in test mode, `--settings FILE`
    /// read-only when given.
    pub fn shared(id: &str) -> Result<Arc<Settings>, String> {
        match cli_file() {
            Some(p) => Self::shared_with(id, Mode::ReadOnly, Some(p.to_path_buf())),
            None => Self::shared_in(&crate::config::app_data_dir(), id, crate::config::read_only()),
        }
    }

    pub fn shared_in(base: &Path, id: &str, read_only: bool) -> Result<Arc<Settings>, String> {
        let path = settings_path_in(base, id)?;
        Self::shared_with(id, if read_only { Mode::ReadOnly } else { Mode::Disk }, Some(path))
    }

    fn shared_with(id: &str, mode: Mode, path: Option<PathBuf>) -> Result<Arc<Settings>, String> {
        manifest::check_id(id).map_err(|e| e.to_string())?;
        let mut reg = registry().lock().map_err(|_| "settings registry poisoned".to_string())?;
        reg.retain(|(_, w)| w.strong_count() > 0);
        if let Some(s) = reg.iter().find(|(i, _)| i == id).and_then(|(_, w)| w.upgrade()) {
            return Ok(s);
        }
        let s = Self::open(id, mode, path);
        reg.push((id.to_owned(), Arc::downgrade(&s)));
        Ok(s)
    }

    /// Settings that live in memory only, starting as `initial` (not shared, no file, no thread).
    pub fn in_memory(id: &str, initial: Values) -> Arc<Settings> {
        let values = if validate(&initial).is_ok() { initial } else { Values::new() };
        Self::build(id, Mode::Memory, None, values, None, false)
    }

    fn open(id: &str, mode: Mode, path: Option<PathBuf>) -> Arc<Settings> {
        if let (Mode::Disk, Some(p)) = (mode, path.as_deref()) {
            remove_stale_temps(p); // test mode (read-only) never writes, and so never deletes
        }
        let (values, seen, broken) = match path.as_deref().map(|p| (p, read_file(p))) {
            Some((p, Ok(Some(v)))) => (v, stat(p), false),
            Some((_, Ok(None))) | None => (Values::new(), None, false),
            Some((p, Err(e))) => {
                eprintln!("theme \"{id}\": the settings file {} cannot be used ({e}); using empty settings{}", p.display(), if mode == Mode::Disk { ", the file is kept aside before the next save" } else { "" });
                (Values::new(), stat(p), true)
            }
        };
        let s = Self::build(id, mode, path, values, seen, broken);
        if mode != Mode::Memory {
            let (weak, wake) = (Arc::downgrade(&s), s.wake.clone());
            let spawned = std::thread::Builder::new().name(format!("settings-{id}")).spawn(move || worker(weak, wake));
            if let Err(e) = spawned {
                eprintln!("theme \"{id}\": the settings thread did not start ({e}); changes are not saved or watched");
            }
        }
        s
    }

    fn build(id: &str, mode: Mode, path: Option<PathBuf>, values: Values, seen: Seen, broken: bool) -> Arc<Settings> {
        Arc::new(Settings {
            id: id.to_owned(),
            mode,
            path,
            inner: Mutex::new(Inner { values: Arc::new(values), rev: 1, pending: BTreeSet::new(), dirty: false, seen, broken, last_write: None, last_poll: Instant::now() }),
            io: Mutex::new(()),
            subs: Mutex::new(Vec::new()),
            next_sub: AtomicU64::new(1),
            wake: Arc::new(Wake::default()),
        })
    }

    /// The theme these settings belong to.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The settings file, if there is one (not for [`Settings::in_memory`]).
    #[allow(dead_code)] // for the Theme page (I16): "show in folder"
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Snapshot { rev: g.rev, values: g.values.clone() }
    }

    /// Be told about every change from now on; `f` is also called once at once with the current
    /// state. Dropping the returned guard unsubscribes.
    pub fn subscribe(self: &Arc<Self>, f: Callback) -> Subscription {
        let n = self.next_sub.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut subs) = self.subs.lock() {
            subs.push((n, f.clone()));
        }
        f(&self.snapshot());
        Subscription { settings: Arc::downgrade(self), n }
    }

    fn notify(&self, snap: &Snapshot) {
        let subs: Vec<Callback> = self.subs.lock().map(|s| s.iter().map(|(_, f)| f.clone()).collect()).unwrap_or_default();
        for f in subs {
            f(snap);
        }
    }

    /// Apply a page's change: validate against every cap, merge, remember to save, tell every
    /// subscriber. Does no disk I/O. `Err` is the text for the theme author; nothing changed.
    pub fn apply(&self, op: Op) -> Result<Applied, String> {
        let (applied, snap) = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut next = (*g.values).clone();
            let mut changed: Vec<String> = Vec::new();
            match op {
                Op::Set(vals) => {
                    for (k, v) in vals {
                        check_key(&k)?;
                        if next.get(&k) != Some(&v) {
                            changed.push(k.clone());
                            next.insert(k, v);
                        }
                    }
                }
                Op::Remove(keys) => {
                    for k in keys {
                        if next.remove(&k).is_some() {
                            changed.push(k);
                        }
                    }
                }
                Op::Reset => {
                    changed.extend(next.keys().cloned());
                    next.clear();
                }
            }
            if changed.is_empty() {
                return Ok(Applied { rev: g.rev, changed });
            }
            validate(&next)?;
            g.values = Arc::new(next);
            g.rev += 1;
            if self.mode == Mode::Disk {
                g.pending.extend(changed.iter().cloned());
                g.dirty = true;
            }
            (Applied { rev: g.rev, changed }, Snapshot { rev: g.rev, values: g.values.clone() })
        };
        self.notify(&snap);
        if self.mode == Mode::Disk {
            self.wake.wake();
        }
        Ok(applied)
    }

    /// Take over what the file now says (it was changed from outside): names changed here and not
    /// yet saved keep our value, everything else follows the file. Tells the subscribers when the
    /// result differs.
    fn adopt(&self, file: Result<Option<Values>, String>, seen: Seen) {
        let snap = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.seen = seen;
            let ext = match file {
                Ok(v) => {
                    g.broken = false;
                    v.unwrap_or_default()
                }
                Err(e) => {
                    // A half-written edit, most likely: keep what we have and look again at the next change.
                    eprintln!("theme \"{}\": the settings file was changed but cannot be used ({e}); keeping the settings as they are{}", self.id, if self.mode == Mode::Disk { ", the file is kept aside before the next save" } else { "" });
                    g.broken = true;
                    return;
                }
            };
            let mut next = ext;
            for k in &g.pending {
                match g.values.get(k) {
                    Some(v) => {
                        next.insert(k.clone(), v.clone());
                    }
                    None => {
                        next.remove(k);
                    }
                }
            }
            if next == *g.values {
                return;
            }
            g.values = Arc::new(next);
            g.rev += 1;
            Snapshot { rev: g.rev, values: g.values.clone() }
        };
        self.notify(&snap);
    }

    /// Look at the file once: has somebody else changed it?
    fn poll(&self) {
        let Some(path) = &self.path else { return };
        let now = stat(path);
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.last_poll = Instant::now();
            if g.seen == now {
                return;
            }
        }
        self.adopt(read_file(path), now);
    }

    /// Save now if there is something unsaved (the thread does this on its own; a drop and
    /// [`flush_all`] call it so the last value is not lost).
    pub fn flush(&self) {
        let (Mode::Disk, Some(path)) = (self.mode, &self.path) else { return };
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        if !self.inner.lock().map(|g| g.dirty).unwrap_or(false) {
            return;
        }
        // Somebody else wrote the file since we looked: take that in first, so a save does not
        // wipe their change (read, merge, write is as close to atomic as two processes get).
        let now = stat(path);
        let changed_outside = self.inner.lock().map(|g| g.seen != now).unwrap_or(false);
        if changed_outside {
            self.adopt(read_file(path), now);
        }
        let (values, pending, broken) = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !g.dirty {
                return;
            }
            g.dirty = false;
            (g.values.clone(), std::mem::take(&mut g.pending), g.broken)
        };
        let result = (|| {
            if broken && path.exists() {
                let to = keep_aside(path)?;
                eprintln!("theme \"{}\": the unusable settings file was kept as {}", self.id, to.display());
            }
            write_atomic(path, &values)
        })();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.last_write = Some(Instant::now());
        match result {
            Ok(()) => {
                g.seen = stat(path);
                g.broken = false;
            }
            Err(e) => {
                eprintln!("theme \"{}\": cannot save the settings to {}: {e} (will try again)", self.id, path.display());
                g.dirty = true;
                g.pending.extend(pending);
            }
        }
    }

    /// How long the saving thread may sleep.
    fn next_due(&self) -> Duration {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let poll = POLL.saturating_sub(g.last_poll.elapsed());
        if g.dirty {
            let write = g.last_write.map_or(Duration::ZERO, |t| WRITE_EVERY.saturating_sub(t.elapsed()));
            poll.min(write)
        } else {
            poll
        }
    }

    /// One round of the saving thread's work: save if due, look at the file if due.
    fn tick(&self) {
        let (save, look) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.dirty && g.last_write.is_none_or(|t| t.elapsed() >= WRITE_EVERY), g.last_poll.elapsed() >= POLL)
        };
        if save {
            self.flush();
        }
        if look {
            self.poll();
        }
    }
}

impl Drop for Settings {
    /// The last page of the theme is gone: save what is unsaved, and let the thread end.
    fn drop(&mut self) {
        self.flush();
        self.wake.wake();
    }
}

/// The saving thread: sleeps until the next save or poll is due (or it is woken by a change).
/// It holds the settings only weakly, so the thread ends by itself after the last handle.
fn worker(weak: Weak<Settings>, wake: Arc<Wake>) {
    loop {
        let Some(s) = weak.upgrade() else { return };
        s.tick();
        let wait = s.next_due();
        drop(s);
        wake.wait(wait);
    }
}

/// Save every theme's unsaved settings now. Call when the app is going away (the saving thread
/// does it within [`WRITE_EVERY`] anyway, and the last handle's drop does too).
pub fn flush_all() {
    let all: Vec<Arc<Settings>> = registry().lock().map(|r| r.iter().filter_map(|(_, w)| w.upgrade()).collect()).unwrap_or_default();
    for s in all {
        s.flush();
    }
}

/// Guard of a [`Settings::subscribe`]; dropping it stops the calls.
pub struct Subscription {
    settings: Weak<Settings>,
    n: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(s) = self.settings.upgrade() {
            if let Ok(mut subs) = s.subs.lock() {
                subs.retain(|(n, _)| *n != self.n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A temp folder under `TMPDIR` (never /tmp), removed afterwards.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            static N: AtomicU64 = AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!("forza-settings-test-{}-{tag}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn file(&self, id: &str) -> PathBuf {
            settings_path_in(&self.0, id).unwrap()
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn vals(v: Value) -> Values {
        v.as_object().unwrap().clone()
    }

    fn set(s: &Settings, v: Value) -> Result<Applied, String> {
        s.apply(Op::Set(vals(v)))
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_path_comes_from_a_validated_id_alone() {
        let base = Path::new("/data");
        assert_eq!(settings_path_in(base, "my-theme_2").unwrap(), Path::new("/data/theme-settings/my-theme_2.json"));
        let long = "a".repeat(65);
        for bad in ["", "../x", "a/b", "A", "a.b", "..", "a\\b", "x\0y", long.as_str()] {
            assert!(settings_path_in(base, bad).is_err(), "{bad:?}");
        }
        assert!(Settings::shared_in(base, "../../etc/passwd", true).is_err());
    }

    #[test]
    fn a_missing_file_is_empty_and_a_set_round_trips_through_the_file() {
        let t = Tmp::new("roundtrip");
        let s = Settings::shared_in(&t.0, "rt", false).unwrap();
        assert_eq!(s.snapshot().values.len(), 0);
        assert!(!t.file("rt").exists(), "reading creates nothing");
        let a = set(&s, json!({"accent": "#ff0000", "n": 3, "nested": {"a": [1, 2, {"b": null}]}})).unwrap();
        assert_eq!((a.rev, a.changed.len()), (2, 3));
        s.flush();
        let on_disk = read_file(&t.file("rt")).unwrap().unwrap();
        assert_eq!(on_disk, *s.snapshot().values);
        assert_eq!(on_disk["nested"]["a"][2]["b"], Value::Null);
        // a second handle after the first is gone reads it back
        drop(s);
        let s2 = Settings::shared_in(&t.0, "rt", false).unwrap();
        assert_eq!(s2.snapshot().values["accent"], "#ff0000");
        // no temp file is left behind
        let names: Vec<_> = std::fs::read_dir(settings_dir_in(&t.0)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names, ["rt.json"]);
    }

    #[test]
    fn set_remove_reset_report_what_changed() {
        let s = Settings::in_memory("x", Values::new());
        assert_eq!(set(&s, json!({"a": 1, "b": 2})).unwrap().changed, ["a", "b"]);
        let same = set(&s, json!({"a": 1})).unwrap();
        assert_eq!((same.changed.len(), same.rev), (0, 2), "an equal value is no change and costs no revision");
        assert_eq!(s.apply(Op::Remove(vec!["a".into(), "nope".into()])).unwrap().changed, ["a"]);
        assert_eq!(s.snapshot().values.len(), 1);
        assert_eq!(s.apply(Op::Reset).unwrap().changed, ["b"]);
        assert_eq!(s.snapshot().values.len(), 0);
        assert_eq!(s.apply(Op::Reset).unwrap().changed.len(), 0);
    }

    #[test]
    fn the_caps_refuse_and_change_nothing() {
        let s = Settings::in_memory("x", Values::new());
        set(&s, json!({"keep": 1})).unwrap();
        let rev = s.snapshot().rev;
        // size: one value over the cap
        let e = set(&s, json!({"big": "x".repeat(MAX_BYTES)})).unwrap_err();
        assert!(e.contains("more than the limit"), "{e}");
        // size: many small ones that add up (each call is small, the total is not)
        let chunk = "y".repeat(60_000);
        let mut refused = None;
        for i in 0..10 {
            if let Err(e) = set(&s, json!({format!("c{i}"): chunk.clone()})) {
                refused = Some(e);
                break;
            }
        }
        assert!(refused.unwrap().contains("KiB"), "the sum of many sets is capped too");
        assert!(serde_json::to_vec(&*s.snapshot().values).unwrap().len() <= MAX_BYTES);
        // key count
        let many: Values = (0..MAX_KEYS + 1).map(|i| (format!("k{i}"), json!(1))).collect();
        assert!(Settings::in_memory("y", Values::new()).apply(Op::Set(many)).unwrap_err().contains("too many settings"));
        // key rules
        let long_key = "k".repeat(MAX_KEY_LEN + 1);
        for (k, why) in [("", "empty"), ("__proto__", "__proto__"), ("a\nb", "control"), (long_key.as_str(), "longer")] {
            let mut one = Values::new();
            one.insert(k.to_string(), json!(1));
            let e = s.apply(Op::Set(one)).unwrap_err();
            assert!(e.contains(why), "{k:?}: {e}");
        }
        // nesting
        let deep = |n: usize| (0..n).fold(json!(1), |v, _| json!([v]));
        assert!(set(&s, json!({"d": deep(MAX_DEPTH)})).is_ok());
        assert!(set(&s, json!({"d": deep(MAX_DEPTH + 1)})).unwrap_err().contains("deeper"));
        assert!(s.snapshot().rev > rev && s.snapshot().values.contains_key("keep"));
    }

    #[test]
    fn keys_are_data_and_never_become_paths() {
        let t = Tmp::new("keys");
        let s = Settings::shared_in(&t.0, "k", false).unwrap();
        set(&s, json!({"../../etc/passwd": 1, "a/b": 2, "C:\\x": 3, "constructor": 4, "toString": 5, "ünï": 6})).unwrap();
        s.flush();
        let names: Vec<_> = std::fs::read_dir(settings_dir_in(&t.0)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert_eq!(names, ["k.json"]);
        assert!(!t.0.parent().unwrap().join("etc").exists());
        assert_eq!(read_file(&t.file("k")).unwrap().unwrap().len(), 6);
    }

    #[test]
    fn calls_are_parsed_strictly() {
        let ok = |n: &str, p: Value| parse_call(n, &p).unwrap().unwrap();
        assert_eq!(ok("settings.set", json!({"values": {"a": 1}})), Op::Set(vals(json!({"a": 1}))));
        assert_eq!(ok("settings.remove", json!({"keys": ["a", "b"]})), Op::Remove(vec!["a".into(), "b".into()]));
        assert_eq!(ok("settings.reset", Value::Null), Op::Reset);
        assert_eq!(ok("settings.reset", json!({})), Op::Reset);
        let bad = |n: &str, p: Value| parse_call(n, &p).unwrap().unwrap_err();
        assert!(bad("settings.set", json!({"values": [1]})).contains("object"));
        assert!(bad("settings.set", json!({"values": {}, "theme": "other"})).contains("unknown member \"theme\""));
        assert!(bad("settings.set", json!("x")).contains("payload must be an object"));
        assert!(bad("settings.remove", json!({"keys": [1]})).contains("list"));
        assert!(bad("settings.remove", json!({"keys": "a"})).contains("list"));
        assert!(bad("settings.reset", json!({"x": 1})).contains("no payload"));
        assert!(parse_call("minimap.set", &Value::Null).is_none());
        assert!(parse_call("settings.get", &Value::Null).is_none());
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn only_the_newest_broken_files_are_kept() {
        let t = Tmp::new("prune");
        let dir = settings_dir_in(&t.0);
        std::fs::create_dir_all(&dir).unwrap();
        // Set aside earlier (one with a counter), one of another theme, two that are not ours.
        for n in ["a.json.broken-100", "a.json.broken-200", "a.json.broken-300", "a.json.broken-300-1", "a.json.broken-400", "a.json.broken-5", "b.json.broken-1", "a.json.broken-x", "a.json"] {
            std::fs::write(dir.join(n), "{").unwrap();
        }
        prune_broken(&t.file("a"));
        assert_eq!(names(&dir), ["a.json", "a.json.broken-300", "a.json.broken-300-1", "a.json.broken-400", "a.json.broken-x", "b.json.broken-1"]);
    }

    #[test]
    fn keeping_a_file_aside_prunes_and_keeps_the_new_one() {
        let t = Tmp::new("prune2");
        let dir = settings_dir_in(&t.0);
        std::fs::create_dir_all(&dir).unwrap();
        let path = t.file("a");
        for n in 1..=5 {
            std::fs::write(dir.join(format!("a.json.broken-{n}")), "{").unwrap();
        }
        std::fs::write(&path, "{").unwrap();
        let to = keep_aside(&path).unwrap();
        let broken: Vec<String> = names(&dir).into_iter().filter(|n| n.contains(".broken-")).collect();
        assert_eq!(broken.len(), KEEP_BROKEN, "{broken:?}");
        assert!(to.exists(), "the newest (this one) stays");
        assert!(!dir.join("a.json.broken-1").exists() && !dir.join("a.json.broken-2").exists() && !dir.join("a.json.broken-3").exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stale_temp_files_are_removed_on_load_and_live_ones_are_not() {
        let t = Tmp::new("tmpfiles");
        let dir = settings_dir_in(&t.0);
        std::fs::create_dir_all(&dir).unwrap();
        let (own, parent) = (std::process::id(), std::os::unix::process::parent_id());
        let mk = |name: String, age_secs: u64| {
            let p = dir.join(name);
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(age_secs)).unwrap();
            p
        };
        let dead_young = mk("a.json.tmp-2000000000".into(), 0); // above any pid_max: nobody
        let own_young = mk(format!("a.json.tmp-{own}"), 0);
        let live_young = mk(format!("a.json.tmp-{parent}"), 0); // another live process
        let live_old = mk(format!("a.json.tmp-{parent}-x"), 3600); // not a name of ours: untouched
        let own_old = mk("b.json.tmp-1".into(), 3600); // another theme's: not looked at
        let stale = mk("a.json.tmp-1".into(), 3600); // pid 1 is alive, but the file is old
        let keep = mk("a.json".into(), 3600);
        let _s = Settings::shared_in(&t.0, "a", false).unwrap(); // a load, as the disk mode does
        assert!(!dead_young.exists(), "a process that is gone cannot finish its write");
        assert!(!stale.exists(), "older than a minute is stale");
        assert!(own_young.exists() && live_young.exists(), "a live writer's young temp stays");
        assert!(live_old.exists() && own_old.exists() && keep.exists(), "only this theme's .tmp-<pid> files are looked at");
    }

    #[test]
    fn a_broken_file_is_read_as_empty_and_kept_aside_before_the_next_save() {
        let t = Tmp::new("broken");
        std::fs::create_dir_all(settings_dir_in(&t.0)).unwrap();
        let contents = ["{not json".to_string(), "[1,2]".to_string(), r#"{"__proto__": 1}"#.to_string()];
        for (i, content) in contents.iter().enumerate() {
            let id = format!("b{i}");
            std::fs::write(t.file(&id), content).unwrap();
            let s = Settings::shared_in(&t.0, &id, false).unwrap();
            assert_eq!(s.snapshot().values.len(), 0, "{content}");
            assert_eq!(std::fs::read_to_string(t.file(&id)).unwrap(), *content, "reading never touches it");
            set(&s, json!({"fresh": true})).unwrap();
            s.flush();
            let aside: Vec<_> = std::fs::read_dir(settings_dir_in(&t.0)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.starts_with(&format!("{id}.json.broken-"))).collect();
            assert_eq!(aside.len(), 1, "{content}: {aside:?}");
            assert_eq!(std::fs::read_to_string(settings_dir_in(&t.0).join(&aside[0])).unwrap(), *content);
            assert_eq!(read_file(&t.file(&id)).unwrap().unwrap()["fresh"], true);
        }
    }

    #[test]
    fn a_file_over_the_caps_is_broken_too() {
        let t = Tmp::new("caps");
        std::fs::create_dir_all(settings_dir_in(&t.0)).unwrap();
        let big: Values = (0..MAX_KEYS + 5).map(|i| (format!("k{i}"), json!(i))).collect();
        std::fs::write(t.file("c"), serde_json::to_string(&big).unwrap()).unwrap();
        assert!(read_file(&t.file("c")).unwrap_err().contains("too many"));
        std::fs::write(t.file("c"), vec![b' '; MAX_FILE as usize + 1]).unwrap();
        assert!(read_file(&t.file("c")).unwrap_err().contains("more than the limit"));
    }

    #[test]
    fn read_only_mode_reads_but_writes_nothing() {
        let t = Tmp::new("ro");
        std::fs::create_dir_all(settings_dir_in(&t.0)).unwrap();
        std::fs::write(t.file("ro"), r#"{"preset": 1}"#).unwrap();
        let before = std::fs::read(t.file("ro")).unwrap();
        let s = Settings::shared_in(&t.0, "ro", true).unwrap();
        assert_eq!(s.snapshot().values["preset"], 1, "the file is read");
        set(&s, json!({"live": 2, "preset": 5})).unwrap();
        s.flush();
        flush_all();
        std::thread::sleep(WRITE_EVERY * 3);
        assert_eq!(std::fs::read(t.file("ro")).unwrap(), before, "the file is untouched");
        assert_eq!(s.snapshot().values["live"], 2, "the change lives in memory");
        // nothing else appeared either (no temp file, no folder)
        assert_eq!(std::fs::read_dir(settings_dir_in(&t.0)).unwrap().count(), 1);
        // no file at all: none is created
        let s2 = Settings::shared_in(&t.0, "none", true).unwrap();
        set(&s2, json!({"a": 1})).unwrap();
        s2.flush();
        drop(s2);
        assert!(!t.file("none").exists());
        // and a broken file is not moved aside in this mode
        std::fs::write(t.file("rb"), "{").unwrap();
        let s3 = Settings::shared_in(&t.0, "rb", true).unwrap();
        set(&s3, json!({"a": 1})).unwrap();
        s3.flush();
        assert_eq!(std::fs::read_to_string(t.file("rb")).unwrap(), "{");
    }

    #[test]
    fn saves_are_coalesced_and_the_last_value_survives_the_drop() {
        let t = Tmp::new("coalesce");
        let s = Settings::shared_in(&t.0, "co", false).unwrap();
        let start = Instant::now();
        let mut n = 0u64;
        while start.elapsed() < Duration::from_millis(1200) {
            n += 1;
            set(&s, json!({"slider": n})).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        // ~1000 sets in 1.2 s; the file holds some recent value already (written while we ran) ...
        let mid = read_file(&t.file("co")).unwrap().expect("a save happened while the changes kept coming");
        assert!(mid["slider"].as_u64().unwrap() > 0);
        // ... and dropping the last handle saves the very last one
        let last = s.snapshot().values["slider"].as_u64().unwrap();
        assert_eq!(last, n);
        drop(s);
        assert_eq!(read_file(&t.file("co")).unwrap().unwrap()["slider"].as_u64().unwrap(), n);
    }

    #[test]
    fn an_edit_from_outside_reaches_subscribers_within_the_poll_and_keeps_unsaved_names() {
        let t = Tmp::new("watch");
        let s = Settings::shared_in(&t.0, "w", false).unwrap();
        let seen: Arc<Mutex<Vec<Snapshot>>> = Arc::default();
        let sink = seen.clone();
        let _sub = s.subscribe(Arc::new(move |snap| sink.lock().unwrap().push(snap.clone())));
        assert_eq!(seen.lock().unwrap().len(), 1, "a subscription starts with the current state");
        // a hand edit (not atomic, like an editor might)
        std::fs::create_dir_all(settings_dir_in(&t.0)).unwrap();
        std::fs::write(t.file("w"), r#"{"hand": "edit"}"#).unwrap();
        wait_for("the hand edit", || seen.lock().unwrap().last().unwrap().values.get("hand").is_some());
        // a change made here, then an outside edit of another name before it is saved: both survive
        set(&s, json!({"mine": 1})).unwrap();
        s.flush();
        std::thread::sleep(Duration::from_millis(1100)); // a later mtime than our own save
        std::fs::write(t.file("w"), r#"{"hand": "edit2", "other": true, "mine": 99}"#).unwrap();
        wait_for("the second edit", || seen.lock().unwrap().last().unwrap().values.get("other").is_some());
        let v = s.snapshot().values;
        assert_eq!((v["hand"].clone(), v["other"].clone()), (json!("edit2"), json!(true)));
        // deleting the file resets the settings
        std::fs::remove_file(t.file("w")).unwrap();
        wait_for("the deletion", || s.snapshot().values.is_empty());
        // revisions only go up, one per change
        let revs: Vec<u64> = seen.lock().unwrap().iter().map(|s| s.rev).collect();
        assert!(revs.windows(2).all(|w| w[0] < w[1]), "{revs:?}");
    }

    #[test]
    fn an_unsaved_name_is_not_overwritten_by_an_outside_edit() {
        let t = Tmp::new("merge");
        // Built by hand, without the saving thread, so "not yet saved" is not a race.
        let s = Settings::build("m", Mode::Disk, Some(t.file("m")), Values::new(), None, false);
        set(&s, json!({"a": "mine"})).unwrap();
        assert!(s.inner.lock().unwrap().dirty);
        s.adopt(Ok(Some(vals(json!({"a": "theirs", "b": "theirs"})))), None);
        let v = s.snapshot().values;
        assert_eq!((v["a"].clone(), v["b"].clone()), (json!("mine"), json!("theirs")));
    }

    #[test]
    fn handles_of_one_theme_are_the_same_and_pages_see_each_others_changes() {
        let t = Tmp::new("shared");
        let a = Settings::shared_in(&t.0, "same", false).unwrap();
        let b = Settings::shared_in(&t.0, "same", false).unwrap();
        let other = Settings::shared_in(&t.0, "other", false).unwrap();
        assert!(Arc::ptr_eq(&a, &b) && !Arc::ptr_eq(&a, &other));
        let got: Arc<Mutex<Vec<u64>>> = Arc::default();
        let g = got.clone();
        let _sub = b.subscribe(Arc::new(move |s| g.lock().unwrap().push(s.rev)));
        set(&a, json!({"x": 1})).unwrap();
        assert_eq!(*got.lock().unwrap(), [1, 2]);
        assert!(other.snapshot().values.is_empty(), "another theme's settings are not touched");
        // an unsubscribed guard stops the calls
        drop(_sub);
        set(&a, json!({"x": 2})).unwrap();
        assert_eq!(got.lock().unwrap().len(), 2);
    }

    #[test]
    fn settings_are_in_no_config_profile_or_preset() {
        // The store is a separate file; this proves nothing of it leaks into the places the
        // config travels: the live config, a full profile export and a preset.
        const MARK: &str = "SETTINGS-MARKER-7f3a91";
        let t = Tmp::new("leak");
        let s = Settings::shared_in(&t.0, "leak", false).unwrap();
        set(&s, json!({"accent": MARK})).unwrap();
        s.flush();
        let cfg = crate::config::AppConfig::default();
        let live = serde_json::to_string(&cfg).unwrap();
        let export = crate::config::export_selected(&cfg, &vec![true; crate::config::KEY_GROUPS.len()]);
        assert!(!live.contains(MARK) && !export.contains(MARK));
        assert!(!live.contains("theme-settings") && !export.contains("theme-settings"), "not even the folder is named");
        // and the marker is in the one place it belongs
        assert!(std::fs::read_to_string(t.file("leak")).unwrap().contains(MARK));
    }
}
