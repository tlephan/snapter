//! Writes and reads MP4 files with Media Foundation, the part of Windows that knows video: H.264
//! for the picture and AAC for the sound, which everything can play.
//!
//! Its libraries are loaded when they are first needed. Linked the usual way, Snapter wouldn't
//! even start on an N edition of Windows, which comes without them.

use std::ffi::c_void;
use std::fs;
use std::mem::transmute;
use std::path::Path;
use std::sync::OnceLock;

use windows::core::{s, w, Interface, GUID, HRESULT, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Media::MediaFoundation::{
    eAVEncH264VProfile_High, CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    ICodecAPI, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSinkWriter,
    IMFSourceReader, MFAudioFormat_AAC, MFAudioFormat_PCM, MFMediaType_Audio, MFMediaType_Video,
    MFNominalRange_16_235, MFTranscodeContainerType_MPEG4, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT709, MFSTARTUP_LITE, MF_E_INVALIDMEDIATYPE,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_SINK_WRITER_STATISTICS, MF_TRANSCODE_CONTAINERTYPE, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Variant::VARIANT;

use super::clock::{Time, SECOND};
use super::sound;
use crate::error::{AppError, AppResult};

/// Pictures per second. Enough for everything on a screen but games.
pub const FPS: i64 = 30;
/// How long one picture shows.
pub const FRAME: Time = SECOND / FPS;
/// Bits for each pixel of each picture. The encoder uses far fewer while little moves.
const BITS_PER_PIXEL: f64 = 0.1;
/// 160 kbit/s: the most that Windows' AAC encoder does below 192.
const SOUND_BYTES_PER_SECOND: u32 = 20_000;

type Made = *mut *mut c_void;

type Found = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(Made, u32) -> HRESULT;
type Create = unsafe extern "system" fn(Made) -> HRESULT;
type CreateBuffer = unsafe extern "system" fn(u32, Made) -> HRESULT;
type CreateWriter = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, Made) -> HRESULT;
type CreateReader = unsafe extern "system" fn(PCWSTR, *mut c_void, Made) -> HRESULT;

/// The functions of `mfplat.dll` and `mfreadwrite.dll` that are used here.
struct Api {
    create_attributes: CreateAttributes,
    create_media_type: Create,
    create_sample: Create,
    create_buffer: CreateBuffer,
    create_writer: CreateWriter,
    create_reader: CreateReader,
}

impl Api {
    fn load() -> Option<Self> {
        // SAFETY: each function has the signature that Windows documents under its name (mfapi.h
        // and mfreadwrite.h), and the libraries stay loaded. MFStartup comes before the others,
        // and is never undone: that is only needed before a library is unloaded.
        unsafe {
            let library =
                |name| LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).inspect_err(log);
            let platform = library(w!("mfplat.dll")).ok()?;
            let files = library(w!("mfreadwrite.dll")).ok()?;
            let startup = transmute::<Found, Startup>(find(platform, s!("MFStartup"))?);
            startup(MF_VERSION, MFSTARTUP_LITE)
                .ok()
                .inspect_err(log)
                .ok()?;
            Some(Self {
                create_attributes: transmute::<Found, CreateAttributes>(find(
                    platform,
                    s!("MFCreateAttributes"),
                )?),
                create_media_type: transmute::<Found, Create>(find(
                    platform,
                    s!("MFCreateMediaType"),
                )?),
                create_sample: transmute::<Found, Create>(find(platform, s!("MFCreateSample"))?),
                create_buffer: transmute::<Found, CreateBuffer>(find(
                    platform,
                    s!("MFCreateMemoryBuffer"),
                )?),
                create_writer: transmute::<Found, CreateWriter>(find(
                    files,
                    s!("MFCreateSinkWriterFromURL"),
                )?),
                create_reader: transmute::<Found, CreateReader>(find(
                    files,
                    s!("MFCreateSourceReaderFromURL"),
                )?),
            })
        }
    }
}

fn log(err: &windows::core::Error) {
    log::warn!("Windows' video functions are not available: {err}");
}

/// # Safety
/// `library` must be loaded.
unsafe fn find(library: HMODULE, name: PCSTR) -> Option<Found> {
    // SAFETY: as the caller promises, and the name is part of the program.
    unsafe { GetProcAddress(library, name) }
}

fn api() -> AppResult<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(Api::load).as_ref().ok_or_else(|| {
        AppError::Unavailable(
            "Windows can't record video on this computer. An N edition of Windows needs the \
             Media Feature Pack: Windows Settings → System → Optional features."
                .into(),
        )
    })
}

/// Whether Windows has what recording needs.
pub fn check() -> AppResult<()> {
    api().map(|_| ())
}

/// COM on this thread, for as long as this lives.
pub struct Com;

impl Com {
    pub fn new() -> AppResult<Self> {
        // SAFETY: undone in `drop`. The threads that use this are ours and have no COM yet.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: set up in `new`, on this thread.
        unsafe { CoUninitialize() };
    }
}

/// Runs a function that makes an object.
fn made<T: Interface>(make: impl FnOnce(Made) -> HRESULT) -> windows::core::Result<T> {
    let mut object = std::ptr::null_mut();
    make(&mut object).ok()?;
    if object.is_null() {
        return Err(windows::core::Error::empty());
    }
    // SAFETY: the function succeeded, so this is an object of the kind it makes, and it is ours.
    Ok(unsafe { T::from_raw(object) })
}

fn attributes() -> AppResult<IMFAttributes> {
    let api = api()?;
    // SAFETY: a plain call.
    Ok(made(|to| unsafe { (api.create_attributes)(to, 4) })?)
}

fn media_type(major: &GUID, sub: &GUID) -> AppResult<IMFMediaType> {
    let api = api()?;
    // SAFETY: plain calls on an object of ours.
    unsafe {
        let media: IMFMediaType = made(|to| (api.create_media_type)(to))?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        media.SetGUID(&MF_MT_SUBTYPE, sub)?;
        Ok(media)
    }
}

/// Two numbers in one attribute: a size or a fraction.
fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

fn video_type(sub: &GUID, (width, height): (u32, u32)) -> AppResult<IMFMediaType> {
    let media = media_type(&MFMediaType_Video, sub)?;
    // SAFETY: plain calls on an object of ours.
    unsafe {
        media.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        media.SetUINT64(&MF_MT_FRAME_RATE, pair(FPS as u32, 1))?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        // The colors as `nv12.rs` makes them. Players guess if it isn't said.
        media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    }
    Ok(media)
}

fn sound_type(sub: &GUID) -> AppResult<IMFMediaType> {
    let media = media_type(&MFMediaType_Audio, sub)?;
    // SAFETY: plain calls on an object of ours.
    unsafe {
        media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sound::RATE as u32)?;
        media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
    }
    Ok(media)
}

/// The sound as it is written and read: 16-bit samples.
pub fn pcm_type() -> AppResult<IMFMediaType> {
    let media = sound_type(&MFAudioFormat_PCM)?;
    // SAFETY: plain calls on an object of ours.
    unsafe {
        media.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
        media.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sound::RATE as u32 * 4)?;
        media.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    }
    Ok(media)
}

pub fn nv12_type(size: (u32, u32)) -> AppResult<IMFMediaType> {
    let media = video_type(&MFVideoFormat_NV12, size)?;
    // SAFETY: plain calls on an object of ours.
    unsafe {
        media.SetUINT32(&MF_MT_DEFAULT_STRIDE, size.0)?;
        media.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    }
    Ok(media)
}

pub fn open_reader(path: &Path) -> AppResult<IMFSourceReader> {
    let api = api()?;
    let url = HSTRING::from(path.as_os_str());
    // SAFETY: the path outlives the call.
    Ok(made(|to| unsafe {
        (api.create_reader)(PCWSTR(url.as_ptr()), std::ptr::null_mut(), to)
    })?)
}

/// Memory of Media Foundation's, with bytes in it.
#[derive(Clone)]
pub struct Buffer(IMFMediaBuffer);

impl Buffer {
    /// `fill` gets `length` bytes to write to.
    pub fn new(length: usize, fill: impl FnOnce(&mut [u8])) -> AppResult<Self> {
        // Media Foundation counts in 32 bits. Cut off, the memory would be shorter than `length`.
        let size = u32::try_from(length)
            .map_err(|_| AppError::Unavailable("There is too much to write at once.".into()))?;
        let api = api()?;
        // SAFETY: the memory is ours alone until it is unlocked, and `length` bytes long.
        unsafe {
            let buffer: IMFMediaBuffer = made(|to| (api.create_buffer)(size, to))?;
            let mut bytes = std::ptr::null_mut();
            buffer.Lock(&mut bytes, None, None)?;
            std::ptr::write_bytes(bytes, 0, length);
            fill(std::slice::from_raw_parts_mut(bytes, length));
            buffer.Unlock()?;
            buffer.SetCurrentLength(size)?;
            Ok(Self(buffer))
        }
    }
}

/// A video file that is being written.
pub struct Writer {
    file: IMFSinkWriter,
    video: u32,
    sound: Option<u32>,
}

impl Writer {
    pub fn create(path: &Path, size: (u32, u32), with_sound: bool) -> AppResult<Self> {
        match Self::start(path, size, with_sound, true) {
            Err(err) => {
                // Not every graphics driver takes every size.
                log::warn!("the graphics card can't encode this video ({err}); the processor will");
                let _ = fs::remove_file(path);
                Self::start(path, size, with_sound, false)
            }
            started => started,
        }
    }

    /// `create` with the encoder of the graphics card, if it has one, or with Windows' own.
    pub fn start(
        path: &Path,
        size: (u32, u32),
        with_sound: bool,
        by_hardware: bool,
    ) -> AppResult<Self> {
        let api = api()?;
        let options = attributes()?;
        let url = HSTRING::from(path.as_os_str());
        // SAFETY: calls on objects of ours, with locals that outlive them.
        unsafe {
            options.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            options.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, by_hardware.into())?;
            // Otherwise a write waits when the picture gets ahead of the sound or the other way
            // round. Both come from one thread here, so it would wait forever. `backlog` tells
            // when the encoder can't keep up.
            options.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let file: IMFSinkWriter = made(|to| {
                (api.create_writer)(
                    PCWSTR(url.as_ptr()),
                    std::ptr::null_mut(),
                    options.as_raw(),
                    to,
                )
            })?;

            let media = video_type(&MFVideoFormat_H264, size)?;
            media.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(size))?;
            media.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let video = file.AddStream(&media)?;
            // No picture may build on a later one. The encoder would have to wait for that one, and
            // Windows' own then makes the whole video start a picture late.
            let in_order = attributes()?;
            in_order.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            let pictures = nv12_type(size)?;
            file.SetInputMediaType(video, &pictures, &in_order)
                .or_else(|err| {
                    log::info!("the encoder chooses its own order of pictures: {err}");
                    file.SetInputMediaType(video, &pictures, None)
                })?;
            set_distance_of_key_frames(&file, video);

            let sound = if with_sound {
                let media = sound_type(&MFAudioFormat_AAC)?;
                media.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SOUND_BYTES_PER_SECOND)?;
                let sound = file.AddStream(&media)?;
                file.SetInputMediaType(sound, &pcm_type()?, None)?;
                Some(sound)
            } else {
                None
            };
            file.BeginWriting()?;
            Ok(Self { file, video, sound })
        }
    }

    pub fn write_picture(&self, nv12: &Buffer, at: Time, length: Time) -> AppResult<()> {
        self.write(self.video, nv12, at, length)
    }

    /// `pcm` has two samples, left and right, for each moment.
    pub fn write_sound(&self, pcm: &[i16], at: Time) -> AppResult<()> {
        let (Some(stream), false) = (self.sound, pcm.is_empty()) else {
            return Ok(());
        };
        let buffer = Buffer::new(size_of_val(pcm), |to| {
            for (to, sample) in to.chunks_exact_mut(2).zip(pcm) {
                to.copy_from_slice(&sample.to_le_bytes());
            }
        })?;
        self.write(stream, &buffer, at, sound::to_time(pcm.len() as i64 / 2))
    }

    fn write(&self, stream: u32, buffer: &Buffer, at: Time, length: Time) -> AppResult<()> {
        let api = api()?;
        // SAFETY: calls on objects of ours.
        unsafe {
            let sample: IMFSample = made(|to| (api.create_sample)(to))?;
            sample.AddBuffer(&buffer.0)?;
            sample.SetSampleTime(at)?;
            // The sound encoder divides by it.
            sample.SetSampleDuration(length.max(1))?;
            self.file.WriteSample(stream, &sample)?;
        }
        Ok(())
    }

    /// How many pictures wait to be encoded.
    pub fn backlog(&self) -> u64 {
        let mut numbers = MF_SINK_WRITER_STATISTICS {
            cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
            ..Default::default()
        };
        // SAFETY: a local of the size it says.
        match unsafe { self.file.GetStatistics(self.video, &mut numbers) } {
            Ok(()) => numbers
                .qwNumSamplesReceived
                .saturating_sub(numbers.qwNumSamplesEncoded),
            Err(_) => 0,
        }
    }

    /// Encodes what waits and completes the file. Without this, nothing can play it.
    pub fn finish(self) -> AppResult<()> {
        // SAFETY: a plain call. Nothing is written after it.
        unsafe { self.file.Finalize()? };
        Ok(())
    }
}

/// A picture that doesn't build on the ones before it, every two seconds: that is where a player
/// starts when the user jumps. Encoders have their own idea of the distance, some of ten seconds.
fn set_distance_of_key_frames(file: &IMFSinkWriter, stream: u32) {
    // SAFETY: calls on objects of ours, with locals that outlive them.
    let result = unsafe {
        made::<ICodecAPI>(|to| {
            let result = file.GetServiceForStream(stream, &GUID::zeroed(), &ICodecAPI::IID, to);
            result.map_or_else(|err| err.code(), |()| HRESULT(0))
        })
        .and_then(|codec| codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(2 * FPS as u32)))
    };
    if let Err(err) = result {
        log::info!("the encoder chooses its own key frames: {err}");
    }
}

fn bitrate((width, height): (u32, u32)) -> u32 {
    let bits = f64::from(width) * f64::from(height) * FPS as f64 * BITS_PER_PIXEL;
    bits.clamp(1_500_000.0, 40_000_000.0) as u32
}

/// The size of the pictures of a type, and the bytes of one of their rows.
pub fn layout_of(media: &IMFMediaType) -> AppResult<(usize, usize, usize)> {
    // SAFETY: plain calls.
    let (size, stride) = unsafe {
        (
            media.GetUINT64(&MF_MT_FRAME_SIZE)?,
            media.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok(),
        )
    };
    let (width, height) = ((size >> 32) as usize, (size & 0xffff_ffff) as usize);
    let stride = stride.map_or(width, |s| s as i32 as usize);
    if stride < width || height == 0 {
        return Err(windows::core::Error::from(MF_E_INVALIDMEDIATYPE).into());
    }
    Ok((width, height, stride))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_videos_get_more_bits() {
        assert_eq!(bitrate((1920, 1080)), 6_220_800);
        assert_eq!(bitrate((160, 160)), 1_500_000);
        assert!(bitrate((3840, 2160)) < 40_000_000);
    }

    #[test]
    fn memory_is_never_shorter_than_asked_for() {
        let filled = Buffer::new(u32::MAX as usize + 1, |_| panic!("there is no such memory"));
        assert!(filled.is_err());
    }

    #[test]
    fn two_numbers_go_into_one_attribute() {
        assert_eq!(pair(1920, 1080), 1920 << 32 | 1080);
    }
}
