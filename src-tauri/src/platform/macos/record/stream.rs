//! What ScreenCaptureKit hands over while it runs: the pictures of a screen, or what the computer
//! plays.

use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamErrorCode,
    SCStreamOutput, SCStreamOutputType,
};

use super::super::screen::{reason, wait_for};
use super::failure;
use crate::error::AppResult;

/// How long it may take to stop. What comes after that is ignored.
const STOPPING: Duration = Duration::from_secs(2);

/// Why a stream is over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The user stopped it in the menu bar, where macOS shows that the screen is recorded.
    ByUser,
    /// With what macOS says about it.
    Broke(String),
}

type Take = Box<dyn Fn(&CMSampleBuffer) + Send + Sync>;

struct Listener {
    take: Take,
    end: Arc<Mutex<Option<End>>>,
}

define_class!(
    // SAFETY: a plain object can be subclassed, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "SnapterStreamListener"]
    #[ivars = Listener]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _: &SCStream, sample: &CMSampleBuffer, _: SCStreamOutputType) {
            (self.ivars().take)(sample);
        }
    }

    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _: &SCStream, err: &NSError) {
            let end = if err.code() == SCStreamErrorCode::UserStopped.0 {
                End::ByUser
            } else {
                End::Broke(err.localizedDescription().to_string())
            };
            log::info!("a stream ended: {end:?}");
            let mut known = self
                .ivars()
                .end
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            known.get_or_insert(end);
        }
    }
);

impl Output {
    fn new(listener: Listener) -> Retained<Self> {
        let this = Self::alloc().set_ivars(listener);
        // SAFETY: the initializer of a plain object.
        unsafe { msg_send![super(this), init] }
    }
}

/// Runs until it is dropped, or ends by itself.
pub struct Stream {
    stream: Retained<SCStream>,
    end: Arc<Mutex<Option<End>>>,
    /// The stream doesn't keep it.
    _output: Retained<Output>,
}

impl Stream {
    /// `take` gets what comes, on a thread of the system.
    pub fn open(
        filter: &SCContentFilter,
        config: &SCStreamConfiguration,
        kind: SCStreamOutputType,
        take: impl Fn(&CMSampleBuffer) + Send + Sync + 'static,
    ) -> AppResult<Self> {
        let end = Arc::default();
        let output = Output::new(Listener {
            take: Box::new(take),
            end: Arc::clone(&end),
        });
        let queue = DispatchQueue::new("com.tlephan.snapter.stream", DispatchQueueAttr::SERIAL);
        let (sender, started) = mpsc::channel();
        let handler = RcBlock::new(move |err: *mut NSError| {
            let result = if err.is_null() {
                Ok(())
            } else {
                // SAFETY: an error, as it isn't null.
                Err(unsafe { reason(err) })
            };
            let _ = sender.send(result);
        });
        // SAFETY: plain calls. The output outlives the stream.
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                filter,
                config,
                Some(ProtocolObject::from_ref(&*output)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    kind,
                    Some(&queue),
                )
                .map_err(|err| failure("The screen can't be recorded", Some(&err)))?;
            stream.startCaptureWithCompletionHandler(Some(&handler));
            stream
        };
        let stream = Self {
            stream,
            end,
            _output: output,
        };
        // If it fails, it is stopped: it may start later.
        wait_for(&started)?;
        Ok(stream)
    }

    pub fn end(&self) -> Option<End> {
        let end = self.end.lock().unwrap_or_else(PoisonError::into_inner);
        end.clone()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.end().is_some() {
            return;
        }
        let (sender, stopped) = mpsc::channel();
        let handler = RcBlock::new(move |_: *mut NSError| {
            let _ = sender.send(());
        });
        // SAFETY: a plain call; the system keeps the handler as long as it needs it.
        unsafe {
            self.stream.stopCaptureWithCompletionHandler(Some(&handler));
        }
        let _ = stopped.recv_timeout(STOPPING);
    }
}
