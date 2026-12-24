//! A picture of all screens, and what was on them: the monitors and the open windows.
//!
//! One GDI copy takes every screen at the same moment. The rest of a capture works on that picture, so menus, tooltips and videos stay as they were when the shortcut was
//! pressed.

use std::ffi::c_void;

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    GdiFlush, GetDC, GetMonitorInfoW, GetObjectW, ReleaseDC, SelectObject, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR, MONITORINFO,
    SRCCOPY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, EnumWindows, GetClassNameW, GetCursorInfo, GetCursorPos, GetIconInfo,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, IsIconic, IsWindowVisible,
    CURSORINFO, CURSOR_SHOWING, DI_NORMAL, GWL_EXSTYLE, HCURSOR, ICONINFO, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TRANSPARENT,
};

use super::select::{Monitor, Point, Rect, WindowInfo};
use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;

/// A bitmap GDI can draw on and whose pixels we can read: 32-bit `0x..RRGGBB`, top row first.
pub struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    /// What `dc` had selected before `bitmap`, to put back before deleting.
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Dib {
    pub fn new(width: i32, height: i32) -> AppResult<Self> {
        if width <= 0 || height <= 0 {
            return Err(AppError::Unavailable(
                "There is no screen to capture.".into(),
            ));
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negative: top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `info` and `bits` outlive the calls. On success Windows owns width × height
        // 32-bit pixels at `bits` until the bitmap is deleted, which only `drop` does.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(windows::core::Error::from_thread().into());
            }
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bitmap) if !bits.is_null() => bitmap,
                result => {
                    let _ = DeleteDC(dc);
                    return Err(result
                        .err()
                        .unwrap_or_else(windows::core::Error::from_thread)
                        .into());
                }
            };
            let previous = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
                height,
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn pixels(&self) -> &[u32] {
        // SAFETY: see `new`; GdiFlush makes sure GDI is done drawing on them.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, self.width as usize * self.height as usize)
        }
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: as in `pixels`, and `&mut self` makes this the only reference to them.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize)
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: made in `new` and used nowhere else.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The rectangle around all screens.
pub fn all_screens() -> Rect {
    // SAFETY: plain calls without pointers.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// The screen the pointer is on.
pub fn screen_under_pointer() -> Rect {
    let at = pointer();
    let mut screens = monitors().into_iter().map(|m| m.rect);
    screens.find(|r| r.contains(at)).unwrap_or_else(all_screens)
}

/// The screens at one moment.
pub struct Snapshot {
    /// What `image` is a picture of.
    pub bounds: Rect,
    pub monitors: Vec<Monitor>,
    /// Topmost first.
    pub windows: Vec<WindowInfo>,
    pub pointer: Point,
    pub image: Dib,
}

impl Snapshot {
    /// Takes a picture of `bounds`. The time this takes grows with the size: about 10 ms per
    /// million pixels, nearly all of it spent by Windows.
    pub fn take(bounds: Rect, include_pointer: bool) -> AppResult<Self> {
        let image = Dib::new(bounds.width, bounds.height)?;
        copy_screens(&image, bounds)?;
        if include_pointer {
            if let Some(pointer) = Pointer::now(bounds) {
                pointer.draw(&image);
            }
        }
        Ok(Self {
            bounds,
            monitors: monitors(),
            windows: windows(bounds),
            pointer: pointer(),
            image,
        })
    }

    /// The part of the picture in `rect`, or None if it is on no screen.
    pub fn cut(&self, rect: Rect) -> Option<Pixels> {
        let r = rect
            .intersect(&self.bounds)
            .offset(-self.bounds.x, -self.bounds.y);
        if r.is_empty() {
            return None;
        }
        Some(Pixels::from_screen(
            self.image.pixels(),
            self.image.width() as usize,
            (r.x as usize, r.y as usize, r.width as u32, r.height as u32),
        ))
    }
}

fn pointer() -> Point {
    let mut at = POINT::default();
    // SAFETY: `at` outlives the call. If it fails (the desktop is locked), (0, 0) will do.
    let _ = unsafe { GetCursorPos(&mut at) };
    Point { x: at.x, y: at.y }
}

/// Copies what is on the screens in `area` to `image`, which is of that size.
pub fn copy_screens(image: &Dib, area: Rect) -> AppResult<()> {
    // SAFETY: `None` is the whole desktop; its DC is released right after the copy.
    unsafe {
        let desktop = GetDC(None);
        let copied = BitBlt(
            image.dc(),
            0,
            0,
            area.width,
            area.height,
            Some(desktop),
            area.x,
            area.y,
            SRCCOPY,
        );
        ReleaseDC(None, desktop);
        Ok(copied?)
    }
}

/// The mouse pointer as it is shown. Pictures of the screen come without it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    icon: HCURSOR,
    /// Where its picture is, in the coordinates of the area asked for.
    place: Rect,
}

impl Pointer {
    /// The pointer relative to `area`. None: a program hides it, for example a game.
    pub fn now(area: Rect) -> Option<Self> {
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let mut icon = ICONINFO::default();
        let mut mask = BITMAP::default();
        // SAFETY: the structs outlive the calls and have the sizes given. GetIconInfo makes two
        // bitmaps that are ours to delete; the cursor itself is not.
        unsafe {
            if GetCursorInfo(&mut cursor).is_err()
                || cursor.flags != CURSOR_SHOWING
                || GetIconInfo(cursor.hCursor.into(), &mut icon).is_err()
            {
                return None;
            }
            GetObjectW(
                icon.hbmMask.into(),
                size_of::<BITMAP>() as i32,
                Some((&raw mut mask).cast()),
            );
            let _ = DeleteObject(icon.hbmMask.into());
            let _ = DeleteObject(icon.hbmColor.into());
        }
        // Without colors, the mask has two pictures below each other.
        let height = if icon.hbmColor.is_invalid() {
            mask.bmHeight / 2
        } else {
            mask.bmHeight
        };
        Some(Self {
            icon: cursor.hCursor,
            place: Rect::new(
                cursor.ptScreenPos.x - area.x - icon.xHotspot as i32,
                cursor.ptScreenPos.y - area.y - icon.yHotspot as i32,
                mask.bmWidth,
                height,
            ),
        })
    }

    /// The part of the picture that `draw` changes.
    pub fn covers(&self) -> Rect {
        self.place
    }

    pub fn draw(&self, image: &Dib) {
        // SAFETY: draws on our own bitmap. If the cursor is gone by now, nothing is drawn.
        unsafe {
            let _ = DrawIconEx(
                image.dc(),
                self.place.x,
                self.place.y,
                self.icon.into(),
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
        }
    }
}

pub fn from_win(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the Vec below, which outlives EnumDisplayMonitors.
        let list = unsafe { &mut *(list.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi, mut dpi_y) = (96, 96);
        // SAFETY: the pointers are to locals.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
                list.push(Monitor {
                    rect: from_win(info.rcMonitor),
                    scale: f64::from(dpi.max(96)) / 96.0,
                });
            }
        }
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: `add` gets a pointer to `list` and is only called during this call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize));
    }
    list
}

/// The windows someone would point at, topmost first.
fn windows(bounds: Rect) -> Vec<WindowInfo> {
    unsafe extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the Vec below, which outlives EnumWindows.
        let list = unsafe { &mut *(list.0 as *mut Vec<WindowInfo>) };
        if let Some(window) = describe(hwnd) {
            list.push(window);
        }
        true.into()
    }
    let mut list: Vec<WindowInfo> = Vec::new();
    // SAFETY: `add` gets a pointer to `list` and is only called during this call.
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut list as isize));
    }
    list.retain(|w| !w.rect.intersect(&bounds).is_empty());
    list
}

fn describe(hwnd: HWND) -> Option<WindowInfo> {
    // SAFETY: calls that only read a window's state, into locals of the size given. The window
    // may close at any time; the calls then fail.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        // Clicks go through these, so they aren't what is being pointed at (screen overlays).
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0 {
            return None;
        }
        // Hidden by the window manager: suspended store apps, windows on other desktops.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return None;
        }
        let mut class = [0u16; 32];
        let length = GetClassNameW(hwnd, &mut class) as usize;
        // The desktop itself: pointing at it means the whole screen.
        if ["Progman", "WorkerW"].contains(&String::from_utf16_lossy(&class[..length]).as_str()) {
            return None;
        }
        // GetWindowRect includes the invisible border for resizing; this is what is seen.
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        let rect = from_win(rect);
        if rect.is_empty() {
            return None;
        }
        let mut title = [0u16; 256];
        let length = GetWindowTextW(hwnd, &mut title) as usize;
        Some(WindowInfo {
            rect,
            title: String::from_utf16_lossy(&title[..length]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dib_can_be_drawn_on_and_read() {
        let mut from = Dib::new(4, 3).unwrap();
        from.pixels_mut().copy_from_slice(&[
            1, 2, 3, 4, //
            5, 6, 7, 8, //
            9, 10, 11, 12,
        ]);
        let to = Dib::new(2, 2).unwrap();
        // SAFETY: both bitmaps live until the end of the test.
        unsafe { BitBlt(to.dc(), 0, 0, 2, 2, Some(from.dc()), 1, 1, SRCCOPY).unwrap() };
        assert_eq!(to.pixels(), [6, 7, 10, 11]);
        assert!(Dib::new(0, 5).is_err());
    }

    #[test]
    fn cuts_only_what_is_in_the_picture() {
        let mut image = Dib::new(4, 3).unwrap();
        for (p, value) in image.pixels_mut().iter_mut().zip(1..) {
            *p = value;
        }
        let shot = Snapshot {
            bounds: Rect::new(-2, 10, 4, 3),
            monitors: Vec::new(),
            windows: Vec::new(),
            pointer: Point::default(),
            image,
        };
        // Blue is the lowest byte, and the third one of a pixel.
        let blue = |rect| {
            let cut = shot.cut(rect)?;
            let values: Vec<u8> = cut.data.chunks_exact(4).map(|p| p[2]).collect();
            Some((cut.width, cut.height, values))
        };
        assert_eq!(
            blue(Rect::new(-1, 11, 2, 2)),
            Some((2, 2, vec![6, 7, 10, 11]))
        );
        assert_eq!(blue(Rect::new(1, 12, 50, 50)), Some((1, 1, vec![12])));
        assert_eq!(blue(Rect::new(2, 10, 5, 5)), None, "right next to it");
        assert_eq!(blue(Rect::new(0, 11, 0, 5)), None);
    }

    #[test]
    fn windows_that_cannot_be_seen_are_not_offered() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
        };
        assert_eq!(describe(HWND::default()), None, "it was closed");
        // SAFETY: a plain window of a class of Windows' own. It is never shown.
        unsafe {
            let hidden = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Hidden"),
                WS_POPUP,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let described = describe(hidden);
            DestroyWindow(hidden).unwrap();
            assert_eq!(described, None);
        }
    }

    /// Only looks at the screens and windows there are. It takes no picture of them.
    #[test]
    fn finds_the_screens_and_what_is_on_them() {
        use windows::Win32::UI::HiDpi::{
            SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        // SAFETY: a plain call that applies to this thread only, as in a capture.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let everything = all_screens();
        assert!(!everything.is_empty());
        let screens = monitors();
        assert!(!screens.is_empty());
        for screen in &screens {
            assert_eq!(screen.rect.intersect(&everything), screen.rect);
            assert!(screen.scale >= 1.0);
        }
        let current = screen_under_pointer();
        assert!(current == everything || screens.iter().any(|s| s.rect == current));
        // Without showing their titles if this fails.
        let seen = |w: &WindowInfo| !w.rect.intersect(&everything).is_empty();
        assert!(windows(everything).iter().all(seen));
        let nowhere = Rect::new(everything.right() + 50_000, 0, 10, 10);
        assert!(windows(nowhere).is_empty());
    }
}
