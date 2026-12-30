//! The app's side: answers the requests that come in through the pipe.

use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::{receive, send, Listed, Picture, Refusal, Reply, Request};
use super::{FIT, MAX_LIST};
use crate::capture;
use crate::error::{AppError, AppResult};
use crate::library::CaptureInfo;
use crate::pixels::Pixels;
use crate::platform::agent::pipe::{self, Pipe};
use crate::platform::agent::{user_path, APP_ICON};
use crate::AppState;

/// Asks the page for a finished picture. It answers with the command `drawn` or `not_drawn`.
const EVENT_DRAW: &str = "agent:draw";
/// How long the page may take to load, when the app was only just started for this.
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);
const DRAW_TIMEOUT: Duration = Duration::from_secs(30);
/// How many programs are answered at a time. Each has a thread that waits for it, also for one
/// that connects and then says nothing: without a limit, such a program could use them all up.
const MAX_CLIENTS: usize = 16;

/// Counts the programs that are being answered.
#[derive(Clone, Default)]
struct Clients(Arc<AtomicUsize>);

/// The place of one program. It is free again when this is dropped.
struct Place(Clients);

impl Clients {
    /// None if `most` are being answered already.
    fn take(&self, most: usize) -> Option<Place> {
        // Counted first, and given back by `Drop` if that was one too many.
        let place = Place(self.clone());
        (self.0.fetch_add(1, Ordering::SeqCst) < most).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0 .0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts listening. Also while access is off, to say so.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("agents".into())
        .spawn(move || {
            let name = pipe::name_for(&app.state::<AppState>().paths.root);
            let mut listener = match pipe::Listener::new(&name) {
                Ok(listener) => listener,
                Err(err) => return log::error!("snapter-cli can't reach the app: {err}"),
            };
            let clients = Clients::default();
            loop {
                match listener.accept() {
                    Ok(client) => {
                        // Dropping it closes the pipe: the program sees that it got no answer.
                        let Some(place) = clients.take(MAX_CLIENTS) else {
                            log::warn!("too many programs ask at the same time");
                            continue;
                        };
                        let app = app.clone();
                        // A thread of its own: it may have to wait for the user to pick something.
                        let spawned = std::thread::Builder::new().spawn(move || {
                            let _place = place;
                            let answer = |request| answer(&app, request);
                            if let Err(err) = serve(&client, answer) {
                                log::warn!("a request of snapter-cli got no answer: {err}");
                            }
                        });
                        if let Err(err) = spawned {
                            log::warn!("a request of snapter-cli got no answer: {err}");
                        }
                    }
                    Err(err) => {
                        log::warn!("a program could not connect: {err}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        });
    if let Err(err) = spawned {
        log::error!("could not start listening for snapter-cli: {err}");
    }
}

/// Puts `snapter-cli` on the user's PATH while access is on, and takes it off again. It also
/// works without, by its full path, so a failure is only logged.
pub fn update_path(on: bool) {
    let Some(folder) = user_path::installed_folder() else {
        return;
    };
    match user_path::set(&folder, on) {
        Ok(true) => {
            log::info!("snapter-cli is {} the PATH", if on { "on" } else { "off" });
            std::thread::spawn(user_path::announce);
        }
        Ok(false) => {}
        Err(err) => log::warn!("could not change the PATH: {err}"),
    }
}

fn serve(client: &Pipe, answer: impl FnOnce(Request) -> Result<Answer, Refusal>) -> io::Result<()> {
    let (reply, png) = match receive::<Request>(&mut BufReader::new(client)) {
        Ok(request) => match answer(request) {
            Ok(answer) => answer,
            Err(refusal) => (Reply::Refused(refusal), Vec::new()),
        },
        Err(err) if err.kind() == io::ErrorKind::InvalidData => (
            Reply::Refused(Refusal::failed(format!(
                "Snapter doesn't know this request. If it was just updated, quit it from \
                 {APP_ICON} and try again."
            ))),
            Vec::new(),
        ),
        Err(err) => return Err(err),
    };
    let mut to = client;
    send(&mut to, &reply)?;
    to.write_all(&png)?;
    pipe::wait_until_read(client)
}

type Answer = (Reply, Vec<u8>);

impl From<AppError> for Refusal {
    fn from(err: AppError) -> Self {
        Self::failed(err.to_string())
    }
}

fn answer(app: &AppHandle, request: Request) -> Result<Answer, Refusal> {
    let state = app.state::<AppState>();
    let answer = while_allowed(&state, || look_up(app, request))?;
    if let Reply::Picture(picture) = &answer.0 {
        log::info!("the capture {} goes to snapter-cli", picture.id);
    }
    Ok(answer)
}

/// Checks before `work` that the user allows access, and again after it: that can take minutes, and
/// they may have turned access off meanwhile.
fn while_allowed(
    state: &AppState,
    work: impl FnOnce() -> Result<Answer, Refusal>,
) -> Result<Answer, Refusal> {
    check_access(state)?;
    let answer = work();
    check_access(state)?;
    answer
}

fn look_up(app: &AppHandle, request: Request) -> Result<Answer, Refusal> {
    let state = app.state::<AppState>();
    match request {
        Request::Latest { full } => finished(app, &newest(&state)?, full),
        Request::Open { full } => {
            // The page says what it opened before it is ready.
            if !state.drawings.wait_for_page(PAGE_TIMEOUT) {
                return Err(no_editor().into());
            }
            finished(app, &open(&state)?, full)
        }
        Request::Get { id, full } => finished(app, &id, full),
        Request::List { limit, titles } => {
            let captures = list(&state, limit, titles)?;
            Ok((Reply::List { captures }, Vec::new()))
        }
        Request::Pick { full } => match capture::pick_for_agent(app)? {
            // It was only just taken: nothing is drawn on it yet.
            Some((info, pixels)) => Ok(picture(&info.id, info.created, &pixels, full)?),
            None => Err(Refusal::canceled()),
        },
    }
}

fn check_access(state: &AppState) -> Result<(), Refusal> {
    if state.config.snapshot().settings.agent_access {
        Ok(())
    } else {
        Err(Refusal::off())
    }
}

/// The id of the newest capture. Recordings are no pictures, so agents don't get them.
fn newest(state: &AppState) -> Result<String, Refusal> {
    let newest = state.library.list_pictures(1)?.pop();
    newest
        .map(|info| info.id)
        .ok_or_else(|| Refusal::failed("There are no captures yet."))
}

/// The id of the capture that is open in the editor, which may be an older one.
fn open(state: &AppState) -> Result<String, Refusal> {
    state
        .open_capture
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .ok_or_else(|| Refusal::failed("No capture is open in the editor."))
}

fn no_editor() -> AppError {
    AppError::Unavailable("The editor didn't start.".into())
}

fn list(state: &AppState, limit: usize, titles: bool) -> AppResult<Vec<Listed>> {
    let captures = state.library.list_pictures(limit.clamp(1, MAX_LIST))?;
    Ok(captures
        .into_iter()
        .map(|info| Listed {
            edited: state.library.is_edited(&info.id),
            id: info.id,
            created: info.created,
            width: info.width,
            height: info.height,
            canvas: info.canvas,
            title: titles.then_some(info.title),
        })
        .collect())
}

/// A capture with everything the user drew on it.
fn finished(app: &AppHandle, id: &str, full: bool) -> Result<Answer, Refusal> {
    let state = app.state::<AppState>();
    let info = a_picture(state.library.info(id)?)?;
    let _turn = state.drawings.turn();
    // Many may have been before this one.
    check_access(&state)?;
    let image = draw(app, id)?;
    Ok(picture(id, info.created, &image, full)?)
}

fn a_picture(info: CaptureInfo) -> AppResult<CaptureInfo> {
    if info.duration.is_some() {
        return Err(AppError::Unavailable(
            "This is a recording. Only pictures can be read this way.".into(),
        ));
    }
    Ok(info)
}

fn picture(id: &str, created: i64, image: &Pixels, full: bool) -> AppResult<Answer> {
    let fitted = (!full && image.width.max(image.height) > FIT).then(|| image.thumbnail(FIT, FIT));
    let shown = fitted.as_ref().unwrap_or(image);
    let png = shown.to_png()?;
    let reply = Reply::Picture(Picture {
        id: id.to_owned(),
        created,
        width: shown.width,
        height: shown.height,
        full_width: image.width,
        full_height: image.height,
        bytes: png.len() as u64,
    });
    Ok((reply, png))
}

#[derive(Clone, Serialize)]
struct Draw<'a> {
    request: u64,
    id: &'a str,
}

/// Has the page draw the finished picture.
fn draw(app: &AppHandle, id: &str) -> AppResult<Pixels> {
    let state = app.state::<AppState>();
    state.drawings.draw(PAGE_TIMEOUT, DRAW_TIMEOUT, |request| {
        Ok(app.emit(EVENT_DRAW, Draw { request, id })?)
    })
}

/// The pictures the page was asked for and hasn't sent yet.
#[derive(Default)]
pub struct Drawings {
    asked: Mutex<Asked>,
    turn: Mutex<()>,
    page_ready: Mutex<bool>,
    page_got_ready: Condvar,
}

#[derive(Default)]
struct Asked {
    last: u64,
    waiting: HashMap<u64, Sender<AppResult<Pixels>>>,
}

impl Drawings {
    /// The page listens from now on.
    pub fn page_is_ready(&self) {
        *self
            .page_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.page_got_ready.notify_all();
    }

    /// Gets a picture from the page, which `send` asks for it by its number.
    fn draw(
        &self,
        page_patience: Duration,
        draw_patience: Duration,
        send: impl FnOnce(u64) -> AppResult<()>,
    ) -> AppResult<Pixels> {
        if !self.wait_for_page(page_patience) {
            return Err(no_editor());
        }
        let (request, drawn) = self.ask();
        let result = send(request).and_then(|()| {
            drawn.recv_timeout(draw_patience).unwrap_or_else(|_| {
                Err(AppError::Unavailable(
                    "The editor didn't draw the picture in time.".into(),
                ))
            })
        });
        self.forget(request);
        result
    }

    fn wait_for_page(&self, patience: Duration) -> bool {
        let ready = self
            .page_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (ready, _) = self
            .page_got_ready
            .wait_timeout_while(ready, patience, |ready| !*ready)
            .unwrap_or_else(PoisonError::into_inner);
        *ready
    }

    /// Waits for the drawings before this one. Each is in memory several times, here and in the
    /// page, and an agent may ask for all captures at once.
    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self) -> (u64, Receiver<AppResult<Pixels>>) {
        let (sender, receiver) = mpsc::channel();
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.last += 1;
        let request = asked.last;
        asked.waiting.insert(request, sender);
        (request, receiver)
    }

    /// Hands over what the page sent. An answer nobody waits for is dropped.
    pub fn answer(&self, request: u64, result: AppResult<Pixels>) {
        if let Some(sender) = self.forget(request) {
            let _ = sender.send(result);
        }
    }

    fn forget(&self, request: u64) -> Option<Sender<AppResult<Pixels>>> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .waiting
            .remove(&request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Kind;
    use crate::testing::{assert_page_knows, TestApp};

    fn image(width: u32, height: u32) -> Pixels {
        Pixels::new(width, height, vec![200; (width * height * 4) as usize]).unwrap()
    }

    #[test]
    fn only_so_many_programs_are_answered_at_a_time() {
        let clients = Clients::default();
        let first = clients.take(2).unwrap();
        let _second = clients.take(2).unwrap();
        assert!(clients.take(2).is_none());
        drop(first);
        assert!(clients.take(2).is_some(), "a place is free again");
    }

    #[test]
    fn large_pictures_are_made_to_fit() {
        let sizes = |width, height, full| {
            let (reply, png) = picture("id", 7, &image(width, height), full).unwrap();
            let Reply::Picture(picture) = reply else {
                panic!("not a picture");
            };
            let sent = Pixels::from_png(&png).unwrap();
            assert_eq!((sent.width, sent.height), (picture.width, picture.height));
            assert_eq!((picture.full_width, picture.full_height), (width, height));
            assert_eq!(picture.bytes, png.len() as u64);
            (sent.width, sent.height)
        };
        assert_eq!(sizes(1920, 1080, false), (1920, 1080));
        assert_eq!(sizes(4000, 1000, false), (2000, 500));
        assert_eq!(sizes(100, 2500, false), (80, 2000));
        assert_eq!(sizes(4000, 1000, true), (4000, 1000));
    }

    #[test]
    fn each_request_gets_its_own_drawing() {
        let drawings = Drawings::default();
        let (first, for_first) = drawings.ask();
        let (second, for_second) = drawings.ask();
        drawings.answer(second, Ok(image(2, 2)));
        drawings.answer(first, Err(AppError::NotFound));
        assert_eq!(for_second.recv().unwrap().unwrap(), image(2, 2));
        assert!(matches!(for_first.recv().unwrap(), Err(AppError::NotFound)));
        // Too late, twice, or never asked for.
        drawings.answer(first, Ok(image(1, 1)));
        drawings.answer(99, Ok(image(1, 1)));
        assert!(for_first.recv().is_err());
    }

    #[test]
    fn the_page_makes_one_drawing_at_a_time() {
        let drawings = Drawings::default();
        let (done, next) = mpsc::channel();
        std::thread::scope(|scope| {
            let turn = drawings.turn();
            scope.spawn(|| {
                let _turn = drawings.turn();
                done.send(()).unwrap();
            });
            assert!(next.recv_timeout(Duration::from_millis(30)).is_err());
            drop(turn);
            next.recv_timeout(Duration::from_secs(20)).unwrap();
        });
        // One that went wrong doesn't keep the others waiting for good.
        std::thread::scope(|scope| {
            let failed = scope.spawn(|| {
                let _turn = drawings.turn();
                panic!("on purpose, for this test");
            });
            assert!(failed.join().is_err());
        });
        drop(drawings.turn());
        assert_page_knows("DrawRequest", &Draw { request: 1, id: "" });
    }

    #[test]
    fn an_agent_reads_the_same_errors_as_the_user() {
        assert_eq!(
            Refusal::from(AppError::NotFound),
            Refusal::failed("This capture is no longer in the library")
        );
    }

    #[test]
    fn waits_for_the_page_to_load() {
        let drawings = Drawings::default();
        assert!(!drawings.wait_for_page(Duration::from_millis(20)));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(20));
                drawings.page_is_ready();
            });
            assert!(drawings.wait_for_page(Duration::from_secs(20)));
        });
        assert!(drawings.wait_for_page(Duration::ZERO));
    }

    #[test]
    fn nothing_is_given_away_until_the_user_allows_it() {
        let app = TestApp::new("access");
        assert_eq!(check_access(&app), Err(Refusal::off()));
        app.config.update(|c| c.settings.agent_access = true);
        assert_eq!(check_access(&app), Ok(()));
        // It counts at once, also when it is turned off again.
        app.config.update(|c| c.settings.agent_access = false);
        assert_eq!(check_access(&app), Err(Refusal::off()));
    }

    #[test]
    fn an_answer_stays_here_if_access_was_turned_off_meanwhile() {
        let app = TestApp::new("meanwhile");
        let allow = |on| app.config.update(|c| c.settings.agent_access = on);
        let answer = || Ok(picture("id", 7, &image(2, 1), true)?);
        let refused = while_allowed(&app, || panic!("nothing is looked up"));
        assert_eq!(refused, Err(Refusal::off()));

        allow(true);
        assert_eq!(while_allowed(&app, answer), answer());
        assert_eq!(
            while_allowed(&app, || Err(Refusal::canceled())),
            Err(Refusal::canceled())
        );
        let refused = while_allowed(&app, || {
            allow(false);
            answer()
        });
        assert_eq!(refused, Err(Refusal::off()));
    }

    #[test]
    fn the_open_capture_is_the_one_the_page_names() {
        let app = TestApp::new("open");
        let none = Refusal::failed("No capture is open in the editor.");
        assert_eq!(open(&app), Err(none));
        let id = "20261224-153012-481".to_owned();
        *app.open_capture.lock().unwrap() = Some(id.clone());
        assert_eq!(open(&app), Ok(id));
    }

    #[test]
    fn lists_what_there_is_and_titles_only_when_asked() {
        let app = TestApp::new("list");
        assert_eq!(
            newest(&app),
            Err(Refusal::failed("There are no captures yet."))
        );
        assert_eq!(list(&app, 5, true).unwrap(), []);

        let add = |title: &str, kind| {
            let (info, pixels) = capture::add(&app, image(2, 1), title, kind, false).unwrap();
            capture::store_quietly(&app, &info.id, &pixels).unwrap();
            // Ids are times in milliseconds. The next one is to be newer.
            std::thread::sleep(Duration::from_millis(3));
            info.id
        };
        let first = add("Inbox", Kind::Picture);
        let second = add("", Kind::Canvas);
        let recording = add("", Kind::Recording);
        app.library
            .write_edits(&first, r#"{"items":[{"type":"arrow"}]}"#)
            .unwrap();
        assert_eq!(newest(&app).unwrap(), second);

        let captures = list(&app, 5, false).unwrap();
        let shown: Vec<_> = captures
            .iter()
            .map(|c| (c.id.as_str(), c.edited, c.canvas, c.title.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                (second.as_str(), false, true, None),
                (first.as_str(), true, false, None)
            ]
        );
        let titles = list(&app, 5, true).unwrap();
        assert_eq!(titles[1].title.as_deref(), Some("Inbox"));
        // At least one, whatever was asked for.
        assert_eq!(list(&app, 0, false).unwrap().len(), 1);

        // The recording is the newest, but not a picture.
        let recording = app.library.info(&recording).unwrap();
        assert!(a_picture(recording).is_err());
        assert!(a_picture(app.library.info(&first).unwrap()).is_ok());
    }

    /// Sends `request` through a real pipe, answered by `answer`. Returns all that came back.
    fn ask_through_a_pipe(
        name: &str,
        request: &[u8],
        answer: impl FnOnce(Request) -> Result<Answer, Refusal> + Send,
    ) -> (io::Result<()>, Vec<u8>) {
        use std::io::Read;
        let folder = format!("test-server-{name}-{}", std::process::id());
        let name = pipe::name_for(std::path::Path::new(&folder));
        let mut listener = pipe::Listener::new(&name).unwrap();
        std::thread::scope(|scope| {
            let served = scope.spawn(move || {
                let client = listener.accept().unwrap();
                serve(&client, answer)
            });
            let mut pipe = pipe::connect(&name).unwrap();
            pipe.write_all(request).unwrap();
            let mut received = Vec::new();
            if request.ends_with(b"\n") {
                pipe.read_to_end(&mut received).unwrap();
            }
            drop(pipe);
            (served.join().unwrap(), received)
        })
    }

    #[test]
    fn every_request_gets_an_answer() {
        let mut request = Vec::new();
        send(&mut request, &Request::Latest { full: true }).unwrap();

        let (result, received) = ask_through_a_pipe("picture", &request, |request| {
            assert_eq!(request, Request::Latest { full: true });
            Ok(picture("id", 7, &image(2, 1), true)?)
        });
        result.unwrap();
        let mut rest = received.as_slice();
        let Reply::Picture(sent) = receive(&mut rest).unwrap() else {
            panic!("not a picture");
        };
        assert_eq!(sent.bytes, rest.len() as u64);
        assert_eq!(Pixels::from_png(rest).unwrap(), image(2, 1));

        let (result, received) =
            ask_through_a_pipe("refused", &request, |_| Err(Refusal::canceled()));
        result.unwrap();
        let mut rest = received.as_slice();
        assert_eq!(
            receive::<Reply>(&mut rest).unwrap(),
            Reply::Refused(Refusal::canceled())
        );
        assert!(rest.is_empty());
    }

    #[test]
    fn an_unknown_request_is_refused_and_a_lost_one_is_not_answered() {
        let never = |_| panic!("there is no request to answer");
        let (result, received) = ask_through_a_pipe("unknown", b"{\"command\":\"dance\"}\n", never);
        result.unwrap();
        let Reply::Refused(refusal) = receive(&mut received.as_slice()).unwrap() else {
            panic!("not refused");
        };
        assert_eq!(refusal.reason, super::super::Reason::Failed);
        assert!(refusal.message.contains("doesn't know this request"));

        let (result, received) = ask_through_a_pipe("lost", b"{\"comm", never);
        assert!(result.is_err() && received.is_empty());
    }

    #[test]
    fn the_page_has_to_be_there_and_draw_in_time() {
        let (now, long) = (Duration::ZERO, Duration::from_secs(20));
        let problem = |result: AppResult<Pixels>| result.unwrap_err().to_string();
        let drawings = Drawings::default();
        let shown = problem(drawings.draw(now, now, |_| panic!("nobody listens yet")));
        assert_eq!(shown, "The editor didn't start.");

        drawings.page_is_ready();
        let shown = problem(drawings.draw(now, now, |_| Ok(())));
        assert_eq!(shown, "The editor didn't draw the picture in time.");
        assert!(
            drawings.asked.lock().unwrap().waiting.is_empty(),
            "it is not waited for any more"
        );

        let drawn = drawings.draw(now, long, |request| {
            drawings.answer(request, Ok(image(3, 2)));
            Ok(())
        });
        assert_eq!(drawn.unwrap(), image(3, 2));
        let shown = problem(drawings.draw(now, long, |request| {
            drawings.answer(request, Err(AppError::Unavailable("No.".into())));
            Ok(())
        }));
        assert_eq!(shown, "No.");
        let shown = problem(drawings.draw(now, long, |_| Err(AppError::NotFound)));
        assert_eq!(shown, AppError::NotFound.to_string(), "it can't be asked");
        assert!(
            drawings.asked.lock().unwrap().waiting.is_empty(),
            "nor is anything left of it"
        );
    }
}
