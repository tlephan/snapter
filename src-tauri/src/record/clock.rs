//! The time of a recording: what a clock on the wall shows, without the pauses.

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// A moment or a length in units of 100 ns: what Windows' sound and video interfaces count in.
pub type Time = i64;

pub const SECOND: Time = 10_000_000;

/// Now, on the clock that Windows also stamps recorded sound with.
pub fn now() -> Time {
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: both are locals. Neither call can fail since Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(frequency.max(1))) as Time
}

/// `time` in whole milliseconds, as the page counts.
pub fn to_ms(time: Time) -> u64 {
    (time.max(0) / (SECOND / 1000)) as u64
}

pub fn from_ms(ms: f64) -> Time {
    (ms * (SECOND / 1000) as f64).round() as Time
}

/// Which stretches of time are in the recording.
#[derive(Debug, Default)]
pub struct Clock {
    /// From and until when it ran, in order. The last one has no end while it runs.
    runs: Vec<(Time, Option<Time>)>,
}

impl Clock {
    pub fn run(&mut self, at: Time) {
        if !self.is_running() {
            self.runs.push((at, None));
        }
    }

    pub fn pause(&mut self, at: Time) {
        if let Some((from, end @ None)) = self.runs.last_mut() {
            *end = Some(at.max(*from));
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.runs.last(), Some((_, None)))
    }

    /// How long the recording is at the moment `at`.
    pub fn elapsed(&self, at: Time) -> Time {
        let length = |(from, end): &(Time, Option<Time>)| end.map_or(at, |e| e.min(at)) - from;
        self.runs.iter().map(|run| length(run).max(0)).sum()
    }

    /// Where the moment `at` is in the recording. None: it was paused, or hadn't begun.
    pub fn position(&self, at: Time) -> Option<Time> {
        self.runs
            .iter()
            .any(|(from, end)| *from <= at && end.is_none_or(|end| at < end))
            .then(|| self.elapsed(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_are_not_in_the_recording() {
        let mut clock = Clock::default();
        assert_eq!((clock.elapsed(50), clock.position(50)), (0, None));
        clock.run(100);
        clock.run(110); // it runs already
        assert_eq!(clock.position(99), None);
        assert_eq!(
            (clock.position(100), clock.position(130)),
            (Some(0), Some(30))
        );
        clock.pause(150);
        clock.pause(170);
        assert!(!clock.is_running());
        assert_eq!((clock.elapsed(500), clock.position(200)), (50, None));
        clock.run(300);
        assert_eq!(clock.position(310), Some(60));
        // A packet of sound may arrive after the pause it was recorded before.
        assert_eq!((clock.position(140), clock.position(160)), (Some(40), None));
        assert_eq!(clock.elapsed(400), 150);
    }

    #[test]
    fn the_clock_of_windows_goes_on() {
        let before = now();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let passed = now() - before;
        assert!((SECOND / 100..SECOND).contains(&passed), "{passed}");
    }

    #[test]
    fn the_page_counts_in_milliseconds() {
        assert_eq!((to_ms(SECOND + 9_999), to_ms(-5)), (1000, 0));
        assert_eq!(from_ms(1500.5), 15_005_000);
    }
}
