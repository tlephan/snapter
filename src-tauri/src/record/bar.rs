//! What is on the recording bar, where, and what a click or a key on it does: the same on both
//! systems. Their windows, and how they are drawn, are in `platform/…/record/bar.rs`. Pure.
//!
//! Lengths are in the coordinates of the screens, as everywhere. [`Look::px`] makes them.

use super::clock::{Time, SECOND};
use super::recorder::Options;
use super::Finished;
use crate::capture::{Monitor, Point, Rect};
use crate::error::AppResult;

// Sizes at 100% scaling.
const HEIGHT: f64 = 44.0;
const MARGIN: f64 = 6.0;
const PADDING: f64 = 12.0;
const GAP: f64 = 4.0;
const ICON_GAP: f64 = 8.0;
const DISTANCE: f64 = 14.0;
const COUNT_SIDE: f64 = 132.0;
pub const TEXT_SIZE: f64 = 14.0;
pub const ICON_SIZE: f64 = 15.0;
pub const COUNT_TEXT: f64 = 84.0;
/// How wide the frame around the area is.
pub const FRAME: f64 = 3.0;

/// Milliseconds between two looks at what the recording does.
pub const TICK: u32 = 50;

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
    /// Windows shuts down: completes the file now, whatever the user was doing. macOS asks the app to
    /// quit instead, which completes the file, too.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    fn end_now(&mut self);
    /// What became of it, and whether the user doesn't want it. None: they never began.
    fn outcome(self: Box<Self>) -> AppResult<Option<(Finished, bool)>>;
}

/// Each system has its own pictures for these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Dot,
    Pause,
    Resume,
    Stop,
    Discard,
    Sound,
    NoSound,
    Microphone,
    NoMicrophone,
    Pointer,
    Cancel,
}

/// The color of an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tint {
    Plain,
    /// Something that is turned on.
    On,
    Quiet,
    Red,
}

/// A button, or a text if it has no action.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub action: Option<Action>,
    pub icon: Option<Icon>,
    pub tint: Tint,
    pub text: String,
    /// Something that is turned off.
    pub is_quiet: bool,
    pub rect: Rect,
}

impl Part {
    /// Where the icon and the text go.
    pub fn inside(&self, look: &impl Look) -> (Option<Rect>, Rect) {
        let mut text = self.rect;
        text.x += look.px(PADDING);
        text.width -= 2 * look.px(PADDING);
        let icon = self.icon.map(|_| {
            let icon = Rect::new(text.x, text.y, look.px(ICON_SIZE), text.height);
            let used = icon.width + look.px(ICON_GAP);
            text.x += used;
            text.width -= used;
            icon
        });
        (icon, text)
    }
}

/// The fonts and the scaling of the screen that the bar is on.
pub trait Look {
    /// A size at 100% scaling in the coordinates of the screens.
    fn px(&self, size: f64) -> i32;
    /// How wide a text on the bar is.
    fn width_of(&self, text: &str) -> i32;
}

/// What is on the bar, without its places.
fn parts_of(view: &View) -> Vec<Part> {
    let part = |action, icon, text: &str| Part {
        action,
        icon,
        tint: Tint::Plain,
        text: text.to_owned(),
        is_quiet: false,
        rect: Rect::default(),
    };
    let button = |action, icon, text: &str| part(Some(action), Some(icon), text);
    let switch = |action, on: bool, icons: [Icon; 2], name: &str| Part {
        is_quiet: !on,
        tint: if on { Tint::On } else { Tint::Quiet },
        ..button(
            action,
            icons[usize::from(!on)],
            &format!("{name} {}", if on { "on" } else { "off" }),
        )
    };
    let time = |icon, tint| Part {
        tint,
        ..part(None, Some(icon), &duration(view.elapsed * SECOND))
    };
    let Options {
        sound,
        microphone,
        pointer,
    } = view.options;
    let cancel = button(Action::Cancel, Icon::Cancel, "Cancel");
    let stop = button(Action::Stop, Icon::Stop, "Stop");
    let discard = button(Action::Discard, Icon::Discard, "Discard");
    match view.phase {
        Phase::Ready => vec![
            button(Action::Record, Icon::Dot, "Record"),
            switch(Action::Sound, sound, [Icon::Sound, Icon::NoSound], "Sound"),
            switch(
                Action::Microphone,
                microphone,
                [Icon::Microphone, Icon::NoMicrophone],
                "Microphone",
            ),
            switch(Action::Pointer, pointer, [Icon::Pointer; 2], "Pointer"),
            cancel,
        ],
        Phase::Countdown(_) => vec![part(None, None, "Get ready"), cancel],
        Phase::Running => vec![
            time(Icon::Dot, Tint::Red),
            button(Action::Pause, Icon::Pause, "Pause"),
            stop,
            discard,
        ],
        Phase::Paused => vec![
            time(Icon::Pause, Tint::Quiet),
            button(Action::Resume, Icon::Resume, "Resume"),
            stop,
            discard,
        ],
        Phase::Saving => vec![part(None, None, "Saving\u{2026}")],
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
pub fn layout(view: &View, look: &impl Look) -> ((i32, i32), Vec<Part>) {
    let (height, margin) = (look.px(HEIGHT), look.px(MARGIN));
    let mut parts = parts_of(view);
    let mut x = margin;
    for part in &mut parts {
        let text = if part.action.is_none() && part.icon.is_some() {
            // As wide as any time of its length, so the buttons stay where they are.
            part.text.replace(|c: char| c.is_ascii_digit(), "0")
        } else {
            part.text.clone()
        };
        let mut width = look.width_of(&text) + 2 * look.px(PADDING);
        if part.icon.is_some() {
            width += look.px(ICON_SIZE) + look.px(ICON_GAP);
        }
        part.rect = Rect::new(x, margin, width, height - 2 * margin);
        x = part.rect.right() + look.px(GAP);
    }
    ((x - look.px(GAP) + margin, height), parts)
}

/// Where a bar of this size goes: near the area, or where the user moved it to (`moved`).
pub fn place(
    size: (i32, i32),
    area: Rect,
    monitor: &Monitor,
    moved: Option<Rect>,
    look: &impl Look,
) -> Rect {
    match moved {
        Some(now) => {
            let middle = now.x + now.width / 2;
            let at = Rect::new(middle - size.0 / 2, now.y, size.0, size.1);
            keep_inside(at, monitor.rect)
        }
        None => place_near(size, area, monitor.rect, look.px(DISTANCE)),
    }
}

/// Below the area, or above it, or else over its lower edge.
fn place_near((width, height): (i32, i32), area: Rect, screen: Rect, distance: i32) -> Rect {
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

/// Where the numbers count down: in the middle of the area.
pub fn place_count(area: Rect, look: &impl Look) -> Rect {
    let side = look.px(COUNT_SIDE);
    Rect::new(
        area.x + (area.width - side) / 2,
        area.y + (area.height - side) / 2,
        side,
        side,
    )
}

/// The screen that most of the area is on.
pub fn monitor_of(area: Rect, monitors: &[Monitor]) -> Monitor {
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

/// A key that does something on the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Cancel,
    /// Presses the button that has the focus.
    Press,
    Next,
    Back,
}

/// The bar as the user works with it.
pub struct Buttons {
    /// What it shows now.
    pub view: View,
    pub parts: Vec<Part>,
    pub hovered: Option<Action>,
    /// The button that [`Key::Press`] presses.
    pub focus: Option<Action>,
    pressed: Option<Action>,
}

impl Buttons {
    pub fn new(view: View) -> Self {
        Self {
            view,
            parts: Vec::new(),
            hovered: None,
            focus: Some(Action::Record),
            pressed: None,
        }
    }

    /// Lays the parts out. Returns the size of the bar.
    pub fn arrange(&mut self, look: &impl Look) -> (i32, i32) {
        let (size, parts) = layout(&self.view, look);
        self.parts = parts;
        size
    }

    /// Whether the bar may have the keyboard. While it records, the user works with another program.
    pub fn takes_keys(&self) -> bool {
        self.view.phase == Phase::Ready
    }

    /// Shows something else from now on. Returns whether the keyboard is to be given back.
    pub fn show(&mut self, view: View) -> bool {
        let had_keys = self.takes_keys();
        self.view = view;
        let gives_back = had_keys && !self.takes_keys();
        if gives_back {
            self.focus = None;
        }
        gives_back
    }

    pub fn at(&self, at: Point) -> Option<Action> {
        self.parts
            .iter()
            .find_map(|part| part.action.filter(|_| part.rect.contains(at)))
    }

    /// The pointer is there now, or no longer on the bar. Returns whether that looks different.
    pub fn hover(&mut self, at: Option<Point>) -> bool {
        let hovered = at.and_then(|at| self.at(at));
        if at.is_none() {
            self.pressed = None;
        }
        std::mem::replace(&mut self.hovered, hovered) != hovered
    }

    pub fn press(&mut self, at: Point) {
        self.pressed = self.at(at);
    }

    /// Returns the button that was clicked: down and up were both on it.
    pub fn release(&mut self, at: Point) -> Option<Action> {
        let pressed = self.pressed.take();
        self.at(at).filter(|action| Some(*action) == pressed)
    }

    /// Returns the button that a key presses. The focus may have moved, too.
    pub fn key(&mut self, key: Key) -> Option<Action> {
        if !self.takes_keys() {
            return None;
        }
        let buttons: Vec<Action> = self.parts.iter().filter_map(|part| part.action).collect();
        let by = match key {
            Key::Cancel => return Some(Action::Cancel),
            Key::Press => return self.focus,
            _ if buttons.is_empty() => return None,
            Key::Next => 1,
            Key::Back => buttons.len() - 1,
        };
        let now = buttons.iter().position(|b| Some(*b) == self.focus);
        self.focus = Some(buttons[now.map_or(0, |now| (now + by) % buttons.len())]);
        None
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const OPTIONS: Options = Options {
        sound: true,
        microphone: false,
        pointer: true,
    };

    pub fn view(phase: Phase, elapsed: i64) -> View {
        View {
            phase,
            options: OPTIONS,
            elapsed,
        }
    }

    /// Every letter is as wide as the others.
    struct Plain;

    impl Look for Plain {
        fn px(&self, size: f64) -> i32 {
            size as i32
        }
        fn width_of(&self, text: &str) -> i32 {
            7 * text.chars().count() as i32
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

    /// Also called with the fonts of each system.
    pub fn the_buttons_stay_where_they_are(look: &impl Look) {
        let places = |elapsed| {
            let (size, parts) = layout(&view(Phase::Running, elapsed), look);
            assert!(parts.windows(2).all(|p| p[0].rect.right() < p[1].rect.x));
            assert!(parts.iter().all(|p| p.rect.right() < size.0));
            for part in &parts {
                let (icon, text) = part.inside(look);
                assert!(icon.is_none_or(|icon| icon.right() < text.x));
                assert!(text.width >= look.width_of(&part.text));
                assert!(text.right() < part.rect.right());
            }
            (size, parts.iter().map(|p| p.rect).collect::<Vec<_>>())
        };
        assert_eq!(places(0), places(11));
        assert_eq!(places(0), places(599));
        assert_ne!(places(0), places(600));
    }

    #[test]
    fn the_buttons_stay_where_they_are_while_the_time_goes_on() {
        the_buttons_stay_where_they_are(&Plain);
    }

    #[test]
    fn the_bar_keeps_out_of_the_way_if_it_can() {
        let screen = Rect::new(-1000, 0, 1000, 800);
        let place = |area| place_near((300, 44), area, screen, 14);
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
    fn it_stays_where_the_user_puts_it() {
        let monitor = Monitor {
            rect: Rect::new(0, 0, 1000, 800),
            scale: 1.0,
        };
        let area = Rect::new(100, 100, 300, 300);
        let place = |size, moved| super::place(size, area, &monitor, moved, &Plain);
        assert_eq!(place((200, 44), None), Rect::new(150, 414, 200, 44));
        let moved = Some(Rect::new(600, 20, 200, 44));
        assert_eq!(place((100, 44), moved), Rect::new(650, 20, 100, 44));
        assert_eq!(place((900, 44), moved).right(), 1000);
        assert_eq!(place_count(area, &Plain), Rect::new(184, 184, 132, 132));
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

    fn buttons(phase: Phase) -> Buttons {
        let mut buttons = Buttons::new(view(phase, 0));
        buttons.arrange(&Plain);
        buttons
    }

    impl Buttons {
        /// A place on this button.
        pub fn place_of(&self, action: Action) -> Point {
            let part = self.parts.iter().find(|p| p.action == Some(action));
            let rect = part.unwrap().rect;
            Point {
                x: rect.x + 3,
                y: rect.y + 3,
            }
        }
    }

    #[test]
    fn a_click_is_down_and_up_on_the_same_button() {
        let mut bar = buttons(Phase::Ready);
        let (record, sound) = (bar.place_of(Action::Record), bar.place_of(Action::Sound));
        assert_eq!(bar.release(record), None);
        bar.press(sound);
        assert_eq!(bar.release(record), None);
        bar.press(sound);
        assert_eq!(bar.release(sound), Some(Action::Sound));
        assert_eq!(bar.release(sound), None, "once");

        assert!(bar.hover(Some(sound)) && !bar.hover(Some(sound)));
        assert_eq!(bar.hovered, Some(Action::Sound));
        bar.press(sound);
        assert!(bar.hover(None));
        assert_eq!(bar.release(sound), None, "the pointer was away");
        assert_eq!(bar.at(Point { x: 0, y: 0 }), None, "beside the buttons");
    }

    #[test]
    fn the_keyboard_works_until_it_records() {
        let mut bar = buttons(Phase::Ready);
        assert_eq!(bar.key(Key::Press), Some(Action::Record));
        assert_eq!(bar.key(Key::Next), None);
        assert_eq!(bar.key(Key::Press), Some(Action::Sound));
        bar.key(Key::Back);
        bar.key(Key::Back);
        assert_eq!(bar.key(Key::Press), Some(Action::Cancel), "round the end");
        assert_eq!(bar.key(Key::Cancel), Some(Action::Cancel));

        assert!(!bar.show(view(Phase::Ready, 1)));
        assert!(bar.show(view(Phase::Countdown(3), 0)), "now it goes back");
        assert!(!bar.show(view(Phase::Running, 0)), "once");
        assert_eq!(bar.focus, None);
        for key in [Key::Cancel, Key::Press, Key::Next] {
            assert_eq!(bar.key(key), None, "the keys are for another program");
        }
    }
}
