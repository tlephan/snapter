//! Commands invoked from the UI via `invoke(...)`.
//!
//! Commands that encode images, read the library or write settings run on a thread meant for
//! blocking work ([`blocking`]), not on the UI thread or the async runtime that delivers IPC.
//! Images travel as raw bytes, with their size in headers: as JSON, each would be several times
//! larger and slow to read.

use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::Duration;

use serde::Serialize;
use tauri::http::HeaderMap;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_opener::OpenerExt;

use crate::agent;
use crate::capture::{self, Mode};
use crate::config::Settings;
use crate::error::{AppError, AppResult};
use crate::library::{CaptureInfo, Kind, MAX_AGE_DAYS};
use crate::paths::{copy_atomic, write_atomic};
use crate::pixels::Pixels;
use crate::platform::{self, clipboard};
use crate::record;
use crate::save_dialog;
use crate::shortcuts;
use crate::tray;
use crate::update::{self, Update};
use crate::window_state;
use crate::{reveal_main_window, AppState, MAIN_WINDOW};

/// Captures sent to the UI at a time.
const PAGE: usize = 60;
const JPEG_QUALITY: u8 = 92;
const MAX_DELAY: u64 = 30;
const MAX_TOOLS: usize = 64 * 1024;
/// Width and height of a blank canvas.
const CANVAS: (u32, u32) = (1920, 1080);

/// Runs `f` with the app state on a thread meant for blocking work.
async fn blocking<T, F>(app: &AppHandle, f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> AppResult<T> + Send + 'static,
{
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || f(&app.state::<AppState>())).await?
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> AppResult<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| AppError::Decode(format!("the {name} header is missing")))
}

/// The image in a request: RGBA bytes, with the size in `x-width` and `x-height`.
fn image_of(request: &Request<'_>) -> AppResult<Pixels> {
    image_from(request.headers(), request.body())
}

fn image_from(headers: &HeaderMap, body: &InvokeBody) -> AppResult<Pixels> {
    let side = |name| -> AppResult<u32> {
        header(headers, name)?
            .parse()
            .map_err(|_| AppError::Decode(format!("the {name} header is not a number")))
    };
    let (width, height) = (side("x-width")?, side("x-height")?);
    match body {
        InvokeBody::Raw(bytes) => Pixels::new(width, height, bytes.clone()),
        InvokeBody::Json(_) => Err(AppError::Decode("it was not sent as bytes".into())),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    settings: Settings,
    tools: serde_json::Value,
    /// The newest captures, newest first.
    captures: Vec<CaptureInfo>,
    page_size: usize,
    data_dir: String,
    version: String,
    #[serde(flatten)]
    shortcuts: ShortcutProblems,
}

/// What keeps the chosen shortcuts from working.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutProblems {
    /// Shortcuts that another app or the system already uses.
    unavailable_shortcuts: Vec<String>,
    /// Windows opens its Snipping Tool with Print Screen.
    print_screen_taken: bool,
}

fn shortcut_problems(state: &AppState) -> ShortcutProblems {
    ShortcutProblems {
        unavailable_shortcuts: state
            .unavailable_shortcuts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone(),
        print_screen_taken: platform::shortcuts::print_screen_is_taken(),
    }
}

/// Everything the UI needs to render the first frame, in one round trip.
#[tauri::command]
pub async fn bootstrap(app: AppHandle) -> AppResult<Bootstrap> {
    let version = app.package_info().version.to_string();
    blocking(&app, move |state| {
        let config = state.config.snapshot();
        Ok(Bootstrap {
            settings: config.settings,
            tools: config.tools,
            captures: state.library.list(None, PAGE)?,
            page_size: PAGE,
            data_dir: state.paths.root.display().to_string(),
            version,
            shortcuts: shortcut_problems(state),
        })
    })
    .await
}

/// Starts a capture from the app's window, which hides first.
#[tauri::command]
pub fn capture(app: AppHandle, mode: Mode, delay_seconds: u64) {
    let delay = Duration::from_secs(delay_seconds.min(MAX_DELAY));
    capture::start(&app, capture::Request::from_app(mode, delay));
}

/// Starts a recording from the app's window, which hides first, or ends the one there is.
#[tauri::command]
pub fn record_video(app: AppHandle) {
    record::toggle(&app, record::Origin::Window);
}

#[tauri::command]
pub async fn list_captures(app: AppHandle, before: String) -> AppResult<Vec<CaptureInfo>> {
    blocking(&app, move |state| state.library.list(Some(&before), PAGE)).await
}

/// The pixels of a capture: width and height as 32-bit little-endian numbers, then RGBA. `peek`
/// says that it isn't for the editor, which may still ask for them.
#[tauri::command]
pub async fn load_image(app: AppHandle, id: String, peek: bool) -> AppResult<Response> {
    blocking(&app, move |state| {
        let image = state.image(&id, peek)?;
        let mut bytes = Vec::with_capacity(8 + image.data.len());
        bytes.extend(image.width.to_le_bytes());
        bytes.extend(image.height.to_le_bytes());
        bytes.extend_from_slice(&image.data);
        Ok(Response::new(bytes))
    })
    .await
}

#[tauri::command]
pub async fn load_edits(app: AppHandle, id: String) -> AppResult<Option<String>> {
    blocking(&app, move |state| state.library.read_edits(&id)).await
}

#[tauri::command]
pub async fn save_edits(app: AppHandle, id: String, json: String) -> AppResult<()> {
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        state.library.write_edits(&id, &json)
    })
    .await
}

/// The preview of a capture with its edits, drawn by the UI.
#[tauri::command]
pub async fn save_thumb(app: AppHandle, request: Request<'_>) -> AppResult<()> {
    let id = header(request.headers(), "x-id")?.to_owned();
    let image = image_of(&request)?;
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        state.library.write_thumb(&id, &image)
    })
    .await
}

/// The captures that are old enough to be deleted by themselves, oldest first. The page deletes
/// them: it knows which ones are in use.
#[tauri::command]
pub async fn old_captures(app: AppHandle) -> AppResult<Vec<String>> {
    blocking(&app, |state| {
        let oldest_kept = chrono::Local::now() - chrono::TimeDelta::days(MAX_AGE_DAYS);
        state.library.taken_before(oldest_kept)
    })
    .await
}

/// Keeps a capture however old it gets, or no longer.
#[tauri::command]
pub async fn keep_capture(app: AppHandle, id: String, keep: bool) -> AppResult<()> {
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        state.library.set_keep(&id, keep)
    })
    .await
}

/// The page tells which capture is open in the editor, if any: an AI agent may ask for that one.
#[tauri::command]
pub fn capture_opened(state: State<'_, AppState>, id: Option<String>) {
    *state
        .open_capture
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = id;
}

/// Moves a capture to the Recycle Bin.
#[tauri::command]
pub async fn delete_capture(app: AppHandle, id: String) -> AppResult<()> {
    blocking(&app, move |state| {
        // Quitting waits: old captures are deleted without the user knowing when.
        let _writing = state.writes.begin();
        // Not while its files are still being written. The lock isn't kept: the Recycle Bin takes
        // most of a second, and the next capture has to get to the clipboard.
        drop(
            state
                .store_lock
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        state.library.delete(&id)
    })
    .await
}

/// Adds an image the user opened, pasted or dropped on the window.
#[tauri::command]
pub async fn import_image(app: AppHandle, request: Request<'_>) -> AppResult<CaptureInfo> {
    let image = image_of(&request)?;
    blocking(&app, move |state| {
        let (info, image) = capture::add(state, image, "", Kind::Picture, true)?;
        capture::store_quietly(state, &info.id, &image)?;
        Ok(info)
    })
    .await
}

/// Adds a blank, white canvas.
#[tauri::command]
pub async fn new_canvas(app: AppHandle) -> AppResult<CaptureInfo> {
    blocking(&app, move |state| {
        let (width, height) = CANVAS;
        let white = Pixels::new(
            width,
            height,
            vec![255; width as usize * height as usize * 4],
        )?;
        let (info, image) = capture::add(state, white, "", Kind::Canvas, true)?;
        capture::store_quietly(state, &info.id, &image)?;
        Ok(info)
    })
    .await
}

/// Keeps a picture the user puts on a canvas. Returns the name to load it by.
#[tauri::command]
pub async fn add_picture(app: AppHandle, request: Request<'_>) -> AppResult<String> {
    let id = header(request.headers(), "x-id")?.to_owned();
    let image = image_of(&request)?;
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        state.library.add_picture(&id, &image.to_png()?)
    })
    .await
}

/// A picture on a canvas, as PNG.
#[tauri::command]
pub async fn load_picture(app: AppHandle, id: String, name: String) -> AppResult<Response> {
    blocking(&app, move |state| {
        state.library.read_picture(&id, &name).map(Response::new)
    })
    .await
}

/// Puts the finished image, edits included, on the clipboard. Returns what `clipboard_count` says
/// until something else is copied.
#[tauri::command]
pub async fn copy_image(app: AppHandle, request: Request<'_>) -> AppResult<i64> {
    let image = image_of(&request)?;
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        clipboard::copy_image(&image, &image.to_png()?)?;
        Ok(clipboard::change_count())
    })
    .await
}

/// Changes whenever something is copied, in any program. Says nothing about what it is.
#[tauri::command]
pub async fn clipboard_count() -> i64 {
    clipboard::change_count()
}

/// Asks where to save the finished image and saves it, as PNG or JPEG by the name's ending.
/// Returns the file's name, or None if the user canceled.
#[tauri::command]
pub async fn save_image(app: AppHandle, request: Request<'_>) -> AppResult<Option<String>> {
    let image = image_of(&request)?;
    let id = header(request.headers(), "x-id")?.to_owned();
    let dialog = Dialog::over(&app, save_dialog::File::Image);
    blocking(&app, move |state| {
        dialog.save(state, &id, |path| {
            let file = if is_jpeg(path) {
                image.to_jpeg(JPEG_QUALITY)?
            } else {
                image.to_png()?
            };
            Ok(write_atomic(path, &file)?)
        })
    })
    .await
}

/// Asks where to save a recording and saves it there as MP4. `keep` are the parts that aren't cut
/// out, in milliseconds; without any, all of it is. Returns the file's name, or None if the user
/// canceled.
#[tauri::command]
pub async fn save_recording(
    app: AppHandle,
    id: String,
    keep: Vec<(f64, f64)>,
) -> AppResult<Option<String>> {
    let dialog = Dialog::over(&app, save_dialog::File::Video);
    let handle = app.clone();
    blocking(&app, move |state| {
        dialog.save(state, &id, |path| {
            let file = record::finished_file(&handle, &id, &keep)?;
            Ok(copy_atomic(&file, path)?)
        })
    })
    .await
}

/// Puts a recording on the clipboard, as a file.
#[tauri::command]
pub async fn copy_recording(app: AppHandle, id: String, keep: Vec<(f64, f64)>) -> AppResult<()> {
    let handle = app.clone();
    blocking(&app, move |state| {
        let _writing = state.writes.begin();
        clipboard::copy_file(&record::finished_file(&handle, &id, &keep)?)
    })
    .await
}

/// The *Save as* dialog over the app's window.
struct Dialog {
    file: save_dialog::File,
    owner: Option<isize>,
    /// Where to start if nothing was saved yet.
    folder: Option<PathBuf>,
}

impl Dialog {
    fn over(app: &AppHandle, file: save_dialog::File) -> Self {
        let path = app.path();
        Self {
            file,
            owner: app
                .get_webview_window(MAIN_WINDOW)
                .and_then(|window| platform::handle_of(&window)),
            folder: match file {
                save_dialog::File::Image => path.picture_dir().ok(),
                save_dialog::File::Video => path.video_dir().ok(),
            },
        }
    }

    /// Asks where, has `write` make the file, and remembers the place.
    fn save(
        self,
        state: &AppState,
        id: &str,
        write: impl FnOnce(&Path) -> AppResult<()>,
    ) -> AppResult<Option<String>> {
        let folder = state.config.snapshot().save_folder.or(self.folder);
        let name = suggested_name(state, id);
        let path = platform::save_dialog::ask(self.file, self.owner, folder.as_deref(), &name)?;
        let Some(path) = path else {
            return Ok(None);
        };
        save_as(state, path, write)
    }
}

/// Has `write` make the file at `path`, and remembers the place. Returns the file's name.
fn save_as(
    state: &AppState,
    path: PathBuf,
    write: impl FnOnce(&Path) -> AppResult<()>,
) -> AppResult<Option<String>> {
    // Not while the dialog is open: quitting would wait for the user.
    let _writing = state.writes.begin();
    write(&path)?;
    state
        .config
        .update(|c| c.save_folder = path.parent().map(Path::to_path_buf));
    state.config.save()?;
    let shown = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    *state
        .last_saved
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(path);
    Ok(shown)
}

fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// The title of the captured window, or when it was captured.
fn suggested_name(state: &AppState, id: &str) -> String {
    let info = state.library.info(id).ok();
    let title = info
        .as_ref()
        .map(|info| save_dialog::file_name(&info.title))
        .unwrap_or_default();
    if !title.is_empty() {
        return title;
    }
    let kind = match &info {
        Some(info) if info.canvas => "Canvas",
        Some(info) if info.duration.is_some() => "Recording",
        _ => "Capture",
    };
    let when = info
        .and_then(|info| chrono::DateTime::from_timestamp_millis(info.created))
        .unwrap_or_default()
        .with_timezone(&chrono::Local);
    format!("{kind} {}", when.format("%Y-%m-%d %H%M%S"))
}

/// Shows the file saved last in Explorer or the Finder.
#[tauri::command]
pub async fn show_saved_file(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let path: Option<PathBuf> = state
        .last_saved
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    match path {
        Some(path) => app
            .opener()
            .reveal_item_in_dir(path)
            .map_err(|err| AppError::Unavailable(err.to_string())),
        None => Ok(()),
    }
}

#[tauri::command]
pub async fn open_data_dir(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    app.opener()
        .open_path(state.paths.root.to_string_lossy(), None::<&str>)
        .map_err(|err| AppError::Unavailable(err.to_string()))
}

/// The system's settings for the keyboard, where it keeps shortcuts for itself.
#[tauri::command]
pub async fn open_keyboard_settings(app: AppHandle) -> AppResult<()> {
    app.opener()
        .open_url(platform::KEYBOARD_SETTINGS, None::<&str>)
        .map_err(|err| AppError::Unavailable(err.to_string()))
}

/// The version that is newer than this one, if there is one and the user wants to know. GitHub is
/// asked once a day at most, however often the page calls this.
#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> AppResult<Option<Update>> {
    let current = app.package_info().version.clone();
    blocking(&app, move |state| Ok(update::check(state, &current))).await
}

/// Opens the page with the newest installers in the browser.
#[tauri::command]
pub async fn open_download_page(app: AppHandle) -> AppResult<()> {
    app.opener()
        .open_url(update::DOWNLOAD_PAGE, None::<&str>)
        .map_err(|err| AppError::Unavailable(err.to_string()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSettings {
    settings: Settings,
    #[serde(flatten)]
    shortcuts: ShortcutProblems,
}

/// Saves settings and applies the ones that affect the native window / OS.
/// Returns the settings actually in effect (e.g. if enabling autostart failed).
#[tauri::command]
pub async fn save_settings(
    app: AppHandle,
    window: WebviewWindow,
    settings: Settings,
) -> AppResult<AppliedSettings> {
    // It writes the registry (launch at startup) and config.json: blocking work.
    let handle = app.clone();
    blocking(&app, move |state| {
        let settings = apply_settings(&handle, &window, state, settings)?;
        Ok(AppliedSettings {
            settings,
            shortcuts: shortcut_problems(state),
        })
    })
    .await
}

fn apply_settings(
    app: &AppHandle,
    window: &WebviewWindow,
    state: &AppState,
    settings: Settings,
) -> AppResult<Settings> {
    // One save at a time: each compares with the settings before it, and two at once would
    // both compare with the same ones and leave the older of the two in config.json.
    let _saving = state
        .settings_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let previous = state.config.snapshot().settings;
    let mut applied = settings.sanitized();

    if applied.launch_at_startup != previous.launch_at_startup {
        let autolaunch = app.autolaunch();
        let result = if applied.launch_at_startup {
            autolaunch.enable()
        } else {
            autolaunch.disable()
        };
        if let Err(err) = result {
            log::warn!("could not change launch-at-startup: {err}");
            applied.launch_at_startup = autolaunch
                .is_enabled()
                .unwrap_or(previous.launch_at_startup);
        }
    }
    if applied.agent_access != previous.agent_access {
        agent::server::update_path(applied.agent_access);
    }
    if applied.theme != previous.theme {
        window_state::apply_theme(window, &applied.theme);
    }
    if applied.capture_shortcut != previous.capture_shortcut
        || applied.screen_shortcut != previous.screen_shortcut
        || applied.repeat_shortcut != previous.repeat_shortcut
        || applied.record_shortcut != previous.record_shortcut
    {
        apply_shortcuts(app, state, &previous, &mut applied);
    }

    state.config.update(|c| c.settings = applied.clone());
    state.config.save()?;
    Ok(applied)
}

/// Registers changed system-wide shortcuts. A new one that another app already uses isn't
/// kept: the previous one stays, and the UI tells the user (what it asked for wasn't saved).
fn apply_shortcuts(app: &AppHandle, state: &AppState, previous: &Settings, applied: &mut Settings) {
    let mut unavailable = shortcuts::apply(app, applied);
    if keep_previous(previous, applied, &unavailable) {
        unavailable = shortcuts::apply(app, applied);
    }
    *state
        .unavailable_shortcuts
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = unavailable;
}

/// Puts the shortcut from before back for each new one that is `unavailable`. Returns whether
/// there was one.
fn keep_previous(previous: &Settings, applied: &mut Settings, unavailable: &[String]) -> bool {
    let mut kept_previous = false;
    for (shortcut, before) in [
        (&mut applied.capture_shortcut, &previous.capture_shortcut),
        (&mut applied.screen_shortcut, &previous.screen_shortcut),
        (&mut applied.repeat_shortcut, &previous.repeat_shortcut),
        (&mut applied.record_shortcut, &previous.record_shortcut),
    ] {
        if shortcut != before && unavailable.contains(shortcut) {
            shortcut.clone_from(before);
            kept_previous = true;
        }
    }
    if kept_previous {
        // Going back can put two on the same keys, if they were being swapped.
        *applied = applied.clone().sanitized();
    }
    kept_previous
}

/// While the UI records a new shortcut, the current ones are off: pressing one of them must
/// reach the page, not start a capture.
#[tauri::command]
pub async fn pause_shortcuts(app: AppHandle, paused: bool) -> AppResult<()> {
    let handle = app.clone();
    blocking(&app, move |state| {
        let _saving = state
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if paused {
            shortcuts::release(&handle);
        } else {
            let unavailable = shortcuts::apply(&handle, &state.config.snapshot().settings);
            *state
                .unavailable_shortcuts
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = unavailable;
        }
        Ok(())
    })
    .await
}

/// Keeps the editor's tool styles for the next start. Written to disk with the rest of the
/// config, when the window closes.
#[tauri::command]
pub fn save_tools(state: State<'_, AppState>, tools: serde_json::Value) {
    keep_tools(&state, tools);
}

fn keep_tools(state: &AppState, tools: serde_json::Value) {
    if tools.to_string().len() <= MAX_TOOLS {
        state.config.update(|c| c.tools = tools);
    }
}

/// Called by the UI once the first frame is rendered, so the window never flashes blank.
#[tauri::command]
pub fn app_ready(app: AppHandle, state: State<'_, AppState>) {
    state.drawings.page_is_ready();
    if !state.start_hidden {
        reveal_main_window(&app);
    }
}

/// Shows the window, e.g. once a new capture is drawn.
#[tauri::command]
pub fn show_window(app: AppHandle) {
    // The page also shows it when it can't quit yet, and says why. The system must not wait for
    // that: the user may have to decide something first.
    platform::answer_quit(false);
    reveal_main_window(&app);
}

/// The finished picture an AI agent asked for (`agent:draw`). `x-id` is the number of the request.
#[tauri::command]
pub async fn drawn(app: AppHandle, request: Request<'_>) -> AppResult<()> {
    let number = header(request.headers(), "x-id")?
        .parse()
        .map_err(|_| AppError::Decode("the x-id header is not a number".into()))?;
    let image = image_of(&request);
    app.state::<AppState>().drawings.answer(number, image);
    Ok(())
}

/// The picture an AI agent asked for can't be drawn.
#[tauri::command]
pub fn not_drawn(state: State<'_, AppState>, request: u64, error: String) {
    state
        .drawings
        .answer(request, Err(AppError::Unavailable(error)));
}

/// The UI got the quit request: it saves, then calls `quit_app`.
#[tauri::command]
pub fn quit_request_received() {
    tray::quit_request_received();
}

#[tauri::command]
pub fn quit_app(app: AppHandle) {
    tray::quit(&app);
}

/// Lets the UI write errors into the app log file.
#[tauri::command]
pub fn log_frontend(level: String, message: String) {
    let message: String = message.chars().take(4000).collect();
    match level.as_str() {
        "error" => log::error!(target: "frontend", "{message}"),
        "warn" => log::warn!(target: "frontend", "{message}"),
        _ => log::info!(target: "frontend", "{message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{assert_page_knows, TestApp};

    #[test]
    fn the_name_picks_the_format() {
        for (name, jpeg) in [
            ("a.jpg", true),
            ("a.JPEG", true),
            ("a.png", false),
            ("jpg", false),
            ("a.jpg.png", false),
        ] {
            assert_eq!(is_jpeg(Path::new(name)), jpeg, "{name}");
        }
    }

    fn image() -> Pixels {
        Pixels::new(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap()
    }

    #[test]
    fn an_image_arrives_as_bytes_with_its_size_in_headers() {
        let headers = |pairs: &[(&'static str, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(*name, value.parse().unwrap());
            }
            headers
        };
        let bytes = InvokeBody::Raw(image().data);
        let size = headers(&[("x-width", "2"), ("x-height", "1")]);
        assert_eq!(image_from(&size, &bytes).unwrap(), image());

        let problem = |headers: &HeaderMap, body: &InvokeBody| {
            image_from(headers, body).unwrap_err().to_string()
        };
        for (sent, expected) in [
            (
                headers(&[("x-width", "2")]),
                "the x-height header is missing",
            ),
            (
                headers(&[("x-width", "wide"), ("x-height", "1")]),
                "the x-width header is not a number",
            ),
            (
                headers(&[("x-width", "2"), ("x-height", "-1")]),
                "the x-height header is not a number",
            ),
            (
                headers(&[("x-width", "2"), ("x-height", "2")]),
                "8 bytes are not an image of 2 \u{d7} 2",
            ),
        ] {
            let shown = problem(&sent, &bytes);
            assert!(shown.ends_with(expected), "{shown}");
        }
        let shown = problem(&size, &InvokeBody::default());
        assert!(shown.ends_with("it was not sent as bytes"), "{shown}");
        // Text that isn't ASCII doesn't count as a header.
        let mut odd = HeaderMap::new();
        odd.insert(
            "x-id",
            tauri::http::HeaderValue::from_bytes(&[0xe9]).unwrap(),
        );
        assert!(header(&odd, "x-id").is_err());
    }

    #[test]
    fn a_saved_file_is_named_after_the_window_or_the_time() {
        let app = TestApp::new("name");
        let add = |title, kind| {
            let (info, _) = capture::add(&app, image(), title, kind, false).unwrap();
            suggested_name(&app, &info.id)
        };
        assert_eq!(add("Report: Q4", Kind::Picture), "Report Q4");
        let is_time = |name: &str, kind: &str| {
            name.strip_prefix(kind).is_some_and(|time| {
                chrono::NaiveDateTime::parse_from_str(time, " %Y-%m-%d %H%M%S").is_ok()
            })
        };
        // Nothing is left of a title of only dots.
        for (name, kind) in [
            (add("", Kind::Picture), "Capture"),
            (add("...", Kind::Picture), "Capture"),
            (add("", Kind::Canvas), "Canvas"),
            (add("", Kind::Recording), "Recording"),
            // It was deleted meanwhile.
            (suggested_name(&app, "20261224-153001-000"), "Capture"),
        ] {
            assert!(is_time(&name, kind), "{name}");
        }
    }

    #[test]
    fn quitting_waits_for_a_file_that_is_being_saved() {
        let app = TestApp::new("save");
        let path = app.paths.root.join("shot.png");
        let is_done = || app.writes.wait(Duration::ZERO);
        let name = save_as(&app, path.clone(), |to| {
            assert!(!is_done(), "it is being written");
            Ok(write_atomic(to, b"PNG")?)
        });
        assert_eq!(name.unwrap().as_deref(), Some("shot.png"));
        assert!(is_done());
        assert_eq!(std::fs::read(&path).unwrap(), b"PNG");
        assert_eq!(
            app.config.snapshot().save_folder,
            Some(app.paths.root.clone())
        );
        assert_eq!(*app.last_saved.lock().unwrap(), Some(path));

        let other = app.paths.root.join("other").join("shot.png");
        assert!(save_as(&app, other, |to| Ok(write_atomic(to, b"PNG")?)).is_err());
        assert!(is_done(), "nor after a failure");
        assert_eq!(
            app.config.snapshot().save_folder,
            Some(app.paths.root.clone())
        );
    }

    #[test]
    fn a_shortcut_that_is_taken_leaves_the_one_before() {
        let settings = |capture: &str, screen: &str| Settings {
            capture_shortcut: capture.into(),
            screen_shortcut: screen.into(),
            repeat_shortcut: String::new(),
            record_shortcut: String::new(),
            ..Default::default()
        };
        let shown = |s: &Settings| (s.capture_shortcut.clone(), s.screen_shortcut.clone());
        let before = settings("Ctrl+Alt+KeyA", "Ctrl+Alt+KeyB");

        let mut applied = settings("Ctrl+Alt+KeyC", "Ctrl+Alt+KeyD");
        assert!(!keep_previous(&before, &mut applied, &[]));
        assert_eq!(applied, settings("Ctrl+Alt+KeyC", "Ctrl+Alt+KeyD"));

        assert!(keep_previous(
            &before,
            &mut applied,
            &["Ctrl+Alt+KeyC".into()]
        ));
        assert_eq!(applied, settings("Ctrl+Alt+KeyA", "Ctrl+Alt+KeyD"));

        // One that didn't change stays, although it is taken.
        let mut applied = settings("Ctrl+Alt+KeyA", "Ctrl+Alt+KeyD");
        assert!(!keep_previous(
            &before,
            &mut applied,
            &["Ctrl+Alt+KeyA".into()]
        ));

        // The second one took the keys of the first, which can't have its new ones.
        let mut applied = settings("Ctrl+Alt+KeyC", "Ctrl+Alt+KeyA");
        assert!(keep_previous(
            &before,
            &mut applied,
            &["Ctrl+Alt+KeyC".into()]
        ));
        assert_eq!(shown(&applied), ("Ctrl+Alt+KeyA".into(), String::new()));
    }

    #[test]
    fn tool_styles_are_kept_up_to_a_size() {
        let app = TestApp::new("tools");
        let tools = serde_json::json!({ "arrow": { "color": "red" } });
        keep_tools(&app, tools.clone());
        keep_tools(&app, "x".repeat(MAX_TOOLS).into());
        assert_eq!(app.config.snapshot().tools, tools);
    }

    #[test]
    fn the_page_learns_which_shortcuts_do_not_work() {
        let app = TestApp::new("problems");
        assert!(shortcut_problems(&app).unavailable_shortcuts.is_empty());
        app.unavailable_shortcuts
            .lock()
            .unwrap()
            .push("PrintScreen".into());
        let problems = serde_json::to_value(shortcut_problems(&app)).unwrap();
        assert_eq!(problems["unavailableShortcuts"][0], "PrintScreen");
        assert!(problems["printScreenTaken"].is_boolean());
    }

    #[test]
    fn the_page_knows_what_it_gets_at_the_start_and_from_the_settings() {
        let app = TestApp::new("shapes");
        let settings = app.config.snapshot().settings;
        assert_page_knows("Settings", &settings);
        assert_page_knows("ShortcutProblems", &shortcut_problems(&app));
        assert_page_knows(
            "AppliedSettings",
            &AppliedSettings {
                settings: settings.clone(),
                shortcuts: shortcut_problems(&app),
            },
        );
        assert_page_knows(
            "Bootstrap",
            &Bootstrap {
                settings,
                tools: serde_json::Value::Null,
                captures: Vec::new(),
                page_size: PAGE,
                data_dir: String::new(),
                version: String::new(),
                shortcuts: shortcut_problems(&app),
            },
        );
    }
}
