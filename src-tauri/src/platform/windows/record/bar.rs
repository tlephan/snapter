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

use crate::capture::{Monitor, Point, Rect};
use crate::error::AppResult;
use crate::platform::overlay::take_keyboard;
use crate::platform::paint::{
    fill, fill_ring, font, rgb, text_out, ACCENT, PANEL, PANEL_EDGE, PANEL_TEXT,
};
use crate::platform::screen::{from_win, monitors, Dib};
use crate::record::bar::{
    self, monitor_of, Action, Buttons, Icon, Key, Look as _, Model, Phase, Tint, COUNT_TEXT, FRAME,
    ICON_SIZE, TEXT_SIZE, TICK,
};

const CLASS: PCWSTR = w!("SnapterRecording");
/// Not in `windows` yet: the pointer left the window.
const WM_MOUSELEAVE: u32 = 0x02a3;

const RED: COLORREF = rgb(0xff, 0x5a, 0x5f);
const QUIET: COLORREF = rgb(0xa8, 0xa0, 0xba);
const HOVER: COLORREF = rgb(0x38, 0x32, 0x49);
const RECORD: COLORREF = rgb(0xc6, 0x2f, 0x3a);
const RECORD_HOVER: COLORREF = rgb(0xde, 0x3d, 0x49);

/// Shows the bar for a recording of `area` until that is over. The thread must see real pixels.
pub fn run(area: Rect, model: Box<dyn Model>) -> AppResult<Box<dyn Model>> {
    let monitor = monitor_of(area, &monitors());
    let before = front();
    let frame = Window::create(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)?;
    let count = Window::create(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0 | WS_EX_NOACTIVATE.0)?;
    let window = Window::create(0)?;
    let look = Look::new(monitor.scale)?;
    let mut bar = Bar {
        hwnd: window.0,
        count: count.0,
        area,
        monitor,
        look,
        buttons: Buttons::new(model.view()),
        model,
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
    buttons: Buttons,
    model: Box<dyn Model>,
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
        let size = self.buttons.arrange(&self.look);
        let moved = self.was_moved.then(|| window_rect(self.hwnd));
        let at = bar::place(size, self.area, &self.monitor, moved, &self.look);
        place(self.hwnd, at);
        self.show_count();
        redraw(self.hwnd);
    }

    fn show_count(&self) {
        if let Phase::Countdown(_) = self.buttons.view.phase {
            place(self.count, bar::place_count(self.area, &self.look));
            redraw(self.count);
        } else {
            // SAFETY: our own window.
            let _ = unsafe { ShowWindow(self.count, SW_HIDE) };
        }
    }

    fn update(&mut self) {
        let view = self.model.view();
        if view == self.buttons.view {
            return;
        }
        let gives_keys_back = self.buttons.show(view);
        self.arrange();
        if gives_keys_back {
            // SAFETY: a plain call. It fails if the window is gone.
            let _ = unsafe { SetForegroundWindow(self.before) };
        }
    }

    fn press(&mut self, action: Action) {
        self.model.press(action);
        self.update();
    }

    fn hover(&mut self, at: Option<Point>) {
        if self.buttons.hover(at) {
            redraw(self.hwnd);
        }
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let key = match key {
            VK_ESCAPE => Key::Cancel,
            VK_RETURN | VK_SPACE => Key::Press,
            VK_TAB | VK_RIGHT => Key::Next,
            VK_LEFT => Key::Back,
            _ => return,
        };
        match self.buttons.key(key) {
            Some(action) => self.press(action),
            // The focus may have moved.
            None => redraw(self.hwnd),
        }
    }

    /// Returns the answer to a message, if it is dealt with.
    fn handle(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<isize> {
        // Two signed 16-bit numbers.
        let at = Point {
            x: lparam.0 as i16 as i32,
            y: (lparam.0 >> 16) as i16 as i32,
        };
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
                let mut at = POINT { x: at.x, y: at.y };
                // SAFETY: `at` outlives the call.
                let _ = unsafe { ScreenToClient(self.hwnd, &mut at) };
                let is_button = self.buttons.at(Point { x: at.x, y: at.y }).is_some();
                return Some(if is_button { HTCLIENT } else { HTCAPTION } as isize);
            }
            WM_EXITSIZEMOVE => self.was_moved = true,
            WM_MOUSEMOVE => {
                self.hover(Some(at));
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `track` outlives the call.
                let _ = unsafe { TrackMouseEvent(&mut track) };
            }
            WM_MOUSELEAVE => self.hover(None),
            WM_LBUTTONDOWN => self.buttons.press(at),
            WM_LBUTTONUP => {
                if let Some(action) = self.buttons.release(at) {
                    self.press(action);
                }
            }
            WM_KEYDOWN if self.buttons.takes_keys() => self.key(VIRTUAL_KEY(wparam.0 as u16)),
            WM_MOUSEACTIVATE if !self.buttons.takes_keys() => return Some(MA_NOACTIVATE as isize),
            WM_CLOSE => self.press(match self.buttons.view.phase {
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
                self.paint_off_screen(dc, all, |to| draw(to, all, &self.buttons, &self.look));
            } else if hwnd == self.count {
                self.paint_off_screen(dc, all, |to| {
                    draw_count(to, all, self.buttons.view.phase, &self.look);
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
            glyphs: font(w!("Segoe MDL2 Assets"), px(ICON_SIZE), FW_NORMAL.0 as i32),
            count: font(w!("Segoe UI"), px(COUNT_TEXT), bold),
        })
    }
}

impl bar::Look for Look {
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

/// An icon in the font `Segoe MDL2 Assets`.
fn glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Dot => "\u{ea3b}",
        Icon::Pause => "\u{e769}",
        Icon::Resume => "\u{e768}",
        Icon::Stop => "\u{e71a}",
        Icon::Discard => "\u{e74d}",
        Icon::Sound => "\u{e767}",
        Icon::NoSound => "\u{e74f}",
        Icon::Microphone => "\u{e720}",
        Icon::NoMicrophone => "\u{ec54}",
        Icon::Pointer => "\u{e962}",
        Icon::Cancel => "\u{e711}",
    }
}

fn color(tint: Tint) -> COLORREF {
    match tint {
        Tint::Plain => PANEL_TEXT,
        Tint::On => ACCENT,
        Tint::Quiet => QUIET,
        Tint::Red => RED,
    }
}

fn draw(dc: HDC, all: Rect, buttons: &Buttons, look: &Look) {
    // SAFETY: draws on a bitmap of ours.
    unsafe { SetBkMode(dc, TRANSPARENT) };
    fill(dc, all, PANEL);
    fill_ring(dc, all, 1, PANEL_EDGE);
    for part in &buttons.parts {
        let is = |action: Option<Action>| part.action.is_some() && part.action == action;
        match (part.action, is(buttons.hovered)) {
            (Some(Action::Record), false) => fill(dc, part.rect, RECORD),
            (Some(Action::Record), true) => fill(dc, part.rect, RECORD_HOVER),
            (_, true) => fill(dc, part.rect, HOVER),
            _ => {}
        }
        if is(buttons.focus) {
            fill_ring(dc, part.rect, look.px(2.0), PANEL_TEXT);
        }
        let (at, text) = part.inside(look);
        if let (Some(icon), Some(at)) = (part.icon, at) {
            write(dc, look.glyphs, glyph(icon), at, color(part.tint));
        }
        let shade = if part.is_quiet { QUIET } else { PANEL_TEXT };
        write(dc, look.text, &part.text, text, shade);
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

    use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE, WM_QUIT};

    use crate::record::bar::tests::{the_buttons_stay_where_they_are, view};
    use crate::record::bar::View;
    use crate::record::Finished;

    #[test]
    fn the_buttons_have_room_for_their_texts() {
        for scale in [1.0, 1.25, 2.0] {
            the_buttons_stay_where_they_are(&Look::new(scale).unwrap());
        }
    }

    struct Fake {
        view: View,
        pressed: Rc<RefCell<Vec<Action>>>,
        ended: Rc<RefCell<bool>>,
        /// It is over after this many seconds.
        length: i64,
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
            self.view.elapsed >= self.length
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
            length: 3,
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
            buttons: Buttons::new(model.view),
            model: Box::new(model),
            was_moved: false,
            before: HWND::default(),
        };
        bar.arrange();
        (bar, windows, pressed, ended)
    }

    impl Bar {
        fn mouse(&mut self, message: u32, on: Action) {
            let at = self.buttons.place_of(on);
            let at = LPARAM((at.y as isize) << 16 | at.x as isize);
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
        assert_eq!(bar.buttons.hovered, Some(Action::Sound));
        bar.mouse(WM_LBUTTONDOWN, Action::Sound);
        bar.mouse(WM_LBUTTONUP, Action::Sound);
        assert_eq!(*pressed.borrow(), [Action::Sound]);
        bar.handle(WM_MOUSELEAVE, WPARAM(0), LPARAM(0));
        assert_eq!(bar.buttons.hovered, None);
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
        assert_eq!(bar.buttons.view.phase, Phase::Running);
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
        let buttons = &bar.buttons;
        assert_eq!(
            (buttons.view.elapsed, buttons.parts[0].text.as_str()),
            (1, "0:01")
        );
        let before = window_rect(bar.hwnd);
        place(bar.hwnd, before.offset(40, -30));
        bar.handle(WM_EXITSIZEMOVE, WPARAM(0), LPARAM(0));
        bar.handle(WM_TIMER, WPARAM(1), LPARAM(0));
        assert_eq!(window_rect(bar.hwnd), before.offset(40, -30));
        assert_eq!(bar.handle(WM_ERASEBKGND, WPARAM(0), LPARAM(0)), None);
    }

    #[test]
    fn esc_gives_up_and_other_keys_do_nothing() {
        let (mut bar, _windows, pressed, _) = bar(Phase::Ready);
        let focus = bar.buttons.focus;
        bar.press_key(VIRTUAL_KEY(b'R'.into()));
        assert!(pressed.borrow().is_empty() && bar.buttons.focus == focus);
        bar.press_key(VK_ESCAPE);
        assert_eq!(*pressed.borrow(), [Action::Cancel]);
    }

    #[test]
    fn it_is_moved_by_everything_besides_its_buttons() {
        let (mut bar, _windows, _, _) = bar(Phase::Running);
        let window = window_rect(bar.hwnd);
        let stop = bar.buttons.place_of(Action::Stop);
        let mut hit = |x: i32, y: i32| {
            let (x, y) = (window.x + x, window.y + y);
            let at = LPARAM((y as isize) << 16 | (x as u16) as isize);
            bar.handle(WM_NCHITTEST, WPARAM(0), at)
        };
        assert_eq!(hit(stop.x, stop.y), Some(HTCLIENT as isize));
        assert_eq!(hit(1, 1), Some(HTCAPTION as isize));
        // It keeps its size, which goes with the screen that is recorded.
        assert_eq!(bar.handle(WM_DPICHANGED, WPARAM(0), LPARAM(0)), Some(0));
        assert_eq!(window_rect(bar.hwnd), window);
    }

    #[test]
    fn it_closes_when_the_recording_is_over() {
        let (mut bar, _windows, _, _) = bar(Phase::Saving);
        let is_over = || {
            let mut message = MSG::default();
            // SAFETY: `message` outlives the call, which only looks at this thread's messages.
            unsafe { PeekMessageW(&mut message, None, WM_QUIT, WM_QUIT, PM_REMOVE) }.as_bool()
        };
        for expected in [false, false, true] {
            bar.handle(WM_TIMER, WPARAM(1), LPARAM(0));
            assert_eq!(is_over(), expected);
        }
    }

    #[test]
    fn shows_what_is_going_to_be_recorded() {
        let look = Look::new(1.0).unwrap();
        let mut seen: Vec<Vec<u32>> = Vec::new();
        for (sound, microphone, hovered) in [
            (true, false, None),
            (false, false, None),
            (true, true, None),
            (true, false, Some(Action::Record)),
            (true, false, Some(Action::Sound)),
        ] {
            let mut shown = view(Phase::Ready, 0);
            (shown.options.sound, shown.options.microphone) = (sound, microphone);
            let mut buttons = Buttons::new(shown);
            let (width, height) = buttons.arrange(&look);
            buttons.hovered = hovered;
            let image = Dib::new(width, height).unwrap();
            draw(image.dc(), Rect::new(0, 0, width, height), &buttons, &look);
            let pixels = image.pixels().to_vec();
            assert!(!seen.contains(&pixels), "{sound} {microphone} {hovered:?}");
            seen.push(pixels);
        }
    }

    /// Everything that is drawn is on the bar, and different for each phase.
    #[test]
    fn draws_every_phase() {
        let look = Look::new(1.5).unwrap();
        let mut seen: Vec<Vec<u32>> = Vec::new();
        for phase in [Phase::Ready, Phase::Running, Phase::Paused, Phase::Saving] {
            let mut buttons = Buttons::new(view(phase, 42));
            let (width, height) = buttons.arrange(&look);
            buttons.hovered = Some(Action::Stop);
            let image = Dib::new(width, height).unwrap();
            let all = Rect::new(0, 0, width, height);
            draw(image.dc(), all, &buttons, &look);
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
