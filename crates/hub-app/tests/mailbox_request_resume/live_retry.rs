//! A live failure before durable staging is retried by the actual account owner.
//! Empty EOF never creates packet/receipt identity, ticket capability or sender consent.
use super::*;
use hub_app::{DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, FriendRequestIngress};
use hub_core::{
    friend::FriendRequestBody, sender_authority::FinalizedArtifactAuthorityEvidence,
    wire::ContactState,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendControlBody, FriendRequestHandler, FriendRequestService,
    FriendRequestServiceError, HubProtocol, HubRouterBuilder, PreparedFriendReceipt,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

struct RefuseBeforeStage {
    inner: FriendRequestIngress,
    attempts: Arc<AtomicUsize>,
}
impl std::fmt::Debug for RefuseBeforeStage {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("RefuseBeforeStage")
            .finish_non_exhaustive()
    }
}
impl FriendRequestService for RefuseBeforeStage {
    async fn stage_request(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendRequestBody,
    ) -> Result<(), FriendRequestServiceError> {
        if self.attempts.fetch_add(1, Ordering::AcqRel) == 0 {
            return Err(FriendRequestServiceError::Rejected(
                "injected failure before durable staging",
            ));
        }
        self.inner.stage_request(peer, body).await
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
async fn before_stage_failure_retries_live_without_using_eof_as_delivery_or_consent() {
    let alice = Account::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        141,
    );
    let bob = Account::new(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        151,
    );
    alice.knows(&bob);
    bob.knows(&alice);
    let password = || hub_crypto::VaultPassword::new("current-first-contact-fixture");
    let now = hub_core::time::unix_now_ms_saturating();
    let alice_node = alice
        .app
        .unlock_local_device_password(&password(), now)
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let bob_node = bob
        .app
        .unlock_local_device_password(&password(), now)
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let bob_card = bob_node
        .prepare_local_hub_card(&bob.app, now)
        .unwrap()
        .card()
        .clone();
    alice.app.import_hub_card(&bob_card).unwrap();
    let attempts = Arc::new(AtomicUsize::new(0));
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        bob.app.current_manifest_authority(bob.id).unwrap(),
    )
    .unwrap();
    let router = HubRouterBuilder::new(bob_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(RefuseBeforeStage {
                inner: ingress,
                attempts: Arc::clone(&attempts),
            }),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let sent = hub_app::send_friend_request(
        &alice.app,
        &alice_node,
        &bob_card,
        FriendDisplayName::new("Alice".to_owned()).unwrap(),
        None,
        now,
    )
    .await
    .unwrap();
    assert_eq!(attempts.load(Ordering::Acquire), 1);
    let frozen = alice
        .app
        .store()
        .mailbox()
        .request_intent(alice.id, *sent.request_id.as_bytes())
        .unwrap()
        .unwrap();
    let node = hub_core::relationship_publication::derive_relationship_mailbox_request_id(
        &frozen.request.decode().unwrap(),
    )
    .unwrap();
    assert!(
        bob.app
            .store()
            .mailbox()
            .live_request_event(bob.id, node)
            .unwrap()
            .is_none()
    );
    let mut runtime = DeliveryRetryRuntime::spawn(
        Arc::clone(&alice.app),
        alice_node.endpoint().clone(),
        alice_node.shared_signing_device(),
        Vec::new(),
        DeliveryRetryRuntimeConfig {
            interval: Duration::from_millis(100),
            ..Default::default()
        },
    )
    .unwrap();
    runtime.wait_startup().await.unwrap();
    tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            if attempts.load(Ordering::Acquire) >= 2
                && bob
                    .app
                    .store()
                    .mailbox()
                    .live_request_event(bob.id, node)
                    .unwrap()
                    .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the frozen request retries live after its persisted backoff");
    runtime.shutdown().await.unwrap();
    assert_eq!(sent.delivery_id, None);
    assert_eq!(sent.packet_id, None);
    assert_eq!(alice.state(bob.id), Some(ContactState::PENDING));
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(alice.id, bob.id)
            .unwrap()
            .is_none()
    );
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.id, alice.id)
            .unwrap()
            .is_none()
    );
    let after = alice
        .app
        .store()
        .mailbox()
        .request_intent(alice.id, *sent.request_id.as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(after.request.as_bytes(), frozen.request.as_bytes());
    assert_eq!(after.seed, frozen.seed);
    assert_eq!(after.not_after, frozen.not_after);
    router.shutdown().await.unwrap();
    bob_node.shutdown().await;
    alice_node.shutdown().await;
}
