//! Command-line flags, parsed by hand over `std::env::args_os` (no clap: there are few flags).
//! Runs at the very top of `main()`, before any window or GUI setup, so the flags that do a job
//! and exit never open a window. Output here is plain English console text, not UI strings.
//!
//! Adding a flag: a field or variant in [`Cli`], an arm in [`parse`], a line in [`HELP`], and an arm in
//! [`run_or_exit`].
//!
//! Exit codes: 0 = done, 1 = the job failed (theme refused, helper or runtime missing ...),
//! 2 = bad command line.
//!
//! **Windows:** the release app is a GUI-subsystem program (no console window when started by a
//! double click), which has no stdout or stderr of its own. Before a flag prints anything,
//! [`console::attach`] joins the console of the program that started it (`cmd`, PowerShell) and
//! points the two output handles at it (unless they were redirected), so the text appears where the
//! person typed. See "Windows (I19)" in `docs/features/themes.md` for what that cannot do.

use std::ffi::OsString;
use std::path::PathBuf;

use super::fake::Scenario;

#[derive(Debug, PartialEq)]
pub enum Cli {
    /// No flags: start the app as usual.
    Run,
    /// `--install-theme <folder or .zip>`: install and exit.
    InstallTheme(PathBuf),
    /// `--help` / `-h`: print [`HELP`] and exit.
    Help,
    /// `--test-overlay [theme]`: the app with a fake game and the overlay shown.
    TestOverlay(TestOpts),
    /// `--screenshot <file.png>`: one picture of a theme, then exit; no display.
    Screenshot(ShotOpts),
}

#[derive(Debug, PartialEq)]
pub struct TestOpts {
    /// An installed theme's id or a folder (see `testmode::resolve_arg`); `None` = the example.
    pub theme: Option<String>,
    pub scenario: Scenario,
    /// `--settings FILE`: the theme's settings for this run (see [`HELP`]).
    pub settings: Option<PathBuf>,
    /// `--real-map`: roads, POIs and race lines from the user's game files, not the sample.
    pub real_map: bool,
}

#[derive(Debug, PartialEq)]
pub struct ShotOpts {
    pub theme: Option<String>,
    pub scenario: Scenario,
    pub settings: Option<PathBuf>,
    pub real_map: bool,
    pub file: PathBuf,
    /// Script time in seconds; `None` = a mid-point of the scenario (`screenshot::default_at`).
    pub at: Option<f64>,
    pub size: (u32, u32),
}

/// Default picture size of `--screenshot`.
pub const DEFAULT_SIZE: (u32, u32) = (1920, 1080);

pub const HELP: &str = "\
Forza Telemetry V3

Usage: forza-telemetry [OPTIONS]

Options:
  --install-theme <PATH>  Install an HTML overlay theme from a folder or a .zip file
                          into the app's themes folder, then exit
  --test-overlay [THEME]  Start the app with a fake game instead of the real one and show
                          the overlay with THEME (an installed theme's id, or the path of a
                          theme folder, run as it is and reloaded when its files change;
                          default: example). The UDP port stays free and no setting is saved
  --screenshot <FILE.PNG> Draw one picture of THEME (see --theme) into FILE.PNG and exit.
                          Needs no display
  --theme <THEME>         The theme for --screenshot (same as the one after --test-overlay)
  --scenario <NAME>       The part of the fake game to play, for --test-overlay and
                          --screenshot: all (default), freeroam, race, drift, pause
  --settings <FILE.JSON>  The theme's own settings for this run, for --test-overlay and
                          --screenshot: a JSON object read from FILE.JSON instead of the
                          app's data folder. It is never written; with --test-overlay a
                          change of the file shows in the running theme
  --real-map              For a theme that asks for roads, POIs or race lines (\"data\" in
                          its theme.json): give it the real game files' data instead of the
                          built-in sample, for --test-overlay and --screenshot. Needs the
                          game installed; the first read takes a while
  --at <SECONDS>          --screenshot only: the time inside the scenario (default: a
                          mid-point where there is something to see)
  --size <WIDTHxHEIGHT>   --screenshot only: the picture size (default: 1920x1080)
  -h, --help              Show this help and exit

Exit codes: 0 done, 1 the job failed, 2 wrong command line.
";

/// The value of an option: the part after `=` if it was written `--name=value`, else the next argument.
fn value(inline: Option<String>, args: &mut std::vec::IntoIter<OsString>, what: &str) -> Result<OsString, String> {
    match inline {
        Some(v) => Ok(v.into()),
        None => match args.next() {
            Some(v) if !v.to_string_lossy().starts_with("--") => Ok(v),
            _ => Err(what.to_string()),
        },
    }
}

fn once<T>(slot: &mut Option<T>, v: T, flag: &str) -> Result<(), String> {
    if slot.replace(v).is_some() {
        return Err(format!("{flag} was given twice"));
    }
    Ok(())
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let bad = || format!("--size needs WIDTHxHEIGHT such as 1920x1080 (1 to 7680 by 1 to 4320), not \"{s}\"");
    let (w, h) = s.split_once(['x', 'X']).ok_or_else(bad)?;
    match (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
        (Ok(w @ 1..=7680), Ok(h @ 1..=4320)) => Ok((w, h)),
        _ => Err(bad()),
    }
}

fn parse_scenario(s: &str) -> Result<Scenario, String> {
    Scenario::from_name(s).ok_or_else(|| format!("unknown scenario \"{s}\" (one of: {})", Scenario::NAMES.join(", ")))
}

/// Parse the arguments after the program name. `Err` is a message for the user.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Cli, String> {
    let all: Vec<OsString> = args.into_iter().collect();
    // `-h` / `--help` anywhere wins, even next to a mistake.
    if all.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Cli::Help);
    }
    let mut args = all.into_iter();
    let (mut install, mut test, mut shot) = (None::<PathBuf>, None::<Option<String>>, None::<PathBuf>);
    let (mut theme, mut scenario, mut at, mut size) = (None::<String>, None::<Scenario>, None::<f64>, None::<(u32, u32)>);
    let mut settings = None::<PathBuf>;
    let mut real_map = false;
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            return Err(format!("unknown argument \"{}\" (try --help)", arg.to_string_lossy()));
        };
        let (name, inline) = match text.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (text, None),
        };
        match name {
            "--install-theme" => {
                let p = value(inline, &mut args, "--install-theme needs a theme folder or a .zip file after it")?;
                once(&mut install, PathBuf::from(p), name)?;
            }
            "--test-overlay" => {
                // The theme is optional: the next argument, unless it is another option.
                let t = match inline {
                    Some(v) => Some(v),
                    None => match args.as_slice().first().and_then(|n| n.to_str()) {
                        Some(n) if !n.starts_with('-') => {
                            let n = n.to_string();
                            args.next();
                            Some(n)
                        }
                        _ => None,
                    },
                };
                if t.as_deref() == Some("") {
                    return Err("--test-overlay: the theme is empty (give an installed theme's id or a theme folder, or leave it out for the example)".into());
                }
                once(&mut test, t, name)?;
            }
            "--screenshot" => {
                let p = PathBuf::from(value(inline, &mut args, "--screenshot needs a file name such as shot.png after it")?);
                if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                    return Err(format!("the screenshot file must end in .png (got \"{}\")", p.display()));
                }
                once(&mut shot, p, name)?;
            }
            "--theme" => {
                let v = value(inline, &mut args, "--theme needs an installed theme's id or a theme folder after it")?;
                if v.is_empty() {
                    return Err("--theme: the theme is empty (give an installed theme's id or a theme folder)".into());
                }
                once(&mut theme, v.to_string_lossy().into_owned(), name)?;
            }
            "--scenario" => {
                let v = value(inline, &mut args, &format!("--scenario needs a name after it (one of: {})", Scenario::NAMES.join(", ")))?;
                once(&mut scenario, parse_scenario(&v.to_string_lossy())?, name)?;
            }
            "--settings" => {
                let v = value(inline, &mut args, "--settings needs the path of a JSON file after it")?;
                if v.is_empty() {
                    return Err("--settings: the file name is empty".into());
                }
                once(&mut settings, PathBuf::from(v), name)?;
            }
            "--real-map" => {
                if inline.is_some() {
                    return Err("--real-map takes no value".into());
                }
                if std::mem::replace(&mut real_map, true) {
                    return Err("--real-map was given twice".into());
                }
            }
            "--at" => {
                let v = value(inline, &mut args, "--at needs a number of seconds after it")?;
                let s = v.to_string_lossy();
                let secs = s.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
                once(&mut at, secs.ok_or_else(|| format!("--at needs a number of seconds, 0 or more, not \"{s}\""))?, name)?;
            }
            "--size" => {
                let v = value(inline, &mut args, "--size needs WIDTHxHEIGHT such as 1920x1080 after it")?;
                once(&mut size, parse_size(&v.to_string_lossy())?, name)?;
            }
            _ => return Err(format!("unknown argument \"{}\" (try --help)", arg.to_string_lossy())),
        }
    }

    let mode_given = test.is_some() || shot.is_some();
    if let Some(path) = install {
        if mode_given || theme.is_some() || scenario.is_some() || at.is_some() || size.is_some() || settings.is_some() || real_map {
            return Err("--install-theme cannot be combined with other options".into());
        }
        return Ok(Cli::InstallTheme(path));
    }
    if test.is_some() && shot.is_some() {
        return Err("--test-overlay and --screenshot cannot be used together".into());
    }
    if !mode_given {
        for (flag, given) in [("--theme", theme.is_some()), ("--scenario", scenario.is_some()), ("--settings", settings.is_some()), ("--real-map", real_map), ("--at", at.is_some()), ("--size", size.is_some())] {
            if given {
                let needs = if flag == "--at" || flag == "--size" { "--screenshot" } else { "--test-overlay or --screenshot" };
                return Err(format!("{flag} needs {needs}"));
            }
        }
        return Ok(Cli::Run);
    }
    let scenario = scenario.unwrap_or(Scenario::All);
    match (test, shot) {
        (Some(positional), None) => {
            if at.is_some() || size.is_some() {
                return Err(format!("{} needs --screenshot", if at.is_some() { "--at" } else { "--size" }));
            }
            if positional.is_some() && theme.is_some() {
                return Err("the theme was given twice (after --test-overlay and with --theme)".into());
            }
            Ok(Cli::TestOverlay(TestOpts { theme: positional.or(theme), scenario, settings, real_map }))
        }
        (None, Some(file)) => Ok(Cli::Screenshot(ShotOpts { theme, scenario, settings, real_map, file, at, size: size.unwrap_or(DEFAULT_SIZE) })),
        _ => unreachable!("both and neither are handled above"),
    }
}

/// Handle the command line. Returns when the app should start (normally, or in test mode);
/// otherwise does the job and exits the process (0 on success, 1 when the job failed, 2 for a bad
/// command line).
pub fn run_or_exit() {
    let parsed = parse(std::env::args_os().skip(1));
    if !matches!(parsed, Ok(Cli::Run)) {
        console::attach(); // every other outcome says something
    }
    match parsed {
        Ok(Cli::Run) => {}
        Ok(Cli::Help) => {
            print!("{HELP}");
            std::process::exit(0);
        }
        Ok(Cli::InstallTheme(path)) => match super::install(&path) {
            Ok(done) => {
                let verb = if done.replaced { "Updated" } else { "Installed" };
                println!("{verb} theme \"{}\" in {}", done.id, done.dir.display());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Cannot install \"{}\": {e}", path.display());
                std::process::exit(1);
            }
        },
        Ok(Cli::TestOverlay(o)) => start_test_mode(o),
        Ok(Cli::Screenshot(o)) => screenshot(o),
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    }
}

/// Output for the flags in a Windows console (see the module doc); nothing to do elsewhere.
mod console {
    /// Join the parent's console and give stdout / stderr a handle on it where they have none.
    /// Harmless when there is no parent console (a double click: nothing to print to) or the process
    /// has a console already (a debug build, which is a console program).
    #[cfg(windows)]
    pub fn attach() {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
        // SAFETY: plain console calls at the start of `main`, before any other thread exists. The
        // opened `CONOUT$` handle is handed to the process's standard handle slot and never closed.
        unsafe {
            if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
                return;
            }
            for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                let h = GetStdHandle(which);
                // A redirected stream (`> file`, `| more`) has a valid handle already: keep it.
                if h.is_null() || h == INVALID_HANDLE_VALUE {
                    if let Ok(f) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                        SetStdHandle(which, f.into_raw_handle() as HANDLE);
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    pub fn attach() {}
}

/// The helper and the Chromium runtime must be there before the window opens: a person who asks
/// to test a theme is not served by the built-in HUD that the overlay falls back to (one log line)
/// when they are missing. (`--screenshot` needs them as well and fails at its own start.)
fn check_runtime() -> Result<(), String> {
    super::host::find_helper()?;
    super::host::find_runtime()?;
    Ok(())
}

/// `--settings FILE`: it must be a usable settings file now (a person who names a file wants to be
/// told at once when it is wrong, not to get the defaults); then the run takes its settings from it.
fn use_settings_file(path: &std::path::Path) -> Result<(), String> {
    match super::settings::read_file(path) {
        Ok(Some(_)) => {
            super::settings::set_cli_file(path.to_path_buf());
            Ok(())
        }
        Ok(None) => Err(format!("--settings: the file \"{}\" does not exist", path.display())),
        Err(e) => Err(format!("--settings: the file \"{}\" cannot be used: {e}", path.display())),
    }
}

fn start_test_mode(o: TestOpts) {
    let resolved = check_runtime()
        .and_then(|()| o.settings.as_deref().map_or(Ok(()), use_settings_file))
        .and_then(|()| super::testmode::resolve_arg(o.theme.as_deref()));
    match resolved {
        Ok(theme) => {
            eprintln!(
                "Test mode: theme \"{}\"{}, scenario {}. A fake game replaces the real one; no setting is saved. Close the window (or press Ctrl+C) to stop.",
                theme.id,
                theme.dir.as_ref().map(|d| format!(" from {}", d.display())).unwrap_or_default(),
                o.scenario.name()
            );
            super::testmode::set_real_map(o.real_map);
            super::testmode::start(o.scenario, theme);
        }
        Err(e) => {
            eprintln!("Cannot start the test mode: {e}");
            std::process::exit(1);
        }
    }
}

fn screenshot(o: ShotOpts) {
    super::testmode::set_real_map(o.real_map);
    let opts = super::screenshot::Opts { theme: o.theme, scenario: o.scenario, file: o.file, at: o.at, size: o.size };
    match o.settings.as_deref().map_or(Ok(()), use_settings_file).and_then(|()| super::screenshot::run(&opts)) {
        Ok(done) => {
            println!("{done}");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("Cannot take the screenshot: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Cli, String> {
        parse(a.iter().map(OsString::from))
    }

    fn err(a: &[&str]) -> String {
        p(a).unwrap_err()
    }

    #[test]
    fn parses() {
        assert_eq!(p(&[]), Ok(Cli::Run));
        assert_eq!(p(&["--help"]), Ok(Cli::Help));
        assert_eq!(p(&["-h"]), Ok(Cli::Help));
        assert_eq!(p(&["--install-theme", "x.zip"]), Ok(Cli::InstallTheme("x.zip".into())));
        assert!(p(&["--install-theme"]).unwrap_err().contains("needs"));
        assert!(p(&["--nope"]).unwrap_err().contains("unknown argument \"--nope\""));
        assert!(p(&["stray"]).is_err());
    }

    #[test]
    fn test_overlay_takes_an_optional_theme() {
        let t = |theme: Option<&str>, scenario| Ok(Cli::TestOverlay(TestOpts { theme: theme.map(String::from), scenario, settings: None, real_map: false }));
        assert_eq!(p(&["--test-overlay"]), t(None, Scenario::All));
        assert_eq!(p(&["--test-overlay", "mine"]), t(Some("mine"), Scenario::All));
        assert_eq!(p(&["--test-overlay", "./my theme"]), t(Some("./my theme"), Scenario::All));
        assert_eq!(p(&["--test-overlay=mine"]), t(Some("mine"), Scenario::All));
        // an option after it is not its theme
        assert_eq!(p(&["--test-overlay", "--scenario", "race"]), t(None, Scenario::Race));
        assert_eq!(p(&["--scenario", "Drift", "--test-overlay", "x"]), t(Some("x"), Scenario::Drift));
        assert_eq!(p(&["--test-overlay", "--theme", "x"]), t(Some("x"), Scenario::All));
        assert_eq!(p(&["--scenario=pause", "--test-overlay"]), t(None, Scenario::Pause));
    }

    #[test]
    fn an_empty_theme_is_refused_directly() {
        for a in [&["--test-overlay="][..], &["--test-overlay", ""], &["--scenario", "race", "--test-overlay="]] {
            let e = err(a);
            assert!(e.starts_with("--test-overlay: the theme is empty"), "{a:?}: {e}");
        }
        for a in [&["--screenshot", "o.png", "--theme="][..], &["--screenshot", "o.png", "--theme", ""], &["--test-overlay", "--theme="]] {
            let e = err(a);
            assert!(e.starts_with("--theme: the theme is empty"), "{a:?}: {e}");
        }
    }

    #[test]
    fn screenshot_options() {
        let want = |theme: Option<&str>, scenario, at, size| {
            Ok(Cli::Screenshot(ShotOpts { theme: theme.map(String::from), scenario, settings: None, real_map: false, file: "o.png".into(), at, size }))
        };
        assert_eq!(p(&["--screenshot", "o.png"]), want(None, Scenario::All, None, (1920, 1080)));
        assert_eq!(
            p(&["--screenshot", "o.png", "--theme", "t", "--scenario", "race", "--at", "12.5", "--size", "800x600"]),
            want(Some("t"), Scenario::Race, Some(12.5), (800, 600))
        );
        assert_eq!(p(&["--at=0", "--size=3840X2160", "--screenshot=o.png"]), want(None, Scenario::All, Some(0.0), (3840, 2160)));
    }

    #[test]
    fn scenario_names_are_checked() {
        let e = err(&["--test-overlay", "--scenario", "nope"]);
        assert!(e.contains("unknown scenario \"nope\""), "{e}");
        for n in Scenario::NAMES {
            assert!(e.contains(n), "{e} lists {n}");
        }
        assert!(err(&["--scenario"]).contains("needs a name"));
        assert!(err(&["--screenshot", "o.png", "--scenario"]).contains("needs a name"));
    }

    #[test]
    fn real_map_belongs_to_the_test_modes() {
        assert!(matches!(p(&["--test-overlay", "--real-map"]), Ok(Cli::TestOverlay(TestOpts { real_map: true, .. }))));
        assert!(matches!(p(&["--screenshot", "o.png", "--real-map"]), Ok(Cli::Screenshot(ShotOpts { real_map: true, .. }))));
        assert!(matches!(p(&["--test-overlay"]), Ok(Cli::TestOverlay(TestOpts { real_map: false, .. }))));
        assert_eq!(err(&["--real-map"]), "--real-map needs --test-overlay or --screenshot");
        assert!(err(&["--install-theme", "x", "--real-map"]).contains("cannot be combined"));
        assert!(err(&["--test-overlay", "--real-map=1"]).contains("takes no value"));
        assert!(err(&["--test-overlay", "--real-map", "--real-map"]).contains("twice"));
    }

    #[test]
    fn settings_file_belongs_to_the_test_modes() {
        let f = Some(PathBuf::from("s.json"));
        assert_eq!(p(&["--test-overlay", "--settings", "s.json"]), Ok(Cli::TestOverlay(TestOpts { theme: None, scenario: Scenario::All, settings: f.clone(), real_map: false })));
        assert!(matches!(p(&["--screenshot", "o.png", "--settings=s.json"]), Ok(Cli::Screenshot(ShotOpts { settings, .. })) if settings == f));
        assert_eq!(err(&["--settings", "s.json"]), "--settings needs --test-overlay or --screenshot");
        assert!(err(&["--install-theme", "x", "--settings", "s.json"]).contains("cannot be combined"));
        assert!(err(&["--test-overlay", "--settings"]).contains("--settings needs the path"));
        assert!(err(&["--test-overlay", "--settings", "a.json", "--settings", "b.json"]).contains("given twice"));
    }

    #[test]
    fn options_without_their_mode_are_refused() {
        assert_eq!(err(&["--scenario", "race"]), "--scenario needs --test-overlay or --screenshot");
        assert_eq!(err(&["--theme", "x"]), "--theme needs --test-overlay or --screenshot");
        assert_eq!(err(&["--at", "3"]), "--at needs --screenshot");
        assert_eq!(err(&["--size", "10x10"]), "--size needs --screenshot");
        assert_eq!(err(&["--test-overlay", "--at", "3"]), "--at needs --screenshot");
        assert_eq!(err(&["--test-overlay", "--size", "10x10"]), "--size needs --screenshot");
    }

    #[test]
    fn conflicts_and_incomplete_combinations_are_refused() {
        assert!(err(&["--test-overlay", "--screenshot", "o.png"]).contains("cannot be used together"));
        assert!(err(&["--install-theme", "x", "--test-overlay"]).contains("cannot be combined"));
        assert!(err(&["--install-theme", "x", "--scenario", "race"]).contains("cannot be combined"));
        assert!(err(&["--screenshot"]).contains("needs a file name"));
        assert!(err(&["--screenshot", "--at", "1"]).contains("needs a file name"));
        assert!(err(&["--screenshot", "shot.txt"]).contains("must end in .png"));
        assert!(err(&["--screenshot", "shot"]).contains("must end in .png"));
        assert!(err(&["--test-overlay", "a", "--theme", "b"]).contains("given twice"));
        assert!(err(&["--test-overlay", "--test-overlay"]).contains("given twice"));
        assert!(err(&["--screenshot", "a.png", "--screenshot", "b.png"]).contains("given twice"));
        assert!(err(&["--scenario", "race", "--scenario", "drift", "--test-overlay"]).contains("given twice"));
        // two leftovers after --test-overlay: the second one is not an option
        assert!(err(&["--test-overlay", "a", "b"]).contains("unknown argument \"b\""));
    }

    #[test]
    fn bad_values_are_refused() {
        for bad in ["-1", "abc", "inf", "NaN", ""] {
            assert!(err(&["--screenshot", "o.png", "--at", bad]).contains("--at needs a number"), "{bad}");
        }
        for bad in ["1920", "0x10", "10x0", "8000x100", "100x5000", "axb", "-1x5", "1920*1080"] {
            assert!(err(&["--screenshot", "o.png", "--size", bad]).contains("--size needs"), "{bad}");
        }
        assert!(err(&["--at"]).contains("--at needs"));
        assert!(err(&["--size"]).contains("--size needs"));
    }

    #[test]
    fn help_wins_and_lists_everything() {
        assert_eq!(p(&["--scenario", "bogus", "--help"]), Ok(Cli::Help));
        for flag in ["--install-theme", "--test-overlay", "--screenshot", "--theme", "--scenario", "--settings", "--real-map", "--at", "--size", "--help"] {
            assert!(HELP.contains(flag), "{flag}");
        }
        for n in Scenario::NAMES {
            assert!(HELP.contains(n), "{n}");
        }
    }
}
