//! Puts the folder of `snapter-cli` on the user's PATH, so agents can run it by its name.
//!
//! This is the PATH in the registry (`HKEY_CURRENT_USER\Environment`), which programs get when they
//! start. Everything else in it is left exactly as it is, and so is its type: with `REG_EXPAND_SZ`,
//! entries such as `%USERPROFILE%\bin` work.

use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::error::{AppError, AppResult};

const ENVIRONMENT: PCWSTR = w!("Environment");
const PATH: PCWSTR = w!("Path");

/// The folder this program is installed in. None for a copy that wasn't installed, such as a
/// development build: nothing would ever take that off the PATH again.
pub fn installed_folder() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_owned();
    folder.join("uninstall.exe").is_file().then_some(folder)
}

/// Puts `folder` on the PATH or takes it off. Returns whether that changed anything; if so, call
/// [`announce`].
pub fn set(folder: &Path, on: bool) -> AppResult<bool> {
    set_in(ENVIRONMENT, folder, on)
}

fn set_in(key: PCWSTR, folder: &Path, on: bool) -> AppResult<bool> {
    let folder = folder
        .to_str()
        .filter(|f| !f.contains(';'))
        .ok_or_else(|| AppError::Unavailable("The folder can't be on the PATH.".into()))?;
    let key = Key::open(key)?;
    let (path, kind) = key.path()?;
    let changed = if on {
        with(&path, folder)
    } else {
        without(&path, folder)
    };
    match changed {
        Some(path) => key.set_path(&path, kind).map(|()| true),
        None => Ok(false),
    }
}

/// Tells running programs, so that terminals opened from now on have the new PATH. Takes as long
/// as they need to listen.
pub fn announce() {
    // SAFETY: the text is part of the program.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(ENVIRONMENT.0 as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

fn is_folder(entry: &str, folder: &str) -> bool {
    let plain = |text: &str| {
        text.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    plain(entry) == plain(folder)
}

/// `path` with `folder` at its end. None: it is there already.
fn with(path: &str, folder: &str) -> Option<String> {
    if path.split(';').any(|entry| is_folder(entry, folder)) {
        return None;
    }
    let separator = if path.is_empty() || path.ends_with(';') {
        ""
    } else {
        ";"
    };
    Some(format!("{path}{separator}{folder}"))
}

/// `path` without `folder`. None: it isn't there.
fn without(path: &str, folder: &str) -> Option<String> {
    let kept: Vec<&str> = path
        .split(';')
        .filter(|entry| !is_folder(entry, folder))
        .collect();
    let kept = kept.join(";");
    (kept != path).then_some(kept)
}

/// An open registry key of the current user.
struct Key(HKEY);

impl Key {
    fn open(name: PCWSTR) -> AppResult<Self> {
        let mut key = HKEY::default();
        // SAFETY: the name outlives the call, and `Drop` closes the key.
        unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                name,
                None,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut key,
            )
            .ok()?;
        }
        Ok(Self(key))
    }

    /// The PATH as it is stored, and its type. Empty if the user has none of their own.
    fn path(&self) -> AppResult<(String, REG_VALUE_TYPE)> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0;
        // SAFETY: without a buffer, this asks for the type and the size.
        let found =
            unsafe { RegQueryValueExW(self.0, PATH, None, Some(&mut kind), None, Some(&mut size)) };
        if found == ERROR_FILE_NOT_FOUND {
            return Ok((String::new(), REG_EXPAND_SZ));
        }
        found.ok()?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Err(AppError::Unavailable(
                "The PATH in the registry isn't text.".into(),
            ));
        }
        let mut text = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: the buffer has room for `size` bytes. If the value grew since, this fails.
        unsafe {
            RegQueryValueExW(
                self.0,
                PATH,
                None,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()?;
        }
        text.truncate(size as usize / 2);
        while text.last() == Some(&0) {
            text.pop();
        }
        // Anything that can't be written back the same must not be written at all.
        let text = String::from_utf16(&text).map_err(|_| {
            AppError::Unavailable("The PATH has characters Snapter can't read.".into())
        })?;
        Ok((text, kind))
    }

    fn set_path(&self, path: &str, kind: REG_VALUE_TYPE) -> AppResult<()> {
        let bytes: Vec<u8> = path
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        // SAFETY: the bytes are text that ends with a zero, as these types need.
        unsafe { RegSetValueExW(self.0, PATH, None, kind, Some(&bytes)).ok()? };
        Ok(())
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: ours, and not used after this.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCreateKeyExW, RegDeleteKeyW, KEY_ALL_ACCESS, REG_BINARY, REG_OPTION_VOLATILE,
    };

    const FOLDER: &str = r"C:\Users\me\AppData\Local\Snapter";

    #[test]
    fn adds_the_folder_once_and_keeps_the_rest() {
        assert_eq!(with("", FOLDER).unwrap(), FOLDER);
        assert_eq!(with(r"C:\a;", FOLDER).unwrap(), format!(r"C:\a;{FOLDER}"));
        let path = with(r"%USERPROFILE%\bin;;C:\a b", FOLDER).unwrap();
        assert_eq!(path, format!(r"%USERPROFILE%\bin;;C:\a b;{FOLDER}"));
        assert_eq!(with(&path, FOLDER), None);
        assert_eq!(with(&path.to_uppercase(), &format!("{FOLDER}\\")), None);
        assert_eq!(with(&format!("\"{FOLDER}\""), FOLDER), None);
    }

    #[test]
    fn removes_only_the_folder() {
        let path = format!(r"%USERPROFILE%\bin;{FOLDER}\;;{FOLDER}\other;C:\a");
        let kept = without(&path, FOLDER).unwrap();
        assert_eq!(kept, format!(r"%USERPROFILE%\bin;;{FOLDER}\other;C:\a"));
        assert_eq!(without(&kept, FOLDER), None);
        assert_eq!(without("", FOLDER), None);
        assert_eq!(without(FOLDER, FOLDER).unwrap(), "");
    }

    /// A key for one test, which Windows forgets at the latest when it restarts.
    struct TestKey {
        name: HSTRING,
        key: Key,
    }

    impl TestKey {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let name = HSTRING::from(format!("Software\\snapter-test-{name}-{id}"));
            let mut key = HKEY::default();
            // SAFETY: the name outlives the call, and `Key` closes the key.
            unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &name,
                    None,
                    None,
                    REG_OPTION_VOLATILE,
                    KEY_ALL_ACCESS,
                    None,
                    &mut key,
                    None,
                )
                .ok()
                .unwrap();
            }
            Self {
                name,
                key: Key(key),
            }
        }

        fn name(&self) -> PCWSTR {
            PCWSTR(self.name.as_ptr())
        }
    }

    impl std::ops::Deref for TestKey {
        type Target = Key;

        fn deref(&self) -> &Key {
            &self.key
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            // SAFETY: the name outlives the call. The key goes away once `key` is closed.
            let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, self.name()) };
        }
    }

    #[test]
    fn the_registry_keeps_the_type_and_the_other_entries() {
        let key = TestKey::new("kinds");
        let name = key.name();
        let folder = Path::new(FOLDER);

        assert!(
            !set_in(name, folder, false).unwrap(),
            "there is no PATH yet"
        );
        assert!(set_in(name, folder, true).unwrap());
        assert_eq!(key.path().unwrap(), (FOLDER.to_owned(), REG_EXPAND_SZ));

        for kind in [REG_SZ, REG_EXPAND_SZ] {
            let before = r"%USERPROFILE%\bin;C:\Ünïcode";
            key.set_path(before, kind).unwrap();
            assert!(set_in(name, folder, true).unwrap());
            assert!(!set_in(name, folder, true).unwrap(), "only once");
            assert_eq!(key.path().unwrap(), (format!("{before};{FOLDER}"), kind));
            assert!(set_in(name, folder, false).unwrap());
            assert_eq!(key.path().unwrap(), (before.to_owned(), kind));
        }
    }

    #[test]
    fn a_path_that_cannot_be_kept_is_left_alone() {
        let key = TestKey::new("odd");
        let folder = Path::new(FOLDER);
        for odd in [r"C:\a;b", ""] {
            let odd = if odd.is_empty() {
                // A name that isn't text: half of a surrogate pair.
                use std::os::windows::ffi::OsStringExt;
                std::ffi::OsString::from_wide(&[0xd800])
            } else {
                odd.into()
            };
            assert!(set_in(key.name(), Path::new(&odd), true).is_err());
        }
        assert_eq!(key.path().unwrap().0, "", "nothing was written");

        // Not text at all, and text that can't be written back the same.
        for (kind, bytes) in [(REG_BINARY, [1, 2]), (REG_SZ, 0xd800_u16.to_le_bytes())] {
            // SAFETY: the key is open, and the bytes outlive the call.
            unsafe { RegSetValueExW(key.key.0, PATH, None, kind, Some(&bytes)) }
                .ok()
                .unwrap();
            assert!(set_in(key.name(), folder, true).is_err());
            assert!(set_in(key.name(), folder, false).is_err());
        }
        assert!(set_in(w!("Software\\snapter-no-such-key"), folder, true).is_err());
    }

    #[test]
    fn a_development_build_is_not_installed() {
        assert_eq!(installed_folder(), None);
    }
}
