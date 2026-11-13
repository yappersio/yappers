// Every fixture here goes through `create_account` (`create_account_platform_user`),
// a real DPAPI-backed vault unlock - Windows-only exactly like the existing
// `joiner_pairing_lock_tests`/`network_operation_lock_tests` fixtures - so the
// whole file is gated the same way they are.
#![cfg(windows)]

//! Lock-extraction tests for `DesktopState::unlock_device_outside_operations`
//! (see `state/device_unlock.rs`): a parked device-vault unlock must never
//! hold `self.operations` - so queries keep progressing while a mutation or
//! query is parked at the unlock - and a binding that goes stale while
//! parked must be rejected before any mutation commits.

use std::{sync::Arc, sync::atomic::Ordering, time::Duration};

use tokio::time::timeout;

use super::{
    DesktopState, DesktopStateError, NetworkOperationTestGate, NetworkOperationTestGates,
    ScopedErrorKind,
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

/// Two reads hold the same shared side of `operations` and both finish.
#[tokio::test]
async fn reads_share_the_operations_lock() {
    let (_directory, state) = ready_state().await;
    let held = state.operations.read().await;
    timeout(SHORT_WAIT, async {
        let (first, second) = tokio::join!(state.scoped_list_spaces(), state.scoped_list_spaces());
        // An error result is fine; a timeout is the failure.
        let _ = (first, second);
    })
    .await
    .expect("two reads must share the operations lock");
    drop(held);
}

/// A read waits for an exclusive holder and finishes once it lets go.
#[tokio::test]
async fn a_read_waits_for_a_writer() {
    let (_directory, state) = ready_state().await;
    let held = state.operations.write().await;
    let read = state.scoped_list_spaces();
    tokio::pin!(read);
    assert!(
        timeout(Duration::from_millis(200), &mut read)
            .await
            .is_err(),
        "the read must not pass a held writer"
    );
    drop(held);
    timeout(SHORT_WAIT, read)
        .await
        .expect("the read must finish once the writer lets go")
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
async fn update_profile_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let gate = park_at_device_unlock_gate(&state).await;

        let profile_state = Arc::clone(&state);
        let update = tokio::spawn(async move {
            profile_state
                .update_profile("Ada".to_owned(), String::new(), String::new(), None, None)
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

/// Creates a scoped Space and channel with the device-unlock gate cleared,
/// returning `(space_id, channel_id)` in the string form the scoped commands
/// take.
async fn create_ready_space_channel(state: &DesktopState) -> (String, String) {
    let created = state
        .scoped_create_space("message space".to_owned())
        .await
        .unwrap();
    let created = serde_json::to_value(created).unwrap();
    let space_id = created["spaceId"].as_str().unwrap().to_owned();
    let created_channel = state
        .scoped_create_channel(
            space_id.clone(),
            "general".to_owned(),
            super::ScopedChannelAccessChoice::Open,
            None,
        )
        .await
        .unwrap();
    let created_channel = serde_json::to_value(created_channel).unwrap();
    let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();
    (space_id, channel_id)
}

#[tokio::test]
async fn scoped_channel_messages_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id) = create_ready_space_channel(&state).await;
        let gate = park_at_device_unlock_gate(&state).await;

        let query_state = Arc::clone(&state);
        let page = tokio::spawn(async move {
            query_state
                .scoped_channel_messages(space_id, channel_id, None, 10)
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("scoped_channel_messages must reach the device-unlock gate");

        // The channel read's own device unlock is parked at the gate;
        // unrelated account queries must still not wait behind it.
        assert_account_queries_progress(&state).await;
        assert!(!page.is_finished());

        gate.release();
        let page = timeout(COMMAND_WAIT, page)
            .await
            .expect("scoped_channel_messages must finish after gate release")
            .unwrap()
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 0);

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
    })
    .await
    .expect("scoped channel messages lock extraction test must not hang");
}

#[tokio::test]
async fn space_text_message_send_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id) = create_ready_space_channel(&state).await;

        let gate = park_at_device_unlock_gate(&state).await;

        let send_state = Arc::clone(&state);
        let send_space_id = space_id.clone();
        let send_channel_id = channel_id.clone();
        let send = tokio::spawn(async move {
            send_state
                .scoped_send_message(send_space_id, send_channel_id, "parked message".to_owned())
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("scoped_send_message must reach the device-unlock gate");

        // Unrelated account queries must not wait behind the parked send.
        assert_account_queries_progress(&state).await;
        assert!(!send.is_finished());

        gate.release();
        let sent = timeout(COMMAND_WAIT, send)
            .await
            .expect("scoped_send_message must finish after gate release")
            .unwrap()
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        assert!(sent["messageId"].as_str().is_some());

        // Reading the channel back unlocks the device too, so the gate goes
        // first.
        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(
            COMMAND_WAIT,
            state.scoped_channel_messages(space_id, channel_id, None, 10),
        )
        .await
        .expect("verification scoped_channel_messages must not wait at a device-unlock gate")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    })
    .await
    .expect("space text message send lock extraction test must not hang");
}

#[tokio::test]
async fn stale_space_text_message_send_after_shutdown_does_not_commit() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id) = create_ready_space_channel(&state).await;

        let gate = park_at_device_unlock_gate(&state).await;

        let send_state = Arc::clone(&state);
        let send_space_id = space_id.clone();
        let send_channel_id = channel_id.clone();
        let send = tokio::spawn(async move {
            send_state
                .scoped_send_message(send_space_id, send_channel_id, "stale message".to_owned())
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("scoped_send_message must reach the device-unlock gate");

        // Shutdown races the parked unlock; the binding captured before it
        // must be rejected once `self.operations` is reacquired, and the
        // message must never be persisted.
        state.shutting_down.store(true, Ordering::Release);
        gate.release();
        assert!(matches!(
            timeout(COMMAND_WAIT, send)
                .await
                .expect("stale scoped_send_message must finish")
                .unwrap(),
            Err(DesktopStateError::Scoped(ScopedErrorKind::Internal))
        ));

        // Reading the channel back unlocks the device, which a state that is
        // shutting down refuses, so the flag this test raised comes down
        // before the read.
        state.shutting_down.store(false, Ordering::Release);
        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(
            COMMAND_WAIT,
            state.scoped_channel_messages(space_id, channel_id, None, 10),
        )
        .await
        .expect("verification scoped_channel_messages must not hang")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 0);
    })
    .await
    .expect("stale space text message send test must not hang");
}
