//! What `snapter-cli` and the app need from Windows to find each other. `crate::agent` uses what is
//! in here, and `platform/macos/` has the same.
//!
//! - `pipe`       the connection between the two: a named pipe
//! - `user_path`  the user's PATH, in the registry
//! - and starting the app

pub mod pipe;
pub mod user_path;

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{
    CreateProcessW, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP,
    DETACHED_PROCESS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::cli::MINIMIZED_FLAG;
use pipe::Pipe;

/// What the user has, in the help.
pub const COMPUTER: &str = "Windows computer";
/// Where the user can quit the app.
pub const APP_ICON: &str = "its tray icon";
/// Why the app may be out of reach although it runs.
pub const KEPT_APART: &str =
    "If this program runs in a sandbox, or Snapter runs as administrator, \
                              Windows keeps them apart.";

/// The app that belongs to this program: it is beside it.
pub fn app() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("snapter.exe"))
}

/// The app that was just started.
pub struct Started(OwnedHandle);

impl Started {
    /// Whether it has ended again: it does when it leaves the work to another one.
    pub fn has_ended(&mut self) -> bool {
        // SAFETY: the handle is open, and this doesn't wait.
        unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) == WAIT_OBJECT_0 }
    }
}

/// Starts the app in the tray, on its own feet: it goes on running after this program. It finds its
/// data folder like this program did, in the environment.
///
/// `std::process::Command` would let it inherit the pipe that an agent reads our output from.
/// That pipe would then stay open, and the agent would wait until the app quits.
pub fn start(app: &Path, _data_root: &Path) -> io::Result<Started> {
    let program = HSTRING::from(app);
    // Not the current folder: a program keeps its folder from being moved or deleted.
    let folder = HSTRING::from(app.parent().unwrap_or(app));
    let run = |flags: PROCESS_CREATION_FLAGS| {
        let mut line: Vec<u16> = [b'"'.into()]
            .into_iter()
            .chain(app.as_os_str().encode_wide())
            .chain(format!("\" {MINIMIZED_FLAG}\0").encode_utf16())
            .collect();
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the texts end with a zero and outlive the call, and the command line may be
        // written to. Both handles are ours to close.
        unsafe {
            CreateProcessW(
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false, // inherit nothing
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | flags,
                None,
                PCWSTR(folder.as_ptr()),
                &info,
                &mut process,
            )?;
            drop(OwnedHandle::from_raw_handle(process.hThread.0));
            Ok(Started(OwnedHandle::from_raw_handle(process.hProcess.0)))
        }
    };
    // Agents often run programs in a job, which ends all of them at once. The app isn't part of
    // that, unless the job doesn't let it out.
    run(CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| run(PROCESS_CREATION_FLAGS(0)))
        .map_err(|err: windows::core::Error| io::Error::other(err))
}

/// Windows lets a program take the keyboard only if the one that has it allows that. Without it,
/// the overlay still tries by itself.
pub fn let_it_come_to_the_front(pipe: &Pipe) {
    let mut process = 0;
    // SAFETY: the handle is open, and the number is a local.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut process).is_ok() {
            let _ = AllowSetForegroundWindow(process);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn the_app_is_beside_the_program() {
        let app = app().unwrap();
        assert_eq!(app.file_name().unwrap(), "snapter.exe");
        assert_eq!(app.parent(), std::env::current_exe().unwrap().parent());
    }

    #[test]
    fn notices_when_the_app_has_ended() {
        // A program of Windows that looks for a file of that name, finds none, and ends.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let mut started = start(&system.join("where.exe"), Path::new("")).unwrap();
        let since = Instant::now();
        while !started.has_ended() {
            assert!(since.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn an_app_that_is_not_there_is_an_error() {
        let nowhere = std::env::temp_dir().join("no such folder/snapter.exe");
        assert!(start(&nowhere, Path::new("")).is_err());
    }
}
