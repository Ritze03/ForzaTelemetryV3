//! The allow-list proxy of a theme that was granted the network (D15).
//!
//! With `--forza-allow-network` Chromium is pointed at this proxy (`127.0.0.1:<port>`, started
//! before CEF) and **every** connection of the browser goes through it: the page's, and the ones
//! Chromium makes by itself (a time check, a search feature's eligibility request, a preconnect
//! ... whatever a Chromium version adds). The proxy tunnels (`CONNECT host:port`) only to a host
//! and port **a page request named**: the request handlers (`browser.rs`) put the authority of
//! every `http`, `https`, `ws` and `wss` URL they let through into the [`Gate`] before Chromium
//! opens the connection. A connection to anything else is refused with `403`.
//!
//! Why this and not a request handler for "requests that no page made": CEF's request context
//! handler is never asked about the browser process's own requests (tried: with a handler on a
//! context over the helper's profile, the time check and the search request still left, and the
//! handler was not called), so the only place that sees them all is the connection.
//!
//! The proxy also looks up the name itself and **refuses an address that is local** (this
//! machine, the local network, [`theme::is_local_ip`]): that is the check that survives a name
//! that resolves to `127.0.0.1` (DNS rebinding) and covers every kind of request, navigations,
//! form posts, beacons and preconnects included.
//!
//! Plain `http:` (which Chromium sends to a proxy as `GET http://host/path`, not as a `CONNECT`)
//! is forwarded too, one request per connection (see [`parse`]); `ws:` goes through a tunnel.

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use crate::browser::State;
use crate::theme;

/// Largest request head read from a client (a `CONNECT` line and a few headers).
const MAX_HEAD: usize = 16 * 1024;
/// Tunnels open at the same time; a client beyond that is dropped.
const MAX_TUNNELS: usize = 128;
/// Authorities remembered. The page chooses them, so the set is bounded.
const MAX_HOSTS: usize = 4096;
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// What the page asked for, and where to report what was refused.
#[derive(Default)]
pub struct Gate {
    allowed: Mutex<HashSet<String>>,
    report: OnceLock<Weak<State>>,
    tunnels: AtomicUsize,
}

impl Gate {
    /// Let the proxy tunnel to the host and port of `url` (a no-op for URLs that do not connect).
    pub fn allow_url(&self, url: &str) {
        if let Some((host, port)) = theme::net_authority(url) {
            let mut set = self.allowed.lock().unwrap();
            if set.len() < MAX_HOSTS {
                set.insert(theme::authority_key(&host, port));
            }
        }
    }

    fn is_allowed(&self, key: &str) -> bool {
        self.allowed.lock().unwrap().contains(key)
    }

    /// Where refusals are reported (the control channel's `blocked` lines).
    pub fn attach(&self, state: &Arc<State>) {
        let _ = self.report.set(Arc::downgrade(state));
    }

    fn refused(&self, what: &str, why: &str) {
        if let Some(state) = self.report.get().and_then(Weak::upgrade) {
            state.blocked(&format!("proxy:{what}"), why, false);
        }
    }
}

/// Start the proxy on a free loopback port and return the port. The threads live as long as the
/// process.
pub fn start(gate: Arc<Gate>) -> io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        for client in listener.incoming().flatten() {
            if gate.tunnels.fetch_add(1, Ordering::AcqRel) >= MAX_TUNNELS {
                gate.tunnels.fetch_sub(1, Ordering::AcqRel);
                continue; // dropped
            }
            let gate = gate.clone();
            std::thread::spawn(move || {
                let _ = serve(client, &gate);
                gate.tunnels.fetch_sub(1, Ordering::AcqRel);
            });
        }
    });
    Ok(port)
}

/// Read the request head: up to the blank line, at most [`MAX_HEAD`] bytes. Returns the head and
/// whatever came after it in the same read.
fn read_head(c: &mut TcpStream) -> io::Result<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let n = c.read(&mut chunk)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buf.split_off(end + 4);
            return Ok((String::from_utf8_lossy(&buf).into_owned(), rest));
        }
        if buf.len() > MAX_HEAD {
            return Err(io::Error::other("request head too long"));
        }
    }
}

fn reply(c: &mut TcpStream, status: &str) {
    let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
}

/// What a client asked of the proxy.
#[derive(Debug, PartialEq)]
enum Wanted {
    /// `CONNECT host:port`: https and wss, and ws through a tunnel.
    Tunnel { host: String, port: u16 },
    /// `GET http://host/path`: plain http. `head` is the request to send on, rewritten (see [`parse`]).
    Forward { host: String, port: u16, head: Vec<u8> },
}

/// Understand a request head. `None` = not something the proxy serves (answered with 400).
///
/// Plain http is forwarded one request per connection: the request line is rewritten from the
/// absolute form Chromium sends to a proxy (`GET http://host/p HTTP/1.1`) to the origin form
/// (`GET /p HTTP/1.1`), and `Connection: close` replaces the connection headers, so the server
/// closes after its answer and the next request of the client opens a new proxy connection (and
/// is judged again). The body, if any, follows the head unchanged.
fn parse(head: &str) -> Option<Wanted> {
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !version.starts_with("HTTP/1.") || method.is_empty() {
        return None;
    }
    if method == "CONNECT" {
        let (host, port) = theme::split_host_port(target)?;
        return Some(Wanted::Tunnel { host, port });
    }
    let after = target.strip_prefix("http://")?;
    let (host, port) = theme::net_authority(target)?;
    let path = match after.find(['/', '?']) {
        None => "/".to_owned(),
        Some(i) if after[i..].starts_with('?') => format!("/{}", &after[i..]),
        Some(i) => after[i..].to_owned(),
    };
    let mut out = format!("{method} {path} HTTP/1.1\r\n");
    for line in lines.take_while(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(name.as_str(), "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive") {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    Some(Wanted::Forward { host, port, head: out.into_bytes() })
}

fn serve(mut client: TcpStream, gate: &Gate) -> io::Result<()> {
    client.set_read_timeout(Some(HEAD_TIMEOUT))?;
    let (head, rest) = read_head(&mut client)?;
    let Some(wanted) = parse(&head) else {
        reply(&mut client, "400 Bad Request");
        return Ok(());
    };
    let (host, port, first) = match wanted {
        Wanted::Tunnel { host, port } => (host, port, None),
        Wanted::Forward { host, port, head } => (host, port, Some(head)),
    };
    let key = theme::authority_key(&host, port);
    if !gate.is_allowed(&key) {
        gate.refused(&key, "not requested by the page");
        reply(&mut client, "403 Forbidden");
        return Ok(());
    }
    // The lookup is ours, so the answer can be judged: a name for a local address is refused.
    let addrs: Vec<_> = match (host.as_str(), port).to_socket_addrs() {
        Ok(a) => a.collect(),
        Err(_) => {
            reply(&mut client, "502 Bad Gateway");
            return Ok(());
        }
    };
    if addrs.is_empty() || addrs.iter().any(|a| theme::is_local_ip(a.ip())) {
        gate.refused(&key, "resolves to a local address");
        reply(&mut client, "403 Forbidden");
        return Ok(());
    }
    let Some(mut up) = addrs.iter().find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIMEOUT).ok()) else {
        reply(&mut client, "502 Bad Gateway");
        return Ok(());
    };
    match first {
        None => client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?,
        Some(head) => up.write_all(&head)?,
    }
    client.set_read_timeout(None)?;
    if !rest.is_empty() {
        up.write_all(&rest)?;
    }
    let (mut client_r, mut up_w) = (client.try_clone()?, up.try_clone()?);
    let pump = std::thread::spawn(move || {
        let _ = io::copy(&mut client_r, &mut up_w);
        let _ = up_w.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut up, &mut client);
    let _ = client.shutdown(Shutdown::Write);
    let _ = pump.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_heads() {
        let tunnel = |h: &str, p: u16| Some(Wanted::Tunnel { host: h.into(), port: p });
        assert_eq!(parse("CONNECT Example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n"), tunnel("example.com", 443));
        assert_eq!(parse("CONNECT [::1]:443 HTTP/1.1\r\n"), tunnel("::1", 443));
        for bad in ["connect example.com:443 HTTP/1.1", "CONNECT example.com:443 SPDY/3", "CONNECT example.com:443 HTTP/1.1 extra", "CONNECT nonsense HTTP/1.1", "", "GET / HTTP/1.1", "GET https://example.com/ HTTP/1.1", "GET ftp://example.com/ HTTP/1.1", "GET http:// HTTP/1.1"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn plain_http_is_rewritten_to_one_request_per_connection() {
        let head = "POST http://User@Example.com:8080/a/b?q=1 HTTP/1.1\r\nHost: example.com:8080\r\nProxy-Connection: keep-alive\r\nConnection: keep-alive\r\nKeep-Alive: 5\r\nProxy-Authorization: x\r\nContent-Length: 3\r\nUser-Agent: t\r\n\r\n";
        let Some(Wanted::Forward { host, port, head }) = parse(head) else { panic!("not forwarded") };
        assert_eq!((host.as_str(), port), ("example.com", 8080));
        assert_eq!(String::from_utf8(head).unwrap(), "POST /a/b?q=1 HTTP/1.1\r\nHost: example.com:8080\r\nContent-Length: 3\r\nUser-Agent: t\r\nConnection: close\r\n\r\n");
        // no path, a query without a path, the default port
        let f = |h: &str| match parse(h) {
            Some(Wanted::Forward { port, head, .. }) => (port, String::from_utf8(head).unwrap().lines().next().unwrap().to_string()),
            other => panic!("{other:?}"),
        };
        assert_eq!(f("GET http://example.com HTTP/1.1\r\n\r\n"), (80, "GET / HTTP/1.1".into()));
        assert_eq!(f("GET http://example.com?x=1 HTTP/1.1\r\n\r\n"), (80, "GET /?x=1 HTTP/1.1".into()));
    }

    /// A raw request through a running proxy: the status line of the answer.
    fn ask(port: u16, request: &str) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        String::from_utf8_lossy(&got).lines().next().unwrap_or("").to_string()
    }

    #[test]
    fn only_what_a_page_asked_for_is_tunnelled_and_never_a_local_address() {
        // a "server" on loopback: the proxy must refuse it (local), even when the page asked for it
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let sport = server.local_addr().unwrap().port();
        let gate = Arc::new(Gate::default());
        let port = start(gate.clone()).unwrap();

        // not asked for
        assert_eq!(ask(port, "CONNECT example.com:443 HTTP/1.1\r\n\r\n"), "HTTP/1.1 403 Forbidden");
        // plain http obeys the same list
        assert_eq!(ask(port, "GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n"), "HTTP/1.1 403 Forbidden");
        gate.allow_url(&format!("http://127.0.0.1:{sport}/"));
        assert_eq!(ask(port, &format!("GET http://127.0.0.1:{sport}/ HTTP/1.1\r\nHost: x\r\n\r\n")), "HTTP/1.1 403 Forbidden"); // allowed, but local
        // garbage
        assert_eq!(ask(port, "CONNECT nonsense HTTP/1.1\r\n\r\n"), "HTTP/1.1 400 Bad Request"); // not a host:port
        // asked for, but the address is local: refused after the lookup
        gate.allow_url(&format!("https://127.0.0.1:{sport}/"));
        gate.allow_url(&format!("https://localhost:{sport}/")); // a name for loopback
        server.set_nonblocking(true).unwrap();
        assert_eq!(ask(port, &format!("CONNECT 127.0.0.1:{sport} HTTP/1.1\r\n\r\n")), "HTTP/1.1 403 Forbidden");
        assert_eq!(ask(port, &format!("CONNECT localhost:{sport} HTTP/1.1\r\n\r\n")), "HTTP/1.1 403 Forbidden");
        assert!(server.accept().is_err(), "the proxy must never have connected to the local server");
        // the authority is exact: another port of an allowed host is not allowed
        gate.allow_url("https://example.org/");
        assert_eq!(ask(port, "CONNECT example.org:8443 HTTP/1.1\r\n\r\n"), "HTTP/1.1 403 Forbidden");
        // a head with no end is cut off
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(&vec![b'a'; MAX_HEAD + 4096]).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut sink = Vec::new();
        let _ = c.read_to_end(&mut sink); // closed by the proxy without a tunnel
        assert!(sink.is_empty() || !String::from_utf8_lossy(&sink).contains("200"));
    }

    #[test]
    fn the_allow_list_is_bounded_and_keyed_by_host_and_port() {
        let gate = Gate::default();
        gate.allow_url("https://Example.com/x");
        gate.allow_url("ftp://ignored.example/");
        gate.allow_url("forza-theme://theme/a");
        assert!(gate.is_allowed("example.com:443"));
        assert!(!gate.is_allowed("example.com:80") && !gate.is_allowed("ignored.example:21"));
        for i in 0..MAX_HOSTS + 10 {
            gate.allow_url(&format!("https://h{i}.example/"));
        }
        assert_eq!(gate.allowed.lock().unwrap().len(), MAX_HOSTS);
    }
}
