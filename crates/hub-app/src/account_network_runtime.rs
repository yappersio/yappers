use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    sync::Arc,
    time::Duration,
};

#[cfg(test)]
use std::sync::{Mutex as TestMutex, MutexGuard as TestMutexGuard};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::ActiveDeviceEntry,
    wire::ContactState,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    EndpointMode, FilesystemBlobStore, IrohEndpoint, IrohEndpointAddr, IrohScopedDialer,
    KnownPeerGroup, RelayChoice, RelayFallbackTask, RelayFallbackTimings, RelayRouteStatus,
    RelayStatusPublisher, ScopedDialer, ScopedLink, ScopedLinkError, ScopedLinkFuture,
    ScopedListener, default_relay_map, endpoint_addr_from_device_route, endpoint_addr_from_hints,
    spawn_relay_fallback,
};
use hub_store::{DeviceRouteSelector, LocalIdentity};
use tokio::{sync::mpsc, time::Instant};

use crate::account_attachment_fetcher::AccountAttachmentFetcher;
use crate::account_recovery_discovery::AccountRecoveryDiscoveryRuntime;
use crate::account_restore::service::AccountRestoreServiceRuntime;
use crate::account_scoped_sessions::AccountScopedSessions;
use crate::backoff::capped_doubling;
use crate::inbox_processing_runtime::InboxProcessingRuntime;
use crate::profile_publication::ProfilePublicationRuntime;
use crate::route_publication_runtime::RoutePublicationRuntime;
use crate::scoped_attachment_fetch::ScopedAttachmentFetchGuards;
use crate::scoped_room::{
    ScopedJoinPreviewCache, ScopedRoomSessionClient, ScopedRoomSessionRuntime,
};
use crate::{
    AccountProtocolServer, AccountProtocolServerError, AccountSyncRoute, AccountSyncRuntime,
    AccountSyncRuntimeConfig, AccountSyncRuntimeError, ContentResourceSignals,
    ContentServePolicyRuntime, CurrentManifestAuthority, DefaultMailboxRoute, DeliveryRetryRoute,
    DeliveryRetryRuntime, DeliveryRetryRuntimeConfig, DeliveryRetryRuntimeError,
    DmAttachmentMaintenanceRuntime, DmAttachmentMaintenanceRuntimeConfig, HubApp,
    InboxProcessingRuntimeConfig, InboxProcessingRuntimeError, InboxProcessingRuntimeSnapshot,
    IncomingAudioSessions, LocalMailboxRouteError, MailboxInbox, MailboxInboxError,
    MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
    ManifestRefreshRetryRoute, ManifestRefreshRetryRuntime, ManifestRefreshRetryRuntimeConfig,
    ManifestRefreshRetryRuntimeError, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot, RoutePublicationRuntimeError,
};

#[path = "account_network_runtime/route_reconcile.rs"]
mod route_reconcile;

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
    /// The relays the account endpoint uses (plan slice N1). A custom choice
    /// on a transport with relays runs the fallback monitor with the
    /// runtime; the local-only transport uses no relay whatever the choice.
    pub relays: RelayChoice,
    /// Where the runtime reports what its relays do: `Default`, or the
    /// fallback monitor's phases, while it runs, and `Off` once stopped or
    /// on the local-only transport.
    pub relay_status: Option<RelayStatusPublisher>,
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
    CachedMirrors,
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
            Self::AccountRestoreService => "account_restore_service",
            Self::AccountRecoveryDiscovery => "account_recovery_discovery",
            Self::ScopedRoomSessions => "scoped_room_sessions",
            Self::ProfilePublication => "profile_publication",
            Self::ProfilePhotos => "profile_photos",
            Self::BackupBuddies => "backup_buddies",
            Self::DmHistory => "dm_history",
            Self::CachedMirrors => "cached_mirrors",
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

/// R-NET-4: an optional subsystem of a running account network that did not
/// start, or stopped working. The network runs without it; a retried one
/// starts again once it can.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountNetworkDegradation {
    pub child: AccountNetworkChildRuntime,
    pub error: String,
    /// Whether the runtime tries it again, with bounded backoff.
    pub retrying: bool,
}

/// The optional subsystems a runtime runs without, and when each retried one
/// is due again.
#[derive(Debug, Default)]
struct Degradations(BTreeMap<AccountNetworkChildRuntime, Degraded>);

#[derive(Debug)]
struct Degraded {
    error: String,
    failures: u32,
    retry_at: Option<Instant>,
}

impl Degradations {
    /// Records that `child` failed with `error`, warning of it; a retried
    /// one is due again after a backoff that doubles with each failure, up
    /// to [`MAX_OPTIONAL_RETRIES`] times.
    fn note(&mut self, child: AccountNetworkChildRuntime, error: impl Display, retry: bool) {
        let failures = self
            .0
            .get(&child)
            .map_or(1, |degraded| degraded.failures.saturating_add(1));
        let retry = retry && failures <= MAX_OPTIONAL_RETRIES;
        let retry_at = retry.then(|| Instant::now() + optional_retry_delay(failures));
        tracing::warn!(
            child = child.as_code(),
            %error,
            failures,
            retry,
            "account network: running without an optional subsystem"
        );
        self.0.insert(
            child,
            Degraded {
                error: error.to_string(),
                failures,
                retry_at,
            },
        );
    }

    fn clear(&mut self, child: AccountNetworkChildRuntime) {
        if self.0.remove(&child).is_some() {
            tracing::info!(
                child = child.as_code(),
                "account network: an optional subsystem runs again"
            );
        }
    }

    /// Whether a retried `child` is due at `now`.
    fn due(&self, child: AccountNetworkChildRuntime, now: Instant) -> bool {
        self.0
            .get(&child)
            .and_then(|degraded| degraded.retry_at)
            .is_some_and(|retry_at| retry_at <= now)
    }

    fn next_retry(&self) -> Option<Instant> {
        self.0
            .values()
            .filter_map(|degraded| degraded.retry_at)
            .min()
    }

    fn report(&self) -> impl Iterator<Item = AccountNetworkDegradation> + '_ {
        self.0
            .iter()
            .map(|(child, degraded)| AccountNetworkDegradation {
                child: *child,
                error: degraded.error.clone(),
                retrying: degraded.retry_at.is_some(),
            })
    }
}

/// The wait before the `failures`th retry: doubling from
/// [`OPTIONAL_RETRY_BASE`] up to [`OPTIONAL_RETRY_CAP`], then somewhere from
/// half of it to all of it, so devices that failed together do not retry in
/// step.
pub(crate) fn optional_retry_delay(failures: u32) -> Duration {
    jittered_retry_delay(failures, OPTIONAL_RETRY_BASE, OPTIONAL_RETRY_CAP)
}

/// The wait before the `failures`th retry: doubling from `first` up to
/// `cap`, then somewhere from half of it to all of it.
pub(crate) fn jittered_retry_delay(failures: u32, first: Duration, cap: Duration) -> Duration {
    let base = capped_doubling(failures, first, 16, cap);
    let half_ms = u64::try_from(base.as_millis() / 2).unwrap_or(u64::MAX);
    let mut bytes = [0_u8; 8];
    let jitter_ms = if OsEntropy.fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes) % half_ms.saturating_add(1)
    } else {
        half_ms
    };
    Duration::from_millis(half_ms.saturating_add(jitter_ms))
}

pub struct AccountNetworkRuntime {
    app: Arc<HubApp>,
    mode: EndpointMode,
    authority_manifest_id: ManifestId,
    /// The mailbox inbox the runtime started with: a manifest naming another
    /// one is carried by a restart, never in place.
    mailbox_inbox_id: MailboxInboxId,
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
    cached_mirrors: Option<crate::scoped_room::CachedMirrorRuntime>,
    relationship_publication: RelationshipPublicationRuntime,
    inbox_processing: InboxProcessingRuntime,
    recovery_discovery: Option<AccountRecoveryDiscoveryRuntime>,
    content: Option<AccountContentRuntimes>,
    server: AccountProtocolServer,
    /// Plan slice N1: the fallback monitor of a custom relay choice.
    relay_fallback: Option<RelayFallbackTask>,
    /// #37: keeps the message clock's server offset; stops with the network.
    _message_clock: crate::message_clock::MessageClockTask,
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
        let mut degradations = Degradations::default();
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
        let backgrounds = match Self::start_backgrounds(
            Arc::clone(&app),
            &server,
            mailbox,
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
        let mut inbox_processing =
            match InboxProcessingRuntime::spawn(Arc::clone(&app), config.inbox_processing) {
                Ok(runtime) => runtime,
                Err(error) => {
                    return Err(Self::stop_after_background_startup_error(
                        backgrounds,
                        relationship_publication,
                        content,
                        server,
                        error.into(),
                    )
                    .await);
                }
            };
        // R-NET-4: inbox processing in its fatal state stops admitting the
        // mailbox's items, never the network; `Self::degraded_subsystems`
        // reports it for as long as it lasts.
        match inbox_processing.wait_startup().await {
            Ok(startup) if startup.fatal => tracing::warn!(
                failure = ?startup.last_failure,
                "account network: inbox processing starts in its fatal state; the network runs \
                 without it"
            ),
            Ok(_) => {}
            Err(error) => tracing::warn!(
                ?error,
                "account network: inbox processing did not start; the network runs without it"
            ),
        }
        // P-FORWARD-COMPAT D9: what an older build parked runs again once.
        crate::parked_replay::replay_parked_unknown(&app, &server.signing_device());
        let relay_fallback = start_relay_route(server.endpoint(), mode, &config);
        let message_clock = crate::message_clock::spawn(
            &app,
            server.endpoint().clone(),
            server.identity().account_id(),
            config.mailbox_poll.local_mailbox,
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
        let cached_mirrors = content.as_ref().and_then(|content| {
            crate::scoped_room::CachedMirrorRuntime::spawn(
                Arc::clone(&app),
                server.signing_device(),
                content.blobs.clone(),
            )
        });
        Ok(Self {
            app,
            mode,
            authority_manifest_id: backgrounds.authority_manifest_id,
            mailbox_inbox_id: backgrounds.mailbox_inbox_id,
            delivery_peers: backgrounds.delivery_peers,
            route_reconcile: backgrounds.route_reconcile,
            manifest_routes: backgrounds.manifest_routes,
            route_report: backgrounds.route_report,
            delivery_retry: backgrounds.delivery_retry,
            mailbox_poll: backgrounds.mailbox_poll,
            mailbox_poll_config: config.mailbox_poll,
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
            cached_mirrors,
            inbox_processing,
            recovery_discovery: backgrounds.recovery_discovery,
            relationship_publication,
            content,
            server,
            relay_fallback,
            _message_clock: message_clock,
            relay_status: config.relay_status,
            relays: config.relays,
            scoped_attachment_fetch_guards: Arc::default(),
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

    async fn stop_after_background_startup_error(
        backgrounds: AccountNetworkBackgrounds,
        relationship_publication: RelationshipPublicationRuntime,
        content: Option<AccountContentRuntimes>,
        server: AccountProtocolServer,
        startup: AccountNetworkRuntimeError,
    ) -> AccountNetworkRuntimeError {
        let background_child = backgrounds.shutdown().await;
        let error = Self::stop_server_after_startup_error(
            relationship_publication,
            content,
            server,
            startup,
        )
        .await;
        match (background_child, error) {
            (Some(child), AccountNetworkRuntimeError::StartupCleanup { startup, .. }) => {
                AccountNetworkRuntimeError::StartupCleanup { startup, child }
            }
            (Some(child), startup) => AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(startup),
                child,
            },
            (None, error) => error,
        }
    }

    async fn start_backgrounds(
        app: Arc<HubApp>,
        server: &AccountProtocolServer,
        mailbox: &DefaultMailboxRoute,
        mode: EndpointMode,
        config: &AccountNetworkRuntimeConfig,
        degradations: &mut Degradations,
        blobs: Option<FilesystemBlobStore>,
    ) -> Result<AccountNetworkBackgrounds, AccountNetworkRuntimeError> {
        let identity = server.identity();
        let device = server.signing_device();
        let authority = app.current_manifest_authority(identity.account_id())?;
        let mailbox_inbox_id = authority.manifest().id_body.mailbox_inbox_id;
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
        // P-ACCOUNT-LOG AL5, AL6: declare account-core rotation support, then checkpoint, rotate
        // and prune; a failure leaves the work for the next start or account sync.
        match now_ms() {
            Ok(now) => {
                if let Err(error) = crate::run_store_work(|| {
                    let checkpoints = app.account_checkpoints();
                    checkpoints.declare_support(&device, now)?;
                    checkpoints.maintain(&device, now)
                }) {
                    tracing::warn!(?error, "account checkpoint maintenance failed");
                }
            }
            Err(error) => tracing::warn!(?error, "account checkpoint maintenance has no clock"),
        }
        let delivery_peers = routes.delivery_peers.clone();
        let manifest_routes = routes.manifest_refresh.clone();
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
        // Test round #32: answer accepted friends' new requests (`crate::friend_resync`).
        app.start_friend_resync(Arc::clone(&device), identity.account_id());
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
            mailbox.clone(),
        ) {
            Ok(service) => service,
            Err(error) => return Err(backgrounds.fail(error.into()).await),
        };
        // First inbox belongs exclusively to the service child until Ready.
        if backgrounds.restore_service.is_none() {
            // R-NET-4: mailbox polling is optional and retried.
            let polled = start_mailbox_poll(
                &app,
                &endpoint,
                &device,
                authority,
                backgrounds
                    .delivery_retry
                    .as_ref()
                    .expect("staged delivery retry is present"),
                config.mailbox_poll,
            )
            .await;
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
        if backgrounds.restore_service.is_none() {
            let mut route_publication = match RoutePublicationRuntime::spawn(
                Arc::clone(&app),
                server.endpoint().clone(),
                identity,
                Arc::clone(&device),
                mailbox.clone(),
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
        }
        Ok(backgrounds.into_backgrounds(
            authority_manifest_id,
            mailbox_inbox_id,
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
            .as_ref()?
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

    #[must_use]
    pub fn inbox_processing_snapshot(&self) -> InboxProcessingRuntimeSnapshot {
        self.inbox_processing.snapshot()
    }

    /// R-NET-4: the optional subsystems this runtime runs without -- one
    /// that did not start or stopped, and inbox processing while it is in
    /// its fatal state -- for diagnostics.
    #[must_use]
    pub fn degraded_subsystems(&self) -> Vec<AccountNetworkDegradation> {
        let mut degraded = self.degradations.report().collect::<Vec<_>>();
        if let Err(failure) = self.inbox_processing.require_healthy() {
            degraded.push(AccountNetworkDegradation {
                child: AccountNetworkChildRuntime::InboxProcessing,
                error: failure.to_string(),
                retrying: false,
            });
        }
        degraded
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
    /// services take the new authority in place, the mailbox inbox signing
    /// with the manifest starts again, and route publication re-publishes
    /// the card and routes. The endpoint, router, every call, stream and
    /// Space session run on; the Space session runtime and account sync
    /// re-check the account's devices and end only a revoked sibling's
    /// sessions. [`AccountNetworkRuntimeError::AuthorityRestartRequired`]
    /// when only a restart can carry the change: this device left the
    /// manifest, its keys or endpoint changed, or the manifest names
    /// another mailbox inbox.
    pub(crate) async fn apply_authority_change(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        let identity = self.identity();
        let authority = self.app.current_manifest_authority(identity.account_id())?;
        let current_manifest_id = authority.manifest().manifest_id;
        if current_manifest_id != self.authority_manifest_id {
            let device = self.server.signing_device();
            if !authority_carries_runtime(
                authority.manifest(),
                &device,
                identity.iroh_endpoint_id(),
                self.mailbox_inbox_id,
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
            if let Some(mailbox_poll) = self.mailbox_poll.take() {
                stop_optional(
                    AccountNetworkChildRuntime::MailboxPoll,
                    mailbox_poll.shutdown().await,
                );
            }
            if self.restore_service.is_none() {
                let polled = start_mailbox_poll(
                    &self.app,
                    self.server.endpoint(),
                    &device,
                    authority,
                    &self.delivery_retry,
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
        let mailbox = service.mailbox().clone();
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
                mailbox,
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
                    &self.delivery_retry,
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
                        &self.delivery_retry,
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
        let Some(mailbox_poll) = self.mailbox_poll.as_ref() else {
            return false;
        };
        let destinations = match now_ms().and_then(|now| {
            self.app
                .mailbox_poll_destinations(account_id, now)
                .map_err(Into::into)
        }) {
            Ok(destinations) => destinations,
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "account network: the account's mailboxes are unreadable"
                );
                return false;
            }
        };
        match mailbox_poll.replace_destinations(destinations).await {
            Ok(changed) => changed,
            Err(error) => {
                if let Some(mailbox_poll) = self.mailbox_poll.take() {
                    stop_optional(
                        AccountNetworkChildRuntime::MailboxPoll,
                        mailbox_poll.shutdown().await,
                    );
                }
                self.degradations
                    .note(AccountNetworkChildRuntime::MailboxPoll, error, true);
                false
            }
        }
    }

    pub async fn reconcile_routes(
        &mut self,
    ) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
        route_reconcile::reconcile(self).await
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
        let mailbox_destinations_changed = self
            .replace_mailbox_destinations(identity.account_id())
            .await;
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
        self.delivery_peers = routes.delivery_peers;
        self.manifest_routes = routes.manifest_refresh;
        if let Some(publication) = self.route_publication.as_ref() {
            let _ = publication.wake()?;
        }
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

    pub fn dm_typing_sender(&self) -> crate::DmTypingSender {
        self.server.dm_typing_sender()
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
            cached_mirrors,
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
        drop(route_reconcile);
        let mut first_failed = None;
        if let Some(mirrors) = cached_mirrors {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::CachedMirrors,
                mirrors.shutdown().await.is_err(),
            );
        }
        if let Some(service) = restore_service {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRestoreService,
                service.shutdown().await.is_err(),
            );
        }
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::DmHistory,
            dm_history.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ProfilePhotos,
            profile_photos.shutdown().await.is_err(),
        );
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::BackupBuddies,
            backup_buddies.shutdown().await.is_err(),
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
        if let Some(mailbox_poll) = mailbox_poll {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::MailboxPoll,
                mailbox_poll.shutdown().await.is_err(),
            );
        }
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
        if let Some(route_publication) = route_publication {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoutePublication,
                route_publication.shutdown().await.is_err(),
            );
        }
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
        let mut first_failed = None;
        if let Some(lifecycle) = self.lifecycle {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::DmAttachmentMaintenance,
                lifecycle.shutdown().await.is_err(),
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

/// R-NET-4: starts polling the account's mailboxes with an inbox signing
/// with `authority`, each completed poll waking the delivery retries.
async fn start_mailbox_poll(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    delivery_retry: &DeliveryRetryRuntime,
    config: MailboxPollRuntimeConfig,
) -> Result<MailboxPollRuntime, AccountNetworkRuntimeError> {
    let account_id = authority.manifest().id_body.account_id;
    let inbox = Arc::new(MailboxInbox::new_with_authority(
        Arc::clone(app),
        Arc::clone(device),
        authority,
    )?);
    let destinations = app.mailbox_poll_destinations(account_id, now_ms()?)?;
    let mailbox_poll =
        MailboxPollRuntime::spawn_many(inbox, endpoint.clone(), destinations, config)?;
    let recovery_events = mailbox_poll.subscribe_completions();
    let recovery_snapshot = *mailbox_poll.subscribe().borrow();
    if let Err(error) = delivery_retry
        .attach_mailbox_recovery(account_id, recovery_events, recovery_snapshot)
        .await
    {
        stop_optional(
            AccountNetworkChildRuntime::MailboxPoll,
            mailbox_poll.shutdown().await,
        );
        return Err(error.into());
    }
    Ok(mailbox_poll)
}

/// R-PAIR-3: LAN recovery discovery, for a device holding the account's root
/// on a transport that reaches its LAN; `None` where it does not run.
fn start_recovery_discovery(
    app: &Arc<HubApp>,
    server: &AccountProtocolServer,
    mode: EndpointMode,
) -> Option<std::io::Result<AccountRecoveryDiscoveryRuntime>> {
    if mode == EndpointMode::LocalOnly {
        return None;
    }
    let context = server.recovery_context()?;
    Some(AccountRecoveryDiscoveryRuntime::spawn(
        Arc::clone(app),
        server.endpoint().clone(),
        context,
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

/// R-PAIR-4: whether `manifest` can be carried by a runtime running as
/// `device` at `endpoint` with `mailbox_inbox_id`: the device is one of its
/// active devices with the keys and endpoint it runs with, and the mailbox
/// inbox is the same.
fn authority_carries_runtime(
    manifest: &hub_core::manifest::DeviceManifest,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
    mailbox_inbox_id: MailboxInboxId,
) -> bool {
    manifest.id_body.mailbox_inbox_id == mailbox_inbox_id
        && carries_local_device(manifest.id_body.active_devices.as_slice(), device, endpoint)
}

fn carries_local_device(
    entries: &[ActiveDeviceEntry],
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> bool {
    entries.iter().any(|entry| {
        entry.device_id == device.device_id()
            && entry.device_generation == device.generation()
            && entry.signing_public_key == device.signing_key().public_key()
            && entry.encryption_public_key == device.encryption_key().public_key()
            && entry.iroh_endpoint_id == endpoint
    })
}

struct AccountNetworkBackgrounds {
    authority_manifest_id: ManifestId,
    mailbox_inbox_id: MailboxInboxId,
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
        mailbox_inbox_id: MailboxInboxId,
        delivery_peers: BTreeSet<AccountId>,
        manifest_routes: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
        route_report: AccountNetworkRouteReport,
        route_reconcile: route_reconcile::RouteReconcileBook,
    ) -> AccountNetworkBackgrounds {
        AccountNetworkBackgrounds {
            authority_manifest_id,
            mailbox_inbox_id,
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
        let mut first_failed = None;
        if let Some(service) = self.restore_service {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRestoreService,
                service.shutdown().await.is_err(),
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
            restore_service,
            manifest_refresh,
            account_sync,
            route_publication,
            scoped_room_sessions,
            profile_publication,
            recovery_discovery,
            ..
        } = self;
        let mut first_failed = None;
        if let Some(service) = restore_service {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::AccountRestoreService,
                service.shutdown().await.is_err(),
            );
        }
        observe_child_shutdown(
            &mut first_failed,
            AccountNetworkChildRuntime::ProfilePublication,
            profile_publication.shutdown().await.is_err(),
        );
        if let Some(mailbox_poll) = mailbox_poll {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::MailboxPoll,
                mailbox_poll.shutdown().await.is_err(),
            );
        }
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
        if let Some(route_publication) = route_publication {
            observe_child_shutdown(
                &mut first_failed,
                AccountNetworkChildRuntime::RoutePublication,
                route_publication.shutdown().await.is_err(),
            );
        }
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
    report: AccountNetworkRouteReport,
    delivery: Vec<DeliveryRetryRoute>,
    /// One route per other active device of the account, by the device.
    manifest_refresh: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    account_sync: Vec<AccountSyncRoute>,
    /// R-NET-1: the endpoints of the account's other active devices and of
    /// its accepted contacts' active devices.
    known_endpoints: BTreeSet<IrohEndpointId>,
    peer_endpoints: BTreeMap<AccountId, BTreeSet<IrohEndpointId>>,
    peer_reports: BTreeMap<AccountId, AccountNetworkRouteReport>,
    sibling_endpoints: BTreeSet<IrohEndpointId>,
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
    let removal_peers =
        crate::queued_friend_control::owned_removal_peers(app, &device, identity.account_id())
            .map_err(|error| {
                DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::OwnedControlSource(
                    Box::new(error),
                ))
            })?;
    build_routes_selected(
        app,
        identity,
        device,
        authority,
        &checkpoint,
        None,
        &removal_peers,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_routes_selected(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    authority: &crate::CurrentManifestAuthority,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    selected: Option<&BTreeSet<AccountId>>,
    removal_peers: &BTreeSet<AccountId>,
    include_siblings: bool,
) -> Result<AccountNetworkRoutes, AccountNetworkRuntimeError> {
    let manifest = authority.manifest();
    if checkpoint.snapshot.id_body.manifest.manifest_id != manifest.manifest_id {
        return Err(AccountNetworkRuntimeError::AuthorityChanged {
            started_manifest_id: manifest.manifest_id,
            current_manifest_id: checkpoint.snapshot.id_body.manifest.manifest_id,
        });
    }
    let mut delivery = Vec::new();
    let mut delivery_peers = BTreeSet::new();
    let mut known_endpoints = BTreeSet::new();
    let mut direct_only_peers = 0_u16;
    let mut unresolved_delivery_peers = 0_u16;
    let mut contact_refresh = Vec::new();
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    let selected_contact = |peer: &AccountId| {
        contacts
            .binary_search_by_key(peer, |contact| contact.peer_account)
            .ok()
            .map(|index| &contacts[index])
    };
    let ordinary_peers = match selected {
        Some(peers) => peers
            .iter()
            .filter(|peer| {
                selected_contact(peer).is_some_and(|contact| {
                    contact.state == ContactState::PENDING
                        || contact.state == ContactState::ACCEPTED
                })
            })
            .copied()
            .collect::<BTreeSet<_>>(),
        None => contacts
            .iter()
            .filter(|contact| {
                contact.state == ContactState::PENDING || contact.state == ContactState::ACCEPTED
            })
            .map(|contact| contact.peer_account)
            .collect(),
    };
    let accepted_peers = ordinary_peers
        .iter()
        .filter(|peer| {
            selected_contact(peer).is_some_and(|contact| contact.state == ContactState::ACCEPTED)
        })
        .copied()
        .collect::<BTreeSet<_>>();
    let mut peer_endpoints = BTreeMap::new();
    let mut peer_reports = BTreeMap::new();
    let mut sibling_endpoints = BTreeSet::new();
    // Ordinary peers come first: they never exceed the route caps, and removal-only peers past
    // them are left out (logged) rather than failing the start.
    let mut skipped_removal_peers = 0_usize;
    for peer_account in ordinary_peers
        .iter()
        .chain(removal_peers.difference(&ordinary_peers))
        .copied()
    {
        if !ordinary_peers.contains(&peer_account)
            && (delivery.len() >= crate::delivery_retry_runtime::MAX_DELIVERY_RETRY_ROUTES
                || contact_refresh.len() >= hub_core::limits::MAX_RELATIONSHIP_PEERS)
        {
            skipped_removal_peers += 1;
            continue;
        }
        let before = (
            delivery.len(),
            direct_only_peers,
            unresolved_delivery_peers,
            contact_refresh.len(),
        );
        let peer_result = (|| -> Result<(), AccountNetworkRuntimeError> {
            let removal_only = !ordinary_peers.contains(&peer_account);
            let snapshot = match app.store().hub_cards().current(peer_account) {
                Ok(snapshot) => snapshot,
                Err(error) if is_peer_card_authority_conflict(&error) => {
                    tracing::warn!(peer = ?peer_account, ?error, "account network: contact card authority conflicts");
                    unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            };
            let Some(snapshot) = snapshot else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                return Ok(());
            };
            if accepted_peers.contains(&peer_account) {
                peer_endpoints.insert(
                    peer_account,
                    snapshot
                        .manifest()
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .map(|entry| entry.iroh_endpoint_id)
                        .collect::<BTreeSet<_>>(),
                );
                known_endpoints.extend(
                    snapshot
                        .manifest()
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .map(|entry| entry.iroh_endpoint_id),
                );
            }
            let Some(card) = snapshot.cards().first() else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                return Ok(());
            };
            let Some(entry) = card_signer_entry(
                snapshot.manifest().id_body.active_devices.as_slice(),
                card.unsigned.signer_device_id,
                card.unsigned.signer_device_generation,
            ) else {
                unresolved_delivery_peers = unresolved_delivery_peers.saturating_add(1);
                return Ok(());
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
                        return Ok(());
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
                            tracing::warn!(
                                ?error,
                                "account network: contact refresh hints are invalid"
                            )
                        }
                    }
                    return Ok(());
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
            Ok(())
        })();
        if let Err(error) = peer_result {
            // One bad contact or card row never fails the build: the peer stays unresolved
            // until its next change or reconcile.
            tracing::warn!(peer = ?peer_account, ?error, "account network: a contact route could not be built");
            if delivery.len() > before.0 {
                delivery_peers.remove(&peer_account);
            }
            delivery.truncate(before.0);
            contact_refresh.truncate(before.3);
            peer_endpoints.remove(&peer_account);
            direct_only_peers = before.1;
            unresolved_delivery_peers = before.2.saturating_add(1);
        }
        peer_reports.insert(
            peer_account,
            AccountNetworkRouteReport {
                delivery_routes: (delivery.len() - before.0) as u16,
                direct_only_peers: direct_only_peers.saturating_sub(before.1),
                unresolved_delivery_peers: unresolved_delivery_peers.saturating_sub(before.2),
                manifest_refresh_routes: (contact_refresh.len() - before.3) as u16,
                ..AccountNetworkRouteReport::default()
            },
        );
    }

    if skipped_removal_peers > 0 {
        tracing::warn!(
            skipped = skipped_removal_peers,
            "account network: more peers than routes; removal-only peers past the cap wait"
        );
    }
    let mut manifest_refresh = BTreeMap::new();
    let mut account_sync = Vec::new();
    let unresolved_manifest_devices = 0_u16;
    let route_authority = authority
        .governance()
        .authority_snapshot()
        .map_err(crate::ManifestAuthorityError::from)?;
    let observed_now_ms = now_ms()?;
    if include_siblings {
        for entry in manifest.id_body.active_devices.as_slice() {
            if entry.device_id == identity.device_id()
                && entry.device_generation == identity.device_generation()
            {
                continue;
            }
            known_endpoints.insert(entry.iroh_endpoint_id);
            sibling_endpoints.insert(entry.iroh_endpoint_id);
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
                Err(error) => {
                    tracing::warn!(device = ?entry.device_id, ?error, "account network: a sibling route row could not be read");
                    None
                }
            };
            let destination = match device_destination(entry.iroh_endpoint_id, route.as_ref()) {
                Ok(destination) => destination,
                Err(error) => {
                    tracing::warn!(device = ?entry.device_id, ?error, "account network: a sibling has no usable route");
                    continue;
                }
            };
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
        report,
        delivery,
        manifest_refresh,
        account_sync,
        known_endpoints,
        peer_endpoints,
        peer_reports,
        sibling_endpoints,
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

    use super::{card_signer_entry, carries_local_device};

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

    /// R-PAIR-4: a sibling paired or revoked leaves the local device as the
    /// runtime runs it, so the change is carried in place; the local device
    /// revoked, re-keyed or on another endpoint requires a restart.
    #[test]
    fn only_a_change_of_the_local_device_requires_a_restart() {
        let local = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
        let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
        let local_entry = entry(&local, 100);
        let endpoint = local_entry.iroh_endpoint_id;

        let paired = [local_entry.clone(), entry(&sibling, 110)];
        assert!(carries_local_device(&paired, &local, endpoint));
        assert!(carries_local_device(
            std::slice::from_ref(&local_entry),
            &local,
            endpoint
        ));

        assert!(!carries_local_device(
            &[entry(&sibling, 110)],
            &local,
            endpoint
        ));
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(120)).unwrap();
        let mut rekeyed = entry(&replacement, 100);
        rekeyed.device_id = local.device_id();
        assert!(!carries_local_device(&[rekeyed], &local, endpoint));
        let moved = IrohEndpointId::from_bytes([101; 32]);
        assert!(!carries_local_device(&[local_entry], &local, moved));
    }
}

fn device_destination(
    endpoint_id: hub_core::ids::IrohEndpointId,
    route: Option<&hub_core::manifest::DeviceRouteEnvelope>,
) -> Result<IrohEndpointAddr, hub_net::EndpointHintError> {
    endpoint_addr_from_device_route(endpoint_id, route)
}

fn now_ms() -> Result<u64, AccountNetworkRuntimeError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => AccountNetworkRuntimeError::ClockUnavailable,
        ClockError::Overflow => AccountNetworkRuntimeError::ClockOverflow,
    })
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
