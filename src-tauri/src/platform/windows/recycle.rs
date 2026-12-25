//! Moves a folder to the Recycle Bin, or leaves it where it is.
//!
//! Some drives have no Recycle Bin, such as those on the network, and it can be turned off. Unless
//! told otherwise, Windows then deletes for good without a word.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{implement, Ref, Result, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE,
    FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NO_UI, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};

use crate::error::{AppError, AppResult};

const REFUSED: &str = "Windows can't put this in the Recycle Bin: its drive may have none, or it \
                       is turned off. Nothing was deleted. To delete it for good, use Settings \
                       \u{2192} Open folder.";

/// Moves `path` to the Recycle Bin. If Windows would delete it for good instead, it stays, and this
/// is an error.
pub fn recycle(path: &Path) -> AppResult<()> {
    // Only full paths go to the Recycle Bin.
    let path = std::path::absolute(path)?;
    // Windows' file operations need a thread with a kind of COM that ours don't have.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: a thread of our own, so nothing else set up COM on it. The objects are
                // gone before CoUninitialize.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
                    let result = perform(&path);
                    CoUninitialize();
                    result
                }
            })
            .join()
            .unwrap_or_else(|_| Err(failed("the thread stopped")))
    })
}

fn failed(why: impl std::fmt::Display) -> AppError {
    AppError::Unavailable(format!(
        "The capture could not be moved to the Recycle Bin ({why})."
    ))
}

/// # Safety
/// COM must be set up on this thread, as a single-threaded apartment.
unsafe fn perform(path: &Path) -> AppResult<()> {
    let name = HSTRING::from(path.as_os_str());
    let refused = Arc::new(AtomicBool::new(false));
    let guard: IFileOperationProgressSink = Guard {
        refused: refused.clone(),
    }
    .into();
    // SAFETY: the name outlives the call it is given to, and the objects are used on this thread
    // only.
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(
            FOF_ALLOWUNDO
                | FOF_NO_UI
                | FOFX_ADDUNDORECORD
                | FOFX_EARLYFAILURE
                | FOFX_RECYCLEONDELETE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)?;
        operation.DeleteItem(&item, &guard)?;
        let result = operation.PerformOperations();
        if refused.load(Ordering::SeqCst) {
            return Err(AppError::Unavailable(REFUSED.into()));
        }
        result.map_err(|err| failed(err.message()))?;
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Err(failed("it was canceled"));
        }
    }
    Ok(())
}

/// Whether Windows is about to move something to the Recycle Bin, rather than to delete it.
fn goes_to_the_bin(flags: u32) -> bool {
    flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0
}

/// Windows asks it before it deletes something.
#[implement(IFileOperationProgressSink)]
struct Guard {
    refused: Arc<AtomicBool>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for Guard_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Result<()> {
        if goes_to_the_bin(flags) {
            return Ok(());
        }
        self.refused.store(true, Ordering::SeqCst);
        Err(E_ABORT.into())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        in_the_bin: Ref<IShellItem>,
    ) -> Result<()> {
        if result.is_ok() && in_the_bin.is_none() {
            log::warn!("Windows deleted a capture for good instead of moving it to the bin");
        }
        Ok(())
    }

    // Nothing else happens in a deletion that matters here.
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn nothing_is_deleted_for_good() {
        let refused = Arc::new(AtomicBool::new(false));
        let guard: IFileOperationProgressSink = Guard {
            refused: refused.clone(),
        }
        .into();
        let bin = TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32;
        // SAFETY: calls on an object of ours, which doesn't look at the item.
        unsafe {
            for flags in [bin, bin | 1] {
                assert!(guard.PreDeleteItem(flags, None).is_ok(), "{flags}");
                assert!(!refused.load(Ordering::SeqCst));
            }
            let err = guard.PreDeleteItem(1, None).unwrap_err();
            assert_eq!(err.code(), E_ABORT);
        }
        assert!(refused.load(Ordering::SeqCst));
    }

    #[test]
    fn what_is_not_there_cannot_be_deleted() {
        let gone = std::env::temp_dir().join("snapter-no-such-folder");
        assert!(recycle(&gone).is_err());
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("snapter-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("image.png"), b"x").unwrap();
        folder
    }

    /// Run these two by hand after a change here: `cargo test -- --ignored recycle`.
    #[test]
    #[ignore = "leaves a small folder in the Recycle Bin"]
    fn a_folder_goes_to_the_recycle_bin() {
        let folder = folder("recycle");
        recycle(&folder).unwrap();
        assert!(!folder.exists());
    }

    #[test]
    #[ignore = "needs the network share that Windows has of each drive (C$)"]
    fn a_folder_on_the_network_stays() {
        let folder = folder("network");
        let path = folder.to_str().unwrap().replacen(':', "$", 1);
        let shared = PathBuf::from(format!(r"\\localhost\{path}"));
        assert!(shared.is_dir(), "{}", shared.display());
        let err = recycle(&shared).unwrap_err().to_string();
        assert_eq!(err, REFUSED);
        assert!(folder.join("image.png").exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
