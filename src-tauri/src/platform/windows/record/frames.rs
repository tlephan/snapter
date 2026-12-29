//! The moving picture of an area of the screen.
//!
//! Windows hands out each new picture of a screen (desktop duplication), which costs little, also
//! at 4K. That works for one screen that isn't rotated. For anything else the area is copied with
//! GDI, as for a capture: that always works, but takes about 10 ms per million pixels.

use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1,
    IDXGIOutputDuplication, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

use super::media::Picture;
use crate::capture::Rect;
use crate::error::AppResult;
use crate::pixels::Pixels;
use crate::platform::screen::{copy_screens, from_win, Dib, Pointer};
use crate::record::nv12::Converter;
use crate::record::video::Area;

/// How long to wait before asking Windows for the pictures of the screen again. It takes them
/// away while it asks for a password, when the computer is locked, and when a screen changes.
const TRY_AGAIN: Duration = Duration::from_millis(500);

pub struct Screen {
    area: Rect,
    image: Dib,
    converter: Converter,
    /// That of the video.
    size: (u32, u32),
    source: Source,
    with_pointer: bool,
    /// The pointer on `image`, and the pixels that are under it.
    pointer: Option<(Pointer, Vec<u32>)>,
}

enum Source {
    Duplicated(Duplication),
    Copied,
    /// Windows took the pictures away at this time.
    Lost(Instant),
}

impl Screen {
    /// The thread must see real pixels, as in a capture. `size` is that of the video.
    pub fn new(area: &Area, size: (u32, u32), with_pointer: bool) -> AppResult<Self> {
        let converter = Converter::new(area.pixels, size);
        let area = area.rect;
        let image = Dib::new(area.width, area.height)?;
        // The first picture. A still screen doesn't give one otherwise.
        copy_screens(&image, area)?;
        let source = Duplication::open(area).map_or_else(
            |err| {
                log::info!("the area is copied for each picture: {err}");
                Source::Copied
            },
            Source::Duplicated,
        );
        let mut screen = Self {
            area,
            image,
            converter,
            size,
            source,
            with_pointer,
            pointer: None,
        };
        screen.put_pointer(Pointer::now(area));
        Ok(screen)
    }

    /// The picture as it goes into the video.
    pub fn picture(&mut self) -> AppResult<Picture> {
        let (pixels, converter) = (self.image.pixels(), &mut self.converter);
        Picture::new(self.size, |to| converter.convert(pixels, to))
    }

    /// The picture as an image.
    pub fn image(&self) -> Pixels {
        let (width, height) = (self.image.width() as u32, self.image.height() as u32);
        let all = (0, 0, width, height);
        Pixels::from_screen(self.image.pixels(), width as usize, all)
    }

    /// Whether the user stopped it with a button of the system. Windows has none.
    pub fn is_stopped(&self) -> bool {
        false
    }

    /// Brings the picture up to date. Returns whether it changed.
    pub fn refresh(&mut self) -> bool {
        // Not asked for when it isn't recorded: Windows makes two bitmaps for each answer.
        let pointer = self.with_pointer.then(|| Pointer::now(self.area)).flatten();
        let has_moved = pointer != self.pointer.as_ref().map(|(p, _)| *p);
        let image = &mut self.image;
        let result = match &mut self.source {
            // It writes over the pointer, too.
            Source::Duplicated(duplication) => duplication.read(image),
            Source::Copied => copy_screens(image, self.area).map(|()| true),
            Source::Lost(at) if at.elapsed() < TRY_AGAIN => Ok(false),
            Source::Lost(_) => {
                self.source = match Duplication::open(self.area) {
                    Ok(duplication) => Source::Duplicated(duplication),
                    Err(_) => Source::Lost(Instant::now()),
                };
                // What is there meanwhile, if Windows shows it at all.
                copy_screens(image, self.area).map(|()| true)
            }
        };
        let is_new = result.unwrap_or_else(|err| {
            log::info!("no picture of the screen: {err}");
            self.source = Source::Lost(Instant::now());
            false
        });
        if is_new {
            self.pointer = None;
        } else if has_moved {
            self.remove_pointer();
        }
        if is_new || has_moved {
            self.put_pointer(pointer);
        }
        is_new || has_moved
    }

    /// Draws the pointer, and keeps what it covers: when only the pointer moves, there is no new
    /// picture of the screen.
    fn put_pointer(&mut self, pointer: Option<Pointer>) {
        self.pointer = pointer.filter(|_| self.with_pointer).map(|pointer| {
            let covered = copy_part(&self.image, pointer.covers());
            pointer.draw(&self.image);
            (pointer, covered)
        });
    }

    fn remove_pointer(&mut self) {
        if let Some((pointer, covered)) = self.pointer.take() {
            put_part(&mut self.image, pointer.covers(), &covered);
        }
    }
}

fn whole(image: &Dib) -> Rect {
    Rect::new(0, 0, image.width(), image.height())
}

/// The pixels of a part of the picture, without what is past its edges.
fn copy_part(image: &Dib, part: Rect) -> Vec<u32> {
    let part = part.intersect(&whole(image));
    // The pointer can be anywhere on the screens, also to the right of the picture.
    if part.is_empty() {
        return Vec::new();
    }
    let (x, width) = (part.x as usize, part.width as usize);
    let rows = image.pixels().chunks_exact(image.width() as usize);
    rows.skip(part.y as usize)
        .take(part.height as usize)
        .flat_map(|row| &row[x..x + width])
        .copied()
        .collect()
}

/// Puts them back.
fn put_part(image: &mut Dib, part: Rect, pixels: &[u32]) {
    let part = part.intersect(&whole(image));
    if part.is_empty() {
        return;
    }
    let (x, width) = (part.x as usize, part.width as usize);
    let all = image.width() as usize;
    let rows = image.pixels_mut().chunks_exact_mut(all);
    for (row, from) in rows.skip(part.y as usize).zip(pixels.chunks_exact(width)) {
        row[x..x + width].copy_from_slice(from);
    }
}

/// The pictures that Windows makes of a screen.
struct Duplication {
    context: ID3D11DeviceContext,
    pictures: IDXGIOutputDuplication,
    /// The area, in memory that can be read.
    staging: ID3D11Texture2D,
    /// Where the area is on the screen.
    place: Rect,
}

impl Duplication {
    fn open(area: Rect) -> AppResult<Self> {
        let (adapter, output, screen) = screen_with(area)?;
        let (mut device, mut context) = (None::<ID3D11Device>, None);
        // SAFETY: the pointers are to locals. A screen's pictures are only to be had from the
        // graphics card that it is connected to.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let nothing = windows::core::Error::empty;
            let (device, context) = (device.ok_or_else(nothing)?, context.ok_or_else(nothing)?);
            let pictures = output.DuplicateOutput(&device)?;
            let description = D3D11_TEXTURE2D_DESC {
                Width: area.width as u32,
                Height: area.height as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            let mut staging = None;
            device.CreateTexture2D(&description, None, Some(&mut staging))?;
            Ok(Self {
                context,
                pictures,
                staging: staging.ok_or_else(nothing)?,
                place: area.offset(-screen.x, -screen.y),
            })
        }
    }

    /// Copies the screen to `image` if there is a new picture. Returns whether there was.
    fn read(&mut self, image: &mut Dib) -> AppResult<bool> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut picture = None;
        // SAFETY: the pointers are to locals. A picture is released before the next one is asked
        // for, also after an error.
        unsafe {
            match self.pictures.AcquireNextFrame(0, &mut info, &mut picture) {
                Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
                result => result?,
            }
            // Otherwise only the pointer moved.
            let is_new = info.LastPresentTime != 0;
            let copied = match picture {
                Some(picture) if is_new => picture
                    .cast::<ID3D11Texture2D>()
                    .and_then(|texture| self.copy(&texture, image)),
                _ => Ok(()),
            };
            self.pictures.ReleaseFrame()?;
            copied?;
            Ok(is_new)
        }
    }

    fn copy(&self, picture: &ID3D11Texture2D, image: &mut Dib) -> windows::core::Result<()> {
        let part = D3D11_BOX {
            left: self.place.x as u32,
            top: self.place.y as u32,
            front: 0,
            right: self.place.right() as u32,
            bottom: self.place.bottom() as u32,
            back: 1,
        };
        let width = image.width() as usize;
        let staging: ID3D11Resource = self.staging.cast()?;
        // SAFETY: both textures are of the same format, and `part` is on the screen. While it is
        // mapped, the memory has as many rows as `image`, `RowPitch` bytes from one to the next.
        unsafe {
            self.context
                .CopySubresourceRegion(&staging, 0, 0, 0, 0, picture, 0, Some(&part));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (y, row) in image.pixels_mut().chunks_exact_mut(width).enumerate() {
                let from = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(from.cast::<u32>(), row.as_mut_ptr(), width);
            }
            self.context.Unmap(&staging, 0);
        }
        Ok(())
    }
}

/// The screen that has all of `area` on it, and its graphics card.
fn screen_with(area: Rect) -> AppResult<(IDXGIAdapter1, IDXGIOutput1, Rect)> {
    // SAFETY: plain calls. Both lists end with an error.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapters = (0..).map_while(|i| factory.EnumAdapters1(i).ok());
        for adapter in adapters {
            let outputs = (0..).map_while(|i| adapter.EnumOutputs(i).ok());
            for output in outputs {
                let output: IDXGIOutput = output;
                let description = output.GetDesc()?;
                let screen = from_win(description.DesktopCoordinates);
                let is_upright = [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED]
                    .contains(&description.Rotation);
                if is_upright && screen.intersect(&area) == area {
                    return Ok((adapter, output.cast()?, screen));
                }
            }
        }
    }
    Err(crate::error::AppError::Unavailable(
        "it isn't on one upright screen".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_pointer_covers_comes_back() {
        let mut image = Dib::new(5, 4).unwrap();
        for (p, value) in image.pixels_mut().iter_mut().zip(0..) {
            *p = value;
        }
        let before = image.pixels().to_vec();
        for (part, covered) in [
            (Rect::new(1, 1, 2, 2), vec![6, 7, 11, 12]),
            // Over each edge.
            (Rect::new(-3, -3, 4, 4), vec![0]),
            (Rect::new(4, 2, 9, 9), vec![14, 19]),
            // Beside each edge, and past a corner.
            (Rect::new(7, 1, 2, 2), vec![]),
            (Rect::new(-9, 1, 2, 2), vec![]),
            (Rect::new(1, 9, 2, 2), vec![]),
            (Rect::new(1, -9, 2, 2), vec![]),
            (Rect::new(7, 7, 2, 2), vec![]),
        ] {
            let pixels = copy_part(&image, part);
            assert_eq!(pixels, covered, "{part:?}");
            put_part(&mut image, part, &vec![99; pixels.len()]);
            let changed = image.pixels().iter().filter(|p| **p == 99).count();
            assert_eq!(changed, covered.len(), "{part:?}");
            put_part(&mut image, part, &pixels);
            assert_eq!(image.pixels(), before);
        }
    }

    #[test]
    fn an_area_that_is_on_no_screen_cannot_be_duplicated() {
        assert!(screen_with(Rect::new(1_000_000, 0, 10, 10)).is_err());
    }
}
