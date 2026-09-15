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
    SpaceJoinPolicy, SpaceMessageActionInput, SpaceVisibility,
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

/// Creates a space and channel with the device-unlock gate cleared, returning
/// `(space_id, channel_id, room_revision)` decoded from the JSON responses
/// (the response types are private to `state::rooms`, so tests outside that
/// module go through `serde_json::to_value` rather than field access).
async fn create_ready_space_channel(state: &DesktopState) -> (String, String, String) {
    let space = state
        .create_space(
            "message space".to_owned(),
            SpaceVisibility::Unlisted,
            SpaceJoinPolicy::Open,
        )
        .await
        .unwrap();
    let space = serde_json::to_value(space).unwrap();
    let space_id = space["spaceId"].as_str().unwrap().to_owned();
    let channel = state
        .create_space_channel(space_id.clone(), "general".to_owned(), None, 1)
        .await
        .unwrap();
    let channel = serde_json::to_value(channel).unwrap();
    let channel_id = channel["channel"]["channelId"].as_str().unwrap().to_owned();
    let room_revision = channel["roomRevision"].as_str().unwrap().to_owned();
    (space_id, channel_id, room_revision)
}

#[tokio::test]
async fn space_text_message_send_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, room_revision) = create_ready_space_channel(&state).await;

        let gate = park_at_device_unlock_gate(&state).await;

        let send_state = Arc::clone(&state);
        let send_space_id = space_id.clone();
        let send_channel_id = channel_id.clone();
        let send = tokio::spawn(async move {
            send_state
                .send_space_message(
                    send_space_id,
                    send_channel_id,
                    room_revision,
                    Some("parked message".to_owned()),
                    Vec::new(),
                    None,
                )
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("send_space_message must reach the device-unlock gate");

        // Unrelated account queries must not wait behind the parked send.
        assert_account_queries_progress(&state).await;
        assert!(!send.is_finished());

        gate.release();
        let sent = timeout(COMMAND_WAIT, send)
            .await
            .expect("send_space_message must finish after gate release")
            .unwrap()
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        assert!(sent["messageId"].as_str().is_some());

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(
            COMMAND_WAIT,
            state.space_messages(space_id, channel_id, None, 10),
        )
        .await
        .expect("verification space_messages must not wait at a device-unlock gate")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    })
    .await
    .expect("space text message send lock extraction test must not hang");
}

#[tokio::test]
async fn apply_space_message_action_releases_operations_during_device_unlock() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, room_revision) = create_ready_space_channel(&state).await;

        let sent = state
            .send_space_message(
                space_id.clone(),
                channel_id.clone(),
                room_revision,
                Some("to be deleted".to_owned()),
                Vec::new(),
                None,
            )
            .await
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        let message_id = sent["messageId"].as_str().unwrap().to_owned();
        let message_room_revision = sent["roomRevision"].as_str().unwrap().to_owned();

        let gate = park_at_device_unlock_gate(&state).await;

        let action_state = Arc::clone(&state);
        let action_space_id = space_id.clone();
        let action_channel_id = channel_id.clone();
        let action_message_id = message_id.clone();
        let action = tokio::spawn(async move {
            action_state
                .apply_space_message_action(
                    action_space_id,
                    action_channel_id,
                    action_message_id,
                    message_room_revision,
                    SpaceMessageActionInput::Delete {},
                )
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("apply_space_message_action must reach the device-unlock gate");

        // Unrelated account queries must not wait behind the parked action.
        assert_account_queries_progress(&state).await;
        assert!(!action.is_finished());

        gate.release();
        let applied = timeout(COMMAND_WAIT, action)
            .await
            .expect("apply_space_message_action must finish after gate release")
            .unwrap()
            .unwrap();
        let applied = serde_json::to_value(applied).unwrap();
        assert_eq!(applied["messageId"].as_str().unwrap(), message_id.as_str());

        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(
            COMMAND_WAIT,
            state.space_messages(space_id, channel_id, None, 10),
        )
        .await
        .expect("verification space_messages must not wait at a device-unlock gate")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        let messages = page["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["messageId"].as_str().unwrap(),
            message_id.as_str()
        );
        assert_eq!(messages[0]["deleted"].as_bool(), Some(true));
    })
    .await
    .expect("apply space message action lock extraction test must not hang");
}

#[tokio::test]
async fn stale_space_text_message_send_after_shutdown_does_not_commit() {
    timeout(Duration::from_secs(30), async {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, room_revision) = create_ready_space_channel(&state).await;

        let gate = park_at_device_unlock_gate(&state).await;

        let send_state = Arc::clone(&state);
        let send_space_id = space_id.clone();
        let send_channel_id = channel_id.clone();
        let send = tokio::spawn(async move {
            send_state
                .send_space_message(
                    send_space_id,
                    send_channel_id,
                    room_revision,
                    Some("stale message".to_owned()),
                    Vec::new(),
                    None,
                )
                .await
        });
        timeout(SHORT_WAIT, gate.wait_until_entered())
            .await
            .expect("send_space_message must reach the device-unlock gate");

        // Shutdown races the parked unlock; the binding captured before it
        // must be rejected once `self.operations` is reacquired inside
        // `author_space_message_with_authority_retry`, and the message must
        // never be persisted.
        state.shutting_down.store(true, Ordering::Release);
        gate.release();
        assert!(matches!(
            timeout(COMMAND_WAIT, send)
                .await
                .expect("stale send_space_message must finish")
                .unwrap(),
            Err(DesktopStateError::SpaceAuthorityUnavailable)
        ));

        // `space_messages` never unlocks the device, so it does not need the
        // gate cleared, but reset it anyway for hygiene between tests.
        *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
        let page = timeout(
            COMMAND_WAIT,
            state.space_messages(space_id, channel_id, None, 10),
        )
        .await
        .expect("verification space_messages must not hang")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 0);
    })
    .await
    .expect("stale space text message send test must not hang");
}
