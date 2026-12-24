//! The named pipe between `snapter-cli` and the app.
//!
//! It stays on this computer (`PIPE_REJECT_REMOTE_CLIENTS`), and only programs of the same user
//! can open it: by default, others could at least read from it. The other way round, a client
//! checks that the pipe is its user's: anyone can make one of this name while the app isn't running.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::{
    LocalFree, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    SECURITY_IDENTIFICATION,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::error::AppResult;

const BUFFER: u32 = 64 * 1024;
/// How long to wait for a turn while others are being connected.
const TURN_TIMEOUT: Duration = Duration::from_secs(5);
/// The group of administrators. What a program makes that runs as one can belong to all of them.
const ADMINISTRATORS: &str = "S-1-5-32-544";

/// The pipe of the app that uses this data folder. An app with another folder (`SNAPTER_HOME`)
/// has another pipe, so nobody gets captures from the wrong one.
pub fn name_for(data_root: &Path) -> String {
    let folder = data_root.to_string_lossy().to_lowercase();
    // FNV-1a: short, and the same in every build, which the standard library's hash isn't.
    let hash = folder
        .trim_end_matches(['\\', '/'])
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!(r"\\.\pipe\snapter-{hash:016x}")
}

/// Connects to the app. The error is `NotFound` if it isn't running, and `PermissionDenied` if
/// something else is there in its place.
pub fn connect(name: &str) -> io::Result<File> {
    let started = Instant::now();
    loop {
        let result = OpenOptions::new()
            .read(true)
            .write(true)
            // Whoever is at the other end can't act in our name.
            .security_qos_flags(SECURITY_IDENTIFICATION.0)
            .open(name);
        match result {
            Err(err)
                if err.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32)
                    && started.elapsed() < TURN_TIMEOUT =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(pipe) => return check_owner(&pipe).map(|()| pipe),
            Err(err) => return Err(err),
        }
    }
}

/// Fails if the pipe belongs to another user. Theirs could answer with any picture and any text,
/// and an agent would take them for what its own user wants it to see.
fn check_owner(pipe: &File) -> io::Result<()> {
    match (owner_of(pipe), user_sid()) {
        (Ok(owner), Ok(user)) if owner == user || owner == ADMINISTRATORS => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another user's program has taken its place.",
        )),
    }
}

/// The app's end of the pipe.
pub struct Listener {
    name: HSTRING,
    security: Security,
    /// Made before it is needed, so there is always one to connect to.
    next: OwnedHandle,
}

impl Listener {
    /// Fails if another program already has a pipe of this name.
    pub fn new(name: &str) -> AppResult<Self> {
        let name = HSTRING::from(name);
        let security = Security::only_this_user()?;
        let next = create(&name, &security, FILE_FLAG_FIRST_PIPE_INSTANCE)?;
        Ok(Self {
            name,
            security,
            next,
        })
    }

    /// Waits for a client.
    pub fn accept(&mut self) -> AppResult<File> {
        // SAFETY: the handle is open, and without OVERLAPPED the call returns when it is done.
        let connected = unsafe { ConnectNamedPipe(HANDLE(self.next.as_raw_handle()), None) };
        if let Err(err) = connected {
            // It connected before this call, and may even be gone again: reading tells.
            let early = [ERROR_PIPE_CONNECTED, ERROR_NO_DATA].map(|code| code.to_hresult());
            if !early.contains(&err.code()) {
                return Err(err.into());
            }
        }
        let next = create(&self.name, &self.security, FILE_FLAGS_AND_ATTRIBUTES(0))?;
        Ok(std::mem::replace(&mut self.next, next).into())
    }
}

fn create(
    name: &HSTRING,
    security: &Security,
    flags: FILE_FLAGS_AND_ATTRIBUTES,
) -> AppResult<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0 .0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the name and the attributes outlive the call. The handle is checked before it is
    // owned, and nobody else closes it.
    unsafe {
        let handle = CreateNamedPipeW(
            name,
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&attributes),
        );
        if handle.is_invalid() {
            return Err(windows::core::Error::from_thread().into());
        }
        Ok(OwnedHandle::from_raw_handle(handle.0))
    }
}

/// Who a pipe belongs to and who may open it. Windows allocated it; freed when dropped.
struct Security(PSECURITY_DESCRIPTOR);

// SAFETY: it is only read after it was made, and belongs to no thread.
unsafe impl Send for Security {}

impl Security {
    fn only_this_user() -> AppResult<Self> {
        // It belongs (O) to this user, which clients check. Protected (P): nothing is inherited.
        // One entry: everything (GA) for this user.
        let user = user_sid()?;
        let rules = HSTRING::from(format!("O:{user}D:P(A;;GA;;;{user})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the text outlives the call, which allocates the descriptor. `Drop` frees it.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &rules,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by Windows with LocalAlloc, and not used after this.
        unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
    }
}

/// The user this program runs as, as `S-1-5-21-…`.
fn user_sid() -> AppResult<String> {
    // SAFETY: the token is closed when dropped. The buffer has the size it is said to have and the
    // alignment of TOKEN_USER, whose SID points into it.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let _token = OwnedHandle::from_raw_handle(token.0);
        // A TOKEN_USER and the longest SID there is (68 bytes) fit easily.
        let mut buffer = [0u64; 32];
        let mut length = 0;
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size_of_val(&buffer) as u32,
            &mut length,
        )?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        sid_text(user.User.Sid)
    }
}

/// The user or group a pipe belongs to.
fn owner_of(pipe: &File) -> AppResult<String> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the handle is open. The owner points into the descriptor, which `Security` frees
    // after the text is made.
    unsafe {
        GetSecurityInfo(
            HANDLE(pipe.as_raw_handle()),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?;
        let _descriptor = Security(descriptor);
        sid_text(owner)
    }
}

/// # Safety
/// `sid` must point to a SID.
unsafe fn sid_text(sid: PSID) -> AppResult<String> {
    // SAFETY: as the caller promises. The text is freed after it is copied.
    unsafe {
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut text)?;
        let copy = String::from_utf16_lossy(text.as_wide());
        LocalFree(Some(HLOCAL(text.0.cast())));
        Ok(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read, Write};

    fn scratch_name(name: &str) -> String {
        name_for(Path::new(&format!("test-{name}-{}", std::process::id())))
    }

    #[test]
    fn each_data_folder_has_its_own_pipe() {
        let name = name_for(Path::new(r"C:\Users\me\.snapter"));
        assert_eq!(name, name_for(Path::new(r"c:\users\ME\.snapter\")));
        assert_ne!(name, name_for(Path::new(r"C:\Users\you\.snapter")));
        // Both programs must agree on it, also when only one of them was updated.
        assert_eq!(name, r"\\.\pipe\snapter-7e0f795a9b29d46f");
    }

    #[test]
    fn only_a_running_app_can_be_reached() {
        let err = connect(&scratch_name("nobody")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_pipe_of_someone_else_is_refused() {
        let name = scratch_name("owner");
        let _listener = Listener::new(&name).unwrap();
        let pipe = connect(&name).unwrap();
        assert_eq!(owner_of(&pipe).unwrap(), user_sid().unwrap());
        // Every handle has an owner. This file belongs to Windows itself.
        let windows = std::env::var_os("SystemRoot").unwrap();
        let theirs = File::open(Path::new(&windows).join("System32").join("ntdll.dll")).unwrap();
        let err = check_owner(&theirs).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn clients_get_their_own_answers() {
        let name = scratch_name("echo");
        let mut listener = Listener::new(&name).unwrap();
        assert!(Listener::new(&name).is_err(), "the name is taken");
        let server = std::thread::spawn(move || {
            for _ in 0..8 {
                let client = listener.accept().unwrap();
                std::thread::spawn(move || {
                    let word: String = super::super::receive(&mut BufReader::new(&client)).unwrap();
                    // More than the pipe's buffer holds.
                    (&client)
                        .write_all(&word.repeat(100_000).into_bytes())
                        .unwrap();
                    client.sync_all().unwrap();
                });
            }
        });
        let clients: Vec<_> = (0..8)
            .map(|i| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let mut pipe = connect(&name).unwrap();
                    super::super::send(&mut pipe, &i.to_string()).unwrap();
                    let mut answer = String::new();
                    pipe.read_to_string(&mut answer).unwrap();
                    assert_eq!(answer, i.to_string().repeat(100_000));
                })
            })
            .collect();
        for client in clients {
            client.join().unwrap();
        }
        server.join().unwrap();
    }
}
