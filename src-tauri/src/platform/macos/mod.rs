//! macOS: ScreenCaptureKit for the pictures, AVFoundation for the videos, AppKit for the overlay and
//! the recording bar. See `platform` for what is in here. It needs macOS 14 (`tauri.macos.conf.json`).
//!
//! Windows and menus may only be touched on the main thread, which is the app's. What is asked for
//! on another one is handed over, and that thread waits for the answer.

pub mod agent;
pub mod clipboard;
mod menu;
pub mod overlay;
mod paint;
mod quit;
pub mod record;
pub mod recycle;
pub mod save_dialog;
pub mod screen;
pub mod shortcuts;
pub mod web;

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

use objc2_app_kit::{NSWindow, NSWindowAnimationBehavior};
use tauri::{AppHandle, Runtime, WebviewWindow, Wry};

pub use quit::answer as answer_quit;

/// Whether a click on the tray icon opens its menu, instead of the window.
pub const TRAY_OPENS_MENU: bool = true;
/// How long that menu may still be seen after a click in it. A capture must not have it.
pub const MENU_FADE: Duration = Duration::from_millis(300);
/// System Settings → Keyboard, where the system's own shortcuts for screenshots are.
pub const KEYBOARD_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.keyboard";

/// What the system needs once the app is set up.
pub fn set_up(app: &AppHandle) -> tauri::Result<()> {
    quit::watch(app);
    menu::set(app)
}

/// An app that starts without its window must not become the active one: the keyboard would go to
/// it, and what the user types would be lost.
pub fn start_quietly(app: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    app.activate_ignoring_other_apps(false)
}

/// Every thread sees the same coordinates here.
pub fn see_real_pixels() {}

/// Waits until a window that was just hidden is no longer on the screen.
pub fn wait_until_hidden() {
    // There is nothing to ask. Without an animation it is gone after a frame or two, and the
    // window below it may have to paint itself.
    std::thread::sleep(Duration::from_millis(80));
}

/// Turns off the window's animation when it hides, so a capture right after doesn't catch it. On
/// the main thread only; elsewhere it does nothing.
pub fn disable_transitions<R: Runtime>(window: &WebviewWindow<R>) {
    if objc2::MainThreadMarker::new().is_none() {
        return;
    }
    if let Ok(window) = window.ns_window() {
        // SAFETY: it is the app's window, which is never closed, and this is the main thread.
        if let Some(window) = unsafe { window.cast::<NSWindow>().as_ref() } {
            window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        }
    }
}

/// The window as [`save_dialog::ask`] takes it.
pub fn handle_of(window: &WebviewWindow) -> Option<isize> {
    window.ns_window().ok().map(|window| window as isize)
}

/// What a program prints goes to the terminal it was started from.
pub fn borrow_terminal() {}

/// Makes a folder that only this user can open, or closes one that is there already to the others:
/// by default, they can look into a new one. It fails if the folder is another user's, or a link:
/// whoever made that could read what is put there, or replace it.
pub fn make_private(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // What is looked at is also what is changed, even if another folder takes its name meanwhile.
    let folder = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(folder)?;
    // SAFETY: a plain call.
    check_owner(&folder.metadata()?, unsafe { libc::geteuid() })?;
    folder.set_permissions(fs::Permissions::from_mode(0o700))
}

fn check_owner(folder: &fs::Metadata, user: libc::uid_t) -> io::Result<()> {
    if folder.uid() == user {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the folder belongs to another user.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::AppPaths;
    use std::os::unix::fs::symlink;

    #[test]
    fn nobody_else_can_open_a_private_folder() {
        let scratch = std::env::temp_dir().join(format!("snapter-private-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        let mode = |folder: &Path| fs::metadata(folder).unwrap().mode() & 0o777;
        let folder = scratch.join("new").join("data");
        make_private(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(mode(&scratch.join("new")), 0o700, "nor those above it");

        // One from an earlier version. What is in it stays.
        fs::write(folder.join("file"), "x").unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        make_private(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700);
        assert_eq!(fs::read(folder.join("file")).unwrap(), b"x");

        // A new data folder is one.
        let paths = AppPaths::at(scratch.join("home")).unwrap();
        assert_eq!(mode(&paths.root), 0o700);

        // One that could lead anywhere, and a file.
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        let link = scratch.join("link");
        symlink(&folder, &link).unwrap();
        assert!(make_private(&link).is_err());
        assert_eq!(mode(&folder), 0o755, "it is left alone");
        assert!(make_private(&folder.join("file")).is_err());

        let about = fs::metadata(&folder).unwrap();
        check_owner(&about, about.uid()).unwrap();
        let err = check_owner(&about, about.uid() + 1).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        fs::remove_dir_all(&scratch).unwrap();
    }
}
