//! Picking what to capture: the picture of the screens, shown over all of them and dimmed,
//! with the window under the pointer or the area being dragged lit up.
//!
//! It is one plain Win32 window drawn with GDI, on its own thread. A web view would take a
//! few hundred milliseconds to open, and would need the whole picture copied into it. Here the
//! picture is already in memory, and moving the pointer redraws only the parts that change.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDC, IntersectClipRect, ReleaseDC, SelectClipRgn, SelectObject, SetBkMode, SetStretchBltMode,
    SetTextColor, StretchBlt, UpdateWindow, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLORONCOLOR,
    DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, FW_SEMIBOLD, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, LoadCursorW, PostQuitMessage,
    RegisterClassExW, SetCursorPos, SetForegroundWindow, ShowWindow, TranslateMessage, IDC_CROSS,
    MSG, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONUP, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::screen::{Dib, Snapshot};
use super::select::{Point, Rect, Selection, Selector};
use crate::error::AppResult;

const CLASS: PCWSTR = w!("SnapterOverlay");
const HINT: &str =
    "Drag to take an area   \u{b7}   Click to take a window   \u{b7}   Enter: whole screen   \u{b7}   Esc: cancel";
/// The user didn't press a key for this one, so it says where it comes from.
const HINT_FOR_AGENT: &str =
    "An AI agent asks for a capture   \u{b7}   Drag: area   \u{b7}   Click: window   \u{b7}   Enter: whole screen   \u{b7}   Esc: cancel";

// Sizes at 100% scaling.
const FRAME: f64 = 2.0;
const TEXT_SIZE: f64 = 14.0;
const LABEL_HEIGHT: f64 = 26.0;
const HINT_HEIGHT: f64 = 38.0;
const HINT_TOP: f64 = 28.0;
const PANEL_DISTANCE: f64 = 22.0;
const CELL: f64 = 7.0;
/// Pixels across the magnifier. Odd, so the pointer's pixel is in the middle.
const CELLS: i32 = 17;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}
const ACCENT: COLORREF = rgb(0x8f, 0x74, 0xff);
const PANEL: COLORREF = rgb(0x20, 0x1c, 0x2b);
const PANEL_EDGE: COLORREF = rgb(0x5a, 0x52, 0x70);
const PANEL_TEXT: COLORREF = rgb(0xff, 0xff, 0xff);

/// Shows `shot` over the screens until the user picks something. None: they changed their mind.
/// `asked` is when the user asked for the capture, or an AI agent did (`for_agent`).
pub fn select(shot: Rc<Snapshot>, asked: Instant, for_agent: bool) -> AppResult<Option<Selection>> {
    let selector = Selector::new(
        shot.bounds,
        shot.monitors.clone(),
        shot.windows.clone(),
        shot.pointer,
    );
    let hint = if for_agent { HINT_FOR_AGENT } else { HINT };
    let canvas = Canvas::new(shot.clone(), hint)?;
    let look = Look::of(&selector, shot.bounds, &canvas);
    // Drawn before the window shows, so it never flashes empty.
    for area in look.areas() {
        canvas.compose(area, &look);
    }

    let window = Window::create(shot.bounds)?;
    OVERLAY.set(Some(Overlay {
        hwnd: window.0,
        bounds: shot.bounds,
        canvas,
        selector,
        look,
        outcome: None,
    }));
    window.show();
    log::info!("ready to pick after {} ms", asked.elapsed().as_millis());
    let mut message = MSG::default();
    // SAFETY: `message` outlives the loop. It ends with PostQuitMessage, or on an error (-1).
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    drop(window);
    Ok(OVERLAY.take().and_then(|o| o.outcome).flatten())
}

thread_local! {
    /// The overlay of this thread, for the window procedure.
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

struct Overlay {
    hwnd: HWND,
    bounds: Rect,
    canvas: Canvas,
    selector: Selector,
    /// What is on the window now.
    look: Look,
    /// Set once the user picked something (`Some`) or canceled (`None`).
    outcome: Option<Option<Selection>>,
}

impl Overlay {
    /// Redraws what changed since the last time.
    fn refresh(&mut self) {
        let look = Look::of(&self.selector, self.bounds, &self.canvas);
        let dirty = look.changes(&self.look);
        if dirty.is_empty() {
            return;
        }
        // SAFETY: the window belongs to this thread and its DC is released below.
        unsafe {
            let dc = GetDC(Some(self.hwnd));
            for area in &dirty {
                self.canvas.compose(*area, &look);
            }
            // Right after each other, so the parts appear together.
            for area in dirty {
                self.canvas.copy_to(dc, area);
            }
            ReleaseDC(Some(self.hwnd), dc);
        }
        self.look = look;
    }

    fn finish(&mut self, outcome: Option<Selection>) {
        if self.outcome.is_none() {
            self.outcome = Some(outcome);
            // SAFETY: a plain call; it ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
    }

    /// Esc or the right button: drops the drag, or else closes.
    fn back(&mut self) {
        if self.selector.abandon_press() {
            self.refresh();
        } else {
            self.finish(None);
        }
    }

    /// Returns whether the message is dealt with.
    fn handle(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        match message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                self.selector.move_to(self.point_of(lparam));
                match message {
                    WM_LBUTTONDOWN => {
                        self.selector.press();
                        // SAFETY: our own window. Releases reach it wherever they happen.
                        unsafe { SetCapture(self.hwnd) };
                    }
                    WM_LBUTTONUP => {
                        if let Some(selection) = self.selector.release() {
                            self.finish(Some(selection));
                            return true;
                        }
                    }
                    _ => {}
                }
                self.refresh();
            }
            WM_RBUTTONUP => self.back(),
            WM_KEYDOWN => self.key(wparam.0 as u16),
            // Another window came to the front (Alt+Tab, a security prompt), or the screens
            // changed: a window that covers everything must not stay.
            WM_ACTIVATE if wparam.0 as u32 & 0xffff == WA_INACTIVE => self.finish(None),
            WM_DISPLAYCHANGE | WM_CLOSE => self.finish(None),
            // Keep the size in pixels: it covers screens of different scaling.
            WM_DPICHANGED => {}
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                // SAFETY: our own window; BeginPaint and EndPaint come in a pair.
                unsafe {
                    let dc = BeginPaint(self.hwnd, &mut paint);
                    let r = paint.rcPaint;
                    let area = Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
                    // The canvas always has the whole frame: `refresh` keeps it up to date.
                    self.canvas.copy_to(dc, area);
                    let _ = EndPaint(self.hwnd, &paint);
                }
            }
            WM_ERASEBKGND => {}
            _ => return false,
        }
        true
    }

    fn key(&mut self, key: u16) {
        // SAFETY: plain calls without pointers.
        let step = if unsafe { GetKeyState(VK_SHIFT.0.into()) } < 0 {
            10
        } else {
            1
        };
        let nudge = |dx: i32, dy: i32| {
            let p = self.selector.pointer();
            // Moves the real pointer, and the message about that does the rest.
            let _ = unsafe { SetCursorPos(p.x + dx * step, p.y + dy * step) };
        };
        match windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(key) {
            VK_LEFT => nudge(-1, 0),
            VK_RIGHT => nudge(1, 0),
            VK_UP => nudge(0, -1),
            VK_DOWN => nudge(0, 1),
            VK_ESCAPE => self.back(),
            VK_RETURN => self.finish(Some(self.selector.screen())),
            _ => {}
        }
    }

    /// The pointer's place on the screens, from a mouse message.
    fn point_of(&self, lparam: LPARAM) -> Point {
        // Two signed 16-bit numbers.
        let (x, y) = (lparam.0 as i16, (lparam.0 >> 16) as i16);
        Point {
            x: i32::from(x) + self.bounds.x,
            y: i32::from(y) + self.bounds.y,
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Some calls above make Windows send another message before they return. The overlay is
    // borrowed then, and what those say (activation, capture) is dealt with here or not needed.
    let handled = OVERLAY.with(|cell| match cell.try_borrow_mut() {
        Ok(mut overlay) => match overlay.as_mut() {
            Some(overlay) if message == WM_CAPTURECHANGED => {
                // Something else took the mouse in the middle of a drag.
                if overlay.outcome.is_none() && overlay.selector.abandon_press() {
                    overlay.refresh();
                }
                true
            }
            Some(overlay) => overlay.handle(message, wparam, lparam),
            None => false,
        },
        Err(_) => false,
    });
    if handled {
        return LRESULT(if message == WM_ERASEBKGND { 1 } else { 0 });
    }
    // SAFETY: the default handling of a message for our own window.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// The window over all screens. Destroyed when dropped.
struct Window(HWND);

impl Window {
    fn create(bounds: Rect) -> AppResult<Self> {
        static REGISTER: Once = Once::new();
        // SAFETY: the class and its procedure are part of the program; the rest are plain values.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let cursor = LoadCursorW(None, IDC_CROSS)?;
            REGISTER.call_once(|| {
                RegisterClassExW(&WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(window_proc),
                    hInstance: instance.into(),
                    hCursor: cursor,
                    lpszClassName: CLASS,
                    ..Default::default()
                });
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("Snapter"),
                WS_POPUP,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            // No fade: it has to look as if the screen froze.
            let off = windows::core::BOOL::from(true);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const off).cast(),
                size_of_val(&off) as u32,
            );
            Ok(Self(hwnd))
        }
    }

    fn show(&self) {
        // SAFETY: calls on our own window.
        unsafe {
            let _ = ShowWindow(self.0, SW_SHOW);
            let _ = UpdateWindow(self.0);
            if !SetForegroundWindow(self.0).as_bool() || GetForegroundWindow() != self.0 {
                // Windows doesn't let every program take the keyboard. Joined to the program
                // that has it, we may, and Esc must work here.
                let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let own = GetCurrentThreadId();
                if front != 0 && front != own && AttachThreadInput(own, front, true).as_bool() {
                    let _ = BringWindowToTop(self.0);
                    let _ = SetForegroundWindow(self.0);
                    let _ = AttachThreadInput(own, front, false);
                }
            }
            let _ = SetFocus(Some(self.0));
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: our own window, on the thread that made it.
        unsafe {
            let _ = ReleaseCapture();
            let _ = ShowWindow(self.0, SW_HIDE);
            let _ = DestroyWindow(self.0);
        }
    }
}

/// Everything on the overlay besides the dimmed picture, in the window's coordinates.
#[derive(Debug, Clone, PartialEq)]
struct Look {
    target: Rect,
    /// The frame's outer edge.
    frame: Rect,
    frame_width: i32,
    /// The magnifier and the size below it.
    panel: Rect,
    label_height: i32,
    /// The pixel in the middle of the magnifier.
    pointer: Point,
    label: String,
    hint: Option<Rect>,
    text_size: i32,
}

impl Look {
    fn of(selector: &Selector, bounds: Rect, canvas: &Canvas) -> Self {
        let monitor = selector.monitor();
        let screen = monitor.rect.offset(-bounds.x, -bounds.y);
        let px = |size: f64| (size * monitor.scale).round() as i32;
        let pointer = Point {
            x: selector.pointer().x - bounds.x,
            y: selector.pointer().y - bounds.y,
        };
        let target = selector.target().rect.offset(-bounds.x, -bounds.y);
        let frame_width = px(FRAME).max(1);
        let everything = Rect::new(0, 0, bounds.width, bounds.height);

        let label_height = px(LABEL_HEIGHT);
        let side = px(CELL) * CELLS + 2;
        let panel = place_panel(
            pointer,
            (side, side - 1 + label_height),
            px(PANEL_DISTANCE),
            screen,
        );

        let text_size = px(TEXT_SIZE);
        // In the way while dragging, and it has done its job by then.
        let hint = (!selector.is_dragging())
            .then(|| {
                let width = canvas.hint_width(text_size) + 2 * px(18.0);
                Rect::new(
                    screen.x + (screen.width - width) / 2,
                    screen.y + px(HINT_TOP),
                    width,
                    px(HINT_HEIGHT),
                )
            })
            // Never over what is being pointed at.
            .filter(|hint| {
                !hint.inflate(px(24.0)).contains(pointer) && panel.intersect(hint).is_empty()
            });

        Self {
            target,
            frame: target.inflate(frame_width).intersect(&everything),
            frame_width,
            panel,
            label_height,
            pointer,
            label: format!("{} \u{d7} {}", target.width, target.height),
            hint,
            text_size,
        }
    }

    /// The areas where this is more than the dimmed picture.
    fn areas(&self) -> Vec<Rect> {
        merged([self.frame, self.panel].into_iter().chain(self.hint))
    }

    /// The areas to redraw to get from `old` to this.
    fn changes(&self, old: &Look) -> Vec<Rect> {
        let mut areas = Vec::new();
        if (self.target, self.frame_width) != (old.target, old.frame_width) {
            let lit = self.target.intersect(&old.target);
            if lit.is_empty() || self.frame_width != old.frame_width {
                areas.push(old.frame);
                areas.push(self.frame);
            } else {
                // What is lit before and after stays as it is. While dragging that is nearly all
                // of it, and it can be a whole screen.
                areas.extend(around(old.frame.union(&self.frame), lit));
            }
        }
        if (self.panel, self.pointer, &self.label) != (old.panel, old.pointer, &old.label) {
            areas.push(old.panel);
            areas.push(self.panel);
        }
        if self.hint != old.hint {
            areas.extend(old.hint);
            areas.extend(self.hint);
        }
        merged(areas)
    }
}

/// `outer` without `inner`, which is in it: what is above, below, left and right of that.
fn around(outer: Rect, inner: Rect) -> impl Iterator<Item = Rect> {
    let (top, left) = (inner.y - outer.y, inner.x - outer.x);
    let (bottom, right) = (
        outer.bottom() - inner.bottom(),
        outer.right() - inner.right(),
    );
    [
        Rect::new(outer.x, outer.y, outer.width, top),
        Rect::new(outer.x, inner.bottom(), outer.width, bottom),
        Rect::new(outer.x, inner.y, left, inner.height),
        Rect::new(inner.right(), inner.y, right, inner.height),
    ]
    .into_iter()
    .filter(|r| !r.is_empty())
}

/// Overlapping areas in one go: nothing is drawn twice, and nothing is on the screen half done in
/// between.
fn merged(areas: impl IntoIterator<Item = Rect>) -> Vec<Rect> {
    let mut merged: Vec<Rect> = Vec::new();
    for mut area in areas {
        while let Some(i) = merged.iter().position(|m| !m.intersect(&area).is_empty()) {
            area = area.union(&merged.swap_remove(i));
        }
        merged.push(area);
    }
    merged
}

/// Below and to the right of the pointer, or on the other side where that runs off the screen.
fn place_panel(pointer: Point, (width, height): (i32, i32), distance: i32, screen: Rect) -> Rect {
    let mut at = Rect::new(pointer.x + distance, pointer.y + distance, width, height);
    if at.right() > screen.right() {
        at.x = pointer.x - distance - width;
    }
    if at.bottom() > screen.bottom() {
        at.y = pointer.y - distance - height;
    }
    at
}

/// The picture, its dimmed copy, and a third one to put the next frame together on.
struct Canvas {
    shot: Rc<Snapshot>,
    hint: &'static str,
    dim: Dib,
    back: Dib,
    /// One per text size: screens can have different scaling.
    fonts: RefCell<Vec<Font>>,
}

struct Font {
    size: i32,
    handle: HFONT,
    hint_width: i32,
}

impl Canvas {
    fn new(shot: Rc<Snapshot>, hint: &'static str) -> AppResult<Self> {
        let (width, height) = (shot.image.width(), shot.image.height());
        let mut dim = Dib::new(width, height)?;
        let mut back = Dib::new(width, height)?;
        darken(shot.image.pixels(), dim.pixels_mut(), back.pixels_mut());
        Ok(Self {
            shot,
            hint,
            dim,
            back,
            fonts: RefCell::new(Vec::new()),
        })
    }

    fn area(&self) -> Rect {
        Rect::new(0, 0, self.back.width(), self.back.height())
    }

    /// Puts `area` of the frame together, everything in it included.
    fn compose(&self, area: Rect, look: &Look) {
        let dc = self.back.dc();
        // SAFETY: all of these draw on our own bitmaps.
        unsafe {
            SelectClipRgn(dc, None);
            IntersectClipRect(dc, area.x, area.y, area.right(), area.bottom());
            SetBkMode(dc, TRANSPARENT);
        }
        copy(dc, area, self.dim.dc());
        copy(dc, look.target.intersect(&area), self.shot.image.dc());
        fill_ring(dc, look.frame, look.frame_width, ACCENT);
        if let Some(hint) = look.hint.filter(|h| !h.intersect(&area).is_empty()) {
            self.draw_box(hint);
            self.draw_text(self.hint, hint, look.text_size);
        }
        if !look.panel.intersect(&area).is_empty() {
            self.draw_box(look.panel);
            self.draw_magnifier(look);
            let mut label = look.panel;
            label.y = label.bottom() - look.label_height;
            label.height = look.label_height;
            self.draw_text(&look.label, label, look.text_size);
        }
    }

    fn copy_to(&self, window: HDC, area: Rect) {
        copy(window, area, self.back.dc());
    }

    fn draw_box(&self, area: Rect) {
        fill(self.back.dc(), area, PANEL);
        fill_ring(self.back.dc(), area, 1, PANEL_EDGE);
    }

    /// The pixels around the pointer, enlarged, to place an edge exactly.
    fn draw_magnifier(&self, look: &Look) {
        let dc = self.back.dc();
        let cell = (look.panel.width - 2) / CELLS;
        let (left, top) = (look.panel.x + 1, look.panel.y + 1);
        // The pixels shown, without those past the edge of the picture.
        let around = Rect::new(
            look.pointer.x - CELLS / 2,
            look.pointer.y - CELLS / 2,
            CELLS,
            CELLS,
        );
        let seen = around.intersect(&self.area());
        // SAFETY: draws from one of our bitmaps to another.
        unsafe {
            SetStretchBltMode(dc, COLORONCOLOR);
            let _ = StretchBlt(
                dc,
                left + (seen.x - around.x) * cell,
                top + (seen.y - around.y) * cell,
                seen.width * cell,
                seen.height * cell,
                Some(self.shot.image.dc()),
                seen.x,
                seen.y,
                seen.width,
                seen.height,
                SRCCOPY,
            );
        }
        let middle = CELLS / 2 * cell;
        let center = Rect::new(left + middle, top + middle, cell, cell);
        fill_ring(dc, center.inflate(2), 1, PANEL);
        fill_ring(dc, center.inflate(1), 1, PANEL_TEXT);
    }

    fn draw_text(&self, text: &str, area: Rect, size: i32) {
        self.with_font(size, |dc, _| {
            // SAFETY: draws on our own bitmap.
            unsafe { SetTextColor(dc, PANEL_TEXT) };
            text_out(dc, text, area, DT_CENTER | DT_VCENTER);
        });
    }

    fn hint_width(&self, size: i32) -> i32 {
        self.with_font(size, |_, font| font.hint_width)
    }

    /// Runs `f` with the font of this size (in pixels) selected.
    fn with_font<T>(&self, size: i32, f: impl FnOnce(HDC, &Font) -> T) -> T {
        let dc = self.back.dc();
        let mut fonts = self.fonts.borrow_mut();
        let i = fonts
            .iter()
            .position(|f| f.size == size)
            .unwrap_or_else(|| {
                fonts.push(Font::new(dc, size, self.hint));
                fonts.len() - 1
            });
        // SAFETY: the font lives as long as `self`, and isn't selected after this.
        unsafe {
            let previous = SelectObject(dc, fonts[i].handle.into());
            let result = f(dc, &fonts[i]);
            SelectObject(dc, previous);
            result
        }
    }
}

/// Writes a dimmed copy of `from` to both others. On a few threads, because this is several million
/// pixels and the user is waiting for the overlay.
fn darken(from: &[u32], dim: &mut [u32], back: &mut [u32]) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let part = from.len().div_ceil(threads).max(1);
    let parts = from
        .chunks(part)
        .zip(dim.chunks_mut(part))
        .zip(back.chunks_mut(part));
    std::thread::scope(|scope| {
        for ((from, dim), back) in parts {
            scope.spawn(move || {
                for ((from, dim), back) in from.iter().zip(dim).zip(back) {
                    // 9/16 of the brightness, all three colors at once.
                    *dim = ((from >> 1) & 0x7f_7f7f) + ((from >> 4) & 0x0f_0f0f);
                    *back = *dim;
                }
            });
        }
    });
}

impl Font {
    fn new(dc: HDC, size: i32, hint: &str) -> Self {
        // SAFETY: plain values and a string that is part of the program.
        let handle = unsafe {
            CreateFontW(
                -size,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        // SAFETY: as in `with_font`.
        let hint_width = unsafe {
            let previous = SelectObject(dc, handle.into());
            let width = text_out(dc, hint, Rect::default(), DT_CALCRECT);
            SelectObject(dc, previous);
            width
        };
        Self {
            size,
            handle,
            hint_width,
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: ours, and not selected anywhere.
        let _ = unsafe { DeleteObject(self.handle.into()) };
    }
}

/// Draws one line of text and returns how wide its rectangle is (with `DT_CALCRECT`, how wide
/// the text is, without drawing it).
fn text_out(dc: HDC, text: &str, area: Rect, format: DRAW_TEXT_FORMAT) -> i32 {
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

/// Copies `area` from the same place on another bitmap.
fn copy(to: HDC, area: Rect, from: HDC) {
    if area.is_empty() {
        return;
    }
    // SAFETY: GDI checks both DCs and clips to them.
    let _ = unsafe {
        BitBlt(
            to,
            area.x,
            area.y,
            area.width,
            area.height,
            Some(from),
            area.x,
            area.y,
            SRCCOPY,
        )
    };
}

fn fill(dc: HDC, area: Rect, color: COLORREF) {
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
fn fill_ring(dc: HDC, area: Rect, width: i32, color: COLORREF) {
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

fn to_win(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::select::{Monitor, WindowInfo};
    use super::*;

    /// Two screens, the right one at 200%, with one window. The picture is a gradient.
    fn snapshot() -> Rc<Snapshot> {
        let bounds = Rect::new(-100, 0, 1700, 900);
        let mut image = Dib::new(bounds.width, bounds.height).unwrap();
        for (i, p) in image.pixels_mut().iter_mut().enumerate() {
            *p = 0x40_4040 + (i as u32 % 1700) / 16 + (((i as u32 / 1700) / 8) << 8);
        }
        Rc::new(Snapshot {
            bounds,
            monitors: vec![
                Monitor {
                    rect: Rect::new(-100, 0, 900, 900),
                    scale: 1.0,
                },
                Monitor {
                    rect: Rect::new(800, 0, 800, 900),
                    scale: 2.0,
                },
            ],
            windows: vec![WindowInfo {
                rect: Rect::new(0, 200, 300, 300),
                title: "Window".into(),
            }],
            pointer: Point { x: 100, y: 300 },
            image,
        })
    }

    fn selector(shot: &Snapshot) -> Selector {
        Selector::new(
            shot.bounds,
            shot.monitors.clone(),
            shot.windows.clone(),
            shot.pointer,
        )
    }

    #[test]
    fn lights_up_the_target_and_dims_the_rest() {
        let shot = snapshot();
        let canvas = Canvas::new(shot.clone(), HINT).unwrap();
        let look = Look::of(&selector(&shot), shot.bounds, &canvas);
        assert_eq!(look.target, Rect::new(100, 200, 300, 300));
        assert_eq!(look.label, "300 \u{d7} 300");
        canvas.compose(canvas.area(), &look);

        let at = |dib: &Dib, x: usize, y: usize| dib.pixels()[y * 1700 + x] & 0xff_ffff;
        assert_eq!(at(&canvas.back, 110, 210), at(&shot.image, 110, 210), "lit");
        assert_eq!(at(&canvas.back, 50, 600), at(&canvas.dim, 50, 600));
        assert!(
            at(&canvas.dim, 50, 600) < at(&shot.image, 50, 600),
            "dimmed"
        );
        let accent = 0x8f_74ff;
        assert_eq!(at(&canvas.back, 99, 300), accent, "the frame is outside");
        assert_eq!(at(&canvas.back, 100, 480), at(&shot.image, 100, 480));
    }

    /// Redrawing only what changed must give the same picture as drawing all of it.
    #[test]
    fn partial_redraws_leave_nothing_behind() {
        let shot = snapshot();
        let canvas = Canvas::new(shot.clone(), HINT).unwrap();
        let mut selector = selector(&shot);
        let mut look = Look::of(&selector, shot.bounds, &canvas);
        // The first frame, on a canvas that starts as the dimmed picture.
        for area in look.areas() {
            canvas.compose(area, &look);
        }
        let first = canvas.back.pixels().to_vec();
        canvas.compose(canvas.area(), &look);
        assert!(first == canvas.back.pixels(), "the first frame");

        let path = [
            (120, 310),  // still over the window
            (500, 700),  // over the desktop
            (300, 40),   // at the hint, which gets out of the way
            (1300, 400), // the other screen, with other sizes
            (1590, 890), // a corner: the panel flips
            (-100, 0),   // past the picture's edge in the magnifier
        ];
        for (step, (x, y)) in path.into_iter().enumerate() {
            selector.move_to(Point { x, y });
            if step == 2 {
                selector.press();
            }
            let next = Look::of(&selector, shot.bounds, &canvas);
            for area in next.changes(&look) {
                canvas.compose(area, &next);
            }
            let partial = canvas.back.pixels().to_vec();
            canvas.compose(canvas.area(), &next);
            let same = partial
                .iter()
                .zip(canvas.back.pixels())
                .all(|(a, b)| a & 0xff_ffff == b & 0xff_ffff);
            assert!(same, "at step {step}");
            assert_eq!(selector.is_dragging(), step > 2);
            assert_eq!(next.hint.is_some(), step < 2);
            look = next;
        }
    }

    /// The same with many drags and windows, also at the edges, where the frame is on the target.
    /// And a small step of a large drag redraws little of it.
    #[test]
    fn redraws_only_what_a_drag_changes() {
        let shot = snapshot();
        let canvas = Canvas::new(shot.clone(), HINT).unwrap();
        let mut seed = 7u32;
        let mut random = |below: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % below as u32) as i32
        };
        let mut selector = selector(&shot);
        let mut look = Look::of(&selector, shot.bounds, &canvas);
        canvas.compose(canvas.area(), &look);
        for step in 0..120 {
            let at = selector.pointer();
            let to = if step % 3 == 0 {
                Point {
                    x: random(1704) - 102,
                    y: random(904) - 2,
                }
            } else {
                Point {
                    x: at.x + random(13) - 6,
                    y: at.y + random(13) - 6,
                }
            };
            match step % 12 {
                2 => selector.press(),
                11 => {
                    selector.abandon_press();
                }
                _ => {}
            }
            selector.move_to(to);
            let next = Look::of(&selector, shot.bounds, &canvas);
            for area in next.changes(&look) {
                canvas.compose(area, &next);
            }
            let partial = canvas.back.pixels().to_vec();
            canvas.compose(canvas.area(), &next);
            let same = partial
                .iter()
                .zip(canvas.back.pixels())
                .all(|(a, b)| a & 0xff_ffff == b & 0xff_ffff);
            assert!(same, "at step {step}: {look:?} to {next:?}");
            look = next;
        }

        selector.abandon_press();
        selector.move_to(Point { x: -100, y: 0 });
        selector.press();
        let mut drag = |x, y| {
            selector.move_to(Point { x, y });
            Look::of(&selector, shot.bounds, &canvas)
        };
        let (before, after) = (drag(600, 700), drag(604, 703));
        let redrawn: i32 = after
            .changes(&before)
            .iter()
            .map(|r| r.width * r.height)
            .sum();
        let lit = after.target.width * after.target.height;
        assert!(redrawn * 5 < lit, "{redrawn} of {lit} pixels");
    }

    #[test]
    fn the_panel_stays_on_its_screen() {
        let screen = Rect::new(0, 0, 1000, 800);
        let place = |x, y| place_panel(Point { x, y }, (120, 150), 20, screen);
        assert_eq!(place(100, 100), Rect::new(120, 120, 120, 150));
        assert_eq!(place(990, 100), Rect::new(850, 120, 120, 150));
        assert_eq!(place(990, 790), Rect::new(850, 620, 120, 150));
    }

    /// An overlay on a window that is never shown. The window goes last.
    fn overlay() -> (Overlay, Window) {
        let shot = snapshot();
        let selector = selector(&shot);
        let canvas = Canvas::new(shot.clone(), HINT).unwrap();
        let look = Look::of(&selector, shot.bounds, &canvas);
        let window = Window::create(shot.bounds).unwrap();
        let overlay = Overlay {
            hwnd: window.0,
            bounds: shot.bounds,
            canvas,
            selector,
            look,
            outcome: None,
        };
        (overlay, window)
    }

    impl Overlay {
        /// A mouse message at this place on the screens.
        fn mouse(&mut self, message: u32, x: i32, y: i32) {
            let (x, y) = (x - self.bounds.x, y - self.bounds.y);
            let at = LPARAM((y as isize) << 16 | (x as u16) as isize);
            assert!(self.handle(message, WPARAM(0), at));
        }

        fn press_key(&mut self, key: u16) {
            assert!(self.handle(WM_KEYDOWN, WPARAM(key.into()), LPARAM(0)));
        }

        /// What was picked, if the user is done.
        fn picked(&self) -> Option<Option<Rect>> {
            let outcome = self.outcome.as_ref()?;
            Some(outcome.as_ref().map(|selection| selection.rect))
        }
    }

    #[test]
    fn a_click_a_drag_and_enter_pick_something() {
        let (mut overlay, _window) = overlay();
        overlay.mouse(WM_LBUTTONUP, 100, 300);
        assert_eq!(overlay.picked(), None, "it was pressed before all this");
        overlay.mouse(WM_LBUTTONDOWN, 100, 300);
        assert_eq!(overlay.picked(), None);
        overlay.mouse(WM_LBUTTONUP, 101, 300);
        assert_eq!(overlay.picked(), Some(Some(Rect::new(0, 200, 300, 300))));

        let (mut overlay, _window) = self::overlay();
        overlay.mouse(WM_LBUTTONDOWN, -100, 0);
        overlay.mouse(WM_MOUSEMOVE, 199, 99);
        assert_eq!(overlay.look.target, Rect::new(0, 0, 300, 100), "it is lit");
        overlay.mouse(WM_LBUTTONUP, 199, 99);
        assert_eq!(overlay.picked(), Some(Some(Rect::new(-100, 0, 300, 100))));

        let (mut overlay, _window) = self::overlay();
        overlay.mouse(WM_MOUSEMOVE, 1000, 10);
        overlay.press_key(b'A'.into());
        assert_eq!(overlay.picked(), None);
        overlay.press_key(VK_RETURN.0);
        assert_eq!(overlay.picked(), Some(Some(Rect::new(800, 0, 800, 900))));
        // It is decided: nothing that comes after changes it.
        overlay.press_key(VK_ESCAPE.0);
        assert_eq!(overlay.picked(), Some(Some(Rect::new(800, 0, 800, 900))));
    }

    #[test]
    fn going_back_drops_the_drag_first_and_then_closes() {
        type Back = fn(&mut Overlay);
        let backs: [Back; 2] = [
            |overlay| overlay.press_key(VK_ESCAPE.0),
            |overlay| overlay.mouse(WM_RBUTTONUP, 500, 700),
        ];
        for back in backs {
            let (mut overlay, _window) = overlay();
            overlay.mouse(WM_LBUTTONDOWN, 100, 300);
            overlay.mouse(WM_MOUSEMOVE, 500, 700);
            assert!(overlay.selector.is_dragging());
            back(&mut overlay);
            assert!(!overlay.selector.is_dragging());
            assert_eq!(overlay.picked(), None, "it is still there");
            back(&mut overlay);
            assert_eq!(overlay.picked(), Some(None));
        }
    }

    /// It covers every screen, so it must never stay when something else needs them.
    #[test]
    fn it_closes_when_it_is_in_the_way() {
        for (message, wparam) in [
            (WM_ACTIVATE, WA_INACTIVE as usize),
            // The upper half says that the window is minimized.
            (WM_ACTIVATE, 0x1_0000 | WA_INACTIVE as usize),
            (WM_DISPLAYCHANGE, 32),
            (WM_CLOSE, 0),
        ] {
            let (mut overlay, _window) = overlay();
            // Also in the middle of a drag.
            overlay.mouse(WM_LBUTTONDOWN, 100, 300);
            overlay.mouse(WM_MOUSEMOVE, 500, 700);
            assert!(overlay.handle(message, WPARAM(wparam), LPARAM(0)));
            assert_eq!(overlay.picked(), Some(None), "{message} {wparam}");
        }
        let (mut overlay, _window) = overlay();
        // It got the keyboard, or is on a screen with other scaling.
        assert!(!overlay.handle(WM_ACTIVATE, WPARAM(1), LPARAM(0)));
        assert!(overlay.handle(WM_DPICHANGED, WPARAM(0), LPARAM(0)));
        assert!(overlay.handle(WM_PAINT, WPARAM(0), LPARAM(0)));
        assert_eq!(overlay.picked(), None);
    }

    #[test]
    fn messages_reach_the_overlay_of_their_thread() {
        let (overlay, window) = overlay();
        // SAFETY: a window of this thread, and messages without pointers.
        let send = |message| unsafe { window_proc(window.0, message, WPARAM(0), LPARAM(0)).0 };
        let look = |f: fn(&mut Overlay) -> bool| {
            OVERLAY.with(|cell| f(cell.borrow_mut().as_mut().unwrap()))
        };
        assert_eq!(send(WM_ERASEBKGND), 0, "there is none yet");

        OVERLAY.set(Some(overlay));
        assert_eq!(send(WM_ERASEBKGND), 1, "it draws all of itself");
        OVERLAY.with(|cell| {
            let _busy = cell.borrow_mut();
            assert_eq!(send(WM_ERASEBKGND), 0, "it is in the middle of something");
        });

        look(|overlay| {
            overlay.mouse(WM_LBUTTONDOWN, 100, 300);
            overlay.mouse(WM_MOUSEMOVE, 500, 700);
            overlay.selector.is_dragging()
        });
        send(WM_CAPTURECHANGED);
        assert!(look(
            |overlay| !overlay.selector.is_dragging() && overlay.outcome.is_none()
        ));
        send(WM_CAPTURECHANGED);
        send(WM_CLOSE);
        assert!(look(|overlay| overlay.picked() == Some(None)));
        drop(window);
        OVERLAY.take();
    }

    #[test]
    fn places_left_of_the_window_are_negative() {
        let (overlay, _window) = overlay();
        // Two signed 16-bit numbers: -5 and -3.
        let at = overlay.point_of(LPARAM(0xfffd_fffb));
        assert_eq!(at, Point { x: -105, y: -3 });
    }
}
