// Every fixture here goes through `create_account` (`create_account_platform_user`),
// a real DPAPI-backed vault unlock - Windows-only exactly like the existing
// `joiner_pairing_lock_tests`/`network_operation_lock_tests` fixtures - so the
// whole file is gated the same way they are.
#![cfg(windows)]

//! Lock-extraction tests for `DesktopState::unlock_device_outside_operations`
//! (see `state/device_unlock.rs`): a parked device-vault unlock must never
//! hold `self.operations` (or, for room mutations, the room write guard,
//! which also holds `self.operations`) - so queries keep progressing while a
//! mutation or query is parked at the unlock - and a binding that goes stale
//! while parked must be rejected before any mutation commits.

use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

use tokio::time::timeout;

use super::{
    DesktopState, DesktopStateError, NetworkOperationTestGate, NetworkOperationTestGates,
    SpaceJoinPolicy, SpaceVisibility,
};

const SHORT_WAIT: Duration = Duration::from_secs(5);
const COMMAND_WAIT: Duration = Duration::from_secs(15);

/// The returned directory owns the vault and store files and must outlive the
/// state; dropping it deletes them and every later device unlock fails.
async fn ready_state() -> (tempfile::TempDir, Arc<DesktopState>) {
    let directory = tempfile::tempdir().unwrap();
    let state = Arc::new(DesktopState::open(Some(directory.path())).unwrap());
    state.create_account().await.unwrap();
    (directory, state)
}

/// Queries that only need a short `self.operations` acquisition, independent
/// of any space or peer conversation.
async fn assert_account_queries_progress(state: &DesktopState) {
    timeout(SHORT_WAIT, state.recent_activity())
        .await
        .expect("recent activity must not wait behind a parked device unlock")
        .unwrap();
    timeout(SHORT_WAIT, state.activity_page(None))
        .await
        .expect("activity page must not wait behind a parked device unlock")
        .unwrap();
}

async fn park_at_device_unlock_gate(state: &DesktopState) -> NetworkOperationTestGate {
    let gate = NetworkOperationTestGate::default();
    *state.device_unlock_gates.lock().await = NetworkOperationTestGates {
        before_network: Some(gate.clone()),
        before_commit: None,
    };
    gate
}

#[tokio::test]
async fn space_mutation_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let mutate_state = Arc::clone(&state);
        let create = tokio::spawn(async move {
            mutate_state
                .create_space(
                    "parked space".to_owned(),
                    SpaceVisibility::Unlisted,
                    SpaceJoinPolicy::Open,
                )
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_space must reach the device-unlock gate");

        // Unrelated account queries must not wait behind the parked mutation.
        assert_account_queries_progress(&state).await;
        assert!(!create.is_finished());

        gate.release();
        let created = timeout(COMMAND_WAIT, create)
            .await
            .expect("create_space must finish after gate release")
            .unwrap()
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        assert!(created["spaceId"].as_str().is_some());

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
    })
    .await
    .expect("space mutation lock extraction test must not hang");
}

#[tokio::test]
async fn conversation_page_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let query_state = Arc::clone(&state);
        let peer_account_id = "00".repeat(32);
        let page =
            tokio::spawn(async move { query_state.conversation_page(peer_account_id, None).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("conversation_page must reach the device-unlock gate");

        assert_account_queries_progress(&state).await;
        assert!(!page.is_finished());

        gate.release();
        timeout(COMMAND_WAIT, page)
            .await
            .expect("conversation_page must finish after gate release")
            .unwrap()
            .unwrap();

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
    })
    .await
    .expect("conversation page lock extraction test must not hang");
}

#[tokio::test]
async fn stale_space_mutation_after_shutdown_does_not_commit() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let mutate_state = Arc::clone(&state);
        let create = tokio::spawn(async move {
            mutate_state
                .create_space(
                    "stale space".to_owned(),
                    SpaceVisibility::Unlisted,
                    SpaceJoinPolicy::Open,
                )
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("create_space must reach the device-unlock gate");

        // Shutdown races the parked unlock; the binding captured before it
        // must be rejected once `self.operations` (via the room mutation
        // guard) is reacquired, and the room mutation must never commit.
        state.shutting_down.store(true, Ordering::Release);
        gate.release();
        assert!(matches!(
            timeout(COMMAND_WAIT, create)
                .await
                .expect("stale create_space must finish")
                .unwrap(),
            Err(DesktopStateError::SpaceAuthorityUnavailable)
        ));

        // The verification query unlocks the device too; clear the gate so it
        // does not park at the already-released gate a second time.
        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(COMMAND_WAIT, state.spaces_page(None, 10))
            .await
            .expect("verification spaces_page must not wait at a device-unlock gate")
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["spaces"].as_array().unwrap().len(), 0);
    })
    .await
    .expect("stale space mutation test must not hang");
}

#[tokio::test]
async fn update_profile_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let profile_state = Arc::clone(&state);
        let update = tokio::spawn(async move {
            profile_state
                .update_profile("Ada".to_owned(), String::new(), String::new())
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("update_profile must reach the device-unlock gate");

        assert_account_queries_progress(&state).await;
        assert!(!update.is_finished());

        gate.release();
        timeout(COMMAND_WAIT, update)
            .await
            .expect("update_profile must finish after gate release")
            .unwrap()
            .unwrap();

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
    })
    .await
    .expect("update profile lock extraction test must not hang");
}

#[tokio::test]
async fn spaces_page_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let query_state = Arc::clone(&state);
        let page = tokio::spawn(async move { query_state.spaces_page(None, 10).await });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("spaces_page must reach the device-unlock gate");

        // spaces_page's own device unlock is parked at the gate; unrelated
        // account queries must still not wait behind it.
        assert_account_queries_progress(&state).await;
        assert!(!page.is_finished());

        gate.release();
        let page = timeout(COMMAND_WAIT, page)
            .await
            .expect("spaces_page must finish after gate release")
            .unwrap()
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["spaces"].as_array().unwrap().len(), 0);

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
    })
    .await
    .expect("spaces page lock extraction test must not hang");
}
