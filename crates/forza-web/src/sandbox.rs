//! Chromium's own sandbox for the helper (D24): is it available here, and which kind?
//!
//! Chromium (browser process) decides by itself, in `ZygoteHostImpl::Init`: no `--no-sandbox` ->
//! the **namespace sandbox** if `Credentials::CanCreateProcessInNewUserNS()`, else the **setuid
//! sandbox** if a `chrome-sandbox` binary sits next to the executable, else `LOG(FATAL)` "No
//! usable sandbox!" (the helper dies with SIGTRAP). A theme must still show on such a machine, so
//! the helper asks the same question **first** and, when the answer is no, starts Chromium with
//! `no_sandbox` and says so (the `sandbox` member of the `ready` line; the app logs it).
//!
//! The probe is Chromium's own (fork a child, `unshare(CLONE_NEWUSER)`, map the ids, a second
//! `unshare(CLONE_NEWUSER)`) plus the two namespaces its zygote then creates (`CLONE_NEWNET`,
//! `CLONE_NEWPID`): a policy that lets the first `unshare` succeed but strips the capabilities in
//! the new namespace (Ubuntu 23.10+'s AppArmor restriction) fails there. Nothing is installed or
//! changed on the machine.

//! **Windows:** Chromium's sandbox there needs the "bootstrap" build model of CEF 158 (the helper
//! built as a client DLL that `bootstrap.exe` loads, with the sandbox linked in); the helper is a
//! plain executable, so there it runs **without** the sandbox and says so in `ready` (`off` + the
//! reason), which the app shows on the Theme page. `docs/features/themes.md`, "Windows (I19)".

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Unprivileged user namespaces (+ pid / net namespaces, seccomp-bpf on top).
    Namespace,
    /// A root-owned setuid `chrome-sandbox` next to the helper binary.
    #[cfg_attr(windows, allow(dead_code))] // Linux only
    Setuid,
    Off,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Namespace => "namespace",
            Kind::Setuid => "setuid",
            Kind::Off => "off",
        }
    }
}

pub struct Decision {
    pub kind: Kind,
    /// Why it is off (empty otherwise): one sentence for the log.
    pub why: String,
}

impl Decision {
    #[cfg_attr(windows, allow(dead_code))] // Linux only
    fn on(kind: Kind) -> Self {
        Self { kind, why: String::new() }
    }
    fn off(why: impl Into<String>) -> Self {
        Self { kind: Kind::Off, why: why.into() }
    }
}

/// `flags` = the Chromium switches the app passed (`--forza-chromium-flags`). A `no-sandbox` there
/// is the explicit opt-out (`FORZA_WEB_FLAGS=no-sandbox`, for debugging).
pub fn decide(flags: &[String]) -> Decision {
    if flags.iter().any(|f| f == "no-sandbox") {
        return Decision::off("the no-sandbox flag was given (FORZA_WEB_FLAGS)");
    }
    #[cfg(windows)]
    {
        Decision::off("on Windows the helper is a plain executable, and Chromium's sandbox there needs the bootstrap build of it (not built yet)")
    }
    #[cfg(unix)]
    {
        // Chromium refuses a sandbox for root (and exits); nothing to probe.
        if unsafe { libc::geteuid() } == 0 {
            return Decision::off("the helper runs as root, which Chromium does not sandbox");
        }
        let ns = match probe_userns() {
            Ok(()) => return Decision::on(Kind::Namespace),
            Err(e) => e,
        };
        if setuid_helper_usable() {
            return Decision::on(Kind::Setuid);
        }
        Decision::off(format!(
            "unprivileged user namespaces are not available here ({ns}) and there is no setuid chrome-sandbox next to the helper"
        ))
    }
}

#[cfg(unix)]
/// `chrome-sandbox` next to our own executable, as Chromium wants it: root-owned, setuid, others
/// may execute (`SetuidSandboxHost`, 4755). Never created by us: that needs root.
fn setuid_helper_usable() -> bool {
    let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("chrome-sandbox"))) else { return false };
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.uid() == 0 && m.mode() & 0o4001 == 0o4001)
}

#[cfg(unix)]
fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

#[cfg(unix)]
/// Write `text` to `path` with raw syscalls (the forked child must not allocate).
unsafe fn put(path: &CString, text: &[u8]) -> bool {
    let fd = libc::open(path.as_ptr(), libc::O_WRONLY);
    if fd < 0 {
        return false;
    }
    let ok = libc::write(fd, text.as_ptr().cast(), text.len()) == text.len() as isize;
    libc::close(fd);
    ok
}

#[cfg(unix)]
/// The user-namespace probe. `Err` says which step failed, with the OS error.
fn probe_userns() -> Result<(), String> {
    // Everything the child needs is built before the fork: it may only make plain syscalls.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let (uid_map, gid_map) = (format!("0 {uid} 1\n"), format!("0 {gid} 1\n"));
    let paths = ["/proc/self/setgroups", "/proc/self/uid_map", "/proc/self/gid_map"].map(|p| CString::new(p).unwrap());
    let texts: [&[u8]; 3] = [b"deny", uid_map.as_bytes(), gid_map.as_bytes()];
    let mut pipe = [0i32; 2];
    // SAFETY: fork in a process that has not started any thread yet (called first thing in `main`);
    // the child only calls async-signal-safe functions and ends with `_exit`.
    unsafe {
        if libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(format!("pipe: {}", std::io::Error::last_os_error()));
        }
        let pid = libc::fork();
        if pid < 0 {
            let e = std::io::Error::last_os_error();
            libc::close(pipe[0]);
            libc::close(pipe[1]);
            return Err(format!("fork: {e}"));
        }
        if pid == 0 {
            // step 1: the namespace, 2: the id maps, 3: what the zygote creates, 4: Chromium's own check
            let fail = |step: u8| {
                let msg = [step, errno() as u8];
                libc::write(pipe[1], msg.as_ptr().cast(), 2);
                libc::_exit(1)
            };
            if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                fail(1);
            }
            for (p, t) in paths.iter().zip(texts) {
                if !put(p, t) {
                    fail(2);
                }
            }
            if libc::unshare(libc::CLONE_NEWNET | libc::CLONE_NEWPID) != 0 {
                fail(3);
            }
            if libc::unshare(libc::CLONE_NEWUSER) != 0 {
                fail(4);
            }
            libc::_exit(0)
        }
        libc::close(pipe[1]);
        let mut msg = [0u8; 2];
        let n = libc::read(pipe[0], msg.as_mut_ptr().cast(), 2);
        libc::close(pipe[0]);
        let mut status = 0;
        libc::waitpid(pid, &mut status, 0);
        if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
            return Ok(());
        }
        let what = match msg[0] {
            1 => "unshare(CLONE_NEWUSER)",
            2 => "writing the uid/gid maps",
            3 => "unshare(CLONE_NEWNET | CLONE_NEWPID) inside the new user namespace",
            4 => "a second unshare(CLONE_NEWUSER)",
            _ => "the probe process",
        };
        let why = if n == 2 { std::io::Error::from_raw_os_error(msg[1] as i32).to_string() } else { "it ended unexpectedly".into() };
        let why = why.split(" (os error").next().unwrap_or_default().to_owned();
        Err(format!("{what}: {why}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_no_sandbox_flag_is_the_opt_out() {
        let d = decide(&["disable-gpu".into(), "no-sandbox".into()]);
        assert_eq!(d.kind, Kind::Off);
        assert!(d.why.contains("no-sandbox"));
    }

    #[test]
    fn an_unrelated_flag_does_not_turn_it_off_and_the_decision_is_explained() {
        // Depends on the machine: either a sandbox is available or the reason says why not.
        let d = decide(&["disable-gpu".into()]);
        assert_eq!(d.kind == Kind::Off, !d.why.is_empty());
    }

    #[test]
    fn kind_names_are_the_protocol_values() {
        assert_eq!([Kind::Namespace, Kind::Setuid, Kind::Off].map(Kind::as_str), ["namespace", "setuid", "off"]);
    }
}
