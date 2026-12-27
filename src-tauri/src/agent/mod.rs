//! Lets AI agents and scripts get captures, through the program `snapter-cli`.
//!
//! ```text
//! agent ── runs ──► snapter-cli (`program`) ── pipe ──► the app (`server`)
//!                                                           │ agent:draw
//!                                                           ▼
//!                                                  the page draws the picture
//! ```
//!
//! - Off until the user turns it on (Settings → AI agents). The app checks that for every request.
//! - An agent gets the finished picture only, as Copy and Save make it: what is blurred or cropped
//!   away in the editor stays hidden. That is why the page draws it, and why there is no request
//!   for the picture as it was captured.
//! - The app never gets a file path. `snapter-cli` writes the file, with the rights of who runs it.
//!
//! The pipe is a named pipe on Windows and a socket on macOS. That, the PATH and how the app is
//! started are in `platform/…/agent/`. On the pipe, a request is one line of JSON and so is its
//! reply. After a [`Reply::Picture`] come the bytes of the PNG.

pub mod program;
pub mod server;

use std::io::{self, BufRead, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Longest side of a picture, unless the full size is asked for. AI models make larger ones
/// smaller themselves; a Full HD screen stays as it is.
pub const FIT: u32 = 2000;
/// Most captures in one list.
pub const MAX_LIST: usize = 100;
/// More than a list with the longest titles needs.
const MAX_LINE: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "camelCase")]
pub enum Request {
    /// The newest capture.
    Latest { full: bool },
    /// The capture that is open in the editor.
    Open { full: bool },
    /// The capture with this id.
    Get { id: String, full: bool },
    /// The newest captures, newest first.
    List { limit: usize, titles: bool },
    /// Asks the user to pick something on the screen.
    Pick { full: bool },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "camelCase")]
pub enum Reply {
    Picture(Picture),
    List { captures: Vec<Listed> },
    Refused(Refusal),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    pub id: String,
    /// Unix milliseconds.
    pub created: i64,
    /// Size of the PNG.
    pub width: u32,
    pub height: u32,
    /// Size before it was made to fit.
    pub full_width: u32,
    pub full_height: u32,
    /// Length of the PNG that follows.
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    /// Unix milliseconds.
    pub created: i64,
    /// Size as it was captured.
    pub width: u32,
    pub height: u32,
    /// Something is drawn on it, or it is cropped.
    pub edited: bool,
    pub canvas: bool,
    /// Only when asked for: titles say what the user has open.
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub reason: Reason,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// The user didn't allow agents.
    Off,
    /// The user was asked to pick something, and didn't want to.
    Canceled,
    Failed,
}

impl Refusal {
    pub fn off() -> Self {
        Self {
            reason: Reason::Off,
            message: "Access for AI agents is off. Only the user can turn it on, in Snapter: \
                      Settings > AI agents."
                .into(),
        }
    }

    pub fn canceled() -> Self {
        Self {
            reason: Reason::Canceled,
            message: "The user canceled.".into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            reason: Reason::Failed,
            message: message.into(),
        }
    }
}

/// Names a data folder in the name of its pipe, where a whole path would be too long.
pub fn fingerprint(folder: &str) -> String {
    // FNV-1a: short, and the same in every build, which the standard library's hash isn't.
    let hash = folder
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{hash:016x}")
}

/// Writes a message as one line.
pub fn send(to: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    // JSON has no line breaks of its own: in texts they are escaped.
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)
}

/// Reads a message. The error is `InvalidData` if it isn't one this version knows.
pub fn receive<T: DeserializeOwned>(from: &mut impl BufRead) -> io::Result<T> {
    let mut line = Vec::new();
    from.take(MAX_LINE).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(if line.len() as u64 == MAX_LINE {
            io::ErrorKind::InvalidData.into()
        } else {
            io::ErrorKind::UnexpectedEof.into()
        });
    }
    serde_json::from_slice(&line).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::agent::pipe;
    use std::path::Path;

    fn scratch_name(name: &str) -> String {
        pipe::name_for(Path::new(&format!("test-{name}-{}", std::process::id())))
    }

    #[test]
    fn only_a_running_app_can_be_reached() {
        let err = pipe::connect(&scratch_name("nobody")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        // Nor one that has ended.
        let name = scratch_name("ended");
        drop(pipe::Listener::new(&name).unwrap());
        let err = pipe::connect(&name).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn clients_get_their_own_answers() {
        let name = scratch_name("echo");
        let mut listener = pipe::Listener::new(&name).unwrap();
        assert!(pipe::Listener::new(&name).is_err(), "the name is taken");
        let server = std::thread::spawn(move || {
            for _ in 0..8 {
                let client = listener.accept().unwrap();
                std::thread::spawn(move || {
                    let word: String = receive(&mut io::BufReader::new(&client)).unwrap();
                    // More than the pipe's buffer holds.
                    (&client)
                        .write_all(&word.repeat(100_000).into_bytes())
                        .unwrap();
                    pipe::wait_until_read(&client).unwrap();
                });
            }
        });
        let clients: Vec<_> = (0..8)
            .map(|i| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let mut pipe = pipe::connect(&name).unwrap();
                    send(&mut pipe, &i.to_string()).unwrap();
                    let mut answer = String::new();
                    pipe.read_to_string(&mut answer).unwrap();
                    assert_eq!(answer, i.to_string().repeat(100_000));
                })
            })
            .collect();
        for client in clients {
            client.join().unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn messages_arrive_as_they_were_sent() {
        let request = Request::Get {
            id: "20261224-153012-481".into(),
            full: true,
        };
        let reply = Reply::List {
            captures: vec![Listed {
                id: "20261224-153012-481".into(),
                created: 1,
                width: 2,
                height: 3,
                edited: true,
                canvas: false,
                title: Some("two\nlines".into()),
            }],
        };
        let mut wire = Vec::new();
        send(&mut wire, &request).unwrap();
        send(&mut wire, &reply).unwrap();
        wire.extend_from_slice(b"PNG");

        let mut from = wire.as_slice();
        assert_eq!(receive::<Request>(&mut from).unwrap(), request);
        assert_eq!(receive::<Reply>(&mut from).unwrap(), reply);
        assert_eq!(from, b"PNG", "the picture after it is left alone");
    }

    #[test]
    fn tells_other_versions_from_lost_connections() {
        let kind = |wire: &[u8]| receive::<Request>(&mut &*wire).unwrap_err().kind();
        assert_eq!(
            kind(b"{\"command\":\"dance\"}\n"),
            io::ErrorKind::InvalidData
        );
        assert_eq!(kind(b"GET / HTTP/1.1\r\n"), io::ErrorKind::InvalidData);
        assert_eq!(kind(b""), io::ErrorKind::UnexpectedEof);
        assert_eq!(kind(b"{\"command\":"), io::ErrorKind::UnexpectedEof);
        let endless = vec![b' '; MAX_LINE as usize + 10];
        assert_eq!(kind(&endless), io::ErrorKind::InvalidData);
    }
}
