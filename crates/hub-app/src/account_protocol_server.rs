use std::{
    fmt,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use hub_core::ids::{IrohEndpointId, ManifestId};
use hub_net::{
    DeviceCatalogHandler, EndpointMode, FriendPacketHandler, FriendRequestHandler,
    HubConnectionEvents, HubProtocol, HubRouter, HubRouterBuilder, IrohEndpoint, IrohEndpointAddr,
    ManifestRefreshHandler, PairingRecoveryHandler, PeerGovernanceHandler, RoomLiveHandler,
    live_audio::LiveAudioProtocolHandler,
};
use hub_store::LocalIdentity;

use crate::{
    AccountContentRuntimeConfig, AudioSessionResponderAuthService, ContentServePolicyRuntime,
    DefaultMailboxRoute, DeviceCatalogError, DeviceCatalogIngress, FriendIngressError,
    FriendPacketIngress, FriendPacketIngressError, FriendRequestIngress, HubApp,
    IncomingAudioSessions, LocalDeviceBindError, LocalDeviceUnlockError, LocalHubCardError,
    LocalTransportBindingError, ManifestRefreshIngress, ManifestRefreshRoute,
    PairingRecoveryIngress, PairingRuntimeError, PeerGovernanceError, PeerGovernanceIngress,
    incoming_audio_responder,
    sync::{
        DeviceSyncHandler, DeviceSyncRuntimeConfig, RoomLiveIngressHandler, RoomLiveNetworkAuth,
        RoomLiveNetworkError, RoomLiveNetworkResponder,
    },
};

/// Owns one unlocked account device endpoint and its configured inbound account ALPNs.
pub struct AccountProtocolServer {
    identity: LocalIdentity,
    authority_manifest_id: ManifestId,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    connection_events: HubConnectionEvents,
    incoming_audio: Mutex<Option<IncomingAudioSessions>>,
    router: HubRouter,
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
        let node = app
            .unlock_local_device_windows()?
            .bind_account_runtime(&app, mode)
            .await?;
        node.refresh_transport_binding(&app)?;
        let now_ms = system_now_ms()?;
        let prepared_card = match mailbox {
            Some(mailbox) => Some(node.prepare_local_hub_card(&app, mailbox, now_ms)?),
            None => app.prepared_local_hub_card(now_ms)?,
        };
        let identity = node.identity();
        let authority = app.current_manifest_authority(identity.account_id())?;
        let authority_manifest_id = authority.manifest().manifest_id;
        let authority_manifest = authority.manifest().clone();
        let device = node.shared_signing_device();
        let friend_request = FriendRequestIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.clone(),
        )?;
        let friend_packet = FriendPacketIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority,
        )?;
        let catalog = DeviceCatalogIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority_manifest.clone(),
        )?;
        let peer_governance = PeerGovernanceIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority_manifest,
        )?;
        let (_, _, endpoint) = node.into_runtime_parts();
        let endpoint_id = endpoint.id();
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint_id.as_bytes());
        if local_endpoint_id != identity.iroh_endpoint_id() {
            endpoint.close().await;
            return Err(AccountProtocolServerError::EndpointIdentityMismatch);
        }
        let pairing_recovery =
            PairingRecoveryIngress::new(Arc::clone(&app), Arc::clone(&device), local_endpoint_id);
        let room_live = RoomLiveNetworkResponder::new(
            RoomLiveNetworkAuth::new(Arc::clone(&app), identity, Arc::clone(&device))?,
            RoomLiveIngressHandler,
        );
        let (audio_responder, incoming_audio) =
            incoming_audio_responder(AudioSessionResponderAuthService::new(
                Arc::clone(&app),
                identity.account_id(),
                Arc::clone(&device),
            ));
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
        let connection_events = HubConnectionEvents::new();
        let mut builder = HubRouterBuilder::new(endpoint)
            .with_connection_events(connection_events.clone())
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
            .accept_handler(
                HubProtocol::RoomLive,
                RoomLiveHandler::new(identity.iroh_endpoint_id(), room_live),
            )?
            .accept_handler(
                HubProtocol::LiveAudio,
                LiveAudioProtocolHandler::new(identity.iroh_endpoint_id(), audio_responder),
            )?;
        if let Some(route) = manifest_refresh_route {
            builder = builder.accept_handler(
                HubProtocol::ManifestRefresh,
                ManifestRefreshHandler::new(ManifestRefreshIngress::new(
                    Arc::clone(&app),
                    Arc::clone(&device),
                    route,
                )),
            )?;
        }
        let content_runtime = content.map(|content| {
            ContentServePolicyRuntime::spawn(
                Arc::clone(&app),
                identity.account_id(),
                content.signals(),
            )
        });
        if let (Some(content), Some(runtime)) = (content, content_runtime.as_ref()) {
            builder = match builder
                .accept_blob_protocol(content.blobs().protocol_with_events(runtime.events()))
            {
                Ok(builder) => builder,
                Err(error) => {
                    if let Some(runtime) = content_runtime {
                        runtime.shutdown().await;
                    }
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
                return Err(error.into());
            }
        };
        Ok((
            Self {
                identity,
                authority_manifest_id,
                device,
                connection_events,
                incoming_audio: Mutex::new(Some(incoming_audio)),
                router,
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
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.router.endpoint().addr()
    }

    #[must_use]
    pub(crate) fn connection_events(&self) -> HubConnectionEvents {
        self.connection_events.clone()
    }

    pub(crate) fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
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

    pub async fn shutdown(self) -> Result<(), AccountProtocolServerError> {
        self.router
            .shutdown()
            .await
            .map_err(|_| AccountProtocolServerError::RouterShutdown)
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
    #[error("bound endpoint does not match local identity")]
    EndpointIdentityMismatch,
    #[error("incoming live-audio session state is unavailable")]
    IncomingAudioState,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error(transparent)]
    DeviceUnlock(#[from] LocalDeviceUnlockError),
    #[error(transparent)]
    DeviceBind(#[from] LocalDeviceBindError),
    #[error(transparent)]
    TransportBinding(#[from] LocalTransportBindingError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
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
    RouterBuild(#[from] hub_net::HubRouterBuildError),
}

impl From<RoomLiveNetworkError> for AccountProtocolServerError {
    fn from(error: RoomLiveNetworkError) -> Self {
        Self::RoomLive(Box::new(error))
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
