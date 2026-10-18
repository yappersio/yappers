pub(crate) mod recipient_devices;

use std::{
    collections::VecDeque, future::Future, num::NonZeroU16, pin::Pin, sync::Arc, task::Poll,
};

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendDecisionBody, FriendPacketBody, FriendRequestBody},
    hub_card::HubCard,
    ids::{
        AccountId, DeliveryId, DeviceId, IrohEndpointId as HubIrohEndpointId, MailboxInboxId,
        MailboxRequestId, ManifestId,
    },
    limits::{
        ALLOWED_CLOCK_SKEW_MS, DEFAULT_MAILBOX_COPY_TTL_MS, RETRY_INITIAL_DELAY_MS,
        RETRY_JITTER_PERCENT, RETRY_MAXIMUM_DELAY_MS, RETRY_MULTIPLIER,
    },
    mailbox::{
        MailboxAuthorizedRequest, MailboxDeleteIntent, MailboxDeviceCommandUnsigned,
        MailboxItemAuthority, MailboxRefreshIntent, MailboxSubmitRequest,
        derive_friend_submission_capability_id, derive_mailbox_payload_hash,
        mailbox_packet_item_id,
    },
    sender_authority::ArtifactKind,
    wire::{
        FriendSubmissionSecret, MailboxItemKind, MailboxOperation, MailboxOutcome, PacketKind,
        PayloadClass, WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    FrameIoError, FriendControlBody, FriendPacketClient, FriendPacketClientError,
    FriendRequestClient, FriendRequestClientError, HubConnectError, HubStreamError, IrohEndpoint,
    IrohEndpointAddr, IrohEndpointId, MailboxClient, MailboxItemFrame, ProtocolResourceError,
    endpoint_addr_from_device_route, endpoint_addr_from_hints,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, OutboxState, OutboxStatus, OutboxStoreError,
};

use crate::{ApplyReceiptError, HubApp, RelationshipDeliveryClosed, RelationshipDeliveryKey};

const MAILBOX_MAINTENANCE_INTERVAL_MS: u64 = 21_600_000;
/// The most deliveries one due query of the outbox returns.
const MAX_DUE_QUERY_LIMIT: usize = 100;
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
const MAILBOX_HEDGE_DELAY: std::time::Duration = std::time::Duration::from_millis(2_500);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    base_delay_ms: u64,
    max_delay_ms: u64,
}

impl RetryPolicy {
    pub fn new(base_delay_ms: u64, max_delay_ms: u64) -> Result<Self, DeliveryRetryError> {
        if base_delay_ms == 0 || max_delay_ms < base_delay_ms {
            return Err(DeliveryRetryError::InvalidPolicy);
        }
        Ok(Self {
            base_delay_ms,
            max_delay_ms,
        })
    }

    #[must_use]
    pub fn next_retry_at(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
    ) -> u64 {
        let mut entropy = OsEntropy;
        self.next_retry_at_with_entropy(
            attempted_at_ms,
            prior_attempt_count,
            delivery_id,
            &mut entropy,
        )
    }

    pub fn next_retry_at_with_entropy(
        self,
        attempted_at_ms: u64,
        prior_attempt_count: u32,
        delivery_id: DeliveryId,
        entropy: &mut impl EntropySource,
    ) -> u64 {
        let delay = self.nominal_delay(prior_attempt_count);
        let span = u64::try_from((u128::from(delay) * u128::from(RETRY_JITTER_PERCENT)) / 100)
            .unwrap_or(u64::MAX);
        let lower = delay.saturating_sub(span);
        let upper = delay.saturating_add(span).min(self.max_delay_ms);
        let width = upper.saturating_sub(lower);
        let mut bytes = [0_u8; 8];
        let sample = if entropy.fill(&mut bytes).is_ok() {
            u64::from_le_bytes(bytes)
        } else {
            fallback_jitter_sample(delivery_id, attempted_at_ms, prior_attempt_count)
        };
        let offset = if width == u64::MAX {
            sample
        } else {
            sample % (width + 1)
        };
        attempted_at_ms.saturating_add(lower.saturating_add(offset))
    }

    fn nominal_delay(self, prior_attempt_count: u32) -> u64 {
        let multiplier = u64::from(RETRY_MULTIPLIER).saturating_pow(prior_attempt_count.min(31));
        self.base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_delay_ms)
    }
}

fn fallback_jitter_sample(
    delivery_id: DeliveryId,
    attempted_at_ms: u64,
    prior_attempt_count: u32,
) -> u64 {
    let bytes = delivery_id.as_bytes();
    let first = u64::from_le_bytes(bytes[..8].try_into().expect("delivery id first half"));
    let second = u64::from_le_bytes(bytes[8..].try_into().expect("delivery id second half"));
    first
        ^ second.rotate_left(23)
        ^ attempted_at_ms.rotate_left(41)
        ^ u64::from(prior_attempt_count).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: RETRY_INITIAL_DELAY_MS,
            max_delay_ms: RETRY_MAXIMUM_DELAY_MS,
        }
    }
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactDeliveryLane {
    Generic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactDeliveryFailureStage {
    RouteAuthority,
    /// The peer refused the dialed protocol in the handshake (D7): its build
    /// needs to update. Ordered before `Connect`, so a definite answer
    /// outranks a network failure.
    PeerLacksProtocol,
    Connect,
    Stream,
    Frame,
    Resource,
    Timeout,
    ReceiptSettlement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExactDeliveryFailure {
    pub lane: ExactDeliveryLane,
    pub stage: ExactDeliveryFailureStage,
    pub code: NonZeroU16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactDeliveryDeadlineBucket {
    WithinThirtySeconds,
    WithinTwoMinutes,
    WithinFiveMinutes,
    Later,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExactDeliveryBackoff {
    pub lane: ExactDeliveryLane,
    pub attempt_count: u32,
    pub deadline_bucket: ExactDeliveryDeadlineBucket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExactDeliveryRetryOutcome {
    Attempted,
    BackoffWaiting(ExactDeliveryBackoff),
    Deferred,
    RelationshipClosed,
    DeliveryChanged,
    Resolved,
    Failed(ExactDeliveryFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManifestRefreshExit {
    Deferred,
    RelationshipClosed,
    DeliveryChanged,
    Resolved,
}

fn exact_manifest_refresh_outcome(
    lane: Option<ExactDeliveryLane>,
    exit: ManifestRefreshExit,
) -> Option<ExactDeliveryRetryOutcome> {
    lane.map(|_| match exit {
        ManifestRefreshExit::Deferred => ExactDeliveryRetryOutcome::Deferred,
        ManifestRefreshExit::RelationshipClosed => ExactDeliveryRetryOutcome::RelationshipClosed,
        ManifestRefreshExit::DeliveryChanged => ExactDeliveryRetryOutcome::DeliveryChanged,
        ManifestRefreshExit::Resolved => ExactDeliveryRetryOutcome::Resolved,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxDeleteResult {
    NotQueued,
    Deleted,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeliveryCancelReport {
    pub status: OutboxStatus,
    pub mailbox_delete: MailboxDeleteResult,
}

pub struct DeliveryRetry<'app> {
    app: &'app HubApp,
    friend_control: FriendRequestClient,
    friend_packet: FriendPacketClient,
    mailbox: MailboxClient,
    policy: RetryPolicy,
    #[cfg(test)]
    direct_send_hook: Option<DirectSendHook>,
    #[cfg(test)]
    contact_acceptance_hook: Option<ContactAcceptanceHook>,
    #[cfg(test)]
    after_direct_hook: Option<AfterDirectHook>,
    #[cfg(test)]
    mailbox_submit_hook: Option<MailboxTransportHook>,
    #[cfg(test)]
    mailbox_refresh_hook: Option<MailboxTransportHook>,
    #[cfg(test)]
    after_mailbox_refresh_hook: Option<AfterMailboxRefreshHook>,
    /// Unit tests see a live link to the peer unless a test says otherwise (`None` asks the
    /// endpoint), so their attempts hedge the mailbox copy at [`MAILBOX_HEDGE_DELAY`].
    #[cfg(test)]
    live_link_hook: Option<bool>,
}

#[cfg(test)]
type DirectSendHook = Arc<
    dyn Fn(
            IrohEndpointAddr,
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

#[cfg(test)]
type AfterMailboxRefreshHook = Arc<dyn Fn(DeliveryId) + Send + Sync>;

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

struct DirectFanOut<'attempt> {
    endpoint: &'attempt IrohEndpoint,
    local_device: &'attempt DeviceKeyBundle,
    envelope: &'attempt hub_core::packet::PacketEnvelope,
    snapshot: DeliverySnapshot,
    exact_lane: Option<ExactDeliveryLane>,
    now_ms: u64,
}

enum DirectFanOutExit {
    Finished(DirectFanOutOutcome),
    RelationshipClosed { attempted: bool },
    DeliveryChanged,
}

struct DirectFanOutOutcome {
    attempted: bool,
    delivered: bool,
    /// Some dial reached a device of the peer, or failed for a reason other
    /// than reaching it (its authority, an unsupported packet).
    reached: bool,
    diagnostic_outcome: LocalDiagnosticOutcome,
    exact_failure: Option<ExactDeliveryFailure>,
    /// The pending delivery as the last undelivered result found it.
    latest: Option<hub_store::OutboxDelivery>,
    /// The recipient devices whose receipt settled the delivery.
    answered: Vec<(DeviceId, u32)>,
    /// The mailbox copy the attempt started alongside its dials, once it settled.
    hedged: Option<HedgedCopy>,
}

/// One mailbox maintenance within [`FAILOVER_MAILBOX_TIMEOUT`].
type MailboxAttempt = Result<Result<MailboxMaintenance, DeliveryRetryError>, ()>;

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
    /// The outbox recorded the acknowledged copy: the delivery was still the pending revision
    /// the attempt started with.
    recorded: bool,
}

enum FanOutEvent {
    Dial(Option<DirectDialOutput>),
    HedgeStarted,
    HedgeSettled(MailboxAttempt),
}

/// Resolves when `sleep` does; never without one.
async fn elapsed(sleep: Option<&mut Pin<Box<tokio::time::Sleep>>>) {
    match sleep {
        Some(sleep) => sleep.as_mut().await,
        None => std::future::pending().await,
    }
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
    envelope.kind == PacketKind::GENERIC
        && envelope
            .recipient_key_slots
            .as_slice()
            .iter()
            .any(|slot| !answered.contains(&(slot.target_device, slot.target_device_generation)))
}

fn count_mailbox_copy(report: &mut DeliveryRetryReport, copied: &MailboxAttempt) {
    match copied {
        Ok(Ok(MailboxMaintenance::Acknowledged(_))) => {
            report.mailbox_acknowledged = report.mailbox_acknowledged.saturating_add(1);
        }
        Ok(Ok(MailboxMaintenance::NotDue)) => {}
        Ok(Ok(MailboxMaintenance::Failed) | Err(_)) | Err(()) => {
            report.mailbox_failed = report.mailbox_failed.saturating_add(1);
        }
    }
}

/// The next finished dial among the first `DIRECT_FAN_OUT_IN_FLIGHT` queued ones. A dial
/// further back is not polled yet, so neither its transport nor its timeout has started.
async fn next_direct_result(dials: &mut VecDeque<DirectDial<'_>>) -> Option<DirectDialOutput> {
    if dials.is_empty() {
        return None;
    }
    std::future::poll_fn(|context| {
        let ready = dials
            .iter_mut()
            .take(DIRECT_FAN_OUT_IN_FLIGHT)
            .enumerate()
            .find_map(|(index, dial)| match dial.as_mut().poll(context) {
                Poll::Ready(output) => Some((index, output)),
                Poll::Pending => None,
            });
        match ready {
            Some((index, output)) => {
                dials.remove(index);
                Poll::Ready(Some(output))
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

#[derive(Clone, Debug)]
pub struct DeliveryMailboxTarget {
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    inbox_id: MailboxInboxId,
    submission_secret: FriendSubmissionSecret,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_mailbox_inbox_id: MailboxInboxId,
    sender_endpoint_id: HubIrohEndpointId,
}

impl DeliveryMailboxTarget {
    pub(crate) fn same_route_as(&self, other: &Self) -> bool {
        self.destination == other.destination
            && self.local_account == other.local_account
            && self.peer_account == other.peer_account
            && self.inbox_id == other.inbox_id
            && self.submission_secret == other.submission_secret
            && self.sender_manifest_id == other.sender_manifest_id
            && self.sender_mailbox_inbox_id == other.sender_mailbox_inbox_id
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

#[derive(Clone, Debug)]
pub struct DeliveryMailboxDeleteTarget {
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    sender: Arc<DeviceKeyBundle>,
    sender_manifest_id: ManifestId,
    sender_mailbox_inbox_id: MailboxInboxId,
    sender_endpoint_id: HubIrohEndpointId,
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

    const fn exact_delivery(now_ms: u64, delivery_id: DeliveryId, reset_backoff: bool) -> Self {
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

#[derive(Debug)]
enum DirectSendFailure {
    Authority,
    Deadline,
    FriendControl(Box<FriendRequestClientError>),
    FriendPacket(Box<FriendPacketClientError>),
    Unsupported,
}

impl DirectSendFailure {
    /// Whether the dial failed to reach the peer's device at all (the
    /// transport, a deadline), as opposed to an answer or a local refusal.
    const fn is_unreachable(&self) -> bool {
        matches!(
            self,
            Self::Deadline | Self::FriendControl(_) | Self::FriendPacket(_)
        )
    }

    fn diagnostic(&self, lane: ExactDeliveryLane) -> ExactDeliveryFailure {
        let (stage, code) = match self {
            Self::Authority => (ExactDeliveryFailureStage::RouteAuthority, 1),
            Self::Deadline => (ExactDeliveryFailureStage::Timeout, 42),
            Self::FriendControl(error) => classify_friend_control_error(error),
            Self::FriendPacket(error) => classify_friend_packet_error(error),
            Self::Unsupported => (ExactDeliveryFailureStage::RouteAuthority, 2),
        };
        ExactDeliveryFailure {
            lane,
            stage,
            code: failure_code(code),
        }
    }
}

fn classify_friend_control_error(
    error: &FriendRequestClientError,
) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FriendRequestClientError::Connect(error) => classify_connect_error(error),
        FriendRequestClientError::Stream(error) => classify_stream_error(error),
        FriendRequestClientError::Frame(error) => classify_frame_error(error),
        FriendRequestClientError::Timeout => (ExactDeliveryFailureStage::Timeout, 41),
    }
}

fn classify_friend_packet_error(
    error: &FriendPacketClientError,
) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FriendPacketClientError::Connect(error) => classify_connect_error(error),
        FriendPacketClientError::Stream(error) => classify_stream_error(error),
        FriendPacketClientError::Frame(error) => classify_frame_error(error),
        FriendPacketClientError::Resource(error) => classify_resource_error(error),
        FriendPacketClientError::Timeout => (ExactDeliveryFailureStage::Timeout, 41),
    }
}

fn classify_connect_error(error: &HubConnectError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        HubConnectError::Resource(error) => classify_resource_error(error),
        HubConnectError::Timeout => (ExactDeliveryFailureStage::Timeout, 11),
        HubConnectError::Connect(_) => (ExactDeliveryFailureStage::Connect, 10),
        HubConnectError::PeerLacksProtocol(_) => (ExactDeliveryFailureStage::PeerLacksProtocol, 12),
    }
}

fn classify_stream_error(error: &HubStreamError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        HubStreamError::Resource(error) => classify_resource_error(error),
        HubStreamError::FinishTimeout => (ExactDeliveryFailureStage::Timeout, 21),
        HubStreamError::AcknowledgementTimeout => (ExactDeliveryFailureStage::Timeout, 22),
        _ => (ExactDeliveryFailureStage::Stream, 20),
    }
}

fn classify_frame_error(error: &FrameIoError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FrameIoError::ReadTimeout => (ExactDeliveryFailureStage::Timeout, 31),
        FrameIoError::WriteTimeout => (ExactDeliveryFailureStage::Timeout, 32),
        FrameIoError::Resource(error) => classify_resource_error(error),
        _ => (ExactDeliveryFailureStage::Frame, 30),
    }
}

const fn classify_resource_error(
    _error: &ProtocolResourceError,
) -> (ExactDeliveryFailureStage, u16) {
    (ExactDeliveryFailureStage::Resource, 40)
}

fn failure_code(code: u16) -> NonZeroU16 {
    NonZeroU16::new(code).expect("exact delivery failure codes are nonzero")
}

fn exact_attempt_failure(
    lane: Option<ExactDeliveryLane>,
    transport_failure: Option<ExactDeliveryFailure>,
    receipt_failure_code: Option<u16>,
) -> Option<ExactDeliveryFailure> {
    transport_failure.or_else(|| {
        lane.zip(receipt_failure_code)
            .map(|(lane, code)| ExactDeliveryFailure {
                lane,
                stage: ExactDeliveryFailureStage::ReceiptSettlement,
                code: failure_code(code),
            })
    })
}

fn replace_exact_attempt_failure(
    diagnosis: &mut Option<ExactDeliveryFailure>,
    lane: Option<ExactDeliveryLane>,
    transport_failure: Option<ExactDeliveryFailure>,
    receipt_failure_code: Option<u16>,
) {
    *diagnosis = exact_attempt_failure(lane, transport_failure, receipt_failure_code);
}

fn exact_backoff(
    lane: ExactDeliveryLane,
    attempt_count: u32,
    now_ms: u64,
    next_retry_at_ms: u64,
) -> ExactDeliveryBackoff {
    let remaining_ms = next_retry_at_ms.saturating_sub(now_ms);
    let deadline_bucket = match remaining_ms {
        0..=30_000 => ExactDeliveryDeadlineBucket::WithinThirtySeconds,
        30_001..=120_000 => ExactDeliveryDeadlineBucket::WithinTwoMinutes,
        120_001..=300_000 => ExactDeliveryDeadlineBucket::WithinFiveMinutes,
        _ => ExactDeliveryDeadlineBucket::Later,
    };
    ExactDeliveryBackoff {
        lane,
        attempt_count,
        deadline_bucket,
    }
}

#[derive(Clone)]
pub(crate) struct DeliveryManifestRefreshContext {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    responder_device_id: DeviceId,
    responder_device_generation: u32,
}

impl std::fmt::Debug for DeliveryManifestRefreshContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeliveryManifestRefreshContext")
            .field("responder_device_id", &self.responder_device_id)
            .field(
                "responder_device_generation",
                &self.responder_device_generation,
            )
            .finish_non_exhaustive()
    }
}

impl DeliveryManifestRefreshContext {
    pub(crate) fn new_for_prepared(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        peer: &hub_store::PreparedPeerDestinationAuthority,
        destination: &IrohEndpointAddr,
    ) -> Result<Self, DeliveryRetryError> {
        let local = app.current_manifest_authority(peer.local_account())?;
        let local_matches = local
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
        let selector = peer.selector();
        let responder_matches = peer
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == selector.device_id
                    && entry.device_generation == selector.device_generation
                    && entry.iroh_endpoint_id.as_bytes() == destination.id.as_bytes()
                    && entry.iroh_endpoint_id == peer.stable_endpoint()
            });
        if !local_matches || !responder_matches {
            return Err(DeliveryRetryError::InvalidManifestRefreshContext);
        }
        Ok(Self {
            app,
            local_device,
            responder_device_id: selector.device_id,
            responder_device_generation: selector.device_generation,
        })
    }

    pub(crate) fn same_route_as(&self, other: &Self) -> bool {
        self.responder_device_id == other.responder_device_id
            && self.responder_device_generation == other.responder_device_generation
            && same_device_bundle(self.local_device.as_ref(), other.local_device.as_ref())
    }

    pub(crate) fn new(
        app: Arc<HubApp>,
        target: DeliveryRetryTarget<'_>,
        local_device: Arc<DeviceKeyBundle>,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
    ) -> Result<Self, DeliveryRetryError> {
        let authority = app.current_manifest_authority(target.local_account)?;
        let local_matches = authority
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
        let peer = app
            .store()
            .hub_cards()
            .current(target.peer_account)?
            .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        let responder_matches = peer
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == responder_device_id
                    && entry.device_generation == responder_device_generation
                    && entry.iroh_endpoint_id.as_bytes() == target.destination.id.as_bytes()
            });
        if !local_matches || !responder_matches {
            return Err(DeliveryRetryError::InvalidManifestRefreshContext);
        }
        Ok(Self {
            app,
            local_device,
            responder_device_id,
            responder_device_generation,
        })
    }

    /// Every current device of the peer an attempt dials, live links first, and whether any
    /// has one.
    async fn current_peer_candidates(
        &self,
        endpoint: &IrohEndpoint,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        configured_destination: &IrohEndpointAddr,
    ) -> Result<(Vec<IrohEndpointAddr>, bool), DeliveryRetryError> {
        let mut candidates =
            current_peer_delivery_candidates(&self.app, local_account, peer_account, now_ms)?;
        for candidate in &mut candidates {
            if candidate.destination.id == configured_destination.id {
                candidate
                    .destination
                    .addrs
                    .extend(configured_destination.addrs.iter().cloned());
            }
        }
        let (candidates, live) =
            recipient_devices::rank_active(endpoint, candidates, |candidate| {
                candidate.destination.id
            })
            .await;
        Ok((
            candidates
                .into_iter()
                .map(|candidate| candidate.destination)
                .collect(),
            live,
        ))
    }

    fn current_peer_destination(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        configured_destination: Option<&IrohEndpointAddr>,
    ) -> Result<IrohEndpointAddr, DeliveryRetryError> {
        let current = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        let required_card = responder_current_card(
            current.cards(),
            self.responder_device_id,
            self.responder_device_generation,
        )
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
        current_peer_destination_for_card(
            &self.app,
            local_account,
            peer_account,
            now_ms,
            required_card,
            configured_destination,
        )
    }
}

impl<'app> DeliveryRetry<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            friend_control: FriendRequestClient::new(),
            friend_packet: FriendPacketClient::new()
                .with_connection_pool(app.friend_packet_connections.clone()),
            mailbox: MailboxClient::new(),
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
            mailbox_refresh_hook: None,
            #[cfg(test)]
            after_mailbox_refresh_hook: None,
            #[cfg(test)]
            live_link_hook: Some(true),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: RetryPolicy) -> Self {
        self.policy = policy;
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

    #[cfg(test)]
    fn with_mailbox_refresh_hook(mut self, hook: MailboxTransportHook) -> Self {
        self.mailbox_refresh_hook = Some(hook);
        self
    }

    #[cfg(test)]
    fn with_after_mailbox_refresh_hook(mut self, hook: AfterMailboxRefreshHook) -> Self {
        self.after_mailbox_refresh_hook = Some(hook);
        self
    }

    /// `None` asks the endpoint, as outside tests.
    #[cfg(test)]
    fn with_live_link_hook(mut self, live: Option<bool>) -> Self {
        self.live_link_hook = live;
        self
    }

    pub async fn cancel_with_mailbox_delete(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxDeleteTarget>,
        delivery_id: hub_core::ids::DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<DeliveryCancelReport, DeliveryRetryError> {
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        let delivery = self.app.store().outbox().get(delivery_id)?;
        let status = self.app.deliveries().cancel(delivery_id, cancelled_at_ms)?;
        drop(guard);
        let mailbox_delete = match delivery
            .and_then(|delivery| delivery.mailbox_copy.map(|copy| (delivery.envelope, copy)))
        {
            None => MailboxDeleteResult::NotQueued,
            Some((envelope, copy)) => match mailbox {
                Some(target)
                    if self
                        .delete_mailbox_copy(endpoint, target, &envelope, copy, cancelled_at_ms)
                        .await =>
                {
                    MailboxDeleteResult::Deleted
                }
                _ => MailboxDeleteResult::Failed,
            },
        };
        Ok(DeliveryCancelReport {
            status,
            mailbox_delete,
        })
    }

    pub async fn cancel_local(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<DeliveryCancelReport, DeliveryRetryError> {
        self.cancel_local_capture(local_account, peer_account, delivery_id, cancelled_at_ms)
            .await
            .map(|(report, _)| report)
    }

    pub(crate) async fn cancel_local_capture(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<
        (
            DeliveryCancelReport,
            Option<(
                hub_core::packet::PacketEnvelope,
                hub_store::OutboxMailboxCopyState,
            )>,
        ),
        DeliveryRetryError,
    > {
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
        let mailbox_copy = delivery
            .mailbox_copy
            .map(|copy| (delivery.envelope.clone(), copy));
        let mailbox_delete = if mailbox_copy.is_some() {
            MailboxDeleteResult::Failed
        } else {
            MailboxDeleteResult::NotQueued
        };
        let status = self.app.deliveries().cancel(delivery_id, cancelled_at_ms)?;
        Ok((
            DeliveryCancelReport {
                status,
                mailbox_delete,
            },
            mailbox_copy,
        ))
    }

    pub(crate) async fn delete_cancelled_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxDeleteTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        copy: hub_store::OutboxMailboxCopyState,
        now_ms: u64,
    ) -> bool {
        self.delete_mailbox_copy(endpoint, target, envelope, copy, now_ms)
            .await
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

    pub(crate) async fn flush_route_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        refresh: Option<&DeliveryManifestRefreshContext>,
        batch: DeliveryRetryBatch,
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
                limit.saturating_add(1).min(MAX_DUE_QUERY_LIMIT),
            )?,
        };
        let mut report = DeliveryRetryReport::default();
        let mut due = due;
        if delivery_id.is_none() && due.len() > limit {
            due.truncate(limit);
            report.more_due = true;
        }
        for queued_delivery in due {
            let delivery_id = queued_delivery.envelope.delivery_id;
            // One delivery that fails never fails the route's sweep: it is deferred by its own
            // backoff and the next one goes (an exact retry still reports its error).
            let deferred_before = report.deferred;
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
                        mailbox_only.then(|| {
                            Arc::clone(&mailbox.expect("mailbox-only was validated").sender)
                        })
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
                    if delivery.envelope.recipient_manifest_id != current_manifest_id {
                        if !self
                            .retire_mailbox_copy(endpoint, mailbox, &delivery, snapshot, now_ms)
                            .await?
                        {
                            let guard = lock.lock().await;
                            let refresh_exit =
                                if let Some(current) = self.current_if_exact(snapshot)? {
                                    report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                                    self.record_deferred(&current, now_ms)?;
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

                let mut envelope = delivery.envelope.clone();
                if !matches!(
                    envelope.kind,
                    PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION | PacketKind::GENERIC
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

                let hedge = self.mailbox_hedge(
                    endpoint,
                    mailbox,
                    &delivery,
                    now_ms,
                    &direct_candidates,
                    live_link,
                );
                let fan_out = self
                    .direct_fan_out(
                        DirectFanOut {
                            endpoint,
                            local_device,
                            envelope: &envelope,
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
                    match hedged {
                        Some(hedged) => count_mailbox_copy(&mut report, &hedged.copied),
                        None => {
                            self.copy_for_unanswered_devices(
                                endpoint,
                                mailbox,
                                &delivery,
                                &fan_out.answered,
                                now_ms,
                                &mut report,
                            )
                            .await;
                        }
                    }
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
                            && current_peer_manifest_id(self.app, peer_account)?
                                != envelope.recipient_manifest_id
                        {
                            if self
                                .retire_mailbox_copy(endpoint, mailbox, &delivery, snapshot, now_ms)
                                .await?
                            {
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
                                envelope = delivery.envelope.clone();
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
                                let hedge = self.mailbox_hedge(
                                    endpoint,
                                    mailbox,
                                    &delivery,
                                    now_ms,
                                    &candidates,
                                    live_link,
                                );
                                let fan_out = self
                                    .direct_fan_out(
                                        DirectFanOut {
                                            endpoint,
                                            local_device,
                                            envelope: &envelope,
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
                                    match hedged {
                                        Some(hedged) => {
                                            count_mailbox_copy(&mut report, &hedged.copied);
                                        }
                                        None => {
                                            self.copy_for_unanswered_devices(
                                                endpoint,
                                                mailbox,
                                                &delivery,
                                                &fan_out.answered,
                                                now_ms,
                                                &mut report,
                                            )
                                            .await;
                                        }
                                    }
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
                let (copied, recorded) =
                    match hedged.take() {
                        Some(HedgedCopy { copied, recorded }) => (copied, recorded),
                        None => (
                            run_bounded_mailbox_work(self.maintain_mailbox_after_direct(
                                endpoint, mailbox, &delivery, now_ms,
                            ))
                            .await,
                            false,
                        ),
                    };
                let mailbox_result = match copied {
                    Ok(result) => result,
                    Err(()) => Ok(MailboxMaintenance::Failed),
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
                let mailbox_refused =
                    matches!(mailbox_result, Ok(MailboxMaintenance::Failed) | Err(_));
                match mailbox_result {
                    Ok(MailboxMaintenance::NotDue) => {}
                    Ok(MailboxMaintenance::Acknowledged(copy)) => {
                        if !recorded {
                            self.app
                                .deliveries()
                                .record_mailbox_acknowledgement(delivery_id, copy)?;
                        }
                        report.mailbox_acknowledged = report.mailbox_acknowledged.saturating_add(1);
                    }
                    Ok(MailboxMaintenance::Failed) => {
                        report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                    }
                    Err(DeliveryRetryError::Outbox(error)) => return Err(error.into()),
                    Err(_) => report.mailbox_failed = report.mailbox_failed.saturating_add(1),
                }
                self.record_deferred(&current, now_ms)?;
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
            }
            .await;
            // A delivery this attempt deferred tells the runtime when its retry is due.
            if attempt.is_ok() && report.deferred > deferred_before {
                self.note_next_retry(&mut report, delivery_id)?;
            }
            match attempt {
                Ok(DeliveryFlow::Next) => {}
                Ok(DeliveryFlow::Stop) => break,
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
                    if self.defer_failed_delivery(delivery_id, now_ms).await? {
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
                        matches!(
                            contacts[index].state,
                            hub_core::wire::ContactState::ACCEPTED
                                | hub_core::wire::ContactState::PENDING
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
        delivery: &'attempt hub_store::OutboxDelivery,
        now_ms: u64,
        candidates: &[IrohEndpointAddr],
        live_link: bool,
    ) -> Option<MailboxHedge<'attempt>> {
        if mailbox.is_none() || candidates.is_empty() {
            return None;
        }
        #[cfg(test)]
        let live_link = self.live_link_hook.unwrap_or(live_link);
        if crate::message_history::is_direct_message_packet(&delivery.envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(delivery.envelope.delivery_id.as_bytes()),
                revision = delivery.envelope.delivery_revision,
                live_link,
                "dm mailbox hedge: armed"
            );
        }
        Some(MailboxHedge {
            start: live_link.then(|| Box::pin(tokio::time::sleep(MAILBOX_HEDGE_DELAY))),
            work: Box::pin(run_bounded_mailbox_work(
                self.maintain_mailbox_after_direct(endpoint, mailbox, delivery, now_ms),
            )),
        })
    }

    /// Settles the attempt's hedged mailbox copy. An acknowledged one is recorded while the
    /// delivery is still the pending revision the attempt started with, so a sender stopped
    /// right after keeps it and its next attempt submits no second copy; a revision refresh
    /// later in the attempt retires it first. A delivered packet's copy is neither recorded nor
    /// retried, as D1.3's is not.
    async fn settle_hedged_copy(
        &self,
        lock: &tokio::sync::Mutex<()>,
        snapshot: DeliverySnapshot,
        copied: MailboxAttempt,
        outcome: &mut DirectFanOutOutcome,
    ) -> Result<(), DeliveryRetryError> {
        let mut recorded = false;
        if let Ok(Ok(MailboxMaintenance::Acknowledged(copy))) = &copied {
            let guard = lock.lock().await;
            if self.current_if_exact(snapshot)?.is_some() {
                self.app
                    .deliveries()
                    .record_mailbox_acknowledgement(snapshot.delivery_id, *copy)?;
                outcome.latest = self.current_if_exact(snapshot)?;
                recorded = true;
            }
            drop(guard);
        }
        outcome.hedged = Some(HedgedCopy { copied, recorded });
        Ok(())
    }

    /// D1 of P-MULTI-DEVICE-DM: dials every candidate at once, at most
    /// `DIRECT_FAN_OUT_IN_FLIGHT` in flight. Each device answers with its own receipt; the
    /// first valid one delivers, and the others may still answer within
    /// `DIRECT_RECEIPT_GRACE`. Every dial stays bound to exact current authority in
    /// `send_direct`, so an unreachable device never blocks a reachable one. The `hedge`
    /// copy runs alongside the dials ([`MailboxHedge`]).
    async fn direct_fan_out(
        &self,
        attempt: DirectFanOut<'_>,
        candidates: Vec<IrohEndpointAddr>,
        mut hedge: Option<MailboxHedge<'_>>,
    ) -> Result<DirectFanOutExit, DeliveryRetryError> {
        let DirectFanOut {
            endpoint,
            local_device,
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
        let mut dials: VecDeque<DirectDial<'_>> = candidates
            .into_iter()
            .map(|candidate| {
                let dial: DirectDial<'_> = Box::pin(async move {
                    tokio::time::timeout(
                        DIRECT_FAILOVER_CANDIDATE_TIMEOUT,
                        self.run_packet_network_attempt(
                            envelope,
                            self.send_direct(endpoint, candidate, local_device, envelope),
                        ),
                    )
                    .await
                    .unwrap_or(Ok(Err(DirectSendFailure::Deadline)))
                });
                dial
            })
            .collect();
        let mut outcome = DirectFanOutOutcome {
            attempted: false,
            delivered: false,
            reached: false,
            diagnostic_outcome: LocalDiagnosticOutcome::TransportError,
            exact_failure: None,
            latest: None,
            answered: Vec::new(),
            hedged: None,
        };
        let mut grace: Option<Pin<Box<tokio::time::Sleep>>> = None;
        loop {
            // A dial's result goes first: its receipt holds back a copy due at the same time.
            let event = tokio::select! {
                biased;
                next = next_direct_result(&mut dials) => FanOutEvent::Dial(next),
                () = elapsed(grace.as_mut()) => FanOutEvent::Dial(None),
                event = hedge_step(hedge.as_mut()) => event,
            };
            let next = match event {
                FanOutEvent::Dial(next) => next,
                FanOutEvent::HedgeStarted => {
                    if crate::message_history::is_direct_message_packet(envelope) {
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
            let Some(direct_attempt) = next else {
                break;
            };
            let Some(direct_attempt) = Self::finish_network_attempt(direct_attempt)? else {
                if outcome.delivered {
                    break;
                }
                return Ok(DirectFanOutExit::RelationshipClosed {
                    attempted: outcome.attempted,
                });
            };
            outcome.attempted = true;
            outcome.reached |= match &direct_attempt {
                Ok(_) => true,
                Err(error) => !error.is_unreachable(),
            };
            let (receipt, transport_failure) = match direct_attempt {
                Ok(receipt) => (receipt, None),
                Err(error) => (None, exact_lane.map(|lane| error.diagnostic(lane))),
            };
            let guard = lock.lock().await;
            if outcome.delivered {
                // Another device of the recipient account: the store keeps the first
                // receipt archived and settles this one as already delivered.
                if let Some(receipt) = receipt.as_ref()
                    && self.apply_direct_receipt(Some(receipt), now_ms).0
                {
                    outcome.answered.push(receipt_device(receipt));
                }
                drop(guard);
                continue;
            }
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
            if delivered && let Some(receipt) = receipt.as_ref() {
                outcome.delivered = true;
                outcome.answered.push(receipt_device(receipt));
                grace = Some(Box::pin(tokio::time::sleep(DIRECT_RECEIPT_GRACE)));
                // The peer holds the packet: a copy not started yet stays unstarted.
                if hedge.as_ref().is_some_and(|hedge| hedge.start.is_some()) {
                    hedge = None;
                }
            }
            drop(guard);
        }
        // A copy under way finishes, unless every slot device answered meanwhile.
        if let Some(hedge) = hedge.filter(|hedge| hedge.start.is_none())
            && (!outcome.delivered || leaves_unanswered_devices(envelope, &outcome.answered))
        {
            let copied = hedge.work.await;
            self.settle_hedged_copy(&lock, snapshot, copied, &mut outcome)
                .await?;
        }
        Ok(DirectFanOutExit::Finished(outcome))
    }

    /// Records how a fan-out ended; `None` ends this delivery's attempt.
    fn record_fan_out_exit(
        report: &mut DeliveryRetryReport,
        exact_lane: Option<ExactDeliveryLane>,
        exit: DirectFanOutExit,
    ) -> Option<DirectFanOutOutcome> {
        match exit {
            DirectFanOutExit::Finished(outcome) => {
                if outcome.attempted {
                    report.attempted = report.attempted.saturating_add(1);
                }
                if outcome.delivered {
                    report.delivered = report.delivered.saturating_add(1);
                    report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted);
                }
                Some(outcome)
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

    /// D1.3 of P-MULTI-DEVICE-DM: a direct delivery that left a slot device of the packet
    /// without a receipt (offline, unreachable or silent through the grace) leaves one
    /// mailbox copy for it in the same attempt. The outbox is Delivered by now, so the copy
    /// is neither recorded nor retried; the mailbox keeps it until every slot device acked.
    async fn copy_for_unanswered_devices(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxTarget>,
        delivery: &hub_store::OutboxDelivery,
        answered: &[(DeviceId, u32)],
        now_ms: u64,
        report: &mut DeliveryRetryReport,
    ) {
        if !leaves_unanswered_devices(&delivery.envelope, answered) {
            return;
        }
        let copied = run_bounded_mailbox_work(
            self.maintain_mailbox_after_direct(endpoint, mailbox, delivery, now_ms),
        )
        .await;
        count_mailbox_copy(report, &copied);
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
        let due = delivery.envelope.payload_class == PayloadClass::SESSION_CONTROL
            && delivery
                .envelope
                .expires_at_ms
                .is_some_and(|expires_at_ms| expires_at_ms <= now_ms);
        if due {
            self.app
                .deliveries()
                .expire(delivery.envelope.delivery_id, now_ms)?;
        }
        Ok(due)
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
            return hook(destination).await;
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
            PacketKind::FRIEND_REQUEST => self
                .friend_control
                .send(
                    endpoint,
                    destination,
                    &FriendControlBody::Request(FriendRequestBody {
                        version: WireVersion::new(),
                        authority: authority.carrier,
                        packet: envelope.clone(),
                    }),
                    &authority.page_plan,
                )
                .await
                .map(Some)
                .map_err(|error| DirectSendFailure::FriendControl(Box::new(error))),
            PacketKind::FRIEND_DECISION => self
                .friend_control
                .send(
                    endpoint,
                    destination,
                    &FriendControlBody::Decision(FriendDecisionBody {
                        version: WireVersion::new(),
                        authority: authority.carrier,
                        packet: envelope.clone(),
                    }),
                    &authority.page_plan,
                )
                .await
                .map(Some)
                .map_err(|error| DirectSendFailure::FriendControl(Box::new(error))),
            PacketKind::GENERIC => self
                .friend_packet
                .send(
                    endpoint,
                    destination,
                    &FriendPacketBody {
                        version: WireVersion::new(),
                        authority: authority.carrier,
                        packet: envelope.clone(),
                    },
                    &authority.page_plan,
                )
                .await
                .map(Some)
                .map_err(|error| DirectSendFailure::FriendPacket(Box::new(error))),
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
        Arc::new(move |_: IrohEndpointAddr| {
            let receipt = receipt.clone();
            Box::pin(async move { Ok(Some(receipt)) })
        })
    }

    fn apply_direct_receipt(
        &self,
        receipt: Option<&hub_net::FriendReceipt>,
        now_ms: u64,
    ) -> (bool, LocalDiagnosticOutcome, Option<u16>) {
        let Some(receipt) = receipt else {
            return (false, LocalDiagnosticOutcome::TransportError, Some(50));
        };
        let delivery =
            crate::latency_trace::Short(receipt.body.receipt.unsigned.delivery_id.as_bytes());
        let error = match self
            .app
            .deliveries()
            .apply_receipt_exchange_with_outcome(receipt, now_ms)
        {
            Ok(hub_store::OutboxReceiptApplyOutcome::Applied { .. }) => {
                tracing::info!(%delivery, "direct receipt: applied");
                return (true, LocalDiagnosticOutcome::Accepted, None);
            }
            Ok(hub_store::OutboxReceiptApplyOutcome::AlreadyDelivered { .. }) => {
                tracing::info!(%delivery, "direct receipt: already delivered");
                return (true, LocalDiagnosticOutcome::Accepted, None);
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

    async fn retire_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxTarget>,
        delivery: &hub_store::OutboxDelivery,
        snapshot: DeliverySnapshot,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        let Some(copy) = delivery.mailbox_copy else {
            return Ok(true);
        };
        if copy.requested_copy_expires_at_ms > now_ms {
            let Some(target) = mailbox else {
                return Ok(false);
            };
            if !self
                .delete_mailbox_copy(
                    endpoint,
                    &target.delete_target(),
                    &delivery.envelope,
                    copy,
                    now_ms,
                )
                .await
            {
                return Ok(false);
            }
        }
        let lock = self
            .app
            .delivery_lock(snapshot.delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        let Some(current) = self.current_if_exact(snapshot)? else {
            return Ok(false);
        };
        if current.mailbox_copy != Some(copy) {
            return Ok(false);
        }
        self.app.store().outbox().clear_mailbox_copy_if_matches(
            delivery.envelope.delivery_id,
            delivery.envelope.packet_id,
            copy,
        )?;
        let cleared = self
            .app
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)?
            .is_some_and(|current| snapshot.matches(&current) && current.mailbox_copy.is_none());
        drop(guard);
        Ok(cleared)
    }

    async fn maintain_mailbox_after_direct(
        &self,
        endpoint: &IrohEndpoint,
        mailbox: Option<&DeliveryMailboxTarget>,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        let Some(mailbox) = mailbox else {
            return Ok(MailboxMaintenance::NotDue);
        };
        let current_mailbox = if delivery.mailbox_copy.is_none() {
            mailbox.for_current_peer(self.app).ok()
        } else {
            Some(mailbox.clone())
        };
        let Some(current_mailbox) = current_mailbox else {
            return Ok(MailboxMaintenance::Failed);
        };
        self.maintain_mailbox_copy(endpoint, &current_mailbox, delivery, now_ms)
            .await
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
        self.app.deliveries().record_retry(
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
                    room_sync_failure: None,
                    byte_count: u64::try_from(envelope.ciphertext.len()).unwrap_or(u64::MAX),
                    provider_detail: None,
                    stream_detail: None,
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

    async fn maintain_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        target.validate_current(self.app)?;
        let envelope = &delivery.envelope;
        self.validate_mailbox_packet_current(target, envelope)?;
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes()
            || envelope.from_account != target.local_account
            || envelope.to_account != target.peer_account
            || envelope.from_device != target.sender.device_id()
            || envelope.from_device_generation != target.sender.generation()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let capability_id = derive_friend_submission_capability_id(target.submission_secret);
        let matching_copy = delivery.mailbox_copy.filter(|copy| {
            copy.delivery_revision == envelope.delivery_revision
                && copy.mailbox_endpoint_id.as_bytes() == target.destination.id.as_bytes()
                && copy.mailbox_inbox_id == target.inbox_id
                && copy.submission_capability_id == capability_id
        });
        let renewable_copy =
            matching_copy.filter(|copy| copy.requested_copy_expires_at_ms > now_ms);
        if matching_copy.is_some_and(|copy| {
            copy.acknowledged_at_ms
                .saturating_add(MAILBOX_MAINTENANCE_INTERVAL_MS)
                > now_ms
        }) {
            return Ok(MailboxMaintenance::NotDue);
        }
        let requested_copy_expires_at_ms = now_ms
            .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
            .map(|expiry| expiry.min(envelope.expires_at_ms.unwrap_or(u64::MAX)))
            .filter(|expiry| *expiry > now_ms)
            .ok_or(DeliveryRetryError::PacketExpired)?;
        let acknowledged = if renewable_copy.is_some() {
            let refreshed = self
                .run_packet_network_attempt(
                    envelope,
                    self.refresh_mailbox(
                        endpoint,
                        target,
                        envelope,
                        now_ms,
                        requested_copy_expires_at_ms,
                    ),
                )
                .await?;
            #[cfg(test)]
            if let Some(hook) = &self.after_mailbox_refresh_hook {
                hook(envelope.delivery_id);
            }
            let resubmitted = self
                .run_packet_network_attempt(
                    envelope,
                    self.submit_mailbox(endpoint, target, envelope, requested_copy_expires_at_ms),
                )
                .await?;
            refreshed || resubmitted
        } else {
            self.run_packet_network_attempt(
                envelope,
                self.submit_mailbox(endpoint, target, envelope, requested_copy_expires_at_ms),
            )
            .await?
        };
        if !acknowledged {
            return Ok(MailboxMaintenance::Failed);
        }
        target.validate_current(self.app)?;
        self.validate_mailbox_packet_current(target, envelope)?;
        Ok(MailboxMaintenance::Acknowledged(
            hub_store::OutboxMailboxCopyState {
                delivery_revision: envelope.delivery_revision,
                mailbox_endpoint_id: HubIrohEndpointId::from_bytes(
                    *target.destination.id.as_bytes(),
                ),
                mailbox_inbox_id: target.inbox_id,
                submission_capability_id: capability_id,
                acknowledged_at_ms: now_ms,
                requested_copy_expires_at_ms,
            },
        ))
    }

    async fn submit_mailbox(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&envelope.packet_id.as_bytes()[..16]);
        let item_id = mailbox_packet_item_id(envelope.packet_id);
        let Ok(authority) = self.app.prepare_packet_authority(envelope, &target.sender) else {
            return false;
        };
        let request = MailboxSubmitRequest {
            version: WireVersion::new(),
            friend_submission_secret: target.submission_secret,
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKind::PACKET,
            item_id,
            authority: MailboxItemAuthority {
                version: WireVersion::new(),
                kind: ArtifactKind::PACKET,
                carrier: authority.carrier,
            },
            requested_copy_expires_at_ms,
            ext: Default::default(),
        };
        #[cfg(test)]
        if let Some(hook) = &self.mailbox_submit_hook {
            return hook().await;
        }
        if crate::message_history::is_direct_message_packet(envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                revision = envelope.delivery_revision,
                "dm mailbox submit: attempting"
            );
        }
        let response = self
            .mailbox
            .submit(
                endpoint,
                target.destination.clone(),
                MailboxRequestId::from_bytes(request_id),
                &request,
                &MailboxItemFrame::Packet(envelope.clone()),
                &authority.page_plan,
            )
            .await;
        let stored = response
            .as_ref()
            .is_ok_and(|response| mailbox_submit_stored(response.outcome));
        if crate::message_history::is_direct_message_packet(envelope) {
            tracing::info!(
                delivery = %crate::latency_trace::Short(envelope.delivery_id.as_bytes()),
                revision = envelope.delivery_revision,
                stored,
                transport_ok = response.is_ok(),
                "dm mailbox submit: completed"
            );
        }
        stored
    }

    async fn refresh_mailbox(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        now_ms: u64,
        requested_copy_expires_at_ms: u64,
    ) -> bool {
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes() {
            return false;
        }
        let Ok(packet_authority) = self.app.prepare_packet_authority(envelope, &target.sender)
        else {
            return false;
        };
        let Ok(authority) = packet_authority.prepare_mailbox_mutation_authority(&target.sender)
        else {
            return false;
        };
        let intent = MailboxRefreshIntent {
            version: WireVersion::new(),
            target_inbox_id: target.inbox_id,
            item_kind: MailboxItemKind::PACKET,
            item_id: mailbox_packet_item_id(envelope.packet_id),
            delivery_id: Some(envelope.delivery_id),
            delivery_revision: Some(envelope.delivery_revision),
            requested_copy_expires_at_ms,
            authority: authority.authority,
        };
        let Ok(payload) = encode_canonical_body(&intent) else {
            return false;
        };
        let Some(expires_at_ms) = now_ms.checked_add(ALLOWED_CLOCK_SKEW_MS) else {
            return false;
        };
        let mut request_transcript = Vec::with_capacity(48);
        request_transcript.extend_from_slice(envelope.packet_id.as_bytes());
        request_transcript.extend_from_slice(&requested_copy_expires_at_ms.to_be_bytes());
        request_transcript.extend_from_slice(b"refresh");
        let request_hash = derive_mailbox_payload_hash(&request_transcript);
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&request_hash.as_bytes()[..16]);
        let Ok(command) = target
            .sender
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::REFRESH,
                request_id: MailboxRequestId::from_bytes(request_id),
                account_id: envelope.from_account,
                device_id: target.sender.device_id(),
                device_generation: target.sender.generation(),
                manifest_id: target.sender_manifest_id,
                client_endpoint_id: target.sender_endpoint_id,
                mailbox_inbox_id: target.sender_mailbox_inbox_id,
                issued_at_ms: now_ms,
                expires_at_ms,
                payload_hash: derive_mailbox_payload_hash(&payload),
            })
        else {
            return false;
        };
        let Ok(request) = MailboxAuthorizedRequest::new_without_manifest_proof(command, &intent)
        else {
            return false;
        };
        #[cfg(test)]
        if let Some(hook) = &self.mailbox_refresh_hook {
            return hook().await;
        }
        self.mailbox
            .refresh(
                endpoint,
                target.destination.clone(),
                &request,
                &authority.page_plan,
            )
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
    }

    async fn delete_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxDeleteTarget,
        envelope: &hub_core::packet::PacketEnvelope,
        copy: hub_store::OutboxMailboxCopyState,
        now_ms: u64,
    ) -> bool {
        let destination = if copy.mailbox_endpoint_id.as_bytes() == target.destination.id.as_bytes()
        {
            target.destination.clone()
        } else {
            let Ok(endpoint_id) = IrohEndpointId::from_bytes(copy.mailbox_endpoint_id.as_bytes())
            else {
                return false;
            };
            IrohEndpointAddr::new(endpoint_id)
        };
        if endpoint.id().as_bytes() != target.sender_endpoint_id.as_bytes()
            || target.validate_current(self.app).is_err()
            || envelope.from_account != target.local_account
            || envelope.to_account != target.peer_account
            || envelope.from_device != target.sender.device_id()
            || envelope.from_device_generation != target.sender.generation()
            || copy.delivery_revision != envelope.delivery_revision
        {
            return false;
        }
        let Ok(packet_authority) = self.app.prepare_packet_authority(envelope, &target.sender)
        else {
            return false;
        };
        let Ok(authority) = packet_authority.prepare_mailbox_mutation_authority(&target.sender)
        else {
            return false;
        };
        let intent = MailboxDeleteIntent {
            version: WireVersion::new(),
            target_inbox_id: copy.mailbox_inbox_id,
            item_kind: MailboxItemKind::PACKET,
            item_id: mailbox_packet_item_id(envelope.packet_id),
            authority: authority.authority,
        };
        let Ok(payload) = encode_canonical_body(&intent) else {
            return false;
        };
        let Some(expires_at_ms) = now_ms.checked_add(ALLOWED_CLOCK_SKEW_MS) else {
            return false;
        };
        let mut request_transcript = Vec::with_capacity(38);
        request_transcript.extend_from_slice(envelope.packet_id.as_bytes());
        request_transcript.extend_from_slice(b"delete");
        let request_hash = derive_mailbox_payload_hash(&request_transcript);
        let mut request_id = [0_u8; 16];
        request_id.copy_from_slice(&request_hash.as_bytes()[..16]);
        let Ok(command) = target
            .sender
            .sign_mailbox_device_command(MailboxDeviceCommandUnsigned {
                version: WireVersion::new(),
                operation: MailboxOperation::DELETE,
                request_id: MailboxRequestId::from_bytes(request_id),
                account_id: envelope.from_account,
                device_id: target.sender.device_id(),
                device_generation: target.sender.generation(),
                manifest_id: target.sender_manifest_id,
                client_endpoint_id: target.sender_endpoint_id,
                mailbox_inbox_id: target.sender_mailbox_inbox_id,
                issued_at_ms: now_ms,
                expires_at_ms,
                payload_hash: derive_mailbox_payload_hash(&payload),
            })
        else {
            return false;
        };
        let Ok(request) = MailboxAuthorizedRequest::new_without_manifest_proof(command, &intent)
        else {
            return false;
        };
        self.mailbox
            .delete(endpoint, destination, &request, &authority.page_plan)
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
    }
}

/// The packet kinds a queued delivery re-encrypts for the recipient's current
/// manifest: friend packets, and friend requests and decisions.
fn refreshes_stale_recipient_manifest(kind: PacketKind) -> bool {
    matches!(
        kind,
        PacketKind::GENERIC | PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION
    )
}

fn direct_diagnostic_protocol(kind: PacketKind) -> Option<LocalDiagnosticProtocol> {
    match kind {
        PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION => {
            Some(LocalDiagnosticProtocol::FriendRequest)
        }
        PacketKind::GENERIC => Some(LocalDiagnosticProtocol::FriendPacket),
        _ => None,
    }
}

/// Whether `peer_account` is an accepted contact by the current account view, rebuilt when the
/// stored one is stale (R-SYNC-5): a stale checkpoint must not read as a closed relationship.
fn contact_is_accepted(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, DeliveryRetryError> {
    let checkpoint = app
        .current_account_view(local_account)
        .map_err(|error| DeliveryRetryError::RebuildAccountView(Box::new(error)))?;
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    Ok(contacts
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| contacts[index].state == hub_core::wire::ContactState::ACCEPTED))
}

async fn run_bounded_mailbox_work<Output>(
    work: impl Future<Output = Output>,
) -> Result<Output, ()> {
    tokio::time::timeout(FAILOVER_MAILBOX_TIMEOUT, work)
        .await
        .map_err(|_| ())
}

fn current_peer_manifest_id(
    app: &HubApp,
    peer_account: AccountId,
) -> Result<ManifestId, DeliveryRetryError> {
    app.store()
        .hub_cards()
        .current(peer_account)?
        .map(|snapshot| snapshot.manifest_id())
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)
}

pub(crate) fn current_peer_destination(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    let candidates = current_peer_delivery_candidates(app, local_account, peer_account, now_ms)?;
    let mut destination = candidates
        .into_iter()
        .next()
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?
        .destination;
    if let Some(configured_destination) = configured_destination
        && destination.id == configured_destination.id
    {
        destination
            .addrs
            .extend(configured_destination.addrs.iter().cloned());
    }
    Ok(destination)
}

fn current_peer_delivery_candidates(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
) -> Result<Vec<PeerDeliveryCandidate>, DeliveryRetryError> {
    let current = app
        .store()
        .hub_cards()
        .current(peer_account)?
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
    let served =
        recipient_devices::served_devices(app, local_account, peer_account, current.manifest());
    let mut candidates = Vec::with_capacity(served.len());
    for entry in &served {
        let prepared = app.store().peer_destinations().prepare_current_device(
            local_account,
            peer_account,
            hub_store::DeviceRouteSelector {
                account_id: peer_account,
                device_id: entry.device_id,
                device_generation: entry.device_generation,
            },
        )?;
        let (destination, issued_at_ms) = match app
            .store()
            .device_routes()
            .resolve_peer_failover_for_dial(&prepared, now_ms)
        {
            Ok(selected) => (
                endpoint_addr_from_device_route(selected.endpoint(), selected.route())?,
                selected.route().map(|route| route.unsigned.issued_at_ms),
            ),
            // P1.7: routes reach contacts only on demand, so a stored one is often stale.
            // The device is dialed by its endpoint id alone; iroh discovery finds it.
            Err(hub_store::PeerDestinationStoreError::DeviceRoute(
                hub_store::DeviceRouteStoreError::RouteExpired { .. }
                | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
            )) => (
                endpoint_addr_from_device_route(entry.iroh_endpoint_id, None)?,
                None,
            ),
            Err(error) => return Err(error.into()),
        };
        candidates.push(PeerDeliveryCandidate {
            destination,
            issued_at_ms,
            published: current.cards().iter().any(|card| {
                card.unsigned.signer_device_id == entry.device_id
                    && card.unsigned.signer_device_generation == entry.device_generation
            }),
        });
    }
    candidates.sort_by_key(|candidate| {
        (
            std::cmp::Reverse(candidate.issued_at_ms),
            std::cmp::Reverse(candidate.published),
            candidate.destination.id,
        )
    });
    Ok(candidates)
}

#[derive(Clone)]
struct PeerDeliveryCandidate {
    destination: IrohEndpointAddr,
    issued_at_ms: Option<u64>,
    published: bool,
}

#[cfg(test)]
fn ordered_current_cards(cards: &[HubCard]) -> Vec<&HubCard> {
    let mut ordered = cards.iter().collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|card| {
        (
            card.unsigned.signer_device_id,
            card.unsigned.signer_device_generation,
        )
    });
    ordered
}

pub(crate) fn current_peer_destination_for_card(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    required_card: &HubCard,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    current_peer_destination_inner(
        app,
        local_account,
        peer_account,
        now_ms,
        Some(required_card),
        configured_destination,
    )
}

fn current_peer_destination_inner(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    now_ms: u64,
    required_card: Option<&HubCard>,
    configured_destination: Option<&IrohEndpointAddr>,
) -> Result<IrohEndpointAddr, DeliveryRetryError> {
    let authority = app.store().peer_destinations().prepare_current(
        local_account,
        peer_account,
        required_card,
    )?;
    let selected = app
        .store()
        .device_routes()
        .resolve_peer_for_dial(&authority, now_ms)?;
    let mut destination = endpoint_addr_from_device_route(selected.endpoint(), selected.route())?;
    if let Some(configured_destination) = configured_destination
        && destination.id == configured_destination.id
    {
        destination
            .addrs
            .extend(configured_destination.addrs.iter().cloned());
    }
    Ok(destination)
}

fn responder_current_card(
    cards: &[HubCard],
    responder_device_id: DeviceId,
    responder_device_generation: u32,
) -> Option<&HubCard> {
    cards.iter().find(|card| {
        card.unsigned.signer_device_id == responder_device_id
            && card.unsigned.signer_device_generation == responder_device_generation
    })
}

/// Stored HubCards were already cryptographically validated. Continuity additionally
/// requires the exact original signing/encryption keys, generation and endpoint to remain
/// active in the complete current root, with the same inbox. It grants no direct authority.
fn mailbox_card_is_current_capability(
    historical: &hub_core::manifest::DeviceManifest,
    current: &hub_core::manifest::DeviceManifest,
    card: &HubCard,
) -> bool {
    if current.id_body.account_id != card.unsigned.account_id
        || current.id_body.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
    {
        return false;
    }
    let old = historical
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == card.unsigned.signer_device_id
                && entry.device_generation == card.unsigned.signer_device_generation
                && entry.signing_public_key == card.unsigned.signer_public_key
                && entry.iroh_endpoint_id == card.unsigned.iroh_endpoint_id
        });
    old.is_some_and(|old| {
        current
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry == old)
    })
}

impl DeliveryMailboxTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let authority = app.current_manifest_authority(local_account)?;
        let manifest = authority.manifest();
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let current = app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest = recipient_devices::current_manifest(app, local_account, peer_account)?;
        let mut matching = current.cards().iter().filter(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == destination.id.as_bytes()
                && mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
        });
        let card = matching
            .next()
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        if matching.any(|other| {
            other.unsigned.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
                || other.unsigned.friend_submission_secret != card.unsigned.friend_submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            inbox_id: card.unsigned.mailbox_inbox_id,
            submission_secret: card.unsigned.friend_submission_secret,
            sender,
            sender_manifest_id: manifest.manifest_id,
            sender_mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.iroh_endpoint_id,
        })
    }

    fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        self.validate_sender_current(app)?;
        let current = app
            .store()
            .hub_cards()
            .current(self.peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest =
            recipient_devices::current_manifest(app, self.local_account, self.peer_account)?;
        if !current.cards().iter().any(|card| {
            mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
                && card.unsigned.mailbox_service_endpoint_id.as_bytes()
                    == self.destination.id.as_bytes()
                && card.unsigned.mailbox_inbox_id == self.inbox_id
                && card.unsigned.friend_submission_secret == self.submission_secret
        }) {
            return Err(DeliveryRetryError::MailboxRouteStale);
        }
        Ok(())
    }

    fn for_current_peer(&self, app: &HubApp) -> Result<Self, DeliveryRetryError> {
        let current = app
            .store()
            .hub_cards()
            .current(self.peer_account)?
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let peer_manifest =
            recipient_devices::current_manifest(app, self.local_account, self.peer_account)?;
        let card = current
            .cards()
            .iter()
            .find(|card| {
                mailbox_card_is_current_capability(current.manifest(), &peer_manifest, card)
            })
            .ok_or(DeliveryRetryError::MailboxRouteStale)?;
        let destination = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )
        .or_else(|_| {
            IrohEndpointId::from_bytes(card.unsigned.mailbox_service_endpoint_id.as_bytes())
                .map(IrohEndpointAddr::new)
                .map_err(|_| hub_net::EndpointHintError::InvalidEndpointId)
        })?;
        Self::new(
            app,
            self.local_account,
            self.peer_account,
            destination,
            Arc::clone(&self.sender),
        )
    }

    fn validate_sender_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let authority = app.current_manifest_authority(self.local_account)?;
        let manifest = authority.manifest();
        let sender_is_current = manifest.manifest_id == self.sender_manifest_id
            && manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.iroh_endpoint_id == self.sender_endpoint_id
                });
        if !sender_is_current {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(())
    }
}

impl DeliveryMailboxDeleteTarget {
    pub fn new(
        app: &HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        destination: IrohEndpointAddr,
        sender: Arc<DeviceKeyBundle>,
    ) -> Result<Self, DeliveryRetryError> {
        if local_account == peer_account {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        let authority = app.current_manifest_authority(local_account)?;
        let manifest = authority.manifest();
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == sender.device_id()
                    && entry.device_generation == sender.generation()
            })
            .ok_or(DeliveryRetryError::InvalidMailboxTarget)?;
        if entry.signing_public_key != sender.signing_key().public_key()
            || entry.encryption_public_key != sender.encryption_key().public_key()
        {
            return Err(DeliveryRetryError::InvalidMailboxTarget);
        }
        Ok(Self {
            destination,
            local_account,
            peer_account,
            sender,
            sender_manifest_id: manifest.manifest_id,
            sender_mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            sender_endpoint_id: entry.iroh_endpoint_id,
        })
    }

    fn validate_current(&self, app: &HubApp) -> Result<(), DeliveryRetryError> {
        let authority = app.current_manifest_authority(self.local_account)?;
        let manifest = authority.manifest();
        let sender_is_current = manifest.manifest_id == self.sender_manifest_id
            && manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.sender.device_id()
                        && entry.device_generation == self.sender.generation()
                        && entry.signing_public_key == self.sender.signing_key().public_key()
                        && entry.encryption_public_key == self.sender.encryption_key().public_key()
                        && entry.iroh_endpoint_id == self.sender_endpoint_id
                });
        if sender_is_current {
            Ok(())
        } else {
            Err(DeliveryRetryError::InvalidMailboxTarget)
        }
    }
}

impl DeliveryMailboxTarget {
    pub(crate) fn delete_target(&self) -> DeliveryMailboxDeleteTarget {
        DeliveryMailboxDeleteTarget {
            destination: self.destination.clone(),
            local_account: self.local_account,
            peer_account: self.peer_account,
            sender: Arc::clone(&self.sender),
            sender_manifest_id: self.sender_manifest_id,
            sender_mailbox_inbox_id: self.sender_mailbox_inbox_id,
            sender_endpoint_id: self.sender_endpoint_id,
        }
    }
}

/// Whether a mailbox answered a submit by storing the copy. `RETRY_LATER`
/// (its rate limits, or a full queue) stores nothing, so the delivery stays
/// pending without a recorded copy and its next retry, at the regular
/// backoff, submits again.
fn mailbox_submit_stored(outcome: MailboxOutcome) -> bool {
    outcome == MailboxOutcome::ACCEPTED
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MailboxMaintenance {
    NotDue,
    Acknowledged(hub_store::OutboxMailboxCopyState),
    Failed,
}

enum DeliveryRefreshOutcome {
    Ready(Box<hub_store::OutboxDelivery>),
    Changed,
    MissingSourceDeferred,
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryRetryError {
    #[error("friend packet content is unsupported")]
    UnsupportedFriendPacketContent,
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    PeerDestination(#[from] hub_store::PeerDestinationStoreError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    AccountView(Box<hub_store::AccountViewCheckpointStoreError>),
    #[error(transparent)]
    RebuildAccountView(Box<crate::RebuildAccountViewError>),
    #[error(transparent)]
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error("delivery retry manifest proof is invalid: {0}")]
    ManifestProof(Box<crate::FriendIngressError>),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error("delivery retry mailbox target is invalid")]
    InvalidMailboxTarget,
    #[error("delivery retry coordination state is unavailable")]
    CoordinationUnavailable,
    #[error("delivery retry mailbox route is stale")]
    MailboxRouteStale,
    #[error("delivery retry peer route is unavailable")]
    PeerRouteUnavailable,
    #[error("delivery retry manifest-refresh context is invalid")]
    InvalidManifestRefreshContext,
    #[error("delivery retry packet has no renewable mailbox lifetime")]
    PacketExpired,
    #[error("delivery does not belong to the selected account route")]
    DeliveryRouteMismatch,
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
    #[error("friend packet revision authoring failed: {0}")]
    FriendPacket(Box<crate::FriendPacketAuthoringError>),
    #[error(transparent)]
    OwnedControlSource(Box<crate::AcceptFriendRequestError>),
    #[error(transparent)]
    RelationshipClosed(#[from] RelationshipDeliveryClosed),
}

impl From<crate::supported_friend_content::UnsupportedFriendPacketContent> for DeliveryRetryError {
    fn from(_: crate::supported_friend_content::UnsupportedFriendPacketContent) -> Self {
        Self::UnsupportedFriendPacketContent
    }
}

impl From<crate::FriendPacketAuthoringError> for DeliveryRetryError {
    fn from(error: crate::FriendPacketAuthoringError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}

impl From<hub_store::AccountViewCheckpointStoreError> for DeliveryRetryError {
    fn from(error: hub_store::AccountViewCheckpointStoreError) -> Self {
        Self::AccountView(Box::new(error))
    }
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
        ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId, ManifestId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
            RelayUrls, derive_manifest_id,
        },
        wire::{ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, WireVersion},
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
            self.app
                .deliveries()
                .enqueue(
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
                                created_at_ms: 1,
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
                .deliveries()
                .refresh(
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
        Arc::new(move |_: hub_net::IrohEndpointAddr| {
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
        })
    }

    fn counting_send_hook(count: Arc<AtomicUsize>) -> DirectSendHook {
        Arc::new(move |_: hub_net::IrohEndpointAddr| {
            let count = Arc::clone(&count);
            Box::pin(async move {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            })
        })
    }

    fn friend_packet_timeout_hook() -> DirectSendHook {
        Arc::new(|_: hub_net::IrohEndpointAddr| {
            Box::pin(async {
                Err(DirectSendFailure::FriendPacket(Box::new(
                    hub_net::FriendPacketClientError::Timeout,
                )))
            })
        })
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
            mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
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
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: MailboxInboxId::from_bytes([91; 32]),
                friend_submission_secret: FriendSubmissionSecret::from_bytes([92; 16]),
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
        let delivery = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 80);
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
        fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 81);
        let endpoint = test_endpoint(75).await;
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new(Mutex::new(Some(release_rx)));
        let hook: DirectSendHook = Arc::new(move |_: hub_net::IrohEndpointAddr| {
            let entered = entered.lock().unwrap().take().unwrap();
            let release = release.lock().unwrap().take().unwrap();
            Box::pin(async move {
                let _ = entered.send(());
                let _ = release.await;
                Ok(None)
            })
        });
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

        assert_eq!(work.await.unwrap(), Err(()));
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
        let delivery = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 100);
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

    #[tokio::test]
    async fn exact_future_backoff_is_typed_and_recovery_bypasses_it() {
        let fixture = Arc::new(DeliveryFixture::new());
        let delivery = fixture.enqueue(PacketKind::FRIEND_REQUEST, PayloadClass::INLINE, None, 110);
        fixture
            .app
            .deliveries()
            .record_retry(delivery.envelope.delivery_id, 10, 20_010)
            .unwrap();
        let endpoint = test_endpoint(73).await;
        let destination = endpoint.addr();
        let sends = Arc::new(AtomicUsize::new(0));
        let target = DeliveryRetryTarget {
            destination: &destination,
            mailbox: None,
            local_device: &fixture.sender,
            local_account: fixture.sender_account,
            peer_account: fixture.recipient_account,
        };
        let retry = fixture
            .app
            .delivery_retry()
            .with_direct_send_hook(counting_send_hook(Arc::clone(&sends)));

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
        assert_eq!(failure.code, NonZeroU16::new(50).unwrap());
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
