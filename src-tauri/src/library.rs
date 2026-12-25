//! The captures on disk: one folder each, named after the time it was taken.
//!
//! ```text
//! .snapter/library/
//! └── 20261224-153012-481/
//!     ├── image.png   the capture as it was taken; never changed
//!     ├── info.json   its size, time and the title of the window, and whether the user keeps it
//!     ├── edits.json  what was drawn on it and how it is cropped (written by the UI)
//!     ├── picture-1.png and so on: pictures put on a canvas; never changed either
//!     ├── Recording 20261224-153012-481.mp4   if it is a recording; never changed either
//!     └── thumb.png   a small preview, with the edits
//! ```
//!
//! Keeping the edits apart from the image means every arrow and text can still be changed, and
//! a crop undone, months later.
//!
//! A blank canvas is a capture like any other, with a white image. A recording is one too: its
//! image is the first picture of the video, and its edits say what is cut out.

use std::fs;
use std::io;
use std::path::PathBuf;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::paths::write_atomic;
use crate::pixels::Pixels;
use crate::platform::recycle::recycle;

const IMAGE: &str = "image.png";
const INFO: &str = "info.json";
const EDITS: &str = "edits.json";
const THUMB: &str = "thumb.png";
const ID_FORMAT: &str = "%Y%m%d-%H%M%S-%3f";
/// Size of the previews, in pixels. Shown at up to half of this, so they are sharp at 200%.
pub const THUMB_WIDTH: u32 = 360;
pub const THUMB_HEIGHT: u32 = 240;
/// More than any drawing by hand. Stops a runaway script from filling the disk.
const MAX_EDITS: usize = 32 * 1024 * 1024;
const MAX_TITLE: usize = 200;
const MAX_PICTURES: u32 = 999;
/// Captures older than this are deleted by themselves, unless the user keeps them
/// (`CaptureInfo::keep`) or turned that off (`Settings::auto_delete`). The Settings dialog and the README name it, too.
pub const MAX_AGE_DAYS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub id: String,
    /// Unix milliseconds.
    pub created: i64,
    pub width: u32,
    pub height: u32,
    /// The captured window's title, or empty.
    #[serde(default)]
    pub title: String,
    /// It started as a blank canvas: pasted pictures go onto it.
    #[serde(default)]
    pub canvas: bool,
    /// How long the video is, in milliseconds, if this is a recording.
    #[serde(default)]
    pub duration: Option<u64>,
    /// It isn't deleted by itself, however old it gets.
    #[serde(default)]
    pub keep: bool,
}

/// What a new folder in the library is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Canvas,
    Recording,
}

#[derive(Debug, Clone)]
pub struct Library {
    dir: PathBuf,
}

impl Library {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Makes the folder of a new capture. Its image is written later (`write_image`); until
    /// then it isn't listed.
    pub fn create(
        &self,
        now: DateTime<Local>,
        width: u32,
        height: u32,
        title: &str,
        kind: Kind,
    ) -> AppResult<CaptureInfo> {
        let base = now.format(ID_FORMAT).to_string();
        let mut id = base.clone();
        let mut attempt = 1;
        loop {
            match fs::create_dir(self.dir.join(&id)) {
                Ok(()) => break,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempt < 100 => {
                    attempt += 1;
                    id = format!("{base}-{attempt}");
                }
                Err(err) => return Err(err.into()),
            }
        }
        let info = CaptureInfo {
            created: now.timestamp_millis(),
            width,
            height,
            title: title.trim().chars().take(MAX_TITLE).collect(),
            canvas: kind == Kind::Canvas,
            // Not known yet (`finish_recording`).
            duration: (kind == Kind::Recording).then_some(0),
            keep: false,
            id,
        };
        self.write_info(&info)?;
        Ok(info)
    }

    fn write_info(&self, info: &CaptureInfo) -> AppResult<()> {
        let json = serde_json::to_vec_pretty(info)?;
        Ok(write_atomic(&self.folder(&info.id)?.join(INFO), &json)?)
    }

    /// The video of a recording. Its name says when it was made: this is the file that the user
    /// pastes elsewhere.
    pub fn recording(&self, id: &str) -> AppResult<PathBuf> {
        Ok(self.folder(id)?.join(format!("Recording {id}.mp4")))
    }

    /// The video without what is cut out, made again whenever it is needed.
    pub fn cut_recording(&self, id: &str) -> AppResult<PathBuf> {
        Ok(self.folder(id)?.join(format!("Recording {id} (cut).mp4")))
    }

    /// Lists a recording from now on. Its video is complete, and begins with the picture `first`.
    pub fn finish_recording(&self, info: &CaptureInfo, first: &Pixels) -> AppResult<()> {
        self.write_info(info)?;
        self.write_thumb(&info.id, first)?;
        // The last one: with it, the recording is listed.
        self.write_image(&info.id, &first.to_png()?)
    }

    /// Removes the folder of a recording that came to nothing. One that is listed stays.
    pub fn drop_unfinished(&self, id: &str) {
        let Ok(folder) = self.folder(id) else {
            return;
        };
        if folder.join(IMAGE).exists() {
            return;
        }
        if let Err(err) = fs::remove_dir_all(&folder) {
            log::warn!("could not remove an unfinished recording: {err}");
        }
    }

    pub fn info(&self, id: &str) -> AppResult<CaptureInfo> {
        Ok(serde_json::from_slice(&self.read(id, INFO)?)?)
    }

    /// Keeps a capture however old it gets, or no longer.
    pub fn set_keep(&self, id: &str, keep: bool) -> AppResult<()> {
        self.write_info(&CaptureInfo {
            id: id.to_owned(),
            keep,
            ..self.info(id)?
        })
    }

    pub fn write_image(&self, id: &str, png: &[u8]) -> AppResult<()> {
        Ok(write_atomic(&self.folder(id)?.join(IMAGE), png)?)
    }

    pub fn read_image(&self, id: &str) -> AppResult<Pixels> {
        Pixels::from_png(&self.read(id, IMAGE)?)
    }

    /// Keeps a picture that is put on a canvas. Returns the name of its file.
    pub fn add_picture(&self, id: &str, png: &[u8]) -> AppResult<String> {
        let folder = self.folder(id)?;
        for number in 1..=MAX_PICTURES {
            let name = format!("picture-{number}.png");
            let path = folder.join(&name);
            // This takes the name, so two pictures at the same time get one each.
            match fs::File::create_new(&path) {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err.into()),
            }
            if let Err(err) = write_atomic(&path, png) {
                let _ = fs::remove_file(&path);
                return Err(err.into());
            }
            return Ok(name);
        }
        Err(AppError::Unavailable(
            "There are too many pictures on this canvas.".into(),
        ))
    }

    /// The file of a picture on a canvas, as PNG.
    pub fn read_picture(&self, id: &str, name: &str) -> AppResult<Vec<u8>> {
        // The name comes from the page, like the id.
        if !is_picture(name) {
            return Err(AppError::NotFound);
        }
        self.read(id, name)
    }

    pub fn write_thumb(&self, id: &str, image: &Pixels) -> AppResult<()> {
        let png = image.thumbnail(THUMB_WIDTH, THUMB_HEIGHT).to_png()?;
        Ok(write_atomic(&self.folder(id)?.join(THUMB), &png)?)
    }

    pub fn read_thumb(&self, id: &str) -> AppResult<Vec<u8>> {
        self.read(id, THUMB)
    }

    pub fn write_edits(&self, id: &str, json: &str) -> AppResult<()> {
        if json.len() > MAX_EDITS {
            return Err(AppError::Unavailable(
                "There is too much drawn on it.".into(),
            ));
        }
        // Only ever JSON on disk, whatever the page sends.
        serde_json::from_str::<serde::de::IgnoredAny>(json)?;
        Ok(write_atomic(
            &self.folder(id)?.join(EDITS),
            json.as_bytes(),
        )?)
    }

    /// The edits as JSON, if there are any.
    pub fn read_edits(&self, id: &str) -> AppResult<Option<String>> {
        match fs::read_to_string(self.folder(id)?.join(EDITS)) {
            Ok(json) => Ok(Some(json)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Whether something is drawn on a capture, or it is cropped. The only thing Rust reads from
    /// the edits; if it can't, there are none.
    pub fn is_edited(&self, id: &str) -> bool {
        #[derive(Deserialize)]
        struct Edits {
            crop: Option<serde::de::IgnoredAny>,
            #[serde(default)]
            items: Vec<serde::de::IgnoredAny>,
        }
        self.read_edits(id)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<Edits>(&json).ok())
            .is_some_and(|edits| edits.crop.is_some() || !edits.items.is_empty())
    }

    /// Up to `limit` captures from before `before` (or the newest ones), newest first.
    pub fn list(&self, before: Option<&str>, limit: usize) -> AppResult<Vec<CaptureInfo>> {
        self.list_if(before, limit, |_| true)
    }

    /// The same without recordings.
    pub fn list_pictures(&self, limit: usize) -> AppResult<Vec<CaptureInfo>> {
        self.list_if(None, limit, |info| info.duration.is_none())
    }

    /// The ids of the captures taken before `time`, oldest first, without those the user keeps.
    /// Folders that aren't listed as captures are left out here as well.
    pub fn taken_before(&self, time: DateTime<Local>) -> AppResult<Vec<String>> {
        // Ids sort by time.
        let first_kept = time.format(ID_FORMAT).to_string();
        let captures = self.list(Some(&first_kept), usize::MAX)?;
        let old = captures.into_iter().rev().filter(|info| !info.keep);
        Ok(old.map(|info| info.id).collect())
    }

    fn list_if(
        &self,
        before: Option<&str>,
        limit: usize,
        is_wanted: impl Fn(&CaptureInfo) -> bool,
    ) -> AppResult<Vec<CaptureInfo>> {
        let mut ids: Vec<String> = fs::read_dir(&self.dir)?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| is_id(name) && before.is_none_or(|b| name.as_str() < b))
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        // Folders without a readable info.json or an image (the app stopped in the middle of a
        // capture) are passed over.
        let captures = ids.into_iter().filter_map(|id| {
            let folder = self.dir.join(&id);
            if !folder.join(IMAGE).is_file() {
                return None;
            }
            let json = fs::read(folder.join(INFO)).ok()?;
            let info = serde_json::from_slice::<CaptureInfo>(&json).ok()?;
            Some(CaptureInfo { id, ..info })
        });
        Ok(captures.filter(is_wanted).take(limit).collect())
    }

    /// Moves a capture to the Recycle Bin (the Trash on a Mac). It stays if the system would delete it
    /// for good.
    pub fn delete(&self, id: &str) -> AppResult<()> {
        recycle(&self.folder(id)?)
    }

    fn read(&self, id: &str, file: &str) -> AppResult<Vec<u8>> {
        fs::read(self.folder(id)?.join(file)).map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => AppError::NotFound,
            _ => err.into(),
        })
    }

    /// The folder of a capture that exists. Ids come from the page, so anything that isn't
    /// exactly an id is refused: it can't name a path outside the library.
    fn folder(&self, id: &str) -> AppResult<PathBuf> {
        let folder = self.dir.join(id);
        if !is_id(id) || !folder.is_dir() {
            return Err(AppError::NotFound);
        }
        Ok(folder)
    }
}

/// `20261224-153012-481`, or with `-2` and so on after it.
pub fn is_id(text: &str) -> bool {
    let mut parts = text.split('-');
    let digits = |part: Option<&str>, length: std::ops::RangeInclusive<usize>| {
        part.is_some_and(|p| length.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    };
    digits(parts.next(), 8..=8)
        && digits(parts.next(), 6..=6)
        && digits(parts.next(), 3..=3)
        && match parts.next() {
            None => true,
            more => digits(more, 1..=3) && parts.next().is_none(),
        }
}

/// `picture-1.png`, with up to three digits.
fn is_picture(name: &str) -> bool {
    name.strip_prefix("picture-")
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|n| (1..=3).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    struct Scratch(Library);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("snapter-lib-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(Library::new(dir))
        }

        /// A capture taken at this second, with its image.
        fn add(&self, second: u32) -> CaptureInfo {
            let at = Local
                .with_ymd_and_hms(2026, 12, 24, 15, 30, second)
                .unwrap();
            let info = self
                .0
                .create(at, 2, 1, " A window ", Kind::Picture)
                .unwrap();
            self.0
                .write_image(&info.id, &image().to_png().unwrap())
                .unwrap();
            info
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.dir);
        }
    }

    fn image() -> Pixels {
        Pixels::new(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap()
    }

    #[test]
    fn a_capture_comes_back_as_it_was() {
        let lib = Scratch::new("roundtrip");
        let info = lib.add(1);
        assert_eq!(info.id, "20261224-153001-000");
        assert_eq!(info.title, "A window");
        assert_eq!(lib.0.read_image(&info.id).unwrap(), image());
        assert_eq!(lib.0.info(&info.id).unwrap(), info);
        assert_eq!(lib.0.list(None, 10).unwrap(), std::slice::from_ref(&info));

        assert_eq!(lib.0.read_edits(&info.id).unwrap(), None);
        lib.0.write_edits(&info.id, r#"{"items":[]}"#).unwrap();
        assert_eq!(
            lib.0.read_edits(&info.id).unwrap().as_deref(),
            Some(r#"{"items":[]}"#)
        );
        assert!(lib.0.write_edits(&info.id, "not json").is_err());

        assert!(lib.0.read_thumb(&info.id).is_err());
        lib.0.write_thumb(&info.id, &image()).unwrap();
        let thumb = Pixels::from_png(&lib.0.read_thumb(&info.id).unwrap()).unwrap();
        assert_eq!(thumb, image());
    }

    #[test]
    fn knows_which_captures_are_edited() {
        let lib = Scratch::new("edited");
        let id = lib.add(1).id;
        assert!(!lib.0.is_edited(&id) && !lib.0.is_edited(".."));
        for (json, edited) in [
            (
                r#"{"version":1,"crop":null,"items":[{"type":"arrow"}]}"#,
                true,
            ),
            (
                r#"{"version":1,"crop":{"x":1,"y":1,"w":1,"h":1},"items":[]}"#,
                true,
            ),
            // Everything was undone.
            (r#"{"version":1,"crop":null,"items":[]}"#, false),
            ("[]", false),
        ] {
            lib.0.write_edits(&id, json).unwrap();
            assert_eq!(lib.0.is_edited(&id), edited, "{json}");
        }
    }

    #[test]
    fn a_canvas_keeps_the_pictures_put_on_it() {
        let lib = Scratch::new("pictures");
        let at = Local.with_ymd_and_hms(2026, 12, 24, 15, 30, 9).unwrap();
        let canvas = lib.0.create(at, 2, 1, "", Kind::Canvas).unwrap();
        assert!(lib.0.info(&canvas.id).unwrap().canvas);
        let png = image().to_png().unwrap();
        for name in ["picture-1.png", "picture-2.png"] {
            assert_eq!(lib.0.add_picture(&canvas.id, &png).unwrap(), name);
            assert_eq!(lib.0.read_picture(&canvas.id, name).unwrap(), png);
        }
        for bad in [
            "picture-3.png",
            "picture-.png",
            "picture-1234.png",
            "image.png",
            "../picture-1.png",
            "picture-1.png/../info.json",
            "picture-+1.png",
        ] {
            let result = lib.0.read_picture(&canvas.id, bad);
            assert!(matches!(result, Err(AppError::NotFound)), "{bad}");
        }
        assert!(lib.0.add_picture("..", &png).is_err());

        // info.json from before there were canvases.
        let old = r#"{"id":"","created":0,"width":2,"height":1}"#;
        let old = serde_json::from_str::<CaptureInfo>(old).unwrap();
        assert!(!old.canvas && old.duration.is_none() && !old.keep);
    }

    #[test]
    fn a_recording_is_listed_once_it_is_complete() {
        let lib = Scratch::new("recording");
        let picture = lib.add(1);
        let at = Local.with_ymd_and_hms(2026, 12, 24, 15, 30, 9).unwrap();
        let new = || lib.0.create(at, 2, 1, "", Kind::Recording).unwrap();
        let info = new();
        let video = lib.0.recording(&info.id).unwrap();
        assert_eq!(
            video.file_name().unwrap(),
            "Recording 20261224-153009-000.mp4"
        );
        assert_ne!(video, lib.0.cut_recording(&info.id).unwrap());
        assert!(lib.0.recording("..").is_err() && lib.0.cut_recording("..").is_err());
        fs::write(&video, b"video").unwrap();
        assert_eq!(lib.0.list(None, 9).unwrap(), std::slice::from_ref(&picture));

        let info = CaptureInfo {
            duration: Some(4200),
            ..info
        };
        lib.0.finish_recording(&info, &image()).unwrap();
        assert_eq!(
            lib.0.list(None, 9).unwrap(),
            [info.clone(), picture.clone()]
        );
        assert_eq!(lib.0.list_pictures(9).unwrap(), [picture]);
        assert!(lib.0.read_thumb(&info.id).is_ok());

        // What came to nothing goes, and what is complete never does.
        let unfinished = new();
        fs::write(lib.0.recording(&unfinished.id).unwrap(), b"half").unwrap();
        for id in [&unfinished.id, &info.id, ".."] {
            lib.0.drop_unfinished(id);
        }
        assert!(lib.0.recording(&unfinished.id).is_err());
        assert_eq!(fs::read(&video).unwrap(), b"video");
    }

    #[test]
    fn lists_newest_first_in_pages() {
        let lib = Scratch::new("list");
        let first = lib.add(1);
        let second = lib.add(2);
        let same_moment = lib.add(2);
        assert_eq!(same_moment.id, "20261224-153002-000-2");
        // Not finished, and not a capture.
        let at = Local.with_ymd_and_hms(2026, 12, 24, 15, 30, 3).unwrap();
        lib.0.create(at, 2, 1, "", Kind::Picture).unwrap();
        fs::create_dir(lib.0.dir.join("holiday photos")).unwrap();

        let newest = lib.0.list(None, 2).unwrap();
        assert_eq!(newest, [same_moment, second.clone()]);
        assert_eq!(lib.0.list(Some(&second.id), 2).unwrap(), [first]);
    }

    #[test]
    fn finds_what_was_taken_before_a_time() {
        let lib = Scratch::new("old");
        let at = |second| {
            Local
                .with_ymd_and_hms(2026, 12, 24, 15, 30, second)
                .unwrap()
        };
        let ids: Vec<String> = (1..=4).map(|second| lib.add(second).id).collect();
        // Neither a capture that isn't finished, nor a folder of the user.
        lib.0.create(at(0), 2, 1, "", Kind::Recording).unwrap();
        fs::create_dir(lib.0.dir.join("20200101 holiday")).unwrap();

        assert!(lib.0.taken_before(at(1)).unwrap().is_empty());
        assert_eq!(lib.0.taken_before(at(3)).unwrap(), ids[..2], "oldest first");
        let later = at(4) + chrono::TimeDelta::milliseconds(1);
        assert_eq!(lib.0.taken_before(later).unwrap(), ids);
        lib.0.set_keep(&ids[1], true).unwrap();
        let old = [0, 2, 3].map(|i| ids[i].clone());
        assert_eq!(lib.0.taken_before(later).unwrap(), old, "one is kept");
    }

    #[test]
    fn a_capture_is_kept_until_the_user_lets_it_go() {
        let lib = Scratch::new("keep");
        let info = lib.add(1);
        assert!(!info.keep);
        for keep in [true, true, false] {
            lib.0.set_keep(&info.id, keep).unwrap();
            let expected = CaptureInfo {
                keep,
                ..info.clone()
            };
            assert_eq!(lib.0.list(None, 9).unwrap(), [expected], "nothing else");
        }
        for id in ["..", "20261224-153009-000"] {
            assert!(matches!(lib.0.set_keep(id, true), Err(AppError::NotFound)));
        }
    }

    #[test]
    fn only_ids_name_a_capture() {
        for good in ["20261224-153001-000", "20261224-153001-000-2"] {
            assert!(is_id(good), "{good}");
        }
        for bad in [
            "",
            "..",
            "20261224-153001-000/..",
            "20261224-153001-000\\..\\..",
            "20261224-153001",
            "20261224-153001-000-",
            "20261224-153001-000-2-3",
            "2026122a-153001-000",
            "C:\\Windows",
        ] {
            assert!(!is_id(bad), "{bad}");
        }
        let lib = Scratch::new("ids");
        for id in ["..", "20261224-153001-000"] {
            assert!(matches!(lib.0.read_image(id), Err(AppError::NotFound)));
            assert!(matches!(lib.0.delete(id), Err(AppError::NotFound)));
            assert!(matches!(
                lib.0.write_edits(id, "{}"),
                Err(AppError::NotFound)
            ));
        }
    }

    #[test]
    fn captures_of_the_same_moment_get_a_number_each() {
        let lib = Scratch::new("moment");
        let at = Local.with_ymd_and_hms(2026, 12, 24, 15, 30, 1).unwrap();
        let ids: Vec<String> = (0..100)
            .map(|_| lib.0.create(at, 2, 1, "", Kind::Picture).unwrap().id)
            .collect();
        assert_eq!(ids[0], "20261224-153001-000");
        assert_eq!(ids[99], "20261224-153001-000-100");
        assert!(ids.iter().all(|id| is_id(id)));
        assert!(
            lib.0.create(at, 2, 1, "", Kind::Picture).is_err(),
            "it gives up"
        );
        // Nor without its folder, and then it doesn't try a hundred names.
        let gone = Library::new(lib.0.dir.join("gone"));
        assert!(gone.create(at, 2, 1, "", Kind::Picture).is_err());
        assert!(gone.list(None, 1).is_err());
    }

    #[test]
    fn long_titles_are_cut() {
        let lib = Scratch::new("title");
        let title = "\u{e9}".repeat(MAX_TITLE + 5);
        let info = lib
            .0
            .create(Local::now(), 2, 1, &title, Kind::Picture)
            .unwrap();
        assert_eq!(info.title.chars().count(), MAX_TITLE);
    }

    #[test]
    fn damaged_captures_are_passed_over() {
        let lib = Scratch::new("damaged");
        let good = lib.add(1);
        for (second, json) in [(2, Some("{ broken")), (3, None)] {
            let folder = lib.0.dir.join(lib.add(second).id);
            match json {
                Some(json) => fs::write(folder.join(INFO), json).unwrap(),
                None => fs::remove_file(folder.join(INFO)).unwrap(),
            }
        }
        assert_eq!(lib.0.list(None, 10).unwrap(), [good]);
        assert!(matches!(
            lib.0.info("20261224-153002-000"),
            Err(AppError::Json(_))
        ));
        assert!(matches!(
            lib.0.info("20261224-153003-000"),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn files_that_cannot_be_read_are_not_taken_for_missing_ones() {
        let lib = Scratch::new("unreadable");
        let id = lib
            .0
            .create(Local::now(), 2, 1, "", Kind::Picture)
            .unwrap()
            .id;
        // Folders with the names of the files.
        for name in [IMAGE, EDITS] {
            fs::create_dir(lib.0.dir.join(&id).join(name)).unwrap();
        }
        assert!(matches!(lib.0.read_image(&id), Err(AppError::Io(_))));
        assert!(matches!(lib.0.read_edits(&id), Err(AppError::Io(_))));
        assert!(!lib.0.is_edited(&id));
    }

    #[test]
    fn there_are_limits_to_what_is_kept() {
        let lib = Scratch::new("limits");
        let id = lib.add(1).id;
        let endless = " ".repeat(MAX_EDITS + 1);
        assert!(matches!(
            lib.0.write_edits(&id, &endless),
            Err(AppError::Unavailable(_))
        ));
        assert_eq!(lib.0.read_edits(&id).unwrap(), None);

        let folder = lib.0.dir.join(&id);
        for number in 1..MAX_PICTURES {
            fs::write(folder.join(format!("picture-{number}.png")), b"").unwrap();
        }
        let last = lib.0.add_picture(&id, b"png").unwrap();
        assert_eq!(last, format!("picture-{MAX_PICTURES}.png"));
        assert_eq!(lib.0.read_picture(&id, &last).unwrap(), b"png");
        assert!(matches!(
            lib.0.add_picture(&id, b"png"),
            Err(AppError::Unavailable(_))
        ));
    }
}
