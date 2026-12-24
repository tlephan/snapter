//! The sound of a recording: what the computer plays, the microphone, or both mixed.
//!
//! Each device is read on a thread of its own, which stamps what it gets with the time it was
//! heard. The recording puts it in its place by that time, so sound and picture stay together:
//! Windows sends nothing at all while nothing plays, and a device may start late or go away.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

use super::clock::{self, Clock, Time, SECOND};
use super::media::Com;
use crate::error::{AppError, AppResult};

/// Moments per second. At each there is a sample for the left and one for the right.
pub const RATE: i64 = 48_000;

/// Left and right, from -1 to 1.
type Frame = [f32; 2];

/// Sound this close to the end of what came before goes right behind it. The stamps are not
/// exact, and a gap of one sample can be heard.
const TOLERANCE: i64 = RATE / 20;
/// How long after it was heard sound is mixed. By then it has come from the devices.
pub const DELAY: Time = SECOND / 4;
/// Windows hands over what the computer plays before the speakers do, and a picture shows what was
/// on the screen a moment before. Without this, sound came too early, which is noticed much sooner
/// than sound that is late.
const PLAYED_LATER: Time = SECOND / 25;
const POLL: Duration = Duration::from_millis(10);
/// How often to look whether another device is the one in use, such as headphones just plugged in.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How long to wait for a device to open before the recording starts.
const PATIENCE: Duration = Duration::from_secs(3);

pub fn to_time(frames: i64) -> Time {
    frames * SECOND / RATE
}

pub fn to_frames(time: Time) -> i64 {
    time * RATE / SECOND
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// What the computer plays.
    Computer,
    Microphone,
}

impl Kind {
    /// The time in the video of a sound that Windows stamped with `at`.
    fn heard(self, at: Time) -> Time {
        match self {
            Self::Computer => at + PLAYED_LATER,
            Self::Microphone => at,
        }
    }
}

struct Packet {
    /// When its first frame was heard.
    at: Time,
    frames: Vec<Frame>,
}

type Packets = Arc<Mutex<Vec<Packet>>>;

/// A device that is being listened to.
pub struct Source {
    packets: Packets,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    track: Track,
}

impl Source {
    /// Fails if there is no such device, or Windows doesn't let us listen to it.
    pub fn open(kind: Kind) -> AppResult<Self> {
        let packets = Packets::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (opened, result) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("sound".into()).spawn({
            let (packets, stop) = (packets.clone(), stop.clone());
            move || {
                let com = Com::new();
                match com.and_then(|com| Device::open(kind).map(|device| (com, device))) {
                    Ok((_com, device)) => {
                        let _ = opened.send(Ok(()));
                        listen(kind, device, &packets, &stop);
                    }
                    Err(err) => {
                        let _ = opened.send(Err(err));
                    }
                }
            }
        })?;
        let source = Self {
            packets,
            stop,
            thread: Some(thread),
            track: Track::default(),
        };
        result
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| Err(AppError::Unavailable("The device doesn't answer.".into())))?;
        Ok(source)
    }

    /// Puts what was heard since the last time in its place in the recording.
    fn collect(&mut self, clock: &Clock) {
        let packets =
            std::mem::take(&mut *self.packets.lock().unwrap_or_else(PoisonError::into_inner));
        for packet in packets {
            if let Some(at) = clock.position(packet.at) {
                self.track.place(to_frames(at), packet.frames);
            }
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Not waited for if it is stuck: a device's driver may never answer.
        if let Some(thread) = self.thread.take().filter(JoinHandle::is_finished) {
            let _ = thread.join();
        }
    }
}

/// All sound of a recording, mixed.
#[derive(Default)]
pub struct Mixer {
    pub sources: Vec<Source>,
    /// Up to where it is mixed.
    done: i64,
}

impl Mixer {
    /// The sound from where the last call ended until `until`, as 16-bit samples, and where it
    /// begins. There is always as much as asked for: silence where nothing was heard.
    pub fn take(&mut self, clock: &Clock, until: Time) -> (Vec<i16>, Time) {
        let begin = self.done;
        let end = to_frames(until).max(begin);
        let mut mix = vec![Frame::default(); (end - begin) as usize];
        for source in &mut self.sources {
            source.collect(clock);
            source.track.add_to(&mut mix, begin);
        }
        self.done = end;
        let samples = mix.iter().flatten().map(|s| to_i16(*s)).collect();
        (samples, to_time(begin))
    }
}

fn to_i16(sample: f32) -> i16 {
    // Two loud sounds together can be louder than the most there is. NaN becomes 0.
    (sample * 32_767.0).round() as i16
}

/// The sound of one device, in its places in the recording.
#[derive(Default)]
struct Track {
    /// In order, none over another.
    pieces: Vec<(i64, Vec<Frame>)>,
    end: i64,
}

impl Track {
    fn place(&mut self, at: i64, mut frames: Vec<Frame>) {
        let mut at = if (at - self.end).abs() <= TOLERANCE {
            self.end
        } else {
            at
        };
        if at < self.end {
            // It was heard at the same time as what is there already. That can't be: the stamps
            // jumped. What came first stays.
            let known = ((self.end - at) as usize).min(frames.len());
            frames.drain(..known);
            at = self.end;
        }
        if frames.is_empty() {
            return;
        }
        self.end = at + frames.len() as i64;
        self.pieces.push((at, frames));
    }

    /// Adds what belongs into `mix`, which starts at `begin`, and lets go of it.
    fn add_to(&mut self, mix: &mut [Frame], begin: i64) {
        let end = begin + mix.len() as i64;
        for (at, frames) in &self.pieces {
            let skipped = (begin - at).max(0) as usize;
            let first = (at - begin).max(0) as usize;
            let places = mix.iter_mut().skip(first);
            for (to, from) in places.zip(frames.iter().skip(skipped)) {
                to[0] += from[0];
                to[1] += from[1];
            }
        }
        self.pieces
            .retain(|(at, frames)| at + frames.len() as i64 > end);
    }
}

struct Device {
    kind: Kind,
    id: String,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Device {
    /// The device in use now, already listening. COM must be set up on this thread.
    fn open(kind: Kind) -> AppResult<Self> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 2,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // Windows converts from what the device has.
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let flags = match kind {
            Kind::Computer => convert | AUDCLNT_STREAMFLAGS_LOOPBACK,
            Kind::Microphone => convert,
        };
        let device = current(kind)?;
        // SAFETY: `format` outlives the call it is given to.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                kind,
                id: id_of(&device)?,
                client,
                capture,
            })
        }
    }

    /// Takes everything that was heard since the last time.
    fn read(&self, packets: &Packets) -> windows::core::Result<()> {
        // SAFETY: Windows owns `count` frames of the format asked for at `data`, until they are
        // released.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture
                    .GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut at))?;
                let is = |flag: i32| flags & flag as u32 != 0;
                let frames = if is(AUDCLNT_BUFFERFLAGS_SILENT.0) || data.is_null() {
                    vec![Frame::default(); count as usize]
                } else {
                    std::slice::from_raw_parts(data.cast::<Frame>(), count as usize).to_vec()
                };
                self.capture.ReleaseBuffer(count)?;
                let at = if is(AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0) || at == 0 {
                    clock::now() - to_time(count.into())
                } else {
                    at as Time
                };
                packets
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Packet {
                        at: self.kind.heard(at),
                        frames,
                    });
            }
        }
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: a plain call.
        let _ = unsafe { self.client.Stop() };
    }
}

/// The device that Windows uses for this now.
fn current(kind: Kind) -> windows::core::Result<IMMDevice> {
    let flow = match kind {
        Kind::Computer => eRender,
        Kind::Microphone => eCapture,
    };
    // SAFETY: plain calls; COM is set up on the threads that get here.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(flow, eConsole)
    }
}

fn id_of(device: &IMMDevice) -> AppResult<String> {
    // SAFETY: the text is copied before it is freed.
    unsafe {
        let text = device.GetId()?;
        let id = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        id.map_err(|_| AppError::Unavailable("The device has no valid name.".into()))
    }
}

/// Reads the device until `stop`. If it goes away or the user switches to another one, goes on
/// with that; what was missed in between is silence.
fn listen(kind: Kind, device: Device, packets: &Packets, stop: &AtomicBool) {
    let mut device = Some(device);
    let mut looked = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        if let Some(Err(err)) = device.as_ref().map(|device| device.read(packets)) {
            log::info!("a sound device went away: {err}");
            device = None;
        }
        if looked.elapsed() >= LOOK_AGAIN {
            looked = Instant::now();
            let id = current(kind)
                .map_err(AppError::from)
                .and_then(|d| id_of(&d));
            let is_same = matches!((&id, &device), (Ok(id), Some(device)) if *id == device.id);
            if !is_same {
                device = Device::open(kind).ok();
            }
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(values: &[f32]) -> Vec<Frame> {
        values.iter().map(|v| [*v, -*v]).collect()
    }

    /// The left side of what a track has from `begin` on.
    fn heard(track: &mut Track, begin: i64, count: usize) -> Vec<f32> {
        let mut mix = vec![Frame::default(); count];
        track.add_to(&mut mix, begin);
        assert!(mix.iter().all(|[l, r]| *l == -*r));
        mix.iter().map(|f| f[0]).collect()
    }

    #[test]
    fn sound_goes_where_it_was_heard() {
        let mut track = Track::default();
        let late = TOLERANCE + 1;
        track.place(late, frames(&[0.1, 0.2, 0.3]));
        // The stamp is a little off: it follows without a gap, or a sound twice.
        track.place(late + 5, frames(&[0.4]));
        track.place(late + 1, frames(&[0.5]));
        let far = 3 * late;
        track.place(far, frames(&[0.6]));
        assert_eq!(heard(&mut track, late - 1, 3), [0.0, 0.1, 0.2]);
        assert_eq!(heard(&mut track, late + 2, 4), [0.3, 0.4, 0.5, 0.0]);
        assert_eq!(track.pieces.len(), 1, "what is mixed is let go of");
        assert_eq!(heard(&mut track, late + 6, 1), [0.0]);
        assert_eq!(heard(&mut track, far, 1), [0.6]);
        assert!(track.pieces.is_empty());
    }

    #[test]
    fn sound_from_the_same_time_is_not_heard_twice() {
        let mut track = Track::default();
        track.place(0, vec![[0.5, -0.5]; 3 * TOLERANCE as usize]);
        track.place(TOLERANCE, vec![[0.9, -0.9]; TOLERANCE as usize]);
        assert_eq!(track.end, 3 * TOLERANCE);
        track.place(TOLERANCE, vec![[0.9, -0.9]; 2 * TOLERANCE as usize + 1]);
        assert_eq!(track.end, 3 * TOLERANCE + 1);
        assert_eq!(heard(&mut track, 3 * TOLERANCE - 1, 3), [0.5, 0.9, 0.0]);
    }

    #[test]
    fn devices_are_mixed_and_pauses_left_out() {
        let source = |packets: Vec<(Time, f32)>| Source {
            packets: Arc::new(Mutex::new(
                packets
                    .into_iter()
                    .map(|(at, value)| Packet {
                        at,
                        frames: vec![[value; 2]; RATE as usize / 10],
                    })
                    .collect(),
            )),
            stop: Default::default(),
            thread: None,
            track: Track::default(),
        };
        let tenth = SECOND / 10;
        let mut clock = Clock::default();
        clock.run(0);
        clock.pause(2 * tenth);
        clock.run(5 * tenth);
        let mut mixer = Mixer {
            sources: vec![
                source(vec![(0, 0.5), (tenth, 0.25), (3 * tenth, 0.9)]),
                source(vec![(tenth, 0.25), (5 * tenth, 1.0)]),
            ],
            done: 0,
        };
        let (first, at) = mixer.take(&clock, tenth);
        assert_eq!((first.len() as i64, at), (RATE / 10 * 2, 0));
        assert!(first.iter().all(|s| *s == 16_384));
        let (rest, at) = mixer.take(&clock, 4 * tenth);
        assert_eq!((rest.len() as i64, at), (3 * RATE / 10 * 2, tenth));
        let part = |i: usize| rest[i * RATE as usize / 5 + 7];
        assert_eq!((part(0), part(1), part(2)), (16_384, 32_767, 0));
        assert!(mixer.take(&clock, tenth).0.is_empty(), "it never goes back");
    }

    #[test]
    fn sound_that_is_too_loud_is_cut_off() {
        assert_eq!(
            [1.7, -1.7, 0.0, f32::NAN].map(to_i16),
            [32_767, -32_768, 0, 0]
        );
    }

    #[test]
    fn what_the_computer_plays_is_heard_a_little_later() {
        assert_eq!(Kind::Computer.heard(0), to_time(RATE / 25));
        assert_eq!(Kind::Microphone.heard(7), 7);
    }

    #[test]
    fn frames_and_time_are_the_same_length() {
        assert_eq!((to_frames(SECOND), to_time(RATE)), (RATE, SECOND));
        assert_eq!(to_time(1), 208);
    }
}
