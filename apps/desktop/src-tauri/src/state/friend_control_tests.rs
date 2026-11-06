#![cfg(windows)]

use std::{sync::Arc, time::Duration};

use hub_net::EndpointMode;

use super::{
    AccountSnapshot, DesktopState, DesktopStateError, NetworkOperationTestGate,
    NetworkOperationTestGates, friendship::FriendDeliveryPathSnapshot,
};

const ACCOUNT_A_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const ACCOUNT_B_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
pub(super) const SHORT_WAIT: Duration = Duration::from_secs(5);
pub(super) const COMMAND_WAIT: Duration = Duration::from_secs(15);

pub(super) struct FriendPair {
    mailbox: super::mailbox_test_support::Mailbox,
    _directory_a: tempfile::TempDir,
    _directory_b: tempfile::TempDir,
    pub(super) state_a: Arc<DesktopState>,
    pub(super) state_b: Arc<DesktopState>,
    pub(super) account_a_id: String,
    pub(super) account_b_id: String,
    pub(super) friend_invite_b: String,
}

impl FriendPair {
    pub(super) async fn open() -> Self {
        let mailbox = super::mailbox_test_support::Mailbox::new().await;
        let directory_a = tempfile::tempdir().unwrap();
        let directory_b = tempfile::tempdir().unwrap();
        let state_a = Arc::new(
            DesktopState::open_runtime_with_options(
                Some(directory_a.path()),
                false,
                EndpointMode::LocalOnly,
                Default::default(),
            )
            .await
            .unwrap(),
        );
        let state_b = Arc::new(
            DesktopState::open_runtime_with_options(
                Some(directory_b.path()),
                false,
                EndpointMode::LocalOnly,
                Default::default(),
            )
            .await
            .unwrap(),
        );
        mailbox.configure(&state_a).await;
        mailbox.configure(&state_b).await;
        let imported_a = state_a
            .create_seeded_account_fixture(ACCOUNT_A_MNEMONIC.to_owned())
            .await
            .unwrap();
        let AccountSnapshot::Ready(account_a) = imported_a.account else {
            panic!("account A should be ready");
        };
        let _ = state_b
            .create_seeded_account_fixture(ACCOUNT_B_MNEMONIC.to_owned())
            .await
            .unwrap();
        state_a.start_network().await.unwrap();
        state_b.start_network().await.unwrap();
        let published_b = tokio::time::timeout(COMMAND_WAIT, async {
            loop {
                match state_b.prepare_friend_invite().await {
                    Ok(published) => break published,
                    Err(DesktopStateError::FriendInvitePreparation) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(error) => panic!("initial friend invite failed: {error:?}"),
                }
            }
        })
        .await
        .expect("initial current mailbox publication must finish");
        let AccountSnapshot::Ready(account_b) = published_b.account else {
            panic!("account B should be ready");
        };

        Self {
            mailbox,
            _directory_a: directory_a,
            _directory_b: directory_b,
            state_a,
            state_b,
            account_a_id: account_a.account_id,
            account_b_id: account_b.account_id,
            friend_invite_b: account_b.friend_invite.unwrap(),
        }
    }

    pub(super) async fn shutdown(self) {
        *self.state_a.friend_control_gates.lock().await = NetworkOperationTestGates::default();
        *self.state_b.friend_control_gates.lock().await = NetworkOperationTestGates::default();
        assert!(
            tokio::time::timeout(COMMAND_WAIT, self.state_a.shutdown_network())
                .await
                .expect("account A network shutdown must finish")
                .is_clean()
        );
        assert!(
            tokio::time::timeout(COMMAND_WAIT, self.state_b.shutdown_network())
                .await
                .expect("account B network shutdown must finish")
                .is_clean()
        );
        self.mailbox.shutdown().await;
    }
}

pub(super) async fn assert_operations_queries_progress(
    state: &DesktopState,
    peer_account_id: &str,
) {
    tokio::time::timeout(SHORT_WAIT, state.recent_activity())
        .await
        .expect("recent activity must not wait for friend network work")
        .unwrap();
    tokio::time::timeout(
        SHORT_WAIT,
        state.conversation_page(peer_account_id.to_owned(), None),
    )
    .await
    .expect("conversation query must not wait for friend network work")
    .unwrap();
}

pub(super) fn assert_contact_state(state: &DesktopState, expected: &str) {
    let AccountSnapshot::Ready(account) = state.snapshot().unwrap().account else {
        panic!("friend command account should remain ready");
    };
    assert_eq!(
        serde_json::to_value(account).unwrap()["contacts"][0]["state"],
        expected
    );
}

/// CF3 removes an exactly retired pair from the live projection, while
/// retaining the original private IGNORE authority for idempotent replay.
pub(super) async fn assert_retired_ignored(state: &DesktopState, peer: &str, request: &str) {
    let peer =
        hub_core::ids::AccountId::from_bytes(super::scoped_spaces::decode_hex_32(peer).unwrap());
    let request = super::parse_request_id(request).unwrap();
    let identity = state.app.store().local_identity().unwrap().unwrap();
    assert!(
        state
            .app
            .store()
            .relationships()
            .peer_is_retired(identity.account_id(), peer)
            .unwrap()
    );
    let AccountSnapshot::Ready(account) = state.snapshot().unwrap().account else {
        panic!("friend command account should remain ready");
    };
    assert!(
        serde_json::to_value(account).unwrap()["contacts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let device = state.app.unlock_local_device_platform_user().await.unwrap();
    let outcome = state
        .app
        .friend_private_decisions()
        .ignore(device.signing_device(), peer, request, 1)
        .unwrap();
    assert_eq!(outcome.peer_account, peer);
    assert_eq!(outcome.kind, hub_app::FriendPrivateDecisionKind::Ignored);
    assert_eq!(
        outcome.write,
        hub_app::FriendPrivateDecisionWrite::AlreadyApplied
    );
}

#[tokio::test]
async fn friend_request_and_accept_release_operations_during_network_work() {
    let pair = FriendPair::open().await;
    tokio::time::timeout(Duration::from_secs(60), async {
        let request_gate = NetworkOperationTestGate::default();
        *pair.state_a.friend_control_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(request_gate.clone()),
            before_commit: None,
        };
        let request_state = Arc::clone(&pair.state_a);
        let friend_invite = pair.friend_invite_b.clone();
        let request = tokio::spawn(async move {
            request_state
                .request_friend(friend_invite, "Account A".to_owned())
                .await
        });
        tokio::time::timeout(SHORT_WAIT, request_gate.wait_until_entered())
            .await
            .expect("friend request must reach its network gate");
        assert_operations_queries_progress(&pair.state_a, &pair.account_b_id).await;
        assert!(!request.is_finished());
        request_gate.release();
        let requested = tokio::time::timeout(COMMAND_WAIT, request)
            .await
            .expect("friend request must finish after gate release")
            .unwrap()
            .unwrap();
        // Test 0.0.1 #52: a request that reached the friend's device or a mailbox is not
        // queued on this device.
        assert!(matches!(
            requested.delivery_path,
            FriendDeliveryPathSnapshot::DirectDelivered
                | FriendDeliveryPathSnapshot::MailboxSubmitted
                | FriendDeliveryPathSnapshot::Deferred
                | FriendDeliveryPathSnapshot::DirectOnly
        ));
        assert!(!requested.receipt_verified);
        assert_eq!(
            requested.outbox_pending,
            matches!(
                requested.delivery_path,
                FriendDeliveryPathSnapshot::Deferred | FriendDeliveryPathSnapshot::DirectOnly
            )
        );
        assert!(requested.delivery_id.is_none());
        assert!(requested.packet_id.is_none());
        assert_eq!(
            super::mailbox_test_support::wait_pending_request(&pair.state_b).await,
            requested.request_id
        );
        assert_contact_state(&pair.state_b, "pending");

        let accept_gate = NetworkOperationTestGate::default();
        *pair.state_b.friend_control_gates.lock().await = NetworkOperationTestGates {
            before_network: Some(accept_gate.clone()),
            before_commit: None,
        };
        let accept_state = Arc::clone(&pair.state_b);
        let request_id = requested.request_id.clone();
        let accept = tokio::spawn(async move { accept_state.accept_contact(request_id).await });
        tokio::time::timeout(SHORT_WAIT, accept_gate.wait_until_entered())
            .await
            .expect("friend acceptance must reach its network gate");
        assert_operations_queries_progress(&pair.state_b, &pair.account_a_id).await;
        assert!(!accept.is_finished());
        accept_gate.release();
        let accepted = tokio::time::timeout(COMMAND_WAIT, accept)
            .await
            .expect("friend acceptance must finish after gate release")
            .unwrap()
            .unwrap();
        let direct = matches!(
            accepted.delivery_path,
            FriendDeliveryPathSnapshot::DirectReceipt
        );
        assert!(direct || matches!(accepted.delivery_path, FriendDeliveryPathSnapshot::Deferred));
        assert_eq!(accepted.receipt_verified, direct);
        assert_eq!(accepted.outbox_pending, !direct);
        let AccountSnapshot::Ready(account) = &accepted.snapshot.account else {
            panic!("friend command account should remain ready");
        };
        assert_eq!(account.account_id, pair.account_b_id);
        assert_eq!(accepted.request_id, requested.request_id);
        super::mailbox_test_support::wait_accepted(&pair.state_a).await;
        assert_contact_state(&pair.state_a, "accepted");
        assert_contact_state(&pair.state_b, "accepted");

        pair.shutdown().await;
    })
    .await
    .expect("friend control lock extraction test must not hang");
}

#[tokio::test]
async fn stale_friend_request_and_accept_results_do_not_publish_state() {
    let pair = FriendPair::open().await;
    tokio::time::timeout(Duration::from_secs(60), async {
        let request_gate = NetworkOperationTestGate::default();
        *pair.state_a.friend_control_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(request_gate.clone()),
        };
        let request_state = Arc::clone(&pair.state_a);
        let friend_invite = pair.friend_invite_b.clone();
        let request = tokio::spawn(async move {
            request_state
                .request_friend(friend_invite, "Account A".to_owned())
                .await
        });
        tokio::time::timeout(COMMAND_WAIT, request_gate.wait_until_entered())
            .await
            .expect("friend request must reach its commit gate");
        let request_operation = pair.state_a.operations.lock().await;
        pair.state_a.begin_network_generation();
        let request_revision = pair.state_a.revision();
        let request_condition = pair.state_a.network_diagnostic_condition();
        request_gate.release();
        assert!(!request.is_finished());
        drop(request_operation);
        assert!(matches!(
            tokio::time::timeout(COMMAND_WAIT, request)
                .await
                .expect("stale friend request must finish")
                .unwrap(),
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
        assert_eq!(pair.state_a.revision(), request_revision);
        assert_eq!(
            pair.state_a.network_diagnostic_condition(),
            request_condition
        );
        let request_id = super::mailbox_test_support::wait_pending_request(&pair.state_b).await;
        let accept_gate = NetworkOperationTestGate::default();
        *pair.state_b.friend_control_gates.lock().await = NetworkOperationTestGates {
            before_network: None,
            before_commit: Some(accept_gate.clone()),
        };
        let accept_state = Arc::clone(&pair.state_b);
        let accept = tokio::spawn(async move { accept_state.accept_contact(request_id).await });
        tokio::time::timeout(COMMAND_WAIT, accept_gate.wait_until_entered())
            .await
            .expect("friend acceptance must reach its commit gate");
        super::mailbox_test_support::wait_accepted(&pair.state_a).await;
        assert_contact_state(&pair.state_a, "accepted");
        assert_contact_state(&pair.state_b, "accepted");
        let accept_operation = pair.state_b.operations.lock().await;
        pair.state_b.begin_network_generation();
        let accept_revision = pair.state_b.revision();
        let accept_condition = pair.state_b.network_diagnostic_condition();
        accept_gate.release();
        assert!(!accept.is_finished());
        drop(accept_operation);
        assert!(matches!(
            tokio::time::timeout(COMMAND_WAIT, accept)
                .await
                .expect("stale friend acceptance must finish")
                .unwrap(),
            Err(DesktopStateError::FriendNetworkUnavailable)
        ));
        assert_eq!(pair.state_b.revision(), accept_revision);
        assert_eq!(
            pair.state_b.network_diagnostic_condition(),
            accept_condition
        );
        pair.shutdown().await;
    })
    .await
    .expect("friend control stale-result test must not hang");
}
