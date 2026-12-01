//! The control channel, pure part: parsing the app's command lines (stdin), formatting the
//! helper's message lines (stdout), and the rate limit for page-driven messages. No CEF types
//! here, so it is unit-tested. The exact protocol is in `docs/features/themes.md`, "Helper
//! protocol".

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::json;

/// Largest `forza.call` message the helper accepts from a page (the whole JSON text).
pub const MAX_CALL: usize = 256 * 1024;

/// One command from the app.
#[derive(Debug, PartialEq)]
pub enum Cmd {
    /// A data frame: the raw JSON text of its `d` member.
    Data(String),
    Resize(i32, i32),
    Pause,
    Resume,
    Reload,
    Quit,
    /// The app's answer to a page call. `line` is the whole original JSON line (the page's script
    /// parses it), `id` is checked to be present.
    Reply { id: u64, line: String },
}

#[derive(Deserialize)]
struct Raw<'a> {
    t: &'a str,
    #[serde(borrow, default)]
    d: Option<&'a RawValue>,
    w: Option<i64>,
    h: Option<i64>,
    id: Option<u64>,
    ok: Option<bool>,
}

fn size(w: i64, h: i64) -> Result<Cmd, String> {
    let ok = |v: i64, max: usize| v >= 1 && v as usize <= max;
    if ok(w, crate::proto::MAX_W) && ok(h, crate::proto::MAX_H) {
        Ok(Cmd::Resize(w as i32, h as i32))
    } else {
        Err(format!("size {w}x{h} out of range (1..={}x{})", crate::proto::MAX_W, crate::proto::MAX_H))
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
                (Some(w), Some(h)) => size(w, h).map(Some),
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
            (Some(w), Some(h)) => size(w, h).map(Some),
            _ => Err("resize needs \"w\" and \"h\"".into()),
        },
        "pause" => Ok(Some(Cmd::Pause)),
        "resume" => Ok(Some(Cmd::Resume)),
        "reload" => Ok(Some(Cmd::Reload)),
        "quit" => Ok(Some(Cmd::Quit)),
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
    // `name` is re-serialised by serde_json (escaped); the payload is already valid JSON.
    Ok((c.id, format!("{{\"t\":\"call\",\"id\":{},\"name\":{},\"payload\":{}}}", c.id, json!(c.name), payload)))
}

/// A reply line for the page for a call the helper itself refused (`{"id":N,"ok":false,...}`).
pub fn error_reply(id: u64, why: &str) -> String {
    json!({"t": "reply", "id": id, "ok": false, "error": why}).to_string()
}

/// `sandbox`: `namespace`, `setuid` or `off` (`sandbox::Kind`); `why` = the reason when it is off
/// (a member `sandbox_why`, left out otherwise). Additive: an app that does not know them ignores them.
pub fn ready_line(sandbox: &str, why: &str) -> String {
    if why.is_empty() {
        json!({"t": "ready", "protocol": 1, "api": "1.1", "sandbox": sandbox}).to_string()
    } else {
        json!({"t": "ready", "protocol": 1, "api": "1.1", "sandbox": sandbox, "sandbox_why": why}).to_string()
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
        assert_eq!(parse_line(r#"{"t":"resize","w":1280,"h":720}"#).unwrap(), Some(Cmd::Resize(1280, 720)));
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
    fn phase_a_words_still_work() {
        assert_eq!(parse_line("size 1920 1080").unwrap(), Some(Cmd::Resize(1920, 1080)));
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
        ] {
            assert!(!l.contains('\n'), "{l}");
            let v: serde_json::Value = serde_json::from_str(&l).unwrap();
            assert!(v["t"].is_string());
        }
        let v: serde_json::Value = serde_json::from_str(&console_line("log", "a\nb", "s", 1)).unwrap();
        assert_eq!(v["msg"], "a\nb");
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
