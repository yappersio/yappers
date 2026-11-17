use hub_audio::{
    DROPPED_LINK_RETRY_FRAMES, DecodedPlayout, FLAG_DISCONTINUOUS, FRAME_SAMPLES_PER_CHANNEL,
    INITIAL_BITRATE_BPS, JitterBuffer, MAX_MIX_SAMPLE, MIN_BITRATE_BPS, MediaBinding,
    MediaDatagram, PeerVolume, Playout, PlayoutSource, ReceiverReport, UNDERRUN_CONCEALMENT_FRAMES,
    VoiceBitrate, VoiceLinkId, VoiceMediaError, VoiceMixer, VoiceProcessingConfig,
    VoiceProcessingError, VoiceReceiver, VoiceSender, VoiceTuning,
};

const EPOCH: u32 = 7;
const START_US: u64 = 1_000_000;
const FRAME_US: u64 = 20_000;

fn binding(marker: u8) -> MediaBinding {
    MediaBinding {
        session_id: [marker; 16],
        transport_epoch: EPOCH,
    }
}

/// No processing stage, so synthetic tones reach the encoder unchanged.
fn plain_processing() -> VoiceProcessingConfig {
    VoiceProcessingConfig {
        echo_cancellation: false,
        noise_suppression: None,
        ai_noise_suppression: false,
        automatic_gain_control: false,
        high_pass_filter: false,
    }
}

fn sender_with_links(links: &[VoiceLinkId]) -> VoiceSender {
    let mut sender = VoiceSender::new(plain_processing(), VoiceBitrate::default()).unwrap();
    for link in links {
        sender.add_link(*link, EPOCH).unwrap();
    }
    sender
}

/// A tone at a multiple of 50 Hz: a whole number of cycles per 20 ms frame,
/// so it sits exactly on one bin of a frame-long DFT.
fn tone(frequency_hz: u32, amplitude: f32) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * frequency_hz as f32 * sample as f32 / 48_000.0;
            (phase.sin() * amplitude) as i16
        })
        .collect()
}

/// Amplitude of the component at `frequency_hz` in one 20 ms frame.
fn tone_amplitude(pcm: &[i16], frequency_hz: u32) -> f64 {
    let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
    for (index, sample) in pcm.iter().enumerate() {
        let phase = std::f64::consts::TAU * f64::from(frequency_hz) * index as f64 / 48_000.0;
        real += f64::from(*sample) * phase.cos();
        imaginary -= f64::from(*sample) * phase.sin();
    }
    2.0 * real.hypot(imaginary) / pcm.len() as f64
}

fn timestamp(frame: u64) -> u64 {
    START_US + frame * FRAME_US
}

fn report(highest_sequence: u64, lost_frames: u16) -> ReceiverReport {
    ReceiverReport {
        transport_epoch: EPOCH,
        highest_sequence,
        received_frames: 25 - lost_frames,
        lost_frames,
        late_frames: 0,
        jitter_ms: 5,
        queue_frames: 3,
        send_pressure_drops: 0,
        rtt_ms: 30,
        interval_ms: 500,
    }
}

fn datagram(sequence: u64, flags: u16) -> MediaDatagram {
    MediaDatagram {
        binding: binding(9),
        flags,
        sequence,
        capture_timestamp_us: timestamp(sequence),
        payload: vec![sequence as u8],
    }
}

fn pop_sequence(jitter: &mut JitterBuffer) -> Option<u64> {
    match jitter.pop() {
        Playout::Frame(frame) => Some(frame.sequence),
        Playout::Waiting => None,
        other => panic!("expected a frame or silence, got {other:?}"),
    }
}

#[test]
fn mixing_twenty_senders_stays_within_bounds_and_keeps_each_audible() {
    const SENDERS: u8 = 20;
    let frequencies = (0..u32::from(SENDERS))
        .map(|index| 400 + index * 50)
        .collect::<Vec<_>>();
    let mut senders = (0..SENDERS)
        .map(|index| sender_with_links(&[VoiceLinkId::new(u64::from(index))]))
        .collect::<Vec<_>>();
    let mut receivers = (0..SENDERS)
        .map(|index| VoiceReceiver::new(binding(index + 1)).unwrap())
        .collect::<Vec<_>>();
    let tones = frequencies
        .iter()
        .map(|frequency| tone(*frequency, 6_000.0))
        .collect::<Vec<_>>();
    let mut mixer = VoiceMixer::new();

    let mut last_mix = None;
    for frame in 0..40 {
        let mut decoded = Vec::new();
        for (index, (sender, receiver)) in senders.iter_mut().zip(&mut receivers).enumerate() {
            let encoded = sender
                .encode(&tones[index], timestamp(frame), false)
                .unwrap()
                .expect("a tone is never left to DTX");
            let datagram = encoded.datagram(encoded.recipients[0], binding(index as u8 + 1));
            receiver.ingest(datagram, timestamp(frame)).unwrap();
            if let DecodedPlayout::Frame { pcm, .. } = receiver.playout().unwrap() {
                decoded.push((VoiceLinkId::new(index as u64), pcm));
            }
        }
        let frames = decoded.iter().map(|(link, pcm)| (*link, pcm.as_slice()));
        if let Some(mix) = mixer.mix(frames, None).unwrap() {
            assert_eq!(mix.len(), FRAME_SAMPLES_PER_CHANNEL);
            assert!(
                mix.iter()
                    .all(|sample| sample.unsigned_abs() <= MAX_MIX_SAMPLE.unsigned_abs()),
                "mix of frame {frame} left the limiter bound"
            );
            last_mix = Some(mix);
        }
    }

    let mix = last_mix.expect("twenty senders produced a mix");
    for frequency in frequencies {
        let amplitude = tone_amplitude(&mix, frequency);
        assert!(
            amplitude >= 400.0,
            "sender at {frequency} Hz is inaudible in the mix: amplitude {amplitude:.0}"
        );
    }
}

#[test]
fn mixer_passes_one_quiet_sender_unchanged_and_rejects_short_frames() {
    let quiet = tone(1_000, 3_000.0);
    let link = VoiceLinkId::new(1);
    let mut mixer = VoiceMixer::new();
    assert_eq!(
        mixer.mix([(link, quiet.as_slice())], None).unwrap(),
        Some(quiet.clone())
    );
    assert_eq!(
        mixer
            .mix(std::iter::empty::<(VoiceLinkId, &[i16])>(), None)
            .unwrap(),
        None
    );
    assert_eq!(
        mixer.mix([(link, &quiet[1..])], None),
        Err(VoiceMediaError::MixFrameSize(FRAME_SAMPLES_PER_CHANNEL - 1))
    );
}

#[test]
fn dtx_silence_is_not_sent_and_is_neither_loss_nor_a_bitrate_drop() {
    let link = VoiceLinkId::new(1);
    let mut sender = sender_with_links(&[link]);
    let speech = tone(300, 8_000.0);
    let silence = vec![0_i16; FRAME_SAMPLES_PER_CHANNEL];
    let mut sent = Vec::new();
    let mut suppressed = 0_usize;
    for frame in 0..120_u64 {
        let pcm = if (20..90).contains(&frame) {
            &silence
        } else {
            &speech
        };
        match sender.encode(pcm, timestamp(frame), false).unwrap() {
            Some(encoded) => sent.push(encoded.datagram(encoded.recipients[0], binding(1))),
            None => suppressed += 1,
        }
    }
    assert!(suppressed > 0, "silence never reached DTX");
    assert_eq!(sent.len() + suppressed, 120);
    for pair in sent.windows(2) {
        let resumed = pair[1].flags & FLAG_DISCONTINUOUS != 0;
        assert_eq!(
            resumed,
            pair[1].sequence != pair[0].sequence + 1,
            "frame {} must mark exactly a DTX pause",
            pair[1].sequence
        );
    }

    let mut receiver = VoiceReceiver::new(binding(1)).unwrap();
    let mut pending = sent.into_iter().peekable();
    let mut played = 0_usize;
    let mut underruns = 0_usize;
    let mut report_sequence = 0;
    for tick in 0..130_u64 {
        while let Some(frame) = pending.next_if(|frame| frame.sequence <= tick + 1) {
            let arrival = frame.capture_timestamp_us;
            receiver.ingest(frame, arrival).unwrap();
        }
        if let DecodedPlayout::Frame { source, .. } = receiver.playout().unwrap() {
            match source {
                PlayoutSource::Packet => played += 1,
                // A pause fades out through a few concealed ticks.
                PlayoutSource::UnderrunConcealment => underruns += 1,
                other => panic!("tick {tick} played a DTX gap as {other:?}"),
            }
        }
        if tick % 25 == 24
            && let Some(report) = receiver.take_receiver_report()
        {
            assert_eq!(report.lost_frames, 0);
            assert!(report.highest_sequence > report_sequence);
            report_sequence = report.highest_sequence;
            sender.apply_receiver_report(link, report).unwrap();
        }
    }
    assert_eq!(played + suppressed, 120);
    assert!(underruns > 0, "no pause faded out through concealment");
    let settings = sender.encoder_settings();
    assert!(settings.bitrate_bps >= INITIAL_BITRATE_BPS);
    assert!(!settings.fec);
}

#[test]
fn pause_rebuffers_and_skips_gaps_the_sender_left_silent() {
    let mut jitter = JitterBuffer::new(binding(9));
    for sequence in 1..=3 {
        jitter.push(datagram(sequence, 0)).unwrap();
    }
    for expected in 1..=3 {
        assert_eq!(pop_sequence(&mut jitter), Some(expected));
    }
    // The stream stops: a few concealed ticks, as for a late network, then
    // silence.
    for _ in 0..UNDERRUN_CONCEALMENT_FRAMES {
        assert_eq!(jitter.pop(), Playout::Underrun { sequence: 4 });
    }
    for _ in 0..10 {
        assert_eq!(pop_sequence(&mut jitter), None);
    }

    // A talkspurt after a DTX pause or mute: its first frame is marked.
    jitter.push(datagram(21, FLAG_DISCONTINUOUS)).unwrap();
    assert_eq!(pop_sequence(&mut jitter), None);
    jitter.push(datagram(22, 0)).unwrap();
    assert_eq!(pop_sequence(&mut jitter), None);
    jitter.push(datagram(23, 0)).unwrap();
    for expected in 21..=23 {
        assert_eq!(pop_sequence(&mut jitter), Some(expected));
    }

    // Its marked first frame lost: a gap longer than the buffer resyncs.
    for sequence in 40..=42 {
        jitter.push(datagram(sequence, 0)).unwrap();
    }
    for expected in 40..=42 {
        assert_eq!(pop_sequence(&mut jitter), Some(expected));
    }

    // A short unmarked gap is still loss.
    jitter.push(datagram(44, 0)).unwrap();
    jitter.push(datagram(45, 0)).unwrap();
    jitter.push(datagram(46, 0)).unwrap();
    assert_eq!(jitter.pop(), Playout::Missing { sequence: 43 });
    assert_eq!(pop_sequence(&mut jitter), Some(44));
}

#[test]
fn one_encode_serves_every_link_and_pauses_advance_the_sequence() {
    let links = (0..99).map(VoiceLinkId::new).collect::<Vec<_>>();
    let mut sender = sender_with_links(&links);
    let speech = tone(500, 8_000.0);

    let first = sender
        .encode(&speech, timestamp(0), false)
        .unwrap()
        .unwrap();
    assert_eq!(first.sequence, 1);
    assert_eq!(
        first
            .recipients
            .iter()
            .map(|recipient| recipient.link)
            .collect::<Vec<_>>(),
        links
    );
    assert!(
        first
            .recipients
            .iter()
            .all(|recipient| recipient.flags & FLAG_DISCONTINUOUS == 0)
    );
    let second = sender
        .encode(&speech, timestamp(1), false)
        .unwrap()
        .unwrap();
    assert_eq!(second.sequence, 2);

    // Muted for 50 frames: nothing was encoded, the capture clock moved on.
    let resumed = sender
        .encode(&speech, timestamp(52), false)
        .unwrap()
        .unwrap();
    assert_eq!(resumed.sequence, 53);
    assert!(
        resumed
            .recipients
            .iter()
            .all(|recipient| recipient.flags & FLAG_DISCONTINUOUS != 0)
    );

    assert_eq!(
        sender.encode(&speech[1..], timestamp(53), false),
        Err(VoiceMediaError::Processing(
            VoiceProcessingError::BlockLength {
                expected: FRAME_SAMPLES_PER_CHANNEL,
                actual: FRAME_SAMPLES_PER_CHANNEL - 1,
            }
        ))
    );
}

#[test]
fn slow_link_lowers_bitrate_to_the_floor_then_is_dropped_and_retried() {
    let slow = VoiceLinkId::new(1);
    let fast = VoiceLinkId::new(2);
    let mut sender = sender_with_links(&[slow, fast]);
    let speech = tone(700, 8_000.0);
    sender
        .encode(&speech, timestamp(0), false)
        .unwrap()
        .unwrap();

    for index in 1..=3 {
        sender
            .apply_receiver_report(slow, report(index * 25, 5))
            .unwrap();
        sender
            .apply_receiver_report(fast, report(index * 25, 0))
            .unwrap();
    }
    assert_eq!(sender.encoder_settings().bitrate_bps, MIN_BITRATE_BPS);
    assert!(sender.encoder_settings().fec);
    assert!(sender.is_sending_to(slow));

    for index in 4..=6 {
        sender
            .apply_receiver_report(slow, report(index * 25, 5))
            .unwrap();
        sender
            .apply_receiver_report(fast, report(index * 25, 0))
            .unwrap();
    }
    assert!(!sender.is_sending_to(slow));
    assert!(sender.is_sending_to(fast));
    assert!(sender.encoder_settings().bitrate_bps >= INITIAL_BITRATE_BPS);
    assert!(!sender.encoder_settings().fec);

    let during = sender
        .encode(&speech, timestamp(1), false)
        .unwrap()
        .unwrap();
    assert_eq!(during.recipients.len(), 1);
    assert_eq!(during.recipients[0].link, fast);

    let retry = sender
        .encode(&speech, timestamp(1 + DROPPED_LINK_RETRY_FRAMES), false)
        .unwrap()
        .unwrap();
    let slow_copy = retry
        .recipients
        .iter()
        .find(|recipient| recipient.link == slow)
        .expect("dropped link is retried");
    assert_ne!(slow_copy.flags & FLAG_DISCONTINUOUS, 0);
    assert!(sender.is_sending_to(slow));
    assert_eq!(sender.encoder_settings().bitrate_bps, MIN_BITRATE_BPS);
}

#[test]
fn only_link_is_never_dropped_and_removing_a_slow_link_frees_the_bitrate() {
    let only = VoiceLinkId::new(1);
    let mut sender = sender_with_links(&[only]);
    for index in 1..=10 {
        sender
            .apply_receiver_report(only, report(index * 25, 5))
            .unwrap();
    }
    assert!(sender.is_sending_to(only));
    assert_eq!(sender.encoder_settings().bitrate_bps, MIN_BITRATE_BPS);

    let other = VoiceLinkId::new(2);
    sender.add_link(other, EPOCH).unwrap();
    assert_eq!(
        sender.add_link(other, EPOCH),
        Err(VoiceMediaError::DuplicateLink)
    );
    for index in 1..=6 {
        sender
            .apply_receiver_report(other, report(index * 25, 0))
            .unwrap();
    }
    sender.remove_link(only).unwrap();
    assert_eq!(sender.remove_link(only), Err(VoiceMediaError::UnknownLink));
    assert!(sender.encoder_settings().bitrate_bps > MIN_BITRATE_BPS);
    let frame = sender
        .encode(&tone(900, 8_000.0), timestamp(0), false)
        .unwrap()
        .unwrap();
    assert_eq!(frame.recipients.len(), 1);
    assert_eq!(frame.recipients[0].link, other);
}

/// Every sample the same, so a gain reads off any sample.
fn steady(level: i16) -> Vec<i16> {
    vec![level; FRAME_SAMPLES_PER_CHANNEL]
}

#[test]
fn each_sender_plays_at_the_volume_given_to_its_person() {
    let (quiet, boosted, silenced) = (
        VoiceLinkId::new(1),
        VoiceLinkId::new(2),
        VoiceLinkId::new(3),
    );
    let mut mixer = VoiceMixer::new();
    let volume = |gain_percent, muted| PeerVolume {
        gain_percent,
        muted,
    };
    mixer.set_volume(quiet, volume(50, false));
    mixer.set_volume(boosted, volume(200, false));
    mixer.set_volume(silenced, volume(100, true));
    let (a, b, c) = (steady(4_000), steady(3_000), steady(9_000));

    let mix = mixer
        .mix(
            [
                (quiet, a.as_slice()),
                (boosted, b.as_slice()),
                (silenced, c.as_slice()),
            ],
            None,
        )
        .unwrap()
        .expect("three senders contributed");
    // 4_000 * 0.5 + 3_000 * 2.0, and none of the muted one.
    assert!(mix.iter().all(|sample| *sample == 8_000), "{:?}", &mix[..4]);

    // A person nobody sets a volume for plays as sent.
    let other = VoiceLinkId::new(4);
    let d = steady(1_234);
    assert_eq!(
        mixer.mix([(other, d.as_slice())], None).unwrap(),
        Some(d.clone())
    );
}

#[test]
fn a_muted_sender_still_counts_as_a_contributor_and_plays_from_its_first_sample() {
    let link = VoiceLinkId::new(1);
    let mut mixer = VoiceMixer::new();
    // Set before its first frame: no ramp from unity, so none of it leaks.
    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 100,
            muted: true,
        },
    );
    let loud = steady(20_000);
    assert_eq!(
        mixer.mix([(link, loud.as_slice())], None).unwrap(),
        Some(vec![0; FRAME_SAMPLES_PER_CHANNEL]),
        "the mix is silence, not nothing"
    );
}

#[test]
fn a_volume_change_ramps_across_one_frame() {
    let link = VoiceLinkId::new(1);
    let frame = steady(10_000);
    let mut mixer = VoiceMixer::new();
    mixer.set_volume(link, PeerVolume::default());
    assert_eq!(
        mixer.mix([(link, frame.as_slice())], None).unwrap(),
        Some(frame.clone())
    );

    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 100,
            muted: true,
        },
    );
    let fall = mixer
        .mix([(link, frame.as_slice())], None)
        .unwrap()
        .unwrap();
    assert!(
        (9_980..10_000).contains(&fall[0]),
        "the frame starts where the last one ended, not at the new volume: {}",
        fall[0]
    );
    assert_eq!(
        fall[FRAME_SAMPLES_PER_CHANNEL - 1],
        0,
        "it ends at the new volume"
    );
    assert!(
        fall.windows(2).all(|pair| pair[1] <= pair[0]),
        "a straight fall"
    );
    let after = mixer
        .mix([(link, frame.as_slice())], None)
        .unwrap()
        .unwrap();
    assert!(after.iter().all(|sample| *sample == 0), "then it holds");

    mixer.set_volume(link, PeerVolume::default());
    let rise = mixer
        .mix([(link, frame.as_slice())], None)
        .unwrap()
        .unwrap();
    assert!(rise[0] <= 20, "a rise starts from silence: {}", rise[0]);
    assert_eq!(rise[FRAME_SAMPLES_PER_CHANNEL - 1], 10_000);
    assert!(
        rise.windows(2).all(|pair| pair[1] >= pair[0]),
        "a straight rise"
    );
}

#[test]
fn a_watched_streams_sound_mixes_at_a_volume_of_its_own() {
    let link = VoiceLinkId::new(1);
    let nobody: [(VoiceLinkId, &[i16]); 0] = [];
    let (voice, sound) = (steady(2_000), steady(3_000));
    let mut mixer = VoiceMixer::new();
    // Alone, the sound is the mix; nothing at all is no mix.
    assert_eq!(
        mixer.mix(nobody, Some(sound.as_slice())).unwrap(),
        Some(sound.clone())
    );
    assert_eq!(mixer.mix(nobody, None).unwrap(), None);

    // The person's volume and the stream's are apart: once the stream's
    // change has ramped over one frame, 2_000 * 0.5 + 3_000 * 2.0.
    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 50,
            muted: false,
        },
    );
    mixer.set_stream_volume(PeerVolume {
        gain_percent: 200,
        muted: false,
    });
    let ramp = mixer
        .mix([(link, voice.as_slice())], Some(sound.as_slice()))
        .unwrap()
        .unwrap();
    assert!(ramp.windows(2).all(|pair| pair[1] >= pair[0]), "a rise");
    let steady_mix = mixer
        .mix([(link, voice.as_slice())], Some(sound.as_slice()))
        .unwrap()
        .unwrap();
    assert!(steady_mix.iter().all(|sample| *sample == 7_000));

    // A muted stream leaves the voice alone.
    mixer.set_stream_volume(PeerVolume {
        gain_percent: 200,
        muted: true,
    });
    mixer
        .mix([(link, voice.as_slice())], Some(sound.as_slice()))
        .unwrap();
    let muted = mixer
        .mix([(link, voice.as_slice())], Some(sound.as_slice()))
        .unwrap()
        .unwrap();
    assert!(muted.iter().all(|sample| *sample == 1_000));

    assert_eq!(
        mixer.mix(nobody, Some(&sound[1..])),
        Err(VoiceMediaError::MixFrameSize(FRAME_SAMPLES_PER_CHANNEL - 1))
    );
}

#[test]
fn a_person_turned_up_still_meets_the_limiter() {
    let link = VoiceLinkId::new(1);
    let mut mixer = VoiceMixer::new();
    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 200,
            muted: false,
        },
    );
    let loud = steady(20_000);
    for frame in 0..5 {
        let mix = mixer.mix([(link, loud.as_slice())], None).unwrap().unwrap();
        assert!(
            mix.iter()
                .all(|sample| sample.unsigned_abs() <= MAX_MIX_SAMPLE.unsigned_abs()),
            "frame {frame} left the limiter bound"
        );
    }
}

#[test]
fn a_gain_beyond_the_range_plays_at_its_end_and_a_forgotten_link_plays_as_sent() {
    let link = VoiceLinkId::new(1);
    let mut mixer = VoiceMixer::new();
    let frame = steady(5_000);
    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 900,
            muted: false,
        },
    );
    let mix = mixer
        .mix([(link, frame.as_slice())], None)
        .unwrap()
        .unwrap();
    assert!(mix.iter().all(|sample| *sample == 10_000), "held to 200 %");

    mixer.set_volume(
        link,
        PeerVolume {
            gain_percent: 0,
            muted: false,
        },
    );
    mixer.forget(link);
    assert_eq!(
        mixer.mix([(link, frame.as_slice())], None).unwrap(),
        Some(frame),
        "a link that left takes its volume with it"
    );
}

#[test]
fn the_voice_gate_holds_back_frames_quieter_than_the_sensitivity() {
    let link = VoiceLinkId::new(1);
    let mut sender = sender_with_links(&[link]);
    let speech = tone(500, 8_000.0);
    let sent = |sender: &mut VoiceSender, frames: std::ops::Range<u64>| {
        frames
            .filter(|frame| {
                sender
                    .encode(&speech, timestamp(*frame), false)
                    .unwrap()
                    .is_some()
            })
            .count()
    };

    assert_eq!(sent(&mut sender, 0..20), 20, "the gate starts wide open");
    let capture = sender.last_capture();
    assert!(capture.open);
    assert!(
        capture.level > 0.6 && capture.level < 0.9,
        "a tone of 8000 reads about -15 dB: {}",
        capture.level
    );

    sender
        .set_tuning(VoiceTuning {
            ai_noise_suppression: false,
            gate_sensitivity: 95,
        })
        .unwrap();
    assert_eq!(sender.tuning().gate_sensitivity, 95);
    let held = sent(&mut sender, 20..80);
    assert!(
        held < 40,
        "held-back frames reach discontinuous transmission: {held} of 60 sent"
    );
    let capture = sender.last_capture();
    assert!(!capture.open);
    assert!(
        capture.level > 0.6,
        "the meter still reads what the gate held back"
    );

    sender
        .set_tuning(VoiceTuning {
            ai_noise_suppression: false,
            gate_sensitivity: 0,
        })
        .unwrap();
    assert!(sent(&mut sender, 80..90) > 0, "speech goes out again");
    assert!(sender.last_capture().open);
}

#[test]
fn wire_level_uses_processed_pcm_power_and_preserves_a_six_db_increase() {
    let mut sender = sender_with_links(&[VoiceLinkId::new(1)]);
    let mut levels = Vec::new();
    for (index, dbov) in [30.0_f32, 24.0].into_iter().enumerate() {
        // Whole-cycle sine RMS is peak / sqrt(2); all processing disabled.
        let peak = 32768.0 * 2.0_f32.sqrt() * 10.0_f32.powf(-dbov / 20.0);
        // The gate fades its first frame in over 5 ms; the next frame carries the level.
        sender
            .encode(&tone(1000, peak), timestamp(index as u64 * 2), false)
            .unwrap();
        let frame = sender
            .encode(&tone(1000, peak), timestamp(index as u64 * 2 + 1), false)
            .unwrap()
            .unwrap();
        assert_eq!(frame.level, dbov as u8);
        assert!((sender.last_capture().level - (1.0 - dbov / 60.0)).abs() < 0.01);
        levels.push(frame.level);
    }
    assert_eq!(levels[0] - levels[1], 6);
}
