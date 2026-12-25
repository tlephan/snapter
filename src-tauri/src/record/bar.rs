//! What is on the screen around a recording: the bar with the buttons, a frame around the area,
//! and the numbers that count down. Plain Win32 windows drawn with GDI, like the overlay.
//!
//! Windows leaves them out of every picture of the screen, so they are not in the video, also when
//! they are over the area. The bar must not take the keyboard while something is recorded: the
//! user is working with another program then.

use std::cell::RefCell;
use std::sync::Once;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CombineRgn, CreateRectRgn, DeleteObject, EndPaint, InvalidateRect,
    ScreenToClient, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, DT_CALCRECT, DT_CENTER,
    DT_VCENTER, FW_NORMAL, FW_SEMIBOLD, HDC, HFONT, PAINTSTRUCT, RGN_DIFF, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VIRTUAL_KEY, VK_ESCAPE, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetForegroundWindow,
    GetMessageW, GetWindowRect, LoadCursorW, PostQuitMessage, RegisterClassExW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, TranslateMessage, HTCAPTION, HTCLIENT, HWND_TOPMOST, IDC_ARROW,
    LWA_ALPHA, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WDA_EXCLUDEFROMCAPTURE,
    WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT, WM_QUERYENDSESSION, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::clock::{Time, SECOND};
use super::recorder::Options;
use super::Finished;
use crate::capture::{Monitor, Rect};
use crate::error::AppResult;
use crate::platform::overlay::take_keyboard;
use crate::platform::paint::{
    fill, fill_ring, font, rgb, text_out, ACCENT, PANEL, PANEL_EDGE, PANEL_TEXT,
};
use crate::platform::screen::{from_win, monitors, Dib};

const CLASS: PCWSTR = w!("SnapterRecording");
/// Not in `windows` yet: the pointer left the window.
const WM_MOUSELEAVE: u32 = 0x02a3;
/// Milliseconds between two looks at what the recording does.
const TICK: u32 = 50;

// Sizes at 100% scaling.
const HEIGHT: f64 = 44.0;
const MARGIN: f64 = 6.0;
const PADDING: f64 = 12.0;
const GAP: f64 = 4.0;
const TEXT_SIZE: f64 = 14.0;
const GLYPH_SIZE: f64 = 15.0;
const GLYPH_GAP: f64 = 8.0;
const DISTANCE: f64 = 14.0;
const FRAME: f64 = 3.0;
const COUNT_SIDE: f64 = 132.0;
const COUNT_TEXT: f64 = 84.0;

const RED: COLORREF = rgb(0xff, 0x5a, 0x5f);
const QUIET: COLORREF = rgb(0xa8, 0xa0, 0xba);
const HOVER: COLORREF = rgb(0x38, 0x32, 0x49);
const RECORD: COLORREF = rgb(0xc6, 0x2f, 0x3a);
const RECORD_HOVER: COLORREF = rgb(0xde, 0x3d, 0x49);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The user chooses what is to be heard, and starts it.
    Ready,
    /// This many seconds before it starts.
    Countdown(u8),
    Running,
    Paused,
    /// The file is being completed.
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Record,
    Sound,
    Microphone,
    Pointer,
    Cancel,
    Pause,
    Resume,
    Stop,
    Discard,
}

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub phase: Phase,
    pub options: Options,
    /// Whole seconds.
    pub elapsed: i64,
}

/// What the bar controls (`Session` in `mod.rs`).
pub trait Model {
    fn view(&self) -> View;
    fn press(&mut self, action: Action);
    /// Called all the time. Returns whether it is over, and the bar can go.
    fn tick(&mut self) -> bool;
    /// Windows shuts down: completes the file now, whatever the user was doing.
    fn end_now(&mut self);
    /// What became of it, and whether the user doesn't want it. None: they never began.
    fn outcome(self: Box<Self>) -> AppResult<Option<(Finished, bool)>>;
}

/// Shows the bar for a recording of `area` until that is over. The thread must see real pixels.
pub fn run(area: Rect, model: Box<dyn Model>) -> AppResult<Box<dyn Model>> {
    let monitor = monitor_of(area, &monitors());
    let before = front();
    let frame = Window::create(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)?;
    let count = Window::create(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)?;
    let window = Window::create(0)?;
    let look = Look::new(monitor.scale)?;
    let view = model.view();
    let mut bar = Bar {
        hwnd: window.0,
        count: count.0,
        area,
        monitor,
        parts: Vec::new(),
        look,
        view,
        model,
        hovered: None,
        pressed: None,
        focus: Some(Action::Record),
        was_moved: false,
        before,
    };
    bar.frame_area(frame.0);
    bar.arrange();
    BAR.set(Some(bar));
    take_keyboard(window.0);
    let mut message = MSG::default();
    // SAFETY: `message` outlives the loop. It ends with PostQuitMessage, or on an error (-1). The
    // timer goes with its window.
    unsafe {
        SetTimer(Some(window.0), 1, TICK, None);
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    let bar = BAR.take();
    drop((window, count, frame));
    bar.map(|bar| bar.model)
        .ok_or_else(|| windows::core::Error::empty().into())
}

thread_local! {
    /// The bar of this thread, for the window procedure.
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

struct Bar {
    hwnd: HWND,
    count: HWND,
    area: Rect,
    monitor: Monitor,
    look: Look,
    /// What is on the bar now.
    view: View,
    parts: Vec<Part>,
    model: Box<dyn Model>,
    hovered: Option<Action>,
    pressed: Option<Action>,
    /// The button that Enter presses.
    focus: Option<Action>,
    /// The user put the bar somewhere else.
    was_moved: bool,
    /// The window that had the keyboard before. It gets it back.
    before: HWND,
}

impl Bar {
    /// Puts the frame around the area. It is outside of it, so it covers nothing.
    fn frame_area(&self, frame: HWND) {
        let width = self.look.px(FRAME);
        let outer = self.area.inflate(width);
        // SAFETY: our own window, and regions made here. The last one belongs to the window then.
        unsafe {
            let region = CreateRectRgn(0, 0, outer.width, outer.height);
            let hole = CreateRectRgn(width, width, outer.width - width, outer.height - width);
            CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
            SetWindowRgn(frame, Some(region), false);
        }
        place(frame, outer);
    }

    /// Lays the bar out for what it shows now, and puts it in its place.
    fn arrange(&mut self) {
        let (size, parts) = layout(&self.view, &self.look);
        self.parts = parts;
        let now = window_rect(self.hwnd);
        let at = if self.was_moved {
            let middle = now.x + now.width / 2;
            let at = Rect::new(middle - size.0 / 2, now.y, size.0, size.1);
            keep_inside(at, self.monitor.rect)
        } else {
            place_bar(size, self.area, self.monitor.rect, self.look.px(DISTANCE))
        };
        place(self.hwnd, at);
        self.show_count();
        redraw(self.hwnd);
    }

    fn show_count(&self) {
        if let Phase::Countdown(_) = self.view.phase {
            let side = self.look.px(COUNT_SIDE);
            let middle = Rect::new(
                self.area.x + (self.area.width - side) / 2,
                self.area.y + (self.area.height - side) / 2,
                side,
                side,
            );
            place(self.count, middle);
            redraw(self.count);
        } else {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(self.count, SW_HIDE) };
        }
    }

    fn update(&mut self) {
        let view = self.model.view();
        if view == self.view {
            return;
        }
        let begins = self.view.phase == Phase::Ready && view.phase != Phase::Ready;
        self.view = view;
        self.arrange();
        if begins {
            self.focus = None;
            // SAFETY: a plain call. It fails if the window is gone.
            let _ = unsafe { SetForegroundWindow(self.before) };
        }
    }

    fn press(&mut self, action: Action) {
        self.model.press(action);
        self.update();
    }

    fn button_at(&self, x: i32, y: i32) -> Option<Action> {
        self.parts.iter().find_map(|part| {
            let action = part.action?;
            let at = crate::capture::Point { x, y };
            part.rect.contains(at).then_some(action)
        })
    }

    fn hover(&mut self, action: Option<Action>) {
        if action != self.hovered {
            self.hovered = action;
            redraw(self.hwnd);
        }
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        // It only has the keyboard before the recording.
        let buttons: Vec<Action> = self.parts.iter().filter_map(|part| part.action).collect();
        let step = |by: usize| {
            let at = buttons.iter().position(|b| Some(*b) == self.focus);
            at.map_or(0, |at| (at + by) % buttons.len())
        };
        match key {
            VK_ESCAPE => self.press(Action::Cancel),
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.focus {
                    self.press(action);
                }
            }
            VK_TAB | VK_RIGHT | VK_LEFT if !buttons.is_empty() => {
                let by = if key == VK_LEFT { buttons.len() - 1 } else { 1 };
                self.focus = Some(buttons[step(by)]);
                redraw(self.hwnd);
            }
            _ => {}
        }
    }

    /// Returns the answer to a message, if it is dealt with.
    fn handle(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        // Two signed 16-bit numbers.
        let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
        match message {
            WM_TIMER => {
                if self.model.tick() {
                    // SAFETY: a plain call; it ends this thread's message loop.
                    unsafe { PostQuitMessage(0) };
                }
                self.update();
            }
            WM_NCHITTEST => {
                // Everything besides the buttons can be used to move the bar.
                let mut at = POINT { x, y };
                // SAFETY: `at` outlives the call.
                let _ = unsafe { ScreenToClient(self.hwnd, &mut at) };
                let is_button = self.button_at(at.x, at.y).is_some();
                return Some(if is_button { HTCLIENT } else { HTCAPTION } as isize);
            }
            WM_EXITSIZEMOVE => self.was_moved = true,
            WM_MOUSEMOVE => {
                self.hover(self.button_at(x, y));
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `track` outlives the call.
                let _ = unsafe { TrackMouseEvent(&mut track) };
            }
            WM_MOUSELEAVE => {
                self.pressed = None;
                self.hover(None);
            }
            WM_LBUTTONDOWN => self.pressed = self.button_at(x, y),
            WM_LBUTTONUP => {
                let pressed = self.pressed.take();
                if let Some(action) = self.button_at(x, y).filter(|a| Some(*a) == pressed) {
                    self.press(action);
                }
            }
            WM_KEYDOWN if self.view.phase == Phase::Ready => self.key(VIRTUAL_KEY(wparam.0 as u16)),
            WM_MOUSEACTIVATE if self.view.phase != Phase::Ready => {
                return Some(MA_NOACTIVATE as isize)
            }
            WM_CLOSE => self.press(match self.view.phase {
                Phase::Ready | Phase::Countdown(_) => Action::Cancel,
                _ => Action::Stop,
            }),
            WM_DISPLAYCHANGE => {
                self.monitor = monitor_of(self.area, &monitors());
                self.arrange();
            }
            // Keep the size: it goes with the screen that is recorded.
            WM_DPICHANGED => {}
            WM_QUERYENDSESSION => return Some(1),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    self.model.end_now();
                }
            }
            _ => return None,
        }
        Some(0)
    }

    fn paint(&self, hwnd: HWND) {
        let mut paint = PAINTSTRUCT::default();
        // SAFETY: our own window; BeginPaint and EndPaint come in a pair.
        unsafe {
            let dc = BeginPaint(hwnd, &mut paint);
            let size = window_rect(hwnd);
            let all = Rect::new(0, 0, size.width, size.height);
            if hwnd == self.hwnd {
                self.paint_off_screen(dc, all, |to| {
                    let shown = Shown {
                        hovered: self.hovered,
                        focus: self.focus,
                    };
                    draw(to, all, &self.parts, &shown, &self.look);
                });
            } else if hwnd == self.count {
                self.paint_off_screen(dc, all, |to| {
                    draw_count(to, all, self.view.phase, &self.look);
                });
            } else {
                fill(dc, all, ACCENT);
            }
            let _ = EndPaint(hwnd, &paint);
        }
    }

    /// So nothing flickers.
    fn paint_off_screen(&self, window: HDC, all: Rect, draw: impl FnOnce(HDC)) {
        let Ok(image) = Dib::new(all.width, all.height) else {
            return;
        };
        draw(image.dc());
        // SAFETY: GDI checks both DCs and clips to them.
        let _ = unsafe {
            BitBlt(
                window,
                0,
                0,
                all.width,
                all.height,
                Some(image.dc()),
                0,
                0,
                SRCCOPY,
            )
        };
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Some calls above make Windows send another message before they return. The bar is borrowed
    // then, and the usual handling does for those.
    let answer = BAR.with(|cell| {
        let mut bar = cell.try_borrow_mut().ok()?;
        let bar = bar.as_mut()?;
        match message {
            WM_PAINT => {
                bar.paint(hwnd);
                Some(0)
            }
            WM_ERASEBKGND => Some(1),
            _ if hwnd == bar.hwnd => bar.handle(message, wparam, lparam),
            _ => None,
        }
    });
    match answer {
        Some(answer) => LRESULT(answer),
        // SAFETY: the default handling of a message for our own window.
        None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// One of the windows. Destroyed when dropped.
struct Window(HWND);

impl Window {
    /// A window that isn't shown yet, with these extended styles besides the usual ones.
    fn create(style: u32) -> AppResult<Self> {
        static REGISTER: Once = Once::new();
        // SAFETY: the class and its procedure are part of the program; the rest are plain values.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let cursor = LoadCursorW(None, IDC_ARROW)?;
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
            let mut all_styles = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            all_styles.0 |= style;
            let hwnd = CreateWindowExW(
                all_styles,
                CLASS,
                w!("Snapter recording"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            if style & WS_EX_LAYERED.0 != 0 {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            }
            if let Err(err) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
                // Windows 10 before 2004.
                log::warn!("the recording bar may be in the video: {err}");
            }
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            );
            Ok(Self(hwnd))
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: our own window, on the thread that made it.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

fn front() -> HWND {
    // SAFETY: a plain call.
    unsafe { GetForegroundWindow() }
}

/// Moves a window there and shows it, above all others.
fn place(hwnd: HWND, at: Rect) {
    // SAFETY: our own window.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            at.x,
            at.y,
            at.width,
            at.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn redraw(hwnd: HWND) {
    // SAFETY: our own window.
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

fn window_rect(hwnd: HWND) -> Rect {
    let mut rect = Default::default();
    // SAFETY: `rect` outlives the call.
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    from_win(rect)
}

/// The screen that most of the area is on.
fn monitor_of(area: Rect, monitors: &[Monitor]) -> Monitor {
    let shared = |m: &&Monitor| {
        let r = m.rect.intersect(&area);
        i64::from(r.width) * i64::from(r.height)
    };
    monitors
        .iter()
        .max_by_key(shared)
        .cloned()
        .unwrap_or(Monitor {
            rect: area,
            scale: 1.0,
        })
}

/// Below the area, or above it, or else over its lower edge.
fn place_bar((width, height): (i32, i32), area: Rect, screen: Rect, distance: i32) -> Rect {
    let x = area.x + (area.width - width) / 2;
    let (below, above) = (area.bottom() + distance, area.y - distance - height);
    let y = if below + height + distance <= screen.bottom() {
        below
    } else if above >= screen.y + distance {
        above
    } else {
        // Clear of the taskbar, which is as high as this at most.
        area.bottom().min(screen.bottom() - height - distance) - height - distance
    };
    keep_inside(Rect::new(x, y, width, height), screen)
}

fn keep_inside(at: Rect, screen: Rect) -> Rect {
    Rect {
        x: at.x.min(screen.right() - at.width).max(screen.x),
        y: at.y.min(screen.bottom() - at.height).max(screen.y),
        ..at
    }
}

/// Fonts and sizes for the screen that the bar is on.
struct Look {
    scale: f64,
    text: HFONT,
    glyphs: HFONT,
    count: HFONT,
    /// To measure text with.
    scratch: Dib,
}

impl Look {
    fn new(scale: f64) -> AppResult<Self> {
        let px = |size: f64| (size * scale).round() as i32;
        let bold = FW_SEMIBOLD.0 as i32;
        Ok(Self {
            scale,
            scratch: Dib::new(1, 1)?,
            text: font(w!("Segoe UI"), px(TEXT_SIZE), bold),
            // The icons of Windows 10 and 11.
            glyphs: font(w!("Segoe MDL2 Assets"), px(GLYPH_SIZE), FW_NORMAL.0 as i32),
            count: font(w!("Segoe UI"), px(COUNT_TEXT), bold),
        })
    }

    fn px(&self, size: f64) -> i32 {
        (size * self.scale).round() as i32
    }

    fn width_of(&self, text: &str) -> i32 {
        with_font(self.scratch.dc(), self.text, |dc| {
            text_out(dc, text, Rect::default(), DT_CALCRECT)
        })
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        for font in [self.text, self.glyphs, self.count] {
            // SAFETY: ours, and not selected anywhere.
            let _ = unsafe { DeleteObject(font.into()) };
        }
    }
}

fn with_font<T>(dc: HDC, font: HFONT, f: impl FnOnce(HDC) -> T) -> T {
    // SAFETY: the font lives longer than this, and isn't selected after it.
    unsafe {
        let previous = SelectObject(dc, font.into());
        let result = f(dc);
        SelectObject(dc, previous);
        result
    }
}

/// A button, or a text if it has no action.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    action: Option<Action>,
    /// An icon in the font `Segoe MDL2 Assets`, or empty.
    glyph: &'static str,
    glyph_color: COLORREF,
    text: String,
    /// Something that is turned off.
    is_quiet: bool,
    rect: Rect,
}

const DOT: &str = "\u{ea3b}";
const PAUSE: &str = "\u{e769}";

/// What is on the bar, without its places.
fn parts_of(view: &View) -> Vec<Part> {
    let part = |action, glyph, text: &str| Part {
        action,
        glyph,
        glyph_color: PANEL_TEXT,
        text: text.to_owned(),
        is_quiet: false,
        rect: Rect::default(),
    };
    let switch = |action, on: bool, glyphs: [&'static str; 2], name: &str| Part {
        is_quiet: !on,
        glyph_color: if on { ACCENT } else { QUIET },
        ..part(
            Some(action),
            glyphs[usize::from(!on)],
            &format!("{name} {}", if on { "on" } else { "off" }),
        )
    };
    let time = |glyph, glyph_color| Part {
        glyph_color,
        ..part(None, glyph, &duration(view.elapsed * SECOND))
    };
    let Options {
        sound,
        microphone,
        pointer,
    } = view.options;
    let stop = part(Some(Action::Stop), "\u{e71a}", "Stop");
    let discard = part(Some(Action::Discard), "\u{e74d}", "Discard");
    match view.phase {
        Phase::Ready => vec![
            part(Some(Action::Record), DOT, "Record"),
            switch(Action::Sound, sound, ["\u{e767}", "\u{e74f}"], "Sound"),
            switch(
                Action::Microphone,
                microphone,
                ["\u{e720}", "\u{ec54}"],
                "Microphone",
            ),
            switch(Action::Pointer, pointer, ["\u{e962}"; 2], "Pointer"),
            part(Some(Action::Cancel), "\u{e711}", "Cancel"),
        ],
        Phase::Countdown(_) => vec![
            part(None, "", "Get ready"),
            part(Some(Action::Cancel), "\u{e711}", "Cancel"),
        ],
        Phase::Running => vec![
            time(DOT, RED),
            part(Some(Action::Pause), PAUSE, "Pause"),
            stop,
            discard,
        ],
        Phase::Paused => vec![
            time(PAUSE, QUIET),
            part(Some(Action::Resume), "\u{e768}", "Resume"),
            stop,
            discard,
        ],
        Phase::Saving => vec![part(None, "", "Saving\u{2026}")],
    }
}

/// "0:07", "12:30" or "1:02:03".
fn duration(time: Time) -> String {
    let seconds = time / SECOND;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The size of the bar, and its parts next to each other.
fn layout(view: &View, look: &Look) -> ((i32, i32), Vec<Part>) {
    let (height, margin) = (look.px(HEIGHT), look.px(MARGIN));
    let mut parts = parts_of(view);
    let mut x = margin;
    for part in &mut parts {
        let text = if part.action.is_none() && !part.glyph.is_empty() {
            // As wide as any time of its length, so the buttons stay where they are.
            part.text.replace(|c: char| c.is_ascii_digit(), "0")
        } else {
            part.text.clone()
        };
        let mut width = look.width_of(&text) + 2 * look.px(PADDING);
        if !part.glyph.is_empty() {
            width += look.px(GLYPH_SIZE) + look.px(GLYPH_GAP);
        }
        part.rect = Rect::new(x, margin, width, height - 2 * margin);
        x = part.rect.right() + look.px(GAP);
    }
    ((x - look.px(GAP) + margin, height), parts)
}

struct Shown {
    hovered: Option<Action>,
    focus: Option<Action>,
}

fn draw(dc: HDC, all: Rect, parts: &[Part], shown: &Shown, look: &Look) {
    // SAFETY: draws on a bitmap of ours.
    unsafe { SetBkMode(dc, TRANSPARENT) };
    fill(dc, all, PANEL);
    fill_ring(dc, all, 1, PANEL_EDGE);
    for part in parts {
        let is = |action: Option<Action>| part.action.is_some() && part.action == action;
        match (part.action, is(shown.hovered)) {
            (Some(Action::Record), false) => fill(dc, part.rect, RECORD),
            (Some(Action::Record), true) => fill(dc, part.rect, RECORD_HOVER),
            (_, true) => fill(dc, part.rect, HOVER),
            _ => {}
        }
        if is(shown.focus) {
            fill_ring(dc, part.rect, look.px(2.0), PANEL_TEXT);
        }
        let mut text = part.rect;
        text.x += look.px(PADDING);
        text.width -= 2 * look.px(PADDING);
        if !part.glyph.is_empty() {
            let glyph = Rect::new(text.x, text.y, look.px(GLYPH_SIZE), text.height);
            write(dc, look.glyphs, part.glyph, glyph, part.glyph_color);
            let used = glyph.width + look.px(GLYPH_GAP);
            text.x += used;
            text.width -= used;
        }
        let color = if part.is_quiet { QUIET } else { PANEL_TEXT };
        write(dc, look.text, &part.text, text, color);
    }
}

fn draw_count(dc: HDC, all: Rect, phase: Phase, look: &Look) {
    // SAFETY: draws on a bitmap of ours.
    unsafe { SetBkMode(dc, TRANSPARENT) };
    fill(dc, all, PANEL);
    fill_ring(dc, all, look.px(2.0), ACCENT);
    if let Phase::Countdown(seconds) = phase {
        write(dc, look.count, &seconds.to_string(), all, PANEL_TEXT);
    }
}

fn write(dc: HDC, font: HFONT, text: &str, area: Rect, color: COLORREF) {
    with_font(dc, font, |dc| {
        // SAFETY: a plain call.
        unsafe { SetTextColor(dc, color) };
        text_out(dc, text, area, DT_CENTER | DT_VCENTER);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    const OPTIONS: Options = Options {
        sound: true,
        microphone: false,
        pointer: true,
    };

    fn view(phase: Phase, elapsed: i64) -> View {
        View {
            phase,
            options: OPTIONS,
            elapsed,
        }
    }

    fn texts(phase: Phase, elapsed: i64) -> Vec<String> {
        let parts = parts_of(&view(phase, elapsed));
        parts.into_iter().map(|part| part.text).collect()
    }

    #[test]
    fn each_phase_has_its_buttons() {
        assert_eq!(
            texts(Phase::Ready, 0),
            [
                "Record",
                "Sound on",
                "Microphone off",
                "Pointer on",
                "Cancel"
            ]
        );
        assert_eq!(texts(Phase::Countdown(2), 0), ["Get ready", "Cancel"]);
        assert_eq!(
            texts(Phase::Running, 65),
            ["1:05", "Pause", "Stop", "Discard"]
        );
        assert_eq!(
            texts(Phase::Paused, 3723),
            ["1:02:03", "Resume", "Stop", "Discard"]
        );
        assert_eq!(texts(Phase::Saving, 9), ["Saving\u{2026}"]);
    }

    #[test]
    fn the_buttons_stay_where_they_are_while_the_time_goes_on() {
        for scale in [1.0, 1.25, 2.0] {
            let look = Look::new(scale).unwrap();
            let places = |elapsed| {
                let (size, parts) = layout(&view(Phase::Running, elapsed), &look);
                assert!(parts.windows(2).all(|p| p[0].rect.right() < p[1].rect.x));
                assert!(parts.iter().all(|p| p.rect.right() < size.0));
                (size, parts.iter().map(|p| p.rect).collect::<Vec<_>>())
            };
            assert_eq!(places(0), places(11));
            assert_eq!(places(0), places(599));
            assert_ne!(places(0), places(600));
        }
    }

    #[test]
    fn the_bar_keeps_out_of_the_way_if_it_can() {
        let screen = Rect::new(-1000, 0, 1000, 800);
        let place = |area| place_bar((300, 44), area, screen, 14);
        assert_eq!(
            place(Rect::new(-900, 100, 400, 300)),
            Rect::new(-850, 414, 300, 44)
        );
        assert_eq!(place(Rect::new(-900, 200, 400, 560)).y, 200 - 14 - 44);
        // At the edge of the screen it stays on it.
        assert_eq!(place(Rect::new(-1000, 100, 160, 160)).x, -1000);
        assert_eq!(place(Rect::new(-160, 100, 160, 160)).x, -300);
        // The whole screen: over it, above the taskbar.
        let over = place(screen);
        assert_eq!(over, Rect::new(-650, 800 - 2 * 58, 300, 44));
    }

    #[test]
    fn it_is_on_the_screen_with_most_of_the_area() {
        let monitor = |x, scale| Monitor {
            rect: Rect::new(x, 0, 1000, 800),
            scale,
        };
        let monitors = [monitor(0, 1.0), monitor(1000, 2.0)];
        let on = |x| monitor_of(Rect::new(x, 0, 500, 500), &monitors).scale;
        assert_eq!((on(100), on(700), on(900)), (1.0, 1.0, 2.0));
        let area = Rect::new(1, 2, 3, 4);
        assert_eq!(monitor_of(area, &[]).rect, area);
    }

    struct Fake {
        view: View,
        pressed: Rc<RefCell<Vec<Action>>>,
        ended: Rc<RefCell<bool>>,
    }

    impl Model for Fake {
        fn view(&self) -> View {
            self.view
        }
        fn press(&mut self, action: Action) {
            self.pressed.borrow_mut().push(action);
            if action == Action::Record {
                self.view.phase = Phase::Running;
            }
        }
        fn tick(&mut self) -> bool {
            self.view.elapsed += 1;
            false
        }
        fn end_now(&mut self) {
            *self.ended.borrow_mut() = true;
        }
        fn outcome(self: Box<Self>) -> AppResult<Option<(Finished, bool)>> {
            Ok(None)
        }
    }

    type Pressed = Rc<RefCell<Vec<Action>>>;

    /// A bar on windows that are never shown (they are far off every screen).
    fn bar(phase: Phase) -> (Bar, [Window; 2], Pressed, Rc<RefCell<bool>>) {
        let (pressed, ended) = (Pressed::default(), Rc::default());
        let windows = [Window::create(0).unwrap(), Window::create(0).unwrap()];
        let area = Rect::new(-31_000, -31_000, 600, 400);
        let model = Fake {
            view: view(phase, 0),
            pressed: pressed.clone(),
            ended: Rc::clone(&ended),
        };
        let mut bar = Bar {
            hwnd: windows[0].0,
            count: windows[1].0,
            area,
            monitor: Monitor {
                rect: area.inflate(200),
                scale: 1.0,
            },
            look: Look::new(1.0).unwrap(),
            view: model.view,
            parts: Vec::new(),
            model: Box::new(model),
            hovered: None,
            pressed: None,
            focus: Some(Action::Record),
            was_moved: false,
            before: HWND::default(),
        };
        bar.arrange();
        (bar, windows, pressed, ended)
    }

    impl Bar {
        fn mouse(&mut self, message: u32, on: Action) {
            let part = self.parts.iter().find(|p| p.action == Some(on)).unwrap();
            let (x, y) = (part.rect.x + 3, part.rect.y + 3);
            let at = LPARAM((y as isize) << 16 | x as isize);
            assert_eq!(self.handle(message, WPARAM(0), at), Some(0));
        }

        fn press_key(&mut self, key: VIRTUAL_KEY) {
            self.handle(WM_KEYDOWN, WPARAM(key.0.into()), LPARAM(0));
        }
    }

    #[test]
    fn a_click_is_down_and_up_on_the_same_button() {
        let (mut bar, _windows, pressed, _) = bar(Phase::Ready);
        bar.mouse(WM_LBUTTONUP, Action::Record);
        bar.mouse(WM_LBUTTONDOWN, Action::Sound);
        bar.mouse(WM_LBUTTONUP, Action::Record);
        assert!(pressed.borrow().is_empty());
        bar.mouse(WM_MOUSEMOVE, Action::Sound);
        assert_eq!(bar.hovered, Some(Action::Sound));
        bar.mouse(WM_LBUTTONDOWN, Action::Sound);
        bar.mouse(WM_LBUTTONUP, Action::Sound);
        assert_eq!(*pressed.borrow(), [Action::Sound]);
        bar.handle(WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        assert_eq!(bar.hovered, None);
    }

    #[test]
    fn the_keyboard_works_until_it_records() {
        let (mut bar, _windows, pressed, _) = bar(Phase::Ready);
        bar.press_key(VK_TAB);
        bar.press_key(VK_SPACE);
        bar.press_key(VK_LEFT);
        bar.press_key(VK_LEFT);
        bar.press_key(VK_RETURN);
        assert_eq!(*pressed.borrow(), [Action::Sound, Action::Cancel]);
        assert_eq!(
            bar.handle(WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)),
            None,
            "a click on it gives it the keyboard"
        );
        bar.press_key(VK_TAB);
        bar.press_key(VK_RETURN);
        assert_eq!(bar.view.phase, Phase::Running);
        bar.press_key(VK_ESCAPE);
        assert_eq!(
            pressed.borrow().len(),
            3,
            "the keys are for another program"
        );
        assert_eq!(
            bar.handle(WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)),
            Some(MA_NOACTIVATE as isize)
        );
    }

    #[test]
    fn closing_it_never_loses_a_recording() {
        for (phase, expected) in [
            (Phase::Ready, Action::Cancel),
            (Phase::Countdown(1), Action::Cancel),
            (Phase::Running, Action::Stop),
            (Phase::Paused, Action::Stop),
        ] {
            let (mut bar, _windows, pressed, _) = bar(phase);
            bar.handle(WM_CLOSE, WPARAM(0), LPARAM(0));
            assert_eq!(*pressed.borrow(), [expected], "{phase:?}");
        }
        let (mut bar, _windows, _, ended) = bar(Phase::Running);
        assert_eq!(
            bar.handle(WM_QUERYENDSESSION, WPARAM(0), LPARAM(0)),
            Some(1)
        );
        bar.handle(WM_ENDSESSION, WPARAM(0), LPARAM(0));
        assert!(!*ended.borrow(), "Windows stays after all");
        bar.handle(WM_ENDSESSION, WPARAM(1), LPARAM(0));
        assert!(*ended.borrow());
    }

    #[test]
    fn it_follows_the_recording_and_stays_where_it_is_put() {
        let (mut bar, _windows, _, _) = bar(Phase::Running);
        bar.handle(WM_TIMER, WPARAM(1), LPARAM(0));
        assert_eq!((bar.view.elapsed, bar.parts[0].text.as_str()), (1, "0:01"));
        let before = window_rect(bar.hwnd);
        place(bar.hwnd, before.offset(40, -30));
        bar.handle(WM_EXITSIZEMOVE, WPARAM(0), LPARAM(0));
        bar.handle(WM_TIMER, WPARAM(1), LPARAM(0));
        assert_eq!(window_rect(bar.hwnd), before.offset(40, -30));
        assert_eq!(bar.handle(WM_ERASEBKGND, WPARAM(0), LPARAM(0)), None);
    }

    /// Everything that is drawn is on the bar, and different for each phase.
    #[test]
    fn draws_every_phase() {
        let look = Look::new(1.5).unwrap();
        let mut seen: Vec<Vec<u32>> = Vec::new();
        for phase in [Phase::Ready, Phase::Running, Phase::Paused, Phase::Saving] {
            let ((width, height), parts) = layout(&view(phase, 42), &look);
            let image = Dib::new(width, height).unwrap();
            let shown = Shown {
                hovered: Some(Action::Stop),
                focus: Some(Action::Record),
            };
            let all = Rect::new(0, 0, width, height);
            draw(image.dc(), all, &parts, &shown, &look);
            let pixels = image.pixels().to_vec();
            let edge = (u32::from_be(PANEL_EDGE.0) >> 8) & 0xff_ffff;
            assert_eq!(pixels[0] & 0xff_ffff, edge);
            assert_eq!(pixels[pixels.len() - 1] & 0xff_ffff, edge);
            assert!(!seen.contains(&pixels));
            seen.push(pixels);
        }
        let image = Dib::new(100, 100).unwrap();
        let all = Rect::new(0, 0, 100, 100);
        draw_count(image.dc(), all, Phase::Countdown(3), &look);
        let three = image.pixels().to_vec();
        draw_count(image.dc(), all, Phase::Countdown(2), &look);
        assert!(three != image.pixels());
    }
}
