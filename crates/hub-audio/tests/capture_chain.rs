use hub_audio::{
    CaptureChain, FRAME_SAMPLES_PER_CHANNEL, GATE_HOLD_FRAMES, MAX_GATE_SENSITIVITY,
    VoiceProcessingConfig, VoiceProcessingError, VoiceTuning,
};

/// No stage of the pipeline, so a frame comes out as it went in.
fn plain() -> VoiceProcessingConfig {
    VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    }
}

fn tuning(ai_noise_suppression: bool, gate_sensitivity: u8) -> VoiceTuning {
    VoiceTuning {
        ai_noise_suppression,
        gate_sensitivity,
    }
}

/// A 500 Hz tone, a whole number of cycles in the frame.
fn tone(amplitude: f32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * 500.0 * sample as f32 / 48_000.0;
            (phase.sin() * amplitude) as i16
        })
        .collect()
}

/// About -15 dB below full scale: level 0.75 on the meter.
const LOUD: f32 = 8_000.0;
/// About -44 dB below full scale: level 0.27 on the meter.
const QUIET: f32 = 300.0;

#[test]
fn a_frame_passes_a_plain_chain_untouched_and_its_level_is_reported() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    let frame = tone(LOUD);
    let processed = chain.process(&frame, false).unwrap();
    assert_eq!(processed.pcm.as_slice(), frame.as_slice());
    assert!(processed.open, "the gate starts wide open");
    assert!(
        (0.7..0.8).contains(&processed.level),
        "a tone of 8000 reads about -15 dB: {}",
        processed.level
    );
}

#[test]
fn a_frame_quieter_than_the_sensitivity_is_replaced_by_silence() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    chain.set_tuning(tuning(false, 50)).unwrap();

    let quiet = chain.process(&tone(QUIET), false).unwrap();
    assert!(!quiet.open);
    assert!(quiet.pcm.iter().all(|sample| *sample == 0));
    assert!(
        (0.2..0.35).contains(&quiet.level),
        "the level is read before the gate: {}",
        quiet.level
    );

    let loud = tone(LOUD);
    let processed = chain.process(&loud, false).unwrap();
    assert!(processed.open);
    assert_eq!(processed.pcm.as_slice(), loud.as_slice());
}

#[test]
fn the_gate_stays_open_through_a_gap_in_the_voice_and_then_closes() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    chain.set_tuning(tuning(false, 50)).unwrap();
    assert!(chain.process(&tone(LOUD), false).unwrap().open);

    let quiet = tone(QUIET);
    for frame in 0..GATE_HOLD_FRAMES {
        let held = chain.process(&quiet, false).unwrap();
        assert!(held.open, "hold frame {frame}");
        assert_eq!(
            held.pcm.as_slice(),
            quiet.as_slice(),
            "the tail of a word is not cut"
        );
    }
    let closed = chain.process(&quiet, false).unwrap();
    assert!(!closed.open, "the hold is over");
    assert!(closed.pcm.iter().all(|sample| *sample == 0));
}

#[test]
fn retuning_reaches_the_chain_while_it_runs() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    assert_eq!(chain.tuning(), tuning(false, 0));

    chain.set_tuning(tuning(true, 30)).unwrap();
    assert_eq!(
        chain.tuning(),
        tuning(true, 30),
        "the AI switch and the gate"
    );
    assert_eq!(
        chain.process(&tone(LOUD), false).unwrap().pcm.len(),
        FRAME_SAMPLES_PER_CHANNEL,
        "the chain keeps processing with RNNoise ahead of the rest"
    );

    chain.set_tuning(tuning(false, 200)).unwrap();
    assert_eq!(
        chain.tuning(),
        tuning(false, MAX_GATE_SENSITIVITY),
        "a sensitivity beyond the range is held to it"
    );
}

#[test]
fn a_discontinuity_makes_the_ai_noise_suppression_start_over() {
    let ai = VoiceProcessingConfig {
        ai_noise_suppression: true,
        ..plain()
    };
    // Noise, so the frames differ from one to the next.
    let frames: Vec<Vec<i16>> = (0..30_u32)
        .map(|frame| {
            (0..FRAME_SAMPLES_PER_CHANNEL as u32)
                .map(|sample| {
                    let mixed = (frame * 977 + sample).wrapping_mul(2_654_435_761);
                    ((mixed >> 20) as i16 & 0x0fff) - 0x0800
                })
                .collect()
        })
        .collect();
    let mut steady = CaptureChain::new(ai).unwrap();
    let mut restarted = CaptureChain::new(ai).unwrap();
    for (index, frame) in frames.iter().enumerate() {
        let discontinuous = index == 20;
        let steady = steady.process(frame, false).unwrap();
        let restarted = restarted.process(frame, discontinuous).unwrap();
        if index < 20 {
            assert_eq!(steady.level, restarted.level, "frame {index} runs alike");
        } else if index == 20 {
            assert_ne!(
                steady.level, restarted.level,
                "the frame after a device change is processed from a clean state"
            );
        }
    }
}

#[test]
fn a_frame_of_the_wrong_size_is_refused() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    assert_eq!(
        chain.process(&tone(LOUD)[1..], false).err(),
        Some(VoiceProcessingError::BlockLength {
            expected: FRAME_SAMPLES_PER_CHANNEL,
            actual: FRAME_SAMPLES_PER_CHANNEL - 1,
        })
    );
    chain.process(&tone(LOUD), false).unwrap();
}
