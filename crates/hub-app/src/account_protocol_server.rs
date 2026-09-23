use std::{
    fmt,
    sync::{Arc, Mutex},
    time::SystemTime,
};

#[cfg(test)]
use std::collections::BTreeMap;

use hub_core::{
    ALPN_ROOM_SCOPED_SESSION,
    ids::{AccountId, IrohEndpointId, ManifestId},
};
use hub_crypto::VaultRecordKind;
use hub_net::{
    DeviceCatalogHandler, EndpointMode, FriendPacketHandler, FriendRequestHandler, HubProtocol,
    HubRouter, HubRouterBuilder, IrohEndpoint, IrohEndpointAddr, IrohScopedAcceptHandler,
    ManifestRefreshHandler, PairingRecoveryHandler, PeerGovernanceHandler, RoomBootstrapHandler,
    RoomJoinHandler, RoomLiveHandler, RoomSiblingBootstrapHandler, RoomSyncHandler,
    RoomTerminalGovernanceAcceptanceHandler, RoomTerminalGovernanceHandler, ScopedLink,
    SpaceBlobPreflightHandler, live_audio::LiveAudioProtocolHandler,
};
use hub_store::{LocalIdentity, VaultKey};
use tokio::sync::mpsc;

use crate::{
    AccountContentRuntimeConfig, AudioSessionResponderAuthService, ContentServePolicyRuntime,
    DefaultMailboxRoute, DeviceCatalogError, DeviceCatalogIngress, FriendIngressError,
    FriendPacketIngress, FriendPacketIngressError, FriendRequestIngress, HubApp,
    IncomingAudioSessions, LocalDeviceBindError, LocalDeviceRouteEnvelopeError,
    LocalDeviceUnlockError, LocalHubCardError, ManifestRefreshIngress, ManifestRefreshRoute,
    PairingRecoveryIngress, PairingRuntimeError, PeerGovernanceError, PeerGovernanceIngress,
    account_recovery::{AccountRecoveryContext, AccountRecoveryHandler},
    incoming_audio_responder,
    sync::{
        DeviceSyncHandler, DeviceSyncRuntimeConfig, RoomBootstrapDriverResponder,
        RoomBootstrapNetworkResponder, RoomLiveIngressHandler, RoomLiveNetworkAuth,
        RoomLiveNetworkError, RoomLiveNetworkResponder, RoomOpenJoinNetwork,
        RoomOpenJoinNetworkError, RoomSiblingAuthError, RoomSiblingDriverResponder,
        RoomSiblingNetworkAuth, RoomSiblingNetworkResponder, RoomSyncDriverResponder,
        RoomSyncNetworkAuth, RoomSyncNetworkError, RoomSyncNetworkResponder,
        RoomTerminalGovernanceAcceptanceDriverResponder,
        RoomTerminalGovernanceAcceptanceNetworkResponder, RoomTerminalGovernanceDriverResponder,
        RoomTerminalGovernanceNetworkResponder, SpaceBlobPreflightAuthorityService,
    },
};

/// Owns one unlocked account device endpoint and its configured inbound account ALPNs.
pub struct AccountProtocolServer {
    identity: LocalIdentity,
    authority_manifest_id: ManifestId,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    incoming_audio: Mutex<Option<IncomingAudioSessions>>,
    // ADR 0055 plan slice S11c: the production router's own accept side for
    // the scoped room session ALPN, registered below via `accept_raw` next
    // to every other protocol. Every accepted link is forwarded here rather
    // than driven inline, so a separate, later-started runtime
    // (`crate::scoped_room::ScopedRoomSessionRuntime`, from
    // `crate::account_network_runtime`) can take the receiver and drive
    // `scoped_session_accept`/the join exchange itself; taken at most once,
    // the same "take" shape `incoming_audio` right above already uses.
    scoped_room_inbound: Mutex<Option<mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>>>,
    room_live_sessions: crate::room_live_session_runtime::RoomLiveSessionRuntime,
    room_live_client: hub_net::RoomLiveClient,
    router: HubRouter,
    recovery: Option<AccountRecoveryContext>,
}

impl AccountProtocolServer {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(Self::start_inner(app, mode, None, None).await?.0)
    }

    pub async fn start_with_mailbox_route(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(Self::start_inner(app, mode, Some(mailbox), None).await?.0)
    }

    pub(crate) async fn start_with_mailbox_route_and_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
        content: &AccountContentRuntimeConfig,
    ) -> Result<(Self, ContentServePolicyRuntime), AccountProtocolServerError> {
        let (server, runtime) = Self::start_inner(app, mode, Some(mailbox), Some(content)).await?;
        Ok((server, runtime.expect("content runtime requested")))
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: Option<&DefaultMailboxRoute>,
        content: Option<&AccountContentRuntimeConfig>,
    ) -> Result<(Self, Option<ContentServePolicyRuntime>), AccountProtocolServerError> {
        let unlocked = app.unlock_local_device_platform_user().await?;
        let recovery = if mode != EndpointMode::LocalOnly
            && app.has_local_root(unlocked.identity().account_id())?
        {
            let account_id = unlocked.identity().account_id();
            let root = app
                .store()
                .vault()
                .unlock_root_platform_user(VaultKey::new(account_id, VaultRecordKind::Root))
                .await?;
            if root.root().account_id() != account_id {
                return Err(AccountProtocolServerError::RecoveryRootMismatch);
            }
            let material = root.recovery_material()?;
            root.lock();
            Some(AccountRecoveryContext::load(&app, material)?)
        } else {
            None
        };
        run_protocol_bind_hook(&app, unlocked.identity().account_id())?;
        let node = unlocked.bind_account_runtime(&app, mode).await?;
        macro_rules! try_with_node_shutdown {
            ($result:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(error) => {
                        node.shutdown().await;
                        return Err(error.into());
                    }
                }
            };
        }
        let now_ms = try_with_node_shutdown!(system_now_ms());
        let room_live_client = hub_net::RoomLiveClient::new();
        let prepared_card = match mailbox {
            // Card preparation installs its transport binding and route atomically.
            Some(mailbox) => Some(try_with_node_shutdown!(
                node.prepare_local_hub_card(&app, mailbox, now_ms)
            )),
            None => try_with_node_shutdown!(node.refresh_local_hub_card_route(&app, now_ms)),
        };
        let identity = node.identity();
        let authority =
            try_with_node_shutdown!(app.current_manifest_authority(identity.account_id()));
        let authority_manifest_id = authority.manifest().manifest_id;
        let authority_manifest = authority.manifest().clone();
        let device = node.shared_signing_device();
        if let Some(content) = content {
            try_with_node_shutdown!(
                crate::space_attachment_reconcile::reconcile_space_attachments_with_device(
                    &app,
                    content.blobs(),
                    device.as_ref(),
                    now_ms,
                )
                .await
            );
        }
        let friend_request = try_with_node_shutdown!(FriendRequestIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.clone(),
        ));
        let friend_packet = try_with_node_shutdown!(FriendPacketIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority,
        ));
        let catalog = try_with_node_shutdown!(DeviceCatalogIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority_manifest.clone(),
        ));
        let peer_governance = try_with_node_shutdown!(PeerGovernanceIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority_manifest,
        ));
        let endpoint_id = node.endpoint().id();
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint_id.as_bytes());
        if local_endpoint_id != identity.iroh_endpoint_id() {
            node.shutdown().await;
            return Err(AccountProtocolServerError::EndpointIdentityMismatch);
        }
        let pairing_recovery =
            PairingRecoveryIngress::new(Arc::clone(&app), Arc::clone(&device), local_endpoint_id);
        let room_live = RoomLiveNetworkResponder::new(
            try_with_node_shutdown!(RoomLiveNetworkAuth::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device)
            )),
            RoomLiveIngressHandler,
        );
        let room_sync = RoomSyncNetworkResponder::new(
            try_with_node_shutdown!(RoomSyncNetworkAuth::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device)
            )),
            RoomSyncDriverResponder,
        );
        let room_terminal_governance = RoomTerminalGovernanceNetworkResponder::new(
            try_with_node_shutdown!(RoomSyncNetworkAuth::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device)
            )),
            RoomTerminalGovernanceDriverResponder::default(),
        );
        let room_terminal_governance_acceptance =
            RoomTerminalGovernanceAcceptanceNetworkResponder::new(
                try_with_node_shutdown!(RoomSyncNetworkAuth::new(
                    Arc::clone(&app),
                    identity,
                    Arc::clone(&device)
                )),
                RoomTerminalGovernanceAcceptanceDriverResponder,
            );
        let room_bootstrap = RoomBootstrapNetworkResponder::new(
            try_with_node_shutdown!(RoomSyncNetworkAuth::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device)
            )),
            RoomBootstrapDriverResponder::default()
                .require_explicit_provider_route(mode == EndpointMode::LocalOnly),
        );
        let room_join = try_with_node_shutdown!(RoomOpenJoinNetwork::new(
            Arc::clone(&app),
            identity,
            Arc::clone(&device),
        ));
        let room_sibling = RoomSiblingNetworkResponder::new(
            try_with_node_shutdown!(RoomSiblingNetworkAuth::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device)
            )),
            RoomSiblingDriverResponder::default(),
        );
        let (audio_responder, incoming_audio) =
            incoming_audio_responder(AudioSessionResponderAuthService::new(
                Arc::clone(&app),
                identity.account_id(),
                Arc::clone(&device),
            ));
        // ADR 0055 plan slice S11c: built here (not inside the router
        // builder closure below) so `scoped_room_receiver` survives to be
        // stored on `Self`, exactly why `incoming_audio` above is also
        // split from its own handler at this same point.
        let (scoped_room_handler, scoped_room_receiver) = IrohScopedAcceptHandler::channel();
        let manifest_refresh_route = prepared_card.map(|prepared| {
            let card = prepared.card();
            ManifestRefreshRoute::new(
                card.unsigned.rotation_epoch,
                card.unsigned.mailbox_service_endpoint_id,
                card.unsigned.mailbox_service_direct_addresses.clone(),
                card.unsigned.mailbox_service_relay_urls.clone(),
                card.unsigned.friend_submission_secret,
            )
        });
        let (_, _, endpoint) = node.into_runtime_parts();
        let shutdown_endpoint = endpoint.clone();
        let builder = (|| -> Result<HubRouterBuilder, hub_net::HubRouterBuildError> {
            HubRouterBuilder::new(endpoint)
                .accept_handler(
                    HubProtocol::Pairing,
                    PairingRecoveryHandler::new(endpoint_id, pairing_recovery),
                )?
                .accept_handler(
                    HubProtocol::FriendRequest,
                    FriendRequestHandler::new(friend_request),
                )?
                .accept_handler(
                    HubProtocol::FriendPacket,
                    FriendPacketHandler::new(friend_packet),
                )?
                .accept_handler(
                    HubProtocol::DeviceCatalog,
                    DeviceCatalogHandler::new(catalog),
                )?
                .accept_handler(
                    HubProtocol::DeviceSync,
                    DeviceSyncHandler::new(
                        Arc::clone(&app),
                        Arc::clone(&device),
                        DeviceSyncRuntimeConfig::production(),
                    )
                    .with_local_diagnostics(identity.account_id()),
                )?
                .accept_handler(
                    HubProtocol::PeerGovernance,
                    PeerGovernanceHandler::new(peer_governance),
                )?
                .accept_handler(HubProtocol::RoomLive, RoomLiveHandler::new(room_live))?
                .accept_handler(
                    HubProtocol::RoomSync,
                    RoomSyncHandler::new(identity.iroh_endpoint_id(), room_sync),
                )?
                .accept_handler(
                    HubProtocol::RoomTerminalGovernance,
                    RoomTerminalGovernanceHandler::new(
                        identity.iroh_endpoint_id(),
                        room_terminal_governance,
                    ),
                )?
                .accept_handler(
                    HubProtocol::RoomTerminalGovernanceAcceptance,
                    RoomTerminalGovernanceAcceptanceHandler::new(
                        identity.iroh_endpoint_id(),
                        room_terminal_governance_acceptance,
                    ),
                )?
                .accept_handler(HubProtocol::RoomJoin, RoomJoinHandler::new(room_join))?
                .accept_handler(
                    HubProtocol::RoomBootstrap,
                    RoomBootstrapHandler::new(identity.iroh_endpoint_id(), room_bootstrap),
                )?
                .accept_handler(
                    HubProtocol::RoomSiblingBootstrap,
                    RoomSiblingBootstrapHandler::new(identity.iroh_endpoint_id(), room_sibling),
                )?
                .accept_handler(
                    HubProtocol::LiveAudio,
                    LiveAudioProtocolHandler::new(identity.iroh_endpoint_id(), audio_responder),
                )?
                // ADR 0055 plan slice S11c: the scoped room session
                // transport has no `HubProtocol` variant -- it carries its
                // own connection/session-level admission already (S11a's
                // handshake, S11b1's inbound recovery budget) and needs the
                // bare Iroh connection `accept_raw` hands its handler,
                // never a resource-bounded `HubConnection`.
                .accept_raw(ALPN_ROOM_SCOPED_SESSION, scoped_room_handler)
        })();
        let mut builder = match builder {
            Ok(builder) => builder,
            Err(error) => {
                shutdown_endpoint.close().await;
                return Err(error.into());
            }
        };
        if let Some(recovery) = recovery.clone() {
            builder = match builder.accept_handler(
                HubProtocol::AccountRecovery,
                AccountRecoveryHandler::new(Arc::clone(&app), recovery),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        if let Some(route) = manifest_refresh_route {
            builder = match builder.accept_handler(
                HubProtocol::ManifestRefresh,
                ManifestRefreshHandler::new(ManifestRefreshIngress::new(
                    Arc::clone(&app),
                    Arc::clone(&device),
                    route,
                )),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let space_blob_permits = content.map(|_| hub_net::SpaceBlobPermitBook::default());
        if let (Some(content), Some(permits)) = (content, space_blob_permits.as_ref()) {
            let service = match SpaceBlobPreflightAuthorityService::new(
                Arc::clone(&app),
                identity,
                Arc::clone(&device),
                content.blobs().clone(),
            ) {
                Ok(service) => service,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
            builder = match builder.accept_handler(
                HubProtocol::SpaceBlobPreflight,
                SpaceBlobPreflightHandler::new(local_endpoint_id, service, permits.clone()),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let content_runtime = content
            .zip(space_blob_permits.as_ref())
            .map(|(content, permits)| {
                ContentServePolicyRuntime::spawn(
                    Arc::clone(&app),
                    identity.account_id(),
                    content.blobs().clone(),
                    permits.clone(),
                    content.signals(),
                )
            });
        if let (Some(content), Some(runtime)) = (content, content_runtime.as_ref()) {
            builder = match builder.accept_blob_protocol(
                content
                    .blobs()
                    .protocol_with_managed_admission(runtime.events()),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    if let Some(runtime) = content_runtime {
                        runtime.shutdown().await;
                    }
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let router = match builder.spawn() {
            Ok(router) => router,
            Err(error) => {
                if let Some(runtime) = content_runtime {
                    runtime.shutdown().await;
                }
                shutdown_endpoint.close().await;
                return Err(error.into());
            }
        };
        let room_live_sessions =
            match crate::room_live_session_runtime::RoomLiveSessionRuntime::spawn(
                Arc::clone(&app),
                router.endpoint().clone(),
                identity,
                Arc::clone(&device),
                room_live_client.clone(),
            ) {
                Ok(runtime) => runtime,
                Err(error) => {
                    room_live_client.shutdown().await;
                    let _ = router.shutdown().await;
                    if let Some(runtime) = content_runtime {
                        runtime.shutdown().await;
                    }
                    return Err(error.into());
                }
            };
        Ok((
            Self {
                identity,
                authority_manifest_id,
                device,
                incoming_audio: Mutex::new(Some(incoming_audio)),
                scoped_room_inbound: Mutex::new(Some(scoped_room_receiver)),
                room_live_sessions,
                room_live_client,
                router,
                recovery,
            },
            content_runtime,
        ))
    }

    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    #[must_use]
    pub fn endpoint(&self) -> &IrohEndpoint {
        self.router.endpoint()
    }

    #[must_use]
    pub(crate) fn transport_is_active(&self) -> bool {
        !self.router.is_shutdown() && !self.router.endpoint().is_closed()
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.router.endpoint().addr()
    }

    pub(crate) fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    pub(crate) fn room_live_sessions(
        &self,
    ) -> crate::room_live_session_runtime::RoomLiveSessionHandle {
        self.room_live_sessions.handle()
    }

    pub(crate) fn recovery_context(&self) -> Option<AccountRecoveryContext> {
        self.recovery.clone()
    }

    #[must_use]
    pub fn shared_signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    pub(crate) const fn authority_manifest_id(&self) -> ManifestId {
        self.authority_manifest_id
    }

    pub fn take_incoming_audio_sessions(
        &self,
    ) -> Result<Option<IncomingAudioSessions>, AccountProtocolServerError> {
        self.incoming_audio
            .lock()
            .map(|mut incoming| incoming.take())
            .map_err(|_| AccountProtocolServerError::IncomingAudioState)
    }

    /// Hands out the receiver every inbound scoped room session link
    /// (accepted on the production router next to every other protocol) is
    /// forwarded to, for `crate::account_network_runtime` to hand to a
    /// freshly spawned `ScopedRoomSessionRuntime`. `None` once already
    /// taken. Never taking it is not a build failure, but the receiver
    /// then stays alive inside this server, so every inbound scoped link
    /// queues unanswered and its dialer waits out its own handshake
    /// deadline (see `IrohScopedAcceptHandler::channel`); production always
    /// takes it in `AccountNetworkRuntime::start_backgrounds`.
    pub(crate) fn take_scoped_room_inbound_sessions(
        &self,
    ) -> Option<mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>> {
        self.scoped_room_inbound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub async fn shutdown(self) -> Result<(), AccountProtocolServerError> {
        let sessions_failed = self.room_live_sessions.shutdown().await.is_err();
        self.room_live_client.shutdown().await;
        self.router
            .shutdown()
            .await
            .map_err(|_| AccountProtocolServerError::RouterShutdown)?;
        if sessions_failed {
            return Err(AccountProtocolServerError::RoomLiveSessionShutdown);
        }
        Ok(())
    }
}

impl fmt::Debug for AccountProtocolServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountProtocolServer")
            .field("identity", &self.identity)
            .field("endpoint_id", &self.router.endpoint().id())
            .finish_non_exhaustive()
    }
}

fn system_now_ms() -> Result<u64, AccountProtocolServerError> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| AccountProtocolServerError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| AccountProtocolServerError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountProtocolServerError {
    #[error("account network runtime failed to shut down")]
    RouterShutdown,
    #[error("room-live authorized sessions failed to shut down")]
    RoomLiveSessionShutdown,
    #[error("bound endpoint does not match local identity")]
    EndpointIdentityMismatch,
    #[error("incoming live-audio session state is unavailable")]
    IncomingAudioState,
    #[error("recovery root identity does not match local account")]
    RecoveryRootMismatch,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[cfg(test)]
    #[error("protocol bind failed by test hook")]
    TestBindFailure,
    #[error(transparent)]
    DeviceUnlock(#[from] LocalDeviceUnlockError),
    #[error(transparent)]
    VaultAccess(#[from] hub_store::VaultAccessError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    AccountRecovery(#[from] crate::account_recovery::AccountRecoveryError),
    #[error(transparent)]
    DeviceBind(#[from] LocalDeviceBindError),
    #[error(transparent)]
    DeviceRouteEnvelope(#[from] LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    SpaceAttachmentReconciliation(#[from] crate::SpaceAttachmentReconciliationError),
    #[error(transparent)]
    SpaceBlobPreflight(#[from] hub_net::SpaceBlobPreflightServiceError),
    #[error(transparent)]
    FriendRequest(Box<FriendIngressError>),
    #[error(transparent)]
    FriendPacket(Box<FriendPacketIngressError>),
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceError),
    #[error(transparent)]
    RoomLive(Box<RoomLiveNetworkError>),
    #[error(transparent)]
    RoomSync(Box<RoomSyncNetworkError>),
    #[error("room open-join network initialization failed")]
    RoomOpenJoin,
    #[error(transparent)]
    RoomSibling(Box<RoomSiblingAuthError>),
    #[error(transparent)]
    RouterBuild(#[from] hub_net::HubRouterBuildError),
}

impl From<RoomSiblingAuthError> for AccountProtocolServerError {
    fn from(error: RoomSiblingAuthError) -> Self {
        Self::RoomSibling(Box::new(error))
    }
}

#[cfg(test)]
type ProtocolBindHook = Box<dyn FnOnce(&HubApp) -> bool + Send + 'static>;

#[cfg(test)]
static PROTOCOL_BIND_HOOKS: std::sync::OnceLock<Mutex<BTreeMap<AccountId, ProtocolBindHook>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_protocol_bind_hook(account_id: AccountId, hook: ProtocolBindHook) {
    PROTOCOL_BIND_HOOKS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("protocol bind test hook lock")
        .insert(account_id, hook);
}

#[cfg(test)]
pub(crate) fn clear_protocol_bind_hook(account_id: AccountId) {
    if let Some(hooks) = PROTOCOL_BIND_HOOKS.get() {
        hooks
            .lock()
            .expect("protocol bind test hook lock")
            .remove(&account_id);
    }
}

#[cfg(test)]
fn run_protocol_bind_hook(
    app: &HubApp,
    account_id: AccountId,
) -> Result<(), AccountProtocolServerError> {
    let hook = PROTOCOL_BIND_HOOKS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("protocol bind test hook lock")
        .remove(&account_id);
    if hook.is_none_or(|hook| hook(app)) {
        Ok(())
    } else {
        Err(AccountProtocolServerError::TestBindFailure)
    }
}

#[cfg(test)]
mod sibling_protocol_tests {
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use hub_net::{EndpointConfig, EndpointMode, HubProtocol, IrohScopedDialer, ScopedDialer};
    use iroh::SecretKey;
    use tokio::time::timeout;

    use super::AccountProtocolServer;
    use crate::{
        HubApp, InitialVaultProtector,
        scoped_room::{
            scoped_session_accept, scoped_session_initiate,
            test_support::space_scope_operations_for_tests,
        },
    };

    #[cfg(windows)]
    #[tokio::test]
    async fn account_server_registers_room_extension_alpns() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let server = AccountProtocolServer::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        assert!(server.transport_is_active());
        let client =
            EndpointConfig::new(SecretKey::from_bytes(&[0xd3; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();

        for protocol in [
            HubProtocol::RoomJoin,
            HubProtocol::RoomSiblingBootstrap,
            HubProtocol::RoomTerminalGovernance,
            HubProtocol::RoomTerminalGovernanceAcceptance,
        ] {
            let connection = timeout(
                Duration::from_secs(10),
                client.connect(server.endpoint_addr(), protocol.alpn()),
            )
            .await
            .expect("room extension ALPN connect timeout")
            .expect("room extension ALPN registered");
            connection.close(0_u32.into(), b"registration proven");
        }

        let router = server.router.clone();
        router.shutdown().await.unwrap();
        assert!(!server.transport_is_active());
        server.shutdown().await.unwrap();
        client.close().await;
    }

    /// ADR 0055 plan slice S11c: proves the scoped room session ALPN is
    /// registered on the *shared* production router (via `accept_raw`, next
    /// to every other protocol above) and that an inbound link handed off
    /// through `take_scoped_room_inbound_sessions` can complete a real S11a
    /// handshake -- the one piece of S11c that cannot be exercised over
    /// `hub_net::MemoryNetwork` (see `scoped_room::session_runtime_tests`
    /// for everything else, entirely in memory). The client side is a bare
    /// `LocalDeviceNode` (no second `AccountProtocolServer`), driving
    /// `scoped_session_initiate` directly, exactly
    /// `scoped_room::session_tests`'s own in-memory tests do over
    /// `MemoryNetwork`; only the transport underneath is real here.
    #[cfg(windows)]
    #[tokio::test]
    async fn scoped_alpn_accepts_a_local_only_session() {
        let server_dir = tempfile::tempdir().unwrap();
        let server_app = Arc::new(HubApp::open(Some(server_dir.path())).unwrap());
        server_app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let server = AccountProtocolServer::start(Arc::clone(&server_app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let server_device = server.shared_signing_device();

        let client_dir = tempfile::tempdir().unwrap();
        let client_app = Arc::new(HubApp::open(Some(client_dir.path())).unwrap());
        client_app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let client_unlocked = client_app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let client_node = client_unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let client_device = client_node.shared_signing_device();

        let now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let space = server_app
            .scoped_rooms()
            .create_space(&server_device, "S11c LocalOnly", now_ms)
            .expect("create space");
        let room_id = space.room_id;
        // Bootstrap cross-account trust directly, exactly
        // `scoped_room::session_tests`'s own handshake tests do: the
        // handshake under test is what this slice actually proves, not the
        // S8-S11 authority exchange this registration substitutes for.
        client_app.scoped_rooms().register_account_authority(
            server_app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("server local authority"),
        );
        server_app.scoped_rooms().register_account_authority(
            client_app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("client local authority"),
        );
        // Give the client (the dialing/initiating side) *real* membership --
        // invite, import, accept, and the server importing that acceptance
        // back -- exactly `scoped_room::session_runtime_tests::join_space`'s
        // own sequence, so the server's own `classify_visibility` (owner
        // decision 19) admits the dial as `Member`, not `Unauthorized`: a
        // registered authority alone (above) is only enough to verify a
        // handshake proof, never membership itself.
        let client_account_id = client_node.identity().account_id();
        let ticket = server_app
            .scoped_rooms()
            .invite(&server_device, room_id, client_account_id, now_ms)
            .expect("invite client");
        let space_ops = space_scope_operations_for_tests(server_app.store(), room_id)
            .expect("read server's space scope operations");
        client_app
            .scoped_rooms()
            .import_operations(room_id, space_ops, Vec::new(), Vec::new())
            .expect("client imports space ops");
        let request = client_app
            .scoped_rooms()
            .request_join(&client_device, &ticket, now_ms)
            .expect("build join request");
        let accept_op = client_app
            .scoped_rooms()
            .accept_join(&client_device, &ticket, request, now_ms)
            .expect("client accepts invite");
        let report = server_app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
            .expect("server imports client's acceptance");
        assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

        let mut inbound = server
            .take_scoped_room_inbound_sessions()
            .expect("scoped room inbound receiver is present exactly once");

        let dialer = IrohScopedDialer::new(client_node.endpoint().clone());
        let dialed_link = timeout(
            Duration::from_secs(10),
            dialer.dial(server.endpoint_addr(), hub_core::ALPN_ROOM_SCOPED_SESSION),
        )
        .await
        .expect("dial timeout")
        .expect("dial the scoped room session ALPN");
        let accepted_link = timeout(Duration::from_secs(10), inbound.recv())
            .await
            .expect("accept timeout")
            .expect("production router forwards the accepted scoped link");

        let (initiated, accepted) = tokio::join!(
            scoped_session_initiate(&client_app, dialed_link, room_id, &client_device, now_ms),
            scoped_session_accept(&server_app, accepted_link, &server_device, now_ms),
        );
        initiated.expect("client completes the handshake as initiator");
        accepted.expect("server completes the handshake as responder");

        server.shutdown().await.unwrap();
        client_node.endpoint().close().await;
    }
}

#[cfg(not(test))]
fn run_protocol_bind_hook(
    _app: &HubApp,
    _account_id: AccountId,
) -> Result<(), AccountProtocolServerError> {
    Ok(())
}

impl From<RoomLiveNetworkError> for AccountProtocolServerError {
    fn from(error: RoomLiveNetworkError) -> Self {
        Self::RoomLive(Box::new(error))
    }
}

impl From<RoomSyncNetworkError> for AccountProtocolServerError {
    fn from(error: RoomSyncNetworkError) -> Self {
        Self::RoomSync(Box::new(error))
    }
}

impl From<RoomOpenJoinNetworkError> for AccountProtocolServerError {
    fn from(_error: RoomOpenJoinNetworkError) -> Self {
        Self::RoomOpenJoin
    }
}

impl From<FriendIngressError> for AccountProtocolServerError {
    fn from(error: FriendIngressError) -> Self {
        Self::FriendRequest(Box::new(error))
    }
}

impl From<FriendPacketIngressError> for AccountProtocolServerError {
    fn from(error: FriendPacketIngressError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}

impl From<DeviceCatalogError> for AccountProtocolServerError {
    fn from(error: DeviceCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }
}
