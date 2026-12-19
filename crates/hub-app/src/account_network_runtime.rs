use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    sync::Arc,
    time::Duration,
};

#[cfg(test)]
use std::sync::{Mutex as TestMutex, MutexGuard as TestMutexGuard};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    wire::ContactState,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, IrohRelayUrl,
    IrohScopedDialer, KnownPeerGroup, LastResortTask, LastResortTimings, RelayChoice,
    RelayFallbackTask, RelayFallbackTimings, RelayLivenessTask, RelayLivenessTimings,
    RelayRouteStatus, RelayStatusPublisher, ScopedDialer, ScopedLink, ScopedLinkError,
    ScopedLinkFuture, ScopedListener, default_relay_map, endpoint_addr_from_device_route,
    last_resort_relay_map, spawn_last_resort, spawn_relay_fallback, spawn_relay_liveness,
};
use hub_store::{DeviceRouteSelector, LocalIdentity};
use tokio::{sync::mpsc, time::Instant};

mod identity;
mod relay_plan;
use identity::{card_signer_entry, carries_local_device};
use relay_plan::RelayRouteTasks;

#[cfg(test)]
use crate::RelationshipPublicationRuntimeSnapshot;
use crate::account_attachment_fetcher::AccountAttachmentFetcher;
use crate::account_recovery_discovery::AccountRecoveryDiscoveryRuntime;
use crate::account_restore::service::AccountRestoreServiceRuntime;
use crate::account_scoped_sessions::AccountScopedSessions;
use crate::profile_publication::ProfilePublicationRuntime;
use crate::route_publication_runtime::RoutePublicationRuntime;
use crate::scoped_attachment_fetch::ScopedAttachmentFetchGuards;
use crate::scoped_room::{
    ScopedJoinPreviewCache, ScopedRoomSessionClient, ScopedRoomSessionRuntime,
};
use crate::{
    AccountProtocolServer, AccountProtocolServerError, AccountSyncRoute, AccountSyncRuntime,
    AccountSyncRuntimeConfig, AccountSyncRuntimeError, ContentResourceSignals,
    ContentServePolicyRuntime, CurrentManifestAuthority, DeliveryRetryRoute, DeliveryRetryRuntime,
    DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError, DmAttachmentMaintenanceRuntime,
    DmAttachmentMaintenanceRuntimeConfig, HubApp, IncomingAudioSessions, MailboxInbox,
    MailboxInboxError, MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RoutePublicationRuntimeError,
};

#[path = "account_network_runtime/degradation.rs"]
mod degradation;
#[path = "account_network_runtime/route_build.rs"]
mod route_build;
#[path = "account_network_runtime/route_reconcile.rs"]
mod route_reconcile;
pub use degradation::*;
use route_build::*;

const MAX_ROUTE_REBUILD_RACE_ATTEMPTS: usize = 4;
/// R-NET-4: the first retry of an optional subsystem that did not start, and
/// the longest wait between retries; each failure doubles the wait.
const OPTIONAL_RETRY_BASE: Duration = Duration::from_secs(2);
const OPTIONAL_RETRY_CAP: Duration = Duration::from_secs(5 * 60);
/// R-NET-4: how many times an optional subsystem is retried before the
/// runtime only reports it; a restart of the network tries it afresh.
const MAX_OPTIONAL_RETRIES: u32 = 12;

#[derive(Clone, Debug)]
pub struct AccountContentRuntimeConfig {
    blobs: FilesystemBlobStore,
    signals: tokio::sync::watch::Receiver<ContentResourceSignals>,
    /// Multi-account Seeder: the budget every seeder shares; `None` for the open account.
    seeder: Option<Arc<crate::SeederBudget>>,
}

impl AccountContentRuntimeConfig {
    #[must_use]
    pub fn new(
        blobs: FilesystemBlobStore,
        signals: tokio::sync::watch::Receiver<ContentResourceSignals>,
    ) -> Self {
        Self {
            blobs,
            signals,
            seeder: None,
        }
    }

    /// The same content, served within `budget`, the budget every seeder shares.
    #[must_use]
    pub(crate) fn with_seeder_budget(mut self, budget: Arc<crate::SeederBudget>) -> Self {
        self.seeder = Some(budget);
        self
    }

    pub(crate) fn seeder_budget(&self) -> Option<Arc<crate::SeederBudget>> {
        self.seeder.clone()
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
    /// The relays the account endpoint uses (plan slice N1). A custom choice
    /// on a transport with relays runs the fallback monitor with the
    /// runtime; the local-only transport uses no relay whatever the choice.
    pub relays: RelayChoice,
    /// Where the runtime reports what its relays do: `Default`, or the
    /// fallback monitor's phases, while it runs, and `Off` once stopped or
    /// on the local-only transport.
    pub relay_status: Option<RelayStatusPublisher>,
    /// Wave R3: the runtime starts with the relays of last resort already in and keeps the
    /// account endpoint off ours from its bind on, as after the rebind that follows the
    /// last resort coming in (`hub_net::spawn_last_resort`'s `engaged`); ignored in privacy
    /// mode, which takes no last resort.
    pub start_on_last_resort: bool,
    /// Wave R3: the custom relays' fallback had dropped them when the runtime this one
    /// replaces was rebound, so the account endpoint stays off them from its bind on until
    /// one connects again (`hub_net::avoid_dead_custom_relays`).
    pub start_off_custom_relays: bool,
    /// Previously failed Space URLs, retained only while still selected on this start.
    pub start_off_space_relays: Vec<iroh::RelayUrl>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccountNetworkChildRuntime {
    DmAttachmentMaintenance,
    ProtocolServer,
    MailboxPoll,
    AccountRestoreService,
    AccountRecoveryDiscovery,
    ScopedRoomSessions,
    ProfilePublication,
    ProfilePhotos,
    BackupBuddies,
    DmHistory,
    DmHistoryShare,
    CachedMirrors,
    AttachmentRetries,
    AccountSync,
    RoutePublication,
    ManifestRefresh,
    DeliveryRetry,
    RelationshipPublication,
    FriendResync,
    RelayFallback,
}

impl AccountNetworkChildRuntime {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::DmAttachmentMaintenance => "content_provider_lifecycle",
            Self::ProtocolServer => "protocol_server",
            Self::MailboxPoll => "mailbox_poll",
            Self::AccountRestoreService => "account_restore_service",
            Self::AccountRecoveryDiscovery => "account_recovery_discovery",
            Self::ScopedRoomSessions => "scoped_room_sessions",
            Self::ProfilePublication => "profile_publication",
            Self::ProfilePhotos => "profile_photos",
            Self::BackupBuddies => "backup_buddies",
            Self::DmHistory => "dm_history",
            Self::DmHistoryShare => "dm_history_share",
            Self::CachedMirrors => "cached_mirrors",
            Self::AttachmentRetries => "attachment_retries",
            Self::AccountSync => "account_sync",
            Self::RoutePublication => "route_publication",
            Self::ManifestRefresh => "manifest_refresh",
            Self::DeliveryRetry => "delivery_retry",
            Self::RelationshipPublication => "relationship_publication",
            Self::FriendResync => "friend_resync",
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

/// Stops a runtime's children one after another, in the caller's order, and remembers the
/// first one whose shutdown failed.
#[derive(Default)]
struct ChildShutdowns(Option<AccountNetworkChildRuntime>);

impl ChildShutdowns {
    async fn stop<E>(
        &mut self,
        child: AccountNetworkChildRuntime,
        shutdown: Option<impl std::future::Future<Output = Result<(), E>>>,
    ) {
        if let Some(shutdown) = shutdown {
            observe_child_shutdown(&mut self.0, child, shutdown.await.is_err());
        }
    }
}

pub struct AccountNetworkRuntime {
    app: Arc<HubApp>,
    mode: EndpointMode,
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    route_reconcile: route_reconcile::RouteReconcileBook,
    /// Sibling and unresolved contact refresh routes last armed by this runtime.
    manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    /// R-NET-4: optional; `None` while it could not start, retried with
    /// backoff ([`Self::degradations`]).
    mailbox_poll: Option<MailboxPollRuntime>,
    mailbox_poll_config: MailboxPollRuntimeConfig,
    /// The installed mailbox configuration and the own mailbox rows' revisions the poll
    /// last took ([`Self::replace_mailbox_destinations`]).
    mailbox_configuration: Option<(
        Arc<hub_net::mailbox_catalog::MailboxCatalog>,
        crate::mailbox::account_fetch::ReceiveSource,
    )>,
    restore_service: Option<AccountRestoreServiceRuntime>,
    /// R-NET-4: the optional subsystems this runtime runs without.
    degradations: Degradations,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    route_publication: Option<RoutePublicationRuntime>,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    /// Plan slice S47a: sends the local profile to contacts and Spaces.
    profile_publication: ProfilePublicationRuntime,
    profile_photos: crate::profile_photo::ProfilePhotoRuntime,
    /// P-ACCOUNT-BACKUP: meets the account's backup buddies.
    backup_buddies: crate::account_backup_buddies::BackupBuddyRuntime,
    dm_history: crate::dm_history::DmHistoryRuntime,
    dm_history_share: crate::dm_history_share::DmHistoryShareRuntime,
    cached_mirrors: Option<crate::scoped_room::CachedMirrorRuntime>,
    /// Retries the Space files that wait for a holder, while content runs.
    attachment_retries: Option<crate::scoped_room::AttachmentRetryRuntime>,
    /// Loads the soundboard clips a call asked for, while content runs.
    sound_clip_loader: Option<crate::account_attachment_fetcher::SoundClipLoader>,
    relationship_publication: RelationshipPublicationRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
    content: Option<AccountContentRuntimes>,
    server: AccountProtocolServer,
    /// Plan slice N1: the fallback monitor of a custom relay choice, and the
    /// last resort's (Wave R3) of every public network.
    relay_fallback: Option<RelayRouteTasks>,
    /// #37: keeps the message clock's server offset; stops with the network.
    _message_clock: crate::message_clock::MessageClockTask,
    sibling_wake: crate::sibling_wake::SiblingWakeRuntime,
    /// #170: the member side keeps its WAKE grants and Space registrations current.
    space_wake: crate::push_registration::SpaceWakeMemberRuntime,
    /// #170: the waker side sends the Space's member wakes from this device.
    space_waker: crate::space_waker::SpaceWakerRuntime,
    relay_status: Option<RelayStatusPublisher>,
    /// The relay choice every status of this runtime is published with.
    relays: RelayChoice,
    /// ADR 0055 plan slice S23c2b: per-content-id fetch mutual exclusion
    /// for the attachment fetchers this runtime hands out
    /// ([`Self::attachment_fetcher`]) -- see [`ScopedAttachmentFetchGuards`]'s
    /// own doc. One instance for this account's whole runtime lifetime,
    /// shared by every fetcher, exactly like every other per-account registry
    /// this struct owns.
    scoped_attachment_fetch_guards: Arc<ScopedAttachmentFetchGuards>,
    /// Test round 1, T8: the Space join previews and Space codes this
    /// runtime asked about lately (`crate::account_join_preview`), shared
    /// with the previewers it hands out.
    scoped_join_previews: Arc<ScopedJoinPreviewCache>,
}

#[cfg(feature = "test-hooks")]
tokio::task_local! {
    static SESSION_START_GATE: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
}

impl AccountNetworkRuntime {
    /// Hold just this worker after session and publication tasks have started,
    /// before their handles can be handed to the network owner.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub async fn with_session_start_gate_for_test(
        gate: (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>),
        worker: impl std::future::Future<Output = ()>,
    ) {
        SESSION_START_GATE.scope(gate, worker).await;
    }

    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Self::start_with_config(app, mode, AccountNetworkRuntimeConfig::default()).await
    }

    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        // Boxed: hosts await the start through several layers, each holding it inline.
        Box::pin(Self::start_inner(app, mode, config, None)).await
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
        config: AccountNetworkRuntimeConfig,
        content: AccountContentRuntimeConfig,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        Box::pin(Self::start_inner(app, mode, config, Some(content))).await
    }

    /// Starts the account network. R-NET-4: only a core step failing fails
    /// the start -- the account, the relationship publication guarding its
    /// relationship state, the endpoint, router and inbound protocols, the
    /// routes, delivery, manifest refresh, account sync and route
    /// publication. An optional subsystem that does not start is warned of
    /// and recorded ([`Self::degraded_subsystems`]), retried with backoff
    /// where that can help, and the network runs without it.
    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mut config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkRuntimeError> {
        let local_account = app
            .activate_local_account()?
            .ok_or(AccountNetworkRuntimeError::AccountNotInitialized)?
            .account_id();
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::fail_network_start(local_account) {
            return Err(AccountNetworkRuntimeError::ClockUnavailable);
        }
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
        if mode != EndpointMode::LocalOnly {
            config.relays = crate::scoped_room::space_relay_choice(&app, &config.relays)
                .unwrap_or_else(|error| {
                    tracing::warn!(?error, "Space relay selection unavailable at startup");
                    config.relays.configured()
                });
        }
        let mut degradations = Degradations::default();
        let (server, content) = match content {
            Some(content) => {
                let signals = content.signals();
                let (server, serve) = match AccountProtocolServer::start_with_content(
                    Arc::clone(&app),
                    mode,
                    &config.relays,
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
                let lifecycle =
                    match start_dm_attachment_maintenance(&app, server.signing_device(), signals)
                        .await
                    {
                        Ok(lifecycle) => Some(lifecycle),
                        Err(error) => {
                            degradations.note(
                                AccountNetworkChildRuntime::DmAttachmentMaintenance,
                                error,
                                false,
                            );
                            None
                        }
                    };
                let content = AccountContentRuntimes {
                    lifecycle,
                    serve,
                    blobs: content.blobs().clone(),
                };
                (server, Some(content))
            }
            None => match AccountProtocolServer::start_with_relays(
                Arc::clone(&app),
                mode,
                &config.relays,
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
        // Before anything dials: no datagram of this endpoint waits on a dead relay. Privacy
        // mode takes no last resort, so it keeps its own relays (R7-4).
        if config.start_on_last_resort && hub_net::last_resort_allowed(mode) {
            hub_net::avoid_dead_relays(
                server.endpoint().id(),
                &our_relays(&config),
                &last_resort_relay_map(),
            );
        }
        let mut dropped = config
            .start_off_space_relays
            .iter()
            .filter(|url| config.relays.space_urls().contains(url))
            .cloned()
            .collect::<Vec<_>>();
        if let RelayChoice::Custom(custom) = config.relays.configured()
            && config.start_off_custom_relays
        {
            dropped.extend_from_slice(custom.urls());
        }
        if !dropped.is_empty() && mode != EndpointMode::LocalOnly {
            hub_net::avoid_dead_custom_relays(
                server.endpoint().id(),
                &dropped,
                &default_relay_map(),
            );
        }
        let backgrounds = match Self::start_backgrounds(
            Arc::clone(&app),
            &server,
            mode,
            &config,
            &mut degradations,
            content.as_ref().map(|content| content.blobs.clone()),
        )
        .await
        {
            Ok(backgrounds) => backgrounds,
            Err(error) => {
                return Err(Self::stop_server_after_startup_error(
                    relationship_publication,
                    content,
                    server,
                    error,
                )
                .await);
            }
        };
        // P-FORWARD-COMPAT D9: what an older build parked runs again once.
        crate::parked_replay::replay_parked_unknown(&app, &server.signing_device());
        let relay_fallback = RelayRouteTasks::start(
            Arc::clone(&app),
            server.endpoint().clone(),
            mode,
            config.clone(),
        );
        let message_clock = crate::message_clock::spawn(
            &app,
            server.endpoint().clone(),
            server.identity().account_id(),
        );
        let profile_photos = crate::profile_photo::ProfilePhotoRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            server.identity().account_id(),
            server.signing_device(),
            content.as_ref().map(|content| content.blobs.clone()),
        );
        let backup_buddies = crate::account_backup_buddies::BackupBuddyRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            server.identity().account_id(),
        );
        let dm_history = crate::dm_history::DmHistoryRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            server.identity(),
            server.signing_device(),
            crate::dm_history::DmHistorySessionConfig::production(),
        );
        let dm_history_share = crate::dm_history_share::DmHistoryShareRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            server.identity(),
            server.signing_device(),
        );
        let scoped_attachment_fetch_guards = Arc::<ScopedAttachmentFetchGuards>::default();
        let cached_mirrors = content.as_ref().and_then(|content| {
            // The mirror fetches through this runtime's own fetcher, so its fetches share the
            // per-content guards with, and wait out, every fetch a person asks for.
            let fetcher = AccountAttachmentFetcher::new(
                Arc::clone(&app),
                server.endpoint().clone(),
                Some(content.blobs.clone()),
                ScopedRoomSessionClient::clone(&backgrounds.scoped_room_sessions),
                Arc::clone(&scoped_attachment_fetch_guards),
                server.signing_device(),
                server.identity().account_id(),
            );
            crate::scoped_room::CachedMirrorRuntime::spawn(
                Arc::clone(&app),
                server.signing_device(),
                content.blobs.clone(),
                Some(crate::scoped_room::MirrorFiles {
                    source: Arc::new(fetcher),
                    foreground: Arc::clone(&scoped_attachment_fetch_guards.foreground),
                    config: crate::scoped_room::MirrorFetchConfig::production(),
                }),
            )
        });
        // Through this runtime's own fetcher too: a retry shares the per-content guards with,
        // and waits out, every fetch a person asks for.
        let attachment_retries = content.as_ref().map(|content| {
            let fetcher = AccountAttachmentFetcher::new(
                Arc::clone(&app),
                server.endpoint().clone(),
                Some(content.blobs.clone()),
                ScopedRoomSessionClient::clone(&backgrounds.scoped_room_sessions),
                Arc::clone(&scoped_attachment_fetch_guards),
                server.signing_device(),
                server.identity().account_id(),
            );
            crate::scoped_room::AttachmentRetryRuntime::spawn(
                Arc::clone(app.scoped_room_runtime.attachment_retries()),
                Arc::new(fetcher),
                Arc::clone(&scoped_attachment_fetch_guards.foreground),
                Arc::clone(app.background_transfers()),
            )
        });
        // Through this runtime's own fetcher too, sharing its per-content guards.
        let sound_clip_loader = content.as_ref().map(|content| {
            crate::account_attachment_fetcher::SoundClipLoader::spawn(
                AccountAttachmentFetcher::new(
                    Arc::clone(&app),
                    server.endpoint().clone(),
                    Some(content.blobs.clone()),
                    ScopedRoomSessionClient::clone(&backgrounds.scoped_room_sessions),
                    Arc::clone(&scoped_attachment_fetch_guards),
                    server.signing_device(),
                    server.identity().account_id(),
                ),
            )
        });
        let sibling_wake = crate::sibling_wake::SiblingWakeRuntime::spawn(
            crate::push_registration::PushNetwork {
                app: Arc::clone(&app),
                endpoint: server.endpoint().clone(),
                device: server.signing_device(),
                account_id: server.identity().account_id(),
                poll: backgrounds
                    .mailbox_poll
                    .as_ref()
                    .map(MailboxPollRuntime::push_handle),
            },
            ScopedRoomSessionClient::clone(&backgrounds.scoped_room_sessions),
        );
        let space_wake = crate::push_registration::SpaceWakeMemberRuntime::spawn(
            crate::push_registration::PushNetwork {
                app: Arc::clone(&app),
                endpoint: server.endpoint().clone(),
                device: server.signing_device(),
                account_id: server.identity().account_id(),
                poll: backgrounds
                    .mailbox_poll
                    .as_ref()
                    .map(MailboxPollRuntime::push_handle),
            },
            ScopedRoomSessionClient::clone(&backgrounds.scoped_room_sessions),
        );
        let space_waker =
            crate::space_waker::SpaceWakerRuntime::spawn(crate::push_registration::PushNetwork {
                app: Arc::clone(&app),
                endpoint: server.endpoint().clone(),
                device: server.signing_device(),
                account_id: server.identity().account_id(),
                poll: backgrounds
                    .mailbox_poll
                    .as_ref()
                    .map(MailboxPollRuntime::push_handle),
            });
        Ok(Self {
            sibling_wake,
            space_wake,
            space_waker,
            app,
            mode,
            authority_manifest_id: backgrounds.authority_manifest_id,
            delivery_peers: backgrounds.delivery_peers,
            route_reconcile: backgrounds.route_reconcile,
            manifest_routes: backgrounds.manifest_routes,
            route_report: backgrounds.route_report,
            delivery_retry: backgrounds.delivery_retry,
            mailbox_poll: backgrounds.mailbox_poll,
            mailbox_poll_config: config.mailbox_poll,
            mailbox_configuration: None,
            restore_service: backgrounds.restore_service,
            degradations,
            manifest_refresh: backgrounds.manifest_refresh,
            account_sync: backgrounds.account_sync,
            route_publication: backgrounds.route_publication,
            scoped_room_sessions: backgrounds.scoped_room_sessions,
            profile_publication: backgrounds.profile_publication,
            profile_photos,
            backup_buddies,
            dm_history,
            dm_history_share,
            cached_mirrors,
            attachment_retries,
            sound_clip_loader,
            recovery_discovery: backgrounds.recovery_discovery,
            relationship_publication,
            content,
            server,
            relay_fallback,
            _message_clock: message_clock,
            relay_status: config.relay_status,
            relays: config.relays,
            scoped_attachment_fetch_guards,
            scoped_join_previews: Arc::default(),
        })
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

    async fn stop_server_after_startup_error(
        relationship_publication: RelationshipPublicationRuntime,
        content: Option<AccountContentRuntimes>,
        server: AccountProtocolServer,
        startup: AccountNetworkRuntimeError,
    ) -> AccountNetworkRuntimeError {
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
        mode: EndpointMode,
        config: &AccountNetworkRuntimeConfig,
        degradations: &mut Degradations,
        blobs: Option<FilesystemBlobStore>,
    ) -> Result<AccountNetworkBackgrounds, AccountNetworkRuntimeError> {
        let identity = server.identity();
        let device = server.signing_device();
        // P-ACCOUNT-LOG AL5, AL6: declare account-core rotation support, then checkpoint, rotate
        // and prune before the route plan reads the view. A failure leaves the work for the next
        // start or account sync. The writes bump the account's evidence, so the plan built after
        // them already reflects the rotated account core.
        match now_ms() {
            Ok(now) => {
                match crate::run_store_work(|| {
                    let checkpoints = app.account_checkpoints();
                    checkpoints.declare_device(&device, now)?;
                    checkpoints.maintain(&device, now)
                }) {
                    Ok(report) => {
                        if let Some(diagnostic) = report.diagnostic {
                            tracing::warn!(
                                diagnostic = diagnostic.code(),
                                "account core rotation needs this device to be paired again"
                            );
                        }
                    }
                    Err(error) => {
                        tracing::warn!(?error, "account checkpoint maintenance failed");
                    }
                }
            }
            Err(error) => tracing::warn!(?error, "account checkpoint maintenance has no clock"),
        }
        let authority = app.current_manifest_authority(identity.account_id())?;
        let mut routes = build_routes_after_race(&app, identity, Arc::clone(&device), &authority)?;
        let route_reconcile =
            route_reconcile::RouteReconcileBook::seed(&app, identity.account_id(), &mut routes);
        let authority_manifest_id = server.authority_manifest_id();
        if routes.authority_manifest_id != authority_manifest_id {
            return Err(AccountNetworkRuntimeError::AuthorityChanged {
                started_manifest_id: authority_manifest_id,
                current_manifest_id: routes.authority_manifest_id,
            });
        }
        publish_known_peers(&app, &routes.known_endpoints);
        let delivery_peers = routes.delivery_peers.clone();
        let manifest_routes = routes.manifest_refresh.clone();
        let endpoint = server.endpoint().clone();
        let delivery_retry = DeliveryRetryRuntime::spawn(
            Arc::clone(&app),
            endpoint.clone(),
            Arc::clone(&device),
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
        // Test round #32: answer accepted friends' new requests (`crate::friend_resync`).
        app.start_friend_resync(Arc::clone(&device), identity.account_id(), endpoint.clone())
            .await;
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
        // Plan slice S47a: the local profile goes to every accepted contact
        // and, when it changes, to the Space sessions, its photo kept in the
        // content store for them.
        backgrounds.profile_publication = Some(ProfilePublicationRuntime::spawn(
            Arc::clone(&app),
            identity.account_id(),
            Arc::clone(&device),
            blobs,
        ));
        backgrounds.restore_service = match AccountRestoreServiceRuntime::spawn_pending(
            Arc::clone(&app),
            endpoint.clone(),
            identity,
            Arc::clone(&device),
        ) {
            Ok(service) => service,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        // First inbox belongs exclusively to the service child until Ready.
        if backgrounds.restore_service.is_none() {
            // R-NET-4: mailbox polling is optional and retried.
            let polled =
                start_mailbox_poll(&app, &endpoint, &device, authority, config.mailbox_poll).await;
            match polled {
                Ok(mailbox_poll) => backgrounds.mailbox_poll = Some(mailbox_poll),
                Err(error) => {
                    degradations.note(AccountNetworkChildRuntime::MailboxPoll, error, true)
                }
            }
        }
        // R-PAIR-3: LAN recovery discovery is optional and retried; no
        // error of it stops the network.
        match start_recovery_discovery(&app, server, mode) {
            Some(Ok(runtime)) => backgrounds.recovery_discovery = Some(runtime),
            Some(Err(error)) => {
                degradations.note(
                    AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                    error,
                    true,
                );
            }
            None => {}
        }
        // A local handoff leaves the restore service retrying its mailbox part. The account is
        // already usable, so it still publishes its own route: without it a sibling cannot
        // reach this device and the account documents never sync back. While that service runs,
        // a publication that cannot start is recorded and retried by `finish_restore_service`
        // once the service is ready; without one it still fails the start.
        let restoring = backgrounds.restore_service.is_some();
        let publication = match RoutePublicationRuntime::spawn(
            Arc::clone(&app),
            server.endpoint().clone(),
            identity,
            Arc::clone(&device),
        ) {
            Ok(runtime) => Some(runtime),
            Err(error) if restoring => {
                degradations.note(AccountNetworkChildRuntime::RoutePublication, error, true);
                None
            }
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        if let Some(mut route_publication) = publication {
            #[cfg(feature = "test-hooks")]
            if let Ok((entered, release)) = SESSION_START_GATE.try_with(Clone::clone) {
                entered.notify_one();
                release.notified().await;
            }
            match route_publication.wait_startup().await {
                Ok(_) => {
                    // A restored device knows its siblings only by what the account authority
                    // record names. The publication runtime is listening now, so re-read that
                    // record once: the sibling's signed route is admitted and account sync can
                    // fill the restored account (and its Spaces) from it. This local one-shot
                    // bypasses the sibling wake spacing, which may hold a wake sent before the
                    // runtime existed.
                    if identity.kind() == hub_store::LocalIdentityKind::Restored {
                        let _ = route_publication.reread_authority();
                    }
                    backgrounds.route_publication = Some(route_publication);
                }
                Err(error) if restoring => {
                    let _ = route_publication.shutdown().await;
                    degradations.note(AccountNetworkChildRuntime::RoutePublication, error, true);
                }
                Err(error) => {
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
            }
        }
        Ok(backgrounds.into_backgrounds(
            authority_manifest_id,
            delivery_peers,
            manifest_routes,
            routes.report,
            route_reconcile,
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

    /// What this runtime's endpoint already knows of `relays` under `choice`, read from its
    /// cached home-relay statuses and the monitors' dead sets; it never opens a connection.
    #[must_use]
    pub fn relay_states(
        &self,
        choice: &RelayChoice,
        relays: &[IrohRelayUrl],
    ) -> Vec<hub_net::RelayReading> {
        hub_net::read_relay_states(self.endpoint(), choice, relays)
    }

    pub(crate) fn invitation_registry(&self) -> Arc<crate::PairingInvitationRegistry> {
        self.server.invitation_registry()
    }

    /// Queue a trusted local signal; each child coalesces it before granting a re-probe.
    pub(crate) async fn reprobe_siblings(&self) -> Result<(), AccountNetworkRuntimeError> {
        self.account_sync.reprobe_parked().await?;
        self.manifest_refresh.reprobe_exhausted().await?;
        Ok(())
    }

    #[must_use]
    pub(crate) fn transport_is_active(&self) -> bool {
        self.server.transport_is_active()
    }

    pub(crate) fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        self.server.signing_device()
    }

    pub(crate) fn push_network(&self) -> crate::push_registration::PushNetwork {
        crate::push_registration::PushNetwork {
            app: Arc::clone(&self.app),
            endpoint: self.endpoint().clone(),
            device: self.signing_device(),
            account_id: self.identity().account_id(),
            poll: self
                .mailbox_poll
                .as_ref()
                .map(MailboxPollRuntime::push_handle),
        }
    }

    #[must_use]
    pub const fn route_report(&self) -> AccountNetworkRouteReport {
        self.route_report
    }

    #[must_use]
    pub fn route_publication_snapshot(&self) -> Option<crate::RoutePublicationSnapshot> {
        self.route_publication
            .as_ref()?
            .subscribe()
            .borrow()
            .as_ref()
            .copied()
    }

    #[must_use]
    #[cfg(test)]
    pub fn relationship_publication_snapshot(
        &self,
    ) -> Option<RelationshipPublicationRuntimeSnapshot> {
        self.relationship_publication.subscribe().borrow().clone()
    }

    #[must_use]
    #[cfg(test)]
    pub fn subscribe_relationship_publication(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>> {
        self.relationship_publication.subscribe()
    }

    #[must_use]
    pub fn account_sync_snapshot(&self) -> Option<crate::AccountSyncRuntimeSnapshot> {
        *self.account_sync.subscribe().borrow()
    }

    /// The mailbox's latest receive opportunity, without waking it.
    pub fn mailbox_poll_snapshot(&self) -> Option<crate::MailboxPollRuntimeSnapshot> {
        self.mailbox_poll
            .as_ref()
            .and_then(MailboxPollRuntime::snapshot)
    }

    #[must_use]
    pub fn dm_history_snapshot(&self) -> crate::dm_history::DmHistoryRuntimeSnapshot {
        self.dm_history.snapshot()
    }

    pub fn subscribe_dm_history(
        &self,
    ) -> tokio::sync::watch::Receiver<crate::dm_history::DmHistoryRuntimeSnapshot> {
        self.dm_history.subscribe()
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

    /// R-DESK-2: the scoped session handle this runtime hands out, which
    /// redeems invites and join links without borrowing the runtime (see
    /// [`crate::AccountScopedSessions`]). Redeeming is explicit and never
    /// retried on its own: accepting an invite is a person's decision and its
    /// failure is theirs to see.
    pub(crate) fn scoped_sessions(&self) -> AccountScopedSessions {
        AccountScopedSessions::new(ScopedRoomSessionClient::clone(&self.scoped_room_sessions))
    }

    /// R-FRIEND-1: a cheap clone of this runtime's scoped session client, which
    /// short codes ask a Space member's device for its friend invite through
    /// (`crate::AccountShortCodeClient::member_friend_invite`).
    pub(crate) fn scoped_room_session_client(&self) -> ScopedRoomSessionClient {
        ScopedRoomSessionClient::clone(&self.scoped_room_sessions)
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
    /// the shareable part of what its live endpoint reports right now
    /// ([`crate::ScopedEndpointHint::of_local_endpoint`]: in privacy mode the
    /// relay alone) -- refused when that is nothing, so a link is never
    /// created with nothing a peer could dial without discovery.
    pub fn scoped_endpoint_hint(
        &self,
    ) -> Result<crate::ScopedEndpointHint, crate::ScopedEndpointHintError> {
        crate::ScopedEndpointHint::of_local_endpoint(self.endpoint())
    }

    /// R-DESK-2: the attachment fetcher this runtime hands out, a cheap clone
    /// of what a download needs, so the caller downloads without borrowing
    /// the runtime (see [`crate::AccountAttachmentFetcher`]).
    pub(crate) fn attachment_fetcher(&self) -> AccountAttachmentFetcher {
        AccountAttachmentFetcher::new(
            Arc::clone(&self.app),
            self.server.endpoint().clone(),
            self.content.as_ref().map(|content| content.blobs.clone()),
            ScopedRoomSessionClient::clone(&self.scoped_room_sessions),
            Arc::clone(&self.scoped_attachment_fetch_guards),
            self.signing_device(),
            self.server.identity().account_id(),
        )
    }

    /// R-NET-4: the optional subsystems this runtime runs without -- one
    /// that did not start or stopped -- for diagnostics.
    #[must_use]
    pub fn degraded_subsystems(&self) -> Vec<AccountNetworkDegradation> {
        self.degradations.report().collect()
    }

    /// R-NET-4: when the next retried optional subsystem is due, for the
    /// supervisor to ask for a reconcile then.
    #[must_use]
    pub(crate) fn next_optional_retry(&self) -> Option<Instant> {
        let ready = self
            .restore_service
            .as_ref()
            .filter(|service| service.is_ready());
        let restore_due = ready.and_then(|_| {
            match self
                .degradations
                .0
                .get(&AccountNetworkChildRuntime::RoutePublication)
            {
                Some(degraded) => degraded.retry_at,
                None => Some(Instant::now()),
            }
        });
        [self.degradations.next_retry(), restore_due]
            .into_iter()
            .flatten()
            .min()
    }

    #[must_use]
    pub(crate) const fn authority_manifest_id(&self) -> ManifestId {
        self.authority_manifest_id
    }

    /// R-PAIR-4: carries the account's changed manifest -- a sibling
    /// paired, revoked or recovered -- into this running runtime, then
    /// reconciles its routes ([`Self::reconcile_routes`]): the inbound
    /// services take the new authority in place, the existing mailbox receiver
    /// reloads its current evidence, and route publication re-publishes
    /// the card and routes. The endpoint, router, every call, stream and
    /// Space session run on; the Space session runtime and account sync
    /// re-check the account's devices and end only a revoked sibling's
    /// sessions. [`AccountNetworkRuntimeError::AuthorityRestartRequired`]
    /// when only a restart can carry the change: this device left the
    /// manifest, or its keys or endpoint changed.
    pub(crate) async fn apply_authority_change(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        let identity = self.identity();
        let device = self.server.signing_device();
        // A checkpoint that reached this device: state that it saw it, so the account's devices
        // may drop what it covers once every live device did.
        match crate::governance_checkpoint_writer::sign_checkpoint_seen_if_due(
            self.app.store(),
            &device,
            identity.account_id(),
        ) {
            Ok(true) => {
                if let Err(error) = self
                    .app
                    .rebuild_current_account_authority(identity.account_id())
                {
                    tracing::warn!(%error, "account network: authority rebuild after checkpoint seen deferred");
                }
            }
            Ok(false) => {}
            Err(error) => {
                tracing::info!(%error, "account network: no checkpoint seen was signed");
            }
        }
        let authority = self.app.current_manifest_authority(identity.account_id())?;
        let current_manifest_id = authority.manifest().manifest_id;
        if current_manifest_id != self.authority_manifest_id {
            if !carries_local_device(
                authority.manifest().id_body.active_devices.as_slice(),
                &device,
                identity.iroh_endpoint_id(),
            ) {
                return Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                    started_manifest_id: self.authority_manifest_id,
                    current_manifest_id,
                });
            }
            self.server.apply_authority(&authority)?;
            tracing::info!(
                previous_manifest_id = ?self.authority_manifest_id,
                ?current_manifest_id,
                "account network: carrying the account's changed manifest in place"
            );
            self.authority_manifest_id = current_manifest_id;
            if self.mailbox_poll.is_some() {
                self.app.wake_mailbox_receive(
                    identity.account_id(),
                    crate::MailboxPollTrigger::Configuration,
                );
            } else if self.restore_service.is_none() {
                let polled = start_mailbox_poll(
                    &self.app,
                    self.server.endpoint(),
                    &device,
                    authority,
                    self.mailbox_poll_config,
                )
                .await;
                self.install_mailbox_poll(polled);
            }
        }
        self.reconcile_routes().await
    }

    fn install_mailbox_poll(
        &mut self,
        polled: Result<MailboxPollRuntime, AccountNetworkRuntimeError>,
    ) {
        match polled {
            Ok(mailbox_poll) => {
                self.mailbox_poll = Some(mailbox_poll);
                self.degradations
                    .clear(AccountNetworkChildRuntime::MailboxPoll);
            }
            Err(error) => {
                self.degradations
                    .note(AccountNetworkChildRuntime::MailboxPoll, error, true);
            }
        }
    }

    async fn finish_restore_service(&mut self, now: Instant) {
        let Some(service) = self
            .restore_service
            .as_mut()
            .filter(|service| service.is_ready())
        else {
            return;
        };
        if let Some(degraded) = self
            .degradations
            .0
            .get(&AccountNetworkChildRuntime::RoutePublication)
            && degraded.retry_at.is_none_or(|at| at > now)
        {
            return;
        }
        if let Err(error) = service.join_ready().await {
            self.degradations
                .note(AccountNetworkChildRuntime::RoutePublication, error, true);
            return;
        }
        if self.route_publication.is_none() {
            let started = RoutePublicationRuntime::spawn(
                Arc::clone(&self.app),
                self.server.endpoint().clone(),
                self.identity(),
                self.server.signing_device(),
            );
            let mut publication = match started {
                Ok(publication) => publication,
                Err(error) => {
                    self.degradations.note(
                        AccountNetworkChildRuntime::RoutePublication,
                        error,
                        true,
                    );
                    return;
                }
            };
            if let Err(error) = publication.wait_startup().await {
                let _ = publication.shutdown().await;
                self.degradations
                    .note(AccountNetworkChildRuntime::RoutePublication, error, true);
                return;
            }
            self.route_publication = Some(publication);
            self.degradations
                .clear(AccountNetworkChildRuntime::RoutePublication);
        }
        // The mailbox is usable now: a restored device reads the account authority record once
        // more, so the sibling card it names is admitted and the account (and its Spaces) can
        // fill from that sibling. A publication started before this point may have read a
        // record that did not answer yet.
        if self.identity().kind() == hub_store::LocalIdentityKind::Restored
            && let Some(publication) = self.route_publication.as_ref()
        {
            let _ = publication.reread_authority();
        }
        if let Some(service) = self.restore_service.take() {
            let _ = service.shutdown().await;
        }
        let polled = match self
            .app
            .current_manifest_authority(self.identity().account_id())
        {
            Ok(authority) => {
                start_mailbox_poll(
                    &self.app,
                    self.server.endpoint(),
                    &self.server.signing_device(),
                    authority,
                    self.mailbox_poll_config,
                )
                .await
            }
            Err(error) => Err(error.into()),
        };
        self.install_mailbox_poll(polled);
    }

    /// R-NET-4: starts again each retried optional subsystem whose backoff
    /// ran out.
    async fn retry_optional_subsystems(&mut self) {
        let now = Instant::now();
        self.finish_restore_service(now).await;
        if self.restore_service.is_none()
            && self.mailbox_poll.is_none()
            && self
                .degradations
                .due(AccountNetworkChildRuntime::MailboxPoll, now)
        {
            let polled = match self
                .app
                .current_manifest_authority(self.identity().account_id())
            {
                Ok(authority) => {
                    start_mailbox_poll(
                        &self.app,
                        self.server.endpoint(),
                        &self.server.signing_device(),
                        authority,
                        self.mailbox_poll_config,
                    )
                    .await
                }
                Err(error) => Err(error.into()),
            };
            self.install_mailbox_poll(polled);
        }
        if self.recovery_discovery.is_none()
            && self
                .degradations
                .due(AccountNetworkChildRuntime::AccountRecoveryDiscovery, now)
            && let Some(started) = start_recovery_discovery(&self.app, &self.server, self.mode)
        {
            match started {
                Ok(runtime) => {
                    self.recovery_discovery = Some(runtime);
                    self.degradations
                        .clear(AccountNetworkChildRuntime::AccountRecoveryDiscovery);
                }
                Err(error) => self.degradations.note(
                    AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                    error,
                    true,
                ),
            }
        }
    }

    /// Hands the mailbox poll the account's current mailboxes; whether they
    /// changed. A poll that stopped is dropped and retried; a read of the
    /// mailboxes that failed keeps the poll on the ones it has.
    async fn replace_mailbox_destinations(&mut self, account_id: AccountId) -> bool {
        if account_id != self.identity().account_id() {
            return false;
        }
        // The catalog the mailbox poll reads is rebuilt on every read from the installed
        // configuration and the account's own mailbox rows; a fresh `Arc` alone is no change.
        // The installed configuration's own `Arc` and the rows' revisions are: comparing the
        // rebuilt one by pointer called every route refresh a mailbox change and forced a
        // fetch each time (tester log 2026-12-05).
        let source = self.app.mailbox_catalog().and_then(|_| {
            let catalog = self.app.configured_mailbox_catalog()?;
            let control = self
                .app
                .store()
                .mailbox()
                .own_control_revision(account_id)?;
            let evidence = self
                .app
                .store()
                .account_views()
                .evidence_revision(account_id)?;
            let projection = self
                .app
                .network_route_changes
                .published(account_id)
                .map(|(_, receipt)| receipt.generation());
            Ok((catalog, (control, evidence, projection)))
        });
        let (catalog, revision) = match source {
            Ok(source) => source,
            Err(error) => {
                self.degradations
                    .note(AccountNetworkChildRuntime::MailboxPoll, error, true);
                return false;
            }
        };
        if self
            .mailbox_configuration
            .as_ref()
            .is_some_and(|(previous, old)| Arc::ptr_eq(previous, &catalog) && *old == revision)
        {
            return false;
        }
        self.mailbox_configuration = Some((catalog, revision));
        match self
            .mailbox_poll
            .as_ref()
            .map(MailboxPollRuntime::configuration_changed)
        {
            Some(Ok(changed)) => changed,
            Some(Err(error)) => {
                self.degradations
                    .note(AccountNetworkChildRuntime::MailboxPoll, error, true);
                false
            }
            None => false,
        }
    }

    pub async fn reconcile_routes(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        let mut report = route_reconcile::reconcile(self).await?;
        report.mailbox_destinations_changed = self
            .replace_mailbox_destinations(self.identity().account_id())
            .await;
        if let Some(publication) = self.route_publication.as_ref() {
            let _ = publication.wake()?;
        }
        // The retry runtime completes mailbox sends and controls; a route refresh only
        // wakes it, so an unreachable mailbox never holds up pairing or authority changes.
        self.app.signal_mailbox_work(self.identity().account_id());
        Ok(report)
    }

    async fn reconcile_routes_full(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        let identity = self.identity();
        let authority = self.app.current_manifest_authority(identity.account_id())?;
        if authority.manifest().manifest_id != self.authority_manifest_id {
            return Err(AccountNetworkRuntimeError::AuthorityChanged {
                started_manifest_id: self.authority_manifest_id,
                current_manifest_id: authority.manifest().manifest_id,
            });
        }
        self.retry_optional_subsystems().await;
        let mut routes = build_routes_after_race(
            &self.app,
            identity,
            self.server.signing_device(),
            &authority,
        )?;
        publish_known_peers(&self.app, &routes.known_endpoints);
        let route_reconcile = route_reconcile::RouteReconcileBook::seed(
            &self.app,
            identity.account_id(),
            &mut routes,
        );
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
        // Stale routes go first, so the new ones fit under the cap.
        for peer_account in &stale_delivery {
            self.delivery_retry
                .remove_route(identity.account_id(), *peer_account)
                .await?;
        }
        for route in routes.delivery {
            let peer_account = route.peer_account();
            match self.delivery_retry.upsert_route(route).await {
                Ok(true) => self
                    .app
                    .signal_delivery_retry(identity.account_id(), peer_account),
                Ok(false) => {}
                Err(error @ DeliveryRetryRuntimeError::RouteCapacityExceeded) => {
                    tracing::warn!(peer = ?peer_account, ?error, "account network: a delivery route did not fit");
                    routes.delivery_peers.remove(&peer_account);
                }
                Err(error) => return Err(error.into()),
            }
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
        self.route_reconcile = route_reconcile;
        self.route_report = routes.report;
        // AP-1: once the device binds (and on every full re-plan), every blocked or ignored peer
        // still holding a standing friendship gets its owed removal, so a missed one heals.
        if let Ok((view, _)) = self
            .app
            .friend_view(identity.account_id(), crate::SettleWait::Wait)
        {
            let owing = view
                .checkpoint()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .filter(|contact| {
                    contact.state == ContactState::BLOCKED || contact.state == ContactState::IGNORED
                })
                .map(|contact| contact.peer_account)
                .collect::<Vec<_>>();
            let heads = crate::relationship_authoring::relationship_heads_by_peer(
                view.checkpoint(),
                identity.account_id(),
            );
            let now = now_ms()?;
            match self
                .app
                .friend_private_decisions()
                .author_owed_friendships_in_view(
                    &self.server.signing_device(),
                    view.checkpoint(),
                    &heads,
                    &owing,
                    now,
                ) {
                Ok(0) => {}
                Ok(written) => tracing::info!(
                    written,
                    "account network: ended friendships a block or an ignore owed"
                ),
                Err(error) => tracing::warn!(
                    %error,
                    "account network: owed friendship removals wait for the next pass"
                ),
            }
        }
        self.delivery_peers = routes.delivery_peers;
        self.manifest_routes = routes.manifest_refresh;
        Ok(AccountNetworkReconcileReport {
            routes: self.route_report,
            mailbox_destinations_changed: false,
            delivery_routes_applied,
            delivery_routes_removed: stale_delivery.len() as u16,
            manifest_routes_applied,
            manifest_routes_removed: stale_manifest.len() as u16,
            account_sync_routes_applied,
            account_sync_routes_removed,
        })
    }

    pub fn dm_typing_sender(&self) -> crate::DmTypingSender {
        self.server.dm_typing_sender()
    }
    pub fn dm_poke_sender(&self) -> crate::DmPokeSender {
        self.server.dm_poke_sender()
    }
    pub async fn send_dm_poke(
        &self,
        peer: hub_core::ids::AccountId,
    ) -> Result<crate::DmPokeSendOutcome, crate::DmPokeError> {
        self.server.send_dm_poke(peer).await
    }
    pub async fn send_dm_typing(
        &self,
        peer: hub_core::ids::AccountId,
        active: bool,
    ) -> Result<crate::DmTypingSendOutcome, crate::DmTypingError> {
        self.server.send_dm_typing(peer, active).await
    }
    pub async fn shutdown(self) -> Result<(), AccountNetworkRuntimeError> {
        // Fence new typing actions before joining any other child runtime.
        self.server.cancel_dm_typing();
        let Self {
            app,
            sibling_wake,
            space_wake,
            space_waker,
            _message_clock: message_clock,
            route_reconcile,
            delivery_retry,
            mailbox_poll,
            restore_service,
            manifest_refresh,
            account_sync,
            route_publication,
            scoped_room_sessions,
            profile_publication,
            profile_photos,
            backup_buddies,
            dm_history,
            dm_history_share,
            cached_mirrors,
            attachment_retries,
            sound_clip_loader,
            relationship_publication,
            recovery_discovery,
            content,
            server,
            relay_fallback,
            relay_status,
            relays,
            ..
        } = self;
        // Aborting on Drop only schedules cancellation. Join endpoint-owning tasks before
        // closing the router so a restart cannot race their retained UDP sockets.
        sibling_wake.shutdown().await;
        space_wake.shutdown().await;
        space_waker.shutdown().await;
        message_clock.shutdown().await;
        drop(route_reconcile);
        drop(sound_clip_loader);
        let mut first_failed = ChildShutdowns::default();
        first_failed
            .stop(
                AccountNetworkChildRuntime::FriendResync,
                Some(app.stop_friend_resync()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::CachedMirrors,
                cached_mirrors.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AttachmentRetries,
                attachment_retries.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountRestoreService,
                restore_service.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::DmHistoryShare,
                Some(dm_history_share.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::DmHistory,
                Some(dm_history.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ProfilePhotos,
                Some(profile_photos.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::BackupBuddies,
                Some(backup_buddies.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ProfilePublication,
                Some(profile_publication.shutdown()),
            )
            .await;
        // Plan slice N1: the relay map stays as it is for the rest.
        first_failed
            .stop(
                AccountNetworkChildRuntime::RelayFallback,
                relay_fallback.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                recovery_discovery.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ScopedRoomSessions,
                Some(scoped_room_sessions.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountSync,
                Some(account_sync.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::RoutePublication,
                route_publication.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ManifestRefresh,
                Some(manifest_refresh.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::DeliveryRetry,
                Some(delivery_retry.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::RelationshipPublication,
                Some(relationship_publication.shutdown()),
            )
            .await;
        // R-NET-4: optional. A stop that outlived its bound waits on another owner's mailbox
        // turn; dropping it aborts its task, so it never keeps the network from restarting.
        if let Some(mailbox_poll) = mailbox_poll {
            stop_optional(
                AccountNetworkChildRuntime::MailboxPoll,
                mailbox_poll.shutdown().await,
            );
        }
        if let Some(content) = content {
            let child = content.shutdown(server).await;
            if first_failed.0.is_none() {
                first_failed.0 = child;
            }
        } else {
            first_failed
                .stop(
                    AccountNetworkChildRuntime::ProtocolServer,
                    Some(server.shutdown()),
                )
                .await;
        }
        if let Some(relay_status) = relay_status {
            relay_status.publish(&relays, RelayRouteStatus::Off);
        }
        if let Some(child) = first_failed.0 {
            return Err(AccountNetworkRuntimeError::Shutdown { child });
        }
        Ok(())
    }
}

/// The relay monitors of one runtime: the custom choice's fallback (plan
/// slice N1), the last resort (Wave R3), which adds n0's public relays
/// only while none of ours connects, and never in privacy mode, and the
/// bundled relays' liveness, which marks one dead while another is home.
struct RelayMonitors {
    fallback: Option<RelayFallbackTask>,
    last_resort: LastResortTask,
    liveness: Option<RelayLivenessTask>,
}

impl RelayMonitors {
    /// Stops every monitor; an error means one panicked.
    async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        let last_resort = self.last_resort.shutdown().await;
        let fallback = match self.fallback {
            Some(fallback) => fallback.shutdown().await,
            None => Ok(()),
        };
        let liveness = match self.liveness {
            Some(liveness) => liveness.shutdown().await,
            None => Ok(()),
        };
        last_resort.and(fallback).and(liveness)
    }
}

/// Plan slice N1: reports what the account endpoint's relays do, and runs the
/// fallback monitor of a custom choice on the runtime's endpoint, owned by the
/// runtime and stopped with it; a runtime a supervisor rebuilds runs a new one
/// on its new endpoint. Wave R3: the public transport also runs the last
/// resort, over the custom relays and the defaults; privacy mode never takes
/// n0's relays (`hub_net::last_resort_allowed`, R7-4), so its monitor does
/// nothing. The local-only transport has no relays.
fn start_relay_monitors(
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
    config: &AccountNetworkRuntimeConfig,
) -> Option<RelayMonitors> {
    let fallback = start_relay_fallback(endpoint, mode, config);
    if mode == EndpointMode::LocalOnly {
        return None;
    }
    let last_resort = spawn_last_resort(
        endpoint.clone(),
        mode,
        our_relays(config),
        last_resort_relay_map(),
        LastResortTimings::default(),
        config.relay_status.clone().unwrap_or_default(),
        config.start_on_last_resort,
    );
    // Privacy mode with the default relays runs this too: the bundled relays
    // are its own.
    let liveness = if matches!(config.relays, RelayChoice::Default) {
        let ours = default_relay_map().urls::<Vec<_>>();
        if ours.len() >= 2 {
            Some(spawn_relay_liveness(
                endpoint.clone(),
                ours,
                RelayLivenessTimings::default(),
            ))
        } else {
            None
        }
    } else {
        None
    };
    Some(RelayMonitors {
        fallback,
        last_resort,
        liveness,
    })
}

/// Our relays, which the last resort stands in for: the defaults and the custom ones.
fn our_relays(config: &AccountNetworkRuntimeConfig) -> Vec<iroh::RelayUrl> {
    let mut ours = default_relay_map().urls::<Vec<_>>();
    for url in config.relays.preferred_urls() {
        if !ours.contains(&url) {
            ours.push(url);
        }
    }
    ours
}

/// The custom choice's fallback monitor, and the status of every choice.
fn start_relay_fallback(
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
        (_, EndpointMode::Public | EndpointMode::RelayOnly) => spawn_relay_fallback(
            endpoint.clone(),
            config.relays.clone(),
            default_relay_map(),
            RelayFallbackTimings::default(),
            config.relay_status.clone().unwrap_or_default(),
        ),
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
pub(super) fn route_rebuild_race_is_forced(account_id: AccountId) -> bool {
    let state = FORCED_CANDIDATE_CHANGED_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.account_id == Some(account_id) && state.remaining != 0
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
    /// R-NET-4: optional; `None` when it did not start.
    lifecycle: Option<DmAttachmentMaintenanceRuntime>,
    serve: ContentServePolicyRuntime,
    /// ADR 0055 plan slice S23c2b: this account's own content blob store,
    /// held here (a cheap clone of the same handle every content
    /// sub-runtime above was already given at startup -- see
    /// `AccountContentRuntimeConfig::blobs`) so
    /// `AccountNetworkRuntime::attachment_fetcher` has one to fetch
    /// into without this struct's own callers needing to supply it. Nothing
    /// before this slice ever read `content` back out of `AccountNetworkRuntime`
    /// after startup, so no other field here was ever retained this way.
    blobs: FilesystemBlobStore,
}

impl AccountContentRuntimes {
    async fn shutdown(self, server: AccountProtocolServer) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = ChildShutdowns::default();
        first_failed
            .stop(
                AccountNetworkChildRuntime::DmAttachmentMaintenance,
                self.lifecycle.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ProtocolServer,
                Some(server.shutdown()),
            )
            .await;
        self.serve.shutdown().await;
        first_failed.0
    }
}

/// R-NET-4: starts DM attachment maintenance, an optional subsystem; what
/// stopped it otherwise.
async fn start_dm_attachment_maintenance(
    app: &Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    signals: tokio::sync::watch::Receiver<ContentResourceSignals>,
) -> Result<DmAttachmentMaintenanceRuntime, String> {
    let mut lifecycle = DmAttachmentMaintenanceRuntime::spawn(
        Arc::clone(app),
        device,
        signals,
        DmAttachmentMaintenanceRuntimeConfig::default(),
    )
    .map_err(|error| error.to_string())?;
    if let Err(error) = lifecycle.wait_startup().await {
        stop_optional(
            AccountNetworkChildRuntime::DmAttachmentMaintenance,
            lifecycle.shutdown().await,
        );
        return Err(error.to_string());
    }
    Ok(lifecycle)
}

/// Starts the coalescing receive owner with current account/device authority.
async fn start_mailbox_poll(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    config: MailboxPollRuntimeConfig,
) -> Result<MailboxPollRuntime, AccountNetworkRuntimeError> {
    let account = authority.manifest().id_body.account_id;
    let inbox = Arc::new(MailboxInbox::new(
        Arc::clone(app),
        account,
        Arc::clone(device),
    ));
    Ok(MailboxPollRuntime::spawn(inbox, endpoint.clone(), config)?)
}

/// R-PAIR-3: LAN recovery discovery, for a device holding the account's root
/// on a transport that reaches its LAN; `None` where it does not run.
fn start_recovery_discovery(
    app: &Arc<HubApp>,
    server: &AccountProtocolServer,
    mode: EndpointMode,
) -> Option<std::io::Result<AccountRecoveryDiscoveryRuntime>> {
    if !crate::account_recovery_discovery::runs_in(mode) {
        return None;
    }
    let context = server.recovery_context()?;
    Some(AccountRecoveryDiscoveryRuntime::spawn(
        Arc::clone(app),
        server.endpoint().clone(),
        context,
        crate::account_recovery_discovery::announce_window(app),
    ))
}

/// Warns of an optional subsystem that did not stop cleanly; nothing else
/// depends on it.
fn stop_optional<E: std::fmt::Debug>(child: AccountNetworkChildRuntime, stopped: Result<(), E>) {
    if let Err(error) = stopped {
        tracing::warn!(
            child = child.as_code(),
            ?error,
            "account network: an optional subsystem did not stop cleanly"
        );
    }
}

/// R-NET-1: names the account's other devices and its contacts' devices as
/// the account router's known peers.
fn publish_known_peers(app: &HubApp, endpoints: &BTreeSet<IrohEndpointId>) {
    let endpoints = endpoints
        .iter()
        .filter_map(|endpoint| iroh::EndpointId::from_bytes(endpoint.as_bytes()).ok());
    app.known_peer_endpoints()
        .replace(KnownPeerGroup::Account, endpoints);
}

struct AccountNetworkBackgrounds {
    authority_manifest_id: ManifestId,
    delivery_peers: BTreeSet<AccountId>,
    route_reconcile: route_reconcile::RouteReconcileBook,
    manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    route_report: AccountNetworkRouteReport,
    delivery_retry: DeliveryRetryRuntime,
    mailbox_poll: Option<MailboxPollRuntime>,
    restore_service: Option<AccountRestoreServiceRuntime>,
    manifest_refresh: ManifestRefreshRetryRuntime,
    account_sync: AccountSyncRuntime,
    route_publication: Option<RoutePublicationRuntime>,
    scoped_room_sessions: ScopedRoomSessionRuntime,
    profile_publication: ProfilePublicationRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

struct StartingBackgrounds {
    delivery_retry: Option<DeliveryRetryRuntime>,
    mailbox_poll: Option<MailboxPollRuntime>,
    restore_service: Option<AccountRestoreServiceRuntime>,
    manifest_refresh: Option<ManifestRefreshRetryRuntime>,
    account_sync: Option<AccountSyncRuntime>,
    route_publication: Option<RoutePublicationRuntime>,
    scoped_room_sessions: Option<ScopedRoomSessionRuntime>,
    profile_publication: Option<ProfilePublicationRuntime>,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
}

impl StartingBackgrounds {
    fn new(delivery_retry: DeliveryRetryRuntime) -> Self {
        Self {
            delivery_retry: Some(delivery_retry),
            mailbox_poll: None,
            restore_service: None,
            manifest_refresh: None,
            account_sync: None,
            route_publication: None,
            scoped_room_sessions: None,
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
        route_reconcile: route_reconcile::RouteReconcileBook,
    ) -> AccountNetworkBackgrounds {
        AccountNetworkBackgrounds {
            authority_manifest_id,
            delivery_peers,
            route_reconcile,
            manifest_routes,
            route_report,
            delivery_retry: self
                .delivery_retry
                .expect("staged delivery retry is present"),
            mailbox_poll: self.mailbox_poll,
            restore_service: self.restore_service,
            manifest_refresh: self
                .manifest_refresh
                .expect("staged manifest refresh is present"),
            account_sync: self.account_sync.expect("staged account sync is present"),
            route_publication: self.route_publication,
            scoped_room_sessions: self
                .scoped_room_sessions
                .expect("staged scoped room sessions is present"),
            profile_publication: self
                .profile_publication
                .expect("staged profile publication is present"),
            recovery_discovery: self.recovery_discovery,
        }
    }

    async fn shutdown(self) -> Option<AccountNetworkChildRuntime> {
        let mut first_failed = ChildShutdowns::default();
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountRestoreService,
                self.restore_service.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ProfilePublication,
                self.profile_publication.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::MailboxPoll,
                self.mailbox_poll.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountRecoveryDiscovery,
                self.recovery_discovery.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ScopedRoomSessions,
                self.scoped_room_sessions.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::AccountSync,
                self.account_sync.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::RoutePublication,
                self.route_publication.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::ManifestRefresh,
                self.manifest_refresh.map(|child| child.shutdown()),
            )
            .await;
        first_failed
            .stop(
                AccountNetworkChildRuntime::DeliveryRetry,
                self.delivery_retry.map(|child| child.shutdown()),
            )
            .await;
        first_failed.0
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

fn now_ms() -> Result<u64, AccountNetworkRuntimeError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| AccountNetworkRuntimeError::ClockOverflow)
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
    #[error("relationship publication recovery startup is fatal ({fatal_count} states): {error}")]
    RelationshipPublicationStartupFatal { fatal_count: usize, error: String },
    #[error(
        "account network startup failed and relationship recovery cleanup also failed: {startup}"
    )]
    StartupCleanup {
        startup: Box<AccountNetworkRuntimeError>,
        child: AccountNetworkChildRuntime,
    },
    /// R-PAIR-4: the account's manifest changed since the runtime took it;
    /// the supervisor carries the change into the running runtime.
    #[error(
        "account network authority changed from {started_manifest_id:?} to {current_manifest_id:?}"
    )]
    AuthorityChanged {
        started_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
    },
    /// The account's manifest changed in a way only a restart carries: this
    /// device left it, its keys or endpoint changed, or it names another
    /// mailbox inbox.
    #[error(
        "account network authority changed from {started_manifest_id:?} to {current_manifest_id:?}; runtime restart is required"
    )]
    AuthorityRestartRequired {
        started_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
    },
    #[error(transparent)]
    AccountRestore(#[from] crate::AccountRestoreError),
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
    MailboxPoll(#[from] MailboxPollRuntimeError),
    #[error(transparent)]
    ManifestRefresh(#[from] ManifestRefreshRetryRuntimeError),
    #[error(transparent)]
    AccountSync(#[from] AccountSyncRuntimeError),
    #[error(transparent)]
    RoutePublication(#[from] RoutePublicationRuntimeError),
    #[error(transparent)]
    RelationshipPublication(#[from] RelationshipPublicationRuntimeError),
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

    /// R-NET-4: an optional subsystem is retried after a backoff that
    /// doubles up to its cap, jittered within half of it, and only so many
    /// times; then it is only reported.
    #[test]
    fn optional_retries_back_off_within_bounds_and_end() {
        for failures in 1..=20_u32 {
            let ceiling = OPTIONAL_RETRY_BASE
                .saturating_mul(1 << (failures - 1).min(16))
                .min(OPTIONAL_RETRY_CAP);
            let delay = optional_retry_delay(failures);
            assert!(
                (ceiling / 2..=ceiling).contains(&delay),
                "{failures}: {delay:?}"
            );
        }
        let child = AccountNetworkChildRuntime::MailboxPoll;
        let mut degradations = Degradations::default();
        for _ in 0..MAX_OPTIONAL_RETRIES {
            degradations.note(child, "refused", true);
        }
        assert!(degradations.next_retry().is_some());
        assert!(degradations.report().all(|degraded| degraded.retrying));
        degradations.note(child, "refused", true);
        assert_eq!(degradations.next_retry(), None);
        assert!(degradations.report().all(|degraded| !degraded.retrying));
        degradations.clear(child);
        assert_eq!(degradations.report().count(), 0);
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
pub(crate) mod sibling_failover_tests;
