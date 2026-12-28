use std::{
    fmt,
    str::FromStr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
};

use super::{callback_ring::CallbackRing, devices::default_microphone};

use cpal::{
    Device, DeviceId, DeviceType, ErrorKind, SampleFormat, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

const NO_FAULT: u8 = 0;
/// How much each callback queue holds at most: 200 ms at the stream's rate.
const CALLBACK_RING_MILLIS: u32 = 200;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AudioDeviceSelection {
    pub input_device_id: Option<String>,
    pub output_device_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectedAudioDevices {
    /// `None`: the system default found no microphone, and capture stays silent.
    pub input_device_id: Option<String>,
    pub output_device_id: String,
    pub input_sample_rate_hz: u32,
    pub output_sample_rate_hz: u32,
    pub input_channels: u16,
    pub output_channels: u16,
    pub input_sample_format: AudioSampleFormat,
    pub output_sample_format: AudioSampleFormat,
}

/// The sample format a stream opened in, chosen by [`select_stream_config`]
/// from what the device offers. WASAPI (Windows) and CoreAudio (macOS) almost
/// always offer `F32`; plain ALSA hardware devices on Linux commonly offer
/// only `I16`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioSampleFormat {
    F32,
    I16,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioCallbackReport {
    pub capture_samples_dropped: u64,
    pub playback_samples_dropped: u64,
    pub playback_samples_missing: u64,
    /// Native capture buffers delivered by the device callback.
    pub capture_buffers: u64,
    /// Native audio session interruptions seen by the stream (iOS).
    pub interruptions: u64,
    /// Native audio route changes seen by the stream (iOS).
    pub route_changes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioStreamFault {
    DeviceBusy,
    DeviceChanged,
    DeviceUnavailable,
    PermissionDenied,
    RealtimeDenied,
    StreamInvalidated,
    Xrun,
    ResourceExhausted,
    Backend,
}

impl AudioStreamFault {
    /// The fault a native audio callback (Android's JNI, iOS) reports by its code in the one
    /// table; a code the table does not know is a device that became unavailable.
    #[must_use]
    pub fn from_native_code(code: i32) -> Self {
        u8::try_from(code)
            .ok()
            .and_then(decode_fault)
            .unwrap_or(Self::DeviceUnavailable)
    }
}

// On Windows a vanished device can leave cpal with a closed event handle.
struct GuardedStream<T>(Option<T>);

impl<T> Drop for GuardedStream<T> {
    fn drop(&mut self) {
        if let Some(stream) = self.0.take() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(stream)));
        }
    }
}

#[cfg(test)]
#[test]
fn stream_drop_keeps_the_caller_alive() {
    struct Broken;
    impl Drop for Broken {
        fn drop(&mut self) {
            panic!("closed handle");
        }
    }
    drop(GuardedStream(Some(Broken)));
}

pub struct DesktopAudioStreams {
    /// `None` without a microphone (see [`SelectedAudioDevices::input_device_id`]).
    input: GuardedStream<Stream>,
    output: GuardedStream<Stream>,
    capture: Arc<CallbackRing>,
    playback: Arc<CallbackRing>,
    /// What the output callback played, for the echo canceller's reference.
    played: Arc<CallbackRing>,
    fault: Arc<AtomicU8>,
    /// What the first fault was, as the backend told it (see [`AudioFailureDetail`]).
    failure: AudioFailureSlot,
    /// The output's and the input's side, for the faults `start` meets.
    output_side: DeviceSide,
    input_side: Option<DeviceSide>,
    selected: SelectedAudioDevices,
    /// The output is worn on the ears, as the system describes it.
    worn: bool,
}

impl DesktopAudioStreams {
    /// Opens the selected devices. A selected input that is gone fails; the system default
    /// input is its microphone ([`default_microphone`]), and without one the streams open with
    /// playback alone, so the call is heard and this device stays silent.
    pub fn open(selection: &AudioDeviceSelection) -> Result<Self, AudioOpenError> {
        Self::open_with(selection, true)
    }

    /// Opens the selected output alone, never a microphone: a local sound
    /// preview outside a call plays here (soundboard design 4.6).
    pub fn open_playback(selection: &AudioDeviceSelection) -> Result<Self, AudioOpenError> {
        Self::open_with(selection, false)
    }

    fn open_with(selection: &AudioDeviceSelection, capture: bool) -> Result<Self, AudioOpenError> {
        let host = cpal::default_host();
        let input_device = match selection.input_device_id.as_deref() {
            _ if !capture => None,
            Some(id) => Some((
                device_by_id(&host, id).map_err(|fault| {
                    DeviceSide::unnamed(AudioDirection::Input, true).fail(fault)
                })?,
                true,
            )),
            None => default_microphone(&host).map(|device| (device, false)),
        };
        let (output_device, output_chosen) = match selection.output_device_id.as_deref() {
            Some(id) => (
                device_by_id(&host, id).map_err(|fault| {
                    DeviceSide::unnamed(AudioDirection::Output, true).fail(fault)
                })?,
                true,
            ),
            None => (
                host.default_output_device().ok_or_else(|| {
                    DeviceSide::unnamed(AudioDirection::Output, false)
                        .fail(AudioPlatformError::DeviceUnavailable.into())
                })?,
                false,
            ),
        };
        let output_side = DeviceSide::of(&output_device, AudioDirection::Output, output_chosen);
        let worn = output_device
            .description()
            .is_ok_and(|description| is_worn(description.device_type()));
        let output_id = device_id(&output_device).map_err(|fault| output_side.fail(fault))?;
        let (output_config, output_format) =
            select_stream_config(&output_device, false).map_err(|fault| output_side.fail(fault))?;
        let output_stream_config = output_config.config();
        let input = input_device
            .map(|(device, chosen)| {
                let side = DeviceSide::of(&device, AudioDirection::Input, chosen);
                let (config, format) =
                    select_stream_config(&device, true).map_err(|fault| side.fail(fault))?;
                let id = device_id(&device).map_err(|fault| side.fail(fault))?;
                Ok::<_, AudioOpenError>((id, device, config.config(), format, side))
            })
            .transpose()?;
        // Without a microphone the capture side keeps the output's rate: nothing ever lands.
        let (input_rate, input_channels, input_format) = input.as_ref().map_or(
            (output_stream_config.sample_rate, 1, AudioSampleFormat::F32),
            |(_, _, config, format, _)| (config.sample_rate, config.channels, *format),
        );
        let capture = Arc::new(CallbackRing::new(ring_samples(input_rate)));
        let playback = Arc::new(CallbackRing::new(ring_samples(
            output_stream_config.sample_rate,
        )));
        let played = Arc::new(CallbackRing::new(ring_samples(
            output_stream_config.sample_rate,
        )));
        let fault = Arc::new(AtomicU8::new(NO_FAULT));
        let failure = AudioFailureSlot::default();

        let input_id = input.as_ref().map(|(id, ..)| id.clone());
        let input_side = input.as_ref().map(|(.., side)| side.clone());
        let input = input
            .map(|(_, device, config, format, side)| {
                let faults = FaultReport {
                    code: fault.clone(),
                    failure: failure.clone(),
                    side: side.clone(),
                };
                build_input_stream(&device, format, config, capture.clone(), faults)
                    .map_err(|fault| side.fail(fault))
            })
            .transpose()?;
        let output = build_output_stream(
            &output_device,
            output_format,
            output_stream_config,
            playback.clone(),
            played.clone(),
            FaultReport {
                code: fault.clone(),
                failure: failure.clone(),
                side: output_side.clone(),
            },
        )
        .map_err(|fault| output_side.fail(fault))?;

        Ok(Self {
            input: GuardedStream(input),
            output: GuardedStream(Some(output)),
            capture,
            playback,
            played,
            fault,
            failure,
            output_side,
            input_side,
            selected: SelectedAudioDevices {
                input_device_id: input_id,
                output_device_id: output_id,
                input_sample_rate_hz: input_rate,
                output_sample_rate_hz: output_stream_config.sample_rate,
                input_channels,
                output_channels: output_stream_config.channels,
                input_sample_format: input_format,
                output_sample_format: output_format,
            },
            worn,
        })
    }

    /// Starts both streams; a failure is kept with its detail ([`Self::failure_detail`]).
    pub fn start(&self) -> Result<(), AudioPlatformError> {
        if let Err(error) = self.output.0.as_ref().expect("output stream").play() {
            let platform = AudioPlatformError::StartOutput(map_fault(error.kind()));
            self.failure.keep(
                self.output_side
                    .fail(backend_fault(platform, &error))
                    .detail,
            );
            return Err(platform);
        }
        if let (Some(input), Some(side)) = (self.input.0.as_ref(), self.input_side.as_ref())
            && let Err(error) = input.play()
        {
            let _ = self.output.0.as_ref().expect("output stream").pause();
            let platform = AudioPlatformError::StartInput(map_fault(error.kind()));
            self.failure
                .keep(side.fail(backend_fault(platform, &error)).detail);
            return Err(platform);
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), AudioPlatformError> {
        let input = self
            .input
            .0
            .as_ref()
            .map_or(Ok(()), StreamTrait::pause)
            .map_err(|error| AudioPlatformError::PauseInput(map_fault(error.kind())));
        let output = self
            .output
            .0
            .as_ref()
            .expect("output stream")
            .pause()
            .map_err(|error| AudioPlatformError::PauseOutput(map_fault(error.kind())));
        input.and(output)
    }

    #[must_use]
    pub const fn selected_devices(&self) -> &SelectedAudioDevices {
        &self.selected
    }

    /// Wakes `thread` whenever the input callback delivered samples.
    pub fn wake_on_capture(&self, thread: std::thread::Thread) {
        self.capture.wake_on_push(thread);
    }

    pub fn drain_capture(&self, max_samples: usize) -> Vec<f32> {
        self.capture.drain(max_samples)
    }

    pub fn queue_playback(&self, samples: &[f32]) -> usize {
        self.playback.push(samples)
    }

    /// What the output callback played since the last look, silence included, mono at the
    /// output's rate, `max_samples` at most.
    pub fn drain_played(&self, max_samples: usize) -> Vec<f32> {
        self.played.drain(max_samples)
    }

    /// Whether the system describes the output as headphones or a headset. Only Windows does; a
    /// device it does not describe counts as a speaker.
    #[must_use]
    pub const fn output_is_worn(&self) -> bool {
        self.worn
    }

    /// Samples queued for the output callback that it has not played yet.
    #[must_use]
    pub fn playback_queued(&self) -> usize {
        self.playback.len()
    }

    #[must_use]
    pub fn fault(&self) -> Option<AudioStreamFault> {
        decode_fault(self.fault.load(Ordering::Acquire))
    }

    /// What the first fault or failed start was, as the backend told it.
    #[must_use]
    pub fn failure_detail(&self) -> Option<AudioFailureDetail> {
        self.failure.get()
    }

    /// Where the first fault's detail lands, readable after the streams are gone (a worker
    /// that failed to start drops them).
    #[must_use]
    pub fn failure_slot(&self) -> AudioFailureSlot {
        self.failure.clone()
    }

    #[must_use]
    pub fn callback_report(&self) -> AudioCallbackReport {
        let capture = self.capture.report();
        let playback = self.playback.report();
        AudioCallbackReport {
            capture_samples_dropped: capture.dropped,
            playback_samples_dropped: playback.dropped,
            playback_samples_missing: playback.missing,
            ..AudioCallbackReport::default()
        }
    }
}

/// Whether what a device of this kind plays reaches the ears and hardly any microphone.
const fn is_worn(device: DeviceType) -> bool {
    matches!(
        device,
        DeviceType::Headphones
            | DeviceType::Headset
            | DeviceType::Earpiece
            | DeviceType::Handset
            | DeviceType::HearingAid
    )
}

fn ring_samples(sample_rate_hz: u32) -> usize {
    usize::try_from(sample_rate_hz / 1_000 * CALLBACK_RING_MILLIS)
        .expect("a u32 fits a usize on every desktop target")
}

fn device_by_id(host: &cpal::Host, selected_id: &str) -> Result<Device, BackendFault> {
    let id = DeviceId::from_str(selected_id).map_err(|_| AudioPlatformError::DeviceId)?;
    Ok(host
        .device_by_id(&id)
        .ok_or(AudioPlatformError::DeviceUnavailable)?)
}

fn device_id(device: &Device) -> Result<String, BackendFault> {
    device
        .id()
        .map(|id| id.to_string())
        .map_err(|error| backend_fault(AudioPlatformError::DeviceId, &error))
}

/// Picks a stream configuration and the [`AudioSampleFormat`] it was opened
/// in. WASAPI and CoreAudio default configs are almost always `F32`; plain
/// ALSA hardware devices on Linux commonly default to, or only offer, `I16`.
/// Preference order is: the device's own default (whichever of the two
/// formats it is), else `F32` at 48 kHz or another standard rate, else `I16`
/// the same way.
fn select_stream_config(
    device: &Device,
    input: bool,
) -> Result<(SupportedStreamConfig, AudioSampleFormat), BackendFault> {
    let default = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    };
    let default_error = match default {
        Ok(default) => match audio_sample_format(default.sample_format()) {
            Some(format) => return Ok((default, format)),
            None => None,
        },
        Err(error) => Some(error),
    };
    let ranges = if input {
        device
            .supported_input_configs()
            .map_err(|error| backend_fault(AudioPlatformError::Configuration, &error))?
            .collect::<Vec<_>>()
    } else {
        device
            .supported_output_configs()
            .map_err(|error| backend_fault(AudioPlatformError::Configuration, &error))?
            .collect::<Vec<_>>()
    };
    for (format, cpal_format) in [
        (AudioSampleFormat::F32, SampleFormat::F32),
        (AudioSampleFormat::I16, SampleFormat::I16),
    ] {
        let found = ranges
            .iter()
            .filter(|range| range.sample_format() == cpal_format)
            .find_map(|range| (*range).try_with_sample_rate(48_000))
            .or_else(|| {
                ranges
                    .iter()
                    .filter(|range| range.sample_format() == cpal_format)
                    .find_map(|range| (*range).try_with_standard_sample_rate())
            });
        if let Some(found) = found {
            return Ok((found, format));
        }
    }
    // The device offers neither format; what its default config said, if it failed, is the
    // likelier cause and goes with it.
    Err(default_error.map_or_else(
        || AudioPlatformError::UnsupportedFormat.into(),
        |error| BackendFault {
            error: AudioPlatformError::UnsupportedFormat,
            cause: AudioFailureCause::of_kind(error.kind()),
            backend: Some(describe_backend_error(&error)),
        },
    ))
}

const fn audio_sample_format(format: SampleFormat) -> Option<AudioSampleFormat> {
    match format {
        SampleFormat::F32 => Some(AudioSampleFormat::F32),
        SampleFormat::I16 => Some(AudioSampleFormat::I16),
        _ => None,
    }
}

/// Builds the input stream in whichever of the two formats `format` names,
/// downmixing every captured frame to mono `f32` in the capture ring (see
/// `callback_ring::CallbackRing::push_interleaved_mono`).
fn build_input_stream(
    device: &Device,
    format: AudioSampleFormat,
    stream_config: cpal::StreamConfig,
    capture: Arc<CallbackRing>,
    faults: FaultReport,
) -> Result<Stream, BackendFault> {
    let channels = usize::from(stream_config.channels);
    let fault = faults.code.clone();
    let error_faults = faults;
    let built = match format {
        AudioSampleFormat::F32 => device.build_input_stream::<f32, _, _>(
            stream_config,
            move |samples: &[f32], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    capture.push_interleaved_mono(samples, channels);
                }
            },
            move |error| error_faults.report(&error),
            None,
        ),
        AudioSampleFormat::I16 => device.build_input_stream::<i16, _, _>(
            stream_config,
            move |samples: &[i16], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    capture.push_interleaved_mono(samples, channels);
                }
            },
            move |error| error_faults.report(&error),
            None,
        ),
    };
    built.map_err(|error| {
        backend_fault(
            AudioPlatformError::BuildInput(map_fault(error.kind())),
            &error,
        )
    })
}

/// Builds the output stream in whichever of the two formats `format` names,
/// filling every played-out frame from the mono `f32` playback ring (see
/// `callback_ring::CallbackRing::fill_interleaved`) and copying what it
/// played into `played`, lock- and allocation-free as the fill is.
fn build_output_stream(
    device: &Device,
    format: AudioSampleFormat,
    stream_config: cpal::StreamConfig,
    playback: Arc<CallbackRing>,
    played: Arc<CallbackRing>,
    faults: FaultReport,
) -> Result<Stream, BackendFault> {
    let channels = usize::from(stream_config.channels);
    let fault = faults.code.clone();
    let error_faults = faults;
    let built = match format {
        AudioSampleFormat::F32 => device.build_output_stream::<f32, _, _>(
            stream_config,
            move |samples: &mut [f32], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    playback.fill_interleaved(samples, channels);
                } else {
                    samples.fill(0.0_f32);
                }
                played.push_interleaved_mono(samples, channels);
            },
            move |error| error_faults.report(&error),
            None,
        ),
        AudioSampleFormat::I16 => device.build_output_stream::<i16, _, _>(
            stream_config,
            move |samples: &mut [i16], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    playback.fill_interleaved(samples, channels);
                } else {
                    samples.fill(0_i16);
                }
                played.push_interleaved_mono(samples, channels);
            },
            move |error| error_faults.report(&error),
            None,
        ),
    };
    built.map_err(|error| {
        backend_fault(
            AudioPlatformError::BuildOutput(map_fault(error.kind())),
            &error,
        )
    })
}

/// Latches the first fault a stream reports, which stops the streams; whether this was it. An
/// over- or underrun is no fault: the stream runs on past it.
fn set_fault(fault: &AtomicU8, kind: ErrorKind) -> bool {
    if kind == ErrorKind::Xrun {
        return false;
    }
    let code = encode_fault(map_fault(kind));
    fault
        .compare_exchange(NO_FAULT, code, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Where one stream's error callback reports: the fault code the worker polls, and the first
/// fault's detail beside it.
struct FaultReport {
    code: Arc<AtomicU8>,
    failure: AudioFailureSlot,
    side: DeviceSide,
}

impl FaultReport {
    /// Runs on the backend's error callback, never on the data path: the detail's lock is
    /// taken only by the first fault.
    fn report(&self, error: &cpal::Error) {
        if set_fault(&self.code, error.kind()) {
            self.failure.keep(
                self.side
                    .fail(backend_fault(self.platform(error), error))
                    .detail,
            );
        }
    }

    /// The platform error a fault on this side's callback reads as.
    fn platform(&self, error: &cpal::Error) -> AudioPlatformError {
        let fault = map_fault(error.kind());
        match self.side.direction {
            AudioDirection::Input => AudioPlatformError::StartInput(fault),
            AudioDirection::Output => AudioPlatformError::StartOutput(fault),
        }
    }
}

/// Which side of the devices a failure names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioDirection {
    Input,
    Output,
}

/// What a device failure most likely means, for the person who has to act on it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioFailureCause {
    /// Another app holds the device, or holds it in exclusive mode.
    Busy,
    /// The device is gone: unplugged, disabled, or never there.
    NotFound,
    /// The system refused access (a microphone privacy setting).
    PermissionDenied,
    /// The device offers no format or rate the voice path opens.
    UnsupportedFormat,
    /// Anything else the backend reported.
    Unknown,
}

impl AudioFailureCause {
    /// The cause a backend error of `kind` names.
    #[must_use]
    pub const fn of_kind(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::DeviceBusy => Self::Busy,
            ErrorKind::DeviceNotAvailable
            | ErrorKind::HostUnavailable
            | ErrorKind::DeviceChanged
            | ErrorKind::StreamInvalidated => Self::NotFound,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::UnsupportedConfig => Self::UnsupportedFormat,
            _ => Self::Unknown,
        }
    }

    /// The cause a platform error names when the backend said nothing more.
    #[must_use]
    pub const fn of_platform(error: AudioPlatformError) -> Self {
        match error {
            AudioPlatformError::DeviceId | AudioPlatformError::DeviceUnavailable => Self::NotFound,
            AudioPlatformError::UnsupportedFormat => Self::UnsupportedFormat,
            AudioPlatformError::Configuration => Self::Unknown,
            AudioPlatformError::BuildInput(fault)
            | AudioPlatformError::BuildOutput(fault)
            | AudioPlatformError::StartInput(fault)
            | AudioPlatformError::StartOutput(fault)
            | AudioPlatformError::PauseInput(fault)
            | AudioPlatformError::PauseOutput(fault) => Self::of_fault(fault),
        }
    }

    /// The cause a stream fault names.
    #[must_use]
    pub const fn of_fault(fault: AudioStreamFault) -> Self {
        match fault {
            AudioStreamFault::DeviceBusy => Self::Busy,
            AudioStreamFault::DeviceChanged
            | AudioStreamFault::DeviceUnavailable
            | AudioStreamFault::StreamInvalidated => Self::NotFound,
            AudioStreamFault::PermissionDenied => Self::PermissionDenied,
            AudioStreamFault::RealtimeDenied
            | AudioStreamFault::Xrun
            | AudioStreamFault::ResourceExhausted
            | AudioStreamFault::Backend => Self::Unknown,
        }
    }
}

/// What failed, in full, for the log: the likely cause, which device (input or output, its
/// name, whether it was chosen or the system default), and what the backend (WASAPI, Core
/// Audio, ALSA/PipeWire) said, its error kind and message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioFailureDetail {
    pub cause: AudioFailureCause,
    pub direction: Option<AudioDirection>,
    /// The device's name as the system shows it; `None` when it could not be found or named.
    pub device: Option<String>,
    /// The device was chosen in the settings, not the system default.
    pub chosen: bool,
    /// The backend's error kind and message, when it gave one.
    pub backend: Option<String>,
}

impl fmt::Display for AudioFailureDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "cause={:?}", self.cause)?;
        if let Some(direction) = self.direction {
            let which = if self.chosen { "chosen" } else { "default" };
            write!(formatter, " {direction:?} ({which})")?;
        }
        if let Some(device) = &self.device {
            write!(formatter, " device={device:?}")?;
        }
        if let Some(backend) = &self.backend {
            write!(formatter, " backend={backend:?}")?;
        }
        Ok(())
    }
}

/// Devices that did not open: the platform error, and the detail of what failed.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{error} ({detail})")]
pub struct AudioOpenError {
    pub error: AudioPlatformError,
    pub detail: AudioFailureDetail,
}

/// The first fault's detail, shared by the streams' callbacks and whoever reads it.
#[derive(Clone, Debug, Default)]
pub struct AudioFailureSlot(Arc<Mutex<Option<AudioFailureDetail>>>);

impl AudioFailureSlot {
    /// What failed first, if anything did.
    #[must_use]
    pub fn get(&self) -> Option<AudioFailureDetail> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Keeps `detail` unless a failure was kept already.
    fn keep(&self, detail: AudioFailureDetail) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(detail);
    }
}

/// One side of the devices as a failure names it.
#[derive(Clone, Debug)]
struct DeviceSide {
    direction: AudioDirection,
    name: Option<String>,
    chosen: bool,
}

impl DeviceSide {
    fn of(device: &Device, direction: AudioDirection, chosen: bool) -> Self {
        Self {
            direction,
            name: device
                .description()
                .ok()
                .map(|description| description.name().to_owned()),
            chosen,
        }
    }

    const fn unnamed(direction: AudioDirection, chosen: bool) -> Self {
        Self {
            direction,
            name: None,
            chosen,
        }
    }

    fn fail(&self, fault: BackendFault) -> AudioOpenError {
        AudioOpenError {
            error: fault.error,
            detail: AudioFailureDetail {
                cause: fault.cause,
                direction: Some(self.direction),
                device: self.name.clone(),
                chosen: self.chosen,
                backend: fault.backend,
            },
        }
    }
}

/// A failure before it is tied to a device side.
struct BackendFault {
    error: AudioPlatformError,
    cause: AudioFailureCause,
    backend: Option<String>,
}

impl From<AudioPlatformError> for BackendFault {
    fn from(error: AudioPlatformError) -> Self {
        Self {
            error,
            cause: AudioFailureCause::of_platform(error),
            backend: None,
        }
    }
}

/// `error` as the platform names it, with what the backend said: its kind classifies the cause,
/// which is finer than the platform error's (an exclusive-mode refusal is a format the device
/// will not take, not a lost device).
fn backend_fault(error: AudioPlatformError, backend: &cpal::Error) -> BackendFault {
    BackendFault {
        error,
        cause: AudioFailureCause::of_kind(backend.kind()),
        backend: Some(describe_backend_error(backend)),
    }
}

/// A backend error's kind and message, for the log.
fn describe_backend_error(error: &cpal::Error) -> String {
    format!("{:?}: {error}", error.kind())
}

fn map_fault(kind: ErrorKind) -> AudioStreamFault {
    match kind {
        ErrorKind::DeviceBusy => AudioStreamFault::DeviceBusy,
        ErrorKind::DeviceChanged => AudioStreamFault::DeviceChanged,
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => {
            AudioStreamFault::DeviceUnavailable
        }
        ErrorKind::PermissionDenied => AudioStreamFault::PermissionDenied,
        ErrorKind::RealtimeDenied => AudioStreamFault::RealtimeDenied,
        ErrorKind::StreamInvalidated
        | ErrorKind::InvalidInput
        | ErrorKind::UnsupportedConfig
        | ErrorKind::UnsupportedOperation => AudioStreamFault::StreamInvalidated,
        ErrorKind::Xrun => AudioStreamFault::Xrun,
        ErrorKind::ResourceExhausted => AudioStreamFault::ResourceExhausted,
        ErrorKind::BackendError | ErrorKind::Other => AudioStreamFault::Backend,
        _ => AudioStreamFault::Backend,
    }
}

/// The one fault code table, shared by the CPAL callbacks and the native (Android, iOS) ones.
pub(crate) const fn encode_fault(fault: AudioStreamFault) -> u8 {
    match fault {
        AudioStreamFault::DeviceBusy => 1,
        AudioStreamFault::DeviceChanged => 2,
        AudioStreamFault::DeviceUnavailable => 3,
        AudioStreamFault::PermissionDenied => 4,
        AudioStreamFault::RealtimeDenied => 5,
        AudioStreamFault::StreamInvalidated => 6,
        AudioStreamFault::Xrun => 7,
        AudioStreamFault::ResourceExhausted => 8,
        AudioStreamFault::Backend => 9,
    }
}

pub(crate) const fn decode_fault(code: u8) -> Option<AudioStreamFault> {
    match code {
        1 => Some(AudioStreamFault::DeviceBusy),
        2 => Some(AudioStreamFault::DeviceChanged),
        3 => Some(AudioStreamFault::DeviceUnavailable),
        4 => Some(AudioStreamFault::PermissionDenied),
        5 => Some(AudioStreamFault::RealtimeDenied),
        6 => Some(AudioStreamFault::StreamInvalidated),
        7 => Some(AudioStreamFault::Xrun),
        8 => Some(AudioStreamFault::ResourceExhausted),
        9 => Some(AudioStreamFault::Backend),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioPlatformError {
    #[error("audio device id is invalid")]
    DeviceId,
    #[error("selected audio device is unavailable")]
    DeviceUnavailable,
    #[error("audio device configuration is unavailable")]
    Configuration,
    #[error("audio device has no supported f32 or i16 standard-rate format")]
    UnsupportedFormat,
    #[error("input stream build failed: {0:?}")]
    BuildInput(AudioStreamFault),
    #[error("output stream build failed: {0:?}")]
    BuildOutput(AudioStreamFault),
    #[error("input stream start failed: {0:?}")]
    StartInput(AudioStreamFault),
    #[error("output stream start failed: {0:?}")]
    StartOutput(AudioStreamFault),
    #[error("input stream pause failed: {0:?}")]
    PauseInput(AudioStreamFault),
    #[error("output stream pause failed: {0:?}")]
    PauseOutput(AudioStreamFault),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 0.0.1 report logged a bare `Failed`: what the backend said classifies the cause, so
    /// an exclusive-mode refusal or a busy device is told apart from a lost one.
    #[test]
    fn a_backend_error_kind_classifies_the_failure() {
        for (kind, cause) in [
            (ErrorKind::DeviceBusy, AudioFailureCause::Busy),
            (ErrorKind::DeviceNotAvailable, AudioFailureCause::NotFound),
            (ErrorKind::HostUnavailable, AudioFailureCause::NotFound),
            (ErrorKind::StreamInvalidated, AudioFailureCause::NotFound),
            (
                ErrorKind::PermissionDenied,
                AudioFailureCause::PermissionDenied,
            ),
            (
                ErrorKind::UnsupportedConfig,
                AudioFailureCause::UnsupportedFormat,
            ),
            (ErrorKind::BackendError, AudioFailureCause::Unknown),
            (ErrorKind::Other, AudioFailureCause::Unknown),
        ] {
            assert_eq!(AudioFailureCause::of_kind(kind), cause, "{kind:?}");
        }
        let error = cpal::Error::with_message(
            ErrorKind::DeviceBusy,
            "Device or resource busy (os error -2004287478)",
        );
        let fault = backend_fault(
            AudioPlatformError::BuildInput(map_fault(error.kind())),
            &error,
        );
        assert_eq!(fault.cause, AudioFailureCause::Busy);
        assert_eq!(
            fault.backend.as_deref(),
            Some("DeviceBusy: Device or resource busy (os error -2004287478)")
        );
    }

    #[test]
    fn a_platform_error_without_backend_detail_still_classifies() {
        assert_eq!(
            AudioFailureCause::of_platform(AudioPlatformError::DeviceUnavailable),
            AudioFailureCause::NotFound
        );
        assert_eq!(
            AudioFailureCause::of_platform(AudioPlatformError::UnsupportedFormat),
            AudioFailureCause::UnsupportedFormat
        );
        assert_eq!(
            AudioFailureCause::of_platform(AudioPlatformError::StartOutput(
                AudioStreamFault::PermissionDenied
            )),
            AudioFailureCause::PermissionDenied
        );
        assert_eq!(
            AudioFailureCause::of_platform(AudioPlatformError::Configuration),
            AudioFailureCause::Unknown
        );
    }

    /// The log names the device side, the device, whether it was chosen, and the backend's
    /// words; only the first fault is kept.
    #[test]
    fn a_failure_names_its_device_and_the_first_one_is_kept() {
        let side = DeviceSide {
            direction: AudioDirection::Input,
            name: Some("Microphone (Realtek(R) Audio)".to_owned()),
            chosen: true,
        };
        let failed = side.fail(BackendFault {
            error: AudioPlatformError::BuildInput(AudioStreamFault::DeviceBusy),
            cause: AudioFailureCause::Busy,
            backend: Some("DeviceBusy: in use".to_owned()),
        });
        let logged = failed.to_string();
        for part in [
            "Busy",
            "Input (chosen)",
            "Microphone (Realtek(R) Audio)",
            "in use",
        ] {
            assert!(logged.contains(part), "{logged}");
        }
        let slot = AudioFailureSlot::default();
        assert_eq!(slot.get(), None);
        slot.keep(failed.detail.clone());
        slot.keep(
            DeviceSide::unnamed(AudioDirection::Output, false)
                .fail(AudioPlatformError::DeviceUnavailable.into())
                .detail,
        );
        assert_eq!(slot.get(), Some(failed.detail));
    }
}
