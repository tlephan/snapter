//! The pictures of the area. macOS makes them, in the size and the format of the video, whenever
//! something changes on the screen.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2_core_foundation::CGRect;
use objc2_core_graphics::{kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCStreamConfiguration, SCStreamOutputType,
};

use super::super::screen::{filter_for, place_of};
use super::picture::Picture;
use super::stream::{End, Stream};
use super::to_media;
use crate::capture::Rect;
use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;
use crate::record::clock::SECOND;
use crate::record::video::{Area, FPS};

/// How long the first picture may take. It comes right away, also if nothing moves.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long to wait before another try, after the pictures stopped.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// How many pictures there are at most between macOS and the encoder. It is the most that macOS
/// allows. Without a free one, it leaves pictures out.
const QUEUE: isize = 8;

/// The part of a screen that is recorded, as it looked at the last [`refresh`](Self::refresh).
pub struct Screen {
    area: Rect,
    /// That of the video.
    size: (u32, u32),
    with_pointer: bool,
    picture: Picture,
    /// None: it broke, as when the screen was unplugged.
    source: Option<Source>,
    tried: Instant,
}

struct Source {
    stream: Stream,
    /// The newest one that wasn't taken yet. The ones before it are let go of, also in a pause, or
    /// macOS would have none left to draw on.
    newest: Arc<Mutex<Option<Picture>>>,
}

impl Screen {
    /// `size` is that of the video.
    pub fn new(area: &Area, size: (u32, u32), with_pointer: bool) -> AppResult<Self> {
        let source = Source::open(area.rect, size, with_pointer)?;
        let picture = source.first()?;
        Ok(Self {
            area: area.rect,
            size,
            with_pointer,
            picture,
            source: Some(source),
            tried: Instant::now(),
        })
    }

    /// Returns whether it looks different now.
    pub fn refresh(&mut self) -> bool {
        let Some(source) = &self.source else {
            self.look_again();
            return false;
        };
        let newest = source.take();
        if let Some(End::Broke(_)) = source.stream.end() {
            self.source = None;
            self.tried = Instant::now();
        }
        let is_new = newest.is_some();
        if let Some(picture) = newest {
            self.picture = picture;
        }
        is_new
    }

    /// After the screens changed, say. Until it works, the last picture stays.
    fn look_again(&mut self) {
        if self.tried.elapsed() < LOOK_AGAIN {
            return;
        }
        match Source::open(self.area, self.size, self.with_pointer) {
            Ok(source) => self.source = Some(source),
            Err(err) => log::info!("the screen can't be recorded now: {err}"),
        }
        self.tried = Instant::now();
    }

    /// The picture as it goes into the video.
    pub fn picture(&mut self) -> AppResult<Picture> {
        Ok(self.picture.clone())
    }

    /// The picture as an image.
    pub fn image(&self) -> Pixels {
        self.picture.image()
    }

    /// Whether the user stopped it in the menu bar.
    pub fn is_stopped(&self) -> bool {
        let source = self.source.as_ref();
        source.is_some_and(|source| source.stream.end() == Some(End::ByUser))
    }
}

impl Source {
    fn open(area: Rect, size: (u32, u32), with_pointer: bool) -> AppResult<Self> {
        autoreleasepool(|_| {
            let place = place_of(area)?;
            let filter = filter_for(&place)?;
            let config = config(place.part, size, with_pointer);
            let newest = Arc::new(Mutex::new(None));
            let slot = Arc::clone(&newest);
            let stream = Stream::open(
                &filter,
                &config,
                SCStreamOutputType::Screen,
                move |sample| {
                    if let Some(picture) = picture_in(sample) {
                        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(picture);
                    }
                },
            )?;
            Ok(Self { stream, newest })
        })
    }

    fn take(&self) -> Option<Picture> {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        newest.take()
    }

    fn first(&self) -> AppResult<Picture> {
        let started = Instant::now();
        loop {
            if let Some(picture) = self.take() {
                return Ok(picture);
            }
            if started.elapsed() > PATIENCE || self.stream.end().is_some() {
                return Err(AppError::Unavailable(
                    "The screen could not be recorded (macOS sent no picture).".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// None: macOS only says that nothing changed.
fn picture_in(sample: &CMSampleBuffer) -> Option<Picture> {
    // SAFETY: a plain call.
    unsafe { sample.image_buffer() }.map(Picture::from)
}

fn config(
    part: CGRect,
    (width, height): (u32, u32),
    with_pointer: bool,
) -> Retained<SCStreamConfiguration> {
    // SAFETY: plain calls, and names of constants, which are always there.
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setSourceRect(part);
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        // Its sides are even, so they can be a little off.
        config.setScalesToFit(true);
        config.setPreservesAspectRatio(false);
        config.setCaptureResolution(SCCaptureResolutionType::Best);
        // The same as on Windows (`record/nv12.rs`).
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        config.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        config.setColorSpaceName(kCGColorSpaceSRGB);
        // Twice as often as they are taken, so none is much older than it seems.
        config.setMinimumFrameInterval(to_media(SECOND / (2 * FPS), 90_000));
        config.setQueueDepth(QUEUE);
        config.setShowsCursor(with_pointer);
        config
    }
}
