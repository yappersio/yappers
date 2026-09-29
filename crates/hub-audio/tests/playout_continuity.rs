//! A known signal through encode, a simulated network with jitter, isolated
//! loss, a burst loss and a stall, then the live playout engine: the output
//! must never step at a frame edge, lost frames must be concealed, late
//! frames must still play, and the queued delay must come back to its
//! target.

use std::ops::Range;

use hub_audio::{
    DecodedPlayout, EncoderSettings, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL,
    INITIAL_PLAYOUT_TARGET_MS, JitterPush, LiveEncoder, LivePlayoutEngine, MAX_PLAYOUT_TARGET_MS,
    MediaBinding, MediaDatagram, PlayoutSource,
};

const SAMPLE_RATE: f64 = 48_000.0;
const FRAMES: u64 = 400;
const FRAME_US: u64 = 20_000;
const START_US: u64 = 1_000_000;
/// The network's fixed one-way delay, and the playout clock's offset from
/// the arrival grid.
const BASE_DELAY_US: u64 = 30_000;
const TICK_PHASE_US: u64 = 5_000;
/// Frame indexes the network drops one at a time, and a run it drops
/// together.
const ISOLATED_LOSSES: [u64; 4] = [37, 91, 143, 311];
const BURST_LOSS: Range<u64> = 180..185;
/// Frame indexes a stall holds back and then delivers at once, with the
/// last of them: the first is 120 ms late.
const STALL: Range<u64> = 250..257;
/// Ticks after the stall's frames arrive within which the queued delay must
/// be back at its target, 1.2 s.
const RECOVERY_TICKS: usize = 60;
/// A step at a frame edge may be at most this many times the largest step
/// within 1 ms on either side of it, plus [`STEP_FLOOR`]. A hard cut or an
/// unfaded splice jumps by a large part of the amplitude (thousands) while
/// the signal nearby moves by a few hundred per sample, so three times the
/// local slope separates the two with room for codec transitions, which
/// spread over several samples.
const STEP_RATIO: i32 = 3;
/// A step no larger than this, about -40 dBFS, is inaudible whatever the
/// signal around it does.
const STEP_FLOOR: i32 = 300;
/// Samples on each side of a frame edge whose steps set its allowance.
const STEP_WINDOW: usize = 48;

fn binding() -> MediaBinding {
    MediaBinding {
        session_id: [5; 16],
        transport_epoch: 2,
    }
}

/// A 440 Hz tone at about -12 dBFS.
fn sine(samples: usize) -> Vec<i16> {
    (0..samples)
        .map(|index| {
            let phase = std::f64::consts::TAU * 440.0 * index as f64 / SAMPLE_RATE;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

/// A voice-like signal: a fundamental gliding between 110 and 260 Hz every
/// 1.6 s with two falling harmonics, under a 4 Hz syllable envelope that
/// never reaches silence, so the encoder never leaves a frame to DTX.
fn chirp(samples: usize) -> Vec<i16> {
    let mut phase = 0.0_f64;
    (0..samples)
        .map(|index| {
            let time = index as f64 / SAMPLE_RATE;
            let glide = 0.5 - 0.5 * (std::f64::consts::TAU * time / 1.6).cos();
            let frequency = 110.0 + 150.0 * glide;
            phase += std::f64::consts::TAU * frequency / SAMPLE_RATE;
            let envelope = 0.675 + 0.325 * (std::f64::consts::TAU * 4.0 * time).sin();
            let voice = phase.sin() + 0.5 * (2.0 * phase).sin() + 0.25 * (3.0 * phase).sin();
            (voice * envelope * 4_500.0) as i16
        })
        .collect()
}

fn capture_us(index: u64) -> u64 {
    START_US + index * FRAME_US
}

fn tick_us(tick: u64) -> u64 {
    START_US + BASE_DELAY_US + TICK_PHASE_US + tick * FRAME_US
}

/// The frames the network delivers, in arrival order, with their arrival
/// times: up to 12 ms of jitter, the losses, and the stall.
fn network(signal: &[i16]) -> Vec<(u64, MediaDatagram)> {
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 24_000,
        fec: true,
        packet_loss_percent: 20,
    })
    .unwrap();
    let mut deliveries = Vec::new();
    for (index, pcm) in (0..FRAMES).zip(signal.chunks_exact(FRAME_SAMPLES_PER_CHANNEL)) {
        let payload = encoder.encode(pcm).unwrap();
        assert!(payload.len() > 2, "frame {index} was left to DTX");
        if ISOLATED_LOSSES.contains(&index) || BURST_LOSS.contains(&index) {
            continue;
        }
        let arrival_us = if STALL.contains(&index) {
            capture_us(STALL.end - 1) + BASE_DELAY_US
        } else {
            capture_us(index) + BASE_DELAY_US + index * 7_919 % 13 * 1_000
        };
        let frame = MediaDatagram {
            binding: binding(),
            flags: FLAG_FEC,
            sequence: index + 1,
            capture_timestamp_us: capture_us(index),
            payload,
        };
        deliveries.push((arrival_us, frame));
    }
    deliveries.sort_by_key(|(arrival_us, frame)| (*arrival_us, frame.sequence));
    deliveries
}

struct Tick {
    queued: usize,
    target_ms: u16,
    played: Option<(u64, PlayoutSource)>,
}

struct Run {
    output: Vec<i16>,
    ticks: Vec<Tick>,
    stall_pushes: Vec<JitterPush>,
    stall_arrival_tick: usize,
}

/// Plays the signal through the network, one 20 ms tick at a time; a
/// silent tick is 20 ms of zeros, as a device plays it.
fn play(signal: &[i16]) -> Run {
    let mut engine = LivePlayoutEngine::new(binding()).unwrap();
    let mut pending = network(signal).into_iter().peekable();
    let mut run = Run {
        output: Vec::new(),
        ticks: Vec::new(),
        stall_pushes: Vec::new(),
        stall_arrival_tick: 0,
    };
    for tick in 0..FRAMES + 20 {
        let now_us = tick_us(tick);
        while let Some((arrival_us, frame)) = pending.next_if(|(arrival, _)| *arrival <= now_us) {
            let stalled = STALL.contains(&(frame.sequence - 1));
            let push = engine.push_at(frame, arrival_us).unwrap();
            if stalled {
                run.stall_pushes.push(push);
                run.stall_arrival_tick = tick as usize;
            }
        }
        let queued = engine.queued_frames();
        let played = match engine.pop().unwrap() {
            DecodedPlayout::Waiting => {
                run.output
                    .extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL));
                None
            }
            DecodedPlayout::Frame {
                sequence,
                pcm,
                source,
            } => {
                assert_eq!(pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
                run.output.extend(pcm);
                Some((sequence, source))
            }
        };
        run.ticks.push(Tick {
            queued,
            target_ms: engine.playout_target_ms(),
            played,
        });
    }
    run
}

/// The worst frame edge: its tick, its step and the step allowed there.
fn worst_edge(output: &[i16]) -> Option<(usize, i32, i32)> {
    let step = |index: usize| (i32::from(output[index]) - i32::from(output[index - 1])).abs();
    (1..output.len() / FRAME_SAMPLES_PER_CHANNEL)
        .map(|tick| {
            let edge = tick * FRAME_SAMPLES_PER_CHANNEL;
            let window = (edge - STEP_WINDOW..edge)
                .chain(edge + 1..(edge + STEP_WINDOW + 1).min(output.len()))
                .map(step)
                .max()
                .unwrap_or(0);
            (tick, step(edge), window * STEP_RATIO + STEP_FLOOR)
        })
        .filter(|(_, step, allowed)| step > allowed)
        .max_by_key(|(_, step, allowed)| step - allowed)
}

fn check(name: &str, signal: &[i16]) {
    let run = play(signal);

    assert_eq!(
        worst_edge(&run.output),
        None,
        "{name}: a frame edge steps (tick, step, allowed)"
    );

    let played = |sequence: u64| {
        run.ticks
            .iter()
            .filter_map(|tick| tick.played)
            .filter(move |(played, _)| *played == sequence)
            .map(|(_, source)| source)
    };
    for index in ISOLATED_LOSSES.into_iter().chain(BURST_LOSS) {
        let concealed = played(index + 1).any(|source| {
            matches!(
                source,
                PlayoutSource::PacketLossConcealment | PlayoutSource::ForwardErrorCorrection
            )
        });
        assert!(concealed, "{name}: lost frame {index} was not concealed");
    }
    let count = |wanted: PlayoutSource| {
        run.ticks
            .iter()
            .filter(|tick| tick.played.is_some_and(|(_, source)| source == wanted))
            .count()
    };
    assert!(count(PlayoutSource::PacketLossConcealment) >= 4, "{name}");
    assert!(count(PlayoutSource::ForwardErrorCorrection) >= 1, "{name}");
    assert!(count(PlayoutSource::UnderrunConcealment) >= 1, "{name}");
    assert!(
        count(PlayoutSource::Merged) >= 1,
        "{name}: the delay never shrank"
    );

    assert_eq!(run.stall_pushes.len(), STALL.count());
    assert!(
        run.stall_pushes
            .iter()
            .all(|push| *push == JitterPush::Queued),
        "{name}: the stall's frames were not all queued: {:?}",
        run.stall_pushes
    );
    // An underrun tick reports the frame it waits for, so the stall's first
    // frame appears as concealment first, then as itself.
    let awaited = played(STALL.start + 1).collect::<Vec<_>>();
    assert!(
        awaited.contains(&PlayoutSource::UnderrunConcealment)
            && awaited.contains(&PlayoutSource::Packet),
        "{name}: the stall's first frame played as {awaited:?}"
    );
    for index in STALL {
        let lost = played(index + 1).any(|source| {
            matches!(
                source,
                PlayoutSource::PacketLossConcealment | PlayoutSource::ForwardErrorCorrection
            )
        });
        assert!(!lost, "{name}: late frame {index} was concealed as lost");
    }

    let first_played = run
        .ticks
        .iter()
        .position(|tick| tick.played.is_some())
        .unwrap();
    let last_frame_tick = run
        .ticks
        .iter()
        .rposition(|tick| {
            tick.played
                .is_some_and(|(_, source)| source != PlayoutSource::UnderrunConcealment)
        })
        .unwrap();
    assert!(
        run.ticks[first_played..=last_frame_tick]
            .iter()
            .all(|tick| tick.played.is_some()),
        "{name}: playout fell silent while the sender spoke"
    );

    let recovered = run.stall_arrival_tick + RECOVERY_TICKS;
    for (offset, tick) in run.ticks[recovered..last_frame_tick - 2].iter().enumerate() {
        let target_frames = usize::from(tick.target_ms / 20);
        assert!(
            tick.queued <= target_frames + 1,
            "{name}: tick {} queues {} frames over a {} ms target",
            recovered + offset,
            tick.queued,
            tick.target_ms
        );
    }
    let final_target = run.ticks[last_frame_tick].target_ms;
    assert!(
        final_target > INITIAL_PLAYOUT_TARGET_MS && final_target <= MAX_PLAYOUT_TARGET_MS,
        "{name}: the stall left the target at {final_target} ms"
    );
}

#[test]
fn sine_plays_through_jitter_loss_and_a_stall_without_a_step() {
    check("sine", &sine(FRAMES as usize * FRAME_SAMPLES_PER_CHANNEL));
}

#[test]
fn voice_like_chirp_plays_through_jitter_loss_and_a_stall_without_a_step() {
    check("chirp", &chirp(FRAMES as usize * FRAME_SAMPLES_PER_CHANNEL));
}
