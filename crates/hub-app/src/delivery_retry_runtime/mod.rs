use std::{sync::Arc, time::Duration};

use hub_core::{hub_card::HubCard, ids::AccountId};
use hub_net::{DialClass, IrohEndpoint, IrohEndpointAddr};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    DeliveryMailboxTarget, DeliveryRetryError, DeliveryRetryTarget, HubApp, RetryPolicy,
    delivery_retry::{
        DeliveryManifestRefreshContext, DeliveryRetryBatch, FanOutTails, current_peer_destination,
        current_peer_destination_for_card,
    },
};

use crate::runtime_actor::{ActorError, ActorHandle};
mod mailbox;
mod scheduler;

/// One route per relationship peer: friends and pending requests (removal-only peers past it are
/// left out by the network runtime, never fail its start).
/// Every live relationship row may hold a route -- the friend slots and the strangers'
/// pending-request window beside them -- so pending strangers never push a friend out.
pub const MAX_DELIVERY_RETRY_ROUTES: usize = hub_core::limits::MAX_RELATIONSHIP_ROWS;
const COMMAND_CAPACITY: usize = 64;
type WakeKey = (AccountId, AccountId);

/// One running retry runtime's wakes (code review P1 #5): the routes it holds, and the wakes
/// for them not yet taken. A wake for a peer without a route costs one set lookup and is
/// dropped; repeated wakes for one route coalesce into one entry, so a Space's presence
/// burst neither overflows anything nor makes the runtime rescan every route.
pub(super) struct WakeInbox {
    account: AccountId,
    state: std::sync::Mutex<WakeState>,
    notify: tokio::sync::Notify,
}

#[derive(Default)]
struct WakeState {
    routes: std::collections::BTreeSet<WakeKey>,
    /// Woken routes, and whether the peer was seen reachable.
    pending: std::collections::BTreeMap<WakeKey, bool>,
}

impl WakeInbox {
    fn state(&self) -> std::sync::MutexGuard<'_, WakeState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn set_route(&self, key: WakeKey, present: bool) {
        let mut state = self.state();
        if present {
            state.routes.insert(key);
        } else {
            state.routes.remove(&key);
            state.pending.remove(&key);
        }
    }

    fn signal(&self, key: WakeKey, peer_seen: bool) {
        let mut state = self.state();
        if !state.routes.contains(&key) {
            drop(state);
            // Presence wakes stay silent; new work is one per send. The route's install wakes it.
            if !peer_seen {
                tracing::debug!("delivery retry: new work found no route; it waits for one");
            }
            return;
        }
        *state.pending.entry(key).or_default() |= peer_seen;
        drop(state);
        self.notify.notify_one();
    }

    pub(super) fn take(&self) -> std::collections::BTreeMap<WakeKey, bool> {
        std::mem::take(&mut self.state().pending)
    }

    pub(super) async fn notified(&self) {
        self.notify.notified().await;
    }

    #[cfg(test)]
    pub(super) fn pending_len(&self) -> usize {
        self.state().pending.len()
    }
}

pub(crate) struct DeliveryRetryWakeRegistry {
    inboxes: std::sync::Mutex<Vec<std::sync::Weak<WakeInbox>>>,
}

impl DeliveryRetryWakeRegistry {
    pub(crate) fn new() -> Self {
        Self {
            inboxes: std::sync::Mutex::new(Vec::new()),
        }
    }

    pub(super) fn subscribe(
        &self,
        account: AccountId,
        routes: impl IntoIterator<Item = WakeKey>,
    ) -> Arc<WakeInbox> {
        let inbox = Arc::new(WakeInbox {
            account,
            state: std::sync::Mutex::new(WakeState::default()),
            notify: tokio::sync::Notify::new(),
        });
        inbox.state().routes.extend(routes);
        let mut inboxes = self
            .inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inboxes.retain(|inbox| inbox.strong_count() > 0);
        inboxes.push(Arc::downgrade(&inbox));
        inbox
    }

    fn for_account(&self, account: AccountId) -> Vec<Arc<WakeInbox>> {
        self.inboxes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .filter(|inbox| inbox.account == account)
            .collect()
    }
    fn signal(&self, local_account: AccountId, peer_account: AccountId, peer_seen: bool) {
        for inbox in self.for_account(local_account) {
            inbox.signal((local_account, peer_account), peer_seen);
        }
    }
    fn signal_account(&self, account: AccountId) {
        for inbox in self.for_account(account) {
            inbox.notify.notify_one();
        }
    }
}

impl HubApp {
    pub(crate) fn recover_mailbox_setup(&self, account: AccountId) {
        if let Ok(resources) = self.mailbox_resources.get(account) {
            resources
                .setup_recovery
                .fetch_add(1, std::sync::atomic::Ordering::Release);
            // A changed network or a return to the foreground: every failing copy may get
            // through now, so none waits out its backoff.
            resources.send_backoff.clear();
            self.signal_mailbox_work(account);
        }
    }

    pub(crate) fn signal_mailbox_work(&self, account: AccountId) {
        self.delivery_retry_wakes.signal_account(account);
    }
    /// Retries at once, its backoff reset, whatever `local_account` still
    /// owes `peer_account`, when the running retry runtime holds a route to
    /// it: new work for the peer, or the peer seen reachable (test round 1,
    /// T33: a friend control it sent this device directly, a Space session
    /// with one of its devices, or one of them coming online in a Space's
    /// presence), so a returning recipient does not wait out a backoff of up
    /// to 5 minutes. A peer without a route costs a lookup; nothing polls.
    pub(crate) fn signal_delivery_retry(&self, local_account: AccountId, peer_account: AccountId) {
        self.delivery_retry_wakes
            .signal(local_account, peer_account, true);
    }

    /// Swarm spam run 3: new work for `peer_account` was queued. It goes at
    /// once, but leaves the peer's direct backoff as it is: to a peer known
    /// unreachable it goes straight to the peer's mailbox, and deliveries
    /// that already wait there are not dialed again.
    pub(crate) fn signal_delivery_retry_for_new_work(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) {
        self.delivery_retry_wakes
            .signal(local_account, peer_account, false);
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
    removal_delivery: Option<hub_core::ids::DeliveryId>,
    mailbox_only: bool,
}

impl DeliveryRetryRoute {
    /// Route planning consumes an opaque current-root/card proof, never caller supplied authority.
    pub(crate) fn new_for_prepared_destination(
        app: &Arc<HubApp>,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        authority: &hub_store::PreparedPeerDestinationAuthority,
        now_ms: u64,
    ) -> Result<(Self, Option<u64>), DeliveryRetryRuntimeError> {
        let local_account = authority.local_account();
        let peer_account = authority.selector().account_id;
        let local = app.current_manifest_authority(local_account)?;
        if !local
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
            })
        {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let selected = app
            .store()
            .device_routes()
            .resolve_peer_for_dial(authority, now_ms)
            .map_err(crate::DeliveryRetryError::from)?;
        let destination =
            hub_net::endpoint_addr_from_device_route(selected.endpoint(), selected.route())
                .map_err(crate::DeliveryRetryError::from)?;
        let expires = selected.route().map(|route| route.unsigned.expires_at_ms);
        let manifest_refresh = Some(DeliveryManifestRefreshContext::new_for_prepared(
            Arc::clone(app),
            Arc::clone(&local_device),
            authority,
            &destination,
        )?);
        Ok((
            Self {
                local_device,
                local_account,
                peer_account,
                destination,
                mailbox: None,
                manifest_refresh,
                removal_delivery: None,
                mailbox_only: false,
            },
            expires,
        ))
    }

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

    // A mailbox-only fallback seed is a current root endpoint, not a data-dial permit.
    pub(crate) fn new_mailbox_fallback(
        app: &HubApp,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        crate::friend_packet_authoring::require_accepted_contact(app, local_account, peer_account)
            .map_err(DeliveryRetryError::from)?;
        let mailbox = DeliveryMailboxTarget::new(
            app,
            local_account,
            peer_account,
            Arc::clone(&local_device),
        )?;
        let manifest = crate::delivery_retry::recipient_devices::current_manifest(
            app,
            local_account,
            peer_account,
        )
        .map_err(DeliveryRetryError::from)?;
        let endpoint = manifest
            .id_body
            .active_devices
            .as_slice()
            .first()
            .ok_or(DeliveryRetryRuntimeError::InvalidRoute)?
            .iroh_endpoint_id;
        let destination = hub_net::IrohEndpointId::from_bytes(endpoint.as_bytes())
            .map(IrohEndpointAddr::new)
            .map_err(|_| DeliveryRetryRuntimeError::InvalidRoute)?;
        Ok(Self {
            local_device,
            local_account,
            peer_account,
            destination,
            mailbox: Some(mailbox),
            manifest_refresh: None,
            removal_delivery: None,
            mailbox_only: true,
        })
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
            removal_delivery: None,
            mailbox_only: false,
        })
    }

    pub(crate) const fn for_owned_removal(mut self, delivery: hub_core::ids::DeliveryId) -> Self {
        self.removal_delivery = Some(delivery);
        self
    }

    pub(crate) const fn owns_removals_only(&self) -> bool {
        self.removal_delivery.is_some()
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
        sender: Arc<hub_crypto::DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        self.mailbox = Some(DeliveryMailboxTarget::new(
            app,
            self.local_account,
            self.peer_account,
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

    pub(crate) fn same_route_as(&self, other: &Self) -> bool {
        self.local_account == other.local_account
            && self.peer_account == other.peer_account
            && self.removal_delivery == other.removal_delivery
            && self.mailbox_only == other.mailbox_only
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

    /// One flush of this route's due deliveries, returning once they are done: what their
    /// delivered fan-outs still owe comes back to run beside the route's next flush (Report A).
    async fn flush<'flush>(
        &'flush self,
        retry: &'flush crate::DeliveryRetry<'_>,
        endpoint: &'flush IrohEndpoint,
        now_ms: u64,
        limit: usize,
        reset_backoff: bool,
        skip_direct: bool,
    ) -> (
        Result<crate::DeliveryRetryReport, DeliveryRetryError>,
        FanOutTails<'flush>,
    ) {
        let batch = match self.removal_delivery {
            Some(delivery) => DeliveryRetryBatch::exact_delivery(now_ms, delivery, reset_backoff),
            None => DeliveryRetryBatch::route(now_ms, limit, reset_backoff),
        };
        retry
            .flush_route_detaching(
                endpoint,
                self.retry_target(),
                self.manifest_refresh.as_ref(),
                batch
                    .with_owned_removals_only(self.owns_removals_only())
                    .with_mailbox_only(self.mailbox_only)
                    .with_skip_direct(skip_direct),
            )
            .await
    }

    async fn flush_delivery<'flush>(
        &'flush self,
        retry: &'flush crate::DeliveryRetry<'_>,
        endpoint: &'flush IrohEndpoint,
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
    ) -> (
        Result<crate::DeliveryRetryReport, DeliveryRetryError>,
        FanOutTails<'flush>,
    ) {
        retry
            .flush_route_detaching(
                endpoint,
                self.retry_target(),
                self.manifest_refresh.as_ref(),
                DeliveryRetryBatch::delivery(now_ms, delivery_id)
                    .with_owned_removals_only(self.owns_removals_only())
                    .with_mailbox_only(self.mailbox_only),
            )
            .await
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
    /// Sweeps every 5 seconds (decision, 2026-09-28). The per-delivery backoff
    /// (`RetryPolicy`: 1 s, doubling, jittered, up to 5 minutes) only acts
    /// on a sweep, so a 30-second sweep held a failed first send on its
    /// spinner for up to half a minute whatever its backoff said.
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(5),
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
    /// Swarm spam run 3: deliveries whose direct dials reached no device of
    /// the peer.
    pub direct_unreachable: u32,
    /// Swarm spam run 3: a route had more due deliveries than its batch took.
    pub more_due: bool,
    pub failed_routes: u32,
    /// The earliest retry time of a delivery the flushes left pending.
    pub next_retry_at_ms: Option<u64>,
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
    /// Swarm spam run 3: new work for the peer was queued.
    NewWork,
    /// Swarm spam run 3: the previous flush of the peer left more due work:
    /// a full mailbox batch, or a direct delivery that may have more behind.
    Continue,
}

impl DeliveryRetryTrigger {
    /// Whether the flush takes the peer's pending deliveries whatever their
    /// own backoff; new work and a continuation take only the due ones.
    const fn resets_backoff(self) -> bool {
        !matches!(self, Self::Interval | Self::NewWork | Self::Continue)
    }

    /// A send a person just made owns the interactive lane; scheduled retries,
    /// recovery and continuation run in the background, so unreachable peers
    /// never spend the places a live conversation needs.
    const fn dial_class(self) -> DialClass {
        match self {
            Self::Manual | Self::NewWork => DialClass::Interactive,
            Self::Startup
            | Self::Interval
            | Self::EndpointAddressChanged
            | Self::RecoveryCoalesced
            | Self::Continue => DialClass::Background,
        }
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
    actor:
        ActorHandle<RuntimeCommand, Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError>>,
    snapshots: watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>>,
}

impl DeliveryRetryRuntime {
    /// Starts the current device's retry owner, including frozen requests when no peer route exists.
    /// Routes prove transport eligibility only; the actual endpoint/device owns account work.
    pub fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        local_device: Arc<hub_crypto::DeviceKeyBundle>,
        initial_routes: Vec<DeliveryRetryRoute>,
        config: DeliveryRetryRuntimeConfig,
    ) -> Result<Self, DeliveryRetryRuntimeError> {
        DeliveryRetryRuntimeConfig::new(config.interval, config.batch_limit, config.policy)?;
        let identity = app
            .store()
            .local_identity()?
            .ok_or(DeliveryRetryRuntimeError::InvalidRoute)?;
        if identity.device_id() != local_device.device_id()
            || identity.device_generation() != local_device.generation()
            || identity.iroh_endpoint_id().as_bytes() != endpoint.id().as_bytes()
        {
            return Err(DeliveryRetryRuntimeError::InvalidRoute);
        }
        let wakes = app.delivery_retry_wakes.subscribe(
            identity.account_id(),
            initial_routes.iter().map(DeliveryRetryRoute::key),
        );
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (startup_reply, startup) = oneshot::channel();
        let join = scheduler::spawn_runtime(
            app,
            endpoint,
            mailbox::MailboxRetryOwner {
                account: identity.account_id(),
                device: local_device,
            },
            initial_routes,
            config,
            wakes,
            command_rx,
            snapshot_tx,
            startup_reply,
        )?;
        Ok(Self {
            actor: ActorHandle::new(commands, Some(startup), join),
            snapshots,
        })
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<DeliveryRetryRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    pub async fn wait_startup(
        &mut self,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        self.actor.wait_startup().await?
    }

    pub async fn upsert_route(
        &self,
        route: DeliveryRetryRoute,
    ) -> Result<bool, DeliveryRetryRuntimeError> {
        let route = Box::new(route);
        self.actor
            .request(|reply| RuntimeCommand::Upsert { route, reply })
            .await?
    }

    pub async fn remove_route(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, DeliveryRetryRuntimeError> {
        let key = (local_account, peer_account);
        Ok(self
            .actor
            .request(|reply| RuntimeCommand::Remove { key, reply })
            .await?)
    }

    pub async fn flush_now(
        &self,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        self.actor
            .request(|reply| RuntimeCommand::FlushAll { now_ms, reply })
            .await?
    }

    pub async fn flush_delivery_now(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: hub_core::ids::DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryRuntimeReport, DeliveryRetryRuntimeError> {
        let key = (local_account, peer_account);
        self.actor
            .request(|reply| RuntimeCommand::FlushDelivery {
                key,
                delivery_id,
                now_ms,
                reply,
            })
            .await?
    }

    pub async fn shutdown(mut self) -> Result<(), DeliveryRetryRuntimeError> {
        Ok(self
            .actor
            .shutdown(|reply| RuntimeCommand::Shutdown { reply })
            .await?)
    }
}

impl From<crate::runtime_actor::RouteIndexError> for DeliveryRetryRuntimeError {
    fn from(error: crate::runtime_actor::RouteIndexError) -> Self {
        match error {
            crate::runtime_actor::RouteIndexError::CapacityExceeded => Self::RouteCapacityExceeded,
            crate::runtime_actor::RouteIndexError::Duplicate => Self::DuplicateInitialRoute,
        }
    }
}

impl From<ActorError> for DeliveryRetryRuntimeError {
    fn from(error: ActorError) -> Self {
        match error {
            ActorError::Closed => Self::RuntimeClosed,
            ActorError::StartupAlreadyObserved => Self::StartupAlreadyObserved,
            ActorError::Join => Self::RuntimeJoin,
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
    /// The current durable endpoint/device identity could not be loaded.
    #[error(transparent)]
    LocalIdentity(#[from] hub_store::StoreError),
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

#[cfg(test)]
mod wake_tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    /// Code review P1 #5: a Space presence burst for peers without a route queues nothing,
    /// and any number of wakes for one route coalesce into one entry.
    #[test]
    fn presence_bursts_coalesce_and_unrouted_wakes_cost_nothing() {
        let registry = DeliveryRetryWakeRegistry::new();
        let local = account(1);
        let routed = account(2);
        let inbox = registry.subscribe(local, [(local, routed)]);
        for index in 0..5_000_u32 {
            let mut bytes = [9_u8; 32];
            bytes[..4].copy_from_slice(&index.to_le_bytes());
            registry.signal(local, AccountId::from_bytes(bytes), true);
        }
        assert_eq!(inbox.pending_len(), 0);
        for index in 0..200 {
            registry.signal(local, routed, index == 100);
        }
        assert_eq!(inbox.pending_len(), 1);
        assert_eq!(
            inbox.take(),
            std::collections::BTreeMap::from([((local, routed), true)])
        );
        inbox.set_route((local, routed), false);
        registry.signal(local, routed, false);
        assert_eq!(inbox.pending_len(), 0, "a removed route takes no wakes");
    }

    #[tokio::test]
    async fn a_wake_before_the_runtime_waits_is_not_lost() {
        let registry = DeliveryRetryWakeRegistry::new();
        let key = (account(1), account(2));
        let inbox = registry.subscribe(key.0, [key]);
        registry.signal(key.0, key.1, false);
        tokio::time::timeout(std::time::Duration::from_secs(5), inbox.notified())
            .await
            .expect("the stored permit wakes the runtime");
        assert_eq!(inbox.take().get(&key), Some(&false));
        drop(inbox);
        registry.signal(key.0, key.1, false);
        assert!(registry.subscribe(key.0, []).take().is_empty());
    }
    #[tokio::test]
    async fn account_control_wake_works_without_a_route_and_stays_account_scoped() {
        let registry = DeliveryRetryWakeRegistry::new();
        let first = registry.subscribe(account(1), []);
        let other = registry.subscribe(account(2), []);
        registry.signal_account(account(1));
        tokio::time::timeout(std::time::Duration::from_millis(20), first.notified())
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), other.notified())
                .await
                .is_err()
        );
        assert!(first.take().is_empty());
    }
}
