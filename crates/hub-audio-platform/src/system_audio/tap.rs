//! macOS: what the system plays, from a Core Audio process tap of every
//! process but this one (macOS 14.2 and later; see the parent module). The
//! echo canceller's tap ([`Scope::Whole`]) leaves out none.
//!
//! - The tap leaves out this process, which plays the call's voices, so a
//!   viewer never hears itself again. The page's own sounds play from
//!   WebKit's processes, which a tap cannot tell from another app's, and are
//!   captured.
//! - The tap is the only member of a private aggregate device, as Apple's
//!   sample makes it: no output device joins, so neither a device's
//!   microphone nor a Bluetooth headset's hands-free mode ever comes into
//!   it. The aggregate must show exactly one input stream, the tap's, and an
//!   IO cycle whose buffers are not laid out as that stream is dropped.
//! - The device's IO block runs inside its IO cycle, so it only copies the
//!   samples into a lock-free ring: anything slower there makes every app's
//!   sound crackle.
//! - A thread of this module's own wakes when samples arrive, resamples to
//!   48 kHz where the tap's stream runs at another rate, and cuts 20 ms
//!   frames on a clock that starts with the tap and moves with its samples.
//!   The rate is the aggregate's input stream's, at which the IO block runs,
//!   read from that stream's format.
//! - A change of that format -- its rate follows the output device's -- sets
//!   the tap up again. Failed opens back off for at most six attempts, then
//!   report blocked and stop; restarting capture starts a new attempt budget.
//! - The first tap asks the person once for "System Audio Recording Only"
//!   (`NSAudioCaptureUsageDescription` in the app's Info.plist), and its
//!   start waits on the answer. So a capture starts its thread and returns at
//!   once: the share goes live, and its sound comes when the tap does. A stop
//!   waits for the thread [`STOP_WAIT`] at most; one held by the prompt
//!   tears its tap down by itself once the prompt is answered, and hands
//!   nothing on. Refused or taken back, the tap delivers silence, which a
//!   share does not send: silence for [`BLOCKED_AFTER`] while another
//!   process plays is told to the sink ([`SystemAudioSink::sound_blocked`]),
//!   once until sound comes again. No public call reads that permission.
//!
//! The symbols are macOS 14.2's: the app links Core Audio weakly, and
//! nothing here runs before [`probe`] said yes.

use std::{
    ffi::{CStr, c_void},
    mem::MaybeUninit,
    ptr::{self, NonNull},
    slice,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use block2::RcBlock;
use hub_audio::{SAMPLE_RATE_HZ, STREAM_AUDIO_CHANNELS};
use objc2::{AnyThread, available};
use objc2_core_audio::{
    AudioConvertHostTimeToNanos, AudioDeviceCreateIOProcIDWithBlock, AudioDeviceDestroyIOProcID,
    AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, AudioGetCurrentHostTime,
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap,
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector,
    CATapDescription, kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
    kAudioAggregateDeviceUIDKey, kAudioDevicePropertyStreams,
    kAudioHardwarePropertyProcessObjectList, kAudioHardwarePropertyTranslatePIDToProcessObject,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeInput, kAudioObjectSystemObject, kAudioObjectUnknown,
    kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID,
    kAudioStreamPropertyVirtualFormat, kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey,
    kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString, NSUUID};

use super::{Scope, SystemAudioError, SystemAudioSink, assembler::FrameAssembler};
use crate::{callback_ring::CallbackRing, resampler::MonoResampler};

#[path = "tap_listeners.rs"]
mod listeners;

/// How often the thread drains the ring.
const DRAIN_EVERY: Duration = Duration::from_millis(10);
/// The ring holds about a second of stereo, at up to 96 kHz.
const RING_SAMPLES: usize = 96_000 * STREAM_AUDIO_CHANNELS;
/// The IO block copies this many frames at a time, from its stack.
const COPY_FRAMES: usize = 256;
/// How long the tap may hear nothing while another process plays before the
/// sink is told its sound looks blocked.
const BLOCKED_AFTER: Duration = Duration::from_secs(10);
/// How long a stop waits for the thread, which a pending permission prompt
/// may hold.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// The system object, which answers the hardware's properties.
#[allow(clippy::cast_sign_loss)]
const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// Whether this macOS has process taps.
pub(super) fn probe() -> bool {
    available!(macos = 14.2)
}

/// A running capture: its thread, stopped by setting `stop` and joined, so
/// the tap and its device are gone before the handle is.
pub(super) struct Capture {
    stop: Arc<AtomicBool>,
    /// Closed once the thread ended.
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Capture {
    /// Starts the capture thread, which sets the tap up: this returns at
    /// once, as the tap's first start waits on the person's permission.
    pub(super) fn start(sink: Box<dyn SystemAudioSink>) -> Result<Self, SystemAudioError> {
        Self::start_scope(sink, Scope::Others)
    }

    /// As [`Self::start`], of everything the system plays.
    pub(super) fn start_whole(sink: Box<dyn SystemAudioSink>) -> Result<Self, SystemAudioError> {
        Self::start_scope(sink, Scope::Whole)
    }

    fn start_scope(sink: Box<dyn SystemAudioSink>, scope: Scope) -> Result<Self, SystemAudioError> {
        if !probe() {
            return Err(SystemAudioError::Unsupported);
        }
        Self::start_with(
            sink,
            SystemTaps {
                scope,
                changes: listeners::Changes::default(),
            },
        )
    }

    fn start_with<T: Taps + Send + 'static>(
        sink: Box<dyn SystemAudioSink>,
        taps: T,
    ) -> Result<Self, SystemAudioError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ended, done) = sync_channel::<()>(1);
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("hub-system-audio".to_owned())
            .spawn(move || {
                run(&thread_stop, sink, taps);
                drop(ended);
            })
            .map_err(|_| SystemAudioError::Thread)?;
        Ok(Self {
            stop,
            done,
            thread: Some(thread),
        })
    }
}

impl Drop for Capture {
    /// Stops the thread and waits for it, within one drain, to tear the tap
    /// down; one a pending permission prompt holds is left to end by itself.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
        let ended = matches!(
            self.done.recv_timeout(STOP_WAIT),
            Err(RecvTimeoutError::Disconnected) | Ok(())
        );
        if let Some(thread) = self.thread.take()
            && ended
        {
            let _ = thread.join();
        }
    }
}

/// What a tap's IO block delivers: its layout and its rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InputFormat {
    layout: Layout,
    rate_hz: u32,
}

/// The taps the capture thread sets up: the system's ([`SystemTaps`]), or a
/// fake in the tests.
trait Taps {
    type Tap;
    type Watch;
    /// What the taps take, and so how it is handed on.
    fn scope(&self) -> Scope;
    fn watch(&self) -> Result<Self::Watch, SystemAudioError>;
    fn refresh(&self, watch: &mut Self::Watch);
    fn changed(&self) -> bool;
    /// Sets a tap up, its IO feeding `ring`; what it delivers.
    fn open(
        &mut self,
        ring: &Arc<CallbackRing>,
    ) -> Result<(Self::Tap, InputFormat), SystemAudioError>;
    /// What `tap` delivers now; `None` once it cannot say.
    fn format(&self, tap: &Self::Tap) -> Option<InputFormat>;
    /// Whether another process plays sound now.
    fn others_playing(&self) -> bool;
}

/// The system's process taps.
struct SystemTaps {
    scope: Scope,
    changes: listeners::Changes,
}

impl Taps for SystemTaps {
    type Tap = TapStream;
    type Watch = listeners::Processes;

    fn scope(&self) -> Scope {
        self.scope
    }

    fn watch(&self) -> Result<Self::Watch, SystemAudioError> {
        listeners::Processes::new(&self.changes)
    }
    fn refresh(&self, watch: &mut Self::Watch) {
        watch.refresh(&self.changes);
    }
    fn changed(&self) -> bool {
        self.changes.take()
    }

    fn open(
        &mut self,
        ring: &Arc<CallbackRing>,
    ) -> Result<(TapStream, InputFormat), SystemAudioError> {
        let stream = TapStream::open(ring, self.scope, &self.changes)?;
        let format = stream.format;
        Ok((stream, format))
    }

    fn format(&self, tap: &TapStream) -> Option<InputFormat> {
        input_format(tap.input)
    }

    fn others_playing(&self) -> bool {
        let own = own_pid();
        let processes = objects(
            SYSTEM_OBJECT,
            kAudioHardwarePropertyProcessObjectList,
            kAudioObjectPropertyScopeGlobal,
        );
        processes.unwrap_or_default().into_iter().any(|process| {
            // SAFETY: a process's id is a pid_t, its running output a UInt32.
            let (pid, playing) = unsafe {
                (
                    property::<i32, ()>(process, kAudioProcessPropertyPID, None),
                    property::<u32, ()>(process, kAudioProcessPropertyIsRunningOutput, None),
                )
            };
            pid.is_some_and(|pid| pid != own) && playing.is_some_and(|playing| playing != 0)
        })
    }
}

/// Whether a tap's silence looks like a refused permission: nothing heard
/// for [`BLOCKED_AFTER`] while other processes kept playing all along.
struct SilenceWatch {
    heard_at: Instant,
    playing_since: Option<Instant>,
    told: bool,
}

impl SilenceWatch {
    fn new(now: Instant) -> Self {
        Self {
            heard_at: now,
            playing_since: None,
            told: false,
        }
    }

    /// Sound came: a later silence may be told again.
    fn heard(&mut self, now: Instant) {
        self.heard_at = now;
        self.told = false;
    }

    /// Whether to tell the sink now, at a check that saw whether others play.
    fn check(&mut self, others_playing: bool, now: Instant) -> bool {
        if !others_playing {
            self.playing_since = None;
            return false;
        }
        let since = *self.playing_since.get_or_insert(now);
        let quiet = now.saturating_duration_since(self.heard_at.max(since));
        if self.told || quiet < BLOCKED_AFTER {
            return false;
        }
        self.told = true;
        true
    }
}

/// The capture thread: sets the tap up on format changes, with bounded
/// backoff after failure, and drains it until `stop`
/// is set or the sink refuses a frame (see the module doc).
fn run<T: Taps>(stop: &AtomicBool, mut sink: Box<dyn SystemAudioSink>, mut taps: T) {
    let ring = Arc::new(CallbackRing::new(RING_SAMPLES));
    ring.wake_on_push(thread::current());
    let Ok(mut watch) = taps.watch() else {
        sink.sound_blocked();
        return;
    };
    let mut running: Option<Running<T::Tap>> = None;
    let mut retry_at = Some(Instant::now());
    let mut failures = 0;
    let mut playing = taps.others_playing();
    let mut silence = SilenceWatch::new(Instant::now());
    while !stop.load(Ordering::Acquire) {
        let changed = taps.changed();
        if changed {
            taps.refresh(&mut watch);
            playing = taps.others_playing();
        }
        if (changed && running.is_some()) || retry_at.is_some_and(|at| Instant::now() >= at) {
            let current = running
                .as_ref()
                .is_some_and(|running| taps.format(&running.tap) == Some(running.format));
            if !current {
                // The old tap is gone before the new one is set up; what it
                // left in the ring goes with it.
                drop(running.take());
                let _ = ring.drain(usize::MAX);
                match Running::open(&mut taps, &ring) {
                    Ok(tap) => {
                        running = Some(tap);
                        failures = 0;
                        retry_at = None;
                    }
                    Err(_) => {
                        failures += 1;
                        let Some(delay) = retry_delay(failures) else {
                            sink.sound_blocked();
                            return;
                        };
                        retry_at = Some(Instant::now() + delay);
                    }
                }
                // A stop while the tap was set up -- a pending permission
                // prompt holds that -- hands nothing on.
                if stop.load(Ordering::Acquire) {
                    return;
                }
            }
        }
        thread::park_timeout(DRAIN_EVERY);
        let samples = ring.drain(usize::MAX);
        if samples.iter().any(|&sample| sample != 0.0) {
            silence.heard(Instant::now());
        }
        if silence.check(playing, Instant::now()) {
            sink.sound_blocked();
        }
        if let Some(tap) = running.as_mut()
            && !tap.convert.feed(&samples, &mut *sink)
        {
            return;
        }
    }
}

fn retry_delay(failures: u32) -> Option<Duration> {
    (1..6)
        .contains(&failures)
        .then(|| Duration::from_secs(1 << (failures - 1)))
}

/// A tap that runs, what it delivers, and what turns that into frames.
struct Running<Tap> {
    tap: Tap,
    format: InputFormat,
    convert: Converter,
}

impl<Tap> Running<Tap> {
    fn open<T: Taps<Tap = Tap>>(
        taps: &mut T,
        ring: &Arc<CallbackRing>,
    ) -> Result<Self, SystemAudioError> {
        let (tap, format) = taps.open(ring)?;
        let convert = Converter::new(format.rate_hz, taps.scope().assembler())?;
        Ok(Self {
            tap,
            format,
            convert,
        })
    }
}

/// The tap, the aggregate device it feeds and the IO block on that device,
/// let go in the reverse order of their making when dropped.
struct TapStream {
    format_listener: Option<listeners::Listener>,
    tap: AudioObjectID,
    device: AudioObjectID,
    io: AudioDeviceIOProcID,
    /// The aggregate's input stream, the tap's.
    input: AudioObjectID,
    /// What that stream delivers.
    format: InputFormat,
}

impl TapStream {
    /// Sets up a tap of every process but this one, or of every one, as
    /// `scope` says, and starts its device's IO into `ring`.
    fn open(
        ring: &Arc<CallbackRing>,
        scope: Scope,
        changes: &listeners::Changes,
    ) -> Result<Self, SystemAudioError> {
        let mut stream = match scope {
            // Without this process's own object its voices would be captured:
            // no tap then, as there is no plain loopback (the parent module).
            Scope::Others => Self::build(&[own_process().ok_or(SystemAudioError::Setup)?])?,
            Scope::Whole => Self::build(&[])?,
        };
        stream.format_listener =
            Some(changes.listen(stream.input, kAudioStreamPropertyVirtualFormat)?);
        let ring = Arc::clone(ring);
        let layout = stream.format.layout;
        let block = RcBlock::new(
            move |_now: NonNull<AudioTimeStamp>,
                  input: NonNull<AudioBufferList>,
                  _input_time: NonNull<AudioTimeStamp>,
                  _output: NonNull<AudioBufferList>,
                  _output_time: NonNull<AudioTimeStamp>| {
                // SAFETY: Core Audio hands the cycle's input list, valid for
                // the call.
                copy_in(&ring, unsafe { input.as_ref() }, layout);
            },
        );
        // SAFETY: a valid device and out-pointer; with no queue the block
        // runs on the device's IO thread. Core Audio copies the block, with
        // the ring it holds, and lets go of it when the IO proc is destroyed
        // as `stream` drops.
        setup(unsafe {
            AudioDeviceCreateIOProcIDWithBlock(
                NonNull::from(&mut stream.io),
                stream.device,
                None,
                RcBlock::as_ptr(&block),
            )
        })?;
        // SAFETY: the IO proc was just made on this device. Its first start
        // asks the person for "System Audio Recording Only".
        setup(unsafe { AudioDeviceStart(stream.device, stream.io) })?;
        Ok(stream)
    }

    /// The tap of every process but `exclude`, in its aggregate device, not
    /// started: refused unless the device shows the tap's stream alone.
    fn build(exclude: &[AudioObjectID]) -> Result<Self, SystemAudioError> {
        let mut stream = Self {
            format_listener: None,
            tap: kAudioObjectUnknown,
            device: kAudioObjectUnknown,
            io: None,
            input: kAudioObjectUnknown,
            format: InputFormat {
                layout: Layout {
                    channels: 0,
                    interleaved: true,
                },
                rate_hz: 0,
            },
        };
        let processes: Vec<_> = exclude.iter().map(|&id| NSNumber::new_u32(id)).collect();
        // SAFETY: a new description of a private stereo tap of every process
        // but `exclude`; Core Audio copies what it needs from it.
        let description = unsafe {
            let description = CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &NSArray::from_retained_slice(&processes),
            );
            description.setUUID(&NSUUID::new());
            description.setPrivate(true);
            description
        };
        // SAFETY: a valid description and out-pointer; the tap is destroyed
        // when `stream` drops, on every path from here.
        setup(unsafe { AudioHardwareCreateProcessTap(Some(&description), &raw mut stream.tap) })?;
        // SAFETY: a tap's format is an AudioStreamBasicDescription.
        let format: AudioStreamBasicDescription =
            unsafe { property(stream.tap, kAudioTapPropertyFormat, None::<&()>) }
                .ok_or(SystemAudioError::Setup)?;
        // SAFETY: reads the description's own UUID.
        let tap_uid = unsafe { description.UUID().UUIDString() };
        let aggregate = aggregate_description(&tap_uid);
        // SAFETY: a valid description and out-pointer; the device is
        // destroyed when `stream` drops.
        setup(unsafe {
            AudioHardwareCreateAggregateDevice(
                (*aggregate).as_ref(),
                NonNull::from(&mut stream.device),
            )
        })?;
        (stream.input, stream.format) =
            tap_input(stream.device, &format).ok_or(SystemAudioError::Setup)?;
        Ok(stream)
    }
}

/// `Ok` for a Core Audio call that succeeded.
fn setup(status: i32) -> Result<(), SystemAudioError> {
    (status == 0).then_some(()).ok_or(SystemAudioError::Setup)
}

impl Drop for TapStream {
    fn drop(&mut self) {
        drop(self.format_listener.take());
        // SAFETY: each object was made by this stream and is let go once, in
        // the reverse order of its making. A stop from outside the IO thread
        // returns once the block no longer runs; a stop of an IO proc that
        // never started fails harmlessly.
        unsafe {
            if self.io.is_some() {
                AudioDeviceStop(self.device, self.io);
                AudioDeviceDestroyIOProcID(self.device, self.io);
            }
            if self.device != kAudioObjectUnknown {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != kAudioObjectUnknown {
                AudioHardwareDestroyProcessTap(self.tap);
            }
        }
    }
}

/// The description of a private aggregate device whose only member is the
/// tap `tap_uid`, started with the device.
fn aggregate_description(tap_uid: &NSString) -> CFRetained<CFDictionary<CFString, CFType>> {
    let key = |key: &CStr| CFString::from_str(&key.to_string_lossy());
    let yes = CFBoolean::new(true);
    // An NSString is toll-free bridged to CFString.
    let tap_uid = CFString::from_str(&tap_uid.to_string());
    let sub_tap = CFDictionary::<CFString, CFType>::from_slices(
        &[
            &*key(kAudioSubTapUIDKey),
            &*key(kAudioSubTapDriftCompensationKey),
        ],
        &[&*tap_uid, yes],
    );
    let own_uid = CFString::from_str(&format!(
        "computer.iroh.hub.system-audio.{}",
        NSUUID::new().UUIDString()
    ));
    let name = CFString::from_str("Yappers system sound");
    let sub_taps = CFArray::from_objects(&[&*sub_tap]);
    CFDictionary::from_slices(
        &[
            &*key(kAudioAggregateDeviceUIDKey),
            &*key(kAudioAggregateDeviceNameKey),
            &*key(kAudioAggregateDeviceIsPrivateKey),
            &*key(kAudioAggregateDeviceTapAutoStartKey),
            &*key(kAudioAggregateDeviceTapListKey),
        ],
        &[&*own_uid, &*name, yes, yes, &*sub_taps],
    )
}

/// How the tap's stream lays out an IO cycle's input: one buffer of
/// interleaved channels, or one buffer a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    channels: usize,
    interleaved: bool,
}

impl Layout {
    /// The layout of 32-bit float `format`; `None` for any other.
    fn of(format: &AudioStreamBasicDescription) -> Option<Self> {
        float_rate(format)?;
        Some(Self {
            channels: usize::try_from(format.mChannelsPerFrame).ok()?,
            interleaved: format.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0,
        })
    }
}

/// `device`'s input stream and what it delivers. It must be one stream with
/// the tap's channels: anything beside it would not be the tap's.
fn tap_input(
    device: AudioObjectID,
    tap_format: &AudioStreamBasicDescription,
) -> Option<(AudioObjectID, InputFormat)> {
    let [stream] = input_streams(device)?[..] else {
        return None;
    };
    let format = input_format(stream)?;
    let channels = usize::try_from(tap_format.mChannelsPerFrame).ok()?;
    (format.layout.channels == channels).then_some((stream, format))
}

/// What `stream` delivers now: its layout and its rate, from its virtual
/// format, in which the IO block gets its samples.
fn input_format(stream: AudioObjectID) -> Option<InputFormat> {
    // SAFETY: a stream's virtual format is an AudioStreamBasicDescription.
    let format: AudioStreamBasicDescription =
        unsafe { property(stream, kAudioStreamPropertyVirtualFormat, None::<&()>) }?;
    Some(InputFormat {
        layout: Layout::of(&format)?,
        rate_hz: float_rate(&format)?,
    })
}

/// `device`'s input streams.
fn input_streams(device: AudioObjectID) -> Option<Vec<AudioObjectID>> {
    objects(
        device,
        kAudioDevicePropertyStreams,
        kAudioObjectPropertyScopeInput,
    )
}

/// The list of audio objects `object` holds as `selector` in `scope`.
fn objects(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
) -> Option<Vec<AudioObjectID>> {
    let address = address(selector, scope);
    let mut size = 0_u32;
    // SAFETY: asks for the size of the list, into a valid out-pointer.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if status != 0 {
        return None;
    }
    let count = usize::try_from(size).ok()? / size_of::<AudioObjectID>();
    let mut objects = vec![kAudioObjectUnknown; count];
    let mut size = u32::try_from(size_of_val(objects.as_slice())).ok()?;
    // SAFETY: room for `size` bytes of object ids.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(objects.as_mut_slice()).cast(),
        )
    };
    objects.truncate(usize::try_from(size).ok()? / size_of::<AudioObjectID>());
    (status == 0).then_some(objects)
}

/// The tap's sample rate, for 32-bit float samples; `None` for any other
/// format.
fn float_rate(format: &AudioStreamBasicDescription) -> Option<u32> {
    let float = format.mFormatID == kAudioFormatLinearPCM
        && format.mFormatFlags & kAudioFormatFlagIsFloat != 0
        && format.mBitsPerChannel == 32
        && format.mChannelsPerFrame > 0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rate = format.mSampleRate.round() as u32;
    (float && rate > 0).then_some(rate)
}

/// One channel of an IO cycle's samples: its buffer, and where the
/// channel's samples sit in it.
#[derive(Clone, Copy)]
struct Lane<'a> {
    samples: &'a [f32],
    offset: usize,
    step: usize,
}

impl Lane<'_> {
    fn frames(&self) -> usize {
        self.samples.len() / self.step
    }

    fn at(&self, frame: usize) -> Option<f32> {
        self.samples.get(frame * self.step + self.offset).copied()
    }
}

/// A buffer's samples and its channel count; `None` for a disabled stream.
fn lane_buffer(buffer: &AudioBuffer) -> Option<(&[f32], usize)> {
    if buffer.mData.is_null() {
        return None;
    }
    let count = usize::try_from(buffer.mDataByteSize).ok()? / size_of::<f32>();
    let channels = usize::try_from(buffer.mNumberChannels).ok()?.max(1);
    // SAFETY: the buffer holds `mDataByteSize` bytes of 32-bit floats (the
    // tap's format), alive for the IO block's call.
    Some((
        unsafe { slice::from_raw_parts(buffer.mData.cast::<f32>(), count) },
        channels,
    ))
}

/// The left and right channels of an IO cycle's input laid out as
/// `layout`; `None` for a cycle laid out otherwise. A single channel plays
/// on both sides.
fn lanes(list: &AudioBufferList, layout: Layout) -> Option<(Lane<'_>, Lane<'_>)> {
    let count = usize::try_from(list.mNumberBuffers).ok()?;
    // SAFETY: `mNumberBuffers` buffers follow the list's head, as Core Audio
    // lays it out.
    let buffers =
        unsafe { slice::from_raw_parts((&raw const list.mBuffers).cast::<AudioBuffer>(), count) };
    let channels_of = |buffer: &AudioBuffer| usize::try_from(buffer.mNumberChannels).ok();
    if layout.channels == 0 {
        return None;
    }
    if layout.interleaved {
        let [one] = buffers else {
            return None;
        };
        if channels_of(one)? != layout.channels {
            return None;
        }
        let (samples, step) = lane_buffer(one)?;
        let left = Lane {
            samples,
            offset: 0,
            step,
        };
        let right = Lane {
            offset: usize::from(step > 1),
            ..left
        };
        return Some((left, right));
    }
    if buffers.len() != layout.channels || buffers.iter().any(|b| channels_of(b) != Some(1)) {
        return None;
    }
    let lane = |buffer| {
        lane_buffer(buffer).map(|(samples, step)| Lane {
            samples,
            offset: 0,
            step,
        })
    };
    let left = lane(buffers.first()?)?;
    let right = buffers.get(1).map_or(Some(left), lane)?;
    Some((left, right))
}

/// Copies one IO cycle's input into `ring` as interleaved stereo, whole
/// frames only: what does not fit is dropped, and so is a cycle not laid out
/// as `layout`. Runs in the device's IO cycle, so it takes no lock and
/// allocates nothing.
fn copy_in(ring: &CallbackRing, list: &AudioBufferList, layout: Layout) {
    let Some((left, right)) = lanes(list, layout) else {
        return;
    };
    let frames = left.frames().min(right.frames());
    let mut chunk = [0.0_f32; COPY_FRAMES * STREAM_AUDIO_CHANNELS];
    let mut done = 0;
    while done < frames {
        let count = (frames - done).min(COPY_FRAMES);
        if RING_SAMPLES.saturating_sub(ring.len()) < count * STREAM_AUDIO_CHANNELS {
            return;
        }
        for (index, pair) in chunk.chunks_exact_mut(2).take(count).enumerate() {
            let (Some(l), Some(r)) = (left.at(done + index), right.at(done + index)) else {
                return;
            };
            pair[0] = l;
            pair[1] = r;
        }
        ring.push(&chunk[..count * STREAM_AUDIO_CHANNELS]);
        done += count;
    }
}

/// Turns the tap's samples into the share's frames: 48 kHz, 16-bit, cut
/// into 20 ms on a clock that starts with the tap.
struct Converter {
    /// Left and right, where the tap runs at another rate than 48 kHz.
    resample: Option<(MonoResampler, MonoResampler)>,
    left: Vec<f32>,
    right: Vec<f32>,
    out: Output,
}

/// The frames handed on so far.
struct Output {
    assembler: FrameAssembler,
    start_us: u64,
    frames: u64,
}

impl Converter {
    fn new(rate_hz: u32, assembler: FrameAssembler) -> Result<Self, SystemAudioError> {
        let resample = if rate_hz == SAMPLE_RATE_HZ {
            None
        } else {
            let resampler = || MonoResampler::capture_to_hub(rate_hz);
            Some((
                resampler().map_err(|_| SystemAudioError::Setup)?,
                resampler().map_err(|_| SystemAudioError::Setup)?,
            ))
        };
        Ok(Self {
            resample,
            left: Vec::new(),
            right: Vec::new(),
            out: Output {
                assembler,
                start_us: host_now_us().max(1),
                frames: 0,
            },
        })
    }

    /// Takes interleaved stereo at the tap's rate; `false` once the sink
    /// refused a frame.
    fn feed(&mut self, samples: &[f32], sink: &mut dyn SystemAudioSink) -> bool {
        for pair in samples.chunks_exact(STREAM_AUDIO_CHANNELS) {
            self.left.push(pair[0]);
            self.right.push(pair[1]);
        }
        let Self {
            resample,
            left,
            right,
            out,
        } = self;
        let Some((left_resampler, right_resampler)) = resample else {
            let handed = out.hand_on(left, right, sink);
            left.clear();
            right.clear();
            return handed;
        };
        let needed = left_resampler.input_frames_next();
        let mut taken = 0;
        while left.len() - taken >= needed {
            let input = taken..taken + needed;
            taken += needed;
            let (Ok(l), Ok(r)) = (
                left_resampler.process(&left[input.clone()]),
                right_resampler.process(&right[input]),
            ) else {
                continue;
            };
            if !out.hand_on(l, r, sink) {
                return false;
            }
        }
        left.drain(..taken);
        right.drain(..taken);
        true
    }
}

impl Output {
    /// Hands on `left` and `right` at 48 kHz as 16-bit stereo, at the
    /// capture time of their first frame.
    fn hand_on(&mut self, left: &[f32], right: &[f32], sink: &mut dyn SystemAudioSink) -> bool {
        let pcm: Vec<i16> = left
            .iter()
            .zip(right)
            .flat_map(|(&l, &r)| [pcm16(l), pcm16(r)])
            .collect();
        let at_us = self
            .start_us
            .saturating_add(self.frames.saturating_mul(1_000_000) / u64::from(SAMPLE_RATE_HZ));
        self.frames = self
            .frames
            .saturating_add(u64::try_from(left.len().min(right.len())).unwrap_or(u64::MAX));
        self.assembler.push(&pcm, at_us, sink)
    }
}

fn pcm16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

/// Now, on the host clock, in microseconds.
fn host_now_us() -> u64 {
    // SAFETY: reads the host clock.
    unsafe { AudioConvertHostTimeToNanos(AudioGetCurrentHostTime()) / 1_000 }
}

/// The main element's `selector` in `scope`.
const fn address(
    selector: AudioObjectPropertySelector,
    scope: AudioObjectPropertyScope,
) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads `selector` of `object`, with `qualifier` if given.
///
/// # Safety
///
/// `T` must be the property's type, and `Q` its qualifier's.
unsafe fn property<T: Copy, Q>(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
    qualifier: Option<&Q>,
) -> Option<T> {
    let address = address(selector, kAudioObjectPropertyScopeGlobal);
    let (qualifier_size, qualifier) = match qualifier {
        Some(qualifier) => (
            u32::try_from(size_of::<Q>()).ok()?,
            ptr::from_ref(qualifier).cast::<c_void>(),
        ),
        None => (0, ptr::null()),
    };
    let mut size = u32::try_from(size_of::<T>()).ok()?;
    let mut value = MaybeUninit::<T>::uninit();
    // SAFETY: the address, the qualifier and the value's room are valid for
    // the call, and sized as the caller vouched.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            qualifier_size,
            qualifier,
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    let filled = usize::try_from(size).is_ok_and(|size| size == size_of::<T>());
    // SAFETY: a call that succeeded filled the whole value in.
    (status == 0 && filled).then(|| unsafe { value.assume_init() })
}

/// This process's audio object; `None` while it plays and records nothing.
fn own_process() -> Option<AudioObjectID> {
    let pid = own_pid();
    // SAFETY: the property is an AudioObjectID, its qualifier a pid_t.
    unsafe {
        property::<AudioObjectID, i32>(
            SYSTEM_OBJECT,
            kAudioHardwarePropertyTranslatePIDToProcessObject,
            Some(&pid),
        )
    }
    .filter(|object| *object != kAudioObjectUnknown)
}

/// This process's id, as a pid_t.
fn own_pid() -> i32 {
    i32::try_from(std::process::id()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system_audio::SystemAudioFrame;

    struct Recorder(Vec<SystemAudioFrame>);

    impl SystemAudioSink for Recorder {
        fn frame(&mut self, frame: SystemAudioFrame) -> bool {
            self.0.push(frame);
            true
        }
    }

    fn list_of(buffers: &mut [AudioBuffer]) -> Vec<u64> {
        // Room for the head and every buffer, aligned as the list needs.
        let bytes = size_of::<AudioBufferList>() + size_of_val(buffers);
        let mut storage = vec![0_u64; bytes.div_ceil(size_of::<u64>())];
        let list = storage.as_mut_ptr().cast::<AudioBufferList>();
        // SAFETY: `storage` is large and aligned enough for the head and
        // `buffers.len()` buffers after it.
        unsafe {
            (*list).mNumberBuffers = u32::try_from(buffers.len()).unwrap();
            ptr::copy_nonoverlapping(
                buffers.as_ptr(),
                (&raw mut (*list).mBuffers).cast::<AudioBuffer>(),
                buffers.len(),
            );
        }
        storage
    }

    fn buffer(samples: &mut [f32], channels: u32) -> AudioBuffer {
        AudioBuffer {
            mNumberChannels: channels,
            mDataByteSize: u32::try_from(size_of_val(samples)).unwrap(),
            mData: samples.as_mut_ptr().cast(),
        }
    }

    const STEREO: Layout = Layout {
        channels: 2,
        interleaved: true,
    };
    const PLANAR: Layout = Layout {
        channels: 2,
        interleaved: false,
    };

    fn copied(storage: &[u64], layout: Layout) -> Vec<f32> {
        let ring = CallbackRing::new(RING_SAMPLES);
        // SAFETY: `storage` holds a list built by `list_of`.
        copy_in(
            &ring,
            unsafe { &*storage.as_ptr().cast::<AudioBufferList>() },
            layout,
        );
        ring.drain(usize::MAX)
    }

    #[test]
    fn interleaved_planar_and_mono_input_all_become_interleaved_stereo() {
        let mut interleaved = [0.1, -0.1, 0.2, -0.2];
        let storage = list_of(&mut [buffer(&mut interleaved, 2)]);
        assert_eq!(copied(&storage, STEREO), [0.1, -0.1, 0.2, -0.2]);

        let (mut left, mut right) = ([0.1, 0.2], [-0.1, -0.2]);
        let storage = list_of(&mut [buffer(&mut left, 1), buffer(&mut right, 1)]);
        assert_eq!(copied(&storage, PLANAR), [0.1, -0.1, 0.2, -0.2]);

        let mut mono = [0.5, 0.25];
        let storage = list_of(&mut [buffer(&mut mono, 1)]);
        let layout = Layout {
            channels: 1,
            interleaved: true,
        };
        assert_eq!(copied(&storage, layout), [0.5, 0.5, 0.25, 0.25]);
    }

    /// R01: a microphone's stream beside the tap's -- an output device with
    /// inputs in the aggregate -- never reaches the ring.
    #[test]
    fn a_cycle_not_laid_out_as_the_taps_stream_is_dropped() {
        let (mut tap, mut mic) = ([0.1_f32, -0.1, 0.2, -0.2], [0.9_f32, 0.9]);
        let storage = list_of(&mut [buffer(&mut tap, 2), buffer(&mut mic, 1)]);
        assert!(
            copied(&storage, STEREO).is_empty(),
            "two buffers, one stream"
        );

        let (mut left, mut right, mut mic) = ([0.1_f32], [-0.1_f32], [0.9_f32]);
        let storage = list_of(&mut [
            buffer(&mut mic, 1),
            buffer(&mut left, 1),
            buffer(&mut right, 1),
        ]);
        assert!(
            copied(&storage, PLANAR).is_empty(),
            "three planes, two channels"
        );

        let mut mono = [0.9_f32, 0.9];
        let storage = list_of(&mut [buffer(&mut mono, 1)]);
        assert!(
            copied(&storage, STEREO).is_empty(),
            "one channel, two expected"
        );
    }

    /// What the fake taps do: the rate their stream has, how many opens they
    /// refuse first, and a gate the next open waits on, as a pending
    /// permission prompt holds a tap's start. Every open and close is logged.
    #[derive(Clone)]
    struct Script {
        dirty: Arc<AtomicBool>,
        rate: Arc<std::sync::atomic::AtomicU32>,
        refuse: Arc<std::sync::atomic::AtomicUsize>,
        gate: Arc<std::sync::Mutex<Option<Receiver<()>>>>,
        log: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Script {
        fn new() -> Self {
            Self {
                dirty: Arc::default(),
                rate: Arc::new(std::sync::atomic::AtomicU32::new(44_100)),
                refuse: Arc::default(),
                gate: Arc::default(),
                log: Arc::default(),
            }
        }

        fn format(&self) -> InputFormat {
            InputFormat {
                layout: STEREO,
                rate_hz: self.rate.load(Ordering::Acquire),
            }
        }

        fn log(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }

        /// Waits up to five seconds for the log to hold `entries`.
        fn wait_for(&self, entries: &[&str]) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.log() != entries && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            self.log()
        }
    }

    struct FakeTaps(Script);

    /// A fake tap: its close is logged.
    struct FakeTap(Script);

    impl Drop for FakeTap {
        fn drop(&mut self) {
            self.0.log.lock().unwrap().push("close".to_owned());
        }
    }

    impl Taps for FakeTaps {
        type Tap = FakeTap;
        type Watch = ();
        fn scope(&self) -> Scope {
            Scope::Others
        }
        fn watch(&self) -> Result<(), SystemAudioError> {
            Ok(())
        }
        fn refresh(&self, _: &mut ()) {}
        fn changed(&self) -> bool {
            self.0.dirty.swap(false, Ordering::AcqRel)
        }

        fn open(
            &mut self,
            _ring: &Arc<CallbackRing>,
        ) -> Result<(FakeTap, InputFormat), SystemAudioError> {
            let gate = self.0.gate.lock().unwrap().take();
            if let Some(gate) = gate {
                let _ = gate.recv();
            }
            let refuse = self.0.refuse.load(Ordering::Acquire);
            if refuse > 0 {
                self.0.refuse.store(refuse - 1, Ordering::Release);
                self.0.log.lock().unwrap().push("refused".to_owned());
                return Err(SystemAudioError::Setup);
            }
            let format = self.0.format();
            self.0
                .log
                .lock()
                .unwrap()
                .push(format!("open {}", format.rate_hz));
            Ok((FakeTap(self.0.clone()), format))
        }

        fn format(&self, _tap: &FakeTap) -> Option<InputFormat> {
            Some(self.0.format())
        }

        fn others_playing(&self) -> bool {
            false
        }
    }

    fn capture(script: &Script) -> Capture {
        Capture::start_with(Box::new(Recorder(Vec::new())), FakeTaps(script.clone())).unwrap()
    }

    /// R06: the tap's stream moving to another rate -- a new output device
    /// -- sets the tap up again at that rate.
    #[test]
    fn a_new_stream_rate_sets_the_tap_up_again_at_that_rate() {
        let script = Script::new();
        let running = capture(&script);
        assert_eq!(script.wait_for(&["open 44100"]), ["open 44100"]);
        script.rate.store(48_000, Ordering::Release);
        script.dirty.store(true, Ordering::Release);
        let expected = ["open 44100", "close", "open 48000"];
        assert_eq!(script.wait_for(&expected), expected);
        drop(running);
        assert_eq!(script.log(), ["open 44100", "close", "open 48000", "close"]);
    }

    /// R05: the first tap's start waits on the permission prompt; the
    /// capture's start does not, and the tap comes up once it is answered.
    #[test]
    fn a_start_does_not_wait_for_the_permission_prompt() {
        let script = Script::new();
        let (answer, prompt) = sync_channel(0);
        *script.gate.lock().unwrap() = Some(prompt);
        let asked = Instant::now();
        let running = capture(&script);
        assert!(asked.elapsed() < Duration::from_millis(500));
        assert!(script.log().is_empty(), "the tap waits on the prompt");
        answer.send(()).unwrap();
        assert_eq!(script.wait_for(&["open 44100"]), ["open 44100"]);
        drop(running);
        assert_eq!(script.log(), ["open 44100", "close"]);
    }

    /// R05: a stop while the prompt is pending does not wait for it; the
    /// tap that comes up later is torn down at once.
    #[test]
    fn a_stop_does_not_wait_for_a_pending_prompt() {
        let script = Script::new();
        let (answer, prompt) = sync_channel(0);
        *script.gate.lock().unwrap() = Some(prompt);
        let running = capture(&script);
        thread::sleep(Duration::from_millis(50));
        let stopping = Instant::now();
        drop(running);
        assert!(stopping.elapsed() < STOP_WAIT + Duration::from_millis(500));
        answer.send(()).unwrap();
        assert_eq!(
            script.wait_for(&["open 44100", "close"]),
            ["open 44100", "close"]
        );
    }

    /// R05: a tap that could not be set up is tried again.
    #[test]
    fn a_tap_that_could_not_be_set_up_is_tried_again() {
        let script = Script::new();
        script.refuse.store(1, Ordering::Release);
        let running = capture(&script);
        let expected = ["refused", "open 44100"];
        assert_eq!(script.wait_for(&expected), expected);
        drop(running);
    }

    /// R04: silence while others play all along is told once, after
    #[test]
    fn failed_opens_back_off_and_stop_after_six_attempts() {
        assert_eq!(
            (1..=6).map(retry_delay).collect::<Vec<_>>(),
            vec![
                Some(Duration::from_secs(1)),
                Some(Duration::from_secs(2)),
                Some(Duration::from_secs(4)),
                Some(Duration::from_secs(8)),
                Some(Duration::from_secs(16)),
                None,
            ]
        );
    }

    /// R04: silence while others play all along is told once, after
    /// `BLOCKED_AFTER`.
    #[test]
    fn silence_while_others_play_is_told_once() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = SilenceWatch::new(start);
        assert!(!watch.check(true, at(1)));
        assert!(!watch.check(true, at(10)), "playing for nine seconds only");
        assert!(watch.check(true, at(11)));
        assert!(!watch.check(true, at(12)), "once");
        assert!(!watch.check(true, at(60)));
    }

    /// R04: silence while nothing plays is no sign of a refused permission,
    /// and a pause in the others' playing starts the count over.
    #[test]
    fn silence_while_nothing_plays_is_not_told() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = SilenceWatch::new(start);
        assert!(!watch.check(false, at(30)));
        assert!(!watch.check(true, at(31)));
        assert!(!watch.check(false, at(38)));
        assert!(!watch.check(true, at(39)));
        assert!(
            !watch.check(true, at(48)),
            "nine seconds since playing again"
        );
        assert!(watch.check(true, at(49)));
    }

    /// R04: sound coming back ends the silence; a later silence -- the
    /// permission taken back -- is told again.
    #[test]
    fn sound_again_lets_a_later_silence_be_told() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = SilenceWatch::new(start);
        assert!(!watch.check(true, at(0)));
        assert!(watch.check(true, at(10)));
        watch.heard(at(20));
        assert!(!watch.check(true, at(25)));
        assert!(watch.check(true, at(30)));
    }

    /// R01, on a Mac with macOS 14.2 or later (`cargo test -- --ignored`):
    /// the aggregate a tap is built into shows the tap's stereo stream and
    /// nothing else, whatever the default output device is. It is not
    /// started, so nothing is recorded and no permission is asked.
    #[test]
    #[ignore = "makes a Core Audio tap: run by hand on a Mac"]
    fn the_taps_aggregate_shows_the_taps_stream_alone() {
        assert!(probe(), "macOS 14.2 or later");
        let stream = TapStream::build(&[]).expect("a tap and its aggregate");
        assert_eq!(input_streams(stream.device).map(|s| s.len()), Some(1));
        assert_eq!(stream.format.layout.channels, 2);
        assert!(stream.format.rate_hz > 0);
        assert_eq!(input_format(stream.input), Some(stream.format));
    }

    #[test]
    fn a_full_ring_takes_whole_frames_only() {
        let ring = CallbackRing::new(RING_SAMPLES);
        ring.push(&vec![0.0; RING_SAMPLES - 3]);
        let mut samples = [0.5_f32; 8];
        let storage = list_of(&mut [buffer(&mut samples, 2)]);
        // SAFETY: as in `copied`.
        copy_in(
            &ring,
            unsafe { &*storage.as_ptr().cast::<AudioBufferList>() },
            STEREO,
        );
        assert_eq!(ring.len(), RING_SAMPLES - 3, "no partial frame");
    }

    #[test]
    fn the_tap_at_44_1_khz_becomes_20_ms_frames_at_48_khz_on_its_own_clock() {
        let mut convert = Converter::new(44_100, Scope::Others.assembler()).unwrap();
        let mut sink = Recorder(Vec::new());
        let start = convert.out.start_us;
        // One second of a quiet tone, in 10 ms packets as the thread drains.
        for packet in 0..100 {
            let samples: Vec<f32> = (0..441)
                .flat_map(|index| {
                    let at = f64::from(packet * 441 + index) / 44_100.0;
                    #[allow(clippy::cast_possible_truncation)]
                    let value = (at * 440.0 * std::f64::consts::TAU).sin() as f32 * 0.25;
                    [value, value]
                })
                .collect();
            assert!(convert.feed(&samples, &mut sink));
        }
        let frames = &sink.0;
        assert!((48..=50).contains(&frames.len()), "{} frames", frames.len());
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame.pcm().len(), 1_920);
            assert_eq!(
                frame.capture_timestamp_us(),
                start + u64::try_from(index).unwrap() * 20_000
            );
        }
        let loudest = frames[10].pcm().iter().map(|s| s.unsigned_abs()).max();
        assert!(loudest.is_some_and(|peak| (7_000..=9_000).contains(&peak)));
    }

    #[test]
    fn the_tap_at_48_khz_is_handed_on_as_it_is() {
        let mut convert = Converter::new(48_000, Scope::Others.assembler()).unwrap();
        let mut sink = Recorder(Vec::new());
        assert!(convert.feed(&[0.5; 960 * 2], &mut sink));
        assert_eq!(sink.0.len(), 1);
        assert!(sink.0[0].pcm().iter().all(|&sample| sample == 16_384));
    }

    #[test]
    fn a_float_format_says_its_rate_and_any_other_none() {
        let mut format = AudioStreamBasicDescription {
            mSampleRate: 44_100.0,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        assert_eq!(float_rate(&format), Some(44_100));
        format.mBitsPerChannel = 16;
        assert_eq!(float_rate(&format), None);
    }
}
