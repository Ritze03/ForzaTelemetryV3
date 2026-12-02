//! The control channel, pure part: parsing the app's command lines (stdin), formatting the
//! helper's message lines (stdout), and the rate limit for page-driven messages. No CEF types
//! here, so it is unit-tested. The exact protocol is in `docs/features/themes.md`, "Helper
//! protocol".

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::json;

/// The theme API version the helper reports in `ready`; `forza.js` carries the same text as
/// `forza.version` (a test keeps the two equal).
pub const API_VERSION: &str = "1.3";

/// The kinds of on-request data a `static` command may carry (`theme.json` `data`, D11): the same
/// five names as `forza.js` and the app's manifest (`htmltheme::manifest::DataKind`; a test in the
/// app keeps the lists equal).
pub const STATIC_KINDS: [&str; 5] = ["roads", "pois", "raceLines", "route", "powerCurves"];

/// Largest `forza.call` message the helper accepts from a page (the whole JSON text).
pub const MAX_CALL: usize = 256 * 1024;

/// One command from the app.
#[derive(Debug, PartialEq)]
pub enum Cmd {
    /// A data frame: the raw JSON text of its `d` member.
    Data(String),
    /// New view size in CSS px and the device scale (1.0 when the line has none): the picture is
    /// `ceil(w * scale)` x `ceil(h * scale)` px.
    Resize(i32, i32, f32),
    Pause,
    Resume,
    Reload,
    Quit,
    /// The theme's settings, as the text `{"rev":N,"s":{...}}` the page's script reads. Latest
    /// wins, like data; delivered to every page even while paused.
    Settings(String),
    /// The app's answer to a page call. `line` is the whole original JSON line (the page's script
    /// parses it), `id` is checked to be present.
    Reply { id: u64, line: String },
    /// On-request data (I18): `kind` is one of [`STATIC_KINDS`], `json` the raw text of an object.
    /// Delivered once per command, in order, to every page context (not "latest wins": each kind
    /// is sent rarely, and the app sends it again only when its content changed).
    Static { kind: &'static str, json: String },
    /// Mouse, wheel, keyboard and focus from the app's Theme page (I16), already validated.
    Input(Input),
    /// The app wants the page's selected text (answered with a `selection` line).
    Copy,
}

/// The mouse buttons a page sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// One input event for the page. Coordinates are in the page's CSS px (CEF's view coordinates;
/// the picture is `scale` times bigger), `mods` are CEF's `cef_event_flags_t` bits, masked to the
/// ones that exist.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    MouseMove { x: i32, y: i32, mods: u32 },
    MouseButton { x: i32, y: i32, button: Button, down: bool, clicks: i32, mods: u32 },
    MouseLeave { mods: u32 },
    /// Scroll by `dx`, `dy` CSS px (positive `dy` = the content moves down, as a wheel turned away from the user).
    Wheel { x: i32, y: i32, dx: i32, dy: i32, mods: u32 },
    /// A key goes down or up. `vk` is a Windows virtual-key code, `native` the platform scancode
    /// (0 when the app has none).
    Key { down: bool, vk: i32, native: i32, mods: u32 },
    /// A typed character (a Unicode scalar), after the keys that made it.
    Char { ch: char, mods: u32 },
    /// The page has (or lost) keyboard focus.
    Focus(bool),
}

/// All `cef_event_flags_t` bits that exist (caps lock .. is-repeat); the rest is dropped.
pub const MOD_MASK: u32 = (1 << 14) - 1;
/// The coordinates and deltas the helper accepts (CSS px); anything bigger is refused.
const COORD_MAX: f64 = 1_000_000.0;
/// The scale factors the helper accepts.
pub const SCALE_MIN: f32 = 0.5;
pub const SCALE_MAX: f32 = 4.0;

#[derive(Deserialize)]
struct Raw<'a> {
    t: &'a str,
    #[serde(borrow, default)]
    d: Option<&'a RawValue>,
    w: Option<i64>,
    h: Option<i64>,
    id: Option<u64>,
    ok: Option<bool>,
    rev: Option<u64>,
    #[serde(borrow, default)]
    s: Option<&'a RawValue>,
    /// The kind of a `static` command.
    k: Option<&'a str>,
    // the view's device scale, and the input commands (I16)
    scale: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    dx: Option<f64>,
    dy: Option<f64>,
    b: Option<&'a str>,
    down: Option<bool>,
    n: Option<i64>,
    m: Option<u64>,
    vk: Option<i64>,
    nat: Option<i64>,
    ch: Option<u32>,
    on: Option<bool>,
}

/// The picture's size in px for a view of `w` x `h` CSS px at `scale` (what CEF paints).
pub fn picture_size(w: i32, h: i32, scale: f32) -> (i32, i32) {
    ((w as f32 * scale).ceil() as i32, (h as f32 * scale).ceil() as i32)
}

fn size(w: i64, h: i64, scale: f64) -> Result<Cmd, String> {
    if !(scale.is_finite() && (f64::from(SCALE_MIN)..=f64::from(SCALE_MAX)).contains(&scale)) {
        return Err(format!("scale {scale} out of range ({SCALE_MIN}..={SCALE_MAX})"));
    }
    let ok = |v: i64, max: usize| v >= 1 && v <= max as i64;
    if ok(w, crate::proto::MAX_W) && ok(h, crate::proto::MAX_H) {
        let scale = scale as f32;
        let (pw, ph) = picture_size(w as i32, h as i32, scale);
        // The picture must fit the shared memory slot.
        if pw as usize > crate::proto::MAX_W || ph as usize > crate::proto::MAX_H {
            return Err(format!("size {w}x{h} at scale {scale} is a picture of {pw}x{ph}, over the limit {}x{}", crate::proto::MAX_W, crate::proto::MAX_H));
        }
        Ok(Cmd::Resize(w as i32, h as i32, scale))
    } else {
        Err(format!("size {w}x{h} out of range (1..={}x{})", crate::proto::MAX_W, crate::proto::MAX_H))
    }
}

/// A coordinate or delta as a whole number of CSS px: finite and within [`COORD_MAX`].
fn coord(v: Option<f64>, what: &str) -> Result<i32, String> {
    match v {
        Some(v) if v.is_finite() && v.abs() <= COORD_MAX => Ok(v.round() as i32),
        Some(_) => Err(format!("{what} out of range")),
        None => Err(format!("missing \"{what}\"")),
    }
}

/// Validate one input command (`mouse_move`, `mouse_button`, `mouse_leave`, `wheel`, `key`, `char`, `focus`).
fn input(raw: &Raw) -> Result<Input, String> {
    let mods = (raw.m.unwrap_or(0) & u64::from(MOD_MASK)) as u32;
    match raw.t {
        "mouse_move" => Ok(Input::MouseMove { x: coord(raw.x, "x")?, y: coord(raw.y, "y")?, mods }),
        "mouse_button" => {
            let button = match raw.b {
                Some("left") => Button::Left,
                Some("middle") => Button::Middle,
                Some("right") => Button::Right,
                _ => return Err("mouse_button needs \"b\": left, middle or right".into()),
            };
            let clicks = raw.n.unwrap_or(1);
            if !(1..=3).contains(&clicks) {
                return Err("\"n\" (click count) must be 1 to 3".into());
            }
            let down = raw.down.ok_or("mouse_button needs \"down\"")?;
            Ok(Input::MouseButton { x: coord(raw.x, "x")?, y: coord(raw.y, "y")?, button, down, clicks: clicks as i32, mods })
        }
        "mouse_leave" => Ok(Input::MouseLeave { mods }),
        "wheel" => Ok(Input::Wheel { x: coord(raw.x, "x")?, y: coord(raw.y, "y")?, dx: coord(raw.dx.or(Some(0.0)), "dx")?, dy: coord(raw.dy.or(Some(0.0)), "dy")?, mods }),
        "key" => {
            let vk = raw.vk.ok_or("key needs \"vk\"")?;
            let native = raw.nat.unwrap_or(0);
            if !(1..=255).contains(&vk) || !(0..=0xFFFF).contains(&native) {
                return Err("key code out of range".into());
            }
            Ok(Input::Key { down: raw.down.ok_or("key needs \"down\"")?, vk: vk as i32, native: native as i32, mods })
        }
        "char" => {
            let ch = raw.ch.and_then(char::from_u32).ok_or("char needs \"ch\": a Unicode scalar value")?;
            // Printable text, plus the two a key produces (Enter, Tab).
            if ch.is_control() && !matches!(ch, '\r' | '\t') {
                return Err("char is a control character".into());
            }
            Ok(Input::Char { ch, mods })
        }
        "focus" => Ok(Input::Focus(raw.on.ok_or("focus needs \"on\"")?)),
        _ => Err("not an input command".into()),
    }
}

/// Parse one line of the app's stdin. A line starting with `{` is a JSON command; the two plain
/// words of the phase A protocol (`size W H`, `quit`) are still accepted. Empty lines are `Ok(None)`.
pub fn parse_line(line: &str) -> Result<Option<Cmd>, String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    if !line.starts_with('{') {
        let mut it = line.split_whitespace();
        return match it.next() {
            Some("quit") => Ok(Some(Cmd::Quit)),
            Some("size") => match (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.parse().ok())) {
                (Some(w), Some(h)) => size(w, h, 1.0).map(Some),
                _ => Err("size needs two numbers".into()),
            },
            other => Err(format!("unknown command {:?}", other.unwrap_or(""))),
        };
    }
    let raw: Raw = serde_json::from_str(line).map_err(|e| format!("bad JSON command: {e}"))?;
    match raw.t {
        "data" => match raw.d {
            Some(d) => Ok(Some(Cmd::Data(d.get().to_owned()))),
            None => Err("data command without \"d\"".into()),
        },
        "resize" => match (raw.w, raw.h) {
            (Some(w), Some(h)) => size(w, h, raw.scale.unwrap_or(1.0)).map(Some),
            _ => Err("resize needs \"w\" and \"h\"".into()),
        },
        "settings" => match (raw.rev, raw.s) {
            (Some(rev), Some(s)) if s.get().starts_with('{') => Ok(Some(Cmd::Settings(format!("{{\"rev\":{rev},\"s\":{}}}", s.get())))),
            _ => Err("settings needs a number \"rev\" and an object \"s\"".into()),
        },
        "static" => {
            let kind = raw.k.and_then(|k| STATIC_KINDS.iter().copied().find(|s| *s == k)).ok_or_else(|| format!("static needs \"k\": one of {}", STATIC_KINDS.join(", ")))?;
            match raw.d {
                Some(d) if d.get().starts_with('{') => Ok(Some(Cmd::Static { kind, json: d.get().to_owned() })),
                _ => Err("static needs an object \"d\"".into()),
            }
        }
        "pause" => Ok(Some(Cmd::Pause)),
        "resume" => Ok(Some(Cmd::Resume)),
        "reload" => Ok(Some(Cmd::Reload)),
        "quit" => Ok(Some(Cmd::Quit)),
        "copy" => Ok(Some(Cmd::Copy)),
        "mouse_move" | "mouse_button" | "mouse_leave" | "wheel" | "key" | "char" | "focus" => input(&raw).map(|i| Some(Cmd::Input(i))),
        "reply" => match (raw.id, raw.ok) {
            (Some(id), Some(_)) => Ok(Some(Cmd::Reply { id, line: line.to_owned() })),
            _ => Err("reply needs \"id\" and \"ok\"".into()),
        },
        other => Err(format!("unknown command type {other:?}")),
    }
}

/// A call from the page, as the renderer sends it: `{"id":N,"name":"...","payload":...}`.
#[derive(Deserialize)]
struct RawCall<'a> {
    id: u64,
    name: String,
    #[serde(borrow, default)]
    payload: Option<&'a RawValue>,
}

/// Validate a page's call text and build the line for the app, or say why it is refused.
/// The renderer is not trusted (a compromised one can send anything), so this checks again what
/// `forza.js` already checked.
pub fn call_line(text: &str) -> Result<(u64, String), String> {
    if text.len() > MAX_CALL {
        return Err("call too big".into());
    }
    let c: RawCall = serde_json::from_str(text).map_err(|e| format!("bad call: {e}"))?;
    if c.name.is_empty() || c.name.len() > 128 {
        return Err("call name must be 1 to 128 bytes".into());
    }
    let payload = c.payload.map(|p| p.get()).unwrap_or("null");
    if json_depth(payload) > MAX_PAYLOAD_DEPTH {
        return Err(format!("the message could not be read: nested too deep (at most {MAX_PAYLOAD_DEPTH} levels)"));
    }
    // `name` is re-serialised by serde_json (escaped); the payload is already valid JSON.
    Ok((c.id, format!("{{\"t\":\"call\",\"id\":{},\"name\":{},\"payload\":{}}}", c.id, json!(c.name), payload)))
}

/// The id of a call the helper could not read, so the page's Promise can be rejected at once
/// instead of waiting for its timeout. `forza.js` writes `{"id":N,...` first; a call that does not
/// start that way is not from `forza.js` and gets no reply.
pub fn call_id(text: &str) -> Option<u64> {
    let rest = text.strip_prefix("{\"id\":")?;
    rest.get(..rest.bytes().take_while(u8::is_ascii_digit).count())?.parse().ok()
}

/// The deepest nesting of arrays and objects a payload may have. The app reads the line
/// `{"t":"call",...,"payload":P}` with serde_json, which stops at 127 levels (measured; its limit
/// is "128"), and the line adds one level around the payload. `RawValue` skips any depth, so
/// without this check the helper passes on what the app can not read and the app drops it silently.
pub const MAX_PAYLOAD_DEPTH: usize = 126;

/// The deepest nesting of `[`/`{` in valid JSON text (strings skipped); iterative, so any depth is safe.
fn json_depth(text: &str) -> usize {
    let (mut depth, mut max, mut in_str, mut esc) = (0usize, 0usize, false, false);
    for b in text.bytes() {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
        } else {
            match b {
                b'"' => in_str = true,
                b'[' | b'{' => {
                    depth += 1;
                    max = max.max(depth);
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    max
}

/// A reply line for the page for a call the helper itself refused (`{"id":N,"ok":false,...}`).
pub fn error_reply(id: u64, why: &str) -> String {
    json!({"t": "reply", "id": id, "ok": false, "error": why}).to_string()
}

/// `sandbox`: `namespace`, `setuid` or `off` (`sandbox::Kind`); `why` = the reason when it is off
/// (a member `sandbox_why`, left out otherwise). Additive: an app that does not know them ignores them.
pub fn ready_line(sandbox: &str, why: &str) -> String {
    if why.is_empty() {
        json!({"t": "ready", "protocol": 1, "api": API_VERSION, "sandbox": sandbox}).to_string()
    } else {
        json!({"t": "ready", "protocol": 1, "api": API_VERSION, "sandbox": sandbox, "sandbox_why": why}).to_string()
    }
}

pub fn console_line(level: &str, msg: &str, src: &str, line: i32) -> String {
    json!({"t": "console", "level": level, "msg": msg, "src": src, "line": line}).to_string()
}

pub fn error_line(kind: &str, msg: &str) -> String {
    json!({"t": "error", "kind": kind, "msg": msg}).to_string()
}

pub fn blocked_line(url: &str, why: &str, nav: bool) -> String {
    json!({"t": "blocked", "url": url, "why": why, "navigation": nav}).to_string()
}

/// A main frame starts loading a document (a first load, a reload, a navigation): what the page
/// before it asked the app for (the minimap's place) is gone. Additive: an app that does not
/// know the line ignores it.
pub fn loading_line() -> String {
    json!({"t": "loading"}).to_string()
}

pub fn loaded_line(url: &str, status: i32) -> String {
    json!({"t": "loaded", "url": url, "status": status}).to_string()
}

/// A data frame reached the page and its `onData` callbacks ran (`--forza-report-delivery` only).
/// `ns` is `CLOCK_MONOTONIC`, the clock of a frame's `paint_ns`.
pub fn delivered_line(ns: u64) -> String {
    json!({"t": "delivered", "ns": ns}).to_string()
}

pub fn resized_line(w: i32, h: i32) -> String {
    json!({"t": "resized", "w": w, "h": h}).to_string()
}

pub fn state_line(paused: bool) -> String {
    json!({"t": if paused { "paused" } else { "resumed" }}).to_string()
}

/// The cursor the page wants (`on_cursor_change`), one of [`CURSORS`] (`default`, `pointer`,
/// `text`, ...). Sent when it changes only.
pub fn cursor_line(name: &str) -> String {
    json!({"t": "cursor", "c": name}).to_string()
}

/// The page's selected text, the answer to `copy` (at most [`MAX_SELECTION`] characters).
pub fn selection_line(text: &str) -> String {
    json!({"t": "selection", "text": text.chars().take(MAX_SELECTION).collect::<String>()}).to_string()
}

/// The longest selection handed to the app (characters).
pub const MAX_SELECTION: usize = 16 * 1024;

/// The tallest content height the helper reports (CSS px); a bigger number is clamped to it.
pub const MAX_LAYOUT_H: f64 = 100_000.0;

/// A settings page's layout report (the injected script's `h,up,down` text, which the renderer
/// sends): the document's content height and whether the wheel can still scroll something under
/// the pointer up / down. The renderer is not trusted, so the text is parsed strictly here: a
/// finite height (clamped to `0..=MAX_LAYOUT_H`, rounded up) and two `0`/`1` flags, nothing else.
pub fn layout_line(text: &str) -> Result<String, String> {
    let mut it = text.split(',');
    let (Some(h), Some(up), Some(down), None) = (it.next(), it.next(), it.next(), it.next()) else {
        return Err("layout report needs three numbers".into());
    };
    let h: f64 = h.parse().map_err(|_| "layout height is not a number".to_string())?;
    let flag = |s: &str| match s {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err("layout flag must be 0 or 1".to_string()),
    };
    if !h.is_finite() {
        return Err("layout height is not finite".into());
    }
    let h = h.clamp(0.0, MAX_LAYOUT_H).ceil() as u32;
    Ok(json!({"t": "layout", "h": h, "up": flag(up)?, "down": flag(down)?}).to_string())
}

/// The cursor names of a `cursor` line (the CSS names, what the page asked for in `cursor:`).
/// Every cursor CEF knows maps to one of these, so the app needs no more than this small set.
pub const CURSORS: &[&str] =
    &["default", "pointer", "text", "grab", "grabbing", "not-allowed", "wait", "progress", "help", "crosshair", "move", "ew-resize", "ns-resize", "nesw-resize", "nwse-resize", "none"];

pub fn suppressed_line(what: &str, n: u32) -> String {
    json!({"t": "suppressed", "what": what, "n": n}).to_string()
}

/// At most `limit` messages per second; what exceeds it is counted, and the next message that
/// is let through says how many were left out.
pub struct Budget {
    limit: u32,
    window: Instant,
    used: u32,
    suppressed: u32,
}

pub enum Take {
    Deny,
    /// Allowed; the count of messages suppressed since the last allowed one.
    Allow { suppressed: u32 },
}

impl Budget {
    pub fn new(limit: u32, now: Instant) -> Self {
        Self { limit, window: now, used: 0, suppressed: 0 }
    }

    pub fn take(&mut self, now: Instant) -> Take {
        if now.duration_since(self.window) >= Duration::from_secs(1) {
            self.window = now;
            self.used = 0;
        }
        if self.used >= self.limit {
            self.suppressed += 1;
            return Take::Deny;
        }
        self.used += 1;
        Take::Allow { suppressed: std::mem::take(&mut self.suppressed) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_commands() {
        assert_eq!(parse_line(r#"{"t":"data","d":{"rpm":7000,"s":"x y"}}"#).unwrap(), Some(Cmd::Data(r#"{"rpm":7000,"s":"x y"}"#.into())));
        // whitespace inside is kept verbatim (RawValue), a number is accepted as opaque JSON too
        assert_eq!(parse_line(r#"{"t":"data","d": [1, 2] }"#).unwrap(), Some(Cmd::Data("[1, 2]".into())));
        assert_eq!(parse_line(r#"{"t":"resize","w":1280,"h":720}"#).unwrap(), Some(Cmd::Resize(1280, 720, 1.0)));
        assert_eq!(parse_line(r#"{"t":"resize","w":400,"h":300,"scale":1.5}"#).unwrap(), Some(Cmd::Resize(400, 300, 1.5)));
        assert_eq!(parse_line(r#"{"t":"pause"}"#).unwrap(), Some(Cmd::Pause));
        assert_eq!(parse_line(r#"{"t":"resume"}"#).unwrap(), Some(Cmd::Resume));
        assert_eq!(parse_line(r#"{"t":"reload"}"#).unwrap(), Some(Cmd::Reload));
        assert_eq!(parse_line(r#"{"t":"quit"}"#).unwrap(), Some(Cmd::Quit));
        assert_eq!(parse_line("  {\"t\":\"pause\"}  \r").unwrap(), Some(Cmd::Pause));
        let r = parse_line(r#"{"t":"reply","id":7,"ok":true,"result":{"a":1}}"#).unwrap();
        assert_eq!(r, Some(Cmd::Reply { id: 7, line: r#"{"t":"reply","id":7,"ok":true,"result":{"a":1}}"#.into() }));
        assert_eq!(parse_line("").unwrap(), None);
        assert_eq!(parse_line("   ").unwrap(), None);
    }

    #[test]
    fn settings_command() {
        let c = parse_line(r#"{"t":"settings","rev":4,"s":{"a": 1, "b":{"c":[true]}}}"#).unwrap();
        assert_eq!(c, Some(Cmd::Settings(r#"{"rev":4,"s":{"a": 1, "b":{"c":[true]}}}"#.into())));
        // the text handed on is valid JSON with exactly the two members
        if let Some(Cmd::Settings(t)) = c {
            let v: serde_json::Value = serde_json::from_str(&t).unwrap();
            assert_eq!((v["rev"].as_u64(), v["s"]["b"]["c"][0].as_bool()), (Some(4), Some(true)));
        }
        assert!(parse_line(r#"{"t":"settings","s":{}}"#).is_err(), "no rev");
        assert!(parse_line(r#"{"t":"settings","rev":1}"#).is_err(), "no s");
        assert!(parse_line(r#"{"t":"settings","rev":1,"s":[1]}"#).is_err(), "s must be an object");
        assert!(parse_line(r#"{"t":"settings","rev":-1,"s":{}}"#).is_err());
    }

    #[test]
    fn static_command() {
        let c = parse_line(r#"{"t":"static","k":"roads","d":{"source":"game","lines":[]}}"#).unwrap();
        assert_eq!(c, Some(Cmd::Static { kind: "roads", json: r#"{"source":"game","lines":[]}"#.into() }));
        for k in STATIC_KINDS {
            assert!(matches!(parse_line(&format!(r#"{{"t":"static","k":"{k}","d":{{}}}}"#)), Ok(Some(Cmd::Static { .. }))), "{k}");
        }
        assert!(parse_line(r#"{"t":"static","k":"weather","d":{}}"#).is_err(), "unknown kind");
        assert!(parse_line(r#"{"t":"static","k":"Roads","d":{}}"#).is_err(), "case matters");
        assert!(parse_line(r#"{"t":"static","d":{}}"#).is_err(), "no kind");
        assert!(parse_line(r#"{"t":"static","k":"roads"}"#).is_err(), "no data");
        assert!(parse_line(r#"{"t":"static","k":"roads","d":[1]}"#).is_err(), "data must be an object");
        // A big one: the helper takes what the app sends (the lines are not capped on this side).
        let big = format!(r#"{{"t":"static","k":"raceLines","d":{{"x":[{}]}}}}"#, "1.5,".repeat(2_000_000) + "1");
        assert!(matches!(parse_line(&big), Ok(Some(Cmd::Static { kind: "raceLines", .. }))));
    }

    fn input_of(line: &str) -> Result<Input, String> {
        match parse_line(line)? {
            Some(Cmd::Input(i)) => Ok(i),
            other => Err(format!("not an input: {other:?}")),
        }
    }

    #[test]
    fn input_commands() {
        assert_eq!(input_of(r#"{"t":"mouse_move","x":10.4,"y":20.6,"m":16}"#).unwrap(), Input::MouseMove { x: 10, y: 21, mods: 16 });
        assert_eq!(
            input_of(r#"{"t":"mouse_button","x":1,"y":2,"b":"left","down":true,"n":2}"#).unwrap(),
            Input::MouseButton { x: 1, y: 2, button: Button::Left, down: true, clicks: 2, mods: 0 }
        );
        assert_eq!(input_of(r#"{"t":"mouse_button","x":1,"y":2,"b":"right","down":false}"#).unwrap(), Input::MouseButton { x: 1, y: 2, button: Button::Right, down: false, clicks: 1, mods: 0 });
        assert_eq!(input_of(r#"{"t":"mouse_leave"}"#).unwrap(), Input::MouseLeave { mods: 0 });
        assert_eq!(input_of(r#"{"t":"wheel","x":5,"y":6,"dy":-120}"#).unwrap(), Input::Wheel { x: 5, y: 6, dx: 0, dy: -120, mods: 0 });
        assert_eq!(input_of(r#"{"t":"key","down":true,"vk":65,"nat":38,"m":4}"#).unwrap(), Input::Key { down: true, vk: 65, native: 38, mods: 4 });
        assert_eq!(input_of(r#"{"t":"char","ch":252}"#).unwrap(), Input::Char { ch: 'ü', mods: 0 });
        assert_eq!(input_of(r#"{"t":"char","ch":128512}"#).unwrap(), Input::Char { ch: '\u{1F600}', mods: 0 });
        assert_eq!(input_of(r#"{"t":"focus","on":true}"#).unwrap(), Input::Focus(true));
        // modifier bits that do not exist are dropped
        assert_eq!(input_of(r#"{"t":"mouse_leave","m":4294967295}"#).unwrap(), Input::MouseLeave { mods: MOD_MASK });
        assert_eq!(parse_line(r#"{"t":"copy"}"#).unwrap(), Some(Cmd::Copy));
    }

    #[test]
    fn input_is_validated() {
        for bad in [
            r#"{"t":"mouse_move","x":1}"#,                                 // no y
            r#"{"t":"mouse_move","x":1e300,"y":0}"#,                       // out of range
            r#"{"t":"mouse_move","x":-2000000,"y":0}"#,
            r#"{"t":"mouse_button","x":1,"y":2,"b":"side","down":true}"#, // unknown button
            r#"{"t":"mouse_button","x":1,"y":2,"b":"left"}"#,              // no down
            r#"{"t":"mouse_button","x":1,"y":2,"b":"left","down":true,"n":9}"#,
            r#"{"t":"key","down":true,"vk":0}"#,
            r#"{"t":"key","down":true,"vk":300}"#,
            r#"{"t":"key","vk":65}"#,
            r#"{"t":"key","down":true,"vk":65,"nat":-1}"#,
            r#"{"t":"char","ch":55357}"#,                                  // a lone surrogate
            r#"{"t":"char","ch":1114112}"#,                                // past U+10FFFF
            r#"{"t":"char","ch":7}"#,                                      // a control character
            r#"{"t":"char","ch":127}"#,
            r#"{"t":"char"}"#,
            r#"{"t":"focus"}"#,
            r#"{"t":"wheel","x":0,"y":0,"dy":1e12}"#,
            r#"{"t":"resize","w":100,"h":100,"scale":0.1}"#,
            r#"{"t":"resize","w":100,"h":100,"scale":9}"#,
            r#"{"t":"resize","w":7680,"h":100,"scale":2}"#,               // the picture would not fit
        ] {
            assert!(parse_line(bad).is_err(), "{bad} must be refused");
        }
        // Enter and Tab are fine as characters
        assert!(input_of(r#"{"t":"char","ch":13}"#).is_ok() && input_of(r#"{"t":"char","ch":9}"#).is_ok());
    }

    #[test]
    fn picture_size_rounds_up() {
        assert_eq!(picture_size(400, 300, 1.0), (400, 300));
        assert_eq!(picture_size(401, 301, 1.25), (502, 377));
        assert_eq!(picture_size(333, 333, 1.5), (500, 500));
    }

    #[test]
    fn phase_a_words_still_work() {
        assert_eq!(parse_line("size 1920 1080").unwrap(), Some(Cmd::Resize(1920, 1080, 1.0)));
        assert_eq!(parse_line("quit").unwrap(), Some(Cmd::Quit));
        assert!(parse_line("size 1920").is_err());
        assert!(parse_line("size a b").is_err());
        assert!(parse_line("dance").is_err());
    }

    #[test]
    fn refuses_bad_input() {
        assert!(parse_line(r#"{"t":"data"}"#).is_err());
        assert!(parse_line(r#"{"t":"data","d":{"unterminated":}"#).is_err());
        assert!(parse_line(r#"{"t":"resize","w":0,"h":720}"#).is_err());
        assert!(parse_line(r#"{"t":"resize","w":100000,"h":720}"#).is_err());
        assert!(parse_line(r#"{"t":"resize","w":-5,"h":720}"#).is_err());
        assert!(parse_line(r#"{"t":"resize","w":100}"#).is_err());
        assert!(parse_line(r#"{"t":"reply","ok":true}"#).is_err());
        assert!(parse_line(r#"{"t":"nope"}"#).is_err());
        assert!(parse_line(r#"{"x":1}"#).is_err());
        assert!(parse_line("{not json").is_err());
    }

    #[test]
    fn page_calls() {
        let (id, line) = call_line(r#"{"id":3,"name":"set","payload":{"a":[1,2]}}"#).unwrap();
        assert_eq!(id, 3);
        assert_eq!(line, r#"{"t":"call","id":3,"name":"set","payload":{"a":[1,2]}}"#);
        // a missing payload becomes null
        assert_eq!(call_line(r#"{"id":4,"name":"ping"}"#).unwrap().1, r#"{"t":"call","id":4,"name":"ping","payload":null}"#);
        // the name is escaped, so a hostile name cannot add members to the line
        let (_, l) = call_line(r#"{"id":5,"name":"a\",\"t\":\"x"}"#).unwrap();
        let v: serde_json::Value = serde_json::from_str(&l).unwrap();
        assert_eq!(v["t"], "call");
        assert_eq!(v["name"], "a\",\"t\":\"x");
        assert!(call_line(r#"{"id":1,"name":""}"#).is_err());
        assert!(call_line(&format!(r#"{{"id":1,"name":"{}"}}"#, "x".repeat(129))).is_err());
        assert!(call_line(r#"{"name":"x"}"#).is_err());
        assert!(call_line("nonsense").is_err());
        assert!(call_line(&format!(r#"{{"id":1,"name":"x","payload":"{}"}}"#, "y".repeat(MAX_CALL))).is_err());
    }

    #[test]
    fn forza_js_reports_the_helpers_api_version() {
        let js = include_str!("../../../assets/theme-api/forza.js");
        assert!(js.contains(&format!("version: \"{API_VERSION}\",")), "forza.version in forza.js must be {API_VERSION}");
        let v: serde_json::Value = serde_json::from_str(&ready_line("off", "")).unwrap();
        assert_eq!(v["api"], API_VERSION);
    }

    #[test]
    fn deep_calls_are_refused_with_an_id_to_answer() {
        // The helper must refuse exactly what the app's serde_json could not read, because the app
        // drops a line it cannot parse without a reply (the page's Promise would wait 30 s).
        let nested = |n: usize| format!(r#"{{"id":7,"name":"x","payload":{}{}}}"#, "[".repeat(n), "]".repeat(n));
        let app_reads = |line: &str| serde_json::from_str::<serde_json::Value>(line).is_ok();
        let (_, line) = call_line(&nested(MAX_PAYLOAD_DEPTH)).unwrap();
        assert!(app_reads(&line), "the app reads what the helper passes on");
        let e = call_line(&nested(MAX_PAYLOAD_DEPTH + 1)).unwrap_err();
        assert_eq!(e, "the message could not be read: nested too deep (at most 126 levels)");
        let too_deep = format!(r#"{{"t":"call","id":7,"name":"x","payload":{}{}}}"#, "[".repeat(MAX_PAYLOAD_DEPTH + 1), "]".repeat(MAX_PAYLOAD_DEPTH + 1));
        assert!(!app_reads(&too_deep), "the limit is the app's");
        // objects count like arrays, and brackets in strings (even after an escaped quote) do not count
        let objs = format!(r#"{{"id":7,"name":"x","payload":{}1{}}}"#, r#"{"a":"#.repeat(MAX_PAYLOAD_DEPTH + 1), "}".repeat(MAX_PAYLOAD_DEPTH + 1));
        assert!(call_line(&objs).is_err());
        assert!(call_line(&format!(r#"{{"id":7,"name":"x","payload":"{}\\\"[[["}}"#, "[".repeat(500))).is_ok());
        // the biggest message still gets an answer (the scan is iterative: no stack to blow)
        let huge = nested(MAX_CALL / 2 - 40);
        assert!(call_line(&huge).is_err());
        assert_eq!(call_id(&huge), Some(7));
        assert_eq!(call_id(r#"{"id":18446744073709551615,"name":"x"}"#), Some(u64::MAX));
        assert_eq!(call_id(r#"{"id":99999999999999999999999,"name":"x"}"#), None);
        assert_eq!(call_id(r#"{"name":"x","id":1}"#), None);
        assert_eq!(call_id(r#"{"id":}"#), None);
    }

    #[test]
    fn message_lines_are_valid_one_line_json() {
        for l in [
            ready_line("namespace", ""),
            ready_line("off", "no \"user\" namespaces\nhere"),
            console_line("warn", "multi\nline \"quoted\"", "forza-theme://theme/index.html", 12),
            error_line("load", "x\ny"),
            blocked_line("https://example.com/?a=\"b\"", "network is off for this theme", false),
            error_reply(9, "rate limited"),
            loading_line(),
            loaded_line("forza-theme://theme/index.html", 200),
            resized_line(1280, 720),
            delivered_line(123),
            state_line(true),
            state_line(false),
            suppressed_line("console", 5),
            cursor_line("pointer"),
            selection_line("a\nb \"c\""),
            layout_line("331.2,0,1").unwrap(),
        ] {
            assert!(!l.contains('\n'), "{l}");
            let v: serde_json::Value = serde_json::from_str(&l).unwrap();
            assert!(v["t"].is_string());
        }
        let v: serde_json::Value = serde_json::from_str(&console_line("log", "a\nb", "s", 1)).unwrap();
        assert_eq!(v["msg"], "a\nb");
    }

    #[test]
    fn layout_reports_are_parsed_strictly_and_clamped() {
        let v = |t: &str| serde_json::from_str::<serde_json::Value>(&layout_line(t).unwrap()).unwrap();
        assert_eq!(v("331.2,0,1"), serde_json::json!({"t": "layout", "h": 332, "up": false, "down": true}));
        assert_eq!(v("0,1,1")["h"], 0);
        assert_eq!(v("-50,0,0")["h"], 0, "a negative height is clamped");
        assert_eq!(v("1e12,0,0")["h"], 100_000, "a huge height is clamped");
        for bad in ["", "1", "1,0", "1,0,1,0", "NaN,0,0", "inf,0,0", "x,0,0", "10,2,0", "10,0,true", "10,0,", "10, 0,0"] {
            assert!(layout_line(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn budget_limits_per_second_and_reports_suppressed() {
        let t0 = Instant::now();
        let mut b = Budget::new(3, t0);
        for _ in 0..3 {
            assert!(matches!(b.take(t0), Take::Allow { suppressed: 0 }));
        }
        assert!(matches!(b.take(t0), Take::Deny));
        assert!(matches!(b.take(t0 + Duration::from_millis(900)), Take::Deny));
        // next second: allowed again, and told about the 2 that were left out
        assert!(matches!(b.take(t0 + Duration::from_millis(1100)), Take::Allow { suppressed: 2 }));
        assert!(matches!(b.take(t0 + Duration::from_millis(1200)), Take::Allow { suppressed: 0 }));
    }
}
