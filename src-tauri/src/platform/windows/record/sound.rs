//! What the computer plays and the microphone hears, from WASAPI.

use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};

use super::now;
use crate::error::{AppError, AppResult};
use crate::record::clock::{Time, SECOND};
use crate::record::sound::{to_time, Frame, Kind, RATE};

/// The device in use, being listened to.
pub struct Device {
    kind: Kind,
    id: String,
    /// Kept to ask which device is in use, every second.
    devices: IMMDeviceEnumerator,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Device {
    /// The device in use now, already listening. COM must be set up on this thread.
    pub fn open(kind: Kind) -> AppResult<Self> {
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
        // SAFETY: a plain call; COM is set up on the threads that get here.
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let device = current(&devices, kind)?;
        // SAFETY: `format` outlives the call it is given to.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                kind,
                id: id_of(&device)?,
                devices,
                client,
                capture,
            })
        }
    }

    /// Whether Windows still uses this one. It doesn't after headphones were plugged in, say.
    pub fn is_current(&self) -> bool {
        let id = current(&self.devices, self.kind)
            .map_err(AppError::from)
            .and_then(|d| id_of(&d));
        id.is_ok_and(|id| id == self.id)
    }

    /// Hands over everything that was heard since the last time, with the time of its first frame.
    /// Fails if the device went away.
    pub fn read(&self, hear: &mut impl FnMut(Time, Vec<Frame>)) -> AppResult<()> {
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
                    now() - to_time(count.into())
                } else {
                    at as Time
                };
                hear(at, frames);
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
fn current(devices: &IMMDeviceEnumerator, kind: Kind) -> windows::core::Result<IMMDevice> {
    let flow = match kind {
        Kind::Computer => eRender,
        Kind::Microphone => eCapture,
    };
    // SAFETY: a plain call.
    unsafe { devices.GetDefaultAudioEndpoint(flow, eConsole) }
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
