//! What the overlay shows, and where: the lit target with its frame, the magnifier with the size
//! below it, and the hint. The same on every system; `platform` draws it.

use super::select::{Point, Rect, Selector};

const HINT: &str =
    "Drag to take an area   \u{b7}   Click to take a window   \u{b7}   Enter: whole screen   \u{b7}   Esc: cancel";
/// The user didn't press a key for this one, so it says where it comes from.
const HINT_FOR_AGENT: &str =
    "An AI agent asks for a capture   \u{b7}   Drag: area   \u{b7}   Click: window   \u{b7}   Enter: whole screen   \u{b7}   Esc: cancel";
const HINT_FOR_RECORDING: &str =
    "Drag to record an area   \u{b7}   Click to record a window   \u{b7}   Enter: whole screen   \u{b7}   Esc: cancel";

/// What the user picks for, which the hint at the top says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Capture,
    Agent,
    Recording,
}

impl Purpose {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Capture => HINT,
            Self::Agent => HINT_FOR_AGENT,
            Self::Recording => HINT_FOR_RECORDING,
        }
    }
}

// Sizes at 100% scaling.
const FRAME: f64 = 2.0;
const TEXT_SIZE: f64 = 14.0;
const LABEL_HEIGHT: f64 = 26.0;
const HINT_HEIGHT: f64 = 38.0;
const HINT_TOP: f64 = 28.0;
const PANEL_DISTANCE: f64 = 22.0;
const CELL: f64 = 7.0;
/// Pixels across the magnifier. Odd, so the pointer's pixel is in the middle.
pub const CELLS: i32 = 17;

/// Everything on the overlay besides the dimmed picture. The coordinates start at the top left
/// corner of the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub target: Rect,
    /// The frame's outer edge.
    pub frame: Rect,
    pub frame_width: i32,
    /// The magnifier and the size below it.
    pub panel: Rect,
    pub label_height: i32,
    /// The pixel in the middle of the magnifier.
    pub pointer: Point,
    pub label: String,
    pub hint: Option<Rect>,
    pub text_size: i32,
}

impl Look {
    /// `hint_width` measures the hint in a text of the size it is given.
    pub fn of(selector: &Selector, bounds: Rect, hint_width: impl FnOnce(i32) -> i32) -> Self {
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
                let width = hint_width(text_size) + 2 * px(18.0);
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

#[cfg(test)]
mod tests {
    use super::super::select::Monitor;
    use super::*;

    #[test]
    fn the_panel_stays_on_its_screen() {
        let screen = Rect::new(0, 0, 1000, 800);
        let place = |x, y| place_panel(Point { x, y }, (120, 150), 20, screen);
        assert_eq!(place(100, 100), Rect::new(120, 120, 120, 150));
        assert_eq!(place(990, 100), Rect::new(850, 120, 120, 150));
        assert_eq!(place(990, 790), Rect::new(850, 620, 120, 150));
    }

    #[test]
    fn the_hint_is_in_the_middle_and_gets_out_of_the_way() {
        let bounds = Rect::new(-100, 0, 1000, 800);
        let monitors = vec![Monitor {
            rect: bounds,
            scale: 2.0,
        }];
        let mut selector = Selector::new(bounds, monitors, Vec::new(), Point { x: 400, y: 600 });
        let look = |selector: &Selector| {
            Look::of(selector, bounds, |size| {
                assert_eq!(size, 28, "twice as large at 200%");
                328
            })
        };
        assert_eq!(look(&selector).hint, Some(Rect::new(300, 56, 400, 76)));
        assert_eq!(look(&selector).pointer, Point { x: 500, y: 600 });
        selector.move_to(Point { x: 400, y: 80 });
        assert_eq!(look(&selector).hint, None, "it is pointed at");
        selector.move_to(Point { x: 400, y: 600 });
        selector.press();
        selector.move_to(Point { x: 500, y: 700 });
        let dragging = look(&selector);
        assert_eq!(dragging.hint, None);
        assert_eq!(dragging.label, "101 \u{d7} 101");
    }

    #[test]
    fn the_hint_says_what_the_area_is_for_and_how_to_get_out() {
        let hints = [Purpose::Capture, Purpose::Agent, Purpose::Recording].map(Purpose::hint);
        for hint in hints {
            assert!(hint.contains("Esc: cancel") && hint.contains("Enter: whole screen"));
        }
        let says = |text: &str| hints.map(|hint| hint.contains(text));
        assert_eq!(says("AI agent"), [false, true, false]);
        assert_eq!(says("record"), [false, false, true]);
    }
}
