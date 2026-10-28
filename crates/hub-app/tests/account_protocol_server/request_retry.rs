//! Lost completion retries exact R, and blocking removes its live route without receipt evidence.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use std::sync::atomic::AtomicUsize;
#[path = "../support/current_account.rs"]
#[allow(
    dead_code,
    reason = "shared real-account fixture also serves discovery/restart tests"
)]
mod accounts;
#[path = "../support/request_admission.rs"]
mod admission;
#[path = "../../src/friend_test_support/setup.rs"]
#[allow(
    dead_code,
    reason = "shared setup also serves discovery evolution fixtures"
)]
mod setup;

struct DropFirstCompletion {
    inner: FriendRequestIngress,
    drop_next: AtomicBool,
    staged: Arc<AtomicUsize>,
}
impl std::fmt::Debug for DropFirstCompletion {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("DropFirstCompletion")
            .finish_non_exhaustive()
    }
}
impl FriendRequestService for DropFirstCompletion {
    async fn stage_request(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::friend::FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        self.inner.stage_request(peer, body).await?;
        self.staged.fetch_add(1, Ordering::AcqRel);
        if self.drop_next.swap(false, Ordering::AcqRel) {
            return Err(FriendRequestServiceError::Rejected(
                "injected lost empty completion",
            ));
        }
        Ok(())
    }
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> Result<PreparedFriendReceipt, FriendRequestServiceError> {
        self.inner.handle(peer, body, authority).await
    }
}

#[tokio::test]
async fn live_reconcile_retries_staged_r_and_removes_a_blocked_peer() {
    const ALICE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const BOB: &str = "legal winner thank year wave sausage worth useful legal winner thank yellow";
    let sender_owner = accounts::Account::new(ALICE, 11);
    let receiver_owner = accounts::Account::new(BOB, 22);
    sender_owner.knows(&receiver_owner);
    receiver_owner.knows(&sender_owner);
    let sender = Arc::clone(&sender_owner.app);
    let receiver = Arc::clone(&receiver_owner.app);
    let sender_identity = sender.store().local_identity().unwrap().unwrap();
    let receiver_identity = receiver.store().local_identity().unwrap().unwrap();
    let password = hub_crypto::VaultPassword::new("current-first-contact-fixture");
    sender
        .unlock_app_password(
            hub_crypto::VaultPassword::new("current-first-contact-fixture"),
            now_ms(),
        )
        .await
        .unwrap();
    let receiver_node = receiver
        .unlock_local_device_password(&password, now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let sender_node = sender
        .unlock_local_device_password(&password, now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let sender_device = sender_node.shared_signing_device();
    let receiver_device = receiver_node.shared_signing_device();
    let sender_ops = sender_owner.operations.clone();
    let sender_card = sender_node
        .prepare_local_hub_card(&sender, now_ms())
        .unwrap();
    let receiver_card = receiver_node
        .prepare_local_hub_card(&receiver, now_ms())
        .unwrap();
    let staged = Arc::new(AtomicUsize::new(0));
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&receiver),
        Arc::clone(&receiver_device),
        receiver
            .current_manifest_authority(receiver_identity.account_id())
            .unwrap(),
    )
    .unwrap();
    let receiver_router = HubRouterBuilder::new(receiver_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(DropFirstCompletion {
                inner: ingress,
                drop_next: AtomicBool::new(true),
                staged: Arc::clone(&staged),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    sender_node.shutdown().await;
    let mut supervisor =
        AccountNetworkSupervisor::start(Arc::clone(&sender), EndpointMode::LocalOnly)
            .await
            .unwrap();
    assert_eq!(supervisor.route_report().unwrap().delivery_routes, 0);
    let authored = sender
        .friend_authoring()
        .request(
            sender_device.as_ref(),
            sender
                .current_manifest_authority(sender_identity.account_id())
                .unwrap(),
            sender_card.card(),
            receiver_card.card(),
            FriendDisplayName::new("Sender".into()).unwrap(),
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let AccountNetworkRefresh::Reconciled(reconciled) =
        supervisor.refresh_after_mutation().await.unwrap()
    else {
        panic!("request mutation must reconcile unchanged authority");
    };
    assert_eq!(reconciled.routes.delivery_routes, 1);
    assert_eq!(reconciled.delivery_routes_applied, 1);
    wait_stages(&staged, 1).await;
    assert!(
        receiver
            .store()
            .mailbox()
            .live_request_event(receiver_identity.account_id(), authored.node)
            .unwrap()
            .is_some()
    );
    assert!(
        sender
            .store()
            .outbox()
            .pending_account_page(sender_identity.account_id(), None, 64)
            .unwrap()
            .0
            .is_empty()
    );
    supervisor.shutdown().await.unwrap();
    supervisor = AccountNetworkSupervisor::start(Arc::clone(&sender), EndpointMode::LocalOnly)
        .await
        .unwrap();
    assert_eq!(supervisor.route_report().unwrap().delivery_routes, 1);
    wait_stages(&staged, 2).await;
    let after = sender
        .store()
        .mailbox()
        .request_intent(
            sender_identity.account_id(),
            *authored.request_id.as_bytes(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(after.request.as_bytes(), authored.intent.request.as_bytes());
    assert_eq!(after.seed, authored.intent.seed);
    assert_eq!(after.not_after, authored.intent.not_after);
    admission::admit(
        Arc::clone(&receiver),
        &receiver_device,
        &authored.request,
        &sender_ops,
        now_ms(),
    )
    .await
    .unwrap();
    let receiver_view = receiver
        .rebuild_account_view(receiver_identity.account_id())
        .unwrap();
    assert!(
        receiver_view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(
                |contact| contact.peer_account == sender_identity.account_id()
                    && contact.state == ContactState::PENDING
            )
    );
    let sender_view = sender
        .rebuild_account_view(sender_identity.account_id())
        .unwrap();
    assert!(
        sender_view
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(
                |contact| contact.peer_account == receiver_identity.account_id()
                    && contact.state == ContactState::PENDING
            )
    );
    sender
        .friend_private_decisions()
        .block(&sender_device, receiver_identity.account_id(), now_ms())
        .unwrap();
    let AccountNetworkRefresh::Reconciled(reconciled) =
        supervisor.refresh_after_mutation().await.unwrap()
    else {
        panic!("block mutation must reconcile unchanged authority");
    };
    assert_eq!(reconciled.routes.delivery_routes, 0);
    assert_eq!(reconciled.delivery_routes_applied, 0);
    assert_eq!(reconciled.delivery_routes_removed, 1);
    supervisor.shutdown().await.unwrap();
    receiver_router.shutdown().await.unwrap();
    receiver_node.shutdown().await;
}

async fn wait_stages(staged: &AtomicUsize, count: usize) {
    timeout(Duration::from_secs(40), async {
        while staged.load(Ordering::Acquire) < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the account owner retries exact R after lost completion");
}
