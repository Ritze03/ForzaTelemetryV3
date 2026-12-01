//! Pure logic of the theme scheme: which files a `forza-theme://theme/...` URL may reach, their
//! MIME types, and which URLs a theme page may load at all (D15). No CEF types here, so it is
//! unit-tested (`cargo test -p forza-web`).
//!
//! This is a trust boundary: the page is somebody else's JavaScript and chooses the URL.

use std::path::{Path, PathBuf};

/// The custom scheme a theme folder is served under, and its one host name.
pub const SCHEME: &str = "forza-theme";
pub const HOST: &str = "theme";

/// Largest file the scheme serves (it is read into memory).
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

/// `forza-theme://theme/` + the page's path, percent-encoded per segment (`/` stays).
pub fn page_url(page: &str) -> String {
    let mut out = format!("{SCHEME}://{HOST}/");
    for (i, seg) in page.split('/').filter(|s| !s.is_empty()).enumerate() {
        if i > 0 {
            out.push('/');
        }
        for b in seg.bytes() {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

/// A page name from the command line is refused when it could leave the folder.
pub fn page_is_sane(page: &str) -> bool {
    !page.is_empty() && !page.starts_with('/') && !page.contains('\\') && !page.contains('\0') && page.split('/').all(|s| s != "..")
}

fn split_scheme(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b)) {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), rest))
}

/// For `scheme://authority/path?query#frag`: the authority and the still-encoded path.
fn authority_and_path(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.strip_prefix("//")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(end);
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    Some((auth, &tail[..path_end]))
}

/// The raw (still percent-encoded) path of a `forza-theme://theme/...` URL; `None` for any other
/// URL, any other host, a user name or a port.
pub fn theme_path(url: &str) -> Option<&str> {
    let (scheme, rest) = split_scheme(url)?;
    if scheme != SCHEME {
        return None;
    }
    let (auth, path) = authority_and_path(rest)?;
    if !auth.eq_ignore_ascii_case(HOST) {
        return None;
    }
    Some(if path.is_empty() { "/" } else { path })
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Resolve the raw path of a theme URL to a file inside `root`, or say why not.
///
/// `root` must be canonical (`std::fs::canonicalize`). Every refusal is a 404 for the page; the
/// reason is only for the log. Layers, in order: the decoded path may not contain `..`, a NUL, a
/// backslash or a `:` segment (checked on the *decoded* text, so `%2e%2e` and `..%2f` do not
/// slip through); then the path is canonicalised, which follows symlinks, and must still start
/// with `root`; and it must be a regular file below `MAX_FILE`.
pub fn resolve(root: &Path, raw_path: &str) -> Result<PathBuf, &'static str> {
    let decoded = percent_decode(raw_path).ok_or("bad percent-encoding")?;
    let decoded = String::from_utf8(decoded).map_err(|_| "path is not UTF-8")?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return Err("NUL or backslash in the path");
    }
    let mut file = root.to_path_buf();
    let mut any = false;
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => return Err("'..' in the path"),
            s if s.contains(':') => return Err("':' in a path segment"),
            s => {
                file.push(s);
                any = true;
            }
        }
    }
    if !any {
        return Err("no file named");
    }
    let canon = std::fs::canonicalize(&file).map_err(|_| "no such file")?;
    if !canon.starts_with(root) {
        return Err("resolves outside the theme folder");
    }
    let meta = std::fs::metadata(&canon).map_err(|_| "no such file")?;
    if !meta.is_file() {
        return Err("not a file");
    }
    if meta.len() > MAX_FILE {
        return Err("file too big");
    }
    Ok(canon)
}

/// MIME type by file extension (lower case compare).
pub fn mime_for(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "txt" => "text/plain",
        "xml" => "application/xml",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Is this MIME type text that must be decoded as UTF-8 (the response then carries a charset)?
pub fn is_text(mime: &str) -> bool {
    mime.starts_with("text/") || matches!(mime, "application/json" | "application/xml" | "image/svg+xml")
}

/// What a theme page may load (D15). Built once from `--forza-allow-network`.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub allow_network: bool,
}

impl Policy {
    /// `nav` = a navigation (a frame's document), not a sub-resource.
    ///
    /// Always allowed: the theme scheme (host `theme` only), `about:blank` / `about:srcdoc`
    /// frames, `blob:` made by the theme's own origin, and `data:` sub-resources (no network
    /// involved; `data:` *navigation* is refused so a page cannot replace itself by an
    /// unchecked document). `http`, `https`, `ws`, `wss` only with `allow_network`. Everything
    /// else (`file:`, `chrome:`, `devtools:`, `ftp:`, `chrome-extension:`, `javascript:` ...) is
    /// refused always.
    pub fn check(&self, url: &str, nav: bool) -> Result<(), &'static str> {
        let Some((scheme, rest)) = split_scheme(url) else { return Err("not a URL") };
        match scheme.as_str() {
            SCHEME => theme_path(url).map(|_| ()).ok_or("wrong host for the theme scheme"),
            "data" if !nav => Ok(()),
            "data" => Err("data: navigation"),
            "blob" => match rest {
                r if theme_path(r).is_some() => Ok(()),
                _ => Err("blob: of another origin"),
            },
            "about" if rest == "blank" || rest == "srcdoc" => Ok(()),
            "http" | "https" | "ws" | "wss" if self.allow_network => Ok(()),
            "http" | "https" | "ws" | "wss" => Err("network is off for this theme"),
            "file" | "chrome" | "devtools" | "chrome-untrusted" | "chrome-extension" | "view-source" => Err("local or browser-internal scheme"),
            _ => Err("scheme not allowed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch tree: root/{index.html, sub/a.js, secret outside}, plus symlinks.
    struct Tree {
        base: PathBuf,
        root: PathBuf,
    }

    fn tree(name: &str) -> Tree {
        let base = std::env::temp_dir().join(format!("forza-web-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("theme");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("index.html"), "hi").unwrap();
        fs::write(root.join("sub/a.js"), "1").unwrap();
        fs::write(root.join("sub/we ird.txt"), "x").unwrap();
        fs::write(base.join("secret.txt"), "no").unwrap();
        fs::create_dir_all(base.join("elsewhere")).unwrap();
        fs::write(base.join("elsewhere/f.txt"), "no").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.txt"), root.join("link-out")).unwrap();
            std::os::unix::fs::symlink(base.join("elsewhere"), root.join("dir-out")).unwrap();
            std::os::unix::fs::symlink(root.join("sub/a.js"), root.join("link-in")).unwrap();
            std::os::unix::fs::symlink("/etc/passwd", root.join("link-abs")).unwrap();
        }
        let root = fs::canonicalize(&root).unwrap();
        Tree { base, root }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn serves_files_inside() {
        let t = tree("inside");
        assert_eq!(resolve(&t.root, "/index.html").unwrap(), t.root.join("index.html"));
        assert_eq!(resolve(&t.root, "/sub/a.js").unwrap(), t.root.join("sub/a.js"));
        assert_eq!(resolve(&t.root, "//sub//./a.js").unwrap(), t.root.join("sub/a.js"));
        assert_eq!(resolve(&t.root, "/sub/we%20ird.txt").unwrap(), t.root.join("sub/we ird.txt"));
    }

    #[test]
    fn refuses_traversal_in_every_spelling() {
        let t = tree("trav");
        for p in [
            "/../secret.txt",
            "/sub/../../secret.txt",
            "/%2e%2e/secret.txt",
            "/%2E%2E/secret.txt",
            "/..%2fsecret.txt",
            "/sub%2f..%2f..%2fsecret.txt",
            "/sub/..%5csecret.txt",
            "/..\\secret.txt",
            "/%2e%2e%2f%2e%2e%2fetc/passwd",
            "/index.html%00.png",
            "/%00",
            "/C:/Windows/win.ini",
            "/sub/C:evil",
        ] {
            assert!(resolve(&t.root, p).is_err(), "{p} must be refused");
        }
    }

    #[test]
    fn refuses_absolute_paths_and_odd_encodings() {
        let t = tree("abs");
        // A leading slash is the URL's own; an absolute path inside is just a segment name.
        assert!(resolve(&t.root, "/etc/passwd").is_err());
        assert!(resolve(&t.root, "//etc/passwd").is_err());
        assert!(resolve(&t.root, "/%").is_err());
        assert!(resolve(&t.root, "/%zz").is_err());
        assert!(resolve(&t.root, "/%ff%fe").is_err()); // not UTF-8
    }

    #[test]
    fn refuses_missing_directories_and_empty() {
        let t = tree("miss");
        assert!(resolve(&t.root, "/nope.html").is_err());
        assert_eq!(resolve(&t.root, "/sub").unwrap_err(), "not a file");
        assert_eq!(resolve(&t.root, "/").unwrap_err(), "no file named");
        assert_eq!(resolve(&t.root, "").unwrap_err(), "no file named");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_may_not_leave_the_folder() {
        let t = tree("sym");
        assert_eq!(resolve(&t.root, "/link-out").unwrap_err(), "resolves outside the theme folder");
        assert_eq!(resolve(&t.root, "/dir-out/f.txt").unwrap_err(), "resolves outside the theme folder");
        assert_eq!(resolve(&t.root, "/link-abs").unwrap_err(), "resolves outside the theme folder");
        // A link that stays inside is fine and resolves to its target.
        assert_eq!(resolve(&t.root, "/link-in").unwrap(), t.root.join("sub/a.js"));
    }

    #[test]
    fn a_sibling_with_the_same_prefix_is_outside() {
        // root = .../theme ; .../theme-evil/x must not pass a string-prefix check.
        let t = tree("prefix");
        let evil = t.base.join("theme-evil");
        fs::create_dir_all(&evil).unwrap();
        fs::write(evil.join("x"), "no").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&evil, t.root.join("evil")).unwrap();
            assert!(resolve(&t.root, "/evil/x").is_err());
        }
    }

    #[test]
    fn url_parts() {
        assert_eq!(theme_path("forza-theme://theme/index.html"), Some("/index.html"));
        assert_eq!(theme_path("forza-theme://theme"), Some("/"));
        assert_eq!(theme_path("FORZA-THEME://THEME/a?x=1#y"), Some("/a"));
        assert_eq!(theme_path("forza-theme://other/index.html"), None);
        assert_eq!(theme_path("forza-theme://theme:80/index.html"), None);
        assert_eq!(theme_path("forza-theme://user@theme/index.html"), None);
        assert_eq!(theme_path("forza-theme://theme.evil.com/index.html"), None);
        assert_eq!(theme_path("https://theme/index.html"), None);
        assert_eq!(theme_path("forza-theme:/theme/index.html"), None);
        assert_eq!(page_url("index.html"), "forza-theme://theme/index.html");
        assert_eq!(page_url("pages/over lay.html"), "forza-theme://theme/pages/over%20lay.html");
        assert!(page_is_sane("pages/settings.html"));
        assert!(!page_is_sane("../x.html") && !page_is_sane("/abs.html") && !page_is_sane("") && !page_is_sane("a/../b"));
    }

    #[test]
    fn mime_types() {
        let m = |p: &str| mime_for(Path::new(p));
        assert_eq!(m("a.html"), "text/html");
        assert_eq!(m("a.MJS"), "text/javascript");
        assert_eq!(m("a.js"), "text/javascript");
        assert_eq!(m("dir.v2/a.woff2"), "font/woff2");
        assert_eq!(m("a.svg"), "image/svg+xml");
        assert_eq!(m("a.png"), "image/png");
        assert_eq!(m("noext"), "application/octet-stream");
        assert_eq!(m("a.exe"), "application/octet-stream");
    }

    #[test]
    fn policy_default_blocks_everything_but_the_theme() {
        let p = Policy { allow_network: false };
        for (url, nav) in [
            ("forza-theme://theme/index.html", true),
            ("forza-theme://theme/a.png", false),
            ("data:image/png;base64,AAAA", false),
            ("blob:forza-theme://theme/3f2a-uuid", false),
            ("blob:forza-theme://theme/3f2a-uuid", true),
            ("about:blank", true),
        ] {
            assert!(p.check(url, nav).is_ok(), "{url} should be allowed");
        }
        for (url, nav) in [
            ("http://example.com/", false),
            ("https://example.com/", true),
            ("ws://example.com/", false),
            ("wss://example.com/", false),
            ("http://127.0.0.1:8080/", false),
            ("ftp://example.com/f", true),
            ("file:///etc/passwd", true),
            ("file:///etc/passwd", false),
            ("data:text/html,<script>1</script>", true),
            ("blob:https://example.com/uuid", false),
            ("blob:null/uuid", false),
            ("blob:forza-theme://other/uuid", false),
            ("chrome://gpu", true),
            ("devtools://devtools/bundled/inspector.html", true),
            ("chrome-extension://abc/x", false),
            ("view-source:forza-theme://theme/index.html", true),
            ("javascript:alert(1)", true),
            ("forza-theme://other/x", false),
            ("forza-theme://theme@evil.com/x", false),
            ("gopher://x", false),
            ("about:version", true),
            ("garbage", false),
            ("", false),
        ] {
            assert!(p.check(url, nav).is_err(), "{url} (nav={nav}) must be refused");
        }
    }

    #[test]
    fn policy_network_switch_opens_only_the_web_schemes() {
        let p = Policy { allow_network: true };
        for url in ["http://example.com/", "https://example.com/x", "ws://h/", "wss://h/"] {
            assert!(p.check(url, false).is_ok() && p.check(url, true).is_ok(), "{url}");
        }
        for url in ["file:///etc/passwd", "chrome://gpu", "devtools://x", "ftp://h/", "data:text/html,x", "chrome-extension://a/b"] {
            assert!(p.check(url, true).is_err(), "{url} stays refused");
        }
        assert!(p.check("file:///etc/passwd", false).is_err());
    }
}
