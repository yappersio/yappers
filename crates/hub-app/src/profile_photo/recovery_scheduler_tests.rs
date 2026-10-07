use super::*;

#[tokio::test(start_paused = true)]
async fn missing_owner_backoff_caps_at_one_hour_and_only_changed_profile_or_route_resets_it() {
    let stamp = OwnerStamp {
        reference: None,
        revision: 1,
        operation: None,
        route: Some([1; 32]),
    };
    let mut owner = OwnerRecovery {
        stamp: stamp.clone(),
        failures: 0,
        due: tokio::time::Instant::now(),
    };
    owner.failed();
    let due = owner.due;
    assert_eq!(due, tokio::time::Instant::now() + Duration::from_secs(30));
    assert!(!owner.update(stamp.clone()));
    assert_eq!(owner.due, due);
    for _ in 0..20 {
        owner.failed();
    }
    assert_eq!(
        owner.due,
        tokio::time::Instant::now() + Duration::from_secs(3600)
    );
    let mut changed = stamp;
    changed.route = Some([2; 32]);
    assert!(owner.update(changed.clone()));
    assert_eq!(owner.failures, 0);
    owner.failed();
    changed.revision += 1;
    assert!(owner.update(changed));
    assert_eq!(owner.due, tokio::time::Instant::now());
}

#[tokio::test(start_paused = true)]
async fn equal_revision_with_a_different_own_operation_invalidates_custody_stamp() {
    let stamp = OwnerStamp {
        reference: None,
        revision: 3,
        operation: Some(hub_core::ids::OperationId::from_bytes([1; 32])),
        route: None,
    };
    let mut owner = OwnerRecovery {
        stamp: stamp.clone(),
        failures: 4,
        due: tokio::time::Instant::now() + Duration::from_secs(100),
    };
    let mut winner = stamp;
    winner.operation = Some(hub_core::ids::OperationId::from_bytes([2; 32]));
    assert!(owner.update(winner));
    assert_eq!(owner.failures, 0);
}

#[tokio::test(start_paused = true)]
async fn healthy_own_photo_custody_failure_keeps_a_bounded_retry_until_this_operation_succeeds() {
    let operation = Some(hub_core::ids::OperationId::from_bytes([7; 32]));
    let mut state = PhotoRecoveryState::default();
    state.prepare_own_custody(operation);
    state.finish_own_custody(false);
    assert_eq!(
        state.own_custody_due(),
        Some(tokio::time::Instant::now() + Duration::from_secs(30))
    );
    let due = state.own_custody_due();
    state.prepare_own_custody(operation);
    assert_eq!(state.own_custody_due(), due);
    state.finish_own_custody(true);
    state.prepare_own_custody(operation);
    assert_eq!(state.own_custody_due(), None);
    let next_operation = Some(hub_core::ids::OperationId::from_bytes([8; 32]));
    state.prepare_own_custody(next_operation);
    assert_eq!(state.own_custody_due(), Some(tokio::time::Instant::now()));
}

#[tokio::test(start_paused = true)]
async fn recovery_fetches_at_most_four_owners_concurrently() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let reference = ProfileAvatarBlobRef::of(super::tests::avatar().as_slice()).unwrap();
    let ready = (1..=20)
        .map(|marker| {
            (
                tokio::time::Instant::now(),
                AccountId::from_bytes([marker; 32]),
                reference,
            )
        })
        .collect();
    let results = bounded_fetch_batch(ready, |_, _| {
        let active = Arc::clone(&active);
        let peak = Arc::clone(&peak);
        async move {
            let current = active.fetch_add(1, Ordering::AcqRel) + 1;
            peak.fetch_max(current, Ordering::AcqRel);
            tokio::time::sleep(Duration::from_millis(10)).await;
            active.fetch_sub(1, Ordering::AcqRel);
            Ok(None)
        }
    })
    .await;
    assert_eq!(results.len(), 4);
    assert_eq!(peak.load(Ordering::Acquire), 4);
    assert_eq!(active.load(Ordering::Acquire), 0);
}

#[test]
fn a_profile_route_event_burst_drains_to_one_rerun_and_photo_ready_does_not_loop() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([71; 32]);
    let mut events = app.subscribe_state_invalidations();
    for _ in 0..10 {
        app.publish_state_invalidation(local, [crate::StateInvalidationScope::AccountProjection])
            .unwrap();
        app.publish_state_invalidation(local, [crate::StateInvalidationScope::NetworkRoutes])
            .unwrap();
    }
    assert_eq!(drain_changes(&mut events, local), Some(true));
    assert_eq!(drain_changes(&mut events, local), Some(false));
    app.publish_state_invalidation(
        local,
        [crate::StateInvalidationScope::ProfilePhoto { account_id: local }],
    )
    .unwrap();
    assert_eq!(drain_changes(&mut events, local), Some(false));
}
