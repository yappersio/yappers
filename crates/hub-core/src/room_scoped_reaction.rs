//! #51: a Space or group reaction as one signed latest-state record per
//! (channel, target message, reacting account), out of the writer lanes.
//!
//! A [`RoomScopedReactionState`] names its target create and its reactor in
//! clear and carries the reactor's whole emoji set sealed under the target
//! message's own epoch key ([`SealedReactionSet`], `hub_crypto`): a reader
//! that shows the message holds that key, so the record names no epoch. The
//! reactor's own device signs it. Of two states of one key, the one with the
//! greater `(revision, device_id)` wins, never a clock, so every device
//! converges whatever order they arrive in. An empty set withdraws the
//! reactor's reactions and stays while the message does, so a stale peer
//! cannot bring an older set back.
//!
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, its reactor's standing or its target.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    channel_reaction::{
        CHANNEL_REACTION_EMOJI_BYTES, ChannelReactionEmoji, validate_reaction_emoji,
    },
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, extensions,
        private,
    },
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{MAX_EXTENSION_ENTRIES, SMALL_EXTENSION_BYTES},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// The most emoji one reactor's state holds on one message (owner decision
/// on #51).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_REACTION_STATE_EMOJI: usize = 20;

/// The XChaCha20-Poly1305 nonce of a sealed set.
pub const REACTION_SET_NONCE_BYTES: usize = 24;

/// The AEAD tag a sealed set carries after its plaintext.
pub const REACTION_SET_TAG_BYTES: usize = 16;

/// Exact maximum canonical [`ReactionSetPayload`]: V1 byte + one-byte list
/// length + 20 entries of a one-byte emoji length, a 64-byte emoji and a
/// ten-byte time = 2 + 20 * 75 = 1,502.
pub const REACTION_SET_PAYLOAD_BYTES: usize = 2
    + MAX_REACTION_STATE_EMOJI * (1 + CHANNEL_REACTION_EMOJI_BYTES + 10)
    + crate::limits::SMALL_EXTENSION_BYTES;

/// The most ciphertext bytes a sealed set carries: its payload and tag.
pub const REACTION_SET_CIPHERTEXT_BYTES: usize =
    REACTION_SET_PAYLOAD_BYTES + REACTION_SET_TAG_BYTES;

/// Exact maximum canonical [`RoomScopedReactionStateUnsigned`]: V1 byte +
/// six 32-byte ids (room, channel, target, reactor, membership, device) + five-byte
/// generation + ten-byte revision + the sealed set (24-byte nonce, two-byte
/// length prefix, ciphertext) + its extension region.
pub const ROOM_SCOPED_REACTION_STATE_UNSIGNED_BYTES: usize = 1
    + 6 * 32
    + 5
    + 10
    + REACTION_SET_NONCE_BYTES
    + 2
    + REACTION_SET_CIPHERTEXT_BYTES
    + SMALL_EXTENSION_BYTES;

/// Exact maximum canonical [`RoomScopedReactionState`]: V1 byte + unsigned +
/// 64-byte device signature.
pub const ROOM_SCOPED_REACTION_STATE_BYTES: usize =
    1 + ROOM_SCOPED_REACTION_STATE_UNSIGNED_BYTES + 64;

const _: () = assert!(
    MAX_REACTION_STATE_EMOJI < 1 << 7 && REACTION_SET_CIPHERTEXT_BYTES < 1 << 14,
    "a set's list and ciphertext length prefixes must stay within their varint widths"
);

/// One emoji of a reactor's set and when the reactor first added it, by its
/// own clock: what orders a message's chips and an emoji's reactors, never
/// which state wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactedEmoji {
    pub emoji: ChannelReactionEmoji,
    pub reacted_at_ms: u64,
}

/// What a state seals: the reactor's whole emoji set on the message, each
/// emoji at most once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionSetPayload {
    pub version: WireVersion,
    pub reactions: BoundedVec<ReactedEmoji, MAX_REACTION_STATE_EMOJI>,
    pub ext: crate::codec::OpaqueExtensions,
}

impl ReactionSetPayload {
    pub fn validate_shape(&self) -> Result<(), RoomScopedReactionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedReactionShapeError::VersionMismatch);
        }
        let reactions = self.reactions.as_slice();
        for (index, reaction) in reactions.iter().enumerate() {
            validate_reaction_emoji(reaction.emoji.as_str())
                .map_err(|_| RoomScopedReactionShapeError::InvalidEmoji)?;
            if reaction.reacted_at_ms == 0 {
                return Err(RoomScopedReactionShapeError::InvalidEmoji);
            }
            if reactions[..index]
                .iter()
                .any(|earlier| earlier.emoji == reaction.emoji)
            {
                return Err(RoomScopedReactionShapeError::DuplicateEmoji);
            }
        }
        Ok(())
    }
}

impl private::Sealed for ReactionSetPayload {}
impl CanonicalBody for ReactionSetPayload {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-scoped-reaction-set-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = REACTION_SET_PAYLOAD_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        ReactionSetPayload::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid reaction set"))
    }
}

/// A reactor's emoji set sealed under its target's epoch key
/// (`hub_crypto::seal_reaction_set`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedReactionSet {
    pub nonce: [u8; REACTION_SET_NONCE_BYTES],
    pub ciphertext: BoundedBytes<REACTION_SET_CIPHERTEXT_BYTES>,
}

extensions! {
    /// A reaction state's extension region. Every field a later build adds
    /// takes an even, ignorable number.
    pub struct ReactionStateExt {}
}

/// What a reactor's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReactionStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub reactor_account_id: AccountId,
    /// The reactor's membership incarnation the state was made under: a
    /// state counts only while it is the reactor's current one, so a leave,
    /// kick or ban ends it on every device, and a rejoin starts afresh.
    pub membership_operation_id: RoomOperationId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    /// One more than the greatest revision of this key its device had seen.
    pub revision: u64,
    pub sealed: SealedReactionSet,
    pub ext: ReactionStateExt,
}

impl RoomScopedReactionStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedReactionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedReactionShapeError::VersionMismatch);
        }
        if [
            self.room_id.as_bytes(),
            self.channel_id.as_bytes(),
            self.target_create_operation_id.as_bytes(),
            self.reactor_account_id.as_bytes(),
            self.membership_operation_id.as_bytes(),
            self.device_id.as_bytes(),
        ]
        .iter()
        .any(|id| all_zero(id.as_slice()))
        {
            return Err(RoomScopedReactionShapeError::ZeroSelector);
        }
        if self.device_generation == 0 || self.revision == 0 {
            return Err(RoomScopedReactionShapeError::ZeroRevision);
        }
        if self.sealed.ciphertext.len() < REACTION_SET_TAG_BYTES + 2 {
            return Err(RoomScopedReactionShapeError::InvalidSealedSet);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(RoomScopedReactionShapeError::ExtensionTooLarge);
        }
        Ok(())
    }

    /// The channel topic the state travels on and is filed under.
    pub fn topic(&self) -> Result<RoomScopeId, CanonicalWireError> {
        derive_room_scope_id(&RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: self.room_id,
            channel_id: Some(self.channel_id),
            subject_account_id: None,
            authority_grant_id: None,
        })
    }

    /// Where the state sorts among the states of its key: the greater wins.
    #[must_use]
    pub fn order(&self) -> (u64, DeviceId) {
        (self.revision, self.device_id)
    }

    /// The bytes its sealed set authenticates: every clear field the seal
    /// binds the set to.
    #[must_use]
    pub fn seal_aad(&self) -> Vec<u8> {
        seal_aad(
            &ReactionSealHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target_create_operation_id: self.target_create_operation_id,
                reactor_account_id: self.reactor_account_id,
            },
            self.device_id,
            self.device_generation,
            self.revision,
        )
    }
}

/// The key a set's seal derives from, beside the target's epoch key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReactionSealHeader {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub reactor_account_id: AccountId,
}

impl ReactionSealHeader {
    /// The 128 bytes the set's key derives from.
    #[must_use]
    pub fn key_material(&self) -> [u8; 128] {
        let mut out = [0_u8; 128];
        out[..32].copy_from_slice(self.room_id.as_bytes());
        out[32..64].copy_from_slice(self.channel_id.as_bytes());
        out[64..96].copy_from_slice(self.target_create_operation_id.as_bytes());
        out[96..].copy_from_slice(self.reactor_account_id.as_bytes());
        out
    }
}

/// [`RoomScopedReactionStateUnsigned::seal_aad`] before the state exists.
#[must_use]
pub fn seal_aad(
    header: &ReactionSealHeader,
    device_id: DeviceId,
    device_generation: u32,
    revision: u64,
) -> Vec<u8> {
    let mut aad = b"hub.room-scoped-reaction-set.v1".to_vec();
    aad.extend_from_slice(&header.key_material());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&device_generation.to_be_bytes());
    aad.extend_from_slice(&revision.to_be_bytes());
    aad
}

/// A reaction state with its device's Ed25519 signature under
/// `SignatureDomain::RoomScopedReactionState`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReactionState {
    pub version: WireVersion,
    pub unsigned: RoomScopedReactionStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomScopedReactionState {
    pub fn validate_shape(&self) -> Result<(), RoomScopedReactionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedReactionShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedReactionShapeError::ZeroSignature);
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for RoomScopedReactionStateUnsigned {}
impl CanonicalBody for RoomScopedReactionStateUnsigned {
    const BODY_NAME: &'static str = "room-scoped-reaction-state-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_REACTION_STATE_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedReactionStateUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped reaction state"))
    }
}

impl private::Sealed for RoomScopedReactionState {}
impl CanonicalBody for RoomScopedReactionState {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }

    const BODY_NAME: &'static str = "room-scoped-reaction-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_REACTION_STATE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedReactionState::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed room scoped reaction state"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedReactionShapeError {
    #[error("reaction state version does not match the current wire version")]
    VersionMismatch,
    #[error("reaction state ids must not be zero")]
    ZeroSelector,
    #[error("reaction state generation and revision must be nonzero")]
    ZeroRevision,
    #[error("reaction state sealed set is too short")]
    InvalidSealedSet,
    #[error("reaction set emoji must be one grapheme each with a nonzero time")]
    InvalidEmoji,
    #[error("reaction set names an emoji twice")]
    DuplicateEmoji,
    #[error("reaction state extension region is over its caps")]
    ExtensionTooLarge,
    #[error("reaction state device signature must not be zero")]
    ZeroSignature,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::decode_canonical_body;
    use crate::region_growth::encode_canonical_body;

    fn emoji(value: &str, at: u64) -> ReactedEmoji {
        ReactedEmoji {
            emoji: ChannelReactionEmoji::new(value.to_owned()).unwrap(),
            reacted_at_ms: at,
        }
    }

    fn state() -> RoomScopedReactionState {
        RoomScopedReactionState {
            version: WireVersion::new(),
            unsigned: RoomScopedReactionStateUnsigned {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([1; 32]),
                channel_id: RoomChannelId::from_bytes([2; 32]),
                target_create_operation_id: RoomOperationId::from_bytes([3; 32]),
                reactor_account_id: AccountId::from_bytes([4; 32]),
                membership_operation_id: RoomOperationId::from_bytes([9; 32]),
                device_id: DeviceId::from_bytes([5; 32]),
                device_generation: 1,
                revision: 7,
                sealed: SealedReactionSet {
                    nonce: [6; REACTION_SET_NONCE_BYTES],
                    ciphertext: BoundedBytes::new(vec![7; 30]).unwrap(),
                },
                ext: ReactionStateExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([8; 64]),
        }
    }

    /// The golden bytes of one state: its layout is the wire.
    #[test]
    fn a_reaction_state_encodes_to_its_golden_bytes_and_back() {
        let state = state();
        let bytes = encode_canonical_body(&state).unwrap();
        let mut expected = vec![1, 1];
        for byte in [1, 2, 3, 4, 9, 5_u8] {
            expected.extend([byte; 32]);
        }
        expected.extend([1, 7]);
        expected.extend([6; 24]);
        expected.push(30);
        expected.extend([7; 30]);
        expected.push(0);
        expected.extend([8; 64]);
        assert_eq!(bytes, expected);
        assert_eq!(bytes.len(), 2 + 192 + 2 + 24 + 31 + 1 + 64);
        assert_eq!(
            decode_canonical_body::<RoomScopedReactionState>(&bytes).unwrap(),
            state
        );
    }

    #[test]
    fn a_reaction_state_refuses_zero_ids_revisions_and_short_seals() {
        let mut zero = state();
        zero.unsigned.target_create_operation_id = RoomOperationId::from_bytes([0; 32]);
        assert_eq!(
            zero.validate_shape(),
            Err(RoomScopedReactionShapeError::ZeroSelector)
        );
        let mut revision = state();
        revision.unsigned.revision = 0;
        assert_eq!(
            revision.validate_shape(),
            Err(RoomScopedReactionShapeError::ZeroRevision)
        );
        let mut short = state();
        short.unsigned.sealed.ciphertext = BoundedBytes::new(vec![1; 17]).unwrap();
        assert_eq!(
            short.validate_shape(),
            Err(RoomScopedReactionShapeError::InvalidSealedSet)
        );
    }

    /// The two session frames carry states of their topic, ascending by
    /// (target, reactor), and targets ascending, and decode back.
    #[test]
    fn reaction_frames_round_trip_and_check_their_order_and_topic() {
        use crate::room_scoped_session::{
            RoomScopedFrame, RoomScopedFrameKind, RoomScopedReactionStates,
            RoomScopedReactionSummary, RoomScopedReactionTargets,
        };
        let first = state();
        let mut second = state();
        second.unsigned.reactor_account_id = AccountId::from_bytes([9; 32]);
        let topic = first.unsigned.topic().unwrap();
        let frame = |kind| RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let states = |states: Vec<RoomScopedReactionState>| {
            frame(RoomScopedFrameKind::ReactionStates {
                topic,
                states: RoomScopedReactionStates::new(states).unwrap(),
                next: None,
            })
        };
        let ordered = states(vec![first.clone(), second.clone()]);
        let bytes = encode_canonical_body(&ordered).unwrap();
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
            ordered
        );
        assert!(
            states(vec![second, first.clone()])
                .validate_shape()
                .is_err()
        );
        let mut foreign = first.clone();
        foreign.unsigned.channel_id = RoomChannelId::from_bytes([7; 32]);
        assert!(states(vec![foreign]).validate_shape().is_err());

        let summary = |byte: u8| RoomScopedReactionSummary {
            target: RoomOperationId::from_bytes([byte; 32]),
            count: u32::from(byte),
            digest: [byte; 16],
        };
        let targets = |targets: Vec<RoomScopedReactionSummary>| {
            frame(RoomScopedFrameKind::ReactionStatesWant {
                topic,
                targets: RoomScopedReactionTargets::new(targets).unwrap(),
                cursor: None,
                ext: Default::default(),
            })
        };
        let wanted = targets(vec![summary(1), summary(2)]);
        let bytes = encode_canonical_body(&wanted).unwrap();
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
            wanted
        );
        assert!(targets(Vec::new()).validate_shape().is_err());
        assert!(
            targets(vec![summary(2), summary(1)])
                .validate_shape()
                .is_err()
        );
    }

    #[test]
    fn reaction_pagination_codec_vectors() {
        use crate::room_scoped_session::*;
        let record = state();
        let topic = record.unsigned.topic().unwrap();
        let target = record.unsigned.target_create_operation_id;
        let cursor = RoomScopedReactionCursor {
            target,
            reactor: AccountId::from_bytes([9; 32]),
        };
        let targets = RoomScopedReactionTargets::new(vec![RoomScopedReactionSummary {
            target,
            count: 1,
            digest: [2; 16],
        }])
        .unwrap();
        let frame = |kind| RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let mut summaries = vec![1];
        summaries.extend(target.as_bytes());
        summaries.push(1);
        summaries.extend([2; 16]);
        let mut key = target.as_bytes().to_vec();
        key.extend([9; 32]);
        let want = frame(RoomScopedFrameKind::ReactionStatesWant {
            topic,
            targets: targets.clone(),
            cursor: Some(cursor),
            ext: Default::default(),
        });
        let mut expected = vec![1, 61];
        expected.extend(topic.as_bytes());
        expected.extend(&summaries);
        expected.push(1);
        expected.extend(&key);
        assert_eq!(encode_canonical_body(&want).unwrap(), expected);
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&expected).unwrap(),
            want
        );
        let answer = frame(RoomScopedFrameKind::ReactionStates {
            topic,
            states: RoomScopedReactionStates::new(vec![record.clone()]).unwrap(),
            next: Some(RoomScopedReactionContinuation { targets, cursor }),
        });
        let mut expected = vec![1, 60];
        expected.extend(topic.as_bytes());
        expected.push(1);
        expected.extend(encode_canonical_body(&record).unwrap());
        expected.push(1);
        expected.extend(&summaries);
        expected.extend(&key);
        assert_eq!(encode_canonical_body(&answer).unwrap(), expected);
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&expected).unwrap(),
            answer
        );
    }

    #[test]
    fn a_reaction_set_holds_each_emoji_once_and_at_most_twenty() {
        let set = |reactions: Vec<ReactedEmoji>| ReactionSetPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            reactions: BoundedVec::new(reactions).unwrap(),
        };
        set(vec![emoji("👍", 1), emoji("🎉", 2)])
            .validate_shape()
            .unwrap();
        assert_eq!(
            set(vec![emoji("👍", 1), emoji("👍", 2)]).validate_shape(),
            Err(RoomScopedReactionShapeError::DuplicateEmoji)
        );
        assert_eq!(
            set(vec![emoji("👍", 0)]).validate_shape(),
            Err(RoomScopedReactionShapeError::InvalidEmoji)
        );
        assert!(
            BoundedVec::<ReactedEmoji, MAX_REACTION_STATE_EMOJI>::new(vec![emoji("👍", 1); 21])
                .is_err()
        );
        let empty = set(Vec::new());
        assert_eq!(encode_canonical_body(&empty).unwrap(), vec![1, 0]);
    }

    #[test]
    fn the_greater_revision_then_device_wins() {
        let low = state().unsigned;
        let mut high = low.clone();
        high.revision += 1;
        assert!(high.order() > low.order());
        let mut tie = low.clone();
        tie.device_id = DeviceId::from_bytes([9; 32]);
        assert!(tie.order() > low.order());
    }
}
