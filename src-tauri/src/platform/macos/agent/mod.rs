//! What `snapter-cli` and the app need from macOS to find each other. `crate::agent` uses what is in
//! here, and `platform/windows/` has the same.
//!
//! - `pipe`       the connection between the two: a socket
//! - `user_path`  the user's PATH, which is a matter of the shell
//! - and starting the app

pub mod pipe;
pub mod user_path;

use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::cli::MINIMIZED_FLAG;
use crate::paths::HOME_ENV_OVERRIDE;
use pipe::Pipe;

/// What the user has, in the help.
pub const COMPUTER: &str = "Mac";
/// Where the user can quit the app.
pub const APP_ICON: &str = "its icon in the menu bar";
/// Why the app may be out of reach although it runs.
pub const KEPT_APART: &str = "If this program runs in a sandbox, macOS keeps them apart.";

/// Opens an app like a double click does.
const OPEN: &str = "/usr/bin/open";

/// The app that belongs to this program: the one it is in. A development build is in none, and has
/// the program of the app beside it.
pub fn app() -> io::Result<PathBuf> {
    Ok(app_of(&this_program()?))
}

/// This program's own file, also when it was started through a link.
fn this_program() -> io::Result<PathBuf> {
    std::env::current_exe()?.canonicalize()
}

fn app_of(program: &Path) -> PathBuf {
    bundle_of(program).map_or_else(|| program.with_file_name("snapter"), Path::to_owned)
}

/// `Snapter.app`, if that is what `program` is in.
fn bundle_of(program: &Path) -> Option<&Path> {
    let folder = program.parent()?;
    let app = folder.parent()?.parent()?;
    (folder.ends_with("Contents/MacOS") && is_bundle(app)).then_some(app)
}

fn is_bundle(app: &Path) -> bool {
    app.extension().is_some_and(|extension| extension == "app")
}

/// The app that was just started.
pub struct Started {
    process: Child,
    /// It is not the app itself, but ends together with it.
    only_waits: bool,
}

impl Started {
    /// Whether it has ended again: it does when it leaves the work to another one.
    pub fn has_ended(&mut self) -> bool {
        matches!(self.process.try_wait(), Ok(Some(_)))
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // Otherwise it would wait until the user quits the app.
        if self.only_waits {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

/// Starts the app without its window, on its own feet: it goes on running after this program.
pub fn start(app: &Path, data_root: &Path) -> io::Result<Started> {
    let process = command(app, data_root)
        // An agent reads what this program prints until nobody can write there any more.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // What ends this program, like Control+C, isn't meant for the app.
        .process_group(0)
        .spawn()?;
    Ok(Started {
        process,
        only_waits: is_bundle(app),
    })
}

/// An app is opened by macOS itself. If this program started it, macOS would take it for a part of
/// the terminal: that one would need the permission to see the screen, and not Snapter.
fn command(app: &Path, data_root: &Path) -> Command {
    if !is_bundle(app) {
        let mut command = Command::new(app);
        command
            .arg(MINIMIZED_FLAG)
            .env(HOME_ENV_OVERRIDE, data_root);
        return command;
    }
    // It doesn't get our environment.
    let mut home = OsString::from(HOME_ENV_OVERRIDE);
    home.push("=");
    home.push(data_root);
    let mut command = Command::new(OPEN);
    command
        // A new one. If it runs already, that one leaves the work to it and ends. Without this, its
        // window would open instead.
        .arg("-n")
        // Not to the front.
        .arg("-g")
        // Until it ends: see `Started`.
        .arg("-W")
        .arg("--env")
        .arg(home)
        .arg(app)
        .args(["--args", MINIMIZED_FLAG]);
    command
}

/// On macOS, the overlay needs no help with that: it gets the keyboard while another program stays
/// the active one.
pub fn let_it_come_to_the_front(_pipe: &Pipe) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn the_app_is_what_the_program_is_in() {
        for (program, app) in [
            (
                "/Applications/Snapter.app/Contents/MacOS/snapter-cli",
                "/Applications/Snapter.app",
            ),
            (
                "/Users/me/snapter/target/debug/snapter-cli",
                "/Users/me/snapter/target/debug/snapter",
            ),
            // Only looks like one.
            (
                "/a/b/Contents/MacOS/snapter-cli",
                "/a/b/Contents/MacOS/snapter",
            ),
            ("/snapter-cli", "/snapter"),
        ] {
            assert_eq!(app_of(Path::new(program)), Path::new(app));
        }
    }

    #[test]
    fn the_app_gets_the_data_folder_and_no_window() {
        let words = |app: &str| {
            let command = command(Path::new(app), Path::new("/data"));
            let words = [command.get_program()]
                .into_iter()
                .chain(command.get_args());
            let words: Vec<_> = words.map(|w| w.to_string_lossy().into_owned()).collect();
            (words.join(" "), command.get_envs().count())
        };
        let (opened, _) = words("/Applications/Snapter.app");
        assert_eq!(
            opened,
            "/usr/bin/open -n -g -W --env SNAPTER_HOME=/data /Applications/Snapter.app \
             --args --minimized"
        );
        let built = words("/target/debug/snapter");
        assert_eq!(built, ("/target/debug/snapter --minimized".into(), 1));
    }

    #[test]
    fn notices_when_the_app_has_ended() {
        // Something that ends right away, and something that doesn't.
        let start = |program: &str, only_waits| Started {
            process: Command::new(program).arg("60").spawn().unwrap(),
            only_waits,
        };
        let mut ended = start("/usr/bin/true", false);
        let started = Instant::now();
        while !ended.has_ended() {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut waits = start("/bin/sleep", true);
        assert!(!waits.has_ended());
        drop(waits);
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "it was stopped"
        );
    }

    #[test]
    fn an_app_that_is_not_there_is_an_error() {
        let nowhere = std::env::temp_dir().join("no such folder/snapter");
        assert!(start(&nowhere, Path::new("/data")).is_err());
    }
}
