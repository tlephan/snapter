//! Records an area of the screen to a file: 30 times a second, looks at the screen, and writes the
//! picture and the sound since the last time. On a thread of its own, away from the bar.

use std::path::Path;
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};
use std::time::{Duration, Instant};

use super::clock::{self, Clock, Time, SECOND};
use super::sound::{self, Kind, Mixer, Source};
use super::video::{Area, FPS, FRAME};
use crate::error::{AppError, AppResult};
use crate::pixels::Pixels;
use crate::platform::record::{self as system, Picture, Screen, Writer};
use crate::platform::see_real_pixels;

/// How long the encoder may take before there is room for another picture.
const PATIENCE: Duration = Duration::from_secs(30);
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
    area: &Area,
    options: Options,
    line: &Line,
) -> AppResult<Option<Recorded>> {
    let _thread = system::Thread::set_up()?;
    let _awake = system::Awake::keep();
    see_real_pixels();
    let (mixer, mut problem) = open_sound(options);
    let size = area.video();
    let mut recorder = Recorder {
        screen: Screen::new(area, size, options.pointer)?,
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
        // macOS has a button of its own that ends it.
        let wished = match line.wished() {
            wished if !recorder.screen.is_stopped() => wished,
            Wish::Prepare => Wish::Cancel,
            Wish::Run | Wish::Pause => Wish::Stop,
            wished => wished,
        };
        match wished {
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
        first.get_or_insert_with(|| recorder.screen.image());
        if wished == Wish::Stop {
            break;
        }
        if looked.elapsed() > Duration::from_secs(2) {
            looked = Instant::now();
            if system::free_space(path).is_some_and(|free| free < MIN_FREE) {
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
/// The clock of macOS stands still meanwhile, so there is nothing to leave out.
fn leave_out_sleep(clock: &mut Clock, last: Time, now: Time) {
    if clock.is_running() && now - last > ASLEEP {
        log::info!("left {} s out of the recording", (now - last) / SECOND);
        clock.pause(last);
    }
}

struct Recorder {
    screen: Screen,
    writer: Writer,
    mixer: Mixer,
    clock: Clock,
    /// The last one written. While nothing changes on the screen, it is written again.
    picture: Option<Picture>,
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
            if self.next == 0 {
                // A video has to begin with a picture.
                wait_for_encoder(&self.writer)?;
            }
            if self.writer.is_behind() {
                // The computer can't keep up, and they would fill the memory.
                self.left_out += 1;
            } else {
                if self.screen.refresh() || self.picture.is_none() {
                    self.picture = Some(self.screen.picture()?);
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
        // Without sound the file has no place for it, and there is nothing to mix.
        if self.mixer.sources.is_empty() {
            return Ok(());
        }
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
            match wait_for_encoder(&self.writer) {
                Ok(()) => self.writer.write_picture(picture, length, FRAME)?,
                Err(err) => log::warn!("the last picture is missing: {err}"),
            }
        }
        if self.left_out > 0 {
            log::warn!("{} pictures were left out", self.left_out);
        }
        self.writer.finish()?;
        Ok(length)
    }
}

/// Waits until the encoder takes another picture.
pub fn wait_for_encoder(writer: &Writer) -> AppResult<()> {
    let started = Instant::now();
    while writer.is_behind() {
        if started.elapsed() > PATIENCE {
            return Err(AppError::Unavailable(
                "The video encoder doesn't go on.".into(),
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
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
    let problem = (!missing.is_empty()).then(|| system::why_silent(&missing));
    (mixer, problem)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Rect;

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
        assert!(system::free_space(&file).unwrap() > 0);
        let nowhere = std::env::temp_dir().join("no such folder/x.mp4");
        assert_eq!(system::free_space(&nowhere), None);
    }

    #[test]
    fn pictures_show_a_thirtieth_of_a_second_each() {
        assert_eq!(
            (time_of(0), time_of(30), time_of(45)),
            (0, SECOND, SECOND * 3 / 2)
        );
    }

    /// Also needs the encoders, and to be allowed to see the screen. What is in this corner of it
    /// goes nowhere.
    #[test]
    fn records_the_screen_until_the_user_stops_it() {
        if let Err(err) = system::tests::can_record() {
            eprintln!("not tested: {err}");
            return;
        }
        let path = std::env::temp_dir().join(format!("snapter-screen-{}.mp4", std::process::id()));
        let picked = Rect::new(0, 0, 320, 200);
        see_real_pixels();
        let (within, step) = system::screens_of(picked);
        let area = Area::of(picked, within, step).unwrap();
        let options = Options {
            sound: false,
            microphone: false,
            pointer: true,
        };
        let line = Line::default();
        let recorded = std::thread::scope(|scope| {
            let recorder = scope.spawn(|| record(&path, &area, options, &line));
            line.wish(Wish::Run);
            let started = Instant::now();
            while line.elapsed() < SECOND && !recorder.is_finished() {
                assert!(started.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
            }
            line.wish(Wish::Stop);
            recorder.join().unwrap()
        });
        let recorded = recorded.unwrap().unwrap();
        assert_eq!(recorded.problem, None);
        assert!((SECOND..2 * SECOND).contains(&recorded.length));
        let first = &recorded.first;
        assert_eq!((first.width, first.height), area.pixels);

        let _thread = system::Thread::set_up().unwrap();
        let reader = system::Reader::open(&path, area.video()).unwrap();
        assert!(!reader.has_sound);
        reader.seek(&(0..Time::MAX)).unwrap();
        let mut shown = Vec::new();
        while let Some((_, at)) = reader.next(system::Track::Pictures).unwrap() {
            shown.push(at.start);
        }
        drop(reader);
        let _ = std::fs::remove_file(&path);
        assert_eq!(shown[0], 0);
        assert!(shown.is_sorted());
        // A slow computer may leave some out.
        let all = recorded.length * FPS / SECOND + 1;
        assert!(
            (all / 2..=all + 1).contains(&(shown.len() as i64)),
            "{shown:?}"
        );
    }
}
