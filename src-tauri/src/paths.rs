//! Location of everything Snapter writes to disk.
//!
//! All data and configuration live under `<user home>/.snapter/`:
//!
//! ```text
//! .snapter/
//! ├── config.json     settings, tool styles + window placement (human readable)
//! ├── library/        one folder per capture (see `library.rs`)
//! └── logs/           one log file per day
//! ```
//!
//! Set `SNAPTER_HOME` to use a different folder (portable installs, testing).

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::platform;

/// The variable that sets the data folder.
pub const HOME_ENV_OVERRIDE: &str = "SNAPTER_HOME";
const DATA_DIR_NAME: &str = ".snapter";
/// How the names of files start that [`write_atomic`] hasn't finished. They end with `.tmp`.
const UNFINISHED: &str = ".snapter-";

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config: PathBuf,
    pub library: PathBuf,
    pub logs: PathBuf,
}

impl AppPaths {
    /// Resolves the data folder and makes sure it (and its sub-folders) exist.
    pub fn resolve() -> io::Result<Self> {
        Self::at(data_root()?)
    }

    pub fn at(root: PathBuf) -> io::Result<Self> {
        let paths = Self {
            config: root.join("config.json"),
            library: root.join("library"),
            logs: root.join("logs"),
            root,
        };
        if is_to_be_private(&paths.root, home_dir()) {
            // Without that it can still be used. It may be a link to a folder on another disk.
            let _ = platform::make_private(&paths.root);
        }
        fs::create_dir_all(&paths.library)?;
        fs::create_dir_all(&paths.logs)?;
        Ok(paths)
    }
}

/// Whether nobody else may open the data folder: a capture can show anything. A folder that the
/// user made somewhere else stays as it is, because they may share it.
fn is_to_be_private(root: &Path, home: Option<PathBuf>) -> bool {
    !root.exists() || home.is_some_and(|home| root == home.join(DATA_DIR_NAME))
}

/// The data folder: `SNAPTER_HOME` if set, otherwise `<user home>/.snapter`. Doesn't create or
/// change anything.
pub fn data_root() -> io::Result<PathBuf> {
    data_root_in(std::env::var_os(HOME_ENV_OVERRIDE), home_dir())
}

/// An empty variable counts as not set.
fn data_root_in(env_override: Option<OsString>, home: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(custom) = env_override.filter(|v| !v.is_empty()) {
        return std::path::absolute(PathBuf::from(custom));
    }
    home.map(|h| h.join(DATA_DIR_NAME))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|h| !h.as_os_str().is_empty())
}

/// Replaces a file in one step: readers see the old contents or the new, never half of them,
/// and a crash or power cut in between leaves the old file.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    write_atomic_as(path, contents, None)
}

/// The same for a file that others may not be allowed to read: it has these `permissions` before
/// there is anything in it.
pub fn write_atomic_as(
    path: &Path,
    contents: &[u8],
    permissions: Option<fs::Permissions>,
) -> io::Result<()> {
    let (tmp, file) = create_beside(path)?;
    let result = permissions
        .map_or(Ok(()), |permissions| file.set_permissions(permissions))
        .and_then(|()| fill(file, contents))
        .and_then(|()| rename_patiently(&tmp, path));
    if result.is_err() {
        // Also when the disk is full: a save is tried again every few seconds.
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The same for a copy of another file, which may be too large for the memory.
pub fn copy_atomic(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = fs::File::open(from)?;
    let (tmp, mut file) = create_beside(to)?;
    let result = io::copy(&mut source, &mut file)
        .and_then(|_| file.sync_all())
        .and_then(|()| {
            drop(file);
            rename_patiently(&tmp, to)
        });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// A new file in the folder of `path`, with a name of its own. Two threads, or two programs, may
/// write the same file at once: sharing one, they would mix their contents. It also never takes
/// the place of a file of the user's.
fn create_beside(path: &Path) -> io::Result<(PathBuf, fs::File)> {
    static LAST: AtomicU32 = AtomicU32::new(0);
    loop {
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!("{UNFINISHED}{}-{number}.tmp", std::process::id()));
        match fs::File::create_new(&tmp) {
            // Left behind by a program that was stopped, and had the same number.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result.map(|file| (tmp, file)),
        }
    }
}

/// Closes the file as well: an open one can't always be renamed.
fn fill(mut file: fs::File, contents: &[u8]) -> io::Result<()> {
    file.write_all(contents)?;
    file.sync_all()
}

/// Whether this is the name of a file that [`write_atomic`] didn't get to finish.
pub fn is_unfinished(name: &str) -> bool {
    name.starts_with(UNFINISHED) && name.ends_with(".tmp")
}

/// `fs::rename`, tried a few times before giving up: antivirus scanners and the search
/// indexer can briefly lock files on Windows.
fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt: u64 = 0;
    loop {
        match fs::rename(from, to) {
            Err(_) if attempt < 5 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(40 * attempt));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty stand-in for the user's home folder.
    fn temp_home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("snapter-home-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn the_environment_picks_the_folder_over_the_home_folder() {
        let home = Some(PathBuf::from("home"));
        for not_set in [None, Some(OsString::new())] {
            assert_eq!(
                data_root_in(not_set, home.clone()).unwrap(),
                Path::new("home").join(".snapter")
            );
        }
        let custom = data_root_in(Some("scratch".into()), home).unwrap();
        assert!(custom.is_absolute(), "{}", custom.display());
        assert!(custom.ends_with("scratch"));
        assert!(data_root_in(None, None).is_err());
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temporary_file() {
        let dir = std::env::temp_dir().join(format!("snapter-atomic-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("image.png");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        // Nor when it fails: a folder can't be replaced by a file.
        fs::create_dir(dir.join("folder")).unwrap();
        assert!(write_atomic(&dir.join("folder"), b"three").is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Such as two agents that ask for the same capture, or a preview made by the app and the page.
    #[test]
    fn writing_the_same_file_at_once_mixes_nothing() {
        let dir = temp_home("at-once");
        let file = dir.join("thumb.png");
        // The user's own file, with the name that was used for this before.
        let other = dir.join("thumb.png.tmp");
        fs::write(&other, b"mine").unwrap();
        let sizes = [300_000, 200_000, 100_000];
        std::thread::scope(|scope| {
            for (letter, size) in (b'a'..).zip(sizes) {
                let file = &file;
                scope.spawn(move || {
                    for _ in 0..8 {
                        write_atomic(file, &vec![letter; size]).unwrap();
                        let read = fs::read(file).unwrap();
                        let writer = usize::from(read[0] - b'a');
                        assert_eq!(read.len(), sizes[writer]);
                        assert!(read.iter().all(|b| *b == read[0]));
                    }
                });
            }
        });
        assert_eq!(fs::read(&other).unwrap(), b"mine");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unfinished_files_are_known_by_their_name() {
        let dir = temp_home("unfinished");
        let (tmp, file) = create_beside(&dir.join("image.png")).unwrap();
        assert!(is_unfinished(tmp.file_name().unwrap().to_str().unwrap()));
        for other in ["image.png", "image.png.tmp", ".snapter", ".snapter-1"] {
            assert!(!is_unfinished(other), "{other}");
        }
        drop(file);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_data_folder_gets_its_sub_folders() {
        let home = temp_home("at");
        let root = home.join("new").join("data");
        let paths = AppPaths::at(root.clone()).unwrap();
        assert!(paths.library.is_dir() && paths.logs.is_dir());
        assert_eq!(paths.config, root.join("config.json"));
        assert!(!paths.config.exists());
        // Where there is a file already, there can't be a folder.
        fs::write(home.join("file"), b"").unwrap();
        assert!(AppPaths::at(home.join("file")).is_err());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_folder_the_user_made_elsewhere_stays_as_it_is() {
        let home = temp_home("private");
        let (usual, own) = (home.join(".snapter"), home.join("captures"));
        let is_private = |root: &Path| is_to_be_private(root, Some(home.clone()));
        assert!(is_private(&usual) && is_private(&own), "they are new");
        fs::create_dir(&usual).unwrap();
        fs::create_dir(&own).unwrap();
        assert!(is_private(&usual), "from an earlier version");
        assert!(!is_private(&own) && !is_to_be_private(&own, None));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn write_atomic_makes_no_folder() {
        let home = temp_home("no-folder");
        let err = write_atomic(&home.join("gone").join("image.png"), b"one").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_copy_replaces_a_file_as_a_whole_or_not_at_all() {
        let dir = temp_home("copy");
        let files = || fs::read_dir(&dir).unwrap().count();
        let (from, to) = (dir.join("Recording.mp4"), dir.join("saved.mp4"));
        let video: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        fs::write(&from, &video).unwrap();
        copy_atomic(&from, &to).unwrap();
        assert!(fs::read(&to).unwrap() == video);
        fs::write(&from, b"another one").unwrap();
        copy_atomic(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"another one");
        assert_eq!(fs::read(&from).unwrap(), b"another one", "it stays");
        assert_eq!(files(), 2);

        // The user deleted the recording while they chose where to save it.
        let err = copy_atomic(&dir.join("gone.mp4"), &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(&to).unwrap(), b"another one");
        // Nowhere to put it, and a folder in its place.
        assert!(copy_atomic(&from, &dir.join("gone").join("saved.mp4")).is_err());
        fs::create_dir(dir.join("folder")).unwrap();
        assert!(copy_atomic(&from, &dir.join("folder")).is_err());
        assert_eq!(files(), 3, "nothing unfinished is left");
        fs::remove_dir_all(&dir).unwrap();
    }
}
