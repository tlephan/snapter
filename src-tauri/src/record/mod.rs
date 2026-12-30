//! Recording the screen as a video: pick an area, choose what is to be heard, and record until the
//! user stops it. The recording goes to the library, like a capture.
//!
//! - `bar`       what is on the bar with the buttons (pure)
//! - `recorder`  the loop that looks at the screen and writes the file
//! - `sound`     what the computer plays and the microphone hears, put in its place and mixed
//! - `video`     which part of the screens is recorded, and what the video is like (pure)
//! - `nv12`      the pictures as an encoder takes them (pure). macOS makes them itself, and only its
//!   tests use this, to compare
//! - `clock`     the time without the pauses (pure)
//! - `export`    a recording without what was cut out
//!
//! What the system does is in `platform/…/record/`: the windows of the bar, the pictures of the
//! screen, the sound devices, and MP4 files.

pub mod bar;
pub mod clock;
mod export;
#[cfg(any(windows, test))]
pub mod nv12;
pub mod recorder;
pub mod sound;
pub mod video;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use crate::capture::{self, Captured, Stored};
use crate::config::Settings;
use crate::error::{AppError, AppResult};
use crate::library::{CaptureInfo, Kind};
use crate::platform::record as system;
use crate::platform::{self, clipboard};
use crate::tray;
use crate::{reveal_main_window, AppState};
use bar::{Action, Model, Phase, View};
use clock::SECOND;
use recorder::{Line, Options, Recorded, Wish};
use video::Area;

/// The settings were changed from the recording bar.
const EVENT_SETTINGS: &str = "settings:changed";
/// Whether there is a recording now.
const EVENT_ACTIVE: &str = "recording:active";
/// Why there is no recording.
const EVENT_FAILED: &str = "recording:failed";
/// How far saving a cut recording is, from 0 to 100.
const EVENT_PROGRESS: &str = "recording:progress";

const COUNTDOWN: Duration = Duration::from_secs(3);
/// How long the shutdown of Windows may wait for the file to be completed. After five seconds it asks
/// the user whether to stop the app.
const SHUTDOWN_PATIENCE: Duration = Duration::from_secs(4);

/// There is a recording, or the user is about to start one.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// What was asked for from outside the bar.
static ASKED: AtomicU8 = AtomicU8::new(NOTHING);
const NOTHING: u8 = 0;
/// The shortcut, the tray menu or the command line, again.
const TOGGLE: u8 = 1;
/// The app is about to quit.
const END: u8 = 2;

/// Where a recording is started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The app's own window, which hides first, as for a capture.
    Window,
    /// The tray menu. The window hides, too.
    Menu,
    /// A system-wide shortcut or the command line. The window may be what is to be recorded.
    Elsewhere,
}

/// Starts a recording, or ends the one there is.
pub fn toggle(app: &AppHandle, from: Origin) {
    if ACTIVE.swap(true, Ordering::SeqCst) {
        ASKED.store(TOGGLE, Ordering::SeqCst);
        return;
    }
    ASKED.store(NOTHING, Ordering::SeqCst);
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("recording".into())
        .spawn(move || {
            let result = run(&app, from);
            say_active(&app, false);
            ACTIVE.store(false, Ordering::SeqCst);
            if let Err(err) = result {
                log::error!("the recording failed: {err}");
                // It may have been started from another program: the message has to be seen.
                reveal_main_window(&app);
                let _ = app.emit(EVENT_FAILED, err.to_string());
            }
        });
    if let Err(err) = spawned {
        ACTIVE.store(false, Ordering::SeqCst);
        log::error!("could not start the recording thread: {err}");
    }
}

/// Completes the recording in progress, because the app quits. `AppState::writes` tells when it is
/// done.
pub fn end() {
    ASKED.store(END, Ordering::SeqCst);
}

fn run(app: &AppHandle, from: Origin) -> AppResult<()> {
    system::check()?;
    platform::see_real_pixels();
    let hidden = from != Origin::Elsewhere && capture::hide_main_window(app);
    if from == Origin::Menu {
        std::thread::sleep(platform::MENU_FADE);
    }
    let show_again = || {
        if hidden {
            reveal_main_window(app);
        }
    };
    let picked = capture::pick_for_recording().inspect_err(|_| show_again())?;
    let area = picked.and_then(|(picked, title)| {
        let (within, step) = system::screens_of(picked);
        Area::of(picked, within, step).map(|area| (area, title))
    });
    let Some((area, title)) = area else {
        show_again();
        return Ok(());
    };

    let settings = app.state::<AppState>().config.snapshot().settings;
    let session = Session::new(options_of(&settings), {
        let app = app.clone();
        move |options, line| {
            keep_options(&app, options);
            say_active(&app, true);
            let (app, title) = (app.clone(), title.clone());
            std::thread::Builder::new()
                .name("recorder".into())
                .spawn(move || {
                    let state = app.state::<AppState>();
                    // Quitting waits for this.
                    let _writing = state.writes.begin();
                    record_to_library(&state, &area, &title, options, &line)
                })
        }
    });
    let outcome = system::show_bar(area.rect, Box::new(session));
    // The model comes back as it is, so what became of the recording is taken from it.
    let finished = outcome.and_then(|model| model.outcome());
    match finished {
        Ok(Some((finished, false))) => {
            show(app, finished, hidden);
            Ok(())
        }
        Ok(Some((finished, true))) => {
            show_again();
            log::info!("the recording {} was discarded", finished.info.id);
            let result = app.state::<AppState>().library.delete(&finished.info.id);
            if let Err(err) = result {
                show_kept(app, finished.info, &err);
            }
            Ok(())
        }
        Ok(None) => {
            show_again();
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn say_active(app: &AppHandle, on: bool) {
    tray::show_recording(app, on);
    let _ = app.emit(EVENT_ACTIVE, on);
}

fn options_of(settings: &Settings) -> Options {
    Options {
        sound: settings.record_sound,
        microphone: settings.record_microphone,
        pointer: settings.record_pointer,
    }
}

/// The next recording starts with the same choices.
fn keep_options(app: &AppHandle, options: Options) {
    let state = app.state::<AppState>();
    let _saving = state
        .settings_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if options_of(&state.config.snapshot().settings) == options {
        return;
    }
    state.config.update(|c| {
        c.settings.record_sound = options.sound;
        c.settings.record_microphone = options.microphone;
        c.settings.record_pointer = options.pointer;
    });
    if let Err(err) = state.config.save() {
        log::warn!("could not save config: {err}");
    }
    let _ = app.emit(EVENT_SETTINGS, state.config.snapshot().settings);
}

/// A recording that is in the library.
pub struct Finished {
    info: CaptureInfo,
    problem: Option<String>,
}

/// Records, and keeps what was recorded. None: the user canceled before it began.
fn record_to_library(
    state: &AppState,
    area: &Area,
    title: &str,
    options: Options,
    line: &Line,
) -> AppResult<Option<Finished>> {
    let (width, height) = area.video();
    let library = &state.library;
    let info = library.create(chrono::Local::now(), width, height, title, Kind::Recording)?;
    let result = library
        .recording(&info.id)
        .and_then(|path| recorder::record(&path, area, options, line));
    let recorded = match result {
        Ok(Some(recorded)) => recorded,
        other => {
            // Nothing that could be played.
            library.drop_unfinished(&info.id);
            return other.map(|_| None);
        }
    };
    let Recorded {
        length,
        first,
        problem,
    } = recorded;
    let info = CaptureInfo {
        duration: Some(clock::to_ms(length).max(1)),
        ..info
    };
    library.finish_recording(&info, &first.thumbnail(width, height))?;
    log::info!(
        "recorded {width} \u{d7} {height}, {} s, as {}",
        length / SECOND,
        info.id
    );
    Ok(Some(Finished { info, problem }))
}

/// Lists a recording that was to be discarded and is still there, and says why.
fn show_kept(app: &AppHandle, info: CaptureInfo, err: &AppError) {
    log::warn!("could not discard {}: {err}", info.id);
    let id = info.id.clone();
    let _ = app.emit(
        capture::EVENT_CAPTURED,
        Captured {
            capture: info,
            open: false,
        },
    );
    let _ = app.emit(
        capture::EVENT_STORED,
        Stored {
            id,
            copied: false,
            error: Some(err.to_string()),
        },
    );
    reveal_main_window(app);
}

/// Shows a new recording to the user, and copies it, as the settings say.
fn show(app: &AppHandle, Finished { info, problem }: Finished, hidden: bool) {
    let state = app.state::<AppState>();
    let settings = state.config.snapshot().settings;
    let id = info.id.clone();
    let waiting = settings.open_editor.then(|| state.reveal.expect());
    let _ = app.emit(
        capture::EVENT_CAPTURED,
        Captured {
            capture: info,
            open: settings.open_editor,
        },
    );
    match waiting {
        Some(number) => capture::reveal_if_late(app, number),
        None if hidden => reveal_main_window(app),
        None => {}
    }
    let copied = settings.auto_copy.then(|| {
        let path = state.library.recording(&id)?;
        clipboard::copy_file(&path)
    });
    let copying = match &copied {
        Some(Err(err)) => Some(err.to_string()),
        _ => None,
    };
    let _ = app.emit(
        capture::EVENT_STORED,
        Stored {
            id,
            copied: matches!(copied, Some(Ok(()))),
            error: problem.or(copying),
        },
    );
}

/// A file with the `keep` parts of a recording, in milliseconds. Without any, that is the
/// recording itself.
pub fn finished_file(
    app: &AppHandle,
    id: &str,
    keep: &[(f64, f64)],
) -> AppResult<std::path::PathBuf> {
    let state = app.state::<AppState>();
    let info = state.library.info(id)?;
    let whole = state.library.recording(id)?;
    if info.duration.is_none() || !whole.is_file() {
        return Err(AppError::NotFound);
    }
    let parts = export::parts(keep)?;
    if parts.is_empty() {
        return Ok(whole);
    }
    let _writing = state.writes.begin();
    // One at a time: they go to the same file, and need all of the processor.
    let _order = state
        .export_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let cut = state.library.cut_recording(id)?;
    let started = Instant::now();
    let mut last = 0;
    let size = (info.width, info.height);
    let result = write_cut(&whole, &cut, |to| {
        export::export(&whole, to, size, &parts, |done| {
            let percent = (done * 100.0) as u32;
            if percent > last {
                last = percent;
                let _ = app.emit(EVENT_PROGRESS, percent);
            }
        })
    });
    result.inspect_err(|err| log::error!("cutting {id} failed: {err}"))?;
    log::info!("cut {id} in {} ms", started.elapsed().as_millis());
    Ok(cut)
}

/// Has `write` make the file under another name first: the one before may be on its way to another
/// program, and a file that isn't complete can't be played.
fn write_cut(
    whole: &Path,
    cut: &Path,
    write: impl FnOnce(&Path) -> AppResult<()>,
) -> AppResult<()> {
    let unfinished = whole.with_file_name("unfinished.mp4");
    let result = write(&unfinished).and_then(|()| Ok(std::fs::rename(&unfinished, cut)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&unfinished);
    }
    result
}

type Worker = JoinHandle<AppResult<Option<Finished>>>;

/// One recording, from the bar's first moment until the file is complete.
struct Session<F> {
    phase: Phase,
    options: Options,
    line: Arc<Line>,
    /// Starts the recorder, which then waits for the countdown to end.
    start: F,
    worker: Option<Worker>,
    failed: Option<AppError>,
    count_from: Instant,
    discarded: bool,
    canceled: bool,
}

impl<F> Session<F>
where
    F: FnMut(Options, Arc<Line>) -> std::io::Result<Worker>,
{
    fn new(options: Options, start: F) -> Self {
        Self {
            phase: Phase::Ready,
            options,
            line: Arc::default(),
            start,
            worker: None,
            failed: None,
            count_from: Instant::now(),
            discarded: false,
            canceled: false,
        }
    }

    fn stop(&mut self) {
        self.line.wish(Wish::Stop);
        self.phase = Phase::Saving;
    }

    fn cancel(&mut self) {
        self.line.wish(Wish::Cancel);
        self.canceled = true;
    }

    fn begin(&mut self) {
        self.line.wish(Wish::Run);
        self.phase = Phase::Running;
    }

    /// The shortcut again, or the tray menu.
    fn toggle(&mut self) {
        match self.phase {
            Phase::Ready => self.press(Action::Record),
            Phase::Countdown(_) => self.begin(),
            Phase::Running | Phase::Paused => self.stop(),
            Phase::Saving => {}
        }
    }

    fn end(&mut self) {
        match self.phase {
            Phase::Ready | Phase::Countdown(_) => self.cancel(),
            Phase::Running | Phase::Paused => self.stop(),
            Phase::Saving => {}
        }
    }

    fn is_done(&self) -> bool {
        self.canceled
            || self.failed.is_some()
            || self.worker.as_ref().is_some_and(JoinHandle::is_finished)
    }
}

impl<F> Model for Session<F>
where
    F: FnMut(Options, Arc<Line>) -> std::io::Result<Worker>,
{
    fn view(&self) -> View {
        View {
            phase: self.phase,
            options: self.options,
            elapsed: self.line.elapsed() / SECOND,
        }
    }

    fn press(&mut self, action: Action) {
        let options = &mut self.options;
        match (action, self.phase) {
            (Action::Sound, _) => options.sound = !options.sound,
            (Action::Microphone, _) => options.microphone = !options.microphone,
            (Action::Pointer, _) => options.pointer = !options.pointer,
            (Action::Record, Phase::Ready) => {
                match (self.start)(self.options, self.line.clone()) {
                    Ok(worker) => self.worker = Some(worker),
                    Err(err) => self.failed = Some(err.into()),
                }
                self.count_from = Instant::now();
                self.phase = Phase::Countdown(COUNTDOWN.as_secs() as u8);
            }
            (Action::Cancel, Phase::Ready | Phase::Countdown(_)) => self.cancel(),
            (Action::Pause, Phase::Running) => {
                self.line.wish(Wish::Pause);
                self.phase = Phase::Paused;
            }
            (Action::Resume, Phase::Paused) => self.begin(),
            (Action::Stop, Phase::Running | Phase::Paused) => self.stop(),
            (Action::Discard, Phase::Running | Phase::Paused) => {
                self.discarded = true;
                self.stop();
            }
            // A button that was pressed while the bar changed.
            _ => {}
        }
    }

    fn tick(&mut self) -> bool {
        match ASKED.swap(NOTHING, Ordering::SeqCst) {
            TOGGLE => self.toggle(),
            END => self.end(),
            _ => {}
        }
        if let Phase::Countdown(_) = self.phase {
            let left = COUNTDOWN.saturating_sub(self.count_from.elapsed());
            if left.is_zero() {
                self.begin();
            } else {
                self.phase = Phase::Countdown(left.as_secs_f64().ceil() as u8);
            }
        }
        self.is_done()
    }

    fn end_now(&mut self) {
        self.end();
        let started = Instant::now();
        while !self.is_done() && started.elapsed() < SHUTDOWN_PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn outcome(self: Box<Self>) -> AppResult<Option<(Finished, bool)>> {
        if let Some(err) = self.failed {
            return Err(err);
        }
        let Some(worker) = self.worker else {
            return Ok(None);
        };
        // If it was canceled, it stops right away. Otherwise it is done already.
        let result = worker
            .join()
            .unwrap_or_else(|_| Err(AppError::Unavailable("The recorder stopped.".into())));
        if self.canceled {
            return Ok(None);
        }
        Ok(result?.map(|finished| (finished, self.discarded)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Rect;
    use crate::pixels::Pixels;
    use crate::testing::TestApp;
    use std::sync::Mutex;

    /// `ASKED` is there once for the whole program.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    const OPTIONS: Options = Options {
        sound: true,
        microphone: false,
        pointer: true,
    };

    fn info() -> CaptureInfo {
        CaptureInfo {
            id: "20261224-153001-000".into(),
            created: 0,
            width: 2,
            height: 2,
            title: String::new(),
            canvas: false,
            duration: Some(1),
            keep: false,
        }
    }

    /// A session whose recorder does nothing but wait for the end.
    fn session() -> Session<impl FnMut(Options, Arc<Line>) -> std::io::Result<Worker>> {
        Session::new(OPTIONS, |_, line: Arc<Line>| {
            Ok(std::thread::spawn(move || loop {
                match line.wished() {
                    Wish::Cancel => return Ok(None),
                    Wish::Stop => {
                        return Ok(Some(Finished {
                            info: info(),
                            problem: None,
                        }))
                    }
                    _ => std::thread::sleep(Duration::from_millis(1)),
                }
            }))
        })
    }

    fn wait_until_done(session: &mut impl Model) {
        let started = Instant::now();
        while !session.tick() {
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_recording_from_the_first_button_to_the_last() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = session();
        assert_eq!(session.view().phase, Phase::Ready);
        session.press(Action::Microphone);
        session.press(Action::Sound);
        assert_eq!(
            (session.options.sound, session.options.microphone),
            (false, true)
        );
        session.press(Action::Stop);
        session.press(Action::Record);
        assert_eq!(session.view().phase, Phase::Countdown(3));
        session.count_from -= Duration::from_millis(1100);
        assert!(!session.tick());
        assert_eq!(session.view().phase, Phase::Countdown(2));
        assert_eq!(session.line.wished(), Wish::Prepare, "not yet");
        session.count_from -= Duration::from_secs(3);
        assert!(!session.tick());
        assert_eq!(session.view().phase, Phase::Running);
        assert_eq!(session.line.wished(), Wish::Run);
        session.press(Action::Pause);
        assert_eq!(session.line.wished(), Wish::Pause);
        session.press(Action::Resume);
        assert_eq!(session.line.wished(), Wish::Run);
        session.press(Action::Cancel);
        assert_eq!(session.view().phase, Phase::Running, "too late for that");
        session.press(Action::Stop);
        assert_eq!(session.view().phase, Phase::Saving);
        wait_until_done(&mut session);
        let (finished, discarded) = Box::new(session).outcome().unwrap().unwrap();
        assert_eq!((finished.info, discarded), (info(), false));
    }

    #[test]
    fn canceling_leaves_nothing() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        for begin in [false, true] {
            let mut session = session();
            if begin {
                session.press(Action::Record);
            }
            session.press(Action::Cancel);
            assert!(session.tick());
            assert!(Box::new(session).outcome().unwrap().is_none());
        }
    }

    #[test]
    fn a_discarded_recording_is_completed_first() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = session();
        session.press(Action::Record);
        session.press(Action::Discard);
        assert_eq!(
            session.view().phase,
            Phase::Countdown(3),
            "nothing is there"
        );
        session.begin();
        session.press(Action::Discard);
        wait_until_done(&mut session);
        assert!(Box::new(session).outcome().unwrap().unwrap().1);
    }

    #[test]
    fn the_shortcut_goes_one_step_on() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = session();
        let mut phases = Vec::new();
        for _ in 0..3 {
            ASKED.store(TOGGLE, Ordering::SeqCst);
            session.tick();
            phases.push(session.view().phase);
        }
        assert_eq!(phases, [Phase::Countdown(3), Phase::Running, Phase::Saving]);
        wait_until_done(&mut session);
        assert!(!Box::new(session).outcome().unwrap().unwrap().1);
    }

    #[test]
    fn quitting_keeps_the_recording() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut running = session();
        running.press(Action::Record);
        running.begin();
        running.press(Action::Pause);
        running.end_now();
        assert!(running.is_done());
        assert!(Box::new(running).outcome().unwrap().is_some());

        let mut waiting = session();
        waiting.press(Action::Record);
        end();
        assert!(waiting.tick());
        assert!(Box::new(waiting).outcome().unwrap().is_none());
    }

    #[test]
    fn a_recorder_that_fails_ends_the_session() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = Session::new(OPTIONS, |_, _| {
            Ok(std::thread::spawn(|| {
                Err(AppError::Unavailable("No encoder.".into()))
            }))
        });
        session.press(Action::Record);
        wait_until_done(&mut session);
        let err = Box::new(session).outcome().err().unwrap();
        assert_eq!(err.to_string(), "No encoder.");

        let mut session = Session::new(OPTIONS, |_, _| Err(std::io::Error::other("no thread")));
        session.press(Action::Record);
        assert!(session.tick());
        assert!(Box::new(session).outcome().is_err());
    }

    #[test]
    fn a_recording_that_never_began_leaves_no_folder() {
        let app = TestApp::new("unfinished");
        let line = Line::default();
        line.wish(Wish::Cancel);
        // No sound and no pointer: only the size of this place on the screen matters, and what is
        // there goes nowhere.
        let options = Options {
            sound: false,
            microphone: false,
            pointer: false,
        };
        let area = Area {
            rect: Rect::new(0, 0, 160, 160),
            pixels: (160, 160),
        };
        let result = record_to_library(&app, &area, "", options, &line);
        if system::tests::can_record().is_ok() {
            assert!(result.unwrap().is_none());
        }
        assert_eq!(std::fs::read_dir(&app.paths.library).unwrap().count(), 0);
    }

    #[test]
    fn a_cut_that_fails_leaves_the_one_before() {
        let app = TestApp::new("cut");
        let info = app
            .library
            .create(chrono::Local::now(), 2, 2, "", Kind::Recording)
            .unwrap();
        let whole = app.library.recording(&info.id).unwrap();
        let cut = app.library.cut_recording(&info.id).unwrap();
        let write = |text: &'static str| move |to: &Path| Ok(std::fs::write(to, text)?);
        write_cut(&whole, &cut, write("first")).unwrap();
        let failed = write_cut(&whole, &cut, |to| {
            std::fs::write(to, "half")?;
            Err(AppError::NotFound)
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read_to_string(&cut).unwrap(), "first");
        write_cut(&whole, &cut, write("second")).unwrap();
        assert_eq!(std::fs::read_to_string(&cut).unwrap(), "second");
        let first = Pixels::new(2, 2, vec![9; 16]).unwrap();
        std::fs::write(&whole, "video").unwrap();
        app.library.finish_recording(&info, &first).unwrap();
        assert_eq!(app.library.list(None, 9).unwrap().len(), 1);
    }

    #[test]
    fn a_recording_starts_with_what_the_settings_and_the_bar_say() {
        let none = Settings {
            record_sound: false,
            record_microphone: false,
            record_pointer: false,
            ..Default::default()
        };
        let chosen = |change: fn(&mut Settings)| {
            let mut settings = none.clone();
            change(&mut settings);
            let options = options_of(&settings);
            (options.sound, options.microphone, options.pointer)
        };
        assert_eq!(chosen(|s| s.record_sound = true), (true, false, false));
        assert_eq!(chosen(|s| s.record_microphone = true), (false, true, false));
        assert_eq!(chosen(|s| s.record_pointer = true), (false, false, true));
        assert!(!options_of(&Settings::default()).microphone);

        let mut started = Vec::new();
        let mut session = Session::new(OPTIONS, |options, _| {
            started.push(options);
            Err(std::io::Error::other("not in this test"))
        });
        session.press(Action::Pointer);
        session.press(Action::Microphone);
        assert!(session.view().options.microphone);
        session.press(Action::Microphone);
        session.press(Action::Record);
        drop(session);
        let expected = Options {
            pointer: false,
            ..OPTIONS
        };
        assert_eq!(started, [expected]);
    }

    #[test]
    fn nothing_stops_a_recording_from_being_saved() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = session();
        session.press(Action::Record);
        session.begin();
        session.press(Action::Stop);
        for action in [
            Action::Record,
            Action::Pause,
            Action::Resume,
            Action::Cancel,
            Action::Discard,
        ] {
            session.press(action);
        }
        // The shortcut once more, and then the app quits.
        for asked in [TOGGLE, END] {
            ASKED.store(asked, Ordering::SeqCst);
            session.tick();
        }
        session.end_now();
        assert_eq!(session.view().phase, Phase::Saving);
        assert_eq!(session.line.wished(), Wish::Stop);
        let (finished, discarded) = Box::new(session).outcome().unwrap().unwrap();
        assert_eq!((finished.info, discarded), (info(), false));
    }

    #[test]
    fn a_recorder_that_crashes_is_a_problem_the_user_hears_of() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut session = Session::new(OPTIONS, |_, _| {
            Ok(std::thread::spawn(|| panic!("on purpose, for this test")))
        });
        session.press(Action::Record);
        wait_until_done(&mut session);
        let err = Box::new(session).outcome().err().unwrap();
        assert_eq!(err.to_string(), "The recorder stopped.");
    }

    /// As short as one can be. Where there are no encoders, or the screen can't be seen, there is
    /// nothing to test.
    #[test]
    fn a_recording_that_was_stopped_at_once_is_in_the_library() {
        if let Err(err) = system::tests::can_record() {
            eprintln!("not tested: {err}");
            return;
        }
        let app = TestApp::new("recorded");
        let line = Line::default();
        line.wish(Wish::Stop);
        let options = Options {
            sound: false,
            microphone: false,
            pointer: false,
        };
        let area = Area {
            rect: Rect::new(0, 0, 160, 160),
            pixels: (160, 160),
        };
        let recorded = record_to_library(&app, &area, "Notes", options, &line);
        let Finished { info, problem } = recorded.unwrap().unwrap();
        assert_eq!(problem, None);
        assert_eq!((info.width, info.height), area.video());
        assert_eq!(info.title, "Notes");
        assert!(info.duration.is_some_and(|length| length > 0));
        let video = app.library.recording(&info.id).unwrap();
        assert!(std::fs::metadata(video).unwrap().len() > 0);
        assert!(app.library.read_thumb(&info.id).is_ok());
        assert_eq!(app.library.list(None, 9).unwrap(), [info]);
    }
}
