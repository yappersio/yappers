use hub_audio::{
    CAPTURE_HOLD_SAMPLES, CaptureChain, EchoReference, FRAME_SAMPLES_PER_CHANNEL, GATE_HOLD_FRAMES,
    GATE_RELEASE_SAMPLES, MAX_GATE_SENSITIVITY, VoiceProcessingConfig, VoiceProcessingError,
    VoiceTuning,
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

/// A 100 Hz tone starting at full amplitude, as a word may resume mid-cycle. Its own step
/// between samples (about 105 PCM16 counts at 8000) is small next to a gate's.
fn tone_at_once(amplitude: f32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * 100.0 * sample as f32 / 48_000.0;
            (phase.cos() * amplitude) as i16
        })
        .collect()
}

/// About -15 dB below full scale: level 0.75 on the meter.
const LOUD: f32 = 8_000.0;
/// About -44 dB below full scale: level 0.27 on the meter.
const QUIET: f32 = 300.0;

#[test]
fn a_frame_passes_a_plain_chain_untouched_once_the_gate_has_ramped_in() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    let frame = tone(LOUD);
    let opening = chain.process(&frame, false).unwrap();
    assert!(opening.open, "the gate starts wide open");
    assert_ne!(
        opening.pcm.as_slice(),
        frame.as_slice(),
        "the gate fades its opening frame in over 5 ms"
    );
    let processed = chain.process(&frame, false).unwrap();
    assert_eq!(processed.pcm.as_slice(), frame.as_slice());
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
    let opening = chain.process(&loud, false).unwrap();
    assert!(opening.open);
    assert_ne!(opening.pcm.as_slice(), loud.as_slice(), "the gate ramps in");
    let processed = chain.process(&loud, false).unwrap();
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
    let closing = chain.process(&quiet, false).unwrap();
    assert!(!closing.open, "the hold is over");
    assert!(
        closing.pcm.iter().any(|sample| *sample != 0),
        "the release still carries the fading tail, instead of stepping to silence"
    );
    for _ in 0..GATE_RELEASE_SAMPLES.div_ceil(FRAME_SAMPLES_PER_CHANNEL) {
        chain.process(&quiet, false).unwrap();
    }
    let closed = chain.process(&quiet, false).unwrap();
    assert!(closed.pcm.iter().all(|sample| *sample == 0));
}

#[test]
fn the_gate_ramps_both_edges_so_no_transition_steps_the_waveform() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    chain.set_tuning(tuning(false, 50)).unwrap();
    // A hand-off mid-cycle: without an attack the first carried sample would step from zero to
    // the tone's full amplitude.
    let opening = chain.process(&tone_at_once(LOUD), false).unwrap();
    assert!(opening.open);
    assert!(
        i32::from(opening.pcm[0]).abs() < 200,
        "the first sample rises from silence, not to {LOUD}"
    );
    assert!(
        i32::from(opening.pcm[FRAME_SAMPLES_PER_CHANNEL - 1]).abs() > 4_000,
        "5 ms later the tone is at full gain"
    );
    // The close after the hold: 300 counts would step to zero in one sample if it snapped.
    let quiet = tone_at_once(QUIET);
    for _ in 0..GATE_HOLD_FRAMES {
        chain.process(&quiet, false).unwrap();
    }
    let mut played = Vec::new();
    for _ in 0..=GATE_RELEASE_SAMPLES.div_ceil(FRAME_SAMPLES_PER_CHANNEL) {
        played.extend(chain.process(&quiet, false).unwrap().pcm);
    }
    let largest_step = played
        .windows(2)
        .map(|pair| (i32::from(pair[1]) - i32::from(pair[0])).abs())
        .max()
        .unwrap_or(0);
    assert!(
        largest_step < 200,
        "the gate stepped the waveform by {largest_step} PCM16 counts"
    );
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

/// Playback goes on while the microphone is muted, so the echo canceller's queue of
/// far-end blocks fills up. The first frame after the pause must not leave it 160 ms behind:
/// from then on the chain must answer exactly as one whose queue never filled.
#[test]
fn a_pause_does_not_leave_the_echo_reference_behind() {
    const PAUSED_FRAMES: usize = 25;
    const FRAMES: usize = 200;
    /// 100 ms from the mix to the microphone: device buffers and the air.
    const ECHO_FRAMES: usize = 5;
    let echo_only = VoiceProcessingConfig {
        echo_cancellation: true,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    };
    // Noise in bursts, so no block predicts a later one.
    let mut state = 0x2545_f491_u32;
    let far_end: Vec<Vec<i16>> = (0..FRAMES)
        .map(|frame| {
            let loud = frame % 15 < 9;
            (0..FRAME_SAMPLES_PER_CHANNEL)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    if loud {
                        ((state % 16_001) as i32 - 8_000) as i16
                    } else {
                        0
                    }
                })
                .collect()
        })
        .collect();
    let run = |fed_while_paused: bool| {
        let mut chain = CaptureChain::new(echo_only).unwrap();
        let mut heard = Vec::new();
        for frame in 0..FRAMES {
            let paused = frame < PAUSED_FRAMES;
            // The first frame after the pause clears the queue, its own reference included, so
            // the other chain gets none for that frame either.
            if fed_while_paused || frame > PAUSED_FRAMES {
                chain.feed_render(&far_end[frame]);
            }
            if paused {
                continue;
            }
            let microphone: Vec<i16> = far_end[frame - ECHO_FRAMES]
                .iter()
                .map(|sample| sample / 4)
                .collect();
            let out = chain.process(&microphone, frame == PAUSED_FRAMES).unwrap();
            heard.extend_from_slice(&out.pcm);
        }
        heard
    };
    assert!(
        run(true) == run(false),
        "the echo reference still lags after the pause"
    );
}

const ECHO_ONLY: VoiceProcessingConfig = VoiceProcessingConfig {
    echo_cancellation: true,
    noise_suppression: None,
    ai_noise_suppression: false,
    automatic_gain_control: false,
    high_pass_filter: false,
};

/// Noise in bursts, `frames` frames of it.
fn bursts(frames: usize) -> Vec<Vec<i16>> {
    let mut state = 0x2545_f491_u32;
    (0..frames)
        .map(|frame| {
            (0..FRAME_SAMPLES_PER_CHANNEL)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    if frame % 15 < 9 {
                        ((state % 16_001) as i32 - 8_000) as i16
                    } else {
                        0
                    }
                })
                .collect()
        })
        .collect()
}

fn energy(pcm: &[i16]) -> f64 {
    pcm.iter().map(|&s| f64::from(s) * f64::from(s)).sum()
}

/// Ticks that ran ahead of the microphone (a stall, a clock a little faster) and no sign of it in
/// the capture: the queue once stayed as far behind for the rest of the call, the echo then came
/// before its reference, and nothing could be cancelled any more.
#[test]
fn a_mix_that_ran_ahead_is_not_kept_behind() {
    const FRAMES: usize = 700;
    /// 60 ms from the mix to the microphone, less than the 160 ms the queue holds.
    const ECHO_FRAMES: usize = 3;
    let far_end = bursts(FRAMES);
    let mut chain = CaptureChain::new(ECHO_ONLY).unwrap();
    let (mut heard, mut left) = (0.0, 0.0);
    for frame in 0..FRAMES {
        chain.feed_render(&far_end[frame]);
        // Ten frames never reach the chain, and it is not told.
        if (100..110).contains(&frame) || frame < ECHO_FRAMES {
            continue;
        }
        let microphone: Vec<i16> = far_end[frame - ECHO_FRAMES]
            .iter()
            .map(|sample| sample / 4)
            .collect();
        let out = chain.process(&microphone, false).unwrap();
        if frame >= 500 {
            heard += energy(&microphone);
            left += energy(&out.pcm);
        }
    }
    assert!(left < heard / 1_000.0, "{left} of {heard} left");
}

/// What a frame brings is its reference; the mix fed meanwhile, here a wrong one, is not looked at.
#[test]
fn a_frames_own_reference_takes_its_echo_off() {
    const FRAMES: usize = 400;
    let far_end = bursts(FRAMES);
    let wrong = tone(LOUD);
    let mut chain = CaptureChain::new(ECHO_ONLY).unwrap();
    let (mut heard, mut left) = (0.0, 0.0);
    for frame in 2..FRAMES {
        chain.feed_render(&wrong);
        let reference = EchoReference::new(far_end[frame].clone(), false, 0);
        let microphone: Vec<i16> = far_end[frame - 2].iter().map(|sample| sample / 4).collect();
        let out = chain
            .process_with_reference(&microphone, Some(&reference), false)
            .unwrap();
        if frame >= 250 {
            heard += energy(&microphone);
            left += energy(&out.pcm);
        }
    }
    assert!(left < heard / 1_000.0, "{left} of {heard} left");
    let report = chain.take_echo_report().unwrap();
    assert_eq!(report.system_percent, 0);
    assert!(report.reference_percent > 50, "{report:?}");
    assert!(report.canceller.unwrap().delay_ms > 0, "{report:?}");
}

/// The whole system's sound is compared and gone: with a silent microphone the chain sends its
/// own comfort noise at the very floor, and nothing in it follows the reference.
#[test]
fn nothing_of_a_reference_ever_leaves_the_chain() {
    let mut chain = CaptureChain::new(VoiceProcessingConfig::default()).unwrap();
    let silence = vec![0_i16; FRAME_SAMPLES_PER_CHANNEL];
    let (mut played, mut sent) = (Vec::new(), Vec::new());
    for pcm in bursts(300) {
        let reference = EchoReference::new(pcm, true, 0);
        let out = chain
            .process_with_reference(&silence, Some(&reference), false)
            .unwrap();
        played.extend_from_slice(reference.pcm());
        sent.extend_from_slice(&out.pcm);
    }
    let mean = energy(&sent) / sent.len() as f64;
    assert!(mean.sqrt() < 33.0, "louder than -60 dBFS: {}", mean.sqrt());
    // Against every delay up to 60 ms: a leak would stand out at its own.
    let likeness = (0..2_880)
        .step_by(4)
        .map(|delay| {
            let common: f64 = played
                .iter()
                .zip(&sent[delay..])
                .map(|(&a, &b)| f64::from(a) * f64::from(b))
                .sum();
            common.abs() / (energy(&played) * energy(&sent)).sqrt().max(1.0)
        })
        .fold(0.0, f64::max);
    assert!(likeness < 0.03, "{likeness}");
}

/// The first reference of the whole system holds the microphone back by 20 ms, in a crossfade: no
/// gap, no step, and it stays held when a later frame falls back to this app's own sound.
#[test]
fn the_microphone_is_held_back_without_a_gap_or_a_step() {
    let mut chain = CaptureChain::new(plain()).unwrap();
    let signal: Vec<i16> = (0..20 * FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            // Half a cycle more than whole ones in 20 ms: a switch at once would step.
            let phase = std::f32::consts::TAU * 125.0 * sample as f32 / 48_000.0;
            (phase.cos() * LOUD) as i16
        })
        .collect();
    let played = vec![0_i16; FRAME_SAMPLES_PER_CHANNEL];
    let mut out = Vec::new();
    for (frame, pcm) in signal.chunks_exact(FRAME_SAMPLES_PER_CHANNEL).enumerate() {
        let reference = EchoReference::new(played.clone(), (6..12).contains(&frame), 0);
        out.extend(
            chain
                .process_with_reference(pcm, Some(&reference), false)
                .unwrap()
                .pcm,
        );
    }
    assert_eq!(
        out[FRAME_SAMPLES_PER_CHANNEL..6 * FRAME_SAMPLES_PER_CHANNEL],
        signal[FRAME_SAMPLES_PER_CHANNEL..6 * FRAME_SAMPLES_PER_CHANNEL],
        "not held before"
    );
    let held = 7 * FRAME_SAMPLES_PER_CHANNEL;
    assert_eq!(
        out[held..],
        signal[held - CAPTURE_HOLD_SAMPLES..signal.len() - CAPTURE_HOLD_SAMPLES],
        "held from then on, and through the fallback"
    );
    // The tone's own steps are 131 at most.
    let step = out[FRAME_SAMPLES_PER_CHANNEL..]
        .windows(2)
        .map(|pair| (i32::from(pair[1]) - i32::from(pair[0])).abs())
        .max();
    assert!(step.unwrap() < 200, "{step:?}");
}

/// Voiced sound in bursts, `frames` frames of it: a saw whose pitch moves from burst to burst. As
/// a voice or music does, and noise does not, it resembles itself a moment later.
fn voiced(frames: usize) -> Vec<i16> {
    let mut phase = 0.0_f32;
    (0..frames * FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let burst = sample / (12 * FRAME_SAMPLES_PER_CHANNEL);
            let pitch = 110.0 + (burst * 37 % 90) as f32;
            phase = (phase + pitch / 48_000.0).fract();
            let loud = sample % (12 * FRAME_SAMPLES_PER_CHANNEL) < 8 * FRAME_SAMPLES_PER_CHANNEL;
            if loud {
                ((phase - 0.5) * 12_000.0) as i16
            } else {
                0
            }
        })
        .collect()
}

/// A tap that delivers the system's sound 30 ms after the microphone heard it: the first hold is
/// not enough, AEC3 finds no delay, and the chain holds the microphone longer until it does.
#[test]
fn a_reference_that_comes_too_late_is_waited_for() {
    const FRAMES: usize = 1_200;
    const LATE: usize = 1_440;
    let far_end = voiced(FRAMES);
    let mut chain = CaptureChain::new(ECHO_ONLY).unwrap();
    let (mut heard, mut left) = (0.0, 0.0);
    for frame in 2..FRAMES {
        let now = frame * FRAME_SAMPLES_PER_CHANNEL;
        let late = now - LATE;
        let reference = EchoReference::new(
            far_end[late..late + FRAME_SAMPLES_PER_CHANNEL].to_vec(),
            true,
            0,
        );
        let microphone: Vec<i16> = far_end[now..now + FRAME_SAMPLES_PER_CHANNEL]
            .iter()
            .map(|sample| sample / 4)
            .collect();
        let out = chain
            .process_with_reference(&microphone, Some(&reference), false)
            .unwrap();
        if frame >= 1_000 {
            heard += energy(&microphone);
            left += energy(&out.pcm);
        }
    }
    assert!(left < heard / 1_000.0, "{left} of {heard} left");
}
