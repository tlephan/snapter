//! System-wide shortcuts that start a capture or a recording, whatever app is in front. Each can be
//! changed or turned off in Settings.
//!
//! A shortcut is stored as text such as `Super+Shift+KeyX`: modifiers, then the key's
//! `KeyboardEvent.code`. That is what the UI records and what the plugin parses. An empty
//! string means the shortcut is off.

use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use windows::core::w;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};

use crate::capture::{self, Mode};
use crate::config::Settings;
use crate::record;
use crate::AppState;

// The first ones are the defaults. The first start uses the first of each that no other app has
// taken (`choose_free`): many people have another screenshot app, and it owns Print Screen.
// None is on Ctrl+Alt: on many keyboard layouts that is AltGr, which types letters.
pub const CAPTURE_DEFAULTS: [&str; 3] = [PRINT_SCREEN, "Super+Shift+KeyX", "Ctrl+Shift+F9"];
pub const SCREEN_DEFAULTS: [&str; 3] = ["Ctrl+PrintScreen", "Super+Shift+KeyF", "Ctrl+Shift+F10"];
pub const REPEAT_DEFAULTS: [&str; 3] = ["Shift+PrintScreen", "Super+Shift+KeyE", "Ctrl+Shift+F11"];
pub const RECORD_DEFAULTS: [&str; 3] = [
    "Ctrl+Shift+PrintScreen",
    "Super+Shift+KeyG",
    "Ctrl+Shift+F12",
];
const PRINT_SCREEN: &str = "PrintScreen";

/// `text` as a shortcut that can be used system-wide, or None. It needs Ctrl, Alt or the
/// Windows key: a shortcut on a plain key would stop that key from being typed. Print Screen
/// types nothing, so it works on its own.
pub fn parse(text: &str) -> Option<Shortcut> {
    let shortcut: Shortcut = text.parse().ok()?;
    let frees_the_key = shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    (frees_the_key || shortcut.key == Code::PrintScreen).then_some(shortcut)
}

/// The plugin, with one handler for all shortcuts.
pub fn plugin() -> tauri::plugin::TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let settings = state.config.snapshot().settings;
            if let Some(mode) = mode_of(&settings, shortcut) {
                capture::start(app, capture::Request::now(mode));
            } else if parse(&settings.record_shortcut) == Some(*shortcut) {
                record::toggle(app, false);
            }
        })
        .build()
}

/// What a shortcut captures.
fn mode_of(settings: &Settings, shortcut: &Shortcut) -> Option<Mode> {
    [
        (&settings.capture_shortcut, Mode::Area),
        (&settings.screen_shortcut, Mode::Screen),
        (&settings.repeat_shortcut, Mode::Repeat),
    ]
    .into_iter()
    .find(|(text, _)| parse(text) == Some(*shortcut))
    .map(|(_, mode)| mode)
}

/// Turns all shortcuts off.
pub fn release(app: &AppHandle) {
    if let Err(err) = app.global_shortcut().unregister_all() {
        log::warn!("could not unregister the shortcuts: {err}");
    }
}

/// Registers the shortcuts in `settings` in place of the ones registered before. Returns the
/// ones that couldn't be registered, because another app or the system already uses them.
pub fn apply(app: &AppHandle, settings: &Settings) -> Vec<String> {
    release(app);
    let manager = app.global_shortcut();
    let mut unavailable = Vec::new();
    for text in [
        &settings.capture_shortcut,
        &settings.screen_shortcut,
        &settings.repeat_shortcut,
        &settings.record_shortcut,
    ] {
        let Some(shortcut) = parse(text) else {
            continue; // off
        };
        if let Err(err) = manager.register(shortcut) {
            log::warn!("the shortcut {text} is not available: {err}");
            unavailable.push(text.clone());
        }
    }
    unavailable
}

/// Picks shortcuts for the first start: for each one, the first default that is free.
pub fn choose_free(app: &AppHandle, settings: &mut Settings) {
    let manager = app.global_shortcut();
    let is_free = |text: &str| {
        if text == PRINT_SCREEN && print_screen_is_windows_own() {
            return false;
        }
        let Some(shortcut) = parse(text) else {
            return false;
        };
        let free = manager.register(shortcut).is_ok();
        if free {
            let _ = manager.unregister(shortcut);
        }
        free
    };
    for (shortcut, defaults) in [
        (&mut settings.capture_shortcut, CAPTURE_DEFAULTS),
        (&mut settings.screen_shortcut, SCREEN_DEFAULTS),
        (&mut settings.repeat_shortcut, REPEAT_DEFAULTS),
        (&mut settings.record_shortcut, RECORD_DEFAULTS),
    ] {
        *shortcut = first_free(&defaults, is_free).into();
    }
}

fn first_free<'a>(candidates: &[&'a str], is_free: impl Fn(&str) -> bool) -> &'a str {
    candidates
        .iter()
        .find(|c| is_free(c))
        .unwrap_or(&candidates[0])
}

/// Whether Windows opens its Snipping Tool with Print Screen (Windows Settings → Accessibility
/// → Keyboard). It then does so even when an app has a shortcut on that key.
pub fn print_screen_is_windows_own() -> bool {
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
    fn shortcuts_need_a_modifier_that_frees_the_key() {
        for text in [
            "Ctrl+Alt+KeyN",
            "Super+Shift+Digit1",
            "Ctrl+Shift+F5",
            "PrintScreen",
            "Shift+PrintScreen",
        ] {
            assert!(parse(text).is_some(), "{text}");
        }
        for text in ["", "KeyN", "Shift+KeyN", "Ctrl+Alt", "Ctrl+Nonsense"] {
            assert!(parse(text).is_none(), "{text}");
        }
    }

    #[test]
    fn every_default_works_and_none_is_used_twice() {
        let all: Vec<_> = [
            CAPTURE_DEFAULTS,
            SCREEN_DEFAULTS,
            REPEAT_DEFAULTS,
            RECORD_DEFAULTS,
        ]
        .concat()
        .into_iter()
        .map(|text| parse(text).unwrap_or_else(|| panic!("{text}")))
        .collect();
        for (i, shortcut) in all.iter().enumerate() {
            assert!(!all[..i].contains(shortcut), "{shortcut:?}");
        }
    }

    #[test]
    fn the_first_start_takes_the_first_free_default() {
        let taken = |used: &'static [&'static str]| move |c: &str| !used.contains(&c);
        assert_eq!(first_free(&["a", "b"], taken(&[])), "a");
        assert_eq!(first_free(&["a", "b"], taken(&["a"])), "b");
        assert_eq!(first_free(&["a", "b"], taken(&["a", "b"])), "a");
    }

    #[test]
    fn reads_the_windows_build() {
        assert!(windows_build() >= 10_240, "{}", windows_build());
    }

    #[test]
    fn each_shortcut_starts_its_own_kind_of_capture() {
        let settings = Settings {
            capture_shortcut: "PrintScreen".into(),
            screen_shortcut: "Ctrl+Alt+KeyJ".into(),
            repeat_shortcut: String::new(),
            ..Default::default()
        };
        let mode = |text| mode_of(&settings, &parse(text).unwrap());
        assert_eq!(mode("PrintScreen"), Some(Mode::Area));
        assert_eq!(mode("ctrl+alt+keyj"), Some(Mode::Screen));
        assert_eq!(mode("Shift+PrintScreen"), None, "it is off");
        let settings = Settings::default();
        let repeat = parse(REPEAT_DEFAULTS[0]).unwrap();
        assert_eq!(mode_of(&settings, &repeat), Some(Mode::Repeat));
        let record = parse(RECORD_DEFAULTS[0]).unwrap();
        assert_eq!(mode_of(&settings, &record), None, "that is no capture");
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
