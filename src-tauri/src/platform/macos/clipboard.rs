//! Puts an image on the clipboard as PNG, which macOS turns into other formats for programs that
//! ask for one. A recording goes there as a file, like one copied in the Finder.

use std::path::Path;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
};
use objc2_foundation::{NSData, NSString, NSURL};

use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;

/// `png` is the image, encoded.
pub fn copy_image(_image: &Pixels, png: &[u8]) -> AppResult<()> {
    let data = NSData::with_bytes(png);
    // SAFETY: the name of a type, which is always there.
    let kind = unsafe { NSPasteboardTypePNG };
    check(emptied().setData_forType(Some(&data), kind))
}

/// Copies a file: pasting it in a folder, a mail or a chat makes a copy of it there.
pub fn copy_file(path: &Path) -> AppResult<()> {
    let path = std::path::absolute(path)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let Some(address) = url.absoluteString() else {
        return check(false);
    };
    // SAFETY: as above.
    let kind = unsafe { NSPasteboardTypeFileURL };
    check(emptied().setString_forType(&address, kind))
}

/// A number that is another one after each change of the clipboard, by any program.
pub fn change_count() -> i64 {
    NSPasteboard::generalPasteboard().changeCount() as i64
}

/// The clipboard, ready for something new. macOS can hand what is copied to the user's other
/// devices (Handoff). Captures are copied by themselves and stay here, so this is only for this Mac.
fn emptied() -> Retained<NSPasteboard> {
    let clipboard = NSPasteboard::generalPasteboard();
    clipboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    clipboard
}

fn check(done: bool) -> AppResult<()> {
    done.then_some(())
        .ok_or_else(|| AppError::Unavailable("The clipboard could not be changed.".into()))
}
