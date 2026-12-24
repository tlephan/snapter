//! Snapter: fast, local screenshots with a simple editor.
//!
//! Architecture:
//! - `capture`      reads the screens, lets the user pick, hands the pixels on
//!   - `screen`     one picture of all screens (GDI), the monitors and the windows
//!   - `overlay`    the full-screen window to pick an area on, drawn natively
//!   - `select`     what the pointer selects (pure logic)
//! - `pixels`       an image in memory: PNG, JPEG, clipboard bitmap, previews
//! - `clipboard`    puts an image on the clipboard
//! - `library`      the captures on disk, one folder each
//! - `save_dialog`  the Windows "Save as" dialog
//! - `config`       `config.json` settings, written atomically
//! - `logs`         daily log files, kept for 14 days
//! - `window_state` remembers window placement (multi-monitor / DPI safe)
//! - `tray`         notification-area icon and menu
//! - `shortcuts`    system-wide shortcuts that start a capture
//! - `commands`     the IPC surface used by the UI
//! - `cli`          command-line options
//! - `agent`        gives captures to AI agents, through the program `snapter-cli`

#[cfg(not(windows))]
compile_error!("Snapter captures the screen with Windows APIs and builds for Windows only.");

mod agent;
mod capture;
mod cli;
mod clipboard;
mod commands;
mod config;
mod error;
mod library;
mod logs;
mod paths;
mod pixels;
mod save_dialog;
mod shortcuts;
#[cfg(test)]
mod testing;
mod tray;
mod window_state;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::http::{self, header, StatusCode};
use tauri::{AppHandle, Manager, RunEvent, Url, WindowEvent};

use crate::config::ConfigStore;
use crate::error::AppResult;
use crate::library::Library;
use crate::paths::{AppPaths, LegacyMove};
use crate::pixels::Pixels;

pub const MAIN_WINDOW: &str = "main";
/// Port of the Vite dev server (`build.devUrl` in tauri.conf.json).
const DEV_SERVER_PORT: u16 = 1430;
/// Previews are loaded as `http://capture.localhost/<id>`.
const PREVIEW_SCHEME: &str = "capture";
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
    pub writes: Writes,
    /// The file saved last, for "Show in folder".
    pub last_saved: Mutex<Option<PathBuf>>,
    pub reveal: Reveal,
    /// Pictures the page draws for AI agents.
    pub drawings: agent::server::Drawings,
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
            writes: Writes::default(),
            last_saved: Mutex::new(None),
            reveal: Reveal::default(),
            drawings: Default::default(),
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

/// Does what a command line asks of the app while it is running.
fn obey(app: &AppHandle, command: cli::Command) {
    match command {
        cli::Command::Capture(mode) => capture::start(app, capture::Request::now(mode)),
        cli::Command::Open { minimized: false } => reveal_main_window(app),
        _ => {}
    }
}

fn run_app(command: cli::Command) {
    // Before anything opens a file in the data folder.
    let legacy = paths::move_legacy_root();
    let paths = match AppPaths::resolve() {
        Ok(paths) => paths,
        Err(err) => {
            eprintln!("Snapter cannot create its data folder: {err}");
            std::process::exit(1);
        }
    };
    install_panic_hook();

    let app = tauri::Builder::default()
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
        .register_asynchronous_uri_scheme_protocol(PREVIEW_SCHEME, |context, request, responder| {
            let app = context.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                responder.respond(preview(&state.library, request.uri().path()));
            });
        })
        .setup(move |app| setup(app, paths, legacy, command))
        .on_window_event(on_window_event)
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::capture,
            commands::list_captures,
            commands::load_image,
            commands::load_edits,
            commands::save_edits,
            commands::save_thumb,
            commands::delete_capture,
            commands::import_image,
            commands::new_canvas,
            commands::add_picture,
            commands::load_picture,
            commands::copy_image,
            commands::save_image,
            commands::show_saved_file,
            commands::open_data_dir,
            commands::open_keyboard_settings,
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
        if let RunEvent::Exit = event {
            on_exit(app);
        }
    });
}

fn setup(
    app: &mut tauri::App,
    paths: AppPaths,
    legacy: LegacyMove,
    command: cli::Command,
) -> Result<(), Box<dyn std::error::Error>> {
    log::info!(
        "Snapter {} starting (data folder: {})",
        app.package_info().version,
        paths.root.display()
    );
    match &legacy {
        LegacyMove::NotNeeded => {}
        LegacyMove::Moved { from, to } => log::info!(
            "moved the data folder of an earlier version from {} to {}",
            from.display(),
            to.display()
        ),
        LegacyMove::Failed { from, to, error } => log::warn!(
            "cannot move the data folder of an earlier version from {} to {} yet ({error}); \
             using it where it is",
            from.display(),
            to.display()
        ),
    }
    let start_hidden = command != cli::Command::Open { minimized: false };
    let config = ConfigStore::load(paths.config.clone());

    // The registry is the source of truth for "launch at startup".
    {
        use tauri_plugin_autostart::ManagerExt;
        // Except when the app was renamed: Windows knows it by its old name then, and only the
        // settings that came along say what the user chose.
        if !matches!(legacy, LegacyMove::NotNeeded) && config.snapshot().settings.launch_at_startup
        {
            if let Err(err) = app.autolaunch().enable() {
                log::warn!("cannot turn on launch-at-startup again: {err}");
            }
        }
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
    if let cli::Command::Capture(_) = command {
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
            } else {
                tray::request_quit(window.app_handle());
            }
        }
        _ => {}
    }
}

fn on_exit(app: &AppHandle) {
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
    let host = url.host_str();
    match url.scheme() {
        "tauri" => host == Some("localhost"),
        "http" | "https" => {
            host == Some("tauri.localhost")
                || (tauri::is_dev()
                    && host == Some("localhost")
                    && url.port() == Some(DEV_SERVER_PORT))
        }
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

/// Prints `--help` / `--version` output. Release builds are GUI programs without a console of
/// their own, so borrow the terminal's console, if any.
fn print_to_terminal(text: &str) {
    use std::io::Write;

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // SAFETY: a plain Win32 call without pointers. It fails harmlessly when there is no
    // parent console, or we already have one.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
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

    #[test]
    fn only_the_apps_own_page_can_be_shown() {
        let url = |s: &str| Url::parse(s).unwrap();
        assert!(is_app_url(&url("http://tauri.localhost/")));
        assert!(is_app_url(&url("https://tauri.localhost/index.html")));
        for other in [
            "file:///C:/Users/me/Downloads/page.html",
            "https://example.com/",
            "http://tauri.localhost.example.com/",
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
        let (info, kept) = capture::add(&app, pixels, "", false, true).unwrap();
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
        let (info, pixels) = capture::add(&app, pixels, "", false, false).unwrap();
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
}
