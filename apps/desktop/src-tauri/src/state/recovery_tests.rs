use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_app::{RelationshipPublicationRuntime, RelationshipPublicationRuntimeConfig};

use super::*;
use crate::network::{clear_before_full_network_start_hook, set_before_full_network_start_hook};
use crate::state::recovery_test_support::stage_missing_peer_governance;

async fn ready_state(
    network_config: Option<DesktopNetworkConfig>,
) -> (tempfile::TempDir, DesktopState, LocalIdentity) {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open_with_network(Some(directory.path()), network_config).unwrap();
    state.create_account().await.unwrap();
    let StartupAccount::Ready(identity) = *state.account.lock().unwrap() else {
        panic!("account must initialize ready");
    };
    (directory, state, identity)
}

#[tokio::test]
async fn retryable_startup_owns_only_recovery_runtime() {
    let (_directory, state, identity) = ready_state(None).await;
    *state.account.lock().unwrap() = StartupAccount::Recovering(identity);

    let mut network = state.network.lock().await;
    let _snapshots = network
        .ensure_recovery_running(Arc::clone(&state.app), identity.account_id())
        .unwrap();
    assert_eq!(network.owner_kind(), Some("recovery"));
    assert!(!network.is_running());
    drop(network);

    state.shutdown_network().await;
    assert_eq!(state.network.lock().await.owner_kind(), None);
}

#[tokio::test]
async fn detached_recovery_drop_records_exact_first_writer() {
    let (_directory, state, identity) = ready_state(None).await;
    let mut network = state.network.lock().await;
    network.set_lifecycle_generation(9);
    network
        .ensure_recovery_running(Arc::clone(&state.app), identity.account_id())
        .unwrap();
    let detached = network
        .take_recovery(identity.account_id())
        .unwrap()
        .expect("recovery owner should detach");
    drop(detached);

    let trace = network.diagnostic_snapshot().lifecycle;
    let event = trace.first_ambiguous.unwrap();
    assert_eq!(event.network_generation, 9);
    assert_eq!(event.account_state, "recovering");
    assert_eq!(event.owner_before, "recovery");
    assert_eq!(event.operation, "detached_recovery_drop");
    assert_eq!(event.primary_outcome, "caller_cancelled");
    assert_eq!(event.cleanup_disposition, "ambiguous");
    assert_eq!(event.cleanup_writer, "detached_recovery_drop");
    assert_eq!(event.child_runtime, Some("relationship_publication"));
    assert_eq!(event.join_outcome, "not_observed");
    assert!(event.caller_cancelled);
    assert_eq!(event.owner_after, "stopped");
    assert!(event.first_ambiguous);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_success_joins_before_full_network_start_boundary() {
    let config = DesktopNetworkConfig::local();
    let (_directory, state, identity) = ready_state(Some(config)).await;
    *state.account.lock().unwrap() = StartupAccount::Recovering(identity);
    let starts = Arc::new(AtomicUsize::new(0));
    let hook_starts = Arc::clone(&starts);
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    set_before_full_network_start_hook(
        identity.account_id(),
        session,
        Box::new(move || {
            hook_starts.fetch_add(1, Ordering::SeqCst);
            false
        }),
    );

    state.start_network().await;

    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Ready(active) if active.account_id() == identity.account_id()
    ));
    assert_eq!(state.network.lock().await.owner_kind(), None);
}

#[tokio::test]
async fn fatal_recovery_state_never_starts_any_network_owner() {
    let config = DesktopNetworkConfig::local();
    let (_directory, state, identity) = ready_state(Some(config)).await;
    *state.account.lock().unwrap() = StartupAccount::RecoveryRequired(Some(identity));
    let starts = Arc::new(AtomicUsize::new(0));
    let hook_starts = Arc::clone(&starts);
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    set_before_full_network_start_hook(
        identity.account_id(),
        session,
        Box::new(move || {
            hook_starts.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );

    state.start_network().await;

    assert_eq!(starts.load(Ordering::SeqCst), 0);
    assert_eq!(state.network.lock().await.owner_kind(), None);
    assert!(matches!(
        state.snapshot().unwrap().account,
        AccountSnapshot::RecoveryRequired { .. }
    ));
    clear_before_full_network_start_hook(identity.account_id(), session);
}

#[tokio::test]
async fn shutdown_joins_recovery_and_releases_account_owner() {
    let (_directory, state, identity) = ready_state(None).await;
    {
        let mut network = state.network.lock().await;
        network
            .ensure_recovery_running(Arc::clone(&state.app), identity.account_id())
            .unwrap();
        assert_eq!(network.owner_kind(), Some("recovery"));
    }

    state.shutdown_network().await;

    assert_eq!(state.network.lock().await.owner_kind(), None);
    let runtime = RelationshipPublicationRuntime::spawn(
        Arc::clone(&state.app),
        identity.account_id(),
        RelationshipPublicationRuntimeConfig::default(),
    )
    .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_recovery_monitor_cannot_replace_newer_account_state() {
    let config = DesktopNetworkConfig::local();
    let (_directory, state, identity) = ready_state(Some(config)).await;
    let state = Arc::new(state);
    *state.account.lock().unwrap() = StartupAccount::Recovering(identity);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    set_before_full_network_start_hook(
        identity.account_id(),
        session,
        Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            false
        }),
    );

    let task_state = Arc::clone(&state);
    let monitor = tokio::spawn(async move { task_state.start_network().await });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap())
        .await
        .unwrap();
    *state.account.lock().unwrap() = StartupAccount::Uninitialized;
    state.begin_network_generation();
    release_tx.send(()).unwrap();
    monitor.await.unwrap();

    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Uninitialized
    ));
    assert_eq!(state.network.lock().await.owner_kind(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generation_change_between_check_and_wait_cannot_be_lost() {
    let config = DesktopNetworkConfig::local();
    let (_directory, state, identity) = ready_state(Some(config)).await;
    let account_id = identity.account_id();
    *state.account.lock().unwrap() = StartupAccount::Recovering(identity);
    // Keep the recovery runtime pending so the monitor reaches its wait, as a marker waiting
    // for the network no longer does (AP-4/T8).
    assert!(!state.app.signal_relationship_publication_failure(
        account_id,
        "recovery must stay pending".to_owned()
    ));
    let state = Arc::new(state);
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    set_before_generation_wait_hook(
        account_id,
        session,
        Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }),
    );

    let monitor_state = Arc::clone(&state);
    let monitor = tokio::spawn(async move { monitor_state.start_network().await });
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap())
        .await
        .unwrap();
    state.begin_network_generation();
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), monitor)
        .await
        .expect("registered generation change must wake stale monitor")
        .unwrap();

    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Recovering(identity) if identity.account_id() == account_id
    ));
    assert_eq!(state.network.lock().await.owner_kind(), Some("recovery"));
    state.shutdown_network().await;
    assert_eq!(state.network.lock().await.owner_kind(), None);
}

#[tokio::test]
async fn full_and_recovery_owners_cannot_coexist() {
    let config = DesktopNetworkConfig::local();
    let (_directory, state, identity) = ready_state(None).await;
    let mut network = DesktopNetwork::new(Some(config), 0);
    network
        .ensure_recovery_running(Arc::clone(&state.app), identity.account_id())
        .unwrap();

    assert!(matches!(
        network.ensure_running(Arc::clone(&state.app)).await,
        Err(hub_app::AccountNetworkSupervisorError::Stopped)
    ));
    assert_eq!(network.owner_kind(), Some("recovery"));
    assert!(!network.is_running());
    network.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
/// AP-4/T8: a staged marker whose peer governance is missing no longer holds the account:
/// activation leaves it for the full network, which then starts once.
async fn persisted_missing_governance_activates_and_starts_full_once() {
    let account_directory = tempfile::tempdir().unwrap();
    let initial = DesktopState::open_with_network(Some(account_directory.path()), None).unwrap();
    initial.create_account().await.unwrap();
    let staged = stage_missing_peer_governance(&initial, 141).await;
    drop(initial);

    let config = DesktopNetworkConfig::local();
    let state = Arc::new(
        DesktopState::open_with_network(Some(account_directory.path()), Some(config)).unwrap(),
    );
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Ready(identity) if identity.account_id() == staged.local_account
    ));
    assert!(
        state
            .app
            .store()
            .relationships()
            .load_staged_publication(staged.local_account, staged.packet_id)
            .unwrap()
            .is_some(),
        "the marker stays for the full network"
    );
    let starts = Arc::new(AtomicUsize::new(0));
    let hook_starts = Arc::clone(&starts);
    let session = state.network_generation_value.load(Ordering::Acquire) + 1;
    set_before_full_network_start_hook(
        staged.local_account,
        session,
        Box::new(move || {
            hook_starts.fetch_add(1, Ordering::SeqCst);
            true
        }),
    );

    let monitor_state = Arc::clone(&state);
    let monitor = tokio::spawn(async move { monitor_state.start_network().await });
    match tokio::time::timeout(Duration::from_secs(60), monitor).await {
        Ok(joined) => joined.unwrap(),
        Err(_) => panic!(
            "the account activates without the peer's governance: condition {:?}, owner {:?}",
            state.network_failure_code(),
            state.network.lock().await.owner_kind()
        ),
    };
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Ready(identity) if identity.account_id() == staged.local_account
    ));
    {
        let network = state.network.lock().await;
        assert_eq!(network.owner_kind(), Some("full"));
        assert!(network.is_running());
        assert!(network.authority_checkpoint().is_some());
    }
    state.shutdown_network().await;
    assert_eq!(state.network.lock().await.owner_kind(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
/// AP-4/T8: the marker left at activation completes once the peer's governance arrives, and
/// its account view is published then.
async fn persisted_missing_governance_completes_once_governance_arrives() {
    let account_directory = tempfile::tempdir().unwrap();
    let initial = DesktopState::open_with_network(Some(account_directory.path()), None).unwrap();
    initial.create_account().await.unwrap();
    let staged = stage_missing_peer_governance(&initial, 143).await;
    drop(initial);

    let state = DesktopState::open_with_network(Some(account_directory.path()), None).unwrap();
    assert!(matches!(
        *state.account.lock().unwrap(),
        StartupAccount::Ready(_)
    ));
    state
        .app
        .store()
        .peer_governance()
        .merge_verified_closure(
            staged.local_account,
            staged.sender_account,
            &staged.sender_governance,
        )
        .unwrap();

    let mut runtime = RelationshipPublicationRuntime::spawn(
        Arc::clone(&state.app),
        staged.local_account,
        RelationshipPublicationRuntimeConfig::default(),
    )
    .unwrap();
    let startup = runtime.wait_startup().await.unwrap();
    assert_eq!(startup.report.completed, 1);
    assert!(
        state
            .app
            .store()
            .relationships()
            .page_publications(staged.local_account, None, 128)
            .unwrap()
            .records
            .is_empty()
    );
    assert!(
        state
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(staged.local_account)
            .unwrap()
            .is_some()
    );
    runtime.shutdown().await.unwrap();
    state.shutdown_network().await;
}

#[test]
fn desktop_maps_hub_app_persisted_corrupt_evidence_fatal_variant_to_recovery_required() {
    let error = LocalAccountActivationError::RelationshipPublicationRecovery(Box::new(
        hub_app::RelationshipPublicationActivationRecoveryError::Fatal {
            packet_id: hub_core::ids::PacketId::from_bytes([199; 32]),
            error: "persisted relationship evidence is corrupt".to_owned(),
        },
    ));
    assert!(!activation_error_is_retryable(&error));
}

#[test]
fn deferred_core_fatal_disposition_remains_fatal_for_desktop() {
    let snapshot = RelationshipPublicationRuntimeSnapshot {
        trigger: hub_app::RelationshipPublicationRuntimeTrigger::Manual,
        report: hub_app::RelationshipPublicationRuntimeReport {
            deferred: 1,
            ..Default::default()
        },
        running: true,
        degraded: true,
        fatal: true,
        fatal_count: 1,
        disposition: hub_app::RelationshipPublicationRuntimeDisposition::Fatal,
        last_error: Some("persistent core fatal".to_owned()),
        pending_estimate: 1,
        last_sweep: None,
    };
    assert_eq!(snapshot.report.fatal, 0);
    assert_eq!(
        relationship_recovery_snapshot_state(&snapshot),
        RelationshipRecoverySnapshotState::Fatal
    );
}
