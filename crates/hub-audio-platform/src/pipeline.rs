use std::collections::VecDeque;

use hub_audio::FRAME_SAMPLES_PER_CHANNEL;

use crate::{MonoResampler, ResamplerError};

const MAX_CAPTURE_FRAMES: usize = 8;
const DEVICE_BUFFER_MILLIS: u32 = 200;

pub struct DesktopAudioPipeline {
    capture: MonoResampler,
    playback: MonoResampler,
    capture_input: VecDeque<f32>,
    capture_hub: VecDeque<f32>,
    playback_device: VecDeque<f32>,
    capture_input_limit: usize,
    playback_device_limit: usize,
    capture_samples_dropped: u64,
    playback_samples_dropped: u64,
}

impl DesktopAudioPipeline {
    pub fn new(
        input_sample_rate_hz: u32,
        output_sample_rate_hz: u32,
    ) -> Result<Self, AudioPipelineError> {
        Ok(Self {
            capture: MonoResampler::capture_to_hub(input_sample_rate_hz)?,
            playback: MonoResampler::hub_to_playback(output_sample_rate_hz)?,
            capture_input: VecDeque::new(),
            capture_hub: VecDeque::new(),
            playback_device: VecDeque::new(),
            capture_input_limit: device_buffer_samples(input_sample_rate_hz)?,
            playback_device_limit: device_buffer_samples(output_sample_rate_hz)?,
            capture_samples_dropped: 0,
            playback_samples_dropped: 0,
        })
    }

    pub fn push_capture(&mut self, samples: &[f32]) -> Result<(), AudioPipelineError> {
        self.capture_samples_dropped = self.capture_samples_dropped.saturating_add(push_bounded(
            &mut self.capture_input,
            samples.iter().copied(),
            self.capture_input_limit,
        ));
        while self.capture_input.len() >= self.capture.input_frames_next() {
            let needed = self.capture.input_frames_next();
            let input = self.capture_input.drain(..needed).collect::<Vec<_>>();
            let output = self.capture.process(&input)?.to_vec();
            self.capture_samples_dropped =
                self.capture_samples_dropped.saturating_add(push_bounded(
                    &mut self.capture_hub,
                    output,
                    FRAME_SAMPLES_PER_CHANNEL * MAX_CAPTURE_FRAMES,
                ));
        }
        Ok(())
    }

    pub fn next_capture_frame(&mut self) -> Option<Vec<i16>> {
        if self.capture_hub.len() < FRAME_SAMPLES_PER_CHANNEL {
            return None;
        }
        Some(
            self.capture_hub
                .drain(..FRAME_SAMPLES_PER_CHANNEL)
                .map(float_to_pcm)
                .collect(),
        )
    }

    pub fn queue_playout(&mut self, pcm: &[i16]) -> Result<(), AudioPipelineError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(AudioPipelineError::PlayoutSamples(pcm.len()));
        }
        let mut offset = 0;
        while offset < pcm.len() {
            let needed = self.playback.input_frames_next();
            let end = offset
                .checked_add(needed)
                .filter(|end| *end <= pcm.len())
                .ok_or(AudioPipelineError::PlaybackChunk)?;
            let input = pcm[offset..end]
                .iter()
                .map(|sample| f32::from(*sample) / f32::from(i16::MAX))
                .collect::<Vec<_>>();
            let output = self.playback.process(&input)?.to_vec();
            self.playback_samples_dropped =
                self.playback_samples_dropped.saturating_add(push_bounded(
                    &mut self.playback_device,
                    output,
                    self.playback_device_limit,
                ));
            offset = end;
        }
        Ok(())
    }

    pub fn drain_playback(&mut self, max_samples: usize) -> Vec<f32> {
        let count = max_samples.min(self.playback_device.len());
        self.playback_device.drain(..count).collect()
    }

    pub fn clear_capture(&mut self) {
        self.capture_input.clear();
        self.capture_hub.clear();
    }

    pub fn set_capture_clock_drift(
        &mut self,
        relative_to_nominal: f64,
    ) -> Result<(), AudioPipelineError> {
        self.capture.set_clock_drift(relative_to_nominal)?;
        Ok(())
    }

    pub fn set_playback_clock_drift(
        &mut self,
        relative_to_nominal: f64,
    ) -> Result<(), AudioPipelineError> {
        self.playback.set_clock_drift(relative_to_nominal)?;
        Ok(())
    }

    #[must_use]
    pub const fn report(&self) -> AudioPipelineReport {
        AudioPipelineReport {
            capture_samples_dropped: self.capture_samples_dropped,
            playback_samples_dropped: self.playback_samples_dropped,
        }
    }
}

fn device_buffer_samples(sample_rate_hz: u32) -> Result<usize, AudioPipelineError> {
    usize::try_from(sample_rate_hz / 1_000 * DEVICE_BUFFER_MILLIS)
        .ok()
        .filter(|samples| *samples > 0)
        .ok_or(AudioPipelineError::SampleRate)
}

fn push_bounded<T>(
    queue: &mut VecDeque<T>,
    values: impl IntoIterator<Item = T>,
    capacity: usize,
) -> u64 {
    let mut dropped = 0_u64;
    for value in values {
        if queue.len() == capacity {
            queue.pop_front();
            dropped = dropped.saturating_add(1);
        }
        queue.push_back(value);
    }
    dropped
}

fn float_to_pcm(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioPipelineReport {
    pub capture_samples_dropped: u64,
    pub playback_samples_dropped: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioPipelineError {
    #[error("desktop audio sample rate cannot form a bounded device buffer")]
    SampleRate,
    #[error("desktop playout frame has {0} samples instead of 960")]
    PlayoutSamples(usize),
    #[error("desktop playout frame does not align with the resampler chunk")]
    PlaybackChunk,
    #[error(transparent)]
    Resampler(#[from] ResamplerError),
}
