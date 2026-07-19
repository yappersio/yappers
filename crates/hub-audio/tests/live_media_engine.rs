use hub_audio::{
    AdaptationDecision, DecodedPlayout, FRAME_SAMPLES_PER_CHANNEL, LiveMediaEngine, MediaBinding,
    PlayoutSource, ReceiverReport,
};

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

#[test]
fn media_engine_encodes_reorders_plays_and_reports_without_storage() {
    let mut sender = LiveMediaEngine::new(binding(1), 24_000, 16_000, 48_000).unwrap();
    let frames = (0..4)
        .map(|index| {
            sender
                .encode_capture(
                    &pcm(index * FRAME_SAMPLES_PER_CHANNEL),
                    1_000_000 + index as u64 * 20_000,
                    false,
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut receiver = LiveMediaEngine::new(binding(1), 24_000, 16_000, 48_000).unwrap();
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
    let report = receiver.take_receiver_report(0, 20).unwrap();
    assert_eq!(report.highest_sequence, 3);
    assert_eq!(report.received_frames, 3);
    assert_eq!(report.lost_frames, 0);
    assert!(report.jitter_ms > 0);
    assert!(receiver.take_receiver_report(0, 20).is_none());
}

#[test]
fn negotiated_adaptation_never_exceeds_session_bitrate_range() {
    let mut engine = LiveMediaEngine::new(binding(2), 20_000, 16_000, 20_000).unwrap();
    for sequence in 1..=2 {
        let decision = engine
            .apply_receiver_report(ReceiverReport {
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
            })
            .unwrap();
        if sequence == 2 {
            assert!(matches!(decision, AdaptationDecision::Changed(_)));
        }
    }
    assert_eq!(engine.encoder_settings().bitrate_bps, 16_000);

    for sequence in 3..=20 {
        engine
            .apply_receiver_report(ReceiverReport {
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
            })
            .unwrap();
    }
    assert!(engine.encoder_settings().bitrate_bps <= 20_000);
}

#[test]
fn delayed_report_tick_stays_inside_wire_count_bound() {
    let mut sender = LiveMediaEngine::new(binding(3), 24_000, 16_000, 48_000).unwrap();
    let mut receiver = LiveMediaEngine::new(binding(3), 24_000, 16_000, 48_000).unwrap();
    for index in 0..30 {
        let frame = sender
            .encode_capture(
                &pcm(index * FRAME_SAMPLES_PER_CHANNEL),
                1_000_000 + index as u64 * 20_000,
                false,
            )
            .unwrap();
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

    let report = receiver.take_receiver_report(u16::MAX, u16::MAX).unwrap();
    assert_eq!(report.highest_sequence, 30);
    assert_eq!(report.received_frames + report.lost_frames, 25);
    assert_eq!(report.send_pressure_drops, 25);
    assert_eq!(report.rtt_ms, 10_000);
    engine_accepts_report(report);
}

fn engine_accepts_report(report: ReceiverReport) {
    let mut sender = LiveMediaEngine::new(binding(3), 24_000, 16_000, 48_000).unwrap();
    sender.apply_receiver_report(report).unwrap();
}
