//! Real current-host fixtures use explicit pins, actual signup and loopback-only lookup.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use hub_app::{AccountInitializationOutcome, HubApp, InitialVaultProtector, LocalDeviceNode};
use hub_core::{codec::CanonicalBytes, mailbox::ids::StoreId};
use hub_crypto::{RootVaultSession, VaultPassword, VaultRecordKind};
use hub_mailbox::hosting::{HostIdentity, HostedService, ServeOptions};
use hub_net::{
    EndpointMode, IrohEndpoint, IrohEndpointAddr, mailbox_catalog::MailboxCatalog,
    mailbox_probe::StorePin,
};
use std::{num::NonZeroU16, sync::Arc};

// Loopback route hints are process-wide, so service fixtures own them exclusively.
pub(crate) static SERVICE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) const ACCOUNT_PASSWORD: &str = "current-service-account";

pub(crate) struct CurrentService {
    _guard: tokio::sync::MutexGuard<'static, ()>,
    _directory: tempfile::TempDir,
    identity: Arc<HostIdentity>,
    host: Option<HostedService>,
    gateway: Option<String>,
    catalog: MailboxCatalog,
    address: IrohEndpointAddr,
    second: Option<(tempfile::TempDir, HostedService)>,
}
impl CurrentService {
    /// Creates a real fresh account and admits/publishes it through this actual service.
    pub(crate) async fn account(&self) -> (tempfile::TempDir, Arc<HubApp>, LocalDeviceNode) {
        let (directory, app, node, root) = fresh_account().await;
        self.bootstrap(&app, &node, &root).await;
        (directory, app, node)
    }
    pub(crate) async fn new(gateway: Option<String>) -> Self {
        let guard = SERVICE_TEST.lock().await;
        let directory = tempfile::tempdir().unwrap();
        let identity =
            Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([71; 16])).unwrap());
        let host = HostedService::start(Arc::clone(&identity), options(None, gateway.clone()))
            .await
            .unwrap();
        let pin = StorePin::configured(identity.store_id(), host.service().service_key());
        let entry = CanonicalBytes::from_value(&host.service().catalog_entry().unwrap()).unwrap();
        let load = MailboxCatalog::from_configuration(vec![(pin, entry)]).unwrap();
        assert!(load.issues.is_empty());
        let address = host.endpoint_addr();
        Self {
            _guard: guard,
            _directory: directory,
            identity,
            host: Some(host),
            gateway,
            catalog: load.catalog,
            address,
            second: None,
        }
    }
    #[allow(
        dead_code,
        reason = "two-source fixture is used by authority reconciliation tests"
    )]
    pub(crate) async fn pair() -> Self {
        let mut service = Self::new(None).await;
        let directory = tempfile::tempdir().unwrap();
        let identity =
            Arc::new(HostIdentity::open(directory.path(), StoreId::from_bytes([72; 16])).unwrap());
        let second = HostedService::start(identity, options(None, None))
            .await
            .unwrap();
        let entries = [service.host.as_ref().unwrap(), &second]
            .into_iter()
            .map(|host| {
                let entry = host.service().catalog_entry().unwrap();
                (
                    StorePin::configured(entry.store_id, host.service().service_key()),
                    CanonicalBytes::from_value(&entry).unwrap(),
                )
            })
            .collect();
        service.catalog = MailboxCatalog::from_configuration(entries).unwrap().catalog;
        service.second = Some((directory, second));
        service
    }
    pub(crate) fn configure(&self, app: &HubApp) {
        app.configure_mailbox_catalog(self.catalog.clone()).unwrap();
        let mut addresses = vec![self.address.clone()];
        if let Some((_, second)) = &self.second {
            addresses.push(second.endpoint_addr());
        }
        hub_net::swarm_hooks::set_endpoint_hints(addresses).unwrap();
    }
    pub(crate) fn lookup(&self, endpoint: &IrohEndpoint) {
        let lookup = iroh::address_lookup::memory::MemoryLookup::new();
        lookup.add_endpoint_info(self.address.clone());
        if let Some((_, second)) = &self.second {
            lookup.add_endpoint_info(second.endpoint_addr());
        }
        endpoint.address_lookup().unwrap().add(lookup);
    }
    pub(crate) async fn bootstrap(
        &self,
        app: &HubApp,
        node: &LocalDeviceNode,
        root: &RootVaultSession,
    ) {
        self.configure(app);
        self.lookup(node.endpoint());
        let now = hub_core::time::unix_now_ms_saturating();
        hub_app::mailbox::initial_setup::initialize(app, root, node, now)
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let now = hub_core::time::unix_now_ms_saturating();
                let card = node.prepare_local_hub_card(app, now).unwrap();
                let published = node.publish_local_hub_card(app, &card, now).await.is_ok();
                let repo = app.store().mailbox();
                let complete = self.catalog.stores().all(|source| {
                    [
                        hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                        hub_core::mailbox::records::RecordKind::REQUEST_POLICY,
                        hub_core::mailbox::records::RecordKind::RECOVERY,
                    ]
                    .into_iter()
                    .all(|kind| {
                        let job = hub_store::mailbox::restore::publication_job(
                            node.identity().account_id(),
                            node.identity().device_id(),
                            node.identity().device_generation(),
                            source.pin().store_id(),
                            kind,
                        );
                        repo.current_publication(node.identity().account_id(), job)
                            .unwrap()
                            .is_some_and(|p| {
                                p.published() && repo.publication_source_current(&p).unwrap()
                            })
                    })
                });
                if published && complete {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("actual current publications converge within bounded setup");
    }
    #[allow(
        dead_code,
        reason = "shared fixture fault operation used by recovery targets"
    )]
    pub(crate) async fn pause(&mut self) {
        self.host.take().unwrap().shutdown().await.unwrap();
    }
    #[allow(
        dead_code,
        reason = "shared fixture fault operation used by recovery targets"
    )]
    pub(crate) async fn resume(&mut self) {
        let port = NonZeroU16::new(self.address.ip_addrs().next().unwrap().port()).unwrap();
        self.host = Some(
            HostedService::start(
                Arc::clone(&self.identity),
                options(Some(port), self.gateway.clone()),
            )
            .await
            .unwrap(),
        );
        assert_eq!(self.host.as_ref().unwrap().endpoint_addr(), self.address);
    }
    pub(crate) async fn shutdown(mut self) {
        if let Some((_, second)) = self.second.take() {
            second.shutdown().await.unwrap();
        }
        self.host.take().unwrap().shutdown().await.unwrap();
    }
}
fn options(bind_port: Option<NonZeroU16>, push_gateway: Option<String>) -> ServeOptions {
    ServeOptions {
        mode: EndpointMode::LocalOnly,
        bind_port,
        push_gateway,
        cache_bytes: 8 * 1024 * 1024,
        ..ServeOptions::default()
    }
}

/// Uses the real live-control ingress on an existing fixture endpoint.
#[allow(
    dead_code,
    reason = "shared protocol fixture is used only by live-control integration targets"
)]
pub(crate) fn serve_requests(app: &Arc<HubApp>, node: &LocalDeviceNode) -> hub_net::HubRouter {
    let ingress = hub_app::FriendRequestIngress::new_with_authority(
        Arc::clone(app),
        node.shared_signing_device(),
        app.current_manifest_authority(node.identity().account_id())
            .unwrap(),
    )
    .unwrap();
    hub_net::HubRouterBuilder::new(node.endpoint().clone())
        .accept_handler(
            hub_net::HubProtocol::FriendRequest,
            hub_net::FriendRequestHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap()
}

/// Makes `friend` an accepted contact of `local` under the same current owner service: the
/// friend imports `local`'s invite and sends a real signed request, `local` stages and admits it
/// through its live-control path, accepts, and delivers the decision to the friend directly.
/// Keep the returned router (the friend's request ingress) alive for the test.
pub(crate) async fn befriend(
    local: &Arc<HubApp>,
    local_node: &LocalDeviceNode,
    friend: &Arc<HubApp>,
    friend_node: &LocalDeviceNode,
) -> hub_net::HubRouter {
    use hub_core::friend::FriendDisplayName;
    let router = serve_requests(friend, friend_node);
    let account = local_node.identity().account_id();
    let peer = friend_node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let invite = local
        .current_friend_invite(local_node.signing_device(), "Local")
        .unwrap();
    crate::import_friend_invite_on_endpoint(friend, friend_node.endpoint(), peer, &invite)
        .await
        .unwrap();
    let requested = friend
        .friend_authoring()
        .request(
            friend_node.signing_device(),
            friend.current_manifest_authority(peer).unwrap(),
            friend.prepared_local_hub_card(now).unwrap().unwrap().card(),
            local.prepared_local_hub_card(now).unwrap().unwrap().card(),
            FriendDisplayName::new("Friend".into()).unwrap(),
            now,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    let card = friend_node.prepare_local_hub_card(friend, now).unwrap();
    friend_node
        .publish_local_hub_card(friend, &card, now)
        .await
        .unwrap();
    let plain = requested.request.request.decode().unwrap();
    let staged = local
        .store()
        .mailbox()
        .prepare_live_request(account, local_node.signing_device(), &plain, now)
        .unwrap();
    local
        .store()
        .mailbox()
        .stage_live_request(staged, true)
        .unwrap();
    assert_eq!(
        local
            .complete_incoming_controls(
                local_node.endpoint(),
                account,
                local_node.shared_signing_device(),
            )
            .await
            .unwrap()
            .published,
        1
    );
    let accepted = local
        .friend_authoring()
        .accept(
            local_node.signing_device(),
            local.current_manifest_authority(account).unwrap(),
            local.prepared_local_hub_card(now).unwrap().unwrap().card(),
            peer,
            requested.request_id,
            now + 1,
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    // Deliver the decision directly and settle its receipt, so no first-contact send is left
    // waiting on the friend.
    let receipt = hub_net::FriendRequestClient::new()
        .send(
            local_node.endpoint(),
            friend_node.endpoint().addr(),
            &hub_net::FriendControlBody::decision(accepted.decision),
            &accepted.authority_plan,
        )
        .await
        .unwrap();
    local
        .deliveries()
        .apply_receipt_exchange(&receipt, hub_core::time::unix_now_ms_saturating())
        .unwrap();
    router
}

/// Creates the same real account/device vault for normal and adversarial service fixtures.
pub(crate) async fn fresh_account() -> (
    tempfile::TempDir,
    Arc<HubApp>,
    LocalDeviceNode,
    RootVaultSession,
) {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let AccountInitializationOutcome::Ready(_) = app
        .create_account(InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh account must initialize");
    };
    let now = hub_core::time::unix_now_ms_saturating();
    let node = app
        .unlock_local_device_password(&password, now)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(node.identity().account_id(), VaultRecordKind::Root),
            &password,
            now,
        )
        .unwrap();
    (directory, app, node, root)
}
