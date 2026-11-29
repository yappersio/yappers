use super::*;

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
pub(super) enum ManifestRefreshExit {
    Deferred,
    RelationshipClosed,
    DeliveryChanged,
    Resolved,
}

pub(super) fn exact_manifest_refresh_outcome(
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

#[derive(Debug)]
pub(super) enum DirectSendFailure {
    Authority,
    Deadline,
    FriendControl(Box<FriendRequestClientError>),
    FriendPacket(Box<FriendPacketClientError>),
    Unsupported,
}

impl DirectSendFailure {
    /// Whether the dial failed to reach the peer's device at all (the
    /// transport, a deadline), as opposed to an answer or a local refusal.
    /// A dial this device refused for its own capacity (a full dial lane or
    /// connection budget) never left it, so it says nothing about the peer:
    /// marking a healthy device unreachable for it would back its peer off.
    pub(super) fn is_unreachable(&self) -> bool {
        match self {
            Self::Deadline => true,
            Self::FriendControl(error) => !matches!(
                **error,
                FriendRequestClientError::Connect(HubConnectError::Resource(_))
            ),
            Self::FriendPacket(error) => !matches!(
                **error,
                FriendPacketClientError::Connect(HubConnectError::Resource(_))
            ),
            Self::Authority | Self::Unsupported => false,
        }
    }

    pub(super) fn diagnostic(&self, lane: ExactDeliveryLane) -> ExactDeliveryFailure {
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

pub(super) fn classify_friend_control_error(
    error: &FriendRequestClientError,
) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FriendRequestClientError::WrongCarrier => (ExactDeliveryFailureStage::RouteAuthority, 43),
        FriendRequestClientError::Connect(error) => classify_connect_error(error),
        FriendRequestClientError::Stream(error) => classify_stream_error(error),
        FriendRequestClientError::Frame(error) => classify_frame_error(error),
        FriendRequestClientError::Timeout => (ExactDeliveryFailureStage::Timeout, 41),
    }
}

pub(super) fn classify_friend_packet_error(
    error: &FriendPacketClientError,
) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FriendPacketClientError::NoReceipt => (ExactDeliveryFailureStage::ReceiptSettlement, 42),
        FriendPacketClientError::Connect(error) => classify_connect_error(error),
        FriendPacketClientError::Stream(error) => classify_stream_error(error),
        FriendPacketClientError::Frame(error) => classify_frame_error(error),
        FriendPacketClientError::Resource(error) => classify_resource_error(error),
        FriendPacketClientError::Timeout => (ExactDeliveryFailureStage::Timeout, 41),
    }
}

pub(super) fn classify_connect_error(error: &HubConnectError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        HubConnectError::Resource(error) => classify_resource_error(error),
        HubConnectError::Timeout => (ExactDeliveryFailureStage::Timeout, 11),
        HubConnectError::Connect(_) => (ExactDeliveryFailureStage::Connect, 10),
        HubConnectError::PeerLacksProtocol(_) => (ExactDeliveryFailureStage::PeerLacksProtocol, 12),
        HubConnectError::PoolFull => (ExactDeliveryFailureStage::Connect, 10),
    }
}

pub(super) fn classify_stream_error(error: &HubStreamError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        HubStreamError::Resource(error) => classify_resource_error(error),
        HubStreamError::FinishTimeout => (ExactDeliveryFailureStage::Timeout, 21),
        HubStreamError::AcknowledgementTimeout => (ExactDeliveryFailureStage::Timeout, 22),
        _ => (ExactDeliveryFailureStage::Stream, 20),
    }
}

pub(super) fn classify_frame_error(error: &FrameIoError) -> (ExactDeliveryFailureStage, u16) {
    match error {
        FrameIoError::ReadTimeout => (ExactDeliveryFailureStage::Timeout, 31),
        FrameIoError::WriteTimeout => (ExactDeliveryFailureStage::Timeout, 32),
        FrameIoError::Resource(error) => classify_resource_error(error),
        _ => (ExactDeliveryFailureStage::Frame, 30),
    }
}

pub(super) const fn classify_resource_error(
    _error: &ProtocolResourceError,
) -> (ExactDeliveryFailureStage, u16) {
    (ExactDeliveryFailureStage::Resource, 40)
}

pub(super) fn failure_code(code: u16) -> NonZeroU16 {
    NonZeroU16::new(code).expect("exact delivery failure codes are nonzero")
}

pub(super) fn exact_attempt_failure(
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

pub(super) fn replace_exact_attempt_failure(
    diagnosis: &mut Option<ExactDeliveryFailure>,
    lane: Option<ExactDeliveryLane>,
    transport_failure: Option<ExactDeliveryFailure>,
    receipt_failure_code: Option<u16>,
) {
    *diagnosis = exact_attempt_failure(lane, transport_failure, receipt_failure_code);
}

pub(super) fn exact_backoff(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_dial_refusal_is_not_peer_unreachability() {
        for refusal in [
            ProtocolResourceError::ConnectionLimit,
            ProtocolResourceError::EndpointConnectionLimit,
        ] {
            let failure = DirectSendFailure::FriendPacket(Box::new(
                FriendPacketClientError::Connect(HubConnectError::Resource(refusal)),
            ));
            assert!(
                !failure.is_unreachable(),
                "a full local dial lane marked a healthy device unreachable"
            );
        }
        let control =
            DirectSendFailure::FriendControl(Box::new(FriendRequestClientError::Connect(
                HubConnectError::Resource(ProtocolResourceError::ConnectionLimit),
            )));
        assert!(!control.is_unreachable());
        // A dial that left the device and failed still counts against the peer.
        assert!(
            DirectSendFailure::FriendPacket(Box::new(FriendPacketClientError::Connect(
                HubConnectError::Timeout
            )))
            .is_unreachable()
        );
        assert!(DirectSendFailure::Deadline.is_unreachable());
        assert!(!DirectSendFailure::Authority.is_unreachable());
    }
}
