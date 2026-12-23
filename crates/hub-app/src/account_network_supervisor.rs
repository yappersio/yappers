use std::sync::Arc;

use hub_core::{
    bounded::BoundedString,
    ids::{IrohEndpointId, ManifestId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, PAIRING_SESSION_CONTROL_TTL_MS, RELAY_URL_BYTES},
    pairing::{PairingDirectAddresses, PairingInvitation, PairingRelayUrls},
    pairing_code::encode_pairing_invitation,
    wire::{PairingMode, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    EndpointMode, IrohEndpointAddr, IrohRelayUrl, RelayChoice,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistry},
};
#[cfg(test)]
use hub_store::HubCardStoreError;
use hub_store::LocalIdentity;
use tokio::{sync::watch, task::JoinHandle, time::Instant};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    AccountContentRuntimeConfig, AccountNetworkDegradation, AccountNetworkReconcileReport,
    AccountNetworkRouteReport, AccountNetworkRuntime, AccountNetworkRuntimeConfig,
    AccountNetworkRuntimeError, AccountProtocolServerError, AccountShortCodeError,
    AccountSyncRuntimeSnapshot, HubApp, ImportHubCardError, IncomingAudioSessions,
    LocalDeviceRouteEnvelopeError, LocalHubCardError, RoutePublicationRuntimeError,
    ShortCodeUseError, account_network_runtime::optional_retry_delay, spawn_short_code_republisher,
};

#[cfg(test)]
mod current_service_tests;
mod error;
mod startup;
pub use error::*;

/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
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
/// Route refreshes that fail in a row before the supervisor slows down to
/// [`SLOW_REFRESH_RETRY`]: the network runs on, degraded (`last_refresh_failure`), and still
/// tries again by itself, so a newly paired sibling or an authority change is picked up once
/// the cause clears even with no other route change (never-brick A9).
///
/// bound: object -- a failure streak before the slow retry; the streak resets on success and the
/// retry never stops for good (A9).
const MAX_REFRESH_RETRIES: u32 = 12;
/// How often a refresh that kept failing past [`MAX_REFRESH_RETRIES`] is tried again.
const SLOW_REFRESH_RETRY: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// The soonest a refresh past its cap asks again for an optional subsystem that is due.
const SOONEST_FAILING_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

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

pub struct AccountNetworkSupervisor {
    app: Arc<HubApp>,
    mode: EndpointMode,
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
    // Read only by the test-only `refresh_retry_due`.
    #[cfg_attr(not(test), allow(dead_code))]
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
    fn start_pending_cleanup(&mut self) {
        if self.pending_cleanup.is_none()
            && let Some(runtime) = self.runtime.as_ref()
        {
            self.pending_cleanup = Some(
                crate::account_pending_cleanup_runtime::AccountPendingCleanupRuntime::spawn(
                    &self.app,
                    runtime.identity().account_id(),
                ),
            );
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

    /// UX-2: the registry a pairing short code goes through: the one the app chose, else the
    /// operator's pkarr relay. A local-only device without a chosen registry has none, so its
    /// pairing shows the long code alone and never reaches a relay.
    pub fn pairing_short_code_registry(&mut self) -> Option<Arc<dyn ShortCodeRegistry>> {
        if let Some(registry) = self.app.short_codes().chosen_registry() {
            return Some(registry);
        }
        if self.mode == EndpointMode::LocalOnly {
            return None;
        }
        self.short_code_registry().ok()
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

    /// Existing account endpoint for attended mailbox administration; creates no network owner.
    pub fn mailbox_endpoint(&self) -> Option<hub_net::IrohEndpoint> {
        self.active_runtime()
            .ok()
            .map(|runtime| runtime.endpoint().clone())
    }

    /// Runs the foreground mailbox pass an app-password unlock opened the
    /// root for, then releases that unlock's hold on the root. A network
    /// without a runtime releases it without a pass.
    pub async fn resume_mailbox_setup(&self) {
        let Ok(runtime) = self.active_runtime() else {
            self.app.release_unlock_root();
            return;
        };
        let account = runtime.identity().account_id();
        // Only a password unlock (or another action) leaves the root open;
        // a platform root stays the background mailbox pass's business.
        if !self.app.app_password_root_is_open(account) {
            self.app.release_unlock_root();
            return;
        }
        if let Err(error) = crate::mailbox::enrollment::resume_foreground(
            &self.app,
            runtime.endpoint(),
            account,
            &runtime.signing_device(),
        )
        .await
        {
            tracing::debug!(%error, "the unlocked mailbox setup remains pending");
        }
        self.app.release_unlock_root();
    }

    /// Tells the running endpoint that the device's network may have changed, so it reads its
    /// interfaces again and checks its paths: on Android iroh sees no route change itself.
    /// Harmless when nothing changed; `false` while no runtime runs.
    pub async fn network_change(&self) -> bool {
        let Ok(runtime) = self.active_runtime() else {
            return false;
        };
        runtime.endpoint().network_change().await;
        self.app
            .recover_mailbox_setup(runtime.identity().account_id());
        self.app.wake_mailbox_receive(
            runtime.identity().account_id(),
            crate::MailboxPollTrigger::Reconnect,
        );
        if let Err(error) = runtime.reprobe_siblings().await {
            tracing::warn!(
                ?error,
                "local network recovery could not rearm sibling probes"
            );
        }
        true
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

    /// #79: opens the one live `hubjoin:` code for this account runtime. It waits for the
    /// transport like `begin_pairing_approval`; the code lives 300 s, in memory only.
    pub async fn open_pairing_invitation(
        &mut self,
    ) -> Result<crate::OpenPairingInvitation, crate::PairingInvitationError> {
        use crate::PairingInvitationError;

        if let Err(error) = self
            .wait_transport_ready(std::time::Duration::from_millis(
                PAIRING_SESSION_CONTROL_TTL_MS.min(40_000),
            ))
            .await
        {
            tracing::debug!(?error, "pairing invitation: transport not ready");
            return Err(PairingInvitationError::NetworkNotReady);
        }
        let runtime = self
            .active_runtime()
            .map_err(|_| PairingInvitationError::NetworkNotReady)?;
        let registry = runtime.invitation_registry();
        let endpoint = runtime.endpoint().clone();
        let mode = self.mode;
        let address = crate::pairing_address::pairing_address(
            &endpoint,
            mode,
            crate::pairing_address::pairing_relay_wait(mode),
            &hub_net::last_resort_relay_map(),
        )
        .await
        .map_err(|_| PairingInvitationError::NetworkNotReady)?;
        let mut direct = address
            .ip_addrs()
            .map(|value| value.to_string())
            .collect::<Vec<_>>();
        direct.sort();
        direct.dedup();
        direct.truncate(1);
        let mut relays = address
            .relay_urls()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        relays.sort();
        relays.dedup();
        relays.truncate(1);
        let now_ms =
            crate::pairing_approval::wall_time_ms_or(PairingInvitationError::ClockOverflow)?;
        let expires_at_ms = now_ms
            .checked_add(PAIRING_SESSION_CONTROL_TTL_MS)
            .ok_or(PairingInvitationError::ClockOverflow)?;
        let (session_id, session_secret) =
            crate::pairing_invitation::new_invitation_secret(&mut OsEntropy)?;
        let invitation = PairingInvitation {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id,
            expires_at_ms,
            approver_endpoint_id: IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
            direct_addresses: PairingDirectAddresses::new(
                direct
                    .into_iter()
                    .map(BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| PairingInvitationError::Codec)?,
            )
            .map_err(|_| PairingInvitationError::Codec)?,
            relay_urls: PairingRelayUrls::new(
                relays
                    .into_iter()
                    .map(BoundedString::<RELAY_URL_BYTES>::new)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| PairingInvitationError::Codec)?,
            )
            .map_err(|_| PairingInvitationError::Codec)?,
            session_secret,
            ext: Default::default(),
        };
        invitation.validate_shape()?;
        let code = zeroize::Zeroizing::new(
            encode_pairing_invitation(&invitation).map_err(|_| PairingInvitationError::Codec)?,
        );
        registry.open(invitation, code)
    }

    #[must_use]
    pub fn route_report(&self) -> Option<AccountNetworkRouteReport> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::route_report)
    }

    /// What the running endpoint already knows of `relays` under `choice`, never dialing;
    /// every relay is address only while no runtime runs.
    #[must_use]
    pub fn relay_states(
        &self,
        choice: &RelayChoice,
        relays: &[IrohRelayUrl],
    ) -> Vec<hub_net::RelayReading> {
        self.active_runtime().map_or_else(
            |_| {
                relays
                    .iter()
                    .cloned()
                    .map(hub_net::RelayReading::address_only)
                    .collect()
            },
            |runtime| runtime.relay_states(choice, relays),
        )
    }

    #[must_use]
    pub fn account_sync_snapshot(&self) -> Option<AccountSyncRuntimeSnapshot> {
        self.active_runtime()
            .ok()
            .and_then(AccountNetworkRuntime::account_sync_snapshot)
    }

    #[must_use]
    pub fn mailbox_poll_snapshot(&self) -> Option<crate::MailboxPollRuntimeSnapshot> {
        self.active_runtime()
            .ok()
            .and_then(AccountNetworkRuntime::mailbox_poll_snapshot)
    }

    #[must_use]
    pub fn dm_typing_sender(&self) -> Option<crate::DmTypingSender> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::dm_typing_sender)
    }
    pub fn dm_poke_sender(&self) -> Option<crate::DmPokeSender> {
        self.active_runtime()
            .ok()
            .map(AccountNetworkRuntime::dm_poke_sender)
    }
    pub async fn send_dm_poke(
        &self,
        peer: hub_core::ids::AccountId,
    ) -> Result<crate::DmPokeSendOutcome, crate::DmPokeError> {
        self.active_runtime()
            .map_err(|_| crate::DmPokeError::Closed)?
            .send_dm_poke(peer)
            .await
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
    #[cfg(test)]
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

    pub(crate) fn shared_app(&self) -> Arc<HubApp> {
        Arc::clone(&self.app)
    }

    pub fn push_network(&self) -> Option<crate::push_registration::PushNetwork> {
        Some(self.runtime.as_ref()?.push_network())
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
            + crate::backoff::jittered(START_RETRY_FIRST, RECOVER_RETRY_CAP, self.refresh_failures);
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
        crate::backoff::jittered(START_RETRY_FIRST, START_RETRY_CAP, failures)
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

/// When the supervisor asks for its next refresh by itself, at `now`: after
/// a failed refresh, its backoff alone (past [`MAX_REFRESH_RETRIES`], every
/// [`SLOW_REFRESH_RETRY`], never stopping) -- a retried optional subsystem is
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
        let slow = now + SLOW_REFRESH_RETRY;
        // A subsystem due now is retried inside the refresh that keeps failing: not at once.
        let soonest = now + SOONEST_FAILING_REFRESH;
        Some(optional_retry.map_or(slow, |optional| optional.max(soonest).min(slow)))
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

    /// past its cap too, a refresh that keeps failing must not ask again at once because
    /// an optional subsystem is due: that subsystem is retried inside the refresh that fails.
    #[test]
    fn a_refresh_failing_past_its_cap_never_asks_again_at_once() {
        let now = Instant::now();
        for failures in [MAX_REFRESH_RETRIES + 1, 100, u32::MAX] {
            let due = next_refresh_due(failures, now, Some(now)).unwrap();
            assert!(
                due >= now + std::time::Duration::from_secs(1),
                "failure {failures} asked for the next refresh after {:?}",
                due.duration_since(now)
            );
        }
    }

    /// Never-brick A9: past its cap a failing refresh still asks again by itself, slowly, so
    /// the network never stays on stale routes until a restart.
    #[test]
    fn a_refresh_failing_past_its_cap_keeps_a_slow_retry() {
        let now = Instant::now();
        assert!(next_refresh_due(MAX_REFRESH_RETRIES, now, None).is_some());
        for failures in [
            MAX_REFRESH_RETRIES + 1,
            2 * MAX_REFRESH_RETRIES + 1,
            u32::MAX,
        ] {
            assert_eq!(
                next_refresh_due(failures, now, None),
                Some(now + SLOW_REFRESH_RETRY)
            );
        }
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
    /// peers' routes while its runtime prepares its own HubCard. Such a
    /// commit to the route table between the card install's prepare and
    /// apply once failed the install with `RouteChanged`; a prepared route
    /// now checks only its own row, so the install applies at its first
    /// attempt and the network comes up.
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

        let supervisor = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .expect("the network starts despite the concurrent route commits");
        assert_eq!(
            hub_store::local_route_install_hooks::remaining(account_id),
            foreign_commits - 1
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
        let mut supervisor =
            AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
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

    /// Configured service destinations never enter signed live cards or create owner control.
    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn configured_services_do_not_rotate_live_cards_or_install_mailbox_authority() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(&directory.path().join("app"))).unwrap());
        app.create_account(crate::InitialVaultProtector::WindowsUser)
            .unwrap();
        let account = app.store().local_identity().unwrap().unwrap().account_id();
        let catalog = app.mailbox_catalog().unwrap();
        let before = app
            .store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .map(|image| image.fingerprint());
        let mut endpoints = Vec::new();
        for marker in [0xc1, 0xc2, 0xc3] {
            endpoints.push(
                hub_net::EndpointConfig::new(
                    iroh::SecretKey::from_bytes(&[marker; 32]),
                    EndpointMode::LocalOnly,
                )
                .bind()
                .await
                .unwrap(),
            );
        }
        for _ in &endpoints {
            let supervisor = AccountNetworkSupervisor::start_with_optional_content(
                Arc::clone(&app),
                EndpointMode::LocalOnly,
                AccountNetworkRuntimeConfig::default(),
                None,
            )
            .await
            .unwrap();
            assert!(supervisor.identity().is_some());
            let prepared = app
                .prepared_local_hub_card(hub_core::time::unix_now_ms_saturating())
                .unwrap()
                .unwrap();
            let authority = app.current_manifest_authority(account).unwrap();
            hub_crypto::verify_hub_card(prepared.card(), &authority).unwrap();
            let bytes = hub_core::codec::encode_canonical_body(prepared.card()).unwrap();
            for candidate in &endpoints {
                assert!(
                    !bytes
                        .windows(32)
                        .any(|window| window == candidate.id().as_bytes())
                );
            }
            assert!(Arc::ptr_eq(&catalog, &app.mailbox_catalog().unwrap()));
            assert_eq!(
                app.store()
                    .mailbox()
                    .current_control_image(account)
                    .unwrap()
                    .map(|image| image.fingerprint()),
                before
            );
            supervisor.shutdown().await.unwrap();
        }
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
