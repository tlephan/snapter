//! Picking what to capture: the picture of the screens, shown over all of them and dimmed, with the
//! window under the pointer or the area being dragged lit up.
//!
//! There is a panel for each screen, because a window can't be on two of them. It doesn't make
//! Snapter the active app, so the program that was in front stays there. What is on a panel are
//! layers that the graphics card puts together: when the pointer moves, only their places change.
//!
//! All of it is on the main thread. [`select`] waits for it on the thread of the capture.

use std::cell::RefCell;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Instant;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationDidChangeScreenParametersNotification,
    NSAttributedStringNSStringDrawing as _, NSBackingStoreType, NSColor, NSCursor, NSEvent,
    NSEventModifierFlags, NSFont, NSFontAttributeName, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSPanel, NSScreenSaverWindowLevel, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGColor, CGDisplayBounds, CGEvent, CGImage,
    CGMainDisplayID, CGMutablePath, CGWarpMouseCursorPosition,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSNotification, NSNotificationCenter, NSString,
};
use objc2_quartz_core::{
    kCAFillRuleEvenOdd, kCAFilterNearest, CALayer, CAShapeLayer, CATextLayer, CATransaction,
};

use super::screen::{to_point, Display, Snapshot};
use crate::capture::{Look, Point, Purpose, Rect, Selection, Selector, CELLS};
use crate::error::AppResult;

type Rgb = (u8, u8, u8);
// The same as on Windows (`windows/paint.rs`).
const ACCENT: Rgb = (0x8f, 0x74, 0xff);
const PANEL: Rgb = (0x20, 0x1c, 0x2b);
const PANEL_EDGE: Rgb = (0x5a, 0x52, 0x70);
const PANEL_TEXT: Rgb = (0xff, 0xff, 0xff);
/// How much black is over the picture: 9/16 of the brightness are left.
const DIM: f64 = 7.0 / 16.0;

/// Shows `shot` over the screens until the user picks something. None: they changed their mind.
/// `asked` is when that was wanted. Not for the main thread: this waits for it.
pub fn select(
    shot: Arc<Snapshot>,
    asked: Instant,
    purpose: Purpose,
) -> AppResult<Option<Selection>> {
    let (answer, picked) = mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            open(mtm, shot, purpose, answer);
            log::info!("ready to pick after {} ms", asked.elapsed().as_millis());
        }
    });
    // An error: the overlay is gone without an answer.
    Ok(picked.recv().ok().flatten())
}

thread_local! {
    /// The overlay that is showing, for its views. Only the main thread has one.
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

struct Overlay {
    shot: Arc<Snapshot>,
    selector: Selector,
    hint: &'static str,
    /// In the coordinates of the picture.
    hint_width: i32,
    panes: Vec<Pane>,
    answer: Sender<Option<Selection>>,
}

fn open(
    mtm: MainThreadMarker,
    shot: Arc<Snapshot>,
    purpose: Purpose,
    answer: Sender<Option<Selection>>,
) {
    let selector = Selector::new(
        shot.bounds,
        shot.monitors.clone(),
        shot.windows.clone(),
        shot.pointer,
    );
    let hint = purpose.hint();
    let points = Look::of(&selector, shot.bounds, |_| 0).text_size / shot.unit;
    let hint_width = text(hint, f64::from(points)).size().width * f64::from(shot.unit);
    let panes: Vec<Pane> = shot
        .displays
        .iter()
        .map(|display| Pane::new(mtm, &shot, display))
        .collect();
    let overlay = Overlay {
        selector,
        hint,
        hint_width: hint_width.ceil() as i32,
        panes,
        answer,
        shot,
    };
    // Drawn before the panels show, so they never flash empty.
    overlay.refresh();
    overlay.show(mtm);
    OVERLAY.set(Some(overlay));
}

/// What the user does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Input {
    Move(Point),
    Press(Point),
    Release(Point),
    /// Enter: the whole screen.
    Screen,
    /// Esc or the right button: drops the drag, or else closes.
    Back,
}

/// Returns what was picked once the user is done, which is None if they canceled.
fn act(selector: &mut Selector, input: Input) -> Option<Option<Selection>> {
    match input {
        Input::Move(to) => {
            selector.move_to(to);
            None
        }
        Input::Press(at) => {
            selector.move_to(at);
            selector.press();
            None
        }
        Input::Release(at) => {
            selector.move_to(at);
            selector.release().map(Some)
        }
        Input::Screen => Some(Some(selector.screen())),
        Input::Back => (!selector.abandon_press()).then_some(None),
    }
}

fn handle(input: Input) {
    let done = OVERLAY.with(|cell| {
        let mut overlay = cell.try_borrow_mut().ok()?;
        let overlay = overlay.as_mut()?;
        let done = act(&mut overlay.selector, input);
        if done.is_none() {
            overlay.refresh();
        }
        done
    });
    if let Some(outcome) = done {
        finish(outcome);
    }
}

/// Closes the overlay, whatever is going on in it.
fn finish(outcome: Option<Selection>) {
    let overlay = OVERLAY.with(|cell| cell.try_borrow_mut().ok()?.take());
    if let Some(overlay) = overlay {
        for pane in overlay.panes {
            pane.close();
        }
        let _ = overlay.answer.send(outcome);
    }
}

/// Another window has the keyboard now (Command+Tab, a password prompt): what covers everything must
/// not stay.
fn close_unless_it_has_the_keyboard() {
    let lost = OVERLAY.with(|cell| {
        cell.try_borrow().is_ok_and(|overlay| {
            let overlay = overlay.as_ref();
            overlay.is_some_and(|o| !o.panes.iter().any(|p| p.window.isKeyWindow()))
        })
    });
    if lost {
        finish(None);
    }
}

/// Moves the pointer by pixels of the screen it is on.
fn nudge(dx: i32, dy: i32) {
    let to = OVERLAY.with(|cell| {
        let overlay = cell.try_borrow().ok()?;
        let overlay = overlay.as_ref()?;
        let at = overlay.selector.pointer();
        let step = overlay.shot.display_at(at).map_or(1, |d| d.step);
        let to = Point {
            x: at.x + dx * step,
            y: at.y + dy * step,
        };
        let unit = f64::from(overlay.shot.unit);
        CGWarpMouseCursorPosition(CGPoint::new(f64::from(to.x) / unit, f64::from(to.y) / unit));
        // Otherwise the mouse is ignored for a moment after this.
        CGAssociateMouseAndMouseCursorPosition(true);
        Some(to)
    });
    // There is no event about it.
    if let Some(to) = to {
        handle(Input::Move(to));
    }
}

impl Overlay {
    fn look(&self) -> Look {
        let mut look = Look::of(&self.selector, self.shot.bounds, |_| self.hint_width);
        let (width, height) = self.shot.size_of(self.selector.target().rect);
        look.label = format!("{width} \u{d7} {height}");
        look
    }

    fn refresh(&self) {
        let look = self.look();
        let magnified = magnified(&self.shot, &look, self.selector.pointer());
        CATransaction::begin();
        // Layers glide to their new place otherwise.
        CATransaction::setDisableActions(true);
        for pane in &self.panes {
            pane.draw(&look, self.hint, magnified.as_ref());
        }
        CATransaction::commit();
    }

    fn show(&self, mtm: MainThreadMarker) {
        for pane in &self.panes {
            pane.window.orderFrontRegardless();
        }
        let pointer = self.selector.monitor().rect;
        let bounds = self.shot.bounds;
        let first = self
            .panes
            .iter()
            .find(|p| p.area.offset(bounds.x, bounds.y) == pointer)
            .or(self.panes.first());
        if let Some(pane) = first {
            pane.window.makeKeyAndOrderFront(None);
            pane.window.makeFirstResponder(Some(&pane.view));
            if !pane.window.isKeyWindow() {
                // Esc must work here, so then it is the active app after all.
                NSApplication::sharedApplication(mtm).activate();
            }
        }
        NSCursor::crosshairCursor().set();
    }
}

/// The pixels around the pointer, and where they go: enlarged, to place an edge exactly.
fn magnified(shot: &Snapshot, look: &Look, pointer: Point) -> Option<(CFRetained<CGImage>, Rect)> {
    let display = shot.display_at(pointer)?;
    let cell = (look.panel.width - 2) / CELLS;
    let around = Rect::new(
        (pointer.x - display.rect.x) / display.step - CELLS / 2,
        (pointer.y - display.rect.y) / display.step - CELLS / 2,
        CELLS,
        CELLS,
    );
    let all = Rect::new(
        0,
        0,
        display.rect.width / display.step,
        display.rect.height / display.step,
    );
    // Without those past the edge of the picture.
    let seen = around.intersect(&all);
    let part = CGRect::new(
        CGPoint::new(f64::from(seen.x), f64::from(seen.y)),
        CGSize::new(f64::from(seen.width), f64::from(seen.height)),
    );
    let image = CGImage::with_image_in_rect(Some(&display.image), part)?;
    let place = Rect::new(
        look.panel.x + 1 + (seen.x - around.x) * cell,
        look.panel.y + 1 + (seen.y - around.y) * cell,
        seen.width * cell,
        seen.height * cell,
    );
    Some((image, place))
}

/// The panel on one screen, with its layers from the bottom to the top.
struct Pane {
    window: Retained<Panel>,
    view: Retained<View>,
    /// The part of the picture that is on it.
    area: Rect,
    unit: i32,
    dim: Retained<CAShapeLayer>,
    frame: Retained<CALayer>,
    hint: Retained<CALayer>,
    hint_text: Retained<CATextLayer>,
    panel: Retained<CALayer>,
    magnifier: Retained<CALayer>,
    /// Around the pointer's pixel, dark and light.
    rings: [Retained<CALayer>; 2],
    label: Retained<CATextLayer>,
}

impl Pane {
    fn new(mtm: MainThreadMarker, shot: &Snapshot, display: &Display) -> Self {
        let area = display.rect.offset(-shot.bounds.x, -shot.bounds.y);
        let unit = shot.unit;
        let points = |units: i32| f64::from(units) / f64::from(unit);
        let size = CGSize::new(points(area.width), points(area.height));
        // AppKit measures from the bottom of the primary screen.
        let primary = CGDisplayBounds(CGMainDisplayID()).size.height;
        let bottom = primary - points(display.rect.bottom());
        let place = CGRect::new(CGPoint::new(points(display.rect.x), bottom), size);

        let window = Panel::new(mtm, place);
        let view = View::new(mtm, CGRect::new(CGPoint::ZERO, size));
        let root = CALayer::new();
        root.setMasksToBounds(true);
        view.setLayer(Some(&root));
        view.setWantsLayer(true);

        // Pixels in a point.
        let sharpness = f64::from(unit / display.step);
        let layer = |below: &CALayer| {
            let layer = CALayer::new();
            layer.setContentsScale(sharpness);
            below.addSublayer(&layer);
            layer
        };
        let bordered = |width: f64, edge: Rgb, inside: Option<Rgb>| {
            let layer = layer(&root);
            layer.setBorderWidth(width);
            layer.setBorderColor(Some(&color(edge, 1.0)));
            layer.setBackgroundColor(inside.map(|c| color(c, 1.0)).as_deref());
            layer
        };
        let text_layer = || {
            let layer = CATextLayer::new();
            layer.setContentsScale(sharpness);
            root.addSublayer(&layer);
            layer
        };

        let picture = layer(&root);
        picture.setFrame(CGRect::new(CGPoint::ZERO, size));
        show_image(&picture, Some(&display.image));
        let dim = CAShapeLayer::new();
        dim.setFrame(CGRect::new(CGPoint::ZERO, size));
        dim.setFillColor(Some(&color((0, 0, 0), DIM)));
        // SAFETY: names of constants, which are always there.
        dim.setFillRule(unsafe { kCAFillRuleEvenOdd });
        root.addSublayer(&dim);
        let pixel = points(1);
        let pane = Self {
            area,
            unit,
            dim,
            frame: bordered(pixel, ACCENT, None),
            hint: bordered(pixel, PANEL_EDGE, Some(PANEL)),
            hint_text: text_layer(),
            panel: bordered(pixel, PANEL_EDGE, Some(PANEL)),
            magnifier: layer(&root),
            rings: [
                bordered(pixel, PANEL, None),
                bordered(pixel, PANEL_TEXT, None),
            ],
            label: text_layer(),
            window,
            view,
        };
        // SAFETY: as above.
        pane.magnifier
            .setMagnificationFilter(unsafe { kCAFilterNearest });
        pane.window.setContentView(Some(&pane.view));
        pane.view.watch();
        pane
    }

    /// Where a part of the picture is on the panel. Layers are measured from the bottom.
    fn place(&self, r: Rect) -> CGRect {
        let points = |units: i32| f64::from(units) / f64::from(self.unit);
        CGRect::new(
            CGPoint::new(
                points(r.x - self.area.x),
                points(self.area.bottom() - r.bottom()),
            ),
            CGSize::new(points(r.width), points(r.height)),
        )
    }

    /// Every panel gets all of it: what is on another screen is outside of this one.
    fn draw(&self, look: &Look, hint: &str, magnified: Option<&(CFRetained<CGImage>, Rect)>) {
        let path = CGMutablePath::new();
        // SAFETY: without a transform, there is no pointer to be wrong.
        unsafe {
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), self.place(self.area));
            CGMutablePath::add_rect(Some(&path), std::ptr::null(), self.place(look.target));
        }
        self.dim.setPath(Some(&path));
        self.frame.setFrame(self.place(look.frame));
        self.frame
            .setBorderWidth(f64::from(look.frame_width) / f64::from(self.unit));

        let size = f64::from(look.text_size) / f64::from(self.unit);
        self.hint.setHidden(look.hint.is_none());
        self.hint_text.setHidden(look.hint.is_none());
        if let Some(area) = look.hint {
            self.hint.setFrame(self.place(area));
            write_text(&self.hint_text, hint, size, self.place(area));
        }

        self.panel.setFrame(self.place(look.panel));
        self.magnifier.setHidden(magnified.is_none());
        if let Some((image, place)) = magnified {
            show_image(&self.magnifier, Some(image));
            self.magnifier.setFrame(self.place(*place));
        }
        let cell = (look.panel.width - 2) / CELLS;
        let middle = CELLS / 2 * cell + 1;
        let center = Rect::new(look.panel.x + middle, look.panel.y + middle, cell, cell);
        for (ring, by) in self.rings.iter().zip([2, 1]) {
            ring.setFrame(self.place(center.inflate(by)));
        }
        let mut label = look.panel;
        label.y = label.bottom() - look.label_height;
        label.height = look.label_height;
        write_text(&self.label, &look.label, size, self.place(label));
    }

    fn close(self) {
        // SAFETY: the view was added in `watch`.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.view) };
        self.window.orderOut(None);
        // This may run in a method of the view, so it has to last until that returns.
        let _ = Retained::autorelease_ptr(self.view);
        let _ = Retained::autorelease_ptr(self.window);
    }
}

fn color((r, g, b): Rgb, alpha: f64) -> CFRetained<CGColor> {
    let part = |value: u8| f64::from(value) / 255.0;
    CGColor::new_srgb(part(r), part(g), part(b), alpha)
}

fn show_image(layer: &CALayer, image: Option<&CFRetained<CGImage>>) {
    let image: Option<&AnyObject> = image.map(|image| (**image).as_ref());
    // SAFETY: an image is one of the things a layer can show.
    unsafe { layer.setContents(image) };
}

/// One line of white text of this size, in points.
fn text(line: &str, size: f64) -> Retained<NSAttributedString> {
    // SAFETY: names of attributes, which are always there, with values of the kind they need.
    unsafe {
        let font = NSFont::systemFontOfSize_weight(size, NSFontWeightSemibold);
        let white = NSColor::whiteColor();
        let values: [&AnyObject; 2] = [&font, &white];
        let attributes = NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &values,
        );
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(line),
            Some(&attributes),
        )
    }
}

/// Puts text in the middle of `area`.
fn write_text(layer: &CATextLayer, line: &str, size: f64, area: CGRect) {
    let line = text(line, size);
    let size = line.size();
    let (width, height) = (size.width.ceil(), size.height.ceil());
    // SAFETY: a text with attributes is one of the things such a layer can show.
    unsafe { layer.setString(Some(&line)) };
    layer.setFrame(CGRect::new(
        CGPoint::new(
            area.origin.x + (area.size.width - width) / 2.0,
            area.origin.y + (area.size.height - height) / 2.0,
        ),
        CGSize::new(width, height),
    ));
}

define_class!(
    // SAFETY: a panel can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapterOverlayPanel"]
    struct Panel;

    impl Panel {
        /// Without a title bar, a window only gets the keyboard if it says so.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(resignKeyWindow))]
        fn resign_key(&self) {
            // SAFETY: what this method replaces.
            let _: () = unsafe { msg_send![super(self), resignKeyWindow] };
            // A moment later: it may be the panel on another screen that has it now.
            DispatchQueue::main().exec_async(close_unless_it_has_the_keyboard);
        }
    }
);

impl Panel {
    fn new(mtm: MainThreadMarker, place: CGRect) -> Retained<Self> {
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        // SAFETY: a panel's own initializer.
        let panel: Retained<Self> = unsafe {
            msg_send![
                Self::alloc(mtm),
                initWithContentRect: place,
                styleMask: style,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        let window: &NSWindow = &panel;
        // SAFETY: it is ours, so closing it must not release it.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setFrame_display(place, false);
        // Above the menu bar and the Dock, on every desktop, also over a program in full screen.
        window.setLevel(NSScreenSaverWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        // It has to look as if the screen froze.
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        window.setHasShadow(false);
        window.setOpaque(true);
        window.setHidesOnDeactivate(false);
        window.setMovable(false);
        panel.setBecomesKeyOnlyIfNeeded(false);
        panel
    }
}

define_class!(
    // SAFETY: a view can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "SnapterOverlayView"]
    struct View;

    impl View {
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
            mouse(event, Input::Move);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            mouse(event, Input::Move);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            mouse(event, Input::Press);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            mouse(event, Input::Release);
        }

        /// Dealt with when it is let go, which only comes here if this does.
        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, _event: &NSEvent) {
            handle(Input::Back);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let far = event.modifierFlags().contains(NSEventModifierFlags::Shift);
            match key(event.keyCode(), far) {
                Some(Key::Does(input)) => handle(input),
                Some(Key::Nudges(dx, dy)) => nudge(dx, dy),
                None => {}
            }
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            NSCursor::crosshairCursor().set();
        }

        /// The picture doesn't fit any more.
        #[unsafe(method(screensChanged:))]
        fn screens_changed(&self, _notification: &NSNotification) {
            finish(None);
        }
    }
);

impl View {
    fn new(mtm: MainThreadMarker, frame: CGRect) -> Retained<Self> {
        // SAFETY: a view's own initializer.
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] }
    }

    /// Has it told where the pointer is, also without the keyboard, and when the screens change.
    fn watch(&self) {
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the view has the methods that these call, and stops watching in `Pane::close`.
        unsafe {
            let area = NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                CGRect::ZERO,
                options,
                Some(self),
                None,
            );
            self.addTrackingArea(&area);
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                sel!(screensChanged:),
                Some(NSApplicationDidChangeScreenParametersNotification),
                None,
            );
        }
    }
}

fn mouse(event: &NSEvent, input: impl FnOnce(Point) -> Input) {
    // From the top left corner, unlike the event's own place.
    let Some(event) = event.CGEvent() else {
        return;
    };
    let unit = OVERLAY.with(|cell| Some(cell.try_borrow().ok()?.as_ref()?.shot.unit));
    if let Some(unit) = unit {
        handle(input(to_point(CGEvent::location(Some(&event)), unit)));
    }
}

#[derive(Debug, PartialEq)]
enum Key {
    Does(Input),
    Nudges(i32, i32),
}

/// What a key does. These numbers are places on the keyboard, the same for every layout. `far` is
/// with Shift.
fn key(code: u16, far: bool) -> Option<Key> {
    let step = if far { 10 } else { 1 };
    Some(match code {
        53 => Key::Does(Input::Back),
        36 | 76 => Key::Does(Input::Screen),
        123 => Key::Nudges(-step, 0),
        124 => Key::Nudges(step, 0),
        125 => Key::Nudges(0, step),
        126 => Key::Nudges(0, -step),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::screen::tests::snapshot;
    use super::*;
    use crate::capture::WindowInfo;

    fn p(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    fn selector(shot: &Snapshot) -> Selector {
        let window = WindowInfo {
            rect: Rect::new(20, 20, 30, 30),
            title: "Window".into(),
        };
        Selector::new(
            shot.bounds,
            shot.monitors.clone(),
            vec![window],
            shot.pointer,
        )
    }

    /// What was picked, if the user is done.
    fn picked(selector: &mut Selector, input: Input) -> Option<Option<Rect>> {
        act(selector, input).map(|outcome| outcome.map(|selection| selection.rect))
    }

    #[test]
    fn a_click_a_drag_and_enter_pick_something() {
        let shot = snapshot();
        let mut s = selector(&shot);
        assert_eq!(picked(&mut s, Input::Release(p(25, 25))), None);
        assert_eq!(picked(&mut s, Input::Press(p(25, 25))), None);
        assert_eq!(
            picked(&mut s, Input::Release(p(26, 25))),
            Some(Some(Rect::new(20, 20, 30, 30)))
        );

        let mut s = selector(&shot);
        act(&mut s, Input::Press(p(0, 0)));
        act(&mut s, Input::Move(p(9, 19)));
        assert!(s.is_dragging());
        assert_eq!(
            picked(&mut s, Input::Release(p(9, 19))),
            Some(Some(Rect::new(0, 0, 10, 20)))
        );

        let mut s = selector(&shot);
        act(&mut s, Input::Move(p(100, 20)));
        assert_eq!(
            picked(&mut s, Input::Screen),
            Some(Some(Rect::new(80, 10, 100, 40)))
        );
    }

    #[test]
    fn going_back_drops_the_drag_first_and_then_closes() {
        let mut s = selector(&snapshot());
        act(&mut s, Input::Press(p(0, 0)));
        act(&mut s, Input::Move(p(50, 50)));
        assert_eq!(picked(&mut s, Input::Back), None, "it is still there");
        assert!(!s.is_dragging());
        assert_eq!(picked(&mut s, Input::Back), Some(None));
    }

    #[test]
    fn keys_do_what_the_hint_says() {
        assert_eq!(key(53, false), Some(Key::Does(Input::Back)));
        assert_eq!(key(36, false), Some(Key::Does(Input::Screen)));
        assert_eq!(key(123, false), Some(Key::Nudges(-1, 0)));
        assert_eq!(key(125, true), Some(Key::Nudges(0, 10)), "down");
        assert_eq!(key(0, false), None);
    }

    #[test]
    fn the_magnifier_shows_the_pixels_of_the_screen() {
        let shot = snapshot();
        let look_at = |at: Point| {
            let mut s = selector(&shot);
            s.move_to(at);
            let look = Look::of(&s, shot.bounds, |_| 0);
            let (image, place) = magnified(&shot, &look, at)?;
            let size = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
            let from_panel = (place.x - look.panel.x, place.y - look.panel.y);
            Some((size, from_panel, place.width))
        };
        let cell = 14;
        assert_eq!(
            look_at(p(40, 30)),
            Some(((17, 17), (1, 1), 17 * cell)),
            "in the middle of a screen"
        );
        // At the corner of the other one, whose pixels are two wide: half of them are missing.
        assert_eq!(
            look_at(p(81, 11)),
            Some(((9, 9), (1 + 8 * cell, 1 + 8 * cell), 9 * cell))
        );
        assert_eq!(look_at(p(100, 0)), None, "on no screen");
    }
}
