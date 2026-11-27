#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use hub_app::{
    AccountContentRuntimeConfig, AccountFriendControlError, AccountFriendControlReport,
    AccountFriendInviteReport, AccountNetworkRefresh, AccountNetworkRuntimeConfig,
    AccountNetworkSupervisor, AccountNetworkSupervisorError, AccountPacketError,
    AccountPairingApprovalError, AccountPairingApprovalReport, AccountSyncRuntimeSnapshot,
    BegunAccountPairingApproval, CleanupDisposition, ConfirmedAccountPairingApproval,
    DeliveryRetryRuntimeReport, HubApp, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot, ScopedInviteRedemptionError,
};
use hub_core::{
    friend::FriendDisplayName,
    friend_invite::FriendInvite,
    ids::{AccountId, DeliveryId, FriendRequestId},
    pairing::PairingQrPayload,
};
use hub_net::{EndpointMode, IrohRelayUrl, RelayChoice, RelayReading, RelayStatusPublisher};
use hub_store::LocalIdentity;

mod dm_attachment;
mod join_preview;
mod scoped;
mod scoped_attachment;
mod short_codes;
pub use dm_attachment::DesktopDmAttachmentFetchNetworkError;
pub use scoped::{
    DesktopScopedEndpointHintNetworkError, DesktopScopedJoinLinkRedemptionNetworkError,
    DesktopScopedSpaceAvatarFetchNetworkError,
};
pub use scoped_attachment::DesktopScopedAttachmentFetchNetworkError;
pub use short_codes::DesktopShortCodeNetworkError;

pub const HUB_NETWORK_DISABLED_ENV: &str = "HUB_NETWORK_DISABLED";
pub const HUB_NETWORK_LOCAL_ONLY_ENV: &str = "HUB_NETWORK_LOCAL_ONLY";
const DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopNetworkLifecycleEvent {
    pub event_sequence: u64,
    pub relative_monotonic_bucket: u64,
    pub desktop_session_ordinal: u64,
    pub network_generation: u64,
    pub transition_id: u64,
    pub account_state: &'static str,
    pub owner_before: &'static str,
    pub operation: &'static str,
    pub primary_outcome: &'static str,
    pub cleanup_disposition: &'static str,
    pub cleanup_writer: &'static str,
    pub child_runtime: Option<&'static str>,
    pub join_outcome: &'static str,
    pub caller_cancelled: bool,
    pub owner_after: &'static str,
    pub first_ambiguous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopNetworkLifecycleTraceSnapshot {
    pub capacity: u16,
    pub dropped: u64,
    pub first_ambiguous: Option<DesktopNetworkLifecycleEvent>,
    pub events: Vec<DesktopNetworkLifecycleEvent>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopNetworkDiagnosticSnapshot {
    pub network_owner: &'static str,
    pub routes: Option<hub_app::AccountNetworkRouteReport>,
    pub delivery: Option<hub_app::DeliveryRetryRuntimeSnapshot>,
    pub last_refresh_failure: Option<&'static str>,
    pub lifecycle: DesktopNetworkLifecycleTraceSnapshot,
}

impl Default for DesktopNetworkDiagnosticSnapshot {
    fn default() -> Self {
        Self {
            network_owner: "stopped",
            routes: None,
            delivery: None,
            last_refresh_failure: None,
            lifecycle: DesktopNetworkLifecycleTraceSnapshot {
                capacity: DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY as u16,
                dropped: 0,
                first_ambiguous: None,
                events: Vec::new(),
            },
        }
    }
}

#[derive(Clone)]
pub struct DesktopNetworkConfig {
    mode: EndpointMode,
    /// The relays the account endpoint uses (plan slice N1).
    relays: RelayChoice,
    /// The process's relay status, which every account runtime reports to.
    relay_status: Option<RelayStatusPublisher>,
}

impl DesktopNetworkConfig {
    pub(crate) fn configured(
        mode: EndpointMode,
        relays: RelayChoice,
        relay_status: RelayStatusPublisher,
    ) -> Self {
        Self {
            mode,
            relays,
            relay_status: Some(relay_status),
        }
    }
    #[cfg(test)]
    pub(crate) fn local() -> Self {
        Self {
            mode: EndpointMode::LocalOnly,
            relays: RelayChoice::Default,
            relay_status: None,
        }
    }

    pub(crate) const fn mode(&self) -> EndpointMode {
        self.mode
    }
}

pub struct DesktopNetwork {
    config: Option<DesktopNetworkConfig>,
    content: Option<AccountContentRuntimeConfig>,
    /// SW-22: content storage did not open, so a start goes ahead without it
    /// rather than wait for it ([`Self::allow_start_without_content`]).
    start_without_content: bool,
    /// The running network started without content storage, and restarts
    /// once it opens ([`Self::runs_without_content`]).
    started_without_content: bool,
    owner: Option<DesktopNetworkOwner>,
    cleanup: CleanupLatch,
    lifecycle_generation: u64,
    full_owner_generation: u64,
    dm_history_lifecycle: tokio::sync::watch::Sender<()>,
    /// Wave R3: the next full start begins with the relays of last resort in (the rebind
    /// after they came in, `state::last_resort_rebind`); the next start attempt takes it.
    start_on_last_resort: bool,
    /// Wave R3: the same for a rebind while the custom relays' fallback had dropped them.
    start_off_custom_relays: bool,
    start_off_space_relays: Vec<hub_net::IrohRelayUrl>,
    /// Tests count the mailbox resumes an unlock drives.
    #[cfg(test)]
    mailbox_resume_runs: AtomicUsize,
}

enum DesktopNetworkOwner {
    Full(Box<AccountNetworkSupervisor>),
    Recovery {
        account_id: AccountId,
        runtime: RelationshipPublicationRuntime,
    },
    ShuttingDown {
        task: tokio::task::JoinHandle<Result<(), DesktopNetworkShutdownError>>,
        attempt: LifecycleAttempt,
    },
}

#[derive(Debug)]
struct CleanupLatchInner {
    ambiguous: AtomicBool,
    process_session: u64,
    next_event: AtomicU64,
    events: [OnceLock<DesktopNetworkLifecycleEvent>; DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY],
    first_ambiguous: OnceLock<DesktopNetworkLifecycleEvent>,
}

#[derive(Clone, Debug)]
struct CleanupLatch(Arc<CleanupLatchInner>);

impl Default for CleanupLatch {
    fn default() -> Self {
        Self::new(0)
    }
}

impl CleanupLatch {
    fn new(process_session: u64) -> Self {
        Self(Arc::new(CleanupLatchInner {
            ambiguous: AtomicBool::new(false),
            process_session,
            next_event: AtomicU64::new(0),
            events: std::array::from_fn(|_| OnceLock::new()),
            first_ambiguous: OnceLock::new(),
        }))
    }

    fn is_ambiguous(&self) -> bool {
        self.0.ambiguous.load(Ordering::Acquire)
    }

    fn require_clear(&self) -> Result<(), AccountNetworkSupervisorError> {
        if self.is_ambiguous() {
            Err(AccountNetworkSupervisorError::CleanupAmbiguous)
        } else {
            Ok(())
        }
    }

    fn record(&self, mut event: DesktopNetworkLifecycleEvent, disposition: CleanupDisposition) {
        let first_ambiguous = matches!(disposition, CleanupDisposition::Ambiguous)
            && !self.0.ambiguous.swap(true, Ordering::AcqRel);
        let sequence = self.0.next_event.fetch_add(1, Ordering::AcqRel) + 1;
        event.event_sequence = sequence;
        event.relative_monotonic_bucket = sequence;
        event.transition_id = sequence;
        event.desktop_session_ordinal = self.0.process_session;
        event.first_ambiguous = first_ambiguous;
        if first_ambiguous {
            let _ = self.0.first_ambiguous.set(event.clone());
        }
        if let Some(slot) = self.0.events.get((sequence - 1) as usize) {
            let _ = slot.set(event);
        }
    }

    fn snapshot(&self) -> DesktopNetworkLifecycleTraceSnapshot {
        let total = self.0.next_event.load(Ordering::Acquire);
        DesktopNetworkLifecycleTraceSnapshot {
            capacity: DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY as u16,
            dropped: total.saturating_sub(DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY as u64),
            first_ambiguous: self.0.first_ambiguous.get().cloned(),
            events: self
                .0
                .events
                .iter()
                .filter_map(|slot| slot.get().cloned())
                .collect(),
        }
    }
}

struct CleanupAttemptGuard {
    cleanup: CleanupLatch,
    completed: bool,
    attempt: LifecycleAttempt,
}

#[derive(Clone, Copy)]
struct LifecycleAttempt {
    network_generation: u64,
    account_state: &'static str,
    owner_before: &'static str,
    operation: &'static str,
}

impl CleanupAttemptGuard {
    fn new(cleanup: &CleanupLatch, attempt: LifecycleAttempt) -> Self {
        Self {
            cleanup: cleanup.clone(),
            completed: false,
            attempt,
        }
    }

    fn complete(mut self, disposition: CleanupDisposition) {
        let primary_outcome = if matches!(disposition, CleanupDisposition::ProvenClean) {
            "completed"
        } else {
            "failed"
        };
        self.record(
            primary_outcome,
            disposition,
            None,
            "not_applicable",
            false,
            self.attempt.owner_before,
        );
        self.completed = true;
    }

    fn complete_observed(
        mut self,
        primary_outcome: &'static str,
        disposition: CleanupDisposition,
        child_runtime: Option<&'static str>,
        join_outcome: &'static str,
        owner_after: &'static str,
    ) {
        self.record(
            primary_outcome,
            disposition,
            child_runtime,
            join_outcome,
            false,
            owner_after,
        );
        self.completed = true;
    }

    fn complete_start(
        mut self,
        result: &Result<AccountNetworkSupervisor, AccountNetworkSupervisorError>,
    ) {
        let disposition = supervisor_result_disposition(result);
        let (primary_outcome, child_runtime) = match result {
            Ok(_) => ("completed", None),
            Err(error) => (
                error.primary_failure_code(),
                error.cleanup_child_runtime().map(|child| child.as_code()),
            ),
        };
        self.record(
            primary_outcome,
            disposition,
            child_runtime,
            if child_runtime.is_some() {
                "failed"
            } else {
                "not_applicable"
            },
            false,
            if result.is_ok() { "full" } else { "stopped" },
        );
        self.completed = true;
    }

    fn record(
        &self,
        primary_outcome: &'static str,
        disposition: CleanupDisposition,
        child_runtime: Option<&'static str>,
        join_outcome: &'static str,
        caller_cancelled: bool,
        owner_after: &'static str,
    ) {
        self.cleanup.record(
            lifecycle_event(
                self.attempt,
                primary_outcome,
                disposition,
                "guard_complete",
                child_runtime,
                join_outcome,
                caller_cancelled,
                owner_after,
            ),
            disposition,
        );
    }
}

impl Drop for CleanupAttemptGuard {
    fn drop(&mut self) {
        if !self.completed {
            let panicking = std::thread::panicking();
            self.cleanup.record(
                lifecycle_event(
                    self.attempt,
                    if panicking {
                        "unwind"
                    } else {
                        "caller_cancelled"
                    },
                    CleanupDisposition::Ambiguous,
                    "guard_drop",
                    None,
                    "not_observed",
                    !panicking,
                    self.attempt.owner_before,
                ),
                CleanupDisposition::Ambiguous,
            );
        }
    }
}

// Keep each lifecycle outcome explicit; grouping fields would obscure their trace positions.
#[allow(clippy::too_many_arguments)]
fn lifecycle_event(
    attempt: LifecycleAttempt,
    primary_outcome: &'static str,
    disposition: CleanupDisposition,
    cleanup_writer: &'static str,
    child_runtime: Option<&'static str>,
    join_outcome: &'static str,
    caller_cancelled: bool,
    owner_after: &'static str,
) -> DesktopNetworkLifecycleEvent {
    DesktopNetworkLifecycleEvent {
        event_sequence: 0,
        relative_monotonic_bucket: 0,
        desktop_session_ordinal: 0,
        network_generation: attempt.network_generation,
        transition_id: 0,
        account_state: attempt.account_state,
        owner_before: attempt.owner_before,
        operation: attempt.operation,
        primary_outcome,
        cleanup_disposition: cleanup_disposition_code(disposition),
        cleanup_writer,
        child_runtime,
        join_outcome,
        caller_cancelled,
        owner_after,
        first_ambiguous: false,
    }
}

const fn cleanup_disposition_code(disposition: CleanupDisposition) -> &'static str {
    match disposition {
        CleanupDisposition::ProvenClean => "proven_clean",
        CleanupDisposition::Ambiguous => "ambiguous",
    }
}

impl DesktopNetwork {
    pub(crate) fn push_network(&self) -> Option<hub_app::push_registration::PushNetwork> {
        self.full_supervisor()?.push_network()
    }
    pub fn new(config: Option<DesktopNetworkConfig>, process_session: u64) -> Self {
        Self {
            config,
            content: None,
            start_without_content: false,
            started_without_content: false,
            owner: None,
            cleanup: CleanupLatch::new(process_session),
            lifecycle_generation: 0,
            full_owner_generation: 0,
            dm_history_lifecycle: tokio::sync::watch::channel(()).0,
            start_on_last_resort: false,
            start_off_custom_relays: false,
            start_off_space_relays: Vec::new(),
            #[cfg(test)]
            mailbox_resume_runs: AtomicUsize::new(0),
        }
    }

    /// Runs the foreground mailbox pass for a password unlock that opened the
    /// root; `false` while no full network runs, so the caller keeps the root
    /// for the start that follows (`ensure_running` runs the same pass).
    pub(crate) async fn resume_mailbox_setup(&self) -> bool {
        let Some(supervisor) = self.full_supervisor() else {
            return false;
        };
        supervisor.resume_mailbox_setup().await;
        #[cfg(test)]
        self.mailbox_resume_runs.fetch_add(1, Ordering::AcqRel);
        true
    }

    /// Tests: how many unlock-driven mailbox resumes this network ran.
    #[cfg(test)]
    pub(crate) fn mailbox_resume_runs(&self) -> usize {
        self.mailbox_resume_runs.load(Ordering::Acquire)
    }

    pub(crate) fn configure(&mut self, config: DesktopNetworkConfig) {
        debug_assert!(self.owner.is_none(), "cannot reconfigure a running network");
        self.config = Some(config);
    }

    /// Replaces the relays the account endpoint uses (plan slice N1). Read
    /// only when a full network starts, so it applies at the next start;
    /// [`Self::restart`] applies it to a running one. Nothing for an
    /// unconfigured network.
    pub(crate) fn set_relay_choice(&mut self, relays: RelayChoice) {
        if let Some(config) = self.config.as_mut() {
            config.relays = relays;
        }
    }

    /// Applied by the existing restart path, never mutates a live endpoint in place.
    /// The mode the next start binds in. A mode without the DHT (privacy mode, R7-1) stops
    /// the process's node at once: the running network keeps no DHT traffic until its restart.
    pub(crate) fn set_connection_mode(&mut self, mode: EndpointMode) {
        if !hub_net::dht::allowed(mode) {
            hub_net::dht::uninstall();
        }
        if let Some(config) = self.config.as_mut() {
            config.mode = mode;
        }
    }

    /// Wave R3: the next full start begins with the relays of last resort in, and the
    /// starts after it as usual. Nothing for an unconfigured network.
    pub(crate) fn start_next_on_last_resort(&mut self) {
        self.start_on_last_resort = true;
    }

    /// Wave R3: the next full start keeps the account endpoint off the custom relays the
    /// fallback dropped, until one connects again; the starts after it as usual.
    pub(crate) fn start_next_off_custom_relays(&mut self) {
        self.start_off_custom_relays = true;
    }

    pub(crate) fn start_next_off_preferred_relays(&mut self, space: Vec<hub_net::IrohRelayUrl>) {
        self.start_off_custom_relays = true;
        self.start_off_space_relays = space;
    }

    pub fn install_content_runtime(&mut self, content: AccountContentRuntimeConfig) {
        self.content = Some(content);
        self.start_without_content = false;
    }

    /// SW-22: content storage did not open; the network starts without it
    /// (no content served or fetched) instead of not at all.
    pub fn allow_start_without_content(&mut self) {
        self.start_without_content = true;
    }

    #[cfg(test)]
    pub fn has_content_runtime(&self) -> bool {
        self.content.is_some()
    }

    /// Whether the running network started without content storage.
    pub fn runs_without_content(&self) -> bool {
        self.is_running() && self.started_without_content
    }

    pub const fn is_configured(&self) -> bool {
        self.config.is_some()
    }

    pub fn endpoint_mode(&self) -> EndpointMode {
        self.config
            .as_ref()
            .map_or(EndpointMode::Public, |config| config.mode)
    }

    pub(crate) fn restore_bootstrap_config(&self) -> Option<EndpointMode> {
        self.config.as_ref().map(|config| config.mode)
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.owner.as_ref(),
            Some(DesktopNetworkOwner::Full(supervisor)) if supervisor.identity().is_some()
        )
    }

    /// Whether [`Self::refresh_after_mutation`] starts or recovers the runtime.
    /// Only then is the network starting: refreshing a running one reconciles
    /// its routes and never takes it down, and a refresh of a recovering or
    /// stopping owner is refused at once.
    pub fn refresh_starts_runtime(&self) -> bool {
        match self.owner.as_ref() {
            None => true,
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.identity().is_none(),
            Some(
                DesktopNetworkOwner::Recovery { .. } | DesktopNetworkOwner::ShuttingDown { .. },
            ) => false,
        }
    }

    pub fn ensure_recovery_running(
        &mut self,
        app: Arc<HubApp>,
        account_id: AccountId,
    ) -> Result<
        tokio::sync::watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
        DesktopRecoveryNetworkError,
    > {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => {
                return Err(DesktopRecoveryNetworkError::FullNetworkActive);
            }
            Some(DesktopNetworkOwner::Recovery {
                account_id: active_account,
                runtime,
            }) if *active_account == account_id => {
                runtime.wake()?;
                return Ok(runtime.subscribe());
            }
            Some(DesktopNetworkOwner::Recovery { .. }) => {
                return Err(DesktopRecoveryNetworkError::AccountMismatch);
            }
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => {
                return Err(DesktopRecoveryNetworkError::ShuttingDown);
            }
            None => {}
        }

        if self.cleanup.is_ambiguous() {
            return Err(DesktopRecoveryNetworkError::CleanupAmbiguous);
        }

        // AP-4: no network runs while the account recovers.
        let runtime = RelationshipPublicationRuntime::spawn_without_network(
            app,
            account_id,
            RelationshipPublicationRuntimeConfig::default(),
        )?;
        let snapshots = runtime.subscribe();
        self.owner = Some(DesktopNetworkOwner::Recovery {
            account_id,
            runtime,
        });
        self.notify_dm_history_lifecycle();
        Ok(snapshots)
    }

    pub fn take_recovery(
        &mut self,
        account_id: AccountId,
    ) -> Result<Option<DetachedRecoveryRuntime>, DesktopRecoveryNetworkError> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => {
                return Err(DesktopRecoveryNetworkError::FullNetworkActive);
            }
            Some(DesktopNetworkOwner::Recovery {
                account_id: active_account,
                ..
            }) if *active_account != account_id => {
                return Err(DesktopRecoveryNetworkError::AccountMismatch);
            }
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => {
                return Err(DesktopRecoveryNetworkError::ShuttingDown);
            }
            _ => {}
        }
        if self.owner.is_some() {
            self.notify_dm_history_lifecycle();
        }
        Ok(match self.owner.take() {
            Some(DesktopNetworkOwner::Recovery { runtime, .. }) => Some(DetachedRecoveryRuntime {
                runtime: Some(runtime),
                cleanup: self.cleanup.clone(),
                attempt: LifecycleAttempt {
                    network_generation: self.lifecycle_generation,
                    account_state: "recovering",
                    owner_before: "recovery",
                    operation: "detached_recovery_shutdown",
                },
            }),
            None => None,
            Some(DesktopNetworkOwner::Full(_)) => unreachable!("full owner checked above"),
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => {
                unreachable!("shutdown owner checked above")
            }
        })
    }

    pub fn recovery_account_id(&self) -> Option<AccountId> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Recovery { account_id, .. }) => Some(*account_id),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn owner_kind(&self) -> Option<&'static str> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => Some("full"),
            Some(DesktopNetworkOwner::Recovery { .. }) => Some("recovery"),
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => Some("shutting_down"),
            None => None,
        }
    }

    #[cfg(test)]
    pub fn authority_checkpoint(&self) -> Option<(hub_core::ids::ManifestId, u64)> {
        let DesktopNetworkOwner::Full(supervisor) = self.owner.as_ref()? else {
            return None;
        };
        Some((
            supervisor.authority_manifest_id()?,
            supervisor.restart_count(),
        ))
    }

    #[cfg(all(test, windows))]
    pub fn full_owner_generation(&self) -> Option<u64> {
        let DesktopNetworkOwner::Full(_) = self.owner.as_ref()? else {
            return None;
        };
        Some(self.full_owner_generation)
    }

    pub(crate) fn set_lifecycle_generation(&mut self, generation: u64) {
        self.lifecycle_generation = generation;
    }

    pub fn route_report(&self) -> Option<hub_app::AccountNetworkRouteReport> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.route_report(),
            _ => None,
        }
    }

    /// What the running endpoint already knows of `relays` under `choice`, read from cached
    /// statuses and monitors alone, never dialing: every relay is address only while the
    /// local-only network or no full network runs.
    pub(crate) fn relay_states(
        &self,
        choice: &RelayChoice,
        relays: &[IrohRelayUrl],
    ) -> Vec<RelayReading> {
        let address_only = || {
            relays
                .iter()
                .cloned()
                .map(RelayReading::address_only)
                .collect()
        };
        if self.endpoint_mode() == EndpointMode::LocalOnly {
            return address_only();
        }
        match self.full_supervisor() {
            Some(supervisor) => supervisor.relay_states(choice, relays),
            None => address_only(),
        }
    }

    pub fn account_sync_snapshot(&self) -> Option<AccountSyncRuntimeSnapshot> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.account_sync_snapshot(),
            _ => None,
        }
    }

    /// The mailbox's latest receive opportunity, content-free.
    pub fn mailbox_poll_snapshot(&self) -> Option<hub_app::MailboxPollRuntimeSnapshot> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.mailbox_poll_snapshot(),
            _ => None,
        }
    }

    /// R-STORE-8: the optional subsystems the running full network runs
    /// without; empty without one.
    pub fn degraded_subsystems(&self) -> Vec<hub_app::AccountNetworkDegradation> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.degraded_subsystems(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn dm_history_snapshot(&self) -> Option<hub_app::DmHistoryRuntimeSnapshot> {
        self.full_supervisor()?.dm_history_snapshot()
    }

    pub(crate) fn dm_typing_sender(&self) -> Option<hub_app::DmTypingSender> {
        self.full_supervisor()?.dm_typing_sender()
    }

    pub(crate) fn dm_poke_sender(&self) -> Option<hub_app::DmPokeSender> {
        self.full_supervisor()?.dm_poke_sender()
    }

    pub(crate) fn subscribe_dm_history(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<hub_app::DmHistoryRuntimeSnapshot>> {
        self.full_supervisor()?.subscribe_dm_history()
    }

    pub(crate) fn subscribe_dm_history_lifecycle(&self) -> tokio::sync::watch::Receiver<()> {
        self.dm_history_lifecycle.subscribe()
    }

    fn notify_dm_history_lifecycle(&self) {
        self.dm_history_lifecycle.send_replace(());
    }

    pub fn diagnostic_snapshot(&self) -> DesktopNetworkDiagnosticSnapshot {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => DesktopNetworkDiagnosticSnapshot {
                network_owner: "full",
                routes: supervisor.route_report(),
                delivery: supervisor.delivery_retry_snapshot(),
                last_refresh_failure: supervisor.last_refresh_failure(),
                lifecycle: self.cleanup.snapshot(),
            },
            Some(DesktopNetworkOwner::Recovery { .. }) => DesktopNetworkDiagnosticSnapshot {
                network_owner: "recovery",
                lifecycle: self.cleanup.snapshot(),
                ..DesktopNetworkDiagnosticSnapshot::default()
            },
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => DesktopNetworkDiagnosticSnapshot {
                network_owner: "shutting_down",
                lifecycle: self.cleanup.snapshot(),
                ..DesktopNetworkDiagnosticSnapshot::default()
            },
            None => DesktopNetworkDiagnosticSnapshot {
                network_owner: "stopped",
                lifecycle: self.cleanup.snapshot(),
                ..DesktopNetworkDiagnosticSnapshot::default()
            },
        }
    }

    pub async fn ensure_running(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        self.ensure_running_inner(app, None).await
    }

    pub async fn ensure_running_for_session(
        &mut self,
        app: Arc<HubApp>,
        session: u64,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        self.ensure_running_inner(app, Some(session)).await
    }

    async fn ensure_running_inner(
        &mut self,
        app: Arc<HubApp>,
        session: Option<u64>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        if let Some(session) = session {
            self.lifecycle_generation = session;
        }
        // Taken by this attempt: only the start right after the rebind begins on the last
        // resort.
        let start_on_last_resort = std::mem::take(&mut self.start_on_last_resort);
        let start_off_custom_relays = std::mem::take(&mut self.start_off_custom_relays);
        let start_off_space_relays = std::mem::take(&mut self.start_off_space_relays);
        let Some(config) = self.config.as_ref() else {
            return Ok(false);
        };

        let replacement_needed = match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.identity().is_none(),
            None => true,
            Some(
                DesktopNetworkOwner::Recovery { .. } | DesktopNetworkOwner::ShuttingDown { .. },
            ) => false,
        };
        if replacement_needed {
            self.cleanup.require_clear()?;
        }

        match self.owner.as_mut() {
            Some(DesktopNetworkOwner::Full(supervisor)) if supervisor.identity().is_some() => {
                Ok(true)
            }
            Some(DesktopNetworkOwner::Full(supervisor)) => {
                let guard = CleanupAttemptGuard::new(
                    &self.cleanup,
                    LifecycleAttempt {
                        network_generation: self.lifecycle_generation,
                        account_state: "ready",
                        owner_before: "full",
                        operation: "full_recover",
                    },
                );
                let result = Box::pin(supervisor.recover()).await;
                guard.complete(supervisor_result_disposition(&result));
                self.notify_dm_history_lifecycle();
                result?;
                Ok(true)
            }
            Some(DesktopNetworkOwner::Recovery { .. }) => {
                Err(AccountNetworkSupervisorError::Stopped)
            }
            Some(DesktopNetworkOwner::ShuttingDown { .. }) => {
                Err(AccountNetworkSupervisorError::Stopped)
            }
            None => {
                let content = match self.content.clone() {
                    Some(content) => Some(content),
                    // SW-22: content storage did not open; the rest runs.
                    None if self.start_without_content => None,
                    None => return Err(AccountNetworkSupervisorError::Stopped),
                };
                // R2-04: a lazy start (the join preview, scoped and short-code commands) never
                // brings back the network a revocation stopped.
                if local_device_revoked(&app) {
                    return Err(AccountNetworkSupervisorError::Stopped);
                }
                #[cfg(test)]
                if !run_before_full_network_start_hook(&app, session)? {
                    return Err(AccountNetworkSupervisorError::Stopped);
                }
                let attempted_generation = self
                    .full_owner_generation
                    .checked_add(1)
                    .expect("desktop network generation overflow");
                let guard = CleanupAttemptGuard::new(
                    &self.cleanup,
                    LifecycleAttempt {
                        network_generation: self.lifecycle_generation,
                        account_state: "ready",
                        owner_before: "stopped",
                        operation: "full_start",
                    },
                );
                // Wave R1: discovery's DHT fallback, for the public network only; privacy mode
                // sends nothing to the DHT (R7-1).
                if hub_net::dht::allowed(config.mode) {
                    ensure_dht(app.data_dir());
                } else {
                    hub_net::dht::uninstall();
                }
                let without_content = content.is_none();
                let runtime_config = AccountNetworkRuntimeConfig {
                    relays: config.relays.clone(),
                    relay_status: config.relay_status.clone(),
                    start_on_last_resort,
                    start_off_custom_relays,
                    start_off_space_relays,
                    ..AccountNetworkRuntimeConfig::default()
                };
                let result = match content {
                    Some(content) => {
                        Box::pin(AccountNetworkSupervisor::start_with_content(
                            app,
                            config.mode,
                            runtime_config,
                            content,
                        ))
                        .await
                    }
                    None => {
                        Box::pin(AccountNetworkSupervisor::start_with_config(
                            app,
                            config.mode,
                            runtime_config,
                        ))
                        .await
                    }
                };
                guard.complete_start(&result);
                let supervisor = result?;
                // A password unlock before this start left its root open for
                // the mailbox pass; run it here and release that hold. The
                // mailbox pass owns a large future of its own, so keep it off
                // this shared lifecycle future's stack.
                Box::pin(supervisor.resume_mailbox_setup()).await;
                #[cfg(test)]
                self.mailbox_resume_runs.fetch_add(1, Ordering::AcqRel);
                self.started_without_content = without_content;
                self.full_owner_generation = attempted_generation;
                self.owner = Some(DesktopNetworkOwner::Full(Box::new(supervisor)));
                self.notify_dm_history_lifecycle();
                Ok(true)
            }
        }
    }

    pub async fn refresh_after_mutation(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        let lifecycle_generation = self.lifecycle_generation;
        let Some(owner) = self.owner.as_mut() else {
            return self.ensure_running(app).await;
        };
        if matches!(owner, DesktopNetworkOwner::Full(supervisor) if supervisor.identity().is_none())
        {
            self.cleanup.require_clear()?;
        }
        let DesktopNetworkOwner::Full(supervisor) = owner else {
            return Err(AccountNetworkSupervisorError::Stopped);
        };
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "refresh_after_mutation",
            },
        );
        let result = if supervisor.identity().is_none() {
            Box::pin(supervisor.recover()).await.map(|_| ())
        } else {
            Box::pin(supervisor.refresh_after_mutation())
                .await
                .map(|_: AccountNetworkRefresh| ())
        };
        guard.complete(supervisor_result_disposition(&result));
        self.notify_dm_history_lifecycle();
        result?;
        Ok(true)
    }

    /// #79: opens the one `hubjoin:` code on the running account endpoint.
    pub async fn open_pairing_invitation(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<hub_app::OpenPairingInvitation, DesktopPairingNetworkError> {
        if !self.ensure_running(app).await? || self.full_supervisor().is_none() {
            return Err(DesktopPairingNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "show_pairing_code",
            },
        );
        let supervisor = self
            .full_supervisor_mut()
            .expect("pairing invitation supervisor was checked above");
        let opened = Box::pin(supervisor.open_pairing_invitation()).await;
        guard.complete(CleanupDisposition::ProvenClean);
        opened.map_err(Into::into)
    }

    /// UX-2: where this account's pairing short codes go; see
    /// [`hub_app::AccountNetworkSupervisor::pairing_short_code_registry`].
    pub fn pairing_short_code_registry(
        &mut self,
    ) -> Option<Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>> {
        self.full_supervisor_mut()?.pairing_short_code_registry()
    }

    /// Prepares one pairing approval through C1 and the words. The caller drops the network and
    /// transition locks before it waits for the person.
    pub async fn begin_pairing_approval(
        &mut self,
        app: Arc<HubApp>,
        qr: &PairingQrPayload,
        origin: hub_app::PairingOrigin,
    ) -> Result<BegunAccountPairingApproval, DesktopPairingNetworkError> {
        if !self.ensure_running(app).await? || self.full_supervisor().is_none() {
            return Err(DesktopPairingNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "approve_pairing_begin",
            },
        );
        let supervisor = self
            .full_supervisor_mut()
            .expect("pairing approval supervisor was checked above");
        let begun = Box::pin(supervisor.begin_pairing_approval(qr, origin)).await;
        let disposition = begun
            .as_ref()
            .err()
            .map_or(CleanupDisposition::ProvenClean, pairing_cleanup_disposition);
        guard.complete(disposition);
        begun.map_err(Into::into)
    }

    /// Commits a confirmed comparison: everything from `request_authorization` onward.
    pub async fn finish_pairing_approval(
        &mut self,
        confirmed: ConfirmedAccountPairingApproval,
    ) -> Result<AccountPairingApprovalReport, DesktopPairingNetworkError> {
        if self.full_supervisor().is_none() {
            confirmed.abandon().await;
            return Err(DesktopPairingNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "approve_pairing_finish",
            },
        );
        let supervisor = self
            .full_supervisor_mut()
            .expect("pairing approval supervisor was checked above");
        let result = Box::pin(supervisor.finish_pairing_approval(confirmed)).await;
        let disposition = result
            .as_ref()
            .err()
            .map_or(CleanupDisposition::ProvenClean, pairing_cleanup_disposition);
        guard.complete(disposition);
        result.map_err(Into::into)
    }

    pub async fn prepare_friend_invite(
        &mut self,
        app: Arc<HubApp>,
        now_ms: u64,
    ) -> Result<AccountFriendInviteReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "prepare_friend_invite",
            },
        );
        let result = self
            .full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .prepare_friend_invite(now_ms)
            .await;
        guard.complete(friend_invite_result_disposition(&result));
        result.map_err(Into::into)
    }

    pub async fn prepare_friend_invite_if_running(
        &mut self,
        _now_ms: u64,
    ) -> Result<Option<AccountFriendInviteReport>, DesktopFriendNetworkError> {
        if !self.is_running() {
            return Ok(None);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "prepare_friend_invite_if_running",
            },
        );
        let result = self
            .full_supervisor_mut()
            .expect("running network has a full supervisor")
            .current_friend_invite()
            .await;
        guard.complete(friend_invite_result_disposition(&result));
        result.map(Some).map_err(Into::into)
    }

    pub fn running_identity(&self) -> Option<LocalIdentity> {
        self.full_supervisor()
            .and_then(|supervisor| supervisor.identity())
    }

    pub(crate) fn mailbox_endpoint(&self) -> Option<hub_net::IrohEndpoint> {
        self.full_supervisor()
            .and_then(|supervisor| supervisor.mailbox_endpoint())
    }

    /// Tells the running account endpoint that the device's network may have changed
    /// (`AccountNetworkSupervisor::network_change`); `false` while none runs.
    pub(crate) async fn network_change(&self) -> bool {
        match self.full_supervisor() {
            Some(supervisor) => supervisor.network_change().await,
            None => false,
        }
    }

    pub async fn request_friend_invite(
        &mut self,
        app: Arc<HubApp>,
        invite: FriendInvite,
        display_name: FriendDisplayName,
        work: Option<hub_app::FriendRequestWork>,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "request_friend_invite",
            },
        );
        let result = self
            .full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .request_friend_invite(invite, display_name, work, now_ms)
            .await;
        guard.complete(friend_control_result_disposition(&result));
        result.map_err(Into::into)
    }

    pub async fn accept_friend(
        &mut self,
        app: Arc<HubApp>,
        request_id: FriendRequestId,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        let guard = CleanupAttemptGuard::new(
            &self.cleanup,
            LifecycleAttempt {
                network_generation: self.lifecycle_generation,
                account_state: "ready",
                owner_before: "full",
                operation: "accept_friend",
            },
        );
        let result = self
            .full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .accept_friend(request_id, now_ms)
            .await;
        guard.complete(friend_control_result_disposition(&result));
        result.map_err(Into::into)
    }

    pub async fn retry_delivery(
        &mut self,
        app: Arc<HubApp>,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DesktopPacketNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopPacketNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopPacketNetworkError::Unconfigured)?
            .retry_delivery(peer_account, delivery_id, now_ms)
            .await
            .map_err(Into::into)
    }

    /// Stops a running full network and starts it again from the current
    /// configuration (plan slices M07i and N1: a changed mailbox or relay
    /// choice applies at a start only). The full owner's shutdown completes before the start begins,
    /// so two account runtimes never run at once, and both are traced like
    /// any other shutdown and start. `Ok(false)`, with nothing touched,
    /// without a full owner.
    pub async fn restart(&mut self, app: Arc<HubApp>) -> Result<bool, DesktopNetworkRestartError> {
        if !matches!(self.owner.as_ref(), Some(DesktopNetworkOwner::Full(_))) {
            return Ok(false);
        }
        Box::pin(self.shutdown()).await?;
        Ok(Box::pin(self.ensure_running_for_session(app, self.lifecycle_generation)).await?)
    }

    pub async fn shutdown(&mut self) -> Result<bool, DesktopNetworkShutdownError> {
        let Some(owner) = self.owner.as_ref() else {
            return Ok(false);
        };
        if !matches!(owner, DesktopNetworkOwner::ShuttingDown { .. }) {
            let attempt = match owner {
                DesktopNetworkOwner::Full(_) => LifecycleAttempt {
                    network_generation: self.lifecycle_generation,
                    account_state: "ready",
                    owner_before: "full",
                    operation: "full_shutdown",
                },
                DesktopNetworkOwner::Recovery { .. } => LifecycleAttempt {
                    network_generation: self.lifecycle_generation,
                    account_state: "recovering",
                    owner_before: "recovery",
                    operation: "recovery_shutdown",
                },
                DesktopNetworkOwner::ShuttingDown { .. } => {
                    unreachable!("shutdown owner was checked")
                }
            };
            let owner = self.owner.take().expect("network owner was checked");
            let task = tokio::spawn(async move {
                match owner {
                    DesktopNetworkOwner::Full(supervisor) => {
                        supervisor.shutdown().await.map_err(Into::into)
                    }
                    DesktopNetworkOwner::Recovery { runtime, .. } => {
                        runtime.shutdown().await.map_err(Into::into)
                    }
                    DesktopNetworkOwner::ShuttingDown { .. } => {
                        unreachable!("shutdown task cannot contain another shutdown task")
                    }
                }
            });
            self.owner = Some(DesktopNetworkOwner::ShuttingDown { task, attempt });
            self.notify_dm_history_lifecycle();
        }
        let (result, attempt) = match self.owner.as_mut() {
            Some(DesktopNetworkOwner::ShuttingDown { task, attempt }) => (
                task.await
                    .map_err(DesktopNetworkShutdownError::Join)
                    .and_then(std::convert::identity),
                *attempt,
            ),
            _ => unreachable!("network owner must be a shutdown task"),
        };
        self.owner = None;
        self.notify_dm_history_lifecycle();
        let disposition = result.as_ref().err().map_or(
            CleanupDisposition::ProvenClean,
            DesktopNetworkShutdownError::cleanup_disposition,
        );
        self.cleanup.record(
            lifecycle_event(
                attempt,
                shutdown_primary_outcome(&result),
                disposition,
                "desktop_shutdown_result",
                shutdown_child_runtime(&result),
                shutdown_join_outcome(&result),
                false,
                "stopped",
            ),
            disposition,
        );
        result?;
        Ok(true)
    }

    fn full_supervisor(&self) -> Option<&AccountNetworkSupervisor> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => Some(supervisor),
            _ => None,
        }
    }

    fn full_supervisor_mut(&mut self) -> Option<&mut AccountNetworkSupervisor> {
        match self.owner.as_mut() {
            Some(DesktopNetworkOwner::Full(supervisor)) => Some(supervisor),
            _ => None,
        }
    }
}

pub struct DetachedRecoveryRuntime {
    runtime: Option<RelationshipPublicationRuntime>,
    cleanup: CleanupLatch,
    attempt: LifecycleAttempt,
}

impl DetachedRecoveryRuntime {
    pub async fn shutdown(mut self) -> Result<(), RelationshipPublicationRuntimeError> {
        let runtime = self
            .runtime
            .take()
            .expect("detached recovery runtime is present");
        let guard = CleanupAttemptGuard::new(&self.cleanup, self.attempt);
        let result = runtime.shutdown().await;
        let disposition = if result.is_ok() {
            CleanupDisposition::ProvenClean
        } else {
            CleanupDisposition::Ambiguous
        };
        guard.complete_observed(
            if result.is_ok() {
                "completed"
            } else {
                "relationship_publication_shutdown_failed"
            },
            disposition,
            result.as_ref().err().map(|_| "relationship_publication"),
            if result.is_ok() {
                "completed"
            } else {
                "failed"
            },
            "stopped",
        );
        result
    }
}

impl Drop for DetachedRecoveryRuntime {
    fn drop(&mut self) {
        if self.runtime.is_some() {
            let attempt = LifecycleAttempt {
                operation: "detached_recovery_drop",
                ..self.attempt
            };
            self.cleanup.record(
                lifecycle_event(
                    attempt,
                    "caller_cancelled",
                    CleanupDisposition::Ambiguous,
                    "detached_recovery_drop",
                    Some("relationship_publication"),
                    "not_observed",
                    true,
                    "stopped",
                ),
                CleanupDisposition::Ambiguous,
            );
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopRecoveryNetworkError {
    #[error("full account network is active during relationship recovery")]
    FullNetworkActive,
    #[error("relationship recovery belongs to another account")]
    AccountMismatch,
    #[error("desktop network owner is shutting down")]
    ShuttingDown,
    #[error("a previous network owner did not prove clean shutdown")]
    CleanupAmbiguous,
    #[error(transparent)]
    Runtime(#[from] RelationshipPublicationRuntimeError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopNetworkShutdownError {
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Recovery(#[from] RelationshipPublicationRuntimeError),
    #[error("desktop network shutdown task failed: {0}")]
    Join(tokio::task::JoinError),
}

/// Why [`DesktopNetwork::restart`] left the network stopped: its shutdown or
/// its start failed.
#[derive(Debug, thiserror::Error)]
pub enum DesktopNetworkRestartError {
    #[error(transparent)]
    Shutdown(#[from] DesktopNetworkShutdownError),
    #[error(transparent)]
    Start(#[from] AccountNetworkSupervisorError),
}

impl DesktopNetworkShutdownError {
    fn cleanup_disposition(&self) -> CleanupDisposition {
        match self {
            Self::Supervisor(error) => error.cleanup_disposition(),
            Self::Recovery(_) | Self::Join(_) => CleanupDisposition::Ambiguous,
        }
    }
}

fn shutdown_primary_outcome(result: &Result<(), DesktopNetworkShutdownError>) -> &'static str {
    match result {
        Ok(()) => "completed",
        Err(DesktopNetworkShutdownError::Supervisor(error)) => error.primary_failure_code(),
        Err(DesktopNetworkShutdownError::Recovery(_)) => "relationship_publication_shutdown_failed",
        Err(DesktopNetworkShutdownError::Join(_)) => "join_error",
    }
}

fn shutdown_child_runtime(
    result: &Result<(), DesktopNetworkShutdownError>,
) -> Option<&'static str> {
    match result {
        Err(DesktopNetworkShutdownError::Supervisor(error)) => {
            error.cleanup_child_runtime().map(|child| child.as_code())
        }
        Err(DesktopNetworkShutdownError::Recovery(_)) => Some("relationship_publication"),
        Ok(()) | Err(DesktopNetworkShutdownError::Join(_)) => None,
    }
}

fn shutdown_join_outcome(result: &Result<(), DesktopNetworkShutdownError>) -> &'static str {
    match result {
        Err(DesktopNetworkShutdownError::Join(_)) => "failed",
        Ok(())
        | Err(DesktopNetworkShutdownError::Supervisor(_))
        | Err(DesktopNetworkShutdownError::Recovery(_)) => "completed",
    }
}

fn pairing_cleanup_disposition(error: &AccountPairingApprovalError) -> CleanupDisposition {
    match error {
        AccountPairingApprovalError::Network(error) => error.cleanup_disposition(),
        AccountPairingApprovalError::AccountStateRefreshFailed(error) => {
            error.as_ref().cleanup_disposition()
        }
        AccountPairingApprovalError::AuthorizationRefreshFailed { refresh, .. }
        | AccountPairingApprovalError::ActivationRefreshFailed { refresh, .. } => {
            refresh.cleanup_disposition()
        }
        AccountPairingApprovalError::AccountNotInitialized
        | AccountPairingApprovalError::NetworkNotReady(_)
        | AccountPairingApprovalError::ClockUnavailable
        | AccountPairingApprovalError::ClockOverflow
        | AccountPairingApprovalError::RootUnlock(_)
        | AccountPairingApprovalError::Activation(_)
        | AccountPairingApprovalError::PairingRuntime(_)
        | AccountPairingApprovalError::LocalHubCard(_)
        | AccountPairingApprovalError::PairingClient(_)
        | AccountPairingApprovalError::Approval(_)
        | AccountPairingApprovalError::Comparison(_)
        | AccountPairingApprovalError::Invitation(_)
        | AccountPairingApprovalError::Crypto(_) => CleanupDisposition::ProvenClean,
        AccountPairingApprovalError::BlockingTask {
            stage,
            task,
            reconciled,
        } => {
            if task.is_cancelled()
                || *reconciled
                || matches!(
                    stage,
                    hub_app::PairingBlockingStage::RootAuthorizationPreparation
                        | hub_app::PairingBlockingStage::BootstrapPreparation
                )
            {
                CleanupDisposition::ProvenClean
            } else {
                CleanupDisposition::Ambiguous
            }
        }
        AccountPairingApprovalError::BlockingTaskRefreshFailed { .. }
        | AccountPairingApprovalError::PairingAndWithdrawal { .. } => CleanupDisposition::Ambiguous,
    }
}

fn supervisor_result_disposition<T>(
    result: &Result<T, AccountNetworkSupervisorError>,
) -> CleanupDisposition {
    result.as_ref().err().map_or(
        CleanupDisposition::ProvenClean,
        AccountNetworkSupervisorError::cleanup_disposition,
    )
}

fn friend_invite_result_disposition(
    result: &Result<AccountFriendInviteReport, AccountFriendControlError>,
) -> CleanupDisposition {
    match result {
        Ok(report) => report.network_refresh.cleanup_disposition(),
        Err(error) => error.cleanup_disposition(),
    }
}

fn friend_control_result_disposition(
    result: &Result<AccountFriendControlReport, AccountFriendControlError>,
) -> CleanupDisposition {
    match result {
        Ok(report) => report.network_refresh.cleanup_disposition(),
        Err(error) => error.cleanup_disposition(),
    }
}

#[cfg(test)]
type BeforeFullNetworkStartHook =
    Result<Box<dyn FnOnce() -> bool + Send + 'static>, AccountNetworkSupervisorError>;

#[cfg(test)]
static BEFORE_FULL_NETWORK_START_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::BTreeMap<(AccountId, u64), BeforeFullNetworkStartHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_before_full_network_start_hook(
    account_id: AccountId,
    session: u64,
    hook: Box<dyn FnOnce() -> bool + Send + 'static>,
) {
    BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .insert((account_id, session), Ok(hook));
}

#[cfg(all(test, windows))]
pub(crate) fn set_full_network_start_error(
    account_id: AccountId,
    session: u64,
    error: AccountNetworkSupervisorError,
) {
    BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .insert((account_id, session), Err(error));
}

#[cfg(test)]
pub(crate) fn clear_before_full_network_start_hook(account_id: AccountId, session: u64) {
    BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .remove(&(account_id, session));
}

/// Whether fresh root governance proves this device's own generation revoked, read without
/// activating the account. A revoked device never starts a network again, whichever path asks.
pub(crate) fn local_device_revoked(app: &HubApp) -> bool {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return false;
    };
    app.devices().list_readonly().is_ok_and(|devices| {
        devices.account_id == identity.account_id()
            && devices.devices.iter().any(|device| {
                device.is_local
                    && device.device_id == identity.device_id()
                    && device.device_generation == identity.device_generation()
                    && device.status == hub_app::DeviceAuthorityStatus::Revoked
            })
    })
}

#[cfg(test)]
fn run_before_full_network_start_hook(
    app: &HubApp,
    session: Option<u64>,
) -> Result<bool, AccountNetworkSupervisorError> {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return Ok(true);
    };
    let Some(session) = session else {
        return Ok(true);
    };
    let hook = BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .remove(&(identity.account_id(), session));
    match hook {
        Some(Ok(hook)) => Ok(hook()),
        Some(Err(error)) => Err(error),
        None => Ok(true),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopNetworkConfigError {
    #[error(transparent)]
    MailboxRoute(#[from] hub_app::LocalHubCardError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopPairingNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Approval(#[from] AccountPairingApprovalError),
    #[error(transparent)]
    Invitation(#[from] hub_app::PairingInvitationError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopFriendNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Friend(#[from] AccountFriendControlError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopPacketNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Packet(#[from] AccountPacketError),
}

/// ADR 0055 plan slice S7b1a.
#[derive(Debug, thiserror::Error)]
pub enum DesktopScopedInviteRedemptionNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Redemption(#[from] ScopedInviteRedemptionError),
}

/// The file the process's DHT node keeps its routing table's nodes in.
const DHT_NODE_CACHE_FILE: &str = "dht-nodes.txt";

/// Installs the process's DHT node (`hub_net::dht`) unless one is: the public network's address
/// lookup and short codes use it beside our pkarr servers. A node that does not start is logged
/// and leaves discovery to the pkarr servers.
fn ensure_dht(data_dir: &std::path::Path) {
    let settings = hub_net::dht::DhtSettings {
        bootstrap: None,
        node_cache: Some(data_dir.join(DHT_NODE_CACHE_FILE)),
        bind_address: None,
    }
    .for_process();
    if let Err(error) = hub_net::dht::install(&settings) {
        eprintln!("Hub desktop DHT did not start, pkarr servers only: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_network_command_futures_are_bounded_without_polling() {
        fn future_bytes<F: std::future::Future>(_: impl FnOnce() -> F) -> usize {
            // Inspect the concrete future type without constructing or polling it.
            std::mem::size_of::<F>()
        }
        fn argument_future_bytes<A, F: std::future::Future>(_: impl FnOnce(A) -> F) -> usize {
            std::mem::size_of::<F>()
        }

        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let mut network = DesktopNetwork::new(Some(DesktopNetworkConfig::local()), 0);
        let state_directory = tempfile::tempdir().unwrap();
        let state = crate::state::DesktopState::open(Some(state_directory.path())).unwrap();
        const LIFECYCLE_BUDGET: usize = 8 * 1024;
        const DESKTOP_BUDGET: usize = 16 * 1024;
        let measurements = [
            (
                "ensure_running",
                future_bytes(|| network.ensure_running(Arc::clone(&app))),
                LIFECYCLE_BUDGET,
            ),
            (
                "ensure_running_for_session",
                future_bytes(|| network.ensure_running_for_session(Arc::clone(&app), 1)),
                LIFECYCLE_BUDGET,
            ),
            (
                "refresh_after_mutation",
                future_bytes(|| network.refresh_after_mutation(Arc::clone(&app))),
                LIFECYCLE_BUDGET,
            ),
            (
                "state_prepare_friend_invite",
                future_bytes(|| state.prepare_friend_invite()),
                DESKTOP_BUDGET,
            ),
            (
                "state_start_network",
                future_bytes(|| state.start_network()),
                DESKTOP_BUDGET,
            ),
            (
                "command_prepare_friend_invite",
                argument_future_bytes(
                    |(app, state): (tauri::AppHandle, crate::account_host::Active)| {
                        crate::commands::prepare_friend_invite(app, state)
                    },
                ),
                DESKTOP_BUDGET,
            ),
        ];
        for (name, bytes, budget) in measurements {
            println!("future_size {name}={bytes} budget={budget}");
        }
        assert!(network.owner.is_none());
        assert_eq!(network.lifecycle_generation, 0);
        assert!(app.store().local_identity().unwrap().is_none());
        // These are direct future bounds, not measurements of Tauri's IPC wrappers.
        // Desktop paths also contain independent publication/mailbox work. Both
        // budgets reject the old 29–31 KiB lifecycle embedding; native crash and
        // stack safety still require the actual desktop runtime gate.
        let oversized = measurements
            .into_iter()
            .filter(|(_, bytes, budget)| bytes > budget)
            .collect::<Vec<_>>();
        assert!(
            oversized.is_empty(),
            "oversized command futures: {oversized:?}"
        );
    }

    fn test_attempt(operation: &'static str) -> LifecycleAttempt {
        LifecycleAttempt {
            network_generation: 7,
            account_state: "ready",
            owner_before: "full",
            operation,
        }
    }

    fn shutting_down_owner(
        task: tokio::task::JoinHandle<Result<(), DesktopNetworkShutdownError>>,
        operation: &'static str,
    ) -> DesktopNetworkOwner {
        DesktopNetworkOwner::ShuttingDown {
            task,
            attempt: test_attempt(operation),
        }
    }

    #[test]
    fn diagnostic_snapshot_marks_absent_owner_stopped() {
        let network = DesktopNetwork::new(None, 0);
        assert_eq!(network.diagnostic_snapshot().network_owner, "stopped");
    }

    #[test]
    fn refreshing_a_stopped_network_starts_its_runtime() {
        let network = DesktopNetwork::new(None, 0);
        assert!(network.refresh_starts_runtime());
    }

    #[tokio::test]
    async fn refreshing_a_stopping_network_starts_nothing() {
        let mut network = DesktopNetwork::new(None, 0);
        network.owner = Some(shutting_down_owner(
            tokio::spawn(async { Ok(()) }),
            "full_shutdown",
        ));
        assert!(!network.refresh_starts_runtime());
    }

    #[tokio::test]
    async fn shutdown_task_survives_caller_cancellation() {
        let (release, blocked) = tokio::sync::oneshot::channel();
        let mut network = DesktopNetwork::new(None, 0);
        network.owner = Some(shutting_down_owner(
            tokio::spawn(async move {
                blocked.await.expect("shutdown release sender");
                Ok(())
            }),
            "full_shutdown",
        ));

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), network.shutdown())
                .await
                .is_err()
        );
        assert_eq!(network.owner_kind(), Some("shutting_down"));

        release.send(()).expect("release shutdown task");
        assert!(network.shutdown().await.unwrap());
        assert_eq!(network.owner_kind(), None);
        let event = network.cleanup.snapshot().events.pop().unwrap();
        assert_eq!(event.primary_outcome, "completed");
        assert_eq!(event.cleanup_disposition, "proven_clean");
        assert_eq!(event.join_outcome, "completed");
        assert!(!event.caller_cancelled);
    }

    #[tokio::test]
    async fn shutdown_join_error_records_exact_outcome_and_stays_sticky() {
        let mut network = DesktopNetwork::new(None, 0);
        network.owner = Some(shutting_down_owner(
            tokio::spawn(async move {
                panic!("deterministic shutdown task failure");
                #[allow(unreachable_code)]
                Ok(())
            }),
            "full_shutdown",
        ));

        assert!(matches!(
            network.shutdown().await,
            Err(DesktopNetworkShutdownError::Join(_))
        ));
        assert!(network.cleanup.is_ambiguous());
        let trace = network.cleanup.snapshot();
        let event = trace.first_ambiguous.as_ref().unwrap();
        assert_eq!(event.operation, "full_shutdown");
        assert_eq!(event.primary_outcome, "join_error");
        assert_eq!(event.cleanup_writer, "desktop_shutdown_result");
        assert_eq!(event.child_runtime, None);
        assert_eq!(event.join_outcome, "failed");
        assert_eq!(event.owner_after, "stopped");
        network.cleanup.record(
            lifecycle_event(
                test_attempt("later_clean"),
                "completed",
                CleanupDisposition::ProvenClean,
                "guard_complete",
                None,
                "not_applicable",
                false,
                "full",
            ),
            CleanupDisposition::ProvenClean,
        );
        assert!(matches!(
            network.cleanup.require_clear(),
            Err(AccountNetworkSupervisorError::CleanupAmbiguous)
        ));
        assert_eq!(
            network.cleanup.snapshot().first_ambiguous,
            trace.first_ambiguous
        );
    }

    #[tokio::test]
    async fn owner_cleanup_failure_records_exact_child_and_join_outcome() {
        let mut network = DesktopNetwork::new(None, 0);
        network.owner = Some(shutting_down_owner(
            tokio::spawn(async move {
                Err(DesktopNetworkShutdownError::Supervisor(
                    AccountNetworkSupervisorError::Shutdown(Box::new(
                        hub_app::AccountNetworkRuntimeError::Shutdown {
                            child: hub_app::AccountNetworkChildRuntime::ProtocolServer,
                        },
                    )),
                ))
            }),
            "full_shutdown",
        ));

        assert!(matches!(
            network.shutdown().await,
            Err(DesktopNetworkShutdownError::Supervisor(_))
        ));
        assert!(network.cleanup.is_ambiguous());
        let event = network.cleanup.snapshot().first_ambiguous.unwrap();
        assert_eq!(event.primary_outcome, "child_shutdown");
        assert_eq!(event.child_runtime, Some("protocol_server"));
        assert_eq!(event.join_outcome, "completed");
    }

    #[test]
    fn incomplete_guard_records_exact_first_writer() {
        let cleanup = CleanupLatch::default();
        let guard = CleanupAttemptGuard::new(&cleanup, test_attempt("cancelled_operation"));
        drop(guard);

        assert!(cleanup.is_ambiguous());
        let event = cleanup.snapshot().first_ambiguous.unwrap();
        assert_eq!(event.operation, "cancelled_operation");
        assert_eq!(event.primary_outcome, "caller_cancelled");
        assert_eq!(event.cleanup_writer, "guard_drop");
        assert_eq!(event.join_outcome, "not_observed");
        assert!(event.caller_cancelled);
    }

    #[test]
    fn completed_clean_lifecycle_attempt_keeps_latch_clear() {
        let cleanup = CleanupLatch::default();
        CleanupAttemptGuard::new(&cleanup, test_attempt("clean_operation"))
            .complete(CleanupDisposition::ProvenClean);

        assert!(!cleanup.is_ambiguous());
        let event = cleanup.snapshot().events.pop().unwrap();
        assert_eq!(event.cleanup_disposition, "proven_clean");
        assert!(!event.first_ambiguous);
    }

    #[test]
    fn lifecycle_trace_is_bounded_monotonic_and_keeps_first_writer() {
        let cleanup = CleanupLatch::new(11);
        for index in 0..=DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY {
            let disposition = if index == 0 {
                CleanupDisposition::Ambiguous
            } else {
                CleanupDisposition::ProvenClean
            };
            cleanup.record(
                lifecycle_event(
                    LifecycleAttempt {
                        network_generation: index as u64,
                        account_state: "ready",
                        owner_before: "stopped",
                        operation: if index == 0 {
                            "first_failure"
                        } else {
                            "later_clean"
                        },
                    },
                    if index == 0 { "failed" } else { "completed" },
                    disposition,
                    "guard_complete",
                    None,
                    "not_applicable",
                    false,
                    "stopped",
                ),
                disposition,
            );
        }

        let snapshot = cleanup.snapshot();
        assert_eq!(
            snapshot.capacity as usize,
            DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY
        );
        assert_eq!(
            snapshot.events.len(),
            DESKTOP_NETWORK_LIFECYCLE_TRACE_CAPACITY
        );
        assert_eq!(snapshot.dropped, 1);
        assert!(
            snapshot
                .events
                .windows(2)
                .all(|pair| pair[0].event_sequence < pair[1].event_sequence)
        );
        let first = snapshot.first_ambiguous.unwrap();
        assert_eq!(first.event_sequence, 1);
        assert_eq!(first.desktop_session_ordinal, 11);
        assert_eq!(first.operation, "first_failure");
        assert!(first.first_ambiguous);
        assert!(cleanup.is_ambiguous());
    }

    #[test]
    fn startup_cleanup_trace_names_primary_and_first_failed_child() {
        let cleanup = CleanupLatch::new(7);
        let guard = CleanupAttemptGuard::new(
            &cleanup,
            LifecycleAttempt {
                network_generation: 3,
                account_state: "ready",
                owner_before: "stopped",
                operation: "full_start",
            },
        );
        let result = Err(AccountNetworkSupervisorError::Restart(Box::new(
            hub_app::AccountNetworkRuntimeError::StartupCleanup {
                startup: Box::new(hub_app::AccountNetworkRuntimeError::ClockUnavailable),
                child: hub_app::AccountNetworkChildRuntime::RelationshipPublication,
            },
        )));

        guard.complete_start(&result);

        let snapshot = cleanup.snapshot();
        let event = snapshot.first_ambiguous.as_ref().unwrap();
        assert_eq!(snapshot.capacity, 32);
        assert_eq!(snapshot.dropped, 0);
        assert_eq!(event.desktop_session_ordinal, 7);
        assert_eq!(event.network_generation, 3);
        assert_eq!(event.primary_outcome, "clock_unavailable");
        assert_eq!(event.child_runtime, Some("relationship_publication"));
        assert_eq!(event.cleanup_disposition, "ambiguous");
        assert_eq!(event.cleanup_writer, "guard_complete");
        assert_eq!(event.join_outcome, "failed");
        assert!(event.first_ambiguous);
    }

    #[tokio::test]
    async fn pairing_blocking_task_cleanup_tracks_stage_and_reconciliation() {
        use hub_app::PairingBlockingStage;

        for (stage, reconciled, expected) in [
            (
                PairingBlockingStage::Preparation,
                false,
                CleanupDisposition::Ambiguous,
            ),
            (
                PairingBlockingStage::AuthorizationActivation,
                false,
                CleanupDisposition::Ambiguous,
            ),
            (
                PairingBlockingStage::Preparation,
                true,
                CleanupDisposition::ProvenClean,
            ),
            (
                PairingBlockingStage::AuthorizationActivation,
                true,
                CleanupDisposition::ProvenClean,
            ),
            (
                PairingBlockingStage::RootAuthorizationPreparation,
                false,
                CleanupDisposition::ProvenClean,
            ),
            (
                PairingBlockingStage::BootstrapPreparation,
                false,
                CleanupDisposition::ProvenClean,
            ),
        ] {
            let task = tokio::spawn(async { panic!("pairing cleanup test panic") })
                .await
                .expect_err("task must panic");
            let error = AccountPairingApprovalError::BlockingTask {
                stage,
                task,
                reconciled,
            };
            assert_eq!(pairing_cleanup_disposition(&error), expected);
        }

        let cancelled = tokio::spawn(std::future::pending::<()>());
        cancelled.abort();
        let error = AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::Preparation,
            task: cancelled.await.expect_err("task must be cancelled"),
            reconciled: false,
        };
        assert_eq!(
            pairing_cleanup_disposition(&error),
            CleanupDisposition::ProvenClean
        );

        let task = tokio::spawn(async { panic!("pairing cleanup refresh test panic") })
            .await
            .expect_err("task must panic");
        let error = AccountPairingApprovalError::BlockingTaskRefreshFailed {
            stage: PairingBlockingStage::Preparation,
            task,
            refresh: Box::new(AccountNetworkSupervisorError::Stopped),
        };
        assert_eq!(
            pairing_cleanup_disposition(&error),
            CleanupDisposition::Ambiguous
        );
    }

    #[cfg(windows)]
    #[test]
    fn full_start_hooks_are_isolated_by_account_and_session() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = HubApp::open(Some(first_directory.path())).unwrap();
        let second = HubApp::open(Some(second_directory.path())).unwrap();
        first
            .create_account(hub_app::InitialVaultProtector::WindowsUser)
            .unwrap();
        second
            .create_account(hub_app::InitialVaultProtector::WindowsUser)
            .unwrap();
        let first_account = first
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let second_account = second
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let first_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let second_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let first_hook_calls = std::sync::Arc::clone(&first_calls);
        let second_hook_calls = std::sync::Arc::clone(&second_calls);
        set_before_full_network_start_hook(
            first_account,
            7,
            Box::new(move || {
                first_hook_calls.fetch_add(1, Ordering::SeqCst);
                false
            }),
        );
        set_before_full_network_start_hook(
            second_account,
            9,
            Box::new(move || {
                second_hook_calls.fetch_add(1, Ordering::SeqCst);
                false
            }),
        );

        assert!(run_before_full_network_start_hook(&first, Some(9)).unwrap());
        assert!(!run_before_full_network_start_hook(&second, Some(9)).unwrap());
        assert!(!run_before_full_network_start_hook(&first, Some(7)).unwrap());
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
    }
}
