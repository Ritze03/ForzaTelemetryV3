//! `theme.json`: the manifest at the root of a theme folder. Format and rules for theme
//! authors: `docs/themes/manifest.md`.
//!
//! The shape is a contract with the web helper (`crates/forza-web`); unknown top-level
//! fields are ignored on purpose, so a newer theme still loads in an older app.

use std::fmt;
use std::path::{Component, Path};

use serde::Deserialize;

use crate::i18n::tr;

pub const MANIFEST_FILE: &str = "theme.json";
pub const MAX_ID_LEN: usize = 64;

/// Data a theme can ask for in `data` (D11). Anything else is a validation error. The spelling
/// (`roads`, `pois`, `raceLines`, `route`, `powerCurves`) is the one of the page's `forza.<kind>`
/// members and of `forza.minimap`'s layer switches (`raceLines`, `route`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataKind {
    Roads,
    Pois,
    RaceLines,
    Route,
    PowerCurves,
}

impl DataKind {
    pub const ALL: [DataKind; 5] = [
        DataKind::Roads,
        DataKind::Pois,
        DataKind::RaceLines,
        DataKind::Route,
        DataKind::PowerCurves,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DataKind::Roads => "roads",
            DataKind::Pois => "pois",
            DataKind::RaceLines => "raceLines",
            DataKind::Route => "route",
            DataKind::PowerCurves => "powerCurves",
        }
    }

    pub fn parse(s: &str) -> Option<DataKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// The theme's HTML pages, as relative paths inside the theme folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pages {
    pub overlay: String,
    pub settings: Option<String>,
}

/// A validated manifest. Only [`Manifest::load`] / [`Manifest::parse`] build one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub pages: Pages,
    pub data: Vec<DataKind>,
}

#[derive(Debug)]
pub enum ManifestError {
    /// No `theme.json` in the theme folder.
    Missing,
    /// `theme.json` exists but could not be read.
    Read(String),
    /// Not valid JSON, or a field has the wrong type.
    Json(String),
    /// A field has a value the rules do not allow.
    Field { field: String, problem: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Missing => f.write_str(&tr("there is no {file} in the theme folder").replace("{file}", MANIFEST_FILE)),
            ManifestError::Read(e) => write!(f, "{}: {e}", tr("{file} cannot be read").replace("{file}", MANIFEST_FILE)),
            ManifestError::Json(e) => write!(f, "{}: {e}", tr("{file} is not valid").replace("{file}", MANIFEST_FILE)),
            ManifestError::Field { field, problem } => {
                write!(f, "{MANIFEST_FILE}: \"{field}\" {problem}")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

fn field(field: &str, problem: impl Into<String>) -> ManifestError {
    ManifestError::Field { field: field.to_string(), problem: problem.into() }
}

#[derive(Deserialize)]
struct Raw {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    author: Option<String>,
    pages: Option<RawPages>,
    data: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct RawPages {
    overlay: Option<String>,
    settings: Option<String>,
}

impl Manifest {
    /// Read and validate `<theme_dir>/theme.json`, including that the pages exist.
    pub fn load(theme_dir: &Path) -> Result<Manifest, ManifestError> {
        let text = match std::fs::read_to_string(theme_dir.join(MANIFEST_FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(ManifestError::Missing),
            Err(e) => return Err(ManifestError::Read(e.to_string())),
        };
        let m = Self::parse(&text)?;
        check_page_exists(theme_dir, "pages.overlay", &m.pages.overlay)?;
        if let Some(s) = &m.pages.settings {
            check_page_exists(theme_dir, "pages.settings", s)?;
        }
        Ok(m)
    }

    /// Validate the JSON text alone (no files looked at).
    pub fn parse(text: &str) -> Result<Manifest, ManifestError> {
        let raw: Raw = serde_json::from_str(text).map_err(|e| ManifestError::Json(e.to_string()))?;

        let id = raw.id.ok_or_else(|| field("id", tr("is missing")))?;
        check_id(&id)?;
        let name = raw.name.ok_or_else(|| field("name", tr("is missing")))?;
        if name.trim().is_empty() {
            return Err(field("name", tr("must not be empty")));
        }
        let version = raw.version.ok_or_else(|| field("version", tr("is missing")))?;
        let pages = raw.pages.ok_or_else(|| field("pages", tr("is missing")))?;
        let overlay = pages.overlay.ok_or_else(|| field("pages.overlay", tr("is missing")))?;
        check_page_path("pages.overlay", &overlay)?;
        if let Some(s) = &pages.settings {
            check_page_path("pages.settings", s)?;
        }
        let mut data = Vec::new();
        for s in raw.data.unwrap_or_default() {
            let kind = DataKind::parse(&s).ok_or_else(|| {
                let known: Vec<&str> = DataKind::ALL.iter().map(|k| k.as_str()).collect();
                field("data", tr("has the unknown value \"{value}\" (known: {known})").replace("{value}", &s).replace("{known}", &known.join(", ")))
            })?;
            if !data.contains(&kind) {
                data.push(kind);
            }
        }
        Ok(Manifest {
            id,
            name,
            version,
            author: raw.author.unwrap_or_default(),
            pages: Pages { overlay, settings: pages.settings },
            data,
        })
    }
}

/// 1 to 64 characters of `a-z 0-9 - _`, starting with a letter or digit. It becomes a folder
/// name, so this is also the path-safety rule.
pub fn check_id(id: &str) -> Result<(), ManifestError> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return Err(field("id", tr("must be 1 to {max} characters long (it is {n})").replace("{max}", &MAX_ID_LEN.to_string()).replace("{n}", &id.chars().count().to_string())));
    }
    if let Some(c) = id.chars().find(|c| !matches!(c, 'a'..='z' | '0'..='9' | '-' | '_')) {
        return Err(field("id", tr("may only contain a-z, 0-9, \"-\" and \"_\" (found {c})").replace("{c}", &format!("{c:?}"))));
    }
    if !id.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return Err(field("id", tr("must start with a letter or a digit")));
    }
    Ok(())
}

/// Relative, no `..`, not absolute, not empty. Does not look at the disk.
fn check_page_path(which: &str, p: &str) -> Result<(), ManifestError> {
    if p.trim().is_empty() {
        return Err(field(which, tr("must not be empty")));
    }
    let path = Path::new(p);
    if path.is_absolute() || p.starts_with('/') || p.starts_with('\\') {
        return Err(field(which, tr("must be a path inside the theme, not an absolute one (\"{p}\")").replace("{p}", p)));
    }
    for c in path.components() {
        match c {
            Component::ParentDir => {
                return Err(field(which, tr("must not contain \"..\" (\"{p}\")").replace("{p}", p)));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(field(which, tr("must be a path inside the theme, not an absolute one (\"{p}\")").replace("{p}", p)));
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }
    if path.file_name().is_none() {
        return Err(field(which, tr("must name a file (\"{p}\")").replace("{p}", p)));
    }
    Ok(())
}

/// The page must be a file that really lies inside the theme (a symlink in a hand-copied
/// theme must not lead out of it).
fn check_page_exists(theme_dir: &Path, which: &str, p: &str) -> Result<(), ManifestError> {
    let full = theme_dir.join(p);
    if !full.is_file() {
        return Err(field(which, tr("points to \"{p}\", which is not a file in the theme").replace("{p}", p)));
    }
    let inside = match (full.canonicalize(), theme_dir.canonicalize()) {
        (Ok(f), Ok(d)) => f.starts_with(d),
        _ => false,
    };
    if !inside {
        return Err(field(which, tr("points to \"{p}\", which leads outside the theme folder").replace("{p}", p)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(id: &str) -> String {
        format!(r#"{{"id":"{id}","name":"N","version":"1","pages":{{"overlay":"index.html"}}}}"#)
    }

    #[test]
    fn valid_minimal_and_full() {
        let m = Manifest::parse(&json("my-theme_2")).unwrap();
        assert_eq!(m.id, "my-theme_2");
        assert_eq!(m.author, "");
        assert!(m.data.is_empty() && m.pages.settings.is_none());

        let m = Manifest::parse(
            r#"{"id":"a","name":"A","version":"1.0","author":"Me","future":{"x":1},
                "pages":{"overlay":"o/index.html","settings":"s.html"},
                "data":["roads","pois","raceLines","route","powerCurves","roads"]}"#,
        )
        .unwrap();
        assert_eq!(m.data, DataKind::ALL.to_vec(), "all five kinds, duplicate dropped");
        assert_eq!(m.pages.settings.as_deref(), Some("s.html"));
        assert_eq!(m.author, "Me");
    }

    #[test]
    fn ids() {
        for bad in ["", "Upper", "has space", "-lead", "_lead", "a/b", "..", "ä", &"a".repeat(65)] {
            let e = Manifest::parse(&json(bad)).unwrap_err().to_string();
            assert!(e.contains("\"id\""), "{bad:?}: {e}");
        }
        assert!(Manifest::parse(&json(&"a".repeat(64))).is_ok());
        assert!(Manifest::parse(&json("0")).is_ok());
    }

    #[test]
    fn missing_and_wrong_fields() {
        let e = |s: &str| Manifest::parse(s).unwrap_err().to_string();
        assert!(e(r#"{"name":"N","version":"1","pages":{"overlay":"i.html"}}"#).contains("\"id\" is missing"));
        assert!(e(r#"{"id":"a","name":" ","version":"1","pages":{"overlay":"i.html"}}"#).contains("\"name\" must not be empty"));
        assert!(e(r#"{"id":"a","name":"N","pages":{"overlay":"i.html"}}"#).contains("\"version\" is missing"));
        assert!(e(r#"{"id":"a","name":"N","version":"1"}"#).contains("\"pages\" is missing"));
        assert!(e(r#"{"id":"a","name":"N","version":"1","pages":{}}"#).contains("\"pages.overlay\" is missing"));
        assert!(e(r#"{"id":"a","name":5,"version":"1","pages":{"overlay":"i.html"}}"#).contains("not valid"));
        assert!(e("not json").contains("not valid"));
    }

    #[test]
    fn unknown_data_value() {
        let e = Manifest::parse(
            r#"{"id":"a","name":"N","version":"1","pages":{"overlay":"i.html"},"data":["roads","weather"]}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("\"weather\"") && e.contains("powerCurves"), "{e}");
        // The spellings of the first design (snake case) are not kinds: nothing was ever shipped with them.
        for old in ["race_lines", "route_shape", "power_curves"] {
            let s = format!(r#"{{"id":"a","name":"N","version":"1","pages":{{"overlay":"i.html"}},"data":["{old}"]}}"#);
            assert!(Manifest::parse(&s).is_err(), "{old}");
        }
        // Case matters: the kinds are exact.
        let s = r#"{"id":"a","name":"N","version":"1","pages":{"overlay":"i.html"},"data":["Roads"]}"#;
        assert!(Manifest::parse(s).is_err());
    }

    #[test]
    fn page_paths() {
        for bad in ["", "/etc/passwd", "../x.html", "a/../../x.html", "a/.."] {
            let s = format!(r#"{{"id":"a","name":"N","version":"1","pages":{{"overlay":{}}}}}"#, serde_json::to_string(bad).unwrap());
            let e = Manifest::parse(&s).unwrap_err().to_string();
            assert!(e.contains("pages.overlay"), "{bad:?}: {e}");
        }
        let s = r#"{"id":"a","name":"N","version":"1","pages":{"overlay":"i.html","settings":"../s.html"}}"#;
        assert!(Manifest::parse(s).unwrap_err().to_string().contains("pages.settings"));
    }
}
