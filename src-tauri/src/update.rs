//! Looks for a new version on GitHub, once a day, unless the user turned that off (`check_updates`).
//!
//! This is the only code in Snapter that uses the network. It asks for the latest release and says
//! nothing about the user, their captures or their computer. It doesn't download or install
//! anything: the user does, from the page that `DOWNLOAD_PAGE` opens in the browser.
//!
//! The page asks for the result at the start and every hour (`checkForUpdate` in `app.ts`). GitHub is
//! only asked when a day has passed since its last answer. Without one, the next hour tries again.

use std::sync::PoisonError;

use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::Url;

use crate::error::AppError::Unavailable;
use crate::error::AppResult;
use crate::platform::web;
use crate::AppState;

/// Describes the newest release that is published, as JSON. Drafts and prereleases don't count.
const LATEST_RELEASE: &str = "https://api.github.com/repos/tlephan/snapter/releases/latest";
/// The same release, for people. Never an address from GitHub's answer.
pub const DOWNLOAD_PAGE: &str = "https://github.com/tlephan/snapter/releases/latest";
/// In milliseconds.
const DAY: i64 = 24 * 60 * 60 * 1000;
/// The answer is a few kilobytes, most of them the notes of the release.
const MAX_ANSWER: usize = 1024 * 1024;

/// What GitHub said last (in `config.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LastCheck {
    /// When, in Unix milliseconds.
    pub at: i64,
    /// The newest version then. None if it has no installer for this system.
    pub version: Option<Version>,
}

/// A version that is newer than this one.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    version: Version,
    /// It was found just now. The user is told once, not after every start.
    is_new: bool,
}

/// Whether there is a version newer than `current`. Without the network, it is what was known before.
pub fn check(state: &AppState, current: &Version) -> Option<Update> {
    let now = chrono::Utc::now().timestamp_millis();
    check_with(state, current, now, || {
        let url = Url::parse(LATEST_RELEASE).map_err(|err| Unavailable(err.to_string()))?;
        web::get(&url, MAX_ANSWER)
    })
}

/// `ask` gets the status and the body of GitHub's answer.
fn check_with(
    state: &AppState,
    current: &Version,
    now: i64,
    ask: impl FnOnce() -> AppResult<(u16, Vec<u8>)>,
) -> Option<Update> {
    // One at a time: the second then knows what the first one found.
    let _checking = state
        .update_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let config = state.config.snapshot();
    if !config.settings.check_updates {
        return None;
    }
    let before = config.last_check;
    let mut version = before.version.clone();
    if is_due(before.at, now) {
        match ask() {
            Ok((status, body)) => {
                match read_answer(status, &body) {
                    Ok(found) => version = found,
                    Err(err) => log::warn!("can't read what GitHub says about versions: {err}"),
                }
                // Also if it can't be read: asking again soon would not change that.
                let last_check = LastCheck {
                    at: now,
                    version: version.clone(),
                };
                state.config.update(|c| c.last_check = last_check);
                if let Err(err) = state.config.save() {
                    log::warn!("could not save config: {err}");
                }
            }
            Err(err) => log::info!("could not look for a new version: {err}"),
        }
    }
    let is_new = version != before.version;
    version
        .filter(|version| version > current)
        .map(|version| Update { version, is_new })
}

/// Also when the last time is in the future, because the clock was wrong.
fn is_due(last: i64, now: i64) -> bool {
    !(0..DAY).contains(&now.saturating_sub(last))
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

/// The version of the release that GitHub describes. None if it has no installer for this system:
/// some are only for the other one.
fn read_answer(status: u16, body: &[u8]) -> AppResult<Option<Version>> {
    if status != 200 {
        return Err(Unavailable(format!("the status is {status}")));
    }
    let release: Release = serde_json::from_slice(body)?;
    let tag = &release.tag_name;
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|err| Unavailable(format!("the tag is not a version: {err}")))?;
    let is_for_us = |asset: &Asset| asset.name.ends_with(web::INSTALLER);
    Ok(release.assets.iter().any(is_for_us).then_some(version))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;
    use crate::config::ConfigStore;
    use crate::testing::{assert_page_knows, TestApp};

    const NOW: i64 = 1_800_000_000_000;
    const HOUR: i64 = DAY / 24;

    fn release(tag: &str, installers: &[&str]) -> Vec<u8> {
        let assets: Vec<_> = installers
            .iter()
            .map(|end| serde_json::json!({ "name": format!("snapter_1{end}"), "size": 1 }))
            .collect();
        serde_json::json!({ "tag_name": tag, "draft": false, "assets": assets })
            .to_string()
            .into_bytes()
    }

    /// An app of version 1.2.3, and how often it asked GitHub.
    struct Checked {
        app: TestApp,
        asked: Cell<usize>,
    }

    impl Checked {
        fn new(name: &str) -> Self {
            Self {
                app: TestApp::new(name),
                asked: Cell::new(0),
            }
        }

        /// The version it tells the user about, and whether that is news.
        fn at(&self, now: i64, answer: AppResult<(u16, Vec<u8>)>) -> Option<(String, bool)> {
            let update = check_with(&self.app, &Version::new(1, 2, 3), now, || {
                self.asked.set(self.asked.get() + 1);
                answer
            });
            update.map(|update| (update.version.to_string(), update.is_new))
        }
    }

    fn found(tag: &str) -> AppResult<(u16, Vec<u8>)> {
        Ok((200, release(tag, &[web::INSTALLER])))
    }

    fn offline() -> AppResult<(u16, Vec<u8>)> {
        Err(Unavailable("offline".into()))
    }

    #[test]
    fn github_is_asked_once_a_day() {
        let it = Checked::new("update-daily");
        let known = |is_new| Some(("1.10.0".to_owned(), is_new));
        assert_eq!(it.at(NOW, found("v1.10.0")), known(true));
        assert_eq!(it.at(NOW + HOUR, offline()), known(false), "still known");
        assert_eq!(it.at(NOW + DAY - 1, offline()), known(false));
        assert_eq!(it.asked.get(), 1);
        assert_eq!(it.at(NOW + DAY, found("v1.10.0")), known(false));
        assert_eq!(it.asked.get(), 2);
        let newer = it.at(NOW + 2 * DAY, found("v1.11.0"));
        assert_eq!(newer, Some(("1.11.0".to_owned(), true)));

        // The next start knows when that was, and what was found.
        let saved = ConfigStore::load(it.app.paths.config.clone()).snapshot();
        let expected = LastCheck {
            at: NOW + 2 * DAY,
            version: Some(Version::new(1, 11, 0)),
        };
        assert_eq!(saved.last_check, expected);
    }

    #[test]
    fn it_is_told_also_when_it_cannot_be_written_down() {
        let it = Checked::new("update-unsaved");
        // Nothing can take the place of a folder.
        std::fs::create_dir(&it.app.paths.config).unwrap();
        let known = |is_new| Some(("2.0.0".to_owned(), is_new));
        assert_eq!(it.at(NOW, found("v2.0.0")), known(true));
        assert_eq!(it.at(NOW + HOUR, offline()), known(false));
        assert_eq!(it.asked.get(), 1, "and GitHub isn't asked more often");
    }

    #[test]
    fn the_page_knows_what_an_update_is() {
        let update = Update {
            version: Version::new(1, 3, 0),
            is_new: true,
        };
        assert_page_knows("Update", &update);
        assert_eq!(serde_json::to_value(update).unwrap()["version"], "1.3.0");
    }

    #[test]
    fn without_an_answer_it_tries_again_soon() {
        let it = Checked::new("update-offline");
        assert_eq!(it.at(NOW, offline()), None);
        assert!(it.at(NOW + HOUR, found("v2.0.0")).is_some());
        assert_eq!(it.asked.get(), 2);
        // A day later it is offline again. What it found stays true.
        let known = Some(("2.0.0".to_owned(), false));
        assert_eq!(it.at(NOW + 2 * DAY, offline()), known);
        assert_eq!(it.at(NOW + 2 * DAY + HOUR, offline()), known);
        assert_eq!(it.asked.get(), 4);
    }

    #[test]
    fn an_answer_that_makes_no_sense_counts_for_the_day() {
        let it = Checked::new("update-nonsense");
        assert!(it.at(NOW, found("v2.0.0")).is_some());
        let known = Some(("2.0.0".to_owned(), false));
        // Too many requests from this address, for example.
        assert_eq!(it.at(NOW + DAY, Ok((403, b"{}".to_vec()))), known);
        assert_eq!(it.at(NOW + DAY + HOUR, offline()), known);
        assert_eq!(it.asked.get(), 2);
    }

    #[test]
    fn nothing_is_asked_when_the_user_turned_it_off() {
        let it = Checked::new("update-off");
        let turn = |on| it.app.config.update(|c| c.settings.check_updates = on);
        turn(false);
        assert_eq!(it.at(NOW, found("v2.0.0")), None);
        assert_eq!(it.asked.get(), 0);
        turn(true);
        assert!(it.at(NOW, found("v2.0.0")).is_some());
        turn(false);
        assert_eq!(it.at(NOW, offline()), None, "nor said");
    }

    #[test]
    fn only_a_newer_version_is_news() {
        let it = Checked::new("update-newer");
        for (day, tag) in ["v1.2.3", "v1.2.2", "v0.9.0", "v1.2.3-beta.1"]
            .iter()
            .enumerate()
        {
            assert_eq!(it.at(NOW + day as i64 * DAY, found(tag)), None, "{tag}");
        }
        assert_eq!(it.asked.get(), 4);
    }

    #[test]
    fn a_wrong_clock_does_not_stop_it() {
        assert!(is_due(0, NOW));
        assert!(!is_due(NOW, NOW));
        assert!(!is_due(NOW, NOW + DAY - 1));
        assert!(is_due(NOW, NOW + DAY));
        assert!(is_due(NOW + 1, NOW), "it was checked in the future");
        assert!(is_due(i64::MIN, NOW) && is_due(i64::MAX, NOW));
    }

    #[test]
    fn a_release_counts_if_this_system_can_install_it() {
        let read = |body: &[u8]| read_answer(200, body);
        let version = Some(Version::new(1, 3, 0));
        let ours = release("v1.3.0", &[".other", web::INSTALLER]);
        assert_eq!(read(&ours).unwrap(), version);
        assert_eq!(
            read(&release("1.3.0", &[web::INSTALLER])).unwrap(),
            version,
            "a tag without the v"
        );
        for installers in [&[] as &[&str], &["_other.dmg", ".exe.txt"]] {
            assert_eq!(read(&release("v1.3.0", installers)).unwrap(), None);
        }
        for tag in ["", "v", "latest", "v1.3", "v1.3.0 <b>", "vv1.3.0"] {
            assert!(read(&release(tag, &[web::INSTALLER])).is_err(), "{tag}");
        }
        assert!(read(b"<html>").is_err());
        assert!(read(b"{}").is_err());
        assert!(read_answer(404, &ours).is_err());
    }

    /// Answers one request with `answer`. Returns its address, and what it was asked.
    fn server(answer: Vec<u8>) -> (Url, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a/latest", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let lines = lines.map_while(Result::ok).take_while(|l| !l.is_empty());
            let lines = lines.collect();
            // It hangs up early when the answer is too long.
            let _ = stream.write_all(&answer);
            lines
        });
        (Url::parse(&url).unwrap(), asked)
    }

    fn http(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nSet-Cookie: a=b\r\nConnection: close\r\n\r\n",
            body.len()
        );
        [head.as_bytes(), body].concat()
    }

    #[test]
    fn a_server_learns_only_the_name_of_the_app() {
        // More than is read at once.
        let body: Vec<u8> = (0..100_000u32).map(|i| i as u8).collect();
        let (url, asked) = server(http("200 OK", &body));
        let (status, got) = web::get(&url, MAX_ANSWER).unwrap();
        assert_eq!(status, 200);
        assert!(got == body);
        let asked = asked.join().unwrap();
        assert_eq!(asked[0], "GET /a/latest HTTP/1.1");
        assert!(asked.contains(&"User-Agent: Snapter".to_owned()));
        for line in &asked[1..] {
            let name = line.split(':').next().unwrap().to_ascii_lowercase();
            let known = [
                "user-agent",
                "host",
                "connection",
                "accept",
                "accept-encoding",
            ];
            // macOS would send the user's languages.
            let is_english = line.eq_ignore_ascii_case("accept-language: en");
            assert!(known.contains(&name.as_str()) || is_english, "{line}");
        }
    }

    #[test]
    fn a_server_can_fail_in_many_ways() {
        let (url, _) = server(http("403 Forbidden", b"{}"));
        assert_eq!(web::get(&url, 100).unwrap(), (403, b"{}".to_vec()));
        let (url, _) = server(http("200 OK", &[0; 101]));
        assert!(web::get(&url, 100).is_err(), "more than wanted");
        let (url, _) = server(b"not a web server\r\n\r\n".to_vec());
        assert!(web::get(&url, 100).is_err());
        // Nobody is there.
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr();
        let url = Url::parse(&format!("http://{}/", gone.unwrap())).unwrap();
        assert!(web::get(&url, 100).is_err());
    }

    /// Run this by hand after a change here: `cargo test -- --ignored github`.
    #[test]
    #[ignore = "needs the network"]
    fn github_describes_the_latest_release() {
        let (status, body) = web::get(&Url::parse(LATEST_RELEASE).unwrap(), MAX_ANSWER).unwrap();
        let release: Release = serde_json::from_slice(&body).unwrap();
        println!("{status}: {}", release.tag_name);
        read_answer(status, &body).unwrap();
    }
}
