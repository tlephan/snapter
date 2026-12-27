//! What differs between the systems Snapter runs on: one module for each, with the same names in
//! it. The rest of the app calls them as `platform::…` and doesn't ask which one it is.
//!
//! - `screen`       a picture of the screens (`Snapshot`), the monitors and the windows on them
//! - `overlay`      shows that picture and lets the user pick (`select`)
//! - `record`       what a recording needs: the pictures, the sound, the files, and the bar's windows
//! - `clipboard`    puts an image or a file on the clipboard
//! - `recycle`      moves a folder to the Recycle Bin or the Trash, or leaves it
//! - `save_dialog`  asks where to save a file
//! - `shortcuts`    the default shortcuts, and whether the system keeps Print Screen for itself
//! - and a few functions and constants in the module itself
//!
//! Rectangles are in physical pixels, from the top left corner of the primary screen. macOS has no
//! such coordinates when screens have different scaling: see `macos/screen.rs`.
//!
//! macOS gets its features one after the other. What it doesn't have yet is Windows code outside of
//! this module (`agent/`), and `macos/` has something of the same name in its place.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use self::macos::*;
#[cfg(windows)]
pub use self::windows::*;
