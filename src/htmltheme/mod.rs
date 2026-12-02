//! HTML overlay themes on disk: the store at `<app data>/themes/<id>/`, validation, and
//! installing from a folder or a `.zip`. Nothing here starts Chromium. Theme-author docs:
//! `docs/themes/manifest.md`. (Not `src/theme.rs`: that is the app's own Graphite UI theme.)
//!
//! Every store function takes the app-data base dir as a parameter (`*_in`) so tests can use
//! a temp folder; the plain-named wrappers supply the real one (`config::app_data_dir`).
//!
//! Per-theme settings live apart, in `<app data>/theme-settings/<id>.json`, so that updating
//! a theme keeps them. Nothing in this module ever touches that folder.

pub mod cli;
pub mod data;
#[cfg(test)]
mod doc_check;
// The fake data source: the test mode (`--test-overlay`, `--screenshot`) and tests.
pub mod fake;
pub mod host;
pub mod manifest;
pub mod page;
pub mod runtime;
pub mod screenshot;
pub mod settings;
pub mod statics;
#[cfg(all(test, target_os = "linux"))]
mod settings_live;
pub mod testmode;

/// The event-loop crate the helper's channels and the page / screenshot loops use: Linux gets it
/// re-exported by the overlay's toolkit (one instance in the build), Windows depends on it directly.
#[cfg(target_os = "linux")]
pub(crate) use smithay_client_toolkit::reexports::calloop;
#[cfg(target_os = "windows")]
pub(crate) use ::calloop;

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::i18n::tr;

pub use manifest::{Manifest, ManifestError};

/// What the overlay's HTML theme is doing, for the UI to show (the Theme page, plan step I12).
/// Written by the overlay thread (`host::Supervisor`), read by anyone through a [`ThemeStatus`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ThemeState {
    /// The renderer is Internal (or the overlay is off): no helper, nothing to show.
    #[default]
    Off,
    /// A theme is wanted: its helper is starting (or being started again after a failure) and no
    /// picture has arrived yet. The overlay draws nothing meanwhile.
    Starting,
    /// The helper runs and has delivered a picture. `no_sandbox` is `Some(reason)` when Chromium's
    /// sandbox is off for it (the helper's own English text; the Theme page warns), else `None`.
    Running { no_sandbox: Option<String> },
    /// The theme can't be used (the reason is for the user; it is the helper's or the loader's own
    /// text, in English): the overlay draws the built-in HUD instead, until the settings change.
    Fallback(String),
}

/// A shared handle on the [`ThemeState`]; `OverlayHandle::theme_status` hands it out.
pub type ThemeStatus = std::sync::Arc<std::sync::Mutex<ThemeState>>;

use manifest::MANIFEST_FILE;

/// Cap on the total size of an installed theme (unpacked, for a zip). A zip's declared sizes
/// can lie, so the cap is enforced again while copying.
pub const MAX_THEME_BYTES: u64 = 256 * 1024 * 1024;

/// Cap on the number of files and folders in an installed theme. *Why:* the byte cap alone lets a
/// zip of 60000 tiny files through, which takes 235 MB on disk (one block per file) and a long
/// time to unpack and to scan for the reload on change.
pub const MAX_THEME_ENTRIES: usize = 10_000;

/// The themes the app ships (`example`, `example-minimap` and `example-data`); embedded in the binary, see
/// [`install_example`].
#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub const EXAMPLE_ID: &str = "example";
/// The second shipped theme: it places the app's minimap (`forza.minimap`, I13).
#[allow(dead_code)]
pub const EXAMPLE_MINIMAP_ID: &str = "example-minimap";
/// The third shipped theme: it asks for the data on request (roads, POIs, race lines, route,
/// power curves, I18) and draws a map and a power curve with it.
#[allow(dead_code)]
pub const EXAMPLE_DATA_ID: &str = "example-data";

#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
type EmbeddedFiles = &'static [(&'static str, &'static [u8])];

/// The files of an embedded theme by id (`None` for any other id).
#[allow(dead_code)]
pub fn embedded_files(id: &str) -> Option<EmbeddedFiles> {
    match id {
        EXAMPLE_ID => Some(EXAMPLE_FILES),
        EXAMPLE_MINIMAP_ID => Some(EXAMPLE_MINIMAP_FILES),
        EXAMPLE_DATA_ID => Some(EXAMPLE_DATA_FILES),
        _ => None,
    }
}

#[allow(dead_code)]
const EXAMPLE_DATA_FILES: &[(&str, &[u8])] = &[
    ("theme.json", include_bytes!("../../assets/themes/example-data/theme.json")),
    ("index.html", include_bytes!("../../assets/themes/example-data/index.html")),
    ("style.css", include_bytes!("../../assets/themes/example-data/style.css")),
    ("example-data.js", include_bytes!("../../assets/themes/example-data/example-data.js")),
];

#[allow(dead_code)]
const EXAMPLE_MINIMAP_FILES: &[(&str, &[u8])] = &[
    ("theme.json", include_bytes!("../../assets/themes/example-minimap/theme.json")),
    ("index.html", include_bytes!("../../assets/themes/example-minimap/index.html")),
    ("style.css", include_bytes!("../../assets/themes/example-minimap/style.css")),
    ("example-minimap.js", include_bytes!("../../assets/themes/example-minimap/example-minimap.js")),
];

#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
const EXAMPLE_FILES: &[(&str, &[u8])] = &[
    ("theme.json", include_bytes!("../../assets/themes/example/theme.json")),
    ("index.html", include_bytes!("../../assets/themes/example/index.html")),
    ("style.css", include_bytes!("../../assets/themes/example/style.css")),
    ("example.js", include_bytes!("../../assets/themes/example/example.js")),
    ("defaults.js", include_bytes!("../../assets/themes/example/defaults.js")),
    ("settings.html", include_bytes!("../../assets/themes/example/settings.html")),
    ("settings.js", include_bytes!("../../assets/themes/example/settings.js")),
];

// ---- store ---------------------------------------------------------------------------------

#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub fn themes_dir() -> PathBuf {
    themes_dir_in(&crate::config::app_data_dir())
}

pub fn themes_dir_in(base: &Path) -> PathBuf {
    base.join("themes")
}

/// An installed theme that passed validation.
#[derive(Debug, Clone)]
pub struct Theme {
    /// `<app data>/themes/<id>/`
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Theme {
    /// Absolute path of the overlay page.
    pub fn overlay_path(&self) -> PathBuf {
        self.dir.join(&self.manifest.pages.overlay)
    }

    /// Absolute path of the settings page, if the theme has one.
    #[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
    pub fn settings_path(&self) -> Option<PathBuf> {
        self.manifest.pages.settings.as_ref().map(|p| self.dir.join(p))
    }
}

/// One entry of [`list_in`]: a folder in the themes dir with its manifest or why it is invalid.
#[derive(Debug)]
#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub struct InstalledTheme {
    /// The folder's name.
    pub folder: String,
    pub dir: PathBuf,
    pub manifest: Result<Manifest, ManifestError>,
}

#[derive(Debug)]
pub enum LoadError {
    NotInstalled(String),
    Invalid(ManifestError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::NotInstalled(id) => f.write_str(&tr("no theme with the id \"{id}\" is installed").replace("{id}", id)),
            LoadError::Invalid(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

/// Validate the theme in `dir`, which must sit in a folder named after its id.
fn load_dir(dir: &Path, folder: &str) -> Result<Manifest, ManifestError> {
    let m = Manifest::load(dir)?;
    if m.id != folder {
        return Err(ManifestError::Field {
            field: "id".into(),
            problem: tr("is \"{id}\" but the theme is installed in the folder \"{folder}\"").replace("{id}", &m.id).replace("{folder}", folder),
        });
    }
    Ok(m)
}

/// All installed themes, sorted by folder name. Folders starting with "." (a half-finished
/// install) and plain files are not themes and are skipped.
#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub fn list_in(base: &Path) -> Vec<InstalledTheme> {
    let Ok(rd) = fs::read_dir(themes_dir_in(base)) else { return Vec::new() };
    let mut out: Vec<InstalledTheme> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let folder = e.file_name().into_string().ok()?;
            if folder.starts_with('.') {
                return None;
            }
            let dir = e.path();
            let manifest = load_dir(&dir, &folder);
            Some(InstalledTheme { folder, dir, manifest })
        })
        .collect();
    out.sort_by(|a, b| a.folder.cmp(&b.folder));
    out
}

#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub fn list() -> Vec<InstalledTheme> {
    list_in(&crate::config::app_data_dir())
}

pub fn load_in(base: &Path, id: &str) -> Result<Theme, LoadError> {
    manifest::check_id(id).map_err(LoadError::Invalid)?;
    let dir = themes_dir_in(base).join(id);
    if !dir.is_dir() {
        return Err(LoadError::NotInstalled(id.to_string()));
    }
    let manifest = load_dir(&dir, id).map_err(LoadError::Invalid)?;
    Ok(Theme { dir, manifest })
}

pub fn load(id: &str) -> Result<Theme, LoadError> {
    load_in(&crate::config::app_data_dir(), id)
}

/// The theme the overlay runs for `id`: in test mode the session's own folder (a theme run from a
/// path, or the embedded example) when `id` is its theme, otherwise the installed one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn resolve(id: &str) -> Result<Theme, LoadError> {
    if let Some(r) = testmode::active().and_then(|s| s.folder_theme(id)) {
        return r;
    }
    load(id)
}

// ---- install -------------------------------------------------------------------------------

#[derive(Debug)]
pub enum InstallError {
    Manifest(ManifestError),
    /// The source is not a folder or a readable zip, or has no theme in it.
    Source(String),
    /// Something that could land outside the theme folder: a symlink, an unsafe zip entry.
    Unsafe(String),
    TooLarge,
    TooManyFiles,
    Io { what: String, err: io::Error },
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InstallError::Manifest(e) => e.fmt(f),
            InstallError::Source(s) | InstallError::Unsafe(s) => f.write_str(s),
            InstallError::TooLarge => {
                f.write_str(&tr("the theme is larger than {n} MiB when unpacked, which is the limit").replace("{n}", &(MAX_THEME_BYTES / 1024 / 1024).to_string()))
            }
            InstallError::TooManyFiles => {
                f.write_str(&tr("the theme has more than {n} files and folders, which is the limit").replace("{n}", &MAX_THEME_ENTRIES.to_string()))
            }
            InstallError::Io { what, err } => write!(f, "{what}: {err}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<ManifestError> for InstallError {
    fn from(e: ManifestError) -> Self {
        InstallError::Manifest(e)
    }
}

fn io_err(what: impl Into<String>) -> impl FnOnce(io::Error) -> InstallError {
    let what = what.into();
    move |err| InstallError::Io { what, err }
}

#[derive(Debug)]
pub struct Installed {
    pub id: String,
    pub dir: PathBuf,
    /// An earlier install of the same id was replaced.
    pub replaced: bool,
}

/// Install from a theme folder or a `.zip` into `<base>/themes/<id>/`. Validates first; on any
/// refusal nothing is left behind and an existing install stays as it was.
pub fn install_in(base: &Path, source: &Path) -> Result<Installed, InstallError> {
    let themes = themes_dir_in(base);
    let meta = fs::metadata(source)
        .map_err(|e| InstallError::Source(format!("cannot read \"{}\": {e}", source.display())))?;
    if meta.is_dir() {
        // Fail early, before copying anything; the staged copy is validated again below.
        Manifest::load(source)?;
        let staging = Staging::new(&themes)?;
        copy_dir(source, &staging.path, Path::new(""), &mut Budget::new(MAX_THEME_BYTES))?;
        finish(&themes, staging)
    } else {
        let staging = Staging::new(&themes)?;
        unpack_zip(source, &staging.path)?;
        finish(&themes, staging)
    }
}

pub fn install(source: &Path) -> Result<Installed, InstallError> {
    install_in(&crate::config::app_data_dir(), source)
}

/// Install or refresh one embedded theme (`example`, `example-minimap` or `example-data`), so it exists and
/// matches this build.
#[allow(dead_code)]
fn install_embedded_in(base: &Path, files: EmbeddedFiles) -> Result<Installed, InstallError> {
    let themes = themes_dir_in(base);
    let staging = Staging::new(&themes)?;
    for (name, bytes) in files {
        fs::write(staging.path.join(name), bytes).map_err(io_err(tr("writing {name}").replace("{name}", name)))?;
    }
    finish(&themes, staging)
}

/// Install or refresh the embedded example themes (`example`, then `example-minimap` and
/// `example-data`); the result is the first one's. A failure of a later one is reported too (the
/// first stays).
#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub fn install_example_in(base: &Path) -> Result<Installed, InstallError> {
    let first = install_embedded_in(base, EXAMPLE_FILES)?;
    install_embedded_in(base, EXAMPLE_MINIMAP_FILES)?;
    install_embedded_in(base, EXAMPLE_DATA_FILES)?;
    Ok(first)
}

#[allow(dead_code)] // used by the Theme page / test mode (plan steps I8, I12)
pub fn install_example() -> Result<Installed, InstallError> {
    install_example_in(&crate::config::app_data_dir())
}

/// A temporary folder next to the installed themes (same filesystem, so the final rename is
/// atomic). Removed on drop unless it was moved into place.
struct Staging {
    path: PathBuf,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique(prefix: &str) -> String {
    format!(".{prefix}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

impl Staging {
    fn new(themes: &Path) -> Result<Staging, InstallError> {
        fs::create_dir_all(themes).map_err(io_err(tr("creating \"{path}\"").replace("{path}", &themes.display().to_string())))?;
        let path = themes.join(unique("installing"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).map_err(io_err(tr("creating \"{path}\"").replace("{path}", &path.display().to_string())))?;
        Ok(Staging { path })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Validate the staged theme, then swap it into `<themes>/<id>`. An old install is moved aside
/// first and put back if the swap fails, so a failure never leaves half a theme.
fn finish(themes: &Path, staging: Staging) -> Result<Installed, InstallError> {
    let manifest = Manifest::load(&staging.path)?;
    let target = themes.join(&manifest.id);
    let replaced = target.exists();
    if replaced {
        let old = themes.join(unique("old"));
        fs::rename(&target, &old).map_err(io_err(tr("replacing \"{path}\"").replace("{path}", &target.display().to_string())))?;
        if let Err(err) = fs::rename(&staging.path, &target) {
            let _ = fs::rename(&old, &target);
            return Err(InstallError::Io { what: format!("installing \"{}\"", target.display()), err });
        }
        let _ = fs::remove_dir_all(&old);
    } else {
        fs::rename(&staging.path, &target)
            .map_err(io_err(tr("installing \"{path}\"").replace("{path}", &target.display().to_string())))?;
    }
    Ok(Installed { id: manifest.id, dir: target, replaced })
}

/// Bytes and entries (files and folders) still allowed to be copied.
struct Budget {
    bytes: u64,
    entries: usize,
}

impl Budget {
    fn new(bytes: u64) -> Self {
        Budget { bytes, entries: MAX_THEME_ENTRIES }
    }

    fn copy(&mut self, r: &mut impl Read, w: &mut impl Write) -> Result<(), InstallError> {
        let n = io::copy(&mut r.take(self.bytes + 1), w).map_err(io_err(tr("copying a theme file")))?;
        if n > self.bytes {
            return Err(InstallError::TooLarge);
        }
        self.bytes -= n;
        Ok(())
    }

    /// One more file or folder is about to be copied.
    fn entry(&mut self) -> Result<(), InstallError> {
        self.entries = self.entries.checked_sub(1).ok_or(InstallError::TooManyFiles)?;
        Ok(())
    }
}

/// Copy a theme folder. Symlinks (and anything else that is not a plain file or folder) are
/// refused, so a theme cannot pull in files from outside its own folder.
fn copy_dir(src: &Path, dst: &Path, rel: &Path, budget: &mut Budget) -> Result<(), InstallError> {
    fs::create_dir_all(dst).map_err(io_err(format!("creating \"{}\"", dst.display())))?;
    let rd = fs::read_dir(src).map_err(io_err(format!("reading \"{}\"", src.display())))?;
    for entry in rd {
        let entry = entry.map_err(io_err(format!("reading \"{}\"", src.display())))?;
        budget.entry()?;
        let name = entry.file_name();
        let rel = rel.join(&name);
        let ft = entry.file_type().map_err(io_err(format!("reading \"{}\"", rel.display())))?;
        if ft.is_symlink() {
            return Err(InstallError::Unsafe(format!(
                "\"{}\" is a symbolic link; themes must not contain symbolic links",
                rel.display()
            )));
        } else if ft.is_dir() {
            copy_dir(&entry.path(), &dst.join(&name), &rel, budget)?;
        } else if ft.is_file() {
            let mut from = File::open(entry.path()).map_err(io_err(format!("opening \"{}\"", rel.display())))?;
            let mut to = File::create(dst.join(&name)).map_err(io_err(format!("writing \"{}\"", rel.display())))?;
            budget.copy(&mut from, &mut to)?;
        } else {
            return Err(InstallError::Unsafe(format!("\"{}\" is not a plain file or folder", rel.display())));
        }
    }
    Ok(())
}

/// Unpack a zip into `dest`. `theme.json` may be at the zip root or inside the only top-level
/// folder (which is then dropped). Every entry is checked before anything is written.
fn unpack_zip(source: &Path, dest: &Path) -> Result<(), InstallError> {
    let file = File::open(source)
        .map_err(|e| InstallError::Source(format!("cannot read \"{}\": {e}", source.display())))?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(|e| {
        InstallError::Source(format!("\"{}\" is neither a theme folder nor a valid .zip file ({e})", source.display()))
    })?;

    // Pass 1: safety of every entry, total size, layout. The count comes first: it is known from
    // the zip's directory before any entry is read.
    if zip.len() > MAX_THEME_ENTRIES {
        return Err(InstallError::TooManyFiles);
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| InstallError::Source(format!("the zip file is damaged ({e})")))?;
        // enclosed_name() only drops a leading "/" or "C:" instead of refusing it, so an
        // absolute entry is refused here by its raw name.
        let name = entry.name().as_bytes();
        let absolute = matches!(name.first(), Some(b'/' | b'\\'))
            || (name.len() > 1 && name[0].is_ascii_alphabetic() && name[1] == b':');
        let enclosed = entry.enclosed_name().filter(|_| !absolute);
        let Some(path) = enclosed else {
            return Err(InstallError::Unsafe(format!(
                "the zip entry \"{}\" would end up outside the theme folder",
                entry.name()
            )));
        };
        if entry.is_symlink() {
            return Err(InstallError::Unsafe(format!(
                "the zip entry \"{}\" is a symbolic link; themes must not contain symbolic links",
                entry.name()
            )));
        }
        total = total.saturating_add(entry.size());
        paths.push(path);
    }
    if total > MAX_THEME_BYTES {
        return Err(InstallError::TooLarge);
    }
    // macOS adds a __MACOSX folder of metadata; it is not part of the theme.
    let keep = |p: &PathBuf| p.components().next().is_some_and(|c| c.as_os_str() != "__MACOSX");
    let first = |p: &PathBuf| p.components().next().map(|c| c.as_os_str().to_owned());
    let strip = if paths.iter().filter(|p| keep(p)).any(|p| p.as_path() == Path::new(MANIFEST_FILE)) {
        None
    } else {
        let mut tops: Vec<_> = paths.iter().filter(|p| keep(p)).filter_map(first).collect();
        tops.sort();
        tops.dedup();
        match tops.as_slice() {
            [top] if paths.iter().any(|p| p.as_path() == Path::new(top).join(MANIFEST_FILE)) => Some(PathBuf::from(top)),
            _ => {
                return Err(InstallError::Source(format!(
                    "the zip has no {MANIFEST_FILE} at its top level or inside a single top-level folder"
                )));
            }
        }
    };

    // Pass 2: write.
    let mut budget = Budget::new(MAX_THEME_BYTES);
    for (i, path) in paths.iter().enumerate() {
        if !keep(path) {
            continue;
        }
        let rel = match &strip {
            Some(top) => match path.strip_prefix(top) {
                Ok(r) => r,
                Err(_) => continue,
            },
            None => path.as_path(),
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(rel);
        let mut entry = zip.by_index(i).map_err(|e| InstallError::Source(format!("the zip file is damaged ({e})")))?;
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(io_err(format!("creating \"{}\"", rel.display())))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(io_err(format!("creating \"{}\"", parent.display())))?;
            }
            let mut to = File::create(&out).map_err(io_err(format!("writing \"{}\"", rel.display())))?;
            budget.copy(&mut entry, &mut to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    /// A temp dir that is removed afterwards. `std::env::temp_dir()` follows `TMPDIR`; run the
    /// tests with `TMPDIR=$HOME/tmp` (never /tmp: it is RAM on this machine).
    struct Tmp(PathBuf);

    impl Tmp {
        fn new() -> Tmp {
            let p = std::env::temp_dir().join(format!("forza-htmltheme-{}", unique("t")));
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn join(&self, s: &str) -> PathBuf {
            self.0.join(s)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const MANIFEST: &str = r#"{"id":"t1","name":"T","version":"1","pages":{"overlay":"index.html"}}"#;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn theme_folder(root: &Tmp, name: &str) -> PathBuf {
        let d = root.join(name);
        write(&d, "theme.json", MANIFEST);
        write(&d, "index.html", "<html></html>");
        write(&d, "sub/a.js", "1");
        d
    }

    /// Build a zip; each entry is (name, content). A name ending in "/" is a folder.
    fn make_zip(path: &Path, entries: &[(&str, &str)]) {
        let mut w = zip::ZipWriter::new(File::create(path).unwrap());
        let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, text) in entries {
            if name.ends_with('/') {
                w.add_directory(*name, o).unwrap();
            } else {
                w.start_file(*name, o).unwrap();
                w.write_all(text.as_bytes()).unwrap();
            }
        }
        w.finish().unwrap();
    }

    fn err(r: Result<Installed, InstallError>) -> String {
        r.unwrap_err().to_string()
    }

    fn no_leftovers(base: &Path) {
        let left: Vec<_> = fs::read_dir(themes_dir_in(base))
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "leftover staging folders: {left:?}");
    }

    #[test]
    fn manifest_loads_from_folder() {
        let t = Tmp::new();
        let d = theme_folder(&t, "src");
        let m = Manifest::load(&d).unwrap();
        assert_eq!(m.id, "t1");
    }

    #[test]
    fn refuses_no_theme_json() {
        let t = Tmp::new();
        let d = t.join("empty");
        fs::create_dir_all(&d).unwrap();
        let e = err(install_in(&t.join("base"), &d));
        assert!(e.contains("no theme.json"), "{e}");
        no_leftovers(&t.join("base"));
        assert!(list_in(&t.join("base")).is_empty());
    }

    #[test]
    fn refuses_invalid_json_bad_id_missing_page() {
        let t = Tmp::new();
        let base = t.join("base");
        let d = t.join("a");
        write(&d, "theme.json", "{ nope");
        assert!(err(install_in(&base, &d)).contains("not valid"));

        write(&d, "theme.json", &MANIFEST.replace("t1", "Bad Id"));
        write(&d, "index.html", "x");
        let e = err(install_in(&base, &d));
        assert!(e.contains("\"id\""), "{e}");

        write(&d, "theme.json", MANIFEST);
        fs::remove_file(d.join("index.html")).unwrap();
        let e = err(install_in(&base, &d));
        assert!(e.contains("pages.overlay") && e.contains("index.html"), "{e}");

        write(&d, "index.html", "x");
        write(&d, "theme.json", r#"{"id":"t1","name":"T","version":"1","pages":{"overlay":"index.html"},"data":["nope"]}"#);
        let e = err(install_in(&base, &d));
        assert!(e.contains("\"nope\""), "{e}");
        assert!(list_in(&base).is_empty());
        no_leftovers(&base);
    }

    #[test]
    fn install_from_folder_and_reinstall_keeps_settings() {
        let t = Tmp::new();
        let base = t.join("base");
        let d = theme_folder(&t, "src");
        let r = install_in(&base, &d).unwrap();
        assert_eq!((r.id.as_str(), r.replaced), ("t1", false));
        assert_eq!(fs::read_to_string(base.join("themes/t1/sub/a.js")).unwrap(), "1");

        // Per-theme settings sit beside the themes folder and must survive a reinstall.
        write(&base, "theme-settings/t1.json", "{\"x\":1}");
        write(&d, "sub/a.js", "2");
        write(&d, "new.txt", "n");
        let r = install_in(&base, &d).unwrap();
        assert!(r.replaced);
        assert_eq!(fs::read_to_string(base.join("themes/t1/sub/a.js")).unwrap(), "2");
        assert!(base.join("themes/t1/new.txt").exists());
        assert_eq!(fs::read_to_string(base.join("theme-settings/t1.json")).unwrap(), "{\"x\":1}");

        let listed = list_in(&base);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].manifest.is_ok());
        let th = load_in(&base, "t1").unwrap();
        assert!(th.overlay_path().is_file());
        assert!(matches!(load_in(&base, "zz"), Err(LoadError::NotInstalled(_))));
        no_leftovers(&base);
    }

    #[test]
    fn failed_reinstall_keeps_old_theme() {
        let t = Tmp::new();
        let base = t.join("base");
        let d = theme_folder(&t, "src");
        install_in(&base, &d).unwrap();
        fs::remove_file(d.join("index.html")).unwrap();
        assert!(install_in(&base, &d).is_err());
        assert!(base.join("themes/t1/index.html").is_file());
        no_leftovers(&base);
    }

    #[cfg(unix)]
    #[test]
    fn folder_with_symlink_refused() {
        let t = Tmp::new();
        let base = t.join("base");
        let d = theme_folder(&t, "src");
        std::os::unix::fs::symlink("/etc/passwd", d.join("link")).unwrap();
        let e = err(install_in(&base, &d));
        assert!(e.contains("symbolic link") && e.contains("link"), "{e}");
        assert!(list_in(&base).is_empty());
        no_leftovers(&base);
    }

    #[test]
    fn install_from_zip_root_and_top_folder() {
        let t = Tmp::new();
        let files = [("theme.json", MANIFEST), ("index.html", "<html>"), ("sub/", ""), ("sub/a.js", "1")];
        let z = t.join("root.zip");
        make_zip(&z, &files);
        let base = t.join("base");
        let r = install_in(&base, &z).unwrap();
        assert_eq!(r.id, "t1");
        assert_eq!(fs::read_to_string(base.join("themes/t1/sub/a.js")).unwrap(), "1");

        let base2 = t.join("base2");
        let z2 = t.join("top.zip");
        make_zip(
            &z2,
            &[("my theme/", ""), ("my theme/theme.json", MANIFEST), ("my theme/index.html", "<html>"), ("my theme/sub/a.js", "1"), ("__MACOSX/._x", "junk")],
        );
        install_in(&base2, &z2).unwrap();
        assert!(base2.join("themes/t1/theme.json").is_file());
        assert!(base2.join("themes/t1/sub/a.js").is_file());
        assert!(!base2.join("themes/t1/my theme").exists() && !base2.join("themes/__MACOSX").exists());
        no_leftovers(&base);
        no_leftovers(&base2);
    }

    #[test]
    fn zip_refusals() {
        let t = Tmp::new();
        let base = t.join("base");
        let ok = [("theme.json", MANIFEST), ("index.html", "x")];

        for (name, bad) in [("escape", "../evil.txt"), ("deep", "a/../../evil.txt"), ("abs", "/abs.txt"), ("win", "C:/abs.txt"), ("back", "..\\evil.txt")] {
            let z = t.join(&format!("{name}.zip"));
            make_zip(&z, &[ok[0], ok[1], (bad, "x")]);
            let e = err(install_in(&base, &z));
            assert!(e.contains("outside the theme folder") && e.contains(bad), "{name}: {e}");
        }
        assert!(!t.0.join("evil.txt").exists());

        let z = t.join("none.zip");
        make_zip(&z, &[("readme.txt", "hi")]);
        assert!(err(install_in(&base, &z)).contains("no theme.json"));

        let z = t.join("two.zip");
        make_zip(&z, &[("a/theme.json", MANIFEST), ("b/index.html", "x"), ("a/index.html", "x")]);
        assert!(err(install_in(&base, &z)).contains("single top-level folder"));

        let z = t.join("notzip.zip");
        fs::write(&z, "this is not a zip").unwrap();
        assert!(err(install_in(&base, &z)).contains("neither a theme folder nor a valid .zip"));

        let z = t.join("nopage.zip");
        make_zip(&z, &[ok[0]]);
        assert!(err(install_in(&base, &z)).contains("pages.overlay"));

        assert!(err(install_in(&base, &t.join("missing"))).contains("cannot read"));
        assert!(list_in(&base).is_empty());
        no_leftovers(&base);
    }

    #[cfg(unix)]
    #[test]
    fn zip_symlink_entry_refused() {
        let t = Tmp::new();
        let z = t.join("s.zip");
        let mut w = zip::ZipWriter::new(File::create(&z).unwrap());
        let o = SimpleFileOptions::default();
        w.start_file("theme.json", o).unwrap();
        w.write_all(MANIFEST.as_bytes()).unwrap();
        w.add_symlink("index.html", "/etc/passwd", o).unwrap();
        w.finish().unwrap();
        let e = err(install_in(&t.join("base"), &z));
        assert!(e.contains("symbolic link"), "{e}");
    }

    #[test]
    fn unpacked_size_cap() {
        let mut b = Budget::new(10);
        let mut sink = Vec::new();
        b.copy(&mut &[0u8; 10][..], &mut sink).unwrap();
        let mut b = Budget::new(10);
        let e = b.copy(&mut &[0u8; 11][..], &mut sink).unwrap_err().to_string();
        assert!(e.contains("256 MiB"), "{e}");
    }

    #[test]
    fn entry_count_cap_for_zip_and_folder() {
        let t = Tmp::new();
        // theme.json + index.html + `extra` small files; the cap counts all of them.
        let zip_with = |name: &str, extra: usize| {
            let z = t.join(name);
            let mut w = zip::ZipWriter::new(File::create(&z).unwrap());
            let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            for (n, text) in [("theme.json", MANIFEST), ("index.html", "x")] {
                w.start_file(n, o).unwrap();
                w.write_all(text.as_bytes()).unwrap();
            }
            for i in 0..extra {
                w.start_file(format!("f/{i}"), o).unwrap();
            }
            w.finish().unwrap();
            z
        };
        // Zip: `f/` is not an entry of its own, so 2 + extra entries.
        let at = zip_with("at.zip", MAX_THEME_ENTRIES - 2);
        install_in(&t.join("base"), &at).unwrap();
        let over = zip_with("over.zip", MAX_THEME_ENTRIES - 1);
        let e = err(install_in(&t.join("base2"), &over));
        assert!(e.contains("more than 10000 files") && e.contains("limit"), "{e}");
        no_leftovers(&t.join("base2"));

        // Folder: files and folders both count. 2 + 1 folder + (cap - 3) files = cap.
        let d = theme_folder(&t, "folder"); // theme.json, index.html, sub/ and sub/a.js = 4 entries
        for i in 0..MAX_THEME_ENTRIES - 4 {
            write(&d, &format!("bulk/{i}"), "");
        } // + bulk/ itself: 4 + 1 + (cap - 4) = cap + 1
        let e = err(install_in(&t.join("base3"), &d));
        assert!(e.contains("more than 10000 files"), "{e}");
        no_leftovers(&t.join("base3"));
        fs::remove_file(d.join(format!("bulk/{}", MAX_THEME_ENTRIES - 5))).unwrap(); // exactly the cap
        install_in(&t.join("base3"), &d).unwrap();
    }

    #[test]
    fn embedded_example_installs_and_validates() {
        let t = Tmp::new();
        let base = t.join("base");
        let r = install_example_in(&base).unwrap();
        assert_eq!(r.id, EXAMPLE_ID);
        let th = load_in(&base, EXAMPLE_ID).unwrap();
        assert!(th.overlay_path().is_file());
        // Refreshing is fine and repeatable, and leaves the theme's settings alone (they are a
        // separate file, `settings::settings_path_in`).
        let saved = settings::settings_path_in(&base, EXAMPLE_ID).unwrap();
        assert_eq!(saved, base.join("theme-settings/example.json"));
        fs::create_dir_all(saved.parent().unwrap()).unwrap();
        fs::write(&saved, "{\"accent\": \"#ff0000\"}\n").unwrap();
        assert!(install_example_in(&base).unwrap().replaced);
        assert_eq!(fs::read(&saved).unwrap(), b"{\"accent\": \"#ff0000\"}\n");
        assert!(th.settings_path().is_some_and(|p| p.is_file()), "the example has a settings page");
        // The example folder in the repo is what is embedded and also installs as a folder.
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes/example");
        assert!(install_in(&t.join("base2"), &src).is_ok());
        no_leftovers(&base);
    }

    #[test]
    fn embedded_example_minimap_installs_validates_and_matches_its_folder() {
        let t = Tmp::new();
        let base = t.join("base");
        install_example_in(&base).unwrap();
        for id in [EXAMPLE_ID, EXAMPLE_MINIMAP_ID, EXAMPLE_DATA_ID] {
            let th = load_in(&base, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert!(th.overlay_path().is_file(), "{id}");
            // Every file of the repo folder is embedded, with the same bytes (and nothing else is).
            let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes").join(id);
            let embedded = embedded_files(id).unwrap();
            assert_eq!(fs::read_dir(&folder).unwrap().count(), embedded.len(), "{id}: the repo folder and the embedded list differ in length");
            for (name, bytes) in embedded {
                assert_eq!(&fs::read(folder.join(name)).unwrap(), bytes, "{id}/{name}");
            }
        }
        assert!(embedded_files("nope").is_none());
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes/example-minimap");
        assert!(install_in(&t.join("base2"), &src).is_ok());
        // Every file in the repo folder is embedded.
        let n = fs::read_dir(&src).unwrap().count();
        assert_eq!(n, EXAMPLE_MINIMAP_FILES.len());
        // The data example asks for every kind of data on request, and installs from its folder.
        let th = load_in(&base, EXAMPLE_DATA_ID).unwrap();
        assert_eq!(th.manifest.data, manifest::DataKind::ALL);
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes/example-data");
        assert!(install_in(&t.join("base3"), &src).is_ok());
        assert_eq!(fs::read_dir(&src).unwrap().count(), EXAMPLE_DATA_FILES.len());
        no_leftovers(&base);
    }

    #[test]
    fn example_has_no_external_resources() {
        for (name, bytes) in EXAMPLE_FILES.iter().chain(EXAMPLE_MINIMAP_FILES).chain(EXAMPLE_DATA_FILES) {
            let s = std::str::from_utf8(bytes).unwrap();
            assert!(!s.contains("http://") && !s.contains("https://"), "{name} refers to the network");
        }
    }
}
