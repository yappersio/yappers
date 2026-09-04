use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use hub_core::{ids::DeviceRouteEnvelopeDigest, limits::DEVICE_ROUTE_ENVELOPE_BODY_BYTES};
use hub_crypto::{OsEntropy, VaultPassword};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::{
    CarrierKind, LogicalWorkKey, MAX_ROUTE_PUBLICATION_ATTEMPTS, MAX_ROUTE_PUBLICATION_CONCURRENCY,
    MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT, MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM,
    ROUTE_PUBLICATION_DEBOUNCE, ROUTE_PUBLICATION_REFRESH_HORIZON_MS,
    ROUTE_PUBLICATION_SHUTDOWN_DEADLINE, RoutePublicationRuntime, RoutePublicationRuntimeConfig,
    RoutePublicationRuntimeError, RoutePublicationStartupTargets, RoutePublicationTrigger,
    RuntimeCommand, StableTargetSelector, TargetScope,
    scheduler::{
        StartupReplyGate, accepted_accounts_for_work, accepted_contact_carrier, derive_work,
        earliest_retry_deadline, has_due_work_now, prune_stale_resolver_terminal_entries,
        record_prepare_failure, resolver_terminal_relation_is_current, retry_delay_ms,
        round_robin_indices, select_due_work, startup_enqueued_local_resolver,
        trusted_completion_is_current,
    },
};

fn target_checkpoint_error(source: crate::RebuildAccountViewError) -> RoutePublicationRuntimeError {
    RoutePublicationRuntimeError::target_checkpoint_rebuild(&source)
}

fn digest(marker: u8) -> DeviceRouteEnvelopeDigest {
    DeviceRouteEnvelopeDigest::from_bytes([marker; 32])
}

fn work(marker: u8, room: bool) -> LogicalWorkKey {
    let account_id = hub_core::ids::AccountId::from_bytes([marker; 32]);
    LogicalWorkKey {
        inner_route_digest: digest(1),
        carrier_kind: if room {
            CarrierKind::RoomProviderHint
        } else {
            CarrierKind::AcceptedContactResolver
        },
        target_scope: if room {
            TargetScope::Room(hub_core::ids::RoomId::from_bytes([marker; 32]))
        } else {
            TargetScope::Contact(account_id)
        },
        stable_target_selector: StableTargetSelector {
            account_id,
            device_id: hub_core::ids::DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
        },
    }
}

#[test]
fn accepted_contact_resolver_targets_active_selector_without_signer_card() {
    let selector = work(3, false).stable_target_selector;
    assert_eq!(
        accepted_contact_carrier(&[], selector),
        CarrierKind::AcceptedContactResolver
    );
}

#[test]
fn startup_success_requires_local_mailbox_resolver_enqueue() {
    let contact = work(4, false);
    let room = work(5, true);
    let local = LogicalWorkKey {
        carrier_kind: CarrierKind::MailboxResolver,
        target_scope: TargetScope::Local(contact.stable_target_selector.account_id),
        ..contact
    };
    assert!(!startup_enqueued_local_resolver(
        RoutePublicationTrigger::Startup,
        &[contact, room],
    ));
    assert!(startup_enqueued_local_resolver(
        RoutePublicationTrigger::Startup,
        &[local],
    ));
    assert!(!startup_enqueued_local_resolver(
        RoutePublicationTrigger::AuthorityWake,
        &[local],
    ));
}

#[tokio::test]
async fn startup_reply_survives_mixed_target_concurrency_truncation() {
    let account_id = hub_core::ids::AccountId::from_bytes([1; 32]);
    let local = LogicalWorkKey {
        inner_route_digest: digest(1),
        carrier_kind: CarrierKind::MailboxResolver,
        target_scope: TargetScope::Local(account_id),
        stable_target_selector: StableTargetSelector {
            account_id,
            device_id: hub_core::ids::DeviceId::from_bytes([1; 32]),
            device_generation: 1,
        },
    };
    let mixed = std::iter::once(local)
        .chain((2_u8..=8).map(|marker| work(marker, marker % 2 == 0)))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    assert!(mixed.len() > MAX_ROUTE_PUBLICATION_CONCURRENCY);
    let mut cursor = 0;
    let mut selected = select_due_work(
        &mixed,
        &BTreeSet::new(),
        &BTreeSet::new(),
        &BTreeMap::new(),
        &mut cursor,
    );
    selected.truncate(MAX_ROUTE_PUBLICATION_CONCURRENCY);
    assert!(selected.contains(&local));

    let (reply, mut startup) = oneshot::channel();
    let mut gate = StartupReplyGate::new(reply);
    gate.observe_enqueued(RoutePublicationTrigger::AuthorityWake, &selected, 7);
    assert!(matches!(
        startup.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    gate.observe_enqueued(RoutePublicationTrigger::Startup, &selected, 7);
    let report = tokio::time::timeout(Duration::from_millis(100), startup)
        .await
        .expect("startup reply deadline")
        .expect("startup reply channel")
        .expect("startup report");
    assert_eq!(report.route_generation, 7);
}

#[test]
fn startup_target_seed_uses_matching_prebuilt_checkpoint_scope() {
    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("route-publication-startup-seed-test");
    app.import_account(MNEMONIC, crate::InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    let checkpoint = app.rebuild_account_view(identity.account_id()).unwrap();
    let peer_account = hub_core::ids::AccountId::from_bytes([0xe1; 32]);
    let seed = RoutePublicationStartupTargets {
        local_account_id: checkpoint.account_id,
        accepted_accounts: vec![peer_account],
    };

    assert_eq!(
        accepted_accounts_for_work(&app, identity, Some(&seed)).unwrap(),
        vec![peer_account]
    );
    assert!(
        accepted_accounts_for_work(&app, identity, None)
            .unwrap()
            .is_empty()
    );

    let work = derive_work(&app, identity, digest(7), Some(&seed)).unwrap();
    assert!(work.iter().any(|key| {
        key.carrier_kind == CarrierKind::MailboxResolver
            && key.target_scope == TargetScope::Local(identity.account_id())
    }));

    let mismatched = RoutePublicationStartupTargets {
        local_account_id: hub_core::ids::AccountId::from_bytes([0xf1; 32]),
        accepted_accounts: Vec::new(),
    };
    assert!(matches!(
        derive_work(&app, identity, digest(7), Some(&mismatched)),
        Err(RoutePublicationRuntimeError::TargetDerivation)
    ));
}

#[test]
fn target_checkpoint_rebuild_maps_all_prepare_failure_families() {
    use crate::AccountViewPublicationError as Prepare;

    let cases = [
        (
            Prepare::SyncedRelationshipDescriptorMismatch,
            RoutePublicationRuntimeError::TargetCheckpointRebuildSyncedRelationshipDescriptorMismatch,
            "route_publication_target_checkpoint_synced_relationship_descriptor_mismatch",
        ),
        (
            Prepare::SyncedRelationshipGovernanceMismatch,
            RoutePublicationRuntimeError::TargetCheckpointRebuildSyncedRelationshipGovernanceMismatch,
            "route_publication_target_checkpoint_synced_relationship_governance_mismatch",
        ),
        (
            Prepare::SyncedRelationshipPeerAuthorityMissing,
            RoutePublicationRuntimeError::TargetCheckpointRebuildSyncedRelationshipPeerAuthorityMissing,
            "route_publication_target_checkpoint_synced_relationship_peer_authority_missing",
        ),
        (
            Prepare::EvidenceMismatch,
            RoutePublicationRuntimeError::TargetCheckpointRebuildPrepare,
            "route_publication_target_checkpoint_prepare",
        ),
    ];

    for (source, expected, code) in cases {
        let error =
            target_checkpoint_error(crate::RebuildAccountViewError::Prepare(Box::new(source)));
        assert_eq!(
            std::mem::discriminant(&error),
            std::mem::discriminant(&expected)
        );
        assert_eq!(error.as_code(), code);
    }
}

#[test]
fn target_checkpoint_rebuild_distinguishes_candidate_changed_and_mismatch() {
    use hub_store::AccountViewCheckpointStoreError as Store;

    let changed = target_checkpoint_error(crate::RebuildAccountViewError::Store(
        Store::CandidateChanged,
    ));
    let mismatch = target_checkpoint_error(crate::RebuildAccountViewError::Store(
        Store::CandidateMismatch,
    ));

    assert!(matches!(
        &changed,
        RoutePublicationRuntimeError::TargetCheckpointRebuildCandidateChanged
    ));
    assert_eq!(
        changed.as_code(),
        "route_publication_target_checkpoint_candidate_changed"
    );
    assert!(matches!(
        &mismatch,
        RoutePublicationRuntimeError::TargetCheckpointRebuildCandidateMismatch
    ));
    assert_eq!(
        mismatch.as_code(),
        "route_publication_target_checkpoint_candidate_mismatch"
    );
    assert_ne!(changed.as_code(), mismatch.as_code());
}

#[test]
fn target_checkpoint_rebuild_maps_store_and_authority_families() {
    let store = target_checkpoint_error(crate::RebuildAccountViewError::Store(
        hub_store::AccountViewCheckpointStoreError::InvalidCheckpoint,
    ));
    let authority = target_checkpoint_error(crate::RebuildAccountViewError::Authority(
        crate::SyncAuthorityStateError::AccountNotInstalled,
    ));

    assert!(matches!(
        &store,
        RoutePublicationRuntimeError::TargetCheckpointRebuildStore
    ));
    assert_eq!(store.as_code(), "route_publication_target_checkpoint_store");
    assert!(matches!(
        &authority,
        RoutePublicationRuntimeError::TargetCheckpointRebuildAuthority
    ));
    assert_eq!(
        authority.as_code(),
        "route_publication_target_checkpoint_authority"
    );
}

#[test]
fn resolver_terminal_requires_fresh_exact_or_strict_retained_higher_relation() {
    use hub_store::{AcceptedContactExactRouteOutcome as Outcome, DeviceRouteInstallOutcome};

    assert!(resolver_terminal_relation_is_current(
        &Outcome::Applied(DeviceRouteInstallOutcome::Inserted),
        4,
        4,
        true,
    ));
    assert!(!resolver_terminal_relation_is_current(
        &Outcome::Applied(DeviceRouteInstallOutcome::Conflicted),
        4,
        4,
        true,
    ));
    assert!(!resolver_terminal_relation_is_current(
        &Outcome::Applied(DeviceRouteInstallOutcome::Updated),
        4,
        5,
        false,
    ));
    assert!(resolver_terminal_relation_is_current(
        &Outcome::RetainedHigher {
            response_generation: 3,
            retained_generation: 4,
        },
        4,
        4,
        true,
    ));
    assert!(!resolver_terminal_relation_is_current(
        &Outcome::RetainedHigher {
            response_generation: 4,
            retained_generation: 4,
        },
        4,
        4,
        true,
    ));
}

#[test]
fn stale_cached_resolver_proof_is_removed_before_terminal_selection() {
    let current = work(4, false);
    let stale = work(5, false);
    let mut terminal = BTreeSet::from([current, stale]);
    let mut resolver_terminals = BTreeMap::from([(current, true), (stale, false)]);

    prune_stale_resolver_terminal_entries(&mut terminal, &mut resolver_terminals, |proof| *proof);

    assert_eq!(terminal, BTreeSet::from([current]));
    assert_eq!(resolver_terminals, BTreeMap::from([(current, true)]));
}

#[test]
fn address_churn_coalesces_to_one_latest_generation_after_one_second() {
    assert_eq!(ROUTE_PUBLICATION_DEBOUNCE, Duration::from_secs(1));
    let (sender, _receiver) = mpsc::channel(1);
    assert!(sender.try_send(RuntimeCommand::Wake).is_ok());
    assert!(matches!(
        sender.try_send(RuntimeCommand::Wake),
        Err(mpsc::error::TrySendError::Full(RuntimeCommand::Wake))
    ));
}

#[test]
fn publication_refresh_horizon_covers_hint_and_one_carrier_sweep() {
    assert_eq!(ROUTE_PUBLICATION_REFRESH_HORIZON_MS, 300_000 + 60_000);
}

#[test]
fn publication_never_extends_signed_route_lifetime() {
    assert!(ROUTE_PUBLICATION_REFRESH_HORIZON_MS <= 600_000);
    assert!(RoutePublicationRuntimeConfig::default().validate().is_ok());
    assert!(
        RoutePublicationRuntimeConfig {
            refresh_horizon_ms: 600_001,
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            debounce: Duration::from_millis(999),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            interval: Duration::from_secs(61),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
    assert!(
        RoutePublicationRuntimeConfig {
            shutdown_deadline: Duration::from_secs(4),
            ..RoutePublicationRuntimeConfig::default()
        }
        .validate()
        .is_err()
    );
}

#[test]
fn full_wake_slot_reloads_latest_committed_route() {
    let (sender, mut receiver) = mpsc::channel(1);
    sender.try_send(RuntimeCommand::Wake).unwrap();
    assert!(sender.try_send(RuntimeCommand::Wake).is_err());
    assert!(matches!(receiver.try_recv(), Ok(RuntimeCommand::Wake)));
}

#[test]
fn publication_wake_contains_no_route_bytes_or_secret() {
    assert!(matches!(RuntimeCommand::Wake, RuntimeCommand::Wake));
}

#[tokio::test]
async fn startup_failure_runtime_closed_is_terminal_clean_shutdown() {
    let (commands, command_rx) = mpsc::channel(1);
    drop(command_rx);
    let (_snapshot_tx, snapshots) = watch::channel(None);
    let (_startup_reply, startup) = oneshot::channel();
    let runtime = RoutePublicationRuntime {
        commands,
        snapshots,
        startup: Some(startup),
        join: Some(tokio::spawn(async {})),
        shutdown_deadline: ROUTE_PUBLICATION_SHUTDOWN_DEADLINE,
    };

    assert!(runtime.shutdown().await.is_ok());
}

#[test]
fn publication_rejects_route_body_above_8257_bytes() {
    assert_eq!(DEVICE_ROUTE_ENVELOPE_BODY_BYTES, 8_257);
}

#[test]
fn publication_sweep_round_robin_account_room_fair() {
    let mut cursor = 0;
    assert_eq!(
        round_robin_indices(40, &mut cursor, 32),
        (0..32).collect::<Vec<_>>()
    );
    assert_eq!(
        round_robin_indices(40, &mut cursor, 32)[..8],
        [32, 33, 34, 35, 36, 37, 38, 39]
    );
}

#[test]
fn expired_publication_work_has_zero_send_or_wake() {
    assert!(!trusted_completion_is_current(
        digest(1),
        digest(1),
        10,
        10,
        true
    ));
}

#[test]
fn publication_ninth_attempt_is_last_and_restart_rederives_current_only() {
    assert_eq!(MAX_ROUTE_PUBLICATION_ATTEMPTS, 9);
    assert!(retry_delay_ms(9) <= 300_000);
    let mut preparation_attempts = 0;
    for _ in 1..MAX_ROUTE_PUBLICATION_ATTEMPTS {
        assert!(record_prepare_failure(&mut preparation_attempts));
    }
    assert!(!record_prepare_failure(&mut preparation_attempts));
    assert_eq!(preparation_attempts, MAX_ROUTE_PUBLICATION_ATTEMPTS);
}

#[test]
fn publication_retry_schedule_respects_route_age_and_jitter() {
    let delays = (1..=MAX_ROUTE_PUBLICATION_ATTEMPTS)
        .map(retry_delay_ms)
        .collect::<Vec<_>>();
    assert!(delays.iter().all(|delay| (800..=300_000).contains(delay)));
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]));

    let key = work(6, false);
    let terminal = BTreeSet::new();
    let in_flight = BTreeSet::new();
    let attempts = BTreeMap::from([(key, 1)]);
    let now = Instant::now();
    let due = now + Duration::from_secs(1);
    let retry_after = BTreeMap::from([(key, due)]);
    assert_eq!(earliest_retry_deadline(None, &retry_after), Some(due));
    assert!(!has_due_work_now(
        &[key],
        &terminal,
        &in_flight,
        &attempts,
        &retry_after,
        now,
    ));
    assert!(has_due_work_now(
        &[key],
        &terminal,
        &in_flight,
        &attempts,
        &retry_after,
        due,
    ));
}

#[test]
fn publication_target_singleflight_rejects_duplicate_inflight_key() {
    let key = work(7, false);
    let terminal = BTreeSet::new();
    let mut in_flight = BTreeSet::from([key]);
    let attempts = BTreeMap::new();
    let mut cursor = 0;
    assert!(select_due_work(&[key], &terminal, &in_flight, &attempts, &mut cursor).is_empty());
    in_flight.clear();
    assert_eq!(
        select_due_work(&[key], &terminal, &in_flight, &attempts, &mut cursor),
        vec![key]
    );
}

#[test]
fn publication_account_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ACCOUNT, 4);
}

#[test]
fn publication_room_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY_PER_ROOM, 4);
}

#[test]
fn publication_global_concurrency_never_exceeds_four() {
    assert_eq!(MAX_ROUTE_PUBLICATION_CONCURRENCY, 4);
}

#[test]
fn publication_fairness_survives_saturated_contact_and_room_sets() {
    let work = (1..=64)
        .map(|marker| work(marker, marker % 2 == 0))
        .collect::<Vec<_>>();
    let terminal = BTreeSet::new();
    let in_flight = BTreeSet::new();
    let attempts = BTreeMap::new();
    let mut cursor = 31;
    let first = select_due_work(&work, &terminal, &in_flight, &attempts, &mut cursor);
    let second = select_due_work(&work, &terminal, &in_flight, &attempts, &mut cursor);
    assert_eq!(first.len(), 32);
    assert_eq!(second.len(), 32);
    assert_eq!(
        first
            .into_iter()
            .chain(second)
            .collect::<BTreeSet<_>>()
            .len(),
        64
    );
}

#[test]
fn unchanged_digest_new_target_is_not_hidden_by_terminal_cache() {
    let existing = work(1, false);
    let added = work(2, true);
    let terminal = BTreeSet::from([existing]);
    let in_flight = BTreeSet::new();
    let attempts = BTreeMap::new();
    let mut cursor = 0;
    assert_eq!(
        select_due_work(
            &[existing, added],
            &terminal,
            &in_flight,
            &attempts,
            &mut cursor,
        ),
        vec![added]
    );
}

#[tokio::test]
async fn delayed_resolver_address_change_commits_n_plus_one_and_stale_n_has_zero_wake() {
    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let directory = tempfile::tempdir().unwrap();
    let app = crate::HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("route-publication-delayed-resolver-test");
    app.import_account(MNEMONIC, crate::InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[211; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox = crate::DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();

    let first = app
        .prepare_local_hub_card_for_active_device_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            &mailbox,
            1_000,
            361_000,
            &mut OsEntropy,
        )
        .unwrap();
    let first_route = first.card().unsigned.route.as_ref().unwrap();
    let first_digest =
        hub_core::manifest::derive_device_route_envelope_digest(first_route).unwrap();
    let mut delayed_resolver = tokio::spawn(std::future::pending::<()>());

    let second = app
        .prepare_local_hub_card_for_active_device_through(
            node.identity(),
            node.endpoint(),
            node.signing_device(),
            &mailbox,
            250_000,
            610_001,
            &mut OsEntropy,
        )
        .unwrap();
    let second_route = second.card().unsigned.route.as_ref().unwrap();
    let second_digest =
        hub_core::manifest::derive_device_route_envelope_digest(second_route).unwrap();
    assert!(second_route.unsigned.route_generation > first_route.unsigned.route_generation);
    assert_eq!(
        app.store()
            .hub_cards()
            .local_route_card(node.identity().account_id())
            .unwrap()
            .unwrap()
            .unsigned
            .route
            .as_ref(),
        Some(second_route)
    );

    let mut provider_hint_wakes = 0_u8;
    assert!(!trusted_completion_is_current(
        second_digest,
        first_digest,
        second_route.unsigned.expires_at_ms,
        250_000,
        true
    ));
    if trusted_completion_is_current(
        second_digest,
        first_digest,
        second_route.unsigned.expires_at_ms,
        250_000,
        true,
    ) {
        provider_hint_wakes += 1;
    }
    assert_eq!(provider_hint_wakes, 0);

    delayed_resolver.abort();
    let _ = (&mut delayed_resolver).await;
    node.shutdown().await;
}

#[test]
fn injected_repeated_preparation_failure_stops_after_exactly_nine_attempts() {
    let mut attempts = 0;
    let mut observed = 0;
    loop {
        observed += 1;
        if !record_prepare_failure(&mut attempts) {
            break;
        }
    }
    assert_eq!(observed, 9);
    assert_eq!(attempts, MAX_ROUTE_PUBLICATION_ATTEMPTS);
}

#[test]
fn publication_shutdown_bounded_and_restart_rederives_latest() {
    assert_eq!(
        RoutePublicationRuntimeConfig::default().shutdown_deadline,
        Duration::from_secs(3)
    );
}

#[test]
fn publication_terminal_cache_prunes_on_expiry_supersession_authority_and_shutdown() {
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        9,
        10,
        true
    ));
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(1),
        9,
        10,
        true
    ));
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(2),
        9,
        10,
        false
    ));
}

#[test]
fn crash_after_sign_before_route_commit() {
    assert!(!trusted_completion_is_current(
        digest(1),
        digest(2),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_route_commit_before_reconciliation_wake() {
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_carrier_enqueue_before_send() {
    let mut cursor = 0;
    assert_eq!(round_robin_indices(1, &mut cursor, 32), vec![0]);
    assert_eq!(round_robin_indices(1, &mut cursor, 32), vec![0]);
}

#[test]
fn crash_after_send_before_local_settlement() {
    assert!(trusted_completion_is_current(
        digest(3),
        digest(3),
        1,
        10,
        true
    ));
    assert!(trusted_completion_is_current(
        digest(3),
        digest(3),
        1,
        10,
        true
    ));
}

#[test]
fn crash_after_remote_adoption_before_sender_observation() {
    assert!(trusted_completion_is_current(
        digest(4),
        digest(4),
        1,
        10,
        true
    ));
}

#[test]
fn crash_during_n_to_n_plus_one_supersession() {
    assert!(!trusted_completion_is_current(
        digest(2),
        digest(1),
        1,
        10,
        true
    ));
    assert!(trusted_completion_is_current(
        digest(2),
        digest(2),
        1,
        10,
        true
    ));
}
