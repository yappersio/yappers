use super::*;
use crate::audio_runtime::screen_share::sender::UploadCounters;
use hub_core::ids::{AccountId, DeviceId};

fn peer() -> StreamPeer {
    StreamPeer {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([2; 32]),
    }
}
fn binding() -> UploadBinding {
    UploadBinding {
        serial: 11,
        peer: peer(),
        session: AudioSessionId::from_bytes([3; 16]),
        sender: Arc::new(()),
        activity: Arc::new(()),
    }
}
fn snapshot(binding: &UploadBinding, bytes: u64) -> UploadSnapshot {
    UploadSnapshot {
        sender: Arc::clone(&binding.sender),
        activity: Arc::clone(&binding.activity),
        counters: UploadCounters {
            offered_bytes: bytes,
            completed_bytes: bytes,
            completed_frames: bytes / 1000,
            ..UploadCounters::default()
        },
        paused: false,
        queued_bytes: 0,
        bound: 256 * 1024,
        pending_video: 0,
        oldest_queued_age: None,
        transport: None,
    }
}
fn report() -> StreamReport {
    StreamReport {
        generation: 7,
        encoding: 0,
        interval_ms: 1000,
        received_frames: 30,
        received_bytes: 312_500,
        skipped_frames: 0,
        late_frames: 0,
        decoder_queue: 0,
        decoded_frames: 0,
        delay_ms: 0,
        frozen_ms: 0,
        ext: Default::default(),
    }
}
fn healthy(bytes: u64) -> UploadWindow {
    UploadWindow {
        offered_bytes: bytes,
        completed_bytes: bytes,
        active_children: 1,
        receivers_clean: Some(true),
        ..UploadWindow::default()
    }
}

#[test]
fn sustained_utilized_service_raises_twenty_percent_every_five_seconds() {
    let start = Instant::now();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    for second in 1..5 {
        assert!(!estimate.record(healthy(312_500), start + Duration::from_secs(second)));
    }
    assert!(estimate.record(healthy(312_500), start + Duration::from_secs(5)));
    assert_eq!(estimate.admission_bps(), 4_800_000);
    assert_eq!(estimate.observed.map(|(bps, _)| bps), Some(2_500_000));
    assert_ne!(estimate.observed.map(|(bps, _)| bps), Some(45_000_000));
    assert!(!estimate.record(healthy(312_500), start + Duration::from_secs(6)));
    for second in 7..10 {
        assert!(!estimate.record(healthy(312_500), start + Duration::from_secs(second)));
    }
    assert!(estimate.record(healthy(312_500), start + Duration::from_secs(10)));
    assert_eq!(estimate.admission_bps(), 5_760_000);
}

#[test]
fn an_unmeasured_device_assumes_the_advisory_upload() {
    let start = Instant::now();
    let estimate = UploadEstimate::new(
        crate::audio_runtime::screen_share::rate::ADVISORY_UPLOAD_ESTIMATE_BPS,
        start,
    );
    assert_eq!(estimate.admission_bps(), 6_000_000);
    // A few Mbit/s: a 720p30 camera's main lane at its 2.5 Mbit/s target
    // and a screen started at half of 1080p30 each feed one viewer more
    // than a conservative single place; a camera's low encoding feeds the
    // tree's whole fan-out.
    assert_eq!(estimate.budget().children(1_250_000, 0, false), 3);
    assert_eq!(estimate.budget().children(150_000, 0, false), 8);
}

#[test]
fn background_internet_loss_neither_halves_nor_blocks_growth() {
    let start = Instant::now();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    // A packet or two lost a second out of 2.5 Mbit/s (about 260 packets):
    // under 2%, the loss any Internet path has.
    let lightly_lossy = UploadWindow {
        transport_losses: 2,
        transport_sent_bytes: 312_500,
        ..healthy(312_500)
    };
    for second in 1..5 {
        assert!(!estimate.record(lightly_lossy, start + Duration::from_secs(second)));
    }
    assert!(estimate.record(lightly_lossy, start + Duration::from_secs(5)));
    assert_eq!(estimate.admission_bps(), 4_800_000);
    // Loss with too little sent to tell is no congestion either.
    let unknown = UploadWindow {
        transport_losses: 3,
        transport_sent_bytes: 1_000,
        ..healthy(312_500)
    };
    assert!(!estimate.record(unknown, start + Duration::from_secs(6)));
    assert_eq!(estimate.admission_bps(), 4_800_000);
}

#[test]
fn congested_loss_halves_and_clean_service_restores_the_seed_within_seconds() {
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let mut estimate = UploadEstimate::new(6_000_000, start);
    // 10 of about 260 packets lost: congestion.
    let congested = UploadWindow {
        transport_losses: 10,
        transport_sent_bytes: 312_500,
        ..healthy(312_500)
    };
    assert!(estimate.record(congested, at(1)));
    assert_eq!(estimate.admission_bps(), 3_000_000);
    assert!(estimate.record(congested, at(2)));
    assert_eq!(estimate.admission_bps(), 1_500_000);
    // Clean service brings it back toward the seed, doubling every two
    // seconds, never past it, then grows only on utilized service.
    assert!(!estimate.record(healthy(150_000), at(3)));
    assert!(estimate.record(healthy(150_000), at(4)));
    assert_eq!(estimate.admission_bps(), 3_000_000);
    assert!(!estimate.record(healthy(150_000), at(5)));
    assert!(estimate.record(healthy(150_000), at(6)));
    assert_eq!(estimate.admission_bps(), 6_000_000);
    for second in 7..30 {
        assert!(!estimate.record(healthy(150_000), at(second)));
    }
    assert_eq!(estimate.admission_bps(), 6_000_000);
}

#[test]
fn idle_paused_inbound_only_missing_feedback_and_below_utilization_do_not_invent_a_ceiling() {
    let start = Instant::now();
    for sample in [
        UploadWindow::default(),
        UploadWindow {
            active_children: 1,
            ..UploadWindow::default()
        },
        UploadWindow {
            offered_bytes: 312_500,
            completed_bytes: 312_500,
            active_children: 1,
            receivers_clean: None,
            ..UploadWindow::default()
        },
        healthy(1000),
    ] {
        let mut estimate = UploadEstimate::new(4_000_000, start);
        for second in 1..=60 {
            assert!(!estimate.record(sample, start + Duration::from_secs(second)));
        }
        assert_eq!(estimate.admission_bps(), 4_000_000);
        assert_ne!(estimate.observed.map(|(bps, _)| bps), Some(45_000_000));
    }
}

#[test]
fn negative_causes_coalesce_once_per_actual_sampling_window() {
    let start = Instant::now();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    let negative = UploadWindow {
        failures: 2,
        drops: 9,
        stalls: 1,
        backlog: true,
        receivers_clean: Some(false),
        ..UploadWindow::default()
    };
    assert!(estimate.record(negative, start + Duration::from_secs(1)));
    assert_eq!(estimate.admission_bps(), 2_000_000);
    assert!(!estimate.record(negative, start + Duration::from_secs(1)));
    assert_eq!(estimate.admission_bps(), 2_000_000);
    assert_eq!(estimate.budget().children(2_500_000, 0, true), 0);
    assert!(estimate.record(
        UploadWindow {
            reset: true,
            ..negative
        },
        start + Duration::from_secs(2)
    ));
    assert_eq!(estimate.admission_bps(), 1_000_000);
}

#[test]
fn a_lowered_estimate_feeding_no_child_starts_from_its_seed_after_ten_idle_seconds() {
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let negative = UploadWindow {
        backlog: true,
        active_children: 1,
        ..UploadWindow::default()
    };
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(estimate.record(negative, at(1)));
    assert!(estimate.record(negative, at(2)));
    assert_eq!(estimate.admission_bps(), 1_000_000);
    assert_eq!(estimate.budget().children(1_000_000, 0, true), 0);
    for second in 3..13 {
        assert!(!estimate.record(UploadWindow::default(), at(second)));
        assert_eq!(estimate.admission_bps(), 1_000_000);
    }
    assert!(estimate.record(UploadWindow::default(), at(13)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    assert_eq!(estimate.budget().children(1_000_000, 0, true), 3);
    // At its seed it stays there: idle never raises past it.
    for second in 14..40 {
        assert!(!estimate.record(UploadWindow::default(), at(second)));
    }
    assert_eq!(estimate.admission_bps(), 4_000_000);
}

#[test]
fn a_lowered_estimate_that_feeds_a_child_climbs_only_on_measured_service() {
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let mut estimate = UploadEstimate::new(4_000_000, start);
    let negative = UploadWindow {
        failures: 1,
        active_children: 1,
        ..UploadWindow::default()
    };
    assert!(estimate.record(negative, at(1)));
    let unmeasured = UploadWindow {
        active_children: 1,
        receivers_clean: None,
        ..UploadWindow::default()
    };
    for second in 2..40 {
        assert!(!estimate.record(unmeasured, at(second)));
    }
    assert_eq!(estimate.admission_bps(), 2_000_000);
}

#[test]
fn a_child_fed_during_the_idle_wait_starts_the_wait_again() {
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let mut estimate = UploadEstimate::new(4_000_000, start);
    let negative = UploadWindow {
        stalls: 1,
        active_children: 1,
        ..UploadWindow::default()
    };
    assert!(estimate.record(negative, at(1)));
    for second in 2..9 {
        assert!(!estimate.record(UploadWindow::default(), at(second)));
    }
    let fed = UploadWindow {
        active_children: 1,
        receivers_clean: None,
        ..UploadWindow::default()
    };
    assert!(!estimate.record(fed, at(9)));
    for second in 10..20 {
        assert!(!estimate.record(UploadWindow::default(), at(second)));
    }
    assert_eq!(estimate.admission_bps(), 2_000_000);
    assert!(estimate.record(UploadWindow::default(), at(20)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
}

#[test]
fn zero_minimum_overflow_and_backwards_time_are_safe() {
    let start = Instant::now();
    let negative = UploadWindow {
        failures: 1,
        ..UploadWindow::default()
    };
    let mut zero = UploadEstimate::new(0, start);
    assert!(!zero.record(negative, start + Duration::from_secs(1)));
    assert_eq!(zero.admission_bps(), 0);
    let mut tiny = UploadEstimate::new(1, start);
    tiny.record(negative, start + Duration::from_secs(1));
    assert_eq!(tiny.admission_bps(), 1);
    let mut huge = UploadEstimate::new(u64::MAX, start);
    for second in 1..=10 {
        huge.record(healthy(u64::MAX), start + Duration::from_secs(second));
    }
    assert_eq!(huge.admission_bps(), u64::MAX);
    assert!(!huge.record(healthy(1), start));
    assert!(huge.observed.is_none());
}

#[test]
fn one_provisional_slot_is_distinct_from_observed_service_and_reserves_other_streams() {
    let start = Instant::now();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert_eq!(
        estimate.budget().children(4_000_000, 0, true),
        1,
        "cold provisional bootstrap"
    );
    assert_eq!(
        estimate.budget().children(4_000_000, 1, true),
        0,
        "cannot override another stream reservation"
    );
    estimate.admission_bps = 20_000_000;
    estimate.proven_video_bps = 2_500_000;
    assert_eq!(
        estimate.budget().children(2_500_000, 0, false),
        2,
        "one child beyond supported throughput, never six from an idle ceiling"
    );
    estimate.proven_video_bps = 5_000_000;
    assert_eq!(estimate.budget().children(2_500_000, 2_500_000, false), 2);
    assert!(estimate.observed.is_none());
}

#[test]
fn a_new_probe_child_breaks_confidence_without_erasing_supported_service_or_overriding_failure() {
    let start = Instant::now();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    estimate.admission_bps = 6_442_040;
    estimate.proven_video_bps = 2_500_000;
    estimate.record(
        UploadWindow {
            reset: true,
            ..UploadWindow::default()
        },
        start + Duration::from_secs(1),
    );
    assert_eq!(estimate.budget().children(2_500_000, 0, false), 2);
    estimate.record(
        UploadWindow {
            reset: true,
            invalidate_proof: true,
            ..UploadWindow::default()
        },
        start + Duration::from_secs(2),
    );
    assert_eq!(estimate.proven_video_bps, 0);
    assert!(estimate.observed.is_none());
}

#[test]
fn missing_old_peer_feedback_is_unknown_while_supported_receiver_stall_is_negative() {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
    for second in 1..=3 {
        let window = sampler.sample(
            vec![(
                child.clone(),
                HubTransportPath::Direct,
                snapshot(&child, 312_500 * second),
            )],
            start + Duration::from_secs(second),
        );
        assert_eq!(window.receivers_clean, None);
        assert_eq!(window.stalls, 0);
    }
    assert!(sampler.feedback(child.clone(), report(), start + Duration::from_secs(3)));
    let clean = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 1_250_000),
        )],
        start + Duration::from_secs(4),
    );
    assert_eq!(clean.receivers_clean, Some(true));
    let stalled = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 1_562_500),
        )],
        start + Duration::from_secs(6),
    );
    assert_eq!(stalled.receivers_clean, Some(false));
}

#[test]
fn exact_child_session_generation_activity_and_local_window_bind_feedback() {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
    for changed in [
        UploadBinding {
            peer: StreamPeer {
                device_id: DeviceId::from_bytes([9; 32]),
                ..peer()
            },
            ..child.clone()
        },
        UploadBinding {
            session: AudioSessionId::from_bytes([9; 16]),
            ..child.clone()
        },
        UploadBinding {
            sender: Arc::new(()),
            ..child.clone()
        },
        UploadBinding {
            activity: Arc::new(()),
            ..child.clone()
        },
        UploadBinding {
            serial: 12,
            ..child.clone()
        },
    ] {
        assert!(!sampler.feedback(changed, report(), start));
    }
    assert!(sampler.feedback(child.clone(), report(), start));
    assert!(!sampler.feedback(child.clone(), report(), start + Duration::from_millis(999)));
    assert!(
        sampler.feedback(child.clone(), report(), start + Duration::from_secs(1)),
        "same-body later legal interval is not labelled replay"
    );
}

#[test]
fn replacements_path_changes_counter_rollbacks_and_pauses_reset_without_double_credit() {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(
        child.clone(),
        HubTransportPath::Direct,
        snapshot(&child, 100),
    );
    let replacement = UploadBinding {
        sender: Arc::new(()),
        ..child.clone()
    };
    let new = sampler.sample(
        vec![(
            replacement.clone(),
            HubTransportPath::Direct,
            snapshot(&replacement, 500),
        )],
        start + Duration::from_secs(1),
    );
    assert!(new.reset);
    assert_eq!(new.completed_bytes, 0);
    let path = sampler.sample(
        vec![(
            replacement.clone(),
            HubTransportPath::Relay,
            snapshot(&replacement, 900),
        )],
        start + Duration::from_secs(2),
    );
    assert!(path.reset && path.invalidate_proof);
    assert_eq!(path.completed_bytes, 0);
    let rollback = sampler.sample(
        vec![(
            replacement.clone(),
            HubTransportPath::Relay,
            snapshot(&replacement, 1),
        )],
        start + Duration::from_secs(3),
    );
    assert!(rollback.reset && rollback.invalidate_proof);
    let mut paused = snapshot(&replacement, 1000);
    paused.paused = true;
    let idle = sampler.sample(
        vec![(replacement, HubTransportPath::Relay, paused)],
        start + Duration::from_secs(4),
    );
    assert_eq!(idle.active_children, 0);
    assert_eq!(idle.completed_bytes, 0);
    assert_eq!(idle.failures, 0);
}

#[test]
fn write_completion_does_not_override_a_receiver_reporting_no_delivery_or_skips() {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
    let missing = StreamReport {
        received_frames: 0,
        received_bytes: 0,
        ..report()
    };
    assert!(sampler.feedback(child.clone(), missing.clone(), start));
    let window = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 312_500),
        )],
        start + Duration::from_secs(1),
    );
    assert!(window.completed_bytes > 0);
    assert_eq!(window.receivers_clean, Some(false));
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(!estimate.record(window, start + Duration::from_secs(1)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    for second in 2..=3 {
        let now = start + Duration::from_secs(second);
        assert!(sampler.feedback(child.clone(), missing.clone(), now));
        let window = sampler.sample(
            vec![(
                child.clone(),
                HubTransportPath::Direct,
                snapshot(&child, 312_500 * second),
            )],
            now,
        );
        assert_eq!(window.receivers_clean, Some(false));
        assert_eq!(estimate.record(window, now), second == 3);
    }
    assert_eq!(estimate.admission_bps(), 2_000_000);
}

#[test]
fn old_publishers_and_settings_tokens_cannot_overwrite_new_ram_history() {
    let mut memory = RelayMemory::default();
    let old = Arc::clone(&memory.token);
    assert!(memory.publish(1, 1, &old, 4_400_000));
    memory.token = Arc::new(());
    memory.last_admission_bps = None;
    assert!(!memory.publish(1, 1, &old, 99_000_000));
    let current = Arc::clone(&memory.token);
    assert!(!memory.publish(2, 1, &current, 99_000_000));
    assert_eq!(memory.last_admission_bps, None);
    assert!(memory.publish(2, 2, &current, 2_000_000));
    assert_eq!(memory.last_admission_bps, Some(2_000_000));
}

#[test]
fn explicit_priming_invalidates_changed_session_but_not_a_new_probe_child() {
    let start = Instant::now();
    let old = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(old.clone(), HubTransportPath::Direct, snapshot(&old, 0));
    let added = UploadBinding {
        serial: 12,
        ..old.clone()
    };
    sampler.prime(added.clone(), HubTransportPath::Direct, snapshot(&added, 0));
    let first = sampler.sample(
        vec![
            (old.clone(), HubTransportPath::Direct, snapshot(&old, 1)),
            (added, HubTransportPath::Direct, snapshot(&old, 1)),
        ],
        start,
    );
    assert!(first.reset);
    assert!(!first.invalidate_proof);
    let new_session = UploadBinding {
        session: AudioSessionId::from_bytes([9; 16]),
        ..old.clone()
    };
    sampler.prime(
        new_session.clone(),
        HubTransportPath::Direct,
        snapshot(&new_session, 1),
    );
    let next = sampler.sample(
        vec![(
            new_session.clone(),
            HubTransportPath::Direct,
            snapshot(&new_session, 2),
        )],
        start,
    );
    assert!(next.reset && next.invalidate_proof);
}

#[test]
fn available_quic_loss_is_only_a_scoped_negative_while_unknown_or_regressed_counters_never_prove_throughput()
 {
    use crate::audio_runtime::screen_share::sender::UploadTransportCounters;
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    let mut initial = snapshot(&child, 0);
    initial.transport = Some(UploadTransportCounters {
        sent_bytes: 1000,
        lost_packets: 4,
    });
    sampler.prime(child.clone(), HubTransportPath::Direct, initial);
    let mut current = snapshot(&child, 100);
    current.transport = Some(UploadTransportCounters {
        sent_bytes: 99_000_000,
        lost_packets: 5,
    });
    let lost = sampler.sample(
        vec![(child.clone(), HubTransportPath::Direct, current.clone())],
        start + Duration::from_secs(1),
    );
    assert_eq!(lost.transport_losses, 1);
    assert_eq!(lost.transport_sent_bytes, 98_999_000);
    assert_eq!(lost.completed_bytes, 100);
    assert_eq!(lost.receivers_clean, None);
    // One packet out of 99 MB is background loss, not congestion: it no
    // longer halves the estimate.
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(!estimate.record(lost, start + Duration::from_secs(1)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    let congested = UploadWindow {
        transport_losses: 2_000,
        ..lost
    };
    assert!(estimate.record(congested, start + Duration::from_secs(2)));
    assert_eq!(estimate.admission_bps(), 2_000_000);
    current.transport = Some(UploadTransportCounters {
        sent_bytes: 1,
        lost_packets: 0,
    });
    let reset = sampler.sample(
        vec![(child.clone(), HubTransportPath::Direct, current)],
        start + Duration::from_secs(2),
    );
    assert!(reset.reset && reset.invalidate_proof);
    assert_eq!(reset.completed_bytes, 0);
    assert_eq!(reset.transport_losses, 0);
    let unknown = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 200),
        )],
        start + Duration::from_secs(3),
    );
    assert!(unknown.reset && unknown.invalidate_proof);
}

#[test]
fn receiver_pressure_blocks_a_clean_raise_without_halving_source_admission_or_granting_new_capacity()
 {
    let start = Instant::now();
    let child = binding();
    for report in [
        StreamReport {
            decoder_queue: 1,
            ..report()
        },
        StreamReport {
            skipped_frames: 1,
            ..report()
        },
        StreamReport {
            late_frames: 1,
            ..report()
        },
        StreamReport {
            received_frames: 0,
            received_bytes: 0,
            skipped_frames: 10,
            ..report()
        },
    ] {
        let mut sampler = UploadSampler::default();
        sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
        let mut estimate = UploadEstimate::new(4_000_000, start);
        for second in 1..=12 {
            let now = start + Duration::from_secs(second);
            assert!(sampler.feedback(child.clone(), report.clone(), now));
            let window = sampler.sample(
                vec![(
                    child.clone(),
                    HubTransportPath::Direct,
                    snapshot(&child, 312_500 * second),
                )],
                now,
            );
            assert_eq!(window.receivers_clean, Some(false));
            assert!(!window.receiver_unfed);
            assert!(!estimate.record(window, now));
        }
        assert_eq!(estimate.admission_bps(), 4_000_000);
        assert_eq!(estimate.budget().children(2_500_000, 0, false), 1);
    }
}

#[test]
fn unexplained_zero_receipt_and_stale_supported_receiver_still_halve_while_pressure_does_not_mask_owned_drops()
 {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
    let zero = StreamReport {
        received_frames: 0,
        received_bytes: 0,
        ..report()
    };
    assert!(sampler.feedback(child.clone(), zero, start));
    let window = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 312_500),
        )],
        start + Duration::from_secs(1),
    );
    assert!(!window.receiver_unfed);
    let mut estimate = UploadEstimate::new(4_000_000, start);
    assert!(!estimate.record(window, start + Duration::from_secs(1)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    let stale = sampler.sample(
        vec![(
            child.clone(),
            HubTransportPath::Direct,
            snapshot(&child, 625_000),
        )],
        start + Duration::from_secs(3),
    );
    assert!(stale.receiver_unfed);
    assert!(estimate.record(stale, start + Duration::from_secs(3)));
    assert_eq!(estimate.admission_bps(), 2_000_000);
    let pressure_with_drop = UploadWindow {
        receivers_clean: Some(false),
        drops: 1,
        ..UploadWindow::default()
    };
    assert!(estimate.record(pressure_with_drop, start + Duration::from_secs(4)));
    assert_eq!(estimate.admission_bps(), 1_000_000);
}

/// The children share one upload. One that receives shows it carries, so
/// another's silence is its own; with nobody receiving, a silence counts
/// against the upload once, and a loss the links themselves show counts as
/// often as it comes.
#[test]
fn a_silent_receiver_never_halves_what_another_child_receives_nor_twice_in_one_silence() {
    let start = Instant::now();
    let at = |second: u64| start + Duration::from_secs(second);
    let children: Vec<UploadBinding> = (1..=2)
        .map(|serial| UploadBinding {
            serial,
            ..binding()
        })
        .collect();
    let silent = StreamReport {
        received_frames: 0,
        received_bytes: 0,
        ..report()
    };
    let links = |bytes: u64, backlogged: bool| -> Vec<_> {
        children
            .iter()
            .enumerate()
            .map(|(index, child)| {
                let mut snapshot = snapshot(child, bytes);
                if backlogged && index == 0 {
                    snapshot.queued_bytes = snapshot.bound;
                }
                (child.clone(), HubTransportPath::Direct, snapshot)
            })
            .collect()
    };

    // One receives, one is silent. Now and then a report misses its sample.
    let mut sampler = UploadSampler::default();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    sampler.sample(links(0, false), at(0));
    for second in 1..=20 {
        assert!(sampler.feedback(children[0].clone(), silent.clone(), at(second)));
        if second % 3 != 0 {
            assert!(sampler.feedback(children[1].clone(), report(), at(second)));
        }
        let window = sampler.sample(links(312_500 * second, false), at(second));
        assert!(!window.receiver_unfed, "second {second}");
        estimate.record(window, at(second));
        assert!(estimate.admission_bps() >= 4_000_000, "second {second}");
    }
    // The silent one's own path backs up: that is evidence, as before.
    assert!(sampler.feedback(children[0].clone(), silent.clone(), at(21)));
    assert!(sampler.feedback(children[1].clone(), report(), at(21)));
    let before = estimate.admission_bps();
    let window = sampler.sample(links(312_500 * 21, true), at(21));
    assert!(estimate.record(window, at(21)));
    assert!(estimate.admission_bps() < before);

    // Nobody receives: once, however long the silence lasts.
    let mut sampler = UploadSampler::default();
    let mut estimate = UploadEstimate::new(4_000_000, start);
    sampler.sample(links(0, false), at(0));
    for second in 1..=60 {
        for child in &children {
            assert!(sampler.feedback(child.clone(), silent.clone(), at(second)));
        }
        let window = sampler.sample(links(312_500 * second, false), at(second));
        assert_eq!(window.receivers_clean, Some(false), "no growth on silence");
        estimate.record(window, at(second));
    }
    assert_eq!(estimate.admission_bps(), 2_000_000);
}

#[test]
fn an_initial_empty_report_does_not_halve_and_healthy_receipt_clears_its_silence_window() {
    let start = Instant::now();
    let child = binding();
    let mut sampler = UploadSampler::default();
    sampler.prime(child.clone(), HubTransportPath::Direct, snapshot(&child, 0));
    let empty = StreamReport {
        received_frames: 0,
        received_bytes: 0,
        ..report()
    };
    let mut estimate = UploadEstimate::new(4_000_000, start);
    for (second, feedback) in [
        (1, empty.clone()),
        (2, report()),
        (3, empty.clone()),
        (4, report()),
    ] {
        let now = start + Duration::from_secs(second);
        assert!(sampler.feedback(child.clone(), feedback, now));
        let window = sampler.sample(
            vec![(
                child.clone(),
                HubTransportPath::Direct,
                snapshot(&child, 312_500 * second),
            )],
            now,
        );
        assert!(!window.receiver_unfed);
        assert!(!estimate.record(window, now));
        assert_eq!(estimate.admission_bps(), 4_000_000);
    }
}

#[test]
fn delivery_is_the_busiest_links_bytes_over_the_sampled_time() {
    let start = Instant::now();
    let children: Vec<UploadBinding> = (1..=4)
        .map(|serial| UploadBinding {
            serial,
            ..binding()
        })
        .collect();
    let links = |bytes: [u64; 4]| -> Vec<_> {
        children
            .iter()
            .zip(bytes)
            .map(|(child, bytes)| {
                (
                    child.clone(),
                    HubTransportPath::Direct,
                    snapshot(child, bytes),
                )
            })
            .collect()
    };
    let mut sampler = UploadSampler::default();
    let first = sampler.sample(links([0; 4]), start);
    assert_eq!(first.busiest_delivered_bps, None, "nothing measured yet");
    // Four links, each completing 1.1 Mbit in the second: the busiest is
    // 1.1 Mbit/s, never the 4.25 Mbit/s they carry together.
    let second = sampler.sample(
        links([137_500, 137_500, 137_500, 100_000]),
        start + Duration::from_secs(1),
    );
    assert_eq!(second.completed_bytes, 512_500);
    assert_eq!(second.busiest_delivered_bps, Some(1_100_000));
    // 2.2 Mbit over two seconds is 1.1 Mbit/s.
    let third = sampler.sample(
        links([412_500, 137_500, 137_500, 100_000]),
        start + Duration::from_secs(3),
    );
    assert_eq!(third.busiest_delivered_bps, Some(1_100_000));
}

#[test]
fn one_slow_child_among_many_holds_the_estimate_while_most_children_congested_halve_it() {
    let start = Instant::now();
    let children: Vec<UploadBinding> = (1..=3)
        .map(|serial| UploadBinding {
            serial,
            ..binding()
        })
        .collect();
    let links = |bytes: u64, backlogged: usize| -> Vec<_> {
        children
            .iter()
            .enumerate()
            .map(|(index, child)| {
                let mut snapshot = snapshot(child, bytes);
                if index < backlogged {
                    snapshot.queued_bytes = snapshot.bound;
                }
                (child.clone(), HubTransportPath::Direct, snapshot)
            })
            .collect()
    };
    let mut sampler = UploadSampler::default();
    let mut estimate = UploadEstimate::new(8_000_000, start);
    let at = |second: u64| start + Duration::from_secs(second);
    assert!(sampler.sample(links(0, 0), at(0)).reset);
    // One child's own path backs its queue up: the other two are fed fine.
    let one = sampler.sample(links(312_500, 1), at(1));
    assert!(one.backlog);
    assert_eq!((one.measured_links, one.negative_links), (3, 1));
    assert!(!estimate.record(one, at(1)));
    assert_eq!(
        estimate.admission_bps(),
        8_000_000,
        "one slow child never halves"
    );
    // Two of three back up: the shared upload is congested.
    let two = sampler.sample(links(625_000, 2), at(2));
    assert_eq!((two.measured_links, two.negative_links), (3, 2));
    assert!(estimate.record(two, at(2)));
    assert_eq!(estimate.admission_bps(), 4_000_000);
    // With two children, one congested is half of them: it halves as before.
    let mut pair = UploadSampler::default();
    let mut halved = UploadEstimate::new(8_000_000, start);
    let two_links = |bytes: u64, backlogged: usize| -> Vec<_> {
        links(bytes, backlogged).into_iter().take(2).collect()
    };
    pair.sample(two_links(0, 0), at(0));
    let window = pair.sample(two_links(312_500, 1), at(1));
    assert_eq!((window.measured_links, window.negative_links), (2, 1));
    assert!(halved.record(window, at(1)));
    assert_eq!(halved.admission_bps(), 4_000_000);
}

#[test]
fn admission_for_is_the_inverse_of_the_childrens_video_share() {
    for (children, bitrate, reserved) in [
        (1_u64, 2_250_000_u64, 0_u64),
        (3, 2_250_000, 0),
        (4, 3_500_000, 251_000),
        (7, 150_000, 1_000_000),
    ] {
        // Up to its seed the places are the video share's alone.
        let mut estimate = UploadEstimate::new(u64::MAX, Instant::now());
        estimate.admission_bps = admission_for(children, bitrate, reserved);
        assert_eq!(
            u64::from(estimate.budget().children(bitrate, reserved, false)),
            children
        );
        estimate.admission_bps -= 1;
        assert_eq!(
            u64::from(estimate.budget().children(bitrate, reserved, false)),
            children - 1
        );
    }
}

/// A sharer and its relay tree over a simulated upload of `link_bps`, second
/// by second, as `ShareHub`'s upload check drives them: the estimate sets the
/// sharer's places, a full sharer whose viewers hang deeper asks for room,
/// a free place lifts one viewer a hop, and a load past the link backs every
/// child's queue up. Each viewer relays to two more.
struct Party {
    estimate: UploadEstimate,
    tree: super::super::tree::RelayTree,
    bitrate_bps: u64,
    link_bps: u64,
    fed_before: Vec<StreamPeer>,
    start: Instant,
    /// Per second: (own children, overcommitted).
    history: Vec<(usize, bool)>,
}

impl Party {
    fn new(link_bps: u64, bitrate_bps: u64, viewers: u16) -> Self {
        use super::super::tree::{Capacity, RelayTree};
        let start = Instant::now();
        let estimate = UploadEstimate::new(
            crate::audio_runtime::screen_share::rate::ADVISORY_UPLOAD_ESTIMATE_BPS,
            start,
        );
        let bitrate = u32::try_from(bitrate_bps).unwrap();
        let mut tree = RelayTree::new(Self::root(&estimate, bitrate_bps), bitrate);
        // Every viewer arrives at once, at the advisory estimate's places.
        for index in 0..viewers {
            let viewer = party_peer(index);
            tree.add(viewer, false, Some(Duration::from_millis(20)));
            tree.set_capacity(
                viewer,
                Capacity {
                    children: 2,
                    relayed: 2,
                },
                bitrate,
            );
            assert!(tree.place(viewer).is_some(), "every viewer finds a place");
        }
        Self {
            estimate,
            tree,
            bitrate_bps,
            link_bps,
            fed_before: Vec::new(),
            start,
            history: Vec::new(),
        }
    }

    fn root(estimate: &UploadEstimate, bitrate_bps: u64) -> super::super::tree::Capacity {
        let children = estimate.budget().children(bitrate_bps, 0, false).max(1);
        super::super::tree::Capacity {
            children,
            relayed: children,
        }
    }

    fn second(&mut self, second: u64) {
        let now = self.start + Duration::from_secs(second);
        let fed = self.tree.root_children();
        let load = self.bitrate_bps * u64::try_from(fed.len()).unwrap();
        let overcommitted = load > self.link_bps;
        let measured = if fed == self.fed_before { fed.len() } else { 0 };
        let mut window = UploadWindow {
            active_children: fed.len(),
            reset: fed != self.fed_before,
            measured_links: measured,
            ..UploadWindow::default()
        };
        if overcommitted {
            window.backlog = true;
            window.negative_links = measured;
            window.completed_bytes = self.link_bps / 8;
        } else {
            window.offered_bytes = load / 8;
            window.completed_bytes = load / 8;
            window.receivers_clean = Some(true);
        }
        let full = fed.len() >= usize::from(self.tree.capacity(None).children);
        let deeper = self
            .tree
            .placed()
            .iter()
            .any(|(_, placement)| placement.depth >= 2);
        if full && deeper {
            window.room_bps =
                admission_for(u64::try_from(fed.len() + 1).unwrap(), self.bitrate_bps, 0);
        }
        self.fed_before = fed.clone();
        self.estimate.record(window, now);
        // `reconsider_upload_room`: the places follow the estimate; excess
        // children are placed again, else one viewer is lifted.
        let root = Self::root(&self.estimate, self.bitrate_bps);
        self.tree.set_root(root);
        let excess: Vec<_> = fed.into_iter().skip(usize::from(root.children)).collect();
        if excess.is_empty() {
            if let Some(viewer) = self.tree.promotion() {
                self.tree.detach(viewer);
                assert!(self.tree.place(viewer).is_some());
                assert_eq!(self.tree.placement(viewer).unwrap().depth, 1);
            }
        } else {
            for viewer in &excess {
                self.tree.detach(*viewer);
            }
            assert!(self.tree.place_all(excess).unplaced.is_empty());
        }
        self.history
            .push((self.tree.root_children().len(), overcommitted));
    }
}

fn party_peer(index: u16) -> StreamPeer {
    let mut account = [0x40; 32];
    account[..2].copy_from_slice(&index.to_be_bytes());
    StreamPeer {
        account_id: AccountId::from_bytes(account),
        device_id: DeviceId::from_bytes(account),
    }
}

/// 1080p30 starts its encoding at half of its 4.5 Mbit/s target.
const PARTY_BITRATE_BPS: u64 = 2_250_000;

#[test]
fn a_fast_sharer_finds_room_for_more_direct_children_within_seconds() {
    let mut party = Party::new(20_000_000, PARTY_BITRATE_BPS, 11);
    assert_eq!(
        party.tree.root_children().len(),
        2,
        "the advisory 6 Mbit/s seats two at 2.25 Mbit/s, the rest hang deeper"
    );
    for second in 1..=15 {
        party.second(second);
    }
    let fed = party.tree.root_children().len();
    assert!(
        fed >= 4,
        "{fed} direct children after 15 s: {:?}",
        party.history
    );
    for second in 16..=120 {
        party.second(second);
    }
    let (fed, _) = *party.history.last().unwrap();
    // 0.8 x 20 Mbit/s carries seven at 2.25 Mbit/s.
    assert!(
        fed >= 6,
        "{fed} direct children after two minutes: {:?}",
        party.history
    );
    let overcommitted = party.history.iter().filter(|(_, over)| *over).count();
    assert!(
        overcommitted <= 6,
        "{overcommitted} overcommitted seconds: {:?}",
        party.history
    );
    assert!(party.tree.placed().len() == 11, "every viewer stays placed");
}

#[test]
fn a_slow_sharer_does_not_keep_overcommitting_its_upload() {
    let mut party = Party::new(3_000_000, PARTY_BITRATE_BPS, 11);
    for second in 1..=300 {
        party.second(second);
    }
    // It carries one 2.25 Mbit/s child; trying a second costs a second or two,
    // ever more rarely.
    let late = &party.history[60..];
    let overcommitted = late.iter().filter(|(_, over)| *over).count();
    assert!(
        overcommitted * 100 <= late.len() * 5,
        "{overcommitted} of {} seconds overcommitted: {:?}",
        late.len(),
        party.history
    );
    assert_eq!(party.history.last().unwrap().0, 1);
    assert!(party.estimate.admission_bps() < 6_000_000);
}

#[test]
fn congestion_after_growth_still_steps_down() {
    let mut party = Party::new(20_000_000, PARTY_BITRATE_BPS, 11);
    for second in 1..=60 {
        party.second(second);
    }
    let grown = party.estimate.admission_bps();
    let fed = party.tree.root_children().len();
    assert!(fed >= 6);
    // The upload falls to 5 Mbit/s (someone else's upload took the rest).
    party.link_bps = 5_000_000;
    party.second(61);
    assert!(
        party.tree.root_children().len() <= 2,
        "the first congested second sheds the children: {:?}",
        party.history
    );
    for second in 62..=180 {
        party.second(second);
    }
    assert!(party.estimate.admission_bps() < grown / 2);
    // Two 2.25 Mbit/s children fit 5 Mbit/s; a third is tried ever more rarely.
    let late = &party.history[120..];
    let overcommitted = late.iter().filter(|(_, over)| *over).count();
    assert!(
        overcommitted <= 3,
        "{overcommitted} overcommitted seconds in the last minute: {:?}",
        party.history
    );
    assert_eq!(party.history.last().unwrap().0, 2);
    assert!(party.tree.placed().len() == 11, "every viewer stays placed");
}
