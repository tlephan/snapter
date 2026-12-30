//! Snapter: fast, local screenshots with a simple editor.
//!
//! Architecture:
//! - `capture`      a capture from start to end: freeze the screens, pick, hand the pixels on
//!   - `select`     what the pointer selects (pure logic)
//!   - `look`       what the overlay shows, and where (pure logic)
//! - `platform`     what differs between Windows and macOS: the screens, the overlay to pick an area
//!   on, the pictures, sound and files of a recording, the clipboard, the Recycle Bin, the "Save as"
//!   dialog, the default shortcuts, and how AI agents reach the app
//! - `record`       records an area as a video, with sound
//! - `pixels`       an image in memory: PNG, JPEG, clipboard bitmap, previews
//! - `library`      the captures on disk, one folder each
//! - `save_dialog`  what is saved to a file, and its name
//! - `config`       `config.json` settings, written atomically
//! - `logs`         daily log files, kept for 14 days
//! - `window_state` remembers window placement (multi-monitor / DPI safe)
//! - `tray`         notification-area icon and menu
//! - `shortcuts`    system-wide shortcuts that start a capture
//! - `commands`     the IPC surface used by the UI
//! - `update`       looks for a new version on GitHub, the only use of the network
//! - `cli`          command-line options
//! - `agent`        gives captures to AI agents, through the program `snapter-cli`

#[cfg(not(any(windows, target_os = "macos")))]
compile_error!("Snapter runs on Windows and macOS. Another system needs a module in src/platform.");

mod agent;
mod capture;
mod cli;
mod commands;
mod config;
mod error;
mod library;
mod logs;
mod paths;
mod pixels;
mod platform;
mod record;
mod save_dialog;
mod shortcuts;
#[cfg(test)]
mod testing;
mod tray;
mod update;
mod window_state;

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::http::{self, header, StatusCode};
use tauri::{AppHandle, Emitter, Manager, RunEvent, Url, WindowEvent};

use crate::config::ConfigStore;
use crate::error::AppResult;
use crate::library::Library;
use crate::paths::AppPaths;
use crate::pixels::Pixels;

pub const MAIN_WINDOW: &str = "main";
/// Port of the Vite dev server (`build.devUrl` in tauri.conf.json).
const DEV_SERVER_PORT: u16 = 1430;
/// The window went to the tray. The page doesn't notice, and a video would play on.
const EVENT_HIDDEN: &str = "app:hidden";
/// The window shows. The page can't tell: it has the focus in a window that was never shown, too.
const EVENT_SHOWN: &str = "app:shown";
/// Previews are loaded as `http://capture.localhost/<id>`, and recordings from
/// `http://capture.localhost/video/<id>`. On macOS they start with `capture://localhost/` instead.
const LIBRARY_SCHEME: &str = "capture";
/// Most bytes of a video sent at once. The page asks for the next ones when it needs them.
const VIDEO_PART: u64 = 4 * 1024 * 1024;
/// How long quitting waits for captures that are still being written.
const EXIT_PATIENCE: Duration = Duration::from_secs(10);

pub struct AppState {
    pub paths: AppPaths,
    pub config: ConfigStore,
    pub library: Library,
    pub start_hidden: bool,
    /// System-wide shortcuts that another app or the system already uses.
    pub unavailable_shortcuts: Mutex<Vec<String>>,
    /// Held while settings are applied and saved, so two saves can't interleave.
    pub settings_lock: Mutex<()>,
    /// Held while a capture is copied and written.
    pub store_lock: Mutex<()>,
    /// Held while a recording is cut.
    pub export_lock: Mutex<()>,
    /// Held while GitHub is asked about new versions.
    pub update_lock: Mutex<()>,
    pub writes: Writes,
    /// The file saved last, for "Show in folder".
    pub last_saved: Mutex<Option<PathBuf>>,
    pub reveal: Reveal,
    /// Pictures the page draws for AI agents.
    pub drawings: agent::server::Drawings,
    /// The id of the capture that is open in the editor, for AI agents.
    pub open_capture: Mutex<Option<String>>,
    /// The capture taken last, until it is on disk.
    pub newest: Newest,
    revealed: AtomicBool,
    pending_maximize: AtomicBool,
}

impl AppState {
    fn new(
        paths: AppPaths,
        config: ConfigStore,
        start_hidden: bool,
        unavailable_shortcuts: Vec<String>,
    ) -> Self {
        let maximized = config.snapshot().window.is_some_and(|w| w.maximized);
        Self {
            library: Library::new(paths.library.clone()),
            config,
            start_hidden,
            unavailable_shortcuts: Mutex::new(unavailable_shortcuts),
            settings_lock: Mutex::new(()),
            store_lock: Mutex::new(()),
            export_lock: Mutex::new(()),
            update_lock: Mutex::new(()),
            writes: Writes::default(),
            last_saved: Mutex::new(None),
            reveal: Reveal::default(),
            drawings: Default::default(),
            open_capture: Mutex::new(None),
            newest: Newest::default(),
            revealed: AtomicBool::new(false),
            pending_maximize: AtomicBool::new(maximized),
            paths,
        }
    }

    /// The pixels of a capture. To `peek` at one is not to open it in the editor.
    pub fn image(&self, id: &str, peek: bool) -> AppResult<Arc<Pixels>> {
        match self.newest.get(id, peek) {
            Some(pixels) => Ok(pixels),
            None => Ok(Arc::new(self.library.read_image(id)?)),
        }
    }
}

/// The pixels of the newest capture, so that the editor can show it before it is on disk. They are
/// let go once they are there and the editor has them: the app is in the tray most of the time,
/// and a picture of a 4K screen takes 32 MB.
#[derive(Default)]
pub struct Newest(Mutex<Option<New>>);

struct New {
    id: String,
    pixels: Arc<Pixels>,
    on_disk: bool,
    /// The editor will still ask for it.
    awaited: bool,
}

impl Newest {
    /// Keeps a new capture, in place of the one before.
    pub fn keep(&self, id: &str, pixels: Arc<Pixels>, awaited: bool) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(New {
            id: id.to_owned(),
            pixels,
            on_disk: false,
            awaited,
        });
    }

    fn get(&self, id: &str, peek: bool) -> Option<Arc<Pixels>> {
        self.with(id, |new| {
            new.awaited &= peek;
            new.pixels.clone()
        })
    }

    /// Its image can be read from the library from now on.
    pub fn is_on_disk(&self, id: &str) {
        self.with(id, |new| new.on_disk = true);
    }

    fn with<T>(&self, id: &str, f: impl FnOnce(&mut New) -> T) -> Option<T> {
        let mut newest = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let new = newest.as_mut().filter(|new| new.id == id)?;
        let result = f(new);
        if new.on_disk && !new.awaited {
            *newest = None;
        }
        Some(result)
    }
}

/// The window is to be shown as soon as a new capture is drawn. Every capture gets a number, so
/// the time limit of one doesn't end the wait for the next.
#[derive(Default)]
pub struct Reveal {
    last: AtomicUsize,
    /// The number of the capture that is waited for, or 0.
    due: AtomicUsize,
}

impl Reveal {
    pub fn expect(&self) -> usize {
        let number = self.last.fetch_add(1, Ordering::SeqCst) + 1;
        self.due.store(number, Ordering::SeqCst);
        number
    }

    pub fn is_due(&self, number: usize) -> bool {
        self.due.load(Ordering::SeqCst) == number
    }

    pub fn done(&self) {
        self.due.store(0, Ordering::SeqCst);
    }
}

/// Counts writes in progress, so quitting can wait for them.
#[derive(Default)]
pub struct Writes(AtomicUsize);

pub struct Writing<'a>(&'a AtomicUsize);

impl Writes {
    pub fn begin(&self) -> Writing<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Writing(&self.0)
    }

    fn wait(&self, patience: Duration) -> bool {
        let started = Instant::now();
        while self.0.load(Ordering::SeqCst) > 0 {
            if started.elapsed() > patience {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Shows, restores and focuses the main window.
pub fn reveal_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    if let Some(state) = app.try_state::<AppState>() {
        state.revealed.store(true, Ordering::SeqCst);
        state.reveal.done();
        if state.pending_maximize.swap(false, Ordering::SeqCst) {
            let _ = window.maximize();
        }
    }
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    let _ = window.emit(EVENT_SHOWN, ());
}

/// Entry point of the app executable.
pub fn run() {
    match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Command::Help) => print_to_terminal(&cli::help(paths::data_root().ok().as_deref())),
        Ok(cli::Command::Version) => print_to_terminal(&cli::version()),
        Ok(command) => run_app(command),
        // The app never refuses to open over a stray argument: it may come from a shortcut,
        // where nobody would see the error.
        Err(_) => run_app(cli::Command::Open { minimized: false }),
    }
}

/// Entry point of `snapter-cli`, the console program for AI agents.
pub fn run_cli() -> std::process::ExitCode {
    agent::program::run()
}

/// Whether the app starts without its window.
fn starts_hidden(command: cli::Command) -> bool {
    command != cli::Command::Open { minimized: false }
}

/// Does what a command line asks of the app while it is running.
fn obey(app: &AppHandle, command: cli::Command) {
    match command {
        cli::Command::Capture(mode) => capture::start(app, capture::Request::now(mode)),
        cli::Command::Record => record::toggle(app, record::Origin::Elsewhere),
        cli::Command::Open { minimized: false } => reveal_main_window(app),
        _ => {}
    }
}

fn run_app(command: cli::Command) {
    let paths = match AppPaths::resolve() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("Snapter cannot create its data folder: {err}");
            std::process::exit(1);
        }
    };
    install_panic_hook();

    let mut builder = tauri::Builder::default();
    if starts_hidden(command) {
        builder = platform::start_quietly(builder);
    }
    let app = builder
        // Must be registered first: a second launch hands its command line to the running
        // instance and ends.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            let command = cli::parse(args.into_iter().skip(1));
            obey(
                app,
                command.unwrap_or(cli::Command::Open { minimized: false }),
            );
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![cli::MINIMIZED_FLAG]),
        ))
        .plugin(log_plugin(&paths))
        .plugin(navigation_guard())
        // Both are used from Rust only; the page gets no permission for them.
        .plugin(tauri_plugin_opener::init())
        .plugin(shortcuts::plugin())
        .register_asynchronous_uri_scheme_protocol(LIBRARY_SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let library = &app.state::<AppState>().library;
                let path = request.uri().path();
                responder.respond(match path.strip_prefix("/video/") {
                    Some(id) => video(library, id, request.headers()),
                    None => preview(library, path),
                });
            });
        })
        .setup(move |app| setup(app, paths, command))
        .on_window_event(on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::capture,
            commands::record_video,
            commands::list_captures,
            commands::load_image,
            commands::load_edits,
            commands::save_edits,
            commands::save_thumb,
            commands::old_captures,
            commands::keep_capture,
            commands::capture_opened,
            commands::delete_capture,
            commands::import_image,
            commands::new_canvas,
            commands::add_picture,
            commands::load_picture,
            commands::copy_image,
            commands::clipboard_count,
            commands::save_image,
            commands::save_recording,
            commands::copy_recording,
            commands::show_saved_file,
            commands::open_data_dir,
            commands::open_keyboard_settings,
            commands::check_for_update,
            commands::open_download_page,
            commands::save_settings,
            commands::pause_shortcuts,
            commands::save_tools,
            commands::app_ready,
            commands::show_window,
            commands::drawn,
            commands::not_drawn,
            commands::quit_request_received,
            commands::quit_app,
            commands::log_frontend,
        ])
        .build(tauri::generate_context!())
        .expect("failed to start Snapter");

    app.run(|app, event| {
        match event {
            RunEvent::Exit => on_exit(app),
            // The app's icon in the Dock.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => reveal_main_window(app),
            _ => {}
        }
    });
}

fn setup(
    app: &mut tauri::App,
    paths: AppPaths,
    command: cli::Command,
) -> Result<(), Box<dyn std::error::Error>> {
    log::info!(
        "Snapter {} starting (data folder: {})",
        app.package_info().version,
        paths.root.display()
    );
    let start_hidden = starts_hidden(command);
    let config = ConfigStore::load(paths.config.clone());

    // The system is the source of truth for "launch at startup": the registry on Windows.
    {
        use tauri_plugin_autostart::ManagerExt;
        match app.autolaunch().is_enabled() {
            Ok(enabled) => config.update(|c| c.settings.launch_at_startup = enabled),
            Err(err) => log::warn!("cannot read launch-at-startup state: {err}"),
        }
    }
    if config.is_new {
        config.update(|c| shortcuts::choose_free(app.handle(), &mut c.settings));
        if let Err(err) = config.save() {
            log::warn!("could not save config: {err}");
        }
    }

    let snapshot = config.snapshot();
    let unavailable_shortcuts = shortcuts::apply(app.handle(), &snapshot.settings);
    app.manage(AppState::new(
        paths.clone(),
        config,
        start_hidden,
        unavailable_shortcuts,
    ));

    let window = app
        .get_webview_window(MAIN_WINDOW)
        .ok_or("the main window is missing from tauri.conf.json")?;
    window_state::restore(&window, &snapshot);
    platform::set_up(app.handle())?;
    // The tray icon is a convenience, so the app also starts without one.
    if let Err(err) = tray::create(app.handle()) {
        log::error!("no tray icon: {err}");
    }
    logs::spawn_pruning(paths.logs);
    agent::server::start(app.handle());
    if snapshot.settings.agent_access {
        // Again after an update, or when the app was removed and installed once more.
        agent::server::update_path(true);
    }

    // Safety net: if the UI never reports ready (e.g. a script error), show the window anyway.
    if !start_hidden {
        let handle = app.handle().clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            let revealed = handle
                .try_state::<AppState>()
                .is_some_and(|s| s.revealed.load(Ordering::SeqCst));
            if !revealed {
                log::warn!("UI did not report ready in time; showing the window anyway");
                reveal_main_window(&handle);
            }
        });
    }
    if let cli::Command::Capture(_) | cli::Command::Record = command {
        obey(app.handle(), command);
    }
    Ok(())
}

fn on_window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    let Some(state) = window.try_state::<AppState>() else {
        return;
    };
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            window_state::track(window, &state.config);
        }
        WindowEvent::CloseRequested { api, .. } => {
            // Never closed from here: in the tray the page lives on, and to quit it saves first.
            api.prevent_close();
            window_state::track(window, &state.config);
            if let Err(err) = state.config.save() {
                log::warn!("could not save config: {err}");
            }
            if state.config.snapshot().settings.close_to_tray {
                let _ = window.hide();
                let _ = window.emit(EVENT_HIDDEN, ());
            } else {
                tray::request_quit(window.app_handle());
            }
        }
        _ => {}
    }
}

fn on_exit(app: &AppHandle) {
    record::end();
    if let Some(state) = app.try_state::<AppState>() {
        if !state.writes.wait(EXIT_PATIENCE) {
            log::error!("quit before everything was written");
        }
        if let Err(err) = state.config.save() {
            log::warn!("could not save config: {err}");
        }
    }
    log::info!("Snapter exited");
}

/// Answers `http://capture.localhost/<id>` with the capture's preview. The page puts something
/// that changes after the `?` when there is a new one.
fn preview(library: &Library, path: &str) -> http::Response<Vec<u8>> {
    let png = library.read_thumb(path.trim_start_matches('/'));
    let (status, body) = match png {
        Ok(png) => (StatusCode::OK, png),
        Err(_) => (StatusCode::NOT_FOUND, Vec::new()),
    };
    let mut response = http::Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("image/png"),
    );
    if status == StatusCode::OK {
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("max-age=3600"),
        );
    }
    response
}

/// Answers `http://capture.localhost/video/<id>` with a part of the recording, as the page asks
/// for it: a video can be far too large to send in one piece.
fn video(library: &Library, id: &str, asked: &http::HeaderMap) -> http::Response<Vec<u8>> {
    let read = || -> AppResult<(Vec<u8>, u64, u64)> {
        let mut file = std::fs::File::open(library.recording(id)?)?;
        let size = file.metadata()?.len();
        let range = asked.get(header::RANGE).and_then(|r| r.to_str().ok());
        let (from, length) = part_of(range, size);
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::with_capacity(length as usize);
        file.take(length).read_to_end(&mut bytes)?;
        Ok((bytes, from, size))
    };
    let (bytes, from, size) = match read() {
        Ok(read) => read,
        Err(_) => {
            let mut response = http::Response::new(Vec::new());
            *response.status_mut() = StatusCode::NOT_FOUND;
            return response;
        }
    };
    let (status, range) = match bytes.len() as u64 {
        // It would start after the end.
        0 => (StatusCode::RANGE_NOT_SATISFIABLE, format!("bytes */{size}")),
        length => (
            StatusCode::PARTIAL_CONTENT,
            format!("bytes {from}-{}/{size}", from + length - 1),
        ),
    };
    let mut response = http::Response::new(bytes);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    let fixed = header::HeaderValue::from_static;
    headers.insert(header::CONTENT_TYPE, fixed("video/mp4"));
    headers.insert(header::ACCEPT_RANGES, fixed("bytes"));
    if let Ok(range) = range.parse() {
        headers.insert(header::CONTENT_RANGE, range);
    }
    // The page takes single pictures out of it, which the webview only allows then.
    let origin = asked.get(header::ORIGIN).filter(|origin| {
        let url = origin.to_str().ok().and_then(|text| Url::parse(text).ok());
        url.is_some_and(|url| is_app_url(&url))
    });
    if let Some(origin) = origin {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    }
    response
}

/// Where to start in a file of `size` bytes, and how many to send, for a range such as
/// `bytes=100-` or `bytes=100-199`. The rest of what was asked for is asked for again.
fn part_of(range: Option<&str>, size: u64) -> (u64, u64) {
    let (from, to) = range
        .and_then(|range| range.strip_prefix("bytes=")?.split_once('-'))
        .unwrap_or_default();
    let last = size.saturating_sub(1);
    let (from, to) = match (from.parse(), to.parse()) {
        // The last so many bytes.
        (Err(_), Ok(count)) => (size.saturating_sub(count), last),
        (from, to) => (from.unwrap_or(0), to.unwrap_or(last).min(last)),
    };
    (
        from,
        (to + 1).saturating_sub(from).min(size).min(VIDEO_PART),
    )
}

/// Keeps the webview on the app's own page. Without it, a file dropped on the window (or a
/// stray link) would navigate away from the editor.
fn navigation_guard() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("navigation-guard")
        .on_navigation(|_webview, url| {
            let allowed = is_app_url(url);
            if !allowed {
                log::warn!("blocked navigation to a {} URL", url.scheme());
            }
            allowed
        })
        .build()
}

/// The app's own page: its bundled files, or the Vite dev server in development.
fn is_app_url(url: &Url) -> bool {
    match (url.scheme(), url.host_str(), url.port()) {
        ("tauri", Some("localhost"), _) => true,
        // Every name that ends like this is this computer. With a port, it could be any program's page.
        ("http" | "https", Some("tauri.localhost"), None) => true,
        ("http" | "https", Some("localhost"), Some(DEV_SERVER_PORT)) => tauri::is_dev(),
        _ => false,
    }
}

fn log_plugin(paths: &AppPaths) -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use tauri_plugin_log::{Target, TargetKind, TimezoneStrategy};

    // One file per local day; `logs::spawn_pruning` deletes the ones past retention.
    let daily = fern::Dispatch::new().chain(logs::daily_file(&paths.logs));
    let mut builder = tauri_plugin_log::Builder::new()
        .clear_targets()
        .target(Target::new(TargetKind::Dispatch(daily)))
        .level(log::LevelFilter::Info)
        .timezone_strategy(TimezoneStrategy::UseLocal);
    if cfg!(debug_assertions) {
        builder = builder.target(Target::new(TargetKind::Stdout));
    }
    builder.build()
}

/// Prints `--help` / `--version` output.
fn print_to_terminal(text: &str) {
    use std::io::Write;

    platform::borrow_terminal();
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panic: {info}");
        default_hook(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Kind;

    #[test]
    fn only_the_apps_own_page_can_be_shown() {
        let url = |s: &str| Url::parse(s).unwrap();
        assert!(is_app_url(&url("http://tauri.localhost/")));
        assert!(is_app_url(&url("https://tauri.localhost/index.html")));
        for other in [
            "file:///C:/Users/me/Downloads/page.html",
            "https://example.com/",
            "http://tauri.localhost.example.com/",
            "http://tauri.localhost:8080/",
            "https://tauri.localhost:8443/index.html",
            "http://capture.localhost/20261224-153001-000",
            "about:blank",
            "http://localhost:1420/",
        ] {
            assert!(!is_app_url(&url(other)), "{other}");
        }
        assert_eq!(
            is_app_url(&url("http://localhost:1430/")),
            tauri::is_dev(),
            "the dev server, in development only"
        );
    }

    #[test]
    fn a_new_capture_stays_in_memory_as_long_as_it_is_needed() {
        let pixels = Arc::new(Pixels::new(1, 1, vec![1, 2, 3, 255]).unwrap());
        let newest = Newest::default();
        let held = || Arc::strong_count(&pixels) > 1;

        // Usually the editor is first. An agent that looks at it changes nothing.
        newest.keep("a", pixels.clone(), true);
        assert!(newest.get("a", false).is_some() && newest.get("b", false).is_none());
        assert!(newest.get("a", true).is_some() && held(), "not on disk yet");
        newest.is_on_disk("b");
        assert!(held(), "that was another one");
        newest.is_on_disk("a");
        assert!(!held() && newest.get("a", false).is_none());

        // The disk is first.
        newest.keep("a", pixels.clone(), true);
        newest.is_on_disk("a");
        assert!(newest.get("a", true).is_some() && held());
        assert!(newest.get("a", false).is_some() && !held());

        // The editor doesn't open.
        newest.keep("a", pixels.clone(), false);
        assert!(held());
        newest.is_on_disk("a");
        assert!(!held());
    }

    #[test]
    fn an_older_capture_does_not_show_the_window_for_a_newer_one() {
        let reveal = Reveal::default();
        let first = reveal.expect();
        assert!(reveal.is_due(first));
        let second = reveal.expect();
        assert!(!reveal.is_due(first) && reveal.is_due(second));
        reveal.done();
        assert!(!reveal.is_due(second));
    }

    #[test]
    fn quitting_waits_for_writes() {
        let writes = Arc::new(Writes::default());
        assert!(writes.wait(Duration::ZERO));
        let writing = writes.begin();
        assert!(!writes.wait(Duration::from_millis(20)));
        drop(writing);
        assert!(writes.wait(Duration::ZERO));
    }

    #[test]
    fn tauri_s_own_scheme_is_the_apps_page_only_on_its_host() {
        assert!(is_app_url(&Url::parse("tauri://localhost/").unwrap()));
        assert!(!is_app_url(&Url::parse("tauri://elsewhere/").unwrap()));
    }

    #[test]
    fn a_window_that_was_maximized_will_be_again() {
        let app = testing::TestApp::new("maximized");
        assert!(!app.pending_maximize.load(Ordering::SeqCst));
        let config = ConfigStore::load(app.paths.config.clone());
        config.update(|c| {
            c.window = Some(window_state::WindowState {
                x: 0,
                y: 0,
                width: 1000,
                height: 700,
                maximized: true,
            });
        });
        let state = AppState::new(app.paths.clone(), config, false, Vec::new());
        assert!(state.pending_maximize.load(Ordering::SeqCst));
    }

    #[test]
    fn pixels_come_from_memory_until_they_are_on_disk() {
        let app = testing::TestApp::new("image");
        let pixels = Pixels::new(1, 1, vec![1, 2, 3, 255]).unwrap();
        let (info, kept) = capture::add(&app, pixels, "", Kind::Picture, true).unwrap();
        assert!(Arc::ptr_eq(&app.image(&info.id, true).unwrap(), &kept));
        capture::store_quietly(&app, &info.id, &kept).unwrap();
        assert!(Arc::ptr_eq(&app.image(&info.id, false).unwrap(), &kept));
        // The editor has it now, so the next one is read from the library.
        let read = app.image(&info.id, false).unwrap();
        assert!(!Arc::ptr_eq(&read, &kept));
        assert_eq!(read, kept);
        assert!(app.image("20261224-153001-000", false).is_err());
    }

    #[test]
    fn previews_are_answered_like_files_on_a_server() {
        let app = testing::TestApp::new("preview");
        let pixels = Pixels::new(1, 1, vec![1, 2, 3, 255]).unwrap();
        let (info, pixels) = capture::add(&app, pixels, "", Kind::Picture, false).unwrap();
        let path = format!("/{}", info.id);
        // The page may ask before there is one, and must be able to ask again.
        let missing = preview(&app.library, &path);
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert!(missing.body().is_empty());
        assert!(!missing.headers().contains_key(header::CACHE_CONTROL));

        app.library.write_thumb(&info.id, &pixels).unwrap();
        let found = preview(&app.library, &path);
        assert_eq!(found.status(), StatusCode::OK);
        assert_eq!(found.headers()[header::CONTENT_TYPE], "image/png");
        assert!(found.headers().contains_key(header::CACHE_CONTROL));
        assert_eq!(Pixels::from_png(found.body()).unwrap(), *pixels);
        for path in ["/", "/..", "/../config.json"] {
            let refused = preview(&app.library, path);
            assert_eq!(refused.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    #[test]
    fn a_video_is_sent_in_parts() {
        assert_eq!(part_of(None, 1000), (0, 1000));
        assert_eq!(part_of(Some("bytes=0-"), 1000), (0, 1000));
        assert_eq!(part_of(Some("bytes=100-199"), 1000), (100, 100));
        assert_eq!(part_of(Some("bytes=900-5000"), 1000), (900, 100));
        assert_eq!(part_of(Some("bytes=-300"), 1000), (700, 300));
        assert_eq!(part_of(Some("bytes=2000-"), 1000), (2000, 0));
        assert_eq!(part_of(Some("bytes=0-"), 0).0, 0);
        assert_eq!(part_of(Some("nonsense"), 1000), (0, 1000));
        let large = 3 * VIDEO_PART;
        assert_eq!(part_of(Some("bytes=5-"), large), (5, VIDEO_PART));

        let app = testing::TestApp::new("video");
        let now = chrono::Local::now();
        let info = app.library.create(now, 2, 2, "", Kind::Recording).unwrap();
        std::fs::write(app.library.recording(&info.id).unwrap(), b"0123456789").unwrap();
        let ask = |id: &str, headers: &[(header::HeaderName, &'static str)]| {
            let headers = headers.iter().cloned();
            let headers = headers.map(|(n, v)| (n, header::HeaderValue::from_static(v)));
            video(&app.library, id, &headers.collect())
        };
        let part = ask(
            &info.id,
            &[
                (header::RANGE, "bytes=2-4"),
                (header::ORIGIN, "http://tauri.localhost"),
            ],
        );
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(part.body(), b"234");
        assert_eq!(part.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(
            part.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "http://tauri.localhost"
        );
        let other = ask(&info.id, &[(header::ORIGIN, "https://example.com")]);
        assert_eq!(other.body(), b"0123456789");
        assert_eq!(other.headers()[header::CONTENT_RANGE], "bytes 0-9/10");
        assert!(!other
            .headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
        for id in ["", "..", "20261224-153001-000"] {
            assert_eq!(ask(id, &[]).status(), StatusCode::NOT_FOUND, "{id}");
        }
        let beyond = |size| {
            let answer = ask(&info.id, &[(header::RANGE, "bytes=10-")]);
            assert_eq!(answer.status(), StatusCode::RANGE_NOT_SATISFIABLE);
            assert!(answer.body().is_empty());
            assert_eq!(answer.headers()[header::CONTENT_RANGE], size);
        };
        beyond("bytes */10");
        std::fs::write(app.library.recording(&info.id).unwrap(), b"").unwrap();
        beyond("bytes */0");
    }

    #[test]
    fn the_window_only_shows_when_the_user_opens_the_app() {
        use cli::Command;
        assert!(!starts_hidden(Command::Open { minimized: false }));
        for command in [
            Command::Open { minimized: true },
            Command::Capture(capture::Mode::Area),
            Command::Record,
        ] {
            assert!(starts_hidden(command), "{command:?}");
        }
    }
}
