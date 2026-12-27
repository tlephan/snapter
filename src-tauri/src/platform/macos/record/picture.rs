//! A picture of the screen as macOS makes it and the encoder takes it.

use std::ptr::NonNull;

use objc2_core_foundation::CFRetained;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};

use crate::pixels::Pixels;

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

impl Picture {
    pub fn image(&self) -> Pixels {
        let size = (
            CVPixelBufferGetWidth(&self.0) as u32,
            CVPixelBufferGetHeight(&self.0) as u32,
        );
        self.with_planes(|light, color| to_pixels(light, color, size))
            .unwrap_or_else(|| Pixels {
                width: size.0,
                height: size.1,
                data: vec![255; size.0 as usize * size.1 as usize * 4],
            })
    }

    /// `f` gets the brightness and the color: each with its bytes, and how many there are from one
    /// row to the next. None: they can't be had.
    fn with_planes<T>(&self, f: impl FnOnce((&[u8], usize), (&[u8], usize)) -> T) -> Option<T> {
        let flags = CVPixelBufferLockFlags::ReadOnly;
        // SAFETY: locked and unlocked with the same flags. In between, the planes stay where they
        // are, with as many rows as they say.
        unsafe {
            if CVPixelBufferLockBaseAddress(&self.0, flags) != 0 {
                return None;
            }
            let plane = |index| {
                let start = CVPixelBufferGetBaseAddressOfPlane(&self.0, index);
                let row = CVPixelBufferGetBytesPerRowOfPlane(&self.0, index);
                let rows = CVPixelBufferGetHeightOfPlane(&self.0, index);
                let start = NonNull::new(start)?.cast::<u8>().as_ptr().cast_const();
                Some((std::slice::from_raw_parts(start, row * rows), row))
            };
            let result = plane(0).zip(plane(1)).map(|(light, color)| f(light, color));
            CVPixelBufferUnlockBaseAddress(&self.0, flags);
            result
        }
    }
}

/// The way back from `record/nv12.rs`: an image of a picture. `light` and `color` come with the bytes from one row to the
/// next, which can be more than the picture is wide.
fn to_pixels(
    (light, light_row): (&[u8], usize),
    (color, color_row): (&[u8], usize),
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
    use crate::error::AppResult;
    use crate::record::nv12::{size_of_picture, Converter};
    use objc2_core_video::{
        kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2,
        kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_sRGB,
        kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
        kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, CVAttachmentMode, CVPixelBufferCreate,
    };

    impl Picture {
        /// `fill` writes the picture, brightness first and then color, without gaps between its
        /// rows.
        pub fn new(size: (u32, u32), fill: impl FnOnce(&mut [u8])) -> AppResult<Self> {
            let (width, height) = (size.0 as usize, size.1 as usize);
            let mut bytes = vec![0; size_of_picture(size.0, size.1)];
            fill(&mut bytes);
            let mut buffer = std::ptr::null_mut();
            let flags = CVPixelBufferLockFlags(0);
            // SAFETY: the buffer is ours, and its planes have as many rows of that length.
            unsafe {
                let status = CVPixelBufferCreate(
                    None,
                    width,
                    height,
                    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                    None,
                    NonNull::from(&mut buffer),
                );
                assert_eq!(status, 0);
                let buffer = CFRetained::from_raw(NonNull::new(buffer).unwrap());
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
                    buffer.set_attachment(key, value.as_ref(), CVAttachmentMode::ShouldPropagate);
                }
                assert_eq!(CVPixelBufferLockBaseAddress(&buffer, flags), 0);
                let (light, color) = bytes.split_at(width * height);
                for (index, plane) in [light, color].into_iter().enumerate() {
                    let start = CVPixelBufferGetBaseAddressOfPlane(&buffer, index).cast::<u8>();
                    let row = CVPixelBufferGetBytesPerRowOfPlane(&buffer, index);
                    for (y, from) in plane.chunks(width).enumerate() {
                        start.add(y * row).copy_from(from.as_ptr(), from.len());
                    }
                }
                CVPixelBufferUnlockBaseAddress(&buffer, flags);
                Ok(Self(buffer))
            }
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
