use std::sync::Arc;

use hub_core::ids::{IrohEndpointId, ManifestId};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    EndpointMode, IrohEndpointAddr,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
use hub_store::{HubCardStoreError, LocalIdentity};
use tokio::{sync::watch, task::JoinHandle, time::Instant};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    AccountContentRuntimeConfig, AccountNetworkDegradation, AccountNetworkReconcileReport,
    AccountNetworkRouteReport, AccountNetworkRuntime, AccountNetworkRuntimeConfig,
    AccountNetworkRuntimeError, AccountProtocolServerError, AccountShortCodeError,
    AccountSyncRuntimeSnapshot, DefaultMailboxRoute, HubApp, ImportHubCardError,
    IncomingAudioSessions, LocalDeviceRouteEnvelopeError, LocalHubCardError,
    RoutePublicationRuntimeError, ShortCodeUseError,
    account_network_runtime::{jittered_retry_delay, optional_retry_delay},
    spawn_short_code_republisher,
};

const MAX_AUTHORITY_RESTART_ATTEMPTS: usize = 4;
/// The pause before a runtime start tries again after a store race, times
/// the attempt (see `start_stable_runtime`).
const CONCURRENT_CHANGE_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);
/// [`AccountNetworkSupervisor::start_retry_delay`]: the first wait before a
/// failed network start is tried again, and the most it grows to.
const START_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(1);
const START_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(60);
/// The most a stopped runtime's recovery retry waits.
const RECOVER_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// Route refreshes that fail in a row before the supervisor stops asking for more by itself:
/// the network runs on, degraded (`last_refresh_failure`), until the next real route change.
const MAX_REFRESH_RETRIES: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkFailureClass {
    SupervisorStopped,
    CleanupAmbiguous,
    RestartCounterExhausted,
    AuthorityUnstable,
    MailboxRoute,
    RestartValidationStopFailed,
    AccountNotInitialized,
    ClockUnavailable,
    ClockOverflow,
    ChildShutdown,
    StartupCleanup,
    RelationshipPublicationStartupFatal,
    AuthorityChanged,
    AuthorityRestartRequired,
    Protocol,
    RebuildSyncedRelationshipDescriptorMismatch,
    RebuildSyncedRelationshipGovernanceMismatch,
    RebuildSyncedRelationshipPeerAuthorityMissing,
    RebuildPrepare,
    RebuildCandidateChanged,
    RebuildCandidateMismatch,
    RebuildStore,
    RebuildAuthority,
    ManifestAuthority,
    HubCard,
    DeviceRouteEnvelope,
    EndpointHints,
    DeliveryRetry,
    MailboxInbox,
    LocalMailboxRoute,
    MailboxPoll,
    ManifestRefresh,
    RoutePublication,
    AccountSync,
    InboxProcessing,
    RelationshipPublication,
    PairingRuntime,
    LocalAccountActivation,
}

impl AccountNetworkFailureClass {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::SupervisorStopped => "supervisor_stopped",
            Self::CleanupAmbiguous => "cleanup_ambiguous",
            Self::RestartCounterExhausted => "restart_counter_exhausted",
            Self::AuthorityUnstable => "authority_unstable",
            Self::MailboxRoute => "mailbox_route",
            Self::RestartValidationStopFailed => "restart_validation_stop_failed",
            Self::AccountNotInitialized => "account_not_initialized",
            Self::ClockUnavailable => "clock_unavailable",
            Self::ClockOverflow => "clock_overflow",
            Self::ChildShutdown => "child_shutdown",
            Self::StartupCleanup => "startup_cleanup",
            Self::RelationshipPublicationStartupFatal => "relationship_publication_startup_fatal",
            Self::AuthorityChanged => "authority_changed",
            Self::AuthorityRestartRequired => "authority_restart_required",
            Self::Protocol => "protocol",
            Self::RebuildSyncedRelationshipDescriptorMismatch => {
                "rebuild_synced_relationship_descriptor_mismatch"
            }
            Self::RebuildSyncedRelationshipGovernanceMismatch => {
                "rebuild_synced_relationship_governance_mismatch"
            }
            Self::RebuildSyncedRelationshipPeerAuthorityMissing => {
                "rebuild_synced_relationship_peer_authority_missing"
            }
            Self::RebuildPrepare => "rebuild_prepare",
            Self::RebuildCandidateChanged => "rebuild_candidate_changed",
            Self::RebuildCandidateMismatch => "rebuild_candidate_mismatch",
            Self::RebuildStore => "rebuild_store",
            Self::RebuildAuthority => "rebuild_authority",
            Self::ManifestAuthority => "manifest_authority",
            Self::HubCard => "hub_card",
            Self::DeviceRouteEnvelope => "device_route",
            Self::EndpointHints => "endpoint_hints",
            Self::DeliveryRetry => "delivery_retry",
            Self::MailboxInbox => "mailbox_inbox",
            Self::LocalMailboxRoute => "local_mailbox_route",
            Self::MailboxPoll => "mailbox_poll",
            Self::ManifestRefresh => "manifest_refresh",
            Self::RoutePublication => "route_publication",
            Self::AccountSync => "account_sync",
            Self::InboxProcessing => "inbox_processing",
            Self::RelationshipPublication => "relationship_publication",
            Self::PairingRuntime => "pairing_runtime",
            Self::LocalAccountActivation => "local_account_activation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupDisposition {
    ProvenClean,
    Ambiguous,
}

impl CleanupDisposition {
    #[must_use]
    pub const fn combine(self, other: Self) -> Self {
        if matches!(self, Self::Ambiguous) || matches!(other, Self::Ambiguous) {
            Self::Ambiguous
        } else {
            Self::ProvenClean
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkRefresh {
    Reconciled(AccountNetworkReconcileReport),
    /// R-PAIR-4: the account's manifest changed -- a sibling paired, revoked
    /// or recovered -- and the running runtime carried it in place: no
    /// session, call or stream dropped.
    AuthorityApplied {
        previous_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
        report: AccountNetworkReconcileReport,
    },
    /// The refresh did not complete; the running runtime runs on and the
    /// supervisor asks for another refresh after a backoff.
    Deferred {
        failure: AccountNetworkFailureClass,
    },
    /// Only a restart could carry the account's changed manifest: this
    /// device's own place in it changed.
    Restarted {
        previous_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
        restart_count: u64,
        routes: AccountNetworkRouteReport,
    },
}

/// How a supervisor started with a chosen mailbox
/// ([`AccountNetworkSupervisor::start_adopting_mailbox`]) settled the mailbox
/// the account's HubCard names at its latest runtime start (plan slice M07i,
/// owner decision 58). The start never fails over the choice: a card that
/// cannot take the chosen mailbox keeps the one it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountMailboxAdoption {
    /// The card names the chosen mailbox.
    Adopted,
    /// The card keeps its mailbox: its rotation from another one is still
    /// in the grace that one is polled in, until `grace_ends_at_ms`, and a
    /// card rotates to a third mailbox only after it. Switching back to the
    /// mailbox in grace is always taken.
    RotationInGrace { grace_ends_at_ms: u64 },
    /// The card keeps its mailbox: preparing it with the chosen one failed.
    Refused,
}

pub struct AccountNetworkSupervisor {
    app: Arc<HubApp>,
    mode: EndpointMode,
    mailbox_fallback: DefaultMailboxRoute,
    /// The mailbox the card adopts, for a supervisor started with one.
    mailbox_choice: Option<DefaultMailboxRoute>,
    mailbox_adoption: Option<AccountMailboxAdoption>,
    config: AccountNetworkRuntimeConfig,
    content: Option<AccountContentRuntimeConfig>,
    runtime: Option<AccountNetworkRuntime>,
    restart_count: u64,
    last_refresh_failure: Option<&'static str>,
    /// R-PAIR-4: route refreshes that failed in a row, which the next
    /// refresh request backs off by.
    refresh_failures: u32,
    /// R-PAIR-4, R-NET-4: the pending request for another refresh, if one is
    /// due ([`Self::schedule_refresh_retry`]).
    refresh_retry: Option<RefreshRetry>,
    /// Plan slice FF1: the short-code registry and its republisher, once
    /// this account shares a code.
    short_codes: Option<ShortCodeRuntime>,
    pending_cleanup: Option<crate::account_pending_cleanup_runtime::AccountPendingCleanupRuntime>,
}

/// A request for another refresh at `due`, given up when dropped.
struct RefreshRetry {
    due: Instant,
    _stop: DropGuard,
}

/// The registry short codes go through and the task republishing them
/// (`crate::short_codes`), until the supervisor shuts down or is dropped.
struct ShortCodeRuntime {
    registry: Arc<dyn ShortCodeRegistry>,
    /// The running runtime's signing device, which the republisher makes the
    /// friend invite with; a new one wakes it (test round 1, T33).
    device: watch::Sender<Arc<DeviceKeyBundle>>,
    /// Stops the republisher when dropped.
    stop: DropGuard,
    republisher: JoinHandle<()>,
}

impl AccountNetworkSupervisor {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(
            app,
            mode,
            mailbox,
            None,
            AccountNetworkRuntimeConfig::default(),
            None,
        )
        .await
    }

    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(app, mode, mailbox, None, config, None).await
    }

    pub async fn start_with_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
        content: AccountContentRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(app, mode, mailbox, None, config, Some(content)).await
    }

    /// Starts the account network with `chosen` as the mailbox its HubCard
    /// names (plan slice M07i, owner decision 58): adopted at every runtime
    /// start the card can take it, else the card keeps the mailbox it names,
    /// or `fallback` -- the host's own embedded mailbox -- while it names
    /// none. [`Self::mailbox_adoption`] says which. Without `content` (its
    /// storage did not open, SW-22) the network runs without serving or
    /// fetching content, as [`Self::start`] does.
    pub async fn start_adopting_mailbox(
        app: Arc<HubApp>,
        mode: EndpointMode,
        chosen: DefaultMailboxRoute,
        fallback: DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(app, mode, fallback, Some(chosen), config, content).await
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        mailbox_choice: Option<DefaultMailboxRoute>,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        let mut supervisor = Self {
            app,
            mode,
            mailbox_fallback: mailbox,
            mailbox_choice,
            mailbox_adoption: None,
            config,
            content,
            runtime: None,
            restart_count: 0,
            last_refresh_failure: None,
            refresh_failures: 0,
            refresh_retry: None,
            short_codes: None,
            pending_cleanup: None,
        };
        let runtime = supervisor.start_stable_runtime().await?;
        supervisor.runtime = Some(runtime);
        supervisor.start_pending_cleanup();
        supervisor.schedule_refresh_retry();
        // Plan slice FF1: codes kept from an earlier run are republished,
        // and on a public network the short friend code is readied before
        // anyone asks for it (the republisher's first pass). R-NET-4:
        // optional; the network runs without them.
        let readies_friend_code = supervisor.mode != EndpointMode::LocalOnly;
        if (readies_friend_code || supervisor.app.short_codes().has_codes().unwrap_or(false))
            && let Err(error) = supervisor.short_code_registry()
        {
            tracing::warn!(?error, "account network: short codes are not republished");
        }
        Ok(supervisor)
    }

    fn start_pending_cleanup(&mut self) {
        if self.pending_cleanup.is_none() {
            if let Some(runtime) = self.runtime.as_ref() {
                self.pending_cleanup = Some(
                    crate::account_pending_cleanup_runtime::AccountPendingCleanupRuntime::spawn(
                        &self.app,
                        runtime.identity().account_id(),
                    ),
                );
            }
        }
    }
    async fn stop_pending_cleanup(&mut self) {
        if let Some(worker) = self.pending_cleanup.take() {
            worker.shutdown().await;
        }
    }

    /// Plan slice FF1: the registry short codes go through -- the one the app
    /// chose ([`crate::ShortCodes::use_registry`]), else the operator's pkarr
    /// relay, reached with the running endpoint's TLS and DNS -- starting its
    /// republisher the first time.
    pub(crate) fn short_code_registry(
        &mut self,
    ) -> Result<Arc<dyn ShortCodeRegistry>, AccountShortCodeError> {
        if let Some(short_codes) = &self.short_codes {
            return Ok(Arc::clone(&short_codes.registry));
        }
        let runtime = self.active_runtime()?;
        let registry: Arc<dyn ShortCodeRegistry> = match self.app.short_codes().chosen_registry() {
            Some(registry) => registry,
            None => Arc::new(
                PkarrShortCodeRegistry::new(runtime.endpoint())
                    .map_err(|_| AccountShortCodeError::Code(ShortCodeUseError::Unreachable))?,
            ),
        };
        let (device, device_rx) = watch::channel(runtime.signing_device());
        let cancel = CancellationToken::new();
        let republisher = spawn_short_code_republisher(
            Arc::clone(&self.app),
            Arc::clone(&registry),
            device_rx,
            cancel.clone(),
        );
        self.short_codes = Some(ShortCodeRuntime {
            registry: Arc::clone(&registry),
            device,
            stop: cancel.drop_guard(),
            republisher,
        });
        Ok(registry)
    }

    #[must_use]
    pub fn identity(&self) -> Option<LocalIdentity> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::identity)
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> Option<IrohEndpointAddr> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::endpoint_addr)
    }

    /// Proves the owned endpoint and router are usable for the configured
    /// transport mode. This exposes no dial authority or raw endpoint handle.
    pub async fn wait_transport_ready(
        &self,
        timeout: std::time::Duration,
    ) -> Result<(), AccountNetworkTransportReadinessError> {
        let runtime = self
            .active_runtime()
            .map_err(|_| AccountNetworkTransportReadinessError::Closed)?;
        let endpoint = runtime.endpoint();
        if !runtime.transport_is_active() {
            return Err(AccountNetworkTransportReadinessError::Closed);
        }
        // A relay-only endpoint clears its IP transports, so it binds no socket by design.
        if self.mode != EndpointMode::RelayOnly && endpoint.bound_sockets().is_empty() {
            return Err(AccountNetworkTransportReadinessError::Unbound);
        }
        if self.mode != EndpointMode::LocalOnly {
            wait_for_endpoint_online(endpoint, timeout).await?;
        }
        if !runtime.transport_is_active() {
            return Err(AccountNetworkTransportReadinessError::Closed);
        }
        Ok(())
    }

    #[must_use]
    pub fn route_report(&self) -> Option<AccountNetworkRouteReport> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::route_report)
    }

    #[must_use]
    pub fn account_sync_snapshot(&self) -> Option<AccountSyncRuntimeSnapshot> {
        self.active_runtime()
            .ok()
            .and_then(AccountNetworkRuntime::account_sync_snapshot)
    }

    #[must_use]
    pub fn dm_typing_sender(&self) -> Option<crate::DmTypingSender> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::dm_typing_sender)
    }
    pub fn dm_history_snapshot(&self) -> Option<crate::dm_history::DmHistoryRuntimeSnapshot> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::dm_history_snapshot)
    }

    pub fn subscribe_dm_history(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<crate::dm_history::DmHistoryRuntimeSnapshot>> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::subscribe_dm_history)
    }

    #[must_use]
    pub fn delivery_retry_snapshot(&self) -> Option<crate::DeliveryRetryRuntimeSnapshot> {
        self.active_runtime()
            .ok()
            .and_then(AccountNetworkRuntime::delivery_retry_snapshot)
    }

    #[must_use]
    pub fn inbox_processing_snapshot(&self) -> Option<crate::InboxProcessingRuntimeSnapshot> {
        self.runtime
            .as_ref()
            .map(AccountNetworkRuntime::inbox_processing_snapshot)
    }

    /// R-NET-4: the optional subsystems the running network runs without,
    /// for diagnostics; empty while none is missing or nothing runs.
    #[must_use]
    pub fn degraded_subsystems(&self) -> Vec<AccountNetworkDegradation> {
        self.runtime
            .as_ref()
            .map(AccountNetworkRuntime::degraded_subsystems)
            .unwrap_or_default()
    }

    /// When the supervisor next asks for a refresh by itself: after a failed
    /// route refresh, or for a retried optional subsystem.
    #[must_use]
    pub fn refresh_retry_due(&self) -> Option<Instant> {
        self.refresh_retry.as_ref().map(|retry| retry.due)
    }

    #[must_use]
    pub const fn restart_count(&self) -> u64 {
        self.restart_count
    }

    #[must_use]
    pub const fn last_refresh_failure(&self) -> Option<&'static str> {
        self.last_refresh_failure
    }

    #[must_use]
    pub fn authority_manifest_id(&self) -> Option<ManifestId> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::authority_manifest_id)
    }

    /// How the latest runtime start settled the account's HubCard mailbox,
    /// for a supervisor started with a chosen one
    /// ([`Self::start_adopting_mailbox`]); `None` for any other.
    #[must_use]
    pub const fn mailbox_adoption(&self) -> Option<AccountMailboxAdoption> {
        self.mailbox_adoption
    }

    /// Whether the account's HubCard can take `chosen` at `now_ms` (plan
    /// slice M07i): [`AccountMailboxAdoption::Adopted`] unless the card names
    /// another mailbox while its rotation from a third one is still in its
    /// grace. Never [`AccountMailboxAdoption::Refused`], which only a runtime
    /// start observes. Reads the store alone, so a host asks it before it
    /// restarts its network for a changed mailbox.
    pub fn check_mailbox_adoption(
        app: &HubApp,
        chosen: &DefaultMailboxRoute,
        now_ms: u64,
    ) -> Result<AccountMailboxAdoption, AccountNetworkSupervisorError> {
        let Some(identity) = app
            .store()
            .local_identity()
            .map_err(|error| AccountNetworkSupervisorError::MailboxRoute(error.into()))?
        else {
            return Ok(AccountMailboxAdoption::Adopted);
        };
        let routes = match app
            .store()
            .hub_cards()
            .mailbox_poll_routes(identity.account_id(), now_ms)
        {
            Ok(Some(routes)) => routes,
            Ok(None) | Err(HubCardStoreError::AuthorityMismatch) => {
                return Ok(AccountMailboxAdoption::Adopted);
            }
            Err(error) => return Err(AccountNetworkSupervisorError::MailboxRoute(error.into())),
        };
        let chosen = mailbox_endpoint_id(chosen);
        if routes.current().unsigned.mailbox_service_endpoint_id == chosen {
            return Ok(AccountMailboxAdoption::Adopted);
        }
        Ok(match routes.grace() {
            Some(grace) if grace.card().unsigned.mailbox_service_endpoint_id != chosen => {
                AccountMailboxAdoption::RotationInGrace {
                    grace_ends_at_ms: grace.expires_at_ms(),
                }
            }
            _ => AccountMailboxAdoption::Adopted,
        })
    }

    pub(crate) fn shared_app(&self) -> Arc<HubApp> {
        Arc::clone(&self.app)
    }

    pub(crate) fn mailbox_route(
        &self,
    ) -> Result<DefaultMailboxRoute, AccountNetworkSupervisorError> {
        self.app
            .preferred_local_mailbox_route(&self.mailbox_fallback)
            .map_err(AccountNetworkSupervisorError::MailboxRoute)
    }

    /// The mailbox the next runtime prepares the account's HubCard with:
    /// the chosen one when the card can take it (plan slice M07i), else the
    /// one the card names ([`Self::mailbox_route`]), with how the choice
    /// settled; the latter alone for a supervisor started without a choice.
    fn runtime_mailbox(
        &self,
    ) -> Result<(DefaultMailboxRoute, Option<AccountMailboxAdoption>), AccountNetworkSupervisorError>
    {
        let Some(chosen) = self.mailbox_choice.as_ref() else {
            return Ok((self.mailbox_route()?, None));
        };
        let adoption = Self::check_mailbox_adoption(&self.app, chosen, supervisor_now_ms()?)?;
        let mailbox = match adoption {
            AccountMailboxAdoption::Adopted => chosen.clone(),
            AccountMailboxAdoption::RotationInGrace { grace_ends_at_ms } => {
                tracing::info!(
                    grace_ends_at_ms,
                    "account network: the HubCard keeps its mailbox until its rotation grace ends"
                );
                self.mailbox_route()?
            }
            AccountMailboxAdoption::Refused => self.mailbox_route()?,
        };
        Ok((mailbox, Some(adoption)))
    }

    pub(crate) fn active_runtime(
        &self,
    ) -> Result<&AccountNetworkRuntime, AccountNetworkSupervisorError> {
        self.runtime
            .as_ref()
            .ok_or(AccountNetworkSupervisorError::Stopped)
    }

    pub fn take_incoming_audio_sessions(
        &self,
    ) -> Result<Option<IncomingAudioSessions>, AccountNetworkSupervisorError> {
        self.active_runtime()?
            .take_incoming_audio_sessions()
            .map_err(|error| AccountNetworkSupervisorError::IncomingAudio(Box::new(error)))
    }

    /// Refreshes the running network after a mutation: reconciles its
    /// routes, or carries a changed manifest in place (R-PAIR-4) -- a restart
    /// only when this device's own place in it changed. A refresh that fails
    /// keeps the running runtime and is asked for again after a backoff
    /// ([`AccountNetworkRefresh::Deferred`]).
    pub async fn refresh_after_mutation(
        &mut self,
    ) -> Result<AccountNetworkRefresh, AccountNetworkSupervisorError> {
        let runtime = self
            .runtime
            .as_mut()
            .ok_or(AccountNetworkSupervisorError::Stopped)?;
        let refreshed = match runtime.reconcile_routes().await {
            Err(AccountNetworkRuntimeError::AuthorityChanged {
                started_manifest_id,
                ..
            }) => runtime.apply_authority_change().await.map(|report| {
                // A view that only lagged its authority applies nothing.
                let current_manifest_id = runtime.authority_manifest_id();
                if current_manifest_id == started_manifest_id {
                    AccountNetworkRefresh::Reconciled(report)
                } else {
                    AccountNetworkRefresh::AuthorityApplied {
                        previous_manifest_id: started_manifest_id,
                        current_manifest_id,
                        report,
                    }
                }
            }),
            reconciled => reconciled.map(AccountNetworkRefresh::Reconciled),
        };
        match refreshed {
            Ok(refresh) => {
                self.last_refresh_failure = None;
                self.refresh_failures = 0;
                self.schedule_refresh_retry();
                Ok(refresh)
            }
            Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id,
                current_manifest_id,
            }) => {
                self.restart_for_authority_change(started_manifest_id, current_manifest_id)
                    .await
            }
            Err(error) => {
                let failure = classify_runtime_failure(&error);
                self.last_refresh_failure = Some(failure.as_code());
                self.refresh_failures = self.refresh_failures.saturating_add(1);
                tracing::warn!(
                    reason = failure.as_code(),
                    failures = self.refresh_failures,
                    ?error,
                    "account network: refreshing the routes failed; the network runs on and \
                     tries again"
                );
                self.schedule_refresh_retry();
                Ok(AccountNetworkRefresh::Deferred { failure })
            }
        }
    }

    /// R-PAIR-4, R-NET-4: asks for another refresh once one is due -- after a
    /// failed route refresh, with a backoff that grows with each failure in
    /// a row, or when a retried optional subsystem of the runtime is due --
    /// by telling that the account's routes changed, which the host answers
    /// with a refresh. Replaces any earlier request; none while nothing is
    /// due.
    fn schedule_refresh_retry(&mut self) {
        self.refresh_retry = None;
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let Some(due) = next_refresh_due(
            self.refresh_failures,
            Instant::now(),
            runtime.next_optional_retry(),
        ) else {
            return;
        };
        let account_id = runtime.identity().account_id();
        let app = Arc::clone(&self.app);
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = stopped.cancelled() => {}
                () = tokio::time::sleep_until(due) => {
                    let _ = app.publish_state_invalidation(
                        account_id,
                        [crate::StateInvalidationScope::NetworkRoutes],
                    );
                }
            }
        });
        self.refresh_retry = Some(RefreshRetry {
            due,
            _stop: cancel.drop_guard(),
        });
    }

    pub async fn recover(
        &mut self,
    ) -> Result<AccountNetworkRouteReport, AccountNetworkSupervisorError> {
        if let Some(runtime) = self.runtime.as_ref() {
            return Ok(runtime.route_report());
        }
        tracing::info!(
            reason = self.last_refresh_failure.unwrap_or("stopped"),
            "account network: starting the stopped runtime again"
        );
        let runtime = match self.start_stable_runtime().await {
            Ok(runtime) => runtime,
            Err(error) => {
                self.schedule_recover_retry(&error);
                return Err(error);
            }
        };
        let routes = runtime.route_report();
        self.runtime = Some(runtime);
        self.start_pending_cleanup();
        self.last_refresh_failure = None;
        self.refresh_failures = 0;
        self.schedule_refresh_retry();
        Ok(routes)
    }

    /// Swarm spam run 3: a runtime that stopped and could not start again
    /// (a failed restart or recovery) is asked for again after a backoff
    /// growing with each failure in a row -- by telling that the account's
    /// routes changed, which the host answers with a refresh, and so
    /// [`Self::recover`] -- so a device never stays offline until the app
    /// restarts. Nothing is asked after a permanent failure
    /// ([`AccountNetworkSupervisorError::is_transient`]).
    fn schedule_recover_retry(&mut self, error: &AccountNetworkSupervisorError) {
        self.refresh_retry = None;
        self.last_refresh_failure = Some(error.failure_class().as_code());
        self.refresh_failures = self.refresh_failures.saturating_add(1);
        if self.runtime.is_some() || !error.is_transient() {
            return;
        }
        let Ok(Some(identity)) = self.app.store().local_identity() else {
            return;
        };
        // The one deliberate exception to "retries end": a stopped network is retried with a
        // backoff growing to 5 minutes and no cap, so the device comes back online by itself.
        let due = Instant::now()
            + jittered_retry_delay(self.refresh_failures, START_RETRY_FIRST, RECOVER_RETRY_CAP);
        tracing::warn!(
            reason = error.failure_class().as_code(),
            failures = self.refresh_failures,
            ?error,
            "account network: the stopped runtime did not start; it is tried again"
        );
        let account_id = identity.account_id();
        let app = Arc::clone(&self.app);
        let cancel = CancellationToken::new();
        let stopped = cancel.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = stopped.cancelled() => {}
                () = tokio::time::sleep_until(due) => {
                    let _ = app.publish_state_invalidation(
                        account_id,
                        [crate::StateInvalidationScope::NetworkRoutes],
                    );
                }
            }
        });
        self.refresh_retry = Some(RefreshRetry {
            due,
            _stop: cancel.drop_guard(),
        });
    }

    /// The wait before a host starts the network again after the
    /// `failures`th transient start failure in a row: from a second,
    /// doubling, up to a minute, then jittered down to half of it so devices
    /// that failed together do not retry in step.
    #[must_use]
    pub fn start_retry_delay(failures: u32) -> std::time::Duration {
        jittered_retry_delay(failures, START_RETRY_FIRST, START_RETRY_CAP)
    }

    /// Restarts the runtime for a manifest change only a restart carries:
    /// this device's own place in it changed (R-PAIR-4).
    async fn restart_for_authority_change(
        &mut self,
        previous_manifest_id: ManifestId,
        detected_manifest_id: ManifestId,
    ) -> Result<AccountNetworkRefresh, AccountNetworkSupervisorError> {
        tracing::info!(
            reason = AccountNetworkFailureClass::AuthorityRestartRequired.as_code(),
            ?previous_manifest_id,
            ?detected_manifest_id,
            restart_count = self.restart_count,
            "account network: restarting the runtime; this device's place in the account's \
             manifest changed"
        );
        let next_restart_count = self
            .restart_count
            .checked_add(1)
            .ok_or(AccountNetworkSupervisorError::RestartCounterExhausted)?;
        self.refresh_retry = None;
        self.stop_pending_cleanup().await;
        let runtime = self
            .runtime
            .take()
            .ok_or(AccountNetworkSupervisorError::Stopped)?;
        if let Err(error) = runtime.shutdown().await {
            // Fail-closed: a cleanup that may not have finished is not started over.
            tracing::warn!(
                ?error,
                "account network: the runtime did not stop for its restart"
            );
            return Err(AccountNetworkSupervisorError::Shutdown(Box::new(error)));
        }
        let runtime = match self.start_stable_runtime().await {
            Ok(runtime) => runtime,
            Err(error) => {
                self.schedule_recover_retry(&error);
                return Err(error);
            }
        };
        let routes = runtime.route_report();
        let captured_manifest_id = runtime.authority_manifest_id();
        self.runtime = Some(runtime);
        self.start_pending_cleanup();
        self.restart_count = next_restart_count;
        self.last_refresh_failure = None;
        self.refresh_failures = 0;
        self.schedule_refresh_retry();
        Ok(AccountNetworkRefresh::Restarted {
            previous_manifest_id,
            current_manifest_id: captured_manifest_id,
            restart_count: self.restart_count,
            routes,
        })
    }

    async fn start_stable_runtime(
        &mut self,
    ) -> Result<AccountNetworkRuntime, AccountNetworkSupervisorError> {
        let mut concurrent_change = None;
        for attempt in 0..MAX_AUTHORITY_RESTART_ATTEMPTS {
            if concurrent_change.is_some() {
                // Another writer is busy with the route rows: a short pause
                // before reading them again, growing with each try.
                tokio::time::sleep(CONCURRENT_CHANGE_PAUSE * u32::try_from(attempt).unwrap_or(1))
                    .await;
            }
            let (mailbox, mut adoption) = self.runtime_mailbox()?;
            let started = match self.start_runtime(&mailbox).await {
                // Plan slice M07i: a chosen mailbox the card could not be
                // prepared with never stops the network; the card keeps the
                // mailbox it names. A store race is no such failure.
                Err(error)
                    if adoption == Some(AccountMailboxAdoption::Adopted)
                        && mailbox_preparation_failed(&error)
                        && !start_met_concurrent_change(&error) =>
                {
                    let current = self.mailbox_route()?;
                    if mailbox_endpoint_id(&current) == mailbox_endpoint_id(&mailbox) {
                        Err(error)
                    } else {
                        tracing::warn!(
                            ?error,
                            "account network: preparing the HubCard with the chosen mailbox \
                             failed; the card keeps its mailbox"
                        );
                        adoption = Some(AccountMailboxAdoption::Refused);
                        self.start_runtime(&current).await
                    }
                }
                started => started,
            };
            let runtime = match started {
                Ok(runtime) => runtime,
                Err(
                    AccountNetworkRuntimeError::AuthorityChanged { .. }
                    | AccountNetworkRuntimeError::AuthorityRestartRequired { .. },
                ) => {
                    tracing::info!(
                        reason = AccountNetworkFailureClass::AuthorityRestartRequired.as_code(),
                        "account network: starting the runtime again; the manifest changed as \
                         it started"
                    );
                    concurrent_change = None;
                    continue;
                }
                // Swarm spam run 3: another writer's commit -- the mailbox
                // bringing peers' routes in as the runtime starts -- changed
                // what preparing this device's HubCard read. Starting again
                // reads the current rows.
                Err(error) if start_met_concurrent_change(&error) => {
                    tracing::info!(
                        ?error,
                        "account network: starting the runtime again; the store changed as it \
                         started"
                    );
                    concurrent_change = Some(error);
                    continue;
                }
                Err(error) => {
                    tracing::warn!(?error, "account network: the runtime did not start");
                    return Err(AccountNetworkSupervisorError::Restart(Box::new(error)));
                }
            };
            let captured = runtime.authority_manifest_id();
            let durable = match self.current_manifest_id(runtime.identity().account_id()) {
                Ok(manifest_id) => manifest_id,
                Err(error) => {
                    return match runtime.shutdown().await {
                        Ok(()) => Err(AccountNetworkSupervisorError::RestartValidation(Box::new(
                            error,
                        ))),
                        Err(shutdown) => {
                            Err(AccountNetworkSupervisorError::RestartValidationStopFailed {
                                validation: Box::new(error),
                                shutdown: Box::new(shutdown),
                            })
                        }
                    };
                }
            };
            if captured == durable {
                self.mailbox_adoption = adoption;
                // Test round 1, T33: the friend code follows the card this
                // runtime prepared.
                if let Some(short_codes) = &self.short_codes {
                    short_codes.device.send_replace(runtime.signing_device());
                }
                return Ok(runtime);
            }
            tracing::info!(
                reason = AccountNetworkFailureClass::AuthorityRestartRequired.as_code(),
                ?captured,
                ?durable,
                "account network: starting the runtime again; it started with a stale manifest"
            );
            runtime
                .shutdown()
                .await
                .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))?;
            concurrent_change = None;
        }
        Err(match concurrent_change {
            // Still transient: the host starts it again after a backoff.
            Some(error) => AccountNetworkSupervisorError::Restart(Box::new(error)),
            None => AccountNetworkSupervisorError::AuthorityUnstable,
        })
    }

    async fn start_runtime(
        &self,
        mailbox: &DefaultMailboxRoute,
    ) -> Result<AccountNetworkRuntime, AccountNetworkRuntimeError> {
        match &self.content {
            Some(content) => {
                AccountNetworkRuntime::start_with_content(
                    Arc::clone(&self.app),
                    self.mode,
                    mailbox,
                    self.config.clone(),
                    content.clone(),
                )
                .await
            }
            None => {
                AccountNetworkRuntime::start_with_config(
                    Arc::clone(&self.app),
                    self.mode,
                    mailbox,
                    self.config.clone(),
                )
                .await
            }
        }
    }

    fn current_manifest_id(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<ManifestId, AccountNetworkRuntimeError> {
        Ok(self
            .app
            .current_manifest_authority(account_id)?
            .manifest()
            .manifest_id)
    }

    pub async fn shutdown(mut self) -> Result<(), AccountNetworkSupervisorError> {
        self.stop_pending_cleanup().await;
        if let Some(short_codes) = self.short_codes.take() {
            drop(short_codes.stop);
            let _ = short_codes.republisher.await;
        }
        let Some(runtime) = self.runtime.take() else {
            return Ok(());
        };
        runtime
            .shutdown()
            .await
            .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))
    }

    // -- Scoped-room network forwarders (ADR 0055 plan slice S7b1a) --
    //
    // Thin forwarders to the running `AccountNetworkRuntime`'s own scoped-room
    // methods. The outer `Result` is `AccountNetworkSupervisorError` (no
    // runtime is currently running, mirroring `active_runtime`'s own error);
    // the inner `Result` is the call's own typed outcome, returned unmapped.
    // Nested rather than flattened into one new enum per call: every
    // `crate::Scoped*Error` here is already re-exported at this crate's root
    // (`lib.rs`'s `pub use scoped_room::{...}` /
    // `pub use scoped_attachment_fetch::{...}`), so a caller outside this
    // crate - the desktop app - can already name and match every inner error
    // exactly; a new wrapper enum would have to live in this private module
    // and so could not itself be named from there without also adding a
    // `lib.rs` re-export.

    /// R-DESK-2: the running runtime's scoped session handle, which redeems
    /// invites and join links without borrowing this supervisor, so a caller
    /// holding it behind a lock releases the lock before the dial. See
    /// [`crate::AccountScopedSessions`].
    pub fn scoped_sessions(
        &self,
    ) -> Result<crate::AccountScopedSessions, AccountNetworkSupervisorError> {
        Ok(self.active_runtime()?.scoped_sessions())
    }

    /// Redeems an out-of-band scoped-room invite ticket (ADR 0055 plan slice
    /// S15): dials the ticket's issuer and runs the join exchange. See
    /// [`crate::AccountScopedSessions::redeem_invite`].
    pub async fn redeem_scoped_invite(
        &self,
        ticket: crate::ScopedInviteTicket,
    ) -> Result<
        Result<hub_core::ids::RoomId, crate::ScopedInviteRedemptionError>,
        AccountNetworkSupervisorError,
    > {
        Ok(self.scoped_sessions()?.redeem_invite(ticket).await)
    }

    /// Redeems a scoped-room approval join link (ADR 0055 plan slice S25b2).
    /// See [`crate::AccountScopedSessions::redeem_join_link`].
    pub async fn redeem_scoped_join_link(
        &self,
        link: crate::ScopedJoinLink,
        display_name: Option<String>,
        note: Option<String>,
    ) -> Result<
        Result<crate::ScopedJoinLinkRedemption, crate::ScopedJoinLinkRedemptionError>,
        AccountNetworkSupervisorError,
    > {
        Ok(self
            .scoped_sessions()?
            .redeem_join_link(link, display_name, note)
            .await)
    }

    /// This device's own dialable address, for a scoped invite link it is
    /// about to share (ADR 0055 plan slice S17b). See
    /// [`AccountNetworkRuntime::scoped_endpoint_hint`].
    pub fn scoped_endpoint_hint(
        &self,
    ) -> Result<
        Result<crate::ScopedEndpointHint, crate::ScopedEndpointHintError>,
        AccountNetworkSupervisorError,
    > {
        let runtime = self.active_runtime()?;
        Ok(runtime.scoped_endpoint_hint())
    }

    /// R-DESK-2: the running runtime's attachment fetcher, which downloads
    /// scoped attachments, Space avatars and DM files without borrowing this
    /// supervisor, so a caller holding it behind a lock releases the lock
    /// first. See [`crate::AccountAttachmentFetcher`].
    pub fn attachment_fetcher(
        &self,
    ) -> Result<crate::AccountAttachmentFetcher, AccountNetworkSupervisorError> {
        Ok(self.active_runtime()?.attachment_fetcher())
    }
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum AccountNetworkTransportReadinessError {
    #[error("account transport is closed")]
    Closed,
    #[error("account transport has no bound socket")]
    Unbound,
    #[error("account transport readiness deadline elapsed")]
    Timeout,
}

async fn wait_for_endpoint_online(
    endpoint: &iroh::Endpoint,
    timeout: std::time::Duration,
) -> Result<(), AccountNetworkTransportReadinessError> {
    tokio::select! {
        biased;
        () = endpoint.closed() => Err(AccountNetworkTransportReadinessError::Closed),
        result = tokio::time::timeout(timeout, endpoint.online()) => {
            result.map_err(|_| AccountNetworkTransportReadinessError::Timeout)
        }
    }
}

/// The endpoint of the mailbox service `mailbox` names.
fn mailbox_endpoint_id(mailbox: &DefaultMailboxRoute) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*mailbox.destination().id.as_bytes())
}

/// Whether a runtime start failed preparing the account's HubCard with its
/// mailbox, before any runtime of it started, with nothing left to clean up.
fn mailbox_preparation_failed(error: &AccountNetworkRuntimeError) -> bool {
    matches!(
        error,
        AccountNetworkRuntimeError::Protocol(server)
            if matches!(server.as_ref(), AccountProtocolServerError::LocalHubCard(_))
    )
}

/// Swarm spam run 3: whether a runtime start failed only because another
/// writer's commit changed what preparing this device's HubCard read -- the
/// store's optimistic checks, or a governance change as the card was made.
/// Starting again reads the current rows.
fn start_met_concurrent_change(error: &AccountNetworkRuntimeError) -> bool {
    let card = match error {
        AccountNetworkRuntimeError::RoutePublication(
            RoutePublicationRuntimeError::LocalHubCard(error),
        ) => error,
        AccountNetworkRuntimeError::RoutePublication(
            RoutePublicationRuntimeError::DeviceRoute(error),
        ) => return error.is_concurrent_change(),
        AccountNetworkRuntimeError::Protocol(server) => match server.as_ref() {
            AccountProtocolServerError::LocalHubCard(error) => error,
            _ => return false,
        },
        _ => return false,
    };
    local_hub_card_met_concurrent_change(card)
}

fn local_hub_card_met_concurrent_change(error: &LocalHubCardError) -> bool {
    match error {
        LocalHubCardError::GovernanceFrontierMismatch | LocalHubCardError::PreparedCardStale => {
            true
        }
        LocalHubCardError::Import(ImportHubCardError::Store(error))
        | LocalHubCardError::HubCardStore(error) => error.is_concurrent_change(),
        LocalHubCardError::LocalBinding(LocalDeviceRouteEnvelopeError::TransportStore(error)) => {
            error.is_concurrent_change()
        }
        _ => false,
    }
}

/// The wall clock, for the mailbox grace an adoption is checked against.
fn supervisor_now_ms() -> Result<u64, AccountNetworkSupervisorError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| {
        AccountNetworkSupervisorError::Restart(Box::new(match error {
            ClockError::BeforeEpoch => AccountNetworkRuntimeError::ClockUnavailable,
            ClockError::Overflow => AccountNetworkRuntimeError::ClockOverflow,
        }))
    })
}

fn classify_runtime_failure(error: &AccountNetworkRuntimeError) -> AccountNetworkFailureClass {
    match error {
        AccountNetworkRuntimeError::AccountNotInitialized => {
            AccountNetworkFailureClass::AccountNotInitialized
        }
        AccountNetworkRuntimeError::ClockUnavailable => {
            AccountNetworkFailureClass::ClockUnavailable
        }
        AccountNetworkRuntimeError::ClockOverflow => AccountNetworkFailureClass::ClockOverflow,
        AccountNetworkRuntimeError::Shutdown { .. } => AccountNetworkFailureClass::ChildShutdown,
        AccountNetworkRuntimeError::RelationshipPublicationStartupFatal { .. } => {
            AccountNetworkFailureClass::RelationshipPublicationStartupFatal
        }
        AccountNetworkRuntimeError::StartupCleanup { .. } => {
            AccountNetworkFailureClass::StartupCleanup
        }
        AccountNetworkRuntimeError::AuthorityChanged { .. } => {
            AccountNetworkFailureClass::AuthorityChanged
        }
        AccountNetworkRuntimeError::AuthorityRestartRequired { .. } => {
            AccountNetworkFailureClass::AuthorityRestartRequired
        }
        AccountNetworkRuntimeError::AccountRestore(_) => {
            AccountNetworkFailureClass::LocalAccountActivation
        }
        AccountNetworkRuntimeError::Protocol(_) => AccountNetworkFailureClass::Protocol,
        AccountNetworkRuntimeError::RebuildAccountView(error) => classify_rebuild_failure(error),
        AccountNetworkRuntimeError::ManifestAuthority(_) => {
            AccountNetworkFailureClass::ManifestAuthority
        }
        AccountNetworkRuntimeError::HubCard(_) => AccountNetworkFailureClass::HubCard,
        AccountNetworkRuntimeError::DeviceRouteEnvelope(_) => {
            AccountNetworkFailureClass::DeviceRouteEnvelope
        }
        AccountNetworkRuntimeError::EndpointHints(_) => AccountNetworkFailureClass::EndpointHints,
        AccountNetworkRuntimeError::DeliveryRetry(_) => AccountNetworkFailureClass::DeliveryRetry,
        AccountNetworkRuntimeError::MailboxInbox(_) => AccountNetworkFailureClass::MailboxInbox,
        AccountNetworkRuntimeError::LocalMailboxRoute(_) => {
            AccountNetworkFailureClass::LocalMailboxRoute
        }
        AccountNetworkRuntimeError::MailboxPoll(_) => AccountNetworkFailureClass::MailboxPoll,
        AccountNetworkRuntimeError::ManifestRefresh(_) => {
            AccountNetworkFailureClass::ManifestRefresh
        }
        AccountNetworkRuntimeError::RoutePublication(_) => {
            AccountNetworkFailureClass::RoutePublication
        }
        AccountNetworkRuntimeError::AccountSync(_) => AccountNetworkFailureClass::AccountSync,
        AccountNetworkRuntimeError::InboxProcessing(_) => {
            AccountNetworkFailureClass::InboxProcessing
        }
        AccountNetworkRuntimeError::RelationshipPublication(_) => {
            AccountNetworkFailureClass::RelationshipPublication
        }
        AccountNetworkRuntimeError::PairingRuntime(_) => AccountNetworkFailureClass::PairingRuntime,
        AccountNetworkRuntimeError::LocalAccountActivation(_) => {
            AccountNetworkFailureClass::LocalAccountActivation
        }
    }
}

fn classify_primary_runtime_failure(
    error: &AccountNetworkRuntimeError,
) -> AccountNetworkFailureClass {
    match error {
        AccountNetworkRuntimeError::StartupCleanup { startup, .. } => {
            classify_primary_runtime_failure(startup)
        }
        _ => classify_runtime_failure(error),
    }
}

fn runtime_cleanup_child(
    error: &AccountNetworkRuntimeError,
) -> Option<crate::AccountNetworkChildRuntime> {
    match error {
        AccountNetworkRuntimeError::Shutdown { child }
        | AccountNetworkRuntimeError::StartupCleanup { child, .. } => Some(*child),
        _ => None,
    }
}

fn primary_runtime_detail(error: &AccountNetworkRuntimeError) -> Option<&'static str> {
    match error {
        AccountNetworkRuntimeError::StartupCleanup { startup, .. } => {
            primary_runtime_detail(startup)
        }
        AccountNetworkRuntimeError::RoutePublication(error) => Some(error.as_code()),
        _ => None,
    }
}

fn classify_rebuild_failure(error: &crate::RebuildAccountViewError) -> AccountNetworkFailureClass {
    match error {
        crate::RebuildAccountViewError::Prepare(error) => match error.as_ref() {
            crate::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipDescriptorMismatch
            }
            crate::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipGovernanceMismatch
            }
            crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipPeerAuthorityMissing
            }
            crate::AccountViewPublicationError::Store(_)
            | crate::AccountViewPublicationError::GovernanceStore(_)
            | crate::AccountViewPublicationError::Governance(_)
            | crate::AccountViewPublicationError::Manifest(_)
            | crate::AccountViewPublicationError::DocumentCatalog(_)
            | crate::AccountViewPublicationError::Source(_)
            | crate::AccountViewPublicationError::Account(_)
            | crate::AccountViewPublicationError::Document(_)
            | crate::AccountViewPublicationError::RelationshipDocument(_)
            | crate::AccountViewPublicationError::View(_)
            | crate::AccountViewPublicationError::Canonical(_)
            | crate::AccountViewPublicationError::Limit(_)
            | crate::AccountViewPublicationError::PeerGovernance(_)
            | crate::AccountViewPublicationError::RelationshipStoreShape(_)
            | crate::AccountViewPublicationError::RelationshipStoreBuild(_)
            | crate::AccountViewPublicationError::RelationshipPolicy(_)
            | crate::AccountViewPublicationError::Lane(_)
            | crate::AccountViewPublicationError::Direction(_)
            | crate::AccountViewPublicationError::Pair(_)
            | crate::AccountViewPublicationError::Private(_)
            | crate::AccountViewPublicationError::EvidenceMismatch => {
                AccountNetworkFailureClass::RebuildPrepare
            }
        },
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged,
        ) => AccountNetworkFailureClass::RebuildCandidateChanged,
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateMismatch,
        ) => AccountNetworkFailureClass::RebuildCandidateMismatch,
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::Store(_)
            | hub_store::AccountViewCheckpointStoreError::Governance(_)
            | hub_store::AccountViewCheckpointStoreError::Source(_)
            | hub_store::AccountViewCheckpointStoreError::Manifest(_)
            | hub_store::AccountViewCheckpointStoreError::Document(_)
            | hub_store::AccountViewCheckpointStoreError::Relationship(_)
            | hub_store::AccountViewCheckpointStoreError::PairingCatchUp(_)
            | hub_store::AccountViewCheckpointStoreError::InvalidCheckpoint
            | hub_store::AccountViewCheckpointStoreError::InvalidPublication
            | hub_store::AccountViewCheckpointStoreError::UsageMismatch
            | hub_store::AccountViewCheckpointStoreError::PeerGovernance,
        ) => AccountNetworkFailureClass::RebuildStore,
        crate::RebuildAccountViewError::Authority(_) => {
            AccountNetworkFailureClass::RebuildAuthority
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountNetworkSupervisorError {
    #[error("account network supervisor is stopped")]
    Stopped,
    #[error("a previous network owner did not prove clean shutdown")]
    CleanupAmbiguous,
    #[error("account network supervisor restart counter is exhausted")]
    RestartCounterExhausted,
    #[error("account network authority did not stabilize during bounded restart")]
    AuthorityUnstable,
    #[error("preferred local mailbox route is unavailable: {0}")]
    MailboxRoute(LocalHubCardError),
    #[error("incoming live-audio session receiver is unavailable: {0}")]
    IncomingAudio(Box<AccountNetworkRuntimeError>),
    #[error("account network route refresh was deferred: {failure:?}")]
    RefreshDeferred { failure: AccountNetworkFailureClass },
    #[error("account network shutdown failed: {0}")]
    Shutdown(Box<AccountNetworkRuntimeError>),
    #[error("account network authority restart failed: {0}")]
    Restart(Box<AccountNetworkRuntimeError>),
    #[error("account network restart validation failed: {0}")]
    RestartValidation(Box<AccountNetworkRuntimeError>),
    #[error(
        "account network restart validation failed ({validation}) and shutdown also failed ({shutdown})"
    )]
    RestartValidationStopFailed {
        validation: Box<AccountNetworkRuntimeError>,
        shutdown: Box<AccountNetworkRuntimeError>,
    },
}

impl AccountNetworkSupervisorError {
    /// Swarm spam run 3: whether starting the network again later may
    /// succeed. A host retries a transient start failure after
    /// [`AccountNetworkSupervisor::start_retry_delay`], so a device never
    /// stays offline until the app restarts, and shows only a permanent one
    /// as an error: a stopped or revoked network, a previous owner that did
    /// not prove its shutdown clean (nothing starts again in this process),
    /// an exhausted restart counter, no account, or a clock past its range.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        if matches!(self.cleanup_disposition(), CleanupDisposition::Ambiguous) {
            return false;
        }
        match self {
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::Shutdown(_)
            | Self::RestartValidationStopFailed { .. } => false,
            Self::Restart(error) | Self::RestartValidation(error) => !matches!(
                classify_primary_runtime_failure(error),
                AccountNetworkFailureClass::AccountNotInitialized
                    | AccountNetworkFailureClass::ClockOverflow
                    | AccountNetworkFailureClass::RelationshipPublicationStartupFatal
            ),
            Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::IncomingAudio(_)
            | Self::RefreshDeferred { .. } => true,
        }
    }

    #[must_use]
    pub fn failure_class(&self) -> AccountNetworkFailureClass {
        match self {
            Self::Stopped => AccountNetworkFailureClass::SupervisorStopped,
            Self::CleanupAmbiguous => AccountNetworkFailureClass::CleanupAmbiguous,
            Self::RestartCounterExhausted => AccountNetworkFailureClass::RestartCounterExhausted,
            Self::AuthorityUnstable => AccountNetworkFailureClass::AuthorityUnstable,
            Self::MailboxRoute(_) => AccountNetworkFailureClass::MailboxRoute,
            Self::RefreshDeferred { failure } => *failure,
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => classify_runtime_failure(error),
            Self::RestartValidationStopFailed { .. } => {
                AccountNetworkFailureClass::RestartValidationStopFailed
            }
        }
    }

    #[must_use]
    pub fn cleanup_disposition(&self) -> CleanupDisposition {
        match self {
            Self::CleanupAmbiguous
            | Self::Shutdown(_)
            | Self::RestartValidationStopFailed { .. } => CleanupDisposition::Ambiguous,
            Self::IncomingAudio(error) | Self::Restart(error)
                if matches!(
                    classify_runtime_failure(error),
                    AccountNetworkFailureClass::ChildShutdown
                        | AccountNetworkFailureClass::StartupCleanup
                ) =>
            {
                CleanupDisposition::Ambiguous
            }
            Self::Stopped
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::IncomingAudio(_)
            | Self::RefreshDeferred { .. }
            | Self::Restart(_)
            | Self::RestartValidation(_) => CleanupDisposition::ProvenClean,
        }
    }

    #[must_use]
    pub fn primary_failure_class(&self) -> AccountNetworkFailureClass {
        match self {
            Self::Stopped => AccountNetworkFailureClass::SupervisorStopped,
            Self::CleanupAmbiguous => AccountNetworkFailureClass::CleanupAmbiguous,
            Self::RestartCounterExhausted => AccountNetworkFailureClass::RestartCounterExhausted,
            Self::AuthorityUnstable => AccountNetworkFailureClass::AuthorityUnstable,
            Self::MailboxRoute(_) => AccountNetworkFailureClass::MailboxRoute,
            Self::RefreshDeferred { failure } => *failure,
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => classify_primary_runtime_failure(error),
            Self::RestartValidationStopFailed { validation, .. } => {
                classify_primary_runtime_failure(validation)
            }
        }
    }

    #[must_use]
    pub fn primary_failure_code(&self) -> &'static str {
        match self {
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => primary_runtime_detail(error),
            Self::RestartValidationStopFailed { validation, .. } => {
                primary_runtime_detail(validation)
            }
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::RefreshDeferred { .. } => None,
        }
        .unwrap_or_else(|| self.primary_failure_class().as_code())
    }

    #[must_use]
    pub fn cleanup_child_runtime(&self) -> Option<crate::AccountNetworkChildRuntime> {
        match self {
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => runtime_cleanup_child(error),
            Self::RestartValidationStopFailed { shutdown, .. } => runtime_cleanup_child(shutdown),
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::RefreshDeferred { .. } => None,
        }
    }
}

/// When the supervisor asks for its next refresh by itself, at `now`: after
/// a failed refresh, its backoff alone -- a retried optional subsystem is
/// retried inside that refresh, and asking sooner would only fail again (a
/// ready restore asks at once, so `min` made a refresh failing before it
/// could finish the restore retry in a zero-delay loop); otherwise when the
/// next optional subsystem is due.
fn next_refresh_due(
    refresh_failures: u32,
    now: Instant,
    optional_retry: Option<Instant>,
) -> Option<Instant> {
    if refresh_failures > MAX_REFRESH_RETRIES {
        optional_retry
    } else if refresh_failures > 0 {
        Some(now + optional_retry_delay(refresh_failures))
    } else {
        optional_retry
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AccountNetworkChildRuntime;

    /// R-NET-4: a ready restore asks for a refresh at once, but a refresh
    /// failing before it can finish the restore must back off like any
    /// failed refresh, never retry in a zero-delay loop.
    #[test]
    fn a_failing_refresh_keeps_its_backoff_while_a_restore_is_ready() {
        let now = Instant::now();
        for failures in 1..=8 {
            let due = next_refresh_due(failures, now, Some(now)).unwrap();
            assert!(
                due >= now + optional_retry_delay(failures) / 2,
                "failure {failures} asked for the next refresh after {:?}",
                due.duration_since(now)
            );
        }
        assert_eq!(next_refresh_due(0, now, Some(now)), Some(now));
        let later = now + std::time::Duration::from_secs(3_600);
        assert!(next_refresh_due(1, now, Some(later)).unwrap() < later);
        assert_eq!(next_refresh_due(0, now, None), None);
    }

    /// Code review P1 #15: past its cap a failing refresh asks for no more by itself; only a
    /// due optional subsystem or the next real route change brings another.
    #[test]
    fn a_refresh_failing_past_its_cap_ends_in_the_degraded_state() {
        let now = Instant::now();
        assert!(next_refresh_due(MAX_REFRESH_RETRIES, now, None).is_some());
        assert_eq!(next_refresh_due(MAX_REFRESH_RETRIES + 1, now, None), None);
        let later = now + std::time::Duration::from_secs(60);
        assert_eq!(
            next_refresh_due(MAX_REFRESH_RETRIES + 1, now, Some(later)),
            Some(later)
        );
    }

    #[test]
    fn a_deferred_refresh_is_proven_clean() {
        let deferred = AccountNetworkSupervisorError::RefreshDeferred {
            failure: AccountNetworkFailureClass::RebuildCandidateChanged,
        };
        assert_eq!(
            deferred.cleanup_disposition(),
            CleanupDisposition::ProvenClean
        );
    }

    /// Swarm spam run 3: a device restarting into a full mailbox takes in
    /// peers' routes while its runtime prepares its own HubCard; each such
    /// commit to the route table between the card install's prepare and
    /// apply failed the install with `RouteChanged`, the start with it, and
    /// nothing started the network again. Here another writer commits before
    /// more applies than the store's own retry takes, so both the store's
    /// retry and the supervisor's start again are needed: the network comes
    /// up.
    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn a_route_commit_during_start_does_not_keep_the_network_down() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap();
        let account_id = app.store().local_identity().unwrap().unwrap().account_id();
        let mailbox = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0xb9; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let foreign_commits = hub_store::LOCAL_ROUTE_INSTALL_ATTEMPTS + 1;
        hub_store::local_route_install_hooks::set_before_apply(
            account_id,
            foreign_commits,
            Box::new(|store: &hub_store::Store| {
                store
                    .device_routes()
                    .commit_foreign_change_for_test()
                    .expect("another writer's route commit");
            }),
        );

        let supervisor = AccountNetworkSupervisor::start(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            mailbox_route,
        )
        .await
        .expect("the network starts despite the concurrent route commits");
        assert_eq!(
            hub_store::local_route_install_hooks::remaining(account_id),
            0
        );
        assert_eq!(
            supervisor.identity().map(|identity| identity.account_id()),
            Some(account_id)
        );
        assert!(
            app.store()
                .hub_cards()
                .local_route_card(account_id)
                .unwrap()
                .is_some()
        );
        supervisor.shutdown().await.unwrap();
        mailbox.close().await;
    }

    /// Swarm spam run 3: a host retries what may succeed later and shows only
    /// what cannot as a failure.
    #[test]
    fn only_permanent_start_failures_are_not_retried() {
        let route_changed = AccountNetworkSupervisorError::Restart(Box::new(
            AccountNetworkRuntimeError::RoutePublication(
                RoutePublicationRuntimeError::LocalHubCard(LocalHubCardError::Import(
                    ImportHubCardError::Store(HubCardStoreError::DeviceRoute(
                        hub_store::DeviceRouteStoreError::RouteChanged,
                    )),
                )),
            ),
        ));
        assert!(route_changed.is_transient());
        assert!(AccountNetworkSupervisorError::AuthorityUnstable.is_transient());
        assert!(
            AccountNetworkSupervisorError::Restart(Box::new(
                AccountNetworkRuntimeError::ClockUnavailable
            ))
            .is_transient()
        );
        assert!(!AccountNetworkSupervisorError::Stopped.is_transient());
        assert!(!AccountNetworkSupervisorError::CleanupAmbiguous.is_transient());
        assert!(!AccountNetworkSupervisorError::RestartCounterExhausted.is_transient());
        assert!(
            !AccountNetworkSupervisorError::Restart(Box::new(
                AccountNetworkRuntimeError::AccountNotInitialized
            ))
            .is_transient()
        );
        assert!(
            !AccountNetworkSupervisorError::Restart(Box::new(
                AccountNetworkRuntimeError::Shutdown {
                    child: AccountNetworkChildRuntime::RoutePublication,
                }
            ))
            .is_transient()
        );
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn candidate_changed_defer_keeps_live_runtime_then_reconciles() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap();
        let mailbox = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0xb7; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
        let mut supervisor = AccountNetworkSupervisor::start(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            mailbox_route,
        )
        .await
        .unwrap();
        let identity = supervisor.identity();
        let endpoint = supervisor.endpoint_addr().map(|address| address.id);
        let routes = supervisor.route_report();
        let _forced =
            crate::account_network_runtime::force_candidate_changed_through_route_rebuild_limit(
                identity.expect("started supervisor identity").account_id(),
            );

        assert_eq!(
            supervisor.refresh_after_mutation().await.unwrap(),
            AccountNetworkRefresh::Deferred {
                failure: AccountNetworkFailureClass::RebuildCandidateChanged,
            }
        );
        assert_eq!(supervisor.identity(), identity);
        assert_eq!(
            supervisor.endpoint_addr().map(|address| address.id),
            endpoint
        );
        assert_eq!(supervisor.route_report(), routes);
        assert_eq!(
            supervisor.last_refresh_failure(),
            Some(AccountNetworkFailureClass::RebuildCandidateChanged.as_code())
        );
        // R-PAIR-4: another refresh is asked for after a backoff.
        assert!(supervisor.refresh_retry_due().is_some());

        assert!(matches!(
            supervisor.refresh_after_mutation().await.unwrap(),
            AccountNetworkRefresh::Reconciled(_)
        ));
        assert_eq!(supervisor.last_refresh_failure(), None);
        assert_eq!(supervisor.refresh_retry_due(), None);
        assert_eq!(supervisor.identity(), identity);
        assert_eq!(
            supervisor.endpoint_addr().map(|address| address.id),
            endpoint
        );
        supervisor.shutdown().await.unwrap();
        mailbox.close().await;
    }

    /// Plan slice M07i: a supervisor adopting a chosen mailbox rotates the
    /// HubCard to it and keeps the previous mailbox in its grace; one whose
    /// chosen mailbox the card cannot take during that grace still starts,
    /// on the card's mailbox, and says why; switching back is taken.
    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn adopting_supervisor_rotates_the_card_and_falls_back_during_a_grace() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
        app.create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap();
        let account_id = app.store().local_identity().unwrap().unwrap().account_id();
        let blobs = hub_net::FilesystemBlobStore::load(directory.path().join("blobs"))
            .await
            .unwrap();
        let (signals, _) = tokio::sync::watch::channel(crate::ContentResourceSignals::unknown());
        let content = AccountContentRuntimeConfig::new(blobs.clone(), signals.subscribe());
        let mut endpoints = Vec::new();
        let mut routes = Vec::new();
        for marker in [0xc1, 0xc2, 0xc3] {
            let endpoint = hub_net::EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[marker; 32]),
                EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            routes.push(DefaultMailboxRoute::from_endpoint_addr(endpoint.addr()).unwrap());
            endpoints.push(endpoint);
        }
        let embedded = routes[0].clone();
        let start = |chosen: &DefaultMailboxRoute| {
            AccountNetworkSupervisor::start_adopting_mailbox(
                Arc::clone(&app),
                EndpointMode::LocalOnly,
                chosen.clone(),
                embedded.clone(),
                AccountNetworkRuntimeConfig::default(),
                Some(content.clone()),
            )
        };
        let card_mailboxes = || {
            let stored = app
                .store()
                .hub_cards()
                .mailbox_poll_routes(account_id, supervisor_now_ms().unwrap())
                .unwrap()
                .expect("a started supervisor installed the account's HubCard");
            (
                stored.current().unsigned.mailbox_service_endpoint_id,
                stored.current().unsigned.rotation_epoch,
                stored
                    .grace()
                    .map(|grace| grace.card().unsigned.mailbox_service_endpoint_id),
            )
        };

        let supervisor = start(&routes[0]).await.unwrap();
        assert_eq!(
            supervisor.mailbox_adoption(),
            Some(AccountMailboxAdoption::Adopted)
        );
        supervisor.shutdown().await.unwrap();
        let (current, first_epoch, grace) = card_mailboxes();
        assert_eq!(current, mailbox_endpoint_id(&routes[0]));
        assert_eq!(grace, None);

        let supervisor = start(&routes[1]).await.unwrap();
        assert_eq!(
            supervisor.mailbox_adoption(),
            Some(AccountMailboxAdoption::Adopted)
        );
        supervisor.shutdown().await.unwrap();
        let (current, epoch, grace) = card_mailboxes();
        assert_eq!(current, mailbox_endpoint_id(&routes[1]));
        assert_eq!(epoch, first_epoch + 1);
        assert_eq!(grace, Some(mailbox_endpoint_id(&routes[0])));

        let now_ms = supervisor_now_ms().unwrap();
        let refused =
            AccountNetworkSupervisor::check_mailbox_adoption(&app, &routes[2], now_ms).unwrap();
        let AccountMailboxAdoption::RotationInGrace { grace_ends_at_ms } = refused else {
            panic!("a third mailbox during the grace is not taken: {refused:?}");
        };
        assert!(grace_ends_at_ms > now_ms);
        let supervisor = start(&routes[2]).await.unwrap();
        assert!(supervisor.identity().is_some());
        assert_eq!(supervisor.mailbox_adoption(), Some(refused));
        supervisor.shutdown().await.unwrap();
        let (current, unchanged_epoch, grace) = card_mailboxes();
        assert_eq!(current, mailbox_endpoint_id(&routes[1]));
        assert_eq!(unchanged_epoch, epoch);
        assert_eq!(grace, Some(mailbox_endpoint_id(&routes[0])));

        assert_eq!(
            AccountNetworkSupervisor::check_mailbox_adoption(&app, &routes[0], now_ms).unwrap(),
            AccountMailboxAdoption::Adopted
        );
        let supervisor = start(&routes[0]).await.unwrap();
        assert_eq!(
            supervisor.mailbox_adoption(),
            Some(AccountMailboxAdoption::Adopted)
        );
        supervisor.shutdown().await.unwrap();
        let (current, _, grace) = card_mailboxes();
        assert_eq!(current, mailbox_endpoint_id(&routes[0]));
        assert_eq!(grace, Some(mailbox_endpoint_id(&routes[1])));

        blobs.shutdown().await.unwrap();
        for endpoint in endpoints {
            endpoint.close().await;
        }
    }

    #[test]
    fn a_changed_authority_has_its_own_failure_class() {
        let changed = AccountNetworkRuntimeError::AuthorityChanged {
            started_manifest_id: ManifestId::from_bytes([1; 32]),
            current_manifest_id: ManifestId::from_bytes([2; 32]),
        };
        assert_eq!(
            classify_runtime_failure(&changed),
            AccountNetworkFailureClass::AuthorityChanged
        );
    }

    #[tokio::test]
    async fn online_wait_reports_endpoint_close_instead_of_timeout() {
        let endpoint = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&[0xa2; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let waiting_endpoint = endpoint.clone();
        let waiting = tokio::spawn(async move {
            wait_for_endpoint_online(&waiting_endpoint, std::time::Duration::from_secs(30)).await
        });

        tokio::task::yield_now().await;
        endpoint.close().await;

        assert!(matches!(
            waiting.await.unwrap(),
            Err(AccountNetworkTransportReadinessError::Closed)
        ));
    }

    #[test]
    fn supervisor_startup_wrappers_preserve_primary_failure_class() {
        let restart = AccountNetworkSupervisorError::Restart(Box::new(
            AccountNetworkRuntimeError::AccountNotInitialized,
        ));
        let validation = AccountNetworkSupervisorError::RestartValidation(Box::new(
            AccountNetworkRuntimeError::ClockUnavailable,
        ));
        let validation_stop = AccountNetworkSupervisorError::RestartValidationStopFailed {
            validation: Box::new(AccountNetworkRuntimeError::ClockOverflow),
            shutdown: Box::new(AccountNetworkRuntimeError::Shutdown {
                child: AccountNetworkChildRuntime::ProtocolServer,
            }),
        };
        let shutdown = AccountNetworkSupervisorError::Shutdown(Box::new(
            AccountNetworkRuntimeError::Shutdown {
                child: AccountNetworkChildRuntime::ProtocolServer,
            },
        ));
        let mailbox =
            AccountNetworkSupervisorError::MailboxRoute(LocalHubCardError::LocalRouteUnavailable);

        assert_eq!(
            restart.failure_class(),
            AccountNetworkFailureClass::AccountNotInitialized
        );
        assert_eq!(
            validation.failure_class(),
            AccountNetworkFailureClass::ClockUnavailable
        );
        assert_eq!(
            validation_stop.failure_class(),
            AccountNetworkFailureClass::RestartValidationStopFailed
        );
        assert_eq!(
            shutdown.failure_class(),
            AccountNetworkFailureClass::ChildShutdown
        );
        assert_eq!(
            mailbox.failure_class(),
            AccountNetworkFailureClass::MailboxRoute
        );
        assert_eq!(
            AccountNetworkSupervisorError::AuthorityUnstable.failure_class(),
            AccountNetworkFailureClass::AuthorityUnstable
        );
        assert_eq!(
            AccountNetworkSupervisorError::RestartCounterExhausted.failure_class(),
            AccountNetworkFailureClass::RestartCounterExhausted
        );
    }

    #[test]
    fn supervisor_refresh_wrappers_preserve_primary_failure_class() {
        let deferred = AccountNetworkSupervisorError::RefreshDeferred {
            failure: AccountNetworkFailureClass::RebuildCandidateChanged,
        };

        assert_eq!(
            deferred.failure_class(),
            AccountNetworkFailureClass::RebuildCandidateChanged
        );
        assert_eq!(
            deferred.primary_failure_code(),
            AccountNetworkFailureClass::RebuildCandidateChanged.as_code()
        );
        assert_eq!(
            AccountNetworkSupervisorError::Stopped.failure_class(),
            AccountNetworkFailureClass::SupervisorStopped
        );
    }

    #[test]
    fn cleanup_disposition_uses_cleanup_result_not_primary_failure() {
        let startup_cleanup = AccountNetworkRuntimeError::StartupCleanup {
            startup: Box::new(AccountNetworkRuntimeError::ClockUnavailable),
            child: AccountNetworkChildRuntime::RelationshipPublication,
        };
        assert_eq!(
            AccountNetworkSupervisorError::Restart(Box::new(startup_cleanup)).cleanup_disposition(),
            CleanupDisposition::Ambiguous
        );
        assert_eq!(
            AccountNetworkSupervisorError::RestartValidation(Box::new(
                AccountNetworkRuntimeError::Shutdown {
                    child: AccountNetworkChildRuntime::ProtocolServer,
                },
            ))
            .cleanup_disposition(),
            CleanupDisposition::ProvenClean
        );
        assert_eq!(
            AccountNetworkSupervisorError::RestartValidationStopFailed {
                validation: Box::new(AccountNetworkRuntimeError::ClockUnavailable),
                shutdown: Box::new(AccountNetworkRuntimeError::Shutdown {
                    child: AccountNetworkChildRuntime::ProtocolServer,
                }),
            }
            .cleanup_disposition(),
            CleanupDisposition::Ambiguous
        );
    }

    #[test]
    fn startup_cleanup_correlation_preserves_primary_and_child() {
        let error = AccountNetworkSupervisorError::Restart(Box::new(
            AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(AccountNetworkRuntimeError::RoutePublication(
                    RoutePublicationRuntimeError::RuntimeClosed,
                )),
                child: AccountNetworkChildRuntime::RelationshipPublication,
            },
        ));

        assert_eq!(
            error.primary_failure_class(),
            AccountNetworkFailureClass::RoutePublication
        );
        assert_eq!(
            error.cleanup_child_runtime(),
            Some(AccountNetworkChildRuntime::RelationshipPublication)
        );
    }

    #[test]
    fn nested_rebuild_families_have_stable_codes() {
        let rebuild_candidate =
            AccountNetworkRuntimeError::RebuildAccountView(crate::RebuildAccountViewError::Store(
                hub_store::AccountViewCheckpointStoreError::CandidateChanged,
            ));
        let rebuild_relationship = AccountNetworkRuntimeError::RebuildAccountView(
            crate::RebuildAccountViewError::Prepare(Box::new(
                crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing,
            )),
        );

        assert_eq!(
            classify_runtime_failure(&rebuild_candidate).as_code(),
            "rebuild_candidate_changed"
        );
        assert_eq!(
            classify_runtime_failure(&rebuild_relationship).as_code(),
            "rebuild_synced_relationship_peer_authority_missing"
        );
    }
}
