//! What a recording needs from Windows. `crate::record` uses what is in here, and `platform/macos/`
//! has the same.

mod bar;
mod frames;
mod media;
mod sound;

use std::path::Path;

use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

use crate::capture::Rect;
use crate::error::AppResult;
use crate::platform::screen::all_screens;
use crate::record::clock::{Time, SECOND};

pub use bar::run as show_bar;
pub use frames::Screen;
pub use media::{check, Picture, Reader, Sample, Track, Writer};
pub use sound::Device;

/// Now, on the clock that Windows also stamps recorded sound with.
pub fn now() -> Time {
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: both are locals. Neither call can fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(frequency.max(1))) as Time
}

/// Where the recording of a place can be, and how wide a pixel is there: on all screens, whose
/// pixels are what is counted in.
pub fn screens_of(_picked: Rect) -> (Rect, i32) {
    (all_screens(), 1)
}

/// What to tell the user about sound that isn't in the recording.
pub fn why_silent(missing: &[&str]) -> String {
    let missing = missing.join(" and ");
    format!("Windows didn't let Snapter record {missing}, so it is missing.")
}

/// A thread that records, plays or writes: COM is there for as long as this lives.
pub struct Thread;

impl Thread {
    pub fn set_up() -> AppResult<Self> {
        // SAFETY: undone in `drop`. The threads that use this are ours and have no COM yet.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // SAFETY: set up before, on this thread.
        unsafe { CoUninitialize() };
    }
}

/// Keeps the screen from turning off while nobody touches the computer.
pub struct Awake;

impl Awake {
    pub fn keep() -> Self {
        // SAFETY: a plain call, for this thread. Undone in `drop`.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
        };
        Self
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Bytes left on the disk of `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    let folder = HSTRING::from(path.parent()?.as_os_str());
    let mut free = 0;
    // SAFETY: both outlive the call.
    unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

/// For the tests in `crate::record`.
#[cfg(test)]
pub mod tests {
    use super::*;

    pub use media::check as can_encode;
    pub use media::check as can_record;

    type Create = fn(&Path, (u32, u32)) -> AppResult<Writer>;

    /// Which encoder Windows takes depends on the computer, so both have to do it right. The first
    /// one is what `Writer::create` gives.
    pub const WRITERS: [Create; 2] = [
        |path, size| Writer::create(path, size, true),
        |path, size| Writer::start(path, size, true, false),
    ];

    #[test]
    fn says_what_is_missing() {
        assert_eq!(
            why_silent(&["the computer's sound", "the microphone"]),
            "Windows didn't let Snapter record the computer's sound and the microphone, so it is \
             missing."
        );
    }
}
