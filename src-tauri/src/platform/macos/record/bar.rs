//! What is on the screen around a recording: the bar with the buttons, a frame around the area, and
//! the numbers that count down. Each is a panel, like the overlay's, that doesn't make Snapter the
//! active app. The frame has one for each screen that the area is on.
//!
//! They are left out of every picture of the screen, so they are not in the video, also when they
//! are over the area. The bar only has the keyboard until the recording begins: the user is working
//! with another program then.
//!
//! The panels are on the main thread. What they control is on the thread of the recording, which
//! tells them what to show and gets the clicks, and never waits for them: when the app quits, the
//! main thread waits for the recording to be completed.

use std::cell::RefCell;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification,
    NSAttributedStringNSStringDrawing as _, NSBackingStoreType, NSBezierPath, NSColor, NSEvent,
    NSFontWeightSemibold, NSImage, NSImageSymbolConfiguration, NSPanel, NSStatusWindowLevel,
    NSTrackingArea, NSTrackingAreaOptions, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSString};

use super::super::paint::{color, text, Rgb, ACCENT, PANEL, PANEL_EDGE, PANEL_TEXT};
use super::super::screen::{from_frame, leave_out, monitors, to_frame};
use super::sound::ask_for_microphone;
use crate::capture::{Monitor, Point, Rect};
use crate::error::AppResult;
use crate::record::bar::{
    self, monitor_of, Action, Buttons, Icon, Key, Look as _, Model, Phase, Tint, View, COUNT_TEXT,
    FRAME, ICON_SIZE, TEXT_SIZE, TICK,
};

// The same as on Windows (`windows/record/bar.rs`).
const RED: Rgb = (0xff, 0x5a, 0x5f);
const QUIET: Rgb = (0xa8, 0xa0, 0xba);
const HOVER: Rgb = (0x38, 0x32, 0x49);
const RECORD: Rgb = (0xc6, 0x2f, 0x3a);
const RECORD_HOVER: Rgb = (0xde, 0x3d, 0x49);

/// How round the corners of the panels and the buttons are, in points.
const CORNER: f64 = 10.0;
const BUTTON_CORNER: f64 = 6.0;
/// How long to wait for the panels at first, so that they are left out of the first picture.
const OPENING: Duration = Duration::from_secs(2);

/// Shows the bar for a recording of `area` until that is over. Not for the main thread.
pub fn run(area: Rect, mut model: Box<dyn Model>) -> AppResult<Box<dyn Model>> {
    let (clicks, clicked) = mpsc::channel();
    let (opened, is_open) = mpsc::channel();
    let mut shown = model.view();
    on_main(move |mtm| {
        open(mtm, area, shown, clicks);
        let _ = opened.send(());
    });
    let _closing = Closing;
    let _ = is_open.recv_timeout(OPENING);
    let mut asked = false;
    loop {
        if shown.options.microphone && !asked && shown.phase == Phase::Ready {
            asked = true;
            ask_for_microphone();
        }
        let tick = Duration::from_millis(TICK.into());
        match clicked.recv_timeout(tick) {
            Ok(action) => model.press(action),
            Err(RecvTimeoutError::Timeout) => {}
            // There is no bar. The shortcut and the tray menu still end the recording.
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(tick),
        }
        if model.tick() {
            return Ok(model);
        }
        let view = model.view();
        if view != shown {
            shown = view;
            on_main(move |mtm| show(mtm, view));
        }
    }
}

/// Closes the bar, whatever happens to the recording.
struct Closing;

impl Drop for Closing {
    fn drop(&mut self) {
        on_main(close);
    }
}

fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
}

thread_local! {
    /// The bar that is showing, for its views. Only the main thread has one.
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

struct Bar {
    area: Rect,
    look: Look,
    buttons: Buttons,
    /// The user put the bar somewhere else.
    was_moved: bool,
    /// The app was hidden, because it had no window but was still the active one.
    hid_app: bool,
    clicks: Sender<Action>,
    panels: Panels,
}

/// The windows. Moving them makes AppKit call the views, which look at the bar: so that is only
/// done while the bar isn't borrowed, or only to read.
#[derive(Clone)]
struct Panels {
    bar: Retained<Panel>,
    frames: Vec<Retained<Panel>>,
    count: Retained<Panel>,
}

impl Panels {
    /// From the bottom to the top.
    fn all(&self) -> impl Iterator<Item = &Retained<Panel>> {
        self.frames.iter().chain([&self.count, &self.bar])
    }
}

fn open(mtm: MainThreadMarker, area: Rect, view: View, clicks: Sender<Action>) {
    let (monitors, unit) = monitors();
    let look = Look { unit };
    let frames = frames_on(area, &look, &monitors);
    let panels = Panels {
        bar: Panel::new(mtm, Kind::Bar),
        frames: frames
            .iter()
            .map(|_| Panel::new(mtm, Kind::Frame))
            .collect(),
        count: Panel::new(mtm, Kind::Count),
    };
    leave_out(panels.all().map(|p| p.windowNumber() as u32).collect());
    watch(&panels.bar);
    BAR.set(Some(Bar {
        area,
        look,
        buttons: Buttons::new(view),
        was_moved: false,
        hid_app: false,
        clicks,
        panels: panels.clone(),
    }));
    arrange();
    // It takes no clicks, and is only seen while it counts.
    panels.count.setAlphaValue(0.0);
    for panel in panels.all() {
        panel.orderFrontRegardless();
    }
    panels.bar.makeKeyAndOrderFront(None);
    panels
        .bar
        .makeFirstResponder(panels.bar.contentView().as_deref().map(|v| v as _));
    if !panels.bar.isKeyWindow() {
        // So that Esc works.
        NSApplication::sharedApplication(mtm).activate();
    }
}

fn show(mtm: MainThreadMarker, view: View) {
    let gives_keys_back = change(|bar| bar.buttons.show(view)).unwrap_or(false);
    arrange();
    if let Some(panels) = panels() {
        let counts = matches!(view.phase, Phase::Countdown(_));
        panels.count.setAlphaValue(if counts { 1.0 } else { 0.0 });
        if gives_keys_back {
            give_keys_back(mtm, &panels.bar);
        }
    }
}

/// The window that had the keyboard before gets it again.
fn give_keys_back(mtm: MainThreadMarker, bar: &Panel) {
    bar.orderOut(None);
    bar.orderFrontRegardless();
    let app = NSApplication::sharedApplication(mtm);
    if app.isActive() && app.mainWindow().is_none() {
        // The recording was started from Snapter's window, which is hidden now. Without this,
        // what the user types would go nowhere. The panels stay.
        app.hide(None);
        change(|bar| bar.hid_app = true);
    }
}

fn close(mtm: MainThreadMarker) {
    let Some(bar) = BAR.with(|cell| cell.try_borrow_mut().ok()?.take()) else {
        return;
    };
    leave_out(Vec::new());
    if let Some(view) = bar.panels.bar.contentView() {
        // SAFETY: the view was added in `watch`.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&view) };
    }
    for panel in bar.panels.all() {
        panel.orderOut(None);
    }
    if bar.hid_app {
        NSApplication::sharedApplication(mtm).unhideWithoutActivation();
    }
}

/// Changes the bar. Nothing in `f` may call AppKit.
fn change<T>(f: impl FnOnce(&mut Bar) -> T) -> Option<T> {
    BAR.with(|cell| cell.try_borrow_mut().ok()?.as_mut().map(f))
}

fn read<T>(f: impl FnOnce(&Bar) -> T) -> Option<T> {
    BAR.with(|cell| cell.try_borrow().ok()?.as_ref().map(f))
}

fn panels() -> Option<Panels> {
    read(|bar| bar.panels.clone())
}

/// Lays everything out for what the bar shows now, and draws it.
fn arrange() {
    let Some(panels) = panels() else {
        return;
    };
    let (monitors, unit) = monitors();
    let now = from_frame(panels.bar.frame(), unit);
    let places = change(|bar| {
        if unit != bar.look.unit {
            // The sharpest screen is another one now, and places are counted in its pixels.
            bar.area = scaled(bar.area, unit, bar.look.unit);
            bar.look = Look { unit };
        }
        let size = bar.buttons.arrange(&bar.look);
        let moved = bar.was_moved.then_some(now);
        // The user may have put it on another screen.
        let monitor = monitor_of(moved.unwrap_or(bar.area), &monitors);
        // In the middle of the area, but a window can't be on two screens.
        let counted = bar.area.intersect(&monitor_of(bar.area, &monitors).rect);
        (
            bar::place(size, bar.area, &monitor, moved, &bar.look),
            bar::place_count(counted, &bar.look),
            frames_on(bar.area, &bar.look, &monitors),
        )
    });
    let Some((bar, count, frames)) = places else {
        return;
    };
    put(&panels.bar, bar, unit);
    put(&panels.count, count, unit);
    // There may be fewer now, if a screen was unplugged.
    let mut frames = frames.into_iter();
    for panel in &panels.frames {
        let place = frames.next();
        panel.setAlphaValue(if place.is_some() { 1.0 } else { 0.0 });
        if let Some(place) = place {
            put(panel, place, unit);
        }
    }
}

/// The parts of the frame around `area`, one for each screen that has any of it.
fn frames_on(area: Rect, look: &Look, monitors: &[Monitor]) -> Vec<Rect> {
    let frame = whole_frame(area, look);
    let parts = monitors.iter().map(|m| m.rect.intersect(&frame));
    parts.filter(|part| !part.is_empty()).collect()
}

fn whole_frame(area: Rect, look: &Look) -> Rect {
    area.inflate(look.px(FRAME))
}

fn put(panel: &Panel, place: Rect, unit: i32) {
    let frame = to_frame(place, unit);
    if panel.frame() != frame {
        panel.setFrame_display(frame, false);
        panel.invalidateShadow();
    }
    redraw(panel);
}

fn redraw(panel: &Panel) {
    if let Some(view) = panel.contentView() {
        view.setNeedsDisplay(true);
    }
}

fn scaled(r: Rect, to: i32, from: i32) -> Rect {
    let side = |length: i32| length * to / from.max(1);
    Rect::new(side(r.x), side(r.y), side(r.width), side(r.height))
}

fn redraw_bar_if(changed: Option<bool>) {
    if changed == Some(true) {
        if let Some(panels) = panels() {
            redraw(&panels.bar);
        }
    }
}

fn click(action: Option<Action>) {
    if let Some(action) = action {
        read(|bar| {
            // An error: the recording is over.
            let _ = bar.clicks.send(action);
        });
    }
}

/// Fonts and sizes. In points, they are the same on every screen.
struct Look {
    /// How wide a point is.
    unit: i32,
}

impl bar::Look for Look {
    fn px(&self, size: f64) -> i32 {
        (size * f64::from(self.unit)).round() as i32
    }

    fn width_of(&self, line: &str) -> i32 {
        self.px(text(line, TEXT_SIZE, PANEL_TEXT).size().width.ceil())
    }
}

impl Look {
    fn points(&self, units: i32) -> f64 {
        f64::from(units) / f64::from(self.unit)
    }

    /// Where something on the bar is drawn. Views are measured from the bottom.
    fn place(&self, r: Rect, height: f64) -> CGRect {
        CGRect::new(
            CGPoint::new(self.points(r.x), height - self.points(r.bottom())),
            CGSize::new(self.points(r.width), self.points(r.height)),
        )
    }

    /// The other way round.
    fn at(&self, point: CGPoint, height: f64) -> Point {
        let units = |points: f64| (points * f64::from(self.unit)).floor() as i32;
        Point {
            x: units(point.x),
            y: units(height - point.y),
        }
    }
}

/// An icon in the font of the system (SF Symbols).
fn symbol(icon: Icon) -> &'static str {
    match icon {
        Icon::Dot => "circle.fill",
        Icon::Pause => "pause.fill",
        Icon::Resume => "play.fill",
        Icon::Stop => "stop.fill",
        Icon::Discard => "trash",
        Icon::Sound => "speaker.wave.2.fill",
        Icon::NoSound => "speaker.slash.fill",
        Icon::Microphone => "mic.fill",
        Icon::NoMicrophone => "mic.slash.fill",
        Icon::Pointer => "cursorarrow",
        Icon::Cancel => "xmark",
    }
}

fn shade(tint: Tint) -> Rgb {
    match tint {
        Tint::Plain => PANEL_TEXT,
        Tint::On => ACCENT,
        Tint::Quiet => QUIET,
        Tint::Red => RED,
    }
}

/// `at` is where the window is on the screens, and `all` what there is to draw on.
fn draw(kind: Kind, at: CGPoint, all: CGRect) {
    read(|bar| match kind {
        Kind::Bar => draw_bar(&bar.buttons, &bar.look, all),
        Kind::Frame => {
            // Only the part that is on this screen can be seen.
            let whole = to_frame(whole_frame(bar.area, &bar.look), bar.look.unit);
            fill_ring(moved_by(whole, at), 0.0, FRAME, ACCENT);
        }
        Kind::Count => {
            fill(all, CORNER, PANEL);
            fill_ring(all, CORNER, 2.0, ACCENT);
            if let Phase::Countdown(seconds) = bar.buttons.view.phase {
                write(&seconds.to_string(), COUNT_TEXT, PANEL_TEXT, all);
            }
        }
    });
}

fn draw_bar(buttons: &Buttons, look: &Look, all: CGRect) {
    let height = all.size.height;
    fill(all, CORNER, PANEL);
    fill_ring(all, CORNER, 1.0, PANEL_EDGE);
    for part in &buttons.parts {
        let is = |action: Option<Action>| part.action.is_some() && part.action == action;
        let place = look.place(part.rect, height);
        match (part.action, is(buttons.hovered)) {
            (Some(Action::Record), false) => fill(place, BUTTON_CORNER, RECORD),
            (Some(Action::Record), true) => fill(place, BUTTON_CORNER, RECORD_HOVER),
            (_, true) => fill(place, BUTTON_CORNER, HOVER),
            _ => {}
        }
        if is(buttons.focus) {
            fill_ring(place, BUTTON_CORNER, 2.0, PANEL_TEXT);
        }
        let (icon_at, text_at) = part.inside(look);
        if let (Some(icon), Some(at)) = (part.icon, icon_at) {
            draw_icon(icon, shade(part.tint), look.place(at, height));
        }
        let shade = if part.is_quiet { QUIET } else { PANEL_TEXT };
        write(&part.text, TEXT_SIZE, shade, look.place(text_at, height));
    }
}

fn fill(area: CGRect, corner: f64, rgb: Rgb) {
    color(rgb).setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(area, corner, corner).fill();
}

/// Along the inside of the edge of `area`.
fn fill_ring(area: CGRect, corner: f64, width: f64, rgb: Rgb) {
    color(rgb).setStroke();
    // A line lies half on each side of its path.
    let inside = CGRect::new(
        CGPoint::new(area.origin.x + width / 2.0, area.origin.y + width / 2.0),
        CGSize::new(area.size.width - width, area.size.height - width),
    );
    let corner = (corner - width / 2.0).max(0.0);
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(inside, corner, corner);
    path.setLineWidth(width);
    path.stroke();
}

/// `r` as it is seen from `corner`.
fn moved_by(r: CGRect, corner: CGPoint) -> CGRect {
    let origin = CGPoint::new(r.origin.x - corner.x, r.origin.y - corner.y);
    CGRect::new(origin, r.size)
}

/// Puts text in the middle of `area`.
fn write(line: &str, size: f64, rgb: Rgb, area: CGRect) {
    let line = text(line, size, rgb);
    line.drawAtPoint(centered(line.size(), area).origin);
}

fn draw_icon(icon: Icon, rgb: Rgb, area: CGRect) {
    if let Some(image) = image_of(icon, rgb) {
        image.drawInRect(centered(image.size(), area));
    }
}

fn image_of(icon: Icon, rgb: Rgb) -> Option<Retained<NSImage>> {
    let name = NSString::from_str(symbol(icon));
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None)?;
    // SAFETY: the name of a constant, which is always there.
    let weight = unsafe { NSFontWeightSemibold };
    // A symbol is a little larger than letters of the same size.
    let size =
        NSImageSymbolConfiguration::configurationWithPointSize_weight(ICON_SIZE - 2.0, weight);
    let shade = NSImageSymbolConfiguration::configurationWithPaletteColors(
        &NSArray::from_retained_slice(&[color(rgb)]),
    );
    image.imageWithSymbolConfiguration(&size.configurationByApplyingConfiguration(&shade))
}

fn centered(size: CGSize, area: CGRect) -> CGRect {
    let origin = CGPoint::new(
        area.origin.x + (area.size.width - size.width) / 2.0,
        area.origin.y + (area.size.height - size.height) / 2.0,
    );
    CGRect::new(origin, size)
}

/// Which of the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bar,
    Frame,
    Count,
}

define_class!(
    // SAFETY: a panel can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapterRecordingPanel"]
    #[ivars = Kind]
    struct Panel;

    impl Panel {
        /// Without a title bar, a window only gets the keyboard if it says so.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            *self.ivars() == Kind::Bar && read(|bar| bar.buttons.takes_keys()).unwrap_or(false)
        }
    }
);

impl Panel {
    fn new(mtm: MainThreadMarker, kind: Kind) -> Retained<Self> {
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let place = CGRect::new(CGPoint::ZERO, CGSize::new(10.0, 10.0));
        let this = Self::alloc(mtm).set_ivars(kind);
        // SAFETY: a panel's own initializer.
        let panel: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: place,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        let window: &NSWindow = &panel;
        // SAFETY: it is ours, so closing it must not release it.
        unsafe { window.setReleasedWhenClosed(false) };
        // Above the menu bar and the Dock, on every desktop, also over a program in full screen.
        window.setLevel(NSStatusWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // For programs that take pictures in the old way. ScreenCaptureKit doesn't care about it
        // (see `leave_out`).
        window.setSharingType(NSWindowSharingType::None);
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        // Round corners, and nothing in the middle of the frame.
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(kind == Kind::Bar);
        window.setHidesOnDeactivate(false);
        window.setCanHide(false);
        window.setIgnoresMouseEvents(kind != Kind::Bar);
        panel.setBecomesKeyOnlyIfNeeded(false);
        let view = BarView::new(mtm, kind);
        window.setContentView(Some(&view));
        panel
    }
}

/// Has the view told where the pointer is, also without the keyboard, and when the screens change.
fn watch(panel: &Panel) {
    let Some(view) = panel.contentView() else {
        return;
    };
    let options = NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    // SAFETY: the view has the methods that these call, and stops watching in `close`.
    unsafe {
        let area = NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            CGRect::ZERO,
            options,
            Some(&view),
            None,
        );
        view.addTrackingArea(&area);
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &view,
            sel!(screensChanged:),
            Some(NSApplicationDidChangeScreenParametersNotification),
            None,
        );
    }
}

define_class!(
    // SAFETY: a view can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapterRecordingView"]
    #[ivars = Kind]
    struct BarView;

    impl BarView {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: CGRect) {
            let at = self.window().map_or(CGPoint::ZERO, |w| w.frame().origin);
            draw(*self.ivars(), at, self.bounds());
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        /// A click on a panel without the keyboard counts, too.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.hover(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            redraw_bar_if(change(|bar| bar.buttons.hover(None)));
        }

        /// Everything besides the buttons can be used to move the bar.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let is_button = change(|bar| {
                let at = bar.look.at(event.locationInWindow(), self.bounds().size.height);
                bar.buttons.press(at);
                let is_button = bar.buttons.at(at).is_some();
                bar.was_moved |= !is_button;
                is_button
            });
            if let (Some(false), Some(window)) = (is_button, self.window()) {
                window.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let action = change(|bar| {
                let at = bar.look.at(event.locationInWindow(), self.bounds().size.height);
                bar.buttons.release(at)
            });
            click(action.flatten());
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if let Some(key) = key(event.keyCode()) {
                click(change(|bar| bar.buttons.key(key)).flatten());
                // The focus may have moved.
                redraw_bar_if(Some(true));
            }
        }

        #[unsafe(method(screensChanged:))]
        fn screens_changed(&self, _notification: &NSNotification) {
            arrange();
        }
    }
);

impl BarView {
    fn new(mtm: MainThreadMarker, kind: Kind) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(kind);
        // SAFETY: a view's own initializer.
        unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] }
    }

    fn hover(&self, event: &NSEvent) {
        let (at, height) = (event.locationInWindow(), self.bounds().size.height);
        redraw_bar_if(change(|bar| {
            let at = bar.look.at(at, height);
            bar.buttons.hover(Some(at))
        }));
    }
}

/// What a key does. These numbers are places on the keyboard, the same for every layout.
fn key(code: u16) -> Option<Key> {
    Some(match code {
        53 => Key::Cancel,
        36 | 76 | 49 => Key::Press,
        48 | 124 => Key::Next,
        123 => Key::Back,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::bar::tests::{the_buttons_stay_where_they_are, view};
    use objc2_app_kit::{NSBitmapImageRep, NSCalibratedRGBColorSpace, NSGraphicsContext};

    #[test]
    fn the_buttons_have_room_for_their_texts() {
        for unit in [1, 2] {
            the_buttons_stay_where_they_are(&Look { unit });
        }
    }

    #[test]
    fn macos_has_every_icon() {
        for icon in [
            Icon::Dot,
            Icon::Pause,
            Icon::Resume,
            Icon::Stop,
            Icon::Discard,
            Icon::Sound,
            Icon::NoSound,
            Icon::Microphone,
            Icon::NoMicrophone,
            Icon::Pointer,
            Icon::Cancel,
        ] {
            let size = image_of(icon, ACCENT).map(|image| image.size());
            let size = size.unwrap_or_else(|| panic!("{icon:?}"));
            assert!(size.width > 4.0 && size.width < 30.0, "{icon:?}: {size:?}");
            assert!(
                size.height > 4.0 && size.height < 30.0,
                "{icon:?}: {size:?}"
            );
        }
    }

    #[test]
    fn keys_do_what_they_do_on_windows() {
        assert_eq!(key(53), Some(Key::Cancel));
        assert_eq!((key(36), key(49)), (Some(Key::Press), Some(Key::Press)));
        assert_eq!((key(48), key(123)), (Some(Key::Next), Some(Key::Back)));
        assert_eq!(key(0), None);
    }

    #[test]
    fn places_on_the_bar_come_back() {
        let look = Look { unit: 2 };
        let part = Rect::new(12, 12, 100, 64);
        let place = look.place(part, 44.0);
        assert_eq!((place.origin.x, place.origin.y), (6.0, 6.0));
        let top_left = CGPoint::new(6.0, 44.0 - 6.0);
        assert_eq!(look.at(top_left, 44.0), Point { x: 12, y: 12 });
        assert_eq!(scaled(part, 1, 2), Rect::new(6, 6, 50, 32));
    }

    /// What `paint` draws on an image of this size: its bytes.
    fn drawn(width: isize, height: isize, paint: impl FnOnce(CGRect)) -> Vec<u8> {
        // SAFETY: macOS makes room for the image, and it stays until its bytes are copied.
        unsafe {
            let image = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                width,
                height,
                8,
                4,
                true,
                false,
                NSCalibratedRGBColorSpace,
                width * 4,
                32,
            )
            .unwrap();
            NSGraphicsContext::saveGraphicsState_class();
            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&image);
            NSGraphicsContext::setCurrentContext(context.as_deref());
            let size = CGSize::new(width as f64, height as f64);
            paint(CGRect::new(CGPoint::ZERO, size));
            NSGraphicsContext::restoreGraphicsState_class();
            std::slice::from_raw_parts(image.bitmapData(), (width * height * 4) as usize).to_vec()
        }
    }

    #[test]
    fn the_frame_goes_on_across_two_screens() {
        let monitor = |rect| Monitor { rect, scale: 1.0 };
        let monitors = [
            monitor(Rect::new(0, 0, 100, 80)),
            monitor(Rect::new(100, 20, 100, 80)),
        ];
        let look = Look { unit: 1 };
        let edge = look.px(FRAME);
        let on = |area| frames_on(area, &look, &monitors);
        let alone = Rect::new(20, 30, 40, 20);
        assert_eq!(on(alone), [alone.inflate(edge)]);
        let area = Rect::new(80, 30, 60, 40);
        let (left, right) = (20 + edge, 40 + edge);
        let (top, height) = (30 - edge, 40 + 2 * edge);
        assert_eq!(
            on(area),
            [
                Rect::new(80 - edge, top, left, height),
                Rect::new(100, top, right, height)
            ]
        );

        // The left part has no edge on its right, where it goes on.
        let whole = to_frame(whole_frame(area, &look), 1);
        let part = to_frame(on(area)[0], 1);
        let picture = drawn(left as isize, height as isize, |_| {
            fill_ring(moved_by(whole, part.origin), 0.0, FRAME, ACCENT);
        });
        let is_drawn = |x: i32, y: i32| picture[(y * left + x) as usize * 4 + 3] > 0;
        assert!(is_drawn(0, height / 2) && is_drawn(left / 2, 0) && is_drawn(left - 1, 0));
        assert!(!is_drawn(left - 1, height / 2) && !is_drawn(left / 2, height / 2));
    }

    /// Everything that is drawn is on the bar, and different for each phase.
    #[test]
    fn draws_every_phase() {
        let look = Look { unit: 1 };
        let mut seen: Vec<Vec<u8>> = Vec::new();
        for phase in [Phase::Ready, Phase::Running, Phase::Paused, Phase::Saving] {
            let mut buttons = Buttons::new(view(phase, 42));
            let (width, height) = buttons.arrange(&look);
            buttons.hovered = Some(Action::Stop);
            let picture = drawn(width as isize, height as isize, |all| {
                draw_bar(&buttons, &look, all);
            });
            assert_eq!(picture[3], 0, "round corners");
            let middle = (height / 2 * width + 3) as usize * 4;
            assert_eq!(picture[middle + 3], 255);
            assert!(!seen.contains(&picture), "{phase:?}");
            seen.push(picture);
        }
    }
}
