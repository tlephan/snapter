//! Taking a capture: freeze the screens, let the user pick, then hand the pixels on.
//!
//! What the user waits for comes first. The editor gets the pixels straight from memory; making
//! the PNG, copying it and writing it to the library happen after that, on the same thread.

mod look;
mod select;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::error::{AppError, AppResult};
use crate::library::{CaptureInfo, Kind};
use crate::pixels::Pixels;
use crate::platform::screen::{all_screens, screen_under_pointer, Snapshot};
use crate::platform::{self, clipboard, overlay};
use crate::{reveal_main_window, AppState, MAIN_WINDOW};

pub use look::{Look, Purpose, CELLS};
pub use select::{Monitor, Point, Rect, Selection, Selector, WindowInfo};

/// There is a new capture; its pixels can be loaded already.
pub const EVENT_CAPTURED: &str = "capture:new";
/// The capture is in the library (and on the clipboard), or that failed.
pub const EVENT_STORED: &str = "capture:stored";

/// How long the page may take to draw a new capture before the window shows without it.
const REVEAL_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Pick an area, a window or a screen with the pointer.
    Area,
    /// The whole screen the pointer is on, right away.
    Screen,
    /// The same rectangle as last time, right away.
    Repeat,
}

#[derive(Debug, Clone, Copy)]
pub struct Request {
    pub mode: Mode,
    pub delay: Duration,
    /// Hide the app's own window first: it is in the way when the capture starts from it. A
    /// shortcut leaves it alone, so what is on the screen is what gets captured.
    pub hide_window: bool,
    /// An AI agent asked, and it gets the capture. The user's clipboard and editor stay as they
    /// are.
    for_agent: bool,
}

impl Request {
    /// From a system-wide shortcut or the command line.
    pub fn now(mode: Mode) -> Self {
        Self {
            mode,
            delay: Duration::ZERO,
            hide_window: false,
            for_agent: false,
        }
    }

    /// From the app's own window or the tray menu.
    pub fn from_app(mode: Mode, delay: Duration) -> Self {
        Self {
            mode,
            delay,
            hide_window: true,
            for_agent: false,
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Captured {
    pub capture: CaptureInfo,
    /// Whether to show it in the editor (Settings → After a capture).
    pub open: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    pub id: String,
    pub copied: bool,
    pub error: Option<String>,
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// Only one capture at a time.
struct Busy;

impl Busy {
    fn claim() -> Option<Self> {
        (!BUSY.swap(true, Ordering::SeqCst)).then_some(Self)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Where a capture that waits for its delay to pass gets newer requests.
static WAITING: Mutex<Option<Sender<Request>>> = Mutex::new(None);

fn set_waiting(sender: Option<Sender<Request>>) {
    *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = sender;
}

/// Starts a capture on a thread of its own. One that still waits for its delay to pass is
/// replaced; while another one is going on, this does nothing.
pub fn start(app: &AppHandle, request: Request) {
    let Some(busy) = Busy::claim() else {
        if let Some(waiting) = &*WAITING.lock().unwrap_or_else(PoisonError::into_inner) {
            let _ = waiting.send(request);
        }
        return;
    };
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let result = take(&app, request);
            drop(busy); // the next one can start while this one is being stored
            match result {
                Ok(Some((info, pixels))) => {
                    let copy = app.state::<AppState>().config.snapshot().settings.auto_copy;
                    store(&app, &info.id, &pixels, copy);
                }
                Ok(None) => {}
                Err(err) => {
                    log::error!("the capture failed: {err}");
                    if err.needs_the_user() {
                        reveal_main_window(&app);
                    }
                    let _ = app.emit(
                        EVENT_STORED,
                        Stored {
                            id: String::new(),
                            copied: false,
                            error: Some(err.to_string()),
                        },
                    );
                }
            }
        });
    if let Err(err) = spawned {
        log::error!("could not start the capture thread: {err}");
    }
}

/// Has the user pick something for an AI agent. None: they canceled. Call it on a thread that is
/// only for this: it waits for the user, and changes how the thread sees the screens.
pub fn pick_for_agent(app: &AppHandle) -> AppResult<Option<(CaptureInfo, Arc<Pixels>)>> {
    let Some(busy) = Busy::claim() else {
        return Err(AppError::Unavailable(
            "Another capture is being taken. Try again when it is done.".into(),
        ));
    };
    let request = Request {
        for_agent: true,
        ..Request::now(Mode::Area)
    };
    let captured = take(app, request);
    drop(busy);
    if let Ok(Some((info, pixels))) = &captured {
        store(app, &info.id, pixels, false);
    }
    captured
}

/// Waits for the delay to pass. A newer request takes the place of the one that waits, with its
/// own delay: otherwise the shortcuts would seem dead for as long as 10 seconds.
fn wait(
    mut request: Request,
    newer: &Receiver<Request>,
    mut replaced_by: impl FnMut(&Request),
) -> Request {
    while !request.delay.is_zero() {
        match newer.recv_timeout(request.delay) {
            Ok(next) => {
                replaced_by(&next);
                request = next;
            }
            Err(_) => break,
        }
    }
    request
}

/// Has the user pick what to record: the area, and the title if it is a window. None: canceled,
/// or a capture is being taken. The thread must see real pixels.
pub fn pick_for_recording() -> AppResult<Option<(Rect, String)>> {
    let Some(_busy) = Busy::claim() else {
        return Ok(None);
    };
    let started = Instant::now();
    let shot = Snapshot::take(all_screens(), false)?;
    let picked = overlay::select(shot, started, Purpose::Recording)?;
    Ok(picked.map(|selection| (selection.rect, selection.title.unwrap_or_default())))
}

fn take(app: &AppHandle, mut request: Request) -> AppResult<Option<(CaptureInfo, Arc<Pixels>)>> {
    platform::see_real_pixels();
    let mut hidden = request.hide_window && hide_main_window(app);
    if !request.delay.is_zero() {
        let (sender, newer) = mpsc::channel();
        set_waiting(Some(sender));
        request = wait(request, &newer, |next| {
            // It may have been opened again meanwhile.
            hidden |= next.hide_window && hide_main_window(app);
        });
        set_waiting(None);
    }
    let picked = pick(app, request.mode, request.for_agent);
    let state = app.state::<AppState>();
    let settings = state.config.snapshot().settings;
    let open = settings.open_editor && !request.for_agent;
    let captured = picked.and_then(|picked| match picked {
        Some((selection, pixels)) => {
            let title = selection.title.unwrap_or_default();
            add(&state, pixels, &title, Kind::Picture, open).map(Some)
        }
        None => Ok(None),
    });
    match &captured {
        Ok(Some((info, _))) => {
            let waiting = open.then(|| state.reveal.expect());
            let _ = app.emit(
                EVENT_CAPTURED,
                Captured {
                    capture: info.clone(),
                    open,
                },
            );
            if let Some(number) = waiting {
                reveal_if_late(app, number);
            } else if hidden {
                reveal_main_window(app);
            }
        }
        _ if hidden => reveal_main_window(app),
        _ => {}
    }
    captured
}

/// Freezes the screens and returns what the user picks. None: canceled.
fn pick(app: &AppHandle, mode: Mode, for_agent: bool) -> AppResult<Option<(Selection, Pixels)>> {
    let state = app.state::<AppState>();
    let config = state.config.snapshot();
    let started = Instant::now();
    let everything = all_screens();
    // Only what is needed: copying the screens is the slowest part of a capture.
    let at_once = match mode {
        Mode::Area => None,
        Mode::Screen => Some(screen_under_pointer()),
        Mode::Repeat => area_to_repeat(config.last_area, &everything),
    };
    let shot = Snapshot::take(
        at_once.unwrap_or(everything),
        config.settings.include_pointer,
    )?;
    let grabbed = started.elapsed();
    let selection = match at_once {
        Some(rect) => Some(Selection { rect, title: None }),
        None => {
            let purpose = if for_agent {
                Purpose::Agent
            } else {
                Purpose::Capture
            };
            overlay::select(shot.clone(), started, purpose)?
        }
    };
    let Some(selection) = selection else {
        return Ok(None);
    };
    let started = Instant::now();
    let Some(pixels) = shot.cut(selection.rect) else {
        return Ok(None);
    };
    log::info!(
        "captured {} × {} ({mode:?}): screens read in {} ms, cut in {} ms",
        pixels.width,
        pixels.height,
        grabbed.as_millis(),
        started.elapsed().as_millis()
    );
    if mode == Mode::Area {
        state.config.update(|c| c.last_area = Some(selection.rect));
    }
    Ok(Some((selection, pixels)))
}

/// What is on a screen of the area captured last. The first time there is nothing to repeat, nor
/// after its screen was unplugged.
fn area_to_repeat(last: Option<Rect>, everything: &Rect) -> Option<Rect> {
    last.map(|r| r.intersect(everything))
        .filter(|r| !r.is_empty())
}

/// Adds an image to the library and keeps its pixels at hand, for the editor if it is going to
/// `open` it. The files are written by [`store`] or [`store_quietly`].
pub fn add(
    state: &AppState,
    pixels: Pixels,
    title: &str,
    kind: Kind,
    open: bool,
) -> AppResult<(CaptureInfo, Arc<Pixels>)> {
    let now = chrono::Local::now();
    let info = state
        .library
        .create(now, pixels.width, pixels.height, title, kind)?;
    let pixels = Arc::new(pixels);
    state.newest.keep(&info.id, pixels.clone(), open);
    Ok((info, pixels))
}

fn store(app: &AppHandle, id: &str, pixels: &Pixels, copy: bool) {
    let state = app.state::<AppState>();
    let _writing = state.writes.begin();
    // In order: of two captures in quick succession, the last one ends up on the clipboard.
    let _order = state
        .store_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let started = Instant::now();
    let copy = copy.then_some(|png: &[u8]| clipboard::copy_image(pixels, png));
    let (copied, result) = store_files(&state, id, pixels, copy);
    if let Err(err) = &result {
        log::error!("storing the capture {id} failed: {err}");
    } else {
        log::info!("stored {id} in {} ms", started.elapsed().as_millis());
    }
    let _ = app.emit(
        EVENT_STORED,
        Stored {
            id: id.to_owned(),
            copied,
            error: result.err().map(|err| err.to_string()),
        },
    );
}

/// Copies a capture, if there is a `copy`, and writes its files. Returns whether it was copied, and
/// the first problem there was.
fn store_files(
    state: &AppState,
    id: &str,
    pixels: &Pixels,
    copy: Option<impl FnOnce(&[u8]) -> AppResult<()>>,
) -> (bool, AppResult<()>) {
    let mut copied = false;
    let result = pixels.to_png().and_then(|png| {
        // First: the user may be about to paste it. The capture is kept even if this fails.
        let on_clipboard = match copy {
            Some(copy) => copy(&png).inspect(|()| copied = true),
            None => Ok(()),
        };
        state.library.write_image(id, &png)?;
        state.newest.is_on_disk(id);
        state.library.write_thumb(id, pixels)?;
        on_clipboard
    });
    (copied, result)
}

/// Writes the files of an image the user opened or pasted.
pub fn store_quietly(state: &AppState, id: &str, pixels: &Pixels) -> AppResult<()> {
    let _writing = state.writes.begin();
    state.library.write_image(id, &pixels.to_png()?)?;
    state.newest.is_on_disk(id);
    state.library.write_thumb(id, pixels)
}

/// Returns whether the window was showing.
pub fn hide_main_window(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return false;
    };
    let showing = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if showing && window.hide().is_ok() {
        platform::wait_until_hidden();
    }
    showing
}

/// The page shows the window once the capture is drawn, so the one before it never flashes by.
/// If it doesn't get to that, the window shows anyway.
pub fn reveal_if_late(app: &AppHandle, number: usize) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(REVEAL_TIMEOUT);
        let due = app
            .try_state::<AppState>()
            .is_some_and(|s| s.reveal.is_due(number));
        if due {
            log::warn!("the editor did not draw the capture in time; showing the window anyway");
            reveal_main_window(&app);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{assert_page_knows, TestApp};

    #[test]
    fn a_new_request_takes_the_place_of_one_that_waits() {
        let long = Duration::from_secs(60);
        let (sender, newer) = mpsc::channel();
        // Another delay, and then a shortcut: that one doesn't wait.
        sender.send(Request::from_app(Mode::Area, long)).unwrap();
        sender.send(Request::now(Mode::Screen)).unwrap();
        let started = Instant::now();
        let mut hides = Vec::new();
        let request = wait(Request::from_app(Mode::Area, long), &newer, |next| {
            hides.push(next.hide_window);
        });
        assert!(started.elapsed() < Duration::from_secs(10), "didn't wait");
        assert_eq!(request.mode, Mode::Screen);
        assert_eq!(hides, [true, false]);
    }

    #[test]
    fn a_delay_passes_without_a_new_request() {
        let delay = Duration::from_millis(60);
        let (_sender, newer) = mpsc::channel();
        let started = Instant::now();
        let request = wait(Request::from_app(Mode::Repeat, delay), &newer, |_| {
            panic!("there is no other request");
        });
        assert!(started.elapsed() >= delay);
        assert_eq!(request.mode, Mode::Repeat);
    }

    #[test]
    fn only_an_area_that_is_still_on_a_screen_is_repeated() {
        let everything = Rect::new(-500, 0, 1500, 800);
        assert_eq!(area_to_repeat(None, &everything), None, "the first time");
        let area = Rect::new(-100, 10, 300, 200);
        assert_eq!(area_to_repeat(Some(area), &everything), Some(area));
        assert_eq!(
            area_to_repeat(Some(Rect::new(900, 700, 300, 300)), &everything),
            Some(Rect::new(900, 700, 100, 100))
        );
        let unplugged = Rect::new(1200, 10, 300, 200);
        assert_eq!(area_to_repeat(Some(unplugged), &everything), None);
    }

    #[test]
    fn there_is_one_capture_at_a_time() {
        let busy = Busy::claim().expect("nothing is going on");
        assert!(Busy::claim().is_none());
        drop(busy);
        assert!(Busy::claim().is_some());
    }

    #[test]
    fn an_added_image_is_listed_once_it_is_written() {
        let app = TestApp::new("add");
        let pixels = Pixels::new(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        let (info, pixels) = add(&app, pixels, "Title", Kind::Canvas, false).unwrap();
        assert_eq!((info.width, info.height, info.canvas), (2, 1, true));
        assert!(app.library.list(None, 9).unwrap().is_empty());
        store_quietly(&app, &info.id, &pixels).unwrap();
        assert_eq!(
            app.library.list(None, 9).unwrap(),
            std::slice::from_ref(&info)
        );
        assert_eq!(app.library.read_image(&info.id).unwrap(), *pixels);
        assert!(app.library.read_thumb(&info.id).is_ok());
        assert!(
            app.writes.wait(Duration::ZERO),
            "nothing is left to wait for"
        );
        assert!(store_quietly(&app, "20261224-153001-000", &pixels).is_err());
        assert!(app.writes.wait(Duration::ZERO), "nor after a failure");
    }

    #[test]
    fn a_capture_is_kept_even_if_it_cannot_be_copied() {
        let app = TestApp::new("store");
        let new = || {
            let pixels = Pixels::new(1, 1, vec![1, 2, 3, 255]).unwrap();
            add(&app, pixels, "", Kind::Picture, false).unwrap()
        };
        let is_stored =
            |id: &str| app.library.read_image(id).is_ok() && app.library.read_thumb(id).is_ok();

        let (info, pixels) = new();
        let (copied, result) = store_files(
            &app,
            &info.id,
            &pixels,
            Some(|png: &[u8]| {
                assert_eq!(Pixels::from_png(png).unwrap(), *pixels);
                assert!(!is_stored(&info.id), "copying comes first");
                Ok(())
            }),
        );
        assert!(copied && result.is_ok() && is_stored(&info.id));

        let (info, pixels) = new();
        let (copied, result) = store_files(
            &app,
            &info.id,
            &pixels,
            Some(|_: &[u8]| Err(AppError::Unavailable("The clipboard is busy.".into()))),
        );
        assert!(!copied && is_stored(&info.id));
        assert_eq!(result.unwrap_err().to_string(), "The clipboard is busy.");

        let (info, pixels) = new();
        let nothing = None::<fn(&[u8]) -> AppResult<()>>;
        let (copied, result) = store_files(&app, &info.id, &pixels, nothing);
        assert!(!copied && result.is_ok() && is_stored(&info.id));

        // It was copied, although it couldn't be written.
        let copy = Some(|_: &[u8]| Ok(()));
        let (copied, result) = store_files(&app, "20261224-153001-000", &pixels, copy);
        assert!(copied && matches!(result, Err(AppError::NotFound)));
    }

    #[test]
    fn the_page_and_rust_agree_on_what_a_capture_is() {
        for (sent, mode) in [
            ("area", Mode::Area),
            ("screen", Mode::Screen),
            ("repeat", Mode::Repeat),
        ] {
            assert_eq!(serde_json::from_value::<Mode>(sent.into()).unwrap(), mode);
        }
        let app = TestApp::new("events");
        let pixels = Pixels::new(1, 1, vec![1, 2, 3, 255]).unwrap();
        let (capture, _) = add(&app, pixels, "", Kind::Picture, false).unwrap();
        assert_page_knows("CaptureInfo", &capture);
        assert_page_knows(
            "Captured",
            &Captured {
                capture,
                open: true,
            },
        );
        assert_page_knows(
            "Stored",
            &Stored {
                id: String::new(),
                copied: false,
                error: None,
            },
        );
    }
}
