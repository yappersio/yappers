use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use super::callback_ring::CallbackRing;

use cpal::{
    Device, DeviceId, ErrorKind, SampleFormat, Stream, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

const NO_FAULT: u8 = 0;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AudioDeviceSelection {
    pub input_device_id: Option<String>,
    pub output_device_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectedAudioDevices {
    pub input_device_id: String,
    pub output_device_id: String,
    pub input_sample_rate_hz: u32,
    pub output_sample_rate_hz: u32,
    pub input_channels: u16,
    pub output_channels: u16,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioCallbackReport {
    pub capture_samples_dropped: u64,
    pub playback_samples_dropped: u64,
    pub playback_samples_missing: u64,
    pub callback_contention_drops: u64,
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

pub struct DesktopAudioStreams {
    input: Stream,
    output: Stream,
    capture: Arc<CallbackRing>,
    playback: Arc<CallbackRing>,
    fault: Arc<AtomicU8>,
    selected: SelectedAudioDevices,
}

impl DesktopAudioStreams {
    pub fn open(selection: &AudioDeviceSelection) -> Result<Self, AudioPlatformError> {
        let host = cpal::default_host();
        let input_device = resolve_device(&host, selection.input_device_id.as_deref(), true)?;
        let output_device = resolve_device(&host, selection.output_device_id.as_deref(), false)?;
        let input_id = device_id(&input_device)?;
        let output_id = device_id(&output_device)?;
        let input_config = select_f32_config(&input_device, true)?;
        let output_config = select_f32_config(&output_device, false)?;
        let input_stream_config = input_config.config();
        let output_stream_config = output_config.config();
        let capture = Arc::new(CallbackRing::new());
        let playback = Arc::new(CallbackRing::new());
        let fault = Arc::new(AtomicU8::new(NO_FAULT));

        let input_capture = capture.clone();
        let input_fault = fault.clone();
        let input_channels = usize::from(input_stream_config.channels);
        let input_error_fault = fault.clone();
        let input = input_device
            .build_input_stream::<f32, _, _>(
                input_stream_config,
                move |samples, _| {
                    if input_fault.load(Ordering::Acquire) == NO_FAULT {
                        input_capture.try_push_interleaved_mono(samples, input_channels);
                    }
                },
                move |error| set_fault(&input_error_fault, error.kind()),
                None,
            )
            .map_err(|error| AudioPlatformError::BuildInput(map_fault(error.kind())))?;

        let output_playback = playback.clone();
        let output_fault = fault.clone();
        let output_channels = usize::from(output_stream_config.channels);
        let output_error_fault = fault.clone();
        let output = output_device
            .build_output_stream::<f32, _, _>(
                output_stream_config,
                move |samples, _| {
                    if output_fault.load(Ordering::Acquire) == NO_FAULT {
                        output_playback.try_fill_interleaved(samples, output_channels);
                    } else {
                        samples.fill(0.0);
                    }
                },
                move |error| set_fault(&output_error_fault, error.kind()),
                None,
            )
            .map_err(|error| AudioPlatformError::BuildOutput(map_fault(error.kind())))?;

        Ok(Self {
            input,
            output,
            capture,
            playback,
            fault,
            selected: SelectedAudioDevices {
                input_device_id: input_id,
                output_device_id: output_id,
                input_sample_rate_hz: input_stream_config.sample_rate,
                output_sample_rate_hz: output_stream_config.sample_rate,
                input_channels: input_stream_config.channels,
                output_channels: output_stream_config.channels,
            },
        })
    }

    pub fn start(&self) -> Result<(), AudioPlatformError> {
        self.output
            .play()
            .map_err(|error| AudioPlatformError::StartOutput(map_fault(error.kind())))?;
        if let Err(error) = self.input.play() {
            let _ = self.output.pause();
            return Err(AudioPlatformError::StartInput(map_fault(error.kind())));
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), AudioPlatformError> {
        let input = self
            .input
            .pause()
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

    pub fn drain_capture(&self, max_samples: usize) -> Vec<f32> {
        self.capture.drain(max_samples)
    }

    pub fn queue_playback(&self, samples: &[f32]) -> usize {
        self.playback.push(samples)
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
            callback_contention_drops: capture.contention.saturating_add(playback.contention),
        }
    }
}

fn resolve_device(
    host: &cpal::Host,
    selected_id: Option<&str>,
    input: bool,
) -> Result<Device, AudioPlatformError> {
    if let Some(selected_id) = selected_id {
        let id = DeviceId::from_str(selected_id).map_err(|_| AudioPlatformError::DeviceId)?;
        return host
            .device_by_id(&id)
            .ok_or(AudioPlatformError::DeviceUnavailable);
    }
    if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    }
    .ok_or(AudioPlatformError::DeviceUnavailable)
}

fn device_id(device: &Device) -> Result<String, AudioPlatformError> {
    device
        .id()
        .map(|id| id.to_string())
        .map_err(|_| AudioPlatformError::DeviceId)
}

fn select_f32_config(
    device: &Device,
    input: bool,
) -> Result<SupportedStreamConfig, AudioPlatformError> {
    let default = if input {
        device.default_input_config()
    } else {
        device.default_output_config()
    };
    if let Ok(default) = default
        && default.sample_format() == SampleFormat::F32
    {
        return Ok(default);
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
    ranges
        .iter()
        .filter(|range| range.sample_format() == SampleFormat::F32)
        .find_map(|range| (*range).try_with_sample_rate(48_000))
        .or_else(|| {
            ranges
                .into_iter()
                .filter(|range| range.sample_format() == SampleFormat::F32)
                .find_map(|range| range.try_with_standard_sample_rate())
        })
        .ok_or(AudioPlatformError::UnsupportedFormat)
}

fn set_fault(fault: &AtomicU8, kind: ErrorKind) {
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

const fn encode_fault(fault: AudioStreamFault) -> u8 {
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

const fn decode_fault(code: u8) -> Option<AudioStreamFault> {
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
    #[error("audio device has no supported f32 standard-rate format")]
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
