//! The pictures of the area. macOS makes them, in the size and the format of the video, whenever
//! something changes on the screen. It does that for one screen at a time, so an area across several
//! is put together from the parts on each.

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

use super::super::screen::{filter_for, places_of, Place};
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

/// The area that is recorded, as it looked at the last [`refresh`](Self::refresh).
pub struct Screen {
    area: Rect,
    /// That of the video.
    size: (u32, u32),
    with_pointer: bool,
    picture: Picture,
    /// One for each screen that the area is on. Empty: they broke, as when a screen was unplugged.
    parts: Vec<Part>,
    tried: Instant,
}

impl Screen {
    /// `size` is that of the video.
    pub fn new(area: &Area, size: (u32, u32), with_pointer: bool) -> AppResult<Self> {
        let mut parts = open(&places_of(area.rect)?, area.rect, size, with_pointer)?;
        let picture = first(&mut parts, size)?;
        Ok(Self {
            area: area.rect,
            size,
            with_pointer,
            picture,
            parts,
            tried: Instant::now(),
        })
    }

    /// Returns whether it looks different now.
    pub fn refresh(&mut self) -> bool {
        if self.parts.is_empty() {
            self.look_again();
            return false;
        }
        let picture = newest(&mut self.parts, self.size);
        if self
            .parts
            .iter()
            .any(|part| matches!(part.stream.end(), Some(End::Broke(_))))
        {
            // All of them: the screens may have other places now.
            self.parts.clear();
            self.tried = Instant::now();
        }
        match picture {
            Some(Ok(picture)) => {
                self.picture = picture;
                true
            }
            Some(Err(err)) => {
                log::warn!("a picture is missing: {err}");
                false
            }
            None => false,
        }
    }

    /// After the screens changed, say. Until it works, the last picture stays.
    fn look_again(&mut self) {
        if self.tried.elapsed() < LOOK_AGAIN {
            return;
        }
        let places = places_of(self.area);
        match places.and_then(|places| open(&places, self.area, self.size, self.with_pointer)) {
            Ok(parts) => self.parts = parts,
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
        let mut parts = self.parts.iter();
        parts.any(|part| part.stream.end() == Some(End::ByUser))
    }
}

/// What is on one screen.
struct Part {
    stream: Stream,
    /// The newest one that wasn't taken yet. The ones before it are let go of, also in a pause, or
    /// macOS would have none left to draw on.
    newest: Arc<Mutex<Option<Picture>>>,
    /// The one that was taken last.
    picture: Option<Picture>,
    /// Where it is in the video.
    at: (u32, u32),
}

impl Part {
    /// `within` is its place in the video, which it fills.
    fn open(place: &Place, within: Rect, with_pointer: bool) -> AppResult<Self> {
        autoreleasepool(|_| {
            let filter = filter_for(place)?;
            let size = (within.width as u32, within.height as u32);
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
            Ok(Self {
                stream,
                newest,
                picture: None,
                at: (within.x as u32, within.y as u32),
            })
        })
    }

    /// Returns whether there is a new picture.
    fn take(&mut self) -> bool {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        let newest = newest.take();
        let is_new = newest.is_some();
        if is_new {
            self.picture = newest;
        }
        is_new
    }
}

fn open(
    places: &[Place],
    area: Rect,
    size: (u32, u32),
    with_pointer: bool,
) -> AppResult<Vec<Part>> {
    let parts = places
        .iter()
        .map(|place| (place, place_in(area, place.rect, size)));
    parts
        // Too little of a screen to be seen.
        .filter(|(_, within)| !within.is_empty())
        .map(|(place, within)| Part::open(place, within, with_pointer))
        .collect()
}

/// Where `part` of `area` is in the video of it, which has this `size`. Its edges are even, because
/// color goes by two pixels. Parts that lie next to each other still do.
fn place_in(area: Rect, part: Rect, size: (u32, u32)) -> Rect {
    let edge = |from_start: i32, length: i32, size: u32| {
        let at = i64::from(from_start) * i64::from(size) / i64::from(length.max(1));
        ((at + 1) & !1) as i32
    };
    let x = |at: i32| edge(at - area.x, area.width, size.0);
    let y = |at: i32| edge(at - area.y, area.height, size.1);
    let (left, top) = (x(part.x), y(part.y));
    Rect::new(left, top, x(part.right()) - left, y(part.bottom()) - top)
}

/// The picture of all parts, if one of them has a new one. None as well as long as one has none at
/// all.
fn newest(parts: &mut [Part], size: (u32, u32)) -> Option<AppResult<Picture>> {
    let mut is_new = false;
    for part in &mut *parts {
        is_new |= part.take();
    }
    if !is_new {
        return None;
    }
    let pictures = parts
        .iter()
        .map(|part| Some((part.picture.as_ref()?, part.at)));
    let pictures: Vec<_> = pictures.collect::<Option<_>>()?;
    Some(match pictures[..] {
        // Nearly always. It goes to the encoder as it is.
        [(only, _)] if only.size() == size => Ok(only.clone()),
        _ => Picture::put_together(size, &pictures),
    })
}

fn first(parts: &mut [Part], size: (u32, u32)) -> AppResult<Picture> {
    let started = Instant::now();
    loop {
        if let Some(picture) = newest(parts, size) {
            return picture;
        }
        let has_ended = parts.iter().any(|part| part.stream.end().is_some());
        if started.elapsed() > PATIENCE || has_ended {
            return Err(AppError::Unavailable(
                "The screen could not be recorded (macOS sent no picture).".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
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

#[cfg(test)]
mod tests {
    use super::super::tests::can_record;
    use super::*;
    use crate::record::nv12::size_of_picture;

    #[test]
    fn parts_lie_next_to_each_other_in_the_video() {
        // Two screens, the second one lower. The video is made smaller.
        let area = Rect::new(-101, 0, 1000, 600);
        let (left, right) = (Rect::new(-101, 0, 301, 600), Rect::new(200, 55, 699, 545));
        let size = (500, 300);
        let (left, right) = (place_in(area, left, size), place_in(area, right, size));
        assert_eq!(left, Rect::new(0, 0, 150, 300));
        assert_eq!(right, Rect::new(150, 28, 350, 272));
        assert_eq!(place_in(area, area, size), Rect::new(0, 0, 500, 300));
        // A single column of the other screen.
        let sliver = Rect::new(898, 0, 1, 600);
        assert!(place_in(area, sliver, size).is_empty());
        for part in [left, right] {
            let sides = [part.x, part.y, part.width, part.height];
            assert!(sides.iter().all(|side| side % 2 == 0), "{part:?}");
        }
    }

    /// Only one screen is needed for that: its halves count as two. What is on it goes nowhere.
    #[test]
    fn an_area_on_two_screens_is_one_picture() {
        if let Err(err) = can_record() {
            eprintln!("not tested: {err}");
            return;
        }
        let area = Rect::new(0, 0, 320, 200);
        let size = (320, 200);
        let whole = &places_of(area).unwrap()[0];
        let halves = [Rect::new(0, 0, 100, 200), Rect::new(100, 0, 220, 200)].map(|rect| {
            let place = &places_of(rect).unwrap()[0];
            assert_eq!(place.rect, rect);
            *place
        });
        let picture = |places: &[Place]| {
            let mut parts = open(places, area, size, false).unwrap();
            let picture = first(&mut parts, size).unwrap();
            (parts.len(), picture.size(), picture.bytes(size))
        };
        let (one, size_of_one, whole) = picture(&[*whole]);
        let (two, size_of_two, put_together) = picture(&halves);
        assert_eq!((one, two), (1, 2));
        assert_eq!((size_of_one, size_of_two), (size, size));
        assert_eq!(whole.len(), size_of_picture(size.0, size.1));
        // Something may have changed in between, such as a clock, but not most of it.
        let same = whole.iter().zip(&put_together);
        let same = same.filter(|(a, b)| a.abs_diff(**b) <= 4).count();
        assert!(same * 10 > whole.len() * 9, "{same} of {}", whole.len());
    }
}
