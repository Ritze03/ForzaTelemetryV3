//! Where an HTML theme puts the app's minimap (plan step I13, D12 / D19): the **trust boundary**
//! for `forza.minimap.set(...)`, and the one-slot store that carries the result from the helper's
//! reader thread to the overlay thread.
//!
//! The payload comes from someone else's JavaScript, so [`parse`] turns it into strict Rust
//! values with a message for every refusal (it is what the theme author reads in the console):
//! wrong types and enum values are errors, numbers are finite and clamped, lists are bounded, and
//! keys it does not know are ignored with a warning (a typo is visible, a theme written for a
//! newer app still works). Everything it accepts maps onto a setting the app's minimap already
//! has ([`Settings::apply`]); nothing is invented in the renderer. Docs for theme authors:
//! `docs/themes/api.md`; the design: `docs/features/themes.md`, "The minimap for themes (I13)".
//!
//! **Cost.** A page may call `set` on every frame (animating the rectangle). The rectangle lives
//! apart from the [`Style`] (shape, radius, layer, settings): a rectangle-only change is one small
//! allocation under a lock and wakes nobody; a change of the style is applied at most every
//! [`STYLE_INTERVAL`] (the latest one wins), because it can mean a rebuild on the overlay thread
//! (switching to the 3D view builds GPU objects).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::config::{MapShape, OverlayConfig};
use crate::maprender::cfg::{RaceLineMode, Rgb, ViewMode};
use crate::maprender::style::cat_index;

/// A rectangle's width and height are kept between these (CSS px); the frame's own limits
/// (`minimap::Frame`) are the same, so the drawn size is exactly the requested one.
pub const SIZE_RANGE: (f32, f32) = (20.0, 2000.0);
/// `x` and `y` are kept within this of the page's origin (far beyond any screen).
pub const POS_LIMIT: f32 = 32768.0;
/// Metres from the centre of the map to its edge (the Map tab's zoom sliders' range).
pub const ZOOM_RANGE: (f32, f32) = (50.0, 6000.0);
/// The tilted and 3D view's camera angle (`Camera::from_cfg` clamps to the same).
pub const ANGLE_RANGE: (f32, f32) = (5.0, 80.0);
/// Longest `poiCategories` list (there are 38 categories; no valid list is longer than that).
pub const MAX_POI_CATEGORIES: usize = 64;
/// A style change is applied at most this often; the latest one wins.
pub const STYLE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect4 {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Drawn before the theme's picture (under it) or after it (over it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Below,
    Above,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Rounded,
    Circle,
}

/// The view modes of the Map tab's "View mode" card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Flat,
    Tilted,
    Relief,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Heading,
    North,
}

/// The layer switches (`layers` of the payload); `None` = the user's own setting.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Layers {
    pub image: Option<bool>,
    pub roads: Option<bool>,
    pub pois: Option<bool>,
    pub race_lines: Option<bool>,
    pub route: Option<bool>,
    pub players: Option<bool>,
    pub trails: Option<bool>,
    pub markers: Option<bool>,
    pub compass: Option<bool>,
}

/// A colour and an opacity, either optional (`border` and `background`).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Paint {
    pub width: Option<f32>,
    pub color: Option<[u8; 3]>,
    pub opacity: Option<f32>,
}

/// The theme's own map settings: a documented subset of the minimap's. `None` / empty = the
/// user's own value ([`OverlayConfig`], already the effective one of the Dashboard-map option).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Settings {
    pub view: Option<View>,
    pub angle: Option<f32>,
    pub zoom: Option<f32>,
    pub zoom_stopped: Option<f32>,
    pub rotation: Option<Rotation>,
    pub layers: Layers,
    pub poi_categories: Option<Vec<String>>,
    pub border: Paint,
    pub background: Paint,
    /// Opacity of the whole minimap (the same multiplier as the HUD's fade).
    pub opacity: Option<f32>,
}

/// Everything about a placement except where it is: what a change of costs a rebuild.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub shape: Shape,
    /// Corner radius of a rounded rectangle, `None` = the user's.
    pub radius: Option<f32>,
    pub layer: Layer,
    pub settings: Settings,
}

impl Style {
    /// The user's config with the theme's choices on top: what the minimap is drawn with. The
    /// minimap is on whatever the user's HUD module switch says (a theme asks for it itself, D10).
    pub fn apply(&self, cfg: &mut OverlayConfig) {
        cfg.minimap_on = true;
        cfg.map_shape = if self.shape == Shape::Circle { MapShape::Circle } else { MapShape::RoundedRect };
        if let Some(r) = self.radius {
            cfg.map_corner_radius = r;
        }
        self.settings.apply(cfg);
    }
}

impl Settings {
    fn apply(&self, cfg: &mut OverlayConfig) {
        let l = &mut cfg.map_layers;
        if let Some(v) = self.view {
            l.tilt.set_view_mode(match v {
                View::Flat => ViewMode::Flat,
                View::Tilted => ViewMode::Tilted,
                View::Relief => ViewMode::Relief,
            });
        }
        if let Some(a) = self.angle {
            l.tilt.angle_deg = a;
        }
        if let Some(z) = self.zoom {
            cfg.zoom_driving_m = z;
            cfg.zoom_stopped_m = z; // one zoom asked for = one zoom, also when the car stops
        }
        if let Some(z) = self.zoom_stopped {
            cfg.zoom_stopped_m = z;
        }
        if let Some(r) = self.rotation {
            cfg.map_north_up = r == Rotation::North;
            cfg.map_north_up_when_stopped = false; // the theme chose; no second rule on top
        }
        let s = &self.layers;
        if let Some(v) = s.image {
            l.image.on = v;
        }
        if let Some(v) = s.roads {
            l.roads.on = v;
        }
        if let Some(v) = s.pois {
            l.pois.on = v;
        }
        match s.race_lines {
            Some(false) => l.race_lines.mode = RaceLineMode::Off,
            // On: the user's own mode, or the default one when the user has them off.
            Some(true) if l.race_lines.mode == RaceLineMode::Off => l.race_lines.mode = RaceLineMode::Current,
            _ => {}
        }
        if let Some(v) = s.route {
            l.nav_route.on = v;
        }
        if let Some(v) = s.players {
            cfg.coop_teammates = v;
        }
        if let Some(v) = s.trails {
            cfg.coop_trails = v;
        }
        if let Some(v) = s.markers {
            cfg.coop_waypoints = v;
        }
        if let Some(v) = s.compass {
            cfg.compass = v;
        }
        if let Some(c) = &self.poi_categories {
            l.pois.categories.clone_from(c);
        }
        if let Some(v) = self.border.width {
            cfg.map_border_width = v;
        }
        if let Some(c) = self.border.color {
            cfg.map_border_color = c;
        }
        if let Some(v) = self.border.opacity {
            cfg.map_border_opacity = v;
        }
        if let Some(c) = self.background.color {
            cfg.map_plate_color = c;
        }
        if let Some(v) = self.background.opacity {
            cfg.map_plate_opacity = v;
        }
    }
}

/// A validated placement: where, and how ([`Style`] is shared between placements that only
/// differ in the rectangle, so the overlay can tell "same style" by pointer).
#[derive(Clone, Debug)]
pub struct Placement {
    pub rect: Rect4,
    pub style: Arc<Style>,
}

// ---- parsing --------------------------------------------------------------------------------

/// What [`parse`] makes of an accepted payload.
#[derive(Debug)]
pub struct Parsed {
    pub rect: Rect4,
    pub style: Style,
    /// Things the theme author should know (a value was clamped, a key was not understood).
    pub warnings: Vec<String>,
}

/// Longest piece of the page's own text repeated in a message.
const ECHO: usize = 40;

fn echo(s: &str) -> String {
    let t: String = s.chars().take(ECHO).map(|c| if c.is_control() { '?' } else { c }).collect();
    format!("\"{t}\"{}", if s.chars().count() > ECHO { "..." } else { "" })
}

fn describe(v: &Value) -> &'static str {
    match v {
        // JSON.stringify turns NaN and Infinity into null; say so, it is the usual reason.
        Value::Null => "null (NaN and Infinity arrive as null)",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

struct Ctx {
    warnings: Vec<String>,
}

impl Ctx {
    /// A finite number; clamped into `range` with a warning.
    fn num(&mut self, path: &str, v: &Value, range: (f32, f32)) -> Result<f32, String> {
        let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| format!("{path} must be a number, got {}", describe(v)))?;
        let (lo, hi) = (f64::from(range.0), f64::from(range.1));
        if n < lo || n > hi {
            let c = n.clamp(lo, hi);
            self.warnings.push(format!("{path} {} is outside {lo} to {hi}, using {c}", trim(n)));
            return Ok(c as f32);
        }
        Ok(n as f32)
    }

    fn unit(&mut self, path: &str, v: &Value) -> Result<f32, String> {
        self.num(path, v, (0.0, 1.0))
    }
}

fn trim(n: f64) -> String {
    if n.abs() >= 1e9 { format!("{n:e}") } else { format!("{n}") }
}

fn boolean(path: &str, v: &Value) -> Result<bool, String> {
    v.as_bool().ok_or_else(|| format!("{path} must be true or false, got {}", describe(v)))
}

fn object<'a>(path: &str, v: &'a Value) -> Result<&'a Map<String, Value>, String> {
    v.as_object().ok_or_else(|| format!("{path} must be an object, got {}", describe(v)))
}

/// One of `allowed` (case-sensitive); the message lists them.
fn choice<'a>(path: &str, v: &Value, allowed: &[&'a str]) -> Result<&'a str, String> {
    let list = || allowed.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(", ");
    let s = v.as_str().ok_or_else(|| format!("{path} must be one of {}, got {}", list(), describe(v)))?;
    allowed.iter().find(|a| **a == s).copied().ok_or_else(|| format!("{path} must be one of {}, got {}", list(), echo(s)))
}

fn colour(path: &str, v: &Value) -> Result<[u8; 3], String> {
    let s = v.as_str().ok_or_else(|| format!("{path} must be a colour like \"#1a2b3c\", got {}", describe(v)))?;
    // `#rgb` is common in CSS; the app's own parser wants six digits.
    let long;
    let t = s.trim();
    let six = if t.len() == 4 && t.starts_with('#') && t.is_ascii() {
        long = t.chars().skip(1).flat_map(|c| [c, c]).collect::<String>();
        long.as_str()
    } else {
        t
    };
    Rgb::parse(six).map(|c| c.0).ok_or_else(|| format!("{path} must be a colour like \"#1a2b3c\" (#rgb or #rrggbb), got {}", echo(s)))
}

/// Report keys of `o` that are not in `known` (ignored, with a warning).
fn unknown_keys(c: &mut Ctx, path: &str, o: &Map<String, Value>, known: &[&str]) {
    for k in o.keys() {
        if !known.contains(&k.as_str()) {
            let at = if path.is_empty() { String::new() } else { format!("{path}.") };
            c.warnings.push(format!("unknown key {at}{} is ignored (known: {})", echo(k), known.join(", ")));
        }
    }
}

const TOP: &[&str] = &["x", "y", "width", "height", "shape", "radius", "layer", "settings"];
const SETTINGS: &[&str] = &["view", "angle", "zoom", "zoomStopped", "rotation", "layers", "poiCategories", "border", "background", "opacity"];
const LAYERS: &[&str] = &["image", "roads", "pois", "raceLines", "route", "players", "trails", "markers", "compass"];

/// Validate the payload of `minimap.set`. `Err` = the message for the page's rejected Promise.
pub fn parse(payload: &Value) -> Result<Parsed, String> {
    let o = object("the argument", payload)?;
    let mut c = Ctx { warnings: Vec::new() };
    unknown_keys(&mut c, "", o, TOP);

    let mut req = |key: &str, range: (f32, f32)| -> Result<f32, String> {
        let v = o.get(key).ok_or_else(|| format!("\"{key}\" is required (a number of CSS pixels)"))?;
        c.num(key, v, range)
    };
    let (x, y) = (req("x", (-POS_LIMIT, POS_LIMIT))?, req("y", (-POS_LIMIT, POS_LIMIT))?);
    for key in ["width", "height"] {
        // A zero or negative size is a mistake, not something to quietly grow to the minimum.
        if o.get(key).and_then(Value::as_f64).is_some_and(|n| n <= 0.0) {
            return Err(format!("{key} must be greater than 0, got {}", o[key]));
        }
    }
    let (w, h) = (req("width", SIZE_RANGE)?, req("height", SIZE_RANGE)?);

    let shape = match o.get("shape") {
        None => Shape::Rounded,
        Some(v) => match choice("shape", v, &["rounded", "circle"])? {
            "circle" => Shape::Circle,
            _ => Shape::Rounded,
        },
    };
    let radius = match o.get("radius") {
        None => None,
        Some(v) => {
            if v.as_f64().is_some_and(|n| n < 0.0) {
                return Err(format!("radius must not be negative, got {v}"));
            }
            // More than half the shorter side is the same as exactly half; the frame clamps it.
            Some(c.num("radius", v, (0.0, SIZE_RANGE.1))?)
        }
    };
    let layer = match o.get("layer") {
        None => Layer::Below,
        Some(v) => match choice("layer", v, &["below", "above"])? {
            "above" => Layer::Above,
            _ => Layer::Below,
        },
    };
    let settings = match o.get("settings") {
        None | Some(Value::Null) => Settings::default(),
        Some(v) => settings(&mut c, v)?,
    };
    Ok(Parsed { rect: Rect4 { x, y, w, h }, style: Style { shape, radius, layer, settings }, warnings: c.warnings })
}

fn settings(c: &mut Ctx, v: &Value) -> Result<Settings, String> {
    let o = object("settings", v)?;
    unknown_keys(c, "settings", o, SETTINGS);
    let mut s = Settings::default();
    if let Some(v) = o.get("view") {
        s.view = Some(match choice("settings.view", v, &["flat", "tilted", "3d"])? {
            "flat" => View::Flat,
            "tilted" => View::Tilted,
            _ => View::Relief,
        });
    }
    if let Some(v) = o.get("angle") {
        s.angle = Some(c.num("settings.angle", v, ANGLE_RANGE)?);
    }
    if let Some(v) = o.get("zoom") {
        s.zoom = Some(c.num("settings.zoom", v, ZOOM_RANGE)?);
    }
    if let Some(v) = o.get("zoomStopped") {
        s.zoom_stopped = Some(c.num("settings.zoomStopped", v, ZOOM_RANGE)?);
    }
    if let Some(v) = o.get("rotation") {
        s.rotation = Some(if choice("settings.rotation", v, &["heading", "north"])? == "north" { Rotation::North } else { Rotation::Heading });
    }
    if let Some(v) = o.get("layers") {
        let l = object("settings.layers", v)?;
        unknown_keys(c, "settings.layers", l, LAYERS);
        let get = |k: &str| l.get(k).map(|v| boolean(&format!("settings.layers.{k}"), v)).transpose();
        s.layers = Layers {
            image: get("image")?,
            roads: get("roads")?,
            pois: get("pois")?,
            race_lines: get("raceLines")?,
            route: get("route")?,
            players: get("players")?,
            trails: get("trails")?,
            markers: get("markers")?,
            compass: get("compass")?,
        };
    }
    if let Some(v) = o.get("poiCategories") {
        let list = v.as_array().ok_or_else(|| format!("settings.poiCategories must be a list of category names, got {}", describe(v)))?;
        if list.len() > MAX_POI_CATEGORIES {
            return Err(format!("settings.poiCategories has {} items, at most {MAX_POI_CATEGORIES} are allowed", list.len()));
        }
        let mut ids: Vec<String> = Vec::with_capacity(list.len());
        for (i, item) in list.iter().enumerate() {
            let name = item.as_str().ok_or_else(|| format!("settings.poiCategories[{i}] must be text, got {}", describe(item)))?;
            if cat_index(name).is_none() {
                return Err(format!("settings.poiCategories[{i}]: {} is not a point-of-interest category (see docs/themes/api.md for the names)", echo(name)));
            }
            if !ids.iter().any(|d| d == name) {
                ids.push(name.to_string());
            }
        }
        s.poi_categories = Some(ids);
    }
    for (key, paint) in [("border", &mut s.border), ("background", &mut s.background)] {
        if let Some(v) = o.get(key) {
            *paint = paint_of(c, &format!("settings.{key}"), v, key == "border")?;
        }
    }
    if let Some(v) = o.get("opacity") {
        s.opacity = Some(c.unit("settings.opacity", v)?);
    }
    Ok(s)
}

fn paint_of(c: &mut Ctx, path: &str, v: &Value, with_width: bool) -> Result<Paint, String> {
    let o = object(path, v)?;
    unknown_keys(c, path, o, if with_width { &["width", "color", "opacity"] } else { &["color", "opacity"] });
    let mut p = Paint::default();
    if let Some(v) = o.get("width").filter(|_| with_width) {
        p.width = Some(c.num(&format!("{path}.width"), v, (0.0, 200.0))?);
    }
    if let Some(v) = o.get("color") {
        p.color = Some(colour(&format!("{path}.color"), v)?);
    }
    if let Some(v) = o.get("opacity") {
        p.opacity = Some(c.unit(&format!("{path}.opacity"), v)?);
    }
    Ok(p)
}

impl Settings {
    /// The opacity of the whole minimap, 1 when the theme did not say.
    pub fn opacity(&self) -> f32 {
        self.opacity.unwrap_or(1.0)
    }
}

// ---- the slot ---------------------------------------------------------------------------------

/// The current placement of one helper's page: written by the helper's reader thread (one page
/// call at a time), read by the overlay thread once per drawn frame. Both only hold the lock for
/// a few field moves.
#[derive(Default)]
pub struct MapSlot {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    cur: Option<Arc<Placement>>,
    /// A style asked for sooner than [`STYLE_INTERVAL`] after the last one: waits for its turn.
    pending: Option<Arc<Placement>>,
    style_at: Option<Instant>,
}

impl MapSlot {
    /// Take a validated placement. Returns true when the overlay has to be woken to draw it: the
    /// minimap appeared or its style changed. A rectangle that moves needs no wake: the next
    /// frame the overlay draws (one per packet, or per picture of the page) uses it.
    pub fn set(&self, rect: Rect4, style: Style, now: Instant) -> bool {
        let Ok(mut g) = self.inner.lock() else { return false };
        let Some(cur) = g.cur.clone() else {
            g.cur = Some(Arc::new(Placement { rect, style: Arc::new(style) }));
            g.pending = None;
            g.style_at = Some(now);
            return true;
        };
        if *cur.style == style {
            // The same style: keep the very Arc, so "style unchanged" is a pointer compare.
            g.cur = Some(Arc::new(Placement { rect, style: cur.style.clone() }));
            g.pending = None;
            return false;
        }
        let due = g.style_at.is_none_or(|t| now.duration_since(t) >= STYLE_INTERVAL);
        if due {
            g.cur = Some(Arc::new(Placement { rect, style: Arc::new(style) }));
            g.pending = None;
            g.style_at = Some(now);
            true
        } else {
            // Too soon: the rectangle follows, the style waits (the newest one wins).
            g.cur = Some(Arc::new(Placement { rect, style: cur.style.clone() }));
            g.pending = Some(Arc::new(Placement { rect, style: Arc::new(style) }));
            false
        }
    }

    /// Remove the placement (`minimap.clear`, a page that is loading again). True = there was one.
    pub fn clear(&self) -> bool {
        let Ok(mut g) = self.inner.lock() else { return false };
        g.pending = None;
        g.style_at = None;
        g.cur.take().is_some()
    }

    /// The placement to draw now. A style that waited its turn is applied here when due.
    pub fn get(&self, now: Instant) -> Option<Arc<Placement>> {
        let mut g = self.inner.lock().ok()?;
        if g.pending.is_some() && g.style_at.is_none_or(|t| now.duration_since(t) >= STYLE_INTERVAL) {
            let p = g.pending.take()?;
            let rect = g.cur.as_ref().map_or(p.rect, |c| c.rect);
            g.cur = Some(Arc::new(Placement { rect, style: p.style.clone() }));
            g.style_at = Some(now);
        }
        g.cur.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok(v: Value) -> Parsed {
        parse(&v).unwrap_or_else(|e| panic!("refused: {e}"))
    }

    fn err(v: Value) -> String {
        parse(&v).expect_err("should be refused")
    }

    #[test]
    fn the_minimum_is_a_rectangle_and_everything_else_follows_the_user() {
        let p = ok(json!({"x": 10, "y": 20, "width": 300, "height": 200}));
        assert_eq!(p.rect, Rect4 { x: 10.0, y: 20.0, w: 300.0, h: 200.0 });
        assert_eq!(p.style, Style { shape: Shape::Rounded, radius: None, layer: Layer::Below, settings: Settings::default() });
        assert!(p.warnings.is_empty());
        // Applied to a config, nothing but "the minimap is on" changes.
        let user = OverlayConfig { minimap_on: false, ..Default::default() };
        let mut c = user.clone();
        p.style.apply(&mut c);
        assert!(c.minimap_on);
        assert_eq!(OverlayConfig { minimap_on: false, ..c }, user);
    }

    #[test]
    fn every_field_is_read_and_applied_to_the_config() {
        let p = ok(json!({
            "x": -5.5, "y": 0, "width": 240, "height": 240, "shape": "circle", "radius": 12, "layer": "above",
            "settings": {
                "view": "3d", "angle": 50, "zoom": 300, "zoomStopped": 800, "rotation": "north",
                "layers": {"image": true, "roads": false, "pois": false, "raceLines": false, "route": false, "players": false, "trails": false, "markers": false, "compass": false},
                "poiCategories": ["house", "speed_trap", "house"],
                "border": {"width": 5, "color": "#ff8800", "opacity": 0.5},
                "background": {"color": "#fff", "opacity": 0.25},
                "opacity": 0.8
            }
        }));
        assert_eq!((p.style.shape, p.style.layer, p.style.radius), (Shape::Circle, Layer::Above, Some(12.0)));
        assert_eq!(p.style.settings.opacity(), 0.8);
        let mut c = OverlayConfig::default();
        p.style.apply(&mut c);
        assert_eq!(c.map_shape, MapShape::Circle);
        assert_eq!(c.map_layers.tilt.view_mode(), ViewMode::Relief);
        assert_eq!((c.zoom_driving_m, c.zoom_stopped_m, c.map_layers.tilt.angle_deg), (300.0, 800.0, 50.0));
        assert!(c.map_north_up && !c.map_north_up_when_stopped);
        assert!(c.map_layers.image.on && !c.map_layers.roads.on && !c.map_layers.pois.on && !c.map_layers.nav_route.on);
        assert_eq!(c.map_layers.race_lines.mode, RaceLineMode::Off);
        assert!(!c.coop_teammates && !c.coop_trails && !c.coop_waypoints && !c.compass);
        assert_eq!(c.map_layers.pois.categories, ["house", "speed_trap"], "duplicates dropped");
        assert_eq!((c.map_border_width, c.map_border_color, c.map_border_opacity), (5.0, [255, 136, 0], 0.5));
        assert_eq!((c.map_plate_color, c.map_plate_opacity), ([255, 255, 255], 0.25));
    }

    #[test]
    fn one_zoom_is_both_zooms_and_race_lines_on_keep_the_users_mode() {
        let mut c = OverlayConfig::default();
        c.map_layers.race_lines.mode = RaceLineMode::Near;
        ok(json!({"x":0,"y":0,"width":100,"height":100,"settings":{"zoom":200,"layers":{"raceLines":true}}})).style.apply(&mut c);
        assert_eq!((c.zoom_driving_m, c.zoom_stopped_m), (200.0, 200.0));
        assert_eq!(c.map_layers.race_lines.mode, RaceLineMode::Near);
        // The user has them off: "on" means the default mode.
        c.map_layers.race_lines.mode = RaceLineMode::Off;
        ok(json!({"x":0,"y":0,"width":100,"height":100,"settings":{"layers":{"raceLines":true}}})).style.apply(&mut c);
        assert_eq!(c.map_layers.race_lines.mode, RaceLineMode::Current);
    }

    #[test]
    fn numbers_are_clamped_with_a_warning_and_never_rejected_for_size_alone() {
        let p = ok(json!({"x": 1e9, "y": -1e9, "width": 99999, "height": 3, "radius": 5000,
                          "settings": {"zoom": 1, "angle": 200, "opacity": 7, "border": {"width": 1e6, "opacity": -1}}}));
        assert_eq!(p.rect, Rect4 { x: POS_LIMIT, y: -POS_LIMIT, w: 2000.0, h: 20.0 });
        assert_eq!(p.style.radius, Some(2000.0));
        assert_eq!((p.style.settings.zoom, p.style.settings.angle, p.style.settings.opacity), (Some(50.0), Some(80.0), Some(1.0)));
        assert_eq!((p.style.settings.border.width, p.style.settings.border.opacity), (Some(200.0), Some(0.0)));
        assert_eq!(p.warnings.len(), 10, "{:?}", p.warnings);
        assert!(p.warnings.iter().any(|w| w.starts_with("width 99999 is outside 20 to 2000, using 2000")));
    }

    #[test]
    fn what_cannot_be_made_sense_of_is_refused_with_a_message_that_says_what_to_fix() {
        let base = || json!({"x": 0, "y": 0, "width": 100, "height": 100});
        let with = |k: &str, v: Value| {
            let mut b = base();
            b[k] = v;
            b
        };
        assert_eq!(err(json!(3)), "the argument must be an object, got a number");
        assert_eq!(err(json!({"y":0,"width":1,"height":1})), "\"x\" is required (a number of CSS pixels)");
        // NaN / Infinity reach the app as null.
        assert!(err(with("width", Value::Null)).contains("NaN and Infinity arrive as null"));
        assert_eq!(err(with("x", json!("5"))), "x must be a number, got text");
        assert_eq!(err(with("width", json!(-4))), "width must be greater than 0, got -4");
        assert_eq!(err(with("height", json!(0))), "height must be greater than 0, got 0");
        assert_eq!(err(with("radius", json!(-1))), "radius must not be negative, got -1");
        assert_eq!(err(with("shape", json!("hexagon"))), "shape must be one of \"rounded\", \"circle\", got \"hexagon\"");
        assert_eq!(err(with("layer", json!("middle"))), "layer must be one of \"below\", \"above\", got \"middle\"");
        assert_eq!(err(with("layer", json!(1))), "layer must be one of \"below\", \"above\", got a number");
        assert_eq!(err(with("settings", json!([1]))), "settings must be an object, got a list");
        assert_eq!(err(with("settings", json!({"view": "4d"}))), "settings.view must be one of \"flat\", \"tilted\", \"3d\", got \"4d\"");
        assert_eq!(err(with("settings", json!({"zoom": "far"}))), "settings.zoom must be a number, got text");
        assert_eq!(err(with("settings", json!({"layers": {"roads": 1}}))), "settings.layers.roads must be true or false, got a number");
        assert!(err(with("settings", json!({"border": {"color": "red"}}))).starts_with("settings.border.color must be a colour"));
        assert!(err(with("settings", json!({"poiCategories": ["nope"]}))).contains("\"nope\" is not a point-of-interest category"));
        assert!(err(with("settings", json!({"poiCategories": [5]}))).contains("poiCategories[0] must be text"));
        assert!(err(with("settings", json!({"poiCategories": "house"}))).contains("must be a list"));
    }

    #[test]
    fn a_long_list_is_refused_before_it_is_looked_at() {
        let many: Vec<Value> = (0..10_000).map(|_| json!("house")).collect();
        let e = err(json!({"x":0,"y":0,"width":100,"height":100,"settings":{"poiCategories": many}}));
        assert_eq!(e, "settings.poiCategories has 10000 items, at most 64 are allowed");
        // Exactly the limit is fine (the duplicates collapse).
        let ok64: Vec<Value> = (0..64).map(|_| json!("house")).collect();
        assert_eq!(ok(json!({"x":0,"y":0,"width":100,"height":100,"settings":{"poiCategories": ok64}})).style.settings.poi_categories.unwrap(), ["house"]);
    }

    #[test]
    fn unknown_keys_are_warnings_and_the_page_text_in_a_message_is_capped() {
        let p = ok(json!({"x":0,"y":0,"width":100,"height":100,"widht": 5, "settings": {"zom": 1, "layers": {"road": true}, "border": {"colour": "#fff"}}}));
        assert_eq!(p.warnings.len(), 4, "{:?}", p.warnings);
        assert!(p.warnings[0].starts_with("unknown key \"widht\" is ignored (known: x, y, width"));
        assert!(p.warnings.iter().any(|w| w.contains("settings.layers.\"road\"")));
        let long = "x".repeat(500);
        let e = err(json!({"x":0,"y":0,"width":100,"height":100,"shape": long}));
        assert!(e.len() < 120 && e.ends_with("\"..."), "{e}");
        assert!(err(json!({"x":0,"y":0,"width":100,"height":100,"shape": "a\u{1b}[31m"})).contains("a?[31m"));
    }

    fn style(layer: Layer) -> Style {
        Style { shape: Shape::Rounded, radius: None, layer, settings: Settings::default() }
    }

    fn rect(x: f32) -> Rect4 {
        Rect4 { x, y: 0.0, w: 100.0, h: 100.0 }
    }

    #[test]
    fn a_moving_rectangle_keeps_one_style_and_wakes_nobody() {
        let slot = MapSlot::default();
        let t0 = Instant::now();
        assert!(slot.get(t0).is_none());
        assert!(slot.set(rect(0.0), style(Layer::Below), t0), "the first placement wakes the overlay");
        let first = slot.get(t0).unwrap();
        for i in 1..1000 {
            assert!(!slot.set(rect(i as f32), style(Layer::Below), t0), "a moved rectangle needs no wake");
        }
        let last = slot.get(t0).unwrap();
        assert_eq!(last.rect.x, 999.0);
        assert!(Arc::ptr_eq(&first.style, &last.style), "the style is shared, so the overlay can see it did not change");
    }

    #[test]
    fn a_flood_of_style_changes_is_applied_at_most_every_interval_and_the_newest_wins() {
        let slot = MapSlot::default();
        let t0 = Instant::now();
        assert!(slot.set(rect(0.0), style(Layer::Below), t0));
        // A flip every millisecond for a second.
        let mut woken = 0;
        for i in 1..1000u64 {
            let layer = if i % 2 == 0 { Layer::Below } else { Layer::Above };
            if slot.set(rect(i as f32), style(layer), t0 + Duration::from_millis(i)) {
                woken += 1;
            }
            slot.get(t0 + Duration::from_millis(i));
        }
        assert!(woken <= 4, "{woken} style changes applied in one second");
        // The rectangle was never held back.
        assert_eq!(slot.get(t0 + Duration::from_millis(1000)).unwrap().rect.x, 999.0);
        // And a change that waited is applied once its turn comes, with nobody calling `set`.
        let slot = MapSlot::default();
        slot.set(rect(0.0), style(Layer::Below), t0);
        assert!(!slot.set(rect(1.0), style(Layer::Above), t0 + Duration::from_millis(10)));
        assert_eq!(slot.get(t0 + Duration::from_millis(100)).unwrap().style.layer, Layer::Below);
        let late = slot.get(t0 + STYLE_INTERVAL).unwrap();
        assert_eq!((late.style.layer, late.rect.x), (Layer::Above, 1.0));
    }

    #[test]
    fn clear_forgets_everything_including_a_waiting_style() {
        let slot = MapSlot::default();
        let t0 = Instant::now();
        assert!(!slot.clear());
        slot.set(rect(0.0), style(Layer::Below), t0);
        slot.set(rect(1.0), style(Layer::Above), t0 + Duration::from_millis(1));
        assert!(slot.clear());
        assert!(slot.get(t0 + Duration::from_secs(5)).is_none());
        // A new placement after a clear is a first one again (wakes, no waiting).
        assert!(slot.set(rect(2.0), style(Layer::Above), t0 + Duration::from_millis(2)));
        assert_eq!(slot.get(t0).unwrap().style.layer, Layer::Above);
    }
}
