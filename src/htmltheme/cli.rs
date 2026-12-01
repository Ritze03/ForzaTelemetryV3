//! Command-line flags, parsed by hand over `std::env::args_os` (no clap: there are few flags).
//! Runs at the very top of `main()`, before any window or GUI setup, so the flags that do a job
//! and exit never open a window. Output here is plain English console text, not UI strings.
//!
//! Adding a flag: a variant in [`Cli`], an arm in [`parse`], a line in [`HELP`], and an arm in
//! [`run_or_exit`].

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum Cli {
    /// No flags: start the app as usual.
    Run,
    /// `--install-theme <folder or .zip>`: install and exit.
    InstallTheme(PathBuf),
    /// `--help` / `-h`: print [`HELP`] and exit.
    Help,
}

pub const HELP: &str = "\
Forza Telemetry V3

Usage: forza-telemetry [OPTIONS]

Options:
  --install-theme <PATH>  Install an HTML overlay theme from a folder or a .zip file
                          into the app's themes folder, then exit
  -h, --help              Show this help and exit
";

/// Parse the arguments after the program name. `Err` is a message for the user.
pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Cli, String> {
    let mut args = args.into_iter();
    let mut cli = Cli::Run;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Cli::Help),
            Some("--install-theme") => {
                let path = args
                    .next()
                    .ok_or("--install-theme needs a theme folder or a .zip file after it")?;
                cli = Cli::InstallTheme(PathBuf::from(path));
            }
            _ => return Err(format!("unknown argument \"{}\" (try --help)", arg.to_string_lossy())),
        }
    }
    Ok(cli)
}

/// Handle the command line. Returns when the app should start normally; otherwise does the
/// job and exits the process (0 on success, 1 when the job failed, 2 for a bad command line).
pub fn run_or_exit() {
    match parse(std::env::args_os().skip(1)) {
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
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Cli, String> {
        parse(a.iter().map(OsString::from))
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
}
