//! A recording without the parts that the user cut out, as a new file. Cuts can be anywhere, not
//! only where the video could be split, so it is encoded again.

use std::cell::Cell;
use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::{
    IMFSample, IMFSourceReader, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use super::clock::{from_ms, Time};
use super::media::{self, Buffer, Com, Writer, FRAME};
use super::{nv12, sound};
use crate::error::{AppError, AppResult};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Reading is faster than encoding. More pictures than this don't wait in memory.
const MAX_BACKLOG: u64 = 30;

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
    // On a thread of its own: COM may be set up in another way on this one.
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let _com = Com::new()?;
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
        reader.seek(part.start)?;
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
                picture_at = reader.read(VIDEO, part, |sample, at, shown| {
                    let picture = reader.picture(sample)?;
                    let mut length = shown.end - shown.start;
                    if done + at + length >= total {
                        length += FRAME; // so that it isn't over before the sound (`recorder`)
                    }
                    writer.write_picture(&picture, done + at, length)
                })?;
                while writer.backlog() > MAX_BACKLOG {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if let Some(at) = picture_at {
                    let at = (at - part.start).max(0);
                    progress((done + at) as f64 / total as f64);
                }
            } else {
                sound_at = reader.read(SOUND, part, |sample, at, heard| {
                    writer.write_sound(&samples(sample, heard)?, done + at)
                })?;
            }
        }
        done += part.end - part.start;
    }
    writer.finish()
}

struct Reader {
    file: IMFSourceReader,
    has_sound: bool,
    size: (u32, u32),
    /// Width, height and bytes per row of the pictures as they are decoded. Those are often a
    /// little larger than the video, which the decoder only says with the first one.
    layout: Cell<(usize, usize, usize)>,
}

impl Reader {
    fn open(path: &Path, size: (u32, u32)) -> AppResult<Self> {
        let file = media::open_reader(path)?;
        // SAFETY: calls on objects of ours.
        unsafe {
            file.SetCurrentMediaType(VIDEO, None, &media::nv12_type(size)?)?;
            let layout = media::layout_of(&file.GetCurrentMediaType(VIDEO)?)?;
            let has_sound = file.GetNativeMediaType(SOUND, 0).is_ok();
            if has_sound {
                file.SetCurrentMediaType(SOUND, None, &media::pcm_type()?)?;
            }
            Ok(Self {
                file,
                has_sound,
                size,
                layout: Cell::new(layout),
            })
        }
    }

    /// Goes to `at`, or somewhat before it: pictures are decoded from the last complete one on.
    fn seek(&self, at: Time) -> AppResult<()> {
        // SAFETY: the value outlives the call. The empty GUID stands for units of 100 ns.
        unsafe {
            self.file
                .SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(at))?;
        }
        Ok(())
    }

    /// Reads the next sample. If some of it is in `part`, `write` gets it with its place after the
    /// start of the part, and which stretch of the sample it is. Returns where the sample ends, or
    /// None if there is no more to read in this part.
    fn read(
        &self,
        stream: u32,
        part: &Range<Time>,
        write: impl FnOnce(&IMFSample, Time, Range<Time>) -> AppResult<()>,
    ) -> AppResult<Option<Time>> {
        let (mut flags, mut at, mut sample) = (0, 0, None);
        // SAFETY: the pointers are to locals.
        let length = unsafe {
            self.file.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut at),
                Some(&mut sample),
            )?;
            let length = sample.as_ref().and_then(|s| s.GetSampleDuration().ok());
            length.filter(|length| *length > 0).unwrap_or(FRAME)
        };
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || at >= part.end {
            return Ok(None);
        }
        if stream == VIDEO && flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            // SAFETY: a plain call.
            let media = unsafe { self.file.GetCurrentMediaType(VIDEO)? };
            self.layout.set(media::layout_of(&media)?);
        }
        let Some(sample) = sample else {
            return Ok(Some(at)); // a gap
        };
        let used = at.max(part.start)..(at + length).min(part.end);
        if used.start < used.end {
            write(
                &sample,
                used.start - part.start,
                used.start - at..used.end - at,
            )?;
        }
        Ok(Some(at + length).filter(|end| *end < part.end))
    }

    /// The picture without the rows and columns that only the decoder needs.
    fn picture(&self, sample: &IMFSample) -> AppResult<Buffer> {
        let (width, height) = self.size;
        with_bytes(sample, |bytes| {
            let layout = self.layout_of(bytes)?;
            Buffer::new(nv12::size_of_picture(width, height), |to| {
                repack(bytes, layout, (width as usize, height as usize), to);
            })
        })?
    }

    /// How the bytes of a picture are laid out. Fails if they can't be.
    fn layout_of(&self, bytes: &[u8]) -> AppResult<(usize, usize, usize)> {
        let (width, rows, stride) = self.layout.get();
        let fits = width >= self.size.0 as usize
            && rows >= self.size.1 as usize
            && bytes.len() >= rows * stride * 3 / 2;
        fits.then_some((width, rows, stride))
            .ok_or_else(|| AppError::Unavailable("The video has another size.".into()))
    }
}

fn with_bytes<T>(sample: &IMFSample, f: impl FnOnce(&[u8]) -> T) -> AppResult<T> {
    let (mut bytes, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: the memory is readable, and `length` bytes long, until it is unlocked.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        buffer.Lock(&mut bytes, None, Some(&mut length))?;
        let result = f(std::slice::from_raw_parts(bytes, length as usize));
        buffer.Unlock()?;
        Ok(result)
    }
}

/// Copies a picture of `size` from one with more rows, and maybe more bytes in each.
fn repack(
    from: &[u8],
    (_, all_rows, stride): (usize, usize, usize),
    (width, height): (usize, usize),
    to: &mut [u8],
) {
    let (light, color) = from.split_at((all_rows * stride).min(from.len()));
    let rows = light
        .chunks(stride)
        .take(height)
        .chain(color.chunks(stride).take(height / 2));
    for (to, from) in to.chunks_exact_mut(width).zip(rows) {
        let width = width.min(from.len());
        to[..width].copy_from_slice(&from[..width]);
    }
}

/// The samples heard in a stretch of a piece of sound.
fn samples(sample: &IMFSample, heard: Range<Time>) -> AppResult<Vec<i16>> {
    with_bytes(sample, |bytes| {
        let all = bytes.chunks_exact(2);
        let all: Vec<i16> = all.map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let place = |at: Time| (sound::to_frames(at) as usize * 2).min(all.len());
        all[place(heard.start)..place(heard.end)].to_vec()
    })
}

#[cfg(test)]
mod tests {
    use super::super::clock::SECOND;
    use super::super::sound::RATE;
    use super::*;

    /// How bright the picture is that shows at `at`, and how loud it is then.
    fn bright(at: Time) -> u8 {
        (40 + at / (SECOND / 40)) as u8
    }
    const BRIGHTER: u8 = 40;
    const COLOR: [u8; 2] = [100, 150];
    fn loud(at: Time) -> i16 {
        (1000 + at / (SECOND / 4000)) as i16
    }

    /// Four seconds that get brighter and louder all the time.
    fn write_sample(writer: Writer, size: (u32, u32)) {
        let (width, height) = (size.0 as usize, size.1 as usize);
        for number in 0..120 {
            let at = number * SECOND / 30;
            let picture = Buffer::new(nv12::size_of_picture(size.0, size.1), |to| {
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
            writer
                .write_picture(&picture.unwrap(), at, SECOND / 30)
                .unwrap();
            // A tone, so the encoder keeps it.
            let from = sound::to_frames(at);
            let pcm: Vec<i16> = (from..from + RATE / 30)
                .flat_map(|i| {
                    let wave = (i as f64 * 440.0 * std::f64::consts::TAU / RATE as f64).sin();
                    [(wave * f64::from(loud(sound::to_time(i)))) as i16; 2]
                })
                .collect();
            writer.write_sound(&pcm, at).unwrap();
        }
        writer.finish().unwrap();
    }

    /// When each picture shows and how bright its left half is, and all samples of the left side.
    fn read_back(path: &Path, size: (u32, u32)) -> (Vec<(Time, u8)>, Vec<i16>) {
        let (width, height) = (size.0 as usize, size.1 as usize);
        let reader = Reader::open(path, size).unwrap();
        assert!(reader.has_sound);
        let is_near = |a: u8, b: u8| a.abs_diff(b) <= 4;
        let all = 0..Time::MAX;
        let (mut pictures, mut heard) = (Vec::new(), Vec::new());
        while reader
            .read(VIDEO, &all, |sample, at, _| {
                let picture = with_bytes(sample, |bytes| {
                    let mut picture = vec![0; nv12::size_of_picture(size.0, size.1)];
                    repack(
                        bytes,
                        reader.layout_of(bytes)?,
                        (width, height),
                        &mut picture,
                    );
                    AppResult::Ok(picture)
                })??;
                let light = picture[width / 4];
                for y in [0, height / 3, height - 1] {
                    let row = &picture[y * width..][..width];
                    assert!(is_near(row[8], light) && is_near(row[width / 2 - 8], light));
                    let right = light + BRIGHTER;
                    assert!(is_near(row[width / 2 + 8], right) && is_near(row[width - 8], right));
                }
                for pair in picture[width * height..].chunks(2) {
                    assert!(is_near(pair[0], COLOR[0]) && is_near(pair[1], COLOR[1]));
                }
                pictures.push((at, light));
                Ok(())
            })
            .unwrap()
            .is_some()
        {}
        while reader
            .read(SOUND, &all, |sample, _, part| {
                heard.extend(samples(sample, part)?.iter().step_by(2));
                Ok(())
            })
            .unwrap()
            .is_some()
        {}
        (pictures, heard)
    }

    /// Needs the encoders of Windows. They are missing on some computers, where nobody can record.
    #[test]
    fn a_recording_without_the_parts_cut_out() {
        if let Err(err) = media::check() {
            eprintln!("not tested: {err}");
            return;
        }
        let dir = std::env::temp_dir().join(format!("snapter-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |size: (u32, u32), by_hardware: bool| {
            let _com = Com::new().unwrap();
            let file = |what| dir.join(format!("{what}-{}-{by_hardware}.mp4", size.0));
            let (whole, cut) = (file("whole"), file("cut"));
            let create = |path| {
                if by_hardware {
                    Writer::create(path, size, true)
                } else {
                    Writer::start(path, size, true, false)
                }
            };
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
            if by_hardware {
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
        // Decoders make rows and columns up to a multiple of 16. The second size isn't one. And
        // which encoder Windows takes depends on the computer, so both have to do it right.
        std::thread::scope(|scope| {
            for (size, by_hardware) in [
                ((320, 208), true),
                ((320, 208), false),
                ((606, 330), true),
                ((606, 330), false),
            ] {
                scope.spawn(move || run(size, by_hardware));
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
    fn rows_that_only_the_decoder_needs_are_left_out() {
        // 2 × 2 pixels in rows of 3 bytes, with one more row before the colors.
        let from = [1, 2, 0, 3, 4, 0, 0, 0, 0, 5, 6, 0];
        let mut to = [0; 6];
        repack(&from, (2, 3, 3), (2, 2), &mut to);
        assert_eq!(to, [1, 2, 3, 4, 5, 6]);
    }
}
