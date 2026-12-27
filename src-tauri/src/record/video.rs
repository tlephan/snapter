//! What is recorded, and what the video of it is like. The same on both systems, and pure.

use super::clock::{Time, SECOND};
use crate::capture::Rect;

/// Pictures per second. Enough for everything on a screen but games.
pub const FPS: i64 = 30;
/// How long one picture shows.
pub const FRAME: Time = SECOND / FPS;
/// From one picture that doesn't build on the ones before it to the next: that is where a player
/// starts when the user jumps.
pub const KEY_FRAMES: i64 = 2 * FPS;
/// Bits for each pixel of each picture. The encoder uses far fewer while little moves.
const BITS_PER_PIXEL: f64 = 0.1;

/// H.264 as every player can show it: at most 4096 × 2304, in either direction.
const MAX_LONG: u32 = 4096;
const MAX_SHORT: u32 = 2304;
/// Hardware encoders refuse less than about 145 × 49.
const MIN_SIDE: i32 = 160;

/// The part of the screens that is recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// In the coordinates of the screens.
    pub rect: Rect,
    /// Its width and height in real pixels, both even: color goes by two of them.
    pub pixels: (u32, u32),
}

impl Area {
    /// What is recorded when the user picks `picked`: the part in `within`, and not too small. A
    /// pixel there is `step` wide (`platform::record::screens_of`).
    pub fn of(picked: Rect, within: Rect, step: i32) -> Option<Self> {
        let r = picked.intersect(&within);
        if r.is_empty() {
            return None;
        }
        // From here on in pixels, counted from the corner of `within`. Makes a side long enough
        // around its middle, without leaving the screens.
        let side = |from: i32, to: i32, all: i32| {
            let (from, to) = (from.div_euclid(step), (to + step - 1).div_euclid(step));
            let all = all / step;
            let new = (to - from).max(MIN_SIDE).min(all) & !1;
            let start = if to - from < new {
                from - (new - (to - from)) / 2
            } else {
                from
            };
            (start.clamp(0, all - new), new)
        };
        let (x, width) = side(r.x - within.x, r.right() - within.x, within.width);
        let (y, height) = side(r.y - within.y, r.bottom() - within.y, within.height);
        let rect = Rect::new(
            within.x + x * step,
            within.y + y * step,
            width * step,
            height * step,
        );
        (!rect.is_empty()).then_some(Self {
            rect,
            pixels: (width as u32, height as u32),
        })
    }

    /// The size of its video.
    pub fn video(&self) -> (u32, u32) {
        let (width, height) = self.pixels;
        let (long, short) = (width.max(height), width.min(height));
        let scale = f64::min(
            f64::from(MAX_LONG) / f64::from(long),
            f64::from(MAX_SHORT) / f64::from(short),
        );
        if scale >= 1.0 {
            return self.pixels;
        }
        let side = |length: u32| ((f64::from(length) * scale) as u32 & !1).max(2);
        (side(width), side(height))
    }
}

/// Bits per second for a video of this size.
pub fn bitrate((width, height): (u32, u32)) -> u32 {
    let bits = f64::from(width) * f64::from(height) * FPS as f64 * BITS_PER_PIXEL;
    bits.clamp(1_500_000.0, 40_000_000.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_becomes_one_that_can_be_recorded() {
        let everything = Rect::new(-1000, 0, 3000, 1001);
        let area = |x, y, w, h| {
            let area = Area::of(Rect::new(x, y, w, h), everything, 1)?;
            let (width, height) = (area.rect.width as u32, area.rect.height as u32);
            assert_eq!(area.pixels, (width, height));
            Some(area.rect)
        };
        assert_eq!(area(10, 20, 400, 300), Some(Rect::new(10, 20, 400, 300)));
        assert_eq!(area(10, 20, 401, 303), Some(Rect::new(10, 20, 400, 302)));
        // A click on a button is a small window: it gets some room around it.
        assert_eq!(area(500, 500, 20, 10), Some(Rect::new(430, 425, 160, 160)));
        assert_eq!(
            area(-1000, 995, 9, 6),
            Some(Rect::new(-1000, 841, 160, 160))
        );
        // Partly off the screens, or not on them at all.
        assert_eq!(
            area(1800, 0, 900, 1001),
            Some(Rect::new(1800, 0, 200, 1000))
        );
        assert_eq!(area(2000, 0, 900, 900), None);
        let tiny = Rect::new(0, 0, 101, 1);
        assert_eq!(Area::of(tiny, tiny, 1), None);
    }

    #[test]
    fn an_area_has_whole_pixels_of_its_screen() {
        // A plain screen beside a Retina one: each of its pixels is two wide.
        let screen = Rect::new(3000, 10, 2000, 1000);
        let area = |x, y, w, h| {
            let area = Area::of(Rect::new(x, y, w, h), screen, 2).unwrap();
            (area.rect, area.pixels)
        };
        assert_eq!(
            area(3100, 110, 400, 400),
            (Rect::new(3100, 110, 400, 400), (200, 200))
        );
        // One that is touched is taken as a whole, and then their number has to be even.
        assert_eq!(
            area(3101, 111, 400, 401),
            (Rect::new(3100, 110, 400, 400), (200, 200))
        );
        assert_eq!(
            area(4900, 900, 20, 20),
            (Rect::new(4680, 690, 320, 320), (160, 160))
        );
    }

    #[test]
    fn a_video_is_as_large_as_players_can_show() {
        let video = |width, height| {
            let area = Area {
                rect: Rect::default(),
                pixels: (width, height),
            };
            area.video()
        };
        assert_eq!(video(1920, 1080), (1920, 1080));
        assert_eq!(video(3840, 2160), (3840, 2160));
        assert_eq!(video(2160, 3840), (2160, 3840));
        assert_eq!(video(5120, 1440), (4096, 1152));
        assert_eq!(video(5120, 2880), (4096, 2304));
        assert_eq!(video(1000, 6000), (682, 4096));
        assert_eq!(video(20_000, 4), (4096, 2));
    }

    #[test]
    fn larger_videos_get_more_bits() {
        assert_eq!(bitrate((1920, 1080)), 6_220_800);
        assert_eq!(bitrate((160, 160)), 1_500_000);
        assert!(bitrate((3840, 2160)) < 40_000_000);
    }
}
