use hub_audio::{
    AudioChannels, FRAME_SAMPLES_PER_CHANNEL, NoiseSuppressionLevel, OpusFrameAssembler,
    PROCESSING_BLOCK_SAMPLES, SAMPLE_RATE_HZ, VoiceProcessingConfig, VoiceProcessingError,
    VoiceProcessor,
};

const SAMPLE_RATE_HZ_F32: f32 = SAMPLE_RATE_HZ as f32;

/// Minimal deterministic xorshift64 PRNG so the noise-suppression test does
/// not need an external RNG dependency.
struct Xorshift64(u64);

impl Xorshift64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Returns a value uniformly distributed in `[-1.0, 1.0)`.
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        let unit = (x >> 40) as f32 / 16_777_216.0; // top 24 bits -> [0, 1)
        unit.mul_add(2.0, -1.0)
    }
}

/// Deterministic stand-in for speech: a few harmonically related tones whose
/// fundamental frequency and amplitude both drift slowly and
/// incommensurately, so the signal is spectrally non-stationary (unlike the
/// pure stationary noise used for the noise-suppression test) without
/// needing any recorded audio.
fn speech_like_signal(num_samples: usize) -> Vec<f32> {
    let harmonics = [1.0_f32, 2.0, 3.0, 4.0, 5.0];
    (0..num_samples)
        .map(|n| {
            let t = n as f32 / SAMPLE_RATE_HZ_F32;
            let fundamental_hz = 180.0
                + 40.0 * (std::f32::consts::TAU * 0.7 * t).sin()
                + 15.0 * (std::f32::consts::TAU * 1.9 * t).sin();
            let envelope = 0.55 + 0.45 * (std::f32::consts::TAU * 3.3 * t).sin().abs();
            let tone_sum: f32 = harmonics
                .iter()
                .map(|harmonic| {
                    (std::f32::consts::TAU * fundamental_hz * harmonic * t).sin() / harmonic
                })
                .sum();
            envelope * tone_sum * 0.12
        })
        .collect()
}

/// Applies a simple linear echo path: `delay_samples` of latency and a fixed
/// attenuation, with no near-end talker mixed in.
fn echoed_signal(far_end: &[f32], delay_samples: usize, attenuation: f32) -> Vec<f32> {
    let mut out = vec![0.0_f32; far_end.len()];
    for i in delay_samples..far_end.len() {
        out[i] = far_end[i - delay_samples] * attenuation;
    }
    out
}

/// Sums squared samples as `f64` for precision when comparing block energies
/// across a few seconds of audio.
fn sum_of_squares(samples: &[f32]) -> f64 {
    samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum()
}

#[test]
fn processor_rejects_wrong_block_lengths() {
    match VoiceProcessor::new(
        VoiceProcessingConfig::default(),
        48_000,
        AudioChannels::Stereo,
    ) {
        Ok(_) => panic!("stereo is not supported by this slice"),
        Err(err) => assert_eq!(err, VoiceProcessingError::UnsupportedChannels),
    }

    match VoiceProcessor::new(
        VoiceProcessingConfig::default(),
        48_001,
        AudioChannels::Mono,
    ) {
        Ok(_) => panic!("48001 Hz is not a multiple of 100"),
        Err(err) => assert_eq!(err, VoiceProcessingError::InvalidSampleRate(48_001)),
    }

    let mut processor = match VoiceProcessor::new(
        VoiceProcessingConfig::default(),
        SAMPLE_RATE_HZ,
        AudioChannels::Mono,
    ) {
        Ok(processor) => processor,
        Err(err) => panic!("expected a valid processor, got {err:?}"),
    };
    assert_eq!(processor.block_samples(), PROCESSING_BLOCK_SAMPLES);

    assert_eq!(
        processor.process_render_10ms(&vec![0.0; PROCESSING_BLOCK_SAMPLES - 1]),
        Err(VoiceProcessingError::BlockLength {
            expected: PROCESSING_BLOCK_SAMPLES,
            actual: PROCESSING_BLOCK_SAMPLES - 1,
        })
    );
    assert_eq!(
        processor.process_render_10ms(&vec![0.0; PROCESSING_BLOCK_SAMPLES + 1]),
        Err(VoiceProcessingError::BlockLength {
            expected: PROCESSING_BLOCK_SAMPLES,
            actual: PROCESSING_BLOCK_SAMPLES + 1,
        })
    );

    let mut too_short = vec![0.0; PROCESSING_BLOCK_SAMPLES - 1];
    assert_eq!(
        processor.process_capture_10ms(&mut too_short),
        Err(VoiceProcessingError::BlockLength {
            expected: PROCESSING_BLOCK_SAMPLES,
            actual: PROCESSING_BLOCK_SAMPLES - 1,
        })
    );
    let mut too_long = vec![0.0; PROCESSING_BLOCK_SAMPLES + 1];
    assert_eq!(
        processor.process_capture_10ms(&mut too_long),
        Err(VoiceProcessingError::BlockLength {
            expected: PROCESSING_BLOCK_SAMPLES,
            actual: PROCESSING_BLOCK_SAMPLES + 1,
        })
    );

    // A correctly sized block still works after the rejections above.
    let mut ok_block = vec![0.0; PROCESSING_BLOCK_SAMPLES];
    processor.process_render_10ms(&ok_block).unwrap();
    processor.process_capture_10ms(&mut ok_block).unwrap();
}

#[test]
fn echo_is_cancelled_for_delayed_attenuated_render() {
    let total_samples = (4.0 * SAMPLE_RATE_HZ_F32) as usize;
    let far_end = speech_like_signal(total_samples);
    // 6 blocks of 10 ms = 60 ms acoustic delay, computed from whole blocks
    // so it stays exact rather than depending on float rounding.
    let delay_samples = 6 * PROCESSING_BLOCK_SAMPLES;
    let attenuation = 0.25; // ~-12 dB echo path loss before AEC.
    let near_end_unprocessed = echoed_signal(&far_end, delay_samples, attenuation);

    // Isolate echo cancellation: no NS/AGC2/HPF to confound the measurement.
    let config = VoiceProcessingConfig {
        echo_cancellation: true,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    };
    let mut processor = VoiceProcessor::new(config, SAMPLE_RATE_HZ, AudioChannels::Mono).unwrap();

    let num_blocks = total_samples / PROCESSING_BLOCK_SAMPLES;
    let measure_from_block = 250; // 2.5 s convergence period.
    let mut unprocessed_energy = 0.0_f64;
    let mut processed_energy = 0.0_f64;

    for block_index in 0..num_blocks {
        let start = block_index * PROCESSING_BLOCK_SAMPLES;
        let end = start + PROCESSING_BLOCK_SAMPLES;

        processor.process_render_10ms(&far_end[start..end]).unwrap();

        let mut capture_block = near_end_unprocessed[start..end].to_vec();
        processor.process_capture_10ms(&mut capture_block).unwrap();

        if block_index >= measure_from_block {
            unprocessed_energy += sum_of_squares(&near_end_unprocessed[start..end]);
            processed_energy += sum_of_squares(&capture_block);
        }
    }

    // At least 10 dB of echo return loss enhancement: unprocessed energy
    // must be at least 10x the processed energy. Real AEC3 on an idealized,
    // noise-free, purely linear simulated echo path like this one typically
    // converges far beyond this (tens of dB); 10 dB is a deliberately
    // conservative bound with large margin so the test is not flaky.
    assert!(
        processed_energy <= unprocessed_energy / 10.0,
        "expected >= 10 dB ERLE: unprocessed energy {unprocessed_energy:.6}, processed \
         energy {processed_energy:.6}"
    );
}

#[test]
fn near_end_speech_survives_processing() {
    let total_samples = (3.0 * SAMPLE_RATE_HZ_F32) as usize;
    let near_end_unprocessed = speech_like_signal(total_samples);
    let silence = vec![0.0_f32; PROCESSING_BLOCK_SAMPLES];

    // Sonora's whole pipeline: echo cancellation, NS, AGC2, and HPF all on,
    // matching the real voice-chat configuration. The AI noise suppression
    // has its own tests below: this synthetic tone stack is no recording of a
    // voice, so whether RNNoise keeps it is not what this test is about.
    let mut processor = VoiceProcessor::new(
        VoiceProcessingConfig {
            ai_noise_suppression: false,
            ..VoiceProcessingConfig::default()
        },
        SAMPLE_RATE_HZ,
        AudioChannels::Mono,
    )
    .unwrap();

    let num_blocks = total_samples / PROCESSING_BLOCK_SAMPLES;
    let measure_from_block = 150; // 1.5 s settle for AGC/NS.
    let mut unprocessed_energy = 0.0_f64;
    let mut processed_energy = 0.0_f64;

    for block_index in 0..num_blocks {
        let start = block_index * PROCESSING_BLOCK_SAMPLES;
        let end = start + PROCESSING_BLOCK_SAMPLES;

        // No far-end activity: the other party is silent.
        processor.process_render_10ms(&silence).unwrap();

        let mut capture_block = near_end_unprocessed[start..end].to_vec();
        processor.process_capture_10ms(&mut capture_block).unwrap();

        if block_index >= measure_from_block {
            unprocessed_energy += sum_of_squares(&near_end_unprocessed[start..end]);
            processed_energy += sum_of_squares(&capture_block);
        }
    }

    // Not simply muted: at most ~10 dB of attenuation (processed energy
    // retains at least a tenth of the original). AGC2 legitimately targets
    // a much louder output level than this synthetic signal's, so no upper
    // bound is asserted here; amplification is expected, not a bug.
    assert!(
        processed_energy > 0.0,
        "near-end speech should not be silenced outright"
    );
    assert!(
        processed_energy >= unprocessed_energy / 10.0,
        "near-end speech was over-suppressed: unprocessed energy \
         {unprocessed_energy:.6}, processed energy {processed_energy:.6}"
    );
}

#[test]
fn noise_suppression_reduces_stationary_noise() {
    let total_samples = (3.0 * SAMPLE_RATE_HZ_F32) as usize;
    let mut rng = Xorshift64::new(0x9E37_79B9_7F4A_7C15);
    let noise: Vec<f32> = (0..total_samples).map(|_| rng.next_f32() * 0.08).collect();

    // Isolate noise suppression: no AEC/AGC2/HPF to confound the
    // measurement. `High` targets ~18 dB of suppression on stationary
    // noise once converged (see `sonora::config::NoiseSuppressionLevel`).
    let config = VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: Some(NoiseSuppressionLevel::High),
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    };
    let mut processor = VoiceProcessor::new(config, SAMPLE_RATE_HZ, AudioChannels::Mono).unwrap();

    let num_blocks = total_samples / PROCESSING_BLOCK_SAMPLES;
    let measure_from_block = 150; // 1.5 s convergence period.
    let mut unprocessed_energy = 0.0_f64;
    let mut processed_energy = 0.0_f64;

    for block_index in 0..num_blocks {
        let start = block_index * PROCESSING_BLOCK_SAMPLES;
        let end = start + PROCESSING_BLOCK_SAMPLES;

        let mut capture_block = noise[start..end].to_vec();
        processor.process_capture_10ms(&mut capture_block).unwrap();

        if block_index >= measure_from_block {
            unprocessed_energy += sum_of_squares(&noise[start..end]);
            processed_energy += sum_of_squares(&capture_block);
        }
    }

    // At least 6 dB of reduction: well below the ~18 dB nominal target for
    // `High`, leaving a large margin so the test is not flaky.
    assert!(
        processed_energy <= unprocessed_energy / 3.981,
        "expected >= 6 dB of noise reduction: unprocessed energy \
         {unprocessed_energy:.6}, processed energy {processed_energy:.6}"
    );
}

#[test]
fn two_blocks_form_one_opus_frame() {
    let mut assembler = OpusFrameAssembler::new();
    let first_block = vec![0.5_f32; PROCESSING_BLOCK_SAMPLES];
    let second_block = vec![-0.25_f32; PROCESSING_BLOCK_SAMPLES];

    assert_eq!(assembler.push_block(&first_block).unwrap(), None);
    let frame = assembler
        .push_block(&second_block)
        .unwrap()
        .expect("second block should complete the 20 ms frame");

    assert_eq!(frame.len(), FRAME_SAMPLES_PER_CHANNEL);
    let expected_first = (0.5_f32 * 32_768.0).round() as i16;
    let expected_second = (-0.25_f32 * 32_768.0).round() as i16;
    assert!(
        frame[..PROCESSING_BLOCK_SAMPLES]
            .iter()
            .all(|&sample| sample == expected_first)
    );
    assert!(
        frame[PROCESSING_BLOCK_SAMPLES..]
            .iter()
            .all(|&sample| sample == expected_second)
    );

    // A wrongly sized block is rejected without disturbing assembler state,
    // and a fresh pair of correctly sized blocks still assembles.
    assert_eq!(
        assembler.push_block(&vec![0.0; PROCESSING_BLOCK_SAMPLES - 1]),
        Err(VoiceProcessingError::BlockLength {
            expected: PROCESSING_BLOCK_SAMPLES,
            actual: PROCESSING_BLOCK_SAMPLES - 1,
        })
    );
    assert_eq!(assembler.push_block(&first_block).unwrap(), None);
    assert!(assembler.push_block(&second_block).unwrap().is_some());
}

/// Only RNNoise: nothing of Sonora's pipeline changes the signal, so what
/// comes out is the AI noise suppression's own.
fn ai_only() -> VoiceProcessingConfig {
    VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: true,
        automatic_gain_control: false,
        high_pass_filter: false,
    }
}

fn white_noise(seed: u64, samples: usize, amplitude: f32) -> Vec<f32> {
    let mut rng = Xorshift64::new(seed);
    (0..samples).map(|_| rng.next_f32() * amplitude).collect()
}

/// `signal` through `processor`, one 10 ms block at a time.
fn process_all(processor: &mut VoiceProcessor, signal: &[f32]) -> Vec<f32> {
    let mut output = Vec::with_capacity(signal.len());
    for block in signal.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
        let mut block = block.to_vec();
        processor.process_capture_10ms(&mut block).unwrap();
        output.extend_from_slice(&block);
    }
    output
}

#[test]
fn ai_noise_suppression_attenuates_the_noise_around_a_voice_like_signal() {
    let second = SAMPLE_RATE_HZ as usize;
    // Noise for five seconds, and a voice-like signal over it from 1.5 s to
    // 3.5 s. The noise alone after the voice is what the suppression must
    // remove, measured over the last second, which RNNoise has had half a
    // second to relax into.
    let mut input = white_noise(0x1234_5678_9ABC_DEF1, 5 * second, 0.08);
    let voice = speech_like_signal(2 * second);
    for (sample, voiced) in input[3 * second / 2..7 * second / 2].iter_mut().zip(&voice) {
        *sample += voiced;
    }
    let mut processor =
        VoiceProcessor::new(ai_only(), SAMPLE_RATE_HZ, AudioChannels::Mono).unwrap();
    let output = process_all(&mut processor, &input);

    let tail = 4 * second..5 * second;
    let before = sum_of_squares(&input[tail.clone()]);
    let after = sum_of_squares(&output[tail]);
    // At least 6 dB, a fraction of what RNNoise takes out of steady noise,
    // so the bound holds with a wide margin.
    assert!(
        after <= before / 3.981,
        "expected >= 6 dB of noise reduction: input energy {before:.6}, output energy {after:.6}"
    );
    let probability = processor
        .voice_probability()
        .expect("the AI noise suppression is on");
    assert!(
        (0.0..0.5).contains(&probability),
        "noise alone is not a voice: {probability}"
    );
}

#[test]
fn the_ai_noise_suppression_keeps_its_state_across_blocks_and_forgets_it_on_reset() {
    let signal = white_noise(0x00DD_BA11, 2 * SAMPLE_RATE_HZ as usize, 0.05);
    let split = 100 * PROCESSING_BLOCK_SAMPLES;
    let mut continuous =
        VoiceProcessor::new(ai_only(), SAMPLE_RATE_HZ, AudioChannels::Mono).unwrap();
    let expected = process_all(&mut continuous, &signal);

    let mut reset = VoiceProcessor::new(ai_only(), SAMPLE_RATE_HZ, AudioChannels::Mono).unwrap();
    let before = process_all(&mut reset, &signal[..split]);
    reset.reset_ai_noise_suppression();
    let after = process_all(&mut reset, &signal[split..]);

    assert!(
        before == expected[..split],
        "until the reset the state carries on exactly as a processor that never resets"
    );
    assert!(
        after != expected[split..],
        "the reset started the suppression over from a clean state"
    );
}
