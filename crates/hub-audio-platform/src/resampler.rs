use audioadapter_buffers::direct::InterleavedSlice;
use hub_audio::SAMPLE_RATE_HZ;
use rubato::{
    Adjustable, Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType,
    WindowFunction,
};

pub const RESAMPLER_CHUNK_FRAMES: usize = 480;
pub const MAX_CLOCK_DRIFT_RATIO: f64 = 1.02;
const SINC_LENGTH: usize = 128;
const OVERSAMPLING_FACTOR: usize = 128;

pub struct MonoResampler {
    input_rate_hz: u32,
    output_rate_hz: u32,
    resampler: Async<f32>,
    output: Vec<f32>,
}

impl MonoResampler {
    pub fn new(input_rate_hz: u32, output_rate_hz: u32) -> Result<Self, ResamplerError> {
        if input_rate_hz == 0 || output_rate_hz == 0 {
            return Err(ResamplerError::SampleRate);
        }
        let nominal_ratio = f64::from(output_rate_hz) / f64::from(input_rate_hz);
        let window = WindowFunction::Blackman2;
        let parameters = SincInterpolationParameters::new(SINC_LENGTH, window)
            .interpolation(SincInterpolationType::Cubic)
            .oversampling_factor(OVERSAMPLING_FACTOR);
        let resampler = Async::<f32>::new_sinc(
            nominal_ratio,
            MAX_CLOCK_DRIFT_RATIO,
            &parameters,
            RESAMPLER_CHUNK_FRAMES,
            1,
            FixedAsync::Input,
        )
        .map_err(|_| ResamplerError::Construction)?;
        let output = vec![0.0; resampler.output_frames_max()];
        Ok(Self {
            input_rate_hz,
            output_rate_hz,
            resampler,
            output,
        })
    }

    pub fn capture_to_hub(input_rate_hz: u32) -> Result<Self, ResamplerError> {
        Self::new(input_rate_hz, SAMPLE_RATE_HZ)
    }

    pub fn hub_to_playback(output_rate_hz: u32) -> Result<Self, ResamplerError> {
        Self::new(SAMPLE_RATE_HZ, output_rate_hz)
    }

    #[must_use]
    pub const fn input_rate_hz(&self) -> u32 {
        self.input_rate_hz
    }

    #[must_use]
    pub const fn output_rate_hz(&self) -> u32 {
        self.output_rate_hz
    }

    #[must_use]
    pub fn input_frames_next(&self) -> usize {
        self.resampler.input_frames_next()
    }

    pub fn process<'output>(
        &'output mut self,
        input: &[f32],
    ) -> Result<&'output [f32], ResamplerError> {
        let needed = self.resampler.input_frames_next();
        if input.len() != needed {
            return Err(ResamplerError::InputFrames {
                expected: needed,
                actual: input.len(),
            });
        }
        let input = InterleavedSlice::new(input, 1, needed).map_err(|_| ResamplerError::Buffer)?;
        let output_frames = self.resampler.output_frames_max();
        let mut output = InterleavedSlice::new_mut(&mut self.output, 1, output_frames)
            .map_err(|_| ResamplerError::Buffer)?;
        let (_, produced) = self
            .resampler
            .process_into_buffer(&input, &mut output, None)
            .map_err(|_| ResamplerError::Process)?;
        Ok(&self.output[..produced])
    }

    pub fn set_clock_drift(&mut self, relative_to_nominal: f64) -> Result<(), ResamplerError> {
        if !(1.0 / MAX_CLOCK_DRIFT_RATIO..=MAX_CLOCK_DRIFT_RATIO).contains(&relative_to_nominal) {
            return Err(ResamplerError::ClockDrift);
        }
        self.resampler
            .set_resample_ratio_relative(relative_to_nominal, true)
            .map_err(|_| ResamplerError::ClockDrift)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ResamplerError {
    #[error("audio sample rate must be nonzero")]
    SampleRate,
    #[error("audio resampler construction failed")]
    Construction,
    #[error("audio resampler buffer shape is invalid")]
    Buffer,
    #[error("audio resampler expected {expected} input frames, got {actual}")]
    InputFrames { expected: usize, actual: usize },
    #[error("audio resampling failed")]
    Process,
    #[error("audio clock drift adjustment is outside bounds")]
    ClockDrift,
}
