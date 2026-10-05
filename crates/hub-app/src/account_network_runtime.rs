use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::SystemTime,
};

#[cfg(test)]
use std::sync::{Mutex as TestMutex, MutexGuard as TestMutexGuard};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    wire::ContactState,
};
use hub_net::{
    EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, IrohScopedDialer,
    RelayChoice, RelayFallbackTask, RelayFallbackTimings, RelayRouteStatus, RelayStatusPublisher,
    ScopedDialer, ScopedLink, ScopedLinkError, ScopedLinkFuture, ScopedListener, default_relay_map,
    endpoint_addr_from_device_route, endpoint_addr_from_hints, spawn_relay_fallback,
};
use hub_store::{DeviceRouteSelector, LocalIdentity};
use tokio::sync::mpsc;

use crate::account_recovery_discovery::AccountRecoveryDiscoveryRuntime;
use crate::dm_attachments::{
    DirectMessageAttachmentFetchError, DirectMessageAttachmentFetchOutcome,
    fetch_direct_message_attachment,
};
use crate::inbox_processing_runtime::InboxProcessingRuntime;
use crate::profile_publication::ProfilePublicationRuntime;
use crate::route_publication_runtime::{RoutePublicationRuntime, RoutePublicationStartupTargets};
use crate::scoped_attachment_fetch::{
    ScopedAttachmentFetchError, ScopedAttachmentFetchGuards, ScopedAttachmentFetchOutcome,
    ScopedSpaceAvatarFetchError, ScopedSpaceAvatarFetchOutcome, fetch_scoped_attachment_ciphertext,
    fetch_scoped_space_avatar_ciphertext,
};
use crate::scoped_room::{
    ScopedJoinPreviewCache, ScopedRoomSessionRuntime, SpaceMailboxRouteKeeper,
    mailbox_fanout_runtime::SpaceMailboxFanoutRuntime,
};
use crate::{
    AccountProtocolServer, AccountProtocolServerError, AccountSyncRoute, AccountSyncRuntime,
    AccountSyncRuntimeConfig, AccountSyncRuntimeError, ContentResourceSignals,
    ContentServePolicyRuntime, DefaultMailboxRoute, DeliveryRetryRoute, DeliveryRetryRuntime,
    DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError, DmAttachmentMaintenanceRuntime,
    DmAttachmentMaintenanceRuntimeConfig, DmAttachmentMaintenanceRuntimeError, HubApp,
    InboxProcessingFailure, InboxProcessingRuntimeConfig, InboxProcessingRuntimeError,
    InboxProcessingRuntimeSnapshot, IncomingAudioSessions, LocalMailboxRouteError, MailboxInbox,
    MailboxInboxError, MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot, RoutePublicationRuntimeConfig,
    RoutePublicationRuntimeError,
};

const MAX_ROUTE_REBUILD_RACE_ATTEMPTS: usize = 4;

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
    pub direct_only_peers: u16,
    pub unresolved_delivery_peers: u16,
    pub manifest_refresh_routes: u16,
    pub unresolved_manifest_devices: u16,
    pub account_sync_routes: u16,
    pub unresolved_account_sync_devices: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountNetworkReconcileReport {
    pub routes: AccountNetworkRouteReport,
    pub mailbox_destinations_changed: bool,
    pub delivery_routes_applied: u16,
    pub delivery_routes_removed: u16,
    pub manifest_routes_applied: u16,
    pub manifest_routes_removed: u16,
    pub account_sync_routes_applied: u16,
    pub account_sync_routes_removed: u16,
}

#[derive(Clone, Debug, Default)]
pub struct AccountNetworkRuntimeConfig {
    pub delivery_retry: DeliveryRetryRuntimeConfig,
    pub mailbox_poll: MailboxPollRuntimeConfig,
    pub manifest_refresh: ManifestRefreshRetryRuntimeConfig,
    pub account_sync: AccountSyncRuntimeConfig,
    pub relationship_publication: RelationshipPublicationRuntimeConfig,
    pub inbox_processing: InboxProcessingRuntimeConfig,
    pub route_publication: RoutePublicationRuntimeConfig,
    /// The hosted mailbox service this host deploys (plan slice M07d): while
    /// the account's mailbox route is this service, the account advertises it
    /// in every Space it is a member of. `None`, the default, advertises
    /// nothing, as for an embedded mailbox, which is never advertised.
    pub hosted_mailbox: Option<IrohEndpointId>,
    /// The relays the account endpoint uses (plan slice N1). A custom choice
    /// on a transport with relays runs the fallback monitor with the
    /// runtime; the local-only transport uses no relay whatever the choice.
    pub relays: RelayChoice,
    /// Where the runtime reports what its relays do: `Default`, or the
    /// fallback monitor's phases, while it runs, and `Off` once stopped or
    /// on the local-only transport.
    pub relay_status: Option<RelayStatusPublisher>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkChildRuntime {
    DmAttachmentMaintenance,
    ProtocolServer,
    MailboxPoll,
    AccountRecoveryDiscovery,
    ScopedRoomSessions,
    SpaceMailboxFanout,
    ProfilePublication,
    AccountSync,
    RoutePublication,
    ManifestRefresh,
    DeliveryRetry,
    InboxProcessing,
    RelationshipPublication,
    RelayFallback,
}

impl AccountNetworkChildRuntime {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::DmAttachmentMaintenance => "content_provider_lifecycle",
            Self::ProtocolServer => "protocol_server",
            Self::MailboxPoll => "mailbox_poll",
            Self::AccountRecoveryDiscovery => "account_recovery_discovery",
            Self::ScopedRoomSessions => "scoped_room_sessions",
            Self::SpaceMailboxFanout => "space_mailbox_fanout",
            Self::ProfilePublication => "profile_publication",
            Self::AccountSync => "account_sync",
            Self::RoutePublication => "route_publication",
            Self::ManifestRefresh => "manifest_refresh",
            Self::DeliveryRetry => "delivery_retry",
            Self::InboxProcessing => "inbox_processing",
            Self::RelationshipPublication => "relationship_publication",
            Self::RelayFallback => "relay_fallback",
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
    /// Sibling and unresolved contact refresh routes last armed by this runtime.
    manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    route_publication: RoutePublicationRuntime,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    space_mailbox_fanout: SpaceMailboxFanoutRuntime,
    /// Plan slice S47a: sends the local profile to contacts and Spaces.
    profile_publication: ProfilePublicationRuntime,
    relationship_publication: RelationshipPublicationRuntime,
    inbox_processing: InboxProcessingRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
    content: Option<AccountContentRuntimes>,
    server: AccountProtocolServer,
    /// Plan slice N1: the fallback monitor of a custom relay choice.
    relay_fallback: Option<RelayFallbackTask>,
    relay_status: Option<RelayStatusPublisher>,
    /// The relay choice every status of this runtime is published with.
    relays: RelayChoice,
    /// ADR 0055 plan slice S23c2b: per-content-id fetch mutual exclusion
    /// for [`Self::fetch_scoped_attachment`] -- see
    /// [`ScopedAttachmentFetchGuards`]'s own doc. One instance for this
    /// account's whole runtime lifetime, exactly like every other
    /// per-account registry this struct owns.
    scoped_attachment_fetch_guards: ScopedAttachmentFetchGuards,
    /// Test round 1, T8: the Space join previews and Space codes this
    /// runtime asked about lately (`crate::account_join_preview`), shared
    /// with the previewers it hands out.
    scoped_join_previews: Arc<ScopedJoinPreviewCache>,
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
                        &config.relays,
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
                let lifecycle = match DmAttachmentMaintenanceRuntime::spawn(
                    Arc::clone(&app),
                    starting_content.server().signing_device(),
                    signals,
                    DmAttachmentMaintenanceRuntimeConfig::default(),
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
                let lifecycle_startup = starting_content
                    .lifecycle
                    .as_mut()
                    .expect("staged DM attachment maintenance is present")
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
                let (server, content) = starting_content.into_final();
                (server, Some(content))
            }
            None => match AccountProtocolServer::start_with_mailbox_route_and_relays(
                Arc::clone(&app),
                mode,
                &config.relays,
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
        match Self::start_backgrounds(Arc::clone(&app), &server, mailbox, mode, &config).await {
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
                let relay_fallback = start_relay_route(server.endpoint(), mode, &config);
                Ok(Self {
                    app,
                    authority_manifest_id: backgrounds.authority_manifest_id,
                    delivery_peers: backgrounds.delivery_peers,
                    manifest_routes: backgrounds.manifest_routes,
                    route_report: backgrounds.route_report,
                    delivery_retry: backgrounds.delivery_retry,
                    mailbox_poll: backgrounds.mailbox_poll,
                    manifest_refresh: backgrounds.manifest_refresh,
                    account_sync: backgrounds.account_sync,
                    route_publication: backgrounds.route_publication,
                    scoped_room_sessions: backgrounds.scoped_room_sessions,
                    space_mailbox_fanout: backgrounds.space_mailbox_fanout,
                    profile_publication: backgrounds.profile_publication,
                    inbox_processing,
                    recovery_discovery: backgrounds.recovery_discovery,
                    relationship_publication,
                    content,
                    server,
                    relay_fallback,
                    relay_status: config.relay_status,
                    relays: config.relays,
                    scoped_attachment_fetch_guards: ScopedAttachmentFetchGuards::default(),
                    scoped_join_previews: Arc::default(),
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
        config: &AccountNetworkRuntimeConfig,
    ) -> Result<AccountNetworkBackgrounds, AccountNetworkRuntimeError> {
        let identity = server.identity();
        let device = server.signing_device();
        let authority = app.current_manifest_authority(identity.account_id())?;
        let mailbox_inbox_id = authority.manifest().id_body.mailbox_inbox_id;
        let routes = build_routes_after_race(&app, identity, Arc::clone(&device), &authority)?;
        let authority_manifest_id = server.authority_manifest_id();
        if routes.authority_manifest_id != authority_manifest_id {
            return Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id: authority_manifest_id,
                current_manifest_id: routes.authority_manifest_id,
            });
        }
        let delivery_peers = routes.delivery_peers.clone();
        let manifest_routes = routes.manifest_refresh.clone();
        let route_publication_startup_targets = routes.route_publication_startup_targets.clone();
        let endpoint = server.endpoint().clone();
        let delivery_retry = DeliveryRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            routes.delivery,
            config.delivery_retry,
        )?;
        let mut backgrounds = StartingBackgrounds::new(delivery_retry);
        let manifest_refresh = match ManifestRefreshRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            Arc::clone(&device),
            routes.manifest_refresh.into_values().collect(),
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
        // Plan slice M07g2: this device's authored operations go to their
        // readers' hosted mailboxes, dialled from the account's endpoint, the
        // account's own mailbox by the address it is configured with.
        backgrounds.space_mailbox_fanout = Some(SpaceMailboxFanoutRuntime::spawn(
            Arc::clone(&app),
            identity.account_id(),
            Arc::clone(&device),
            endpoint.clone(),
            [mailbox.destination()],
        ));
        // Plan slice S47a: the local profile goes to every accepted contact
        // and, when it changes, to the Space sessions.
        backgrounds.profile_publication = Some(ProfilePublicationRuntime::spawn(
            Arc::clone(&app),
            identity.account_id(),
            Arc::clone(&device),
        ));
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
        let recovery_events = mailbox_poll.subscribe_completions();
        let recovery_snapshot = *mailbox_poll.subscribe().borrow();
        if let Some(retry) = backgrounds.delivery_retry.as_ref()
            && let Err(error) = retry
                .attach_mailbox_recovery(identity.account_id(), recovery_events, recovery_snapshot)
                .await
        {
            backgrounds.mailbox_poll = Some(mailbox_poll);
            return Err(backgrounds.fail(error.into()).await);
        }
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
        let mut route_publication = match RoutePublicationRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            identity,
            Arc::clone(&device),
            mailbox.clone(),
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
        // Plan slice M07d: with the hub card published to the account's
        // mailbox, a hosted one is advertised in every Space it is a member
        // of, beside its scoped sessions.
        let keeper = SpaceMailboxRouteKeeper::for_hosted_mailbox(
            Arc::clone(&app),
            identity,
            Arc::clone(&device),
            server.endpoint().clone(),
            mailbox,
            config.hosted_mailbox,
            mailbox_inbox_id,
        );
        if let (Some(keeper), Some(scoped_room_sessions)) =
            (keeper, backgrounds.scoped_room_sessions.as_mut())
        {
            scoped_room_sessions.keep_space_mailbox_routes(keeper);
        }
        Ok(backgrounds.into_backgrounds(
            authority_manifest_id,
            delivery_peers,
            manifest_routes,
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
    /// is this account's own bounded, self-asserted name, and `note` its
    /// optional note, both shown to whichever member later decides the
    /// request.
    pub async fn redeem_scoped_join_link(
        &self,
        link: crate::ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<crate::ScopedJoinLinkRedemption, crate::ScopedJoinLinkRedemptionError> {
        self.scoped_room_sessions
            .redeem_join_link(link, display_name, note)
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
    /// already-admitted local Space state and its own endpoint. Test round
    /// 1, T8: the link carries the Space's name, signed by this runtime's
    /// endpoint key ([`Self::scoped_link_display_hint`]).
    pub fn create_scoped_join_link(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<crate::ScopedJoinLink, crate::ScopedJoinLinkCreateError> {
        let issuer_endpoint_hint = self.scoped_endpoint_hint()?;
        let link = self
            .app
            .scoped_rooms()
            .create_join_link(room_id, issuer_endpoint_hint)?;
        // The hint is signed by the key of the endpoint the link names, so
        // it always verifies; a link without it still joins.
        let display_hint = self.scoped_link_display_hint(room_id);
        Ok(link.clone().with_display_hint(display_hint).unwrap_or(link))
    }

    /// Test round 1, T8: the Space-name display hint a link to `room_id`
    /// this runtime's endpoint names carries, signed by that endpoint's key;
    /// `None` when this device holds no name for the Space.
    #[must_use]
    pub fn scoped_link_display_hint(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Option<crate::ScopedLinkDisplayHint> {
        let secret = self.endpoint().secret_key();
        self.app.scoped_rooms().link_display_hint(room_id, secret)
    }

    /// Test round 1, T8: the join previews this runtime keeps.
    pub(crate) fn join_preview_cache(&self) -> Arc<ScopedJoinPreviewCache> {
        Arc::clone(&self.scoped_join_previews)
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
    /// this enforces. `chunk_ranges` are exactly those of the Blob GET the
    /// caller is about to send. Forwarded the same way
    /// [`Self::redeem_scoped_invite`] is.
    pub async fn request_scoped_attachment_permit(
        &self,
        room_id: hub_core::ids::RoomId,
        peer_account_id: AccountId,
        origin_operation_id: hub_core::ids::RoomOperationId,
        chunk_ranges: hub_core::space_blob_get::SpaceBlobChunkRanges,
    ) -> Result<crate::ScopedAttachmentPermitGrant, crate::ScopedAttachmentPermitRequestError> {
        self.scoped_room_sessions
            .request_attachment_permit(room_id, peer_account_id, origin_operation_id, chunk_ranges)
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
        intent: &crate::AttachmentFetchIntent,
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
            intent,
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

    /// Test round 1, T29h: downloads one file of a DM this device received
    /// -- `content_id` of the DM archived under `delivery_id` in the
    /// conversation with `peer_account_id` -- from the sender's device that
    /// holds it. See [`crate::dm_attachments`]'s module doc; the fetch shares
    /// [`Self::fetch_scoped_attachment`]'s per-content-id guard.
    pub async fn fetch_direct_message_attachment(
        &self,
        peer_account_id: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        content_id: hub_core::ids::ContentId,
        intent: &crate::AttachmentFetchIntent,
    ) -> Result<DirectMessageAttachmentFetchOutcome, DirectMessageAttachmentFetchError> {
        let blobs = self
            .content_blobs()
            .ok_or(DirectMessageAttachmentFetchError::ContentUnavailable)?;
        let device = self.signing_device();
        fetch_direct_message_attachment(
            &self.app,
            self.server.endpoint(),
            blobs,
            &self.scoped_attachment_fetch_guards,
            &device,
            self.server.identity().account_id(),
            peer_account_id,
            delivery_id,
            content_id,
            intent,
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
    pub fn inbox_processing_snapshot(&self) -> InboxProcessingRuntimeSnapshot {
        self.inbox_processing.snapshot()
    }

    pub fn require_inbox_processing_healthy(&self) -> Result<(), AccountNetworkRuntimeError> {
        self.inbox_processing
            .require_healthy()
            .map_err(|failure| AccountNetworkRuntimeError::InboxProcessingFatal { failure })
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
        let stale_manifest = self
            .manifest_routes
            .keys()
            .filter(|device| !routes.manifest_refresh.contains_key(*device))
            .copied()
            .collect::<Vec<_>>();
        let armed_manifest =
            manifest_refresh_routes_to_arm(&self.manifest_routes, &routes.manifest_refresh);
        if !armed_manifest.is_empty() {
            tracing::info!(
                account = ?identity.account_id(),
                devices = armed_manifest.len(),
                "account network: refreshing authority from a new or moved device"
            );
        }
        let delivery_routes_applied = routes.delivery.len() as u16;
        let manifest_routes_applied = armed_manifest.len() as u16;
        let account_sync_routes_applied = routes.account_sync.len() as u16;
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
        for peer_account in &stale_delivery {
            self.delivery_retry
                .remove_route(identity.account_id(), *peer_account)
                .await?;
        }
        let mut account_sync_routes_removed = 0_u16;
        for (account_id, device_id, device_generation) in &stale_manifest {
            self.manifest_refresh
                .remove_route(*account_id, *device_id, *device_generation)
                .await?;
            if *account_id == identity.account_id() {
                self.account_sync
                    .remove_route(*account_id, *device_id, *device_generation)
                    .await?;
                account_sync_routes_removed = account_sync_routes_removed.saturating_add(1);
            }
        }
        for route in armed_manifest {
            self.manifest_refresh.upsert_route(route).await?;
        }
        for route in routes.account_sync {
            self.account_sync.upsert_route(route).await?;
        }
        self.route_report = routes.report;
        self.delivery_peers = routes.delivery_peers;
        self.manifest_routes = routes.manifest_refresh;
        let _ = self.route_publication.wake()?;
        Ok(AccountNetworkReconcileReport {
            routes: self.route_report,
            mailbox_destinations_changed,
            delivery_routes_applied,
            delivery_routes_removed: stale_delivery.len() as u16,
            manifest_routes_applied,
            manifest_routes_removed: stale_manifest.len() as u16,
            account_sync_routes_applied,
            account_sync_routes_removed,
        })
    }

    pub async fn shutdown(self) -> Result<(), AccountNetworkRuntimeError> {
        let Self {
            delivery_retry,
            mailbox_poll,
            manifest_refresh,
            account_sync,
            route_publication,
            scoped_room_sessions,
            space_mailbox_fanout,
            profile_publication,
            relationship_publication,
            inbox_processing,
            recovery_discovery,
            content,
            server,
            relay_fallback,
            relay_status,
            relays,
            ..
        } = self;
        let mut first_failed = None;
        // First, while the endpoint still runs: its shutdown flush submits
        // what is queued (plan slice M07g2).
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::SpaceMailboxFanout,
            space_mailbox_fanout.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ProfilePublication,
            profile_publication.shutdown().await.is_err(),
        );
        // Plan slice N1: the relay map stays as it is for the rest.
        if let Some(relay_fallback) = relay_fallback {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RelayFallback,
                relay_fallback.shutdown().await.is_err(),
            );
        }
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
            AccountNetworkChildRuntime::ScopedRoomSessions,
            scoped_room_sessions.shutdown().await.is_err(),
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
        if let Some(relay_status) = relay_status {
            relay_status.publish(&relays, RelayRouteStatus::Off);
        }
        if let Some(child) = first_failed {
            return Err(AccountNetworkRuntimeError::Shutdown { child });
        }
        Ok(())
    }
}

/// Plan slice N1: reports what the account endpoint's relays do, and runs the
/// fallback monitor of a custom choice on the runtime's endpoint, owned by the
/// runtime and stopped with it; a runtime a supervisor rebuilds runs a new one
/// on its new endpoint. The local-only transport has no relays.
fn start_relay_route(
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
    config: &AccountNetworkRuntimeConfig,
) -> Option<RelayFallbackTask> {
    let publish = |status| {
        if let Some(relay_status) = config.relay_status.as_ref() {
            relay_status.publish(&config.relays, status);
        }
    };
    match (&config.relays, mode) {
        (_, EndpointMode::LocalOnly) => {
            publish(RelayRouteStatus::Off);
            None
        }
        (RelayChoice::Default, EndpointMode::Public | EndpointMode::RelayOnly) => {
            publish(RelayRouteStatus::Default);
            None
        }
        (RelayChoice::Custom(custom), EndpointMode::Public | EndpointMode::RelayOnly) => {
            Some(spawn_relay_fallback(
                endpoint.clone(),
                custom.clone(),
                default_relay_map(),
                RelayFallbackTimings::default(),
                config.relay_status.clone().unwrap_or_default(),
            ))
        }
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
    lifecycle: DmAttachmentMaintenanceRuntime,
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
    lifecycle: Option<DmAttachmentMaintenanceRuntime>,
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
            lifecycle: None,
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
            lifecycle: self
                .lifecycle
                .expect("staged DM attachment maintenance is present"),
            serve: self.serve.expect("staged content serve policy is present"),
            blobs: self.blobs,
        };
        (server, content)
    }

    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = None;
        if let Some(lifecycle) = self.lifecycle {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::DmAttachmentMaintenance,
                lifecycle.shutdown().await.is_err(),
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
            AccountNetworkChildRuntime::DmAttachmentMaintenance,
            self.lifecycle.shutdown().await.is_err(),
        );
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
    manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    mailbox_poll: MailboxPollRuntime,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    route_publication: RoutePublicationRuntime,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    space_mailbox_fanout: SpaceMailboxFanoutRuntime,
    profile_publication: ProfilePublicationRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

struct StartingBackgrounds {
    delivery_retry: Option<DeliveryRetryRuntime>,
    mailbox_poll: Option<MailboxPollRuntime>,
    manifest_refresh: Option<ManifestRefreshRetryRuntime>,
    account_sync: Option<AccountSyncRuntime>,
    route_publication: Option<RoutePublicationRuntime>,
    scoped_room_sessions: Option<ScopedRoomSessionRuntime>,
    space_mailbox_fanout: Option<SpaceMailboxFanoutRuntime>,
    profile_publication: Option<ProfilePublicationRuntime>,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

impl StartingBackgrounds {
    fn new(delivery_retry: DeliveryRetryRuntime) -> Self {
        Self {
            delivery_retry: Some(delivery_retry),
            mailbox_poll: None,
            manifest_refresh: None,
            account_sync: None,
            route_publication: None,
            scoped_room_sessions: None,
            space_mailbox_fanout: None,
            profile_publication: None,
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
        manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
        route_report: AccountNetworkRouteReport,
    ) -> AccountNetworkBackgrounds {
        AccountNetworkBackgrounds {
            authority_manifest_id,
            delivery_peers,
            manifest_routes,
            route_report,
            delivery_retry: self
                .delivery_retry
                .expect("staged delivery retry is present"),
            mailbox_poll: self.mailbox_poll.expect("staged mailbox poll is present"),
            manifest_refresh: self
                .manifest_refresh
                .expect("staged manifest refresh is present"),
            account_sync: self.account_sync.expect("staged account sync is present"),
            route_publication: self
                .route_publication
                .expect("staged route publication is present"),
            scoped_room_sessions: self
                .scoped_room_sessions
                .expect("staged scoped room sessions is present"),
            space_mailbox_fanout: self
                .space_mailbox_fanout
                .expect("staged Space mailbox fan-out is present"),
            profile_publication: self
                .profile_publication
                .expect("staged profile publication is present"),
            recovery_discovery: self.recovery_discovery,
        }
    }

    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = None;
        if let Some(space_mailbox_fanout) = self.space_mailbox_fanout {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::SpaceMailboxFanout,
                space_mailbox_fanout.shutdown().await.is_err(),
            );
        }
        if let Some(profile_publication) = self.profile_publication {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ProfilePublication,
                profile_publication.shutdown().await.is_err(),
            );
        }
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
        if let Some(scoped_room_sessions) = self.scoped_room_sessions {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::ScopedRoomSessions,
                scoped_room_sessions.shutdown().await.is_err(),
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
        first_failed
    }
}

impl AccountNetworkBackgrounds {
    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let Self {
            delivery_retry,
            mailbox_poll,
            manifest_refresh,
            account_sync,
            route_publication,
            scoped_room_sessions,
            space_mailbox_fanout,
            profile_publication,
            recovery_discovery,
            ..
        } = self;
        let mut first_failed = None;
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::SpaceMailboxFanout,
            space_mailbox_fanout.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ProfilePublication,
            profile_publication.shutdown().await.is_err(),
        );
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
            AccountNetworkChildRuntime::ScopedRoomSessions,
            scoped_room_sessions.shutdown().await.is_err(),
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
    receiver: tokio::sync::Mutex<mpsc::Receiver<Arc<dyn ScopedLink>>>,
}

impl ChannelScopedListener {
    pub(crate) fn new(receiver: mpsc::Receiver<Arc<dyn ScopedLink>>) -> Self {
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
    route_publication_startup_targets: RoutePublicationStartupTargets,
    report: AccountNetworkRouteReport,
    delivery: Vec<DeliveryRetryRoute>,
    /// One route per other active device of the account, by the device.
    manifest_refresh: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    account_sync: Vec<AccountSyncRoute>,
}

/// Test round 1, T1: the manifest refresh routes a reconcile arms of
/// `current`, the account's other active devices' routes as just built:
/// only one for a device `armed` holds no route of, or another one -- a
/// device new to this runtime, or one whose destination moved. Every
/// same-account refresh adopts the sibling's HubCard as the account's card
/// here, which this device's route publication then replaces with its own
/// card at once, and a refresh that changed anything asks for a reconcile.
/// Arming every route on every reconcile therefore had each device of a
/// paired account refresh from the other on every refresh interval, without
/// end, each refresh telling the network its routes changed.
/// Unresolved contacts are re-armed so a completed in-flight refresh cannot
/// hide a newer refresh requirement with the same signer and destination.
fn manifest_refresh_routes_to_arm(
    armed: &BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    current: &BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
) -> Vec<ManifestRefreshRetryRoute> {
    current
        .iter()
        .filter(|(device, route)| route.is_contact() || armed.get(*device) != Some(*route))
        .map(|(_, route)| route.clone())
        .collect()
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
    let mut delivery_peers = BTreeSet::new();
    let mut direct_only_peers = 0_u16;
    let mut unresolved_delivery_peers = 0_u16;
    let mut contact_refresh = Vec::new();
    let removal_peers =
        crate::queued_friend_control::owned_removal_peers(app, &device, identity.account_id())
            .map_err(|error| {
                DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::OwnedControlSource(
                    Box::new(error),
                ))
            })?;
    let ordinary_peers = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            contact.state == ContactState::PENDING || contact.state == ContactState::ACCEPTED
        })
        .map(|contact| contact.peer_account)
        .collect::<BTreeSet<_>>();
    for peer_account in ordinary_peers.union(&removal_peers).copied() {
        let removal_only = !ordinary_peers.contains(&peer_account);
        let snapshot = match app.store().hub_cards().current(peer_account) {
            Ok(snapshot) => snapshot,
            Err(error) if is_peer_card_authority_conflict(&error) => {
                tracing::warn!(peer = ?peer_account, ?error, "account network: contact card authority conflicts");
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let Some(snapshot) = snapshot else {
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
        let mailbox = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        );
        let observed_now_ms = now_ms()?;
        let prepared_route = (|| {
            let route = DeliveryRetryRoute::new_for_peer_card(
                app,
                Arc::clone(&device),
                identity.account_id(),
                peer_account,
                observed_now_ms,
                card,
            )?
            .with_manifest_refresh(
                Arc::clone(app),
                Arc::clone(&device),
                entry.device_id,
                entry.device_generation,
            )?;
            match mailbox {
                Ok(mailbox) => route.with_mailbox(app, mailbox, Arc::clone(&device)),
                Err(_) => {
                    direct_only_peers = direct_only_peers.saturating_add(1);
                    Ok(route)
                }
            }
        })();
        let route = match prepared_route {
            Ok(route) => route,
            Err(error) if is_unresolved_contact_route(&error) => {
                tracing::warn!(peer = ?peer_account, ?error, "account network: a contact has no delivery route");
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                let accepted =
                    checkpoint
                        .snapshot
                        .id_body
                        .contacts
                        .as_slice()
                        .iter()
                        .any(|contact| {
                            contact.peer_account == peer_account
                                && contact.state == ContactState::ACCEPTED
                        });
                if accepted {
                    let candidates =
                        match crate::delivery_retry::recipient_devices::refresh_candidates(
                            app,
                            identity.account_id(),
                            peer_account,
                            observed_now_ms,
                        ) {
                            Ok(candidates) => candidates,
                            Err(error) => {
                                tracing::warn!(
                                    ?peer_account,
                                    ?error,
                                    "account network: current contact refresh candidates are unavailable; retaining the verified historical signer route"
                                );
                                Vec::new()
                            }
                        };
                    let candidate = candidates
                        .iter()
                        .find(|candidate| {
                            candidate.device_id == entry.device_id
                                && candidate.generation == entry.device_generation
                        })
                        .or_else(|| candidates.first());
                    if let Some(candidate) = candidate {
                        contact_refresh.push((
                            (peer_account, candidate.device_id, candidate.generation),
                            ManifestRefreshRetryRoute::new_for_contact(
                                identity.account_id(),
                                peer_account,
                                candidate.device_id,
                                candidate.generation,
                                candidate.destination.clone(),
                            ),
                        ));
                    } else {
                        match device_destination(
                            entry.iroh_endpoint_id,
                            card.unsigned.route.as_ref(),
                        ) {
                            Ok(destination) => contact_refresh.push((
                                (peer_account, entry.device_id, entry.device_generation),
                                ManifestRefreshRetryRoute::new_for_contact(
                                    identity.account_id(),
                                    peer_account,
                                    entry.device_id,
                                    entry.device_generation,
                                    destination,
                                ),
                            )),
                            Err(error) => tracing::warn!(
                                ?peer_account,
                                ?error,
                                "account network: historical contact refresh hints are invalid"
                            ),
                        }
                    }
                    // Background refresh remains armed independently; this route can only
                    // submit freshly encrypted GENERIC work to the verified historical broker.
                    for mailbox_card in snapshot.cards() {
                        if let Ok(mailbox_destination) = endpoint_addr_from_hints(
                            mailbox_card.unsigned.mailbox_service_endpoint_id,
                            &mailbox_card.unsigned.mailbox_service_direct_addresses,
                            &mailbox_card.unsigned.mailbox_service_relay_urls,
                        ) {
                            match DeliveryRetryRoute::new_mailbox_fallback(
                                app,
                                Arc::clone(&device),
                                identity.account_id(),
                                peer_account,
                                mailbox_destination,
                            ) {
                                Ok(route) => {
                                    delivery.push(route);
                                    delivery_peers.insert(peer_account);
                                    break;
                                }
                                Err(error) => tracing::warn!(
                                    ?peer_account,
                                    ?error,
                                    "account network: historical mailbox capability is unavailable"
                                ),
                            }
                        }
                    }
                    continue;
                }
                match device_destination(entry.iroh_endpoint_id, card.unsigned.route.as_ref()) {
                    Ok(destination) => contact_refresh.push((
                        (peer_account, entry.device_id, entry.device_generation),
                        ManifestRefreshRetryRoute::new_for_contact(
                            identity.account_id(),
                            peer_account,
                            entry.device_id,
                            entry.device_generation,
                            destination,
                        ),
                    )),
                    Err(error) => {
                        tracing::warn!(?error, "account network: contact refresh hints are invalid")
                    }
                }
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let route = if removal_only {
            route.for_owned_removals()
        } else {
            route
        };
        delivery.push(route);
        delivery_peers.insert(peer_account);
    }

    let mut manifest_refresh = BTreeMap::new();
    let mut account_sync = Vec::new();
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
        manifest_refresh.insert(
            (
                identity.account_id(),
                entry.device_id,
                entry.device_generation,
            ),
            ManifestRefreshRetryRoute::new(
                identity.account_id(),
                entry.device_id,
                entry.device_generation,
                destination,
            ),
        );
    }
    for (key, route) in contact_refresh {
        manifest_refresh.insert(key, route);
    }

    let report = AccountNetworkRouteReport {
        delivery_routes: delivery.len() as u16,
        direct_only_peers,
        unresolved_delivery_peers,
        manifest_refresh_routes: manifest_refresh.len() as u16,
        unresolved_manifest_devices,
        account_sync_routes: account_sync.len() as u16,
        unresolved_account_sync_devices: unresolved_manifest_devices,
    };
    Ok(AccountNetworkRoutes {
        authority_manifest_id: manifest.manifest_id,
        delivery_peers,
        route_publication_startup_targets,
        report,
        delivery,
        manifest_refresh,
        account_sync,
    })
}

fn is_peer_card_authority_conflict(error: &hub_store::HubCardStoreError) -> bool {
    matches!(
        error,
        hub_store::HubCardStoreError::ManifestLineageConflicted
            | hub_store::HubCardStoreError::RotationEpochConflicted { .. }
            | hub_store::HubCardStoreError::RouteGenerationConflicted { .. }
            | hub_store::HubCardStoreError::EndpointIdConflicted
            | hub_store::HubCardStoreError::DivergentHighWater
    )
}

fn is_unresolved_contact_route(error: &DeliveryRetryRuntimeError) -> bool {
    use crate::DeliveryRetryError;
    use hub_store::PeerDestinationStoreError;

    matches!(
        error,
        DeliveryRetryRuntimeError::Delivery(
            DeliveryRetryError::PeerDestination(
                PeerDestinationStoreError::CurrentCardUnavailable
                    | PeerDestinationStoreError::CurrentAuthorityUnavailable
                    | PeerDestinationStoreError::RefreshRequired
                    | PeerDestinationStoreError::AuthorityMismatch
                    | PeerDestinationStoreError::RequiredCardNotCurrent
                    | PeerDestinationStoreError::SignerNotActive
                    | PeerDestinationStoreError::PreparedStateChanged
            ) | DeliveryRetryError::PeerRouteUnavailable
                | DeliveryRetryError::InvalidManifestRefreshContext
                | DeliveryRetryError::EndpointHints(_)
        )
    ) || matches!(
        error,
        DeliveryRetryRuntimeError::Delivery(DeliveryRetryError::HubCard(error))
            if is_peer_card_authority_conflict(error)
    )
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
    InboxProcessing(#[from] InboxProcessingRuntimeError),
    #[error("account recovery discovery could not start: {0}")]
    AccountRecoveryDiscovery(#[from] std::io::Error),
    #[error(transparent)]
    RelationshipPublication(#[from] RelationshipPublicationRuntimeError),
    #[error(transparent)]
    DmAttachmentMaintenance(#[from] DmAttachmentMaintenanceRuntimeError),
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

#[cfg(all(test, windows))]
#[path = "account_network_runtime/authority_tests.rs"]
mod authority_tests;

#[cfg(test)]
mod tests {
    use super::*;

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
    fn peer_authority_gaps_are_isolated_without_hiding_corrupt_store_state() {
        let authority =
            DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::PeerDestination(
                hub_store::PeerDestinationStoreError::AuthorityMismatch,
            ));
        let corrupt =
            DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::PeerDestination(
                hub_store::PeerDestinationStoreError::PeerGovernance(
                    hub_store::PeerGovernanceStoreError::Corrupt,
                ),
            ));
        assert!(is_unresolved_contact_route(&authority));
        assert!(!is_unresolved_contact_route(&corrupt));
        assert!(!is_peer_card_authority_conflict(
            &hub_store::HubCardStoreError::Corrupt("invalid current descriptor",)
        ));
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

    /// A sibling device's manifest refresh route at loopback `port`.
    fn sibling_route(
        account_id: AccountId,
        marker: u8,
        port: u16,
    ) -> ((AccountId, DeviceId, u32), ManifestRefreshRetryRoute) {
        let device = (DeviceId::from_bytes([marker; 32]), 1);
        let endpoint = iroh::SecretKey::from_bytes(&[marker; 32]).public();
        let address = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        let destination = IrohEndpointAddr::new(endpoint).with_ip_addr(address);
        let route = ManifestRefreshRetryRoute::new(account_id, device.0, device.1, destination);
        ((account_id, device.0, device.1), route)
    }

    /// Test round 1, T1: a reconcile arms a sibling's manifest refresh only
    /// when the sibling is new to the runtime or moved, never again for one
    /// already armed, so a finished same-account refresh stays finished.
    #[test]
    fn reconcile_arms_manifest_refresh_only_for_new_or_moved_siblings() {
        let account_id = AccountId::from_bytes([0xd1; 32]);
        let (first, first_route) = sibling_route(account_id, 0xd2, 4_001);
        let (second, second_route) = sibling_route(account_id, 0xd3, 4_002);
        let armed = BTreeMap::from([(first, first_route.clone())]);

        assert!(manifest_refresh_routes_to_arm(&armed, &armed).is_empty());
        let grown = BTreeMap::from([(first, first_route), (second, second_route.clone())]);
        assert_eq!(
            manifest_refresh_routes_to_arm(&armed, &grown),
            vec![second_route]
        );
        let (_, moved_route) = sibling_route(account_id, 0xd2, 4_003);
        let moved = BTreeMap::from([(first, moved_route.clone())]);
        assert_eq!(
            manifest_refresh_routes_to_arm(&armed, &moved),
            vec![moved_route]
        );
        assert!(manifest_refresh_routes_to_arm(&armed, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn reconcile_rearms_unresolved_contacts_without_rearming_siblings() {
        let local = AccountId::from_bytes([0xe1; 32]);
        let peer = AccountId::from_bytes([0xe2; 32]);
        let (sibling_key, sibling) = sibling_route(local, 0xe3, 4_004);
        let device = DeviceId::from_bytes([0xe4; 32]);
        let destination = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[0xe4; 32]).public());
        let contact =
            ManifestRefreshRetryRoute::new_for_contact(local, peer, device, 1, destination);
        let routes = BTreeMap::from([
            (sibling_key, sibling.clone()),
            ((peer, device, 1), contact.clone()),
        ]);
        assert_eq!(
            manifest_refresh_routes_to_arm(&routes, &routes),
            vec![contact]
        );
        let resolved = BTreeMap::from([(sibling_key, sibling)]);
        assert!(manifest_refresh_routes_to_arm(&routes, &resolved).is_empty());
    }

    #[tokio::test]
    async fn signed_route_hints_fail_closed_without_id_only_downgrade() {
        let directory = tempfile::tempdir().expect("create node data directory");
        let app = HubApp::open(Some(directory.path())).expect("open node app");
        let password = hub_crypto::VaultPassword::new("signed-route-hints");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .expect("create node account");
        let local = app
            .unlock_local_device_password(&password, 100)
            .expect("unlock node device")
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind local Iroh endpoint");
        let identity = local.identity();
        local
            .refresh_device_route(&app, now_ms().expect("current time"))
            .expect("publish local Iroh route");
        let mut route = app
            .store()
            .device_routes()
            .state(DeviceRouteSelector {
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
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
        assert!(device_destination(identity.iroh_endpoint_id(), Some(&route)).is_err());

        route.unsigned.direct_addresses =
            hub_core::manifest::DeviceRouteDirectAddresses::new(Vec::new())
                .expect("empty direct addresses");
        route.unsigned.relay_urls =
            hub_core::manifest::RelayUrls::new(Vec::new()).expect("empty relay URLs");
        route.unsigned.hint_mode = hub_core::manifest::DeviceRouteHintMode::ENDPOINT_ONLY;
        let id_only = device_destination(identity.iroh_endpoint_id(), Some(&route))
            .expect("empty hints allow address lookup");
        assert_eq!(
            id_only.id.as_bytes(),
            identity.iroh_endpoint_id().as_bytes()
        );
        assert_eq!(id_only.ip_addrs().count(), 0);
        assert_eq!(id_only.relay_urls().count(), 0);

        local.endpoint().close().await;
    }
}

#[cfg(test)]
pub(crate) mod c20_regression_tests;
