//! Records an area of the screen to a file: 30 times a second, looks at the screen, and writes the
//! picture and the sound since the last time. On a thread of its own, away from the bar.

use std::path::Path;
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};

use super::clock::{self, Clock, Time, SECOND};
use super::frames::Screen;
use super::media::{Buffer, Com, Writer, FPS, FRAME};
use super::nv12::{self, Converter};
use super::sound::{self, Kind, Mixer, Source};
use crate::capture::Rect;
use crate::error::AppResult;
use crate::pixels::Pixels;
use crate::platform::see_real_pixels;

/// With more pictures than this waiting for the encoder, some are left out: the computer can't
/// keep up, and they would fill the memory.
const MAX_BACKLOG: u64 = 20;
/// The recording ends before the disk is full: a file that can't be completed can't be played.
const MIN_FREE: u64 = 300 * 1024 * 1024;
/// The recorder looks at the screen many times a second. If it didn't for this long, the computer
/// was asleep.
const ASLEEP: Time = 5 * SECOND;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// What the computer plays.
    pub sound: bool,
    pub microphone: bool,
    pub pointer: bool,
}

/// What the recorder is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Wish {
    /// Get everything ready, and wait.
    Prepare,
    Run,
    Pause,
    Stop,
    /// Stop before anything was recorded.
    Cancel,
}

/// How the bar and the recorder talk to each other.
pub struct Line {
    wish: AtomicU8,
    elapsed: AtomicI64,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            wish: AtomicU8::new(Wish::Prepare as u8),
            elapsed: AtomicI64::new(0),
        }
    }
}

impl Line {
    pub fn wish(&self, wish: Wish) {
        self.wish.store(wish as u8, Ordering::SeqCst);
    }

    pub fn wished(&self) -> Wish {
        let wish = self.wish.load(Ordering::SeqCst);
        [Wish::Prepare, Wish::Run, Wish::Pause, Wish::Stop]
            .into_iter()
            .find(|w| *w as u8 == wish)
            .unwrap_or(Wish::Cancel)
    }

    /// How long the recording is by now.
    pub fn elapsed(&self) -> Time {
        self.elapsed.load(Ordering::SeqCst)
    }
}

pub struct Recorded {
    pub length: Time,
    pub first: Pixels,
    /// What the user should know: something isn't in it, or it ended early.
    pub problem: Option<String>,
}

/// Records until the user stops it. None: they changed their mind before it began.
pub fn record(
    path: &Path,
    area: Rect,
    options: Options,
    line: &Line,
) -> AppResult<Option<Recorded>> {
    let _com = Com::new()?;
    let _awake = Awake::keep();
    see_real_pixels();
    let (mixer, mut problem) = open_sound(options);
    let from = (area.width as u32, area.height as u32);
    let size = nv12::video_size(from.0, from.1);
    let mut recorder = Recorder {
        screen: Screen::new(area, options.pointer)?,
        converter: Converter::new(from, size),
        size,
        writer: Writer::create(path, size, !mixer.sources.is_empty())?,
        mixer,
        clock: Clock::default(),
        picture: None,
        next: 0,
        left_out: 0,
    };

    let mut first = None;
    let mut looked = Instant::now();
    let mut last = clock::now();
    loop {
        let now = clock::now();
        leave_out_sleep(&mut recorder.clock, last, now);
        last = now;
        match line.wished() {
            Wish::Prepare => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Wish::Cancel => return Ok(None),
            Wish::Run => recorder.clock.run(now),
            Wish::Pause => recorder.clock.pause(now),
            Wish::Stop => {
                recorder.clock.run(now); // stopped right at the start
                recorder.clock.pause(now);
            }
        }
        let is_over = line.wished() == Wish::Stop;
        if let Err(err) = recorder.step(now) {
            // What there is by now is worth keeping, if there is anything.
            log::error!("the recording broke off: {err}");
            if recorder.next == 0 {
                return Err(err);
            }
            problem = Some(format!("The recording ended early: {err}"));
            break;
        }
        line.elapsed
            .store(recorder.clock.elapsed(now), Ordering::SeqCst);
        first.get_or_insert_with(|| {
            let all = (0, 0, from.0, from.1);
            Pixels::from_screen(recorder.screen.pixels(), from.0 as usize, all)
        });
        if is_over {
            break;
        }
        if looked.elapsed() > Duration::from_secs(2) {
            looked = Instant::now();
            if free_space(path).is_some_and(|free| free < MIN_FREE) {
                problem =
                    Some("The recording ended early, because the disk is nearly full.".into());
                recorder.clock.pause(clock::now());
                break;
            }
        }
        std::thread::sleep(recorder.until_next(clock::now()));
    }

    let length = recorder.finish()?;
    Ok(first.map(|first| Recorded {
        length,
        first,
        problem,
    }))
}

/// The clock of Windows goes on while the computer sleeps. Nothing was recorded then, so it counts
/// as a pause since the `last` time the recorder ran: otherwise the next step would make hours of
/// silence at once, which don't fit in the memory. If the clock ran, it is `run` again after this.
fn leave_out_sleep(clock: &mut Clock, last: Time, now: Time) {
    if clock.is_running() && now - last > ASLEEP {
        log::info!("left {} s out of the recording", (now - last) / SECOND);
        clock.pause(last);
    }
}

struct Recorder {
    screen: Screen,
    converter: Converter,
    size: (u32, u32),
    writer: Writer,
    mixer: Mixer,
    clock: Clock,
    /// The last one written. While nothing changes on the screen, it is written again.
    picture: Option<Buffer>,
    /// The number of the next one.
    next: i64,
    left_out: u64,
}

/// When a picture shows.
fn time_of(picture: i64) -> Time {
    picture * SECOND / FPS
}

impl Recorder {
    /// Writes the picture that is due, and the sound that has come in.
    fn step(&mut self, now: Time) -> AppResult<()> {
        let elapsed = self.clock.elapsed(now);
        let due = elapsed * FPS / SECOND;
        if due >= self.next && (self.clock.is_running() || self.next == 0) {
            if self.writer.backlog() > MAX_BACKLOG {
                self.left_out += 1;
            } else {
                if self.screen.refresh() || self.picture.is_none() {
                    let (width, height) = self.size;
                    let pixels = self.screen.pixels();
                    let converter = &mut self.converter;
                    let length = nv12::size_of_picture(width, height);
                    self.picture = Some(Buffer::new(length, |to| converter.convert(pixels, to))?);
                }
                if let Some(picture) = &self.picture {
                    let length = time_of(due + 1) - time_of(due);
                    self.writer.write_picture(picture, time_of(due), length)?;
                }
            }
            self.next = due + 1;
        }
        self.write_sound(elapsed - sound::DELAY)
    }

    fn write_sound(&mut self, until: Time) -> AppResult<()> {
        let (samples, at) = self.mixer.take(&self.clock, until);
        self.writer.write_sound(&samples, at)
    }

    /// How long nothing has to be done.
    fn until_next(&self, now: Time) -> Duration {
        let missing = (time_of(self.next) - self.clock.elapsed(now)).max(0) as u64;
        // Not longer: the user may stop or go on.
        Duration::from_nanos(missing * 100)
            .clamp(Duration::from_millis(1), Duration::from_millis(20))
    }

    /// Returns how long the recording is.
    fn finish(mut self) -> AppResult<Time> {
        let length = self.clock.elapsed(clock::now()).max(time_of(self.next));
        if !self.mixer.sources.is_empty() {
            // The last of it is still on its way.
            std::thread::sleep(Duration::from_nanos(sound::DELAY as u64 * 100));
            self.write_sound(length)?;
        }
        if let Some(picture) = &self.picture {
            // Sound is encoded in blocks, and ends a little later. A player that goes to a place
            // where there is only sound shows some picture from before.
            self.writer.write_picture(picture, length, FRAME)?;
        }
        if self.left_out > 0 {
            log::warn!("{} pictures were left out", self.left_out);
        }
        self.writer.finish()?;
        Ok(length)
    }
}

/// The devices that are to be heard, and what to tell the user about those that can't be.
fn open_sound(options: Options) -> (Mixer, Option<String>) {
    let mut mixer = Mixer::default();
    let mut missing = Vec::new();
    for (wanted, kind, name) in [
        (options.sound, Kind::Computer, "the computer's sound"),
        (options.microphone, Kind::Microphone, "the microphone"),
    ] {
        if !wanted {
            continue;
        }
        match Source::open(kind) {
            Ok(source) => mixer.sources.push(source),
            Err(err) => {
                log::warn!("recording without {name}: {err}");
                missing.push(name);
            }
        }
    }
    let problem = (!missing.is_empty()).then(|| {
        format!(
            "Windows didn't let Snapter record {}, so it is missing.",
            missing.join(" and ")
        )
    });
    (mixer, problem)
}

/// Keeps the screen from turning off while nobody touches the computer.
struct Awake;

impl Awake {
    fn keep() -> Self {
        // SAFETY: a plain call, for this thread. Undone in `drop`.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
        };
        Self
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// Bytes left on the disk of `path`.
fn free_space(path: &Path) -> Option<u64> {
    let folder = HSTRING::from(path.parent()?.as_os_str());
    let mut free = 0;
    // SAFETY: both outlive the call.
    unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recorder_hears_what_is_wished_for() {
        let line = Line::default();
        assert_eq!(line.wished(), Wish::Prepare);
        for wish in [Wish::Run, Wish::Pause, Wish::Stop, Wish::Cancel] {
            line.wish(wish);
            assert_eq!(line.wished(), wish);
        }
    }

    #[test]
    fn sleep_is_not_in_the_recording() {
        let night = 8 * 3600 * SECOND;
        let mut clock = Clock::default();
        // Before it began, there is nothing to leave out.
        leave_out_sleep(&mut clock, 0, night);
        assert_eq!(clock.elapsed(night), 0);

        clock.run(0);
        leave_out_sleep(&mut clock, SECOND, SECOND + ASLEEP);
        assert!(clock.is_running(), "a slow step isn't sleep");

        let (last, woken) = (10 * SECOND, 10 * SECOND + night);
        leave_out_sleep(&mut clock, last, woken);
        clock.run(woken); // as the user still wishes
        assert_eq!(clock.elapsed(woken), last);
        assert_eq!(clock.elapsed(woken + SECOND), last + SECOND);
        // The sound since then is all there is to mix.
        let mut mixer = Mixer::default();
        mixer.take(&clock, clock.elapsed(woken));
        let (samples, at) = mixer.take(&clock, clock.elapsed(woken + SECOND));
        assert_eq!((samples.len(), at), (2 * 48_000, last));

        // In a pause, it stays paused.
        clock.pause(woken + SECOND);
        leave_out_sleep(&mut clock, woken + SECOND, woken + night);
        assert!(!clock.is_running());
        assert_eq!(clock.elapsed(woken + night), last + SECOND);
    }

    #[test]
    fn knows_how_much_room_there_is() {
        let file = std::env::temp_dir().join("any.mp4");
        assert!(free_space(&file).unwrap() > 0);
        assert_eq!(free_space(Path::new("Z:\\no\\such\\folder\\x.mp4")), None);
    }

    #[test]
    fn pictures_show_a_thirtieth_of_a_second_each() {
        assert_eq!(
            (time_of(0), time_of(30), time_of(45)),
            (0, SECOND, SECOND * 3 / 2)
        );
    }
}
