//! Moves a folder to the Trash, or leaves it where it is.

use std::path::Path;

use objc2_foundation::{NSFileManager, NSString, NSURL};

use crate::error::{AppError, AppResult};

/// Moves `path` to the Trash. On a drive without one, it stays, and this is an error: macOS never
/// deletes it for good instead.
pub fn recycle(path: &Path) -> AppResult<()> {
    let path = std::path::absolute(path)?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|err| {
            AppError::Unavailable(format!(
                "The capture could not be moved to the Trash ({}).",
                err.localizedDescription()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_there_cannot_be_deleted() {
        let gone = std::env::temp_dir().join("snapter-no-such-folder");
        assert!(recycle(&gone).is_err());
    }

    /// Run this by hand after a change here: `cargo test -- --ignored recycle`.
    #[test]
    #[ignore = "leaves a small folder in the Trash"]
    fn a_folder_goes_to_the_trash() {
        let folder = std::env::temp_dir().join(format!("snapter-recycle-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("image.png"), b"x").unwrap();
        recycle(&folder).unwrap();
        assert!(!folder.exists());
    }
}
