use std::{
    future::Future,
    num::NonZeroU16,
    sync::{Arc, Mutex},
};

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendDecisionBody, FriendPacketBody, FriendRequestBody},
    hub_card::HubCard,
    ids::{
        AccountId, DeliveryId, DeviceId, IrohEndpointId as HubIrohEndpointId, MailboxInboxId,
        MailboxRequestId, ManifestId, RoomId, RoomOperationId,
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
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, verify_packet_signature};
use hub_net::{
    FrameIoError, FriendControlBody, FriendPacketClient, FriendPacketClientError,
    FriendRequestClient, FriendRequestClientError, HubConnectError, HubStreamError, IrohEndpoint,
    IrohEndpointAddr, IrohEndpointId, MailboxClient, MailboxItemFrame, ProtocolResourceError,
    endpoint_addr_from_device_route, endpoint_addr_from_hints,
};
use hub_store::{
    LocalDiagnosticDirection, LocalDiagnosticObservation, LocalDiagnosticOutcome,
    LocalDiagnosticProtocol, OutboxReceiptApplyOutcome, OutboxState, OutboxStatus,
    OutboxStoreError,
};

use crate::{ApplyReceiptError, HubApp, RelationshipDeliveryClosed, RelationshipDeliveryKey};

const MAILBOX_MAINTENANCE_INTERVAL_MS: u64 = 21_600_000;
const DIRECT_FAILOVER_CANDIDATES_PER_QUANTUM: usize = 2;
const DIRECT_FAILOVER_CANDIDATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);
const FAILOVER_MAILBOX_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(75);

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
    pub(crate) exact_outcome: Option<ExactDeliveryRetryOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactDeliveryLane {
    Generic,
    RoomInvite,
    RoomJoinRequest,
    RoomJoinGrant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExactDeliveryFailureStage {
    RouteAuthority,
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
}

#[cfg(test)]
type DirectSendHook = Arc<
    dyn Fn() -> std::pin::Pin<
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
    exact_owner: Option<ExactDeliveryOwner>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExactDeliveryOwner {
    Generic,
    RoomInvite {
        room_id: RoomId,
        operation_id: RoomOperationId,
    },
    RoomJoinRequest(hub_store::RoomInviteDeliveryRecord),
    RoomJoinGrant(hub_store::OutgoingRoomJoinGrantIntent),
}

impl ExactDeliveryOwner {
    const fn is_typed(&self) -> bool {
        matches!(
            self,
            Self::RoomInvite { .. } | Self::RoomJoinRequest(_) | Self::RoomJoinGrant(_)
        )
    }

    const fn lane(&self) -> ExactDeliveryLane {
        match self {
            Self::Generic => ExactDeliveryLane::Generic,
            Self::RoomInvite { .. } => ExactDeliveryLane::RoomInvite,
            Self::RoomJoinRequest(_) => ExactDeliveryLane::RoomJoinRequest,
            Self::RoomJoinGrant(_) => ExactDeliveryLane::RoomJoinGrant,
        }
    }
}

impl DeliveryRetryBatch {
    pub(crate) const fn route(now_ms: u64, limit: usize, reset_backoff: bool) -> Self {
        Self {
            now_ms,
            limit,
            reset_backoff,
            delivery_id: None,
            exact_owner: None,
        }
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
            exact_owner: Some(ExactDeliveryOwner::Generic),
        }
    }

    const fn room_invite_delivery(
        now_ms: u64,
        delivery_id: DeliveryId,
        room_id: RoomId,
        operation_id: RoomOperationId,
        reset_backoff: bool,
    ) -> Self {
        Self {
            now_ms,
            limit: 1,
            reset_backoff,
            delivery_id: Some(delivery_id),
            exact_owner: Some(ExactDeliveryOwner::RoomInvite {
                room_id,
                operation_id,
            }),
        }
    }

    fn room_join_request_delivery(
        now_ms: u64,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
        reset_backoff: bool,
    ) -> Self {
        Self {
            now_ms,
            limit: 1,
            reset_backoff,
            delivery_id: Some(delivery_id),
            exact_owner: Some(ExactDeliveryOwner::RoomJoinRequest(accepted_invite.clone())),
        }
    }

    fn room_join_grant_delivery(
        now_ms: u64,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
        reset_backoff: bool,
    ) -> Self {
        Self {
            now_ms,
            limit: 1,
            reset_backoff,
            delivery_id: Some(delivery_id),
            exact_owner: Some(ExactDeliveryOwner::RoomJoinGrant(intent.clone())),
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
    failover_cursor: Arc<Mutex<PeerFailoverCursor>>,
}

#[derive(Default)]
struct PeerFailoverCursor {
    identity: Option<(ManifestId, Vec<([u8; 32], Option<u64>)>)>,
    next: usize,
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
            failover_cursor: Arc::new(Mutex::new(PeerFailoverCursor::default())),
        })
    }

    fn current_peer_candidate_quantum(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        now_ms: u64,
        configured_destination: &IrohEndpointAddr,
    ) -> Result<Vec<IrohEndpointAddr>, DeliveryRetryError> {
        let (manifest_id, mut candidates) =
            current_peer_delivery_candidates(&self.app, local_account, peer_account, now_ms)?;
        for candidate in &mut candidates {
            if candidate.destination.id == configured_destination.id {
                candidate
                    .destination
                    .addrs
                    .extend(configured_destination.addrs.iter().cloned());
            }
        }
        let mut cursor = self
            .failover_cursor
            .lock()
            .map_err(|_| DeliveryRetryError::CoordinationUnavailable)?;
        Ok(select_failover_quantum(
            &mut cursor,
            manifest_id,
            candidates,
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
            friend_packet: FriendPacketClient::new(),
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

    pub async fn flush_delivery_after_recovery(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::delivery(now_ms, delivery_id),
        )
        .await
    }

    pub(crate) async fn flush_room_invite_delivery_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        plan: &crate::rooms::OutgoingRoomInvitePlan,
        delivery_id: DeliveryId,
        now_ms: u64,
        reset_backoff: bool,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.ensure_room_invite_exact_delivery(target, plan, delivery_id)?;
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::room_invite_delivery(
                now_ms,
                delivery_id,
                plan.intent.invite.room_id,
                plan.intent.invite.invite_operation_id,
                reset_backoff,
            ),
        )
        .await
    }

    pub(crate) async fn flush_room_join_request_delivery_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
        now_ms: u64,
        reset_backoff: bool,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.ensure_room_join_request_exact_delivery(target, accepted_invite, delivery_id)?;
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::room_join_request_delivery(
                now_ms,
                accepted_invite,
                delivery_id,
                reset_backoff,
            ),
        )
        .await
    }

    pub(crate) async fn flush_room_join_grant_delivery_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
        now_ms: u64,
        reset_backoff: bool,
    ) -> Result<DeliveryRetryReport, DeliveryRetryError> {
        self.ensure_room_join_grant_exact_delivery(target, intent, delivery_id)?;
        self.flush_route_configured(
            endpoint,
            target,
            None,
            DeliveryRetryBatch::room_join_grant_delivery(
                now_ms,
                intent,
                delivery_id,
                reset_backoff,
            ),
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
            exact_owner,
        } = batch;
        let DeliveryRetryTarget {
            destination,
            mailbox,
            local_device,
            local_account,
            peer_account,
        } = target;
        let exact_lane = exact_owner.as_ref().map(ExactDeliveryOwner::lane);
        let due = match delivery_id {
            Some(delivery_id) => vec![
                self.require_pending_exact_delivery_for_route(
                    exact_owner
                        .as_ref()
                        .ok_or(DeliveryRetryError::ExactDeliveryOwnerMissing)?,
                    local_account,
                    peer_account,
                    delivery_id,
                )?,
            ],
            // Typed room-control lifecycles have their own authority-aware
            // supervisor. This generic path must never double-send them.
            None => self.app.store().outbox().pending_generic_due_for_route(
                if reset_backoff { u64::MAX } else { now_ms },
                local_account,
                peer_account,
                limit,
            )?,
        };
        let mut report = DeliveryRetryReport::default();
        'delivery: for queued_delivery in due {
            let delivery_id = queued_delivery.envelope.delivery_id;
            let lock = self
                .app
                .delivery_lock(delivery_id)
                .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
            let guard = lock.lock().await;
            let Some(mut delivery) = self.app.store().outbox().get(delivery_id)? else {
                report.exact_outcome =
                    exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                continue;
            };
            if delivery.state != OutboxState::Pending {
                report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                continue;
            }
            delivery = match exact_owner.as_ref() {
                Some(owner) => self.require_pending_exact_delivery_for_route(
                    owner,
                    local_account,
                    peer_account,
                    delivery_id,
                )?,
                None => self
                    .app
                    .store()
                    .outbox()
                    .require_pending_generic_delivery_for_route(
                        local_account,
                        peer_account,
                        delivery_id,
                    )?,
            };
            match self.validate_final_friend_packet_content(&delivery.envelope) {
                Ok(()) => {}
                Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                    Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                    continue;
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
                continue;
            }
            if self.expire_session_control_if_due(&delivery, now_ms)? {
                report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                continue;
            }
            let mut snapshot = DeliverySnapshot::new(&delivery);
            drop(guard);

            let mut direct_destination = destination.clone();
            if let Some(refresh) = refresh.filter(|_| delivery.envelope.kind == PacketKind::GENERIC)
            {
                let current_manifest_id = current_peer_manifest_id(self.app, peer_account)?;
                if delivery.envelope.recipient_manifest_id != current_manifest_id {
                    if !self
                        .retire_mailbox_copy(endpoint, mailbox, &delivery, snapshot, now_ms)
                        .await?
                    {
                        let guard = lock.lock().await;
                        let refresh_exit = if let Some(current) = self.current_if_exact(snapshot)? {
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
                        continue;
                    }
                    let mut entropy = OsEntropy;
                    if self
                        .refresh_delivery_if_current(
                            snapshot,
                            Arc::clone(&refresh.local_device),
                            &mut entropy,
                        )
                        .await?
                        .is_none()
                    {
                        report.exact_outcome =
                            exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                        continue;
                    }
                    let guard = lock.lock().await;
                    let Some(current) = self.app.store().outbox().get(delivery_id)? else {
                        report.exact_outcome =
                            exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                        continue;
                    };
                    delivery = current;
                    if delivery.state != OutboxState::Pending {
                        report.exact_outcome =
                            exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                        continue;
                    }
                    if self.expire_session_control_if_due(&delivery, now_ms)? {
                        report.exact_outcome =
                            exact_lane.map(|_| ExactDeliveryRetryOutcome::Resolved);
                        continue;
                    }
                    snapshot = DeliverySnapshot::new(&delivery);
                    direct_destination = refresh.current_peer_destination(
                        local_account,
                        peer_account,
                        now_ms,
                        Some(destination),
                    )?;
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
                continue;
            }
            if exact_owner
                .as_ref()
                .is_some_and(ExactDeliveryOwner::is_typed)
            {
                let current = self.current_exact_network_delivery(
                    exact_owner
                        .as_ref()
                        .ok_or(DeliveryRetryError::ExactDeliveryOwnerMissing)?,
                    local_device,
                    local_account,
                    peer_account,
                    delivery_id,
                )?;
                let Some(current) = current.filter(|current| snapshot.matches(current)) else {
                    let guard = lock.lock().await;
                    if let Some(current) = self.current_if_exact(snapshot)? {
                        self.record_deferred(&current, now_ms)?;
                        report.deferred = report.deferred.saturating_add(1);
                    }
                    drop(guard);
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                    continue;
                };
                delivery = current;
                envelope = delivery.envelope.clone();
            }
            match self.validate_final_friend_packet_content(&envelope) {
                Ok(()) => {}
                Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                    Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                    continue;
                }
                Err(error) => return Err(error),
            }
            let direct_candidates = if let Some(refresh) = refresh {
                refresh.current_peer_candidate_quantum(
                    local_account,
                    peer_account,
                    now_ms,
                    &direct_destination,
                )?
            } else {
                vec![direct_destination.clone()]
            };

            let mut delivered = false;
            let mut _receipt_applied = false;
            let mut diagnostic_outcome = LocalDiagnosticOutcome::TransportError;
            let mut exact_failure = None;
            let mut attempted = false;
            for candidate in direct_candidates {
                let direct_attempt = tokio::time::timeout(
                    DIRECT_FAILOVER_CANDIDATE_TIMEOUT,
                    self.run_packet_network_attempt(
                        &envelope,
                        self.send_direct(endpoint, candidate, local_device, &envelope),
                    ),
                )
                .await;
                let direct_attempt = match direct_attempt {
                    Ok(attempt) => attempt,
                    Err(_) => Ok(Err(DirectSendFailure::Deadline)),
                };
                let Some(direct_attempt) = Self::finish_network_attempt(direct_attempt)? else {
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed);
                    continue 'delivery;
                };
                if !attempted {
                    report.attempted = report.attempted.saturating_add(1);
                    attempted = true;
                }
                let (candidate_receipt, transport_failure) = match direct_attempt {
                    Ok(candidate_receipt) => (candidate_receipt, None),
                    Err(error) => (None, exact_lane.map(|lane| error.diagnostic(lane))),
                };
                let guard = lock.lock().await;
                let Some(current) = self.current_if_exact(snapshot)? else {
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                    continue 'delivery;
                };
                delivery = current;
                let receipt_failure;
                (
                    delivered,
                    _receipt_applied,
                    diagnostic_outcome,
                    receipt_failure,
                ) = self.apply_direct_receipt(candidate_receipt.as_ref(), now_ms);
                replace_exact_attempt_failure(
                    &mut exact_failure,
                    exact_lane,
                    transport_failure,
                    receipt_failure,
                );
                if delivered {
                    report.delivered = report.delivered.saturating_add(1);
                    report.exact_outcome = exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted);
                    self.record_direct_diagnostic(
                        local_account,
                        &envelope,
                        now_ms,
                        diagnostic_outcome,
                    );
                    drop(guard);
                    continue 'delivery;
                }
                drop(guard);
            }
            if !attempted {
                replace_exact_attempt_failure(&mut exact_failure, exact_lane, None, Some(50));
            }
            #[cfg(test)]
            if let Some(hook) = &self.after_direct_hook {
                hook(delivery_id);
            }

            if !delivered
                && let Some(refresh) = refresh.filter(|_| envelope.kind == PacketKind::GENERIC)
            {
                let before = current_peer_manifest_id(self.app, peer_account)?;
                if before == envelope.recipient_manifest_id {
                    let mut entropy = OsEntropy;
                    let refresh_attempt = self
                        .run_packet_network_attempt(
                            &envelope,
                            refresh.app.manifest_refresh().refresh_accepted_contact(
                                endpoint,
                                direct_destination.clone(),
                                local_account,
                                refresh.local_device.as_ref(),
                                peer_account,
                                refresh.responder_device_id,
                                refresh.responder_device_generation,
                                &mut entropy,
                            ),
                        )
                        .await;
                    let Some(refreshed) = Self::finish_network_attempt(refresh_attempt)? else {
                        report.exact_outcome = exact_manifest_refresh_outcome(
                            exact_lane,
                            ManifestRefreshExit::RelationshipClosed,
                        );
                        continue;
                    };
                    let guard = lock.lock().await;
                    let Some(current) = self.current_if_exact(snapshot)? else {
                        report.exact_outcome = exact_manifest_refresh_outcome(
                            exact_lane,
                            ManifestRefreshExit::DeliveryChanged,
                        );
                        continue;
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
                            let Some(refreshed_delivery) = self
                                .refresh_delivery_if_current(
                                    snapshot,
                                    Arc::clone(&refresh.local_device),
                                    &mut entropy,
                                )
                                .await?
                            else {
                                report.exact_outcome = exact_manifest_refresh_outcome(
                                    exact_lane,
                                    ManifestRefreshExit::DeliveryChanged,
                                );
                                continue;
                            };
                            delivery = refreshed_delivery;
                            if delivery.state != OutboxState::Pending {
                                report.exact_outcome = exact_manifest_refresh_outcome(
                                    exact_lane,
                                    ManifestRefreshExit::Resolved,
                                );
                                continue;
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
                                    continue;
                                }
                                Err(error) => return Err(error),
                            }
                            direct_destination = refresh.current_peer_destination(
                                local_account,
                                peer_account,
                                now_ms,
                                Some(destination),
                            )?;
                            let direct_attempt = self
                                .run_packet_network_attempt(
                                    &envelope,
                                    self.send_direct(
                                        endpoint,
                                        direct_destination,
                                        local_device,
                                        &envelope,
                                    ),
                                )
                                .await;
                            let Some(refreshed_attempt) =
                                Self::finish_network_attempt(direct_attempt)?
                            else {
                                report.exact_outcome = exact_lane
                                    .map(|_| ExactDeliveryRetryOutcome::RelationshipClosed);
                                continue;
                            };
                            let (refreshed_receipt, refreshed_transport_failure) =
                                match refreshed_attempt {
                                    Ok(receipt) => (receipt, None),
                                    Err(error) => {
                                        (None, exact_lane.map(|lane| error.diagnostic(lane)))
                                    }
                                };
                            let receipt = refreshed_receipt;
                            report.attempted = report.attempted.saturating_add(1);
                            let guard = lock.lock().await;
                            let Some(current) = self.current_if_exact(snapshot)? else {
                                report.exact_outcome =
                                    exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                                continue;
                            };
                            delivery = current;
                            let receipt_failure;
                            (
                                delivered,
                                _receipt_applied,
                                diagnostic_outcome,
                                receipt_failure,
                            ) = self.apply_direct_receipt(receipt.as_ref(), now_ms);
                            replace_exact_attempt_failure(
                                &mut exact_failure,
                                exact_lane,
                                refreshed_transport_failure,
                                receipt_failure,
                            );
                            if delivered {
                                report.delivered = report.delivered.saturating_add(1);
                                report.exact_outcome =
                                    exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted);
                                self.record_direct_diagnostic(
                                    local_account,
                                    &envelope,
                                    now_ms,
                                    diagnostic_outcome,
                                );
                                drop(guard);
                                continue;
                            }
                            drop(guard);
                        } else {
                            report.mailbox_failed = report.mailbox_failed.saturating_add(1);
                        }
                    }
                }
            }
            debug_assert!(!delivered);
            if exact_owner
                .as_ref()
                .is_some_and(ExactDeliveryOwner::is_typed)
            {
                let current = self.current_exact_network_delivery(
                    exact_owner
                        .as_ref()
                        .ok_or(DeliveryRetryError::ExactDeliveryOwnerMissing)?,
                    local_device,
                    local_account,
                    peer_account,
                    delivery_id,
                )?;
                let Some(current) = current.filter(|current| snapshot.matches(current)) else {
                    let guard = lock.lock().await;
                    if let Some(current) = self.current_if_exact(snapshot)? {
                        self.record_deferred(&current, now_ms)?;
                        report.deferred = report.deferred.saturating_add(1);
                        self.record_direct_diagnostic(
                            local_account,
                            &envelope,
                            now_ms,
                            diagnostic_outcome,
                        );
                    }
                    drop(guard);
                    report.exact_outcome =
                        exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                    continue;
                };
                delivery = current;
                envelope = delivery.envelope.clone();
            }
            match self.validate_final_friend_packet_content(&envelope) {
                Ok(()) => {}
                Err(DeliveryRetryError::UnsupportedFriendPacketContent) => {
                    Self::classify_unsupported_friend_packet_content(&mut report, exact_lane);
                    continue;
                }
                Err(error) => return Err(error),
            }
            let mailbox_result = match run_bounded_mailbox_work(
                self.maintain_after_failed_direct(endpoint, mailbox, &delivery, now_ms),
            )
            .await
            {
                Ok(result) => result,
                Err(()) => Ok(MailboxMaintenance::Failed),
            };
            let mailbox_result = match mailbox_result {
                Err(DeliveryRetryError::RelationshipClosed(_)) => {
                    report.exact_outcome = exact_failure.map_or_else(
                        || exact_lane.map(|_| ExactDeliveryRetryOutcome::RelationshipClosed),
                        |failure| Some(ExactDeliveryRetryOutcome::Failed(failure)),
                    );
                    continue;
                }
                result => result,
            };
            let guard = lock.lock().await;
            let Some(current) = self.current_if_exact(snapshot)? else {
                report.exact_outcome =
                    exact_lane.map(|_| ExactDeliveryRetryOutcome::DeliveryChanged);
                continue;
            };
            match mailbox_result {
                Ok(MailboxMaintenance::NotDue) => {}
                Ok(MailboxMaintenance::Acknowledged(copy)) => {
                    self.app
                        .deliveries()
                        .record_mailbox_acknowledgement(delivery_id, copy)?;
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
            self.record_direct_diagnostic(local_account, &envelope, now_ms, diagnostic_outcome);
            report.exact_outcome = exact_failure.map_or_else(
                || exact_lane.map(|_| ExactDeliveryRetryOutcome::Attempted),
                |failure| Some(ExactDeliveryRetryOutcome::Failed(failure)),
            );
            drop(guard);
        }
        debug_assert!(exact_lane.is_none() || report.exact_outcome.is_some());
        Ok(report)
    }

    fn require_pending_exact_delivery_for_route(
        &self,
        owner: &ExactDeliveryOwner,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<hub_store::OutboxDelivery, DeliveryRetryError> {
        match owner {
            ExactDeliveryOwner::Generic => Ok(self
                .app
                .store()
                .outbox()
                .require_pending_generic_delivery_for_route(
                    local_account,
                    peer_account,
                    delivery_id,
                )?),
            ExactDeliveryOwner::RoomInvite { .. } => Ok(self
                .app
                .store()
                .outbox()
                .require_pending_room_invite_delivery_for_route(
                    local_account,
                    peer_account,
                    delivery_id,
                )?
                .delivery),
            ExactDeliveryOwner::RoomJoinRequest(accepted_invite) => {
                let pending = self
                    .app
                    .store()
                    .outbox()
                    .require_pending_room_join_request_delivery_for_route(
                        local_account,
                        peer_account,
                        delivery_id,
                    )?;
                self.ensure_room_join_request_lifecycle(
                    accepted_invite,
                    &pending,
                    local_account,
                    peer_account,
                    delivery_id,
                )?;
                Ok(pending.delivery)
            }
            ExactDeliveryOwner::RoomJoinGrant(intent) => {
                let pending = self
                    .app
                    .store()
                    .outbox()
                    .require_pending_room_join_grant_delivery_for_route(
                        local_account,
                        peer_account,
                        delivery_id,
                    )?;
                self.ensure_room_join_grant_lifecycle(
                    intent,
                    &pending,
                    local_account,
                    peer_account,
                    delivery_id,
                )?;
                Ok(pending.delivery)
            }
        }
    }

    fn current_exact_network_delivery(
        &self,
        owner: &ExactDeliveryOwner,
        local_device: &DeviceKeyBundle,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        match owner {
            ExactDeliveryOwner::RoomInvite { .. } => self.current_room_invite_network_delivery(
                local_device,
                local_account,
                peer_account,
                delivery_id,
            ),
            ExactDeliveryOwner::RoomJoinRequest(accepted_invite) => self
                .current_room_join_request_network_delivery(
                    local_device,
                    local_account,
                    peer_account,
                    accepted_invite,
                    delivery_id,
                ),
            ExactDeliveryOwner::RoomJoinGrant(intent) => self
                .current_room_join_grant_network_delivery(
                    local_device,
                    local_account,
                    peer_account,
                    intent,
                    delivery_id,
                ),
            ExactDeliveryOwner::Generic => {
                Err(DeliveryRetryError::GenericDeliveryInTypedReconciliation)
            }
        }
    }

    fn ensure_room_join_request_lifecycle(
        &self,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        pending: &hub_store::PendingRoomJoinRequestDelivery,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let current_invite = self
            .app
            .store()
            .room_invite_deliveries()
            .get(
                accepted_invite.local_account_id,
                accepted_invite.invite.room_id,
                accepted_invite.invite.invite_operation_id,
            )?
            .ok_or(DeliveryRetryError::RoomJoinRequestIdentityMismatch)?;
        if &current_invite != accepted_invite
            || accepted_invite.local_account_id != local_account
            || accepted_invite.invite.target_account_id != local_account
            || accepted_invite.invite.inviter_account_id != peer_account
        {
            return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
        }
        let hub_store::RoomInviteDeliveryStatus::Accepted {
            request_nonce,
            delivery_id: accepted_delivery_id,
            delivery_revision,
            packet_id,
            recipient_manifest_id,
            accepted_at_ms,
        } = accepted_invite.status
        else {
            return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
        };
        let dispatch = &pending.dispatch;
        let Some(binding) = dispatch.revisions.last() else {
            return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
        };
        let envelope = &pending.delivery.envelope;
        if accepted_delivery_id != delivery_id
            || dispatch.local_account_id != local_account
            || dispatch.room_id != accepted_invite.invite.room_id
            || dispatch.invite_operation_id != accepted_invite.invite.invite_operation_id
            || dispatch.request_nonce != request_nonce
            || dispatch.delivery_id != delivery_id
            || dispatch.accepted_at_ms != accepted_at_ms
            || dispatch.status != hub_store::OutgoingRoomJoinRequestDispatchStatus::Pending
            || binding.revision != delivery_revision
            || binding.packet_id != packet_id
            || binding.recipient_manifest_id != recipient_manifest_id
            || envelope.delivery_id != delivery_id
            || envelope.delivery_revision != delivery_revision
            || envelope.packet_id != packet_id
            || envelope.from_account != local_account
            || envelope.to_account != peer_account
            || envelope.recipient_manifest_id != recipient_manifest_id
            || envelope.kind != PacketKind::GENERIC
        {
            return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
        }
        Ok(())
    }

    fn ensure_room_join_grant_lifecycle(
        &self,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        pending: &hub_store::PendingRoomJoinGrantDelivery,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let current_intent = self
            .app
            .store()
            .room_join_grants()
            .outgoing_intent(
                intent.local_account_id,
                intent.grant.bootstrap_membership.room_id,
                intent
                    .grant
                    .bootstrap_membership
                    .membership_witness
                    .operation_id,
            )
            .map_err(|_| DeliveryRetryError::RoomJoinGrantIdentityMismatch)?
            .ok_or(DeliveryRetryError::RoomJoinGrantIdentityMismatch)?;
        let dispatch = &pending.dispatch;
        let envelope = &pending.delivery.envelope;
        let Some(binding) = dispatch.revisions.last() else {
            return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
        };
        if current_intent != *intent
            || intent.local_account_id != local_account
            || intent.grant.bootstrap_membership.provider_account_id != local_account
            || intent.grant.bootstrap_membership.member_account_id != peer_account
            || dispatch.local_account_id != local_account
            || dispatch.room_id != intent.grant.bootstrap_membership.room_id
            || dispatch.member_account_id != peer_account
            || dispatch.grant_operation_id
                != intent
                    .grant
                    .bootstrap_membership
                    .membership_witness
                    .operation_id
            || dispatch.delivery_id != delivery_id
            || dispatch.approved_at_ms != intent.approved_at_ms
            || dispatch.status != hub_store::OutgoingRoomJoinGrantDispatchStatus::Pending
            || binding.revision != envelope.delivery_revision
            || binding.packet_id != envelope.packet_id
            || binding.recipient_manifest_id != envelope.recipient_manifest_id
            || envelope.delivery_id != delivery_id
            || envelope.from_account != local_account
            || envelope.to_account != peer_account
            || envelope.created_at_ms != dispatch.dispatched_at_ms
            || envelope.expires_at_ms.is_some()
            || envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != hub_core::room_join::ROOM_JOIN_GRANTED_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
        {
            return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
        }
        Ok(())
    }

    fn ensure_room_join_request_exact_delivery(
        &self,
        target: DeliveryRetryTarget<'_>,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_request_lifecycle(
            accepted_invite,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        if envelope.from_device != target.local_device.device_id()
            || envelope.from_device_generation != target.local_device.generation()
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let sender = self.app.current_manifest_authority(target.local_account)?;
        ensure_room_join_request_sender_authorized(
            sender.manifest(),
            target.local_device,
            envelope,
            RoomJoinRequestSenderManifestPolicy::CurrentForSend,
        )
    }

    fn ensure_room_join_request_retirement_delivery(
        &self,
        target: DeliveryRetryTarget<'_>,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_request_lifecycle(
            accepted_invite,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        if envelope.from_device != target.local_device.device_id()
            || envelope.from_device_generation != target.local_device.generation()
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let sender = self.app.current_manifest_authority(target.local_account)?;
        ensure_room_join_request_sender_authorized(
            sender.manifest(),
            target.local_device,
            envelope,
            RoomJoinRequestSenderManifestPolicy::HistoricalForMailboxRetirement,
        )
    }

    fn ensure_room_join_grant_exact_delivery(
        &self,
        target: DeliveryRetryTarget<'_>,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        self.ensure_room_join_grant_current_authority(intent)?;
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_grant_lifecycle(
            intent,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        if envelope.from_device != target.local_device.device_id()
            || envelope.from_device_generation != target.local_device.generation()
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let sender = self.app.current_manifest_authority(target.local_account)?;
        ensure_room_join_grant_sender_authorized(
            sender.manifest(),
            target.local_device,
            envelope,
            RoomJoinGrantSenderManifestPolicy::CurrentForSend,
        )
    }

    fn ensure_room_join_grant_retirement_delivery(
        &self,
        target: DeliveryRetryTarget<'_>,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_grant_lifecycle(
            intent,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        if envelope.from_device != target.local_device.device_id()
            || envelope.from_device_generation != target.local_device.generation()
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let sender = self.app.current_manifest_authority(target.local_account)?;
        ensure_room_join_grant_sender_authorized(
            sender.manifest(),
            target.local_device,
            envelope,
            RoomJoinGrantSenderManifestPolicy::HistoricalForMailboxRetirement,
        )
    }

    fn current_room_join_request_network_delivery(
        &self,
        local_device: &DeviceKeyBundle,
        local_account: AccountId,
        peer_account: AccountId,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                local_account,
                peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_request_lifecycle(
            accepted_invite,
            &pending,
            local_account,
            peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        let sender = self.app.current_manifest_authority(local_account)?;
        if envelope.sender_manifest_id != sender.manifest().manifest_id {
            return Ok(None);
        }
        let Some(entry) = sender
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
        else {
            return Ok(None);
        };
        if envelope.from_device != local_device.device_id()
            || envelope.from_device_generation != local_device.generation()
            || entry.signing_public_key != local_device.signing_key().public_key()
            || entry.encryption_public_key != local_device.encryption_key().public_key()
        {
            return Ok(None);
        }
        if verify_packet_signature(entry.signing_public_key, envelope).is_err() {
            return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
        }
        let Some(recipient) = self.app.store().hub_cards().current(peer_account)? else {
            return Ok(None);
        };
        if envelope.recipient_manifest_id != recipient.manifest_id() {
            return Ok(None);
        }
        Ok(Some(pending.delivery))
    }

    fn current_room_join_grant_network_delivery(
        &self,
        local_device: &DeviceKeyBundle,
        local_account: AccountId,
        peer_account: AccountId,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        self.ensure_room_join_grant_current_authority(intent)?;
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                local_account,
                peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_grant_lifecycle(
            intent,
            &pending,
            local_account,
            peer_account,
            delivery_id,
        )?;
        let envelope = &pending.delivery.envelope;
        let sender = self.app.current_manifest_authority(local_account)?;
        if envelope.sender_manifest_id != sender.manifest().manifest_id {
            return Ok(None);
        }
        let Some(entry) = sender
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
        else {
            return Ok(None);
        };
        if envelope.from_device != local_device.device_id()
            || envelope.from_device_generation != local_device.generation()
            || entry.signing_public_key != local_device.signing_key().public_key()
            || entry.encryption_public_key != local_device.encryption_key().public_key()
        {
            return Ok(None);
        }
        if verify_packet_signature(entry.signing_public_key, envelope).is_err() {
            return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
        }
        let Some(recipient) = self.app.store().hub_cards().current(peer_account)? else {
            return Ok(None);
        };
        if envelope.recipient_manifest_id != recipient.manifest_id() {
            return Ok(None);
        }
        Ok(Some(pending.delivery))
    }

    fn ensure_room_join_grant_current_authority(
        &self,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
    ) -> Result<(), DeliveryRetryError> {
        let authority = self
            .app
            .current_room_authority(intent.grant.bootstrap_membership.room_id)
            .map_err(|_| DeliveryRetryError::RoomJoinGrantIdentityMismatch)?;
        if !matches!(
            crate::rooms::plan_current_join_grant_intent(intent, &authority),
            crate::rooms::OutgoingRoomJoinGrantPlanStatus::Ready { .. }
        ) {
            return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
        }
        Ok(())
    }

    fn ensure_room_invite_exact_delivery(
        &self,
        target: DeliveryRetryTarget<'_>,
        plan: &crate::rooms::OutgoingRoomInvitePlan,
        delivery_id: DeliveryId,
    ) -> Result<(), DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_invite_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        let delivery = pending.delivery;
        if delivery.envelope.from_account != target.local_account
            || delivery.envelope.to_account != target.peer_account
            || delivery.envelope.from_device != target.local_device.device_id()
            || delivery.envelope.from_device_generation != target.local_device.generation()
            || plan.intent.local_account_id != target.local_account
            || plan.intent.invite.target_account_id != target.peer_account
        {
            return Err(DeliveryRetryError::DeliveryRouteMismatch);
        }
        let dispatch = pending.dispatch;
        if dispatch.local_account_id != plan.intent.local_account_id
            || dispatch.room_id != plan.intent.invite.room_id
            || dispatch.invite_operation_id != plan.intent.invite.invite_operation_id
            || dispatch.delivery_id != delivery_id
        {
            return Err(DeliveryRetryError::RoomInvitePlanMismatch);
        }
        Ok(())
    }

    fn current_room_invite_network_delivery(
        &self,
        local_device: &DeviceKeyBundle,
        local_account: AccountId,
        peer_account: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Option<hub_store::OutboxDelivery>, DeliveryRetryError> {
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_invite_delivery_for_route(
                local_account,
                peer_account,
                delivery_id,
            )?;
        let envelope = &pending.delivery.envelope;
        let sender = self.app.current_manifest_authority(local_account)?;
        if envelope.sender_manifest_id != sender.manifest().manifest_id {
            return Ok(None);
        }
        let Some(entry) = sender
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
        else {
            return Ok(None);
        };
        if envelope.from_device != local_device.device_id()
            || envelope.from_device_generation != local_device.generation()
            || entry.signing_public_key != local_device.signing_key().public_key()
            || entry.encryption_public_key != local_device.encryption_key().public_key()
        {
            return Ok(None);
        }
        if verify_packet_signature(entry.signing_public_key, envelope).is_err() {
            return Err(DeliveryRetryError::RoomInvitePlanMismatch);
        }
        let Some(recipient) = self.app.store().hub_cards().current(peer_account)? else {
            return Ok(None);
        };
        if envelope.recipient_manifest_id != recipient.manifest_id() {
            return Ok(None);
        }
        Ok(Some(pending.delivery))
    }

    pub(crate) async fn retire_room_invite_mailbox_copy_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        plan: &crate::rooms::OutgoingRoomInvitePlan,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        self.ensure_room_invite_exact_delivery(target, plan, delivery_id)?;
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_invite_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        let delivery = pending.delivery;
        let Some(copy) = delivery.mailbox_copy else {
            return Ok(true);
        };
        if copy.requested_copy_expires_at_ms > now_ms {
            let Some(mailbox) = target.mailbox else {
                return Ok(false);
            };
            if !self
                .delete_mailbox_copy(
                    endpoint,
                    &mailbox.delete_target(),
                    &delivery.envelope,
                    copy,
                    now_ms,
                )
                .await
            {
                return Ok(false);
            }
        }
        let snapshot = DeliverySnapshot::new(&delivery);
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        let current = self
            .app
            .store()
            .outbox()
            .require_pending_room_invite_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?
            .delivery;
        if !snapshot.matches(&current) || current.mailbox_copy != Some(copy) {
            return Ok(false);
        }
        self.app.store().outbox().clear_mailbox_copy_if_matches(
            delivery_id,
            delivery.envelope.packet_id,
            copy,
        )?;
        let cleared = self
            .app
            .store()
            .outbox()
            .require_pending_room_invite_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )
            .is_ok_and(|pending| {
                snapshot.matches(&pending.delivery) && pending.delivery.mailbox_copy.is_none()
            });
        drop(guard);
        if cleared {
            self.app.publish_room_invalidation(
                target.local_account,
                crate::RoomInvalidation::LifecycleDelivery {
                    room_id: plan.intent.invite.room_id,
                },
            );
        }
        Ok(cleared)
    }

    pub(crate) async fn retire_room_join_request_mailbox_copy_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        accepted_invite: &hub_store::RoomInviteDeliveryRecord,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        self.ensure_room_join_request_retirement_delivery(target, accepted_invite, delivery_id)?;
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_request_lifecycle(
            accepted_invite,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let delivery = pending.delivery;
        let Some(copy) = delivery.mailbox_copy else {
            return Ok(true);
        };
        if copy.requested_copy_expires_at_ms > now_ms {
            let Some(mailbox) = target.mailbox else {
                return Ok(false);
            };
            if !self
                .delete_mailbox_copy(
                    endpoint,
                    &mailbox.delete_target(),
                    &delivery.envelope,
                    copy,
                    now_ms,
                )
                .await
            {
                return Ok(false);
            }
        }
        let snapshot = DeliverySnapshot::new(&delivery);
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        self.ensure_room_join_request_retirement_delivery(target, accepted_invite, delivery_id)?;
        let current = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_request_lifecycle(
            accepted_invite,
            &current,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        if !snapshot.matches(&current.delivery) || current.delivery.mailbox_copy != Some(copy) {
            return Ok(false);
        }
        self.app.store().outbox().clear_mailbox_copy_if_matches(
            delivery_id,
            delivery.envelope.packet_id,
            copy,
        )?;
        self.ensure_room_join_request_retirement_delivery(target, accepted_invite, delivery_id)?;
        let cleared = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_request_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )
            .is_ok_and(|pending| {
                self.ensure_room_join_request_lifecycle(
                    accepted_invite,
                    &pending,
                    target.local_account,
                    target.peer_account,
                    delivery_id,
                )
                .is_ok()
                    && snapshot.matches(&pending.delivery)
                    && pending.delivery.mailbox_copy.is_none()
            });
        drop(guard);
        if cleared {
            self.app.publish_room_invalidation(
                target.local_account,
                crate::RoomInvalidation::LifecycleDelivery {
                    room_id: accepted_invite.invite.room_id,
                },
            );
        }
        Ok(cleared)
    }

    pub(crate) async fn retire_room_join_grant_mailbox_copy_configured(
        &self,
        endpoint: &IrohEndpoint,
        target: DeliveryRetryTarget<'_>,
        intent: &hub_store::OutgoingRoomJoinGrantIntent,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<bool, DeliveryRetryError> {
        self.ensure_room_join_grant_retirement_delivery(target, intent, delivery_id)?;
        let pending = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_grant_lifecycle(
            intent,
            &pending,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        let delivery = pending.delivery;
        let Some(copy) = delivery.mailbox_copy else {
            return Ok(true);
        };
        if copy.requested_copy_expires_at_ms > now_ms {
            let Some(mailbox) = target.mailbox else {
                return Ok(false);
            };
            if !self
                .delete_mailbox_copy(
                    endpoint,
                    &mailbox.delete_target(),
                    &delivery.envelope,
                    copy,
                    now_ms,
                )
                .await
            {
                return Ok(false);
            }
        }
        let snapshot = DeliverySnapshot::new(&delivery);
        let lock = self
            .app
            .delivery_lock(delivery_id)
            .ok_or(DeliveryRetryError::CoordinationUnavailable)?;
        let guard = lock.lock().await;
        self.ensure_room_join_grant_retirement_delivery(target, intent, delivery_id)?;
        let current = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )?;
        self.ensure_room_join_grant_lifecycle(
            intent,
            &current,
            target.local_account,
            target.peer_account,
            delivery_id,
        )?;
        if !snapshot.matches(&current.delivery) || current.delivery.mailbox_copy != Some(copy) {
            return Ok(false);
        }
        self.app.store().outbox().clear_mailbox_copy_if_matches(
            delivery_id,
            delivery.envelope.packet_id,
            copy,
        )?;
        self.ensure_room_join_grant_retirement_delivery(target, intent, delivery_id)?;
        let cleared = self
            .app
            .store()
            .outbox()
            .require_pending_room_join_grant_delivery_for_route(
                target.local_account,
                target.peer_account,
                delivery_id,
            )
            .is_ok_and(|pending| {
                self.ensure_room_join_grant_lifecycle(
                    intent,
                    &pending,
                    target.local_account,
                    target.peer_account,
                    delivery_id,
                )
                .is_ok()
                    && snapshot.matches(&pending.delivery)
                    && pending.delivery.mailbox_copy.is_none()
            });
        drop(guard);
        if cleared {
            self.app.publish_room_invalidation(
                target.local_account,
                crate::RoomInvalidation::LifecycleDelivery {
                    room_id: intent.grant.bootstrap_membership.room_id,
                },
            );
        }
        Ok(cleared)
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
            return hook().await;
        }
        let authority = self
            .app
            .prepare_packet_authority(envelope, local_device)
            .map_err(|_| DirectSendFailure::Authority)?;
        match envelope.kind {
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
        }
    }

    fn validate_final_friend_packet_content(
        &self,
        envelope: &hub_core::packet::PacketEnvelope,
    ) -> Result<(), DeliveryRetryError> {
        if envelope.kind == PacketKind::GENERIC {
            crate::supported_friend_content::SupportedFriendPacketContent::validate(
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
        Arc::new(move || {
            let receipt = receipt.clone();
            Box::pin(async move { Ok(Some(receipt)) })
        })
    }

    fn apply_direct_receipt(
        &self,
        receipt: Option<&hub_net::FriendReceipt>,
        now_ms: u64,
    ) -> (bool, bool, LocalDiagnosticOutcome, Option<u16>) {
        match receipt {
            Some(receipt) => match self
                .app
                .deliveries()
                .apply_receipt_exchange_with_outcome(receipt, now_ms)
            {
                Ok(outcome) => (
                    true,
                    matches!(outcome, OutboxReceiptApplyOutcome::Applied { .. }),
                    LocalDiagnosticOutcome::Accepted,
                    None,
                ),
                Err(ApplyReceiptError::Carrier(_)) => {
                    (false, false, LocalDiagnosticOutcome::Malformed, Some(60))
                }
                Err(
                    ApplyReceiptError::Authority(_)
                    | ApplyReceiptError::ArtifactGovernance(_)
                    | ApplyReceiptError::ManifestProof(_)
                    | ApplyReceiptError::Verification(_),
                ) => (
                    false,
                    false,
                    LocalDiagnosticOutcome::InvalidSignature,
                    Some(61),
                ),
                Err(ApplyReceiptError::Store(OutboxStoreError::ReceiptMismatch)) => {
                    (false, false, LocalDiagnosticOutcome::Rejected, Some(62))
                }
                Err(ApplyReceiptError::Store(_)) => (
                    false,
                    false,
                    LocalDiagnosticOutcome::RetryScheduled,
                    Some(63),
                ),
            },
            None => (
                false,
                false,
                LocalDiagnosticOutcome::TransportError,
                Some(50),
            ),
        }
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

    async fn maintain_after_failed_direct(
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

    async fn maintain_mailbox_copy(
        &self,
        endpoint: &IrohEndpoint,
        target: &DeliveryMailboxTarget,
        delivery: &hub_store::OutboxDelivery,
        now_ms: u64,
    ) -> Result<MailboxMaintenance, DeliveryRetryError> {
        target.validate_current(self.app)?;
        let envelope = &delivery.envelope;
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
        };
        #[cfg(test)]
        if let Some(hook) = &self.mailbox_submit_hook {
            return hook().await;
        }
        self.mailbox
            .submit(
                endpoint,
                target.destination.clone(),
                MailboxRequestId::from_bytes(request_id),
                &request,
                &MailboxItemFrame::Packet(envelope.clone()),
                &authority.page_plan,
            )
            .await
            .is_ok_and(|response| response.outcome == MailboxOutcome::ACCEPTED)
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

fn direct_diagnostic_protocol(kind: PacketKind) -> Option<LocalDiagnosticProtocol> {
    match kind {
        PacketKind::FRIEND_REQUEST | PacketKind::FRIEND_DECISION => {
            Some(LocalDiagnosticProtocol::FriendRequest)
        }
        PacketKind::GENERIC => Some(LocalDiagnosticProtocol::FriendPacket),
        _ => None,
    }
}

fn contact_is_accepted(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<bool, DeliveryRetryError> {
    Ok(app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)?
        .is_some_and(|checkpoint| {
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .binary_search_by_key(&peer_account, |contact| contact.peer_account)
                .ok()
                .is_some_and(|index| {
                    checkpoint.snapshot.id_body.contacts.as_slice()[index].state
                        == hub_core::wire::ContactState::ACCEPTED
                })
        }))
}

fn ensure_room_join_request_sender_authorized(
    current_manifest: &hub_core::manifest::DeviceManifest,
    local_device: &DeviceKeyBundle,
    envelope: &hub_core::packet::PacketEnvelope,
    manifest_policy: RoomJoinRequestSenderManifestPolicy,
) -> Result<(), DeliveryRetryError> {
    if manifest_policy == RoomJoinRequestSenderManifestPolicy::CurrentForSend
        && envelope.sender_manifest_id != current_manifest.manifest_id
    {
        return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
    }
    let entry = current_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(DeliveryRetryError::RoomJoinRequestIdentityMismatch)?;
    if entry.signing_public_key != local_device.signing_key().public_key()
        || entry.encryption_public_key != local_device.encryption_key().public_key()
        || verify_packet_signature(entry.signing_public_key, envelope).is_err()
    {
        return Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoomJoinRequestSenderManifestPolicy {
    CurrentForSend,
    HistoricalForMailboxRetirement,
}

fn ensure_room_join_grant_sender_authorized(
    current_manifest: &hub_core::manifest::DeviceManifest,
    local_device: &DeviceKeyBundle,
    envelope: &hub_core::packet::PacketEnvelope,
    manifest_policy: RoomJoinGrantSenderManifestPolicy,
) -> Result<(), DeliveryRetryError> {
    if manifest_policy == RoomJoinGrantSenderManifestPolicy::CurrentForSend
        && envelope.sender_manifest_id != current_manifest.manifest_id
    {
        return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
    }
    let entry = current_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(DeliveryRetryError::RoomJoinGrantIdentityMismatch)?;
    if entry.signing_public_key != local_device.signing_key().public_key()
        || entry.encryption_public_key != local_device.encryption_key().public_key()
        || verify_packet_signature(entry.signing_public_key, envelope).is_err()
    {
        return Err(DeliveryRetryError::RoomJoinGrantIdentityMismatch);
    }
    Ok(())
}

async fn run_bounded_mailbox_work<Output>(
    work: impl Future<Output = Output>,
) -> Result<Output, ()> {
    tokio::time::timeout(FAILOVER_MAILBOX_TIMEOUT, work)
        .await
        .map_err(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoomJoinGrantSenderManifestPolicy {
    CurrentForSend,
    HistoricalForMailboxRetirement,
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
    let (_, candidates) =
        current_peer_delivery_candidates(app, local_account, peer_account, now_ms)?;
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
) -> Result<(ManifestId, Vec<PeerDeliveryCandidate>), DeliveryRetryError> {
    let current = app
        .store()
        .hub_cards()
        .current(peer_account)?
        .ok_or(DeliveryRetryError::PeerRouteUnavailable)?;
    let cards = ordered_current_cards(current.cards());
    let mut candidates = Vec::with_capacity(cards.len());
    for card in cards {
        let prepared = app.store().peer_destinations().prepare_current(
            local_account,
            peer_account,
            Some(card),
        )?;
        let selected = match app
            .store()
            .device_routes()
            .resolve_peer_failover_for_dial(&prepared, now_ms)
        {
            Ok(selected) => selected,
            Err(hub_store::PeerDestinationStoreError::DeviceRoute(
                hub_store::DeviceRouteStoreError::RouteExpired { .. }
                | hub_store::DeviceRouteStoreError::RouteGenerationConflicted { .. },
            )) => continue,
            Err(error) => return Err(error.into()),
        };
        let route_generation = selected
            .route()
            .map(|route| route.unsigned.route_generation);
        let destination = endpoint_addr_from_device_route(selected.endpoint(), selected.route())?;
        candidates.push(PeerDeliveryCandidate {
            destination,
            route_generation,
        });
    }
    Ok((current.manifest_id(), candidates))
}

fn select_failover_quantum(
    cursor: &mut PeerFailoverCursor,
    manifest_id: ManifestId,
    candidates: Vec<PeerDeliveryCandidate>,
) -> Vec<IrohEndpointAddr> {
    let identity = (
        manifest_id,
        candidates
            .iter()
            .map(|candidate| {
                (
                    *candidate.destination.id.as_bytes(),
                    candidate.route_generation,
                )
            })
            .collect::<Vec<_>>(),
    );
    if cursor.identity.as_ref() != Some(&identity) {
        cursor.identity = Some(identity);
        cursor.next = 0;
    }
    if candidates.is_empty() {
        cursor.next = 0;
        return Vec::new();
    }
    let selected_count =
        (candidates.len() - cursor.next).min(DIRECT_FAILOVER_CANDIDATES_PER_QUANTUM);
    let selected = candidates[cursor.next..cursor.next + selected_count]
        .iter()
        .map(|candidate| candidate.destination.clone())
        .collect();
    cursor.next += selected_count;
    if cursor.next == candidates.len() {
        cursor.next = 0;
    }
    selected
}

#[derive(Clone)]
struct PeerDeliveryCandidate {
    destination: IrohEndpointAddr,
    route_generation: Option<u64>,
}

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
        let mut matching = current.cards().iter().filter(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == destination.id.as_bytes()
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
        if !current.cards().iter().any(|card| {
            card.unsigned.mailbox_service_endpoint_id.as_bytes() == self.destination.id.as_bytes()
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
        let card = current
            .cards()
            .first()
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MailboxMaintenance {
    NotDue,
    Acknowledged(hub_store::OutboxMailboxCopyState),
    Failed,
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
    Governance(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    RoomInviteDelivery(#[from] hub_store::RoomInviteDeliveryStoreError),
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
    #[error("exact delivery owner is missing")]
    ExactDeliveryOwnerMissing,
    #[error("generic delivery entered typed-delivery reconciliation")]
    GenericDeliveryInTypedReconciliation,
    #[error("room invite delivery does not match its authorized plan")]
    RoomInvitePlanMismatch,
    #[error("room join request delivery does not match its accepted invite")]
    RoomJoinRequestIdentityMismatch,
    #[error("room join grant delivery does not match its durable grant intent")]
    RoomJoinGrantIdentityMismatch,
    #[error("retry policy requires a positive base delay bounded by its maximum")]
    InvalidPolicy,
    #[error("friend packet revision authoring failed: {0}")]
    FriendPacket(Box<crate::FriendPacketAuthoringError>),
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
        DIRECT_FAILOVER_CANDIDATE_TIMEOUT, DeliveryRetryBatch, DeliveryRetryError,
        DeliveryRetryTarget, DirectSendFailure, DirectSendHook, ExactDeliveryDeadlineBucket,
        ExactDeliveryFailure, ExactDeliveryFailureStage, ExactDeliveryLane, ExactDeliveryOwner,
        ExactDeliveryRetryOutcome, FAILOVER_MAILBOX_TIMEOUT, ManifestRefreshExit,
        PeerDeliveryCandidate, PeerFailoverCursor, RetryPolicy,
        RoomJoinRequestSenderManifestPolicy, ensure_room_join_request_sender_authorized,
        exact_attempt_failure, exact_manifest_refresh_outcome, replace_exact_attempt_failure,
        run_bounded_mailbox_work, select_failover_quantum,
    };
    use crate::HubApp;
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::{HubCard, HubCardUnsigned},
        ids::{
            AccountId, DeliveryId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId, PacketId,
            RoomId, RoomOperationId,
        },
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
            RelayUrls, derive_manifest_id,
        },
        room::{RoomName, RoomVisibility},
        room_join::{ROOM_JOIN_REQUEST_CONTENT_TYPE, RoomInvite},
        wire::{
            ContentType, FriendSubmissionSecret, PacketKind, PacketNonce, PayloadClass, WireVersion,
        },
    };
    use hub_crypto::{
        DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, encrypt_packet_with_nonce,
    };
    use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
    use hub_store::{OutboxState, SenderSelector};
    use tokio::sync::{Semaphore, oneshot};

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
        Arc::new(move || {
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
        Arc::new(move || {
            let count = Arc::clone(&count);
            Box::pin(async move {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            })
        })
    }

    fn friend_packet_timeout_hook() -> DirectSendHook {
        Arc::new(|| {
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
    fn failover_cursor_finishes_sweep_and_resets_for_new_manifest() {
        let candidates = |markers: &[u8], route_generation: u64| {
            markers
                .iter()
                .map(|marker| PeerDeliveryCandidate {
                    destination: hub_net::IrohEndpointAddr::new(
                        IrohSecretKey::from_bytes(&[*marker; 32]).public(),
                    ),
                    route_generation: Some(route_generation),
                })
                .collect::<Vec<_>>()
        };
        let ids = |selected: Vec<hub_net::IrohEndpointAddr>| {
            selected
                .into_iter()
                .map(|candidate| *candidate.id.as_bytes())
                .collect::<Vec<_>>()
        };
        let expected = |markers: &[u8]| {
            candidates(markers, 1)
                .into_iter()
                .map(|candidate| *candidate.destination.id.as_bytes())
                .collect::<Vec<_>>()
        };
        let mut cursor = PeerFailoverCursor::default();
        let manifest = ManifestId::from_bytes([1; 32]);

        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                manifest,
                candidates(&[1, 2, 3, 4, 5], 1),
            )),
            expected(&[1, 2])
        );
        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                manifest,
                candidates(&[1, 2, 3, 4, 5], 1),
            )),
            expected(&[3, 4])
        );
        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                manifest,
                candidates(&[1, 2, 3, 4, 5], 1),
            )),
            expected(&[5])
        );
        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                manifest,
                candidates(&[1, 2, 3, 4, 5], 1),
            )),
            expected(&[1, 2])
        );
        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                manifest,
                candidates(&[1, 2, 3, 4, 5], 2),
            )),
            expected(&[1, 2])
        );
        assert_eq!(
            ids(select_failover_quantum(
                &mut cursor,
                ManifestId::from_bytes([2; 32]),
                candidates(&[9, 10], 1),
            )),
            expected(&[9, 10])
        );
    }

    fn accepted_room_invite() -> hub_store::RoomInviteDeliveryRecord {
        hub_store::RoomInviteDeliveryRecord {
            local_account_id: AccountId::from_bytes([1; 32]),
            invite: RoomInvite {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([2; 32]),
                invite_operation_id: RoomOperationId::from_bytes([3; 32]),
                inviter_account_id: AccountId::from_bytes([4; 32]),
                target_account_id: AccountId::from_bytes([1; 32]),
                room_name: RoomName::new("room".to_owned()).unwrap(),
                visibility: RoomVisibility::UNLISTED,
            },
            packet_id: PacketId::from_bytes([5; 32]),
            delivery_id: DeliveryId::from_bytes([6; 16]),
            sender_device_id: DeviceId::from_bytes([7; 32]),
            sender_device_generation: 1,
            sender_manifest_id: ManifestId::from_bytes([8; 32]),
            received_at_ms: 9,
            status: hub_store::RoomInviteDeliveryStatus::Accepted {
                request_nonce: [10; 32],
                delivery_id: DeliveryId::from_bytes([11; 16]),
                delivery_revision: 2,
                packet_id: PacketId::from_bytes([12; 32]),
                recipient_manifest_id: ManifestId::from_bytes([13; 32]),
                accepted_at_ms: 14,
            },
        }
    }

    #[test]
    fn direct_send_hook_success_propagates_some_receipt() {
        let _: fn(hub_net::FriendReceipt) -> DirectSendHook =
            super::DeliveryRetry::successful_direct_send_hook;
    }

    #[test]
    fn generic_retry_validates_final_content_before_direct_and_mailbox() {
        let retry = include_str!("delivery_retry.rs");
        let direct = retry.find("self.send_direct(").expect("direct send exists");
        let mailbox = retry
            .find("self.maintain_after_failed_direct")
            .expect("mailbox maintenance exists");
        let validation = "self.validate_final_friend_packet_content(&envelope)";
        assert!(retry[..direct].contains(validation));
        assert!(retry[..mailbox].contains(validation));
    }

    #[test]
    fn exact_batch_routes_generic_and_typed_owners_separately() {
        let generic_route = DeliveryRetryBatch::route(1, 10, false);
        assert!(generic_route.exact_owner.is_none());

        let generic_delivery = DeliveryRetryBatch::delivery(2, DeliveryId::from_bytes([20; 16]));
        assert_eq!(
            generic_delivery.exact_owner,
            Some(ExactDeliveryOwner::Generic)
        );

        let room_invite = DeliveryRetryBatch::room_invite_delivery(
            3,
            DeliveryId::from_bytes([21; 16]),
            RoomId::from_bytes([22; 32]),
            RoomOperationId::from_bytes([23; 32]),
            false,
        );
        assert!(room_invite.exact_owner.as_ref().unwrap().is_typed());

        let accepted_invite = accepted_room_invite();
        let join_request = DeliveryRetryBatch::room_join_request_delivery(
            4,
            &accepted_invite,
            DeliveryId::from_bytes([11; 16]),
            true,
        );
        assert_eq!(
            join_request.exact_owner,
            Some(ExactDeliveryOwner::RoomJoinRequest(accepted_invite))
        );
    }

    #[test]
    fn join_request_retirement_sender_accepts_historical_manifest_for_authorized_device() {
        let sender_account = AccountId::from_bytes([31; 32]);
        let recipient_account = AccountId::from_bytes([32; 32]);
        let sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(160)).unwrap();
        let recipient = DeviceKeyBundle::generate(1, &mut PatternEntropy(180)).unwrap();
        let historical_sender = manifest(sender_account, &sender);
        let recipient_manifest = manifest(recipient_account, &recipient);
        let envelope = encrypt_packet_with_nonce(
            &sender,
            &historical_sender,
            &recipient_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([33; 16]),
                delivery_revision: 0,
                packet_seq: 1,
                created_at_ms: 10,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(ROOM_JOIN_REQUEST_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            PacketNonce::from_bytes([34; 24]),
            b"room join request",
            &mut PatternEntropy(200),
        )
        .unwrap();
        let mut current_sender = historical_sender.clone();
        current_sender.id_body.generation += 1;
        current_sender.manifest_id = derive_manifest_id(&current_sender.id_body).unwrap();
        assert_ne!(
            envelope.sender_manifest_id, current_sender.manifest_id,
            "fixture must represent manifest rotation"
        );

        assert!(matches!(
            ensure_room_join_request_sender_authorized(
                &current_sender,
                &sender,
                &envelope,
                RoomJoinRequestSenderManifestPolicy::CurrentForSend,
            ),
            Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch)
        ));
        ensure_room_join_request_sender_authorized(
            &current_sender,
            &sender,
            &envelope,
            RoomJoinRequestSenderManifestPolicy::HistoricalForMailboxRetirement,
        )
        .unwrap();

        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(220)).unwrap();
        let replacement_manifest = manifest(sender_account, &replacement);
        assert!(matches!(
            ensure_room_join_request_sender_authorized(
                &replacement_manifest,
                &sender,
                &envelope,
                RoomJoinRequestSenderManifestPolicy::HistoricalForMailboxRetirement,
            ),
            Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch)
        ));

        let mut tampered = envelope;
        tampered.created_at_ms += 1;
        assert!(matches!(
            ensure_room_join_request_sender_authorized(
                &current_sender,
                &sender,
                &tampered,
                RoomJoinRequestSenderManifestPolicy::HistoricalForMailboxRetirement,
            ),
            Err(DeliveryRetryError::RoomJoinRequestIdentityMismatch)
        ));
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
        let hook: DirectSendHook = Arc::new(move || {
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
        let lane = Some(ExactDeliveryLane::RoomJoinRequest);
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
