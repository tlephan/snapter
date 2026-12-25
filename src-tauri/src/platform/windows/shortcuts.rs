//! The shortcuts to start with, and who has Print Screen.

use windows::core::w;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

// The first ones are the defaults. The first start uses the first of each that no other app has
// taken (`choose_free`): many people have another screenshot app, and it owns Print Screen.
// None is on Ctrl+Alt: on many keyboard layouts that is AltGr, which types letters.
pub const CAPTURE_DEFAULTS: &[&str] = &["PrintScreen", "Super+Shift+KeyX", "Ctrl+Shift+F9"];
pub const SCREEN_DEFAULTS: &[&str] = &["Ctrl+PrintScreen", "Super+Shift+KeyF", "Ctrl+Shift+F10"];
pub const REPEAT_DEFAULTS: &[&str] = &["Shift+PrintScreen", "Super+Shift+KeyE", "Ctrl+Shift+F11"];
pub const RECORD_DEFAULTS: &[&str] = &[
    "Ctrl+Shift+PrintScreen",
    "Super+Shift+KeyG",
    "Ctrl+Shift+F12",
];

/// Whether Windows opens its Snipping Tool with Print Screen (Windows Settings → Accessibility
/// → Keyboard). It then does so even when an app has a shortcut on that key.
pub fn print_screen_is_taken() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the buffer is a local of the size given.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Keyboard"),
            w!("PrintScreenKeyForSnippingEnabled"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    snipping_tool_has_it(result.is_ok().then_some(value), windows_build())
}

/// `setting` is what the user chose, if they ever did.
fn snipping_tool_has_it(setting: Option<u32>, build: u32) -> bool {
    match setting {
        Some(value) => value != 0,
        // It is on by default since this build of Windows 11.
        None => build >= 22_631,
    }
}

fn windows_build() -> u32 {
    let mut text = [0u16; 16];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: the buffer is a local of the size given.
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some((&raw mut text).cast()),
            Some(&mut size),
        )
    };
    if result.is_err() {
        return 0;
    }
    let text = String::from_utf16_lossy(&text);
    text.trim_end_matches('\0').parse().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_windows_build() {
        assert!(windows_build() >= 10_240, "{}", windows_build());
    }

    #[test]
    fn windows_has_print_screen_unless_that_is_turned_off() {
        assert!(snipping_tool_has_it(Some(1), 19_045));
        assert!(!snipping_tool_has_it(Some(0), 26_100));
        // Never set: it depends on what is the default.
        assert!(snipping_tool_has_it(None, 22_631));
        assert!(!snipping_tool_has_it(None, 22_621));
    }
}
