//! Screen pixels in the form that video encoders take: NV12, brightness for every pixel and color
//! for every four. Also makes the picture smaller, if it is too large for a video.
//!
//! Windows can convert too, but it doesn't say with which formula, and with the wrong one colors
//! look a little off. This is the one for HD video (BT.709, limited range), and the file says so.

use std::thread;

use crate::capture::Rect;

/// H.264 as every player can show it: at most 4096 × 2304, in either direction.
const MAX_LONG: u32 = 4096;
const MAX_SHORT: u32 = 2304;
/// Hardware encoders refuse less than about 145 × 49.
const MIN_SIDE: i32 = 160;
/// With fewer pixels than this, starting threads takes longer than it saves.
const WORTH_THREADS: usize = 400_000;

/// What is recorded when the user picks `picked`: the part on the screens (`everything`), not too
/// small, and with even sides, because color goes by two pixels.
pub fn area_to_record(picked: Rect, everything: Rect) -> Option<Rect> {
    let r = picked.intersect(&everything);
    if r.is_empty() {
        return None;
    }
    // Makes a side long enough around its middle, without leaving the screens.
    let side = |start: i32, length: i32, from: i32, all: i32| {
        let new = length.max(MIN_SIDE).min(all) & !1;
        let start = if length < new {
            start - (new - length) / 2
        } else {
            start
        };
        (start.clamp(from, from + all - new), new)
    };
    let (x, width) = side(r.x, r.width, everything.x, everything.width);
    let (y, height) = side(r.y, r.height, everything.y, everything.height);
    Some(Rect::new(x, y, width, height)).filter(|r| !r.is_empty())
}

/// The size of the video of an area.
pub fn video_size(width: u32, height: u32) -> (u32, u32) {
    let (long, short) = (width.max(height), width.min(height));
    let scale = f64::min(
        f64::from(MAX_LONG) / f64::from(long),
        f64::from(MAX_SHORT) / f64::from(short),
    );
    if scale >= 1.0 {
        return (width, height);
    }
    let side = |length: u32| ((f64::from(length) * scale) as u32 & !1).max(2);
    (side(width), side(height))
}

/// Bytes of an NV12 picture.
pub fn size_of_picture(width: u32, height: u32) -> usize {
    width as usize * height as usize * 3 / 2
}

pub struct Converter {
    from: (usize, usize),
    to: (usize, usize),
    /// The picture made smaller. Empty if it doesn't have to be.
    small: Vec<u32>,
    threads: usize,
}

impl Converter {
    /// `from` is the size of the screen's picture and `to` that of the video, with even sides.
    pub fn new(from: (u32, u32), to: (u32, u32)) -> Self {
        let size = |(w, h): (u32, u32)| (w as usize, h as usize);
        let (from, to) = (size(from), size(to));
        let pixels = from.0 * from.1;
        Self {
            from,
            to,
            small: vec![0; if from == to { 0 } else { to.0 * to.1 }],
            threads: if pixels < WORTH_THREADS {
                1
            } else {
                thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4))
            },
        }
    }

    /// `screen` has pixels as `0x..RRGGBB`, top row first.
    pub fn convert(&mut self, screen: &[u32], nv12: &mut [u8]) {
        let (width, height) = self.to;
        // Rows for each thread, in pairs.
        let rows = height.div_ceil(2).div_ceil(self.threads) * 2;
        if !self.small.is_empty() {
            let (from, to) = (self.from, self.to);
            thread::scope(|scope| {
                for (part, out) in self.small.chunks_mut(rows * width).enumerate() {
                    scope.spawn(move || shrink(screen, from, out, to, part * rows));
                }
            });
        }
        let picture = if self.small.is_empty() {
            screen
        } else {
            &self.small
        };
        let (light, color) = nv12.split_at_mut(width * height);
        let parts = picture
            .chunks(rows * width)
            .zip(light.chunks_mut(rows * width))
            .zip(color.chunks_mut(rows / 2 * width));
        if self.threads == 1 {
            return parts.for_each(|((p, l), c)| convert_rows(p, width, l, c));
        }
        thread::scope(|scope| {
            for ((picture, light), color) in parts {
                scope.spawn(move || convert_rows(picture, width, light, color));
            }
        });
    }
}

fn red(p: u32) -> i32 {
    (p >> 16 & 0xff) as i32
}
fn green(p: u32) -> i32 {
    (p >> 8 & 0xff) as i32
}
fn blue(p: u32) -> i32 {
    (p & 0xff) as i32
}

/// Fractions of 65536. Each row for color adds up to 0, so that gray has none.
fn convert_rows(picture: &[u32], width: usize, light: &mut [u8], color: &mut [u8]) {
    for (y, p) in light.iter_mut().zip(picture) {
        let sum = 11_966 * red(*p) + 40_254 * green(*p) + 4_064 * blue(*p);
        *y = ((sum + 0x8000) >> 16) as u8 + 16;
    }
    for (rows, out) in picture
        .chunks_exact(2 * width)
        .zip(color.chunks_exact_mut(width))
    {
        let (top, bottom) = rows.split_at(width);
        let pairs = top.chunks_exact(2).zip(bottom.chunks_exact(2));
        for ((t, b), out) in pairs.zip(out.chunks_exact_mut(2)) {
            let sum = |of: fn(u32) -> i32| of(t[0]) + of(t[1]) + of(b[0]) + of(b[1]);
            let (r, g, b) = (sum(red), sum(green), sum(blue));
            // The sum of four, so two bits more to shift away.
            let u = (-6_596 * r - 22_189 * g + 28_785 * b + 0x2_0000) >> 18;
            let v = (28_785 * r - 26_145 * g - 2_640 * b + 0x2_0000) >> 18;
            out[0] = (u + 128) as u8;
            out[1] = (v + 128) as u8;
        }
    }
}

/// Fills `out`, rows of the smaller picture from `first` on, with a mix of the four pixels around
/// each place. That is enough here: a picture is never made much smaller.
fn shrink(
    screen: &[u32],
    (width, height): (usize, usize),
    out: &mut [u32],
    (new_width, new_height): (usize, usize),
    first: usize,
) {
    // Between which two pixels the middle of pixel `i` is, and how close to the second, of 256.
    let place = |i: usize, new: usize, old: usize| {
        let at = ((2 * i + 1) * old * 128 / new).saturating_sub(128);
        let low = (at / 256).min(old - 1);
        (low, (low + 1).min(old - 1), (at % 256) as u32)
    };
    let columns: Vec<_> = (0..new_width).map(|x| place(x, new_width, width)).collect();
    // Two colors at a time, with room for the products between them.
    let mix = |a: u32, b: u32, part: u32| {
        let two = |shift: u32| {
            let (a, b) = (a >> shift & 0xff_00ff, b >> shift & 0xff_00ff);
            (a * (256 - part) + b * part) >> 8 & 0xff_00ff
        };
        two(0) | two(8) << 8
    };
    for (row, out) in out.chunks_exact_mut(new_width).enumerate() {
        let (top, bottom, down) = place(first + row, new_height, height);
        let (top, bottom) = (&screen[top * width..], &screen[bottom * width..]);
        for (out, (left, right, across)) in out.iter_mut().zip(&columns) {
            *out = mix(
                mix(top[*left], top[*right], *across),
                mix(bottom[*left], bottom[*right], *across),
                down,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(screen: &[u32], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
        let mut out = vec![0; size_of_picture(to.0, to.1)];
        Converter::new(from, to).convert(screen, &mut out);
        out
    }

    #[test]
    fn colors_are_those_of_hd_video() {
        // The values that BT.709 gives for these colors.
        for (color, expected) in [
            (0x00_0000, [16, 128, 128]),
            (0xff_ffff, [235, 128, 128]),
            (0x80_8080, [126, 128, 128]),
            (0xff_0000, [63, 102, 240]),
            (0x00_ff00, [173, 42, 26]),
            (0x00_00ff, [32, 240, 118]),
            // The byte that has no meaning doesn't change anything.
            (0xff00_0000, [16, 128, 128]),
        ] {
            let out = convert(&[color; 4], (2, 2), (2, 2));
            assert_eq!(out[..4], [expected[0]; 4], "{color:06x}");
            assert_eq!(out[4..], expected[1..], "{color:06x}");
        }
    }

    #[test]
    fn four_pixels_share_their_color() {
        // Red and black next to each other, and a white pair of columns.
        let screen = [
            0xff_0000, 0, 0xff_ffff, 0xff_ffff, 0, 0xff_0000, 0xff_ffff, 0xff_ffff,
        ];
        let out = convert(&screen, (4, 2), (4, 2));
        assert_eq!(out[..8], [63, 16, 235, 235, 16, 63, 235, 235]);
        assert_eq!(out[8..], [115, 184, 128, 128]);
    }

    #[test]
    fn threads_give_the_same_picture_as_one() {
        for (from, to) in [((1000, 602), (1000, 602)), ((1000, 602), (802, 482))] {
            let screen: Vec<u32> = (0u32..from.0 * from.1)
                .map(|i| i.wrapping_mul(2_654_435) >> 3)
                .collect();
            let mut one = vec![0; size_of_picture(to.0, to.1)];
            let mut converter = Converter::new(from, to);
            converter.threads = 1;
            converter.convert(&screen, &mut one);
            for threads in [2, 3, 7] {
                let mut many = vec![0; one.len()];
                converter.threads = threads;
                converter.convert(&screen, &mut many);
                assert!(one == many, "{threads} threads, to {to:?}");
            }
        }
    }

    #[test]
    fn a_smaller_picture_shows_the_same() {
        // Dark on the left, light on the right, and one color stays exactly as it is.
        let screen: Vec<u32> = (0..60 * 40).map(|i| (i % 60) * 4 * 0x01_0101).collect();
        let out = convert(&screen, (60, 40), (40, 20));
        assert!(out[..40].is_sorted() && out[0] < 20 && out[39] > 200);
        assert_eq!(out[..40], out[40 * 19..40 * 20]);
        let out = convert(&[0x12_3456; 60 * 40], (60, 40), (40, 20));
        assert!(out[..800].iter().all(|y| *y == out[0]));
    }

    #[test]
    fn an_area_becomes_one_that_can_be_recorded() {
        let everything = Rect::new(-1000, 0, 3000, 1001);
        let area = |x, y, w, h| area_to_record(Rect::new(x, y, w, h), everything);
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
        assert_eq!(area_to_record(tiny, tiny), None);
    }

    #[test]
    fn a_video_is_as_large_as_players_can_show() {
        assert_eq!(video_size(1920, 1080), (1920, 1080));
        assert_eq!(video_size(3840, 2160), (3840, 2160));
        assert_eq!(video_size(2160, 3840), (2160, 3840));
        assert_eq!(video_size(5120, 1440), (4096, 1152));
        assert_eq!(video_size(5120, 2880), (4096, 2304));
        assert_eq!(video_size(1000, 6000), (682, 4096));
        assert_eq!(video_size(20_000, 4), (4096, 2));
    }
}
