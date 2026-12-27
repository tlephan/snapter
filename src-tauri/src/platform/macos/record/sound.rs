//! What the computer plays, from ScreenCaptureKit, and what the microphone hears, from AVFoundation:
//! until macOS 15, ScreenCaptureKit has no microphone.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureAudioDataOutput, AVCaptureAudioDataOutputSampleBufferDelegate,
    AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput, AVCaptureSession,
    AVMediaType, AVMediaTypeAudio,
};
use objc2_core_audio_types::{
    kAudioFormatFlagIsFloat, kAudioFormatLinearPCM, AudioBuffer, AudioBufferList,
};
use objc2_core_foundation::CFRetained;
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMBlockBuffer, CMClock, CMSampleBuffer,
    CMSyncConvertTime,
};
use objc2_foundation::{NSBundle, NSString};
use objc2_screen_capture_kit::{SCStreamConfiguration, SCStreamOutputType};

use super::super::screen::{filter_for, places_of, screen_under_pointer};
use super::media::{samples, Samples};
use super::stream::{End, Stream};
use super::{failure, from_media, to_media};
use crate::error::{AppError, AppResult};
use crate::record::clock::{Time, SECOND};
use crate::record::sound::{Frame, Kind, RATE};

/// Pieces of sound, with the time of the first frame of each.
type Heard = Arc<Mutex<Vec<(Time, Vec<Frame>)>>>;

/// The device in use, being listened to.
pub struct Device {
    heard: Heard,
    source: Source,
}

enum Source {
    Computer(Stream),
    Microphone(Microphone),
}

impl Device {
    pub fn open(kind: Kind) -> AppResult<Self> {
        let heard = Heard::default();
        let keep = {
            let heard = Arc::clone(&heard);
            move |at: Time, frames: Vec<Frame>| {
                let mut heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
                heard.push((at, frames));
            }
        };
        let source = autoreleasepool(|_| match kind {
            Kind::Computer => computer(keep).map(Source::Computer),
            Kind::Microphone => Microphone::open(keep).map(Source::Microphone),
        })?;
        Ok(Self { heard, source })
    }

    /// Whether macOS still uses this one. It doesn't after headphones were plugged in, say. What
    /// the computer plays is one stream, wherever it plays.
    pub fn is_current(&self) -> bool {
        match &self.source {
            Source::Computer(_) => true,
            Source::Microphone(microphone) => microphone.is_current(),
        }
    }

    /// Hands over everything that was heard since the last time, with the time of its first frame.
    /// Fails if the device went away.
    pub fn read(&self, hear: &mut impl FnMut(Time, Vec<Frame>)) -> AppResult<()> {
        let heard = std::mem::take(&mut *self.heard.lock().unwrap_or_else(PoisonError::into_inner));
        for (at, frames) in heard {
            hear(at, frames);
        }
        let gone = match &self.source {
            // If the user stopped it, there won't be another one.
            Source::Computer(stream) => match stream.end() {
                Some(End::Broke(why)) => Some(why),
                Some(End::ByUser) | None => None,
            },
            // SAFETY: a plain call.
            Source::Microphone(microphone) => (!unsafe { microphone.session.isRunning() })
                .then(|| "The microphone doesn't answer.".into()),
        };
        gone.map_or(Ok(()), |why| Err(AppError::Unavailable(why)))
    }
}

/// A stream without its pictures. macOS mixes what all programs play, whichever screen it is for.
fn computer(hear: impl Fn(Time, Vec<Frame>) + Send + Sync + 'static) -> AppResult<Stream> {
    let filter = filter_for(&places_of(screen_under_pointer())?[0])?;
    // SAFETY: plain calls.
    let config = unsafe {
        let config = SCStreamConfiguration::new();
        config.setCapturesAudio(true);
        config.setSampleRate(RATE as isize);
        config.setChannelCount(2);
        // It makes them anyway: as few and as small as it can.
        config.setWidth(2);
        config.setHeight(2);
        config.setMinimumFrameInterval(to_media(SECOND, 1));
        config
    };
    Stream::open(&filter, &config, SCStreamOutputType::Audio, move |sample| {
        if let Some(frames) = frames_of(sample) {
            // SAFETY: a plain call.
            hear(
                from_media(unsafe { sample.presentation_time_stamp() }),
                frames,
            );
        }
    })
}

/// Asks the user whether Snapter may use the microphone, if they never were. It comes with the
/// answer, but nothing waits for it.
pub fn ask_for_microphone() {
    let Some(media) = audio() else {
        return;
    };
    // SAFETY: plain calls. Without this text in its Info.plist, macOS would end the app.
    unsafe {
        let is_open = AVCaptureDevice::authorizationStatusForMediaType(media)
            == AVAuthorizationStatus::NotDetermined;
        let why = NSString::from_str("NSMicrophoneUsageDescription");
        let can_ask = NSBundle::mainBundle()
            .objectForInfoDictionaryKey(&why)
            .is_some();
        if is_open && can_ask {
            let answer = RcBlock::new(|yes: Bool| {
                log::info!("the microphone is allowed: {}", yes.as_bool());
            });
            AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &answer);
        }
    }
}

fn audio() -> Option<&'static AVMediaType> {
    // SAFETY: the name of a kind of media.
    unsafe { AVMediaTypeAudio }
}

struct Microphone {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureAudioDataOutput>,
    /// The output doesn't keep it.
    _ear: Retained<Ear>,
    id: Retained<NSString>,
}

impl Microphone {
    /// Fails if the user doesn't allow it: macOS would send silence.
    fn open(hear: impl Fn(Time, Vec<Frame>) + Send + Sync + 'static) -> AppResult<Self> {
        let refused = |why: &str| AppError::Unavailable(why.into());
        let media = audio().ok_or_else(|| refused("There is no sound."))?;
        // SAFETY: plain calls. The delegate outlives the session (see `drop`).
        unsafe {
            if AVCaptureDevice::authorizationStatusForMediaType(media)
                != AVAuthorizationStatus::Authorized
            {
                return Err(refused("The microphone isn't allowed."));
            }
            let device = AVCaptureDevice::defaultDeviceWithMediaType(media)
                .ok_or_else(|| refused("There is no microphone."))?;
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|err| failure("The microphone can't be used", Some(&err)))?;
            let output = AVCaptureAudioDataOutput::new();
            output.setAudioSettings(Some(&samples(Samples::Float)));
            let session = AVCaptureSession::new();
            if !session.canAddInput(&input) || !session.canAddOutput(&output) {
                return Err(refused("The microphone can't be used."));
            }
            session.addInput(&input);
            session.addOutput(&output);
            let ear = Ear::new(Box::new(hear), session.synchronizationClock());
            let queue =
                DispatchQueue::new("com.tlephan.snapter.microphone", DispatchQueueAttr::SERIAL);
            output
                .setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*ear)), Some(&queue));
            let microphone = Self {
                session,
                output,
                _ear: ear,
                id: device.uniqueID(),
            };
            microphone.session.startRunning();
            if !microphone.session.isRunning() {
                return Err(refused("The microphone doesn't start."));
            }
            Ok(microphone)
        }
    }

    fn is_current(&self) -> bool {
        autoreleasepool(|_| {
            // SAFETY: plain calls.
            let now = audio().and_then(|media| unsafe {
                Some(AVCaptureDevice::defaultDeviceWithMediaType(media)?.uniqueID())
            });
            now.is_some_and(|id| id == self.id)
        })
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        // SAFETY: plain calls. After them, nothing asks for the delegate any more.
        unsafe {
            self.session.stopRunning();
            self.output.setSampleBufferDelegate_queue(None, None);
        }
    }
}

struct Listener {
    hear: Box<dyn Fn(Time, Vec<Frame>) + Send + Sync>,
    /// What the stamps are of, if that isn't the clock of `now`.
    clock: Option<Retained<CMClock>>,
}

define_class!(
    // SAFETY: a plain object can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "SnapterMicrophoneListener"]
    #[ivars = Listener]
    struct Ear;

    unsafe impl NSObjectProtocol for Ear {}

    unsafe impl AVCaptureAudioDataOutputSampleBufferDelegate for Ear {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _: &AVCaptureConnection,
        ) {
            let Listener { hear, clock } = self.ivars();
            // SAFETY: plain calls, with clocks that are there.
            let at = unsafe {
                let at = sample.presentation_time_stamp();
                match clock {
                    Some(clock) => CMSyncConvertTime(at, clock, &CMClock::host_time_clock()),
                    None => at,
                }
            };
            if let Some(frames) = frames_of(sample) {
                hear(from_media(at), frames);
            }
        }
    }
);

impl Ear {
    fn new(
        hear: Box<dyn Fn(Time, Vec<Frame>) + Send + Sync>,
        clock: Option<Retained<CMClock>>,
    ) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Listener { hear, clock });
        // SAFETY: the initializer of a plain object.
        unsafe { msg_send![super(this), init] }
    }
}

/// The frames in a piece of sound. None: it isn't what was asked for, or there is nothing in it.
fn frames_of(sample: &CMSampleBuffer) -> Option<Vec<Frame>> {
    // SAFETY: the format is one of sound, and valid as long as its description.
    unsafe {
        let format = sample.format_description()?;
        let about = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        let is_known = about.mFormatID == kAudioFormatLinearPCM
            && about.mFormatFlags & kAudioFormatFlagIsFloat != 0
            && about.mBitsPerChannel == 32
            && about.mSampleRate == RATE as f64;
        if !is_known {
            return None;
        }
    }
    let mut size = 0;
    // SAFETY: only asks for the size.
    unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            &mut size,
            std::ptr::null_mut(),
            0,
            None,
            None,
            0,
            std::ptr::null_mut(),
        );
    }
    if size < size_of::<AudioBufferList>() {
        return None;
    }
    // As numbers of 64 bits, so it starts where a list may.
    let mut room = vec![0u64; size.div_ceil(8)];
    let list: *mut AudioBufferList = room.as_mut_ptr().cast();
    let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
    // SAFETY: the list has room for `size` bytes. Afterwards there are as many buffers in it as it
    // says, and `block`, which is ours to release, keeps their bytes until the end of this.
    unsafe {
        let status = sample.audio_buffer_list_with_retained_block_buffer(
            std::ptr::null_mut(),
            list,
            size,
            None,
            None,
            0,
            &mut block,
        );
        let _block = CFRetained::from_raw(NonNull::new(block)?);
        if status != 0 {
            return None;
        }
        let first = (&raw const (*list).mBuffers).cast::<AudioBuffer>();
        let buffers = std::slice::from_raw_parts(first, (*list).mNumberBuffers as usize);
        let buffers: Vec<(usize, &[u8])> = buffers
            .iter()
            .filter(|buffer| !buffer.mData.is_null())
            .map(|buffer| {
                let bytes = std::slice::from_raw_parts(
                    buffer.mData.cast::<u8>().cast_const(),
                    buffer.mDataByteSize as usize,
                );
                (buffer.mNumberChannels as usize, bytes)
            })
            .collect();
        Some(interleave(&buffers)).filter(|frames| !frames.is_empty())
    }
}

/// Left and right of each moment. A buffer has one channel, or several with their samples side by
/// side. With only one channel, it is heard on both sides.
fn interleave(buffers: &[(usize, &[u8])]) -> Vec<Frame> {
    let channels: Vec<(&[u8], usize, usize)> = buffers
        .iter()
        .flat_map(|(count, bytes)| (0..*count).map(move |at| (*bytes, at, *count)))
        .collect();
    let Some(left) = channels.first() else {
        return Vec::new();
    };
    let right = channels.get(1).unwrap_or(left);
    let samples = |(bytes, at, count): &(&[u8], usize, usize)| {
        let samples = bytes.chunks_exact(4).skip(*at).step_by(*count);
        samples
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect::<Vec<f32>>()
    };
    let (left, right) = (samples(left), samples(right));
    left.into_iter()
        .zip(right)
        .map(|(left, right)| [left, right])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(samples: &[f32]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn every_layout_becomes_left_and_right() {
        let (left, right) = (bytes(&[0.1, 0.2, 0.3]), bytes(&[-0.1, -0.2, -0.3]));
        let expected = vec![[0.1, -0.1], [0.2, -0.2], [0.3, -0.3]];
        assert_eq!(interleave(&[(1, &left), (1, &right)]), expected);
        let both = bytes(&[0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
        assert_eq!(interleave(&[(2, &both)]), expected);
        // One channel is heard on both sides, and of many the first two.
        assert_eq!(interleave(&[(1, &left)])[2], [0.3, 0.3]);
        let three = bytes(&[0.1, -0.1, 9.0, 0.2, -0.2, 9.0]);
        assert_eq!(interleave(&[(3, &three)]), expected[..2]);
        assert!(interleave(&[]).is_empty());
        assert!(interleave(&[(0, &left)]).is_empty());
    }
}
