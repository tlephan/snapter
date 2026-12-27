//! Notification-area (system tray) icon: left click opens the window, right click shows a menu
//! that can also start a capture. In the menu bar of a Mac, any click shows the menu.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::capture::{self, Mode};
use crate::platform;
use crate::record;
use crate::reveal_main_window;

pub const EVENT_QUIT_REQUESTED: &str = "app:quit-requested";

const MENU_AREA: &str = "area";
const MENU_SCREEN: &str = "screen";
const MENU_REPEAT: &str = "repeat";
const MENU_RECORD: &str = "record";
/// Followed by the number of seconds.
const MENU_DELAYED: &str = "delayed-";
const MENU_OPEN: &str = "open";
const MENU_QUIT: &str = "quit";

const TRAY: &str = "main";
const TOOLTIP: &str = "Snapter";
const TOOLTIP_RECORDING: &str = "Snapter is recording";
const RECORD: &str = "Record a video";
const STOP_RECORDING: &str = "Stop recording";

/// Seconds to open a menu or get a window ready. The *Capture* menu in `index.html` has the same.
const DELAYS: [u64; 3] = [3, 5, 10];

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item(MENU_AREA, "Capture an area or window")?,
            &item(MENU_SCREEN, "Capture the whole screen")?,
            &item(MENU_REPEAT, "Capture the same area again")?,
        ],
    )?;
    for seconds in DELAYS {
        menu.append(&item(
            &format!("{MENU_DELAYED}{seconds}"),
            &format!("Capture in {seconds} seconds"),
        )?)?;
    }
    let record = item(MENU_RECORD, RECORD)?;
    menu.append_items(&[&PredefinedMenuItem::separator(app)?, &record])?;
    app.manage(RecordItem(record));
    menu.append_items(&[
        &PredefinedMenuItem::separator(app)?,
        &item(MENU_OPEN, "Open Snapter")?,
        &item(MENU_QUIT, "Quit")?,
    ])?;

    let mut builder = TrayIconBuilder::with_id(TRAY)
        .tooltip(TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(platform::TRAY_OPENS_MENU)
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_OPEN => reveal_main_window(app),
            MENU_QUIT => request_quit(app),
            MENU_RECORD => record::toggle(app, record::Origin::Menu),
            other => {
                if let Some((mode, delay)) = capture_of(other) {
                    let delay = delay.max(platform::MENU_FADE);
                    capture::start(app, capture::Request::from_app(mode, delay));
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if !platform::TRAY_OPENS_MENU {
                    reveal_main_window(tray.app_handle());
                }
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

/// The menu item that starts and ends a recording.
struct RecordItem(MenuItem<Wry>);

/// Says whether there is a recording. The menu can end it, also when the bar is out of sight.
pub fn show_recording(app: &AppHandle, on: bool) {
    let result = app
        .try_state::<RecordItem>()
        .map(|item| item.0.set_text(if on { STOP_RECORDING } else { RECORD }));
    if let Some(Err(err)) = result {
        log::warn!("could not change the tray menu: {err}");
    }
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_tooltip(Some(if on { TOOLTIP_RECORDING } else { TOOLTIP }));
    }
}

/// What a menu item captures, and after which delay, if it is one that does.
fn capture_of(id: &str) -> Option<(Mode, Duration)> {
    match id {
        MENU_AREA => Some((Mode::Area, Duration::ZERO)),
        MENU_SCREEN => Some((Mode::Screen, Duration::ZERO)),
        MENU_REPEAT => Some((Mode::Repeat, Duration::ZERO)),
        other => delay_of(other).map(|delay| (Mode::Area, delay)),
    }
}

/// The delay a menu item stands for, if it is one of those.
fn delay_of(id: &str) -> Option<Duration> {
    let seconds = id.strip_prefix(MENU_DELAYED)?.parse().ok()?;
    Some(Duration::from_secs(seconds))
}

/// Quit requests sent to the UI, and the last one it said it received.
static QUIT_REQUESTS: AtomicU64 = AtomicU64::new(0);
static QUIT_REQUESTS_RECEIVED: AtomicU64 = AtomicU64::new(0);

/// Asks the UI to save the edits on the open capture. The UI then calls the `quit_app` command.
/// If it doesn't even say it got the request (it is stuck), the app exits anyway.
pub fn request_quit(app: &AppHandle) {
    let request = QUIT_REQUESTS.fetch_add(1, Ordering::SeqCst) + 1;
    if app.emit(EVENT_QUIT_REQUESTED, ()).is_err() {
        quit(app);
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        if QUIT_REQUESTS_RECEIVED.load(Ordering::SeqCst) < request {
            log::warn!("UI did not answer the quit request in time; exiting");
            quit(&handle);
        }
    });
}

/// Ends the app. By now everything is saved, or can't be.
pub fn quit(app: &AppHandle) {
    // The system may have asked for it. Then it ends the app when it hears that it can.
    if !platform::answer_quit(true) {
        app.exit(0);
    }
}

/// Called (through a command) as soon as the UI gets a quit request: from then on it decides.
pub fn quit_request_received() {
    QUIT_REQUESTS_RECEIVED.store(QUIT_REQUESTS.load(Ordering::SeqCst), Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delayed_items_say_how_long_they_wait() {
        for seconds in DELAYS {
            assert_eq!(
                delay_of(&format!("{MENU_DELAYED}{seconds}")),
                Some(Duration::from_secs(seconds))
            );
        }
        for other in [MENU_AREA, MENU_QUIT, MENU_DELAYED, "delayed-soon", ""] {
            assert_eq!(delay_of(other), None, "{other}");
        }
    }

    #[test]
    fn the_window_offers_the_same_delays_as_the_tray() {
        let page = include_str!("../../index.html");
        let offered: Vec<u64> = page
            .split("data-delay=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next()?.parse().ok())
            .collect();
        assert_eq!(offered, DELAYS);
    }

    #[test]
    fn each_item_captures_what_it_says() {
        let now = Duration::ZERO;
        assert_eq!(capture_of(MENU_AREA), Some((Mode::Area, now)));
        assert_eq!(capture_of(MENU_SCREEN), Some((Mode::Screen, now)));
        assert_eq!(capture_of(MENU_REPEAT), Some((Mode::Repeat, now)));
        assert_eq!(
            capture_of("delayed-5"),
            Some((Mode::Area, Duration::from_secs(5)))
        );
        for other in [MENU_OPEN, MENU_QUIT, MENU_RECORD, "delayed-", ""] {
            assert_eq!(capture_of(other), None, "{other}");
        }
    }
}
