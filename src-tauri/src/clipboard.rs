//! Puts an image on the clipboard, in the two formats that between them every program reads:
//! `PNG` (browsers, Office, chat apps) and the classic bitmap `CF_DIB` (everything else).

use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{GlobalFree, HANDLE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_DIB;

use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;

/// `png` is the same image, encoded.
pub fn copy_image(image: &Pixels, png: &[u8]) -> AppResult<()> {
    let dib = image.to_dib();
    let _open = Open::new()?;
    // SAFETY: the clipboard is open, and stays so until `_open` is dropped.
    unsafe {
        EmptyClipboard()?;
        keep_on_this_computer();
        let png_format = RegisterClipboardFormatW(w!("PNG"));
        if png_format != 0 {
            put(png_format, png)?;
        }
        put(CF_DIB.0.into(), &dib)
    }
}

/// Windows can send what is copied to the user's other devices, by way of Microsoft (Settings →
/// System → Clipboard). Captures are copied by themselves and stay here, so this one is marked as
/// not to be sent. The clipboard history (Win+V) is on this computer, and still gets it.
///
/// # Safety
/// The clipboard must be open and emptied by this thread.
unsafe fn keep_on_this_computer() {
    // SAFETY: as the caller promises. The format's data is a 32-bit number: 0 is no.
    let marked = unsafe {
        match RegisterClipboardFormatW(w!("CanUploadToCloudClipboard")) {
            0 => Err(windows::core::Error::from_thread().into()),
            format => put(format, &0u32.to_le_bytes()),
        }
    };
    if let Err(err) = marked {
        log::warn!("could not keep a copy out of the cloud clipboard: {err}");
    }
}

/// The open clipboard. Only one program can have it open, so it is closed when dropped.
struct Open;

impl Open {
    fn new() -> AppResult<Self> {
        // Clipboard managers open it for a moment after each change; wait for them.
        for _ in 0..25 {
            // Without an owner window: one is needed only to hand over data later, and Windows
            // would send it messages, which a window on a busy thread keeps waiting.
            // SAFETY: a plain call; paired with CloseClipboard in `drop`.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Err(AppError::Unavailable(
            "Another app is using the clipboard. Try again.".into(),
        ))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened in `new`, on this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

/// # Safety
/// The clipboard must be open and emptied by this thread.
unsafe fn put(format: u32, data: &[u8]) -> AppResult<()> {
    // SAFETY: the memory is as large as `data`. On success it belongs to the clipboard.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        let to = GlobalLock(memory);
        if to.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(windows::core::Error::from_thread().into());
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), to.cast(), data.len());
        let _ = GlobalUnlock(memory);
        if let Err(err) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(err.into());
        }
    }
    Ok(())
}
