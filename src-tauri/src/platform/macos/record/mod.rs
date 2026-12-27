//! What a recording needs from macOS. `crate::record` uses what is in here, and `platform/windows/`
//! has the same.
//!
//! - `bar`     the windows around a recording: AppKit
//! - `stream`  pictures and sound as they come: ScreenCaptureKit
//! - `frames`  the pictures of the screen, and `picture` one of them
//! - `sound`   what the computer plays, and the microphone: AVFoundation
//! - `media`   MP4 files: AVFoundation

mod bar;
mod frames;
mod media;
mod picture;
mod sound;
mod stream;

use std::path::Path;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_core_media::{CMClock, CMTime, CMTimeFlags};
use objc2_foundation::{
    NSActivityOptions, NSError, NSFileManager, NSFileSystemFreeSize, NSNumber, NSProcessInfo,
    NSString,
};

use crate::error::{AppError, AppResult};
use crate::record::clock::{Time, SECOND};

pub use super::screen::{check_allowed as check, screen_of};
pub use bar::run as show_bar;
pub use frames::Screen;
pub use media::{Reader, Sample, Track, Writer};
pub use picture::Picture;
pub use sound::Device;

/// Now, on the clock that macOS also stamps pictures and sound with. It stands still while the
/// computer sleeps.
pub fn now() -> Time {
    // SAFETY: plain calls. This clock is always there.
    from_media(unsafe { CMClock::host_time_clock().time() })
}

/// A time of macOS, which counts in fractions of a second, in ours.
fn from_media(time: CMTime) -> Time {
    let CMTime {
        value, timescale, ..
    } = time;
    rescale(value, i64::from(timescale), SECOND)
}

/// `scale` is how many parts a second has.
fn to_media(time: Time, scale: i32) -> CMTime {
    CMTime {
        value: rescale(time, SECOND, i64::from(scale)),
        timescale: scale,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// `value` parts of a second that has `from` of them, if it had `to`. Rounded, so it comes back as
/// it was.
fn rescale(value: i64, from: i64, to: i64) -> i64 {
    let from = i128::from(from.max(1));
    ((i128::from(value) * i128::from(to) * 2 + from).div_euclid(from * 2)) as i64
}

/// What to tell the user when a call failed.
fn failure(what: &str, err: Option<&NSError>) -> AppError {
    let why = err.map_or_else(
        || "macOS gave no reason".into(),
        |err| err.localizedDescription().to_string(),
    );
    AppError::Unavailable(format!("{what} ({why})."))
}

/// What to tell the user about sound that isn't in the recording.
pub fn why_silent(missing: &[&str]) -> String {
    let names = missing.join(" and ");
    let mut why = format!("macOS didn't let Snapter record {names}, so it is missing.");
    if names.contains("microphone") {
        why += " Allow it in System Settings \u{2192} Privacy & Security \u{2192} Microphone.";
    }
    why
}

/// A thread that records or writes. On macOS, there is nothing to set up for one.
pub struct Thread;

impl Thread {
    pub fn set_up() -> AppResult<Self> {
        Ok(Self)
    }
}

/// Keeps the screen from turning off while nobody touches the computer, and macOS from slowing the
/// app down because its window isn't seen.
pub struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    pub fn keep() -> Self {
        let options = NSActivityOptions::UserInitiated
            | NSActivityOptions::IdleDisplaySleepDisabled
            | NSActivityOptions::LatencyCritical;
        let why = NSString::from_str("Recording the screen");
        let info = NSProcessInfo::processInfo();
        Self(info.beginActivityWithOptions_reason(options, &why))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: it is what `beginActivity` returned, and ends once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// Bytes left on the disk of `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    let folder = NSString::from_str(path.parent()?.to_str()?);
    autoreleasepool(|_| {
        let about = NSFileManager::defaultManager()
            .attributesOfFileSystemForPath_error(&folder)
            .ok()?;
        // SAFETY: the name of an attribute, which is always there.
        let free = about.objectForKey(unsafe { NSFileSystemFreeSize })?;
        Some(free.downcast_ref::<NSNumber>()?.unsignedLongLongValue())
    })
}

/// For the tests in `crate::record`.
#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::error::AppError;
    use objc2_core_graphics::CGPreflightScreenCaptureAccess;

    type Create = fn(&Path, (u32, u32)) -> AppResult<Writer>;

    /// Both ways to write one: as fast as it goes, which is the one an export uses, and while it is
    /// recorded.
    pub const WRITERS: [Create; 2] = [
        |path, size| Writer::create(path, size, true, false),
        |path, size| Writer::create(path, size, true, true),
    ];

    /// The encoders are part of every macOS.
    pub fn can_encode() -> AppResult<()> {
        Ok(())
    }

    /// Without asking the user, unlike `check`.
    pub fn can_record() -> AppResult<()> {
        if CGPreflightScreenCaptureAccess() {
            Ok(())
        } else {
            Err(AppError::ScreenNotAllowed)
        }
    }

    #[test]
    fn times_come_back_as_they_were() {
        for picture in [0, 1, 2, 7, 29, 30, 100_001] {
            let time = picture * SECOND / 30;
            let media = to_media(time, 90_000);
            assert_eq!({ media.value }, picture * 3000);
            assert_eq!(from_media(media), rescale(picture, 30, SECOND));
        }
        // Days after the computer started, in billionths of a second.
        let late = CMTime {
            value: 40 * 86_400 * 1_000_000_000,
            timescale: 1_000_000_000,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        };
        assert_eq!(from_media(late), 40 * 86_400 * SECOND);
        assert_eq!(rescale(-3, 2, 1), -1);
    }

    #[test]
    fn says_where_to_allow_the_microphone() {
        assert!(why_silent(&["the computer's sound", "the microphone"]).contains("Settings"));
        assert!(!why_silent(&["the computer's sound"]).contains("Settings"));
    }

    #[test]
    fn stays_awake_until_it_is_dropped() {
        drop(Awake::keep());
    }
}
