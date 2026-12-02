//! Data on request (plan step I18, D3, D11): roads, POIs, race lines, the navigation route's
//! shape and the power curve of the current car, sent **once** to a theme whose `theme.json`
//! lists the kind in `data`, and again only when its content changed. Reference for theme
//! authors: `docs/themes/data.md`, "Data on request"; design and measurements:
//! `docs/features/themes.md`, "On-request data".
//!
//! Two halves:
//!
//! * **Builders** ([`roads_json`], [`pois_json`], [`race_lines_json`], [`route_json`],
//!   [`power_curves_json`]): internal data to the JSON text of one kind. Built **field by field**
//!   from the internal types, never with `derive(Serialize)` on them (those carry file paths and
//!   other things a theme must not see: D11, "never"); the only free text that reaches a page is
//!   a POI's name slug, which is cleaned to `[A-Za-z0-9_ -]` here, and a co-op player's name.
//! * **[`Statics`]**: the bookkeeping of what was sent. [`Statics::poll`] looks at the current
//!   sources (pure data in, no I/O, no clock reads: `now` is an input) and returns the messages
//!   that are due; [`Statics::reset`] forgets what was sent (the page loaded or reloaded: it has
//!   nothing yet).
//!
//! Numbers are written with one decimal (0.1 m; power, torque and boost with their own), as flat
//! arrays (`[x0, z0, x1, z1, ...]`): a third of the text of `[[x, z], ...]` and faster to parse.
//! A value that is not finite is `null`, like everywhere in the theme data.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::manifest::DataKind;
use crate::gamedata::icons::RaceClass;
use crate::gamedata::racelines::RaceLine;
use crate::gamedata::roadtypes::RoadType;
use crate::listeners::power_capture::{has_fi_boost, PowerCurveSnapshot};
use crate::maprender::data::{MapLayers, PoiLayer, RaceLayer, RoadLayer};
use crate::maprender::style::{POI_CATS, ROAD_DRAW_ORDER};
use crate::nav::{DestSource, NavView};

/// How often [`Statics::poll`] looks at its sources at most (a poll is a few comparisons; the
/// map store's lock is the dearest part).
pub const POLL_EVERY: Duration = Duration::from_millis(250);
/// A changed power curve is sent at most this often: a full-throttle pull adds a point every
/// 100 rpm, and a theme needs the curve, not every step of it.
pub const POWER_EVERY: Duration = Duration::from_secs(2);
/// PSI to bar, the factor of `data.rs` (the same one the Dashboard uses).
const PSI_TO_BAR: f64 = 0.068_947_6;
/// Width of the rpm buckets of the live power capture, in rpm (the app's default step).
pub const POWER_STEP_RPM: u32 = 100;
/// Longest POI name that is sent, characters.
const MAX_NAME: usize = 64;

// ---- number and text writers ---------------------------------------------------------------

/// `v` rounded to `dec` decimals, as short as JSON allows (`12`, `-8540.1`); `null` if not finite.
fn num(out: &mut String, v: f64, dec: u32) {
    if !v.is_finite() {
        out.push_str("null");
        return;
    }
    let k = 10i64.pow(dec);
    let scaled = (v * k as f64).round();
    if scaled.abs() >= 1e15 {
        let _ = write!(out, "{v}"); // far out of any map: the float's own text
        return;
    }
    // Integer arithmetic and no float formatting: this is the hot loop of the big kinds (about
    // 250 000 numbers for the real map), and the float printer was most of the time of a build.
    let n = scaled as i64;
    if n < 0 {
        out.push('-');
    }
    let n = n.unsigned_abs();
    let (int, frac) = (n / k as u64, n % k as u64);
    let _ = write!(out, "{int}");
    if frac != 0 {
        let (mut buf, mut f) = ([b'0'; 8], frac);
        for d in (0..dec as usize).rev() {
            buf[d] = b'0' + (f % 10) as u8;
            f /= 10;
        }
        let mut len = dec as usize;
        while buf[len - 1] == b'0' {
            len -= 1;
        }
        out.push('.');
        out.extend(buf[..len].iter().map(|&b| char::from(b)));
    }
}

/// `[a,b,c]` of numbers.
fn array(out: &mut String, it: impl IntoIterator<Item = f64>, dec: u32) {
    out.push('[');
    for (i, v) in it.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        num(out, v, dec);
    }
    out.push(']');
}

/// A height: 0 means "unknown" in the app's layers (`mesh3d::known_y`), which is `null` here.
fn height(out: &mut String, y: f32) {
    if y.is_finite() && y.abs() > 1e-3 {
        num(out, f64::from(y), 1);
    } else {
        out.push_str("null");
    }
}

fn heights(out: &mut String, ys: impl IntoIterator<Item = f32>) {
    out.push('[');
    for (i, y) in ys.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        height(out, y);
    }
    out.push(']');
}

/// `[x0,z0,x1,z1,...]`.
fn xz(out: &mut String, pts: impl IntoIterator<Item = [f32; 2]>) {
    out.push('[');
    for (i, p) in pts.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        num(out, f64::from(p[0]), 1);
        out.push(',');
        num(out, f64::from(p[1]), 1);
    }
    out.push(']');
}

/// A JSON string (escaped).
fn text(out: &mut String, s: &str) {
    out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "null".into()));
}

/// A POI's name slug as the game files spell it (`carmeet_daikoku`, `SPEEDCAMERA_07`): letters,
/// digits, `_`, `-` and spaces only, at most [`MAX_NAME`] characters. Anything else (a `/` or `:`
/// that would make it look like a path) is dropped, so a name can never carry a path.
fn clean_name(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')).take(MAX_NAME).collect()
}

/// Where a map-kind's data comes from, the page's `source` member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The user's game install.
    Game,
    /// The built-in sample (test mode and screenshots, [`super::fake::sample_map`]).
    Sample,
    /// There is none (no game install, or its files could not be read).
    None,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Game => "game",
            Source::Sample => "sample",
            Source::None => "none",
        }
    }
}

fn head(out: &mut String, source: Source) {
    let _ = write!(out, "{{\"source\":\"{}\"", source.as_str());
}

// ---- roads ---------------------------------------------------------------------------------

/// The name of a road type slot (`RoadLayer::by_type` index): 0 = an edge without a type.
fn slot_name(slot: usize) -> &'static str {
    match u8::try_from(slot).ok().and_then(RoadType::from_index) {
        Some(t) => t.name(),
        None => "unset",
    }
}

/// The roads **as the app's own maps draw them** (D52: turnarounds are never drawn, so never
/// sent): chains per type in the app's draw order, bottom to top (`ROAD_DRAW_ORDER`), then the jump
/// lines. A jump line is a line of two points, take-off first.
pub fn roads_json(roads: &RoadLayer, source: Source) -> String {
    let mut out = String::with_capacity(roads.vertices() * 24 + 256);
    head(&mut out, source);
    out.push_str(",\"lines\":[");
    let mut first = true;
    let mut sep = |out: &mut String| {
        if !std::mem::take(&mut first) {
            out.push(',');
        }
    };
    for &slot in &ROAD_DRAW_ORDER {
        for c in &roads.by_type[slot] {
            sep(&mut out);
            let _ = write!(out, "{{\"type\":\"{}\",\"points\":", slot_name(slot));
            xz(&mut out, c.pts.iter().copied());
            out.push_str(",\"heights\":");
            heights(&mut out, c.y.iter().copied());
            out.push('}');
        }
    }
    for j in &roads.jumps {
        sep(&mut out);
        out.push_str("{\"type\":\"jump\",\"points\":");
        xz(&mut out, [[j[0], j[1]], [j[3], j[4]]]);
        out.push_str(",\"heights\":");
        heights(&mut out, [j[2], j[5]]);
        out.push('}');
    }
    out.push_str("]}");
    out
}

// ---- points of interest --------------------------------------------------------------------

/// Every POI the app has a category for (the ~40 of `style::POI_CATS`, minus those off the map):
/// category id, name slug, position, the game's own number and a gate line for traps and zones.
/// No icon (D11).
pub fn pois_json(pois: &PoiLayer, source: Source) -> String {
    let mut out = String::with_capacity(pois.items.len() * 96 + 256);
    head(&mut out, source);
    out.push_str(",\"items\":[");
    for (i, p) in pois.items.iter().enumerate() {
        let Some(cat) = pois.cat.get(i).and_then(|&c| POI_CATS.get(usize::from(c))) else { continue };
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "{{\"category\":\"{}\",\"name\":", cat.id);
        text(&mut out, &clean_name(&p.name));
        out.push_str(",\"number\":");
        if p.n == 0 {
            out.push_str("null");
        } else {
            let _ = write!(out, "{}", p.n);
        }
        out.push_str(",\"x\":");
        num(&mut out, f64::from(p.x), 1);
        out.push_str(",\"y\":");
        height(&mut out, p.y);
        out.push_str(",\"z\":");
        num(&mut out, f64::from(p.z), 1);
        out.push_str(",\"gate\":");
        match p.gate {
            Some([l, r]) => xz(&mut out, [l, r]),
            None => out.push_str("null"),
        }
        out.push('}');
    }
    out.push_str("]}");
    out
}

// ---- race lines ----------------------------------------------------------------------------

fn class_name(c: RaceClass) -> &'static str {
    match c {
        RaceClass::AsphaltP2p => "asphaltP2p",
        RaceClass::AsphaltCircuit => "asphaltCircuit",
        RaceClass::CrosscountryP2p => "crosscountryP2p",
        RaceClass::CrosscountryCircuit => "crosscountryCircuit",
        RaceClass::MixedsurfaceP2p => "mixedsurfaceP2p",
        RaceClass::MixedsurfaceCircuit => "mixedsurfaceCircuit",
        RaceClass::Dragracing => "dragracing",
        RaceClass::Streetracing => "streetracing",
        RaceClass::Touge => "touge",
        RaceClass::MidnightBattle => "midnightBattle",
    }
}

fn point3(out: &mut String, p: [f32; 3]) {
    out.push_str("{\"x\":");
    num(out, f64::from(p[0]), 1);
    out.push_str(",\"y\":");
    height(out, p[1]);
    out.push_str(",\"z\":");
    num(out, f64::from(p[2]), 1);
    out.push('}');
}

fn race_line(out: &mut String, l: &RaceLine, class: Option<RaceClass>) {
    let _ = write!(out, "{{\"id\":{},\"circuit\":{},\"closed\":{},\"class\":", l.route, l.circuit, l.closed);
    match class {
        Some(c) => {
            let _ = write!(out, "\"{}\"", class_name(c));
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"lengthMeters\":");
    num(out, l.length_m, 1);
    out.push_str(",\"start\":");
    point3(out, l.start);
    out.push_str(",\"finish\":");
    point3(out, l.finish);
    out.push_str(",\"points\":");
    xz(out, l.pts.iter().copied());
    out.push_str(",\"heights\":");
    heights(out, l.y.iter().copied());
    out.push('}');
}

/// The race lines the app has (170 on the real map): the id is the game's route number (the same
/// as a race pin POI's `number`), `class` the kind of race when the road-type data says (`null`
/// otherwise), then length, start and finish and the centre line every 5 m.
pub fn race_lines_json(races: &RaceLayer, classes: &std::collections::HashMap<u32, RaceClass>, source: Source) -> String {
    let n: usize = races.lines.iter().map(|l| l.pts.len()).sum();
    let mut out = String::with_capacity(n * 24 + 256);
    head(&mut out, source);
    out.push_str(",\"items\":[");
    for (i, l) in races.lines.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        race_line(&mut out, l, classes.get(&l.route).copied());
    }
    out.push_str("]}");
    out
}

// ---- the navigation route ------------------------------------------------------------------

/// The route's shape and where it goes, as one object; the parts are `null` while there is no
/// route (idle, in a race, arrived, ...). `rev` is the route's number (the app's `NavLine::rev`,
/// 0 without a line): `data.nav.routeRev` carries the same number, so a data object can be matched
/// with the route it belongs to. **No join codes, no room codes, no addresses** (D11): the
/// destination has a position, whether a teammate set it, and that teammate's name (which
/// `data.nav.sharedBy` shows too).
pub fn route_json(nav: &NavView, sample: bool) -> String {
    let mut out = String::with_capacity(512);
    let _ = write!(out, "{{\"source\":\"{}\",\"rev\":{},\"destination\":", if sample { "sample" } else { "game" }, nav.line.as_ref().map_or(0, |l| l.rev));
    match &nav.dest {
        Some(d) => {
            out.push_str("{\"x\":");
            num(&mut out, f64::from(d.x), 1);
            out.push_str(",\"z\":");
            num(&mut out, f64::from(d.z), 1);
            match &d.source {
                DestSource::Local => out.push_str(",\"source\":\"local\",\"sharedBy\":null}"),
                DestSource::Shared { setter, .. } => {
                    out.push_str(",\"source\":\"shared\",\"sharedBy\":");
                    text(&mut out, setter);
                    out.push('}');
                }
            }
        }
        None => out.push_str("null"),
    }
    match &nav.line {
        Some(l) => {
            out.push_str(",\"totalMeters\":");
            num(&mut out, f64::from(nav.total_m), 1);
            out.push_str(",\"points\":");
            xz(&mut out, l.pts.iter().copied());
            out.push_str(",\"heights\":");
            heights(&mut out, l.y.iter().copied());
            out.push_str(",\"types\":[");
            for (i, &k) in l.seg_kind.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "\"{}\"", slot_name(usize::from(k)));
            }
            out.push(']');
        }
        None => out.push_str(",\"totalMeters\":null,\"points\":null,\"heights\":null,\"types\":null"),
    }
    out.push('}');
    out
}

// ---- power curves --------------------------------------------------------------------------

/// What a curve is made from.
pub struct PowerState {
    /// The game's id of the car the curve is for (`null` before the first packet named one).
    pub ordinal: Option<i32>,
    pub curve: PowerCurveSnapshot,
    /// Forced induction was seen for this car (`PowerCapture::fi_detected`).
    pub forced_induction: bool,
    /// The built-in sample curve (test mode), not a recording.
    pub sample: bool,
}

/// The curve of the current car: what the app recorded during full-throttle runs, one point per
/// rpm bucket (the highest value seen in it), as arrays of the same length. Power in PS and kW and
/// torque in Nm as `data.units` says (always); boost in the user's unit, `null` for a car without
/// forced induction. Empty arrays while nothing was recorded.
pub fn power_curves_json(p: &PowerState, use_bar: bool) -> String {
    let c = &p.curve;
    // The three series are written together, bucket for bucket (`PowerCapture::update`), so they
    // have the same rpm values; take the shortest if they ever do not.
    let n = c.power_series.len().min(c.torque_series.len()).min(c.boost_series.len());
    let mut out = String::with_capacity(n * 48 + 256);
    let _ = write!(out, "{{\"source\":\"{}\",\"carOrdinal\":", if p.sample { "sample" } else { "game" });
    match p.ordinal {
        Some(o) => {
            let _ = write!(out, "{o}");
        }
        None => out.push_str("null"),
    }
    let fi = p.forced_induction || has_fi_boost(&c.boost_series);
    let _ = write!(out, ",\"stepRpm\":{POWER_STEP_RPM},\"forcedInduction\":{fi},\"boostUnit\":\"{}\",\"rpm\":", if use_bar { "bar" } else { "PSI" });
    array(&mut out, c.power_series[..n].iter().map(|p| p[0]), 0);
    out.push_str(",\"power\":");
    array(&mut out, c.power_series[..n].iter().map(|p| p[1]), 1);
    out.push_str(",\"powerKw\":");
    array(&mut out, c.power_series[..n].iter().map(|p| p[1] * 0.735_499), 1);
    out.push_str(",\"torque\":");
    array(&mut out, c.torque_series[..n].iter().map(|p| p[1]), 1);
    out.push_str(",\"boost\":");
    if fi {
        array(&mut out, c.boost_series[..n].iter().map(|p| if use_bar { p[1] * PSI_TO_BAR } else { p[1] }), 2);
    } else {
        out.push_str("null");
    }
    out.push('}');
    out
}

// ---- what was sent -------------------------------------------------------------------------

/// The map data as the sources see it right now.
#[derive(Clone)]
pub enum MapState {
    /// The first load is running: nothing is sent yet (a theme gets the data when it is there,
    /// not an empty answer that is replaced a second later).
    Loading,
    /// No game install, or its files could not be read.
    None,
    Game(Arc<MapLayers>),
    Sample(Arc<MapLayers>),
}

impl MapState {
    fn key(&self) -> Option<MapKey> {
        match self {
            MapState::Loading => None,
            MapState::None => Some(MapKey { source: 0, rev: 0 }),
            MapState::Game(l) => Some(MapKey { source: 1, rev: l.rev }),
            MapState::Sample(_) => Some(MapKey { source: 2, rev: 0 }),
        }
    }

    fn layers_and_source(&self) -> Option<(&Arc<MapLayers>, Source)> {
        match self {
            MapState::Game(l) => Some((l, Source::Game)),
            MapState::Sample(l) => Some((l, Source::Sample)),
            MapState::Loading | MapState::None => None,
        }
    }

    /// The data, when there is any (game or sample).
    pub fn layers(&self) -> Option<&Arc<MapLayers>> {
        self.layers_and_source().map(|(l, _)| l)
    }
}

/// The map data for a page that asked for `kinds`. `fake` = test mode or a screenshot: the
/// built-in sample, unless `--real-map` was given (`testmode::real_map`). Otherwise the store's
/// data (reading it starts on the first call). A page that wants none of roads, POIs and race
/// lines gets `None` and costs nothing: the map is not even loaded for it.
pub fn map_state(kinds: &[DataKind], fake: bool) -> MapState {
    if !kinds.iter().any(|k| matches!(k, DataKind::Roads | DataKind::Pois | DataKind::RaceLines)) {
        return MapState::None;
    }
    if fake && !super::testmode::real_map() {
        return MapState::Sample(super::fake::sample_map());
    }
    let l = crate::maprender::layers();
    match (l.data, l.status) {
        (Some(d), _) => MapState::Game(d),
        (None, crate::maprender::LayerStatus::Loading) => MapState::Loading,
        (None, _) => MapState::None,
    }
}

/// What the map kinds were sent for: the store's revision of the data (it moves when the game
/// data is read again and when the road types change; the same revision for all three kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MapKey {
    source: u8,
    rev: u64,
}

/// The route as it was sent: the line's number and the destination (so a destination that was set
/// while no route exists yet is sent too, and a cleared one).
#[derive(Debug, Clone, PartialEq)]
struct RouteKey {
    rev: u64,
    dest: Option<(f32, f32, Option<String>)>,
}

/// The power curve as it was sent: car, unit, and a signature of the numbers.
#[derive(Debug, Clone, PartialEq)]
struct PowerKey {
    ordinal: Option<i32>,
    use_bar: bool,
    sample: bool,
    fi: bool,
    n: usize,
    sum: u64,
}

/// Everything a poll looks at.
pub struct Sources<'a> {
    pub map: &'a MapState,
    pub nav: &'a NavView,
    pub power: &'a PowerState,
    pub use_bar: bool,
    /// The route is the script's (test mode), not the user's.
    pub route_sample: bool,
}

/// Which kinds were sent for which content. One per running page; [`Statics::reset`] when the page
/// (re)loads.
#[derive(Default)]
pub struct Statics {
    last_poll: Option<Instant>,
    roads: Option<MapKey>,
    pois: Option<MapKey>,
    race_lines: Option<MapKey>,
    route: Option<RouteKey>,
    power: Option<PowerKey>,
    power_sent_at: Option<Instant>,
}

impl Statics {
    /// The page has nothing: the next poll sends every kind again.
    pub fn reset(&mut self) {
        *self = Statics::default();
    }

    /// Is a poll at `now` going to look at anything? (Cheap: the caller builds the sources only
    /// when it is.)
    pub fn due(&self, kinds: &[DataKind], now: Instant) -> bool {
        !kinds.is_empty() && self.last_poll.is_none_or(|t| now.duration_since(t) >= POLL_EVERY)
    }

    /// The messages due now, in the order roads, pois, raceLines, route, powerCurves. Only kinds in
    /// `kinds` are ever looked at, so a theme that did not ask gets nothing and costs nothing.
    pub fn poll(&mut self, kinds: &[DataKind], src: &Sources, now: Instant) -> Vec<(DataKind, String)> {
        let mut due = Vec::new();
        if !self.due(kinds, now) {
            return due;
        }
        self.last_poll = Some(now);
        let want = |k: DataKind| kinds.contains(&k);
        if let Some(key) = src.map.key() {
            let layers = src.map.layers_and_source();
            let none = || (Source::None, None::<&Arc<MapLayers>>);
            let (source, l) = layers.map_or_else(none, |(l, s)| (s, Some(l)));
            if want(DataKind::Roads) && self.roads != Some(key) {
                self.roads = Some(key);
                due.push((DataKind::Roads, l.map_or_else(|| roads_json(&RoadLayer::default(), source), |l| roads_json(&l.roads, source))));
            }
            if want(DataKind::Pois) && self.pois != Some(key) {
                self.pois = Some(key);
                due.push((DataKind::Pois, l.map_or_else(|| pois_json(&PoiLayer::default(), source), |l| pois_json(&l.pois, source))));
            }
            if want(DataKind::RaceLines) && self.race_lines != Some(key) {
                self.race_lines = Some(key);
                due.push((
                    DataKind::RaceLines,
                    l.map_or_else(|| race_lines_json(&RaceLayer::default(), &Default::default(), source), |l| race_lines_json(&l.races, &l.race_class, source)),
                ));
            }
        }
        if want(DataKind::Route) {
            let key = RouteKey {
                rev: src.nav.line.as_ref().map_or(0, |l| l.rev),
                dest: src.nav.dest.as_ref().map(|d| (d.x, d.z, if let DestSource::Shared { setter, .. } = &d.source { Some(setter.clone()) } else { None })),
            };
            if self.route.as_ref() != Some(&key) {
                self.route = Some(key);
                due.push((DataKind::Route, route_json(src.nav, src.route_sample)));
            }
        }
        if want(DataKind::PowerCurves) {
            let c = &src.power.curve;
            let sum = c.power_series.iter().chain(&c.torque_series).chain(&c.boost_series).map(|p| p[0] + p[1]).sum::<f64>();
            let key = PowerKey {
                ordinal: src.power.ordinal,
                use_bar: src.use_bar,
                sample: src.power.sample,
                fi: src.power.forced_induction,
                n: c.power_series.len(),
                sum: sum.to_bits(),
            };
            let new_car = self.power.as_ref().is_some_and(|k| k.ordinal != key.ordinal);
            let calm = self.power_sent_at.is_none_or(|t| now.duration_since(t) >= POWER_EVERY);
            if self.power.as_ref() != Some(&key) && (calm || new_car) {
                self.power = Some(key);
                self.power_sent_at = Some(now);
                due.push((DataKind::PowerCurves, power_curves_json(src.power, src.use_bar)));
            }
        }
        due
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::htmltheme::doc_check::{documented_rows, named_paths, paths};
    use crate::htmltheme::fake;
    use crate::maprender::data::Chain;
    use crate::nav::{Dest, NavLine, NavStatus};
    use serde_json::Value;
    use std::collections::BTreeSet;

    fn nav(rev: u64) -> NavView {
        NavView {
            status: NavStatus::Ok,
            dest: Some(Dest { x: 10.04, z: -20.0, source: DestSource::Shared { setter: "Mate".into(), hue: 10.0 }, prefs: Default::default() }),
            line: Some(Arc::new(NavLine { rev, pts: vec![[0.0, 0.0], [1.26, 1.0], [2.0, 3.0]], y: vec![0.0, 5.0, 6.0], seg_kind: vec![1, 7] })),
            total_m: 900.04,
            ..Default::default()
        }
    }

    fn power(n: usize) -> PowerState {
        let mut curve = fake::power_curve();
        curve.power_series.truncate(n);
        curve.torque_series.truncate(n);
        curve.boost_series.truncate(n);
        PowerState { ordinal: Some(1731), curve, forced_induction: true, sample: true }
    }

    fn all() -> Vec<DataKind> {
        DataKind::ALL.to_vec()
    }

    /// Every kind built from the sample map, as (kind, parsed JSON).
    fn built() -> Vec<(DataKind, Value)> {
        let m = fake::sample_map();
        let texts = [
            (DataKind::Roads, roads_json(&m.roads, Source::Sample)),
            (DataKind::Pois, pois_json(&m.pois, Source::Sample)),
            (DataKind::RaceLines, race_lines_json(&m.races, &m.race_class, Source::Sample)),
            (DataKind::Route, route_json(&nav(3), true)),
            (DataKind::PowerCurves, power_curves_json(&power(80), true)),
        ];
        texts.into_iter().map(|(k, t)| (k, serde_json::from_str(&t).unwrap_or_else(|e| panic!("{k:?} is not JSON: {e}\n{t}")))).collect()
    }

    // ---- writers -------------------------------------------------------------------------

    #[test]
    fn numbers_are_short_and_finite() {
        let n = |v: f64, d: u32| {
            let mut s = String::new();
            num(&mut s, v, d);
            s
        };
        assert_eq!(n(1.0, 1), "1");
        assert_eq!(n(-8540.04, 1), "-8540");
        assert_eq!(n(12.34, 1), "12.3");
        assert_eq!(n(-0.04, 1), "0");
        assert_eq!(n(f64::NAN, 1), "null");
        assert_eq!(n(f64::INFINITY, 1), "null");
        assert_eq!(n(0.0123, 2), "0.01");
        assert_eq!(n(1.05, 2), "1.05");
        assert_eq!(n(-0.3, 1), "-0.3");
        assert_eq!(n(-8540.96, 1), "-8541");
        assert_eq!(n(-8540.84, 1), "-8540.8");
        assert_eq!(n(100.0, 2), "100");
        assert_eq!(n(7100.0, 0), "7100");
        assert_eq!(n(1.0e16, 1), "10000000000000000");
        let mut s = String::new();
        height(&mut s, 0.0);
        height(&mut s, 12.34);
        assert_eq!(s, "null12.3", "0 means unknown");
    }

    #[test]
    fn names_cannot_carry_paths() {
        assert_eq!(clean_name("carmeet_daikoku-2 x"), "carmeet_daikoku-2 x");
        assert_eq!(clean_name("C:\\Users\\bob\\x.png"), "CUsersbobxpng");
        assert_eq!(clean_name("../../etc/passwd"), "etcpasswd");
        assert_eq!(clean_name("ws://host:1"), "wshost1");
        assert!(clean_name(&"a".repeat(500)).len() <= MAX_NAME);
    }

    // ---- builders --------------------------------------------------------------------------

    #[test]
    fn every_kind_is_an_object_with_its_source() {
        for (k, v) in built() {
            assert!(v.is_object(), "{k:?}");
            assert_eq!(v["source"].as_str().unwrap(), "sample", "{k:?}");
        }
        assert!(roads_json(&RoadLayer::default(), Source::None).contains("\"source\":\"none\""));
    }

    #[test]
    fn roads_come_in_draw_order_without_turnarounds() {
        let v = &built()[0].1;
        let lines = v["lines"].as_array().unwrap();
        assert!(lines.len() > 8);
        let known = ["road", "offroad", "other", "trail", "crosscountry", "tunnel", "jump", "highway", "unset"];
        for l in lines {
            let t = l["type"].as_str().unwrap();
            assert!(known.contains(&t), "{t}");
            assert_eq!(l["points"].as_array().unwrap().len(), 2 * l["heights"].as_array().unwrap().len(), "x,z per point, one height per point");
        }
        assert!(lines.iter().any(|l| l["type"] == "jump" && l["points"].as_array().unwrap().len() == 4));
        // The app's draw order: tunnel under road under highway under jump lines.
        let order: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
        let first = |t: &str| order.iter().position(|x| *x == t).unwrap();
        assert!(first("tunnel") < first("road") && first("road") < first("highway") && first("highway") < first("jump"));
        // Turnarounds are never sent (the layer may hold them).
        let mut roads = RoadLayer::default();
        roads.by_type[9].push(Chain::new(vec![[0.0, 0.0], [5.0, 5.0]], vec![1.0, 1.0]));
        assert!(!roads_json(&roads, Source::Game).contains("turnaround"));
        assert!(roads_json(&roads, Source::Game).contains("\"lines\":[]"));
    }

    #[test]
    fn pois_have_known_categories_and_gates() {
        let v = &built()[1].1;
        let items = v["items"].as_array().unwrap();
        assert_eq!(items.len(), 9);
        let ids: BTreeSet<&str> = POI_CATS.iter().map(|c| c.id).collect();
        for p in items {
            assert!(ids.contains(p["category"].as_str().unwrap()), "{p}");
        }
        let trap = items.iter().find(|p| !p["gate"].is_null()).expect("a POI with a gate");
        assert_eq!(trap["gate"].as_array().unwrap().len(), 4, "left x, z then right x, z");
    }

    #[test]
    fn race_lines_carry_id_class_and_shape() {
        let v = &built()[2].1;
        let l = &v["items"][0];
        assert_eq!(l["id"], fake::SAMPLE_RACE_ID);
        assert_eq!(l["class"], "asphaltCircuit");
        assert_eq!(l["circuit"], true);
        assert_eq!(l["points"].as_array().unwrap().len(), 2 * l["heights"].as_array().unwrap().len());
        assert!(l["lengthMeters"].as_f64().unwrap() > 400.0);
        assert!(l["start"]["x"].is_number() && l["finish"]["z"].is_number());
    }

    #[test]
    fn route_is_null_without_a_line_and_has_no_codes() {
        let v = &built()[3].1;
        assert_eq!(v["rev"], 3);
        assert_eq!(v["destination"]["source"], "shared");
        assert_eq!(v["destination"]["sharedBy"], "Mate");
        assert_eq!(v["types"], serde_json::json!(["road", "jump"]));
        assert_eq!(v["totalMeters"], 900);
        let idle: Value = serde_json::from_str(&route_json(&NavView::default(), false)).unwrap();
        assert_eq!(idle["rev"], 0);
        assert!(idle["destination"].is_null() && idle["points"].is_null() && idle["types"].is_null());
        assert_eq!(idle["source"], "game");
    }

    #[test]
    fn power_curve_arrays_are_equally_long_and_boost_follows_the_unit() {
        let p = power(80);
        let bar: Value = serde_json::from_str(&power_curves_json(&p, true)).unwrap();
        let psi: Value = serde_json::from_str(&power_curves_json(&p, false)).unwrap();
        let n = bar["rpm"].as_array().unwrap().len();
        assert_eq!(n, p.curve.power_series.len());
        for k in ["power", "powerKw", "torque", "boost"] {
            assert_eq!(bar[k].as_array().unwrap().len(), n, "{k}");
        }
        assert_eq!((bar["boostUnit"].as_str(), psi["boostUnit"].as_str()), (Some("bar"), Some("PSI")));
        let (b, s) = (bar["boost"][n - 1].as_f64().unwrap(), psi["boost"][n - 1].as_f64().unwrap());
        assert!((s * 0.0689476 - b).abs() < 0.01, "{s} PSI is {b} bar");
        // A car without forced induction has no boost curve.
        let mut na = power(80);
        na.forced_induction = false;
        na.curve.boost_series.iter_mut().for_each(|p| p[1] = 0.0);
        let v: Value = serde_json::from_str(&power_curves_json(&na, true)).unwrap();
        assert!(v["boost"].is_null() && v["forcedInduction"] == false);
        // Nothing recorded: empty arrays, not an error.
        let empty: Value = serde_json::from_str(&power_curves_json(&power(0), true)).unwrap();
        assert_eq!(empty["rpm"], serde_json::json!([]));
    }

    #[test]
    fn sample_data_is_deterministic() {
        let a = fake::sample_map();
        let b = fake::build_sample_map_for_test();
        assert_eq!(roads_json(&a.roads, Source::Sample), roads_json(&b.roads, Source::Sample));
        assert_eq!(pois_json(&a.pois, Source::Sample), pois_json(&b.pois, Source::Sample));
        assert_eq!(race_lines_json(&a.races, &a.race_class, Source::Sample), race_lines_json(&b.races, &b.race_class, Source::Sample));
    }

    // ---- the docs --------------------------------------------------------------------------

    /// Every field of every kind has a table row in `docs/themes/data.md` (first cell
    /// `` `kind.path` ``), and every `kind.path` the doc names exists.
    #[test]
    fn every_field_of_every_kind_is_documented() {
        let rows = documented_rows();
        let mut real = BTreeSet::new();
        for (k, v) in built() {
            paths(&v, k.as_str(), &mut real);
            real.insert(k.as_str().to_string());
        }
        let missing: Vec<&String> = real.iter().filter(|p| !rows.contains(*p)).collect();
        assert!(missing.is_empty(), "fields without a table row in docs/themes/data.md (first cell `path`): {missing:#?}");
        let roots: Vec<&str> = DataKind::ALL.iter().map(|k| k.as_str()).collect();
        // `raceLines.items[]` in prose names the list's elements.
        let stale: Vec<String> = named_paths(&roots).into_iter().filter(|p| !real.contains(p) && !real.contains(p.trim_end_matches("[]"))).collect();
        assert!(stale.is_empty(), "docs/themes/data.md names fields that no kind has: {stale:#?}");
    }

    #[test]
    fn the_kind_names_are_the_pages() {
        let js = include_str!("../../assets/theme-api/forza.js");
        let list = DataKind::ALL.iter().map(|k| format!("\"{}\"", k.as_str())).collect::<Vec<_>>().join(", ");
        assert!(js.contains(&format!("const REQUESTABLE = [{list}];")), "forza.js REQUESTABLE must be [{list}]");
        for k in DataKind::ALL {
            assert!(js.contains(&format!("get {}() {{", k.as_str())), "forza.{} getter", k.as_str());
        }
    }

    // ---- never ------------------------------------------------------------------------------

    /// Over everything a page can be sent: no path, address, code or user name. The markers are
    /// planted where such a value could ride along (a POI's name; the teammate's name is meant to be
    /// there).
    #[test]
    fn nothing_private_is_sent() {
        let hostile = |n: &str| crate::gamedata::poi::Poi {
            kind: crate::gamedata::poi::PoiKind::House,
            x: 1.0,
            z: 2.0,
            y: 3.0,
            name: n.into(),
            n: 0,
            gate: None,
        };
        let pois = PoiLayer::from_items([hostile("/home/bob/.steam/steamapps/x.json"), hostile("C:\\Users\\bob\\AppData"), hostile("wss://host/room/JOINCODE")]);
        // The names keep letters and digits only: no separator that would make one a path or an address.
        let v: Value = serde_json::from_str(&pois_json(&pois, Source::Game)).unwrap();
        for p in v["items"].as_array().unwrap() {
            let name = p["name"].as_str().unwrap();
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || "_- ".contains(c)), "{name}");
        }
        let m = fake::sample_map();
        let mut texts = vec![
            roads_json(&m.roads, Source::Game),
            race_lines_json(&m.races, &m.race_class, Source::Game),
            route_json(&nav(1), false),
            power_curves_json(&power(80), false),
        ];
        texts.extend(built().iter().map(|(_, v)| v.to_string()));
        for t in &texts {
            for marker in ["/home/", "\\", "://", "steam", "JOINCODE", "AppData", "Users", ".json", "127.0.0.1", "bob", ".png", ".owt"] {
                assert!(!t.contains(marker), "{marker} leaked: {}", &t[..t.len().min(300)]);
            }
            fn walk(v: &Value, bad: &mut Vec<String>) {
                match v {
                    Value::String(t) if t.starts_with('/') || t.contains(":\\") || t.contains("://") => bad.push(t.clone()),
                    Value::Array(a) => a.iter().for_each(|x| walk(x, bad)),
                    Value::Object(m) => m.values().for_each(|x| walk(x, bad)),
                    _ => {}
                }
            }
            let mut bad = Vec::new();
            walk(&serde_json::from_str(t).unwrap(), &mut bad);
            assert!(bad.is_empty(), "{bad:?}");
        }
        assert!(texts[2].contains("Mate"), "the teammate's name is meant to be there");
    }

    // ---- when it is sent ---------------------------------------------------------------------

    fn poll(st: &mut Statics, kinds: &[DataKind], map: &MapState, nav: &NavView, power: &PowerState, at: Instant) -> Vec<DataKind> {
        let src = Sources { map, nav, power, use_bar: true, route_sample: true };
        st.poll(kinds, &src, at).into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn each_kind_once_then_only_on_change() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let (m, n, p) = (MapState::Sample(fake::sample_map()), nav(1), power(80));
        let mut st = Statics::default();
        assert_eq!(poll(&mut st, &all(), &m, &n, &p, ms(0)), all(), "everything at the first poll, in this order");
        assert!(poll(&mut st, &all(), &m, &n, &p, ms(100)).is_empty());
        for i in 1..40 {
            assert!(poll(&mut st, &all(), &m, &n, &p, ms(i * 300)).is_empty(), "nothing changed (poll {i})");
        }
        // A new route: the route only.
        assert_eq!(poll(&mut st, &all(), &m, &nav(2), &p, ms(20_000)), [DataKind::Route]);
        // The destination moved while the line is still the same number: the route again.
        let mut n3 = nav(2);
        n3.dest.as_mut().unwrap().x = 99.0;
        assert_eq!(poll(&mut st, &all(), &m, &n3, &p, ms(21_000)), [DataKind::Route]);
        // The route went away (arrived, cleared).
        assert_eq!(poll(&mut st, &all(), &m, &NavView::default(), &p, ms(22_000)), [DataKind::Route]);
        // Progress along the same route is not a change.
        let mut n4 = nav(5);
        assert_eq!(poll(&mut st, &all(), &m, &n4, &p, ms(23_000)), [DataKind::Route]);
        n4.progress.seg = 1;
        n4.remaining_m = 3.0;
        assert!(poll(&mut st, &all(), &m, &n4, &p, ms(24_000)).is_empty());
    }

    #[test]
    fn the_map_kinds_follow_the_stores_revision() {
        let t0 = Instant::now();
        let (n, p) = (nav(1), power(80));
        let layers = |rev: u64| {
            let mut l = (*fake::sample_map()).clone();
            l.rev = rev;
            Arc::new(l)
        };
        let mut st = Statics::default();
        let map_kinds = [DataKind::Roads, DataKind::Pois, DataKind::RaceLines];
        assert!(poll(&mut st, &map_kinds, &MapState::Loading, &n, &p, t0).is_empty(), "nothing while the first load runs");
        assert_eq!(poll(&mut st, &map_kinds, &MapState::Game(layers(1)), &n, &p, t0 + Duration::from_secs(1)), map_kinds);
        assert!(poll(&mut st, &map_kinds, &MapState::Game(layers(1)), &n, &p, t0 + Duration::from_secs(2)).is_empty());
        // The data was read again (new season / road types saved): all three, once.
        assert_eq!(poll(&mut st, &map_kinds, &MapState::Game(layers(2)), &n, &p, t0 + Duration::from_secs(3)), map_kinds);
        assert!(poll(&mut st, &map_kinds, &MapState::Game(layers(2)), &n, &p, t0 + Duration::from_secs(4)).is_empty());
        // The install went away: empty lists with source "none", once.
        let src = Sources { map: &MapState::None, nav: &n, power: &p, use_bar: true, route_sample: false };
        let out = st.poll(&map_kinds, &src, t0 + Duration::from_secs(5));
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|(_, j)| j.contains("\"source\":\"none\"")));
    }

    #[test]
    fn a_reset_sends_everything_again_once() {
        let t0 = Instant::now();
        let (m, n, p) = (MapState::Sample(fake::sample_map()), nav(1), power(80));
        let mut st = Statics::default();
        assert_eq!(poll(&mut st, &all(), &m, &n, &p, t0).len(), 5);
        st.reset(); // the page reloaded
        assert_eq!(poll(&mut st, &all(), &m, &n, &p, t0 + Duration::from_secs(1)), all());
        assert!(poll(&mut st, &all(), &m, &n, &p, t0 + Duration::from_secs(2)).is_empty());
    }

    #[test]
    fn a_theme_that_asked_for_nothing_gets_nothing() {
        let t0 = Instant::now();
        let (m, n, p) = (MapState::Sample(fake::sample_map()), nav(1), power(80));
        let mut st = Statics::default();
        assert!(!st.due(&[], t0));
        assert!(poll(&mut st, &[], &m, &n, &p, t0).is_empty());
        // Only what it asked for.
        assert_eq!(poll(&mut st, &[DataKind::Route], &m, &n, &p, t0 + Duration::from_secs(1)), [DataKind::Route]);
        assert_eq!(poll(&mut st, &[DataKind::PowerCurves], &m, &n, &p, t0 + Duration::from_secs(2)), [DataKind::PowerCurves]);
    }

    #[test]
    fn a_growing_power_curve_is_sent_at_most_every_two_seconds() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let (m, n) = (MapState::None, nav(1));
        let k = [DataKind::PowerCurves];
        let mut st = Statics::default();
        assert_eq!(poll(&mut st, &k, &m, &n, &power(10), ms(0)), k);
        assert!(poll(&mut st, &k, &m, &n, &power(11), ms(500)).is_empty(), "too soon");
        assert!(poll(&mut st, &k, &m, &n, &power(12), ms(1500)).is_empty(), "too soon");
        assert_eq!(poll(&mut st, &k, &m, &n, &power(12), ms(2300)), k, "the latest state once the pause is over");
        assert!(poll(&mut st, &k, &m, &n, &power(12), ms(9000)).is_empty());
        // A new car is not made to wait.
        let mut other = power(12);
        other.ordinal = Some(5);
        assert_eq!(poll(&mut st, &k, &m, &n, &other, ms(9300)), k);
    }
}
