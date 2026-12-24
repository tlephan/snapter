//! The Windows "Save as" dialog.

use std::path::{Path, PathBuf};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileSaveDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, FOS_FORCEFILESYSTEM,
    FOS_OVERWRITEPROMPT, SIGDN_FILESYSPATH,
};

use crate::error::{AppError, AppResult};

/// What is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum File {
    Image,
    Video,
}

/// Asks where to save it. None: canceled. It needs a thread of its own, because it uses
/// COM and only returns when the dialog closes.
pub fn ask(
    file: File,
    owner: Option<isize>,
    folder: Option<&Path>,
    name: &str,
) -> AppResult<Option<PathBuf>> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: a thread of our own, so nothing else set up COM on it. The dialog is
                // gone before CoUninitialize.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                    let result = show(file, owner.map(|h| HWND(h as *mut _)), folder, name);
                    CoUninitialize();
                    result
                }
            })
            .join()
            .unwrap_or_else(|_| Err(AppError::Unavailable("The dialog failed to open.".into())))
    })
}

/// # Safety
/// COM must be set up on this thread.
unsafe fn show(
    file: File,
    owner: Option<HWND>,
    folder: Option<&Path>,
    name: &str,
) -> AppResult<Option<PathBuf>> {
    // SAFETY: the strings outlive the calls they are given to, and the path the dialog returns
    // is copied before it is freed.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        match file {
            File::Image => {
                dialog.SetFileTypes(&[
                    COMDLG_FILTERSPEC {
                        pszName: w!("PNG image"),
                        pszSpec: w!("*.png"),
                    },
                    COMDLG_FILTERSPEC {
                        pszName: w!("JPEG image"),
                        pszSpec: w!("*.jpg;*.jpeg"),
                    },
                ])?;
                dialog.SetDefaultExtension(w!("png"))?;
            }
            File::Video => {
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("MP4 video"),
                    pszSpec: w!("*.mp4"),
                }])?;
                dialog.SetDefaultExtension(w!("mp4"))?;
            }
        }
        dialog.SetOptions(dialog.GetOptions()? | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM)?;
        dialog.SetFileName(&HSTRING::from(name))?;
        if let Some(folder) = folder.filter(|f| f.is_dir()) {
            let path = HSTRING::from(folder.as_os_str());
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(path.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&item);
            }
        }
        match dialog.Show(owner) {
            Ok(()) => {}
            Err(err) if err.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(err) => return Err(err.into()),
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        let path =
            result.map_err(|_| AppError::Unavailable("The file name is not valid.".into()))?;
        Ok(Some(PathBuf::from(path)))
    }
}

/// `title` as a file name: without what Windows doesn't allow in one, and not too long.
pub fn file_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(80).collect();
    name.trim_matches(['.', ' ']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::file_name;

    #[test]
    fn titles_become_file_names() {
        assert_eq!(
            file_name("Report: Q4 / draft.docx - Word"),
            "Report Q4 draft.docx - Word"
        );
        assert_eq!(file_name("..\\..\\x"), "x");
        assert_eq!(file_name(" ... "), "");
        assert_eq!(file_name("a\u{0}b\nc"), "a b c");
        assert_eq!(file_name(&"x".repeat(300)).len(), 80);
    }
}
