//! A picture of the screens, and what was on them: the monitors and the open windows.
//!
//! macOS places screens and windows in points, and each screen has its own number of pixels for one:
//! 2 on a Retina display, 1 on most others. So there are no coordinates in real pixels that fit all
//! screens. A [`Rect`] here is in the pixels of the sharpest screen that is on, and so a point is
//! [`Snapshot::unit`] of them wide everywhere. With one screen, or with several of the same kind,
//! these are the real pixels. A pixel of a less sharp screen is [`Display::step`] of them wide, and
//! what is cut out of only that screen has its real pixels again.

use std::ptr::NonNull;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer,
    kCGWindowName, kCGWindowOwnerName, CGBitmapContextCreate, CGColorSpace, CGContext,
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGEvent,
    CGGetActiveDisplayList, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGInterpolationQuality, CGMainDisplayID, CGPreflightScreenCaptureAccess,
    CGRectMakeWithDictionaryRepresentation, CGRequestScreenCaptureAccess, CGWindowID,
    CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCWindow,
};

use crate::capture::{Monitor, Point, Rect, WindowInfo};
use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;

/// `BGRA`, which is what screens are made of.
const PIXEL_FORMAT: u32 = u32::from_be_bytes(*b"BGRA");
/// How long macOS may take for a picture. It usually needs a tenth of a second.
const PATIENCE: Duration = Duration::from_secs(5);

/// A screen that is on.
#[derive(Debug, Clone, Copy)]
struct Screen {
    id: CGDirectDisplayID,
    /// From the top left corner of the primary screen.
    points: CGRect,
    /// Pixels in a point.
    scale: i32,
}

fn screens() -> Vec<Screen> {
    let mut ids: [CGDirectDisplayID; 32] = [0; 32];
    let mut count = 0;
    // SAFETY: the list has room for as many as it is said to, and both outlive the call.
    let result =
        unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &raw mut count) };
    if result != CGError::Success {
        return Vec::new();
    }
    let ids = ids.into_iter().take(count as usize);
    ids.map(|id| {
        let mode = CGDisplayCopyDisplayMode(id);
        Screen {
            id,
            points: CGDisplayBounds(id),
            scale: scale_of(
                CGDisplayMode::pixel_width(mode.as_deref()),
                CGDisplayMode::width(mode.as_deref()),
            ),
        }
    })
    .collect()
}

fn scale_of(pixels: usize, points: usize) -> i32 {
    if points == 0 {
        return 1; // it was just unplugged
    }
    ((pixels as f64 / points as f64).round() as i32).max(1)
}

/// How wide a point is in the coordinates used here.
fn unit_of(screens: &[Screen]) -> i32 {
    screens.iter().map(|s| s.scale).max().unwrap_or(1)
}

/// The pixels that have a part of `r` in them.
fn to_units(r: CGRect, unit: i32) -> Rect {
    let unit = f64::from(unit);
    let (x, y) = (r.origin.x * unit, r.origin.y * unit);
    let (right, bottom) = (x + r.size.width * unit, y + r.size.height * unit);
    let (x, y) = (x.floor() as i32, y.floor() as i32);
    Rect::new(x, y, right.ceil() as i32 - x, bottom.ceil() as i32 - y)
}

pub fn to_point(p: CGPoint, unit: i32) -> Point {
    let unit = f64::from(unit);
    Point {
        x: (p.x * unit).floor() as i32,
        y: (p.y * unit).floor() as i32,
    }
}

/// Where a window goes that is to cover `r`. AppKit measures in points, from the bottom of the
/// primary screen.
pub fn to_frame(r: Rect, unit: i32) -> CGRect {
    let points = |units: i32| f64::from(units) / f64::from(unit);
    let primary = CGDisplayBounds(CGMainDisplayID()).size.height;
    CGRect::new(
        CGPoint::new(points(r.x), primary - points(r.bottom())),
        CGSize::new(points(r.width), points(r.height)),
    )
}

/// The way back.
pub fn from_frame(mut frame: CGRect, unit: i32) -> Rect {
    let primary = CGDisplayBounds(CGMainDisplayID()).size.height;
    frame.origin.y = primary - frame.origin.y - frame.size.height;
    to_units(frame, unit)
}

/// The screens, and how wide a point is.
pub fn monitors() -> (Vec<Monitor>, i32) {
    let screens = screens();
    (monitors_of(&screens), unit_of(&screens))
}

fn monitors_of(screens: &[Screen]) -> Vec<Monitor> {
    let unit = unit_of(screens);
    let monitor = |s: &Screen| Monitor {
        rect: to_units(s.points, unit),
        // The same everywhere: sizes on the overlay are in points, and those are.
        scale: f64::from(unit),
    };
    screens.iter().map(monitor).collect()
}

fn around(monitors: &[Monitor]) -> Rect {
    let rects = monitors.iter().map(|m| m.rect);
    rects.fold(Rect::default(), |all, r| all.union(&r))
}

/// The rectangle around all screens.
pub fn all_screens() -> Rect {
    around(&monitors_of(&screens()))
}

/// The screen the pointer is on.
pub fn screen_under_pointer() -> Rect {
    let screens = screens();
    let monitors = monitors_of(&screens);
    let at = pointer(unit_of(&screens));
    let mut rects = monitors.iter().map(|m| m.rect);
    rects
        .find(|r| r.contains(at))
        .unwrap_or_else(|| around(&monitors))
}

fn pointer(unit: i32) -> Point {
    let now = CGEvent::new(None);
    to_point(CGEvent::location(now.as_deref()), unit)
}

/// Where the recording of a place can be, and how wide a pixel is there: on the screens that it is
/// on. If they are of different kinds, the pixels are those of the sharpest, as in a capture.
pub fn screens_of(picked: Rect) -> (Rect, i32) {
    around_picked(&screens(), picked)
}

fn around_picked(screens: &[Screen], picked: Rect) -> (Rect, i32) {
    let unit = unit_of(screens);
    let on = |s: &&Screen| !to_units(s.points, unit).intersect(&picked).is_empty();
    let on: Vec<&Screen> = screens.iter().filter(on).collect();
    let around = on.iter().fold(Rect::default(), |all, s| {
        all.union(&to_units(s.points, unit))
    });
    let step = on.iter().map(|s| (unit / s.scale).max(1)).min();
    (around, step.unwrap_or(1))
}

/// A part of a screen.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    screen: CGDirectDisplayID,
    /// In points, from the top left corner of the screen.
    pub part: CGRect,
    /// The same in the coordinates of all screens.
    pub rect: Rect,
}

/// The parts that `area` has on each screen: macOS hands over the pictures of one at a time.
pub fn places_of(area: Rect) -> AppResult<Vec<Place>> {
    let places = parts_of(&screens(), area);
    if places.is_empty() {
        return Err(no_screen());
    }
    Ok(places)
}

fn parts_of(screens: &[Screen], area: Rect) -> Vec<Place> {
    let unit = unit_of(screens);
    let mut places: Vec<Place> = Vec::new();
    for screen in screens {
        let rect = to_units(screen.points, unit).intersect(&area);
        // Two screens can show the same.
        if !rect.is_empty() && places.iter().all(|other| other.rect != rect) {
            places.push(part_of(screen, unit, rect));
        }
    }
    places
}

/// `area` is on this screen.
fn part_of(screen: &Screen, unit: i32, area: Rect) -> Place {
    let points = |units: i32| f64::from(units) / f64::from(unit);
    let corner = screen.points.origin;
    Place {
        screen: screen.id,
        rect: area,
        part: CGRect::new(
            CGPoint::new(points(area.x) - corner.x, points(area.y) - corner.y),
            CGSize::new(points(area.width), points(area.height)),
        ),
    }
}

fn no_screen() -> AppError {
    AppError::Unavailable("There is no screen to capture.".into())
}

/// Whether macOS lets us see the screens. The first time, the user has to allow it: macOS asks
/// them, and the app has to start again after that.
pub fn check_allowed() -> AppResult<()> {
    if CGPreflightScreenCaptureAccess() {
        return Ok(());
    }
    CGRequestScreenCaptureAccess();
    Err(AppError::ScreenNotAllowed)
}

/// Windows of ours that belong in no picture: those around a recording.
static LEFT_OUT: Mutex<Vec<CGWindowID>> = Mutex::new(Vec::new());

/// Leaves these windows out of all pictures from now on, instead of those before.
pub fn leave_out(windows: Vec<CGWindowID>) {
    *LEFT_OUT.lock().unwrap_or_else(PoisonError::into_inner) = windows;
}

/// Those that are to be left out, and whether they all are in `content`.
fn left_out(content: &SCShareableContent) -> (Retained<NSArray<SCWindow>>, bool) {
    let wanted = LEFT_OUT.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: plain calls.
    let known = unsafe { content.windows() }.into_iter();
    let found: Vec<Retained<SCWindow>> = known
        .filter(|window| wanted.contains(&unsafe { window.windowID() }))
        .collect();
    let all = found.len() == wanted.len();
    (NSArray::from_retained_slice(&found), all)
}

/// What a stream is to show: a whole screen, without our own windows around a recording.
pub fn filter_for(place: &Place) -> AppResult<Retained<SCContentFilter>> {
    let mut tries = 5;
    loop {
        let content = shareable_content(false)?;
        let display = find(&content, place.screen)?;
        let (windows, all) = left_out(&content);
        tries -= 1;
        if all || tries == 0 {
            if !all {
                log::warn!("the recording bar may be in the video");
            }
            return Ok(filter(&display, &windows));
        }
        // They were just opened. macOS lists them a moment later.
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn find(content: &SCShareableContent, screen: CGDirectDisplayID) -> AppResult<Retained<SCDisplay>> {
    // SAFETY: plain calls.
    let mut displays = unsafe { content.displays() }.into_iter();
    displays
        .find(|d| unsafe { d.displayID() } == screen)
        .ok_or_else(|| AppError::Unavailable("The screens just changed. Try again.".into()))
}

fn filter(display: &SCDisplay, without: &NSArray<SCWindow>) -> Retained<SCContentFilter> {
    // SAFETY: a filter's own initializer.
    unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            without,
        )
    }
}

/// The screens at one moment.
pub struct Snapshot {
    /// What was asked for. The pictures in `displays` can have more.
    pub bounds: Rect,
    pub monitors: Vec<Monitor>,
    /// Topmost first.
    pub windows: Vec<WindowInfo>,
    pub pointer: Point,
    /// How wide a point is.
    pub unit: i32,
    pub displays: Vec<Display>,
}

/// The picture of one screen.
pub struct Display {
    pub rect: Rect,
    /// How wide one of its pixels is.
    pub step: i32,
    pub image: CFRetained<CGImage>,
}

impl Snapshot {
    /// Takes a picture of the screens that `bounds` is on, if macOS lets us (`check_allowed`).
    pub fn take(bounds: Rect, include_pointer: bool) -> AppResult<Arc<Self>> {
        check_allowed()?;
        let screens = screens();
        let unit = unit_of(&screens);
        let wanted: Vec<Screen> = screens
            .iter()
            .filter(|s| !to_units(s.points, unit).intersect(&bounds).is_empty())
            .copied()
            .collect();
        if wanted.is_empty() {
            return Err(no_screen());
        }
        // Before the pictures: a menu may close while they are taken.
        let windows = windows(bounds, unit);
        let pointer = pointer(unit);
        let images = pictures(&wanted, include_pointer)?;
        let displays = wanted.iter().zip(images).map(|(screen, image)| Display {
            rect: to_units(screen.points, unit),
            step: (unit / screen.scale).max(1),
            image,
        });
        Ok(Arc::new(Self {
            bounds,
            monitors: monitors_of(&screens),
            windows,
            pointer,
            unit,
            displays: displays.collect(),
        }))
    }

    /// The pixels in `rect`, as a rectangle of real ones, and how wide each is. Across screens of
    /// different kinds, they are those of the sharpest. None: it is on no screen.
    fn grid(&self, rect: Rect) -> Option<(Rect, i32)> {
        let area = rect.intersect(&self.bounds);
        let on = self
            .displays
            .iter()
            .filter(|d| !d.rect.intersect(&area).is_empty());
        let step = on.map(|d| d.step).min()?;
        let (x, y) = (area.x.div_euclid(step), area.y.div_euclid(step));
        let end = |edge: i32| (edge + step - 1).div_euclid(step);
        let (right, bottom) = (end(area.right()), end(area.bottom()));
        Some((Rect::new(x, y, right - x, bottom - y), step))
    }

    /// The size that a picture of `rect` has.
    pub fn size_of(&self, rect: Rect) -> (i32, i32) {
        self.grid(rect)
            .map_or((rect.width, rect.height), |(r, _)| (r.width, r.height))
    }

    /// The part of the picture in `rect`, or None if it is on no screen.
    pub fn cut(&self, rect: Rect) -> Option<Pixels> {
        let (area, step) = self.grid(rect)?;
        let (width, height) = (area.width as usize, area.height as usize);
        let mut data = vec![0u8; width * height * 4];
        // SAFETY: the name of a color space, which is always there.
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
        let format = CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0;
        // SAFETY: `data` has `height` rows of `width` pixels with 4 bytes each, and is neither moved
        // nor used until the context is gone.
        let context = unsafe {
            CGBitmapContextCreate(
                data.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                format,
            )?
        };
        CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::None);
        for display in &self.displays {
            let r = display.rect;
            // Measured from the bottom, as CoreGraphics does.
            let origin = CGPoint::new(
                f64::from(r.x / step - area.x),
                f64::from(area.bottom() - r.bottom() / step),
            );
            let size = CGSize::new(f64::from(r.width / step), f64::from(r.height / step));
            let place = CGRect::new(origin, size);
            CGContext::draw_image(Some(&context), place, Some(&display.image));
        }
        drop(context);
        for pixel in data.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Pixels::new(width as u32, height as u32, data).ok()
    }

    /// The screen that this place is on.
    pub fn display_at(&self, at: Point) -> Option<&Display> {
        self.displays.iter().find(|d| d.rect.contains(at))
    }
}

/// Pictures of `screens`, taken at the same time.
fn pictures(screens: &[Screen], include_pointer: bool) -> AppResult<Vec<CFRetained<CGImage>>> {
    let content = shareable_content(true)?;
    let (ours, _) = left_out(&content);
    let mut coming = Vec::new();
    for screen in screens {
        let filter = filter(&*find(&content, screen.id)?, &ours);
        let pixels = |points: f64| points as usize * screen.scale as usize;
        let (sender, picture) = mpsc::channel();
        // SAFETY: plain calls. The objects outlive them, and what the handler gets is retained
        // before it returns.
        let handler = RcBlock::new(move |image: *mut CGImage, err: *mut NSError| {
            let image = NonNull::new(image).map(|image| unsafe { CFRetained::retain(image) });
            let _ = sender.send(image.ok_or_else(|| unsafe { reason(err) }));
        });
        unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(pixels(screen.points.size.width));
            config.setHeight(pixels(screen.points.size.height));
            config.setCaptureResolution(SCCaptureResolutionType::Best);
            config.setPixelFormat(PIXEL_FORMAT);
            // What a PNG without a note about its colors is taken for.
            config.setColorSpaceName(kCGColorSpaceSRGB);
            config.setShowsCursor(include_pointer);
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&handler),
            );
        }
        coming.push(picture);
    }
    coming.iter().map(wait_for).collect()
}

/// The screens and windows as ScreenCaptureKit knows them. `on_screen`: without the windows that
/// can't be seen now.
fn shareable_content(on_screen: bool) -> AppResult<Retained<SCShareableContent>> {
    let (sender, content) = mpsc::channel();
    let handler = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        // SAFETY: valid or null while the handler runs. It never changes, so another thread can
        // have it.
        let content = unsafe { Retained::retain(content) };
        let _ = sender.send(content.ok_or_else(|| unsafe { reason(err) }));
    });
    // SAFETY: a plain call; the system keeps the handler as long as it needs it.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, on_screen, &handler,
        );
    }
    wait_for(&content)
}

pub fn wait_for<T>(answer: &Receiver<Result<T, String>>) -> AppResult<T> {
    let why = match answer.recv_timeout(PATIENCE) {
        Ok(Ok(answer)) => return Ok(answer),
        Ok(Err(why)) => why,
        Err(_) => "macOS took too long".into(),
    };
    Err(AppError::Unavailable(format!(
        "The screen could not be captured ({why})."
    )))
}

/// # Safety
/// `err` must be null or an error.
pub unsafe fn reason(err: *mut NSError) -> String {
    // SAFETY: as the caller promises.
    unsafe { err.as_ref() }.map_or_else(
        || "macOS gave no reason".into(),
        |err| err.localizedDescription().to_string(),
    )
}

type Description = CFDictionary<CFString, CFType>;

/// The windows someone would point at, topmost first.
fn windows(bounds: Rect, unit: i32) -> Vec<WindowInfo> {
    let which = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(list) = CGWindowListCopyWindowInfo(which, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: that is what this list is documented to have in it.
    let list: CFRetained<CFArray<Description>> = unsafe { CFRetained::cast_unchecked(list) };
    let described = list.iter().filter_map(|window| describe(&window, unit));
    described
        .filter(|w| !w.rect.intersect(&bounds).is_empty())
        .collect()
}

fn describe(window: &Description, unit: i32) -> Option<WindowInfo> {
    let number = |key: &CFString| window.get(key)?.downcast::<CFNumber>().ok()?.as_f64();
    let text = |key: &CFString| {
        let text = window.get(key)?.downcast::<CFString>().ok()?.to_string();
        Some(text).filter(|text| !text.is_empty())
    };
    // SAFETY: names of what is in the description, which are always there. The rectangle is a
    // local, and the dictionary is one that was made of a rectangle.
    unsafe {
        if !can_be_picked(number(kCGWindowLayer)?, number(kCGWindowAlpha)?) {
            return None;
        }
        let place = window.get(kCGWindowBounds)?;
        let place = place.downcast_ref::<CFDictionary>()?;
        let mut rect = CGRect::default();
        if !CGRectMakeWithDictionaryRepresentation(Some(place), &raw mut rect) {
            return None;
        }
        let rect = to_units(rect, unit);
        (!rect.is_empty()).then(|| WindowInfo {
            rect,
            // Many windows have no title. The name of their program says as much.
            title: text(kCGWindowName)
                .or_else(|| text(kCGWindowOwnerName))
                .unwrap_or_default(),
        })
    }
}

/// Whether a window of this layer is one that someone would point at: those of programs, with their
/// panels and dialogs, and open menus. The Dock's (20) covers the whole screen although little of it
/// is seen, and the menu bar (24) with its icons (25) belongs to the screen.
fn can_be_picked(layer: f64, alpha: f64) -> bool {
    const MENU: f64 = 101.0;
    alpha > 0.0 && ((0.0..20.0).contains(&layer) || layer == MENU)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use objc2_core_graphics::CGBitmapContextCreateImage;

    /// A picture of this size. Red is the column, green the row.
    pub fn image(width: usize, height: usize) -> CFRetained<CGImage> {
        let mut data: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 7, 255]))
            .collect();
        let format = CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0;
        // SAFETY: as in `cut`; the image is a copy.
        unsafe {
            let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB)).unwrap();
            let context = CGBitmapContextCreate(
                data.as_mut_ptr().cast(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                format,
            );
            CGBitmapContextCreateImage(context.as_deref()).unwrap()
        }
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    /// A Retina display of 40 × 30 points, and a plain one of 50 × 20 on its right.
    fn two_screens() -> [Screen; 2] {
        [
            Screen {
                id: 1,
                points: rect(0.0, 0.0, 40.0, 30.0),
                scale: 2,
            },
            Screen {
                id: 2,
                points: rect(40.0, 5.0, 50.0, 20.0),
                scale: 1,
            },
        ]
    }

    pub fn snapshot() -> Snapshot {
        let screens = two_screens();
        let monitors = monitors_of(&screens);
        Snapshot {
            bounds: around(&monitors),
            windows: Vec::new(),
            pointer: Point { x: 10, y: 10 },
            unit: unit_of(&screens),
            displays: vec![
                Display {
                    rect: monitors[0].rect,
                    step: 1,
                    image: image(80, 60),
                },
                Display {
                    rect: monitors[1].rect,
                    step: 2,
                    image: image(50, 20),
                },
            ],
            monitors,
        }
    }

    #[test]
    fn screens_of_different_kinds_lie_next_to_each_other() {
        let monitors = monitors_of(&two_screens());
        assert_eq!(monitors[0].rect, Rect::new(0, 0, 80, 60));
        assert_eq!(monitors[1].rect, Rect::new(80, 10, 100, 40));
        assert!(monitors.iter().all(|m| m.scale == 2.0));
        assert_eq!(around(&monitors), Rect::new(0, 0, 180, 60));
        // Without a Retina display, a point is a pixel.
        let plain = monitors_of(&two_screens()[1..]);
        assert_eq!(plain[0].rect, Rect::new(40, 5, 50, 20));
        assert_eq!(scale_of(3024, 1512), 2);
        assert_eq!((scale_of(1920, 1920), scale_of(0, 0)), (1, 1));
    }

    #[test]
    fn a_part_of_a_screen_is_measured_from_its_corner() {
        let [sharp, plain] = two_screens();
        let part = |screen: &Screen, area| {
            let place = part_of(screen, 2, area);
            assert_eq!((place.screen, place.rect), (screen.id, area));
            place.part
        };
        assert_eq!(
            part(&sharp, Rect::new(10, 20, 30, 5)),
            rect(5.0, 10.0, 15.0, 2.5)
        );
        assert_eq!(
            part(&plain, Rect::new(84, 12, 40, 20)),
            rect(2.0, 1.0, 20.0, 10.0)
        );
    }

    #[test]
    fn an_area_can_be_recorded_on_all_the_screens_it_is_on() {
        let screens = two_screens();
        let (sharp, plain) = (Rect::new(0, 0, 80, 60), Rect::new(80, 10, 100, 40));
        let on = |area| around_picked(&screens, area);
        assert_eq!(on(Rect::new(10, 10, 20, 20)), (sharp, 1));
        assert_eq!(on(Rect::new(90, 20, 20, 20)), (plain, 2));
        let across = Rect::new(70, 0, 30, 60);
        assert_eq!(on(across), (Rect::new(0, 0, 180, 60), 1));
        assert_eq!(on(Rect::new(500, 0, 20, 20)), (Rect::default(), 1));

        let parts = |area| -> Vec<_> {
            let places = parts_of(&screens, area);
            places.iter().map(|p| (p.screen, p.rect)).collect()
        };
        assert_eq!(
            parts(across),
            [
                (1, Rect::new(70, 0, 10, 60)),
                (2, Rect::new(80, 10, 20, 40))
            ]
        );
        assert_eq!(parts(plain), [(2, plain)]);
        assert_eq!(parts(Rect::new(500, 0, 20, 20)), []);
        // A screen that shows the same as another one.
        let mirrored = [
            screens[0],
            Screen {
                id: 7,
                ..screens[0]
            },
        ];
        assert_eq!(parts_of(&mirrored, sharp).len(), 1);
    }

    #[test]
    fn a_window_covers_its_place() {
        let place = Rect::new(-20, 40, 200, 88);
        for unit in [1, 2] {
            let frame = to_frame(place, unit);
            assert_eq!(frame.size.width * f64::from(unit), 200.0);
            assert_eq!(from_frame(frame, unit), place);
        }
        let higher = to_frame(place.offset(0, -10), 1);
        assert!(higher.origin.y > to_frame(place, 1).origin.y, "from below");
    }

    #[test]
    fn places_become_whole_pixels() {
        assert_eq!(
            to_units(rect(-10.5, 3.2, 4.0, 1.0), 2),
            Rect::new(-21, 6, 8, 3)
        );
        let at = |x, y| to_point(CGPoint::new(x, y), 2);
        assert_eq!(at(3.7, -0.2), Point { x: 7, y: -1 });
    }

    /// The column and row that the corners of a cut came from.
    fn corners(cut: &Pixels) -> [(u8, u8); 2] {
        let last = cut.data.len() - 4;
        assert!(cut.data.chunks_exact(4).all(|p| p[3] == 255));
        [
            (cut.data[0], cut.data[1]),
            (cut.data[last], cut.data[last + 1]),
        ]
    }

    #[test]
    fn a_cut_has_the_pixels_of_its_screen() {
        let shot = snapshot();
        let area = Rect::new(3, 5, 10, 20);
        let cut = shot.cut(area).unwrap();
        assert_eq!((cut.width, cut.height), (10, 20));
        assert_eq!(corners(&cut), [(3, 5), (12, 24)]);
        assert_eq!(shot.size_of(area), (10, 20));

        // The other screen has half as many, and one that is touched is taken as a whole.
        let area = Rect::new(83, 12, 10, 21);
        let cut = shot.cut(area).unwrap();
        assert_eq!((cut.width, cut.height), (6, 11));
        assert_eq!(corners(&cut), [(1, 1), (6, 11)]);
        assert_eq!(shot.size_of(area), (6, 11));
        let whole = shot.cut(shot.displays[1].rect).unwrap();
        assert_eq!((whole.width, whole.height), (50, 20));
        assert_eq!(corners(&whole), [(0, 0), (49, 19)]);
    }

    #[test]
    fn a_cut_across_two_screens_has_the_pixels_of_the_sharper_one() {
        let shot = snapshot();
        let cut = shot.cut(Rect::new(78, 10, 6, 4)).unwrap();
        assert_eq!((cut.width, cut.height), (6, 4));
        let row: Vec<u8> = cut.data[..24].chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(row, [78, 79, 0, 0, 1, 1]);
        assert!(shot.cut(Rect::new(500, 0, 5, 5)).is_none());
        assert!(shot.cut(Rect::new(100, 0, 5, 5)).is_none(), "on no screen");
    }

    #[test]
    fn the_dock_and_the_menu_bar_are_not_windows() {
        for (layer, offered) in [
            (0.0, true),
            (3.0, true),
            (8.0, true),
            (101.0, true),
            (20.0, false),
            (24.0, false),
            (25.0, false),
            (-2_147_483_603.0, false),
        ] {
            assert_eq!(can_be_picked(layer, 1.0), offered, "{layer}");
        }
        assert!(!can_be_picked(0.0, 0.0), "it can't be seen");
    }
}
