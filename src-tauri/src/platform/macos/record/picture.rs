//! A picture of the screen as macOS makes it and the encoder takes it.

use std::ptr::NonNull;

use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, CVPixelBuffer, CVPixelBufferCreate,
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};

use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;

/// Black, as brightness and as color.
const BLACK: (u8, u8) = (16, 128);

/// Brightness for each pixel, and color for four of them (`record/nv12.rs`).
#[derive(Clone)]
pub struct Picture(pub(super) CFRetained<CVPixelBuffer>);

// SAFETY: it is only read once it is made, and counting its owners works from every thread.
unsafe impl Send for Picture {}

impl From<CFRetained<CVPixelBuffer>> for Picture {
    fn from(buffer: CFRetained<CVPixelBuffer>) -> Self {
        Self(buffer)
    }
}

/// The bytes of a plane, and how many there are from one row to the next.
type Plane<'a> = (&'a [u8], usize);
type PlaneMut<'a> = (&'a mut [u8], usize);

impl Picture {
    pub fn size(&self) -> (u32, u32) {
        (
            CVPixelBufferGetWidth(&self.0) as u32,
            CVPixelBufferGetHeight(&self.0) as u32,
        )
    }

    /// A picture of this size with others in it, each at its place. Those are even, and so are all
    /// sizes, because color goes by two pixels. Where there is none, it is black.
    pub fn put_together(size: (u32, u32), parts: &[(&Picture, (u32, u32))]) -> AppResult<Self> {
        let whole = Self::make(size, |(light, light_row), (color, color_row)| {
            light.fill(BLACK.0);
            color.fill(BLACK.1);
            for (part, (x, y)) in parts {
                let (width, height) = part.size();
                let width = width.min(size.0.saturating_sub(*x)) as usize;
                let height = height.min(size.1.saturating_sub(*y)) as usize;
                let (x, y) = (*x as usize, *y as usize);
                part.with_planes(|from_light, from_color| {
                    let at = y * light_row + x;
                    copy_rows(from_light, (&mut light[at..], light_row), width, height);
                    let at = y / 2 * color_row + x;
                    copy_rows(from_color, (&mut color[at..], color_row), width, height / 2);
                });
            }
        })?;
        // Which colors those numbers are.
        if let Some((part, _)) = parts.first() {
            part.0.propagate_attachments(&whole.0);
        }
        Ok(whole)
    }

    /// A new picture. `fill` gets its brightness and its color.
    fn make(size: (u32, u32), fill: impl FnOnce(PlaneMut, PlaneMut)) -> AppResult<Self> {
        let failed = || AppError::Unavailable("There is no memory for a picture.".into());
        let mut buffer = std::ptr::null_mut();
        // SAFETY: the pointer is a local. What it points to afterwards is ours.
        let buffer = unsafe {
            CVPixelBufferCreate(
                None,
                size.0 as usize,
                size.1 as usize,
                kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                None,
                NonNull::from(&mut buffer),
            );
            CFRetained::from_raw(NonNull::new(buffer).ok_or_else(failed)?)
        };
        let flags = CVPixelBufferLockFlags(0);
        // SAFETY: nobody else has the picture yet. It is locked and unlocked with the same flags. In
        // between, the planes stay where they are, apart from each other and with as many rows as
        // they say.
        let filled = unsafe {
            if CVPixelBufferLockBaseAddress(&buffer, flags) != 0 {
                return Err(failed());
            }
            let plane = |index| {
                let (start, row, rows) = plane_of(&buffer, index)?;
                Some((std::slice::from_raw_parts_mut(start, row * rows), row))
            };
            let filled = plane(0).zip(plane(1)).map(|(light, color)| {
                fill((&mut *light.0, light.1), (&mut *color.0, color.1));
                repeat_edge(light, size.0 as usize, 1);
                repeat_edge(color, size.0 as usize, 2);
            });
            CVPixelBufferUnlockBaseAddress(&buffer, flags);
            filled
        };
        filled.map(|()| Self(buffer)).ok_or_else(failed)
    }

    pub fn image(&self) -> Pixels {
        let size = self.size();
        self.with_planes(|light, color| to_pixels(light, color, size))
            .unwrap_or_else(|| Pixels {
                width: size.0,
                height: size.1,
                data: vec![255; size.0 as usize * size.1 as usize * 4],
            })
    }

    /// `f` gets the brightness and the color. None: they can't be had.
    fn with_planes<T>(&self, f: impl FnOnce(Plane, Plane) -> T) -> Option<T> {
        let flags = CVPixelBufferLockFlags::ReadOnly;
        // SAFETY: locked and unlocked with the same flags. In between, the planes stay where they
        // are, with as many rows as they say.
        unsafe {
            if CVPixelBufferLockBaseAddress(&self.0, flags) != 0 {
                return None;
            }
            let plane = |index| {
                let (start, row, rows) = plane_of(&self.0, index)?;
                Some((std::slice::from_raw_parts(start, row * rows), row))
            };
            let result = plane(0).zip(plane(1)).map(|(light, color)| f(light, color));
            CVPixelBufferUnlockBaseAddress(&self.0, flags);
            result
        }
    }
}

/// Where a plane starts, how many bytes there are from one row to the next, and how many rows. The
/// picture has to be locked.
fn plane_of(buffer: &CVPixelBuffer, index: usize) -> Option<(*mut u8, usize, usize)> {
    let start = NonNull::new(CVPixelBufferGetBaseAddressOfPlane(buffer, index))?;
    Some((
        start.cast().as_ptr(),
        CVPixelBufferGetBytesPerRowOfPlane(buffer, index),
        CVPixelBufferGetHeightOfPlane(buffer, index),
    ))
}

/// The first `width` bytes of the first `rows` rows.
fn copy_rows((from, from_row): Plane, (to, to_row): PlaneMut, width: usize, rows: usize) {
    let pairs = from.chunks(from_row).zip(to.chunks_mut(to_row));
    for (from, to) in pairs.take(rows) {
        to[..width].copy_from_slice(&from[..width]);
    }
}

/// Goes on with the last `step` bytes of each row in those that are left after it. They don't show,
/// but the encoder works on blocks of 16 pixels, and what is there can change the color of the edge.
fn repeat_edge((bytes, row): PlaneMut, width: usize, step: usize) {
    for row in bytes.chunks_mut(row) {
        let (shown, rest) = row.split_at_mut(width);
        let edge = &shown[width.saturating_sub(step)..];
        for (to, from) in rest.iter_mut().zip(edge.iter().cycle()) {
            *to = *from;
        }
    }
}

/// The way back from `record/nv12.rs`: an image of a picture. There can be more bytes from one row
/// to the next than the picture is wide.
fn to_pixels(
    (light, light_row): Plane,
    (color, color_row): Plane,
    (width, height): (u32, u32),
) -> Pixels {
    let mut data = Vec::with_capacity(width as usize * height as usize * 4);
    let rows = light.chunks(light_row).take(height as usize);
    for (y, row) in rows.enumerate() {
        let color = &color[y / 2 * color_row..];
        for (x, light) in row[..width as usize].iter().enumerate() {
            let pair = &color[x / 2 * 2..][..2];
            let y = 76_309 * (i32::from(*light) - 16);
            let (u, v) = (i32::from(pair[0]) - 128, i32::from(pair[1]) - 128);
            let byte = |sum: i32| ((sum + 0x8000) >> 16).clamp(0, 255) as u8;
            data.extend([
                byte(y + 117_489 * v),
                byte(y - 13_975 * u - 34_925 * v),
                byte(y + 138_438 * u),
                255,
            ]);
        }
    }
    Pixels {
        width,
        height,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::nv12::{size_of_picture, Converter};
    use objc2_core_video::{
        kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2,
        kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_sRGB,
        kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, CVAttachmentMode,
    };

    impl Picture {
        /// `fill` writes the picture, brightness first and then color, without gaps between its
        /// rows.
        pub fn new(size: (u32, u32), fill: impl FnOnce(&mut [u8])) -> AppResult<Self> {
            let (width, height) = (size.0 as usize, size.1 as usize);
            let mut bytes = vec![0; size_of_picture(size.0, size.1)];
            fill(&mut bytes);
            let picture = Self::make(size, |light, color| {
                let (from_light, from_color) = bytes.split_at(width * height);
                copy_rows((from_light, width), light, width, height);
                copy_rows((from_color, width), color, width, height / 2);
            })?;
            // SAFETY: names of constants, which are always there.
            unsafe {
                // As those of the screen say.
                for (key, value) in [
                    (
                        kCVImageBufferColorPrimariesKey,
                        kCVImageBufferColorPrimaries_ITU_R_709_2,
                    ),
                    (
                        kCVImageBufferTransferFunctionKey,
                        kCVImageBufferTransferFunction_sRGB,
                    ),
                    (
                        kCVImageBufferYCbCrMatrixKey,
                        kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                    ),
                ] {
                    let mode = CVAttachmentMode::ShouldPropagate;
                    picture.0.set_attachment(key, value.as_ref(), mode);
                }
            }
            Ok(picture)
        }

        /// As it was given to `new`.
        pub fn bytes(&self, (width, height): (u32, u32)) -> Vec<u8> {
            let (width, height) = (width as usize, height as usize);
            self.with_planes(|light, color| {
                [(light, height), (color, height / 2)]
                    .into_iter()
                    .flat_map(|((bytes, row), rows)| {
                        bytes.chunks(row).take(rows).flat_map(|r| &r[..width])
                    })
                    .copied()
                    .collect()
            })
            .unwrap()
        }
    }

    #[test]
    fn pictures_keep_their_bytes() {
        let size = (6, 4);
        let picture = Picture::new(size, |to| {
            for (byte, at) in to.iter_mut().zip(16..) {
                *byte = at;
            }
        })
        .unwrap();
        assert_eq!(picture.bytes(size), (16..52).collect::<Vec<u8>>());
        let image = Picture::new(size, |to| {
            to[..24].fill(235);
            to[24..].fill(128);
        });
        let image = image.unwrap().image();
        assert_eq!((image.width, image.height), size);
        assert!(image.data.iter().all(|byte| *byte == 255), "white");
    }

    #[test]
    fn pictures_are_put_together() {
        // Each pixel of a part has the same number, and its color another one.
        let part = |size: (u32, u32), light: u8| {
            let pixels = (size.0 * size.1) as usize;
            let fill = |to: &mut [u8]| {
                to[..pixels].fill(light);
                to[pixels..].fill(light + 100);
            };
            Picture::new(size, fill).unwrap()
        };
        let (left, right) = (part((2, 4), 20), part((4, 2), 30));
        let whole = Picture::put_together((6, 4), &[(&left, (0, 0)), (&right, (2, 2))]).unwrap();
        assert_eq!(whole.size(), (6, 4));
        let light = [
            [20, 20, 16, 16, 16, 16],
            [20, 20, 16, 16, 16, 16],
            [20, 20, 30, 30, 30, 30],
            [20, 20, 30, 30, 30, 30],
        ];
        let color = [
            [120, 120, 128, 128, 128, 128],
            [120, 120, 130, 130, 130, 130],
        ];
        assert_eq!(
            whole.bytes((6, 4)),
            [light.concat(), color.concat()].concat()
        );
        // It says which colors it has, like its parts.
        let about = whole.0.attachments(CVAttachmentMode::ShouldPropagate);
        assert_eq!(about.unwrap().count(), 3);

        // One that is larger than it should be doesn't leave the picture.
        let whole = Picture::put_together((4, 2), &[(&right, (2, 0))]).unwrap();
        assert_eq!(whole.bytes((4, 2))[..8], [16, 16, 30, 30, 16, 16, 30, 30]);
    }

    #[test]
    fn the_edge_goes_on_after_the_picture() {
        let after = |step| {
            let mut bytes = [1, 2, 9, 9, 9, 3, 4, 9, 9, 9];
            repeat_edge((&mut bytes, 5), 2, step);
            bytes
        };
        assert_eq!(after(1), [1, 2, 2, 2, 2, 3, 4, 4, 4, 4]);
        assert_eq!(after(2), [1, 2, 1, 2, 1, 3, 4, 3, 4, 3]);
    }

    #[test]
    fn a_picture_becomes_an_image_again() {
        for color in [0, 0xff_ffff, 0x80_8080, 0xff_0000, 0x12_9a_3c] {
            let mut nv12 = vec![0; size_of_picture(4, 2)];
            Converter::new((4, 2), (4, 2)).convert(&[color; 8], &mut nv12);
            // With two bytes more in each row.
            let longer = |rows: &[u8]| -> Vec<u8> {
                let rows = rows.chunks(4).flat_map(|row| [row, &[99, 99]].concat());
                rows.collect()
            };
            let (light, colors) = (longer(&nv12[..8]), longer(&nv12[8..]));
            let image = to_pixels((&light, 6), (&colors, 6), (4, 2));
            assert_eq!((image.width, image.height, image.data.len()), (4, 2, 32));
            for pixel in image.data.chunks_exact(4) {
                for (is, was) in pixel
                    .iter()
                    .zip([color >> 16, color >> 8 & 255, color & 255, 255])
                {
                    assert!(is.abs_diff(was as u8) <= 2, "{color:06x}: {pixel:?}");
                }
            }
        }
    }
}
