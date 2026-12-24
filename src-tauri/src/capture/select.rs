//! What the pointer selects while the screen is frozen: the window under it, the area being
//! dragged, or a whole screen. Pure logic, without any window or drawing, so it can be tested.

use serde::{Deserialize, Serialize};

/// A pointer that moved less than this (in pixels at 100%) between press and release clicked;
/// one that moved more dragged.
const DRAG_DISTANCE: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// A rectangle in physical pixels. The primary screen's top left corner is (0, 0); screens to
/// the left of it or above it have negative coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains(&self, p: Point) -> bool {
        (self.x..self.right()).contains(&p.x) && (self.y..self.bottom()).contains(&p.y)
    }

    /// The part both have, or an empty rectangle.
    pub fn intersect(&self, other: &Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Rect::new(
            x,
            y,
            (self.right().min(other.right()) - x).max(0),
            (self.bottom().min(other.bottom()) - y).max(0),
        )
    }

    /// The smallest rectangle that has both in it.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    /// Larger by `by` on every side (smaller if negative).
    pub fn inflate(&self, by: i32) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            self.width + 2 * by,
            self.height + 2 * by,
        )
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    /// The rectangle between two pixels, with both of them in it.
    fn spanning(a: Point, b: Point) -> Rect {
        Rect::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs() + 1,
            (a.y - b.y).abs() + 1,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub rect: Rect,
    /// 1.0 at 100%, 1.5 at 150%.
    pub scale: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub rect: Rect,
    pub title: String,
}

/// What to capture.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub rect: Rect,
    /// The window's title, if a window was picked.
    pub title: Option<String>,
}

pub struct Selector {
    bounds: Rect,
    monitors: Vec<Monitor>,
    /// Topmost first.
    windows: Vec<WindowInfo>,
    pointer: Point,
    pressed_at: Option<Point>,
    dragging: bool,
}

impl Selector {
    /// `bounds` is the rectangle around all screens. `windows` are in stacking order, topmost
    /// first.
    pub fn new(
        bounds: Rect,
        monitors: Vec<Monitor>,
        windows: Vec<WindowInfo>,
        pointer: Point,
    ) -> Self {
        let mut selector = Self {
            bounds,
            monitors,
            windows,
            pointer,
            pressed_at: None,
            dragging: false,
        };
        selector.move_to(pointer);
        selector
    }

    pub fn pointer(&self) -> Point {
        self.pointer
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// The screen the pointer is on, or the nearest one: with screens of different sizes, the
    /// rectangle around them has corners that are on no screen.
    pub fn monitor(&self) -> Monitor {
        let distance = |r: &Rect| {
            let dx = (r.x - self.pointer.x)
                .max(self.pointer.x - r.right() + 1)
                .max(0);
            let dy = (r.y - self.pointer.y)
                .max(self.pointer.y - r.bottom() + 1)
                .max(0);
            i64::from(dx).pow(2) + i64::from(dy).pow(2)
        };
        self.monitors
            .iter()
            .min_by_key(|m| distance(&m.rect))
            .cloned()
            .unwrap_or(Monitor {
                rect: self.bounds,
                scale: 1.0,
            })
    }

    pub fn move_to(&mut self, to: Point) {
        self.pointer = Point {
            x: to.x.clamp(self.bounds.x, self.bounds.right() - 1),
            y: to.y.clamp(self.bounds.y, self.bounds.bottom() - 1),
        };
        if let Some(from) = self.pressed_at {
            let far = DRAG_DISTANCE * self.monitor().scale;
            let moved = (self.pointer.x - from.x)
                .abs()
                .max((self.pointer.y - from.y).abs());
            // Once a drag, always a drag: it can be made small again.
            self.dragging |= f64::from(moved) >= far;
        }
    }

    pub fn press(&mut self) {
        self.pressed_at = Some(self.pointer);
        self.dragging = false;
    }

    /// The button is up: that picks what is under the pointer, or the area dragged.
    pub fn release(&mut self) -> Option<Selection> {
        self.pressed_at?;
        let selection = self.target();
        self.abandon_press();
        Some(selection)
    }

    /// Drops a drag in progress. Returns whether there was one.
    pub fn abandon_press(&mut self) -> bool {
        self.dragging = false;
        self.pressed_at.take().is_some()
    }

    /// What would be captured now, and so what is lit up.
    pub fn target(&self) -> Selection {
        if let (true, Some(from)) = (self.dragging, self.pressed_at) {
            return Selection {
                rect: Rect::spanning(from, self.pointer),
                title: None,
            };
        }
        // While the button is down without a drag yet, the window stays the one pressed.
        let at = self.pressed_at.unwrap_or(self.pointer);
        self.windows
            .iter()
            .find(|w| w.rect.contains(at))
            .map(|w| Selection {
                rect: w.rect.intersect(&self.bounds),
                title: Some(w.title.clone()).filter(|t| !t.is_empty()),
            })
            .unwrap_or_else(|| self.screen())
    }

    /// The whole screen the pointer is on.
    pub fn screen(&self) -> Selection {
        Selection {
            rect: self.monitor().rect,
            title: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    /// A 1000 × 800 screen with a smaller one at 200% on its left, and three windows.
    fn selector() -> Selector {
        let monitors = vec![
            Monitor {
                rect: Rect::new(0, 0, 1000, 800),
                scale: 1.0,
            },
            Monitor {
                rect: Rect::new(-500, 100, 500, 400),
                scale: 2.0,
            },
        ];
        let window = |x, y, w, h, title: &str| WindowInfo {
            rect: Rect::new(x, y, w, h),
            title: title.into(),
        };
        let windows = vec![
            window(100, 100, 200, 200, "Top"),
            window(50, 50, 500, 500, "Below"),
            window(900, 700, 300, 300, ""), // partly off screen, no title
        ];
        Selector::new(Rect::new(-500, 0, 1500, 800), monitors, windows, p(0, 0))
    }

    #[test]
    fn the_topmost_window_under_the_pointer_is_the_target() {
        let mut s = selector();
        s.move_to(p(150, 150));
        assert_eq!(s.target().title.as_deref(), Some("Top"));
        s.move_to(p(300, 150)); // one past Top's right edge
        assert_eq!(s.target().title.as_deref(), Some("Below"));
        s.move_to(p(950, 750));
        assert_eq!(
            s.target(),
            Selection {
                rect: Rect::new(900, 700, 100, 100),
                title: None
            },
            "cut to what is on screen"
        );
        s.move_to(p(700, 20));
        assert_eq!(s.target().rect, Rect::new(0, 0, 1000, 800), "the desktop");
        s.move_to(p(-10, 200));
        assert_eq!(s.target().rect, Rect::new(-500, 100, 500, 400));
    }

    #[test]
    fn a_click_takes_the_window_and_a_drag_takes_the_area() {
        let mut s = selector();
        s.move_to(p(299, 150));
        s.press();
        s.move_to(p(301, 150)); // a shaky click, ending over another window
        assert!(!s.is_dragging());
        assert_eq!(s.release().unwrap().title.as_deref(), Some("Top"));

        s.move_to(p(400, 300));
        s.press();
        s.move_to(p(200, 250));
        assert!(s.is_dragging());
        let area = s.release().unwrap();
        assert_eq!(
            area.rect,
            Rect::new(200, 250, 201, 51),
            "both ends included"
        );
        assert_eq!(area.title, None);
        assert!(s.release().is_none(), "nothing is pressed any more");
    }

    #[test]
    fn a_drag_can_end_small_and_cover_two_screens() {
        let mut s = selector();
        s.move_to(p(-20, 300));
        s.press();
        s.move_to(p(-14, 300));
        assert!(!s.is_dragging(), "6 pixels are 3 at 200%");
        s.move_to(p(30, 310));
        assert_eq!(s.target().rect, Rect::new(-20, 300, 51, 11));
        s.move_to(p(-20, 300));
        assert_eq!(s.release().unwrap().rect, Rect::new(-20, 300, 1, 1));
    }

    #[test]
    fn a_drag_can_be_dropped() {
        let mut s = selector();
        assert!(!s.abandon_press());
        s.move_to(p(150, 150));
        s.press();
        s.move_to(p(600, 600));
        assert!(s.abandon_press());
        assert!(!s.is_dragging());
        assert!(s.release().is_none());
    }

    #[test]
    fn the_pointer_stays_on_the_screens() {
        let mut s = selector();
        s.press();
        s.move_to(p(5000, -5000));
        assert_eq!(s.pointer(), p(999, 0));
        s.move_to(p(-400, 20)); // above the small screen, in the corner no screen covers
        assert_eq!(s.monitor().rect.x, -500);
    }

    #[test]
    fn rectangles() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 8, 10, 10);
        assert_eq!(a.intersect(&b), Rect::new(5, 8, 5, 2));
        assert_eq!(a.union(&b), Rect::new(0, 0, 15, 18));
        assert!(a.intersect(&Rect::new(20, 20, 5, 5)).is_empty());
        assert_eq!(Rect::default().union(&b), b);
        assert_eq!(b.inflate(2), Rect::new(3, 6, 14, 14));
        assert_eq!(b.offset(-5, -8), a);
    }

    #[test]
    fn without_a_known_screen_everything_is_the_screen() {
        let bounds = Rect::new(-500, 0, 1500, 800);
        let s = Selector::new(bounds, Vec::new(), Vec::new(), p(0, 0));
        assert_eq!(s.monitor().scale, 1.0);
        assert_eq!(s.target().rect, bounds);
    }

    #[test]
    fn empty_rectangles_add_nothing() {
        let a = Rect::new(3, 4, 10, 10);
        assert_eq!(a.union(&Rect::new(90, 90, 0, 5)), a);
        assert_eq!(Rect::new(90, 90, 5, 0).union(&a), a);
        assert!(Rect::new(0, 0, -1, 5).is_empty() && !a.is_empty());
        // The right and bottom edges are the first pixels outside.
        assert!(a.contains(p(3, 4)) && a.contains(p(12, 13)));
        assert!(!a.contains(p(13, 13)) && !a.contains(p(12, 14)));
    }
}
