//! Test helpers shared by the doc-completeness tests (`data.rs` for the per-packet frame,
//! `statics.rs` for the on-request kinds): every field a theme can be sent must have a row in
//! `docs/themes/data.md`, and every path the doc names must exist.

use std::collections::BTreeSet;

use serde_json::Value;

/// `docs/themes/data.md`.
pub const DOC: &str = include_str!("../../docs/themes/data.md");

/// Every key path of `v`, in the doc's notation: `a.b`, arrays as `a.list[]` then
/// `a.list[].field`. Objects count too (the doc has a row for each).
pub fn paths(v: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            for (k, child) in m {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                out.insert(p.clone());
                paths(child, &p, out);
            }
        }
        Value::Array(a) => {
            for el in a {
                paths(el, &format!("{prefix}[]"), out);
            }
        }
        _ => {}
    }
}

/// The paths that have a row in the doc's field tables: the backticked paths in the FIRST cell of
/// a table row, `` | `packet.currentEngineRpm` | ... `` (a row for the four wheels names the four
/// paths in its first cell). Prose that names a path does not count as documenting it: deleting
/// its row must fail the test.
pub fn documented_rows() -> BTreeSet<String> {
    let mut fenced = false;
    let mut rows = BTreeSet::new();
    for line in DOC.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            if let Some(first_cell) = line.strip_prefix("| `").and_then(|r| r.split_once(" | ")).map(|(c, _)| c) {
                // `first_cell` starts after "| `": the split by backticks gives path, sep, path, ...
                rows.extend(first_cell.split('`').step_by(2).filter(|p| !p.is_empty()).map(str::to_string));
            }
        }
    }
    rows
}

/// The backticked paths in the doc's prose and tables (outside code fences) that start with one of
/// `roots` and a dot, and are made of path characters only.
pub fn named_paths(roots: &[&str]) -> Vec<String> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in DOC.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        for (i, tok) in line.split('`').enumerate() {
            let is_path = i % 2 == 1
                && roots.iter().any(|r| tok.strip_prefix(r).is_some_and(|rest| rest.starts_with('.')))
                && tok.chars().all(|c| c.is_ascii_alphanumeric() || ".[]_".contains(c));
            if is_path {
                out.push(tok.to_string());
            }
        }
    }
    out
}
