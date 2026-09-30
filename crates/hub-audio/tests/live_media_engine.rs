use hub_audio::{
    DecodedPlayout, FRAME_SAMPLES_PER_CHANNEL, MediaBinding, MediaDatagram, PlayoutSource,
    ReceiverReport, VoiceBitrate, VoiceLinkId, VoiceProcessingConfig, VoiceReceiver, VoiceSender,
};

const LINK: VoiceLinkId = VoiceLinkId::new(1);

fn binding(marker: u8) -> MediaBinding {
    MediaBinding {
        session_id: [marker; 16],
        transport_epoch: 7,
    }
}

fn pcm(phase: usize) -> Vec<i16> {
    (0..FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| (((sample + phase) % 300) as i16 - 150) * 40)
        .collect()
}

fn linked_sender(bitrate: VoiceBitrate) -> VoiceSender {
    // Sonora's default pipeline: whether RNNoise takes this synthetic
    // sawtooth for a voice is not what these tests are about.
    let processing = VoiceProcessingConfig {
        ai_noise_suppression: false,
        ..VoiceProcessingConfig::default()
    };
    let mut sender = VoiceSender::new(processing, bitrate).unwrap();
    sender.add_link(LINK, 7).unwrap();
    sender
}

fn encode(sender: &mut VoiceSender, index: usize, marker: u8) -> MediaDatagram {
    let frame = sender
        .encode(
            &pcm(index * FRAME_SAMPLES_PER_CHANNEL),
            1_000_000 + index as u64 * 20_000,
            false,
        )
        .unwrap()
        .expect("voice frame is sent");
    frame.datagram(frame.recipients[0], binding(marker))
}

#[test]
fn media_engine_encodes_reorders_plays_and_reports_without_storage() {
    let mut sender = linked_sender(VoiceBitrate::default());
    let frames = (0..4)
        .map(|index| encode(&mut sender, index, 1))
        .collect::<Vec<_>>();
    let mut receiver = VoiceReceiver::new(binding(1)).unwrap();
    receiver.ingest(frames[1].clone(), 1_022_000).unwrap();
    receiver.ingest(frames[0].clone(), 1_000_000).unwrap();
    receiver.ingest(frames[2].clone(), 1_046_000).unwrap();

    for expected in 1..=3 {
        let DecodedPlayout::Frame {
            sequence,
            pcm,
            source,
        } = receiver.playout().unwrap()
        else {
            panic!("expected decoded playout")
        };
        assert_eq!(sequence, expected);
        assert_eq!(source, PlayoutSource::Packet);
        assert_eq!(pcm.len(), FRAME_SAMPLES_PER_CHANNEL);
    }
    let report = receiver.take_receiver_report().unwrap();
    assert_eq!(report.highest_sequence, 3);
    assert_eq!(report.received_frames, 3);
    assert_eq!(report.lost_frames, 0);
    assert!(report.jitter_ms > 0);
    assert!(receiver.take_receiver_report().is_none());
}

#[test]
fn negotiated_adaptation_never_exceeds_session_bitrate_range() {
    let mut sender = linked_sender(VoiceBitrate {
        initial_bps: 20_000,
        min_bps: 16_000,
        max_bps: 20_000,
    });
    for sequence in 1..=2 {
        sender
            .apply_receiver_report(
                LINK,
                ReceiverReport {
                    transport_epoch: 7,
                    highest_sequence: sequence,
                    received_frames: 20,
                    lost_frames: 5,
                    late_frames: 2,
                    jitter_ms: 90,
                    queue_frames: 8,
                    send_pressure_drops: 1,
                    rtt_ms: 100,
                    interval_ms: 500,
                },
            )
            .unwrap();
    }
    assert_eq!(sender.encoder_settings().bitrate_bps, 16_000);

    for sequence in 3..=20 {
        sender
            .apply_receiver_report(
                LINK,
                ReceiverReport {
                    transport_epoch: 7,
                    highest_sequence: sequence,
                    received_frames: 25,
                    lost_frames: 0,
                    late_frames: 0,
                    jitter_ms: 0,
                    queue_frames: 3,
                    send_pressure_drops: 0,
                    rtt_ms: 50,
                    interval_ms: 500,
                },
            )
            .unwrap();
    }
    assert!(sender.encoder_settings().bitrate_bps <= 20_000);
}

#[test]
fn delayed_report_tick_stays_inside_wire_count_bound() {
    let mut sender = linked_sender(VoiceBitrate::default());
    let mut receiver = VoiceReceiver::new(binding(3)).unwrap();
    for index in 0..30 {
        let frame = encode(&mut sender, index, 3);
        receiver
            .ingest(frame, 1_001_000 + index as u64 * 20_000)
            .unwrap();
        if index >= 2 {
            assert!(matches!(
                receiver.playout().unwrap(),
                DecodedPlayout::Frame { .. }
            ));
        }
    }
    for _ in 0..2 {
        assert!(matches!(
            receiver.playout().unwrap(),
            DecodedPlayout::Frame { .. }
        ));
    }

    let report = receiver.take_receiver_report().unwrap();
    assert_eq!(report.highest_sequence, 30);
    assert_eq!(report.received_frames + report.lost_frames, 25);
    assert_eq!(report.send_pressure_drops, 0);
    assert_eq!(report.rtt_ms, 0);
    let mut sender = linked_sender(VoiceBitrate::default());
    sender.apply_receiver_report(LINK, report).unwrap();
}
