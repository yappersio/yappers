use std::collections::VecDeque;

use hub_audio::FRAME_SAMPLES_PER_CHANNEL;

use crate::{MonoResampler, ResamplerError};

const MAX_CAPTURE_FRAMES: usize = 8;
const DEVICE_BUFFER_MILLIS: u32 = 300;
/// What playback queues for the output device before it starts, and again
/// after its queue ran dry: four 20 ms frames, so it starts with room for a
/// late session tick and the device callback's own period.
const PLAYBACK_PREROLL_MILLIS: u32 = 80;
/// The average the output device's queue is steered to: 60 ms, so a session
/// tick the scheduler holds up by a frame or two never runs the device dry.
/// The network's own jitter is NetEq's to absorb; this only covers the
/// local timer and the device.
const PLAYBACK_TARGET_MILLIS: u32 = 60;
/// Most the output device's queue is handed; the rest waits here, where an
/// excess can be cut with a crossfade.
const PLAYBACK_CEILING_MILLIS: u32 = 120;
/// Queued playback beyond this is cut back to the target at once rather
/// than steered down: only a stalled output device or session gets there.
const PLAYBACK_TRIM_MILLIS: u32 = 200;
/// How far the playback rate bends per unit of relative queue error, and at
/// most: 0.5 %, about 9 cents of pitch, which no listener notices in speech,
/// and far more than the drift between two devices' clocks (0.01 % to
/// 0.1 %). With the queue's running average this settles in about 1.5 s.
const PLAYBACK_STEER_GAIN: f64 = 0.02;
const MAX_PLAYBACK_STEER: f64 = 0.005;
/// Smallest change of the playback rate worth handing to the resampler.
const PLAYBACK_STEER_STEP: f64 = 0.000_05;
/// Weight of each queue observation in the queue's running average: the
/// worker observes every 5 ms, so the average spans about 320 ms, sixteen
/// of the queue's 20 ms saw-teeth.
const PLAYBACK_LEVEL_SMOOTHING: f64 = 1.0 / 64.0;
/// Samples over which a trim crossfades what stays over what is cut.
const TRIM_CROSSFADE_SAMPLES: usize = 96;

/// Resamples capture to the hub's 48 kHz frames and the hub's playout to the
/// output device.
///
/// The session's 20 ms ticks and the output device run on different clocks,
/// so playback steers its resampling rate by up to [`MAX_PLAYBACK_STEER`] to
/// hold the device's queue at its target on average: it neither runs dry,
/// which is heard as a crackle, nor grows into delay. The resampler keeps
/// its state across gaps in the playout.
pub struct DesktopAudioPipeline {
    capture: MonoResampler,
    playback: MonoResampler,
    capture_input: VecDeque<f32>,
    capture_hub: VecDeque<f32>,
    playback_device: VecDeque<f32>,
    capture_input_limit: usize,
    playback_device_limit: usize,
    playback_preroll: usize,
    playback_target: usize,
    playback_ceiling: usize,
    playback_trim: usize,
    /// Running average of the device's queue plus this one's, while the
    /// device plays.
    playback_level: Option<f64>,
    /// The playback rate relative to nominal, as last handed to the
    /// resampler.
    playback_steer: f64,
    capture_samples_dropped: u64,
    playback_samples_dropped: u64,
    playback_samples_trimmed: u64,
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
            capture_input_limit: device_samples(input_sample_rate_hz, DEVICE_BUFFER_MILLIS)?,
            playback_device_limit: device_samples(output_sample_rate_hz, DEVICE_BUFFER_MILLIS)?,
            playback_preroll: device_samples(output_sample_rate_hz, PLAYBACK_PREROLL_MILLIS)?,
            playback_target: device_samples(output_sample_rate_hz, PLAYBACK_TARGET_MILLIS)?,
            playback_ceiling: device_samples(output_sample_rate_hz, PLAYBACK_CEILING_MILLIS)?,
            playback_trim: device_samples(output_sample_rate_hz, PLAYBACK_TRIM_MILLIS)?,
            playback_level: None,
            playback_steer: 1.0,
            capture_samples_dropped: 0,
            playback_samples_dropped: 0,
            playback_samples_trimmed: 0,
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

    /// How many capture frames [`Self::next_capture_frame`] has ready.
    #[must_use]
    pub fn capture_frames_ready(&self) -> usize {
        self.capture_hub.len() / FRAME_SAMPLES_PER_CHANNEL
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

    /// What the output device's queue, holding `device_queued` samples,
    /// should take now. Also steers the playback rate toward the queue's
    /// target and cuts a gross excess with a crossfade.
    ///
    /// A device queue that ran dry is refilled only once the preroll is
    /// ready, so playback restarts with headroom instead of running dry
    /// again at the next tick.
    pub fn drain_playback_for_device(
        &mut self,
        device_queued: usize,
    ) -> Result<Vec<f32>, AudioPipelineError> {
        let level = device_queued.saturating_add(self.playback_device.len());
        self.steer_playback(device_queued, level)?;
        if level > self.playback_trim {
            self.trim_playback(level - self.playback_target);
        }
        if device_queued == 0 && self.playback_device.len() < self.playback_preroll {
            return Ok(Vec::new());
        }
        let count = self
            .playback_ceiling
            .saturating_sub(device_queued)
            .min(self.playback_device.len());
        Ok(self.playback_device.drain(..count).collect())
    }

    pub fn clear_capture(&mut self) {
        self.capture_input.clear();
        self.capture_hub.clear();
    }

    #[must_use]
    pub const fn report(&self) -> AudioPipelineReport {
        AudioPipelineReport {
            capture_samples_dropped: self.capture_samples_dropped,
            playback_samples_dropped: self.playback_samples_dropped,
            playback_samples_trimmed: self.playback_samples_trimmed,
        }
    }

    /// Bends the playback rate in proportion to how far the queue's running
    /// average is from its target: faster while too much is queued, slower
    /// while too little. Nothing is steered while the device is not playing,
    /// and playback starts again at the nominal rate.
    fn steer_playback(&mut self, device_queued: usize, level: usize) -> Result<(), ResamplerError> {
        let target = self.playback_target as f64;
        let steer = if device_queued == 0 {
            self.playback_level = None;
            1.0
        } else {
            let average = self.playback_level.unwrap_or(target);
            let average = average + (level as f64 - average) * PLAYBACK_LEVEL_SMOOTHING;
            self.playback_level = Some(average);
            let error = (average - target) / target;
            1.0 - (error * PLAYBACK_STEER_GAIN).clamp(-MAX_PLAYBACK_STEER, MAX_PLAYBACK_STEER)
        };
        if (steer - self.playback_steer).abs() >= PLAYBACK_STEER_STEP {
            self.playback.set_clock_drift(steer)?;
            self.playback_steer = steer;
        }
        Ok(())
    }

    /// Cuts up to `excess` samples from the front of the queued playback,
    /// crossfading the samples before the cut into those after it, so the
    /// device hears no step.
    fn trim_playback(&mut self, excess: usize) {
        let queue = &mut self.playback_device;
        let cut = excess.min(queue.len().saturating_sub(TRIM_CROSSFADE_SAMPLES));
        if cut == 0 {
            return;
        }
        let faded = (0..TRIM_CROSSFADE_SAMPLES)
            .map(|index| {
                let weight = (index + 1) as f32 / (TRIM_CROSSFADE_SAMPLES + 1) as f32;
                queue[index] * (1.0 - weight) + queue[cut + index] * weight
            })
            .collect::<Vec<_>>();
        queue.drain(..cut + TRIM_CROSSFADE_SAMPLES);
        for sample in faded.into_iter().rev() {
            queue.push_front(sample);
        }
        self.playback_samples_trimmed = self
            .playback_samples_trimmed
            .saturating_add(u64::try_from(cut).unwrap_or(u64::MAX));
    }
}

fn device_samples(sample_rate_hz: u32, millis: u32) -> Result<usize, AudioPipelineError> {
    usize::try_from(sample_rate_hz / 1_000 * millis)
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
    /// Queued playback cut to take back the delay a stall left behind.
    pub playback_samples_trimmed: u64,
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
