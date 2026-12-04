//! A known signal through encode, a simulated network with jitter, isolated
//! loss, a burst loss and a stall, then NetEq: the output must never step at
//! a frame edge, lost frames must be concealed or recovered from FEC, the
//! stall's frames must still play, the buffered delay must come back to
//! NetEq's target, and a heavy-tailed network stays inside a concealment
//! budget.

use std::ops::Range;

use hub_audio::{
    DecodedPlayout, EncoderSettings, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL, LiveEncoder,
    MediaBinding, MediaDatagram, NetEqPlayout, PlayoutPush, PlayoutSource, PlayoutStats,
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
/// Ticks after the stall's frames arrive within which the buffered delay must
/// be back near NetEq's target, 2 s.
const RECOVERY_TICKS: usize = 100;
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
    buffered_ms: usize,
    target_ms: u16,
    played: Option<PlayoutSource>,
}

struct Run {
    output: Vec<i16>,
    ticks: Vec<Tick>,
    stall_pushes: Vec<PlayoutPush>,
    stall_arrival_tick: usize,
    stats: PlayoutStats,
}

/// Plays the signal through the network, one 20 ms tick at a time; a
/// silent tick is 20 ms of zeros, as a device plays it.
fn play(signal: &[i16]) -> Run {
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    let mut pending = network(signal).into_iter().peekable();
    let mut run = Run {
        output: Vec::new(),
        ticks: Vec::new(),
        stall_pushes: Vec::new(),
        stall_arrival_tick: 0,
        stats: PlayoutStats::default(),
    };
    for tick in 0..FRAMES + 20 {
        let now_us = tick_us(tick);
        while let Some((arrival_us, frame)) = pending.next_if(|(arrival, _)| *arrival <= now_us) {
            let stalled = STALL.contains(&(frame.sequence - 1));
            let push = playout.push_at(&frame, arrival_us).unwrap();
            if stalled {
                run.stall_pushes.push(push);
                run.stall_arrival_tick = tick as usize;
            }
        }
        let played = match playout.pop().unwrap() {
            DecodedPlayout::Waiting => {
                run.output
                    .extend(std::iter::repeat_n(0, FRAME_SAMPLES_PER_CHANNEL));
                None
            }
            DecodedPlayout::Frame { pcm, source } => {
                assert_eq!(pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
                run.output.extend_from_slice(pcm);
                Some(source)
            }
        };
        run.ticks.push(Tick {
            buffered_ms: playout.queued_frames() * 20,
            target_ms: playout.target_delay_ms(),
            played,
        });
    }
    run.stats = playout.stats();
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

    let count = |wanted: PlayoutSource| {
        run.ticks
            .iter()
            .filter(|tick| tick.played == Some(wanted))
            .count()
    };
    // Nine frames are lost: FEC recovers the isolated ones, NetEq conceals the burst.
    assert!(
        run.stats.fec_packets_received >= 1,
        "{name}: no FEC recovery"
    );
    assert!(
        count(PlayoutSource::Concealed) >= 2,
        "{name}: the burst loss was not concealed"
    );
    // 16 frames go missing or stall; a 20 ms tick counts as concealed when either of its
    // two 10 ms blocks is, and NetEq ramps in and out of each concealment.
    assert!(
        count(PlayoutSource::Concealed) <= 40,
        "{name}: {} ticks concealed",
        count(PlayoutSource::Concealed)
    );

    assert_eq!(run.stall_pushes.len(), STALL.count());
    assert!(
        run.stall_pushes
            .iter()
            .all(|push| *push == PlayoutPush::Queued),
        "{name}: the stall's frames were not all queued: {:?}",
        run.stall_pushes
    );
    assert_eq!(run.stats.late_packets, 0, "{name}: a frame came too late");

    let first_played = run
        .ticks
        .iter()
        .position(|tick| tick.played.is_some())
        .unwrap();
    let last_played = run
        .ticks
        .iter()
        .rposition(|tick| {
            tick.played
                .is_some_and(|source| source != PlayoutSource::Concealed)
        })
        .unwrap();
    assert!(
        run.ticks[first_played..=last_played]
            .iter()
            .all(|tick| tick.played.is_some()),
        "{name}: playout fell silent while the sender spoke"
    );

    // NetEq raises its target for the stall, then plays the backlog off: the buffered delay
    // comes back near its target.
    let recovered = run.stall_arrival_tick + RECOVERY_TICKS;
    for (offset, tick) in run.ticks[recovered..last_played - 2].iter().enumerate() {
        assert!(
            tick.buffered_ms <= usize::from(tick.target_ms) + 60,
            "{name}: tick {} buffers {} ms over a {} ms target",
            recovered + offset,
            tick.buffered_ms,
            tick.target_ms
        );
    }
}

/// A heavy-tailed network: one frame in ten held back a further 100-150 ms,
/// the pattern that left the old buffer underrunning and merging every few
/// seconds. NetEq adapts its target to the tail and keeps concealment rare.
#[test]
fn a_heavy_tailed_network_stays_inside_the_concealment_budget() {
    const TICKS: u64 = 1_500;
    let signal = chirp(TICKS as usize * FRAME_SAMPLES_PER_CHANNEL);
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 40_000,
        fec: false,
        packet_loss_percent: 0,
    })
    .unwrap();
    let mut deliveries = Vec::new();
    for (index, pcm) in (0..TICKS).zip(signal.chunks_exact(FRAME_SAMPLES_PER_CHANNEL)) {
        // A fixed pseudo-random draw per frame: 10 % of frames get 100-150 ms more.
        let draw = index.wrapping_mul(2_654_435_761) % 1_000;
        let tail_us = if draw < 100 { 100_000 + draw * 500 } else { 0 };
        let jitter_us = index * 7_919 % 11 * 1_000;
        let frame = MediaDatagram {
            binding: binding(),
            flags: 0,
            sequence: index + 1,
            capture_timestamp_us: capture_us(index),
            payload: encoder.encode(pcm).unwrap(),
        };
        deliveries.push((
            capture_us(index) + BASE_DELAY_US + jitter_us + tail_us,
            frame,
        ));
    }
    deliveries.sort_by_key(|(arrival_us, frame)| (*arrival_us, frame.sequence));
    let mut pending = deliveries.into_iter().peekable();
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    let mut concealed = 0;
    for tick in 0..TICKS + 20 {
        let now_us = tick_us(tick);
        while let Some((arrival_us, frame)) = pending.next_if(|(arrival, _)| *arrival <= now_us) {
            playout.push_at(&frame, arrival_us).unwrap();
        }
        if let DecodedPlayout::Frame {
            source: PlayoutSource::Concealed | PlayoutSource::Merge,
            ..
        } = playout.pop().unwrap()
            && tick > 250
        {
            concealed += 1;
        }
    }
    // After NetEq has learnt the tail (5 s), under 1 % of ticks are concealed.
    assert!(
        concealed * 100 < TICKS - 250,
        "{concealed} of {} ticks concealed",
        TICKS - 250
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
