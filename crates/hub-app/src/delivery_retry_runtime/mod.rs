use std::{sync::Arc, time::Duration};

use hub_core::{hub_card::HubCard, ids::AccountId};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    DeliveryMailboxTarget, DeliveryRetryError, DeliveryRetryTarget, HubApp, RetryPolicy,
    delivery_retry::{
        DeliveryManifestRefreshContext, DeliveryRetryBatch, current_peer_destination,
        current_peer_destination_for_card,
    },
};

mod room_invites;
mod room_join_grants;
mod room_join_requests;
mod scheduler;

pub const MAX_DELIVERY_RETRY_ROUTES: usize = 512;
const COMMAND_CAPACITY: usize = 64;
const WAKE_CAPACITY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DeliveryRetryWake {
    local_account: AccountId,
    peer_account: AccountId,
}

pub(crate) struct DeliveryRetryWakeRegistry {
    sender: broadcast::Sender<DeliveryRetryWake>,
}

impl DeliveryRetryWakeRegistry {
    pub(crate) fn new() -> Self {
        let (sender, _) = broadcast::channel(WAKE_CAPACITY);
        Self { sender }
    }

    fn subscribe(&self) -> broadcast::Receiver<DeliveryRetryWake> {
        self.sender.subscribe()
    }

    fn signal(&self, local_account: AccountId, peer_account: AccountId) {
        let _ = self.sender.send(DeliveryRetryWake {
            local_account,
            peer_account,
        });
    }
}

impl HubApp {
    pub(crate) fn signal_delivery_retry(&self, local_account: AccountId, peer_account: AccountId) {
        self.delivery_retry_wakes
            .signal(local_account, peer_account);
    }
}

#[derive(Clone, Debug)]
pub struct DeliveryRetryRoute {
    local_device: Arc<hub_crypto::DeviceKeyBundle>,
    local_account: AccountId,
    peer_account: AccountId,
    destination: IrohEndpointAddr,
    mailbox: Option<DeliveryMailboxTarget>,
    manifest_refresh: Option<DeliveryManifestRefreshContext>,
}

impl DeliveryRetryRoute {
    pub fn new(
        app: &HubApp,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        Self::new_inner(app, local_device, local_account, peer_account, now_ms, None)
    }

    pub(crate) fn new_for_peer_card(
        app: &HubApp,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        peer_card: &HubCard,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        Self::new_inner(
            app,
            local_device,
            local_account,
            peer_account,
            now_ms,
            Some(peer_card),
        )
    }

    fn new_inner(
        app: &HubApp,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        required_peer_card: Option<&HubCard>,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        if local_account == peer_account {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let local = app.current_manifest_authority(local_account)?;
        let device_is_current = local
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == local_device.device_id()
                    && entry.device_generation == local_device.generation()
                    && entry.signing_public_key == local_device.signing_key().public_key()
                    && entry.encryption_public_key == local_device.encryption_key().public_key()
            });
        if !device_is_current {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let destination = match required_peer_card {
            Some(peer_card) => current_peer_destination_for_card(
                app,
                local_account,
                peer_account,
                now_ms,
                peer_card,
                None,
            )?,
            None => current_peer_destination(app, local_account, peer_account, now_ms, None)?,
        };
        Ok(Self {
            local_device,
            local_account,
            peer_account,
            destination,
            mailbox: None,
            manifest_refresh: None,
        })
    }

    pub fn with_manifest_refresh(
        mut self,
        app: Arc<HubApp>,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        responder_device_id: hub_core::ids::DeviceId,
        responder_device_generation: u32,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        self.manifest_refresh = Some(DeliveryManifestRefreshContext::new(
            app,
            self.retry_target(),
            Arc::clone(&local_device),
            responder_device_id,
            responder_device_generation,
        )?);
        Ok(self)
    }

    pub fn with_mailbox(
        mut self,
        app: &HubApp,
        destination: IrohEndpointAddr,
        sender: Arc<hub_crypto::DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        self.mailbox = Some(DeliveryMailboxTarget::new(
            app,
            self.local_account,
            self.peer_account,
            destination,
            Arc::clone(&sender),
        )?);
        if sender.device_id() != self.local_device.device_id()
            || sender.generation() != self.local_device.generation()
        {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        Ok(self)
    }

    fn key(&self) -> (AccountId, AccountId) {
        (self.local_account, self.peer_account)
    }

    pub(crate) fn peer_account(&self) -> AccountId {
        self.peer_account
    }

    fn same_route_as(&self, other: &Self) -> bool {
        self.local_account == other.local_account
            && self.peer_account == other.peer_account
            && self.destination == other.destination
            && self.local_device.device_id() == other.local_device.device_id()
            && self.local_device.generation() == other.local_device.generation()
            && self.local_device.signing_key().public_key()
                == other.local_device.signing_key().public_key()
            && self.local_device.encryption_key().public_key()
                == other.local_device.encryption_key().public_key()
            && match (&self.mailbox, &other.mailbox) {
                (Some(left), Some(right)) => left.same_route_as(right),
                (None, None) => true,
                _ => false,
            }
            && match (&self.manifest_refresh, &other.manifest_refresh) {
                (Some(left), Some(right)) => left.same_route_as(right),
                (None, None) => true,
                _ => false,
            }
    }

    fn retry_target(&self) -> DeliveryRetryTarget<'_> {
        DeliveryRetryTarget {
            destination: &self.destination,
            mailbox: self.mailbox.as_ref(),
            local_device: &self.local_device,
            local_account: self.local_account,
            peer_account: self.peer_account,
        }
    }

    async fn flush(
        &self,
        retry: &crate::DeliveryRetry<'_>,
        endpoint: &IrohEndpoint,
        now_ms: u64,
        limit: usize,
        reset_backoff: bool,
    ) -> Result<crate::DeliveryRetryReport, DeliveryRetryError> {
        retry
            .flush_route_configured(
                endpoint,
                self.retry_target(),
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::route(now_ms, limit, reset_backoff),
            )
            .await
    }

    async fn flush_delivery(
        &self,
        retry: &crate::DeliveryRetry<'_>,
        endpoint: &IrohEndpoint,
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
    ) -> Result<crate::DeliveryRetryReport, DeliveryRetryError> {
        retry
            .flush_route_configured(
                endpoint,
                self.retry_target(),
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::delivery(now_ms, delivery_id),
            )
            .await
    }

    fn room_invite_route(&self) -> room_invites::RoomInviteRetryRoute {
        room_invites::RoomInviteRetryRoute::new(
            Arc::clone(&self.local_device),
            self.local_account,
            self.peer_account,
        )
    }

    fn room_join_request_route(&self) -> room_join_requests::RoomJoinRequestRetryRoute {
        room_join_requests::RoomJoinRequestRetryRoute::new(
            Arc::clone(&self.local_device),
            self.local_account,
            self.peer_account,
        )
    }

    fn room_join_grant_route(&self) -> room_join_grants::RoomJoinGrantRetryRoute {
        room_join_grants::RoomJoinGrantRetryRoute::new(
            Arc::clone(&self.local_device),
            self.local_account,
            self.peer_account,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeConfig {
    pub interval: Duration,
    pub batch_limit: usize,
    pub policy: RetryPolicy,
}

impl DeliveryRetryRuntimeConfig {
    pub fn new(
        interval: Duration,
        batch_limit: usize,
        policy: RetryPolicy,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        if interval.is_zero() || batch_limit == 0 || batch_limit > 100 {
            return Err(DeliveryRetryRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            batch_limit,
            policy,
        })
    }
}

impl Default for DeliveryRetryRuntimeConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            batch_limit: 100,
            policy: RetryPolicy::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeReport {
    pub routes_considered: u32,
    pub attempted: u32,
    pub delivered: u32,
    pub deferred: u32,
    pub unsupported: u32,
    pub mailbox_acknowledged: u32,
    pub mailbox_failed: u32,
    pub failed_routes: u32,
    pub room_invites_planned: u32,
    pub room_invites_ready: u32,
    pub room_invites_terminal: u32,
    pub room_invites_deferred: u32,
    pub room_invites_attempted: u32,
    pub room_invites_delivered: u32,
    pub room_invites_failed: u32,
    pub room_invites_mailbox_acknowledged: u32,
    pub room_invites_mailbox_failed: u32,
    pub room_join_requests_planned: u32,
    pub room_join_requests_ready: u32,
    pub room_join_requests_terminal: u32,
    pub room_join_requests_deferred: u32,
    pub room_join_requests_attempted: u32,
    pub room_join_requests_delivered: u32,
    pub room_join_requests_failed: u32,
    pub room_join_requests_mailbox_acknowledged: u32,
    pub room_join_requests_mailbox_failed: u32,
    pub room_join_grants_planned: u32,
    pub room_join_grants_ready: u32,
    pub room_join_grants_terminal: u32,
    pub room_join_grants_deferred: u32,
    pub room_join_grants_attempted: u32,
    pub room_join_grants_delivered: u32,
    pub room_join_grants_failed: u32,
    pub room_join_grants_mailbox_acknowledged: u32,
    pub room_join_grants_mailbox_failed: u32,
    pub exact: ExactDeliveryRetryDiagnostics,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExactDeliveryRetryDiagnostics {
    pub backoff_waiting: u32,
    /// Deterministic current-sweep sample, preferring earliest deadline bucket.
    pub representative_backoff: Option<crate::ExactDeliveryBackoff>,
    /// Deterministic current-sweep sample; not the latest completion by time.
    pub representative_failure: Option<crate::ExactDeliveryFailure>,
}

impl ExactDeliveryRetryDiagnostics {
    pub(crate) fn absorb_report(&mut self, report: crate::DeliveryRetryReport) {
        if let Some(outcome) = report.exact_outcome {
            self.absorb_outcome(outcome);
        }
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.backoff_waiting = self.backoff_waiting.saturating_add(other.backoff_waiting);
        retain_representative_backoff(
            &mut self.representative_backoff,
            other.representative_backoff,
        );
        retain_min(
            &mut self.representative_failure,
            other.representative_failure,
        );
    }

    fn absorb_outcome(&mut self, outcome: crate::ExactDeliveryRetryOutcome) {
        use crate::ExactDeliveryRetryOutcome;

        match outcome {
            ExactDeliveryRetryOutcome::BackoffWaiting(backoff) => {
                self.backoff_waiting = self.backoff_waiting.saturating_add(1);
                retain_representative_backoff(&mut self.representative_backoff, Some(backoff));
            }
            ExactDeliveryRetryOutcome::Failed(failure) => {
                retain_min(&mut self.representative_failure, Some(failure));
            }
            ExactDeliveryRetryOutcome::Attempted
            | ExactDeliveryRetryOutcome::Deferred
            | ExactDeliveryRetryOutcome::RelationshipClosed
            | ExactDeliveryRetryOutcome::DeliveryChanged
            | ExactDeliveryRetryOutcome::Resolved => {}
        }
    }
}

fn retain_min<T: Copy + Ord>(current: &mut Option<T>, candidate: Option<T>) {
    if let Some(candidate) = candidate
        && current.as_ref().is_none_or(|current| candidate < *current)
    {
        *current = Some(candidate);
    }
}

fn retain_representative_backoff(
    current: &mut Option<crate::ExactDeliveryBackoff>,
    candidate: Option<crate::ExactDeliveryBackoff>,
) {
    if let Some(candidate) = candidate
        && current
            .as_ref()
            .is_none_or(|current| backoff_rank(candidate) < backoff_rank(*current))
    {
        *current = Some(candidate);
    }
}

const fn backoff_rank(
    backoff: crate::ExactDeliveryBackoff,
) -> (
    crate::ExactDeliveryDeadlineBucket,
    crate::ExactDeliveryLane,
    u32,
) {
    (backoff.deadline_bucket, backoff.lane, backoff.attempt_count)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryRetryTrigger {
    Startup,
    Interval,
    EndpointAddressChanged,
    RecoveryCoalesced,
    Manual,
}

impl DeliveryRetryTrigger {
    const fn resets_backoff(self) -> bool {
        !matches!(self, Self::Interval)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryRetryRuntimeSnapshot {
    pub trigger: DeliveryRetryTrigger,
    pub report: DeliveryRetryRuntimeReport,
    /// Historical bounded sample. Failure-free sweeps do not prove resolution.
    pub retained_exact_failure: Option<crate::ExactDeliveryFailure>,
}

pub struct DeliveryRetryRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    snapshots: watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>>,
    startup:
        Option<oneshot::Receiver<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>>,
    join: Option<JoinHandle<()>>,
}

#[derive(Clone, Default)]
pub(crate) struct RoomControlRetryDrivers {
    room_invite: Option<Arc<dyn RoomInviteRetryDriver>>,
    room_join_request: Option<Arc<dyn RoomJoinRequestRetryDriver>>,
    room_join_grant: Option<Arc<dyn RoomJoinGrantRetryDriver>>,
}

impl RoomControlRetryDrivers {
    pub(crate) fn production(
        room_invite: Arc<dyn RoomInviteRetryDriver>,
        room_join_request: Arc<dyn RoomJoinRequestRetryDriver>,
        room_join_grant: Arc<dyn RoomJoinGrantRetryDriver>,
    ) -> Self {
        Self {
            room_invite: Some(room_invite),
            room_join_request: Some(room_join_request),
            room_join_grant: Some(room_join_grant),
        }
    }

    fn room_invite(&self) -> Option<&Arc<dyn RoomInviteRetryDriver>> {
        self.room_invite.as_ref()
    }

    fn room_join_request(&self) -> Option<&Arc<dyn RoomJoinRequestRetryDriver>> {
        self.room_join_request.as_ref()
    }

    fn room_join_grant(&self) -> Option<&Arc<dyn RoomJoinGrantRetryDriver>> {
        self.room_join_grant.as_ref()
    }
}

impl DeliveryRetryRuntime {
    /// Starts generic delivery retry without typed room-control reconciliation.
    pub fn spawn_generic_only(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        initial_routes: Vec<DeliveryRetryRoute>,
        config: DeliveryRetryRuntimeConfig,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        Self::spawn_with_room_control_drivers(
            app,
            endpoint,
            initial_routes,
            config,
            RoomControlRetryDrivers::default(),
        )
    }

    /// Runs generic delivery retry plus independently authorized room-control
    /// supervisors. Routes prove transport eligibility only.
    pub(crate) fn spawn_with_room_control_drivers(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        initial_routes: Vec<DeliveryRetryRoute>,
        config: DeliveryRetryRuntimeConfig,
        room_control_drivers: RoomControlRetryDrivers,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        DeliveryRetryRuntimeConfig::new(config.interval, config.batch_limit, config.policy)?;
        let wake_rx = app.delivery_retry_wakes.subscribe();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            initial_routes,
            config,
            wake_rx,
            command_rx,
            snapshot_tx,
            startup_reply,
            room_control_drivers,
        )?;
        Ok(Self {
            commands,
            snapshots,
            startup: Some(startup),
            join: Some(join),
        })
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        self.startup
            .take()
            .ok_or(DeliveryRetryRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn upsert_route(
        &self,
        route: DeliveryRetryRoute,
    ) -> Result<bool, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Upsert {
                route: Box::new(route),
                reply,
            })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn remove_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Remove {
                key: (local_account, peer_account),
                reply,
            })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)
    }

    pub async fn flush_now(
        &self,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::FlushAll { now_ms, reply })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn flush_delivery_now(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::FlushDelivery {
                key: (local_account, peer_account),
                delivery_id,
                now_ms,
                reply,
            })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?
    }

    pub async fn shutdown(mut self) -> Result<(), DeliveryRetryRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Shutdown { reply })
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| DeliveryRetryRuntimeError::RuntimeClosed)?;
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| DeliveryRetryRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

pub(crate) use room_invites::{
    RoomInviteRetryDriver, RoomInviteRetryDriverOutcome, RoomInviteRetryRoute,
};
pub(crate) use room_join_grants::{
    ExactRoomJoinGrantDelivery, RoomJoinGrantRetryDriver, RoomJoinGrantRetryDriverOutcome,
    RoomJoinGrantRetryRoute,
};
pub(crate) use room_join_requests::{
    ExactRoomJoinRequestDelivery, RoomJoinRequestRetryDriver, RoomJoinRequestRetryDriverOutcome,
    RoomJoinRequestRetryRoute,
};

impl Drop for DeliveryRetryRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

enum RuntimeCommand {
    Upsert {
        route: Box<DeliveryRetryRoute>,
        reply: oneshot::Sender<Result<bool, DeliveryRetryRuntimeError>>,
    },
    Remove {
        key: (AccountId, AccountId),
        reply: oneshot::Sender<bool>,
    },
    FlushAll {
        now_ms: u64,
        reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    },
    FlushDelivery {
        key: (AccountId, AccountId),
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
        reply: oneshot::Sender<Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryRuntimeError {
    #[error("delivery retry runtime configuration is invalid")]
    InvalidConfig,
    #[error("delivery retry route is invalid")]
    InvalidRoute,
    #[error("delivery retry mailbox route does not match the peer HubCard")]
    InvalidMailboxRoute,
    #[error("delivery retry peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("delivery retry route capacity is exhausted")]
    RouteCapacityExceeded,
    #[error("delivery retry initial routes contain a duplicate account pair")]
    DuplicateInitialRoute,
    #[error("delivery retry runtime is closed")]
    RuntimeClosed,
    #[error("delivery retry startup result was already observed")]
    StartupAlreadyObserved,
    #[error("delivery retry runtime is already flushing routes")]
    RuntimeBusy,
    #[error("delivery retry runtime task failed")]
    RuntimeJoin,
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Delivery(#[from] DeliveryRetryError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
}
