//! Puts the folder of `snapter-cli` on the user's PATH, so agents can run it by its name.
//!
//! macOS has no PATH of the user's own: their shell makes it. zsh, the shell that macOS comes with,
//! reads `~/.zprofile` for that when a terminal opens. One line in it is ours, and [`NOTE`] at its
//! end tells which. Everything else in the file is left exactly as it is.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{bundle_of, this_program};
use crate::error::{AppError, AppResult};
use crate::paths;

const PROFILE: &str = ".zprofile";
const NOTE: &str = "# Added by Snapter for snapter-cli (Settings > AI agents)";

/// The folder this program is installed in. None for a copy that wasn't installed: a development
/// build, or one that was opened right from the disk image or the downloads, which macOS runs from a
/// place that is gone later.
pub fn installed_folder() -> Option<PathBuf> {
    installed_in(&this_program().ok()?, &paths::home_dir()?)
}

fn installed_in(program: &Path, home: &Path) -> Option<PathBuf> {
    let app = bundle_of(program)?;
    let is_installed =
        app.starts_with("/Applications") || app.starts_with(home.join("Applications"));
    is_installed.then(|| program.parent().map(Path::to_owned))?
}

/// Puts `folder` on the PATH or takes it off. Returns whether that changed anything; if so, call
/// [`announce`].
pub fn set(folder: &Path, on: bool) -> AppResult<bool> {
    let home = paths::home_dir().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    set_in(&home.join(PROFILE), folder, on)
}

fn set_in(profile: &Path, folder: &Path, on: bool) -> AppResult<bool> {
    let line = on.then(|| line_for(folder)).transpose()?;
    // Many people keep this file somewhere else and have a link to it here, which has to stay one.
    let profile = match profile.canonicalize() {
        Err(err) if err.kind() == io::ErrorKind::NotFound => profile.to_owned(),
        found => found?,
    };
    let before = match fs::read(&profile) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        read => read?,
    };
    let after = with_line(&before, line.as_deref());
    if after == before {
        return Ok(false);
    }
    // There may be keys in it that only the user can read.
    let permissions = fs::metadata(&profile).ok().map(|about| about.permissions());
    paths::write_atomic_as(&profile, &after, permissions)?;
    Ok(true)
}

/// Every terminal that is opened from now on reads the file. There is nobody to tell.
pub fn announce() {}

fn line_for(folder: &Path) -> AppResult<String> {
    folder
        .to_str()
        // What means something between the quotes, or in a PATH.
        .filter(|folder| !folder.contains(['"', '$', '`', '\\', ':', '\n']))
        .map(|folder| format!("export PATH=\"$PATH:{folder}\" {NOTE}"))
        .ok_or_else(|| AppError::Unavailable("The folder can't be on the PATH.".into()))
}

/// The contents of the file with `line` in the place of ours, or at the end if there is none yet.
/// Without a `line`, ours is left out.
fn with_line(profile: &[u8], line: Option<&str>) -> Vec<u8> {
    let mut line = line.map(|line| format!("{line}\n").into_bytes());
    let mut after = Vec::new();
    for known in profile.split_inclusive(|byte| *byte == b'\n') {
        if known.trim_ascii_end().ends_with(NOTE.as_bytes()) {
            after.extend(line.take().unwrap_or_default());
        } else {
            after.extend_from_slice(known);
        }
    }
    if let Some(line) = line {
        if !after.is_empty() && !after.ends_with(b"\n") {
            after.push(b'\n');
        }
        after.extend(line);
    }
    after
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::process::Command;

    const FOLDER: &str = "/Applications/Snapter.app/Contents/MacOS";

    /// An empty folder.
    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("snapter-path-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn only_an_app_among_the_applications_is_installed() {
        let installed = |program: &str| installed_in(Path::new(program), Path::new("/Users/me"));
        let program = |folder: &str| format!("{folder}/Snapter.app/Contents/MacOS/snapter");
        assert_eq!(
            installed(&program("/Applications")).as_deref(),
            Some(Path::new(FOLDER))
        );
        assert!(installed(&program("/Applications/Tools")).is_some());
        assert!(installed(&program("/Users/me/Applications")).is_some());
        for elsewhere in [
            "/Volumes/Snapter",
            "/Users/me/Downloads",
            "/private/var/folders/xy/T/AppTranslocation/1234/d",
        ] {
            assert_eq!(installed(&program(elsewhere)), None, "{elsewhere}");
        }
        assert_eq!(installed("/Applications/snapter-cli"), None);
        assert_eq!(installed_folder(), None, "these tests aren't installed");
    }

    #[test]
    fn adds_one_line_and_keeps_the_rest() {
        let line = line_for(Path::new(FOLDER)).unwrap();
        let before = "eval \"$(/opt/homebrew/bin/brew shellenv)\"\n\n# mine\n";
        let after = with_line(before.as_bytes(), Some(&line));
        assert_eq!(after, format!("{before}{line}\n").as_bytes());
        assert_eq!(with_line(&after, Some(&line)), after, "only once");
        assert_eq!(with_line(&after, None), before.as_bytes());
        assert_eq!(with_line(b"", Some(&line)), format!("{line}\n").as_bytes());
        // Bytes that aren't text, and no line break at the end.
        let odd = b"a=\xff\r\nb=2";
        assert_eq!(with_line(odd, None), odd);
        let after = with_line(odd, Some(&line));
        assert_eq!(after, [&odd[..], b"\n", line.as_bytes(), b"\n"].concat());
    }

    #[test]
    fn the_app_can_move() {
        let old = line_for(Path::new(
            "/Users/me/Applications/Snapter.app/Contents/MacOS",
        ))
        .unwrap();
        let new = line_for(Path::new(FOLDER)).unwrap();
        let profile = |line: &str| format!("a=1\n{line}\nb=2\n").into_bytes();
        assert_eq!(with_line(&profile(&old), Some(&new)), profile(&new));
        let twice = format!("{old}\na=1\n{old}\n").into_bytes();
        assert_eq!(
            with_line(&twice, Some(&new)),
            format!("{new}\na=1\n").into_bytes()
        );
    }

    #[test]
    fn a_folder_with_special_characters_is_refused() {
        for odd in ["/a:b", "/a\"b", "/$HOME", "/`date`", "/a\\b", "/a\nb"] {
            assert!(line_for(Path::new(odd)).is_err(), "{odd}");
        }
        assert!(line_for(Path::new("/Applications/My Tools")).is_ok());
    }

    #[test]
    fn the_file_keeps_its_place_and_its_permissions() {
        let home = scratch("home");
        let (profile, real) = (home.join(PROFILE), home.join("dotfiles"));
        let folder = Path::new(FOLDER);
        assert!(!set_in(&profile, folder, false).unwrap());
        assert!(!profile.exists(), "there is nothing to take off");

        fs::write(&real, "KEY=secret\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&real, &profile).unwrap();
        assert!(set_in(&profile, folder, true).unwrap());
        assert!(!set_in(&profile, folder, true).unwrap());
        assert!(fs::symlink_metadata(&profile).unwrap().is_symlink());
        let about = fs::metadata(&real).unwrap();
        assert_eq!(about.permissions().mode() & 0o777, 0o600);
        assert!(fs::read_to_string(&real).unwrap().contains(FOLDER));
        assert!(set_in(&profile, folder, false).unwrap());
        assert_eq!(fs::read_to_string(&real).unwrap(), "KEY=secret\n");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_new_terminal_finds_the_program() {
        let home = scratch("zsh");
        let folder = home.join("My Tools");
        fs::create_dir(&folder).unwrap();
        let program = folder.join("snapter-cli-test");
        fs::write(&program, "#!/bin/sh\necho found\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(set_in(&home.join(PROFILE), &folder, true).unwrap());
        // As agents do it, too.
        let output = Command::new("/bin/zsh")
            .args(["-l", "-c", "snapter-cli-test"])
            .env("HOME", &home)
            .env_remove("ZDOTDIR")
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"found\n", "{output:?}");
        fs::remove_dir_all(&home).unwrap();
    }
}
