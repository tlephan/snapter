//! The macOS save panel.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSSavePanel, NSWindow};
use objc2_foundation::{NSArray, NSObjectProtocol, NSString, NSURL};
use objc2_uniform_type_identifiers::{UTType, UTTypeJPEG, UTTypeMPEG4Movie, UTTypePNG};

use crate::error::{AppError, AppResult};
use crate::save_dialog::File;

/// Asks where to save it. None: canceled. Not for the main thread: it only returns when the panel
/// closes, and that thread is the one that shows it.
pub fn ask(
    file: File,
    owner: Option<isize>,
    folder: Option<&Path>,
    name: &str,
) -> AppResult<Option<PathBuf>> {
    let (answer, answered) = mpsc::channel();
    let folder = folder.filter(|f| f.is_dir()).map(Path::to_path_buf);
    let name = name.to_owned();
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            show(mtm, file, owner, folder.as_deref(), &name, answer);
        }
    });
    answered
        .recv()
        .map_err(|_| AppError::Unavailable("The dialog failed to open.".into()))
}

fn show(
    mtm: MainThreadMarker,
    file: File,
    owner: Option<isize>,
    folder: Option<&Path>,
    name: &str,
    answer: Sender<Option<PathBuf>>,
) {
    let panel = NSSavePanel::savePanel(mtm);
    panel.setAllowedContentTypes(&types_of(file));
    // Lets the user choose between them. Before macOS 15, the ending of the name does.
    if panel.respondsToSelector(sel!(setShowsContentTypes:)) {
        panel.setShowsContentTypes(true);
    }
    panel.setExtensionHidden(false);
    panel.setCanCreateDirectories(true);
    panel.setNameFieldStringValue(&NSString::from_str(name));
    if let Some(folder) = folder {
        let folder = NSString::from_str(&folder.to_string_lossy());
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&folder)));
    }
    let shown = panel.clone();
    let done = RcBlock::new(move |response: NSModalResponse| {
        let path = (response == NSModalResponseOK)
            .then(|| shown.URL()?.path())
            .flatten();
        let _ = answer.send(path.map(|path| PathBuf::from(path.to_string())));
    });
    // SAFETY: the app's window, which is never closed, and this is the main thread.
    match owner.and_then(|window| unsafe { (window as *const NSWindow).as_ref() }) {
        Some(window) if window.isVisible() => {
            panel.beginSheetModalForWindow_completionHandler(window, &done);
        }
        _ => panel.beginWithCompletionHandler(&done),
    }
}

/// The first one is what a name without an ending gets.
fn types_of(file: File) -> Retained<NSArray<UTType>> {
    // SAFETY: names of types, which are always there.
    unsafe {
        match file {
            File::Image => NSArray::from_slice(&[UTTypePNG, UTTypeJPEG]),
            File::Video => NSArray::from_slice(&[UTTypeMPEG4Movie]),
        }
    }
}
