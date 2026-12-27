//! MP4 files through AVFoundation: H.264 pictures and AAC sound.
//!
//! AVFoundation throws an exception at a call that doesn't fit what it is doing, such as one more
//! picture when it has too many, or anything after it failed. So all calls go through [`guarded`]:
//! a recording may break off, but never the app.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, Message};
use objc2_av_foundation::{
    AVAsset, AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack,
    AVAssetWriter, AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor, AVAssetWriterStatus,
    AVFileTypeMPEG4, AVMediaType, AVMediaTypeAudio, AVMediaTypeVideo, AVURLAsset,
    AVVideoAllowFrameReorderingKey, AVVideoAverageBitRateKey, AVVideoCodecKey,
    AVVideoCodecTypeH264, AVVideoColorPrimariesKey, AVVideoColorPrimaries_ITU_R_709_2,
    AVVideoColorPropertiesKey, AVVideoCompressionPropertiesKey, AVVideoExpectedSourceFrameRateKey,
    AVVideoHeightKey, AVVideoMaxKeyFrameIntervalKey, AVVideoProfileLevelH264HighAutoLevel,
    AVVideoProfileLevelKey, AVVideoTransferFunctionKey, AVVideoTransferFunction_ITU_R_709_2,
    AVVideoWidthKey, AVVideoYCbCrMatrixKey, AVVideoYCbCrMatrix_ITU_R_709_2,
};
use objc2_core_audio_types::{
    kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
    kAudioFormatMPEG4AAC, AudioStreamBasicDescription,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    kCMBlockBufferAssureMemoryNowFlag, kCMTimePositiveInfinity, kCMTimeZero,
    CMAudioFormatDescriptionCreate, CMAudioSampleBufferCreateReadyWithPacketDescriptions,
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTimeFlags, CMTimeRange,
};
use objc2_core_video::{
    kCVImageBufferTransferFunction_sRGB, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};

use super::super::screen::{reason, wait_for};
use super::picture::Picture;
use super::{failure, from_media, to_media};
use crate::error::{AppError, AppResult};
use crate::record::clock::{Time, SECOND};
use crate::record::sound::{to_frames, RATE};
use crate::record::video::{bitrate, FPS, FRAME, KEY_FRAMES};

/// Parts of a second that pictures are placed by. It is what videos usually have, and a thirtieth
/// of a second is a whole number of them.
const TICKS: i32 = 90_000;
/// Bits per second of the sound. More than enough for AAC in stereo.
const SOUND_BITS: i32 = 160_000;
/// Sound this close to the end of what came before goes right behind it: 5 ms, in frames. The
/// parts of a cut recording don't end on a whole one.
const TOLERANCE: i64 = RATE / 200;
/// How long the encoder may take for the last of the sound.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long it may take to complete a file.
const COMPLETING: Duration = Duration::from_secs(120);

#[link(name = "AVFAudio", kind = "framework")]
extern "C" {
    static AVFormatIDKey: &'static NSString;
    static AVSampleRateKey: &'static NSString;
    static AVNumberOfChannelsKey: &'static NSString;
    static AVEncoderBitRateKey: &'static NSString;
    static AVLinearPCMBitDepthKey: &'static NSString;
    static AVLinearPCMIsBigEndianKey: &'static NSString;
    static AVLinearPCMIsFloatKey: &'static NSString;
    static AVLinearPCMIsNonInterleaved: &'static NSString;
}

type Settings = Retained<NSDictionary<NSString, AnyObject>>;
type Setting<'a> = (Option<&'a NSString>, Retained<AnyObject>);

/// Without those that have no name on this macOS.
fn settings(all: &[Setting]) -> Settings {
    let known = all
        .iter()
        .filter_map(|(name, value)| Some(((*name)?, &**value)));
    let (names, values): (Vec<&NSString>, Vec<&AnyObject>) = known.unzip();
    NSDictionary::from_slices(&names, &values)
}

fn any(value: &impl AsRef<AnyObject>) -> Retained<AnyObject> {
    value.as_ref().retain()
}

fn number(value: impl Into<i64>) -> Retained<AnyObject> {
    any(&*NSNumber::new_i64(value.into()))
}

fn switch(on: bool) -> Retained<AnyObject> {
    any(&*NSNumber::new_bool(on))
}

/// The value of a setting that is a name.
fn name(value: Option<&'static NSString>) -> Retained<AnyObject> {
    value.map_or_else(|| any(&*NSString::new()), any)
}

/// What a sample of sound is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Samples {
    /// 32 bits, from -1 to 1, with as many channels as there are.
    Float,
    /// 16 bits, left and right.
    Whole,
}

/// Sound that isn't compressed, with the samples of a moment side by side.
pub fn samples(kind: Samples) -> Settings {
    let is_float = kind == Samples::Float;
    // SAFETY: names of settings, which are always there.
    unsafe {
        let mut all = vec![
            (Some(AVFormatIDKey), number(kAudioFormatLinearPCM)),
            (Some(AVSampleRateKey), number(RATE)),
            (
                Some(AVLinearPCMBitDepthKey),
                number(if is_float { 32 } else { 16 }),
            ),
            (Some(AVLinearPCMIsFloatKey), switch(is_float)),
            (Some(AVLinearPCMIsBigEndianKey), switch(false)),
            (Some(AVLinearPCMIsNonInterleaved), switch(false)),
        ];
        if !is_float {
            all.push((Some(AVNumberOfChannelsKey), number(2)));
        }
        settings(&all)
    }
}

/// `is_exact`: the file says how bright the pictures are to the letter. Those of a screen are as
/// sRGB has it, which not every player knows by the older name for videos.
fn video_settings((width, height): (u32, u32), is_exact: bool) -> Settings {
    // SAFETY: names of settings, which are always there.
    unsafe {
        let bright = if is_exact {
            Some(kCVImageBufferTransferFunction_sRGB.as_ref())
        } else {
            AVVideoTransferFunction_ITU_R_709_2
        };
        let colors = settings(&[
            (
                AVVideoColorPrimariesKey,
                name(AVVideoColorPrimaries_ITU_R_709_2),
            ),
            (AVVideoTransferFunctionKey, name(bright)),
            (AVVideoYCbCrMatrixKey, name(AVVideoYCbCrMatrix_ITU_R_709_2)),
        ]);
        let encoder = settings(&[
            (AVVideoAverageBitRateKey, number(bitrate((width, height)))),
            (AVVideoMaxKeyFrameIntervalKey, number(KEY_FRAMES)),
            (AVVideoExpectedSourceFrameRateKey, number(FPS)),
            (AVVideoAllowFrameReorderingKey, switch(false)),
            (
                AVVideoProfileLevelKey,
                name(AVVideoProfileLevelH264HighAutoLevel),
            ),
        ]);
        settings(&[
            (AVVideoCodecKey, name(AVVideoCodecTypeH264)),
            (AVVideoWidthKey, number(width)),
            (AVVideoHeightKey, number(height)),
            (AVVideoColorPropertiesKey, any(&*colors)),
            (AVVideoCompressionPropertiesKey, any(&*encoder)),
        ])
    }
}

fn sound_settings() -> Settings {
    // SAFETY: names of settings, which are always there.
    unsafe {
        settings(&[
            (Some(AVFormatIDKey), number(kAudioFormatMPEG4AAC)),
            (Some(AVSampleRateKey), number(RATE)),
            (Some(AVNumberOfChannelsKey), number(2)),
            (Some(AVEncoderBitRateKey), number(SOUND_BITS)),
        ])
    }
}

/// Runs `calls`, and makes an error of an exception.
fn guarded<T>(what: &str, calls: impl FnOnce() -> AppResult<T>) -> AppResult<T> {
    autoreleasepool(|_| {
        // What the calls have changed by then is only used to close the file.
        objc2::exception::catch(AssertUnwindSafe(calls)).unwrap_or_else(|thrown| {
            let why = thrown.map_or_else(|| "macOS gave no reason".into(), |e| e.to_string());
            log::error!("{what}: {why}");
            Err(AppError::Unavailable(format!("{what}.")))
        })
    })
}

const NOT_WRITTEN: &str = "The video could not be written";
const NOT_READ: &str = "The video can't be read";

fn url_of(path: &Path) -> AppResult<Retained<NSURL>> {
    let path = path
        .to_str()
        .ok_or_else(|| AppError::Unavailable("The path of the video has odd letters.".into()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

/// A video file that is being written.
pub struct Writer {
    file: Retained<AVAssetWriter>,
    pictures: Retained<AVAssetWriterInput>,
    /// Takes the pictures as they are, for `pictures`.
    adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    sound: Option<SoundInput>,
    state: RefCell<State>,
}

struct SoundInput {
    input: Retained<AVAssetWriterInput>,
    format: CFRetained<CMFormatDescription>,
}

#[derive(Default)]
struct State {
    /// When the last picture shows, in ticks.
    last: Option<i64>,
    /// When it is over.
    end: Time,
    seam: Seam,
    /// Sound that the encoder had no room for yet.
    waiting: VecDeque<CFRetained<CMSampleBuffer>>,
    is_complete: bool,
}

impl Writer {
    pub fn create(path: &Path, size: (u32, u32), with_sound: bool) -> AppResult<Self> {
        // It doesn't write over another file.
        match std::fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
        let url = url_of(path)?;
        guarded(NOT_WRITTEN, || {
            let missing = || failure(NOT_WRITTEN, None);
            // SAFETY: plain calls, in the order they are meant to come.
            unsafe {
                let mp4 = AVFileTypeMPEG4.ok_or_else(missing)?;
                let file =
                    AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &url, mp4)
                        .map_err(|err| failure(NOT_WRITTEN, Some(&err)))?;
                let add = |media: &AVMediaType, settings: &Settings| {
                    let input = AVAssetWriterInput::initWithMediaType_outputSettings(
                        AVAssetWriterInput::alloc(),
                        media,
                        Some(settings),
                    );
                    // Also for an export, which is faster than that. Otherwise it takes no more
                    // pictures until it has the sound that goes with them, or the other way round.
                    // Both come from one thread here, so it would wait forever.
                    input.setExpectsMediaDataInRealTime(true);
                    input
                };

                let video = AVMediaTypeVideo.ok_or_else(missing)?;
                let mut wanted = video_settings(size, true);
                if !file.canApplyOutputSettings_forMediaType(Some(&wanted), video) {
                    wanted = video_settings(size, false);
                }
                let pictures = add(video, &wanted);
                pictures.setMediaTimeScale(TICKS);
                let adaptor = AVAssetWriterInputPixelBufferAdaptor::initWithAssetWriterInput_sourcePixelBufferAttributes(
                    AVAssetWriterInputPixelBufferAdaptor::alloc(),
                    &pictures,
                    None,
                );
                let sound = if with_sound {
                    Some(SoundInput {
                        input: add(AVMediaTypeAudio.ok_or_else(missing)?, &sound_settings()),
                        format: format_of_samples()?,
                    })
                } else {
                    None
                };
                for input in std::iter::once(&pictures).chain(sound.iter().map(|s| &s.input)) {
                    if !file.canAddInput(input) {
                        return Err(missing());
                    }
                    file.addInput(input);
                }
                if !file.startWriting() {
                    return Err(failure(NOT_WRITTEN, file.error().as_deref()));
                }
                file.startSessionAtSourceTime(kCMTimeZero);
                Ok(Self {
                    file,
                    pictures,
                    adaptor,
                    sound,
                    state: RefCell::default(),
                })
            }
        })
    }

    /// Writes the picture that shows at `at` for `length`.
    pub fn write_picture(&self, picture: &Picture, at: Time, length: Time) -> AppResult<()> {
        guarded(NOT_WRITTEN, || {
            self.check()?;
            let place = to_media(at, TICKS);
            let mut state = self.state.borrow_mut();
            if state.last.is_some_and(|last| place.value <= last) {
                return Ok(()); // so close to the last one that nobody would see it
            }
            // SAFETY: plain calls. It has room (`is_behind`), or this is an error.
            let is_written = unsafe {
                self.adaptor
                    .appendPixelBuffer_withPresentationTime(&picture.0, place)
            };
            if !is_written {
                return Err(self.error());
            }
            state.last = Some(place.value);
            state.end = at + length;
            Ok(())
        })
    }

    /// Writes 16-bit samples, left and right. They go on where the last ones ended.
    pub fn write_sound(&self, samples: &[i16], at: Time) -> AppResult<()> {
        let Some(sound) = self.sound.as_ref().filter(|_| !samples.is_empty()) else {
            return Ok(());
        };
        guarded(NOT_WRITTEN, || {
            let (from, samples) = self.state.borrow_mut().seam.join(to_frames(at), samples);
            if !samples.is_empty() {
                let piece = piece_of_sound(&samples, from, &sound.format)?;
                self.state.borrow_mut().waiting.push_back(piece);
            }
            self.pass_sound_on()
        })
    }

    /// Hands over as much of the waiting sound as there is room for.
    fn pass_sound_on(&self) -> AppResult<()> {
        let Some(sound) = &self.sound else {
            return Ok(());
        };
        let mut state = self.state.borrow_mut();
        while let Some(piece) = state.waiting.front() {
            self.check()?;
            // SAFETY: plain calls, and there is room.
            unsafe {
                if !sound.input.isReadyForMoreMediaData() {
                    break;
                }
                if !sound.input.appendSampleBuffer(piece) {
                    return Err(self.error());
                }
            }
            state.waiting.pop_front();
        }
        Ok(())
    }

    /// Whether so many pictures wait to be encoded that there must be no more for now. Not if it
    /// failed: the next call says so.
    pub fn is_behind(&self) -> bool {
        // SAFETY: a plain call.
        let is_full = || Ok(!unsafe { self.pictures.isReadyForMoreMediaData() });
        // The encoder may wait for sound before it takes more pictures.
        self.check().is_ok()
            && guarded(NOT_WRITTEN, || {
                self.pass_sound_on().and_then(|()| is_full())
            })
            .unwrap_or(false)
    }

    /// Whether it still writes.
    fn check(&self) -> AppResult<()> {
        // SAFETY: a plain call.
        if unsafe { self.file.status() } == AVAssetWriterStatus::Writing {
            Ok(())
        } else {
            Err(self.error())
        }
    }

    fn error(&self) -> AppError {
        // SAFETY: a plain call.
        failure(NOT_WRITTEN, unsafe { self.file.error() }.as_deref())
    }

    /// Completes the file.
    pub fn finish(self) -> AppResult<()> {
        guarded(NOT_WRITTEN, || {
            self.check()?;
            // SAFETY: plain calls. Nothing is written after them.
            unsafe {
                // First, so nothing waits for more of them.
                self.pictures.markAsFinished();
                if let Some(sound) = &self.sound {
                    let started = Instant::now();
                    loop {
                        self.pass_sound_on()?;
                        if self.state.borrow().waiting.is_empty() {
                            break;
                        }
                        if started.elapsed() > PATIENCE {
                            log::warn!("the last of the sound is missing");
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    sound.input.markAsFinished();
                }
                // The last picture shows until then, and there is no sound after it.
                self.file
                    .endSessionAtSourceTime(to_media(self.state.borrow().end, TICKS));
                let (sender, done) = mpsc::channel();
                let handler = RcBlock::new(move || {
                    let _ = sender.send(());
                });
                self.file.finishWritingWithCompletionHandler(&handler);
                let _ = done.recv_timeout(COMPLETING);
                if self.file.status() != AVAssetWriterStatus::Completed {
                    return Err(self.error());
                }
            }
            self.state.borrow_mut().is_complete = true;
            Ok(())
        })
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.state.get_mut().is_complete {
            return;
        }
        let _ = guarded(NOT_WRITTEN, || {
            if self.check().is_ok() {
                // SAFETY: a plain call. It also removes the file.
                unsafe { self.file.cancelWriting() };
            }
            Ok(())
        });
    }
}

/// Puts one piece of sound behind the other. AAC has no gaps, and AVFoundation wants none.
#[derive(Default)]
struct Seam {
    /// Up to where there is sound, in frames.
    end: i64,
}

impl Seam {
    /// Returns where the samples go, and those to write: with silence before them, or without what
    /// would be there twice.
    fn join(&mut self, at: i64, samples: &[i16]) -> (i64, Vec<i16>) {
        let from = self.end;
        let gap = at - from;
        let mut all = Vec::new();
        if gap > TOLERANCE {
            all.resize(gap as usize * 2, 0);
        }
        let known = if gap < -TOLERANCE {
            -gap as usize * 2
        } else {
            0
        };
        all.extend_from_slice(&samples[known.min(samples.len())..]);
        self.end += all.len() as i64 / 2;
        (from, all)
    }
}

/// What the samples are that a [`Writer`] gets.
fn format_of_samples() -> AppResult<CFRetained<CMFormatDescription>> {
    let mut about = AudioStreamBasicDescription {
        mSampleRate: RATE as f64,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: 2,
        mBitsPerChannel: 16,
        mReserved: 0,
    };
    let mut format = std::ptr::null();
    // SAFETY: all of it outlives the call, and what it makes is ours to release.
    unsafe {
        let status = CMAudioFormatDescriptionCreate(
            None,
            NonNull::from(&mut about),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            None,
            NonNull::from(&mut format),
        );
        made(status, format.cast_mut())
    }
}

fn piece_of_sound(
    samples: &[i16],
    from: i64,
    format: &CMFormatDescription,
) -> AppResult<CFRetained<CMSampleBuffer>> {
    let length = size_of_val(samples);
    let (mut block, mut piece) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: the memory is made as long as the samples, which are copied into it. All of it
    // outlives the calls, and what they make is ours to release.
    unsafe {
        let status = CMBlockBuffer::create_with_memory_block(
            None,
            std::ptr::null_mut(),
            length,
            None,
            std::ptr::null(),
            0,
            length,
            kCMBlockBufferAssureMemoryNowFlag,
            NonNull::from(&mut block),
        );
        let block: CFRetained<CMBlockBuffer> = made(status, block)?;
        let bytes = NonNull::from(samples).cast::<c_void>();
        let status = CMBlockBuffer::replace_data_bytes(bytes, &block, 0, length);
        if status != 0 {
            return Err(failure(NOT_WRITTEN, None));
        }
        let status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            None,
            &block,
            format,
            samples.len() as isize / 2,
            to_media_frames(from),
            std::ptr::null(),
            NonNull::from(&mut piece),
        );
        made(status, piece)
    }
}

/// The time of a frame, to the frame.
fn to_media_frames(frame: i64) -> objc2_core_media::CMTime {
    objc2_core_media::CMTime {
        value: frame,
        timescale: RATE as i32,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// What a function has made.
///
/// # Safety
/// `object` must be null, or an object that the caller has to release.
unsafe fn made<T: objc2_core_foundation::Type>(
    status: i32,
    object: *mut T,
) -> AppResult<CFRetained<T>> {
    let object = NonNull::new(object).filter(|_| status == 0);
    // SAFETY: as the caller promises.
    object
        .map(|object| unsafe { CFRetained::from_raw(object) })
        .ok_or_else(|| AppError::Unavailable(format!("The sound can't be written ({status}).")))
}

/// What a file has in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Pictures,
    Sound,
}

/// A picture or a piece of sound that was read.
pub type Sample = Retained<CMSampleBuffer>;

/// A video file that is being read.
pub struct Reader {
    file: Retained<AVURLAsset>,
    pictures: Retained<AVAssetTrack>,
    sound: Option<Retained<AVAssetTrack>>,
    pub has_sound: bool,
    /// The part that is being read: its pictures, and its sound. Each has a reader of its own, so
    /// one never waits until the other is read, too.
    part: RefCell<(Option<Output>, Option<Output>)>,
}

/// One track in one part of a file.
struct Output {
    reader: Retained<AVAssetReader>,
    samples: Retained<AVAssetReaderTrackOutput>,
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = guarded(NOT_READ, || {
            // SAFETY: a plain call.
            unsafe { self.reader.cancelReading() };
            Ok(())
        });
    }
}

impl Reader {
    /// `_size`, that of its pictures, is in the file, too.
    pub fn open(path: &Path, _size: (u32, u32)) -> AppResult<Self> {
        let url = url_of(path)?;
        guarded(NOT_READ, || {
            // SAFETY: plain calls.
            let file = unsafe { AVURLAsset::initWithURL_options(AVURLAsset::alloc(), &url, None) };
            // SAFETY: names of kinds of media.
            let (video, audio) = unsafe { (AVMediaTypeVideo, AVMediaTypeAudio) };
            let pictures = track(&file, video)?.ok_or_else(|| failure(NOT_READ, None))?;
            let sound = track(&file, audio)?;
            Ok(Self {
                file,
                pictures,
                has_sound: sound.is_some(),
                sound,
                part: RefCell::default(),
            })
        })
    }

    /// Goes to the start of `part`, or somewhat before it.
    pub fn seek(&self, part: &Range<Time>) -> AppResult<()> {
        // SAFETY: the name of a setting.
        let format = unsafe { kCVPixelBufferPixelFormatTypeKey };
        let nv12 = settings(&[(
            Some(format.as_ref()),
            number(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
        )]);
        guarded(NOT_READ, || {
            let pictures = self.output(&self.pictures, &nv12, part)?;
            let sound = self
                .sound
                .as_ref()
                .map(|sound| self.output(sound, &samples(Samples::Whole), part))
                .transpose()?;
            *self.part.borrow_mut() = (Some(pictures), sound);
            Ok(())
        })
    }

    fn output(
        &self,
        track: &AVAssetTrack,
        settings: &Settings,
        part: &Range<Time>,
    ) -> AppResult<Output> {
        // The picture that shows at the start of the part may have come a while before it, if the
        // computer couldn't keep up.
        let start = (part.start - SECOND).max(0);
        // SAFETY: plain calls, in the order they are meant to come.
        unsafe {
            let end = part.end.checked_add(FRAME);
            let range = CMTimeRange {
                start: to_media(start, TICKS),
                duration: end.map_or(kCMTimePositiveInfinity, |end| to_media(end - start, TICKS)),
            };
            let asset: &AVAsset = &self.file;
            let reader = AVAssetReader::initWithAsset_error(AVAssetReader::alloc(), asset)
                .map_err(|err| failure(NOT_READ, Some(&err)))?;
            let samples = AVAssetReaderTrackOutput::initWithTrack_outputSettings(
                AVAssetReaderTrackOutput::alloc(),
                track,
                Some(settings),
            );
            // They are only read.
            samples.setAlwaysCopiesSampleData(false);
            if !reader.canAddOutput(&samples) {
                return Err(failure(NOT_READ, None));
            }
            reader.addOutput(&samples);
            reader.setTimeRange(range);
            if !reader.startReading() {
                return Err(failure(NOT_READ, reader.error().as_deref()));
            }
            Ok(Output { reader, samples })
        }
    }

    /// The next sample of a track, and from when until when it shows or is heard. None: that was
    /// all.
    pub fn next(&self, track: Track) -> AppResult<Option<(Sample, Range<Time>)>> {
        let part = self.part.borrow();
        let output = match track {
            Track::Pictures => &part.0,
            Track::Sound => &part.1,
        };
        let Some(Output { reader, samples }) = output else {
            return Ok(None);
        };
        guarded(NOT_READ, || loop {
            // SAFETY: plain calls.
            let sample = unsafe { samples.copyNextSampleBuffer() };
            let Some(sample) = sample else {
                // SAFETY: as above.
                let (status, err) = unsafe { (reader.status(), reader.error()) };
                return if status == AVAssetReaderStatus::Failed {
                    Err(failure(NOT_READ, err.as_deref()))
                } else {
                    Ok(None)
                };
            };
            // SAFETY: as above.
            let (at, length, is_empty) = unsafe {
                let is_empty = match track {
                    Track::Pictures => sample.image_buffer().is_none(),
                    Track::Sound => sample.num_samples() == 0,
                };
                (
                    sample.presentation_time_stamp(),
                    sample.duration(),
                    is_empty,
                )
            };
            // Without anything in it, it only marks a place in the file.
            if !is_empty && { at.flags }.contains(CMTimeFlags::Valid) {
                let at = from_media(at);
                let is_known = { length.flags }.contains(CMTimeFlags::Valid) && length.value > 0;
                let length = if is_known { from_media(length) } else { FRAME };
                return Ok(Some((sample, at..at + length)));
            }
        })
    }

    pub fn picture(&self, sample: &Sample) -> AppResult<Picture> {
        // SAFETY: a plain call.
        let buffer = unsafe { sample.image_buffer() };
        buffer
            .map(Picture::from)
            .ok_or_else(|| failure(NOT_READ, None))
    }

    /// The samples of a piece of sound: two for each moment, left and right.
    pub fn sound(&self, sample: &Sample) -> AppResult<Vec<i16>> {
        // SAFETY: the vector is as long as what is copied into it.
        unsafe {
            let block = sample
                .data_buffer()
                .ok_or_else(|| failure(NOT_READ, None))?;
            let mut samples = vec![0i16; block.data_length() / 2];
            if samples.is_empty() {
                return Ok(samples);
            }
            let to = NonNull::from(&mut samples[..]).cast::<c_void>();
            match block.copy_data_bytes(0, samples.len() * 2, to) {
                0 => Ok(samples),
                _ => Err(failure(NOT_READ, None)),
            }
        }
    }
}

/// The first track of a kind.
fn track(
    file: &AVURLAsset,
    media: Option<&'static AVMediaType>,
) -> AppResult<Option<Retained<AVAssetTrack>>> {
    let media = media.ok_or_else(|| failure(NOT_READ, None))?;
    let (sender, loaded) = mpsc::channel();
    let handler = RcBlock::new(
        move |tracks: *mut NSArray<AVAssetTrack>, err: *mut NSError| {
            // SAFETY: both are valid or null while the handler runs. The list never changes, so
            // another thread can have it.
            let tracks = unsafe { Retained::retain(tracks) };
            let _ = sender.send(tracks.ok_or_else(|| unsafe { reason(err) }));
        },
    );
    // SAFETY: a plain call; the system keeps the handler as long as it needs it.
    unsafe { file.loadTracksWithMediaType_completionHandler(media, &handler) };
    let tracks = wait_for(&loaded)?;
    Ok(tracks.firstObject())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::recorder::wait_for_encoder;

    #[test]
    fn sound_has_no_gaps() {
        let mut seam = Seam::default();
        assert_eq!(seam.join(0, &[1, 2, 3, 4]), (0, vec![1, 2, 3, 4]));
        // About where the last piece ended.
        assert_eq!(seam.join(3, &[5, 6]), (2, vec![5, 6]));
        assert_eq!(seam.join(1, &[7, 8]), (3, vec![7, 8]));
        // Later, and earlier.
        let (from, samples) = seam.join(1004, &[9, 9]);
        assert_eq!((from, samples.len()), (4, 2002));
        assert_eq!(samples[1998..], [0, 0, 9, 9]);
        let piece: Vec<i16> = (0..2000).collect();
        let (from, samples) = seam.join(505, &piece);
        assert_eq!((from, samples[0], samples.len()), (1005, 1000, 1000));
        assert!(seam.join(0, &[1, 1]).1.is_empty(), "all of it was there");
    }

    #[test]
    fn an_exception_is_an_error() {
        let path = std::env::temp_dir().join(format!("snapter-throws-{}.mp4", std::process::id()));
        let writer = Writer::create(&path, (320, 208), true).unwrap();
        let result = guarded(NOT_WRITTEN, || {
            // SAFETY: it's too late for that, which macOS tells with an exception.
            unsafe { writer.file.addInput(&writer.pictures) };
            Ok(())
        });
        assert!(result.is_err());
        drop(writer);
        assert!(!path.exists(), "an unfinished file goes");
    }

    /// The sound of a recording comes later than the pictures. The encoder must not wait for it.
    #[test]
    fn pictures_do_not_wait_for_their_sound() {
        const SECONDS: i64 = 30;
        const LATE: i64 = 15;
        let path = std::env::temp_dir().join(format!("snapter-late-{}.mp4", std::process::id()));
        let size = (320, 208);
        let writer = Writer::create(&path, size, true).unwrap();
        let picture = Picture::new(size, |to| to.fill(120)).unwrap();
        let frames = RATE / 30;
        for number in 0..SECONDS * 30 + LATE {
            let at = |number| number * SECOND / 30;
            if number < SECONDS * 30 {
                wait_for_encoder(&writer).unwrap();
                writer
                    .write_picture(&picture, at(number), SECOND / 30)
                    .unwrap();
            }
            if number >= LATE {
                let samples = vec![0; frames as usize * 2];
                writer.write_sound(&samples, at(number - LATE)).unwrap();
            }
        }
        writer.finish().unwrap();
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn what_is_not_a_video_cannot_be_read() {
        let path =
            std::env::temp_dir().join(format!("snapter-no-video-{}.mp4", std::process::id()));
        std::fs::write(&path, "nothing").unwrap();
        assert!(Reader::open(&path, (2, 2)).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(Reader::open(&path, (2, 2)).is_err());
    }
}
