//! One sender's NetEq playout at its edges: in-band FEC recovery, classical concealment,
//! malformed packets, duplicates, late frames and the receive counts for reports.

use hub_audio::{
    DecodedPlayout, EncoderSettings, FLAG_DISCONTINUOUS, FLAG_FEC, FRAME_SAMPLES_PER_CHANNEL,
    LiveEncoder, MediaBinding, MediaDatagram, NetEqPlayout, NetEqPlayoutError, PlayoutProfile,
    PlayoutPush, PlayoutSource,
};

const FRAME_US: u64 = 20_000;

fn binding() -> MediaBinding {
    MediaBinding {
        session_id: [7; 16],
        transport_epoch: 3,
    }
}

fn pcm_frame(phase: usize) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let t = (sample + phase) as f32 / 48_000.0;
            ((t * 220.0 * std::f32::consts::TAU).sin() * 6_000.0) as i16
        })
        .collect()
}

fn encoded_frames(count: u64, fec: bool) -> Vec<MediaDatagram> {
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 32_000,
        fec,
        packet_loss_percent: if fec { 20 } else { 0 },
    })
    .unwrap();
    (1..=count)
        .map(|sequence| MediaDatagram {
            binding: binding(),
            flags: if fec { FLAG_FEC } else { 0 },
            sequence,
            capture_timestamp_us: 1_000_000 + sequence * FRAME_US,
            payload: encoder
                .encode(&pcm_frame(sequence as usize * FRAME_SAMPLES_PER_CHANNEL))
                .unwrap(),
        })
        .collect()
}

/// Plays `frames` on time, one per tick, without the ones in `lost`; returns each tick's source.
fn play(frames: &[MediaDatagram], lost: &[u64]) -> (NetEqPlayout, Vec<Option<PlayoutSource>>) {
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    let mut sources = Vec::new();
    for frame in frames {
        if !lost.contains(&frame.sequence) {
            playout
                .push_at(frame, frame.capture_timestamp_us + 30_000)
                .unwrap();
        }
        sources.push(match playout.pop().unwrap() {
            DecodedPlayout::Waiting => None,
            DecodedPlayout::Frame { pcm, source } => {
                assert_eq!(pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
                Some(source)
            }
        });
    }
    (playout, sources)
}

#[test]
fn a_lost_frame_is_recovered_from_the_next_packets_fec() {
    let frames = encoded_frames(60, true);
    let (playout, _) = play(&frames, &[30]);
    assert!(
        playout.stats().fec_packets_received > 0,
        "NetEq never took the next packet's in-band FEC"
    );
}

#[test]
fn a_lost_frame_without_fec_is_concealed_and_playout_goes_on() {
    let frames = encoded_frames(60, false);
    let (playout, sources) = play(&frames, &[30, 31]);
    assert!(
        sources[30..40]
            .iter()
            .any(|source| matches!(source, Some(PlayoutSource::Concealed))),
        "the lost frames were not concealed: {:?}",
        &sources[30..40]
    );
    assert!(sources[45..].iter().all(Option::is_some), "playout stopped");
    let stats = playout.stats();
    assert!(stats.concealed_samples > 0);
    assert_eq!(stats.late_packets, 0);
}

#[test]
fn a_malformed_packet_is_concealed_without_stopping_playout() {
    let mut frames = encoded_frames(40, false);
    frames[20].payload = vec![0xff];
    let (playout, sources) = play(&frames, &[]);
    assert!(sources[25..].iter().all(Option::is_some), "playout stopped");
    let decoded = sources[25..]
        .iter()
        .filter(|source| **source == Some(PlayoutSource::Packet))
        .count();
    assert!(
        decoded >= 10,
        "decoding never resumed: {:?}",
        &sources[20..]
    );
    assert!(playout.stats().failed_blocks <= 2);
}
#[test]
fn duplicates_and_late_frames_are_told_apart_and_never_counted_twice() {
    let frames = encoded_frames(40, false);
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    for frame in &frames[..20] {
        if frame.sequence == 10 {
            continue;
        }
        assert_eq!(
            playout.push_at(frame, frame.capture_timestamp_us + 30_000),
            Ok(PlayoutPush::Queued)
        );
        playout.pop().unwrap();
    }
    assert_eq!(
        playout.push_at(&frames[18], 2_000_000),
        Ok(PlayoutPush::Duplicate)
    );
    // Frame 10's time played long ago: NetEq drops it as too old.
    assert_eq!(
        playout.push_at(&frames[9], 2_000_000),
        Ok(PlayoutPush::Queued)
    );
    playout.pop().unwrap();
    let interval = playout.take_receive_interval();
    assert_eq!(interval.received, 20);
    assert_eq!(interval.lost, 0);
    assert_eq!(interval.late, 1);
    assert_eq!(playout.stats().late_packets, 1);
    assert_eq!(interval.highest_sequence, 20);
}

#[test]
fn a_frame_of_another_binding_is_refused() {
    let mut frame = encoded_frames(1, false).remove(0);
    frame.binding.transport_epoch = 4;
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    assert_eq!(
        playout.push_at(&frame, 1_000),
        Err(NetEqPlayoutError::WrongBinding)
    );
}

#[test]
fn a_discontinuity_restarts_the_interarrival_jitter_estimate() {
    let frames = encoded_frames(40, false);
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    for frame in &frames[..20] {
        // 0 or 15 ms late, alternating: a steady jitter.
        let wobble = if frame.sequence % 2 == 0 { 15_000 } else { 0 };
        playout
            .push_at(frame, frame.capture_timestamp_us + wobble)
            .unwrap();
    }
    let jittered = playout.interarrival_jitter_us();
    assert!(jittered > 5_000, "jitter {jittered} us");
    // The sender's clock restarted: a frame marked as resuming arrives a second "late".
    let mut resumed = frames[20].clone();
    resumed.flags |= FLAG_DISCONTINUOUS;
    playout
        .push_at(&resumed, resumed.capture_timestamp_us + 1_000_000)
        .unwrap();
    assert!(
        playout.interarrival_jitter_us() <= jittered,
        "the restart was taken for jitter"
    );
}

#[test]
fn a_streams_playout_absorbs_a_300_ms_stall_and_its_burst_without_losing_a_frame() {
    let frames = encoded_frames(150, false);
    // A mono packet decodes as stereo; the stall is what is under test.
    let mut playout = NetEqPlayout::stereo_stream(binding()).unwrap();
    let mut concealed_after_warmup = 0;
    for (tick, frame) in frames.iter().enumerate() {
        // Frames 60..75 are held back 300 ms, then arrive all at once with frame 75.
        if !(60..75).contains(&tick) {
            playout.push_at(frame, frame.capture_timestamp_us).unwrap();
        }
        if tick == 75 {
            for held in &frames[60..75] {
                assert_eq!(
                    playout.push_at(held, frames[75].capture_timestamp_us),
                    Ok(PlayoutPush::Queued),
                    "a held frame was dropped"
                );
            }
        }
        if let DecodedPlayout::Frame {
            source: PlayoutSource::Concealed,
            ..
        } = playout.pop().unwrap()
            && tick > 80
        {
            concealed_after_warmup += 1;
        }
    }
    assert_eq!(playout.stats().late_packets, 0);
    assert!(
        concealed_after_warmup <= 2,
        "{concealed_after_warmup} ticks concealed after the burst"
    );
}

/// A talk spurt of `speech` frames from sequence 1, the one DTX packet that opens a pause of
/// `pause` frames, as a sender's discontinuous transmission leaves it, and `speech` frames
/// after the pause, the first of them marked.
fn spurt_pause_spurt(speech: u64, pause: u64) -> Vec<MediaDatagram> {
    let mut encoder = LiveEncoder::new(EncoderSettings {
        bitrate_bps: 32_000,
        fec: false,
        packet_loss_percent: 0,
    })
    .unwrap();
    let silence = vec![0_i16; FRAME_SAMPLES_PER_CHANNEL];
    let mut frames = Vec::new();
    let mut frame = |sequence: u64, pcm: &[i16], flags: u16| MediaDatagram {
        binding: binding(),
        flags,
        sequence,
        capture_timestamp_us: 1_000_000 + sequence * FRAME_US,
        payload: encoder.encode(pcm).unwrap(),
    };
    for sequence in 1..=speech {
        frames.push(frame(
            sequence,
            &pcm_frame(sequence as usize * FRAME_SAMPLES_PER_CHANNEL),
            0,
        ));
    }
    // Opus needs a few silent frames before it leaves one to DTX; the first DTX packet goes.
    let mut sequence = speech;
    loop {
        sequence += 1;
        let silent = frame(sequence, &silence, 0);
        let dtx = silent.payload.len() <= 2;
        frames.push(silent);
        if dtx {
            break;
        }
    }
    let resume = sequence + pause + 1;
    for sequence in resume..resume + speech {
        let flags = if sequence == resume {
            FLAG_DISCONTINUOUS
        } else {
            0
        };
        frames.push(frame(
            sequence,
            &pcm_frame(sequence as usize * FRAME_SAMPLES_PER_CHANNEL),
            flags,
        ));
    }
    frames
}

/// Plays `frames` on time on `playout`, one tick per sequence step; each tick's pcm and source.
fn play_on_time(
    playout: &mut NetEqPlayout,
    frames: &[MediaDatagram],
) -> Vec<Option<(Vec<i16>, PlayoutSource)>> {
    let last = frames.last().unwrap().sequence;
    let mut pending = frames.iter().peekable();
    let mut ticks = Vec::new();
    for tick in 1..=last + 10 {
        while let Some(frame) = pending.next_if(|frame| frame.sequence <= tick) {
            playout
                .push_at(frame, frame.capture_timestamp_us + 30_000)
                .unwrap();
        }
        ticks.push(match playout.pop().unwrap() {
            DecodedPlayout::Waiting => None,
            DecodedPlayout::Frame { pcm, source } => Some((pcm.to_vec(), source)),
        });
    }
    ticks
}

/// Review N1: comfort noise plays as the sender's NetEq made it; only voiced ticks are
/// levelled by the receive AGC.
#[test]
fn comfort_noise_is_never_levelled() {
    let frames = spurt_pause_spurt(50, 60);
    let mut levelled = NetEqPlayout::voice(binding()).unwrap();
    let mut plain = NetEqPlayout::new(
        binding(),
        PlayoutProfile {
            level: false,
            ..PlayoutProfile::VOICE
        },
    )
    .unwrap();
    let levelled = play_on_time(&mut levelled, &frames);
    let plain = play_on_time(&mut plain, &frames);
    let mut comfort = 0;
    for (levelled, plain) in levelled.iter().zip(&plain) {
        if let (Some((levelled, PlayoutSource::ComfortNoise)), Some((plain, _))) = (levelled, plain)
        {
            comfort += 1;
            assert_eq!(levelled, plain, "a comfort-noise tick was levelled");
        }
    }
    assert!(comfort >= 10, "only {comfort} comfort-noise ticks played");
}

/// Review N6: a DTX pause longer than half the 16-bit sequence range (about 11 minutes) still
/// resumes into decoded speech: the RTP sequence number counts frames sent, not the pause.
#[test]
fn speech_after_a_pause_of_forty_thousand_frames_plays() {
    let frames = spurt_pause_spurt(50, 40_000);
    let mut playout = NetEqPlayout::voice(binding()).unwrap();
    let ticks = play_on_time(&mut playout, &frames);
    let resumed = ticks.len() - 60;
    let decoded = ticks[resumed..]
        .iter()
        .filter(|tick| {
            matches!(
                tick,
                Some((
                    _,
                    PlayoutSource::Packet | PlayoutSource::Accelerated | PlayoutSource::Decelerated
                ))
            )
        })
        .count();
    assert!(
        decoded >= 30,
        "only {decoded} of the last 60 ticks decoded the resumed speech"
    );
}
