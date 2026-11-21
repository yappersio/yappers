use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use super::{callback_ring::CallbackRing, devices::default_microphone};

use cpal::{
    Device, DeviceId, ErrorKind, SampleFormat, Stream, SupportedStreamConfig,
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

pub struct DesktopAudioStreams {
    /// `None` without a microphone (see [`SelectedAudioDevices::input_device_id`]).
    input: Option<Stream>,
    output: Stream,
    capture: Arc<CallbackRing>,
    playback: Arc<CallbackRing>,
    fault: Arc<AtomicU8>,
    selected: SelectedAudioDevices,
}

impl DesktopAudioStreams {
    /// Opens the selected devices. A selected input that is gone fails; the system default
    /// input is its microphone ([`default_microphone`]), and without one the streams open with
    /// playback alone, so the call is heard and this device stays silent.
    pub fn open(selection: &AudioDeviceSelection) -> Result<Self, AudioPlatformError> {
        Self::open_with(selection, true)
    }

    /// Opens the selected output alone, never a microphone: a local sound
    /// preview outside a call plays here (soundboard design 4.6).
    pub fn open_playback(selection: &AudioDeviceSelection) -> Result<Self, AudioPlatformError> {
        Self::open_with(selection, false)
    }

    fn open_with(
        selection: &AudioDeviceSelection,
        capture: bool,
    ) -> Result<Self, AudioPlatformError> {
        let host = cpal::default_host();
        let input_device = match selection.input_device_id.as_deref() {
            _ if !capture => None,
            Some(id) => Some(device_by_id(&host, id)?),
            None => default_microphone(&host),
        };
        let output_device = match selection.output_device_id.as_deref() {
            Some(id) => device_by_id(&host, id)?,
            None => host
                .default_output_device()
                .ok_or(AudioPlatformError::DeviceUnavailable)?,
        };
        let output_id = device_id(&output_device)?;
        let (output_config, output_format) = select_stream_config(&output_device, false)?;
        let output_stream_config = output_config.config();
        let input = input_device
            .map(|device| {
                let (config, format) = select_stream_config(&device, true)?;
                Ok::<_, AudioPlatformError>((device_id(&device)?, device, config.config(), format))
            })
            .transpose()?;
        // Without a microphone the capture side keeps the output's rate: nothing ever lands.
        let (input_rate, input_channels, input_format) = input.as_ref().map_or(
            (output_stream_config.sample_rate, 1, AudioSampleFormat::F32),
            |(_, _, config, format)| (config.sample_rate, config.channels, *format),
        );
        let capture = Arc::new(CallbackRing::new(ring_samples(input_rate)));
        let playback = Arc::new(CallbackRing::new(ring_samples(
            output_stream_config.sample_rate,
        )));
        let fault = Arc::new(AtomicU8::new(NO_FAULT));

        let input_id = input.as_ref().map(|(id, ..)| id.clone());
        let input = input
            .map(|(_, device, config, format)| {
                build_input_stream(&device, format, config, capture.clone(), fault.clone())
            })
            .transpose()?;
        let output = build_output_stream(
            &output_device,
            output_format,
            output_stream_config,
            playback.clone(),
            fault.clone(),
        )?;

        Ok(Self {
            input,
            output,
            capture,
            playback,
            fault,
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
        })
    }

    pub fn start(&self) -> Result<(), AudioPlatformError> {
        self.output
            .play()
            .map_err(|error| AudioPlatformError::StartOutput(map_fault(error.kind())))?;
        if let Some(Err(error)) = self.input.as_ref().map(StreamTrait::play) {
            let _ = self.output.pause();
            return Err(AudioPlatformError::StartInput(map_fault(error.kind())));
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), AudioPlatformError> {
        let input = self
            .input
            .as_ref()
            .map_or(Ok(()), StreamTrait::pause)
            .map_err(|error| AudioPlatformError::PauseInput(map_fault(error.kind())));
        let output = self
            .output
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

    /// Samples queued for the output callback that it has not played yet.
    #[must_use]
    pub fn playback_queued(&self) -> usize {
        self.playback.len()
    }

    #[must_use]
    pub fn fault(&self) -> Option<AudioStreamFault> {
        decode_fault(self.fault.load(Ordering::Acquire))
    }

    #[must_use]
    pub fn callback_report(&self) -> AudioCallbackReport {
        let capture = self.capture.report();
        let playback = self.playback.report();
        AudioCallbackReport {
            capture_samples_dropped: capture.dropped,
            playback_samples_dropped: playback.dropped,
            playback_samples_missing: playback.missing,
        }
    }
}

fn ring_samples(sample_rate_hz: u32) -> usize {
    usize::try_from(sample_rate_hz / 1_000 * CALLBACK_RING_MILLIS)
        .expect("a u32 fits a usize on every desktop target")
}

fn device_by_id(host: &cpal::Host, selected_id: &str) -> Result<Device, AudioPlatformError> {
    let id = DeviceId::from_str(selected_id).map_err(|_| AudioPlatformError::DeviceId)?;
    host.device_by_id(&id)
        .ok_or(AudioPlatformError::DeviceUnavailable)
}

fn device_id(device: &Device) -> Result<String, AudioPlatformError> {
    device
        .id()
        .map(|id| id.to_string())
        .map_err(|_| AudioPlatformError::DeviceId)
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
) -> Result<(SupportedStreamConfig, AudioSampleFormat), AudioPlatformError> {
    let default = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    };
    if let Ok(default) = default
        && let Some(format) = audio_sample_format(default.sample_format())
    {
        return Ok((default, format));
    }
    let ranges = if input {
        device
            .supported_input_configs()
            .map_err(|_| AudioPlatformError::Configuration)?
            .collect::<Vec<_>>()
    } else {
        device
            .supported_output_configs()
            .map_err(|_| AudioPlatformError::Configuration)?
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
    Err(AudioPlatformError::UnsupportedFormat)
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
    fault: Arc<AtomicU8>,
) -> Result<Stream, AudioPlatformError> {
    let channels = usize::from(stream_config.channels);
    let error_fault = fault.clone();
    let built = match format {
        AudioSampleFormat::F32 => device.build_input_stream::<f32, _, _>(
            stream_config,
            move |samples: &[f32], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    capture.push_interleaved_mono(samples, channels);
                }
            },
            move |error| set_fault(&error_fault, error.kind()),
            None,
        ),
        AudioSampleFormat::I16 => device.build_input_stream::<i16, _, _>(
            stream_config,
            move |samples: &[i16], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    capture.push_interleaved_mono(samples, channels);
                }
            },
            move |error| set_fault(&error_fault, error.kind()),
            None,
        ),
    };
    built.map_err(|error| AudioPlatformError::BuildInput(map_fault(error.kind())))
}

/// Builds the output stream in whichever of the two formats `format` names,
/// filling every played-out frame from the mono `f32` playback ring (see
/// `callback_ring::CallbackRing::fill_interleaved`).
fn build_output_stream(
    device: &Device,
    format: AudioSampleFormat,
    stream_config: cpal::StreamConfig,
    playback: Arc<CallbackRing>,
    fault: Arc<AtomicU8>,
) -> Result<Stream, AudioPlatformError> {
    let channels = usize::from(stream_config.channels);
    let error_fault = fault.clone();
    let built = match format {
        AudioSampleFormat::F32 => device.build_output_stream::<f32, _, _>(
            stream_config,
            move |samples: &mut [f32], _| {
                if fault.load(Ordering::Acquire) == NO_FAULT {
                    playback.fill_interleaved(samples, channels);
                } else {
                    samples.fill(0.0_f32);
                }
            },
            move |error| set_fault(&error_fault, error.kind()),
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
            },
            move |error| set_fault(&error_fault, error.kind()),
            None,
        ),
    };
    built.map_err(|error| AudioPlatformError::BuildOutput(map_fault(error.kind())))
}

/// Latches the first fault a stream reports, which stops the streams. An
/// over- or underrun is no fault: the stream runs on past it.
fn set_fault(fault: &AtomicU8, kind: ErrorKind) {
    if kind == ErrorKind::Xrun {
        return;
    }
    let code = encode_fault(map_fault(kind));
    let _ = fault.compare_exchange(NO_FAULT, code, Ordering::AcqRel, Ordering::Acquire);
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
