//! `config.json`: user settings, the editor's tool styles, and window placement.
//!
//! The file is human readable, written atomically, and tolerant of unknown or missing keys.
//! If it cannot be parsed it is kept as `config.json.bad` and defaults are used.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::capture::Rect;
use crate::error::AppResult;
use crate::paths::write_atomic;
use crate::shortcuts;
use crate::update::LastCheck;
use crate::window_state::WindowState;

const CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// "system" | "light" | "dark"
    pub theme: String,
    /// System-wide shortcuts (see `shortcuts.rs`). Empty: off.
    pub capture_shortcut: String,
    pub screen_shortcut: String,
    pub repeat_shortcut: String,
    /// Starts and ends a recording.
    pub record_shortcut: String,
    /// Show a new capture in the editor.
    pub open_editor: bool,
    /// Copy a new capture to the clipboard.
    pub auto_copy: bool,
    /// Draw the mouse pointer on captures.
    pub include_pointer: bool,
    /// What is in a recording besides the picture: what the computer plays, the microphone, and
    /// the mouse pointer. Also chosen on the recording bar.
    pub record_sound: bool,
    pub record_microphone: bool,
    pub record_pointer: bool,
    /// Show the captures beside the open one: on its left, or along the bottom of the window.
    pub show_captures: bool,
    /// "left" | "bottom"
    pub captures_position: String,
    pub close_to_tray: bool,
    pub launch_at_startup: bool,
    /// Move captures to the Recycle Bin once they are old (`library::MAX_AGE_DAYS`).
    pub auto_delete: bool,
    /// Give captures to AI agents that ask through `snapter-cli`. Off until the user wants it:
    /// what an agent gets usually goes to the company behind it.
    pub agent_access: bool,
    /// Ask GitHub once a day whether there is a new version (`update.rs`).
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            capture_shortcut: shortcuts::CAPTURE_DEFAULTS[0].into(),
            screen_shortcut: shortcuts::SCREEN_DEFAULTS[0].into(),
            repeat_shortcut: shortcuts::REPEAT_DEFAULTS[0].into(),
            record_shortcut: shortcuts::RECORD_DEFAULTS[0].into(),
            open_editor: true,
            auto_copy: true,
            include_pointer: false,
            record_sound: true,
            // Nobody should be heard who didn't expect it.
            record_microphone: false,
            // A video usually shows how something is done.
            record_pointer: true,
            show_captures: true,
            captures_position: "left".into(),
            // The shortcuts work only while the app runs.
            close_to_tray: true,
            launch_at_startup: false,
            auto_delete: true,
            agent_access: false,
            check_updates: true,
        }
    }
}

impl Settings {
    pub fn sanitized(mut self) -> Self {
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".into();
        }
        if !matches!(self.captures_position.as_str(), "left" | "bottom") {
            self.captures_position = "left".into();
        }
        let mut used = Vec::new();
        for (shortcut, default) in [
            (&mut self.capture_shortcut, shortcuts::CAPTURE_DEFAULTS[0]),
            (&mut self.screen_shortcut, shortcuts::SCREEN_DEFAULTS[0]),
            (&mut self.repeat_shortcut, shortcuts::REPEAT_DEFAULTS[0]),
            (&mut self.record_shortcut, shortcuts::RECORD_DEFAULTS[0]),
        ] {
            if !shortcut.is_empty() && shortcuts::parse(shortcut).is_none() {
                *shortcut = default.into();
            }
            // One key combination can't do two things.
            match shortcuts::parse(shortcut) {
                Some(keys) if used.contains(&keys) => shortcut.clear(),
                Some(keys) => used.push(keys),
                None => {}
            }
        }
        // Otherwise a capture would be nowhere to be seen.
        self.auto_copy |= !self.open_editor;
        self
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub version: u32,
    pub settings: Settings,
    /// Color, size and so on of each editor tool. The UI's own; Rust only keeps it.
    pub tools: serde_json::Value,
    pub window: Option<WindowState>,
    /// The area captured last, for "Same area again".
    pub last_area: Option<Rect>,
    /// Where the last file was saved.
    pub save_folder: Option<PathBuf>,
    /// What GitHub said last about new versions.
    pub last_check: LastCheck,
}

impl Config {
    /// The defaults, but nothing is deleted by itself and nobody is asked about new versions: the
    /// user may have turned that off, and the file that says so can't be read.
    fn in_place_of_unreadable() -> Self {
        let mut config = Self::default();
        config.settings.auto_delete = false;
        config.settings.check_updates = false;
        config
    }
}

pub struct ConfigStore {
    path: PathBuf,
    inner: Mutex<Config>,
    last_written: Mutex<String>,
    /// There was no config.json: this is the first start.
    pub is_new: bool,
}

impl ConfigStore {
    pub fn load(path: PathBuf) -> Self {
        let mut is_new = false;
        let mut config = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(config) => config,
                Err(err) => {
                    log::warn!("config.json is invalid ({err}); using defaults, original kept as config.json.bad");
                    let _ = fs::copy(&path, path.with_extension("json.bad"));
                    Config::in_place_of_unreadable()
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                is_new = true;
                Config::default()
            }
            Err(err) => {
                log::warn!("cannot read config.json ({err}); using defaults");
                Config::in_place_of_unreadable()
            }
        };
        config.version = CONFIG_VERSION;
        config.settings = config.settings.sanitized();
        Self {
            path,
            inner: Mutex::new(config),
            last_written: Mutex::new(String::new()),
            is_new,
        }
    }

    pub fn snapshot(&self) -> Config {
        lock(&self.inner).clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut Config)) {
        f(&mut lock(&self.inner));
    }

    /// Persists the config if it changed since the last write.
    pub fn save(&self) -> AppResult<()> {
        // Taken before the snapshot: of two saves at once (a setting changed while the window
        // closes), the one that writes last then also has the newer config.
        let mut last = lock(&self.last_written);
        let json = serde_json::to_string_pretty(&self.snapshot())?;
        if *last != json {
            write_atomic(&self.path, json.as_bytes())?;
            *last = json;
        }
        Ok(())
    }
}

/// Whether this config.json lets AI agents in. For `snapter-cli` while the app isn't running;
/// the app itself decides about every request.
pub fn allows_agents(path: &Path) -> bool {
    fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice::<Config>(&json).ok())
        .is_some_and(|config| config.settings.agent_access)
}

/// Locks a mutex, recovering the data if a previous holder panicked.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tolerates_partial_and_unknown_keys() {
        let c: Config =
            serde_json::from_str(r#"{"settings":{"theme":"dark","futureKey":1},"other":true}"#)
                .unwrap();
        assert_eq!(c.settings.theme, "dark");
        assert!(c.settings.open_editor && c.settings.auto_copy && c.settings.close_to_tray);
        assert!(c.settings.show_captures, "a config from before it existed");
        assert!(c.settings.auto_delete, "the same");
        assert!(c.settings.check_updates, "and here");
        assert_eq!(c.last_check, LastCheck::default());
        assert_eq!(c.settings.captures_position, "left");
        assert!(!c.settings.agent_access, "the user has to turn it on");
        assert!(!c.settings.record_microphone, "and this, too");
        assert!(c.settings.record_sound && c.settings.record_pointer);
        assert!(c.window.is_none() && c.last_area.is_none() && c.tools.is_null());
    }

    #[test]
    fn sanitizes_bad_values() {
        let s = Settings {
            theme: "neon".into(),
            captures_position: "top".into(),
            capture_shortcut: "KeyB".into(),
            screen_shortcut: String::new(),
            open_editor: false,
            auto_copy: false,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.theme, "system");
        assert_eq!(s.captures_position, "left");
        assert_eq!(
            s.capture_shortcut,
            shortcuts::CAPTURE_DEFAULTS[0],
            "no modifier"
        );
        assert_eq!(s.screen_shortcut, "", "off stays off");
        assert!(s.auto_copy, "a capture must go somewhere");

        let same = Settings {
            capture_shortcut: "Ctrl+Alt+KeyJ".into(),
            repeat_shortcut: "ctrl+alt+keyj".into(),
            ..Default::default()
        }
        .sanitized();
        assert_eq!(same.capture_shortcut, "Ctrl+Alt+KeyJ");
        assert_eq!(same.repeat_shortcut, "", "one combination can't do both");

        // Someone had the keys that recording was given later. Theirs stay as they are.
        let json = format!(
            r#"{{"screenShortcut":"{}"}}"#,
            shortcuts::RECORD_DEFAULTS[0]
        );
        let before: Settings = serde_json::from_str(&json).unwrap();
        let before = before.sanitized();
        assert_eq!(before.screen_shortcut, shortcuts::RECORD_DEFAULTS[0]);
        assert_eq!(before.record_shortcut, "");
    }

    #[test]
    fn saving_writes_the_config_once_per_change() {
        let dir = std::env::temp_dir().join(format!("snapter-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let store = ConfigStore::load(path.clone());
        assert!(store.is_new && !path.exists(), "loading writes nothing");
        assert!(store.snapshot().settings.auto_delete);

        store.update(|c| c.last_area = Some(Rect::new(-5, 6, 7, 8)));
        store.save().unwrap();
        let reloaded = ConfigStore::load(path.clone());
        assert!(!reloaded.is_new);
        assert_eq!(reloaded.snapshot().last_area, Some(Rect::new(-5, 6, 7, 8)));

        // Nothing changed: the file isn't written again.
        fs::remove_file(&path).unwrap();
        store.save().unwrap();
        assert!(!path.exists());

        assert!(!allows_agents(&path), "no config");
        store.update(|c| c.settings.agent_access = true);
        store.save().unwrap();
        assert!(allows_agents(&path));

        fs::write(&path, "{ broken").unwrap();
        assert!(!allows_agents(&path));
        let store = ConfigStore::load(path.clone());
        assert!(!store.is_new, "not a first start");
        assert!(dir.join("config.json.bad").exists());
        let settings = store.snapshot().settings;
        assert!(
            !settings.auto_delete && !settings.check_updates,
            "they may have been turned off"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_known_themes_stay() {
        for theme in ["system", "light", "dark"] {
            let settings = Settings {
                theme: theme.into(),
                ..Default::default()
            };
            assert_eq!(settings.sanitized().theme, theme);
        }
    }

    #[test]
    fn the_known_positions_of_the_captures_stay() {
        for position in ["left", "bottom"] {
            let settings = Settings {
                captures_position: position.into(),
                ..Default::default()
            };
            assert_eq!(settings.sanitized().captures_position, position);
        }
    }

    #[test]
    fn a_config_that_cannot_be_read_or_written_is_not_a_first_start() {
        let dir = std::env::temp_dir().join(format!("snapter-config-io-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // A folder has its name, so it exists but can't be read.
        let path = dir.join("config.json");
        fs::create_dir_all(&path).unwrap();
        let store = ConfigStore::load(path.clone());
        assert!(!store.is_new);
        let expected = Settings {
            auto_delete: false,
            check_updates: false,
            ..Default::default()
        };
        assert_eq!(store.snapshot().settings, expected);
        assert!(!dir.join("config.json.bad").exists());

        assert!(store.save().is_err());
        // It wasn't written, so the next save tries again although nothing changed.
        fs::remove_dir(&path).unwrap();
        store.save().unwrap();
        assert!(path.is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_panic_elsewhere_does_not_lose_the_config() {
        let store = ConfigStore::load(std::env::temp_dir().join("snapter-no-such-config.json"));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.update(|c| {
                c.settings.theme = "dark".into();
                // Without the message of a real panic.
                std::panic::resume_unwind(Box::new(()));
            });
        }));
        assert!(panicked.is_err() && store.inner.is_poisoned());
        assert_eq!(store.snapshot().settings.theme, "dark");
    }
}
