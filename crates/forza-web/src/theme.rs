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

// ---- network addresses -----------------------------------------------------------------------

/// Is this address one a page may never reach, even with the network granted: this machine, the
/// local network, or a range that is not routed on the internet? (Loopback, unspecified, private
/// RFC 1918, link-local, shared CGN 100.64/10, `0.0.0.0/8`, broadcast, multicast; for IPv6 also
/// unique-local and link-local, and an IPv4 address inside an IPv6 one -- mapped, NAT64 or 6to4
/// `2002::/16` -- is judged as that IPv4 address. Also `192.0.0.0/24` and `198.18.0.0/15`.)
pub fn is_local_ip(ip: std::net::IpAddr) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF protocol assignments 192.0.0.0/24
                || (o[0] == 198 && (o[1] & 0xfe) == 18) // benchmarking 198.18.0.0/15
        }
        IpAddr::V6(a) => {
            let s = a.segments();
            // An IPv4 address inside an IPv6 one (::ffff:a.b.c.d, and NAT64's 64:ff9b::a.b.c.d)
            // is judged as that IPv4 address.
            let v4 = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
            if s[..5] == [0; 5] && s[5] == 0xffff || s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0; 4] {
                return is_local_ip(IpAddr::V4(v4(s[6], s[7])));
            }
            // 6to4 (2002::/16) carries an IPv4 address in the next 32 bits: judged as that address.
            if s[0] == 0x2002 {
                return is_local_ip(IpAddr::V4(v4(s[1], s[2])));
            }
            s[..6] == [0; 6] // ::, ::1 and the old IPv4-compatible ::a.b.c.d
                || a.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (s[0] & 0xffc0) == 0xfe80 // link local fe80::/10
                || (s[0] & 0xffc0) == 0xfec0 // site local fec0::/10 (deprecated)
        }
    }
}

/// Does this host name (from a URL, so already lower-case and, for IPv6, without brackets after
/// [`net_authority`]) name this machine or the local network? By *name*; a name that resolves
/// to a local address is caught by the proxy after the lookup (`proxy.rs`).
/// `localhost` and `*.localhost`, `*.local` (mDNS), a name with no dot at all (`router`: it
/// resolves through the search domain of the local network), and every IP literal in a local range.
pub fn is_local_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>() {
        return is_local_ip(ip);
    }
    host.is_empty() || host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || !host.contains('.')
}

/// `host:port` split, for a CONNECT target or the authority of a URL: `[::1]:443`, `a.b:8080`.
/// The host comes back lower-case, without brackets and without a trailing dot.
pub fn split_host_port(authority: &str) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        (h, tail.strip_prefix(':')?)
    } else {
        authority.rsplit_once(':')?
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains(['/', '@', ' ', '\\']) {
        return None;
    }
    Some((host, port.parse().ok().filter(|p| *p != 0)?))
}

/// The key under which the proxy allow-list knows a host and port: `host:port`, IPv6 in brackets.
pub fn authority_key(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// Host and port a `http`, `https`, `ws` or `wss` URL connects to (default ports filled in);
/// `None` for any other URL. User info is ignored (it is never part of the connection).
pub fn net_authority(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = split_scheme(url)?;
    let default = match scheme.as_str() {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        _ => return None,
    };
    let (auth, _) = authority_and_path(rest)?;
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    // a bare host has no port: give it the default to parse it with the same code
    let has_port = auth.strip_prefix('[').map_or_else(|| auth.contains(':'), |r| r.split_once(']').is_some_and(|(_, t)| t.starts_with(':')));
    if has_port { split_host_port(auth) } else { split_host_port(&format!("{auth}:{default}")) }
}

/// What a theme page may load (D15). Built once from `--forza-allow-network`.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub allow_network: bool,
}

impl Policy {
    /// `nav` = a navigation (a frame's document), not a sub-resource; `main` = it is in the
    /// page's top frame (an iframe is not).
    ///
    /// **The top frame never leaves the theme**, with the network granted or not: a navigation
    /// there (a link, a form, a meta refresh, `location = ...`) may only go to the theme scheme
    /// or `about:blank`. *Why:* the overlay showing some web page is never wanted, and a form
    /// post or a redirect to a server is the page handing it data.
    ///
    /// Otherwise: always allowed are the theme scheme (host `theme` only), `about:blank` /
    /// `about:srcdoc` frames, `blob:` made by the theme's own origin, and `data:` sub-resources
    /// (no network involved; `data:` *navigation* is refused so a page cannot replace itself by
    /// an unchecked document). `http`, `https`, `ws`, `wss` only with `allow_network`, and then
    /// not to this machine or the local network ([`is_local_host`]). Everything else (`file:`,
    /// `chrome:`, `devtools:`, `ftp:`, `chrome-extension:`, `javascript:` ...) is refused always.
    pub fn check(&self, url: &str, nav: bool, main: bool) -> Result<(), &'static str> {
        let Some((scheme, rest)) = split_scheme(url) else { return Err("not a URL") };
        if nav && main {
            return match scheme.as_str() {
                SCHEME => theme_path(url).map(|_| ()).ok_or("wrong host for the theme scheme"),
                "about" if rest == "blank" => Ok(()),
                _ => Err("the page may not navigate away from the theme"),
            };
        }
        match scheme.as_str() {
            SCHEME => theme_path(url).map(|_| ()).ok_or("wrong host for the theme scheme"),
            "data" if !nav => Ok(()),
            "data" => Err("data: navigation"),
            "blob" => match rest {
                r if theme_path(r).is_some() => Ok(()),
                _ => Err("blob: of another origin"),
            },
            "about" if rest == "blank" || rest == "srcdoc" => Ok(()),
            "http" | "https" | "ws" | "wss" if self.allow_network => match net_authority(url) {
                Some((host, _)) if !is_local_host(&host) => Ok(()),
                Some(_) => Err("a local address (this machine or the local network)"),
                None => Err("not a valid address"),
            },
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
        // (url, nav, main frame)
        for (url, nav, main) in [
            ("forza-theme://theme/index.html", true, true),
            ("forza-theme://theme/index.html", true, false),
            ("forza-theme://theme/a.png", false, false),
            ("data:image/png;base64,AAAA", false, false),
            ("blob:forza-theme://theme/3f2a-uuid", false, false),
            ("blob:forza-theme://theme/3f2a-uuid", true, false),
            ("about:blank", true, true),
            ("about:blank", true, false),
            ("about:srcdoc", true, false),
        ] {
            assert!(p.check(url, nav, main).is_ok(), "{url} should be allowed");
        }
        for (url, nav, main) in [
            ("http://example.com/", false, false),
            ("https://example.com/", true, true),
            ("https://example.com/", true, false),
            ("ws://example.com/", false, false),
            ("wss://example.com/", false, false),
            ("http://127.0.0.1:8080/", false, false),
            ("ftp://example.com/f", true, true),
            ("file:///etc/passwd", true, true),
            ("file:///etc/passwd", false, false),
            ("data:text/html,<script>1</script>", true, true),
            ("data:text/html,<script>1</script>", true, false),
            ("blob:https://example.com/uuid", false, false),
            ("blob:null/uuid", false, false),
            ("blob:forza-theme://other/uuid", false, false),
            ("chrome://gpu", true, true),
            ("devtools://devtools/bundled/inspector.html", true, true),
            ("chrome-extension://abc/x", false, false),
            ("view-source:forza-theme://theme/index.html", true, true),
            ("javascript:alert(1)", true, true),
            ("forza-theme://other/x", false, false),
            ("forza-theme://theme@evil.com/x", false, false),
            ("gopher://x", false, false),
            ("about:version", true, true),
            ("garbage", false, false),
            ("", false, false),
        ] {
            assert!(p.check(url, nav, main).is_err(), "{url} (nav={nav}, main={main}) must be refused");
        }
    }

    #[test]
    fn policy_network_switch_opens_only_the_web_schemes() {
        let p = Policy { allow_network: true };
        for url in ["http://example.com/", "https://example.com/x", "ws://h.example/", "wss://h.example/"] {
            assert!(p.check(url, false, false).is_ok() && p.check(url, true, false).is_ok(), "{url}");
        }
        for url in ["file:///etc/passwd", "chrome://gpu", "devtools://x", "ftp://h/", "data:text/html,x", "chrome-extension://a/b"] {
            assert!(p.check(url, true, false).is_err(), "{url} stays refused");
        }
        assert!(p.check("file:///etc/passwd", false, false).is_err());
    }

    #[test]
    fn the_top_frame_never_leaves_the_theme_even_with_the_network() {
        for allow_network in [false, true] {
            let p = Policy { allow_network };
            // a link, a form post, a meta refresh and `location = ...` are all navigations of the top frame
            for url in ["http://example.com/", "https://example.com/navigate", "http://127.0.0.1:9/navigate", "ws://example.com/", "data:text/html,x", "blob:forza-theme://theme/u", "about:srcdoc"] {
                assert!(p.check(url, true, true).is_err(), "{url} (allow_network={allow_network}) must be refused in the top frame");
            }
            // its own pages are fine, and a sub-resource of the top frame is not a navigation
            assert!(p.check("forza-theme://theme/other.html", true, true).is_ok());
            assert!(p.check("about:blank", true, true).is_ok());
        }
        // an iframe may go to the web with the grant
        assert!(Policy { allow_network: true }.check("https://example.com/f", true, false).is_ok());
        assert!(Policy { allow_network: false }.check("https://example.com/f", true, false).is_err());
    }

    #[test]
    fn local_addresses_stay_refused_with_the_network() {
        let on = Policy { allow_network: true };
        for url in [
            "http://127.0.0.1/", "https://127.0.0.1:8443/x", "http://127.1.2.3/", "ws://127.0.0.1:9/", "http://localhost/", "http://LOCALHOST:8080/", "http://localhost./",
            "http://a.localhost/", "http://printer.local/", "http://router/", "http://10.0.0.5/", "http://172.16.0.1/", "http://172.31.255.255/", "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data", "http://0.0.0.0/", "http://100.64.0.1/", "http://224.0.0.1/", "http://255.255.255.255/",
            "http://[::1]/", "http://[::]/", "http://[fe80::1]/", "http://[fd00::1]/", "http://[fc00::1]/", "http://[::ffff:127.0.0.1]/", "http://[::ffff:192.168.0.1]/",
            "http://[64:ff9b::7f00:1]/", "http://user:pw@127.0.0.1/", "https://user@localhost:1/",
        ] {
            for (nav, main) in [(false, false), (true, false)] {
                let e = on.check(url, nav, main).unwrap_err();
                assert!(e.contains("local address"), "{url}: {e}");
            }
        }
        for url in [
            "http://example.com/", "http://93.184.216.34/", "http://172.15.0.1/", "http://172.32.0.1/", "http://100.63.0.1/", "http://100.128.0.1/", "http://192.169.0.1/",
            "http://169.253.0.1/", "http://[2606:2800:220:1:248:1893:25c8:1946]/", "http://[::ffff:93.184.216.34]/", "http://xn--bcher-kva.example/", "https://a.b.c.d.example.org:8443/x",
        ] {
            assert!(on.check(url, false, false).is_ok(), "{url} is a public address");
        }
    }

    #[test]
    fn authorities_and_ports() {
        let a = |u: &str| net_authority(u);
        assert_eq!(a("https://Example.COM/x"), Some(("example.com".into(), 443)));
        assert_eq!(a("http://example.com:8080/"), Some(("example.com".into(), 8080)));
        assert_eq!(a("wss://h.example/"), Some(("h.example".into(), 443)));
        assert_eq!(a("ws://h.example:81"), Some(("h.example".into(), 81)));
        assert_eq!(a("https://user:pw@example.com/"), Some(("example.com".into(), 443)));
        assert_eq!(a("https://example.com./"), Some(("example.com".into(), 443)));
        assert_eq!(a("http://[::1]/"), Some(("::1".into(), 80)));
        assert_eq!(a("http://[::1]:99/"), Some(("::1".into(), 99)));
        assert_eq!(a("https://example.com:0/"), None);
        assert_eq!(a("https://example.com:99999/"), None);
        assert_eq!(a("ftp://example.com/"), None);
        assert_eq!(a("forza-theme://theme/"), None);
        assert_eq!(a("https:example.com"), None);
        assert_eq!(split_host_port("example.com:443"), Some(("example.com".into(), 443)));
        assert_eq!(split_host_port("[2001:db8::1]:443"), Some(("2001:db8::1".into(), 443)));
        assert_eq!(split_host_port("example.com"), None);
        assert_eq!(split_host_port("example.com:x"), None);
        assert_eq!(split_host_port(":443"), None);
        assert_eq!(split_host_port("a b:443"), None);
        assert_eq!(authority_key("example.com", 443), "example.com:443");
        assert_eq!(authority_key("2001:db8::1", 443), "[2001:db8::1]:443");
        // a key written from a URL and from a CONNECT target is the same
        let (h, p) = net_authority("https://EXAMPLE.com").unwrap();
        let (h2, p2) = split_host_port("example.com:443").unwrap();
        assert_eq!(authority_key(&h, p), authority_key(&h2, p2));
    }

    #[test]
    fn local_ip_ranges() {
        let ip = |s: &str| is_local_ip(s.parse().unwrap());
        for s in [
            "127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.0.1", "169.254.1.1", "0.0.0.0", "0.1.2.3", "100.64.0.1", "100.127.255.255", "224.0.0.1", "239.255.255.255",
            "255.255.255.255", "::", "::1", "::2", "fe80::1", "febf::1", "fc00::1", "fdff::1", "ff02::1", "fec0::1", "::ffff:10.0.0.1", "::ffff:7f00:1", "64:ff9b::a00:1",
            "192.0.0.0", "192.0.0.170", "192.0.0.255", "198.18.0.1", "198.19.255.255",
            "2002:7f00:1::", "2002:0a00:1::1", "2002:c0a8:101::1", "2002:a9fe:1::", "2002:6440::1", "2002::",
        ] {
            assert!(ip(s), "{s} is local");
        }
        for s in ["1.1.1.1", "8.8.8.8", "93.184.216.34", "172.32.0.1", "100.128.0.1", "192.0.2.1", "2606:4700::1111", "2001:db8::1", "::ffff:8.8.8.8", "64:ff9b::808:808",
            "192.0.1.1", "192.0.3.1", "198.17.255.255", "198.20.0.0", "198.51.100.1", "2002:0808:0808::1", "2002:5db8:d822::1", "2003::1"] {
            assert!(!ip(s), "{s} is public");
        }
    }

}
