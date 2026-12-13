//! ScreenCaptureKit and VideoToolbox: the native capture's platform on macOS
//! (see the parent module).
//!
//! ## The picker
//!
//! `SCContentSharingPicker` (macOS 14) is the system's own picker. The
//! person's choice in it is the consent for a stream of the content filter it
//! returns. It is shown on the main thread for one kind of source -- a display
//! or a window -- and answers through an observer ([`PickerObserver`]). One
//! pick is open at a time; the app lock closes it as cancelled.
//!
//! ## The capture
//!
//! One `SCStream` per capture, at the plan's size and frame rate, in the
//! hardware encoder's 4:2:0 format, without sound: a picker's display stream
//! gets silence for its sound on macOS 26 without the Screen Recording
//! permission, so a share's sound comes from a Core Audio tap
//! (`hub_audio_platform::SystemAudioCapture`, as on Windows). Its pictures
//! arrive on a serial dispatch queue of the
//! capture's own (`stream.rs`), where everything that touches the
//! encoder runs: each picture is encoded there, paced to the share's frame
//! rate; a keyframe request encodes the last picture again; a new rate is
//! applied. VideoToolbox's hardware H.264 encoder -- High profile at the
//! preset's level, real time, no frame reordering, no periodic keyframes --
//! hands each frame back as AVCC, which goes on as Annex B (`encoder.rs`,
//! [`super::annex_b`]).
//!
//! ## Lifetimes
//!
//! - `MacCapture` owns the stream, its output object, its queue and the
//!   state its callbacks share. Its drop marks the capture stopped, so every
//!   callback still to come does nothing, asks the stream to stop, and hands
//!   the stream and the output object to that stop's completion, which
//!   releases them once the stream stopped. The encoder is closed on the
//!   queue, after every callback already on it. A drop never waits.
//! - The output object is the stream's output and its delegate. The stream
//!   holds neither strongly enough to rely on, so the capture holds the
//!   object until the stream stopped.
//! - The encoder's output block holds the shared state weakly: that state
//!   holds the encoder, which holds the block.
//! - The picker's observer lives while its pick is open: the picker holds
//!   observers weakly.

use hub_core::sync::LockExt;
use std::{
    ptr::NonNull,
    sync::{Arc, Mutex, MutexGuard},
};

use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, DefinedClass, Message, available, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_core_foundation::{CFDictionary, CFString, CFType};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCContentSharingPicker, SCContentSharingPickerConfiguration,
    SCContentSharingPickerMode, SCContentSharingPickerObserver, SCShareableContentStyle, SCStream,
    SCStreamErrorCode,
};
use tokio::sync::oneshot;

use super::{
    BoxFuture, CaptureConfig, CaptureFailure, CapturePlatform, CaptureSink, PickOutcome,
    PickedSource, RunningCapture, SurfaceDto,
};
use stream::MacCapture;

mod encoder;
mod stream;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock_unpoisoned()
}

/// The native capture on this Mac: macOS 14 and later, whose system picker
/// it needs.
pub(super) fn platform() -> Option<Arc<dyn CapturePlatform>> {
    if available!(macos = 14.0) {
        Some(Arc::new(MacPlatform::default()))
    } else {
        None
    }
}

/// `time` in microseconds; 0 for a time that is not one.
fn micros(time: CMTime) -> u64 {
    // SAFETY: CMTimeGetSeconds reads a plain value.
    let seconds = unsafe { time.seconds() };
    if seconds.is_finite() && seconds > 0.0 {
        // Host times are far below `u64::MAX` microseconds.
        (seconds * 1_000_000.0) as u64
    } else {
        0
    }
}

/// `micros` microseconds as a time.
fn time_of(micros: u64) -> CMTime {
    // SAFETY: CMTimeMake builds a plain value.
    unsafe { CMTime::new(i64::try_from(micros).unwrap_or(i64::MAX), 1_000_000) }
}

/// The value under `key` in the first attachment dictionary of `sample`.
///
/// # Safety
///
/// `key` must be a CFString (or a toll-free bridged NSString).
unsafe fn first_attachment(sample: &CMSampleBuffer, key: *const CFString) -> Option<&CFType> {
    // SAFETY: reads the attachments of a valid sample buffer without making
    // them; the array lives as long as the sample buffer.
    let attachments = unsafe { sample.sample_attachments_array(false) }?;
    if attachments.is_empty() {
        return None;
    }
    // SAFETY: index 0 exists. Each entry of a sample attachments array is a
    // dictionary owned by the array, which `sample` keeps alive.
    let dictionary = unsafe { &*attachments.value_at_index(0).cast::<CFDictionary>() };
    // SAFETY: `key` is a CFString, as the caller promises; the value, if
    // any, is a CF object owned by the dictionary.
    let value = unsafe { dictionary.value(key.cast()) };
    let value = NonNull::new(value.cast_mut())?;
    // SAFETY: as above; the dictionary outlives this borrow through `sample`.
    Some(unsafe { value.cast::<CFType>().as_ref() })
}

// -- The picker --

/// What the picker's observer tells.
enum PickerAnswer {
    Picked(PickedSource),
    Cancelled,
    Failed(CaptureFailure),
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // implements no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "HubScreenSharePickerObserver"]
    #[ivars = Mutex<Option<oneshot::Sender<PickerAnswer>>>]
    struct PickerObserver;

    // SAFETY: NSObject's protocol, which NSObject implements.
    unsafe impl NSObjectProtocol for PickerObserver {}

    // SAFETY: each method's selector and argument types are the protocol's,
    // as ScreenCaptureKit declares them; the picker may call them on any
    // thread, and they only touch the observer's mutex.
    unsafe impl SCContentSharingPickerObserver for PickerObserver {
        #[unsafe(method(contentSharingPicker:didCancelForStream:))]
        fn did_cancel(&self, _picker: &SCContentSharingPicker, _stream: Option<&SCStream>) {
            self.answer(PickerAnswer::Cancelled);
        }

        #[unsafe(method(contentSharingPicker:didUpdateWithFilter:forStream:))]
        fn did_update(
            &self,
            _picker: &SCContentSharingPicker,
            filter: &SCContentFilter,
            _stream: Option<&SCStream>,
        ) {
            self.answer(PickerAnswer::Picked(picked_source(filter)));
        }

        #[unsafe(method(contentSharingPickerStartDidFailWithError:))]
        fn did_fail(&self, error: &NSError) {
            self.answer(PickerAnswer::Failed(failure_of(error)));
        }
    }
);

impl PickerObserver {
    fn new(reply: oneshot::Sender<PickerAnswer>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Mutex::new(Some(reply)));
        // SAFETY: NSObject's `init` on a freshly allocated instance.
        unsafe { msg_send![super(this), init] }
    }

    /// The first answer goes to the pick; any later one is dropped.
    fn answer(&self, answer: PickerAnswer) {
        if let Some(reply) = lock(self.ivars()).take() {
            let _ = reply.send(answer);
        }
    }
}

/// A content filter the picker returned.
struct ContentFilter(Retained<SCContentFilter>);

// SAFETY: SCContentFilter is an immutable value object once made: this app
// only reads it and hands it to SCStream, which takes it on any thread.
unsafe impl Send for ContentFilter {}
// SAFETY: as above.
unsafe impl Sync for ContentFilter {}

/// The source a picked filter describes, with its size in pixels.
fn picked_source(filter: &SCContentFilter) -> PickedSource {
    // SAFETY: reads the properties of the valid filter the picker handed in.
    let (style, rect, scale) = unsafe {
        (
            filter.style(),
            filter.contentRect(),
            filter.pointPixelScale(),
        )
    };
    let pixels = |points: f64| -> u32 {
        // Clamped into `u32`; a display or window is far smaller.
        (points * f64::from(scale))
            .round()
            .clamp(1.0, f64::from(u32::MAX)) as u32
    };
    let window = style == SCShareableContentStyle::Window;
    PickedSource {
        title: String::new(),
        number: None,
        surface: if window {
            SurfaceDto::Window
        } else {
            SurfaceDto::Monitor
        },
        width: pixels(rect.size.width),
        height: pixels(rect.size.height),
        // A display filter names no display: the overlay finds the monitor
        // of this pixel size and scale.
        monitor: (!window).then(|| super::MonitorBounds {
            position: None,
            width: pixels(rect.size.width),
            height: pixels(rect.size.height),
            scale_milli: Some((f64::from(scale) * 1_000.0).round().clamp(1.0, 100_000.0) as u32),
        }),
        // The filter stays retained as long as the share may capture it.
        content: Arc::new(ContentFilter(filter.retain())),
    }
}

/// A missing Screen Recording permission, or another failure.
fn failure_of(error: &NSError) -> CaptureFailure {
    if error.code() == SCStreamErrorCode::UserDeclined.0 {
        CaptureFailure::Denied
    } else {
        CaptureFailure::Failed
    }
}

/// The open pick: its number and its observer.
#[derive(Default)]
struct Picks {
    open: Option<(u64, Retained<PickerObserver>)>,
    next: u64,
}

/// Closes the open pick -- the one numbered `serial`, or any for `None` --
/// as cancelled, and takes its observer off the picker on the main thread,
/// in the order Apple's sample does. On macOS 26 the system's picker stays
/// on screen even so -- Control Center owns it, and it outlives Hub quitting
/// -- until the person closes it; with the observer gone, nothing they pick
/// in it is captured.
fn close_pick(picks: &Mutex<Picks>, serial: Option<u64>) {
    let open = {
        let mut picks = lock(picks);
        let matches = picks
            .open
            .as_ref()
            .is_some_and(|(open, _)| serial.is_none_or(|serial| *open == serial));
        if matches { picks.open.take() } else { None }
    };
    let Some((_, observer)) = open else {
        return;
    };
    observer.answer(PickerAnswer::Cancelled);
    DispatchQueue::main().exec_async(move || {
        // SAFETY: the shared picker is used on the main thread, as the
        // system's UI is. The observer was added there and lives until this
        // closure, which owns it, ends.
        unsafe {
            let picker = SCContentSharingPicker::sharedPicker();
            picker.setActive(false);
            picker.removeObserver(ProtocolObject::from_ref(&*observer));
        }
    });
}

#[derive(Default)]
struct MacPlatform {
    picks: Arc<Mutex<Picks>>,
}

impl CapturePlatform for MacPlatform {
    fn pick(&self, surface: SurfaceDto) -> BoxFuture<Result<PickOutcome, CaptureFailure>> {
        // One pick at a time: one still open is closed first.
        close_pick(&self.picks, None);
        let (reply, answer) = oneshot::channel();
        let observer = PickerObserver::new(reply);
        let serial = {
            let mut picks = lock(&self.picks);
            picks.next += 1;
            let serial = picks.next;
            // The observer's only state is a mutex, so objc2 lets it be
            // answered and released on any thread.
            picks.open = Some((serial, observer.clone()));
            serial
        };
        let (mode, style) = match surface {
            SurfaceDto::Monitor => (
                SCContentSharingPickerMode::SingleDisplay,
                SCShareableContentStyle::Display,
            ),
            SurfaceDto::Window => (
                SCContentSharingPickerMode::SingleWindow,
                SCShareableContentStyle::Window,
            ),
        };
        DispatchQueue::main().exec_async(move || {
            // SAFETY: the shared picker and its configuration are used on the
            // main thread. The picker holds the observer weakly; the open
            // pick holds it until `close_pick` takes it off again.
            unsafe {
                let picker = SCContentSharingPicker::sharedPicker();
                let configuration = SCContentSharingPickerConfiguration::new();
                configuration.setAllowedPickerModes(mode);
                configuration.setAllowsChangingSelectedContent(false);
                picker.setDefaultConfiguration(&configuration);
                picker.addObserver(ProtocolObject::from_ref(&*observer));
                picker.setActive(true);
                picker.presentPickerUsingContentStyle(style);
            }
        });
        let picks = Arc::clone(&self.picks);
        Box::pin(async move {
            let answer = answer.await.unwrap_or(PickerAnswer::Cancelled);
            close_pick(&picks, Some(serial));
            match answer {
                PickerAnswer::Picked(source) => Ok(PickOutcome::Picked(source)),
                PickerAnswer::Cancelled => Ok(PickOutcome::Cancelled),
                PickerAnswer::Failed(failure) => Err(failure),
            }
        })
    }

    fn cancel_pick(&self) {
        close_pick(&self.picks, None);
    }

    fn start(
        &self,
        source: &PickedSource,
        config: CaptureConfig,
        sink: Arc<dyn CaptureSink>,
    ) -> BoxFuture<Result<Box<dyn RunningCapture>, CaptureFailure>> {
        let filter = Arc::clone(&source.content).downcast::<ContentFilter>();
        let window = source.surface == SurfaceDto::Window;
        Box::pin(async move {
            let filter = filter.map_err(|_| CaptureFailure::Failed)?;
            let (capture, started) = MacCapture::start(&filter.0, config, sink, window)?;
            match started.await {
                Ok(Ok(())) => Ok(Box::new(capture) as Box<dyn RunningCapture>),
                Ok(Err(failure)) => Err(failure),
                Err(_) => Err(CaptureFailure::Failed),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use objc2_foundation::NSObject as Stand;
    use objc2_screen_capture_kit::SCStreamErrorDomain;

    use super::*;

    fn stream_error(code: SCStreamErrorCode) -> Retained<NSError> {
        // SAFETY: ScreenCaptureKit's constant error domain, alive for the
        // process; no user info.
        unsafe { NSError::errorWithDomain_code_userInfo(SCStreamErrorDomain, code.0, None) }
    }

    #[test]
    fn the_picker_observer_takes_the_pickers_calls_and_answers_once() {
        let (reply, mut answer) = oneshot::channel();
        // Making the observer registers its class, which checks in a debug
        // build that every selector is one of the protocol's.
        let observer = PickerObserver::new(reply);
        let error = stream_error(SCStreamErrorCode::UserDeclined);
        // SAFETY: the selector the picker calls when it cannot start, with an
        // error valid for the call.
        let () =
            unsafe { msg_send![&*observer, contentSharingPickerStartDidFailWithError: &*error] };
        let picker = Stand::new();
        // SAFETY: the selector the picker calls when the person closes it; the
        // observer reads neither argument, so a plain object stands in for
        // the picker, and the stream is nil as for a new pick.
        let () = unsafe {
            msg_send![
                &*observer,
                contentSharingPicker: &*picker,
                didCancelForStream: std::ptr::null::<SCStream>()
            ]
        };
        match answer.try_recv() {
            Ok(PickerAnswer::Failed(CaptureFailure::Denied)) => {}
            _ => panic!("the first answer is the refusal"),
        }
    }

    #[test]
    fn a_refused_permission_is_told_apart_from_other_failures() {
        assert_eq!(
            failure_of(&stream_error(SCStreamErrorCode::UserDeclined)),
            CaptureFailure::Denied
        );
        assert_eq!(
            failure_of(&stream_error(SCStreamErrorCode::FailedToStart)),
            CaptureFailure::Failed
        );
    }

    #[test]
    fn times_go_to_microseconds_and_back() {
        assert_eq!(micros(time_of(1_234_567)), 1_234_567);
        // SAFETY: CoreMedia's constant, a plain value.
        assert_eq!(micros(unsafe { objc2_core_media::kCMTimeInvalid }), 0);
    }
}
