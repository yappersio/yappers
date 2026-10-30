// Every fixture here goes through `create_account`/`import_account` (real
// DPAPI-backed vault calls), matching the other lock-extraction fixtures
// (`device_unlock_lock_tests`, `joiner_pairing_lock_tests`), so the whole
// file is gated the same way they are.
#![cfg(windows)]

//! Lock-extraction tests for the `account_lifecycle` reservation (see
//! `DesktopState::reserve_account_lifecycle` in `state.rs`): `create_account`,
//! `import_account`, `resume_account_backup`, and `confirm_account_backup`
//! each call a platform vault function that can block indefinitely on an OS
//! prompt (Secret Service / Keychain), so none of them may hold
//! `self.operations` while that call runs - unrelated queries must keep
//! progressing, a second lifecycle command (or a racing joiner-pairing
//! start) must see the same typed error it would see once the winner
//! commits, and shutdown must never wait for the parked call to resolve.

use std::{sync::Arc, time::Duration};

use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::EndpointMode;
use tokio::time::timeout;

use super::{
    AccountSnapshot, DesktopNetworkConfig, DesktopState, DesktopStateError,
    NetworkOperationTestGate, NetworkOperationTestGates, StartedJoinerPairing,
};

const SHORT_WAIT: Duration = Duration::from_secs(5);
const COMMAND_WAIT: Duration = Duration::from_secs(15);
const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// A fresh, uninitialized `DesktopState`; the returned directory owns the
/// vault/store files and must outlive the state.
fn fresh_state() -> (tempfile::TempDir, Arc<DesktopState>) {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    (directory, state)
}

/// A `DesktopState` with an already-created (backup-pending) account, and
/// the plaintext backup phrase used to create it.
async fn ready_state_with_backup_words() -> (tempfile::TempDir, Arc<DesktopState>, Vec<String>) {
    let (directory, state) = fresh_state();
    let created = state.create_account().await.unwrap();
    let phrase = created
        .backup_words
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    (directory, state, phrase)
}

async fn park_at_account_lifecycle_gate(state: &DesktopState) -> NetworkOperationTestGate {
    let gate = NetworkOperationTestGate::default();
    *state.account_lifecycle_gates.lock().await = NetworkOperationTestGates {
        before_network: Some(gate.clone()),
        before_commit: None,
    };
    gate
}

async fn clear_account_lifecycle_gates(state: &DesktopState) {
    *state.account_lifecycle_gates.lock().await = NetworkOperationTestGates::default();
}

/// Queries that need no account, independent of any account-lifecycle
/// command in flight.
async fn assert_pre_account_queries_progress(state: &DesktopState) {
    // Sync and takes no lock at all - trivially cannot wait, but exercises
    // the "pre-account read path" the task calls out explicitly.
    assert!(state.snapshot().is_ok());
    // Both take `self.operations` and fail (no ready account yet); only the
    // absence of a timeout matters here, matching the established
    // `joiner_pairing_lock_tests` pattern.
    let _ = timeout(SHORT_WAIT, state.recent_activity())
        .await
        .expect("recent_activity must not wait behind a parked account-lifecycle command");
    let _ = timeout(SHORT_WAIT, state.activity_page(None))
        .await
        .expect("activity_page must not wait behind a parked account-lifecycle command");
}

async fn start_mailbox() -> (
    tempfile::TempDir,
    MailboxService,
    hub_app::DefaultMailboxRoute,
) {
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    (mailbox_directory, mailbox, route)
}

/// A fresh, uninitialized, network-configured `DesktopState` (needed for
/// `prepare_joiner_pairing`: the configured local network keeps its endpoint on
/// loopback). The mailbox and its directory must outlive the state.
async fn networked_fresh_state() -> (
    tempfile::TempDir,
    MailboxService,
    tempfile::TempDir,
    Arc<DesktopState>,
) {
    let (mailbox_directory, mailbox, route) = start_mailbox().await;
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(
        DesktopState::open_with_network(
            Some(directory.path()),
            Some(DesktopNetworkConfig::local(route)),
        )
        .unwrap(),
    );
    (mailbox_directory, mailbox, directory, state)
}

/// Spawns the completion task for a successfully started fresh pairing so
/// `shutdown_network` has a normal `Active` pairing to cancel and drain
/// (matching `joiner_pairing_lock_tests::register_started`).
fn register_started(state: &Arc<DesktopState>, started: StartedJoinerPairing) {
    let StartedJoinerPairing {
        attempt_id,
        attempt,
        cancel,
        task_registration,
        ..
    } = started;
    let task_state = Arc::clone(state);
    let task = tokio::spawn(async move {
        let result = attempt.complete(cancel, |_| {}).await;
        task_state.finish_joiner_pairing(attempt_id, result).await;
    });
    task_registration.send(task).unwrap();
}

#[tokio::test]
async fn queries_progress_while_create_account_is_parked() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = fresh_state();
        let gate = park_at_account_lifecycle_gate(&state).await;

        let create_state = Arc::clone(&state);
        let create = tokio::spawn(async move { create_state.create_account().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_account must reach the account-lifecycle gate");

        // `operations` is free while the reservation waits at the gate: an
        // unrelated pre-account query completes instead of queueing behind
        // the parked vault call (the bug this slice fixes).
        assert_pre_account_queries_progress(&state).await;
        assert!(!create.is_finished());

        gate.release();
        let created = timeout(COMMAND_WAIT, create)
            .await
            .expect("create_account must finish after gate release")
            .unwrap()
            .unwrap();
        assert_eq!(created.snapshot.revision, 1);
        assert!(matches!(
            created.snapshot.account,
            AccountSnapshot::Ready(_)
        ));
        assert_eq!(created.backup_words.split_whitespace().count(), 12);

        clear_account_lifecycle_gates(&state).await;
    })
    .await
    .expect("queries-progress-during-create test must not hang");
}

#[tokio::test]
async fn second_create_account_during_parked_create_reports_account_exists() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = fresh_state();
        let gate = park_at_account_lifecycle_gate(&state).await;

        let create_state = Arc::clone(&state);
        let create = tokio::spawn(async move { create_state.create_account().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_account must reach the account-lifecycle gate");

        assert!(matches!(
            timeout(SHORT_WAIT, state.create_account())
                .await
                .expect("second create_account must not wait for the parked first one"),
            Err(DesktopStateError::AccountExists)
        ));
        assert!(!create.is_finished());

        gate.release();
        let created = timeout(COMMAND_WAIT, create)
            .await
            .expect("create_account must finish after gate release")
            .unwrap()
            .unwrap();
        assert_eq!(created.snapshot.revision, 1);

        // Exactly one account exists: a third call (well after commit) still
        // reports `AccountExists`, never a second successful creation.
        assert!(matches!(
            state.create_account().await,
            Err(DesktopStateError::AccountExists)
        ));

        clear_account_lifecycle_gates(&state).await;
    })
    .await
    .expect("second-create-during-parked-create test must not hang");
}

#[tokio::test]
async fn joiner_pairing_start_during_parked_create_reports_account_exists() {
    timeout(Duration::from_secs(30), async {
        let (_mailbox_directory, mailbox, _directory, state) = networked_fresh_state().await;
        let gate = park_at_account_lifecycle_gate(&state).await;

        let create_state = Arc::clone(&state);
        let create = tokio::spawn(async move { create_state.create_account().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_account must reach the account-lifecycle gate");

        assert!(matches!(
            timeout(SHORT_WAIT, state.prepare_joiner_pairing())
                .await
                .expect("prepare_joiner_pairing must not wait for the parked create"),
            Err(DesktopStateError::AccountExists)
        ));
        assert!(!create.is_finished());

        gate.release();
        let created = timeout(COMMAND_WAIT, create)
            .await
            .expect("create_account must finish after gate release")
            .unwrap()
            .unwrap();
        assert_eq!(created.snapshot.revision, 1);

        clear_account_lifecycle_gates(&state).await;
        assert!(state.shutdown_network().await.is_clean());
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("joiner-pairing-start-during-parked-create test must not hang");
}

#[tokio::test]
async fn create_account_during_parked_joiner_pairing_start_reports_pairing_in_progress() {
    timeout(Duration::from_secs(30), async {
        let (_mailbox_directory, mailbox, _directory, state) = networked_fresh_state().await;
        let gate = NetworkOperationTestGate::default();
        *state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(gate.clone()),
            before_commit: None,
        };

        let pairing_state = Arc::clone(&state);
        let prepare = tokio::spawn(async move { pairing_state.prepare_joiner_pairing().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("prepare_joiner_pairing must reach its network gate");

        assert!(matches!(
            timeout(SHORT_WAIT, state.create_account())
                .await
                .expect("create_account must not wait for the parked pairing start"),
            Err(DesktopStateError::PairingInProgress)
        ));
        assert!(!prepare.is_finished());

        gate.release();
        let started = timeout(COMMAND_WAIT, prepare)
            .await
            .expect("prepare_joiner_pairing must finish after gate release")
            .unwrap()
            .unwrap();

        *state.joiner_pairing_start_gates.lock().await = NetworkOperationTestGates::default();
        register_started(&state, started);
        assert!(state.shutdown_network().await.is_clean());
        mailbox.shutdown().await.unwrap();
    })
    .await
    .expect("create-during-parked-joiner-pairing-start test must not hang");
}

#[tokio::test]
async fn queries_progress_while_import_account_is_parked() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = fresh_state();
        let gate = park_at_account_lifecycle_gate(&state).await;

        let import_state = Arc::clone(&state);
        let import =
            tokio::spawn(async move { import_state.import_account(MNEMONIC.to_owned()).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("import_account must reach the account-lifecycle gate");

        assert_pre_account_queries_progress(&state).await;
        assert!(!import.is_finished());

        gate.release();
        let imported = timeout(COMMAND_WAIT, import)
            .await
            .expect("import_account must finish after gate release")
            .unwrap()
            .unwrap();
        assert_eq!(imported.revision, 1);
        assert!(matches!(
            imported.account,
            AccountSnapshot::RecoveryRequired {
                restore_status: Some(_),
                ..
            }
        ));
        assert!(state.app.store().local_identity().unwrap().is_none());
        assert!(state.app.account_restore_status().unwrap().is_some());

        clear_account_lifecycle_gates(&state).await;
    })
    .await
    .expect("queries-progress-during-import test must not hang");
}

#[tokio::test]
async fn queries_progress_while_confirm_account_backup_is_parked() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state, phrase) = ready_state_with_backup_words().await;
        let verified = hub_app::BACKUP_VERIFICATION_POSITIONS
            .map(|position| phrase[position].clone())
            .to_vec();

        let gate = park_at_account_lifecycle_gate(&state).await;
        let confirm_state = Arc::clone(&state);
        let confirm =
            tokio::spawn(async move { confirm_state.confirm_account_backup(verified).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("confirm_account_backup must reach the account-lifecycle gate");

        // The account is already `Ready` (created ahead of the gate), so the
        // richer, account-requiring queries can be used here too.
        assert!(state.snapshot().is_ok());
        let _ = timeout(SHORT_WAIT, state.recent_activity())
            .await
            .expect("recent_activity must not wait behind a parked confirm")
            .unwrap();
        assert!(!confirm.is_finished());

        gate.release();
        let confirmed = timeout(COMMAND_WAIT, confirm)
            .await
            .expect("confirm_account_backup must finish after gate release")
            .unwrap()
            .unwrap();
        let AccountSnapshot::Ready(ready) = confirmed.account else {
            panic!("confirmed account should be ready");
        };
        assert!(!ready.backup_pending);

        clear_account_lifecycle_gates(&state).await;
    })
    .await
    .expect("queries-progress-during-confirm test must not hang");
}

#[tokio::test]
async fn shutdown_during_parked_create_account_completes_without_waiting_and_persists() {
    timeout(Duration::from_secs(30), async {
        let (directory, state) = fresh_state();
        let gate = park_at_account_lifecycle_gate(&state).await;

        let create_state = Arc::clone(&state);
        let create = tokio::spawn(async move { create_state.create_account().await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_account must reach the account-lifecycle gate");

        // Shutdown must not wait for the parked vault call: unlike joiner
        // pairing's `Starting` reservation (bounded, since an in-flight
        // network endpoint must not be left uncoordinated across restarts),
        // this is exactly the call that can block indefinitely on an OS
        // prompt, so making shutdown wait for it would reintroduce the hang
        // this slice fixes. Shutdown only needs its own short `operations`
        // acquisitions, which `create_account` released before parking.
        let shutdown_state = Arc::clone(&state);
        let shutdown = tokio::spawn(async move { shutdown_state.shutdown_network().await });
        let outcome = timeout(COMMAND_WAIT, shutdown)
            .await
            .expect("shutdown must complete without waiting for the parked create_account")
            .unwrap();
        assert!(outcome.is_clean());

        // The parked create_account is still outstanding; release it. Its
        // vault/store write is durable regardless of the race, and it still
        // completes its in-memory projection - see the comment in
        // `create_account` - but the load-bearing assertion here is the
        // persisted state below, not this call's own return value.
        gate.release();
        let _ = timeout(COMMAND_WAIT, create)
            .await
            .expect("parked create_account must resolve after shutdown began");

        clear_account_lifecycle_gates(&state).await;
        drop(state);

        let reopened = DesktopState::open(Some(directory.path())).unwrap();
        let snapshot = reopened.snapshot().unwrap();
        assert!(matches!(snapshot.account, AccountSnapshot::Ready(_)));
    })
    .await
    .expect("shutdown-during-parked-create test must not hang");
}
