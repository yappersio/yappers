use std::collections::VecDeque;

use hub_audio::{
    DecodedPlayout, EncoderSettings, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL, LiveEncoder,
    MediaBinding, MediaDatagram, NetEqPlayout,
};
use hub_audio_platform::{AudioPipelineError, DesktopAudioPipeline};

/// The worker's tick: it hands the device queue what it may take every 5 ms.
const WORKER_TICKS_PER_FRAME: u64 = 4;
const DEVICE_RATE_HZ: f64 = 44_100.0;
/// A 440 Hz tone at half scale moves at most 0.031 per 44.1 kHz sample.
/// Twice that still catches a dropped, repeated or zero-filled sample, which
/// steps by up to the full half-scale amplitude.
const MAX_STEP: f32 = 0.06;

#[test]
fn pipeline_resamples_capture_and_playout_in_bounded_frames() {
    let mut pipeline = DesktopAudioPipeline::new(44_100, 44_100).unwrap();
    for _ in 0..4 {
        pipeline.push_capture(&vec![0.25; 480]).unwrap();
    }
    let mut capture = pipeline.next_capture_frame().unwrap();
    while let Some(next) = pipeline.next_capture_frame() {
        capture = next;
    }
    assert_eq!(capture.len(), FRAME_SAMPLES_PER_CHANNEL);
    assert!(capture.iter().any(|sample| *sample > 0));

    // One frame is less than the 80 ms preroll; five start playback, and
    // the device is handed at most 120 ms (5_292 samples at 44.1 kHz).
    pipeline.queue_playout(&capture).unwrap();
    assert!(pipeline.drain_playback_for_device(0).unwrap().is_empty());
    for _ in 0..4 {
        pipeline.queue_playout(&capture).unwrap();
    }
    let playback = pipeline.drain_playback_for_device(0).unwrap();
    assert!(playback.len() > 3_528);
    assert!(playback.len() <= 5_292);
}

#[test]
fn pipeline_rejects_bad_playout_and_bounds_large_capture_burst() {
    let mut pipeline = DesktopAudioPipeline::new(48_000, 48_000).unwrap();
    assert_eq!(
        pipeline.queue_playout(&[0; 10]),
        Err(AudioPipelineError::PlayoutSamples(10))
    );
    pipeline.push_capture(&vec![0.5; 48_000]).unwrap();
    assert!(pipeline.report().capture_samples_dropped > 0);
    let mut frames = 0;
    while pipeline.next_capture_frame().is_some() {
        frames += 1;
    }
    assert!(frames <= 8);
}

#[test]
fn clearing_capture_discards_pre_mute_audio() {
    let mut pipeline = DesktopAudioPipeline::new(48_000, 48_000).unwrap();
    pipeline.push_capture(&vec![0.5; 960]).unwrap();
    pipeline.clear_capture();
    assert!(pipeline.next_capture_frame().is_none());
}

/// Frame `index` of a continuous 440 Hz tone at half scale, faded in over
/// the first frame of the talkspurt `talk` and out over its last, as the
/// playout engine plays one.
fn tone_frame(index: u64, talk: std::ops::Range<u64>) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let position = index as usize * FRAME_SAMPLES_PER_CHANNEL + sample;
            let phase = std::f64::consts::TAU * 440.0 * position as f64 / 48_000.0;
            let ramp = (sample + 1) as f64 / FRAME_SAMPLES_PER_CHANNEL as f64;
            let gain = if index == talk.start {
                ramp
            } else if index + 1 == talk.end {
                1.0 - ramp
            } else {
                1.0
            };
            (phase.sin() * 0.5 * gain * f64::from(i16::MAX)).round() as i16
        })
        .collect()
}

/// What the device played, a zero for each sample it ran dry as a naive
/// device would, the ticks it ran dry in, its queue at every tick, and what
/// the pipeline trimmed.
struct Playback {
    played: Vec<f32>,
    dry_ticks: Vec<u64>,
    levels: Vec<usize>,
    trimmed: u64,
}

/// An output device at `drift` times 44.1 kHz behind the pipeline, fed by
/// the worker every 5 ms, while the session hands one frame per 20 ms of
/// each talkspurt, every third one 5 ms late.
fn play(drift: f64, frames: u64, talk: &[std::ops::Range<u64>]) -> Playback {
    let mut pipeline = DesktopAudioPipeline::new(48_000, 44_100).unwrap();
    let mut device = VecDeque::new();
    let mut owed = 0.0_f64;
    let mut started = false;
    let mut result = Playback {
        played: Vec::new(),
        dry_ticks: Vec::new(),
        levels: Vec::new(),
        trimmed: 0,
    };
    for tick in 0..frames * WORKER_TICKS_PER_FRAME {
        let index = tick / WORKER_TICKS_PER_FRAME;
        // Every third frame reaches the worker one tick late.
        let due = index * WORKER_TICKS_PER_FRAME + u64::from(index.is_multiple_of(3));
        if tick == due
            && let Some(spurt) = talk.iter().find(|spurt| spurt.contains(&index))
        {
            pipeline
                .queue_playout(&tone_frame(index, spurt.clone()))
                .unwrap();
        }
        let handed = pipeline.drain_playback_for_device(device.len()).unwrap();
        device.extend(handed);
        result.levels.push(device.len());

        owed += DEVICE_RATE_HZ * drift / 200.0;
        let wanted = owed.floor();
        owed -= wanted;
        for _ in 0..wanted as usize {
            match device.pop_front() {
                Some(sample) => {
                    started = true;
                    result.played.push(sample);
                }
                None if started => {
                    result.played.push(0.0);
                    if result.dry_ticks.last() != Some(&tick) {
                        result.dry_ticks.push(tick);
                    }
                }
                None => {}
            }
        }
    }
    result.trimmed = pipeline.report().playback_samples_trimmed;
    result
}

fn worst_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

/// Clock drift of 0.2 % either way: without steering the device queue would
/// lose or gain 24 ms over the 12 s and run dry or keep growing. Steered,
/// it never runs dry once playing, stays near the 60 ms target (2_646
/// samples; within 40 % once settled), is never trimmed, and the tone plays
/// without a step.
#[test]
fn playback_steers_the_device_queue_to_its_target_at_44_1_khz_despite_clock_drift() {
    const FRAMES: u64 = 600;
    let target = 2_646.0;
    for drift in [1.002, 0.998] {
        let playback = play(drift, FRAMES, std::slice::from_ref(&(0..FRAMES)));
        assert!(
            playback.dry_ticks.is_empty(),
            "drift {drift}: the device ran dry at ticks {:?}",
            playback.dry_ticks
        );
        assert_eq!(playback.trimmed, 0, "drift {drift}");
        let settled = &playback.levels[playback.levels.len() / 2..];
        let average = settled.iter().sum::<usize>() as f64 / settled.len() as f64;
        assert!(
            (average - target).abs() < target * 0.4,
            "drift {drift}: the device queue averages {average:.0} samples"
        );
        let step = worst_step(&playback.played);
        assert!(step < MAX_STEP, "drift {drift}: playback stepped by {step}");
    }
}

/// A 300 ms pause between two talkspurts: the resampler keeps its state
/// across it, the device runs dry only during the pause, and playback
/// resumes with the preroll and without a step.
#[test]
fn playback_resumes_after_a_pause_without_a_step() {
    let playback = play(1.0, 120, &[0..50, 65..120]);
    let step = worst_step(&playback.played);
    assert!(step < MAX_STEP, "playback stepped by {step}");
    // The pause, then the four frames of preroll before the device starts again.
    let pause = 50 * WORKER_TICKS_PER_FRAME..69 * WORKER_TICKS_PER_FRAME;
    assert!(!playback.dry_ticks.is_empty());
    assert!(
        playback.dry_ticks.iter().all(|tick| pause.contains(tick)),
        "the device ran dry outside the pause: {:?}",
        playback.dry_ticks
    );
    assert_eq!(playback.trimmed, 0);
}

/// Whether `samples` step anywhere by more than three times the largest
/// step within 1 ms on either side plus 0.01 (about -40 dBFS): a hard cut or
/// an unfaded splice jumps by a large part of the amplitude, while the
/// decoded signal nearby, codec noise and concealment included, moves
/// smoothly. Returns the worst offending index, step and allowance.
fn worst_relative_step(samples: &[f32]) -> Option<(usize, f32, f32)> {
    const WINDOW: usize = 44;
    let steps = samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .collect::<Vec<_>>();
    (WINDOW..steps.len().saturating_sub(WINDOW))
        .map(|index| {
            let local = steps[index - WINDOW..index]
                .iter()
                .chain(&steps[index + 1..=index + WINDOW])
                .fold(0.0_f32, |worst, step| worst.max(*step));
            (index, steps[index], local * 3.0 + 0.01)
        })
        .filter(|(_, step, allowed)| step > allowed)
        .max_by(|left, right| (left.1 - left.2).total_cmp(&(right.1 - right.2)))
}

/// A 440 Hz tone encoded as the sender does, through a network with up to
/// 12 ms of jitter, a five-frame burst loss and a 120 ms stall, decoded by
/// the playout engine on the session's 20 ms tick, then resampled for a
/// 44.1 kHz device whose clock runs 0.05 % fast. The device never runs dry
/// once playing, and what it plays never steps.
#[test]
fn decoded_voice_through_loss_and_a_stall_stays_continuous_at_44_1_khz() {
    const FRAMES: u64 = 300;
    const BURST_LOSS: std::ops::Range<u64> = 120..125;
    const STALL: std::ops::Range<u64> = 200..207;
    let binding = MediaBinding {
        session_id: [3; 16],
        transport_epoch: 1,
    };
    let capture_us = |index: u64| 1_000_000 + index * 20_000;
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 24_000,
        fec: true,
        packet_loss_percent: 20,
    })
    .unwrap();
    let mut deliveries = Vec::new();
    for index in 0..FRAMES {
        let pcm = (0..FRAME_SAMPLES_PER_CHANNEL)
            .map(|sample| {
                let position = index as usize * FRAME_SAMPLES_PER_CHANNEL + sample;
                let phase = std::f64::consts::TAU * 440.0 * position as f64 / 48_000.0;
                (phase.sin() * 8_000.0) as i16
            })
            .collect::<Vec<_>>();
        let payload = encoder.encode(&pcm).unwrap();
        if BURST_LOSS.contains(&index) {
            continue;
        }
        let arrival_us = if STALL.contains(&index) {
            capture_us(STALL.end - 1) + 30_000
        } else {
            capture_us(index) + 30_000 + index * 2 % 13 * 1_000
        };
        let frame = MediaDatagram {
            binding,
            flags: FLAG_FEC,
            sequence: index + 1,
            capture_timestamp_us: capture_us(index),
            payload,
        };
        deliveries.push((arrival_us, frame));
    }
    deliveries.sort_by_key(|(arrival_us, frame)| (*arrival_us, frame.sequence));

    let mut engine = NetEqPlayout::voice(binding).unwrap();
    let mut pending = deliveries.into_iter().peekable();
    let mut pipeline = DesktopAudioPipeline::new(48_000, 44_100).unwrap();
    let mut device = VecDeque::new();
    let mut owed = 0.0_f64;
    let mut started = false;
    let mut played = Vec::new();
    let mut dry_ticks = Vec::new();
    for tick in 0..FRAMES * WORKER_TICKS_PER_FRAME {
        if tick % WORKER_TICKS_PER_FRAME == 0 {
            let now_us = 1_035_000 + tick / WORKER_TICKS_PER_FRAME * 20_000;
            while let Some((arrival_us, frame)) = pending.next_if(|(arrival, _)| *arrival <= now_us)
            {
                engine.push_at(&frame, arrival_us).unwrap();
            }
            if let DecodedPlayout::Frame { pcm, .. } = engine.pop().unwrap() {
                pipeline.queue_playout(pcm).unwrap();
            }
        }
        let handed = pipeline.drain_playback_for_device(device.len()).unwrap();
        device.extend(handed);

        owed += DEVICE_RATE_HZ * 1.000_5 / 200.0;
        let wanted = owed.floor();
        owed -= wanted;
        for _ in 0..wanted as usize {
            match device.pop_front() {
                Some(sample) => {
                    started = true;
                    played.push(sample);
                }
                None if started => {
                    played.push(0.0);
                    dry_ticks.push(tick);
                }
                None => {}
            }
        }
    }

    assert!(
        played.len() > 250 * 882,
        "only {} samples played",
        played.len()
    );
    assert!(
        dry_ticks.is_empty(),
        "the device ran dry at ticks {dry_ticks:?}"
    );
    assert_eq!(pipeline.report().playback_samples_trimmed, 0);
    assert_eq!(
        worst_relative_step(&played),
        None,
        "the device output steps (index, step, allowed)"
    );
}
