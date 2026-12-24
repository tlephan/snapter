//! Log files: one per day, kept for [`RETENTION_DAYS`] days.
//!
//! ```text
//! .snapter/logs/
//! ├── snapter-2026-12-23.log
//! └── snapter-2026-12-24.log   today (switches at local midnight, even while running)
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{Local, NaiveDate};

const FILE_PREFIX: &str = "snapter";
/// [`FILE_PREFIX`] when the app was called Snaparrow and, before that, Shotboard.
const LEGACY_FILE_PREFIXES: [&str; 2] = ["snaparrow", "shotboard"];
const FILE_EXT: &str = ".log";
const DATE_FORMAT: &str = "%Y-%m-%d";
/// Days of logs to keep, today included.
pub const RETENTION_DAYS: u32 = 14;
const PRUNE_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// A log output that writes to `snapter-<local date>.log` in `dir`.
pub fn daily_file(dir: &Path) -> fern::DateBased {
    fern::DateBased::new(
        dir.join(format!("{FILE_PREFIX}-")),
        format!("{DATE_FORMAT}{FILE_EXT}"),
    )
}

/// Deletes log files older than [`RETENTION_DAYS`] days. Daily files are dated by name;
/// anything else named `snapter*.log` by when it was last written. Logs from when the app had
/// another name (`snaparrow*.log`, `shotboard*.log`) age out the same way. Returns how many files
/// were deleted.
pub fn prune(dir: &Path, today: NaiveDate, now: SystemTime) -> io::Result<usize> {
    let oldest_kept = today - chrono::Days::new(u64::from(RETENTION_DAYS - 1));
    let max_age = Duration::from_secs(u64::from(RETENTION_DAYS) * 24 * 60 * 60);
    let mut deleted = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(stem) = std::iter::once(FILE_PREFIX)
            .chain(LEGACY_FILE_PREFIXES)
            .find_map(|prefix| name.strip_prefix(prefix))
            .and_then(|s| s.strip_suffix(FILE_EXT))
        else {
            continue;
        };
        let expired = match stem
            .strip_prefix('-')
            .map(|d| NaiveDate::parse_from_str(d, DATE_FORMAT))
        {
            Some(Ok(date)) => date < oldest_kept,
            _ => entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|modified| now.duration_since(modified).unwrap_or_default() > max_age),
        };
        if expired && entry.file_type().is_ok_and(|t| t.is_file()) {
            match fs::remove_file(entry.path()) {
                Ok(()) => deleted += 1,
                // Locked by a log viewer or a scanner: try again next time.
                Err(err) => log::debug!("could not delete old log {name}: {err}"),
            }
        }
    }
    Ok(deleted)
}

/// Prunes old logs now and then every hour, so an app that stays open for weeks
/// still only keeps the last [`RETENTION_DAYS`] days.
pub fn spawn_pruning(dir: PathBuf) {
    let spawned = std::thread::Builder::new()
        .name("log-pruning".into())
        .spawn(move || loop {
            match prune(&dir, Local::now().date_naive(), SystemTime::now()) {
                Ok(0) => {}
                Ok(count) => {
                    log::info!("deleted {count} log file(s) older than {RETENTION_DAYS} days")
                }
                Err(err) => log::warn!("could not prune old logs: {err}"),
            }
            std::thread::sleep(PRUNE_INTERVAL);
        });
    if let Err(err) = spawned {
        log::warn!("could not start log pruning: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_exactly_the_retention_window() {
        let dir = std::env::temp_dir().join(format!("snapter-logs-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 11, 8).unwrap();
        let last = u64::from(RETENTION_DAYS - 1);
        let dated = |prefix: &str, back: u64| {
            (today - chrono::Days::new(back))
                .format(&format!("{prefix}-%Y-%m-%d.log"))
                .to_string()
        };
        let day = |back: u64| dated("snapter", back);
        // Written when the app was called Snaparrow, and Shotboard.
        let old_day = |back: u64| dated("snaparrow", back);
        let oldest_day = |back: u64| dated("shotboard", back);
        let names = [
            day(0),
            day(last),     // oldest day kept
            day(last + 1), // first day dropped
            day(400),
            old_day(1),                       // kept, like any recent log
            old_day(last + 1),                // dropped, like any old log
            oldest_day(last),                 // kept
            oldest_day(last + 1),             // dropped
            "snapter-garbage.log".to_owned(), // unparseable date: judged by age
            "notes.txt".to_owned(),           // not a log: never touched
        ];
        for name in &names {
            fs::write(dir.join(name), b"x").unwrap();
        }

        let now = SystemTime::now();
        assert_eq!(prune(&dir, today, now).unwrap(), 4);
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        let mut expected = vec![
            day(0),
            day(last),
            old_day(1),
            oldest_day(last),
            "notes.txt".to_owned(),
            "snapter-garbage.log".to_owned(),
        ];
        expected.sort();
        assert_eq!(left, expected);

        // A little past the window, the undated file has aged out too (notes.txt stays).
        let later = now + Duration::from_secs((u64::from(RETENTION_DAYS) + 1) * 24 * 60 * 60);
        assert_eq!(prune(&dir, today, later).unwrap(), 1);
        assert!(dir.join("notes.txt").exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn daily_file_names_match_what_prune_parses() {
        let dir = std::env::temp_dir().join(format!("snapter-logs-name-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let logger = fern::Dispatch::new().chain(daily_file(&dir)).into_log().1;
        logger.log(&log::Record::builder().args(format_args!("hello")).build());
        logger.flush();
        let expected = Local::now().format("snapter-%Y-%m-%d.log").to_string();
        assert_eq!(fs::read_to_string(dir.join(&expected)).unwrap(), "hello\n");
        drop(logger);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn leaves_what_it_cannot_or_must_not_delete() {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("snapter-logs-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let today = NaiveDate::from_ymd_opt(2026, 11, 8).unwrap();
        let now = SystemTime::now();
        assert!(prune(&dir, today, now).is_err(), "there is no such folder");

        fs::create_dir_all(dir.join("snapter-2020-01-01.log")).unwrap();
        // A name that isn't text: half of a surrogate pair.
        fs::write(dir.join(std::ffi::OsString::from_wide(&[0xd800])), b"x").unwrap();
        let open = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(dir.join("snapter-2020-01-02.log"))
            .unwrap();
        assert_eq!(prune(&dir, today, now).unwrap(), 0);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);

        drop(open);
        assert_eq!(prune(&dir, today, now).unwrap(), 1, "tried again");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
