//! A recording without the parts that the user cut out, as a new file. Cuts can be anywhere, not
//! only where the video could be split, so it is encoded again.

use std::ops::Range;
use std::path::Path;

use super::clock::{from_ms, Time};
use super::recorder::wait_for_encoder;
use super::sound;
use super::video::FRAME;
use crate::error::{AppError, AppResult};
use crate::platform::record::{Reader, Sample, Thread, Track, Writer};

/// The parts to keep, as the page sends them: from and to in milliseconds. They must be in order,
/// and not over each other.
pub fn parts(keep: &[(f64, f64)]) -> AppResult<Vec<Range<Time>>> {
    let mut end = 0.0;
    for (from, to) in keep {
        // Also false for what isn't a number.
        let fits = *from >= end && to > from && to.is_finite();
        if !fits {
            return Err(AppError::Unavailable("These cuts don't make sense.".into()));
        }
        end = *to;
    }
    Ok(keep
        .iter()
        .map(|(from, to)| from_ms(*from)..from_ms(*to))
        .collect())
}

/// Writes the `keep` parts of the video at `from`, one after the other. `size` is that of its
/// pictures. `progress` gets numbers from 0 to 1.
pub fn export(
    from: &Path,
    to: &Path,
    size: (u32, u32),
    keep: &[Range<Time>],
    progress: impl FnMut(f64) + Send,
) -> AppResult<()> {
    // On a thread of its own: on Windows, COM may be set up in another way on this one.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _thread = Thread::set_up()?;
                let reader = Reader::open(from, size)?;
                let writer = Writer::create(to, size, reader.has_sound)?;
                write_parts(&reader, writer, keep, progress)
            })
            .join()
            .unwrap_or_else(|_| Err(AppError::Unavailable("The video can't be read.".into())))
    })
}

fn write_parts(
    reader: &Reader,
    writer: Writer,
    keep: &[Range<Time>],
    mut progress: impl FnMut(f64),
) -> AppResult<()> {
    let total: Time = keep.iter().map(|part| part.end - part.start).sum();
    let mut done = 0;
    for part in keep {
        reader.seek(part)?;
        // Up to where each has been read.
        let (mut picture_at, mut sound_at) = (Some(part.start), Some(part.start));
        if !reader.has_sound {
            sound_at = None;
        }
        // The one that is behind goes next, so neither has to wait in memory.
        loop {
            let pictures_next = match (picture_at, sound_at) {
                (None, None) => break,
                (Some(picture), Some(sound)) => picture <= sound,
                (picture, _) => picture.is_some(),
            };
            if pictures_next {
                // Reading is faster than encoding, and pictures would fill the memory.
                wait_for_encoder(&writer)?;
                picture_at = read(reader, Track::Pictures, part, |sample, at, shown| {
                    let picture = reader.picture(sample)?;
                    let mut length = shown.end - shown.start;
                    if done + at + length >= total {
                        length += FRAME; // so that it isn't over before the sound (`recorder`)
                    }
                    writer.write_picture(&picture, done + at, length)
                })?;
                if let Some(at) = picture_at {
                    let at = (at - part.start).max(0);
                    progress((done + at) as f64 / total as f64);
                }
            } else {
                sound_at = read(reader, Track::Sound, part, |sample, at, heard| {
                    writer.write_sound(heard_in(&reader.sound(sample)?, heard), done + at)
                })?;
            }
        }
        done += part.end - part.start;
    }
    writer.finish()
}

/// Reads the next sample. If some of it is in `part`, `write` gets it with its place after the start
/// of the part, and which stretch of the sample it is. Returns where the sample ends, or None if
/// there is no more to read in this part.
fn read(
    reader: &Reader,
    track: Track,
    part: &Range<Time>,
    write: impl FnOnce(&Sample, Time, Range<Time>) -> AppResult<()>,
) -> AppResult<Option<Time>> {
    let Some((sample, shown)) = reader.next(track)? else {
        return Ok(None);
    };
    if shown.start >= part.end {
        return Ok(None);
    }
    let used = shown.start.max(part.start)..shown.end.min(part.end);
    if used.start < used.end {
        let stretch = used.start - shown.start..used.end - shown.start;
        write(&sample, used.start - part.start, stretch)?;
    }
    Ok(Some(shown.end).filter(|end| *end < part.end))
}

/// The samples heard in a stretch of a piece of sound: two for each moment, left and right.
fn heard_in(samples: &[i16], stretch: Range<Time>) -> &[i16] {
    let place = |at: Time| (sound::to_frames(at) as usize * 2).min(samples.len());
    &samples[place(stretch.start)..place(stretch.end)]
}

#[cfg(test)]
mod tests {
    use super::super::clock::SECOND;
    use super::super::nv12;
    use super::super::sound::RATE;
    use super::*;
    use crate::platform::record::tests as system;
    use crate::platform::record::Picture;

    /// How bright the picture is that shows at `at`, and how loud it is then.
    fn bright(at: Time) -> u8 {
        (40 + at / (SECOND / 40)) as u8
    }
    const BRIGHTER: u8 = 40;
    const COLOR: [u8; 2] = [100, 150];
    fn loud(at: Time) -> i16 {
        (1000 + at / (SECOND / 4000)) as i16
    }

    /// Four seconds that get brighter and louder all the time. The sound of a picture comes later, as
    /// it does in a recording.
    fn write_sample(writer: Writer, size: (u32, u32)) {
        let (width, height) = (size.0 as usize, size.1 as usize);
        let late = sound::DELAY * 30 / SECOND + 1;
        for number in 0..120 {
            let at = number * SECOND / 30;
            let picture = Picture::new(size, |to| {
                let (light, color) = to.split_at_mut(width * height);
                // The right half is brighter.
                for row in light.chunks_mut(width) {
                    row[..width / 2].fill(bright(at));
                    row[width / 2..].fill(bright(at) + BRIGHTER);
                }
                for pair in color.chunks_mut(2) {
                    pair.copy_from_slice(&COLOR);
                }
            });
            wait_for_encoder(&writer).unwrap();
            writer
                .write_picture(&picture.unwrap(), at, SECOND / 30)
                .unwrap();
            if number >= late {
                write_tone(&writer, number - late);
            }
        }
        for number in 120 - late..120 {
            write_tone(&writer, number);
        }
        writer.finish().unwrap();
    }

    /// The sound of a picture. A tone, so the encoder keeps it.
    fn write_tone(writer: &Writer, number: i64) {
        let at = number * SECOND / 30;
        let from = sound::to_frames(at);
        let pcm: Vec<i16> = (from..from + RATE / 30)
            .flat_map(|i| {
                let wave = (i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin();
                [(wave * f64::from(loud(sound::to_time(i)))) as i16; 2]
            })
            .collect();
        writer.write_sound(&pcm, at).unwrap();
    }

    /// When each picture shows and how bright its left half is, and all samples of the left side.
    fn read_back(path: &Path, size: (u32, u32)) -> (Vec<(Time, u8)>, Vec<i16>) {
        let (width, height) = (size.0 as usize, size.1 as usize);
        let reader = Reader::open(path, size).unwrap();
        assert!(reader.has_sound);
        let all = 0..Time::MAX;
        reader.seek(&all).unwrap();
        let (mut pictures, mut heard) = (Vec::new(), Vec::new());
        // For brightness and color: the worst one, how many are off by each amount, and how far from
        // the right and the bottom those are that are off by more than 2.
        let mut worst = [(0, 0, 0, 0); 2];
        let mut count = [[0; 256]; 2];
        let mut reach = [(0, 0); 2];
        while read(&reader, Track::Pictures, &all, |sample, at, _| {
            let picture = reader.picture(sample)?.bytes(size);
            assert_eq!(picture.len(), nv12::size_of_picture(size.0, size.1));
            let light = picture[width / 4];
            let mut see =
                |kind: usize, off: u8, x: usize, y: usize, columns: usize, rows: usize| {
                    count[kind][off as usize] += 1;
                    if off > worst[kind].0 {
                        worst[kind] = (off, at, x, y);
                    }
                    if off > 2 {
                        let (right, bottom) = reach[kind];
                        reach[kind] = (right.max(columns - x), bottom.max(rows - y));
                    }
                };
            for (i, is) in picture[..width * height].iter().enumerate() {
                let (x, y) = (i % width, i / width);
                if x.abs_diff(width / 2) >= 8 {
                    let right = if x > width / 2 { BRIGHTER } else { 0 };
                    see(0, is.abs_diff(light + right), x, y, width, height);
                }
            }
            for (i, pair) in picture[width * height..].chunks(2).enumerate() {
                let off = pair[0].abs_diff(COLOR[0]).max(pair[1].abs_diff(COLOR[1]));
                see(
                    1,
                    off,
                    i % (width / 2),
                    i / (width / 2),
                    width / 2,
                    height / 2,
                );
            }
            pictures.push((at, light));
            Ok(())
        })
        .unwrap()
        .is_some()
        {}
        for (kind, name) in ["light", "color"].into_iter().enumerate() {
            let most = count[kind].iter().rposition(|n| *n > 0).unwrap();
            println!(
                "MEASURE {:?} {name}: worst (off by, at, x, y) {:?}, over 2 up to {:?} from the \
                 right and bottom, how many off by 0, 1, ...: {:?}",
                path.file_name().unwrap(),
                worst[kind],
                reach[kind],
                &count[kind][..=most]
            );
        }
        while read(&reader, Track::Sound, &all, |sample, _, part| {
            heard.extend(heard_in(&reader.sound(sample)?, part).iter().step_by(2));
            Ok(())
        })
        .unwrap()
        .is_some()
        {}
        (pictures, heard)
    }

    /// Needs the encoders of the system. They are missing on some computers, where nobody can record.
    #[test]
    fn a_recording_without_the_parts_cut_out() {
        if let Err(err) = system::can_encode() {
            eprintln!("not tested: {err}");
            return;
        }
        let dir = std::env::temp_dir().join(format!("snapter-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |size: (u32, u32), kind: usize| {
            let _thread = Thread::set_up().unwrap();
            let file = |what| dir.join(format!("{what}-{}-{kind}.mp4", size.0));
            let (whole, cut) = (file("whole"), file("cut"));
            let create = |path: &Path| system::WRITERS[kind](path, size);
            write_sample(create(&whole).unwrap(), size);
            let (pictures, heard) = read_back(&whole, size);
            assert_eq!(pictures.len(), 120);
            for (number, (at, _)) in (0..).zip(&pictures) {
                let written = number * SECOND / 30;
                assert!((at - written).abs() < 100, "{at}, not {written}");
            }
            let expected = |at: Time| i32::from(bright(at));
            for (at, light) in &pictures {
                assert!(
                    (i32::from(*light) - expected(*at)).abs() <= 3,
                    "{at}: {light}"
                );
            }
            assert!((heard.len() as i64 - 4 * RATE).abs() < RATE / 10);

            // From 0.5 to 1.5 seconds, and from 2.95 to 3.45.
            let keep = parts(&[(500.0, 1500.0), (2950.0, 3450.0)]).unwrap();
            let mut steps = Vec::new();
            let progress = |done| steps.push(done);
            if kind == 0 {
                export(&whole, &cut, size, &keep, progress).unwrap();
            } else {
                let reader = Reader::open(&whole, size).unwrap();
                write_parts(&reader, create(&cut).unwrap(), &keep, progress).unwrap();
            }
            assert!(steps.is_sorted() && steps.len() > 30);
            assert!(*steps.last().unwrap() > 0.9 && *steps.last().unwrap() <= 1.0);

            let (pictures, heard) = read_back(&cut, size);
            assert!((45..=47).contains(&pictures.len()), "{}", pictures.len());
            assert_eq!(pictures[0].0, 0);
            // The parts begin and end between two pictures, so some show for half as long.
            let mut steps = pictures.windows(2).map(|two| two[1].0 - two[0].0);
            assert!(steps.all(|step| step > FRAME / 3), "{pictures:?}");
            for (at, light) in &pictures {
                let before = if *at < SECOND - 1000 {
                    at + SECOND / 2
                } else {
                    at + SECOND * 195 / 100
                };
                let difference = (i32::from(*light) - expected(before)).abs();
                assert!(difference <= 4, "{at}: {light}");
            }
            assert!((heard.len() as i64 - RATE * 3 / 2).abs() < RATE / 10);
            // The loudest sample around a place says where it comes from.
            let peak = |at: Time| {
                let at = sound::to_frames(at) as usize;
                heard[at - 300..at + 300].iter().max().copied().unwrap()
            };
            for (at, before) in [(SECOND / 2, SECOND), (SECOND * 5 / 4, SECOND * 32 / 10)] {
                let (is, was) = (f64::from(peak(at)), f64::from(loud(before)));
                assert!((is / was - 1.0).abs() < 0.1, "{at}: {is}, not {was}");
            }
        };
        // Decoders make rows and columns up to a multiple of 16. The second size isn't one.
        let run = &run;
        std::thread::scope(|scope| {
            for size in [(320, 208), (606, 330)] {
                for kind in 0..system::WRITERS.len() {
                    scope.spawn(move || run(size, kind));
                }
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parts_must_be_in_order() {
        assert_eq!(parts(&[]).unwrap(), []);
        assert_eq!(
            parts(&[(0.0, 10.0), (10.0, 20.5)]).unwrap(),
            [0..100_000, 100_000..205_000]
        );
        for wrong in [
            [(0.0, 10.0), (9.0, 20.0)],
            [(0.0, 10.0), (20.0, 20.0)],
            [(-1.0, 10.0), (20.0, 30.0)],
            [(0.0, f64::NAN), (20.0, 30.0)],
            [(0.0, 10.0), (20.0, f64::INFINITY)],
        ] {
            assert!(parts(&wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_stretch_of_sound_has_its_own_samples() {
        let samples: Vec<i16> = (0..960).collect();
        let hundredth = SECOND / 100;
        assert_eq!(heard_in(&samples, 0..hundredth), samples);
        assert_eq!(heard_in(&samples, 0..2 * hundredth), samples, "no more");
        let half = heard_in(&samples, hundredth / 2..hundredth);
        assert_eq!((half[0], half.len()), (480, 480));
    }
}
