//! `snapter-cli`: the arguments, what it prints, and starting the app when it isn't running.
//!
//! Its help is all an agent has to go by, so that says when to use what, and what the exit codes
//! mean. Results go to stdout and problems to stderr.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::Threading::{
    CreateProcessW, WaitForSingleObject, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP,
    DETACHED_PROCESS, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use super::{pipe, receive, send, user_path, Listed, Picture, Reason, Refusal, Reply, Request};
use super::{FIT, MAX_LIST};
use crate::cli::{MINIMIZED_FLAG, VERSION};
use crate::library::is_id;
use crate::{config, paths};

const NAME: &str = "snapter-cli";
const DEFAULT_LIST: usize = 10;
/// Used by the uninstaller (`installer-hooks.nsh`).
const LEAVE_PATH: &str = "--leave-path";
/// How long the app may take to start.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to go on trying when the app we started left the work to another one. That may have
/// been started just before, for another agent.
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(5);
/// How long pictures stay in the temporary folder.
const KEEP_PICTURES: Duration = Duration::from_secs(24 * 60 * 60);

const FAILED: u8 = 1;
const WRONG_USE: u8 = 2;
const CANCELED: u8 = 3;
const ACCESS_OFF: u8 = 4;

#[derive(Debug, Clone, PartialEq)]
enum Command {
    Help,
    Version,
    LeavePath,
    Ask(Ask),
}

#[derive(Debug, Clone, PartialEq)]
struct Ask {
    request: Request,
    json: bool,
    out: Option<PathBuf>,
}

/// Entry point of `snapter-cli`.
pub fn run() -> ExitCode {
    match parse(std::env::args_os().skip(1)) {
        Ok(Command::Help) => print(&help()),
        Ok(Command::Version) => print(&version()),
        Ok(Command::LeavePath) => leave_path(),
        Ok(Command::Ask(ask)) => match carry_out(&ask) {
            Ok(text) => print(&text),
            Err(refusal) => {
                complain(&refusal.message);
                ExitCode::from(exit_code(refusal.reason))
            }
        },
        Err(message) => {
            complain(&format!(
                "{message}\nRun '{NAME} --help' to see what it can do."
            ));
            ExitCode::from(WRONG_USE)
        }
    }
}

fn exit_code(reason: Reason) -> u8 {
    match reason {
        Reason::Off => ACCESS_OFF,
        Reason::Canceled => CANCELED,
        Reason::Failed => FAILED,
    }
}

/// Unlike `print!`, this doesn't panic when nobody reads the output to its end.
fn print(text: &str) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(FAILED),
    }
}

fn complain(message: &str) {
    let _ = writeln!(io::stderr(), "{NAME}: {message}");
}

fn version() -> String {
    format!("{NAME} {VERSION}\n")
}

fn help() -> String {
    format!(
        "\
{NAME} {VERSION}
Get screenshots from Snapter, the screenshot app the user has on this Windows computer.
For AI agents and scripts.

Usage: {NAME} <command> [options]

Commands:
  latest      Get the newest capture. For when the user says \"look at my screenshot\"
  open        Get the capture that is open in the editor, which may be an older one. For when
              the user says \"look at what I have open\" or \"what I just marked\"
  pick        Ask the user to pick an area, a window or a screen now, and get that.
              Waits until they have picked; they can also cancel
  list        List the newest captures, newest first, with their ids
  get <id>    Get the capture with this id

All but list write a PNG file and print its path. Open that file to see the picture. It has
everything on it that the user drew: arrows, boxes and text usually point at what they mean.
Parts they blurred or blacked out are unreadable on purpose.

Options:
      --json        Print JSON instead of plain text
      --out <file>  Not for list: write the picture to this .png file. Without it, the file
                    is in the temporary folder and is deleted after a day
      --full        Not for list: full size. Without it, a picture larger than {FIT} x {FIT}
                    pixels is made to fit in that
      --limit <n>   list: how many captures, 1 to {MAX_LIST}. Without it, {DEFAULT_LIST}
      --titles      list: with window titles. They can be private, so only if you need them
  -h, --help        Print this help
  -v, --version     Print the version

Exit codes:
  0  Done
  1  Failed. The reason is on stderr
  2  Wrong command or option
  3  The user canceled. Don't ask again unless they want you to
  4  Access is off. Only the user can turn it on, in Snapter: Settings > AI agents

Examples:
  {NAME} latest
  {NAME} pick --out bug.png
  {NAME} list --limit 5 --json

Snapter starts in the background if it isn't running.
"
    )
}

/// Parses the arguments that follow the program name.
fn parse<I>(args: I) -> Result<Command, String>
where
    I: IntoIterator,
    I::Item: Into<OsString>,
{
    let mut words: Vec<String> = Vec::new();
    let (mut json, mut full, mut titles) = (false, false, false);
    let mut limit: Option<usize> = None;
    let mut out: Option<PathBuf> = None;

    let mut args = args.into_iter().map(Into::into);
    let mut is_first = true;
    while let Some(arg) = args.next() {
        // An option's value can follow it, or be in the same argument after a `=`.
        let (name, mut value) = split_option(&arg);
        let mut value_of = |option: &str| {
            value
                .take()
                .or_else(|| args.next())
                .ok_or_else(|| format!("{option} needs a value"))
        };
        match name.to_str() {
            Some("-h" | "--help" | "-?" | "/?") => return Ok(Command::Help),
            Some("help") if is_first => return Ok(Command::Help),
            Some("-v" | "-V" | "--version") => return Ok(Command::Version),
            Some(LEAVE_PATH) if is_first => return Ok(Command::LeavePath),
            Some("--json") => json = true,
            Some("--full") => full = true,
            Some("--titles") => titles = true,
            Some("--limit") => {
                let text = value_of("--limit")?;
                let number = text.to_str().and_then(|t| t.parse().ok());
                limit = Some(
                    number
                        .filter(|n| (1..=MAX_LIST).contains(n))
                        .ok_or_else(|| format!("--limit needs a number from 1 to {MAX_LIST}"))?,
                );
            }
            Some("--out" | "-o") => {
                let file = PathBuf::from(value_of("--out")?);
                // Also so that a slip of the keyboard doesn't replace some other file.
                if !file
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
                {
                    return Err("--out needs the name of a .png file".into());
                }
                out = Some(file);
            }
            Some(text) if text.starts_with('-') => return Err(format!("unknown option '{text}'")),
            _ => words.push(arg.to_string_lossy().into_owned()),
        }
        if value.is_some() {
            return Err(format!("{} takes no value", name.to_string_lossy()));
        }
        is_first = false;
    }

    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let request = match words[..] {
        // Agents try a program like this to see what it does.
        [] if is_first => return Ok(Command::Help),
        [] => return Err("there is no command".into()),
        ["latest"] => Request::Latest { full },
        ["open"] => Request::Open { full },
        ["pick"] => Request::Pick { full },
        ["get"] => return Err("get needs an id. 'list' shows them".into()),
        ["get", id] if is_id(id) => Request::Get {
            id: id.into(),
            full,
        },
        ["get", id] => return Err(format!("'{id}' is not an id. 'list' shows them")),
        ["list"] => Request::List {
            limit: limit.unwrap_or(DEFAULT_LIST),
            titles,
        },
        ["latest" | "open" | "pick" | "list", extra, ..] | ["get", _, extra, ..] => {
            return Err(format!("unexpected argument '{extra}'"))
        }
        [other, ..] => return Err(format!("unknown command '{other}'")),
    };
    let is_list = matches!(request, Request::List { .. });
    let misplaced = [
        ("--full", full && is_list),
        ("--out", out.is_some() && is_list),
        ("--limit", limit.is_some() && !is_list),
        ("--titles", titles && !is_list),
    ];
    if let Some((option, _)) = misplaced.iter().find(|(_, wrong)| *wrong) {
        return Err(format!("{option} doesn't go with '{}'", words[0]));
    }
    Ok(Command::Ask(Ask { request, json, out }))
}

/// `--name=value` as its two parts, and anything else as it is.
fn split_option(arg: &OsString) -> (OsString, Option<OsString>) {
    match arg.to_str().and_then(|text| text.split_once('=')) {
        Some((name, value)) if name.starts_with("--") => (name.into(), Some(value.into())),
        _ => (arg.clone(), None),
    }
}

impl From<io::Error> for Refusal {
    fn from(err: io::Error) -> Self {
        Self::failed(err.to_string())
    }
}

/// Asks the app, and returns what to print.
fn carry_out(ask: &Ask) -> Result<String, Refusal> {
    talk(&reach_app()?, ask)
}

fn talk(mut pipe: &fs::File, ask: &Ask) -> Result<String, Refusal> {
    if let Request::Pick { .. } = ask.request {
        let_it_come_to_the_front(pipe);
    }
    let lost = |_| Refusal::failed("Snapter closed before it could answer.");
    send(&mut pipe, &ask.request).map_err(lost)?;
    let mut from = BufReader::new(pipe);
    let reply = receive::<Reply>(&mut from).map_err(|err| match err.kind() {
        io::ErrorKind::InvalidData => Refusal::failed(format!(
            "Snapter is another version than {NAME}. Quit it from its tray icon and try again."
        )),
        _ => lost(err),
    })?;
    match reply {
        Reply::Picture(picture) => {
            let mut png = Vec::new();
            from.take(picture.bytes)
                .read_to_end(&mut png)
                .map_err(lost)?;
            if png.len() as u64 != picture.bytes {
                return Err(lost(io::ErrorKind::UnexpectedEof.into()));
            }
            let temp = std::env::temp_dir();
            let path = write_picture(&picture.id, &png, ask.out.as_deref(), &temp)
                .map_err(|err| Refusal::failed(format!("The picture can't be written: {err}")))?;
            Ok(show_picture(&picture, &path, ask.json))
        }
        Reply::List { captures } => Ok(show_list(&captures, ask.json)),
        Reply::Refused(refusal) => Err(refusal),
    }
}

/// Connects to the app, after starting it if need be.
fn reach_app() -> Result<fs::File, Refusal> {
    // Asked for again each time: when it starts, the app may move the folder of an earlier version.
    let connect = || pipe::connect(&pipe::name_for(&paths::data_root()?));
    match connect() {
        Ok(pipe) => return Ok(pipe),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(unreachable(err)),
    }
    // It would only start to say no.
    if !config::allows_agents(&paths::data_root()?.join("config.json")) {
        return Err(Refusal::off());
    }
    let app = std::env::current_exe()?.with_file_name("snapter.exe");
    let process = start(&app)
        .map_err(|err| Refusal::failed(format!("{} can't be started: {err}", app.display())))?;
    let has_ended = || {
        // SAFETY: the handle is open, and this doesn't wait.
        unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) == WAIT_OBJECT_0 }
    };
    wait_for_app(connect, has_ended, START_TIMEOUT, HANDOVER_TIMEOUT)
}

fn unreachable(err: io::Error) -> Refusal {
    Refusal::failed(format!(
        "Snapter can't be reached: {err} If this program runs in a sandbox, or Snapter runs as \
         administrator, Windows keeps them apart."
    ))
}

/// Tries to `connect` to the app that was just started, until it is there or the time is up. The
/// app `has_ended` when it left the work to another one.
fn wait_for_app<T>(
    mut connect: impl FnMut() -> io::Result<T>,
    has_ended: impl Fn() -> bool,
    start_timeout: Duration,
    handover_timeout: Duration,
) -> Result<T, Refusal> {
    let started = Instant::now();
    let mut ended: Option<Instant> = None;
    loop {
        if has_ended() {
            ended.get_or_insert_with(Instant::now);
        }
        match connect() {
            Ok(pipe) => return Ok(pipe),
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(unreachable(err)),
            Err(_) if ended.is_some_and(|at| at.elapsed() > handover_timeout) => {
                return Err(Refusal::failed(
                    "Snapter is running, but as an older version or with another data folder. \
                     Quit it from its tray icon and try again.",
                ))
            }
            Err(_) if started.elapsed() > start_timeout => {
                return Err(Refusal::failed("Snapter didn't start in time."))
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Starts the app in the tray, on its own feet: it goes on running after this program.
///
/// `std::process::Command` would let it inherit the pipe that an agent reads our output from.
/// That pipe would then stay open, and the agent would wait until the app quits.
fn start(app: &Path) -> windows::core::Result<OwnedHandle> {
    let program = HSTRING::from(app);
    // Not the current folder: a program keeps its folder from being moved or deleted.
    let folder = HSTRING::from(app.parent().unwrap_or(app));
    let run = |flags: PROCESS_CREATION_FLAGS| {
        let mut line: Vec<u16> = [b'"'.into()]
            .into_iter()
            .chain(app.as_os_str().encode_wide())
            .chain(format!("\" {MINIMIZED_FLAG}\0").encode_utf16())
            .collect();
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the texts end with a zero and outlive the call, and the command line may be
        // written to. Both handles are ours to close.
        unsafe {
            CreateProcessW(
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false, // inherit nothing
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | flags,
                None,
                PCWSTR(folder.as_ptr()),
                &info,
                &mut process,
            )?;
            drop(OwnedHandle::from_raw_handle(process.hThread.0));
            Ok(OwnedHandle::from_raw_handle(process.hProcess.0))
        }
    };
    // Agents often run programs in a job, which ends all of them at once. The app isn't part of
    // that, unless the job doesn't let it out.
    run(CREATE_BREAKAWAY_FROM_JOB).or_else(|_| run(PROCESS_CREATION_FLAGS(0)))
}

/// Windows lets a program take the keyboard only if the one that has it allows that. Without it,
/// the overlay still tries by itself.
fn let_it_come_to_the_front(pipe: &fs::File) {
    let mut process = 0;
    // SAFETY: the handle is open, and the number is a local.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut process).is_ok() {
            let _ = AllowSetForegroundWindow(process);
        }
    }
}

/// Returns the full path of the file: `out`, or else one in a folder in `temp`.
fn write_picture(id: &str, png: &[u8], out: Option<&Path>, temp: &Path) -> io::Result<PathBuf> {
    let path = match out {
        Some(path) => std::path::absolute(path)?,
        None => {
            // The id becomes a file name.
            if !is_id(id) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let folder = temp.join("snapter");
            fs::create_dir_all(&folder)?;
            delete_old_pictures(&folder, SystemTime::now());
            folder.join(format!("{id}.png"))
        }
    };
    paths::write_atomic(&path, png)?;
    Ok(path)
}

/// Pictures handed out more than a day ago. Nothing else in the folder is touched.
fn delete_old_pictures(folder: &Path, now: SystemTime) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        // Finished, or left behind when the program was stopped while writing one.
        let is_ours = name.to_str().is_some_and(|name| {
            name.strip_suffix(".png").is_some_and(is_id) || paths::is_unfinished(name)
        });
        let is_old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| now.duration_since(at).unwrap_or_default() > KEEP_PICTURES);
        if is_ours && is_old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn local_time(created: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(created)
        .unwrap_or_default()
        .with_timezone(&chrono::Local)
}

fn iso_time(created: i64) -> String {
    local_time(created)
        .format("%Y-%m-%dT%H:%M:%S%:z")
        .to_string()
}

fn show_picture(picture: &Picture, path: &Path, as_json: bool) -> String {
    let path = path.display().to_string();
    if !as_json {
        return format!("{path}\n");
    }
    let text = json!({
        "id": picture.id,
        "path": path,
        "created": iso_time(picture.created),
        "width": picture.width,
        "height": picture.height,
        "fullWidth": picture.full_width,
        "fullHeight": picture.full_height,
    });
    format!("{text:#}\n")
}

fn show_list(captures: &[Listed], as_json: bool) -> String {
    if as_json {
        let captures: Vec<_> = captures
            .iter()
            .map(|c| {
                let mut capture = json!({
                    "id": c.id,
                    "created": iso_time(c.created),
                    "width": c.width,
                    "height": c.height,
                    "edited": c.edited,
                    "canvas": c.canvas,
                });
                if let Some(title) = &c.title {
                    capture["title"] = json!(title);
                }
                capture
            })
            .collect();
        return format!("{:#}\n", json!(captures));
    }
    if captures.is_empty() {
        return "There are no captures yet.\n".into();
    }
    let mut text = String::new();
    for c in captures {
        let size = format!("{}x{}", c.width, c.height);
        let mut line = format!(
            "{:<23}  {}  {size:<11}",
            c.id,
            local_time(c.created).format("%Y-%m-%d %H:%M")
        );
        for (word, applies) in [("canvas", c.canvas), ("edited", c.edited)] {
            if applies {
                let _ = write!(line, "  {word}");
            }
        }
        if let Some(title) = c.title.as_deref().filter(|t| !t.is_empty()) {
            // Any program can put anything in its title. Here it stays on its line.
            let title: String = title
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            let _ = write!(line, "  \"{title}\"");
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

/// For the uninstaller.
fn leave_path() -> ExitCode {
    let Some(folder) = user_path::installed_folder() else {
        return ExitCode::SUCCESS;
    };
    match user_path::set(&folder, false) {
        Ok(changed) => {
            if changed {
                user_path::announce();
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            complain(&err.to_string());
            ExitCode::from(FAILED)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "20261224-153012-481";

    fn parse_strs(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().copied())
    }

    fn ask(request: Request) -> Ask {
        Ask {
            request,
            json: false,
            out: None,
        }
    }

    #[test]
    fn help_and_version_are_easy_to_find() {
        for args in [
            &[][..],
            &["-h"],
            &["--help"],
            &["-?"],
            &["/?"],
            &["help"],
            &["pick", "--help"],
            &["get", "--json", "-h"],
        ] {
            assert_eq!(parse_strs(args), Ok(Command::Help), "{args:?}");
        }
        for flag in ["-v", "-V", "--version"] {
            assert_eq!(parse_strs(&[flag]), Ok(Command::Version), "{flag}");
        }
        assert_eq!(version(), format!("snapter-cli {VERSION}\n"));
    }

    #[test]
    fn the_help_covers_everything() {
        let text = help();
        assert!(text.is_ascii(), "every terminal can show it");
        assert!(text.lines().all(|line| line.len() <= 100));
        for word in [
            "latest",
            "open",
            "pick",
            "list",
            "get <id>",
            "--json",
            "--out",
            "--full",
            "--limit",
            "--titles",
            "-h, --help",
            "-v, --version",
            "Exit codes:",
        ] {
            assert!(text.contains(word), "{word}");
        }
        for code in [0, FAILED, WRONG_USE, CANCELED, ACCESS_OFF] {
            assert!(text.contains(&format!("\n  {code}  ")), "{code}");
        }
        assert!(!text.contains(LEAVE_PATH), "that is for the uninstaller");
        assert!(
            crate::cli::help(None).contains(NAME),
            "the app's help names it"
        );
    }

    #[test]
    fn commands_and_options() {
        let plain = |request| Ok(Command::Ask(ask(request)));
        assert_eq!(
            parse_strs(&["latest"]),
            plain(Request::Latest { full: false })
        );
        assert_eq!(
            parse_strs(&["--full", "pick"]),
            plain(Request::Pick { full: true })
        );
        assert_eq!(
            parse_strs(&["open", "--full"]),
            plain(Request::Open { full: true })
        );
        assert_eq!(
            parse_strs(&["get", ID]),
            plain(Request::Get {
                id: ID.into(),
                full: false
            })
        );
        assert_eq!(
            parse_strs(&["list"]),
            plain(Request::List {
                limit: DEFAULT_LIST,
                titles: false
            })
        );
        for limit in [&["--limit", "5"][..], &["--limit=5"]] {
            let args = [&["list", "--titles"], limit].concat();
            assert_eq!(
                parse_strs(&args),
                plain(Request::List {
                    limit: 5,
                    titles: true
                })
            );
        }
        for out in [
            &["--out", "a=b.PNG"][..],
            &["--out=a=b.PNG"],
            &["-o", "a=b.PNG"],
        ] {
            let args = [&["latest", "--json"], out].concat();
            assert_eq!(
                parse_strs(&args),
                Ok(Command::Ask(Ask {
                    json: true,
                    out: Some("a=b.PNG".into()),
                    ..ask(Request::Latest { full: false })
                }))
            );
        }
    }

    #[test]
    fn wrong_use_is_explained() {
        for (args, message) in [
            (&["--json"][..], "there is no command"),
            (&["dance"], "unknown command 'dance'"),
            (&["latest", "--loud"], "unknown option '--loud'"),
            (&["latest", "now"], "unexpected argument 'now'"),
            (&["get", ID, ID], &format!("unexpected argument '{ID}'")),
            (&["open", ID], &format!("unexpected argument '{ID}'")),
            (&["get"], "get needs an id. 'list' shows them"),
            (&["get", "..\\x"], "'..\\x' is not an id. 'list' shows them"),
            (&["latest", "--out"], "--out needs a value"),
            (
                &["latest", "--out", "main.rs"],
                "--out needs the name of a .png file",
            ),
            (&["latest", "--json=yes"], "--json takes no value"),
            (
                &["list", "--limit", "0"],
                "--limit needs a number from 1 to 100",
            ),
            (
                &["list", "--limit=many"],
                "--limit needs a number from 1 to 100",
            ),
            (&["list", "--full"], "--full doesn't go with 'list'"),
            (&["list", "--out", "a.png"], "--out doesn't go with 'list'"),
            (&["pick", "--limit", "3"], "--limit doesn't go with 'pick'"),
            (&["latest", "--titles"], "--titles doesn't go with 'latest'"),
        ] {
            assert_eq!(parse_strs(args).unwrap_err(), message, "{args:?}");
        }
    }

    #[test]
    fn prints_pictures_and_lists() {
        let picture = Picture {
            id: ID.into(),
            created: 1_798_126_212_481,
            width: 2000,
            height: 1125,
            full_width: 2560,
            full_height: 1440,
            bytes: 3,
        };
        let path = Path::new(r"C:\Temp\a.png");
        assert_eq!(show_picture(&picture, path, false), "C:\\Temp\\a.png\n");
        let parsed: serde_json::Value =
            serde_json::from_str(&show_picture(&picture, path, true)).unwrap();
        assert_eq!(parsed["path"], r"C:\Temp\a.png");
        assert_eq!(
            (&parsed["width"], &parsed["fullWidth"]),
            (&json!(2000), &json!(2560))
        );

        let mut capture = Listed {
            id: ID.into(),
            created: picture.created,
            width: 640,
            height: 480,
            edited: true,
            canvas: false,
            title: None,
        };
        let line = show_list(std::slice::from_ref(&capture), false);
        assert!(line.starts_with(&format!("{ID}      20")), "{line}");
        assert!(line.ends_with("  640x480      edited\n"), "{line}");
        let as_json = show_list(std::slice::from_ref(&capture), true);
        assert!(!as_json.contains("title"), "only when asked for");
        capture.title = Some("Inbox\nid  \u{1b}[2J".into());
        let line = show_list(std::slice::from_ref(&capture), false);
        assert!(line.ends_with("  \"Inbox id   [2J\"\n"), "{line}");
        assert_eq!(show_list(&[], true), "[]\n");
    }

    #[test]
    fn only_old_pictures_are_deleted() {
        let folder = std::env::temp_dir().join(format!("snapter-out-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let ours = folder.join(format!("{ID}.png"));
        let unfinished = folder.join(".snapter-1234-0.tmp");
        let other = folder.join("holiday.png");
        for file in [&ours, &unfinished, &other] {
            fs::write(file, b"x").unwrap();
        }
        let now = SystemTime::now();
        delete_old_pictures(&folder, now);
        assert!(ours.exists() && unfinished.exists());
        delete_old_pictures(&folder, now + KEEP_PICTURES + Duration::from_secs(60));
        assert!(!ours.exists() && !unfinished.exists() && other.exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_uninstaller_has_a_word_of_its_own() {
        assert_eq!(parse_strs(&[LEAVE_PATH]), Ok(Command::LeavePath));
        assert_eq!(
            parse_strs(&["latest", LEAVE_PATH]).unwrap_err(),
            "unknown option '--leave-path'",
            "only on its own"
        );
        assert_eq!(
            parse_strs(&["latest", "help"]).unwrap_err(),
            "unexpected argument 'help'"
        );
    }

    #[test]
    fn arguments_that_are_not_text_are_no_command() {
        use std::os::windows::ffi::OsStringExt;
        // Half of a surrogate pair.
        let odd = || OsString::from_wide(&[0xd800]);
        assert_eq!(parse([odd()]).unwrap_err(), "unknown command '\u{fffd}'");
        assert_eq!(
            parse(["list".into(), "--limit".into(), odd()]).unwrap_err(),
            "--limit needs a number from 1 to 100"
        );
    }

    #[test]
    fn exit_codes_say_what_went_wrong() {
        // As the help says.
        assert_eq!(exit_code(Reason::Failed), 1);
        assert_eq!(exit_code(Reason::Canceled), 3);
        assert_eq!(exit_code(Reason::Off), 4);
    }

    #[test]
    fn lists_say_what_a_capture_is() {
        assert_eq!(show_list(&[], false), "There are no captures yet.\n");
        let capture = Listed {
            id: ID.into(),
            created: 0,
            width: 1920,
            height: 1080,
            edited: true,
            canvas: true,
            title: Some(String::new()),
        };
        let line = show_list(std::slice::from_ref(&capture), false);
        assert!(line.ends_with("  1920x1080    canvas  edited\n"), "{line}");
        let titled = Listed {
            title: Some("Inbox".into()),
            ..capture
        };
        let shown: serde_json::Value = serde_json::from_str(&show_list(&[titled], true)).unwrap();
        assert_eq!(shown[0]["title"], "Inbox");
        assert_eq!(shown[0]["canvas"], true);
    }

    /// An empty folder.
    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("snapter-cli-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// What `ask` comes to when the app answers with these bytes and closes.
    fn answered(name: &str, ask: &Ask, reply: &[u8]) -> Result<String, Refusal> {
        let folder = format!("test-program-{name}-{}", std::process::id());
        let name = pipe::name_for(Path::new(&folder));
        let mut listener = pipe::Listener::new(&name).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let client = listener.accept().unwrap();
                let request: Request = receive(&mut BufReader::new(&client)).unwrap();
                assert_eq!(request, ask.request);
                (&client).write_all(reply).unwrap();
                // Until it is read. It may be gone before that.
                let _ = client.sync_all();
            });
            talk(&pipe::connect(&name).unwrap(), ask)
        })
    }

    fn wire(reply: &Reply, more: &[u8]) -> Vec<u8> {
        let mut wire = Vec::new();
        send(&mut wire, reply).unwrap();
        wire.extend_from_slice(more);
        wire
    }

    #[test]
    fn a_picture_from_the_app_becomes_a_file() {
        let folder = scratch("picture");
        let picture = |id: &str, bytes| {
            Reply::Picture(Picture {
                id: id.into(),
                created: 0,
                width: 1,
                height: 1,
                full_width: 1,
                full_height: 1,
                bytes,
            })
        };
        let file = folder.join("bug.png");
        let to = |out: &Path| Ask {
            out: Some(out.to_owned()),
            ..ask(Request::Pick { full: false })
        };
        let printed = answered("file", &to(&file), &wire(&picture(ID, 3), b"PNG")).unwrap();
        assert_eq!(printed, format!("{}\n", file.display()));
        assert_eq!(fs::read(&file).unwrap(), b"PNG");

        // Half a picture is none, and leaves the file that was there.
        let err = answered("half", &to(&file), &wire(&picture(ID, 10), b"half")).unwrap_err();
        assert_eq!(err.message, "Snapter closed before it could answer.");
        assert_eq!(fs::read(&file).unwrap(), b"PNG");

        let nowhere = folder.join("gone").join("bug.png");
        let err = answered("nowhere", &to(&nowhere), &wire(&picture(ID, 3), b"PNG")).unwrap_err();
        assert!(
            err.message.starts_with("The picture can't be written: "),
            "{}",
            err.message
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn other_answers_of_the_app() {
        let latest = ask(Request::Latest { full: false });
        let refused = wire(&Reply::Refused(Refusal::canceled()), b"");
        assert_eq!(
            answered("canceled", &latest, &refused),
            Err(Refusal::canceled())
        );
        let empty = wire(&Reply::List { captures: vec![] }, b"");
        let list = ask(Request::List {
            limit: 1,
            titles: false,
        });
        assert_eq!(
            answered("list", &list, &empty).unwrap(),
            "There are no captures yet.\n"
        );
        let err = answered("version", &latest, b"{\"reply\":\"film\"}\n").unwrap_err();
        assert!(err.message.contains("another version"), "{}", err.message);
        let err = answered("closed", &latest, b"").unwrap_err();
        assert_eq!(err.message, "Snapter closed before it could answer.");
        assert_eq!(err.reason, Reason::Failed);
    }

    #[test]
    fn pictures_go_to_the_temporary_folder_and_replace_old_ones() {
        let temp = scratch("temp");
        let old = temp.join("snapter").join("20261201-120000-000.png");
        fs::create_dir_all(temp.join("snapter")).unwrap();
        fs::write(&old, b"old").unwrap();
        let opened = fs::File::options().write(true).open(&old).unwrap();
        opened
            .set_modified(SystemTime::now() - 2 * KEEP_PICTURES)
            .unwrap();
        let path = write_picture(ID, b"PNG", None, &temp).unwrap();
        assert_eq!(path, temp.join("snapter").join(format!("{ID}.png")));
        assert_eq!(fs::read(&path).unwrap(), b"PNG");
        assert!(!old.exists());

        for id in ["..", "..\\..\\evil", ""] {
            let err = write_picture(id, b"PNG", None, &temp).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{id}");
        }
        assert_eq!(fs::read_dir(temp.join("snapter")).unwrap().count(), 1);
        fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn waits_for_the_app_to_start() {
        let (soon, long) = (Duration::from_millis(1), Duration::from_secs(60));
        let missing = || io::Error::from(io::ErrorKind::NotFound);

        let mut tries = 0;
        let reached = wait_for_app(
            || {
                tries += 1;
                if tries < 3 {
                    Err(missing())
                } else {
                    Ok("pipe")
                }
            },
            // Another one took over, and that is the one that answers.
            || true,
            long,
            long,
        );
        assert_eq!(reached.unwrap(), "pipe");
        assert_eq!(tries, 3);

        let failed = |error: fn() -> io::Error, has_ended: bool, start, handover| {
            let result = wait_for_app(|| Err::<(), _>(error()), || has_ended, start, handover);
            result.unwrap_err().message
        };
        let message = failed(|| io::ErrorKind::NotFound.into(), false, soon, soon);
        assert_eq!(message, "Snapter didn't start in time.");
        let message = failed(|| io::ErrorKind::NotFound.into(), true, long, soon);
        assert!(message.starts_with("Snapter is running, but"), "{message}");
        // Trying again wouldn't help.
        let message = failed(|| io::ErrorKind::PermissionDenied.into(), false, long, long);
        assert!(
            message.starts_with("Snapter can't be reached: "),
            "{message}"
        );
    }
}
