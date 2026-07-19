use hub_audio::{
    Adaptation, AdaptationDecision, AdaptationError, INITIAL_BITRATE_BPS, MAX_BITRATE_BPS,
    MIN_BITRATE_BPS, RECEIVER_REPORT_INTERVAL_MS, ReceiverReport,
};

const EPOCH: u32 = 4;

fn clean_report(sequence: u64) -> ReceiverReport {
    ReceiverReport {
        transport_epoch: EPOCH,
        highest_sequence: sequence,
        received_frames: 25,
        lost_frames: 0,
        late_frames: 0,
        jitter_ms: 10,
        queue_frames: 3,
        send_pressure_drops: 0,
        rtt_ms: 30,
        interval_ms: RECEIVER_REPORT_INTERVAL_MS,
    }
}

#[test]
fn starts_at_24k_and_reacts_to_sustained_loss() {
    let mut adaptation = Adaptation::new(EPOCH);
    assert_eq!(adaptation.settings().bitrate_bps, INITIAL_BITRATE_BPS);
    assert!(!adaptation.settings().fec);

    let mut loss = clean_report(100);
    loss.received_frames = 20;
    loss.lost_frames = 5;
    assert!(matches!(
        adaptation.update(loss).unwrap(),
        AdaptationDecision::Hold(_)
    ));

    loss.highest_sequence = 125;
    let AdaptationDecision::Changed(first) = adaptation.update(loss).unwrap() else {
        panic!("sustained loss must change settings");
    };
    assert_eq!(first.bitrate_bps, 20_000);
    assert_eq!(first.packet_loss_percent, 20);
    assert!(first.fec);

    loss.highest_sequence = 150;
    adaptation.update(loss).unwrap();
    assert_eq!(adaptation.settings().bitrate_bps, MIN_BITRATE_BPS);
}

#[test]
fn recovery_is_slow_and_never_exceeds_48k() {
    let mut adaptation = Adaptation::new(EPOCH);
    let mut pressure = clean_report(100);
    pressure.send_pressure_drops = 1;
    adaptation.update(pressure).unwrap();
    pressure.highest_sequence = 125;
    adaptation.update(pressure).unwrap();
    pressure.highest_sequence = 150;
    adaptation.update(pressure).unwrap();
    assert_eq!(adaptation.settings().bitrate_bps, MIN_BITRATE_BPS);

    let mut sequence = 175;
    for _ in 0..5 {
        assert!(matches!(
            adaptation.update(clean_report(sequence)).unwrap(),
            AdaptationDecision::Hold(_)
        ));
        sequence += 25;
    }
    let AdaptationDecision::Changed(recovered) = adaptation.update(clean_report(sequence)).unwrap()
    else {
        panic!("six clean reports must recover one step");
    };
    assert_eq!(recovered.bitrate_bps, MIN_BITRATE_BPS + 1_000);

    for _ in 0..300 {
        sequence += 25;
        adaptation.update(clean_report(sequence)).unwrap();
    }
    assert_eq!(adaptation.settings().bitrate_bps, MAX_BITRATE_BPS);
    assert_eq!(adaptation.settings().packet_loss_percent, 0);
    assert!(!adaptation.settings().fec);
}

#[test]
fn jitter_late_pressure_and_rtt_growth_lower_bitrate() {
    let cases = [
        ReceiverReport {
            late_frames: 2,
            ..clean_report(100)
        },
        ReceiverReport {
            jitter_ms: 80,
            ..clean_report(100)
        },
        ReceiverReport {
            send_pressure_drops: 1,
            ..clean_report(100)
        },
    ];
    for report in cases {
        let mut adaptation = Adaptation::new(EPOCH);
        assert!(matches!(
            adaptation.update(report).unwrap(),
            AdaptationDecision::Hold(_)
        ));
        assert!(matches!(
            adaptation
                .update(ReceiverReport {
                    highest_sequence: 125,
                    ..report
                })
                .unwrap(),
            AdaptationDecision::Changed(_)
        ));
    }

    let mut adaptation = Adaptation::new(EPOCH);
    adaptation.update(clean_report(100)).unwrap();
    let growing_rtt = ReceiverReport {
        highest_sequence: 125,
        rtt_ms: 80,
        ..clean_report(100)
    };
    assert!(matches!(
        adaptation.update(growing_rtt).unwrap(),
        AdaptationDecision::Hold(_)
    ));
    assert!(matches!(
        adaptation
            .update(ReceiverReport {
                highest_sequence: 150,
                rtt_ms: 140,
                ..growing_rtt
            })
            .unwrap(),
        AdaptationDecision::Changed(_)
    ));
}

#[test]
fn receiver_report_bounds_epoch_and_replay_are_enforced() {
    let mut adaptation = Adaptation::new(EPOCH);
    assert_eq!(
        adaptation.update(ReceiverReport {
            transport_epoch: EPOCH + 1,
            ..clean_report(100)
        }),
        Err(AdaptationError::WrongTransportEpoch)
    );
    assert_eq!(
        adaptation.update(ReceiverReport {
            interval_ms: 499,
            ..clean_report(100)
        }),
        Err(AdaptationError::InvalidInterval)
    );
    assert_eq!(
        adaptation.update(ReceiverReport {
            received_frames: 26,
            ..clean_report(100)
        }),
        Err(AdaptationError::UnboundedCounts)
    );
    assert_eq!(
        adaptation.update(ReceiverReport {
            queue_frames: 9,
            ..clean_report(100)
        }),
        Err(AdaptationError::UnboundedObservation)
    );

    adaptation.update(clean_report(100)).unwrap();
    assert_eq!(
        adaptation.update(clean_report(100)),
        Err(AdaptationError::StaleReport)
    );
}
