//! Scoped writer segment identities, the initial OPENED action,
//! (P-SPACE-AUTHZ) the `ANCHORED` action, which names the governance the
//! lane's next operations are written under, and (P-KEY-BUNDLE D4) the
//! `KEYS_SEALED` action, which carries a channel's compact sealed epoch
//! keys in the sealer's own writer lane.
//!
//! Shape and context validation do not authenticate signatures, permissions,
//! nonce entropy, document membership, or generation state.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    bounded::BoundedVec,
    channel_epoch_key_grant::{CompactKeyGrantGroup, KeyGrantor},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        UnknownPart, decode_canonical_body, encode_canonical_body, extensions, private,
    },
    domains::IdentifierDomain,
    ids::{ChannelKeyEpochId, RoomSegmentId},
    limits::{
        ROOM_SCOPED_ANCHOR_BYTES, ROOM_SCOPED_KEYS_SEALED_GROUPS,
        ROOM_SCOPED_WRITER_ANCHORED_ACTION_BYTES, ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES,
        SMALL_EXTENSION_BYTES,
    },
    room_operation::RoomOperationKind,
    room_scope::{RoomScopeKind, RoomScopedWriterLaneIdBody},
    room_scoped_operation::{RoomScopedAnchor, SignedRoomScopedOperation},
    wire::WireVersion,
};

pub const ROOM_SCOPED_SEGMENT_PREDECESSORS: usize = 8;
pub const ROOM_SCOPED_SEGMENT_ID_BODY_BYTES: usize = 480;
pub const ROOM_SCOPED_WRITER_OPENED_ACTION_BYTES: usize = 224;

pub type RoomScopedSegmentPredecessors =
    BoundedVec<RoomSegmentId, ROOM_SCOPED_SEGMENT_PREDECESSORS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedSegmentIdBody {
    pub version: WireVersion,
    pub writer_lane: RoomScopedWriterLaneIdBody,
    pub segment_sequence: u64,
    pub predecessor_segment_ids: RoomScopedSegmentPredecessors,
    pub branch_nonce: [u8; 32],
}

impl RoomScopedSegmentIdBody {
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        self.writer_lane
            .validate_shape()
            .map_err(|_| RoomScopedWriterShapeError::InvalidSegment)?;
        let predecessors = self.predecessor_segment_ids.as_slice();
        let sequence_shape = match self.segment_sequence {
            1 => predecessors.is_empty(),
            2.. => !predecessors.is_empty(),
            _ => false,
        };
        if self.branch_nonce == [0; 32]
            || !sequence_shape
            || predecessors
                .iter()
                .any(|segment| segment.as_bytes() == &[0; 32])
            || !predecessors.windows(2).all(|pair| pair[0] < pair[1])
        {
            return Err(RoomScopedWriterShapeError::InvalidSegment);
        }
        Ok(())
    }
}

/// Open (P-FORWARD-COMPAT D3): any code but a reserved one decodes; an
/// action of a kind this build does not know is unknown, never malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedWriterActionKind(u16);

impl RoomScopedWriterActionKind {
    pub const OPENED: Self = Self(1);
    pub const ROLLED: Self = Self(2);
    pub const REPAIRED: Self = Self(3);
    /// P-SPACE-AUTHZ: the anchor of the lane's operations from this one on.
    pub const ANCHORED: Self = Self(5);
    /// P-KEY-BUNDLE D4: one account's compact sealed keys, no segment.
    pub const KEYS_SEALED: Self = Self(6);

    /// Retired codes, which never decode and are never reused: 4, ADR 0055
    /// plan slice S46a's `KEYS_SEALED` of signed exact-device grants.
    pub const RESERVED: &'static [u16] = &[4];

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    /// Whether this build knows the kind.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1..=3 | 5 | 6)
    }

    /// Whether `code` is a retired code of this registry.
    #[must_use]
    pub const fn is_reserved(code: u16) -> bool {
        crate::wire::reserved_contains(Self::RESERVED, code)
    }
}

const _: () = {
    let mut index = 0;
    while index < RoomScopedWriterActionKind::RESERVED.len() {
        assert!(
            !RoomScopedWriterActionKind(RoomScopedWriterActionKind::RESERVED[index]).is_known(),
            "a reserved writer action kind is reused"
        );
        index += 1;
    }
};

impl Serialize for RoomScopedWriterActionKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedWriterActionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let code = u16::deserialize(deserializer)?;
        if Self::is_reserved(code) {
            return Err(serde::de::Error::custom(
                "reserved room scoped writer action kind",
            ));
        }
        Ok(Self(code))
    }
}

extensions! {
    /// An `OPENED` action's extension region (P-SPACE-AUTHZ).
    pub struct RoomScopedWriterOpenedExtensions {
        /// Ignorable: the governance the lane's operations are written
        /// under from its first one on, until its first `ANCHORED`.
        2 => anchor: RoomScopedAnchor,
    }
}

/// The extension region an `OPENED` action may grow to: its anchor in its
/// entry's framing, and room for the small fields a later build adds.
const OPENED_EXTENSION_BYTES: usize = ROOM_SCOPED_ANCHOR_BYTES + SMALL_EXTENSION_BYTES;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedWriterOpenedAction {
    pub version: WireVersion,
    pub kind: RoomScopedWriterActionKind,
    pub next_segment: RoomScopedSegmentIdBody,
    pub ext: RoomScopedWriterOpenedExtensions,
}

impl RoomScopedWriterOpenedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        self.next_segment.validate_shape()?;
        let anchor_invalid = self
            .ext
            .anchor
            .as_ref()
            .is_some_and(|anchor| anchor.validate_shape().is_err());
        if self.kind != RoomScopedWriterActionKind::OPENED
            || self.next_segment.segment_sequence != 1
            || !self.next_segment.predecessor_segment_ids.is_empty()
            || anchor_invalid
        {
            return Err(RoomScopedWriterShapeError::InvalidOpenedAction);
        }
        Ok(())
    }
}

/// Carries compact sealed keys of one of the lane's channel's epochs
/// (P-KEY-BUNDLE D4), up to [`ROOM_SCOPED_KEYS_SEALED_GROUPS`] account
/// groups, ascending by account: a join's or a reseal's, and a rotation's
/// that seals inline, in the sealer's own writer lane of that channel, where
/// they are judged as content -- the sealer must read the channel at its
/// lane position, and the epoch must be admitted. A rotation to many readers
/// uses a key bundle instead (`crate::key_bundle`). The grantor of every grant is the operation's own
/// author ([`keys_sealed_grantor`]); the action names no channel, the
/// lane's scope does. A grant's place in the operation counts its devices
/// across the groups in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedWriterKeysSealedAction {
    pub version: WireVersion,
    pub kind: RoomScopedWriterActionKind,
    pub epoch_id: ChannelKeyEpochId,
    pub groups: BoundedVec<CompactKeyGrantGroup, ROOM_SCOPED_KEYS_SEALED_GROUPS>,
    pub ext: AudienceGrantExtensions,
}

crate::codec::extensions! {
    pub struct AudienceGrantExtensions {
        /// Critical signed grant-kind discriminator; None is a channel-epoch grant.
        3 => audience_root: [u8; 32],
    }
}

impl RoomScopedWriterKeysSealedAction {
    /// `kind` must be `KEYS_SEALED`, `epoch_id` nonzero, and `groups`
    /// nonempty, ascending by account, each passing its own
    /// [`CompactKeyGrantGroup::validate_shape`].
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        let groups = self.groups.as_slice();
        if self.ext.audience_root == Some([0; 32])
            || self.kind != RoomScopedWriterActionKind::KEYS_SEALED
            || self.epoch_id.as_bytes() == &[0; 32]
            || groups.is_empty()
            || !groups
                .windows(2)
                .all(|pair| pair[0].target_account_id < pair[1].target_account_id)
            || groups.iter().any(|group| group.validate_shape().is_err())
        {
            return Err(RoomScopedWriterShapeError::InvalidKeysSealedAction);
        }
        Ok(())
    }
}

/// Names the governance the writer lane chain's operations are written under
/// from this one on, until the next `ANCHORED` (P-SPACE-AUTHZ section 1): an
/// author writes one when it has admitted governance its lane's last anchor
/// does not hold, so a message carries no anchor of its own. Anchors only
/// move forward along a chain; the content judge checks that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedWriterAnchoredAction {
    pub version: WireVersion,
    pub kind: RoomScopedWriterActionKind,
    pub anchor: RoomScopedAnchor,
    pub ext: OpaqueExtensions,
}

impl RoomScopedWriterAnchoredAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedWriterShapeError> {
        if self.kind != RoomScopedWriterActionKind::ANCHORED
            || self.anchor.validate_shape().is_err()
        {
            return Err(RoomScopedWriterShapeError::InvalidAnchoredAction);
        }
        Ok(())
    }
}

pub fn derive_room_scoped_segment_id(
    body: &RoomScopedSegmentIdBody,
) -> Result<RoomSegmentId, CanonicalWireError> {
    Ok(RoomSegmentId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedWriterSegment.as_str(),
        &encode_canonical_body(body)?,
    )))
}

/// Checks operation integrity and exact OPENED writer selectors only; it does
/// not authenticate a signature or admit the operation.
pub fn decode_room_scoped_writer_opened(
    operation: &SignedRoomScopedOperation,
) -> Result<RoomScopedWriterOpenedAction, RoomScopedWriterShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedWriterShapeError::InvalidOperation)?;
    let operation_body = &operation.unsigned.id_body;
    if operation_body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL {
        return Err(RoomScopedWriterShapeError::WrongOperationKind);
    }
    let action: RoomScopedWriterOpenedAction =
        decode_canonical_body(operation_body.operation_body.as_slice())
            .map_err(|error| unknown_or(error, RoomScopedWriterShapeError::InvalidOpenedAction))?;
    let lane = &action.next_segment.writer_lane;
    if operation_body.scope != lane.scope
        || Some(operation_body.author_account_id) != lane.scope.subject_account_id
        || operation_body.author_device_id != lane.device_id
        || operation_body.author_device_generation != lane.device_generation
    {
        return Err(RoomScopedWriterShapeError::OperationContextMismatch);
    }
    Ok(action)
}

/// Checks operation integrity and binds a `KEYS_SEALED` action to its
/// operation: a writer lane of one channel, authored by the lane's own
/// account, whose author seals every grant ([`keys_sealed_grantor`]). It
/// does not authenticate a signature, judge the sealer's standing or the
/// epoch, or admit the operation.
pub fn decode_room_scoped_writer_keys_sealed(
    operation: &SignedRoomScopedOperation,
) -> Result<RoomScopedWriterKeysSealedAction, RoomScopedWriterShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedWriterShapeError::InvalidOperation)?;
    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL {
        return Err(RoomScopedWriterShapeError::WrongOperationKind);
    }
    let action: RoomScopedWriterKeysSealedAction =
        decode_canonical_body(body.operation_body.as_slice()).map_err(|error| {
            unknown_or(error, RoomScopedWriterShapeError::InvalidKeysSealedAction)
        })?;
    if body.scope.kind != RoomScopeKind::WRITER_LANE
        || body.scope.channel_id.is_none()
        || body.scope.subject_account_id != Some(body.author_account_id)
    {
        return Err(RoomScopedWriterShapeError::OperationContextMismatch);
    }
    Ok(action)
}

/// The grantor of every grant a `KEYS_SEALED` operation carries: its own
/// author's account, device, generation and manifest.
#[must_use]
pub fn keys_sealed_grantor(operation: &SignedRoomScopedOperation) -> KeyGrantor {
    let body = &operation.unsigned.id_body;
    KeyGrantor {
        account_id: body.author_account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        manifest_id: body.author_manifest_id,
    }
}

/// Checks operation integrity and binds an `ANCHORED` action to its writer
/// lane, authored by the lane's own account (P-SPACE-AUTHZ); it does not
/// authenticate a signature or judge the anchor.
pub fn decode_room_scoped_writer_anchored(
    operation: &SignedRoomScopedOperation,
) -> Result<RoomScopedWriterAnchoredAction, RoomScopedWriterShapeError> {
    operation
        .validate_integrity()
        .map_err(|_| RoomScopedWriterShapeError::InvalidOperation)?;
    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL {
        return Err(RoomScopedWriterShapeError::WrongOperationKind);
    }
    let action: RoomScopedWriterAnchoredAction =
        decode_canonical_body(body.operation_body.as_slice()).map_err(|error| {
            unknown_or(error, RoomScopedWriterShapeError::InvalidAnchoredAction)
        })?;
    if body.scope.kind != RoomScopeKind::WRITER_LANE
        || body.scope.channel_id.is_none()
        || body.scope.subject_account_id != Some(body.author_account_id)
    {
        return Err(RoomScopedWriterShapeError::OperationContextMismatch);
    }
    Ok(action)
}

/// `Unknown` for a body this build does not know (P-FORWARD-COMPAT slice 4),
/// which its lane stores without effect, else `malformed`.
fn unknown_or(
    error: CanonicalWireError,
    malformed: RoomScopedWriterShapeError,
) -> RoomScopedWriterShapeError {
    match error {
        CanonicalWireError::Unknown(part) => RoomScopedWriterShapeError::Unknown(part),
        _ => malformed,
    }
}

/// The action kind a `WRITER_LANE_CONTROL` operation's body names, read off
/// its first fields alone: what tells an `OPENED` from a `KEYS_SEALED`
/// before either is decoded in full. A kind this build does not know is
/// `Unknown`; a body whose first fields do not read, or that names a
/// reserved kind, is `InvalidActionHeader`.
pub fn room_scoped_writer_action_kind(
    operation: &SignedRoomScopedOperation,
) -> Result<RoomScopedWriterActionKind, RoomScopedWriterShapeError> {
    #[derive(Deserialize)]
    struct Header {
        version: WireVersion,
        kind: RoomScopedWriterActionKind,
    }

    let body = &operation.unsigned.id_body;
    if body.operation_kind != RoomOperationKind::WRITER_LANE_CONTROL {
        return Err(RoomScopedWriterShapeError::WrongOperationKind);
    }
    let (header, remainder) = postcard::take_from_bytes::<Header>(body.operation_body.as_slice())
        .map_err(|_| RoomScopedWriterShapeError::InvalidActionHeader)?;
    if header.version != WireVersion::new() || remainder.is_empty() {
        return Err(RoomScopedWriterShapeError::InvalidActionHeader);
    }
    if !header.kind.is_known() {
        return Err(RoomScopedWriterShapeError::Unknown(UnknownPart::Kind(
            header.kind.code(),
        )));
    }
    Ok(header.kind)
}

impl private::Sealed for RoomScopedSegmentIdBody {}
impl CanonicalBody for RoomScopedSegmentIdBody {
    const BODY_NAME: &'static str = "room-scoped-segment-id-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SEGMENT_ID_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedSegmentIdBody::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room scoped segment id body is invalid"))
    }
}

impl private::Sealed for RoomScopedWriterOpenedAction {}
impl CanonicalBody for RoomScopedWriterOpenedAction {
    const BODY_NAME: &'static str = "room-scoped-writer-opened-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_WRITER_OPENED_ACTION_BYTES + OPENED_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = OPENED_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedWriterOpenedAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room scoped writer opened action is invalid"))
    }
}

impl private::Sealed for RoomScopedWriterAnchoredAction {}
impl CanonicalBody for RoomScopedWriterAnchoredAction {
    const BODY_NAME: &'static str = "room-scoped-writer-anchored-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_WRITER_ANCHORED_ACTION_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedWriterAnchoredAction::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("room scoped writer anchored action is invalid"))
    }
}

impl private::Sealed for RoomScopedWriterKeysSealedAction {}
impl CanonicalBody for RoomScopedWriterKeysSealedAction {
    const BODY_NAME: &'static str = "room-scoped-writer-keys-sealed-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize =
        ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES + SMALL_EXTENSION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedWriterKeysSealedAction::validate_shape(self).map_err(|_| {
            CanonicalShapeError::new("room scoped writer keys sealed action is invalid")
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedWriterShapeError {
    #[error("room scoped writer action's version and kind do not read")]
    InvalidActionHeader,
    /// P-FORWARD-COMPAT slice 4: the action's kind or a critical field of
    /// it is unknown to this build.
    #[error("room scoped writer action is unknown to this build")]
    Unknown(UnknownPart),
    #[error("room scoped segment identity is invalid")]
    InvalidSegment,
    #[error("room scoped writer OPENED action is invalid")]
    InvalidOpenedAction,
    #[error("room scoped writer ANCHORED action is invalid")]
    InvalidAnchoredAction,
    #[error(
        "room scoped writer KEYS_SEALED action must name a nonzero epoch and carry 1 to 64 \
         valid account groups ascending by account"
    )]
    InvalidKeysSealedAction,
    #[error("scoped room operation is invalid")]
    InvalidOperation,
    #[error("scoped room operation has the wrong broad kind")]
    WrongOperationKind,
    #[error("scoped room operation does not match the writer lane")]
    OperationContextMismatch,
}
