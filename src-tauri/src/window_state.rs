//! Remembers the main window's size, position and maximized state across launches.
//!
//! Windows specifics handled here:
//! - minimized windows report a bogus position (-32000, -32000), so they are never recorded;
//! - while maximized we keep the last "normal" bounds so un-maximizing restores them;
//! - a saved position on a monitor that is no longer connected is ignored (window is centered).

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalSize, Runtime, WebviewWindow, Window};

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
        if ws.width >= MIN_W && ws.height >= MIN_H && is_on_screen(window, &ws) {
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
    let area = monitor.work_area();
    let side = |size: u32, available: u32| {
        let wanted = (f64::from(size) * monitor.scale_factor()).round() as u32;
        wanted.min(available / 20 * 19)
    };
    let width = side(FALLBACK_W, area.size.width);
    let height = side(FALLBACK_H, area.size.height);
    let x = area.position.x + (area.size.width - width) as i32 / 2;
    let y = area.position.y + (area.size.height - height) as i32 / 2;
    // First onto the screen, so that its scaling applies, and then the size.
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(PhysicalSize::new(width, height));
}

/// Records the current placement into the in-memory config (persisted on close/exit).
pub fn track<R: Runtime>(window: &Window<R>, store: &ConfigStore) {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let position = window.outer_position();
    let size = window.inner_size();
    store.update(|config| {
        if maximized {
            match config.window.as_mut() {
                Some(ws) => ws.maximized = true,
                None => {
                    if let Ok(p) = position {
                        config.window = Some(WindowState {
                            x: p.x + 80,
                            y: p.y + 80,
                            width: FALLBACK_W,
                            height: FALLBACK_H,
                            maximized: true,
                        });
                    }
                }
            }
        } else if let (Ok(p), Ok(s)) = (position, size) {
            if s.width >= MIN_W && s.height >= MIN_H {
                config.window = Some(WindowState {
                    x: p.x,
                    y: p.y,
                    width: s.width,
                    height: s.height,
                    maximized: false,
                });
            }
        }
    });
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
    let theme = match theme {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    if let Err(err) = window.set_theme(theme) {
        log::warn!("could not set window theme: {err}");
    }
}

/// The window's title bar must be at least partly visible on a connected monitor.
fn is_on_screen<R: Runtime>(window: &WebviewWindow<R>, ws: &WindowState) -> bool {
    let monitors = match window.available_monitors() {
        Ok(m) if !m.is_empty() => m,
        _ => return true,
    };
    let left = ws.x;
    let right = ws.x.saturating_add(ws.width as i32);
    let top = ws.y;
    monitors.iter().any(|m| {
        let p = m.position();
        let s = m.size();
        let (ml, mt) = (p.x, p.y);
        let (mr, mb) = (p.x + s.width as i32, p.y + s.height as i32);
        let horizontal_overlap = right.min(mr) - left.max(ml);
        horizontal_overlap >= 120 && top >= mt - 16 && top <= mb - 48
    })
}
