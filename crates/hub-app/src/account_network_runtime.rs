use std::{collections::BTreeSet, sync::Arc, time::SystemTime};

use hub_core::{
    device_sync::SyncBudget,
    ids::{AccountId, DeviceId, ManifestId},
    manifest::{ActiveDeviceEntry, DeviceManifest, TransportBinding},
    room_lifecycle::RoomScaleLimitProfile,
    wire::ContactState,
};
use hub_crypto::verify_transport_binding;
use hub_net::{
    EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, IrohEndpointId,
    endpoint_addr_from_hints,
};
use hub_store::{
    DueRoomTerminalGovernanceAcceptanceWork, LocalIdentity,
    OutgoingRoomTerminalGovernanceObligation, PeerCurrentCardToken, PeerGovernanceFrontierGuard,
    TransportBindingSelector,
};
use hub_viewbase::{DeviceSelector, validate_complete_governance};

use crate::account_recovery_discovery::AccountRecoveryDiscoveryRuntime;
use crate::content_provider_live_runtime::RoomContentProviderLiveRuntime;
use crate::joined_space_lifecycle_runtime::{
    JoinedSpaceLifecycleRuntime, JoinedSpaceLifecycleRuntimeError, JoinedSpacePeerRoute,
};
use crate::room_branding_provider_live_runtime::RoomBrandingProviderLiveRuntime;
use crate::room_durability_repair_runtime::{
    RoomDurabilityRepairRuntime, RoomDurabilityRepairRuntimeConfig,
    RoomDurabilityRepairRuntimeError,
};
use crate::room_live_delivery_runtime::{RoomLiveDeliveryRuntime, RoomLivePeerRoute};
use crate::sync::{
    RoomSyncNetworkAuth, RoomSyncNetworkError, RoomTerminalGovernanceAcceptanceNetworkClientError,
    RoomTerminalGovernanceNetworkClientError, RoomTerminalGovernanceProviderOutcome,
    run_room_terminal_governance_acceptance_target, run_room_terminal_governance_provider,
};
use crate::{
    AccountProtocolServer, AccountProtocolServerError, AccountSyncRoute, AccountSyncRuntime,
    AccountSyncRuntimeConfig, AccountSyncRuntimeError, ContentProviderLifecycleRuntime,
    ContentProviderLifecycleRuntimeConfig, ContentProviderLifecycleRuntimeError,
    ContentResourceSignals, ContentServePolicyRuntime, DefaultMailboxRoute, DeliveryRetryRoute,
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError, HubApp,
    IncomingAudioSessions, LocalMailboxRouteError, MailboxInbox, MailboxInboxError,
    MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot, RoomBrandingProviderLifecycleRuntime,
    RoomBrandingProviderLifecycleRuntimeConfig, RoomBrandingProviderLifecycleRuntimeError,
    RoomBrandingRecoveryRuntime, RoomBrandingRecoveryRuntimeConfig,
    RoomTerminalGovernanceRetryFailure, RoomTerminalGovernanceRetryFailureStage,
    RoomTerminalGovernanceRetryRuntime, RoomTerminalGovernanceRetryRuntimeConfig,
    RoomTerminalGovernanceRetryRuntimeError,
    delivery_retry_runtime::RoomControlRetryDrivers,
    room_join_bootstrap_runtime::{
        RoomJoinBootstrapRoute, RoomJoinBootstrapRuntime, RoomJoinBootstrapRuntimeConfig,
        RoomJoinBootstrapRuntimeError,
    },
    rooms::{
        ProductionRoomInviteRetryDriver, ProductionRoomJoinGrantRetryDriver,
        ProductionRoomJoinRequestRetryDriver,
    },
};

const MAX_ROUTE_REBUILD_RACE_ATTEMPTS: usize = 4;

const MAX_JOINED_SPACE_PEER_ENDPOINTS_PER_ACCOUNT: usize = 8;

#[derive(Clone, Debug)]
pub struct AccountContentRuntimeConfig {
    blobs: FilesystemBlobStore,
    signals: tokio::sync::watch::Receiver<ContentResourceSignals>,
}

impl AccountContentRuntimeConfig {
    #[must_use]
    pub fn new(
        blobs: FilesystemBlobStore,
        signals: tokio::sync::watch::Receiver<ContentResourceSignals>,
    ) -> Self {
        Self { blobs, signals }
    }

    pub(crate) const fn blobs(&self) -> &FilesystemBlobStore {
        &self.blobs
    }
    pub(crate) fn signals(&self) -> tokio::sync::watch::Receiver<ContentResourceSignals> {
        self.signals.clone()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountNetworkRouteReport {
    pub delivery_routes: u16,
    pub room_join_bootstrap_routes: u16,
    pub direct_only_peers: u16,
    pub unresolved_delivery_peers: u16,
    pub manifest_refresh_routes: u16,
    pub unresolved_manifest_devices: u16,
    pub account_sync_routes: u16,
    pub unresolved_account_sync_devices: u16,
    pub joined_space_peer_routes: u16,
    /// Live candidates assembled from accepted contacts only.
    pub room_live_contact_routes: u16,
    /// Live candidates assembled from this account's other current devices.
    pub room_live_same_account_device_routes: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountNetworkReconcileReport {
    pub routes: AccountNetworkRouteReport,
    pub mailbox_destinations_changed: bool,
    pub delivery_routes_applied: u16,
    pub delivery_routes_removed: u16,
    pub room_join_bootstrap_routes_applied: u16,
    pub room_join_bootstrap_routes_removed: u16,
    pub manifest_routes_applied: u16,
    pub manifest_routes_removed: u16,
    pub account_sync_routes_applied: u16,
    pub account_sync_routes_removed: u16,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AccountNetworkRuntimeConfig {
    pub delivery_retry: DeliveryRetryRuntimeConfig,
    pub room_join_bootstrap: RoomJoinBootstrapRuntimeConfig,
    pub mailbox_poll: MailboxPollRuntimeConfig,
    pub manifest_refresh: ManifestRefreshRetryRuntimeConfig,
    pub account_sync: AccountSyncRuntimeConfig,
    pub relationship_publication: RelationshipPublicationRuntimeConfig,
    pub room_terminal_governance_retry: RoomTerminalGovernanceRetryRuntimeConfig,
}

pub struct AccountNetworkRuntime {
    app: Arc<HubApp>,
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    room_join_bootstrap_peers: BTreeSet<AccountId>,
    manifest_devices: BTreeSet<(DeviceId, u32)>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    room_join_bootstrap: RoomJoinBootstrapRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    room_live_delivery: RoomLiveDeliveryRuntime,
    room_durability_repair: RoomDurabilityRepairRuntime,
    joined_space_lifecycle: JoinedSpaceLifecycleRuntime,
    relationship_publication: RelationshipPublicationRuntime,
    room_terminal_governance_retry: RoomTerminalGovernanceRetryRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
    content: Option<AccountContentRuntimes>,
    server: AccountProtocolServer,
}

impl AccountNetworkRuntime {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Self::start_with_config(app, mode, mailbox, AccountNetworkRuntimeConfig::default()).await
    }

    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Self::start_inner(app, mode, mailbox, config, None).await
    }

    pub fn take_incoming_audio_sessions(
        &self,
    ) -> Result<Option<IncomingAudioSessions>, AccountNetworkRuntimeError> {
        self.server
            .take_incoming_audio_sessions()
            .map_err(Into::into)
    }

    pub(crate) async fn start_with_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
        content: AccountContentRuntimeConfig,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Self::start_inner(app, mode, mailbox, config, Some(content)).await
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: &DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        let local_account = app
            .activate_local_account()?
            .ok_or(AccountNetworkRuntimeError::AccountNotInitialized)?
            .account_id();
        let mut relationship_publication = RelationshipPublicationRuntime::spawn(
            Arc::clone(&app),
            local_account,
            config.relationship_publication,
        )?;
        let publication_startup = match relationship_publication.wait_startup().await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Err(Self::stop_publication_after_startup_error(
                    relationship_publication,
                    error.into(),
                )
                .await);
            }
        };
        if publication_startup.fatal {
            let error = AccountNetworkRuntimeError::RelationshipPublicationStartupFatal {
                fatal_count: publication_startup.fatal_count,
                error: publication_startup
                    .last_error
                    .unwrap_or_else(|| "fatal recovery state".to_owned()),
            };
            return Err(Self::stop_publication_after_startup_error(
                relationship_publication,
                error,
            )
            .await);
        }
        let (server, content) = match content {
            Some(content) => {
                let signals = content.signals();
                let (server, serve) =
                    match AccountProtocolServer::start_with_mailbox_route_and_content(
                        Arc::clone(&app),
                        mode,
                        mailbox,
                        &content,
                    )
                    .await
                    {
                        Ok(started) => started,
                        Err(error) => {
                            return Err(Self::stop_publication_after_startup_error(
                                relationship_publication,
                                error.into(),
                            )
                            .await);
                        }
                    };
                let attachment_reconciliation =
                    crate::space_attachment_reconciliation_runtime::SpaceAttachmentReconciliationRuntime::spawn(
                        Arc::clone(&app),
                        server.identity().account_id(),
                        content.blobs().clone(),
                        server.signing_device(),
                    );
                let mut lifecycle = match ContentProviderLifecycleRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    server.signing_device(),
                    signals,
                    ContentProviderLifecycleRuntimeConfig::default(),
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = attachment_reconciliation.shutdown().await;
                        let _ = server.shutdown().await;
                        serve.shutdown().await;
                        return Err(Self::stop_publication_after_startup_error(
                            relationship_publication,
                            error.into(),
                        )
                        .await);
                    }
                };
                let room_claims = lifecycle
                    .take_room_claims()
                    .expect("room claim receiver is taken once by account runtime");
                let live = match RoomContentProviderLiveRuntime::spawn(
                    Arc::clone(&app),
                    server.endpoint().clone(),
                    server.identity(),
                    server.signing_device(),
                    room_claims,
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = attachment_reconciliation.shutdown().await;
                        let _ = lifecycle.shutdown().await;
                        let _ = server.shutdown().await;
                        serve.shutdown().await;
                        return Err(Self::stop_publication_after_startup_error(
                            relationship_publication,
                            AccountNetworkRuntimeError::RoomLive(Box::new(error)),
                        )
                        .await);
                    }
                };
                if let Err(error) = lifecycle.wait_startup().await {
                    let _ = attachment_reconciliation.shutdown().await;
                    let _ = lifecycle.shutdown().await;
                    let _ = live.shutdown().await;
                    let _ = server.shutdown().await;
                    serve.shutdown().await;
                    return Err(Self::stop_publication_after_startup_error(
                        relationship_publication,
                        error.into(),
                    )
                    .await);
                }
                let mut branding_lifecycle = match RoomBrandingProviderLifecycleRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    server.signing_device(),
                    RoomBrandingProviderLifecycleRuntimeConfig::default(),
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = attachment_reconciliation.shutdown().await;
                        let _ = lifecycle.shutdown().await;
                        let _ = live.shutdown().await;
                        let _ = server.shutdown().await;
                        serve.shutdown().await;
                        return Err(Self::stop_publication_after_startup_error(
                            relationship_publication,
                            error.into(),
                        )
                        .await);
                    }
                };
                let branding_claims = branding_lifecycle
                    .take_room_claims()
                    .expect("branding claim receiver is taken once by account runtime");
                let branding_live = match RoomBrandingProviderLiveRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    server.endpoint().clone(),
                    server.identity(),
                    server.signing_device(),
                    branding_claims,
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = attachment_reconciliation.shutdown().await;
                        let _ = lifecycle.shutdown().await;
                        let _ = live.shutdown().await;
                        let _ = branding_lifecycle.shutdown().await;
                        let _ = server.shutdown().await;
                        serve.shutdown().await;
                        return Err(Self::stop_publication_after_startup_error(
                            relationship_publication,
                            AccountNetworkRuntimeError::RoomLive(Box::new(error)),
                        )
                        .await);
                    }
                };
                // Branding availability is optional product state. A failed
                // startup pass remains observable and retries on later ticks;
                // it never blocks account networking or Space access.
                let _ = branding_lifecycle.wait_startup().await;
                let branding_recovery = RoomBrandingRecoveryRuntime::spawn(
                    Arc::clone(&app),
                    server.endpoint().clone(),
                    content.blobs().clone(),
                    RoomBrandingRecoveryRuntimeConfig::default(),
                )
                .ok();
                (
                    server,
                    Some(AccountContentRuntimes {
                        attachment_reconciliation,
                        lifecycle,
                        live,
                        branding_lifecycle,
                        branding_live,
                        branding_recovery,
                        serve,
                    }),
                )
            }
            None => match AccountProtocolServer::start_with_mailbox_route(
                Arc::clone(&app),
                mode,
                mailbox,
            )
            .await
            {
                Ok(server) => (server, None),
                Err(error) => {
                    return Err(Self::stop_publication_after_startup_error(
                        relationship_publication,
                        error.into(),
                    )
                    .await);
                }
            },
        };
        debug_assert_eq!(server.identity().account_id(), local_account);
        match Self::start_backgrounds(Arc::clone(&app), &server, mode, config).await {
            Ok(backgrounds) => Ok(Self {
                app,
                authority_manifest_id: backgrounds.authority_manifest_id,
                delivery_peers: backgrounds.delivery_peers,
                room_join_bootstrap_peers: backgrounds.room_join_bootstrap_peers,
                manifest_devices: backgrounds.manifest_devices,
                route_report: backgrounds.route_report,
                delivery_retry: backgrounds.delivery_retry,
                room_join_bootstrap: backgrounds.room_join_bootstrap,
                mailbox_poll: backgrounds.mailbox_poll,
                manifest_refresh: backgrounds.manifest_refresh,
                account_sync: backgrounds.account_sync,
                room_live_delivery: backgrounds.room_live_delivery,
                room_durability_repair: backgrounds.room_durability_repair,
                joined_space_lifecycle: backgrounds.joined_space_lifecycle,
                room_terminal_governance_retry: backgrounds.room_terminal_governance_retry,
                recovery_discovery: backgrounds.recovery_discovery,
                relationship_publication,
                content,
                server,
            }),
            Err(error) => {
                let publication_failed = relationship_publication.shutdown().await.is_err();
                if let Some(content) = content {
                    let _ = content.shutdown(server).await;
                } else {
                    let _ = server.shutdown().await;
                }
                if publication_failed {
                    Err(AccountNetworkRuntimeError::StartupCleanup {
                        startup: Box::new(error),
                    })
                } else {
                    Err(error)
                }
            }
        }
    }

    async fn stop_publication_after_startup_error(
        relationship_publication: RelationshipPublicationRuntime,
        startup: AccountNetworkRuntimeError,
    ) -> AccountNetworkRuntimeError {
        if relationship_publication.shutdown().await.is_err() {
            AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(startup),
            }
        } else {
            startup
        }
    }

    async fn start_backgrounds(
        app: Arc<HubApp>,
        server: &AccountProtocolServer,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<AccountNetworkBackgrounds, AccountNetworkRuntimeError> {
        let identity = server.identity();
        let device = server.signing_device();
        let authority = app.current_manifest_authority(identity.account_id())?;
        let routes = build_routes_after_race(&app, identity, Arc::clone(&device), &authority)?;
        let authority_manifest_id = server.authority_manifest_id();
        if routes.authority_manifest_id != authority_manifest_id {
            return Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id: authority_manifest_id,
                current_manifest_id: routes.authority_manifest_id,
            });
        }
        let delivery_peers = routes.delivery_peers.clone();
        let room_join_bootstrap_peers = routes.room_join_bootstrap_peers.clone();
        let joined_space_peer_routes = routes.joined_space_peer_routes.clone();
        let room_live_peer_routes = routes.room_live_peer_routes.clone();
        let manifest_devices = routes.manifest_devices.clone();
        let endpoint = server.endpoint().clone();
        let room_invite_driver = Arc::new(ProductionRoomInviteRetryDriver::new(Arc::clone(&app)));
        let room_join_request_driver =
            Arc::new(ProductionRoomJoinRequestRetryDriver::new(Arc::clone(&app)));
        let room_join_grant_driver =
            Arc::new(ProductionRoomJoinGrantRetryDriver::new(Arc::clone(&app)));
        let delivery_retry = DeliveryRetryRuntime::spawn_with_room_control_drivers(
            Arc::clone(&app),
            endpoint.clone(),
            routes.delivery,
            config.delivery_retry,
            RoomControlRetryDrivers::production(
                room_invite_driver,
                room_join_request_driver,
                room_join_grant_driver,
            ),
        )?;
        let room_join_bootstrap = RoomJoinBootstrapRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity.account_id(),
            routes.room_join_bootstrap,
            config.room_join_bootstrap,
        )?;
        let manifest_refresh = ManifestRefreshRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            Arc::clone(&device),
            routes.manifest_refresh,
            config.manifest_refresh,
        )?;
        let account_sync = AccountSyncRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            routes.account_sync,
            config.account_sync,
        )?;
        let room_live_delivery = RoomLiveDeliveryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            room_live_peer_routes,
        )
        .map_err(|error| AccountNetworkRuntimeError::RoomLive(Box::new(error)))?;
        let mut room_durability_repair = RoomDurabilityRepairRuntime::spawn(
            Arc::clone(&app),
            identity,
            RoomDurabilityRepairRuntimeConfig::default(),
        )?;
        room_durability_repair.wait_startup().await?;
        let joined_space_lifecycle = JoinedSpaceLifecycleRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            joined_space_peer_routes,
        )?;
        let room_terminal_governance_retry = RoomTerminalGovernanceRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            config.room_terminal_governance_retry,
        )?;
        let inbox = Arc::new(MailboxInbox::new_with_authority(
            Arc::clone(&app),
            device,
            authority,
        )?);
        let destinations = app.mailbox_poll_destinations(identity.account_id(), now_ms()?)?;
        let mailbox_poll =
            MailboxPollRuntime::spawn_many(inbox, endpoint, destinations, config.mailbox_poll)?;
        let recovery_discovery = if mode == EndpointMode::LocalOnly {
            None
        } else {
            server
                .recovery_context()
                .map(|context| {
                    AccountRecoveryDiscoveryRuntime::spawn(
                        Arc::clone(&app),
                        server.endpoint().clone(),
                        context,
                    )
                })
                .transpose()?
        };
        Ok(AccountNetworkBackgrounds {
            authority_manifest_id,
            delivery_peers,
            room_join_bootstrap_peers,
            manifest_devices,
            route_report: routes.report,
            delivery_retry,
            room_join_bootstrap,
            mailbox_poll,
            manifest_refresh,
            account_sync,
            room_live_delivery,
            room_durability_repair,
            joined_space_lifecycle,
            room_terminal_governance_retry,
            recovery_discovery,
        })
    }

    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.server.identity()
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.server.endpoint_addr()
    }

    #[must_use]
    pub fn endpoint(&self) -> &IrohEndpoint {
        self.server.endpoint()
    }

    #[must_use]
    pub(crate) fn transport_is_active(&self) -> bool {
        self.server.transport_is_active()
    }

    pub(crate) fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        self.server.signing_device()
    }

    #[must_use]
    pub const fn route_report(&self) -> AccountNetworkRouteReport {
        self.route_report
    }

    #[must_use]
    pub fn relationship_publication_snapshot(
        &self,
    ) -> Option<RelationshipPublicationRuntimeSnapshot> {
        self.relationship_publication.subscribe().borrow().clone()
    }

    #[must_use]
    pub fn subscribe_relationship_publication(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>> {
        self.relationship_publication.subscribe()
    }

    #[must_use]
    pub fn account_sync_snapshot(&self) -> Option<crate::AccountSyncRuntimeSnapshot> {
        *self.account_sync.subscribe().borrow()
    }

    #[must_use]
    pub fn delivery_retry_snapshot(&self) -> Option<crate::DeliveryRetryRuntimeSnapshot> {
        *self.delivery_retry.subscribe().borrow()
    }

    #[must_use]
    pub fn room_terminal_governance_retry_snapshot(
        &self,
    ) -> Option<crate::RoomTerminalGovernanceRetryRuntimeSnapshot> {
        *self.room_terminal_governance_retry.subscribe().borrow()
    }

    pub async fn inspect_joined_space_lifecycle(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<crate::RoomLifecycleRecoveryDiagnostic, crate::RoomLifecycleRecoveryCommandError>
    {
        self.joined_space_lifecycle.inspect_room(room_id).await
    }

    pub async fn retry_joined_space_lifecycle(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<crate::RoomLifecycleRecoveryOutcome, crate::RoomLifecycleRecoveryCommandError> {
        self.joined_space_lifecycle.retry_room(room_id).await
    }

    #[must_use]
    pub fn room_durability_repair_snapshot(
        &self,
    ) -> Option<crate::RoomDurabilityRepairRuntimeSnapshot> {
        *self.room_durability_repair.subscribe().borrow()
    }

    #[must_use]
    pub fn subscribe_room_durability_repair(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<crate::RoomDurabilityRepairRuntimeSnapshot>> {
        self.room_durability_repair.subscribe()
    }

    #[must_use]
    pub(crate) const fn authority_manifest_id(&self) -> ManifestId {
        self.authority_manifest_id
    }

    pub async fn reconcile_routes(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        let identity = self.identity();
        let authority = self.app.current_manifest_authority(identity.account_id())?;
        if authority.manifest().manifest_id != self.authority_manifest_id {
            return Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id: self.authority_manifest_id,
                current_manifest_id: authority.manifest().manifest_id,
            });
        }
        let routes = build_routes_after_race(
            &self.app,
            identity,
            self.server.signing_device(),
            &authority,
        )?;
        let mailbox_destinations = self
            .app
            .mailbox_poll_destinations(identity.account_id(), now_ms()?)?;
        let stale_delivery = self
            .delivery_peers
            .difference(&routes.delivery_peers)
            .copied()
            .collect::<Vec<_>>();
        let stale_room_join_bootstrap = self
            .room_join_bootstrap_peers
            .difference(&routes.room_join_bootstrap_peers)
            .copied()
            .collect::<Vec<_>>();
        let stale_manifest = self
            .manifest_devices
            .difference(&routes.manifest_devices)
            .copied()
            .collect::<Vec<_>>();
        let delivery_routes_applied = routes.delivery.len() as u16;
        let room_join_bootstrap_routes_applied = routes.room_join_bootstrap.len() as u16;
        let manifest_routes_applied = routes.manifest_refresh.len() as u16;
        let account_sync_routes_applied = routes.account_sync.len() as u16;
        let joined_space_peer_routes = routes.joined_space_peer_routes.clone();
        let room_live_peer_routes = routes.room_live_peer_routes.clone();
        let mailbox_destinations_changed = self
            .mailbox_poll
            .replace_destinations(mailbox_destinations)
            .await?;
        for route in routes.delivery {
            self.delivery_retry.upsert_route(route).await?;
        }
        for route in routes.room_join_bootstrap {
            self.room_join_bootstrap.upsert_route(route).await?;
        }
        for route in routes.manifest_refresh {
            self.manifest_refresh.upsert_route(route).await?;
        }
        for route in routes.account_sync {
            self.account_sync.upsert_route(route).await?;
        }
        self.joined_space_lifecycle
            .replace_peer_routes(joined_space_peer_routes)
            .await?;
        self.room_live_delivery
            .replace_routes(room_live_peer_routes)
            .await
            .map_err(|_| AccountNetworkRuntimeError::Shutdown)?;
        for peer_account in &stale_delivery {
            self.delivery_retry
                .remove_route(identity.account_id(), *peer_account)
                .await?;
        }
        for peer_account in &stale_room_join_bootstrap {
            self.room_join_bootstrap
                .remove_route(identity.account_id(), *peer_account)
                .await?;
        }
        for (device_id, device_generation) in &stale_manifest {
            self.manifest_refresh
                .remove_route(identity.account_id(), *device_id, *device_generation)
                .await?;
            self.account_sync
                .remove_route(identity.account_id(), *device_id, *device_generation)
                .await?;
        }
        self.route_report = routes.report;
        self.delivery_peers = routes.delivery_peers;
        self.room_join_bootstrap_peers = routes.room_join_bootstrap_peers;
        self.manifest_devices = routes.manifest_devices;
        self.joined_space_lifecycle.wake().await?;
        self.room_durability_repair.wake().await?;
        self.room_terminal_governance_retry.wake().await?;
        Ok(AccountNetworkReconcileReport {
            routes: self.route_report,
            mailbox_destinations_changed,
            delivery_routes_applied,
            delivery_routes_removed: stale_delivery.len() as u16,
            room_join_bootstrap_routes_applied,
            room_join_bootstrap_routes_removed: stale_room_join_bootstrap.len() as u16,
            manifest_routes_applied,
            manifest_routes_removed: stale_manifest.len() as u16,
            account_sync_routes_applied,
            account_sync_routes_removed: stale_manifest.len() as u16,
        })
    }

    pub async fn shutdown(self) -> Result<(), AccountNetworkRuntimeError> {
        let Self {
            delivery_retry,
            room_join_bootstrap,
            mailbox_poll,
            manifest_refresh,
            account_sync,
            room_live_delivery,
            room_durability_repair,
            joined_space_lifecycle,
            relationship_publication,
            room_terminal_governance_retry,
            recovery_discovery,
            content,
            server,
            ..
        } = self;
        let mut failed = mailbox_poll.shutdown().await.is_err();
        if let Some(recovery_discovery) = recovery_discovery {
            failed |= recovery_discovery.shutdown().await.is_err();
        }
        let joined_space_lifecycle_error = joined_space_lifecycle.shutdown().await.err();
        failed |= room_durability_repair.shutdown().await.is_err();
        failed |= room_live_delivery.shutdown().await.is_err();
        failed |= room_join_bootstrap.shutdown().await.is_err();
        failed |= account_sync.shutdown().await.is_err();
        failed |= manifest_refresh.shutdown().await.is_err();
        failed |= delivery_retry.shutdown().await.is_err();
        failed |= room_terminal_governance_retry.shutdown().await.is_err();
        failed |= relationship_publication.shutdown().await.is_err();
        if let Some(content) = content {
            failed |= content.shutdown(server).await;
        } else {
            failed |= server.shutdown().await.is_err();
        }
        if let Some(error) = joined_space_lifecycle_error {
            return Err(AccountNetworkRuntimeError::JoinedSpaceLifecycle(error));
        }
        if failed {
            return Err(AccountNetworkRuntimeError::Shutdown);
        }
        Ok(())
    }
}

fn build_routes_after_race(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    authority: &crate::CurrentManifestAuthority,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    for attempt in 0..MAX_ROUTE_REBUILD_RACE_ATTEMPTS {
        match build_routes(app, identity, Arc::clone(&device), authority) {
            Err(error)
                if is_route_rebuild_race(&error)
                    && attempt + 1 < MAX_ROUTE_REBUILD_RACE_ATTEMPTS =>
            {
                continue;
            }
            result => return result,
        }
    }
    unreachable!("bounded route rebuild loop always returns on its final attempt")
}

fn is_route_rebuild_race(error: &AccountNetworkRuntimeError) -> bool {
    matches!(
        error,
        AccountNetworkRuntimeError::RebuildAccountView(crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged
        ))
    )
}

struct AccountContentRuntimes {
    attachment_reconciliation:
        crate::space_attachment_reconciliation_runtime::SpaceAttachmentReconciliationRuntime,
    lifecycle: ContentProviderLifecycleRuntime,
    live: RoomContentProviderLiveRuntime,
    branding_lifecycle: RoomBrandingProviderLifecycleRuntime,
    branding_live: RoomBrandingProviderLiveRuntime,
    branding_recovery: Option<RoomBrandingRecoveryRuntime>,
    serve: ContentServePolicyRuntime,
}

impl AccountContentRuntimes {
    async fn shutdown(self, server: AccountProtocolServer) -> bool {
        let mut failed = self.attachment_reconciliation.shutdown().await.is_err();
        failed |= self.lifecycle.shutdown().await.is_err();
        failed |= self.branding_lifecycle.shutdown().await.is_err();
        failed |= self.live.shutdown().await.is_err();
        failed |= self.branding_live.shutdown().await.is_err();
        if let Some(branding_recovery) = self.branding_recovery {
            failed |= branding_recovery.shutdown().await.is_err();
        }
        failed |= server.shutdown().await.is_err();
        self.serve.shutdown().await;
        failed
    }
}

struct AccountNetworkBackgrounds {
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    room_join_bootstrap_peers: BTreeSet<AccountId>,
    manifest_devices: BTreeSet<(DeviceId, u32)>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    room_join_bootstrap: RoomJoinBootstrapRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    room_live_delivery: RoomLiveDeliveryRuntime,
    room_durability_repair: RoomDurabilityRepairRuntime,
    joined_space_lifecycle: JoinedSpaceLifecycleRuntime,
    room_terminal_governance_retry: RoomTerminalGovernanceRetryRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

struct AccountNetworkRoutes {
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    room_join_bootstrap_peers: BTreeSet<AccountId>,
    manifest_devices: BTreeSet<(DeviceId, u32)>,
    report: AccountNetworkRouteReport,
    delivery: Vec<DeliveryRetryRoute>,
    room_join_bootstrap: Vec<RoomJoinBootstrapRoute>,
    joined_space_peer_routes: Vec<JoinedSpacePeerRoute>,
    room_live_peer_routes: Vec<RoomLivePeerRoute>,
    manifest_refresh: Vec<ManifestRefreshRetryRoute>,
    account_sync: Vec<AccountSyncRoute>,
}

fn build_routes(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    authority: &crate::CurrentManifestAuthority,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    let checkpoint = app.rebuild_account_view(identity.account_id())?;
    let manifest = authority.manifest();
    if checkpoint.snapshot.id_body.manifest.manifest_id != manifest.manifest_id {
        return Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
            started_manifest_id: manifest.manifest_id,
            current_manifest_id: checkpoint.snapshot.id_body.manifest.manifest_id,
        });
    }
    let mut delivery = Vec::new();
    let mut room_join_bootstrap = Vec::new();
    let mut joined_space_peer_routes = Vec::new();
    let mut room_live_peer_routes = Vec::new();
    let mut room_live_contact_routes = 0_u16;
    let mut room_live_same_account_device_routes = 0_u16;
    let mut delivery_peers = BTreeSet::new();
    let mut room_join_bootstrap_peers = BTreeSet::new();
    let mut direct_only_peers = 0_u16;
    let mut unresolved_delivery_peers = 0_u16;
    for contact in checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            contact.state == ContactState::PENDING || contact.state == ContactState::ACCEPTED
        })
    {
        let Some(snapshot) = app.store().hub_cards().current(contact.peer_account)? else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(binding) = snapshot.transport_bindings().iter().min_by_key(|binding| {
            (
                binding.unsigned.device_id,
                binding.unsigned.device_generation,
                binding.unsigned.addressing_generation,
            )
        }) else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(card) = snapshot.cards().first() else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(direct) = binding_destination(binding) else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let mailbox = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        );
        if contact.state == ContactState::ACCEPTED {
            let mut destinations = snapshot
                .transport_bindings()
                .iter()
                .filter_map(binding_destination)
                .collect::<Vec<_>>();
            destinations.sort_unstable_by_key(|destination| *destination.id.as_bytes());
            destinations.dedup_by_key(|destination| *destination.id.as_bytes());
            destinations.truncate(MAX_JOINED_SPACE_PEER_ENDPOINTS_PER_ACCOUNT);
            joined_space_peer_routes.extend(
                destinations.iter().cloned().map(|destination| {
                    JoinedSpacePeerRoute::new(contact.peer_account, destination)
                }),
            );
            let mut live_bindings = snapshot.transport_bindings().to_vec();
            live_bindings.sort_unstable_by_key(|binding| {
                (
                    binding.unsigned.device_id,
                    binding.unsigned.device_generation,
                    binding.unsigned.iroh_endpoint_id,
                    binding.unsigned.addressing_generation,
                )
            });
            live_bindings.dedup_by_key(|binding| binding.unsigned.iroh_endpoint_id);
            live_bindings.truncate(usize::from(
                RoomScaleLimitProfile::v1()
                    .config()
                    .active_candidates_per_account,
            ));
            room_live_contact_routes = room_live_contact_routes
                .saturating_add(u16::try_from(live_bindings.len()).unwrap_or(u16::MAX));
            room_live_peer_routes.extend(live_bindings.into_iter().map(|binding| {
                RoomLivePeerRoute::from_transport_binding(contact.peer_account, binding)
            }));
            room_join_bootstrap.push(RoomJoinBootstrapRoute::new(
                Arc::clone(&device),
                identity.account_id(),
                contact.peer_account,
                direct.clone(),
            )?);
            room_join_bootstrap_peers.insert(contact.peer_account);
        }
        let route = DeliveryRetryRoute::new(
            app,
            Arc::clone(&device),
            identity.account_id(),
            contact.peer_account,
            direct,
        )?
        .with_manifest_refresh(
            Arc::clone(app),
            Arc::clone(&device),
            binding.unsigned.device_id,
            binding.unsigned.device_generation,
        )?;
        delivery.push(match mailbox {
            Ok(mailbox) => route.with_mailbox(app, mailbox, Arc::clone(&device))?,
            Err(_) => {
                direct_only_peers = direct_only_peers.saturating_add(1);
                route
            }
        });
        delivery_peers.insert(contact.peer_account);
    }

    let mut manifest_refresh = Vec::new();
    let mut account_sync = Vec::new();
    let mut manifest_devices = BTreeSet::new();
    let mut unresolved_manifest_devices = 0_u16;
    for entry in manifest.id_body.active_devices.as_slice() {
        if entry.device_id == identity.device_id()
            && entry.device_generation == identity.device_generation()
        {
            continue;
        }
        let selector = TransportBindingSelector {
            account_id: identity.account_id(),
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        let Some(binding) = app.store().transport_bindings().get(selector)? else {
            unresolved_manifest_devices = unresolved_manifest_devices.saturating_add(1);
            continue;
        };
        let Some(destination) = binding_destination(&binding) else {
            unresolved_manifest_devices = unresolved_manifest_devices.saturating_add(1);
            continue;
        };
        account_sync.push(AccountSyncRoute::new(
            identity.account_id(),
            entry.device_id,
            entry.device_generation,
            destination.clone(),
        ));
        joined_space_peer_routes.push(JoinedSpacePeerRoute::new(
            identity.account_id(),
            destination.clone(),
        ));
        room_live_peer_routes.push(RoomLivePeerRoute::from_transport_binding(
            identity.account_id(),
            binding.clone(),
        ));
        room_live_same_account_device_routes =
            room_live_same_account_device_routes.saturating_add(1);
        manifest_refresh.push(ManifestRefreshRetryRoute::new(
            identity.account_id(),
            entry.device_id,
            entry.device_generation,
            destination,
        ));
        manifest_devices.insert((entry.device_id, entry.device_generation));
    }

    let report = AccountNetworkRouteReport {
        delivery_routes: delivery.len() as u16,
        room_join_bootstrap_routes: room_join_bootstrap.len() as u16,
        direct_only_peers,
        unresolved_delivery_peers,
        manifest_refresh_routes: manifest_refresh.len() as u16,
        unresolved_manifest_devices,
        account_sync_routes: account_sync.len() as u16,
        unresolved_account_sync_devices: unresolved_manifest_devices,
        joined_space_peer_routes: joined_space_peer_routes.len() as u16,
        room_live_contact_routes,
        room_live_same_account_device_routes,
    };
    Ok(AccountNetworkRoutes {
        authority_manifest_id: manifest.manifest_id,
        delivery_peers,
        room_join_bootstrap_peers,
        manifest_devices,
        report,
        delivery,
        room_join_bootstrap,
        joined_space_peer_routes,
        room_live_peer_routes,
        manifest_refresh,
        account_sync,
    })
}

fn binding_destination(binding: &hub_core::manifest::TransportBinding) -> Option<IrohEndpointAddr> {
    let destination = endpoint_addr_from_hints(
        binding.unsigned.iroh_endpoint_id,
        &binding.unsigned.direct_addresses,
        &binding.unsigned.relay_urls,
    );
    if destination.is_err()
        && binding.unsigned.direct_addresses.is_empty()
        && binding.unsigned.relay_urls.is_empty()
    {
        IrohEndpointId::from_bytes(binding.unsigned.iroh_endpoint_id.as_bytes())
            .map(IrohEndpointAddr::new)
            .map_err(|_| hub_net::EndpointHintError::InvalidEndpointId)
            .ok()
    } else {
        destination.ok()
    }
}

pub(crate) async fn deliver_room_terminal_governance_once(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    obligation: OutgoingRoomTerminalGovernanceObligation,
    budget: SyncBudget,
) -> Result<RoomTerminalGovernanceProviderOutcome, RoomTerminalGovernanceRetryFailure> {
    let route = build_room_terminal_governance_route(&app, identity.account_id(), obligation)
        .map_err(|error| {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
                error.route_diagnostic_code(),
            )
        })?;
    let auth = RoomSyncNetworkAuth::new(app, identity, device).map_err(|error| {
        RoomTerminalGovernanceRetryFailure::new(
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
            100 + room_sync_network_diagnostic_code(&error),
        )
    })?;
    let session = auth
        .establish_terminal_provider(
            endpoint,
            route.destination,
            route.obligation,
            route.target_guard,
            route.peer_route_token,
        )
        .await
        .map_err(terminal_establish_failure)?;
    run_room_terminal_governance_provider(session, budget)
        .await
        .map_err(|error| {
            RoomTerminalGovernanceRetryFailure::new(
                if error.is_receipt_settlement() {
                    RoomTerminalGovernanceRetryFailureStage::ReceiptSettlement
                } else {
                    RoomTerminalGovernanceRetryFailureStage::SessionSyncAdmission
                },
                error.code(),
            )
        })
}

pub(crate) async fn deliver_room_terminal_governance_acceptance_once(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    work: DueRoomTerminalGovernanceAcceptanceWork,
) -> Result<(), RoomTerminalGovernanceRetryFailure> {
    let route =
        build_room_terminal_governance_acceptance_route(&app, identity, work).map_err(|error| {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
                error.route_diagnostic_code(),
            )
        })?;
    let auth = RoomSyncNetworkAuth::new(app, identity, device).map_err(|error| {
        RoomTerminalGovernanceRetryFailure::new(
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
            100 + room_sync_network_diagnostic_code(&error),
        )
    })?;
    let session = auth
        .establish_terminal_acceptance_target(
            endpoint,
            route.destination,
            route.work,
            route.peer_route_token,
        )
        .await
        .map_err(terminal_acceptance_establish_failure)?;
    run_room_terminal_governance_acceptance_target(session)
        .await
        .map_err(|error| {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::ReceiptSettlement,
                error.diagnostic_code(),
            )
        })
}

#[derive(Clone, Debug)]
struct RoomTerminalGovernanceAcceptanceRoute {
    work: DueRoomTerminalGovernanceAcceptanceWork,
    destination: IrohEndpointAddr,
    peer_route_token: PeerCurrentCardToken,
}

fn build_room_terminal_governance_acceptance_route(
    app: &HubApp,
    identity: LocalIdentity,
    work: DueRoomTerminalGovernanceAcceptanceWork,
) -> Result<RoomTerminalGovernanceAcceptanceRoute, RoomTerminalGovernanceAcceptanceDeliveryError> {
    let local_account_id = identity.account_id();
    let acceptance = &work.acceptance;
    let incoming = &work.incoming_notice;
    let receipt = &acceptance.receipt.unsigned;
    if acceptance.local_account_id != local_account_id
        || incoming.local_account_id != local_account_id
        || receipt.accepter_account_id != local_account_id
        || acceptance.local_device_id != identity.device_id()
        || acceptance.local_device_generation != identity.device_generation()
        || receipt.accepter_manifest_id != identity.manifest_id()
        || receipt.notice.target_account_id != local_account_id
        || receipt.notice.provider_account_id == local_account_id
        || receipt.notice.validate_shape().is_err()
        || acceptance.local_device_id != incoming.local_device_id
        || acceptance.local_device_generation != incoming.local_device_generation
        || receipt.accepter_device_id != acceptance.local_device_id
        || receipt.accepter_device_generation != acceptance.local_device_generation
        || incoming.notice != receipt.notice
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidRoute);
    }
    let current_acceptance = app
        .store()
        .room_terminal_governance()
        .acceptance_outbox(
            local_account_id,
            acceptance.local_device_id,
            acceptance.local_device_generation,
            receipt.notice.room_id,
            receipt.notice.terminal_operation_id,
        )?
        .ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::StaleWork)?;
    let current_notice = app
        .store()
        .room_terminal_governance()
        .incoming_notice(
            local_account_id,
            acceptance.local_device_id,
            acceptance.local_device_generation,
            receipt.notice.room_id,
            receipt.notice.terminal_operation_id,
        )?
        .ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::StaleWork)?;
    if current_acceptance != *acceptance || current_notice != *incoming {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::StaleWork);
    }

    let provider_account_id = receipt.notice.provider_account_id;
    let (snapshot, _) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local_account_id, provider_account_id)?;
    let snapshot =
        snapshot.ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::ProviderAuthorityMissing)?;
    if snapshot.frontier.refresh_required || snapshot.frontier != incoming.provider_frontier {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::StaleProviderAuthority);
    }
    let governance = validate_complete_governance(provider_account_id, &snapshot.operations)?;
    let authority = governance
        .authority_snapshot()
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::StaleProviderAuthority)?;
    let manifest = authority.manifest();
    if manifest.id_body.account_id != provider_account_id
        || manifest.manifest_id != incoming.provider_manifest_id
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::StaleProviderAuthority);
    }
    let provider = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == incoming.provider_device_id
                && entry.device_generation == incoming.provider_device_generation
        })
        .ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::StaleProviderAuthority)?;
    let (binding, peer_route_token) = selected_terminal_peer_binding(
        app,
        local_account_id,
        provider_account_id,
        manifest,
        provider,
    )
    .map_err(|()| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderBinding)?;
    if binding.unsigned.account_id != provider_account_id
        || binding.unsigned.device_id != incoming.provider_device_id
        || binding.unsigned.device_generation != incoming.provider_device_generation
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderBinding);
    }
    let destination = binding_destination(&binding)
        .ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderEndpoint)?;
    if destination.id.as_bytes() != binding.unsigned.iroh_endpoint_id.as_bytes() {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderEndpoint);
    }
    Ok(RoomTerminalGovernanceAcceptanceRoute {
        work,
        destination,
        peer_route_token,
    })
}

#[derive(Clone, Debug)]
struct RoomTerminalGovernanceRoute {
    obligation: OutgoingRoomTerminalGovernanceObligation,
    target_guard: PeerGovernanceFrontierGuard,
    destination: IrohEndpointAddr,
    peer_route_token: PeerCurrentCardToken,
}

fn build_room_terminal_governance_route(
    app: &HubApp,
    local_account_id: AccountId,
    obligation: OutgoingRoomTerminalGovernanceObligation,
) -> Result<RoomTerminalGovernanceRoute, RoomTerminalGovernanceDeliveryError> {
    if obligation.local_account_id != local_account_id
        || obligation.notice.provider_account_id != local_account_id
        || obligation.notice.target_account_id == local_account_id
        || obligation.notice.validate_shape().is_err()
    {
        return Err(RoomTerminalGovernanceDeliveryError::InvalidRoute);
    }
    let stored = app
        .store()
        .room_terminal_governance()
        .obligation(
            local_account_id,
            obligation.target_device_id,
            obligation.target_device_generation,
            obligation.notice.room_id,
            obligation.notice.terminal_operation_id,
        )?
        .ok_or(RoomTerminalGovernanceDeliveryError::StaleObligation)?;
    if stored != obligation {
        return Err(RoomTerminalGovernanceDeliveryError::StaleObligation);
    }

    let target_account_id = obligation.notice.target_account_id;
    let (snapshot, target_guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local_account_id, target_account_id)?;
    let snapshot = snapshot.ok_or(RoomTerminalGovernanceDeliveryError::TargetAuthorityMissing)?;
    if snapshot.frontier.refresh_required || snapshot.frontier != obligation.target_frontier {
        return Err(RoomTerminalGovernanceDeliveryError::StaleTargetAuthority);
    }
    let governance = validate_complete_governance(target_account_id, &snapshot.operations)?;
    let authority = governance
        .authority_snapshot()
        .map_err(|_| RoomTerminalGovernanceDeliveryError::StaleTargetAuthority)?;
    let manifest = authority.manifest();
    if manifest.id_body.account_id != target_account_id
        || manifest.manifest_id != obligation.target_manifest_id
        || manifest.id_body.generation != obligation.target_manifest_generation
    {
        return Err(RoomTerminalGovernanceDeliveryError::StaleTargetAuthority);
    }
    let target = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|target| {
            target.device_id == obligation.target_device_id
                && target.device_generation == obligation.target_device_generation
        })
        .ok_or(RoomTerminalGovernanceDeliveryError::StaleTargetAuthority)?;
    let (binding, peer_route_token) =
        selected_terminal_peer_binding(app, local_account_id, target_account_id, manifest, target)
            .map_err(|()| RoomTerminalGovernanceDeliveryError::InvalidTargetBinding)?;
    if binding.unsigned.account_id != target_account_id
        || binding.unsigned.device_id != obligation.target_device_id
        || binding.unsigned.device_generation != obligation.target_device_generation
    {
        return Err(RoomTerminalGovernanceDeliveryError::InvalidTargetBinding);
    }
    let destination = binding_destination(&binding)
        .ok_or(RoomTerminalGovernanceDeliveryError::InvalidTargetEndpoint)?;
    if destination.id.as_bytes() != binding.unsigned.iroh_endpoint_id.as_bytes() {
        return Err(RoomTerminalGovernanceDeliveryError::InvalidTargetEndpoint);
    }
    Ok(RoomTerminalGovernanceRoute {
        obligation,
        target_guard,
        destination,
        peer_route_token,
    })
}

fn selected_terminal_peer_binding(
    app: &HubApp,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    manifest: &DeviceManifest,
    entry: &ActiveDeviceEntry,
) -> Result<(TransportBinding, PeerCurrentCardToken), ()> {
    if local_account_id == peer_account_id || manifest.id_body.account_id != peer_account_id {
        return Err(());
    }
    let snapshot = app
        .store()
        .hub_cards()
        .current(peer_account_id)
        .map_err(|_| ())?
        .ok_or(())?;
    if snapshot.account_id() != peer_account_id
        || snapshot.manifest_id() != manifest.manifest_id
        || snapshot.manifest_generation() != manifest.id_body.generation
        || snapshot.manifest() != manifest
    {
        return Err(());
    }
    let selector = DeviceSelector {
        device_id: entry.device_id,
        device_generation: entry.device_generation,
    };
    let mut candidates = snapshot.transport_bindings().iter().filter(|binding| {
        binding.unsigned.device_id == selector.device_id
            && binding.unsigned.device_generation == selector.device_generation
    });
    let candidate = candidates.next().ok_or(())?;
    if candidates.next().is_some()
        || candidate.unsigned.account_id != peer_account_id
        || candidate.unsigned.addressing_generation
            < entry.transport_binding.unsigned.addressing_generation
    {
        return Err(());
    }
    verify_transport_binding(entry.signing_public_key, candidate).map_err(|_| ())?;
    let (selected, token) = app
        .store()
        .peer_transports()
        .selected_current_card_with_token(
            local_account_id,
            peer_account_id,
            selector,
            candidate.unsigned.iroh_endpoint_id,
        )
        .map_err(|_| ())?;
    if token.manifest_id() != manifest.manifest_id
        || token.manifest_generation() != manifest.id_body.generation
        || token.selector() != selector
        || token.selected_binding() != candidate
        || selected != *candidate
    {
        return Err(());
    }
    Ok((selected, token))
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RoomTerminalGovernanceDeliveryError {
    #[error("terminal-governance route does not match the local provider")]
    InvalidRoute,
    #[error("terminal-governance obligation changed before delivery")]
    StaleObligation,
    #[error("terminal-governance target authority is unavailable")]
    TargetAuthorityMissing,
    #[error("terminal-governance target authority changed before delivery")]
    StaleTargetAuthority,
    #[error("terminal-governance target transport binding is invalid")]
    InvalidTargetBinding,
    #[error("terminal-governance target endpoint is invalid")]
    InvalidTargetEndpoint,
    #[error(transparent)]
    TerminalStore(#[from] hub_store::RoomTerminalGovernanceStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
}

impl RoomTerminalGovernanceDeliveryError {
    const fn route_diagnostic_code(&self) -> u16 {
        match self {
            Self::InvalidRoute => 1,
            Self::StaleObligation => 2,
            Self::TargetAuthorityMissing => 3,
            Self::StaleTargetAuthority => 4,
            Self::InvalidTargetBinding => 5,
            Self::InvalidTargetEndpoint => 6,
            Self::TerminalStore(_) => 7,
            Self::PeerGovernance(_) => 8,
            Self::Governance(_) => 9,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RoomTerminalGovernanceAcceptanceDeliveryError {
    #[error("terminal-governance acceptance route does not match the local target")]
    InvalidRoute,
    #[error("terminal-governance acceptance work changed before delivery")]
    StaleWork,
    #[error("terminal-governance provider authority is unavailable")]
    ProviderAuthorityMissing,
    #[error("terminal-governance provider authority changed before delivery")]
    StaleProviderAuthority,
    #[error("terminal-governance provider transport binding is invalid")]
    InvalidProviderBinding,
    #[error("terminal-governance provider endpoint is invalid")]
    InvalidProviderEndpoint,
    #[error(transparent)]
    TerminalStore(#[from] hub_store::RoomTerminalGovernanceStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
}

impl RoomTerminalGovernanceAcceptanceDeliveryError {
    const fn route_diagnostic_code(&self) -> u16 {
        match self {
            Self::InvalidRoute => 1,
            Self::StaleWork => 2,
            Self::ProviderAuthorityMissing => 3,
            Self::StaleProviderAuthority => 4,
            Self::InvalidProviderBinding => 5,
            Self::InvalidProviderEndpoint => 6,
            Self::TerminalStore(_) => 7,
            Self::PeerGovernance(_) => 8,
            Self::Governance(_) => 9,
        }
    }
}

const fn room_sync_network_diagnostic_code(error: &RoomSyncNetworkError) -> u16 {
    match error {
        RoomSyncNetworkError::LocalIdentityMismatch => 1,
        RoomSyncNetworkError::LocalAccountNotMember => 2,
        RoomSyncNetworkError::InvalidLocalHello => 3,
        RoomSyncNetworkError::InvalidBootstrapGrant => 4,
        RoomSyncNetworkError::RecoveryRequired => 5,
        RoomSyncNetworkError::AccessChanged => 6,
        RoomSyncNetworkError::ClockUnavailable => 7,
        RoomSyncNetworkError::ClockOverflow => 8,
        RoomSyncNetworkError::Entropy(_) => 9,
        RoomSyncNetworkError::Canonical(_) => 10,
        RoomSyncNetworkError::Limit(_) => 11,
        RoomSyncNetworkError::Crypto(_) => 12,
        RoomSyncNetworkError::ManifestProof(_) => 13,
        RoomSyncNetworkError::ManifestAuthority(_) => 14,
        RoomSyncNetworkError::RoomAuthority(_) => 15,
        RoomSyncNetworkError::MemberProfile(_) => 16,
        RoomSyncNetworkError::PeerAuthorization(_) => 17,
    }
}

fn terminal_establish_failure(
    error: RoomTerminalGovernanceNetworkClientError,
) -> RoomTerminalGovernanceRetryFailure {
    match error {
        RoomTerminalGovernanceNetworkClientError::Network(error) => {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
                100 + room_sync_network_diagnostic_code(&error),
            )
        }
        RoomTerminalGovernanceNetworkClientError::Client(error) => {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::Connect,
                terminal_client_diagnostic_code(&error),
            )
        }
    }
}

fn terminal_acceptance_establish_failure(
    error: RoomTerminalGovernanceAcceptanceNetworkClientError,
) -> RoomTerminalGovernanceRetryFailure {
    match error {
        RoomTerminalGovernanceAcceptanceNetworkClientError::Network(error) => {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
                100 + room_sync_network_diagnostic_code(&error),
            )
        }
        RoomTerminalGovernanceAcceptanceNetworkClientError::Client(error) => {
            RoomTerminalGovernanceRetryFailure::new(
                RoomTerminalGovernanceRetryFailureStage::Connect,
                terminal_acceptance_client_diagnostic_code(&error),
            )
        }
    }
}

const fn terminal_client_diagnostic_code(
    error: &hub_net::RoomTerminalGovernanceClientError,
) -> u16 {
    match error {
        hub_net::RoomTerminalGovernanceClientError::Connect(error) => {
            terminal_connect_diagnostic_code(error)
        }
        hub_net::RoomTerminalGovernanceClientError::Stream(_) => 10,
        hub_net::RoomTerminalGovernanceClientError::Frame(_) => 11,
        hub_net::RoomTerminalGovernanceClientError::Service(_) => 12,
        hub_net::RoomTerminalGovernanceClientError::Protocol(_) => 13,
        hub_net::RoomTerminalGovernanceClientError::Io(_) => 14,
    }
}

const fn terminal_acceptance_client_diagnostic_code(
    error: &hub_net::RoomTerminalGovernanceAcceptanceClientError,
) -> u16 {
    match error {
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Connect(error) => {
            terminal_connect_diagnostic_code(error)
        }
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Stream(_) => 10,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Frame(_) => 11,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Service(_) => 12,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Protocol(_) => 13,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Io(_) => 14,
    }
}

const fn terminal_connect_diagnostic_code(error: &hub_net::HubConnectError) -> u16 {
    match error {
        hub_net::HubConnectError::Resource(_) => 1,
        hub_net::HubConnectError::Timeout => 2,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::SelfConnect { .. },
            ..
        }) => 3,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::NoAddress { .. },
            ..
        }) => 4,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::Noq { .. },
            ..
        }) => 5,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::InternalConsistencyError { .. },
            ..
        }) => 6,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::LocallyRejected { .. },
            ..
        }) => 7,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::EndpointClosed { .. },
            ..
        }) => 8,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect {
            source: iroh::endpoint::ConnectWithOptsError::InvalidAlpn { .. },
            ..
        }) => 9,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connect { .. }) => 15,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connecting { .. }) => 16,
        hub_net::HubConnectError::Connect(iroh::endpoint::ConnectError::Connection { .. }) => 17,
        hub_net::HubConnectError::Connect(_) => 18,
    }
}

fn now_ms() -> Result<u64, AccountNetworkRuntimeError> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| AccountNetworkRuntimeError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| AccountNetworkRuntimeError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountNetworkRuntimeError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error("account network runtime failed to shut down cleanly")]
    Shutdown,
    #[error("relationship publication recovery startup is fatal ({fatal_count} states): {error}")]
    RelationshipPublicationStartupFatal { fatal_count: usize, error: String },
    #[error(
        "account network startup failed and relationship recovery cleanup also failed: {startup}"
    )]
    StartupCleanup {
        startup: Box<AccountNetworkRuntimeError>,
    },
    #[error(
        "account network authority changed from {started_manifest_id:?} to {current_manifest_id:?}; runtime restart is required"
    )]
    AuthorityRestartRequired {
        started_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
    },
    #[error(transparent)]
    Protocol(Box<AccountProtocolServerError>),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    TransportBinding(#[from] hub_store::TransportBindingStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    DeliveryRetry(#[from] DeliveryRetryRuntimeError),
    #[error(transparent)]
    RoomJoinBootstrap(#[from] RoomJoinBootstrapRuntimeError),
    #[error(transparent)]
    MailboxInbox(#[from] MailboxInboxError),
    #[error(transparent)]
    LocalMailboxRoute(#[from] LocalMailboxRouteError),
    #[error(transparent)]
    MailboxPoll(#[from] MailboxPollRuntimeError),
    #[error(transparent)]
    ManifestRefresh(#[from] ManifestRefreshRetryRuntimeError),
    #[error(transparent)]
    AccountSync(#[from] AccountSyncRuntimeError),
    #[error(transparent)]
    JoinedSpaceLifecycle(#[from] JoinedSpaceLifecycleRuntimeError),
    #[error(transparent)]
    RoomDurabilityRepair(#[from] RoomDurabilityRepairRuntimeError),
    #[error("account recovery discovery could not start: {0}")]
    AccountRecoveryDiscovery(#[from] std::io::Error),
    #[error(transparent)]
    RelationshipPublication(#[from] RelationshipPublicationRuntimeError),
    #[error(transparent)]
    RoomTerminalGovernanceRetry(#[from] RoomTerminalGovernanceRetryRuntimeError),
    #[error(transparent)]
    ContentProviderLifecycle(#[from] ContentProviderLifecycleRuntimeError),
    #[error(transparent)]
    BrandingProviderLifecycle(#[from] RoomBrandingProviderLifecycleRuntimeError),
    #[error(transparent)]
    RoomLive(Box<crate::sync::RoomLiveNetworkError>),
    #[error(transparent)]
    PairingRuntime(#[from] crate::PairingRuntimeError),
    #[error(transparent)]
    LocalAccountActivation(#[from] crate::LocalAccountActivationError),
}

impl From<AccountProtocolServerError> for AccountNetworkRuntimeError {
    fn from(error: AccountProtocolServerError) -> Self {
        Self::Protocol(Box::new(error))
    }
}

#[cfg(all(test, windows))]
#[path = "account_network_runtime/publication_tests.rs"]
mod publication_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RoomGovernanceChange, RoomGovernanceUpdate, sync::RoomNetworkFixture};

    async fn terminal_route_fixture()
    -> (RoomNetworkFixture, OutgoingRoomTerminalGovernanceObligation) {
        let fixture = RoomNetworkFixture::new().await;
        fixture.install_reciprocal_peer_routes();
        let current = fixture
            .app_a
            .current_room_authority(fixture.room_id)
            .expect("current room authority");
        let revision = current.revision();
        drop(current);
        let changed = fixture
            .app_a
            .rooms()
            .change_governance(
                &fixture.device_a,
                fixture.room_id,
                RoomGovernanceUpdate {
                    expected_room_revision: revision,
                    change: RoomGovernanceChange::RevokeMember {
                        account_id: fixture.identity_b.account_id(),
                    },
                },
                now_ms().expect("current time"),
            )
            .await
            .expect("revoke room member");
        let operation_id = changed.operation_id.expect("terminal operation id");
        let obligation = fixture
            .app_a
            .store()
            .room_terminal_governance()
            .obligation(
                fixture.identity_a.account_id(),
                fixture.identity_b.device_id(),
                fixture.identity_b.device_generation(),
                fixture.room_id,
                operation_id,
            )
            .expect("read terminal obligation")
            .expect("terminal obligation");
        (fixture, obligation)
    }

    #[test]
    fn only_changed_route_rebuild_candidates_are_retryable() {
        let changed =
            AccountNetworkRuntimeError::RebuildAccountView(crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateChanged,
            ));
        let mismatch =
            AccountNetworkRuntimeError::RebuildAccountView(crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateMismatch,
            ));

        assert!(is_route_rebuild_race(&changed));
        assert!(!is_route_rebuild_race(&mismatch));
    }

    #[test]
    fn terminal_retry_codes_use_structured_route_and_connect_variants() {
        assert_eq!(
            RoomTerminalGovernanceDeliveryError::InvalidRoute.route_diagnostic_code(),
            1
        );
        assert_eq!(
            RoomTerminalGovernanceAcceptanceDeliveryError::StaleWork.route_diagnostic_code(),
            2
        );
        let outgoing_authority =
            terminal_establish_failure(RoomTerminalGovernanceNetworkClientError::Network(
                RoomSyncNetworkError::LocalIdentityMismatch,
            ));
        assert_eq!(
            outgoing_authority.stage,
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority
        );
        assert_eq!(outgoing_authority.code(), 101);
        let outgoing_resource =
            terminal_establish_failure(RoomTerminalGovernanceNetworkClientError::Client(
                hub_net::RoomTerminalGovernanceClientError::Connect(
                    hub_net::HubConnectError::Resource(hub_net::ProtocolResourceError::StreamLimit),
                ),
            ));
        assert_eq!(
            outgoing_resource.stage,
            RoomTerminalGovernanceRetryFailureStage::Connect
        );
        assert_eq!(outgoing_resource.code(), 1);
        let outgoing_timeout =
            terminal_establish_failure(RoomTerminalGovernanceNetworkClientError::Client(
                hub_net::RoomTerminalGovernanceClientError::Connect(
                    hub_net::HubConnectError::Timeout,
                ),
            ));
        assert_eq!(
            outgoing_timeout.stage,
            RoomTerminalGovernanceRetryFailureStage::Connect
        );
        assert_eq!(outgoing_timeout.code(), 2);
        assert_eq!(
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::Stream(
                hub_net::HubStreamError::Resource(hub_net::ProtocolResourceError::StreamLimit),
            )),
            10
        );
        assert_eq!(
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::Frame(
                hub_net::FrameIoError::ReadTimeout,
            )),
            11
        );
        assert_eq!(
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::Service(
                hub_net::RoomTerminalGovernanceServiceError::Unavailable("test"),
            )),
            12
        );
        assert_eq!(
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::Protocol(
                hub_net::RoomTerminalGovernanceProtocolError::HandshakeTimeout,
            )),
            13
        );
        assert_eq!(
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::Io(
                hub_net::RoomTerminalGovernanceIoError::InvalidSession,
            )),
            14
        );

        let acceptance_authority = terminal_acceptance_establish_failure(
            RoomTerminalGovernanceAcceptanceNetworkClientError::Network(
                RoomSyncNetworkError::AccessChanged,
            ),
        );
        assert_eq!(
            acceptance_authority.stage,
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority
        );
        assert_eq!(acceptance_authority.code(), 106);
        let acceptance_resource = terminal_acceptance_establish_failure(
            RoomTerminalGovernanceAcceptanceNetworkClientError::Client(
                hub_net::RoomTerminalGovernanceAcceptanceClientError::Connect(
                    hub_net::HubConnectError::Resource(hub_net::ProtocolResourceError::StreamLimit),
                ),
            ),
        );
        assert_eq!(
            acceptance_resource.stage,
            RoomTerminalGovernanceRetryFailureStage::Connect
        );
        assert_eq!(acceptance_resource.code(), 1);
        let acceptance_timeout = terminal_acceptance_establish_failure(
            RoomTerminalGovernanceAcceptanceNetworkClientError::Client(
                hub_net::RoomTerminalGovernanceAcceptanceClientError::Connect(
                    hub_net::HubConnectError::Timeout,
                ),
            ),
        );
        assert_eq!(
            acceptance_timeout.stage,
            RoomTerminalGovernanceRetryFailureStage::Connect
        );
        assert_eq!(acceptance_timeout.code(), 2);
        assert_eq!(
            terminal_acceptance_client_diagnostic_code(
                &hub_net::RoomTerminalGovernanceAcceptanceClientError::Stream(
                    hub_net::HubStreamError::Resource(hub_net::ProtocolResourceError::StreamLimit),
                ),
            ),
            10
        );
        assert_eq!(
            terminal_acceptance_client_diagnostic_code(
                &hub_net::RoomTerminalGovernanceAcceptanceClientError::Frame(
                    hub_net::FrameIoError::ReadTimeout,
                ),
            ),
            11
        );
        assert_eq!(
            terminal_acceptance_client_diagnostic_code(
                &hub_net::RoomTerminalGovernanceAcceptanceClientError::Service(
                    hub_net::RoomTerminalGovernanceServiceError::Unavailable("test"),
                ),
            ),
            12
        );
        assert_eq!(
            terminal_acceptance_client_diagnostic_code(
                &hub_net::RoomTerminalGovernanceAcceptanceClientError::Protocol(
                    hub_net::RoomTerminalGovernanceProtocolError::HandshakeTimeout,
                ),
            ),
            13
        );
        assert_eq!(
            terminal_acceptance_client_diagnostic_code(
                &hub_net::RoomTerminalGovernanceAcceptanceClientError::Io(
                    hub_net::RoomTerminalGovernanceAcceptanceIoError::InvalidSession,
                ),
            ),
            14
        );
    }

    #[tokio::test]
    async fn signed_route_hints_fail_closed_without_id_only_downgrade() {
        let fixture = RoomNetworkFixture::new().await;
        let mut binding = fixture
            .app_b
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: fixture.identity_b.account_id(),
                device_id: fixture.identity_b.device_id(),
                device_generation: fixture.identity_b.device_generation(),
            })
            .expect("read signed route")
            .expect("signed route");
        assert!(!binding.unsigned.direct_addresses.is_empty());
        binding.unsigned.relay_urls = hub_core::manifest::RelayUrls::new(vec![
            hub_core::bounded::BoundedString::new("not a relay URL".to_owned())
                .expect("bounded malformed relay URL"),
        ])
        .expect("bounded relay URLs");
        assert!(binding_destination(&binding).is_none());

        binding.unsigned.direct_addresses =
            hub_core::manifest::DirectAddresses::new(Vec::new()).expect("empty direct addresses");
        binding.unsigned.relay_urls =
            hub_core::manifest::RelayUrls::new(Vec::new()).expect("empty relay URLs");
        let id_only = binding_destination(&binding).expect("empty hints allow address lookup");
        assert_eq!(
            id_only.id.as_bytes(),
            binding.unsigned.iroh_endpoint_id.as_bytes()
        );
        assert_eq!(id_only.ip_addrs().count(), 0);
        assert_eq!(id_only.relay_urls().count(), 0);

        fixture.endpoint_b.close().await;
        fixture.endpoint_a.close().await;
    }

    #[tokio::test]
    async fn terminal_route_uses_exact_peer_governance_baseline_device() {
        let (fixture, obligation) = terminal_route_fixture().await;
        let route = build_room_terminal_governance_route(
            &fixture.app_a,
            fixture.identity_a.account_id(),
            obligation.clone(),
        )
        .expect("build exact terminal route");

        assert_eq!(route.obligation, obligation);
        assert_eq!(
            route.target_guard.local_account(),
            fixture.identity_a.account_id()
        );
        assert_eq!(
            route.target_guard.peer_account(),
            fixture.identity_b.account_id()
        );
        assert_eq!(
            route.destination.id.as_bytes(),
            fixture.identity_b.iroh_endpoint_id().as_bytes()
        );

        fixture.endpoint_b.close().await;
        fixture.endpoint_a.close().await;
    }

    #[tokio::test]
    async fn terminal_route_rejects_substituted_target_generation() {
        let (fixture, mut obligation) = terminal_route_fixture().await;
        obligation.target_device_generation = obligation
            .target_device_generation
            .checked_add(1)
            .expect("target generation increment");

        assert!(matches!(
            build_room_terminal_governance_route(
                &fixture.app_a,
                fixture.identity_a.account_id(),
                obligation,
            ),
            Err(RoomTerminalGovernanceDeliveryError::StaleObligation)
        ));

        fixture.endpoint_b.close().await;
        fixture.endpoint_a.close().await;
    }
}
