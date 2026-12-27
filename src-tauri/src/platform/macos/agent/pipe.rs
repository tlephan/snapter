//! The socket between `snapter-cli` and the app.
//!
//! It is in a folder that macOS keeps for this user, and that nobody else can open. Each end also
//! asks macOS whose program is at the other one.
//!
//! That folder is not the data folder, which users copy to back it up: the Finder can't copy a
//! socket. It is not the one for temporary files either, because macOS tidies that up.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use crate::agent::fingerprint;
use crate::error::{AppError, AppResult};

/// One end of a connection.
pub type Pipe = UnixStream;

/// The socket of the app that uses this data folder. An app with another folder (`SNAPTER_HOME`)
/// has another one, so nobody gets captures from the wrong one.
pub fn name_for(data_root: &Path) -> String {
    let folder = data_root.to_string_lossy();
    format!("snapter-{}.sock", fingerprint(folder.trim_end_matches('/')))
}

/// Where the sockets are: `/var/folders/…/C/`. The same for all programs of this user, whatever is
/// in their environment. Its path is short, as that of a socket has to be.
fn folder() -> io::Result<PathBuf> {
    let mut path = [0u8; libc::PATH_MAX as usize];
    // SAFETY: there is as much room as is said.
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_CACHE_DIR,
            path.as_mut_ptr().cast(),
            path.len(),
        )
    };
    // It ends with a zero, which counts.
    match length.checked_sub(1).and_then(|length| path.get(..length)) {
        Some(path) => Ok(OsStr::from_bytes(path).into()),
        None => Err(io::Error::last_os_error()),
    }
}

/// Connects to the app. The error is `NotFound` if it isn't running, and `PermissionDenied` if
/// something else is there in its place.
pub fn connect(name: &str) -> io::Result<Pipe> {
    let pipe = UnixStream::connect(folder()?.join(name)).map_err(|err| match err.kind() {
        // The file stays when the app ends.
        io::ErrorKind::ConnectionRefused => io::ErrorKind::NotFound.into(),
        _ => err,
    })?;
    check_user(&pipe)?;
    Ok(pipe)
}

/// Fails if a program of another user is at the other end. Theirs could answer with any picture and
/// any text, and an agent would take them for what its own user wants it to see.
fn check_user(pipe: &Pipe) -> io::Result<()> {
    let (mut user, mut group) = (0, 0);
    // SAFETY: the socket is open, and both numbers are locals.
    if unsafe { libc::getpeereid(pipe.as_raw_fd(), &raw mut user, &raw mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    is_ours(user)
}

fn is_ours(user: libc::uid_t) -> io::Result<()> {
    // SAFETY: a plain call.
    if user == unsafe { libc::geteuid() } {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "another user's program is at the other end.",
    ))
}

/// Waits until the other end has read everything. It doesn't have to on macOS: what was sent still
/// arrives after this end is closed.
pub fn wait_until_read(_pipe: &Pipe) -> io::Result<()> {
    Ok(())
}

/// The app's end of the socket.
pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
    /// Locked as long as this is open.
    _lock: File,
}

impl Listener {
    /// Fails if another program already has a socket of this name.
    pub fn new(name: &str) -> AppResult<Self> {
        let path = folder()?.join(name);
        let lock = lock(&path.with_extension("lock"))?;
        // Nobody listens there, or they would have the lock. It is from an app that has ended.
        match fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
        Ok(Self {
            socket: UnixListener::bind(&path)?,
            path,
            _lock: lock,
        })
    }

    /// Waits for a client.
    pub fn accept(&mut self) -> AppResult<Pipe> {
        let (pipe, _) = self.socket.accept()?;
        check_user(&pipe)?;
        Ok(pipe)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// macOS lets go of the lock when the file is closed, also if the app crashes.
fn lock(path: &Path) -> AppResult<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    // SAFETY: the file is open, and this doesn't wait.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(AppError::Unavailable(
            "another program has taken its place.".into(),
        ));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn each_data_folder_has_its_own_socket() {
        let name = name_for(Path::new("/Users/me/.snapter"));
        assert_eq!(name, name_for(Path::new("/Users/me/.snapter/")));
        assert_ne!(name, name_for(Path::new("/Users/you/.snapter")));
        // Both programs must agree on it, also when only one of them was updated.
        assert_eq!(name, "snapter-8ca674e428403277.sock");
    }

    #[test]
    fn nobody_else_can_get_to_the_sockets() {
        let about = fs::metadata(folder().unwrap()).unwrap();
        assert!(about.is_dir());
        // SAFETY: a plain call.
        assert_eq!(about.uid(), unsafe { libc::geteuid() });
        assert_eq!(about.mode() & 0o077, 0);
        let longest = folder().unwrap().join(name_for(Path::new("/")));
        assert!(longest.as_os_str().len() < 104, "macOS allows no more");
    }

    #[test]
    fn programs_of_other_users_are_refused() {
        let (one, _other) = UnixStream::pair().unwrap();
        check_user(&one).unwrap();
        // SAFETY: a plain call.
        let err = is_ours(unsafe { libc::geteuid() } + 1).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_socket_that_was_left_behind_is_replaced() {
        let name = name_for(Path::new(&format!("test-left-{}", std::process::id())));
        let path = folder().unwrap().join(&name);
        // As if the app had crashed.
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let err = connect(&name).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);

        let mut listener = Listener::new(&name).unwrap();
        let _client = connect(&name).unwrap();
        listener.accept().unwrap();
        drop(listener);
        assert!(!path.exists());
        let _ = fs::remove_file(path.with_extension("lock"));
    }
}
