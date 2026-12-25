//! Command-line options. With them, a script, a macro key or a taskbar shortcut can start a
//! capture; if the app is running already, it gets the request (single instance).

use std::ffi::OsString;
use std::fmt;
use std::path::Path;

use crate::capture::Mode;

pub const APP_NAME: &str = "Snapter";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Start hidden in the notification area. Also used by "Start with Windows".
pub const MINIMIZED_FLAG: &str = "--minimized";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Open the app, or bring the running instance to the front.
    Open {
        minimized: bool,
    },
    /// Take a capture, starting the app hidden if it isn't running.
    Capture(Mode),
    /// Start a recording, or end the one there is.
    Record,
    Help,
    Version,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError(String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

/// Parses the arguments that follow the program name.
pub fn parse<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator,
    I::Item: Into<OsString>,
{
    let mut command = Command::Open { minimized: false };
    for arg in args {
        let arg: OsString = arg.into();
        match arg.to_str() {
            Some("-h" | "--help" | "-?" | "/?") => return Ok(Command::Help),
            Some("-v" | "-V" | "--version") => return Ok(Command::Version),
            Some("--capture") => command = Command::Capture(Mode::Area),
            Some("--screen") => command = Command::Capture(Mode::Screen),
            Some("--repeat") => command = Command::Capture(Mode::Repeat),
            Some("--record") => command = Command::Record,
            Some(MINIMIZED_FLAG) => {
                if let Command::Open { minimized } = &mut command {
                    *minimized = true;
                }
            }
            _ => {
                let shown = arg.to_string_lossy();
                return Err(UsageError(if shown.starts_with('-') {
                    format!("unknown option '{shown}'")
                } else {
                    format!("unexpected argument '{shown}'")
                }));
            }
        }
    }
    Ok(command)
}

pub fn version() -> String {
    format!("{APP_NAME} {VERSION}\n")
}

pub fn help(data_dir: Option<&Path>) -> String {
    let data_dir = data_dir.map_or_else(|| "unknown".to_owned(), |dir| dir.display().to_string());
    format!(
        "\
{APP_NAME} {VERSION}
Screenshots and screen recordings with a simple editor. Fast, local and private.

Usage: snapter [options]

Opens {APP_NAME}, or brings its window to the front if it is already running.

Options:
      --capture    Pick an area, a window or a screen to capture
      --screen     Capture the whole screen the pointer is on
      --repeat     Capture the same area as last time
      --record     Record a video, or stop the recording
      --minimized  Start in the notification area without showing the window
  -h, --help       Print this help
  -v, --version    Print the version

For AI agents and scripts that need the picture, there is snapter-cli.
Run 'snapter-cli --help' to see what it can do.

Data folder: {data_dir}
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, UsageError> {
        parse(args.iter().copied())
    }

    #[test]
    fn opens_the_app_or_captures() {
        assert_eq!(parse_strs(&[]), Ok(Command::Open { minimized: false }));
        assert_eq!(
            parse_strs(&["--minimized"]),
            Ok(Command::Open { minimized: true })
        );
        for (flag, mode) in [
            ("--capture", Mode::Area),
            ("--screen", Mode::Screen),
            ("--repeat", Mode::Repeat),
        ] {
            assert_eq!(parse_strs(&[flag]), Ok(Command::Capture(mode)));
            assert_eq!(
                parse_strs(&["--minimized", flag, "--minimized"]),
                Ok(Command::Capture(mode))
            );
        }
    }

    #[test]
    fn records() {
        assert_eq!(parse_strs(&["--record"]), Ok(Command::Record));
        assert_eq!(
            parse_strs(&["--minimized", "--record"]),
            Ok(Command::Record)
        );
    }

    #[test]
    fn help_and_version_flags() {
        for flag in ["-h", "--help", "-?", "/?"] {
            assert_eq!(parse_strs(&[flag]), Ok(Command::Help), "{flag}");
        }
        for flag in ["-v", "-V", "--version"] {
            assert_eq!(parse_strs(&[flag]), Ok(Command::Version), "{flag}");
        }
        assert_eq!(version(), format!("Snapter {VERSION}\n"));
        let text = help(Some(Path::new(r"C:\Users\me\.snapter")));
        assert!(text.contains(r"Data folder: C:\Users\me\.snapter"));
        assert!(text.is_ascii());
    }

    #[test]
    fn rejects_unknown_input() {
        assert_eq!(
            parse_strs(&["--nope"]).unwrap_err().to_string(),
            "unknown option '--nope'"
        );
        assert_eq!(
            parse_strs(&["photo.png"]).unwrap_err().to_string(),
            "unexpected argument 'photo.png'"
        );
    }

    /// Only Windows gives arguments as text of its own kind.
    #[cfg(windows)]
    #[test]
    fn arguments_that_are_not_text_are_refused_too() {
        use std::os::windows::ffi::OsStringExt;
        // Half of a surrogate pair.
        let err = parse([OsString::from_wide(&[0xd800])]).unwrap_err();
        assert_eq!(err.to_string(), "unexpected argument '\u{fffd}'");
    }

    #[test]
    fn the_help_also_works_without_a_data_folder() {
        assert!(help(None).ends_with("Data folder: unknown\n"));
    }
}
