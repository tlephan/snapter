//! Drawing with GDI: what the overlay and the recording bar have in common.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, FillRect, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_NOPREFIX, DT_SINGLELINE, HDC, HFONT,
    OUT_DEFAULT_PRECIS,
};

use crate::capture::Rect;

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}
pub const ACCENT: COLORREF = rgb(0x8f, 0x74, 0xff);
pub const PANEL: COLORREF = rgb(0x20, 0x1c, 0x2b);
pub const PANEL_EDGE: COLORREF = rgb(0x5a, 0x52, 0x70);
pub const PANEL_TEXT: COLORREF = rgb(0xff, 0xff, 0xff);

/// A font of this height in pixels. The caller deletes it.
pub fn font(name: PCWSTR, size: i32, weight: i32) -> HFONT {
    // SAFETY: plain values, and a name that is part of the program.
    unsafe {
        CreateFontW(
            -size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            name,
        )
    }
}

/// Draws one line of text and returns how wide its rectangle is (with `DT_CALCRECT`, how wide
/// the text is, without drawing it).
pub fn text_out(dc: HDC, text: &str, area: Rect, format: DRAW_TEXT_FORMAT) -> i32 {
    let mut text: Vec<u16> = text.encode_utf16().collect();
    let mut rect = to_win(area);
    // SAFETY: the text and the rectangle outlive the call.
    unsafe {
        DrawTextW(
            dc,
            &mut text,
            &mut rect,
            format | DT_SINGLELINE | DT_NOPREFIX,
        )
    };
    rect.right - rect.left
}

pub fn fill(dc: HDC, area: Rect, color: COLORREF) {
    if area.is_empty() {
        return;
    }
    // SAFETY: the brush is made and deleted here.
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, &to_win(area), brush);
        let _ = DeleteObject(brush.into());
    }
}

/// Fills the edge of `area`, `width` pixels wide.
pub fn fill_ring(dc: HDC, area: Rect, width: i32, color: COLORREF) {
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = area;
    fill(dc, Rect::new(x, y, w, width), color);
    fill(dc, Rect::new(x, area.bottom() - width, w, width), color);
    fill(dc, Rect::new(x, y, width, h), color);
    fill(dc, Rect::new(area.right() - width, y, width, h), color);
}

pub fn to_win(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}
