//! WASAPI process loopback that leaves out this process's tree (see the
//! parent module): activated asynchronously on the process-loopback virtual
//! device, then read on an event, each packet at its QPC position.
//!
//! Switched off ([`PROCESS_LOOPBACK_ENABLED`]): on the owner's Windows 10
//! 19045 machine a real activation and capture corrupted the process heap,
//! and the cause is not proven yet. No product path reaches this code while
//! it is off; `probing_and_a_capture_leave_the_process_sound` (ignored)
//! drives it by hand.

use std::{
    ptr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        mpsc::{SyncSender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, S_OK, WAIT_OBJECT_0},
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
            AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
            IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
            IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
            PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVE_FORMAT_PCM, WAVEFORMATEX,
        },
        System::{
            Com::{
                BLOB, COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx, CoUninitialize,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Threading::{
                CreateEventW, GetCurrentProcessId, INFINITE, SetEvent, WaitForMultipleObjects,
            },
            Variant::VT_BLOB,
        },
    },
    core::{IUnknown, Interface, PCWSTR},
};

use super::{SystemAudioError, SystemAudioSink, assembler::FrameAssembler};

/// Whether any product path may use process loopback: off until a
/// hands-on fix of the heap corruption seen on Windows 10 19045 (see the
/// module doc). While off, the probe answers no without touching the
/// system's audio, and no capture starts.
pub(super) const PROCESS_LOOPBACK_ENABLED: bool = false;

/// How long activating the capture may take before it counts as failed.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the system's capture buffer is, in 100 ns units: 20 ms, as in
/// Microsoft's ApplicationLoopback sample.
const BUFFER_DURATION_HNS: i64 = 200_000;
/// The format asked for, which the system converts to: 16-bit stereo PCM at
/// 48 kHz.
const CHANNELS: u16 = 2;
const SAMPLE_RATE_HZ: u32 = 48_000;
const BYTES_PER_SAMPLE: u16 = 2;

/// A Win32 event, closed when dropped.
struct Event(HANDLE);

// SAFETY: an event handle may be waited on, set and closed from any thread.
unsafe impl Send for Event {}
// SAFETY: as above; setting an event from two threads at once is allowed.
unsafe impl Sync for Event {}

impl Event {
    /// An auto-reset event, not set.
    fn new() -> Result<Self, SystemAudioError> {
        // SAFETY: no security attributes and no name; the handle is owned by
        // the returned value, which closes it.
        unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map(Self)
            .map_err(|_| SystemAudioError::Setup)
    }

    fn set(&self) {
        // SAFETY: the handle is open for as long as `self` lives.
        let _ = unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `Event::new` and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// This thread's membership of the multithreaded COM apartment, left when
/// dropped: declared before any COM object, so it is dropped after them.
///
/// The first entry also keeps the apartment itself alive for the rest of
/// the process (`CoIncrementMTAUsage`, never decremented): the system calls
/// the activation's handler back, and releases it, on threads of its own,
/// possibly after this thread left the apartment; without that, the last
/// thread to leave would tear the apartment down under them.
struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, SystemAudioError> {
        static KEPT: OnceLock<bool> = OnceLock::new();
        // SAFETY: no preconditions; the cookie is kept for good, never
        // decremented.
        let kept = *KEPT.get_or_init(|| unsafe { CoIncrementMTAUsage() }.is_ok());
        if !kept {
            return Err(SystemAudioError::Setup);
        }
        // SAFETY: called on a thread of this module's own, which leaves the
        // apartment when the guard drops.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map(|()| Self)
            .map_err(|_| SystemAudioError::Setup)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` of `enter`.
        unsafe { CoUninitialize() };
    }
}

/// The completion handler `ActivateAudioInterfaceAsync` calls back: a COM
/// object built by windows-rs's `#[implement]`, which counts its references
/// and frees it with the last one, and makes it agile -- it answers
/// `IAgileObject` and marshals through the free-threaded marshaler, as the
/// call requires. It only signals that the activation completed.
///
/// The call takes a reference of its own until it has called the handler
/// back, so dropping this side's reference on any path -- success, failure,
/// or a waiter that gave up before a late completion -- never frees the
/// object under the system; a late completion finds the channel's receiver
/// gone and signals nothing.
#[windows_core::implement(IActivateAudioInterfaceCompletionHandler)]
struct CompletionHandler {
    completed: Mutex<Option<SyncSender<()>>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for CompletionHandler_Impl {
    fn ActivateCompleted(
        &self,
        _operation: windows_core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows_core::Result<()> {
        let completed = self
            .completed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(completed) = completed {
            let _ = completed.try_send(());
        }
        Ok(())
    }
}

/// Activates and sets up a capture client of the process-loopback device
/// that leaves out this process's tree. Must run in the multithreaded
/// apartment.
fn activate() -> Result<IAudioClient, SystemAudioError> {
    let mut parameters = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                // SAFETY: no preconditions.
                TargetProcessId: unsafe { GetCurrentProcessId() },
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BLOB {
        cbSize: u32::try_from(size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>())
            .map_err(|_| SystemAudioError::Setup)?,
        pBlobData: ptr::from_mut(&mut parameters).cast::<u8>(),
    };
    // The blob points at `parameters` on this stack, which outlive the call
    // that copies them; the variant owns nothing, so it needs no clearing.
    let variant = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { blob },
            }),
        },
    };
    let client = activate_on(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, Some(&variant))?;
    initialize(&client)?;
    Ok(client)
}

/// An audio client activated on the device `path`, with the activation
/// parameters `parameters`, waiting for the asynchronous activation at most
/// [`ACTIVATION_TIMEOUT`]. Must run in the multithreaded apartment.
fn activate_on(
    path: PCWSTR,
    parameters: Option<&PROPVARIANT>,
) -> Result<IAudioClient, SystemAudioError> {
    let (completed, signal) = sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = CompletionHandler {
        completed: Mutex::new(Some(completed)),
    }
    .into();
    // SAFETY: `path` and `parameters` are valid for the call, which copies
    // what it keeps; the handler is a live COM object the call takes a
    // reference to, and the operation it returns is owned.
    let operation: IActivateAudioInterfaceAsyncOperation = unsafe {
        ActivateAudioInterfaceAsync(
            path,
            &IAudioClient::IID,
            parameters.map(ptr::from_ref),
            &handler,
        )
    }
    .map_err(|_| SystemAudioError::Unsupported)?;
    signal
        .recv_timeout(ACTIVATION_TIMEOUT)
        .map_err(|_| SystemAudioError::Setup)?;
    let mut result = S_OK;
    let mut activated: Option<IUnknown> = None;
    // SAFETY: the activation completed; both out pointers are valid, and the
    // interface written is owned by `activated`.
    unsafe { operation.GetActivateResult(&mut result, &mut activated) }
        .map_err(|_| SystemAudioError::Unsupported)?;
    result.ok().map_err(|_| SystemAudioError::Unsupported)?;
    activated
        .ok_or(SystemAudioError::Unsupported)?
        .cast::<IAudioClient>()
        .map_err(|_| SystemAudioError::Unsupported)
}

/// Sets `client` up as a shared-mode, event-driven loopback stream of 16-bit
/// stereo PCM at 48 kHz, which the system converts to.
fn initialize(client: &IAudioClient) -> Result<(), SystemAudioError> {
    let block_align = CHANNELS * BYTES_PER_SAMPLE;
    let format = WAVEFORMATEX {
        wFormatTag: u16::try_from(WAVE_FORMAT_PCM).map_err(|_| SystemAudioError::Setup)?,
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE_HZ,
        nAvgBytesPerSec: SAMPLE_RATE_HZ * u32::from(block_align),
        nBlockAlign: block_align,
        wBitsPerSample: BYTES_PER_SAMPLE * 8,
        cbSize: 0,
    };
    // SAFETY: the format outlives the call, which copies it.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            BUFFER_DURATION_HNS,
            0,
            &raw const format,
            None,
        )
    }
    .map_err(|_| SystemAudioError::Unsupported)
}

/// Sets a capture up and lets it go again: whether this system has process
/// loopback. Bounded by the activation's timeout. The product asks it only
/// while [`PROCESS_LOOPBACK_ENABLED`].
pub(super) fn probe() -> bool {
    let checked = thread::Builder::new()
        .name("hub-system-audio-probe".to_owned())
        .spawn(|| {
            let _apartment = Apartment::enter()?;
            activate().map(drop)
        });
    checked
        .ok()
        .and_then(|thread| thread.join().ok())
        .is_some_and(|result| result.is_ok())
}

/// A running capture: its thread, stopped by setting `stop` and joined, so
/// the capture is released and its events closed before the handle is gone.
pub(super) struct Capture {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Starts the capture thread and waits until it runs, or failed to.
    pub(super) fn start(sink: Box<dyn SystemAudioSink>) -> Result<Self, SystemAudioError> {
        let stop = Arc::new(Event::new()?);
        let (ready, started) = sync_channel(1);
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("hub-system-audio".to_owned())
            .spawn(move || run(&thread_stop, sink, &ready))
            .map_err(|_| SystemAudioError::Thread)?;
        match started.recv_timeout(ACTIVATION_TIMEOUT + Duration::from_secs(1)) {
            Ok(Ok(())) => Ok(Self {
                stop,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // A thread that answers late finds itself stopped; it ends
                // on its own once its activation gave up.
                stop.set();
                Err(SystemAudioError::Setup)
            }
        }
    }
}

impl Drop for Capture {
    /// Stops the thread and waits for it: it wakes at once, stops the
    /// client and releases everything it holds.
    fn drop(&mut self) {
        self.stop.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The capture thread: sets the capture up, says whether it runs, then
/// reads it until `stop` is set, the sink refuses a frame or the capture
/// fails, which ends it quietly: the share goes on without sound. Every COM
/// object is released, and the apartment left, on the way out, whichever
/// way.
fn run(
    stop: &Event,
    mut sink: Box<dyn SystemAudioSink>,
    ready: &SyncSender<Result<(), SystemAudioError>>,
) {
    let apartment = match Apartment::enter() {
        Ok(apartment) => apartment,
        Err(error) => {
            let _ = ready.try_send(Err(error));
            return;
        }
    };
    let (client, capture, packets) = match start_capture() {
        Ok(running) => running,
        Err(error) => {
            let _ = ready.try_send(Err(error));
            return;
        }
    };
    // Nobody waits any more when the start was given up: stop at once.
    if ready.try_send(Ok(())).is_ok() {
        let _ = read(stop, &packets, &capture, sink.as_mut());
    }
    // SAFETY: the client was started by `start_capture`.
    let _ = unsafe { client.Stop() };
    drop((capture, client, packets));
    drop(apartment);
}

/// Activates the capture, points it at an event and starts it. The event is
/// made first, so on every early return the client, dropped first, is
/// released before the event it was given is closed.
fn start_capture() -> Result<(IAudioClient, IAudioCaptureClient, Event), SystemAudioError> {
    let packets = Event::new()?;
    let client = activate()?;
    // SAFETY: the event outlives the client, which is stopped and dropped
    // before it.
    unsafe { client.SetEventHandle(packets.0) }.map_err(|_| SystemAudioError::Setup)?;
    // SAFETY: an initialized client.
    let capture = unsafe { client.GetService::<IAudioCaptureClient>() }
        .map_err(|_| SystemAudioError::Setup)?;
    // SAFETY: as above.
    unsafe { client.Start() }.map_err(|_| SystemAudioError::Setup)?;
    Ok((client, capture, packets))
}

/// Reads the capture's packets as its event signals them, until `stop` is
/// set or the sink refuses a frame. `Err` when the capture fails.
fn read(
    stop: &Event,
    packets: &Event,
    capture: &IAudioCaptureClient,
    sink: &mut dyn SystemAudioSink,
) -> Result<(), SystemAudioError> {
    let started = Instant::now();
    let mut assembler = FrameAssembler::default();
    loop {
        // SAFETY: both handles are open for the whole loop.
        let woken = unsafe { WaitForMultipleObjects(&[stop.0, packets.0], false, INFINITE) };
        if woken == WAIT_OBJECT_0 {
            return Ok(());
        }
        if woken.0 != WAIT_OBJECT_0.0 + 1 {
            return Err(SystemAudioError::Setup);
        }
        loop {
            // SAFETY: a started capture client.
            let waiting =
                unsafe { capture.GetNextPacketSize() }.map_err(|_| SystemAudioError::Setup)?;
            if waiting == 0 {
                break;
            }
            let mut data: *mut u8 = ptr::null_mut();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            let mut position = 0_u64;
            // SAFETY: every out pointer is valid; the buffer is released
            // below before the next is taken.
            unsafe {
                capture.GetBuffer(
                    &mut data,
                    &mut frames,
                    &mut flags,
                    None,
                    Some(&raw mut position),
                )
            }
            .map_err(|_| SystemAudioError::Setup)?;
            let count = usize::try_from(frames).unwrap_or(0) * usize::from(CHANNELS);
            let samples: Vec<i16> = if flags & silent_flag() != 0 || data.is_null() {
                vec![0; count]
            } else {
                // SAFETY: the buffer holds `frames` frames of the format
                // asked for, two bytes a sample, until it is released;
                // bytes are read, so no alignment is assumed.
                let bytes = unsafe {
                    std::slice::from_raw_parts(data, count * usize::from(BYTES_PER_SAMPLE))
                };
                bytes
                    .chunks_exact(2)
                    .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                    .collect()
            };
            // SAFETY: releases what `GetBuffer` handed out, whole.
            unsafe { capture.ReleaseBuffer(frames) }.map_err(|_| SystemAudioError::Setup)?;
            // The QPC position is in 100 ns units; without one, the packet
            // follows on from the last.
            let at_us = if flags & timestamp_error_flag() == 0 && position != 0 {
                position / 10
            } else {
                assembler.expected_us().unwrap_or_else(|| {
                    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
                })
            };
            if !assembler.push(&samples, at_us, sink) {
                return Ok(());
            }
        }
    }
}

const fn silent_flag() -> u32 {
    AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned()
}

const fn timestamp_error_flag() -> u32 {
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0.cast_unsigned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemAudioFrame;

    /// Activation on a device that does not exist fails on the whole
    /// asynchronous path -- the call itself, or its completion with a failed
    /// result -- and releases the handler, the operation and the apartment
    /// each time.
    #[test]
    fn activating_a_device_that_does_not_exist_fails_cleanly_every_time() {
        let apartment = Apartment::enter().expect("the multithreaded apartment");
        for _ in 0..16 {
            assert!(activate_on(windows_core::w!("hub-no-such-audio-device"), None).is_err());
        }
        drop(apartment);
    }

    /// The system's own answer on whatever this machine has: the same when
    /// asked twice, and where it is yes, a capture that starts is stopped by
    /// its sink and by its drop.
    #[test]
    #[ignore = "a real process-loopback activation and capture corrupted the heap on Windows 10 \
                19045; run by hand while fixing it (PROCESS_LOOPBACK_ENABLED is off)"]
    fn probing_and_a_capture_leave_the_process_sound() {
        let supported = probe();
        assert_eq!(probe(), supported);
        if supported {
            let capture = Capture::start(Box::new(|_frame: SystemAudioFrame| false))
                .expect("a capture starts where the probe said yes");
            drop(capture);
        }
    }
}
