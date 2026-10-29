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
static SERVICE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) const ACCOUNT_PASSWORD: &str = "current-service-account";

pub(crate) struct CurrentService {
    _guard: tokio::sync::MutexGuard<'static, ()>,
    _directory: tempfile::TempDir,
    identity: Arc<HostIdentity>,
    host: Option<HostedService>,
    gateway: Option<String>,
    catalog: MailboxCatalog,
    address: IrohEndpointAddr,
}
impl CurrentService {
    /// Creates a real fresh account and admits/publishes it through this actual service.
    pub(crate) async fn account(&self) -> (tempfile::TempDir, Arc<HubApp>, LocalDeviceNode) {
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
        }
    }
    pub(crate) fn configure(&self, app: &HubApp) {
        app.configure_mailbox_catalog(self.catalog.clone()).unwrap();
        hub_net::swarm_hooks::set_endpoint_hints(vec![self.address.clone()]).unwrap();
    }
    pub(crate) fn lookup(&self, endpoint: &IrohEndpoint) {
        let lookup = iroh::address_lookup::memory::MemoryLookup::new();
        lookup.add_endpoint_info(self.address.clone());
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
        let card = node.prepare_local_hub_card(app, now).unwrap();
        node.publish_local_hub_card(app, &card, now).await.unwrap();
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
