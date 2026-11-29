mod destination;
pub(crate) use destination::current_peer_delivery_candidates;
mod diagnostics;
mod error;
mod mailbox;
mod policy;
pub(crate) mod recipient_devices;
pub(crate) mod unreachable_devices;
pub(crate) use destination::*;
pub use diagnostics::*;
pub use error::*;
use mailbox::*;
pub use policy::*;

use std::{
    collections::VecDeque, future::Future, num::NonZeroU16, pin::Pin, sync::Arc, task::Poll,
};

use hub_core::{
    friend::{FriendDecisionBody, FriendPacketBody},
    hub_card::HubCard,
    ids::{AccountId, DeliveryId, DeviceId, IrohEndpointId as HubIrohEndpointId, ManifestId},
    limits::{
        RETRY_INITIAL_DELAY_MS, RETRY_JITTER_PERCENT, RETRY_MAXIMUM_DELAY_MS, RETRY_MULTIPLIER,
    },
    wire::{PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    DialClass, FrameIoError, FriendControlBody, FriendPacketClient, FriendPacketClientError,
    FriendRequestClient, FriendRequestClientError, HubConnectError, HubStreamError, IrohEndpoint,
    IrohEndpointAddr, ProtocolResourceError, endpoint_addr_from_device_route,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, OutboxState, OutboxStatus, OutboxStoreError,
};
use tokio::time::{Timeout, error::Elapsed};

use crate::{ApplyReceiptError, HubApp, RelationshipDeliveryClosed, RelationshipDeliveryKey};

/// The most deliveries one due query of the outbox returns.
const MAX_DUE_QUERY_LIMIT: usize = 100;
/// How many of a route's due deliveries, in queue order, a flush looks over to send friend
/// requests and decisions ahead of its generic packets.
const CONTROL_FIRST_WINDOW: usize = 16;
/// D1 of P-MULTI-DEVICE-DM: an attempt dials every served device of the peer, at most this
/// many at once; a queued dial starts when one in flight ends. Eligibility includes
/// every active manifest entry; increasing membership never increases this budget.
const DIRECT_FAN_OUT_IN_FLIGHT: usize = hub_core::limits::ACCOUNT_DEVICE_NETWORK_CONCURRENCY;
const _: () = assert!(
    DIRECT_FAN_OUT_IN_FLIGHT
        <= hub_net::ProtocolLimits::for_protocol(hub_net::HubProtocol::FriendPacket).max_streams
);
const DIRECT_FAILOVER_CANDIDATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);
/// How long the other dials of an attempt may still answer after the first receipt.
const DIRECT_RECEIPT_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
const FAILOVER_MAILBOX_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);
/// Owner, 2026-10-14: how long an attempt's dials may go without a receipt before its mailbox
/// copy starts alongside them, when some device of the peer has a live link; with none, the
/// copy starts with the dials. A dial to an offline device ends only with its connect timeout
/// (10 s), and a sender closed or frozen meanwhile left the packet on itself until its next start.
const MAILBOX_HEDGE_DELAY: std::time::Duration =
    std::time::Duration::from_millis(crate::mailbox::send::LIVE_HEDGE_MS);
const _: () = assert!(
    MAILBOX_HEDGE_DELAY.as_millis()
        < hub_net::ProtocolLimits::for_protocol(hub_net::HubProtocol::FriendRequest)
            .post_alpn_accept_timeout
            .as_millis()
        && MAILBOX_HEDGE_DELAY.as_millis()
            < hub_net::ProtocolLimits::for_protocol(hub_net::HubProtocol::FriendPacket)
                .post_alpn_accept_timeout
                .as_millis()
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryRetryReport {
    pub attempted: u32,
    pub delivered: u32,
    pub deferred: u32,
    pub unsupported: u32,
    pub mailbox_acknowledged: u32,
    pub mailbox_failed: u32,
    /// Swarm spam run 3: deliveries whose direct dials all failed before
    /// reaching any device of the peer: the peer is unreachable now, which
    /// the retry runtime keeps per peer ([`DeliveryRetryBatch::with_skip_direct`]).
    pub direct_unreachable: u32,
    /// Swarm spam run 3: the route had more due deliveries than this batch
    /// took, which the retry runtime takes next ([`DeliveryRetryBatch`]).
    pub more_due: bool,
    /// The earliest retry time of a delivery this flush left pending, which the retry
    /// runtime sleeps until instead of sweeping on a timer.
    pub next_retry_at_ms: Option<u64>,
    pub(crate) exact_outcome: Option<ExactDeliveryRetryOutcome>,
}

/// Local cancellation commits no remote recall claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryCancelReport {
    /// Actual retained house outbox state after the cancellation transaction.
    pub status: OutboxStatus,
}

pub struct DeliveryRetry<'app> {
    app: &'app HubApp,
    friend_control: FriendRequestClient,
    friend_packet: FriendPacketClient,
    policy: RetryPolicy,
    #[cfg(test)]
    direct_send_hook: Option<DirectSendHook>,
    #[cfg(test)]
    contact_acceptance_hook: Option<ContactAcceptanceHook>,
    #[cfg(test)]
    after_direct_hook: Option<AfterDirectHook>,
    #[cfg(test)]
    mailbox_submit_hook: Option<MailboxTransportHook>,
    /// Unit tests see a live link to the peer unless a test says otherwise (`None` asks the
    /// endpoint), so their attempts hedge the mailbox copy at [`MAILBOX_HEDGE_DELAY`].
    #[cfg(test)]
    live_link_hook: Option<bool>,
}

#[cfg(test)]
type DirectSendHook = Arc<
    dyn Fn(
            IrohEndpointAddr,
            &hub_core::packet::PacketEnvelope,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<Option<hub_net::FriendReceipt>, DirectSendFailure>,
                    > + Send,
            >,
        > + Send
        + Sync,
>;

#[cfg(test)]
type ContactAcceptanceHook = Arc<dyn Fn(AccountId, AccountId) -> bool + Send + Sync>;

#[cfg(test)]
type AfterDirectHook = Arc<dyn Fn(DeliveryId) + Send + Sync>;

#[cfg(test)]
type MailboxTransportHook = Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send>> + Send + Sync,
>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeliverySnapshot {
    delivery_id: DeliveryId,
    delivery_revision: u32,
    packet_id: hub_core::ids::PacketId,
    state: OutboxState,
}

impl DeliverySnapshot {
    fn new(delivery: &hub_store::OutboxDelivery) -> Self {
        Self {
            delivery_id: delivery.envelope.delivery_id,
            delivery_revision: delivery.envelope.delivery_revision,
            packet_id: delivery.envelope.packet_id,
            state: delivery.state,
        }
    }

    fn matches(self, delivery: &hub_store::OutboxDelivery) -> bool {
        delivery.envelope.delivery_id == self.delivery_id
            && delivery.envelope.delivery_revision == self.delivery_revision
            && delivery.envelope.packet_id == self.packet_id
            && delivery.state == self.state
    }
}

/// One dial of a fan-out: the transport outcome within `DIRECT_FAILOVER_CANDIDATE_TIMEOUT`.
type DirectDial<'attempt> = Pin<Box<dyn Future<Output = DirectDialOutput> + Send + 'attempt>>;
type DirectDialOutput =
    Result<Result<Option<hub_net::FriendReceipt>, DirectSendFailure>, DeliveryRetryError>;

/// A dial of a fan-out and the endpoint id of the device it dials.
struct QueuedDial<'attempt> {
    endpoint: [u8; 32],
    dial: DirectDial<'attempt>,
}

struct DirectFanOut<'attempt> {
    endpoint: &'attempt IrohEndpoint,
    local_device: &'attempt DeviceKeyBundle,
    mailbox: Option<&'attempt DeliveryMailboxTarget>,
    envelope: Arc<hub_core::packet::PacketEnvelope>,
    snapshot: DeliverySnapshot,
    exact_lane: Option<ExactDeliveryLane>,
    now_ms: u64,
}

enum DirectFanOutExit<'attempt> {
    Finished(Box<DirectFanOutOutcome<'attempt>>),
    RelationshipClosed { attempted: bool },
    DeliveryChanged,
}

struct DirectFanOutOutcome<'attempt> {
    attempted: bool,
    delivered: bool,
    /// Some dial reached a device of the peer, or failed for a reason other
    /// than reaching it (its authority, an unsupported packet).
    reached: bool,
    diagnostic_outcome: LocalDiagnosticOutcome,
    exact_failure: Option<ExactDeliveryFailure>,
    /// The pending delivery as the last undelivered result found it.
    latest: Option<hub_store::OutboxDelivery>,
    /// The mailbox copy the attempt started alongside its dials, once it settled.
    hedged: Option<HedgedCopy>,
    /// What a delivered attempt still owes the devices without a receipt ([`FanOutTail`]).
    tail: Option<FanOutTail<'attempt>>,
}

/// Report A (2026-11-12): what a fan-out still owes once its first receipt delivered the
/// packet. The other dials may answer within [`DIRECT_RECEIPT_GRACE`], then one mailbox copy
/// serves the slot devices without a receipt (P-MULTI-DEVICE-DM D1.3). It runs beside the
/// route's next deliveries, never ahead of them: one offline device of a friend held each
/// message of a burst for the whole grace. Losing it loses no copy: the receipt that delivered
/// the packet left the mailbox send intent owing it, and that soft work outlives this process.
struct FanOutTail<'attempt> {
    dials: VecDeque<QueuedDial<'attempt>>,
    /// A mailbox copy already under way when the first receipt came.
    hedge: Option<MailboxHedge<'attempt>>,
    /// The attempt's mailbox copy already settled.
    copied: bool,
    answered: Vec<(DeviceId, u32)>,
    lock: Arc<tokio::sync::Mutex<()>>,
    envelope: Arc<hub_core::packet::PacketEnvelope>,
    endpoint: &'attempt IrohEndpoint,
    mailbox: Option<&'attempt DeliveryMailboxTarget>,
    now_ms: u64,
}

impl FanOutTail<'_> {
    /// `None` when nothing is left: no dial waits and no device lacks its copy.
    fn needed(self) -> Option<Self> {
        (!self.dials.is_empty()
            || self.hedge.is_some()
            || (!self.copied && leaves_unanswered_devices(&self.envelope, &self.answered)))
        .then_some(self)
    }
}

type TailWork<'attempt> = Pin<Box<dyn Future<Output = DeliveryRetryReport> + Send + 'attempt>>;

/// The [`FanOutTail`]s of one route flush, with the mailbox copies those that ended made. Each
/// is bounded by the grace and the mailbox's deadline. Dropping them stops their dials and
/// copies; the mailbox send intents keep the copies owed.
#[must_use]
#[derive(Default)]
pub(crate) struct FanOutTails<'attempt> {
    pending: Vec<TailWork<'attempt>>,
    settled: DeliveryRetryReport,
}

impl<'attempt> FanOutTails<'attempt> {
    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    fn push(&mut self, tail: TailWork<'attempt>) {
        self.pending.push(tail);
    }

    /// Polls every tail once, keeping the copies of those that ended; ready once none is left.
    fn poll_pending(&mut self, context: &mut std::task::Context<'_>) -> Poll<()> {
        let Self { pending, settled } = self;
        pending.retain_mut(|tail| match tail.as_mut().poll(context) {
            Poll::Ready(copies) => {
                absorb_tail_copies(settled, copies);
                false
            }
            Poll::Pending => true,
        });
        if pending.is_empty() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Runs `work` with the tails running alongside it.
    async fn drive<Work: Future>(&mut self, work: Work) -> Work::Output {
        let mut work = std::pin::pin!(work);
        std::future::poll_fn(|context| {
            let _ = self.poll_pending(context);
            work.as_mut().poll(context)
        })
        .await
    }

    /// Takes over `other`'s tails, as the retry runtime keeps a route's tails across flushes.
    #[cfg(test)]
    fn adopt(&mut self, other: Self) {
        self.pending.extend(other.pending);
        absorb_tail_copies(&mut self.settled, other.settled);
    }

    /// Runs every tail to its end; the mailbox copies they made.
    pub(crate) async fn finish(mut self) -> DeliveryRetryReport {
        std::future::poll_fn(|context| self.poll_pending(context)).await;
        self.settled
    }
}

/// Adds the mailbox copies of finished tails to a flush's report.
fn absorb_tail_copies(report: &mut DeliveryRetryReport, tails: DeliveryRetryReport) {
    report.mailbox_acknowledged = report
        .mailbox_acknowledged
        .saturating_add(tails.mailbox_acknowledged);
    report.mailbox_failed = report.mailbox_failed.saturating_add(tails.mailbox_failed);
}

/// One mailbox maintenance within [`FAILOVER_MAILBOX_TIMEOUT`].
type MailboxAttempt = Result<Result<MailboxMaintenance, DeliveryRetryError>, Elapsed>;

/// The mailbox copy of an attempt that starts alongside its direct dials: once no receipt came
/// within [`MAILBOX_HEDGE_DELAY`], or with the dials when no device of the peer has a live link.
/// It is the attempt's one mailbox maintenance, so a delivery revision still gets one copy; a
/// receipt that comes first leaves it unstarted. The pass polls it with the dials, so it takes
/// no task of its own.
struct MailboxHedge<'attempt> {
    /// Until when no receipt holds the copy back; `None` once it started.
    start: Option<Pin<Box<tokio::time::Sleep>>>,
    work: Pin<Box<dyn Future<Output = MailboxAttempt> + Send + 'attempt>>,
}

struct HedgedCopy {
    copied: MailboxAttempt,
}

enum FanOutEvent {
    Dial(Option<Box<([u8; 32], DirectDialOutput)>>),
    HedgeStarted,
    HedgeSettled(MailboxAttempt),
}

/// The hedge's next step: its start, then its settled copy; never without one.
async fn hedge_step(hedge: Option<&mut MailboxHedge<'_>>) -> FanOutEvent {
    let Some(hedge) = hedge else {
        return std::future::pending().await;
    };
    if let Some(start) = hedge.start.as_mut() {
        start.as_mut().await;
        hedge.start = None;
        return FanOutEvent::HedgeStarted;
    }
    FanOutEvent::HedgeSettled(hedge.work.as_mut().await)
}

/// D1.3 of P-MULTI-DEVICE-DM: a delivered friend packet still needs a mailbox copy while some
/// slot device of it gave no receipt.
/// What a route sweep does after one delivery.
enum DeliveryFlow {
    Next,
    Stop,
}

fn leaves_unanswered_devices(
    envelope: &hub_core::packet::PacketEnvelope,
    answered: &[(DeviceId, u32)],
) -> bool {
    matches!(
        envelope.kind,
        PacketKind::GENERIC | PacketKind::FRIEND_DECISION
    ) && envelope
        .recipient_key_slots
        .as_slice()
        .iter()
        .any(|slot| !answered.contains(&(slot.target_device, slot.target_device_generation)))
}

fn count_mailbox_copy(report: &mut DeliveryRetryReport, copied: &MailboxAttempt) {
    match copied {
        Ok(Ok(MailboxMaintenance::Acknowledged)) => {
            report.mailbox_acknowledged = report.mailbox_acknowledged.saturating_add(1);
        }
        Ok(Ok(MailboxMaintenance::NotDue)) => {}
        Ok(Ok(MailboxMaintenance::Failed | MailboxMaintenance::Refused) | Err(_)) | Err(_) => {
            report.mailbox_failed = report.mailbox_failed.saturating_add(1);
        }
    }
}

/// The next finished dial among the first `DIRECT_FAN_OUT_IN_FLIGHT` queued ones, with the
/// endpoint id it dialed. A dial further back is not polled yet, so neither its transport nor
/// its timeout has started.
async fn next_direct_result(
    dials: &mut VecDeque<QueuedDial<'_>>,
) -> Option<([u8; 32], DirectDialOutput)> {
    if dials.is_empty() {
        return None;
    }
    std::future::poll_fn(|context| {
        let ready = dials
            .iter_mut()
            .take(DIRECT_FAN_OUT_IN_FLIGHT)
            .enumerate()
            .find_map(|(index, queued)| match queued.dial.as_mut().poll(context) {
                Poll::Ready(output) => Some((index, queued.endpoint, output)),
                Poll::Pending => None,
            });
        match ready {
            Some((index, endpoint, output)) => {
                dials.remove(index);
                Poll::Ready(Some((endpoint, output)))
            }
            None => Poll::Pending,
        }
    })
    .await
}

fn receipt_device(receipt: &hub_net::FriendReceipt) -> (DeviceId, u32) {
    let unsigned = &receipt.body.receipt.unsigned;
    (
        unsigned.receiving_device,
        unsigned.receiving_device_generation,
    )
}

/// Current local author for repository-backed contact placement, independent of live routes.
#[derive(Clone, Debug)]
pub struct DeliveryMailboxTarget {
    local_account: AccountId,
    peer_account: AccountId,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_endpoint_id: HubIrohEndpointId,
}
impl DeliveryMailboxTarget {
    pub(crate) fn same_route_as(&self, other: &Self) -> bool {
        self.local_account == other.local_account
            && self.peer_account == other.peer_account
            && self.sender_manifest_id == other.sender_manifest_id
            && self.sender_endpoint_id == other.sender_endpoint_id
            && same_device_bundle(self.sender.as_ref(), other.sender.as_ref())
    }
}
fn same_device_bundle(left: &DeviceKeyBundle, right: &DeviceKeyBundle) -> bool {
    left.device_id() == right.device_id()
        && left.generation() == right.generation()
        && left.signing_key().public_key() == right.signing_key().public_key()
        && left.encryption_key().public_key() == right.encryption_key().public_key()
}

#[derive(Clone, Copy, Debug)]
pub struct DeliveryRetryTarget<'route> {
    pub destination: &'route IrohEndpointAddr,
    pub mailbox: Option<&'route DeliveryMailboxTarget>,
    pub local_device: &'route DeviceKeyBundle,
    pub local_account: AccountId,
    pub peer_account: AccountId,
}

#[derive(Clone, Debug)]
pub(crate) struct DeliveryRetryBatch {
    now_ms: u64,
    limit: usize,
    reset_backoff: bool,
    delivery_id: Option<DeliveryId>,
    owned_removals_only: bool,
    mailbox_only: bool,
    skip_direct: bool,
}

impl DeliveryRetryBatch {
    pub(crate) const fn route(now_ms: u64, limit: usize, reset_backoff: bool) -> Self {
        Self {
            now_ms,
            limit,
            reset_backoff,
            delivery_id: None,
            owned_removals_only: false,
            mailbox_only: false,
            skip_direct: false,
        }
    }

    /// Swarm spam run 3: the peer is known unreachable, so this batch dials
    /// none of its devices -- neither the delivery nor a manifest refresh --
    /// and only leaves each delivery in the peer's mailbox; a delivery with a
    /// current copy there is only deferred. The first failed mailbox submit
    /// ends the batch, so the mailbox's quotas and rate limits are met with
    /// the deliveries' own backoff. Direct delivery comes back with the peer
    /// (its receipts settle what the mailbox already holds).
    pub(crate) const fn with_skip_direct(mut self, skip: bool) -> Self {
        self.skip_direct = skip;
        self
    }

    pub(crate) const fn with_mailbox_only(mut self, restricted: bool) -> Self {
        self.mailbox_only = restricted;
        self
    }

    pub(crate) const fn with_owned_removals_only(mut self, restricted: bool) -> Self {
        self.owned_removals_only = restricted;
        self
    }

    pub(crate) const fn delivery(now_ms: u64, delivery_id: DeliveryId) -> Self {
        Self::exact_delivery(now_ms, delivery_id, true)
    }

    pub(crate) const fn exact_delivery(
        now_ms: u64,
        delivery_id: DeliveryId,
        reset_backoff: bool,
    ) -> Self {
        Self {
            now_ms,
            limit: 1,
            reset_backoff,
            delivery_id: Some(delivery_id),
            owned_removals_only: false,
            mailbox_only: false,
            skip_direct: false,
        }
    }
}

impl<'app> DeliveryRetry<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            friend_control: FriendRequestClient::new(),
            friend_packet: FriendPacketClient::new()
                .with_connection_pool(app.friend_packet_connections.clone()),
            policy: RetryPolicy::default(),
            #[cfg(test)]
            direct_send_hook: None,
            #[cfg(test)]
            contact_acceptance_hook: None,
            #[cfg(test)]
            after_direct_hook: None,
            #[cfg(test)]
            mailbox_submit_hook: None,
            #[cfg(test)]
            live_link_hook: Some(true),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Scheduled route flushes dial on the background lane; a person's
    /// explicit send keeps the interactive lane, so offline peers retried in
    /// the background cannot spend its dial places.
    pub(crate) fn with_dial_class(mut self, class: DialClass) -> Self {
        self.friend_packet = self.friend_packet.with_dial_class(class);
        self
    }

    #[cfg(test)]
    fn with_direct_send_hook(mut self, hook: DirectSendHook) -> Self {
        self.direct_send_hook = Some(hook);
        self
    }

    #[cfg(test)]
    fn with_contact_acceptance_hook(mut self, hook: ContactAcceptanceHook) -> Self {
        self.contact_acceptance_hook = Some(hook);
        self
    }

    #[cfg(test)]
    fn with_after_direct_hook(mut self, hook: AfterDirectHook) -> Self {
        self.after_direct_hook = Some(hook);
        self
    }

    #[cfg(test)]
    fn with_mailbox_submit_hook(mut self, hook: MailboxTransportHook) -> Self {
        self.mailbox_submit_hook = Some(hook);
        self
    }

    /// `None` asks the endpoint, as outside tests.
    #[cfg(test)]
    fn with_live_link_hook(mut self, live: Option<bool>) -> Self {
        self.live_link_hook = live;
        self
    }

    /// Cancels local work atomically; uncertain copies remain exact Status work.
    pub async fn cancel_local(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<DeliveryCancelReport, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        let delivery = self
            .app
            .store()
            .outbox()
            .get(delivery_id)?
            .ok_or(OutboxStoreError::DeliveryNotFound)?;
        if delivery.state != OutboxState::Pending {
            return Err(OutboxStoreError::NotPending.into());
        }
        if delivery.envelope.from_account != local_account
            || delivery.envelope.to_account != peer_account
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let status = self
            .app
            .store()
            .outbox()
            .cancel(delivery_id, cancelled_at_ms)?;
        self.app.dm_delivery_settled(delivery_id);
        Ok(DeliveryCancelReport { status })
    }

    pub async fn flush_route(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::route(now_ms, limit, false),
        )
        .await
    }

    pub async fn flush_route_after_recovery(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        now_ms: u64,
        limit: usize,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::route(now_ms, limit, true),
        )
        .await
    }

    /// Runs `batch` and then what its delivered fan-outs still owe ([`FanOutTail`]), whose
    /// mailbox copies the report counts.
    pub(crate) async fn flush_route_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        refresh: Option<&DeliveryManifestRefreshContext>,
        batch: DeliveryRetryBatch,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let (result, tails) = self
            .flush_route_detaching(endpoint, target, refresh, batch)
            .await;
        let copies = tails.finish().await;
        result.map(|mut report| {
            absorb_tail_copies(&mut report, copies);
            report
        })
    }

    /// Runs `batch`, returning once its own deliveries are done (Report A): what its delivered
    /// fan-outs still owe comes back as [`FanOutTails`] for the caller to run, beside the
    /// route's next flush. Within the batch they run beside its later deliveries.
    pub(crate) async fn flush_route_detaching<'attempt>(
        &'attempt self,
        endpoint: &'attempt IrohEndpoint,
        target: DeliveryRetryTarget<'attempt>,
        refresh: Option<&'attempt DeliveryManifestRefreshContext>,
        batch: DeliveryRetryBatch,
    ) -> (
        Result<DeliveryRetryReport, DeliveryRetryError>,
        FanOutTails<'attempt>,
    ) {
        let mut tails = FanOutTails::default();
        let result = self
            .flush_route_batch(endpoint, target, refresh, batch, &mut tails)
            .await;
        (result, tails)
    }

    async fn flush_route_batch<'attempt>(
        &'attempt self,
        endpoint: &'attempt IrohEndpoint,
        target: DeliveryRetryTarget<'attempt>,
        refresh: Option<&'attempt DeliveryManifestRefreshContext>,
        batch: DeliveryRetryBatch,
        tails: &mut FanOutTails<'attempt>,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        let DeliveryRetryBatch {
            now_ms,
            limit,
            reset_backoff,
            delivery_id,
            owned_removals_only,
            mailbox_only: restricted_mailbox_only,
            skip_direct,
        } = batch;
        // Swarm spam run 3: once one delivery of this batch found the peer
        // unreachable, the rest go to its mailbox without dialing it again.
        let mut skip_direct = skip_direct;
        let DeliveryRetryTarget {
            destination,
            mailbox,
            local_device,
            local_account,
            peer_account,
        } = target;
        let exact_lane = delivery_id.map(|_| ExactDeliveryLane::Generic);
        let due = match delivery_id {
            Some(delivery_id) => vec![
                self.app
                    .store()
                    .outbox()
                    .require_pending_delivery_for_route(local_account, peer_account, delivery_id)?,
            ],
            None => self.app.store().outbox().pending_due_for_route(
                if reset_backoff { u64::MAX } else { now_ms },
                local_account,
                peer_account,
                limit
                    .saturating_add(1)
                    .clamp(CONTROL_FIRST_WINDOW, MAX_DUE_QUERY_LIMIT),
            )?,
        };
        // A deferral waits its backoff from when its attempt ended, not from when this batch
        // began: an attempt whose dials and refreshes outlast the backoff (a dead device's dial
        // deadline is longer than the first backoffs) would otherwise be due again before the
        // flush returns, and, first in queue order, be taken again ahead of every later delivery.
        let batch_started = std::time::Instant::now();
        let attempt_ended_ms = || {
            now_ms.saturating_add(
                u64::try_from(batch_started.elapsed().as_millis()).unwrap_or(u64::MAX),
            )
        };
        let mut report = DeliveryRetryReport::default();
        // A friend's acceptance goes before what is queued to the same peer ahead of it: the
        // peer takes a generic packet only from an accepted contact, which the acceptance makes,
        // so a refused packet does not hold back the one that would let it through. A removal or
        // a withdrawal keeps its place, so messages queued before it still arrive first. The
        // rest keep their queue order.
        let (mut due, rest): (Vec<_>, Vec<_>) = due.into_iter().partition(|delivery| {
            delivery_id.is_none()
                && Self::is_own_acceptance(self.app, local_device, local_account, delivery)
        });
        due.extend(rest);
        if delivery_id.is_none() && due.len() > limit {
            due.truncate(limit);
            report.more_due = true;
        }
        for queued_delivery in due {
            let delivery_id = queued_delivery.envelope.delivery_id;
            // One delivery that fails never fails the route's sweep: it is deferred by its own
            // backoff and the next one goes (an exact retry still reports its error).
            let deferred_before = report.deferred;
            let mut detached = None;
            let attempt = async {
                let lock = self
                    .app
                    .delivery_lock(delivery_id)
                    .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
                let guard = lock.lock().await;
                let Some(mut delivery) = self.app.store().outbox().get(delivery_id)? else {
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                    return Ok(DeliveryFlow::Next);
                };
                if delivery.state != OutboxState::Pending {
                    report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                    return Ok(DeliveryFlow::Next);
                }
                delivery = self
                    .app
                    .store()
                    .outbox()
                    .require_pending_delivery_for_route(local_account, peer_account, delivery_id)?;
                if owned_removals_only
                    && !crate::queued_friend_control::is_owned_pending_removal(
                        self.app,
                        local_device,
                        local_account,
                        &delivery,
                    )
                    .map_err(|error| DeliveryRetryError::OwnedControlSource(Box::new(error)))?
                {
                    Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                    return Ok(DeliveryFlow::Next);
                }
                match self.validate_final_friend_packet_content(&delivery.envelope) {
                    Ok(()) => {}
                    Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                        Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                        return Ok(DeliveryFlow::Next);
                    }
                    Err(error) => return Err(error),
                }
                if !reset_backoff && delivery.next_retry_at_ms > now_ms {
                    report.exact_outcome = exact_lane.map(|lane| {
                        ExactDeliveryRetryOutcome::BackoffWaiting(exact_backoff(
                            lane,
                            delivery.attempt_count,
                            now_ms,
                            delivery.next_retry_at_ms,
                        ))
                    });
                    return Ok(DeliveryFlow::Next);
                }
                if self.expire_session_control_if_due(&delivery, now_ms)? {
                    report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                    return Ok(DeliveryFlow::Next);
                }
                let mut snapshot = DeliverySnapshot::new(&delivery);
                drop(guard);

                let mut direct_destination = destination.clone();
                // This lane has no direct/private-protocol permit. Historical card material can
                // only locate a broker while current root evidence supplies encryption authority.
                if restricted_mailbox_only
                    && (delivery.envelope.kind != PacketKind::GENERIC || owned_removals_only)
                {
                    Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                    return Ok(DeliveryFlow::Next);
                }
                let mailbox_only = restricted_mailbox_only
                    || (delivery.envelope.kind == PacketKind::GENERIC
                        && !owned_removals_only
                        && matches!(
                            self.app.store().peer_destinations().prepare_current(
                                local_account,
                                peer_account,
                                None
                            ),
                            Err(hub_store::PeerDestinationStoreError::AuthorityMismatch)
                        ));
                if mailbox_only {
                    let target = mailbox.ok_or(DeliveryRetryError::MailboxRouteStale)?;
                    target.validate_current(self.app)?;
                    if !self.contact_is_accepted(local_account, peer_account)? {
                        report.exact_outcome =
                            exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed);
                        return Ok(DeliveryFlow::Next);
                    }
                }
                let reseal_device = refresh
                    .filter(|_| refreshes_stale_recipient_manifest(delivery.envelope.kind))
                    .map(|context| Arc::clone(&context.local_device))
                    .or_else(|| {
                        mailbox
                            .filter(|_| mailbox_only)
                            .map(|target| Arc::clone(&target.sender))
                    });
                // Test round 1, N3: a friend request or decision the recipient's
                // current manifest no longer opens is re-encrypted as a generic
                // packet is, so a recipient that added a device meanwhile still
                // gets it.
                if let Some(reseal_device) = reseal_device {
                    let current_manifest_id = if delivery.envelope.kind == PacketKind::GENERIC {
                        recipient_devices::current_manifest(self.app, local_account, peer_account)?
                            .manifest_id
                    } else {
                        current_peer_manifest_id(self.app, peer_account)?
                    };
                    if delivery.envelope.recipient_manifest_id != current_manifest_id
                        || self.unfrozen_sender_authority_changed(&delivery.envelope)?
                    {
                        if !self.source_revision_is_current(snapshot).await? {
                            let guard = lock.lock().await;
                            let refresh_exit =
                                if let Some(current) = self.current_if_exact(snapshot)? {
                                    report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                                    self.record_deferred(&current, attempt_ended_ms())?;
                                    report.deferred = report.deferred.saturating_add(1);
                                    ManifestRefreshExit::Deferred
                                } else {
                                    ManifestRefreshExit::DeliveryChanged
                                };
                            drop(guard);
                            report.exact_outcome =
                                exact_manifest_refresh_outcome(exact_lane, refresh_exit);
                            return Ok(DeliveryFlow::Next);
                        }
                        let mut entropy = OsEntropy;
                        match self
                            .refresh_delivery_or_defer_missing_source(
                                snapshot,
                                Arc::clone(&reseal_device),
                                &mut entropy,
                                now_ms,
                            )
                            .await?
                        {
                            DeliveryRefreshOutcome::Ready(_) => {}
                            DeliveryRefreshOutcome::Changed => {
                                report.exact_outcome =
                                    exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                                return Ok(DeliveryFlow::Next);
                            }
                            DeliveryRefreshOutcome::MissingSourceDeferred => {
                                report.deferred = report.deferred.saturating_add(1);
                                report.exact_outcome = exact_manifest_refresh_outcome(
                                    exact_lane,
                                    ManifestRefreshExit::Deferred,
                                );
                                return Ok(DeliveryFlow::Next);
                            }
                        }
                        let guard = lock.lock().await;
                        let Some(current) = self.app.store().outbox().get(delivery_id)? else {
                            report.exact_outcome =
                                exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                            return Ok(DeliveryFlow::Next);
                        };
                        delivery = current;
                        if delivery.state != OutboxState::Pending {
                            report.exact_outcome =
                                exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                            return Ok(DeliveryFlow::Next);
                        }
                        if self.expire_session_control_if_due(&delivery, now_ms)? {
                            report.exact_outcome =
                                exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                            return Ok(DeliveryFlow::Next);
                        }
                        snapshot = DeliverySnapshot::new(&delivery);
                        if !mailbox_only && let Some(refresh) = refresh {
                            direct_destination = refresh.current_peer_destination(
                                local_account,
                                peer_account,
                                now_ms,
                                Some(destination),
                            )?;
                        }
                        drop(guard);
                    }
                }

                let mut envelope = Arc::new(delivery.envelope.clone());
                if !matches!(
                    envelope.kind,
                    PacketKind::FRIEND_DECISION | PacketKind::GENERIC
                ) {
                    report.unsupported = report.unsupported.saturating_add(1);
                    report.exact_outcome = exact_lane.map(|lane| {
                        ExactDeliveryRetryOutcome::Failed(
                            DirectSendFailure::Unsupported.diagnostic(lane),
                        )
                    });
                    return Ok(DeliveryFlow::Next);
                }
                match self.validate_final_friend_packet_content(&envelope) {
                    Ok(()) => {}
                    Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                        Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                        return Ok(DeliveryFlow::Next);
                    }
                    Err(error) => return Err(error),
                }
                // A peer known unreachable is not dialed, so no direct outcome
                // is recorded for this delivery.
                let undialed_unreachable = skip_direct && !mailbox_only;
                let (direct_candidates, live_link) = if mailbox_only || skip_direct {
                    (Vec::new(), false)
                } else if let Some(refresh) = refresh {
                    refresh
                        .current_peer_candidates(
                            endpoint,
                            local_account,
                            peer_account,
                            now_ms,
                            &direct_destination,
                        )
                        .await?
                } else {
                    let live_link =
                        recipient_devices::has_live_link(endpoint, direct_destination.id).await;
                    (vec![direct_destination.clone()], live_link)
                };
                let direct_candidates = self.app.unreachable_devices.dialable(direct_candidates);

                let hedge = self.mailbox_hedge(
                    endpoint,
                    mailbox,
                    Arc::clone(&envelope),
                    now_ms,
                    &direct_candidates,
                    live_link,
                );
                let fan_out = self
                    .direct_fan_out(
                        DirectFanOut {
                            endpoint,
                            local_device,
                            mailbox,
                            envelope: Arc::clone(&envelope),
                            snapshot,
                            exact_lane,
                            now_ms,
                        },
                        direct_candidates,
                        hedge,
                    )
                    .await?;
                let Some(fan_out) = Self::record_fan_out_exit(&mut report, exact_lane, fan_out)
                else {
                    return Ok(DeliveryFlow::Next);
                };
                if let Some(current) = fan_out.latest {
                    delivery = current;
                }
                let mut hedged = fan_out.hedged;
                if fan_out.delivered {
                    self.record_direct_diagnostic(
                        local_account,
                        &envelope,
                        now_ms,
                        fan_out.diagnostic_outcome,
                    );
                    if let Some(hedged) = hedged {
                        count_mailbox_copy(&mut report, &hedged.copied);
                    }
                    detached = fan_out.tail;
                    return Ok(DeliveryFlow::Next);
                }
                let mut diagnostic_outcome = fan_out.diagnostic_outcome;
                let mut exact_failure = fan_out.exact_failure;
                if !fan_out.attempted && !mailbox_only {
                    replace_exact_attempt_failure(&mut exact_failure, exact_lane, None, Some(50));
                }
                if fan_out.attempted && !fan_out.reached {
                    report.direct_unreachable = report.direct_unreachable.saturating_add(1);
                    skip_direct = true;
                }
                #[cfg(test)]
                if let Some(hook) = &self.after_direct_hook {
                    hook(delivery_id);
                }

                self.run_packet_network_attempt(&envelope, async {}).await?;

                // Asking the responder for its manifest needs an accepted contact
                // on both sides, which a friend request or decision in flight
                // lacks, so control packets refresh only above, from a manifest
                // this device learned otherwise.
                // A peer no dial reached answers no manifest refresh either.
                if !mailbox_only
                    && !skip_direct
                    && let Some(refresh) = refresh.filter(|_| envelope.kind == PacketKind::GENERIC)
                {
                    let before = current_peer_manifest_id(self.app, peer_account)?;
                    if before == envelope.recipient_manifest_id {
                        let mut entropy = OsEntropy;
                        let refresh_attempt = self
                            .run_packet_network_attempt(
                                &envelope,
                                refresh
                                    .app
                                    .manifest_refresh()
                                    .refresh_accepted_contact_any_device(
                                        endpoint,
                                        local_account,
                                        refresh.local_device.as_ref(),
                                        peer_account,
                                        None,
                                        &mut entropy,
                                    ),
                            )
                            .await;
                        let Some(refreshed) = Self::finish_network_attempt(refresh_attempt)? else {
                            report.exact_outcome = exact_manifest_refresh_outcome(
                                exact_lane,
                                ManifestRefreshExit::RelationshipClosed,
                            );
                            return Ok(DeliveryFlow::Next);
                        };
                        let guard = lock.lock().await;
                        let Some(current) = self.current_if_exact(snapshot)? else {
                            report.exact_outcome = exact_manifest_refresh_outcome(
                                exact_lane,
                                ManifestRefreshExit::DeliveryChanged,
                            );
                            return Ok(DeliveryFlow::Next);
                        };
                        delivery = current;
                        drop(guard);
                        if refreshed.is_ok()
                            && (current_peer_manifest_id(self.app, peer_account)?
                                != envelope.recipient_manifest_id
                                || self.unfrozen_sender_authority_changed(&envelope)?)
                        {
                            if self.source_revision_is_current(snapshot).await? {
                                delivery = match self
                                    .refresh_delivery_or_defer_missing_source(
                                        snapshot,
                                        Arc::clone(&refresh.local_device),
                                        &mut entropy,
                                        now_ms,
                                    )
                                    .await?
                                {
                                    DeliveryRefreshOutcome::Ready(delivery) => *delivery,
                                    DeliveryRefreshOutcome::Changed => {
                                        report.exact_outcome = exact_manifest_refresh_outcome(
                                            exact_lane,
                                            ManifestRefreshExit::DeliveryChanged,
                                        );
                                        return Ok(DeliveryFlow::Next);
                                    }
                                    DeliveryRefreshOutcome::MissingSourceDeferred => {
                                        report.deferred = report.deferred.saturating_add(1);
                                        report.exact_outcome = exact_manifest_refresh_outcome(
                                            exact_lane,
                                            ManifestRefreshExit::Deferred,
                                        );
                                        return Ok(DeliveryFlow::Next);
                                    }
                                };
                                if delivery.state != OutboxState::Pending {
                                    report.exact_outcome = exact_manifest_refresh_outcome(
                                        exact_lane,
                                        ManifestRefreshExit::Resolved,
                                    );
                                    return Ok(DeliveryFlow::Next);
                                }
                                snapshot = DeliverySnapshot::new(&delivery);
                                envelope = Arc::new(delivery.envelope.clone());
                                match self.validate_final_friend_packet_content(&envelope) {
                                    Ok(()) => {}
                                    Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                                        Self::classify_unsupported_friend_packet_content(
                                            &mut report,
                                            exact_lane,
                                        );
                                        return Ok(DeliveryFlow::Next);
                                    }
                                    Err(error) => return Err(error),
                                }
                                let (candidates, live_link) = refresh
                                    .current_peer_candidates(
                                        endpoint,
                                        local_account,
                                        peer_account,
                                        now_ms,
                                        destination,
                                    )
                                    .await?;
                                let candidates = self.app.unreachable_devices.dialable(candidates);
                                let hedge = self.mailbox_hedge(
                                    endpoint,
                                    mailbox,
                                    Arc::clone(&envelope),
                                    now_ms,
                                    &candidates,
                                    live_link,
                                );
                                let fan_out = self
                                    .direct_fan_out(
                                        DirectFanOut {
                                            endpoint,
                                            local_device,
                                            mailbox,
                                            envelope: Arc::clone(&envelope),
                                            snapshot,
                                            exact_lane,
                                            now_ms,
                                        },
                                        candidates,
                                        hedge,
                                    )
                                    .await?;
                                let Some(fan_out) =
                                    Self::record_fan_out_exit(&mut report, exact_lane, fan_out)
                                else {
                                    return Ok(DeliveryFlow::Next);
                                };
                                if let Some(current) = fan_out.latest {
                                    delivery = current;
                                }
                                // The first attempt's copy served the retired revision.
                                hedged = fan_out.hedged;
                                if fan_out.delivered {
                                    self.record_direct_diagnostic(
                                        local_account,
                                        &envelope,
                                        now_ms,
                                        fan_out.diagnostic_outcome,
                                    );
                                    if let Some(hedged) = hedged {
                                        count_mailbox_copy(&mut report, &hedged.copied);
                                    }
                                    detached = fan_out.tail;
                                    return Ok(DeliveryFlow::Next);
                                }
                                if fan_out.attempted {
                                    diagnostic_outcome = fan_out.diagnostic_outcome;
                                    exact_failure = fan_out.exact_failure;
                                }
                            } else {
                                report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                            }
                        }
                    }
                }
                match self.validate_final_friend_packet_content(&envelope) {
                    Ok(()) => {}
                    Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                        Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                        return Ok(DeliveryFlow::Next);
                    }
                    Err(error) => return Err(error),
                }
                // A copy the attempt already started alongside its dials is this attempt's one.
                let copied = match hedged.take() {
                    Some(HedgedCopy { copied }) => copied,
                    None => {
                        run_bounded_mailbox_work(self.maintain_mailbox_after_direct(
                            endpoint,
                            mailbox,
                            &delivery.envelope,
                            now_ms,
                        ))
                        .await
                    }
                };
                let mailbox_result = match copied {
                    Ok(result) => result,
                    Err(_) => Ok(MailboxMaintenance::Failed),
                };
                let mailbox_result = match mailbox_result {
                    Err(DeliveryRetryError::RelationshipClosed(_)) => {
                        report.exact_outcome = exact_failure.map_or_else(
                            || exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed),
                            |failure| Some(ExactDeliveryRetryOutcome::Failed(failure)),
                        );
                        return Ok(DeliveryFlow::Next);
                    }
                    result => result,
                };
                let guard = lock.lock().await;
                let Some(current) = self.current_if_exact(snapshot)? else {
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                    return Ok(DeliveryFlow::Next);
                };
                if matches!(&mailbox_result, Err(DeliveryRetryError::MailboxFetch(error))
                    if matches!(error.as_ref(), crate::mailbox::fetch::FetchError::Busy))
                {
                    let retry = self
                        .app
                        .message_clock()
                        .now_ms(hub_core::time::unix_now_ms_saturating())
                        .saturating_add(1000);
                    report.next_retry_at_ms =
                        Some(report.next_retry_at_ms.map_or(retry, |at| at.min(retry)));
                    return Ok(DeliveryFlow::Next);
                }
                let mailbox_refused = matches!(mailbox_result, Ok(MailboxMaintenance::Refused));
                match mailbox_result {
                    Ok(MailboxMaintenance::NotDue) => {}
                    Ok(MailboxMaintenance::Acknowledged) => {
                        report.mailbox_acknowledged = report.mailbox_acknowledged.saturating_add(1);
                    }
                    Ok(MailboxMaintenance::Failed | MailboxMaintenance::Refused) => {
                        report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                    }
                    Err(DeliveryRetryError::Outbox(error)) => return Err(error.into()),
                    Err(_) => report.mailbox_failed = report.mailbox_failed.saturating_add(1),
                }
                self.record_deferred(&current, attempt_ended_ms())?;
                report.deferred = report.deferred.saturating_add(1);
                if !undialed_unreachable {
                    self.record_direct_diagnostic(
                        local_account,
                        &envelope,
                        now_ms,
                        diagnostic_outcome,
                    );
                }
                report.exact_outcome = exact_failure.map_or_else(
                    || exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted),
                    |failure| Some(ExactDeliveryRetryOutcome::Failed(failure)),
                );
                drop(guard);
                if skip_direct && mailbox_refused {
                    // The mailbox turned one down -- a rate limit, a full inbox,
                    // no route: the rest wait for their own retries.
                    return Ok(DeliveryFlow::Stop);
                }
                Ok::<_, DeliveryRetryError>(DeliveryFlow::Next)
            };
            // Report A: the batch's earlier delivered fan-outs finish beside this delivery.
            let attempt = tails.drive(attempt).await;
            if let Some(tail) = detached.take() {
                tails.push(Box::pin(self.finish_fan_out_tail(tail)));
            }
            // A delivery this attempt deferred tells the runtime when its retry is due.
            if attempt.is_ok() && report.deferred > deferred_before {
                self.note_next_retry(&mut report, delivery_id)?;
            }
            match attempt {
                Ok(DeliveryFlow::Next) => {}
                Ok(DeliveryFlow::Stop) => break,
                Err(DeliveryRetryError::RelationshipClosed(_)) => {
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed);
                }
                Err(error)
                    if exact_lane.is_some()
                        || matches!(
                            error,
                            DeliveryRetryError::Outbox(_)
                                | DeliveryRetryError::CoordinationUnavailable
                        ) =>
                {
                    return Err(error);
                }
                Err(error) => {
                    tracing::warn!(
                        delivery = ?delivery_id,
                        peer = ?peer_account,
                        ?error,
                        "delivery retry: one delivery failed; the route goes on"
                    );
                    if self
                        .defer_failed_delivery(delivery_id, attempt_ended_ms())
                        .await?
                    {
                        report.deferred = report.deferred.saturating_add(1);
                        self.note_next_retry(&mut report, delivery_id)?;
                    }
                }
            }
        }
        debug_assert!(exact_lane.is_none() || report.exact_outcome.is_some());
        if report.delivered > 0 {
            // Settlement releases the owned-control guard. Ordinary accepted
            // contacts take only a cached point lookup here; ended pairs can
            // now publish their private retirement without suppressing delivery.
            if let Ok((view, _)) = self.app.action_projection(local_account) {
                let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
                let live = contacts
                    .binary_search_by_key(&peer_account, |contact| contact.peer_account)
                    .ok()
                    .is_some_and(|index| {
                        // Test 0.0.1 #62: an ignored request stays listed until removed.
                        matches!(
                            contacts[index].state,
                            hub_core::wire::ContactState::ACCEPTED
                                | hub_core::wire::ContactState::PENDING
                                | hub_core::wire::ContactState::IGNORED
                        )
                    });
                if !live && !view.retirements().contains_key(&peer_account) {
                    self.app
                        .friend_private_decisions()
                        .retire_ended_best_effort(local_device, peer_account, now_ms);
                }
            }
        }
        Ok(report)
    }

    fn current_if_exact(
        &self,
        snapshot: DeliverySnapshot,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        Ok(self
            .app
            .store()
            .outbox()
            .get(snapshot.delivery_id)?
            .filter(|delivery| snapshot.matches(delivery)))
    }

    async fn run_packet_network_attempt<Output, Work>(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
        work: Work,
    ) -> Result<Output, DeliveryRetryError>
    where
        Work: Future<Output = Output>,
    {
        if envelope.kind != PacketKind::GENERIC {
            return Ok(work.await);
        }

        let key = RelationshipDeliveryKey::new(envelope.from_account, envelope.to_account);
        let permit = self.app.relationship_delivery().acquire(key)?;
        if !self.contact_is_accepted(envelope.from_account, envelope.to_account)? {
            return Err(RelationshipDeliveryClosed::ClosedBeforeStart.into());
        }
        permit.run(work).await.map_err(Into::into)
    }

    fn finish_network_attempt<Output>(
        result: Result<Output, DeliveryRetryError>,
    ) -> Result<Option<Output>, DeliveryRetryError> {
        match result {
            Ok(output) => Ok(Some(output)),
            Err(DeliveryRetryError::RelationshipClosed(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The attempt's mailbox copy alongside its dials to `candidates` ([`MailboxHedge`]): none
    /// without a mailbox route or a dial.
    fn mailbox_hedge<'attempt>(
        &'attempt self,
        endpoint: &'attempt IrohEndpoint,
        mailbox: Option<&'attempt DeliveryMailboxTarget>,
        envelope: Arc<hub_core::packet::PacketEnvelope>,
        now_ms: u64,
        candidates: &[IrohEndpointAddr],
        live_link: bool,
    ) -> Option<MailboxHedge<'attempt>> {
        if mailbox.is_none() || candidates.is_empty() {
            return None;
        }
        #[cfg(test)]
        let live_link = self.live_link_hook.unwrap_or(live_link);
        if crate::message_history::is_direct_message_packet(&envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                revision = envelope.delivery_revision,
                live_link,
                "dm mailbox hedge: armed"
            );
        }
        let actions = crate::mailbox::send::live_actions(crate::mailbox::send::SendOpportunity {
            now_ms,
            live_link,
            live_started_at_ms: None,
            authority_ready: 0,
        });
        let start = actions.into_iter().find_map(|action| match action {
            crate::mailbox::send::SendWork::WaitUntil(at) => Some(Box::pin(tokio::time::sleep(
                std::time::Duration::from_millis(at.saturating_sub(now_ms)),
            ))),
            _ => None,
        });
        Some(MailboxHedge {
            start,
            // Bounded from its first poll, after any hedge delay, not from now.
            work: Box::pin(async move {
                run_bounded_mailbox_work(
                    self.maintain_mailbox_after_direct(endpoint, mailbox, &envelope, now_ms),
                )
                .await
            }),
        })
    }

    /// Network completion already applied exact-copy evidence in the current repository.
    async fn settle_hedged_copy(
        &self,
        lock: &tokio::sync::Mutex<()>,
        snapshot: DeliverySnapshot,
        copied: MailboxAttempt,
        outcome: &mut DirectFanOutOutcome<'_>,
    ) -> Result<(), DeliveryRetryError> {
        let _guard = lock.lock().await;
        outcome.latest = self.current_if_exact(snapshot)?;
        outcome.hedged = Some(HedgedCopy { copied });
        Ok(())
    }

    /// D1 of P-MULTI-DEVICE-DM: dials every candidate at once, at most
    /// `DIRECT_FAN_OUT_IN_FLIGHT` in flight. Each device answers with its own receipt; the
    /// first valid one delivers, and the attempt ends there: the other dials, which may still
    /// answer within `DIRECT_RECEIPT_GRACE`, and the copy for the devices without a receipt
    /// come back as its [`FanOutTail`]. Every dial stays bound to exact current authority in
    /// `send_direct`, so an unreachable device never blocks a reachable one. The `hedge` copy
    /// runs alongside the dials ([`MailboxHedge`]).
    async fn direct_fan_out<'attempt>(
        &'attempt self,
        attempt: DirectFanOut<'attempt>,
        candidates: Vec<IrohEndpointAddr>,
        mut hedge: Option<MailboxHedge<'attempt>>,
    ) -> Result<DirectFanOutExit<'attempt>, DeliveryRetryError> {
        let DirectFanOut {
            endpoint,
            local_device,
            mailbox,
            envelope,
            snapshot,
            exact_lane,
            now_ms,
        } = attempt;
        let lock = self
            .app
            .delivery_lock(snapshot.delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        // An async block starts its transport and its timeout only when first polled.
        let mut dials: VecDeque<QueuedDial<'attempt>> = candidates
            .into_iter()
            .map(|candidate| {
                let dialed = *candidate.id.as_bytes();
                let envelope = Arc::clone(&envelope);
                let dial: DirectDial<'attempt> = Box::pin(async move {
                    tokio::time::timeout(
                        DIRECT_FAILOVER_CANDIDATE_TIMEOUT,
                        self.run_packet_network_attempt(
                            &envelope,
                            self.send_direct(endpoint, candidate, local_device, &envelope),
                        ),
                    )
                    .await
                    .unwrap_or(Ok(Err(DirectSendFailure::Deadline)))
                });
                QueuedDial {
                    endpoint: dialed,
                    dial,
                }
            })
            .collect();
        let mut outcome = DirectFanOutOutcome {
            attempted: false,
            delivered: false,
            reached: false,
            diagnostic_outcome: LocalDiagnosticOutcome::TransportError,
            exact_failure: None,
            latest: None,
            hedged: None,
            tail: None,
        };
        loop {
            // A dial's result goes first: its receipt holds back a copy due at the same time.
            let event = tokio::select! {
                biased;
                next = next_direct_result(&mut dials) => FanOutEvent::Dial(next.map(Box::new)),
                event = hedge_step(hedge.as_mut()) => event,
            };
            let next = match event {
                FanOutEvent::Dial(next) => next.map(|output| *output),
                FanOutEvent::HedgeStarted => {
                    if crate::message_history::is_direct_message_packet(&envelope) {
                        tracing::info!(
                            delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                            revision = envelope.delivery_revision,
                            "dm mailbox hedge: no receipt yet, copy started"
                        );
                    }
                    continue;
                }
                FanOutEvent::HedgeSettled(copied) => {
                    hedge = None;
                    self.settle_hedged_copy(&lock, snapshot, copied, &mut outcome)
                        .await?;
                    continue;
                }
            };
            let Some((dialed, direct_attempt)) = next else {
                break;
            };
            let Some(direct_attempt) = Self::finish_network_attempt(direct_attempt)? else {
                return Ok(DirectFanOutExit::RelationshipClosed {
                    attempted: outcome.attempted,
                });
            };
            outcome.attempted = true;
            self.note_dial_result(dialed, &direct_attempt);
            outcome.reached |= match &direct_attempt {
                Ok(_) => true,
                Err(error) => !error.is_unreachable(),
            };
            let (receipt, transport_failure) = match direct_attempt {
                Ok(receipt) => (receipt, None),
                Err(error) => (None, exact_lane.map(|lane| error.diagnostic(lane))),
            };
            let guard = lock.lock().await;
            let Some(current) = self.current_if_exact(snapshot)? else {
                return Ok(DirectFanOutExit::DeliveryChanged);
            };
            outcome.latest = Some(current);
            let (delivered, diagnostic_outcome, receipt_failure) =
                self.apply_direct_receipt(receipt.as_ref(), now_ms);
            outcome.diagnostic_outcome = diagnostic_outcome;
            replace_exact_attempt_failure(
                &mut outcome.exact_failure,
                exact_lane,
                transport_failure,
                receipt_failure,
            );
            drop(guard);
            if delivered && let Some(receipt) = receipt.as_ref() {
                outcome.delivered = true;
                outcome.tail = FanOutTail {
                    dials,
                    // The peer holds the packet: a copy not started yet stays unstarted.
                    hedge: hedge.filter(|hedge| hedge.start.is_none()),
                    copied: outcome.hedged.is_some(),
                    answered: vec![receipt_device(receipt)],
                    lock,
                    envelope,
                    endpoint,
                    mailbox,
                    now_ms,
                }
                .needed();
                return Ok(DirectFanOutExit::Finished(Box::new(outcome)));
            }
        }
        // No receipt: a copy under way finishes.
        if let Some(hedge) = hedge.filter(|hedge| hedge.start.is_none()) {
            let copied = hedge.work.await;
            self.settle_hedged_copy(&lock, snapshot, copied, &mut outcome)
                .await?;
        }
        Ok(DirectFanOutExit::Finished(Box::new(outcome)))
    }

    /// Runs what a delivered fan-out still owes ([`FanOutTail`]): its other dials until they
    /// end or the grace does, each further receipt settling as already delivered, then one
    /// mailbox copy when some slot device gave none. The mailbox copies it made.
    async fn finish_fan_out_tail<'attempt>(
        &'attempt self,
        tail: FanOutTail<'attempt>,
    ) -> DeliveryRetryReport {
        let FanOutTail {
            mut dials,
            mut hedge,
            mut copied,
            mut answered,
            lock,
            envelope,
            endpoint,
            mailbox,
            now_ms,
        } = tail;
        let mut report = DeliveryRetryReport::default();
        let mut grace = Box::pin(tokio::time::sleep(DIRECT_RECEIPT_GRACE));
        loop {
            let event = tokio::select! {
                biased;
                next = next_direct_result(&mut dials) => FanOutEvent::Dial(next.map(Box::new)),
                () = grace.as_mut() => FanOutEvent::Dial(None),
                event = hedge_step(hedge.as_mut()) => event,
            };
            let (dialed, output) = match event {
                FanOutEvent::Dial(Some(next)) => *next,
                FanOutEvent::Dial(None) => break,
                FanOutEvent::HedgeStarted => continue,
                FanOutEvent::HedgeSettled(settled) => {
                    hedge = None;
                    copied = true;
                    count_mailbox_copy(&mut report, &settled);
                    continue;
                }
            };
            let result = match Self::finish_network_attempt(output) {
                Ok(Some(result)) => result,
                // A closed relationship ends the dials; the copy below is refused as stale.
                Ok(None) => break,
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "delivery retry: a later dial of a delivered packet failed"
                    );
                    continue;
                }
            };
            self.note_dial_result(dialed, &result);
            if let Ok(Some(receipt)) = &result {
                let _guard = lock.lock().await;
                // Another device of the recipient account: the store keeps the first
                // receipt archived and settles this one as already delivered.
                if self.apply_direct_receipt(Some(receipt), now_ms).0 {
                    answered.push(receipt_device(receipt));
                }
            }
        }
        // A dial still silent when the grace ended reached no device in time: until its wait
        // ends, its device gets each packet by the mailbox copy, not by a dial of its own.
        for silent in dials.iter().take(DIRECT_FAN_OUT_IN_FLIGHT) {
            self.app
                .unreachable_devices
                .note_unreachable(silent.endpoint);
        }
        drop(dials);
        if leaves_unanswered_devices(&envelope, &answered) {
            if let Some(hedge) = hedge {
                // The copy under way serves the devices without a receipt.
                count_mailbox_copy(&mut report, &hedge.work.await);
            } else if !copied {
                let copied = run_bounded_mailbox_work(
                    self.maintain_mailbox_after_direct(endpoint, mailbox, &envelope, now_ms),
                )
                .await;
                count_mailbox_copy(&mut report, &copied);
            }
        }
        report
    }

    /// Notes whether one dial reached its device ([`unreachable_devices`]).
    fn note_dial_result(
        &self,
        dialed: [u8; 32],
        result: &Result<Option<hub_net::FriendReceipt>, DirectSendFailure>,
    ) {
        match result {
            Ok(_) => self.app.unreachable_devices.note_reachable(&dialed),
            Err(error) if error.is_unreachable() => {
                self.app.unreachable_devices.note_unreachable(dialed);
            }
            Err(_) => {}
        }
    }

    /// Records how a fan-out ended; `None` ends this delivery's attempt.
    fn record_fan_out_exit<'attempt>(
        report: &mut DeliveryRetryReport,
        exact_lane: Option<ExactDeliveryLane>,
        exit: DirectFanOutExit<'attempt>,
    ) -> Option<DirectFanOutOutcome<'attempt>> {
        match exit {
            DirectFanOutExit::Finished(outcome) => {
                if outcome.attempted {
                    report.attempted = report.attempted.saturating_add(1);
                }
                if outcome.delivered {
                    report.delivered = report.delivered.saturating_add(1);
                    report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted);
                }
                Some(*outcome)
            }
            DirectFanOutExit::RelationshipClosed { attempted } => {
                if attempted {
                    report.attempted = report.attempted.saturating_add(1);
                }
                report.exact_outcome =
                    exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed);
                None
            }
            DirectFanOutExit::DeliveryChanged => {
                report.attempted = report.attempted.saturating_add(1);
                report.exact_outcome =
                    exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                None
            }
        }
    }

    fn contact_is_accepted(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
    ) -> Result<bool, DeliveryRetryError> {
        #[cfg(test)]
        if let Some(hook) = &self.contact_acceptance_hook {
            return Ok(hook(local_account, peer_account));
        }
        contact_is_accepted(self.app, local_account, peer_account)
    }

    fn expire_session_control_if_due(
        &self,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        let session_control_due = delivery.envelope.payload_class == PayloadClass::SESSION_CONTROL
            && delivery
                .envelope
                .expires_at_ms
                .is_some_and(|expires_at_ms| expires_at_ms <= now_ms);
        let friend_decision_due = owned_friend_decision_expired(&delivery.envelope, now_ms);
        if session_control_due {
            self.app
                .store()
                .outbox()
                .expire(delivery.envelope.delivery_id, now_ms)?;
        } else if friend_decision_due {
            self.app
                .store()
                .outbox()
                .expire_owned_friend_decision(delivery.envelope.delivery_id, now_ms)?;
            // The pair's retirement waited on this control: plan the peer again so it runs.
            self.app.notify_network_route_peer_changed(
                delivery.envelope.from_account,
                delivery.envelope.to_account,
            );
        }
        Ok(session_control_due || friend_decision_due)
    }

    async fn refresh_delivery_or_defer_missing_source(
        &self,
        snapshot: DeliverySnapshot,
        local_device: Arc<DeviceKeyBundle>,
        entropy: &mut impl EntropySource,
        now_ms: u64,
    ) -> Result<DeliveryRefreshOutcome, DeliveryRetryError> {
        match self
            .refresh_delivery_if_current(snapshot, local_device, entropy)
            .await
        {
            Ok(Some(delivery)) => Ok(DeliveryRefreshOutcome::Ready(Box::new(delivery))),
            Ok(None) => Ok(DeliveryRefreshOutcome::Changed),
            Err(DeliveryRetryError::FriendPacket(error))
                if matches!(
                    error.as_ref(),
                    crate::FriendPacketAuthoringError::PayloadSourceUnavailable
                ) =>
            {
                // The authoring path already checked current sender/route/content/authority.
                // Missing plaintext is one legacy pending row, never permission to invent/rewrite it.
                let lock = self
                    .app
                    .delivery_lock(snapshot.delivery_id)
                    .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
                let guard = lock.lock().await;
                let Some(current) = self.current_if_exact(snapshot)? else {
                    return Ok(DeliveryRefreshOutcome::Changed);
                };
                self.record_deferred(&current, now_ms)?;
                drop(guard);
                Ok(DeliveryRefreshOutcome::MissingSourceDeferred)
            }
            Err(error) => Err(error), // Corrupt/invalid source, lost authority and all other refusals stay errors.
        }
    }

    async fn refresh_delivery_if_current(
        &self,
        snapshot: DeliverySnapshot,
        local_device: Arc<DeviceKeyBundle>,
        entropy: &mut impl EntropySource,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(snapshot.delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        let Some(delivery) = self.current_if_exact(snapshot)? else {
            return Ok(None);
        };
        drop(guard);
        let authority = self
            .app
            .current_manifest_authority(delivery.envelope.from_account)?;
        let result = self
            .app
            .friend_packet_authoring()
            .refresh_stale_recipient_manifest(
                local_device,
                authority,
                snapshot.delivery_id,
                entropy,
            )
            .await;
        match result {
            Ok(Some(delivery)) => Ok(Some(delivery)),
            Ok(None) => Ok(self.app.store().outbox().get(snapshot.delivery_id)?),
            Err(error) => {
                let guard = lock.lock().await;
                let current = self.current_if_exact(snapshot)?;
                drop(guard);
                if current.is_none() {
                    Ok(None)
                } else {
                    Err(error.into())
                }
            }
        }
    }

    async fn send_direct(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        envelope: &hub_core::packet::PacketEnvelope,
    ) -> Result<Option<hub_net::FriendReceipt>, DirectSendFailure> {
        #[cfg(test)]
        if let Some(hook) = &self.direct_send_hook {
            return hook(destination, envelope).await;
        }
        if envelope.kind == PacketKind::GENERIC {
            let current = recipient_devices::current_manifest(
                self.app,
                envelope.from_account,
                envelope.to_account,
            )
            .map_err(|_| DirectSendFailure::Authority)?;
            if current.manifest_id != envelope.recipient_manifest_id {
                return Err(DirectSendFailure::Authority);
            }
            let entry = current
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.iroh_endpoint_id.as_bytes() == destination.id.as_bytes())
                .ok_or(DirectSendFailure::Authority)?;
            self.app
                .store()
                .peer_destinations()
                .prepare_current_device(
                    envelope.from_account,
                    envelope.to_account,
                    hub_store::DeviceRouteSelector {
                        account_id: envelope.to_account,
                        device_id: entry.device_id,
                        device_generation: entry.device_generation,
                    },
                )
                .map_err(|_| DirectSendFailure::Authority)?;
        }
        let authority = self
            .app
            .prepare_packet_authority(envelope, local_device)
            .map_err(|_| DirectSendFailure::Authority)?;
        if crate::message_history::is_direct_message_packet(envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                endpoint = %crate::latency_trace::Short(destination.id.as_bytes()),
                revision = envelope.delivery_revision,
                "dm direct send: attempting"
            );
        }
        let result = match envelope.kind {
            PacketKind::FRIEND_DECISION => self
                .friend_control
                .send(
                    endpoint,
                    destination,
                    &FriendControlBody::decision(FriendDecisionBody {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        authority: authority.carrier,
                        packet: envelope.clone(),
                    }),
                    &authority.page_plan,
                )
                .await
                .map(Some)
                .map_err(|error| DirectSendFailure::FriendControl(Box::new(error))),
            PacketKind::GENERIC => match self
                .friend_packet
                .send(
                    endpoint,
                    destination,
                    &FriendPacketBody {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        authority: authority.carrier,
                        packet: envelope.clone(),
                    },
                    &authority.page_plan,
                )
                .await
            {
                Ok(receipt) => Ok(Some(receipt)),
                Err(FriendPacketClientError::NoReceipt) => Ok(None),
                Err(error) => Err(DirectSendFailure::FriendPacket(Box::new(error))),
            },
            _ => Err(DirectSendFailure::Unsupported),
        };
        if crate::message_history::is_direct_message_packet(envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                transport_ok = result.is_ok(),
                receipt_received = matches!(&result, Ok(Some(_))),
                "dm direct send: completed"
            );
        }
        result
    }

    fn validate_final_friend_packet_content(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
    ) -> Result<(), DeliveryRetryError> {
        if envelope.kind == PacketKind::GENERIC {
            crate::supported_friend_content::SupportedFriendPacketContent::validate_outgoing(
                envelope.content_type.as_str(),
                envelope.schema_version,
                envelope.payload_class,
            )?;
        }
        Ok(())
    }

    fn classify_unsupported_friend_packet_content(
        report: &mut DeliveryRetryReport,
        exact_lane: Option<ExactDeliveryLane>,
    ) {
        report.unsupported = report.unsupported.saturating_add(1);
        report.exact_outcome = exact_lane.map(|lane| {
            ExactDeliveryRetryOutcome::Failed(DirectSendFailure::Unsupported.diagnostic(lane))
        });
    }

    #[cfg(test)]
    fn successful_direct_send_hook(receipt: hub_net::FriendReceipt) -> DirectSendHook {
        Arc::new(
            move |_: IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                let receipt = receipt.clone();
                Box::pin(async move { Ok(Some(receipt)) })
            },
        )
    }

    fn apply_direct_receipt(
        &self,
        receipt: Option<&hub_net::FriendReceipt>,
        now_ms: u64,
    ) -> (bool, LocalDiagnosticOutcome, Option<u16>) {
        let Some(receipt) = receipt else {
            return (false, LocalDiagnosticOutcome::Accepted, None);
        };
        let unsigned = &receipt.body.receipt.unsigned;
        let delivery = crate::latency_trace::Short(unsigned.delivery_id.as_bytes());
        // The friend's own receipt answered a direct send: its app runs now (#3).
        let answered = || {
            self.app.note_direct_contact(
                unsigned.sender_account,
                unsigned.receiver_account,
                now_ms,
            );
        };
        let error = match self
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(receipt, now_ms)
        {
            Ok(hub_store::OutboxReceiptApplyOutcome::Applied { .. }) => {
                tracing::info!(%delivery, "direct receipt: applied");
                answered();
                return (true, LocalDiagnosticOutcome::Accepted, None);
            }
            Ok(hub_store::OutboxReceiptApplyOutcome::AlreadyDelivered { .. }) => {
                tracing::info!(%delivery, "direct receipt: already delivered");
                answered();
                return (true, LocalDiagnosticOutcome::Accepted, None);
            }
            Ok(
                hub_store::OutboxReceiptApplyOutcome::SignalDisabled { .. }
                | hub_store::OutboxReceiptApplyOutcome::HistoricalSignal { .. },
            ) => {
                return (false, LocalDiagnosticOutcome::Accepted, None);
            }
            Err(error) => error,
        };
        let refused = match error {
            ApplyReceiptError::Carrier(_) => (false, LocalDiagnosticOutcome::Malformed, Some(60)),
            ApplyReceiptError::Authority(_)
            | ApplyReceiptError::ArtifactGovernance(_)
            | ApplyReceiptError::ManifestProof(_)
            | ApplyReceiptError::Verification(_) => {
                (false, LocalDiagnosticOutcome::InvalidSignature, Some(61))
            }
            ApplyReceiptError::Store(OutboxStoreError::ReceiptMismatch) => {
                (false, LocalDiagnosticOutcome::Rejected, Some(62))
            }
            ApplyReceiptError::RetryLater => (false, LocalDiagnosticOutcome::RateLimited, Some(64)),
            ApplyReceiptError::Store(_) => {
                (false, LocalDiagnosticOutcome::RetryScheduled, Some(63))
            }
        };
        tracing::info!(%delivery, outcome = ?refused.1, "direct receipt: refused");
        refused
    }

    /// Confirms the source revision before its atomic outbox replacement.
    async fn source_revision_is_current(
        &self,
        snapshot: DeliverySnapshot,
    ) -> Result<bool, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(snapshot.delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        Ok(self.current_if_exact(snapshot)?.is_some())
    }

    async fn maintain_mailbox_after_direct(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxTarget>,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        let Some(mailbox) = mailbox else {
            return Ok(MailboxMaintenance::NotDue);
        };
        let current = mailbox.for_current_peer(self.app)?;
        let refreshed = self
            .renew_expired_mailbox_copy(&current, envelope, now_ms)
            .await;
        let envelope = refreshed
            .as_ref()
            .map_or(envelope, |delivery| &delivery.envelope);
        self.maintain_mailbox_copy(endpoint, &current, envelope, now_ms)
            .await
            .inspect_err(|error| tracing::debug!(?error, "mailbox copy remains pending"))
    }

    /// MBX-3: a pending generic packet whose frozen mailbox copy passed its deadline and
    /// holds no receipt gets one deliberately new carrier with a fresh transport identity
    /// and deadline. The new outbox revision is durable, so a restart continues it; the old
    /// revision's material retires through the existing replacement lifecycle. `None` when
    /// the delivery ended, the copy is still live, or its own lifetime ended.
    async fn renew_expired_mailbox_copy(
        &self,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
    ) -> Option<hub_store::OutboxDelivery> {
        if envelope.kind != PacketKind::GENERIC {
            return None;
        }
        let key = hub_store::mailbox::send_intent::SendKey {
            account: envelope.from_account,
            logical_id: envelope.delivery_id,
            revision: envelope.delivery_revision,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        };
        let expired = self
            .app
            .store()
            .mailbox()
            .load_send(key)
            .ok()
            .flatten()
            .is_some_and(|intent| {
                intent.row.inner_hash.is_some()
                    && now_ms >= hub_store::mailbox::send_intent::send_deadline(&intent.row)
                    && intent
                        .row
                        .intrinsic_expiry_ms
                        .is_none_or(|expiry| now_ms < expiry)
            });
        if !expired {
            return None;
        }
        let authority = self
            .app
            .current_manifest_authority(target.local_account)
            .ok()?;
        let mut entropy = OsEntropy;
        match self
            .app
            .friend_packet_authoring()
            .renew_expired_carrier(
                Arc::clone(&target.sender),
                authority,
                envelope.delivery_id,
                now_ms,
                &mut entropy,
            )
            .await
        {
            Ok(Some(refreshed)) => {
                tracing::info!(
                    delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                    revision = refreshed.envelope.delivery_revision,
                    "mailbox copy: expired, renewed as a new carrier"
                );
                Some(refreshed)
            }
            Ok(None) => None,
            Err(error) => {
                tracing::debug!(?error, "mailbox copy renewal remains pending");
                None
            }
        }
    }

    fn note_next_retry(
        &self,
        report: &mut DeliveryRetryReport,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        if let Some(current) = self.app.store().outbox().get(delivery_id)?
            && current.state == OutboxState::Pending
        {
            report.next_retry_at_ms = Some(
                report
                    .next_retry_at_ms
                    .map_or(current.next_retry_at_ms, |at| {
                        at.min(current.next_retry_at_ms)
                    }),
            );
        }
        Ok(())
    }

    /// Whether `delivery` is a friend acceptance this device queued, read from its local payload
    /// source (the decision kind is sealed in the packet). Anything unreadable counts as no
    /// acceptance and keeps its queue place.
    fn is_own_acceptance(
        app: &HubApp,
        local_device: &DeviceKeyBundle,
        local_account: AccountId,
        delivery: &hub_store::OutboxDelivery,
    ) -> bool {
        if delivery.envelope.kind != PacketKind::FRIEND_DECISION {
            return false;
        }
        let delivery_id = delivery.envelope.delivery_id;
        let Ok(Some(source)) = app.store().outbox().payload_source(delivery_id) else {
            return false;
        };
        hub_crypto::SealedOutboxPayload::decode(&source)
            .ok()
            .and_then(|sealed| {
                hub_crypto::open_outbox_payload(local_device, local_account, delivery_id, &sealed)
                    .ok()
            })
            .and_then(|plaintext| {
                hub_core::codec::decode_canonical_body::<hub_core::friend::FriendDecisionPayload>(
                    &plaintext,
                )
                .ok()
            })
            .is_some_and(|payload| {
                payload.decision_kind == hub_core::wire::FriendDecisionKind::ACCEPTED
            })
    }

    /// Defers a delivery whose attempt failed, under its lock, if it is still pending; says
    /// whether it did.
    async fn defer_failed_delivery(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let _guard = lock.lock().await;
        match self.app.store().outbox().get(delivery_id)? {
            Some(current) if current.state == OutboxState::Pending => {
                self.record_deferred(&current, now_ms)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn record_deferred(
        &self,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<(), DeliveryRetryError> {
        self.app.store().outbox().record_attempt(
            delivery.envelope.delivery_id,
            now_ms,
            self.policy.next_retry_at(
                now_ms,
                delivery.attempt_count,
                delivery.envelope.delivery_id,
            ),
        )?;
        Ok(())
    }

    fn record_direct_diagnostic(
        &self,
        local_account: AccountId,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
        outcome: LocalDiagnosticOutcome,
    ) {
        if let Some(protocol) = direct_diagnostic_protocol(envelope.kind) {
            let _ = self.app.activity().record_local_diagnostic(
                local_account,
                now_ms,
                LocalDiagnosticObservation {
                    direction: LocalDiagnosticDirection::Outbound,
                    protocol,
                    outcome,
                    byte_count: u64::try_from(envelope.ciphertext.len()).unwrap_or(u64::MAX),
                    provider_detail: None,
                },
            );
        }
    }

    fn validate_mailbox_packet_current(
        &self,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
    ) -> Result<(), DeliveryRetryError> {
        if envelope.kind == PacketKind::GENERIC
            && (!self.contact_is_accepted(target.local_account, target.peer_account)?
                || recipient_devices::current_manifest(
                    self.app,
                    target.local_account,
                    target.peer_account,
                )?
                .manifest_id
                    != envelope.recipient_manifest_id)
        {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(())
    }
}

/// The packet kinds a queued delivery re-encrypts for the recipient's current
/// manifest: friend packets and signed friend decisions.
fn refreshes_stale_recipient_manifest(kind: PacketKind) -> bool {
    matches!(kind, PacketKind::GENERIC | PacketKind::FRIEND_DECISION)
}

fn direct_diagnostic_protocol(kind: PacketKind) -> Option<LocalDiagnosticProtocol> {
    match kind {
        PacketKind::FRIEND_DECISION => Some(LocalDiagnosticProtocol::FriendRequest),
        PacketKind::GENERIC => Some(LocalDiagnosticProtocol::FriendPacket),
        _ => None,
    }
}

/// Whether `peer_account` is an accepted contact by the current account view, rebuilt when the
/// stored one is stale (R-SYNC-5): a stale checkpoint must not read as a closed relationship.
/// A relationship publication in flight refuses that rebuild until it publishes its own view;
/// the read waits for it to settle and reads again (#181: three retries failed at once on it).
pub(crate) fn contact_is_accepted(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, DeliveryRetryError> {
    let view = app
        .behind_relationship_publications(local_account, || app.current_view(local_account))
        .map_err(|error| DeliveryRetryError::RebuildAccountView(Box::new(error)))?;
    Ok(view
        .contact(peer_account)
        .is_some_and(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED))
}

/// `work` within the mailbox's deadline, which starts at this call. The timeout itself, not an
/// async fn awaiting it: one would hold `work` twice, its argument and the timeout, in every
/// future around it.
fn run_bounded_mailbox_work<F: Future>(work: F) -> Timeout<F> {
    tokio::time::timeout(FAILOVER_MAILBOX_TIMEOUT, work)
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU16,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use super::{
        DIRECT_FAILOVER_CANDIDATE_TIMEOUT, DeliveryRetryBatch, DeliveryRetryTarget,
        DirectSendFailure, DirectSendHook, ExactDeliveryDeadlineBucket, ExactDeliveryFailure,
        ExactDeliveryFailureStage, ExactDeliveryLane, ExactDeliveryRetryOutcome,
        FAILOVER_MAILBOX_TIMEOUT, ManifestRefreshExit, RetryPolicy, exact_attempt_failure,
        exact_manifest_refresh_outcome, replace_exact_attempt_failure, run_bounded_mailbox_work,
    };
    use crate::HubApp;
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::{HubCard, HubCardUnsigned},
        ids::{AccountId, DeliveryId, IrohEndpointId, ManifestId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        wire::{ContentType, PacketKind, PayloadClass, WireVersion},
    };
    use hub_crypto::{
        DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, encrypt_packet_with_nonce,
    };
    use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
    use hub_store::{OutboxState, SenderSelector};
    use tokio::sync::{Semaphore, oneshot};

    mod control_refresh_tests;
    mod fan_out_tests;
    mod relationship_fence_tests;

    use relationship_fence_tests::AcceptedDeliveryFixture;

    struct FixedEntropy(u64);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.0.to_le_bytes());
            Ok(())
        }
    }

    struct FailingEntropy;

    impl EntropySource for FailingEntropy {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError::Unavailable)
        }
    }

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct DeliveryFixture {
        app: Arc<HubApp>,
        _directory: tempfile::TempDir,
        sender_account: AccountId,
        recipient_account: AccountId,
        sender: DeviceKeyBundle,
        sender_manifest: DeviceManifest,
        recipient_manifest: DeviceManifest,
    }

    impl DeliveryFixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
            let sender_account = AccountId::from_bytes([1; 32]);
            let recipient_account = AccountId::from_bytes([2; 32]);
            let sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
            let recipient = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
            let sender_manifest = manifest(sender_account, &sender);
            let recipient_manifest = manifest(recipient_account, &recipient);
            Self {
                app,
                _directory: directory,
                sender_account,
                recipient_account,
                sender,
                sender_manifest,
                recipient_manifest,
            }
        }

        fn enqueue(
            &self,
            kind: PacketKind,
            payload_class: PayloadClass,
            expires_at_ms: Option<u64>,
            entropy: u8,
        ) -> hub_store::OutboxDelivery {
            self.enqueue_stamped(kind, payload_class, expires_at_ms, entropy, 1)
        }

        fn enqueue_stamped(
            &self,
            kind: PacketKind,
            payload_class: PayloadClass,
            expires_at_ms: Option<u64>,
            entropy: u8,
            created_at_ms: u64,
        ) -> hub_store::OutboxDelivery {
            self.app
                .store()
                .outbox()
                .enqueue_new(
                    SenderSelector {
                        account_id: self.sender_account,
                        device_id: self.sender.device_id(),
                        device_generation: self.sender.generation(),
                    },
                    self.recipient_account,
                    &mut PatternEntropy(entropy),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &self.sender,
                            &self.sender_manifest,
                            &self.recipient_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms,
                                expires_at_ms,
                                kind,
                                content_type: ContentType::new(
                                    "application/octet-stream".to_owned(),
                                )
                                .unwrap(),
                                schema_version: 1,
                                payload_class,
                            },
                            allocation.nonce,
                            b"delivery retry test",
                            entropy,
                        )
                    },
                )
                .unwrap()
        }

        fn refresh(&self, delivery: &hub_store::OutboxDelivery) -> hub_store::OutboxDelivery {
            let old = delivery.envelope.clone();
            self.app
                .store()
                .outbox()
                .refresh_revision(
                    old.delivery_id,
                    &mut PatternEntropy(150),
                    |allocation, entropy| {
                        encrypt_packet_with_nonce(
                            &self.sender,
                            &self.sender_manifest,
                            &self.recipient_manifest,
                            PacketMetadata {
                                delivery_id: allocation.delivery_id,
                                delivery_revision: allocation.delivery_revision,
                                packet_seq: allocation.packet_seq,
                                created_at_ms: old.created_at_ms,
                                expires_at_ms: old.expires_at_ms,
                                kind: old.kind,
                                content_type: old.content_type.clone(),
                                schema_version: old.schema_version,
                                payload_class: old.payload_class,
                            },
                            allocation.nonce,
                            b"delivery retry test",
                            entropy,
                        )
                    },
                )
                .unwrap()
        }
    }

    async fn test_endpoint(marker: u8) -> hub_net::IrohEndpoint {
        EndpointConfig::new(
            IrohSecretKey::from_bytes(&[marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap()
    }

    fn stalled_send_hook(entered: oneshot::Sender<()>, release: Arc<Semaphore>) -> DirectSendHook {
        let entered = Arc::new(Mutex::new(Some(entered)));
        Arc::new(
            move |_: hub_net::IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                let entered = Arc::clone(&entered);
                let release = Arc::clone(&release);
                Box::pin(async move {
                    let entered = entered.lock().unwrap().take();
                    if let Some(entered) = entered {
                        let _ = entered.send(());
                    }
                    release.acquire().await.unwrap().forget();
                    Ok(None)
                })
            },
        )
    }

    fn counting_send_hook(count: Arc<AtomicUsize>) -> DirectSendHook {
        Arc::new(
            move |_: hub_net::IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                let count = Arc::clone(&count);
                Box::pin(async move {
                    count.fetch_add(1, Ordering::Relaxed);
                    Ok(None)
                })
            },
        )
    }

    fn friend_packet_timeout_hook() -> DirectSendHook {
        Arc::new(
            |_: hub_net::IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                Box::pin(async {
                    Err(DirectSendFailure::FriendPacket(Box::new(
                        hub_net::FriendPacketClientError::Timeout,
                    )))
                })
            },
        )
    }

    async fn flush_with_hook(
        fixture: Arc<DeliveryFixture>,
        endpoint: hub_net::IrohEndpoint,
        hook: DirectSendHook,
    ) -> super::DeliveryRetryReport {
        let destination = endpoint.addr();
        fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(hook)
            .flush_route_after_recovery(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: &fixture.sender,
                    local_account: fixture.sender_account,
                    peer_account: fixture.recipient_account,
                },
                10,
                100,
            )
            .await
            .unwrap()
    }

    fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            }])
            .unwrap(),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn current_card(
        account_id: AccountId,
        device: &DeviceKeyBundle,
        manifest_id: ManifestId,
        rotation_epoch: u32,
        endpoint_marker: u8,
    ) -> HubCard {
        device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                rotation_epoch,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint_marker; 32]),
                route: None,
                manifest_id,
                manifest_generation: 1,
                inline_manifest_proof: None,
            })
            .unwrap()
    }

    #[test]
    fn responder_current_card_keeps_exact_device_across_card_order_and_update() {
        let account_id = AccountId::from_bytes([80; 32]);
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(81)).unwrap();
        let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(82)).unwrap();
        let manifest_id = ManifestId::from_bytes([83; 32]);
        let first_card = current_card(account_id, &first, manifest_id, 1, 84);
        let responder_card = current_card(account_id, &responder, manifest_id, 1, 85);
        let responder_updated = current_card(account_id, &responder, manifest_id, 2, 85);

        let ordered = [first_card.clone(), responder_card.clone()];
        assert_eq!(
            super::responder_current_card(&ordered, responder.device_id(), responder.generation()),
            Some(&responder_card)
        );

        let updated = [responder_updated.clone(), first_card.clone()];
        assert_eq!(
            super::responder_current_card(&updated, responder.device_id(), responder.generation()),
            Some(&responder_updated)
        );

        assert!(
            super::responder_current_card(
                &[first_card],
                responder.device_id(),
                responder.generation()
            )
            .is_none()
        );
    }

    #[test]
    fn failover_card_order_is_stable_by_device_generation() {
        let account_id = AccountId::from_bytes([86; 32]);
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(87)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(88)).unwrap();
        let manifest_id = ManifestId::from_bytes([89; 32]);
        let cards = [
            current_card(account_id, &second, manifest_id, 1, 90),
            current_card(account_id, &first, manifest_id, 1, 91),
        ];
        let cards = super::ordered_current_cards(&cards);

        assert!(
            cards
                .windows(2)
                .all(|pair| pair[0].unsigned.signer_device_id < pair[1].unsigned.signer_device_id)
        );
    }

    #[test]
    fn direct_send_hook_success_propagates_some_receipt() {
        let _: fn(hub_net::FriendReceipt) -> DirectSendHook =
            super::DeliveryRetry::successful_direct_send_hook;
    }

    #[tokio::test]
    async fn stalled_network_does_not_block_local_cancel() {
        let fixture = Arc::new(DeliveryFixture::new());
        let delivery = fixture.enqueue(PacketKind::FRIEND_DECISION, PayloadClass::INLINE, None, 80);
        let endpoint = test_endpoint(70).await;
        let (entered_tx, entered_rx) = oneshot::channel();
        let release = Arc::new(Semaphore::new(0));
        let flush = tokio::spawn(flush_with_hook(
            Arc::clone(&fixture),
            endpoint.clone(),
            stalled_send_hook(entered_tx, Arc::clone(&release)),
        ));
        entered_rx.await.unwrap();

        let cancelled = tokio::time::timeout(
            Duration::from_millis(250),
            fixture.app.delivery_retry().cancel_local(
                fixture.sender_account,
                fixture.recipient_account,
                delivery.envelope.delivery_id,
                5,
            ),
        )
        .await
        .expect("cancel must not wait for network")
        .unwrap();
        assert_eq!(cancelled.status.state, OutboxState::Cancelled);

        release.add_permits(1);
        let report = flush.await.unwrap();
        assert_eq!(report.attempted, 1);
        assert_eq!(report.delivered, 0);
        assert_eq!(
            fixture
                .app
                .store()
                .outbox()
                .status(delivery.envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Cancelled
        );
        endpoint.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn direct_candidate_timeout_drops_parked_transport() {
        let fixture = Arc::new(DeliveryFixture::new());
        fixture.enqueue(PacketKind::FRIEND_DECISION, PayloadClass::INLINE, None, 81);
        let endpoint = test_endpoint(75).await;
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new(Mutex::new(Some(release_rx)));
        let hook: DirectSendHook = Arc::new(
            move |_: hub_net::IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                let entered = entered.lock().unwrap().take().unwrap();
                let release = release.lock().unwrap().take().unwrap();
                Box::pin(async move {
                    let _ = entered.send(());
                    let _ = release.await;
                    Ok(None)
                })
            },
        );
        let flush = tokio::spawn(flush_with_hook(
            Arc::clone(&fixture),
            endpoint.clone(),
            hook,
        ));

        entered_rx.await.unwrap();
        tokio::time::advance(DIRECT_FAILOVER_CANDIDATE_TIMEOUT).await;
        let report = flush.await.unwrap();

        assert_eq!(report.attempted, 1);
        assert_eq!(report.delivered, 0);
        assert_eq!(report.deferred, 1);
        assert!(
            release_tx.send(()).is_err(),
            "timed-out transport must drop"
        );
        endpoint.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn mailbox_reserve_timeout_drops_parked_work() {
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let work = tokio::spawn(run_bounded_mailbox_work(async move {
            let _ = release_rx.await;
            7_u8
        }));

        tokio::task::yield_now().await;
        tokio::time::advance(FAILOVER_MAILBOX_TIMEOUT).await;

        assert!(work.await.unwrap().is_err());
        assert!(
            release_tx.send(()).is_err(),
            "timed-out mailbox work must drop"
        );
    }

    #[tokio::test]
    async fn expired_session_control_never_attempts_network() {
        // GENERIC packets require a real accepted contact in the sender's
        // account view (see `require_accepted_contact` in
        // hub-store/src/outbox/repository.rs), so this uses
        // `AcceptedDeliveryFixture` rather than the plain `DeliveryFixture`.
        let fixture = Arc::new(AcceptedDeliveryFixture::new());
        let delivery =
            fixture.enqueue_generic_expiring(PayloadClass::SESSION_CONTROL, Some(10), 90);
        let endpoint = test_endpoint(71).await;
        let destination = endpoint.addr();
        let sends = Arc::new(AtomicUsize::new(0));

        let report = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(counting_send_hook(Arc::clone(&sends)))
            .flush_route_after_recovery(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: fixture.local_device.as_ref(),
                    local_account: fixture.local_account,
                    peer_account: fixture.peer_account,
                },
                10,
                100,
            )
            .await
            .unwrap();

        assert_eq!(report.attempted, 0);
        assert_eq!(report.mailbox_acknowledged, 0);
        assert_eq!(sends.load(Ordering::Relaxed), 0);
        assert_eq!(
            fixture
                .app
                .store()
                .outbox()
                .status(delivery.envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Expired
        );
        endpoint.close().await;
    }

    #[tokio::test]
    async fn late_network_result_cannot_overwrite_new_revision() {
        let fixture = Arc::new(DeliveryFixture::new());
        let delivery =
            fixture.enqueue(PacketKind::FRIEND_DECISION, PayloadClass::INLINE, None, 100);
        let endpoint = test_endpoint(72).await;
        let (entered_tx, entered_rx) = oneshot::channel();
        let release = Arc::new(Semaphore::new(0));
        let flush = tokio::spawn(flush_with_hook(
            Arc::clone(&fixture),
            endpoint.clone(),
            stalled_send_hook(entered_tx, Arc::clone(&release)),
        ));
        entered_rx.await.unwrap();

        let refreshed = fixture.refresh(&delivery);
        assert_eq!(refreshed.envelope.delivery_revision, 1);
        release.add_permits(1);

        let report = flush.await.unwrap();
        assert_eq!(report.attempted, 1);
        assert_eq!(report.delivered, 0);
        let current = fixture
            .app
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(current.state, OutboxState::Pending);
        assert_eq!(current.envelope.delivery_revision, 1);
        assert_eq!(current.envelope.packet_id, refreshed.envelope.packet_id);
        endpoint.close().await;
    }

    /// Gate 72: DMs stamped 2.7 s ahead of this device's clock (the message clock) were not due
    /// for the flush their new-work wake runs, which takes due deliveries only, and waited for
    /// an idle sweep: 4 s on a smoke, up to 5 min on a long run. The new-work flush takes it.
    /// Never-brick R6 (2026-11-29): a friend decision none of the peer's devices took for
    /// [`hub_store::OWNED_FRIEND_DECISION_LIFETIME_MS`] ends as expired without a send, so the
    /// pair's retirement no longer waits on it.
    #[tokio::test]
    async fn an_owned_friend_decision_past_its_lifetime_expires_unsent() {
        let fixture = Arc::new(DeliveryFixture::new());
        let delivery = fixture.enqueue_stamped(
            PacketKind::FRIEND_DECISION,
            PayloadClass::INLINE,
            None,
            121,
            1_000,
        );
        let endpoint = test_endpoint(77).await;
        let destination = endpoint.addr();
        let sends = Arc::new(AtomicUsize::new(0));
        let report = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(counting_send_hook(Arc::clone(&sends)))
            .flush_route_configured(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: &fixture.sender,
                    local_account: fixture.sender_account,
                    peer_account: fixture.recipient_account,
                },
                None,
                DeliveryRetryBatch::route(
                    1_000 + hub_store::OWNED_FRIEND_DECISION_LIFETIME_MS,
                    1,
                    true,
                ),
            )
            .await
            .unwrap();
        assert_eq!(report.attempted, 0);
        assert_eq!(sends.load(Ordering::Relaxed), 0);
        assert_eq!(
            fixture
                .app
                .store()
                .outbox()
                .status(delivery.envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Expired
        );
        endpoint.close().await;
    }

    #[tokio::test]
    async fn new_work_stamped_ahead_of_this_clock_is_taken_by_the_new_work_flush() {
        let fixture = Arc::new(DeliveryFixture::new());
        let stamp = hub_core::time::unix_now_ms_saturating() + 60_000;
        let delivery = fixture.enqueue_stamped(
            PacketKind::FRIEND_DECISION,
            PayloadClass::INLINE,
            None,
            120,
            stamp,
        );
        assert_eq!(delivery.envelope.created_at_ms, stamp);
        let endpoint = test_endpoint(76).await;
        let destination = endpoint.addr();
        let sends = Arc::new(AtomicUsize::new(0));
        let report = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(counting_send_hook(Arc::clone(&sends)))
            .flush_route_configured(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: &fixture.sender,
                    local_account: fixture.sender_account,
                    peer_account: fixture.recipient_account,
                },
                None,
                // The runtime's new-work flush: one due delivery, backoffs kept.
                DeliveryRetryBatch::route(hub_core::time::unix_now_ms_saturating(), 1, false),
            )
            .await
            .unwrap();
        assert_eq!(sends.load(Ordering::Relaxed), 1);
        assert_eq!(report.attempted, 1);
        endpoint.close().await;
    }

    #[tokio::test]
    async fn exact_future_backoff_is_typed_and_recovery_bypasses_it() {
        let fixture = Arc::new(AcceptedDeliveryFixture::new());
        let delivery = fixture.enqueue_generic(110);
        fixture
            .app
            .store()
            .outbox()
            .record_attempt(delivery.envelope.delivery_id, 10, 20_010)
            .unwrap();
        let endpoint = test_endpoint(73).await;
        let destination = endpoint.addr();
        let sends = Arc::new(AtomicUsize::new(0));
        let target = DeliveryRetryTarget {
            destination: &destination,
            mailbox: None,
            local_device: &fixture.local_device,
            local_account: fixture.local_account,
            peer_account: fixture.peer_account,
        };
        let retry = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(Arc::new({
                let sends = Arc::clone(&sends);
                move |_, _: &hub_core::packet::PacketEnvelope| {
                    sends.fetch_add(1, Ordering::Relaxed);
                    Box::pin(async {
                        Err(DirectSendFailure::FriendPacket(Box::new(
                            hub_net::FriendPacketClientError::NoReceipt,
                        )))
                    })
                }
            }));

        let waiting = retry
            .flush_route_configured(
                &endpoint,
                target,
                None,
                DeliveryRetryBatch::exact_delivery(20, delivery.envelope.delivery_id, false),
            )
            .await
            .unwrap();
        assert_eq!(sends.load(Ordering::Relaxed), 0);
        assert_eq!(
            waiting.exact_outcome,
            Some(ExactDeliveryRetryOutcome::BackoffWaiting(
                super::ExactDeliveryBackoff {
                    lane: ExactDeliveryLane::Generic,
                    attempt_count: 1,
                    deadline_bucket: ExactDeliveryDeadlineBucket::WithinThirtySeconds,
                }
            ))
        );

        let attempted = retry
            .flush_route_configured(
                &endpoint,
                target,
                None,
                DeliveryRetryBatch::exact_delivery(20, delivery.envelope.delivery_id, true),
            )
            .await
            .unwrap();
        assert_eq!(sends.load(Ordering::Relaxed), 1);
        assert_eq!(attempted.attempted, 1);
        let Some(ExactDeliveryRetryOutcome::Failed(failure)) = attempted.exact_outcome else {
            panic!("exact retry must retain receipt-settlement failure");
        };
        assert_eq!(failure.lane, ExactDeliveryLane::Generic);
        assert_eq!(failure.stage, ExactDeliveryFailureStage::ReceiptSettlement);
        assert_eq!(failure.code, NonZeroU16::new(42).unwrap());
        endpoint.close().await;
    }

    #[tokio::test]
    async fn exact_friend_packet_failure_retains_redacted_stage_and_code() {
        // GENERIC packets require a real accepted contact in the sender's
        // account view (see `require_accepted_contact` in
        // hub-store/src/outbox/repository.rs), so this uses
        // `AcceptedDeliveryFixture` rather than the plain `DeliveryFixture`.
        let fixture = Arc::new(AcceptedDeliveryFixture::new());
        let delivery = fixture.enqueue_generic(111);
        let endpoint = test_endpoint(74).await;
        let destination = endpoint.addr();
        let report = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(friend_packet_timeout_hook())
            .with_contact_acceptance_hook(Arc::new(|_, _| true))
            .flush_route_configured(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: fixture.local_device.as_ref(),
                    local_account: fixture.local_account,
                    peer_account: fixture.peer_account,
                },
                None,
                DeliveryRetryBatch::delivery(20, delivery.envelope.delivery_id),
            )
            .await
            .unwrap();
        assert_eq!(report.attempted, 1);
        assert_eq!(
            report.exact_outcome,
            Some(ExactDeliveryRetryOutcome::Failed(
                super::ExactDeliveryFailure {
                    lane: ExactDeliveryLane::Generic,
                    stage: ExactDeliveryFailureStage::Timeout,
                    code: NonZeroU16::new(41).unwrap(),
                }
            ))
        );
        endpoint.close().await;
    }

    /// A deferred delivery waits its backoff from when its attempt ended. An attempt that
    /// outlasts the backoff (a dead device's dial deadline is longer than the first ones) would
    /// otherwise be due again before its flush returned, and, first in queue order, be taken
    /// again ahead of every delivery queued behind it (a friend's acceptance behind a packet
    /// the requester's device turns down).
    #[tokio::test]
    async fn a_deferral_waits_its_backoff_from_the_end_of_a_slow_attempt() {
        const STALL: Duration = Duration::from_millis(300);
        let fixture = Arc::new(AcceptedDeliveryFixture::new());
        let delivery = fixture.enqueue_generic(112);
        let endpoint = test_endpoint(75).await;
        let destination = endpoint.addr();
        let slow_failure: DirectSendHook = Arc::new(
            |_: hub_net::IrohEndpointAddr, _: &hub_core::packet::PacketEnvelope| {
                Box::pin(async {
                    tokio::time::sleep(STALL).await;
                    Err(DirectSendFailure::FriendPacket(Box::new(
                        hub_net::FriendPacketClientError::Timeout,
                    )))
                })
            },
        );
        let now_ms = 20;
        let report = fixture
            .app
            .delivery_retry()
            .with_policy(RetryPolicy::new(10, 50).unwrap())
            .with_direct_send_hook(slow_failure)
            .with_contact_acceptance_hook(Arc::new(|_, _| true))
            .flush_route_configured(
                &endpoint,
                DeliveryRetryTarget {
                    destination: &destination,
                    mailbox: None,
                    local_device: fixture.local_device.as_ref(),
                    local_account: fixture.local_account,
                    peer_account: fixture.peer_account,
                },
                None,
                DeliveryRetryBatch::route(now_ms, 10, true),
            )
            .await
            .unwrap();
        assert_eq!((report.attempted, report.deferred), (1, 1));
        let deferred = fixture
            .app
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .unwrap();
        let stall_ms = u64::try_from(STALL.as_millis()).unwrap();
        assert!(
            deferred.next_retry_at_ms >= now_ms + stall_ms,
            "the retry is due {} ms after the attempt began, inside the attempt",
            deferred.next_retry_at_ms - now_ms
        );
        endpoint.close().await;
    }

    #[test]
    fn public_exact_diagnostics_are_bounded_scalars() {
        assert!(std::mem::size_of::<super::ExactDeliveryFailure>() <= 8);
        assert!(std::mem::size_of::<super::ExactDeliveryBackoff>() <= 16);
        assert_ne!(
            super::DirectSendFailure::Authority
                .diagnostic(ExactDeliveryLane::Generic)
                .code
                .get(),
            0
        );
    }

    #[test]
    fn exact_manifest_refresh_exits_always_classify_exact_delivery() {
        let lane = Some(ExactDeliveryLane::Generic);
        let cases = [
            (
                ManifestRefreshExit::Deferred,
                ExactDeliveryRetryOutcome::Deferred,
            ),
            (
                ManifestRefreshExit::RelationshipClosed,
                ExactDeliveryRetryOutcome::RelationshipClosed,
            ),
            (
                ManifestRefreshExit::DeliveryChanged,
                ExactDeliveryRetryOutcome::DeliveryChanged,
            ),
            (
                ManifestRefreshExit::Resolved,
                ExactDeliveryRetryOutcome::Resolved,
            ),
        ];

        for (exit, expected) in cases {
            assert_eq!(exact_manifest_refresh_outcome(lane, exit), Some(expected));
        }
        assert_eq!(
            exact_manifest_refresh_outcome(None, ManifestRefreshExit::Deferred),
            None
        );
    }

    #[test]
    fn refreshed_attempt_diagnosis_replaces_prior_attempt_failure() {
        let prior = ExactDeliveryFailure {
            lane: ExactDeliveryLane::Generic,
            stage: ExactDeliveryFailureStage::Timeout,
            code: NonZeroU16::new(41).unwrap(),
        };
        let mut diagnosis = Some(prior);
        replace_exact_attempt_failure(
            &mut diagnosis,
            Some(ExactDeliveryLane::Generic),
            None,
            Some(62),
        );
        assert_eq!(
            diagnosis,
            Some(ExactDeliveryFailure {
                lane: ExactDeliveryLane::Generic,
                stage: ExactDeliveryFailureStage::ReceiptSettlement,
                code: NonZeroU16::new(62).unwrap(),
            })
        );

        let refreshed_transport = ExactDeliveryFailure {
            lane: ExactDeliveryLane::Generic,
            stage: ExactDeliveryFailureStage::Connect,
            code: NonZeroU16::new(10).unwrap(),
        };
        diagnosis = exact_attempt_failure(
            Some(ExactDeliveryLane::Generic),
            Some(refreshed_transport),
            Some(50),
        );
        assert_eq!(diagnosis, Some(refreshed_transport));
    }

    #[test]
    fn retry_policy_is_exponential_and_bounded() {
        let policy = RetryPolicy::new(10, 50).unwrap();
        let delivery_id = DeliveryId::from_bytes([1; 16]);
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 0, delivery_id, &mut FixedEntropy(0)),
            108
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 0, delivery_id, &mut FixedEntropy(4)),
            112
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 1, delivery_id, &mut FixedEntropy(8)),
            124
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 2, delivery_id, &mut FixedEntropy(16)),
            148
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(100, 3, delivery_id, &mut FixedEntropy(10)),
            150
        );
        assert_eq!(
            policy.next_retry_at_with_entropy(u64::MAX - 5, 0, delivery_id, &mut FixedEntropy(0),),
            u64::MAX
        );
    }

    #[test]
    fn entropy_failure_keeps_bounded_delivery_specific_jitter() {
        let policy = RetryPolicy::new(100, 1_000).unwrap();
        let first = policy.next_retry_at_with_entropy(
            1_000,
            0,
            DeliveryId::from_bytes([1; 16]),
            &mut FailingEntropy,
        );
        let second = policy.next_retry_at_with_entropy(
            1_000,
            0,
            DeliveryId::from_bytes([2; 16]),
            &mut FailingEntropy,
        );
        assert!((1_080..=1_120).contains(&first));
        assert!((1_080..=1_120).contains(&second));
        assert_ne!(first, second);
    }
}

fn owned_friend_decision_expired(envelope: &hub_core::packet::PacketEnvelope, now_ms: u64) -> bool {
    envelope.kind == PacketKind::FRIEND_DECISION
        && envelope
            .created_at_ms
            .saturating_add(hub_store::OWNED_FRIEND_DECISION_LIFETIME_MS)
            <= now_ms
}
