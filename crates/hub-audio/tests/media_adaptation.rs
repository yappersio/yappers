use hub_audio::{
    Adaptation, AdaptationDecision, AdaptationError, DIRECT_INITIAL_BITRATE_BPS,
    DIRECT_MAX_BITRATE_BPS, DIRECT_MIN_BITRATE_BPS, INITIAL_BITRATE_BPS, MIN_BITRATE_BPS,
    RECEIVER_REPORT_INTERVAL_MS, ReceiverReport, SPACE_MAX_BITRATE_BPS,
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
fn starts_at_32k_and_steps_down_on_sustained_loss_with_fec_on() {
    let mut adaptation = Adaptation::new(EPOCH);
    assert_eq!(adaptation.settings().bitrate_bps, INITIAL_BITRATE_BPS);
    assert!(!adaptation.settings().fec);

    let mut loss = clean_report(100);
    loss.received_frames = 20;
    loss.lost_frames = 5;
    let AdaptationDecision::Changed(first) = adaptation.update(loss).unwrap() else {
        panic!("loss turns FEC on at once");
    };
    assert_eq!(
        first.bitrate_bps, INITIAL_BITRATE_BPS,
        "one report never lowers it"
    );
    assert!(first.fec);
    assert_eq!(first.packet_loss_percent, 20);

    loss.highest_sequence = 125;
    adaptation.update(loss).unwrap();
    assert_eq!(
        adaptation.settings().bitrate_bps,
        INITIAL_BITRATE_BPS - 4_000
    );
    for sequence in [150, 175, 200, 225] {
        loss.highest_sequence = sequence;
        adaptation.update(loss).unwrap();
    }
    assert_eq!(adaptation.settings().bitrate_bps, MIN_BITRATE_BPS);
}

#[test]
fn light_loss_turns_fec_on_without_lowering_the_bitrate_and_fec_ends_with_the_loss() {
    let mut adaptation = Adaptation::new(EPOCH);
    let mut sequence = 100;
    for _ in 0..10 {
        let light = ReceiverReport {
            received_frames: 24,
            lost_frames: 1,
            ..clean_report(sequence)
        };
        adaptation.update(light).unwrap();
        sequence += 25;
    }
    let settings = adaptation.settings();
    assert_eq!(
        settings.bitrate_bps, SPACE_MAX_BITRATE_BPS,
        "4 % loss never lowers it"
    );
    assert!(settings.fec);
    assert_eq!(settings.packet_loss_percent, 4);

    for _ in 0..10 {
        adaptation.update(clean_report(sequence)).unwrap();
        sequence += 25;
    }
    assert!(!adaptation.settings().fec, "FEC outlived the loss");
    assert_eq!(adaptation.settings().packet_loss_percent, 0);
}

#[test]
fn recovery_takes_a_step_a_second_and_never_exceeds_the_ceiling() {
    let mut adaptation = Adaptation::new(EPOCH);
    let mut pressure = clean_report(100);
    pressure.send_pressure_drops = 1;
    for sequence in [100, 125, 150, 175, 200, 225] {
        pressure.highest_sequence = sequence;
        adaptation.update(pressure).unwrap();
    }
    assert_eq!(adaptation.settings().bitrate_bps, MIN_BITRATE_BPS);
    assert!(!adaptation.settings().fec, "send pressure alone is no loss");

    let mut sequence = 250;
    assert!(matches!(
        adaptation.update(clean_report(sequence)).unwrap(),
        AdaptationDecision::Hold(_)
    ));
    sequence += 25;
    let AdaptationDecision::Changed(recovered) = adaptation.update(clean_report(sequence)).unwrap()
    else {
        panic!("two clean reports must recover one step");
    };
    assert_eq!(recovered.bitrate_bps, MIN_BITRATE_BPS + 4_000);

    for _ in 0..40 {
        sequence += 25;
        adaptation.update(clean_report(sequence)).unwrap();
    }
    assert_eq!(adaptation.settings().bitrate_bps, SPACE_MAX_BITRATE_BPS);
}

#[test]
fn jitter_late_frames_and_a_growing_round_trip_never_lower_the_bitrate() {
    let mut adaptation = Adaptation::new(EPOCH);
    let mut sequence = 100;
    for rtt_ms in [30, 120, 250, 400, 600, 900] {
        let report = ReceiverReport {
            late_frames: 5,
            jitter_ms: 150,
            rtt_ms,
            ..clean_report(sequence)
        };
        adaptation.update(report).unwrap();
        sequence += 25;
    }
    let settings = adaptation.settings();
    assert!(settings.bitrate_bps >= INITIAL_BITRATE_BPS);
    assert!(!settings.fec, "FEC came on without loss");
    assert_eq!(settings.packet_loss_percent, 0);
}

#[test]
fn a_direct_call_holds_48_kbps_through_2_percent_loss_and_80_ms_jitter() {
    let mut adaptation = Adaptation::negotiated(
        EPOCH,
        DIRECT_INITIAL_BITRATE_BPS,
        DIRECT_MIN_BITRATE_BPS,
        DIRECT_MAX_BITRATE_BPS,
    )
    .unwrap();
    let mut sequence = 100;
    for index in 0..120 {
        // One frame lost every other report (2 %), 80 ms of jitter, a 250 ms round trip.
        let report = ReceiverReport {
            received_frames: 25 - (index % 2),
            lost_frames: index % 2,
            late_frames: 1,
            jitter_ms: 80,
            rtt_ms: 250,
            ..clean_report(sequence)
        };
        adaptation.update(report).unwrap();
        assert!(adaptation.settings().bitrate_bps >= DIRECT_MIN_BITRATE_BPS);
        sequence += 25;
    }
    assert_eq!(adaptation.settings().bitrate_bps, DIRECT_MAX_BITRATE_BPS);
    assert!(adaptation.settings().fec);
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
            queue_frames: 26,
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
