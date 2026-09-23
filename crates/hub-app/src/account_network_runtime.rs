use std::{collections::BTreeSet, sync::Arc, time::SystemTime};

#[cfg(test)]
use std::sync::{Mutex as TestMutex, MutexGuard as TestMutexGuard};

use hub_core::{
    device_sync::SyncBudget,
    ids::{AccountId, DeviceId, ManifestId},
    room_lifecycle::RoomScaleLimitProfile,
    wire::ContactState,
};
use hub_net::{
    EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, IrohScopedDialer,
    ScopedDialer, ScopedLink, ScopedLinkError, ScopedLinkFuture, ScopedListener,
    endpoint_addr_from_device_route, endpoint_addr_from_hints,
};
use hub_store::{
    DeviceRouteSelector, DueRoomTerminalGovernanceAcceptanceWork,
    IncomingRoomTerminalGovernanceNotice, LocalIdentity, OutgoingRoomTerminalGovernanceObligation,
    RoomDeviceRouteAvailability, RoomDeviceRouteSelection,
};
use tokio::sync::mpsc;

use crate::account_recovery_discovery::AccountRecoveryDiscoveryRuntime;
use crate::content_provider_live_runtime::RoomContentProviderLiveRuntime;
use crate::inbox_processing_runtime::InboxProcessingRuntime;
use crate::joined_space_lifecycle_runtime::{
    JoinedSpaceLifecycleRuntime, JoinedSpaceLifecycleRuntimeError, JoinedSpacePeerRoute,
};
use crate::room_branding_provider_live_runtime::RoomBrandingProviderLiveRuntime;
use crate::room_durability_repair_runtime::{
    RoomDurabilityRepairRuntime, RoomDurabilityRepairRuntimeConfig,
    RoomDurabilityRepairRuntimeError,
};
use crate::room_live_delivery_runtime::RoomLiveDeliveryRuntime;
use crate::room_live_prewarm_runtime::RoomLivePrewarmRuntime;
use crate::route_publication_runtime::{RoutePublicationRuntime, RoutePublicationStartupTargets};
use crate::scoped_attachment_fetch::{
    ScopedAttachmentFetchError, ScopedAttachmentFetchGuards, ScopedAttachmentFetchOutcome,
    ScopedSpaceAvatarFetchError, ScopedSpaceAvatarFetchOutcome, fetch_scoped_attachment_ciphertext,
    fetch_scoped_space_avatar_ciphertext,
};
use crate::scoped_room::ScopedRoomSessionRuntime;
use crate::sync::{
    RoomSyncAddressLookup, RoomSyncNetworkAuth, RoomSyncNetworkError,
    RoomTerminalGovernanceAcceptanceNetworkClientError, RoomTerminalGovernanceNetworkClientError,
    RoomTerminalGovernanceProviderOutcome, run_room_terminal_governance_acceptance_target,
    run_room_terminal_governance_provider,
};
use crate::{
    AccountProtocolServer, AccountProtocolServerError, AccountSyncRoute, AccountSyncRuntime,
    AccountSyncRuntimeConfig, AccountSyncRuntimeError, ContentProviderLifecycleRuntime,
    ContentProviderLifecycleRuntimeConfig, ContentProviderLifecycleRuntimeError,
    ContentResourceSignals, ContentServePolicyRuntime, DefaultMailboxRoute, DeliveryRetryRoute,
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError, HubApp,
    InboxProcessingFailure, InboxProcessingRuntimeConfig, InboxProcessingRuntimeError,
    InboxProcessingRuntimeSnapshot, IncomingAudioSessions, LocalMailboxRouteError, MailboxInbox,
    MailboxInboxError, MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot, RoomBrandingProviderLifecycleRuntime,
    RoomBrandingProviderLifecycleRuntimeConfig, RoomBrandingProviderLifecycleRuntimeError,
    RoomBrandingRecoveryRuntime, RoomBrandingRecoveryRuntimeConfig,
    RoomTerminalGovernanceRetryFailure, RoomTerminalGovernanceRetryFailureStage,
    RoomTerminalGovernanceRetryRuntime, RoomTerminalGovernanceRetryRuntimeConfig,
    RoomTerminalGovernanceRetryRuntimeError, RoutePublicationRuntimeConfig,
    RoutePublicationRuntimeError,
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
    /// Static accepted-contact route candidates available to legacy consumers.
    pub static_contact_route_candidates: u16,
    /// Static sibling-device route candidates available to legacy consumers.
    pub static_same_account_device_route_candidates: u16,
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
    pub inbox_processing: InboxProcessingRuntimeConfig,
    pub route_publication: RoutePublicationRuntimeConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkChildRuntime {
    AttachmentReconciliation,
    ContentProviderLifecycle,
    RoomContentProviderLive,
    RoomBrandingProviderLifecycle,
    RoomBrandingProviderLive,
    RoomBrandingRecovery,
    ProtocolServer,
    MailboxPoll,
    AccountRecoveryDiscovery,
    JoinedSpaceLifecycle,
    ScopedRoomSessions,
    RoomDurabilityRepair,
    RoomLiveDelivery,
    RoomLivePrewarm,
    RoomJoinBootstrap,
    AccountSync,
    RoutePublication,
    ManifestRefresh,
    DeliveryRetry,
    RoomTerminalGovernanceRetry,
    InboxProcessing,
    RelationshipPublication,
}

impl AccountNetworkChildRuntime {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::AttachmentReconciliation => "attachment_reconciliation",
            Self::ContentProviderLifecycle => "content_provider_lifecycle",
            Self::RoomContentProviderLive => "room_content_provider_live",
            Self::RoomBrandingProviderLifecycle => "room_branding_provider_lifecycle",
            Self::RoomBrandingProviderLive => "room_branding_provider_live",
            Self::RoomBrandingRecovery => "room_branding_recovery",
            Self::ProtocolServer => "protocol_server",
            Self::MailboxPoll => "mailbox_poll",
            Self::AccountRecoveryDiscovery => "account_recovery_discovery",
            Self::JoinedSpaceLifecycle => "joined_space_lifecycle",
            Self::ScopedRoomSessions => "scoped_room_sessions",
            Self::RoomDurabilityRepair => "room_durability_repair",
            Self::RoomLiveDelivery => "room_live_delivery",
            Self::RoomLivePrewarm => "room_live_prewarm",
            Self::RoomJoinBootstrap => "room_join_bootstrap",
            Self::AccountSync => "account_sync",
            Self::RoutePublication => "route_publication",
            Self::ManifestRefresh => "manifest_refresh",
            Self::DeliveryRetry => "delivery_retry",
            Self::RoomTerminalGovernanceRetry => "room_terminal_governance_retry",
            Self::InboxProcessing => "inbox_processing",
            Self::RelationshipPublication => "relationship_publication",
        }
    }
}

fn observe_child_shutdown(
    first_failed: &mut Option<AccountNetworkChildRuntime>,
    child: AccountNetworkChildRuntime,
    failed: bool,
) {
    if failed && first_failed.is_none() {
        *first_failed = Some(child);
    }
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
    route_publication: RoutePublicationRuntime,
    room_live_delivery: RoomLiveDeliveryRuntime,
    room_live_prewarm: RoomLivePrewarmRuntime,
    room_durability_repair: RoomDurabilityRepairRuntime,
    joined_space_lifecycle: JoinedSpaceLifecycleRuntime,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    relationship_publication: RelationshipPublicationRuntime,
    room_terminal_governance_retry: RoomTerminalGovernanceRetryRuntime,
    inbox_processing: InboxProcessingRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
    content: Option<AccountContentRuntimes>,
    server: AccountProtocolServer,
    /// ADR 0055 plan slice S23c2b: per-content-id fetch mutual exclusion
    /// for [`Self::fetch_scoped_attachment`] -- see
    /// [`ScopedAttachmentFetchGuards`]'s own doc. One instance for this
    /// account's whole runtime lifetime, exactly like every other
    /// per-account registry this struct owns.
    scoped_attachment_fetch_guards: ScopedAttachmentFetchGuards,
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
                let mut starting_content =
                    StartingContent::new(server, serve, content.blobs().clone());
                let attachment_reconciliation =
                    crate::space_attachment_reconciliation_runtime::SpaceAttachmentReconciliationRuntime::spawn(
                        Arc::clone(&app),
                        starting_content.server().identity().account_id(),
                        content.blobs().clone(),
                        starting_content.server().signing_device(),
                    );
                starting_content.attachment_reconciliation = Some(attachment_reconciliation);
                let lifecycle = match ContentProviderLifecycleRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    starting_content.server().signing_device(),
                    signals,
                    ContentProviderLifecycleRuntimeConfig::default(),
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        return Err(Self::stop_content_after_startup_error(
                            starting_content,
                            relationship_publication,
                            error.into(),
                        )
                        .await);
                    }
                };
                starting_content.lifecycle = Some(lifecycle);
                let room_claims = starting_content
                    .lifecycle
                    .as_mut()
                    .expect("staged content provider lifecycle is present")
                    .take_room_claims()
                    .expect("room claim receiver is taken once by account runtime");
                let live = RoomContentProviderLiveRuntime::spawn(
                    Arc::clone(&app),
                    starting_content.server().identity(),
                    starting_content.server().room_live_sessions(),
                    room_claims,
                );
                starting_content.live = Some(live);
                let lifecycle_startup = starting_content
                    .lifecycle
                    .as_mut()
                    .expect("staged content provider lifecycle is present")
                    .wait_startup()
                    .await;
                if let Err(error) = lifecycle_startup {
                    return Err(Self::stop_content_after_startup_error(
                        starting_content,
                        relationship_publication,
                        error.into(),
                    )
                    .await);
                }
                let branding_lifecycle = match RoomBrandingProviderLifecycleRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    starting_content.server().signing_device(),
                    RoomBrandingProviderLifecycleRuntimeConfig::default(),
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        return Err(Self::stop_content_after_startup_error(
                            starting_content,
                            relationship_publication,
                            error.into(),
                        )
                        .await);
                    }
                };
                starting_content.branding_lifecycle = Some(branding_lifecycle);
                let branding_claims = starting_content
                    .branding_lifecycle
                    .as_mut()
                    .expect("staged branding provider lifecycle is present")
                    .take_room_claims()
                    .expect("branding claim receiver is taken once by account runtime");
                let branding_live = RoomBrandingProviderLiveRuntime::spawn(
                    Arc::clone(&app),
                    content.blobs().clone(),
                    starting_content.server().identity(),
                    starting_content.server().room_live_sessions(),
                    branding_claims,
                );
                starting_content.branding_live = Some(branding_live);
                // Branding availability is optional product state. A failed
                // startup pass remains observable and retries on later ticks;
                // it never blocks account networking or Space access.
                let _ = starting_content
                    .branding_lifecycle
                    .as_mut()
                    .expect("staged branding provider lifecycle is present")
                    .wait_startup()
                    .await;
                let branding_recovery = RoomBrandingRecoveryRuntime::spawn(
                    Arc::clone(&app),
                    starting_content.server().endpoint().clone(),
                    content.blobs().clone(),
                    RoomBrandingRecoveryRuntimeConfig::default(),
                )
                .ok();
                starting_content.branding_recovery = branding_recovery;
                let (server, content) = starting_content.into_final();
                (server, Some(content))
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
        match Self::start_backgrounds(Arc::clone(&app), &server, mailbox, mode, config).await {
            Ok(backgrounds) => {
                let mut inbox_processing = match InboxProcessingRuntime::spawn(
                    Arc::clone(&app),
                    config.inbox_processing,
                ) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        return Err(Self::stop_after_background_startup_error(
                            backgrounds,
                            None,
                            relationship_publication,
                            content,
                            server,
                            error.into(),
                        )
                        .await);
                    }
                };
                let startup = match inbox_processing.wait_startup().await {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        return Err(Self::stop_after_background_startup_error(
                            backgrounds,
                            Some(inbox_processing),
                            relationship_publication,
                            content,
                            server,
                            error.into(),
                        )
                        .await);
                    }
                };
                if startup.fatal {
                    return Err(Self::stop_after_background_startup_error(
                        backgrounds,
                        Some(inbox_processing),
                        relationship_publication,
                        content,
                        server,
                        AccountNetworkRuntimeError::InboxProcessingStartupFatal {
                            error: startup
                                .last_failure
                                .map(|failure| failure.to_string())
                                .unwrap_or_else(|| "fatal inbox processing state".to_owned()),
                        },
                    )
                    .await);
                }
                Ok(Self {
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
                    route_publication: backgrounds.route_publication,
                    room_live_delivery: backgrounds.room_live_delivery,
                    room_live_prewarm: backgrounds.room_live_prewarm,
                    room_durability_repair: backgrounds.room_durability_repair,
                    joined_space_lifecycle: backgrounds.joined_space_lifecycle,
                    scoped_room_sessions: backgrounds.scoped_room_sessions,
                    room_terminal_governance_retry: backgrounds.room_terminal_governance_retry,
                    inbox_processing,
                    recovery_discovery: backgrounds.recovery_discovery,
                    relationship_publication,
                    content,
                    server,
                    scoped_attachment_fetch_guards: ScopedAttachmentFetchGuards::default(),
                })
            }
            Err(error) => {
                let mut cleanup_child = None;
                observe_child_shutdown(
                    &mut cleanup_child,
                    AccountNetworkChildRuntime::RelationshipPublication,
                    relationship_publication.shutdown().await.is_err(),
                );
                let content_child = if let Some(content) = content {
                    content.shutdown(server).await
                } else {
                    server
                        .shutdown()
                        .await
                        .is_err()
                        .then_some(AccountNetworkChildRuntime::ProtocolServer)
                };
                if cleanup_child.is_none() {
                    cleanup_child = content_child;
                }
                if let Some(child) = cleanup_child {
                    Err(AccountNetworkRuntimeError::StartupCleanup {
                        startup: Box::new(error),
                        child,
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
                child: AccountNetworkChildRuntime::RelationshipPublication,
            }
        } else {
            startup
        }
    }

    async fn stop_content_after_startup_error(
        content: StartingContent,
        relationship_publication: RelationshipPublicationRuntime,
        startup: AccountNetworkRuntimeError,
    ) -> AccountNetworkRuntimeError {
        let mut cleanup_child = content.shutdown().await;
        observe_child_shutdown(
            &mut cleanup_child,
            AccountNetworkChildRuntime::RelationshipPublication,
            relationship_publication.shutdown().await.is_err(),
        );
        if let Some(child) = cleanup_child {
            AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(startup),
                child,
            }
        } else {
            startup
        }
    }

    async fn stop_after_background_startup_error(
        backgrounds: AccountNetworkBackgrounds,
        inbox_processing: Option<InboxProcessingRuntime>,
        relationship_publication: RelationshipPublicationRuntime,
        content: Option<AccountContentRuntimes>,
        server: AccountProtocolServer,
        startup: AccountNetworkRuntimeError,
    ) -> AccountNetworkRuntimeError {
        let mut cleanup_child = None;
        if let Some(runtime) = inbox_processing {
            observe_child_shutdown(
                &mut cleanup_child,
                AccountNetworkChildRuntime::InboxProcessing,
                runtime.shutdown().await.is_err(),
            );
        }
        if let Some(child) = backgrounds.shutdown().await
            && cleanup_child.is_none()
        {
            cleanup_child = Some(child);
        }
        observe_child_shutdown(
            &mut cleanup_child,
            AccountNetworkChildRuntime::RelationshipPublication,
            relationship_publication.shutdown().await.is_err(),
        );
        if let Some(content) = content {
            let child = content.shutdown(server).await;
            if cleanup_child.is_none() {
                cleanup_child = child;
            }
        } else {
            observe_child_shutdown(
                &mut cleanup_child,
                AccountNetworkChildRuntime::ProtocolServer,
                server.shutdown().await.is_err(),
            );
        }
        if let Some(child) = cleanup_child {
            AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(startup),
                child,
            }
        } else {
            startup
        }
    }

    async fn start_backgrounds(
        app: Arc<HubApp>,
        server: &AccountProtocolServer,
        mailbox: &DefaultMailboxRoute,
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
        let manifest_devices = routes.manifest_devices.clone();
        let route_publication_startup_targets = routes.route_publication_startup_targets.clone();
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
        let mut backgrounds = StartingBackgrounds::new(delivery_retry);
        let room_join_bootstrap = match RoomJoinBootstrapRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity.account_id(),
            routes.room_join_bootstrap,
            config.room_join_bootstrap,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.room_join_bootstrap = Some(room_join_bootstrap);
        let manifest_refresh = match ManifestRefreshRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            Arc::clone(&device),
            routes.manifest_refresh,
            config.manifest_refresh,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.manifest_refresh = Some(manifest_refresh);
        let account_sync = match AccountSyncRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            routes.account_sync,
            config.account_sync,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.account_sync = Some(account_sync);
        let room_durability_repair = match RoomDurabilityRepairRuntime::spawn(
            Arc::clone(&app),
            identity,
            RoomDurabilityRepairRuntimeConfig::default(),
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.room_durability_repair = Some(room_durability_repair);
        let durability_startup = backgrounds
            .room_durability_repair
            .as_mut()
            .expect("staged durability repair is present")
            .wait_startup()
            .await;
        if let Err(error) = durability_startup {
            return Err(backgrounds.fail(error.into()).await);
        }
        let joined_space_lifecycle = match JoinedSpaceLifecycleRuntime::spawn_with_address_lookup(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            joined_space_peer_routes,
            RoomSyncAddressLookup::for_endpoint_mode(mode),
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.joined_space_lifecycle = Some(joined_space_lifecycle);
        // ADR 0055 plan slice S11c: the scoped room session scheduler.
        // `AccountProtocolServer::start_inner` already registered the
        // scoped ALPN on the shared production router and is the only
        // caller of `start_backgrounds` for a freshly started `server`, so
        // its inbound-link receiver is always present here exactly once.
        let scoped_room_inbound = server.take_scoped_room_inbound_sessions().expect(
            "a freshly started server's scoped room inbound receiver is taken exactly once, \
             here",
        );
        let scoped_room_sessions = ScopedRoomSessionRuntime::spawn(
            Arc::clone(&app),
            identity,
            Arc::clone(&device),
            Arc::new(IrohScopedDialer::new(endpoint.clone())) as Arc<dyn ScopedDialer>,
            Arc::new(ChannelScopedListener::new(scoped_room_inbound)) as Arc<dyn ScopedListener>,
        );
        backgrounds.scoped_room_sessions = Some(scoped_room_sessions);
        let room_terminal_governance_retry = match RoomTerminalGovernanceRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
            config.room_terminal_governance_retry,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.room_terminal_governance_retry = Some(room_terminal_governance_retry);
        let inbox = match MailboxInbox::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority,
        ) {
            Ok(inbox) => Arc::new(inbox),
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        let now = match now_ms() {
            Ok(now) => now,
            Err(error) => return Err(backgrounds.fail(error).await),
        };
        let destinations = match app.mailbox_poll_destinations(identity.account_id(), now) {
            Ok(destinations) => destinations,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        let mailbox_poll = match MailboxPollRuntime::spawn_many(
            inbox,
            endpoint,
            destinations,
            config.mailbox_poll,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        backgrounds.mailbox_poll = Some(mailbox_poll);
        let recovery_discovery = if mode == EndpointMode::LocalOnly {
            None
        } else {
            match server.recovery_context() {
                Some(context) => match AccountRecoveryDiscoveryRuntime::spawn(
                    Arc::clone(&app),
                    server.endpoint().clone(),
                    context,
                ) {
                    Ok(runtime) => Some(runtime),
                    Err(error) => return Err(backgrounds.fail(error.into()).await),
                },
                None => None,
            }
        };
        backgrounds.recovery_discovery = recovery_discovery;
        backgrounds.room_live_delivery = Some(RoomLiveDeliveryRuntime::spawn(
            Arc::clone(&app),
            identity,
            server.room_live_sessions(),
        ));
        backgrounds.room_live_prewarm = Some(RoomLivePrewarmRuntime::spawn(
            Arc::clone(&app),
            identity,
            server.room_live_sessions(),
        ));
        let mut route_publication = match RoutePublicationRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            identity,
            Arc::clone(&device),
            mailbox.clone(),
            server.room_live_sessions(),
            route_publication_startup_targets,
            config.route_publication,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        if let Err(error) = route_publication.wait_startup().await {
            if route_publication.shutdown().await.is_err() {
                return Err(backgrounds
                    .fail(AccountNetworkRuntimeError::StartupCleanup {
                        startup: Box::new(error.into()),
                        child: AccountNetworkChildRuntime::RoutePublication,
                    })
                    .await);
            }
            return Err(backgrounds.fail(error.into()).await);
        }
        backgrounds.route_publication = Some(route_publication);
        Ok(backgrounds.into_backgrounds(
            authority_manifest_id,
            delivery_peers,
            room_join_bootstrap_peers,
            manifest_devices,
            routes.report,
        ))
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
    pub fn room_live_diagnostic_snapshot(&self) -> crate::RoomLiveDiagnosticSnapshot {
        self.server.room_live_sessions().diagnostic_snapshot()
    }

    #[must_use]
    pub fn route_publication_snapshot(&self) -> Option<crate::RoutePublicationSnapshot> {
        self.route_publication
            .subscribe()
            .borrow()
            .as_ref()
            .copied()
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

    pub(crate) async fn retry_delivery(
        &self,
        peer_account: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
    ) -> Result<crate::DeliveryRetryRuntimeReport, AccountNetworkRuntimeError> {
        self.delivery_retry
            .flush_delivery_now(
                self.identity().account_id(),
                peer_account,
                delivery_id,
                now_ms,
            )
            .await
            .map_err(Into::into)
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

    pub(crate) fn joined_space_lifecycle_commands(
        &self,
    ) -> crate::joined_space_lifecycle_runtime::RoomLifecycleCommandHandle {
        self.joined_space_lifecycle.command_handle()
    }

    #[must_use]
    pub fn joined_space_lifecycle_sync_diagnostic_snapshot(
        &self,
    ) -> crate::RoomLifecycleSyncDiagnosticSnapshot {
        self.joined_space_lifecycle.sync_diagnostic_snapshot()
    }

    pub async fn retry_joined_space_lifecycle(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<crate::RoomLifecycleRecoveryOutcome, crate::RoomLifecycleRecoveryCommandError> {
        self.joined_space_lifecycle.retry_room(room_id).await
    }

    /// ADR 0055 plan slice S15: redeems an out-of-band scoped invite ticket
    /// by dialing its issuer and running the join exchange, leaving the
    /// established session in the scoped session runtime's own hands so it
    /// keeps syncing afterwards. Explicit, and never retried on its own:
    /// accepting an invite is a person's decision and its failure is theirs
    /// to see, which is why this forwards a typed error rather than the
    /// "try again later" every reconcile-driven dial reports.
    pub async fn redeem_scoped_invite(
        &self,
        ticket: crate::ScopedInviteTicket,
    ) -> Result<hub_core::ids::RoomId, crate::ScopedInviteRedemptionError> {
        self.scoped_room_sessions.redeem_invite(ticket).await
    }

    /// ADR 0055 plan slice S25b2, owner decision 23: redeems a
    /// [`crate::ScopedJoinLink`] by dialing its own device and asking to
    /// join, leaving a joined session in the scoped session runtime's own
    /// hands so it keeps syncing afterward -- the join-link counterpart of
    /// [`Self::redeem_scoped_invite`], forwarded the same way. `display_name`
    /// is this account's own bounded, self-asserted name, shown to whichever
    /// member later decides the request.
    pub async fn redeem_scoped_join_link(
        &self,
        link: crate::ScopedJoinLink,
        display_name: Option<String>,
    ) -> Result<crate::ScopedJoinLinkRedemption, crate::ScopedJoinLinkRedemptionError> {
        self.scoped_room_sessions
            .redeem_join_link(link, display_name)
            .await
    }

    /// ADR 0055 plan slice S25b2, owner decision 23: builds a
    /// [`crate::ScopedJoinLink`] naming `room_id` and this runtime's own
    /// endpoint -- since ADR 0055 plan slice S17b its full dialable address
    /// ([`Self::scoped_endpoint_hint`]), refused with
    /// [`crate::ScopedJoinLinkCreateError::EndpointHint`] when it has none;
    /// see [`crate::scoped_room::ScopedRoomUseCases::create_join_link`]'s
    /// own doc for exactly which local standing this refuses without. Not
    /// forwarded through `scoped_room_sessions`: unlike redeeming a link,
    /// building one touches no session state, only this account's own
    /// already-admitted local Space state and its own endpoint.
    pub fn create_scoped_join_link(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<crate::ScopedJoinLink, crate::ScopedJoinLinkCreateError> {
        let issuer_endpoint_hint = self.scoped_endpoint_hint()?;
        self.app
            .scoped_rooms()
            .create_join_link(room_id, issuer_endpoint_hint)
    }

    /// ADR 0055 plan slice S17b: this runtime's own dialable address as a
    /// scoped invite ticket or join link carries it -- its endpoint id plus
    /// the direct addresses and relay URLs its live endpoint reports right
    /// now, read the way `prepare_friend_invite`'s own device route reads
    /// them -- refused when the endpoint reports none (see
    /// [`crate::ScopedEndpointHint::from_endpoint_addr`]), so a link is
    /// never created with nothing a peer could dial without discovery.
    pub fn scoped_endpoint_hint(
        &self,
    ) -> Result<crate::ScopedEndpointHint, crate::ScopedEndpointHintError> {
        crate::ScopedEndpointHint::from_endpoint_addr(&self.endpoint_addr())
    }

    /// ADR 0055 plan slice S23c2a, owner decision 21: requests a one-use
    /// scoped attachment permit from a connected peer's own live session --
    /// see [`crate::scoped_room::ScopedRoomSessionRuntime::request_attachment_permit`]'s
    /// own doc for the correlation, timeout and outstanding-request bound
    /// this enforces. Forwarded the same way [`Self::redeem_scoped_invite`]
    /// is.
    pub async fn request_scoped_attachment_permit(
        &self,
        room_id: hub_core::ids::RoomId,
        peer_account_id: AccountId,
        origin_operation_id: hub_core::ids::RoomOperationId,
    ) -> Result<crate::ScopedAttachmentPermitGrant, crate::ScopedAttachmentPermitRequestError> {
        self.scoped_room_sessions
            .request_attachment_permit(room_id, peer_account_id, origin_operation_id)
            .await
    }

    /// ADR 0055 plan slice S23c2a: the account ids of every peer this
    /// account currently holds a live scoped sync session with in
    /// `room_id` -- for a caller (S23c2b) that wants to try more than one
    /// peer in turn for the same attachment. See
    /// [`crate::scoped_room::ScopedRoomSessionRuntime::connected_peers`]'s
    /// own doc.
    pub async fn scoped_room_connected_peers(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Vec<AccountId> {
        self.scoped_room_sessions.connected_peers(room_id).await
    }

    /// ADR 0055 plan slice S23c2b, owner decision 21: downloads one scoped
    /// `ATTACHMENT` this device has not fetched yet -- `origin_operation_id`,
    /// referenced from `create_operation_id`'s own decrypted payload in
    /// `channel_id` -- turning its projection from
    /// [`crate::ScopedAttachmentState::NotDownloaded`] to
    /// [`crate::ScopedAttachmentState::Available`] on success. See
    /// [`crate::scoped_attachment_fetch`]'s own module doc for the full
    /// shape: the message's own decrypted reference is the sole local
    /// authority for what is fetched and how the downloaded bytes are
    /// verified, a peer's own permit grant is trusted only once it agrees
    /// with that reference, and every connected peer in `room_id`
    /// ([`Self::scoped_room_connected_peers`]) is tried in turn
    /// ([`Self::request_scoped_attachment_permit`]) before this reports
    /// failure. Resolves this account's own device and content blob store
    /// the same way [`Self::signing_device`]/every other content-dependent
    /// call here already does, rather than taking either from the caller.
    pub async fn fetch_scoped_attachment(
        &self,
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
        create_operation_id: hub_core::ids::RoomOperationId,
        origin_operation_id: hub_core::ids::RoomOperationId,
    ) -> Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
        let blobs = self
            .content_blobs()
            .ok_or(ScopedAttachmentFetchError::ContentUnavailable)?;
        let device = self.signing_device();
        fetch_scoped_attachment_ciphertext(
            Arc::clone(&self.app),
            self.server.endpoint(),
            blobs,
            &self.scoped_room_sessions,
            &self.scoped_attachment_fetch_guards,
            &device,
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        )
        .await
    }

    /// ADR 0055 plan slice S24b, owner decision 22: downloads `room_id`'s
    /// current members-only Space avatar ciphertext -- the avatar
    /// counterpart of [`Self::fetch_scoped_attachment`], turning its
    /// projection from unavailable to available
    /// (`crate::ScopedSpaceAvatarSummary::available`) on success. See
    /// [`crate::scoped_attachment_fetch`]'s own module doc for the shared
    /// machinery this reuses (the reference/avatar is the sole local
    /// authority for what is fetched, every connected peer in `room_id` is
    /// tried in turn). Resolves this account's own content blob store the
    /// same way [`Self::fetch_scoped_attachment`] does; unlike that method,
    /// no signing device is needed -- resolving the avatar's own current
    /// ciphertext identity needs only this device's already-admitted local
    /// state, never a channel epoch key.
    pub async fn fetch_scoped_space_avatar(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<ScopedSpaceAvatarFetchOutcome, ScopedSpaceAvatarFetchError> {
        let blobs = self
            .content_blobs()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        fetch_scoped_space_avatar_ciphertext(
            Arc::clone(&self.app),
            self.server.endpoint(),
            blobs,
            &self.scoped_room_sessions,
            &self.scoped_attachment_fetch_guards,
            room_id,
        )
        .await
    }

    /// This account's own content blob store, if its content runtime is
    /// active -- see [`AccountContentRuntimes::blobs`]'s own doc for why
    /// this is the one place `content` is ever read back out after
    /// startup.
    fn content_blobs(&self) -> Option<&FilesystemBlobStore> {
        self.content.as_ref().map(|content| &content.blobs)
    }

    #[must_use]
    pub fn room_durability_repair_snapshot(
        &self,
    ) -> Option<crate::RoomDurabilityRepairRuntimeSnapshot> {
        *self.room_durability_repair.subscribe().borrow()
    }

    #[must_use]
    pub fn room_branding_recovery_snapshot(
        &self,
    ) -> Option<crate::RoomBrandingRecoveryRuntimeSnapshot> {
        let snapshots = self
            .content
            .as_ref()?
            .branding_recovery
            .as_ref()?
            .snapshot();
        let snapshot = snapshots.borrow().clone();
        snapshot
    }

    #[must_use]
    pub fn inbox_processing_snapshot(&self) -> InboxProcessingRuntimeSnapshot {
        self.inbox_processing.snapshot()
    }

    pub fn require_inbox_processing_healthy(&self) -> Result<(), AccountNetworkRuntimeError> {
        self.inbox_processing
            .require_healthy()
            .map_err(|failure| AccountNetworkRuntimeError::InboxProcessingFatal { failure })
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
        let mailbox_destinations_changed = self
            .mailbox_poll
            .replace_destinations(mailbox_destinations)
            .await?;
        for route in routes.delivery {
            let peer_account = route.peer_account();
            if self.delivery_retry.upsert_route(route).await? {
                self.app
                    .signal_delivery_retry(identity.account_id(), peer_account);
            }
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
        let _ = self.route_publication.wake()?;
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
            route_publication,
            room_live_delivery,
            room_live_prewarm,
            room_durability_repair,
            joined_space_lifecycle,
            scoped_room_sessions,
            relationship_publication,
            room_terminal_governance_retry,
            inbox_processing,
            recovery_discovery,
            content,
            server,
            ..
        } = self;
        let mut first_failed = None;
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::MailboxPoll,
            mailbox_poll.shutdown().await.is_err(),
        );
        if let Some(recovery_discovery) = recovery_discovery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                recovery_discovery.shutdown().await.is_err(),
            );
        }
        let joined_space_lifecycle_error = joined_space_lifecycle.shutdown().await.err();
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::JoinedSpaceLifecycle,
            joined_space_lifecycle_error.is_some(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ScopedRoomSessions,
            scoped_room_sessions.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomDurabilityRepair,
            room_durability_repair.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomLiveDelivery,
            room_live_delivery.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomLivePrewarm,
            room_live_prewarm.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomJoinBootstrap,
            room_join_bootstrap.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::AccountSync,
            account_sync.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoutePublication,
            route_publication.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ManifestRefresh,
            manifest_refresh.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::DeliveryRetry,
            delivery_retry.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomTerminalGovernanceRetry,
            room_terminal_governance_retry.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::InboxProcessing,
            inbox_processing.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RelationshipPublication,
            relationship_publication.shutdown().await.is_err(),
        );
        if let Some(content) = content {
            let child = content.shutdown(server).await;
            if first_failed.is_none() {
                first_failed = child;
            }
        } else {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ProtocolServer,
                server.shutdown().await.is_err(),
            );
        }
        if let Some(error) = joined_space_lifecycle_error {
            return Err(AccountNetworkRuntimeError::JoinedSpaceLifecycle(error));
        }
        if let Some(child) = first_failed {
            return Err(AccountNetworkRuntimeError::Shutdown { child });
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
        #[cfg(test)]
        let result = if consume_forced_candidate_changed(identity.account_id()) {
            Err(candidate_changed_route_error())
        } else {
            build_routes(app, identity, Arc::clone(&device), authority)
        };
        #[cfg(not(test))]
        let result = build_routes(app, identity, Arc::clone(&device), authority);
        match result {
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

#[cfg(test)]
static FORCED_CANDIDATE_CHANGED_LOCK: TestMutex<()> = TestMutex::new(());
#[cfg(test)]
static FORCED_CANDIDATE_CHANGED_STATE: TestMutex<ForcedCandidateChangedState> =
    TestMutex::new(ForcedCandidateChangedState {
        account_id: None,
        remaining: 0,
    });

#[cfg(test)]
struct ForcedCandidateChangedState {
    account_id: Option<AccountId>,
    remaining: usize,
}

#[cfg(test)]
pub(crate) struct ForcedCandidateChangedGuard {
    _lock: TestMutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for ForcedCandidateChangedGuard {
    fn drop(&mut self) {
        let mut state = FORCED_CANDIDATE_CHANGED_STATE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.account_id = None;
        state.remaining = 0;
    }
}

#[cfg(test)]
pub(crate) fn force_candidate_changed_through_route_rebuild_limit(
    account_id: AccountId,
) -> ForcedCandidateChangedGuard {
    let lock = FORCED_CANDIDATE_CHANGED_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut state = FORCED_CANDIDATE_CHANGED_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.account_id = Some(account_id);
    state.remaining = MAX_ROUTE_REBUILD_RACE_ATTEMPTS;
    drop(state);
    ForcedCandidateChangedGuard { _lock: lock }
}

#[cfg(test)]
fn consume_forced_candidate_changed(account_id: AccountId) -> bool {
    let mut state = FORCED_CANDIDATE_CHANGED_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.account_id != Some(account_id) || state.remaining == 0 {
        return false;
    }
    state.remaining -= 1;
    true
}

#[cfg(test)]
fn candidate_changed_route_error() -> AccountNetworkRuntimeError {
    AccountNetworkRuntimeError::RebuildAccountView(crate::RebuildAccountViewError::Store(
        hub_store::AccountViewCheckpointStoreError::CandidateChanged,
    ))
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
    /// ADR 0055 plan slice S23c2b: this account's own content blob store,
    /// held here (a cheap clone of the same handle every content
    /// sub-runtime above was already given at startup -- see
    /// `AccountContentRuntimeConfig::blobs`) so
    /// `AccountNetworkRuntime::fetch_scoped_attachment` has one to fetch
    /// into without this struct's own callers needing to supply it. Nothing
    /// before this slice ever read `content` back out of `AccountNetworkRuntime`
    /// after startup, so no other field here was ever retained this way.
    blobs: FilesystemBlobStore,
}

struct StartingContent {
    server: Option<AccountProtocolServer>,
    serve: Option<ContentServePolicyRuntime>,
    blobs: FilesystemBlobStore,
    attachment_reconciliation: Option<
        crate::space_attachment_reconciliation_runtime::SpaceAttachmentReconciliationRuntime,
    >,
    lifecycle: Option<ContentProviderLifecycleRuntime>,
    live: Option<RoomContentProviderLiveRuntime>,
    branding_lifecycle: Option<RoomBrandingProviderLifecycleRuntime>,
    branding_live: Option<RoomBrandingProviderLiveRuntime>,
    branding_recovery: Option<RoomBrandingRecoveryRuntime>,
}

impl StartingContent {
    fn new(
        server: AccountProtocolServer,
        serve: ContentServePolicyRuntime,
        blobs: FilesystemBlobStore,
    ) -> Self {
        Self {
            server: Some(server),
            serve: Some(serve),
            blobs,
            attachment_reconciliation: None,
            lifecycle: None,
            live: None,
            branding_lifecycle: None,
            branding_live: None,
            branding_recovery: None,
        }
    }

    fn server(&self) -> &AccountProtocolServer {
        self.server
            .as_ref()
            .expect("staged content server is present")
    }

    fn into_final(self) -> (AccountProtocolServer, AccountContentRuntimes) {
        let server = self.server.expect("staged content server is present");
        let content = AccountContentRuntimes {
            attachment_reconciliation: self
                .attachment_reconciliation
                .expect("staged attachment reconciliation is present"),
            lifecycle: self
                .lifecycle
                .expect("staged content provider lifecycle is present"),
            live: self
                .live
                .expect("staged content provider live runtime is present"),
            branding_lifecycle: self
                .branding_lifecycle
                .expect("staged branding provider lifecycle is present"),
            branding_live: self
                .branding_live
                .expect("staged branding provider live runtime is present"),
            branding_recovery: self.branding_recovery,
            serve: self.serve.expect("staged content serve policy is present"),
            blobs: self.blobs,
        };
        (server, content)
    }

    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = None;
        if let Some(attachment_reconciliation) = self.attachment_reconciliation {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AttachmentReconciliation,
                attachment_reconciliation.shutdown().await.is_err(),
            );
        }
        if let Some(lifecycle) = self.lifecycle {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ContentProviderLifecycle,
                lifecycle.shutdown().await.is_err(),
            );
        }
        if let Some(branding_lifecycle) = self.branding_lifecycle {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomBrandingProviderLifecycle,
                branding_lifecycle.shutdown().await.is_err(),
            );
        }
        if let Some(live) = self.live {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomContentProviderLive,
                live.shutdown().await.is_err(),
            );
        }
        if let Some(branding_live) = self.branding_live {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomBrandingProviderLive,
                branding_live.shutdown().await.is_err(),
            );
        }
        if let Some(branding_recovery) = self.branding_recovery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomBrandingRecovery,
                branding_recovery.shutdown().await.is_err(),
            );
        }
        if let Some(server) = self.server {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ProtocolServer,
                server.shutdown().await.is_err(),
            );
        }
        if let Some(serve) = self.serve {
            serve.shutdown().await;
        }
        first_failed
    }
}

impl AccountContentRuntimes {
    async fn shutdown(self, server: AccountProtocolServer) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = None;
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::AttachmentReconciliation,
            self.attachment_reconciliation.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ContentProviderLifecycle,
            self.lifecycle.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomBrandingProviderLifecycle,
            self.branding_lifecycle.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomContentProviderLive,
            self.live.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomBrandingProviderLive,
            self.branding_live.shutdown().await.is_err(),
        );
        if let Some(branding_recovery) = self.branding_recovery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomBrandingRecovery,
                branding_recovery.shutdown().await.is_err(),
            );
        }
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ProtocolServer,
            server.shutdown().await.is_err(),
        );
        self.serve.shutdown().await;
        first_failed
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
    route_publication: RoutePublicationRuntime,
    room_live_delivery: RoomLiveDeliveryRuntime,
    room_live_prewarm: RoomLivePrewarmRuntime,
    room_durability_repair: RoomDurabilityRepairRuntime,
    joined_space_lifecycle: JoinedSpaceLifecycleRuntime,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    room_terminal_governance_retry: RoomTerminalGovernanceRetryRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

struct StartingBackgrounds {
    delivery_retry: Option<DeliveryRetryRuntime>,
    room_join_bootstrap: Option<RoomJoinBootstrapRuntime>,
    mailbox_poll: Option<MailboxPollRuntime>,
    manifest_refresh: Option<ManifestRefreshRetryRuntime>,
    account_sync: Option<AccountSyncRuntime>,
    route_publication: Option<RoutePublicationRuntime>,
    room_live_delivery: Option<RoomLiveDeliveryRuntime>,
    room_live_prewarm: Option<RoomLivePrewarmRuntime>,
    room_durability_repair: Option<RoomDurabilityRepairRuntime>,
    joined_space_lifecycle: Option<JoinedSpaceLifecycleRuntime>,
    scoped_room_sessions: Option<ScopedRoomSessionRuntime>,
    room_terminal_governance_retry: Option<RoomTerminalGovernanceRetryRuntime>,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

impl StartingBackgrounds {
    fn new(delivery_retry: DeliveryRetryRuntime) -> Self {
        Self {
            delivery_retry: Some(delivery_retry),
            room_join_bootstrap: None,
            mailbox_poll: None,
            manifest_refresh: None,
            account_sync: None,
            route_publication: None,
            room_live_delivery: None,
            room_live_prewarm: None,
            room_durability_repair: None,
            joined_space_lifecycle: None,
            scoped_room_sessions: None,
            room_terminal_governance_retry: None,
            recovery_discovery: None,
        }
    }

    async fn fail(self, startup: AccountNetworkRuntimeError) -> AccountNetworkRuntimeError {
        if let Some(child) = self.shutdown().await {
            AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(startup),
                child,
            }
        } else {
            startup
        }
    }

    fn into_backgrounds(
        self,
        authority_manifest_id: ManifestId,
        delivery_peers: BTreeSet<AccountId>,
        room_join_bootstrap_peers: BTreeSet<AccountId>,
        manifest_devices: BTreeSet<(DeviceId, u32)>,
        route_report: AccountNetworkRouteReport,
    ) -> AccountNetworkBackgrounds {
        AccountNetworkBackgrounds {
            authority_manifest_id,
            delivery_peers,
            room_join_bootstrap_peers,
            manifest_devices,
            route_report,
            delivery_retry: self
                .delivery_retry
                .expect("staged delivery retry is present"),
            room_join_bootstrap: self
                .room_join_bootstrap
                .expect("staged room join bootstrap is present"),
            mailbox_poll: self.mailbox_poll.expect("staged mailbox poll is present"),
            manifest_refresh: self
                .manifest_refresh
                .expect("staged manifest refresh is present"),
            account_sync: self.account_sync.expect("staged account sync is present"),
            route_publication: self
                .route_publication
                .expect("staged route publication is present"),
            room_live_delivery: self
                .room_live_delivery
                .expect("staged room live delivery is present"),
            room_live_prewarm: self
                .room_live_prewarm
                .expect("staged room live prewarm is present"),
            room_durability_repair: self
                .room_durability_repair
                .expect("staged room durability repair is present"),
            joined_space_lifecycle: self
                .joined_space_lifecycle
                .expect("staged joined Space lifecycle is present"),
            scoped_room_sessions: self
                .scoped_room_sessions
                .expect("staged scoped room sessions is present"),
            room_terminal_governance_retry: self
                .room_terminal_governance_retry
                .expect("staged room terminal governance retry is present"),
            recovery_discovery: self.recovery_discovery,
        }
    }

    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = None;
        if let Some(mailbox_poll) = self.mailbox_poll {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::MailboxPoll,
                mailbox_poll.shutdown().await.is_err(),
            );
        }
        if let Some(recovery_discovery) = self.recovery_discovery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                recovery_discovery.shutdown().await.is_err(),
            );
        }
        if let Some(joined_space_lifecycle) = self.joined_space_lifecycle {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::JoinedSpaceLifecycle,
                joined_space_lifecycle.shutdown().await.is_err(),
            );
        }
        if let Some(scoped_room_sessions) = self.scoped_room_sessions {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ScopedRoomSessions,
                scoped_room_sessions.shutdown().await.is_err(),
            );
        }
        if let Some(room_durability_repair) = self.room_durability_repair {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomDurabilityRepair,
                room_durability_repair.shutdown().await.is_err(),
            );
        }
        if let Some(room_live_delivery) = self.room_live_delivery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomLiveDelivery,
                room_live_delivery.shutdown().await.is_err(),
            );
        }
        if let Some(room_live_prewarm) = self.room_live_prewarm {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomLivePrewarm,
                room_live_prewarm.shutdown().await.is_err(),
            );
        }
        if let Some(room_join_bootstrap) = self.room_join_bootstrap {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomJoinBootstrap,
                room_join_bootstrap.shutdown().await.is_err(),
            );
        }
        if let Some(account_sync) = self.account_sync {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountSync,
                account_sync.shutdown().await.is_err(),
            );
        }
        if let Some(route_publication) = self.route_publication {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoutePublication,
                route_publication.shutdown().await.is_err(),
            );
        }
        if let Some(manifest_refresh) = self.manifest_refresh {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ManifestRefresh,
                manifest_refresh.shutdown().await.is_err(),
            );
        }
        if let Some(delivery_retry) = self.delivery_retry {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::DeliveryRetry,
                delivery_retry.shutdown().await.is_err(),
            );
        }
        if let Some(room_terminal_governance_retry) = self.room_terminal_governance_retry {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoomTerminalGovernanceRetry,
                room_terminal_governance_retry.shutdown().await.is_err(),
            );
        }
        first_failed
    }
}

impl AccountNetworkBackgrounds {
    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let Self {
            delivery_retry,
            room_join_bootstrap,
            mailbox_poll,
            manifest_refresh,
            account_sync,
            route_publication,
            room_live_delivery,
            room_live_prewarm,
            room_durability_repair,
            joined_space_lifecycle,
            scoped_room_sessions,
            room_terminal_governance_retry,
            recovery_discovery,
            ..
        } = self;
        let mut first_failed = None;
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::MailboxPoll,
            mailbox_poll.shutdown().await.is_err(),
        );
        if let Some(recovery_discovery) = recovery_discovery {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                recovery_discovery.shutdown().await.is_err(),
            );
        }
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::JoinedSpaceLifecycle,
            joined_space_lifecycle.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ScopedRoomSessions,
            scoped_room_sessions.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomDurabilityRepair,
            room_durability_repair.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomLiveDelivery,
            room_live_delivery.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomLivePrewarm,
            room_live_prewarm.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomJoinBootstrap,
            room_join_bootstrap.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::AccountSync,
            account_sync.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoutePublication,
            route_publication.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ManifestRefresh,
            manifest_refresh.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::DeliveryRetry,
            delivery_retry.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::RoomTerminalGovernanceRetry,
            room_terminal_governance_retry.shutdown().await.is_err(),
        );
        first_failed
    }
}

/// Adapts `AccountProtocolServer::take_scoped_room_inbound_sessions`'s own
/// channel (fed by the production router's one shared accept loop, via
/// `hub_net::IrohScopedAcceptHandler::channel`) into the
/// `hub_net::ScopedListener` seam `ScopedRoomSessionRuntime` is built
/// against, so production needs no second, competing `Router`/accept loop
/// for the scoped room protocol. `pub(crate)` so
/// `scoped_attachment_fetch_tests` can give a test owner's server this exact
/// accept path.
pub(crate) struct ChannelScopedListener {
    receiver: tokio::sync::Mutex<mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>>,
}

impl ChannelScopedListener {
    pub(crate) fn new(receiver: mpsc::UnboundedReceiver<Arc<dyn ScopedLink>>) -> Self {
        Self {
            receiver: tokio::sync::Mutex::new(receiver),
        }
    }
}

impl ScopedListener for ChannelScopedListener {
    fn accept(&self) -> ScopedLinkFuture<'_, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
        Box::pin(async move {
            let mut receiver = self.receiver.lock().await;
            receiver.recv().await.ok_or(ScopedLinkError::ListenerClosed)
        })
    }
}

struct AccountNetworkRoutes {
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    room_join_bootstrap_peers: BTreeSet<AccountId>,
    manifest_devices: BTreeSet<(DeviceId, u32)>,
    route_publication_startup_targets: RoutePublicationStartupTargets,
    report: AccountNetworkRouteReport,
    delivery: Vec<DeliveryRetryRoute>,
    room_join_bootstrap: Vec<RoomJoinBootstrapRoute>,
    joined_space_peer_routes: Vec<JoinedSpacePeerRoute>,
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
    let route_publication_startup_targets =
        RoutePublicationStartupTargets::from_checkpoint(&checkpoint);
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
    let mut static_contact_route_candidates = 0_u16;
    let mut static_same_account_device_route_candidates = 0_u16;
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
        let Some(card) = snapshot.cards().first() else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let Some(entry) = card_signer_entry(
            snapshot.manifest().id_body.active_devices.as_slice(),
            card.unsigned.signer_device_id,
            card.unsigned.signer_device_generation,
        ) else {
            unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
            continue;
        };
        let direct = device_destination(
            entry.iroh_endpoint_id,
            snapshot_route(snapshot.account_id(), snapshot.device_routes(), entry),
        )?;
        let mailbox = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        );
        if contact.state == ContactState::ACCEPTED {
            let mut destinations = snapshot
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .map(|entry| {
                    device_destination(
                        entry.iroh_endpoint_id,
                        snapshot_route(snapshot.account_id(), snapshot.device_routes(), entry),
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            destinations.sort_unstable_by_key(|destination| *destination.id.as_bytes());
            destinations.dedup_by_key(|destination| *destination.id.as_bytes());
            destinations.truncate(MAX_JOINED_SPACE_PEER_ENDPOINTS_PER_ACCOUNT);
            joined_space_peer_routes.extend(
                destinations.iter().cloned().map(|destination| {
                    JoinedSpacePeerRoute::new(contact.peer_account, destination)
                }),
            );
            destinations.truncate(usize::from(
                RoomScaleLimitProfile::v1()
                    .config()
                    .active_candidates_per_account,
            ));
            static_contact_route_candidates = static_contact_route_candidates
                .saturating_add(u16::try_from(destinations.len()).unwrap_or(u16::MAX));
            room_join_bootstrap.push(RoomJoinBootstrapRoute::new(
                Arc::clone(&device),
                identity.account_id(),
                contact.peer_account,
                direct.clone(),
            )?);
            room_join_bootstrap_peers.insert(contact.peer_account);
        }
        let route = DeliveryRetryRoute::new_for_peer_card(
            app,
            Arc::clone(&device),
            identity.account_id(),
            contact.peer_account,
            now_ms()?,
            card,
        )?
        .with_manifest_refresh(
            Arc::clone(app),
            Arc::clone(&device),
            entry.device_id,
            entry.device_generation,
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
    let unresolved_manifest_devices = 0_u16;
    let route_authority = authority
        .governance()
        .authority_snapshot()
        .map_err(crate::ManifestAuthorityError::from)?;
    let observed_now_ms = now_ms()?;
    for entry in manifest.id_body.active_devices.as_slice() {
        if entry.device_id == identity.device_id()
            && entry.device_generation == identity.device_generation()
        {
            continue;
        }
        let selector = DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        let route = match app.store().device_routes().selected_for_dial(
            &route_authority,
            selector,
            observed_now_ms,
        ) {
            Ok(selected) => Some(selected.route().clone()),
            Err(
                hub_store::DeviceRouteStoreError::RouteUnavailable
                | hub_store::DeviceRouteStoreError::RouteExpired { .. }
                | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
            ) => None,
            Err(error) => return Err(error.into()),
        };
        let destination = device_destination(entry.iroh_endpoint_id, route.as_ref())?;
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
        static_same_account_device_route_candidates =
            static_same_account_device_route_candidates.saturating_add(1);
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
        static_contact_route_candidates,
        static_same_account_device_route_candidates,
    };
    Ok(AccountNetworkRoutes {
        authority_manifest_id: manifest.manifest_id,
        delivery_peers,
        room_join_bootstrap_peers,
        manifest_devices,
        route_publication_startup_targets,
        report,
        delivery,
        room_join_bootstrap,
        joined_space_peer_routes,
        manifest_refresh,
        account_sync,
    })
}

fn snapshot_route<'route>(
    account_id: AccountId,
    routes: &'route [hub_core::manifest::DeviceRouteEnvelope],
    entry: &hub_core::manifest::ActiveDeviceEntry,
) -> Option<&'route hub_core::manifest::DeviceRouteEnvelope> {
    routes.iter().find(|route| {
        route.unsigned.account_id == account_id
            && route.unsigned.device_id == entry.device_id
            && route.unsigned.device_generation == entry.device_generation
    })
}

fn card_signer_entry(
    entries: &[hub_core::manifest::ActiveDeviceEntry],
    signer_device_id: DeviceId,
    signer_device_generation: u32,
) -> Option<&hub_core::manifest::ActiveDeviceEntry> {
    entries.iter().find(|entry| {
        entry.device_id == signer_device_id && entry.device_generation == signer_device_generation
    })
}

#[cfg(test)]
mod card_signer_entry_tests {
    use hub_core::{ids::IrohEndpointId, manifest::ActiveDeviceEntry};
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

    use super::card_signer_entry;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    fn entry(device: &DeviceKeyBundle, endpoint_marker: u8) -> ActiveDeviceEntry {
        ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
        }
    }

    #[test]
    fn card_signer_selects_exact_device_independent_of_manifest_order() {
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let first_entry = entry(&first, 30);
        let second_entry = entry(&second, 40);

        let second_order = [first_entry.clone(), second_entry.clone()];
        let second_selected =
            card_signer_entry(&second_order, second.device_id(), second.generation()).unwrap();
        assert_eq!(second_selected, &second_entry);

        let first_order = [second_entry, first_entry.clone()];
        let first_selected =
            card_signer_entry(&first_order, first.device_id(), first.generation()).unwrap();
        assert_eq!(first_selected, &first_entry);
    }

    #[test]
    fn card_signer_rejects_missing_device_or_generation() {
        let present = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
        let missing = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
        let entries = [entry(&present, 70)];

        assert!(card_signer_entry(&entries, missing.device_id(), missing.generation()).is_none());
        assert!(card_signer_entry(&entries, present.device_id(), 2).is_none());
    }
}

fn device_destination(
    endpoint_id: hub_core::ids::IrohEndpointId,
    route: Option<&hub_core::manifest::DeviceRouteEnvelope>,
) -> Result<IrohEndpointAddr, hub_net::EndpointHintError> {
    endpoint_addr_from_device_route(endpoint_id, route)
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
        .establish_terminal_provider(endpoint, route.destination, route.obligation)
        .await
        .map_err(terminal_establish_failure)?;
    Box::pin(run_room_terminal_governance_provider(session, budget))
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
    let auth = RoomSyncNetworkAuth::new(Arc::clone(&app), identity, device).map_err(|error| {
        RoomTerminalGovernanceRetryFailure::new(
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
            100 + room_sync_network_diagnostic_code(&error),
        )
    })?;
    recheck_room_terminal_governance_acceptance_route(&app, &route).map_err(|error| {
        RoomTerminalGovernanceRetryFailure::new(
            RoomTerminalGovernanceRetryFailureStage::RouteAuthority,
            error.route_diagnostic_code(),
        )
    })?;
    let session = auth
        .establish_terminal_acceptance_target(endpoint, route.destination, route.work)
        .await
        .map_err(terminal_acceptance_establish_failure)?;
    Box::pin(run_room_terminal_governance_acceptance_target(session))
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
    provider_route: RoomDeviceRouteSelection,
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
    incoming
        .provider_capability
        .validate_for(
            provider_account_id,
            incoming.provider_device_id,
            incoming.provider_device_generation,
            incoming.provider_manifest_id,
        )
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?;
    let capability = &incoming.provider_capability;
    let provider_route = select_current_terminal_acceptance_provider_route(
        app,
        local_account_id,
        incoming,
        now_ms()
            .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?,
    )?;
    if provider_route.availability() != RoomDeviceRouteAvailability::Selected
        || provider_route.endpoint_id() != capability.endpoint_id
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute);
    }
    let destination = device_destination(provider_route.endpoint_id(), provider_route.route())
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderEndpoint)?;
    if destination.id.as_bytes() != capability.endpoint_id.as_bytes() {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderEndpoint);
    }
    Ok(RoomTerminalGovernanceAcceptanceRoute {
        work,
        destination,
        provider_route,
    })
}

#[cfg(test)]
pub(crate) fn selected_terminal_acceptance_route_for_test(
    app: &HubApp,
    identity: LocalIdentity,
    work: DueRoomTerminalGovernanceAcceptanceWork,
) -> Option<hub_core::manifest::DeviceRouteEnvelope> {
    build_room_terminal_governance_acceptance_route(app, identity, work)
        .ok()?
        .provider_route
        .route()
        .cloned()
}

fn recheck_room_terminal_governance_acceptance_route(
    app: &HubApp,
    route: &RoomTerminalGovernanceAcceptanceRoute,
) -> Result<(), RoomTerminalGovernanceAcceptanceDeliveryError> {
    let current = select_current_terminal_acceptance_provider_route(
        app,
        route.work.acceptance.local_account_id,
        &route.work.incoming_notice,
        now_ms()
            .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?,
    )?;
    if current.endpoint_id() != route.provider_route.endpoint_id()
        || current.route() != route.provider_route.route()
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute);
    }
    Ok(())
}

fn select_current_terminal_acceptance_provider_route(
    app: &HubApp,
    local_account_id: AccountId,
    incoming: &IncomingRoomTerminalGovernanceNotice,
    observed_ms: u64,
) -> Result<RoomDeviceRouteSelection, RoomTerminalGovernanceAcceptanceDeliveryError> {
    let authority = app
        .store()
        .room_account_authorities()
        .read(
            local_account_id,
            incoming.notice.room_id,
            incoming.notice.provider_account_id,
        )
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?
        .ok_or(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?;
    let current_room = app
        .current_room_authority(incoming.notice.room_id)
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?;
    let selected = app
        .store()
        .room_device_routes()
        .selected_for_current_room_candidate(
            &authority,
            current_room.revision(),
            current_room.core(),
            incoming.provider_device_id,
            incoming.provider_device_generation,
            observed_ms,
        )
        .map_err(|_| RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute)?;
    if selected.availability() != RoomDeviceRouteAvailability::Selected
        || selected.endpoint_id() != incoming.provider_capability.endpoint_id
        || selected.route().is_none()
    {
        return Err(RoomTerminalGovernanceAcceptanceDeliveryError::InvalidProviderRoute);
    }
    Ok(selected)
}

#[derive(Clone, Debug)]
struct RoomTerminalGovernanceRoute {
    obligation: OutgoingRoomTerminalGovernanceObligation,
    destination: IrohEndpointAddr,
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

    obligation
        .target_capability
        .validate_for(
            obligation.notice.target_account_id,
            obligation.target_device_id,
            obligation.target_device_generation,
            obligation.target_manifest_id,
        )
        .map_err(|_| RoomTerminalGovernanceDeliveryError::InvalidTargetRoute)?;
    let capability = &obligation.target_capability;
    let destination = device_destination(capability.endpoint_id, capability.route.as_ref())
        .map_err(|_| RoomTerminalGovernanceDeliveryError::InvalidTargetEndpoint)?;
    if destination.id.as_bytes() != capability.endpoint_id.as_bytes() {
        return Err(RoomTerminalGovernanceDeliveryError::InvalidTargetEndpoint);
    }
    Ok(RoomTerminalGovernanceRoute {
        obligation,
        destination,
    })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RoomTerminalGovernanceDeliveryError {
    #[error("terminal-governance route does not match the local provider")]
    InvalidRoute,
    #[error("terminal-governance obligation changed before delivery")]
    StaleObligation,
    #[error("terminal-governance target device route is invalid")]
    InvalidTargetRoute,
    #[error("terminal-governance target endpoint is invalid")]
    InvalidTargetEndpoint,
    #[error(transparent)]
    TerminalStore(#[from] hub_store::RoomTerminalGovernanceStoreError),
}

impl RoomTerminalGovernanceDeliveryError {
    const fn route_diagnostic_code(&self) -> u16 {
        match self {
            Self::InvalidRoute => 1,
            Self::StaleObligation => 2,
            Self::InvalidTargetRoute => 3,
            Self::InvalidTargetEndpoint => 4,
            Self::TerminalStore(_) => 5,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RoomTerminalGovernanceAcceptanceDeliveryError {
    #[error("terminal-governance acceptance route does not match the local target")]
    InvalidRoute,
    #[error("terminal-governance acceptance work changed before delivery")]
    StaleWork,
    #[error("terminal-governance provider device route is invalid")]
    InvalidProviderRoute,
    #[error("terminal-governance provider endpoint is invalid")]
    InvalidProviderEndpoint,
    #[error(transparent)]
    TerminalStore(#[from] hub_store::RoomTerminalGovernanceStoreError),
}

impl RoomTerminalGovernanceAcceptanceDeliveryError {
    const fn route_diagnostic_code(&self) -> u16 {
        match self {
            Self::InvalidRoute => 1,
            Self::StaleWork => 2,
            Self::InvalidProviderRoute => 3,
            Self::InvalidProviderEndpoint => 4,
            Self::TerminalStore(_) => 5,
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
        hub_net::RoomTerminalGovernanceClientError::Frame(error) => {
            terminal_frame_diagnostic_code(error)
        }
        hub_net::RoomTerminalGovernanceClientError::FrameAt { stage, source } => {
            terminal_initiator_io_stage_code(*stage)
                .saturating_mul(100)
                .saturating_add(terminal_frame_diagnostic_code(source))
        }
        hub_net::RoomTerminalGovernanceClientError::Service(_) => 12,
        hub_net::RoomTerminalGovernanceClientError::Protocol(_) => 13,
        hub_net::RoomTerminalGovernanceClientError::Io(_) => 14,
    }
}

const fn terminal_initiator_io_stage_code(
    stage: hub_net::RoomTerminalGovernanceInitiatorIoStage,
) -> u16 {
    match stage {
        hub_net::RoomTerminalGovernanceInitiatorIoStage::OpenStream => 1,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::InitiatorHelloWrite => 2,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::InitiatorAuthorityWrite => 3,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::ResponderHelloRead => 4,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::ResponderAuthorityRead => 5,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::ResponderProofRead => 6,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::InitiatorProofWrite => 7,
        hub_net::RoomTerminalGovernanceInitiatorIoStage::ReadyRead => 8,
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
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Frame(error) => {
            terminal_frame_diagnostic_code(error)
        }
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Service(_) => 12,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Protocol(_) => 13,
        hub_net::RoomTerminalGovernanceAcceptanceClientError::Io(_) => 14,
    }
}

const fn terminal_frame_diagnostic_code(error: &hub_net::FrameIoError) -> u16 {
    match error {
        hub_net::FrameIoError::ReadTimeout => 11,
        hub_net::FrameIoError::WriteTimeout => 19,
        hub_net::FrameIoError::ReadHeader(error) => terminal_read_header_diagnostic_code(error),
        hub_net::FrameIoError::ReadBody(error) => {
            terminal_read_exact_diagnostic_code(error, 21, 30, 31, 32)
        }
        hub_net::FrameIoError::Write(_) => 22,
        hub_net::FrameIoError::UnexpectedMessageType { .. } => 23,
        hub_net::FrameIoError::Resource(_) => 24,
        hub_net::FrameIoError::Frame(_) => 25,
        hub_net::FrameIoError::Canonical(_) => 26,
    }
}

const fn terminal_read_header_diagnostic_code(error: &iroh::endpoint::ReadExactError) -> u16 {
    match error {
        iroh::endpoint::ReadExactError::FinishedEarly(_) => 20,
        iroh::endpoint::ReadExactError::ReadError(error) => match error {
            iroh::endpoint::ReadError::Reset(_) => 27,
            iroh::endpoint::ReadError::ConnectionLost(error) => {
                terminal_header_connection_diagnostic_code(error)
            }
            iroh::endpoint::ReadError::ClosedStream
            | iroh::endpoint::ReadError::ZeroRttRejected => 29,
        },
    }
}

const fn terminal_header_connection_diagnostic_code(
    error: &iroh::endpoint::ConnectionError,
) -> u16 {
    match error {
        iroh::endpoint::ConnectionError::ApplicationClosed(_) => 28,
        iroh::endpoint::ConnectionError::LocallyClosed => 33,
        iroh::endpoint::ConnectionError::TimedOut => 34,
        iroh::endpoint::ConnectionError::Reset => 35,
        iroh::endpoint::ConnectionError::ConnectionClosed(_) => 36,
        iroh::endpoint::ConnectionError::TransportError(_) => 37,
        iroh::endpoint::ConnectionError::VersionMismatch => 38,
        iroh::endpoint::ConnectionError::CidsExhausted => 39,
    }
}

const fn terminal_read_exact_diagnostic_code(
    error: &iroh::endpoint::ReadExactError,
    early: u16,
    reset: u16,
    connection_lost: u16,
    transport: u16,
) -> u16 {
    match error {
        iroh::endpoint::ReadExactError::FinishedEarly(_) => early,
        iroh::endpoint::ReadExactError::ReadError(error) => match error {
            iroh::endpoint::ReadError::Reset(_) => reset,
            iroh::endpoint::ReadError::ConnectionLost(_) => connection_lost,
            iroh::endpoint::ReadError::ClosedStream
            | iroh::endpoint::ReadError::ZeroRttRejected => transport,
        },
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
    #[error("account network runtime child failed to shut down cleanly: {child:?}")]
    Shutdown { child: AccountNetworkChildRuntime },
    #[error("inbox processing startup is fatal: {error}")]
    InboxProcessingStartupFatal { error: String },
    #[error("inbox processing runtime is fatal: {failure}")]
    InboxProcessingFatal { failure: InboxProcessingFailure },
    #[error("relationship publication recovery startup is fatal ({fatal_count} states): {error}")]
    RelationshipPublicationStartupFatal { fatal_count: usize, error: String },
    #[error(
        "account network startup failed and relationship recovery cleanup also failed: {startup}"
    )]
    StartupCleanup {
        startup: Box<AccountNetworkRuntimeError>,
        child: AccountNetworkChildRuntime,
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
    DeviceRouteEnvelope(#[from] hub_store::DeviceRouteStoreError),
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
    RoutePublication(#[from] RoutePublicationRuntimeError),
    #[error(transparent)]
    JoinedSpaceLifecycle(#[from] JoinedSpaceLifecycleRuntimeError),
    #[error(transparent)]
    RoomDurabilityRepair(#[from] RoomDurabilityRepairRuntimeError),
    #[error(transparent)]
    InboxProcessing(#[from] InboxProcessingRuntimeError),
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
        fixture.install_reciprocal_room_authority();
        fixture.install_provider_route_a_from_b();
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
    fn forced_candidate_changed_is_scoped_to_exact_account() {
        let account_id = AccountId::from_bytes([0xc1; 32]);
        let unrelated = AccountId::from_bytes([0xc2; 32]);
        let _guard = force_candidate_changed_through_route_rebuild_limit(account_id);

        assert!(!consume_forced_candidate_changed(unrelated));
        for _ in 0..MAX_ROUTE_REBUILD_RACE_ATTEMPTS {
            assert!(consume_forced_candidate_changed(account_id));
        }
        assert!(!consume_forced_candidate_changed(account_id));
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
            terminal_client_diagnostic_code(&hub_net::RoomTerminalGovernanceClientError::FrameAt {
                stage: hub_net::RoomTerminalGovernanceInitiatorIoStage::ResponderHelloRead,
                source: hub_net::FrameIoError::ReadHeader(
                    iroh::endpoint::ReadExactError::ReadError(
                        iroh::endpoint::ReadError::ConnectionLost(
                            iroh::endpoint::ConnectionError::ApplicationClosed(
                                iroh::endpoint::ApplicationClose {
                                    error_code: 0_u32.into(),
                                    reason: Vec::new().into(),
                                },
                            ),
                        ),
                    ),
                ),
            },),
            428
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::WriteTimeout),
            19
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadHeader(
                iroh::endpoint::ReadExactError::FinishedEarly(0),
            )),
            20
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadHeader(
                iroh::endpoint::ReadExactError::ReadError(iroh::endpoint::ReadError::Reset(
                    iroh::endpoint::VarInt::from_u32(7),
                )),
            )),
            27
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadHeader(
                iroh::endpoint::ReadExactError::ReadError(iroh::endpoint::ReadError::ClosedStream,),
            )),
            29
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(
                &iroh::endpoint::ConnectionError::ApplicationClosed(
                    iroh::endpoint::ApplicationClose {
                        error_code: 7_u32.into(),
                        reason: b"closed".to_vec().into(),
                    },
                ),
            ),
            28
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(
                &iroh::endpoint::ConnectionError::LocallyClosed,
            ),
            33
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(&iroh::endpoint::ConnectionError::TimedOut,),
            34
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(&iroh::endpoint::ConnectionError::Reset),
            35
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(
                &iroh::endpoint::ConnectionError::VersionMismatch,
            ),
            38
        );
        assert_eq!(
            terminal_header_connection_diagnostic_code(
                &iroh::endpoint::ConnectionError::CidsExhausted,
            ),
            39
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadBody(
                iroh::endpoint::ReadExactError::FinishedEarly(1),
            )),
            21
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadBody(
                iroh::endpoint::ReadExactError::ReadError(iroh::endpoint::ReadError::Reset(
                    iroh::endpoint::VarInt::from_u32(8),
                )),
            )),
            30
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::ReadBody(
                iroh::endpoint::ReadExactError::ReadError(
                    iroh::endpoint::ReadError::ZeroRttRejected,
                ),
            )),
            32
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::Write(
                iroh::endpoint::WriteError::ClosedStream,
            )),
            22
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::UnexpectedMessageType {
                actual: hub_core::message::MessageType::RoomSync,
            }),
            23
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::Resource(
                hub_net::ProtocolResourceError::StreamLimit,
            )),
            24
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::Frame(
                hub_core::frame::FrameError::InvalidMagic,
            )),
            25
        );
        assert_eq!(
            terminal_frame_diagnostic_code(&hub_net::FrameIoError::Canonical(
                hub_core::codec::CanonicalWireError::NonCanonical,
            )),
            26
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
        let mut route = fixture
            .app_b
            .store()
            .device_routes()
            .state(DeviceRouteSelector {
                account_id: fixture.identity_b.account_id(),
                device_id: fixture.identity_b.device_id(),
                device_generation: fixture.identity_b.device_generation(),
            })
            .expect("read signed route")
            .expect("signed route state")
            .selected_envelope()
            .cloned()
            .expect("signed route");
        assert!(!route.unsigned.direct_addresses.is_empty());
        route.unsigned.relay_urls = hub_core::manifest::RelayUrls::new(vec![
            hub_core::bounded::BoundedString::new("not a relay URL".to_owned())
                .expect("bounded malformed relay URL"),
        ])
        .expect("bounded relay URLs");
        assert!(device_destination(fixture.identity_b.iroh_endpoint_id(), Some(&route)).is_err());

        route.unsigned.direct_addresses =
            hub_core::manifest::DeviceRouteDirectAddresses::new(Vec::new())
                .expect("empty direct addresses");
        route.unsigned.relay_urls =
            hub_core::manifest::RelayUrls::new(Vec::new()).expect("empty relay URLs");
        route.unsigned.hint_mode = hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY;
        let id_only = device_destination(fixture.identity_b.iroh_endpoint_id(), Some(&route))
            .expect("empty hints allow address lookup");
        assert_eq!(
            id_only.id.as_bytes(),
            fixture.identity_b.iroh_endpoint_id().as_bytes()
        );
        assert_eq!(id_only.ip_addrs().count(), 0);
        assert_eq!(id_only.relay_urls().count(), 0);

        fixture.endpoint_b.close().await;
        fixture.endpoint_a.close().await;
    }

    #[tokio::test]
    async fn terminal_route_uses_exact_persisted_room_capability() {
        let (fixture, obligation) = terminal_route_fixture().await;
        let route = build_room_terminal_governance_route(
            &fixture.app_a,
            fixture.identity_a.account_id(),
            obligation.clone(),
        )
        .expect("build exact terminal route");

        assert_eq!(route.obligation, obligation);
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
