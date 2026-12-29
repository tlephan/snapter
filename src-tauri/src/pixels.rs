//! An image in memory, and the formats it goes to: PNG and JPEG files, the clipboard's bitmap,
//! and small previews. All of it is plain Rust that runs off the UI thread.

use std::io::Cursor;

use crate::error::{AppError, AppResult};

/// Longest side accepted from the UI. More than any set of monitors, and what a canvas can hold.
pub const MAX_SIDE: u32 = 32_767;
/// Most pixels accepted: 16K × 16K, 1 GB of memory.
const MAX_PIXELS: u64 = 268_435_456;

/// Pixels as RGBA, 8 bits each, top row first: what a canvas and PNG use.
#[derive(Debug, Clone, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Whether an image of this size is accepted.
fn fits(width: u32, height: u32) -> bool {
    (1..=MAX_SIDE).contains(&width)
        && (1..=MAX_SIDE).contains(&height)
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

impl Pixels {
    /// Checks that `data` is an image of this size.
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> AppResult<Self> {
        let count = u64::from(width) * u64::from(height);
        if !fits(width, height) || data.len() as u64 != count * 4 {
            return Err(AppError::Decode(format!(
                "{} bytes are not an image of {width} × {height}",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    /// Cuts a rectangle out of a screen image, whose pixels are `0x..RRGGBB` numbers (BGRX in
    /// memory) with `stride` of them per row. The rectangle must be inside the image.
    pub fn from_screen(screen: &[u32], stride: usize, area: (usize, usize, u32, u32)) -> Self {
        let (x, y, width, height) = area;
        let mut data = vec![0u8; width as usize * height as usize * 4];
        for (row, out) in data.chunks_exact_mut(width as usize * 4).enumerate() {
            let start = (y + row) * stride + x;
            let pixels = &screen[start..start + width as usize];
            for (to, from) in out.chunks_exact_mut(4).zip(pixels) {
                // 0x00RRGGBB -> bytes R, G, B, 255
                let opaque = (from << 8) | 0xff;
                to.copy_from_slice(&opaque.to_be_bytes());
            }
        }
        Self {
            width,
            height,
            data,
        }
    }

    /// A block at a time, which is several times faster than stopping at each pixel: this looks
    /// at every pixel of every capture and copy.
    fn is_opaque(&self) -> bool {
        self.data
            .chunks(4096)
            .all(|block| block.chunks_exact(4).fold(255, |all, p| all & p[3]) == 255)
    }

    /// The pixels without their alpha channel, for an image that `is_opaque`.
    fn without_alpha(&self) -> Vec<u8> {
        let mut rgb = vec![0; self.data.len() / 4 * 3];
        for (to, p) in rgb.chunks_exact_mut(3).zip(self.data.chunks_exact(4)) {
            to.copy_from_slice(&p[..3]);
        }
        rgb
    }

    /// The pixels as RGB, with see-through parts on white.
    fn to_rgb(&self) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(self.data.len() / 4 * 3);
        for p in self.data.chunks_exact(4) {
            if p[3] == 255 {
                rgb.extend_from_slice(&p[..3]);
            } else {
                rgb.extend(p[..3].iter().map(|c| on_white(*c, p[3])));
            }
        }
        rgb
    }

    /// PNG with the fast compression setting: a 4K screenshot takes a few dozen milliseconds, and
    /// the file is close in size to one compressed slowly.
    pub fn to_png(&self) -> AppResult<Vec<u8>> {
        let opaque = self.is_opaque();
        let mut out = Vec::with_capacity(self.data.len() / 8);
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        // Without the alpha channel, which would say "opaque" for every pixel.
        encoder.set_color(if opaque {
            png::ColorType::Rgb
        } else {
            png::ColorType::Rgba
        });
        let mut writer = encoder.write_header()?;
        if opaque {
            writer.write_image_data(&self.without_alpha())?;
        } else {
            writer.write_image_data(&self.data)?;
        }
        writer.finish()?;
        Ok(out)
    }

    pub fn from_png(file: &[u8]) -> AppResult<Self> {
        let mut decoder = png::Decoder::new(Cursor::new(file));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info()?;
        // Before there is memory for it: a damaged file can say it is of any size.
        let (width, height) = reader.info().size();
        let size = reader
            .output_buffer_size()
            .filter(|_| fits(width, height))
            .ok_or_else(|| AppError::Decode("it is too large".into()))?;
        let mut raw = vec![0; size];
        let info = reader.next_frame(&mut raw)?;
        raw.truncate(info.buffer_size());
        let data = match info.color_type {
            png::ColorType::Rgba => raw,
            png::ColorType::Rgb => spread(&raw, 3, |p| [p[0], p[1], p[2], 255]),
            png::ColorType::GrayscaleAlpha => spread(&raw, 2, |p| [p[0], p[0], p[0], p[1]]),
            png::ColorType::Grayscale => spread(&raw, 1, |p| [p[0], p[0], p[0], 255]),
            png::ColorType::Indexed => return Err(AppError::Decode("it has a palette".into())),
        };
        Self::new(info.width, info.height, data)
    }

    pub fn to_jpeg(&self, quality: u8) -> AppResult<Vec<u8>> {
        // Both fit: MAX_SIDE is below u16::MAX.
        let (width, height) = (self.width as u16, self.height as u16);
        let mut out = Vec::with_capacity(self.data.len() / 16);
        let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
        // Full color resolution: the usual halving smears the edges of colored text and arrows.
        encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
        encoder.encode(&self.to_rgb(), width, height, jpeg_encoder::ColorType::Rgb)?;
        Ok(out)
    }

    /// The clipboard's `CF_DIB`: a header, then BGRX rows from the bottom up.
    pub fn to_dib(&self) -> Vec<u8> {
        const HEADER: usize = 40;
        let mut header = Vec::with_capacity(HEADER);
        header.extend((HEADER as u32).to_le_bytes());
        header.extend((self.width as i32).to_le_bytes());
        header.extend((self.height as i32).to_le_bytes()); // positive: bottom-up
        header.extend(1u16.to_le_bytes()); // planes
        header.extend(32u16.to_le_bytes()); // bits per pixel
        header.extend(0u32.to_le_bytes()); // BI_RGB
        header.extend((self.data.len() as u32).to_le_bytes());
        header.extend([0; 16]); // resolution and palette: none
        let mut dib = vec![0; HEADER + self.data.len()];
        dib[..HEADER].copy_from_slice(&header);
        let opaque = self.is_opaque();
        let stride = self.width as usize * 4;
        let rows = self.data.chunks_exact(stride).rev();
        for (to, from) in dib[HEADER..].chunks_exact_mut(stride).zip(rows) {
            let pixels = to.chunks_exact_mut(4).zip(from.chunks_exact(4));
            if opaque {
                // Nearly every capture, and the user may be waiting to paste it.
                for (to, p) in pixels {
                    to.copy_from_slice(&[p[2], p[1], p[0], 255]);
                }
            } else {
                for (to, p) in pixels {
                    let [r, g, b] = [p[0], p[1], p[2]].map(|c| on_white(c, p[3]));
                    to.copy_from_slice(&[b, g, r, 255]);
                }
            }
        }
        dib
    }

    /// A smaller copy that fits in `max_width` × `max_height`, each pixel the average of the
    /// ones it stands for. An image that fits already is copied as it is.
    pub fn thumbnail(&self, max_width: u32, max_height: u32) -> Self {
        let scale = f64::min(
            f64::from(max_width) / f64::from(self.width),
            f64::from(max_height) / f64::from(self.height),
        );
        if scale >= 1.0 {
            return self.clone();
        }
        let side = |full: u32| ((f64::from(full) * scale).round() as u32).max(1);
        let (width, height) = (side(self.width), side(self.height));
        // The source rows or columns behind output row or column `i`.
        let span = |i: u32, out: u32, full: u32| {
            let at = |i: u32| (u64::from(i) * u64::from(full) / u64::from(out)) as usize;
            at(i)..at(i + 1).max(at(i) + 1)
        };
        let stride = self.width as usize * 4;
        // The same for every row.
        let all_columns: Vec<_> = (0..width).map(|x| span(x, width, self.width)).collect();
        let mut data = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            let rows = span(y, height, self.height);
            for columns in &all_columns {
                let mut sum = [0u64; 4];
                for row in rows.clone() {
                    let row = &self.data[row * stride + columns.start * 4..][..columns.len() * 4];
                    // Enough for a row of MAX_SIDE pixels, and faster to add up than `sum`.
                    let mut in_row = [0u32; 4];
                    for p in row.chunks_exact(4) {
                        for (s, c) in in_row.iter_mut().zip(p) {
                            *s += u32::from(*c);
                        }
                    }
                    for (s, r) in sum.iter_mut().zip(in_row) {
                        *s += u64::from(r);
                    }
                }
                let count = (rows.len() * columns.len()) as u64;
                data.extend(sum.map(|s| ((s + count / 2) / count) as u8));
            }
        }
        Self {
            width,
            height,
            data,
        }
    }
}

fn on_white(color: u8, alpha: u8) -> u8 {
    let (c, a) = (u32::from(color), u32::from(alpha));
    ((c * a + 255 * (255 - a) + 127) / 255) as u8
}

fn spread(raw: &[u8], size: usize, f: impl Fn(&[u8]) -> [u8; 4]) -> Vec<u8> {
    let mut data = vec![0; raw.len() / size * 4];
    for (to, p) in data.chunks_exact_mut(4).zip(raw.chunks_exact(size)) {
        to.copy_from_slice(&f(p));
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32, alpha: u8) -> Pixels {
        let data = (0..width * height)
            .flat_map(|i| [(i % width) as u8, (i / width) as u8, (i % 7) as u8, alpha])
            .collect();
        Pixels::new(width, height, data).unwrap()
    }

    #[test]
    fn sizes_must_match_the_data() {
        assert!(Pixels::new(2, 1, vec![0; 8]).is_ok());
        assert!(Pixels::new(2, 1, vec![0; 7]).is_err());
        assert!(Pixels::new(0, 1, vec![]).is_err());
        assert!(Pixels::new(MAX_SIDE + 1, 1, vec![0; (MAX_SIDE as usize + 1) * 4]).is_err());
        // Would overflow a 32-bit count to 0.
        assert!(Pixels::new(MAX_SIDE, MAX_SIDE, vec![]).is_err());
    }

    #[test]
    fn cuts_an_area_out_of_a_screen_image() {
        // 3 × 2 pixels; the top byte is whatever Windows left there.
        let screen = [
            0x0011_2233,
            0xff00_00ff,
            0x0000_ff00, //
            0x0000_0000,
            0x00ff_0000,
            0x7f12_3456,
        ];
        let cut = Pixels::from_screen(&screen, 3, (1, 0, 2, 2));
        assert_eq!((cut.width, cut.height), (2, 2));
        #[rustfmt::skip]
        assert_eq!(cut.data, [
            0, 0, 0xff, 255,   0, 0xff, 0, 255,
            0xff, 0, 0, 255,   0x12, 0x34, 0x56, 255,
        ]);
    }

    #[test]
    fn png_keeps_every_pixel() {
        for alpha in [255, 128] {
            let image = gradient(37, 21, alpha);
            assert_eq!(
                Pixels::from_png(&image.to_png().unwrap()).unwrap(),
                image,
                "alpha {alpha}"
            );
        }
        assert!(Pixels::from_png(b"not a png").is_err());
    }

    #[test]
    fn a_png_that_says_it_is_huge_gets_no_memory() {
        // 16 GB of pixels, in a file of a few bytes.
        let mut file = Vec::new();
        let encoder = png::Encoder::new(&mut file, 65_000, 65_000);
        let mut writer = encoder.write_header().unwrap();
        writer.write_chunk(png::chunk::IDAT, &[]).unwrap();
        drop(writer);
        let err = Pixels::from_png(&file).unwrap_err().to_string();
        assert!(err.ends_with("it is too large"), "{err}");
    }

    #[test]
    fn jpeg_files_start_like_one() {
        let jpeg = gradient(40, 30, 255).to_jpeg(90).unwrap();
        assert_eq!(&jpeg[..3], [0xff, 0xd8, 0xff]);
        assert_eq!(&jpeg[jpeg.len() - 2..], [0xff, 0xd9]);
    }

    #[test]
    fn the_clipboard_bitmap_is_bottom_up_bgr() {
        let image = Pixels::new(1, 2, vec![1, 2, 3, 255, 200, 100, 0, 0]).unwrap();
        let dib = image.to_dib();
        assert_eq!(dib.len(), 40 + 8);
        assert_eq!(dib[0], 40);
        assert_eq!(&dib[4..12], [1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(&dib[40..44], [255, 255, 255, 255], "see-through is white");
        assert_eq!(&dib[44..48], [3, 2, 1, 255]);
        // One without see-through parts takes a shorter way.
        let opaque = Pixels::new(1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        assert_eq!(opaque.to_dib()[..40], dib[..40]);
        assert_eq!(opaque.to_dib()[40..], [6, 5, 4, 255, 3, 2, 1, 255]);
    }

    #[test]
    fn thumbnails_fit_and_average() {
        let small = gradient(10, 8, 255);
        assert_eq!(small.thumbnail(100, 100), small, "never enlarged");
        let wide = gradient(1000, 10, 255).thumbnail(320, 200);
        assert_eq!((wide.width, wide.height), (320, 3));
        let sliver = gradient(1, 2000, 255).thumbnail(320, 200);
        assert_eq!((sliver.width, sliver.height), (1, 200));

        let checker = Pixels::new(
            2,
            2,
            [[0, 0, 0, 255], [255; 4], [255; 4], [0, 0, 0, 255]].concat(),
        )
        .unwrap();
        assert_eq!(checker.thumbnail(1, 1).data, [128, 128, 128, 255]);
        // Two of the columns become one, and then the other three.
        let row = [0, 10, 20, 30, 40].map(|c| [c, 2 * c, 200, 255 - c]);
        let uneven = Pixels::new(5, 1, row.concat()).unwrap().thumbnail(2, 1);
        assert_eq!((uneven.width, uneven.height), (2, 1));
        assert_eq!(uneven.data, [5, 10, 200, 250, 30, 60, 200, 225]);
        // The most that a row can add up to.
        let white = Pixels::new(MAX_SIDE, 2, vec![255; MAX_SIDE as usize * 8]).unwrap();
        assert_eq!(white.thumbnail(1, 1).data, [255; 4]);
    }

    /// Pictures the user opens can be of any kind.
    #[test]
    fn every_kind_of_png_becomes_rgba() {
        use png::{BitDepth, ColorType};
        let read = |color, depth, data: &[u8]| {
            let mut file = Vec::new();
            let mut encoder = png::Encoder::new(&mut file, 2, 1);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if color == ColorType::Indexed {
                encoder.set_palette(vec![1, 2, 3, 4, 5, 6]);
            }
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(data).unwrap();
            writer.finish().unwrap();
            Pixels::from_png(&file).unwrap().data
        };
        let eight = BitDepth::Eight;
        assert_eq!(
            read(ColorType::Grayscale, eight, &[7, 9]),
            [7, 7, 7, 255, 9, 9, 9, 255]
        );
        assert_eq!(
            read(ColorType::GrayscaleAlpha, eight, &[7, 0, 9, 128]),
            [7, 7, 7, 0, 9, 9, 9, 128]
        );
        assert_eq!(
            read(ColorType::Indexed, eight, &[1, 0]),
            [4, 5, 6, 255, 1, 2, 3, 255]
        );
        assert_eq!(
            read(ColorType::Grayscale, BitDepth::Sixteen, &[0, 0, 255, 255]),
            [0, 0, 0, 255, 255, 255, 255, 255]
        );
        assert_eq!(
            read(ColorType::Grayscale, BitDepth::One, &[0b0100_0000]),
            [0, 0, 0, 255, 255, 255, 255, 255]
        );
    }

    #[test]
    fn a_png_that_ends_too_soon_is_refused() {
        let file = gradient(37, 21, 255).to_png().unwrap();
        assert!(Pixels::from_png(&file[..file.len() / 2]).is_err());
    }

    #[test]
    fn see_through_parts_are_white_where_there_is_no_alpha() {
        let image = Pixels::new(3, 1, vec![9, 8, 7, 255, 9, 8, 7, 0, 0, 0, 0, 128]).unwrap();
        assert_eq!(image.to_rgb(), [9, 8, 7, 255, 255, 255, 127, 127, 127]);
        assert!(image.to_jpeg(90).is_ok());
    }
}
