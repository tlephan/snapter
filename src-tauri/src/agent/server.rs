//! The app's side: answers the requests that come in through the pipe.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::{pipe, receive, send, user_path, Listed, Picture, Refusal, Reply, Request};
use super::{FIT, MAX_LIST};
use crate::capture;
use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;
use crate::AppState;

/// Asks the page for a finished picture. It answers with the command `drawn` or `not_drawn`.
const EVENT_DRAW: &str = "agent:draw";
/// How long the page may take to load, when the app was only just started for this.
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);
const DRAW_TIMEOUT: Duration = Duration::from_secs(30);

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
            loop {
                match listener.accept() {
                    Ok(client) => {
                        let app = app.clone();
                        // A thread of its own: it may have to wait for the user to pick something.
                        std::thread::spawn(move || {
                            if let Err(err) = serve(&app, &client) {
                                log::warn!("a request of snapter-cli got no answer: {err}");
                            }
                        });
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

fn serve(app: &AppHandle, client: &File) -> io::Result<()> {
    let (reply, png) = match receive::<Request>(&mut BufReader::new(client)) {
        Ok(request) => match answer(app, request) {
            Ok(answer) => answer,
            Err(refusal) => (Reply::Refused(refusal), Vec::new()),
        },
        Err(err) if err.kind() == io::ErrorKind::InvalidData => (
            Reply::Refused(Refusal::failed(
                "Snapter doesn't know this request. If it was just updated, quit it from its \
                 tray icon and try again.",
            )),
            Vec::new(),
        ),
        Err(err) => return Err(err),
    };
    let mut to = client;
    send(&mut to, &reply)?;
    to.write_all(&png)?;
    // Until it is read. What is still in the pipe when it closes may get lost.
    client.sync_all()
}

type Answer = (Reply, Vec<u8>);

impl From<AppError> for Refusal {
    fn from(err: AppError) -> Self {
        Self::failed(err.to_string())
    }
}

fn answer(app: &AppHandle, request: Request) -> Result<Answer, Refusal> {
    let state = app.state::<AppState>();
    if !state.config.snapshot().settings.agent_access {
        return Err(Refusal::off());
    }
    match request {
        Request::Latest { full } => {
            let newest = state.library.list(None, 1)?.pop();
            let newest = newest.ok_or_else(|| Refusal::failed("There are no captures yet."))?;
            Ok(finished(app, &newest.id, full)?)
        }
        Request::Get { id, full } => Ok(finished(app, &id, full)?),
        Request::List { limit, titles } => {
            let captures = state.library.list(None, limit.clamp(1, MAX_LIST))?;
            let captures = captures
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
                .collect();
            Ok((Reply::List { captures }, Vec::new()))
        }
        Request::Pick { full } => match capture::pick_for_agent(app)? {
            // It was only just taken: nothing is drawn on it yet.
            Some((info, pixels)) => Ok(picture(&info.id, info.created, &pixels, full)?),
            None => Err(Refusal::canceled()),
        },
    }
}

/// A capture with everything the user drew on it.
fn finished(app: &AppHandle, id: &str, full: bool) -> AppResult<Answer> {
    let state = app.state::<AppState>();
    let info = state.library.info(id)?;
    let _turn = state.drawings.turn();
    let image = draw(app, id)?;
    log::info!("the capture {id} goes to snapter-cli");
    picture(id, info.created, &image, full)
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
    if !state.drawings.wait_for_page(PAGE_TIMEOUT) {
        return Err(AppError::Unavailable("The editor didn't start.".into()));
    }
    let (request, drawn) = state.drawings.ask();
    app.emit(EVENT_DRAW, Draw { request, id })?;
    let result = drawn.recv_timeout(DRAW_TIMEOUT);
    state.drawings.forget(request);
    result.unwrap_or_else(|_| {
        Err(AppError::Unavailable(
            "The editor didn't draw the picture in time.".into(),
        ))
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

    fn image(width: u32, height: u32) -> Pixels {
        Pixels::new(width, height, vec![200; (width * height * 4) as usize]).unwrap()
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
}
