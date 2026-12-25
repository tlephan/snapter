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
//!
//! The app had other names before: Shotboard in 0.1.0, with its data in `.shotboard`, and then
//! Snaparrow, with `.snaparrow`. It moves such a folder to `.snapter` when it starts
//! ([`move_legacy_root`]) and uses it where it is until then. The old variables
//! (`SNAPARROW_HOME`, `SHOTBOARD_HOME`) still work.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// The variables that set the data folder. The first one that is set counts: the older ones are
/// from when the app was called Snaparrow and Shotboard.
const HOME_ENV_OVERRIDES: [&str; 3] = ["SNAPTER_HOME", "SNAPARROW_HOME", "SHOTBOARD_HOME"];
const DATA_DIR_NAME: &str = ".snapter";
/// The data folder when the app was called Snaparrow and, before that, Shotboard. The newest is
/// first: where both are left, it has the later captures.
const LEGACY_DATA_DIR_NAMES: [&str; 2] = [".snaparrow", ".shotboard"];
/// How the names of files start that [`write_atomic`] hasn't finished. They end with `.tmp`.
const UNFINISHED: &str = ".snapter-";

/// What [`move_legacy_root`] did.
#[derive(Debug)]
pub enum LegacyMove {
    /// Nothing to move: there is no old folder, `.snapter` exists already, or the data folder
    /// is set through the environment.
    NotNeeded,
    /// The old folder is now `.snapter`.
    Moved { from: PathBuf, to: PathBuf },
    /// The old folder couldn't be moved (while the old app runs, it has its log open there), so
    /// it stays the data folder until a later start moves it.
    Failed {
        from: PathBuf,
        to: PathBuf,
        error: io::Error,
    },
}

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
        fs::create_dir_all(&paths.library)?;
        fs::create_dir_all(&paths.logs)?;
        Ok(paths)
    }
}

/// The data folder: `SNAPTER_HOME` (or else one of its older names) if set, otherwise
/// `<user home>/.snapter`, or the folder of an earlier name while only that exists. Doesn't
/// create or change anything.
pub fn data_root() -> io::Result<PathBuf> {
    data_root_in(env_override(), home_dir())
}

fn data_root_in(env_override: Option<OsString>, home: Option<PathBuf>) -> io::Result<PathBuf> {
    if let Some(custom) = env_override {
        return std::path::absolute(PathBuf::from(custom));
    }
    home.map(|h| default_root(&h))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no home folder"))
}

/// The data folder in `home`: `.snapter`, unless only one of an earlier name is there.
fn default_root(home: &Path) -> PathBuf {
    let root = home.join(DATA_DIR_NAME);
    if root.exists() {
        return root;
    }
    LEGACY_DATA_DIR_NAMES
        .map(|name| home.join(name))
        .into_iter()
        .find(|legacy| legacy.is_dir())
        .unwrap_or(root)
}

/// Renames the data folder of Snaparrow or Shotboard, as the app was called before, to
/// `<user home>/.snapter` when there is none yet. Call it before anything opens a file in the
/// data folder. The captures stay on the same drive, so nothing is copied.
pub fn move_legacy_root() -> LegacyMove {
    match (env_override(), home_dir()) {
        (None, Some(home)) => move_legacy_root_in(&home),
        _ => LegacyMove::NotNeeded,
    }
}

fn move_legacy_root_in(home: &Path) -> LegacyMove {
    let from = default_root(home);
    let to = home.join(DATA_DIR_NAME);
    if from == to {
        return LegacyMove::NotNeeded;
    }
    match rename_patiently(&from, &to) {
        Ok(()) => LegacyMove::Moved { from, to },
        Err(error) => LegacyMove::Failed { from, to, error },
    }
}

fn env_override() -> Option<OsString> {
    first_set(HOME_ENV_OVERRIDES.map(std::env::var_os))
}

/// The first variable that is set. An empty one counts as not set.
fn first_set(variables: [Option<OsString>; 3]) -> Option<OsString> {
    variables.into_iter().flatten().find(|v| !v.is_empty())
}

fn home_dir() -> Option<PathBuf> {
    std::env::home_dir().filter(|h| !h.as_os_str().is_empty())
}

/// Replaces a file in one step: readers see the old contents or the new, never half of them,
/// and a crash or power cut in between leaves the old file.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let (tmp, file) = create_beside(path)?;
    let result = fill(file, contents).and_then(|()| rename_patiently(&tmp, path));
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
        assert_eq!(
            data_root_in(None, home.clone()).unwrap(),
            Path::new("home").join(".snapter")
        );
        let custom = data_root_in(Some("scratch".into()), home).unwrap();
        assert!(custom.is_absolute(), "{}", custom.display());
        assert!(custom.ends_with("scratch"));
        assert!(data_root_in(None, None).is_err());
    }

    #[test]
    fn the_newest_variable_wins() {
        let set = |values: [Option<&str>; 3]| first_set(values.map(|v| v.map(OsString::from)));
        assert_eq!(
            set([Some("new"), Some("old"), Some("oldest")]),
            Some("new".into())
        );
        assert_eq!(set([None, Some("old"), Some("oldest")]), Some("old".into()));
        assert_eq!(set([Some(""), None, Some("oldest")]), Some("oldest".into()));
        assert_eq!(set([Some(""), None, None]), None, "empty counts as not set");
    }

    #[test]
    fn moves_the_folder_of_an_earlier_name_into_place() {
        for name in [".snaparrow", ".shotboard"] {
            let home = temp_home("move");
            let legacy = home.join(name);
            let root = home.join(".snapter");
            fs::create_dir_all(legacy.join("library").join("20261224-153012-481")).unwrap();
            fs::write(legacy.join("config.json"), b"settings").unwrap();
            // Until it moves, the old folder is the data folder.
            assert_eq!(default_root(&home), legacy);

            let moved = move_legacy_root_in(&home);
            assert!(
                matches!(&moved, LegacyMove::Moved { from, to } if *from == legacy && *to == root),
                "{moved:?}"
            );
            assert_eq!(fs::read(root.join("config.json")).unwrap(), b"settings");
            assert!(root.join("library").join("20261224-153012-481").is_dir());
            assert!(!legacy.exists());
            assert_eq!(default_root(&home), root);
            // Only once: the next start has nothing to move.
            assert!(matches!(move_legacy_root_in(&home), LegacyMove::NotNeeded));
            fs::remove_dir_all(&home).unwrap();
        }
    }

    /// Such as when Shotboard was started once more after Snaparrow had moved its folder.
    #[test]
    fn moves_the_newer_of_two_old_folders() {
        let home = temp_home("two-old");
        for (name, text) in [(".snaparrow", "newer"), (".shotboard", "older")] {
            fs::create_dir_all(home.join(name)).unwrap();
            fs::write(home.join(name).join("config.json"), text).unwrap();
        }
        let moved = move_legacy_root_in(&home);
        assert!(matches!(moved, LegacyMove::Moved { .. }), "{moved:?}");
        let read = |name: &str| fs::read(home.join(name).join("config.json")).unwrap();
        assert_eq!(read(".snapter"), b"newer");
        assert_eq!(read(".shotboard"), b"older", "stays where it is");
        assert!(matches!(move_legacy_root_in(&home), LegacyMove::NotNeeded));
        fs::remove_dir_all(&home).unwrap();
    }

    /// Moving the folder away from under the running old app would lose its next captures.
    #[test]
    fn leaves_the_folder_of_a_running_old_app_alone() {
        let home = temp_home("running");
        let legacy = home.join(".snaparrow");
        fs::create_dir_all(legacy.join("logs")).unwrap();
        // Opened the way the app opens its log.
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(legacy.join("logs").join("snaparrow-2026-12-24.log"))
            .unwrap();

        let moved = move_legacy_root_in(&home);
        assert!(matches!(moved, LegacyMove::Failed { .. }), "{moved:?}");
        assert!(!home.join(".snapter").exists());
        assert_eq!(default_root(&home), legacy, "still the data folder");

        drop(log);
        let moved = move_legacy_root_in(&home);
        assert!(matches!(moved, LegacyMove::Moved { .. }), "{moved:?}");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn keeps_both_folders_when_snapter_has_one() {
        let home = temp_home("both");
        let legacy = home.join(".snaparrow");
        let root = home.join(".snapter");
        for (dir, text) in [(&legacy, "old"), (&root, "new")] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("config.json"), text).unwrap();
        }
        assert!(matches!(move_legacy_root_in(&home), LegacyMove::NotNeeded));
        assert_eq!(default_root(&home), root);
        assert_eq!(fs::read(legacy.join("config.json")).unwrap(), b"old");
        assert_eq!(fs::read(root.join("config.json")).unwrap(), b"new");
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn new_users_get_a_snapter_folder() {
        let home = temp_home("new");
        let root = home.join(".snapter");
        assert!(matches!(move_legacy_root_in(&home), LegacyMove::NotNeeded));
        assert_eq!(default_root(&home), root);
        // A file with an old name isn't a data folder.
        for name in LEGACY_DATA_DIR_NAMES {
            fs::write(home.join(name), b"").unwrap();
        }
        assert!(matches!(move_legacy_root_in(&home), LegacyMove::NotNeeded));
        assert_eq!(default_root(&home), root);
        assert!(!root.exists(), "deciding creates nothing");
        fs::remove_dir_all(&home).unwrap();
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
    fn write_atomic_makes_no_folder() {
        let home = temp_home("no-folder");
        let err = write_atomic(&home.join("gone").join("image.png"), b"one").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
        fs::remove_dir_all(&home).unwrap();
    }
}
