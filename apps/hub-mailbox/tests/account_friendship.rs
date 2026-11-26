//! Actual configured service custody and application friendship lifecycle over loopback endpoints.
#[path = "account_friendship/mod.rs"]
mod account_friendship;
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_app::{DeliveryMailboxTarget, DeliveryRetryTarget, HubApp, LocalDeviceNode, MailboxInbox};
use hub_core::{
    friend::FriendDisplayName,
    ids::{AccountId, FriendRequestId},
    wire::ContentType,
};
use hub_crypto::{OsEntropy, VaultPassword};
use hub_net::EndpointMode;
use service::{ACCOUNT_PASSWORD, CurrentService};
use std::sync::Arc;

struct Client {
    app: Arc<HubApp>,
    node: LocalDeviceNode,
    router: hub_net::HubRouter,
    directory: tempfile::TempDir,
}
impl Client {
    async fn new(service: &CurrentService) -> Self {
        let (directory, app, node) = service.account().await;
        let router = service::serve_requests(&app, &node);
        Self {
            directory,
            app,
            node,
            router,
        }
    }
    async fn restart(self, service: &CurrentService) -> Self {
        let Self {
            directory,
            app,
            node,
            router,
        } = self;
        router.shutdown().await.unwrap();
        node.shutdown().await;
        drop(app);
        Self::open(directory, service).await
    }
    async fn open(directory: tempfile::TempDir, service: &CurrentService) -> Self {
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        service.configure(&app);
        let node = app
            .unlock_local_device_password(&VaultPassword::new(ACCOUNT_PASSWORD), now())
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        service.lookup(node.endpoint());
        let router = service::serve_requests(&app, &node);
        Self {
            directory,
            app,
            node,
            router,
        }
    }
    async fn publish(&self) {
        let card = self.node.prepare_local_hub_card(&self.app, now()).unwrap();
        self.node
            .publish_local_hub_card(&self.app, &card, now())
            .await
            .unwrap();
    }
    async fn receive(&self) -> hub_app::MailboxPollReport {
        let report = MailboxInbox::new(
            Arc::clone(&self.app),
            self.node.identity().account_id(),
            self.node.shared_signing_device(),
        )
        .fetch(self.node.endpoint())
        .await
        .unwrap();
        self.app
            .complete_incoming_controls(
                self.node.endpoint(),
                self.node.identity().account_id(),
                self.node.shared_signing_device(),
            )
            .await
            .unwrap();
        report
    }
    async fn request(&self, peer: &Client) -> FriendRequestId {
        let invite = peer
            .app
            .current_friend_invite(peer.node.shared_signing_device().as_ref(), "Peer")
            .unwrap();
        let resolved = hub_app::import_friend_invite_on_endpoint(
            &self.app,
            self.node.endpoint(),
            self.node.identity().account_id(),
            &invite,
        )
        .await
        .unwrap();
        let requested = hub_app::send_friend_request(
            &self.app,
            &self.node,
            resolved.imported().card(),
            FriendDisplayName::new("Requester".into()).unwrap(),
            None,
            now(),
        )
        .await
        .unwrap();
        assert!(requested.packet_id.is_none() && requested.delivery_id.is_none());
        self.publish().await;
        requested.request_id
    }
    fn enqueue(&self, peer: AccountId, text: &str) -> hub_store::OutboxDelivery {
        self.app
            .friend_packet_authoring()
            .enqueue(
                self.node.shared_signing_device(),
                self.app
                    .current_manifest_authority(self.node.identity().account_id())
                    .unwrap(),
                peer,
                ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                    .unwrap(),
                &hub_core::direct_message::DirectMessage::encode_text(
                    text,
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
                now(),
                &mut OsEntropy,
            )
            .unwrap()
    }
    async fn flush(
        &self,
        peer: AccountId,
        destination: &hub_net::IrohEndpointAddr,
    ) -> hub_app::DeliveryRetryReport {
        let device = self.node.shared_signing_device();
        let account = self.node.identity().account_id();
        let mailbox =
            DeliveryMailboxTarget::new(&self.app, account, peer, Arc::clone(&device)).unwrap();
        self.app
            .delivery_retry()
            .flush_route_after_recovery(
                self.node.endpoint(),
                DeliveryRetryTarget {
                    destination,
                    mailbox: Some(&mailbox),
                    local_device: &device,
                    local_account: account,
                    peer_account: peer,
                },
                now(),
                64,
            )
            .await
            .unwrap()
    }
    async fn shutdown(self) {
        self.router.shutdown().await.unwrap();
        self.node.shutdown().await;
    }
}
async fn befriend(alice: &Client, bob: &Client) {
    let request = alice.request(bob).await;
    bob.receive().await;
    let accepted = hub_app::send_friend_accept(&bob.app, &bob.node, request, now())
        .await
        .unwrap();
    assert!(accepted.packet_id.is_some());
    bob.publish().await;
    let account = alice.node.identity().account_id();
    let retries = hub_app::DeliveryRetryRuntime::spawn(
        Arc::clone(&bob.app),
        bob.node.endpoint().clone(),
        bob.node.shared_signing_device(),
        Vec::new(),
        hub_app::DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    let completed = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            alice.receive().await;
            if alice
                .app
                .store()
                .mailbox()
                .load_ticket(account, bob.node.identity().account_id())
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    retries.shutdown().await.unwrap();
    completed.expect("the background owner must deliver the accepted friend's ticket");
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .load_ticket(account, bob.node.identity().account_id())
            .unwrap()
            .is_some()
    );
}
fn now() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
