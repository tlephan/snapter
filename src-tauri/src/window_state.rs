//! Remembers the main window's size, position and maximized state across launches.
//!
//! Windows specifics handled here:
//! - minimized windows report a bogus position (-32000, -32000), so they are never recorded;
//! - while maximized we keep the last "normal" bounds so un-maximizing restores them;
//! - a saved position on a monitor that is no longer connected is ignored (window is centered).

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize, Runtime, WebviewWindow, Window};

use crate::config::{Config, ConfigStore};

const MIN_W: u32 = 400;
const MIN_H: u32 = 300;
/// Size on the first start, at 100% scaling. Same as in tauri.conf.json.
const FALLBACK_W: u32 = 1240;
const FALLBACK_H: u32 = 800;

/// Outer position + inner size in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Applies the saved placement and theme before the window is first shown.
/// Maximizing is deferred until the window is revealed (it would otherwise show the window).
pub fn restore<R: Runtime>(window: &WebviewWindow<R>, config: &Config) {
    if let Some(ws) = config.window {
        if is_usable(&ws, &screens(window)) {
            let _ = window.set_position(PhysicalPosition::new(ws.x, ws.y));
            let _ = window.set_size(PhysicalSize::new(ws.width, ws.height));
        } else {
            place_in_the_middle(window);
        }
    } else {
        place_in_the_middle(window);
    }
    apply_theme(window, &config.settings.theme);
    disable_transitions(window);
}

/// Gives the window its first size, in the middle of the primary screen. Windows may have made it
/// for a screen with other scaling, where it would be too small or too large on this one.
fn place_in_the_middle<R: Runtime>(window: &WebviewWindow<R>) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        let _ = window.center();
        return;
    };
    let (position, size) = middle_of(monitor.work_area(), monitor.scale_factor());
    // First onto the screen, so that its scaling applies, and then the size.
    let _ = window.set_position(position);
    let _ = window.set_size(size);
}

/// The window's first size, in the middle of `area`, with some room around it.
fn middle_of(
    area: &PhysicalRect<i32, u32>,
    scale: f64,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let side = |size: u32, available: u32| {
        let wanted = (f64::from(size) * scale).round() as u32;
        wanted.min(available / 20 * 19)
    };
    let width = side(FALLBACK_W, area.size.width);
    let height = side(FALLBACK_H, area.size.height);
    let x = area.position.x + (area.size.width - width) as i32 / 2;
    let y = area.position.y + (area.size.height - height) as i32 / 2;
    (
        PhysicalPosition::new(x, y),
        PhysicalSize::new(width, height),
    )
}

/// Records the current placement into the in-memory config (persisted on close/exit).
pub fn track<R: Runtime>(window: &Window<R>, store: &ConfigStore) {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let position = window.outer_position().ok();
    let size = window.inner_size().ok();
    store.update(|config| config.window = placement(config.window, maximized, position, size));
}

/// What to remember of a window that is showing. `before` is what was remembered so far.
fn placement(
    before: Option<WindowState>,
    maximized: bool,
    position: Option<PhysicalPosition<i32>>,
    size: Option<PhysicalSize<u32>>,
) -> Option<WindowState> {
    if maximized {
        return match before {
            Some(ws) => Some(WindowState {
                maximized: true,
                ..ws
            }),
            None => position.map(|p| WindowState {
                x: p.x + 80,
                y: p.y + 80,
                width: FALLBACK_W,
                height: FALLBACK_H,
                maximized: true,
            }),
        };
    }
    match (position, size) {
        (Some(p), Some(s)) if s.width >= MIN_W && s.height >= MIN_H => Some(WindowState {
            x: p.x,
            y: p.y,
            width: s.width,
            height: s.height,
            maximized: false,
        }),
        _ => before,
    }
}

/// Turns off the window's fade when it hides, so a capture right after doesn't catch it.
fn disable_transitions<R: Runtime>(window: &WebviewWindow<R>) {
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let yes = windows::core::BOOL::from(true);
    // SAFETY: our own window, and a pointer to a local of the size given.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const yes).cast(),
            size_of_val(&yes) as u32,
        )
    };
    if let Err(err) = result {
        log::warn!("could not turn off window transitions: {err}");
    }
}

/// Sets the native title bar theme. `"system"` follows Windows.
pub fn apply_theme<R: Runtime>(window: &WebviewWindow<R>, theme: &str) {
    if let Err(err) = window.set_theme(theme_of(theme)) {
        log::warn!("could not set window theme: {err}");
    }
}

fn theme_of(name: &str) -> Option<tauri::Theme> {
    match name {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    }
}

type Screen = (PhysicalPosition<i32>, PhysicalSize<u32>);

/// The connected monitors. Empty if Windows doesn't tell.
fn screens<R: Runtime>(window: &WebviewWindow<R>) -> Vec<Screen> {
    let monitors = window.available_monitors().unwrap_or_default();
    monitors
        .iter()
        .map(|m| (*m.position(), *m.size()))
        .collect()
}

/// Whether the window can go back to where it was: it isn't too small, and its title bar is at
/// least partly visible on a connected monitor, as far as those are known.
fn is_usable(ws: &WindowState, screens: &[Screen]) -> bool {
    if ws.width < MIN_W || ws.height < MIN_H {
        return false;
    }
    let left = ws.x;
    let right = ws.x.saturating_add(ws.width as i32);
    let top = ws.y;
    let on_screen = screens.iter().any(|(p, s)| {
        let (ml, mt) = (p.x, p.y);
        let (mr, mb) = (p.x + s.width as i32, p.y + s.height as i32);
        let horizontal_overlap = right.min(mr) - left.max(ml);
        horizontal_overlap >= 120 && top >= mt - 16 && top <= mb - 48
    });
    screens.is_empty() || on_screen
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACED: WindowState = WindowState {
        x: 100,
        y: 50,
        width: 1000,
        height: 700,
        maximized: false,
    };

    fn position(x: i32, y: i32) -> Option<PhysicalPosition<i32>> {
        Some(PhysicalPosition::new(x, y))
    }

    fn size(width: u32, height: u32) -> Option<PhysicalSize<u32>> {
        Some(PhysicalSize::new(width, height))
    }

    #[test]
    fn a_window_only_goes_back_to_where_it_can_be_seen() {
        let screen = |x, y| (PhysicalPosition::new(x, y), PhysicalSize::new(1920, 1080));
        // The second one is to the left of the first.
        let screens = [screen(0, 0), screen(-1920, 0)];
        let at = |x, y| WindowState { x, y, ..PLACED };
        for (ws, usable) in [
            (PLACED, true),
            (at(-1500, 50), true),
            // 120 pixels of it are enough to drag it back.
            (at(1800, 50), true),
            (at(1801, 50), false),
            (at(-1920 - 880, 50), true),
            (at(-1920 - 881, 50), false),
            // The title bar is above the screen, or below it.
            (at(100, -16), true),
            (at(100, -17), false),
            (at(100, 1032), true),
            (at(100, 1033), false),
            // A damaged config.
            (at(i32::MAX, 50), false),
            (
                WindowState {
                    width: 399,
                    ..PLACED
                },
                false,
            ),
            (
                WindowState {
                    height: 299,
                    ..PLACED
                },
                false,
            ),
        ] {
            assert_eq!(is_usable(&ws, &screens), usable, "{ws:?}");
        }
        assert!(!is_usable(&at(-1500, 50), &screens[..1]), "unplugged");
        assert!(is_usable(&at(-1500, 50), &[]), "no screens are known");
    }

    #[test]
    fn the_first_size_follows_the_scaling_and_fits_the_screen() {
        let area = |x, y, width, height| PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(width, height),
        };
        let place = |area, scale| {
            let (p, s) = middle_of(&area, scale);
            (p.x, p.y, s.width, s.height)
        };
        assert_eq!(place(area(0, 0, 1920, 1040), 1.0), (340, 120, 1240, 800));
        assert_eq!(
            place(area(-3840, 100, 3840, 2080), 2.0),
            (-3840 + 680, 100 + 240, 2480, 1600)
        );
        // Too large for this one: 19/20 of it.
        assert_eq!(place(area(0, 0, 1000, 600), 1.0), (25, 15, 950, 570));
    }

    #[test]
    fn a_normal_window_is_remembered_as_it_is() {
        let now = placement(None, false, position(100, 50), size(1000, 700));
        assert_eq!(now, Some(PLACED));
        let moved = placement(now, false, position(-7, 8), size(400, 300));
        assert_eq!(
            moved,
            Some(WindowState {
                x: -7,
                y: 8,
                width: 400,
                height: 300,
                maximized: false
            })
        );
        // Unlikely ones are not.
        for (p, s) in [
            (position(1, 1), size(399, 700)),
            (position(1, 1), size(1000, 299)),
            (None, size(1000, 700)),
            (position(1, 1), None),
        ] {
            assert_eq!(placement(now, false, p, s), now);
            assert_eq!(placement(None, false, p, s), None);
        }
    }

    #[test]
    fn a_maximized_window_keeps_its_normal_size() {
        let (p, s) = (position(-8, -8), size(1936, 1056));
        let maximized = placement(Some(PLACED), true, p, s);
        assert_eq!(
            maximized,
            Some(WindowState {
                maximized: true,
                ..PLACED
            })
        );
        // It was maximized before it was ever seen at a normal size.
        assert_eq!(
            placement(None, true, p, s),
            Some(WindowState {
                x: 72,
                y: 72,
                width: FALLBACK_W,
                height: FALLBACK_H,
                maximized: true
            })
        );
        assert_eq!(placement(None, true, None, s), None);
        assert_eq!(
            placement(maximized, false, position(100, 50), size(1000, 700)),
            Some(PLACED)
        );
    }

    #[test]
    fn unknown_themes_follow_windows() {
        assert_eq!(theme_of("light"), Some(tauri::Theme::Light));
        assert_eq!(theme_of("dark"), Some(tauri::Theme::Dark));
        assert_eq!(theme_of("system"), None);
        assert_eq!(theme_of(""), None);
    }
}
