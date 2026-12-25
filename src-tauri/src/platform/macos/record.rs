//! In place of `record/`, which is Windows code: videos can't be recorded on macOS yet. The page
//! hides what starts a recording, so this only answers the command line.

use std::path::PathBuf;

use tauri::{AppHandle, Emitter};

use crate::error::{AppError, AppResult};
use crate::reveal_main_window;

/// Why there is no recording. As in `record/mod.rs`.
const EVENT_FAILED: &str = "recording:failed";
const NOT_YET: &str = "Snapter can't record videos on macOS yet.";

pub fn toggle(app: &AppHandle, _hide_window: bool) {
    reveal_main_window(app);
    let _ = app.emit(EVENT_FAILED, NOT_YET);
}

pub fn end() {}

pub fn finished_file(_app: &AppHandle, _id: &str, _keep: &[(f64, f64)]) -> AppResult<PathBuf> {
    Err(AppError::Unavailable(NOT_YET.into()))
}
