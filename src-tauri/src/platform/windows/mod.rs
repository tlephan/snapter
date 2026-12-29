//! Windows: Win32 and GDI. See `platform` for what is in here.

pub mod agent;
pub mod clipboard;
pub mod overlay;
pub mod paint;
pub mod record;
pub mod recycle;
pub mod save_dialog;
pub mod screen;
pub mod shortcuts;
pub mod web;

use std::io;
use std::path::Path;
use std::time::Duration;

use tauri::{AppHandle, Runtime, WebviewWindow, Wry};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

/// Whether a click on the tray icon opens its menu, instead of the window.
pub const TRAY_OPENS_MENU: bool = false;
/// How long that menu may still be seen after a click in it: it is gone at once.
pub const MENU_FADE: Duration = Duration::ZERO;
/// Windows Settings → Accessibility → Keyboard, where Print Screen is set to open the Snipping
/// Tool or not.
pub const KEYBOARD_SETTINGS: &str = "ms-settings:easeofaccess-keyboard";

/// What the system needs once the app is set up.
pub fn set_up(_app: &AppHandle) -> tauri::Result<()> {
    Ok(())
}

/// An app that starts without its window leaves the others alone here.
pub fn start_quietly(app: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    app
}

/// Tells the system whether the app can end now, if it waits for that: Windows doesn't.
pub fn answer_quit(_yes: bool) -> bool {
    false
}

/// Coordinates in real pixels on every screen, whatever its scaling. For this thread only.
pub fn see_real_pixels() {
    // SAFETY: a plain call.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Waits until a window that was just hidden is no longer on the screen.
pub fn wait_until_hidden() {
    // Its fade-out is turned off (`disable_transitions`), so it is gone after the next frame. One
    // more for the windows below it to paint themselves.
    for _ in 0..3 {
        // SAFETY: a plain call; it returns after the window manager drew a frame.
        let _ = unsafe { DwmFlush() };
    }
    std::thread::sleep(Duration::from_millis(60));
}

/// Turns off the window's fade when it hides, so a capture right after doesn't catch it.
pub fn disable_transitions<R: Runtime>(window: &WebviewWindow<R>) {
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let yes = windows::core::BOOL::from(true);
    // SAFETY: our own window, and a pointer to a local of the size given.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const yes).cast(),
            size_of_val(&yes) as u32,
        )
    };
    if let Err(err) = result {
        log::warn!("could not turn off window transitions: {err}");
    }
}

/// The window as [`save_dialog::ask`] takes it.
pub fn handle_of(window: &WebviewWindow) -> Option<isize> {
    window.hwnd().ok().map(|hwnd| hwnd.0 as isize)
}

/// Release builds are GUI programs without a console of their own, so what they print goes to the
/// terminal's console, if any.
pub fn borrow_terminal() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: a plain Win32 call without pointers. It fails harmlessly when there is no
    // parent console, or we already have one.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Makes a folder that only this user can open. Here it gets that from the one it is in: the usual
/// data folder and the temporary one are in the user's own, which Windows closes to the others.
pub fn make_private(folder: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)
}
