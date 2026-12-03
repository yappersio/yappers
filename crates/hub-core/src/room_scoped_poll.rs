//! Polls in a Space or group channel: one signed definition, one signed
//! latest-state vote per (target message, voter), and one signed early end.
//!
//! A poll's fallback line is an ordinary channel message carrying the even
//! poll marker in its extension region ([`crate::channel_message_payload`]).
//! The definition and each vote seal their payload under the target message's
//! epoch key: a reader that may show the message holds that key, so neither
//! record names an epoch. The author's device signs the definition and the
//! end; a voter's device signs each of its votes. Of two votes of one key the
//! greater `(revision, device_id)` wins, never a clock, exactly as reaction
//! states order. An empty choice set withdraws the vote and stays while the
//! message does.
//!
//! These carriers check shape only: a decoded state proves nothing about its
//! signature, its author's or voter's standing, or its target.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion,
        encode_canonical_body, extensions, private,
    },
    direct_message::{
        DirectMessagePollError, POLL_CHOICE_BITS, POLL_OPTION_BYTES, POLL_OPTIONS,
        POLL_QUESTION_BYTES, PollChoices, PollExt, PollOptions, PollQuestion,
        validate_poll_options, validate_poll_question,
    },
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{MAX_EXTENSION_ENTRIES, SMALL_EXTENSION_BYTES},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::{Ed25519Signature, WireVersion},
};

/// The XChaCha20-Poly1305 nonce of a sealed poll body.
pub const POLL_SEAL_NONCE_BYTES: usize = 24;

/// The AEAD tag a sealed poll body carries after its plaintext.
pub const POLL_SEAL_TAG_BYTES: usize = 16;

/// Exact maximum canonical [`PollDefinitionPayload`] without its extension
/// region: `1 + (2 + 1,200) + 1 + 10 * (2 + 320) + 1 + 1 + (1 + 10) = 4,437`.
pub const POLL_DEFINITION_PAYLOAD_CORE_BYTES: usize =
    1 + (2 + POLL_QUESTION_BYTES) + 1 + POLL_OPTIONS * (2 + POLL_OPTION_BYTES) + 1 + 1 + (1 + 10);

/// [`PollDefinitionPayload`]'s ceiling.
pub const POLL_DEFINITION_PAYLOAD_BYTES: usize =
    POLL_DEFINITION_PAYLOAD_CORE_BYTES + SMALL_EXTENSION_BYTES;

const _: () = assert!(
    POLL_DEFINITION_PAYLOAD_CORE_BYTES == 4_437 && POLL_DEFINITION_PAYLOAD_BYTES == 4_693,
    "a poll definition payload's stated wire bounds"
);

/// The most ciphertext bytes a sealed definition carries: its payload and tag.
pub const POLL_DEFINITION_CIPHERTEXT_BYTES: usize =
    POLL_DEFINITION_PAYLOAD_BYTES + POLL_SEAL_TAG_BYTES;

/// What a poll definition seals: the question, options and settings, with no
/// target because the state names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollDefinitionPayload {
    pub version: WireVersion,
    pub question: PollQuestion,
    pub options: PollOptions,
    pub multiple: bool,
    pub show_voters: bool,
    /// An absolute millisecond time on the author's clock, or no scheduled end.
    pub ends_at_ms: Option<u64>,
    pub ext: PollExt,
}

impl PollDefinitionPayload {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedPollShapeError::VersionMismatch);
        }
        validate_poll_question(&self.question)
            .map_err(|_| RoomScopedPollShapeError::InvalidDefinition)?;
        validate_poll_options(&self.options)
            .map_err(|_| RoomScopedPollShapeError::InvalidDefinition)?;
        if self.ends_at_ms == Some(0) {
            return Err(RoomScopedPollShapeError::InvalidDefinition);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(RoomScopedPollShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

impl private::Sealed for PollDefinitionPayload {}
impl CanonicalBody for PollDefinitionPayload {
    const BODY_NAME: &'static str = "room-scoped-poll-definition-payload-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = POLL_DEFINITION_PAYLOAD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid poll definition payload"))
    }
}

/// A poll definition sealed under its target message's epoch key
/// (`hub_crypto::seal_poll_definition`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedPollDefinition {
    pub nonce: [u8; POLL_SEAL_NONCE_BYTES],
    pub ciphertext: BoundedBytes<POLL_DEFINITION_CIPHERTEXT_BYTES>,
}

extensions! {
    /// A poll definition state's extension region. Every field a later build
    /// adds takes an even, ignorable number.
    pub struct PollDefinitionStateExt {}
}

/// What a poll author's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollDefinitionStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    /// The create operation of the fallback message this poll belongs to.
    pub target_create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    /// The author's membership incarnation the state was made under.
    pub membership_operation_id: RoomOperationId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub sealed: SealedPollDefinition,
    pub ext: PollDefinitionStateExt,
}

impl RoomScopedPollDefinitionStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        validate_state_header(
            self.version,
            &PollStateHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target: self.target_create_operation_id,
                actor: self.author_account_id,
                membership: self.membership_operation_id,
                device_id: self.device_id,
                device_generation: self.device_generation,
            },
        )?;
        if self.sealed.ciphertext.len() < POLL_SEAL_TAG_BYTES + 2 {
            return Err(RoomScopedPollShapeError::InvalidSealedBody);
        }
        validate_state_ext(&self.ext)?;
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

    /// The bytes its sealed definition authenticates.
    #[must_use]
    pub fn seal_aad(&self) -> Vec<u8> {
        definition_seal_aad(
            &PollDefinitionSealHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target_create_operation_id: self.target_create_operation_id,
                author_account_id: self.author_account_id,
            },
            self.device_id,
            self.device_generation,
        )
    }
}

/// The key a definition's seal derives from, beside the target's epoch key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollDefinitionSealHeader {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
}

impl PollDefinitionSealHeader {
    /// The 128 bytes the definition's key derives from.
    #[must_use]
    pub fn key_material(&self) -> [u8; 128] {
        let mut out = [0_u8; 128];
        out[..32].copy_from_slice(self.room_id.as_bytes());
        out[32..64].copy_from_slice(self.channel_id.as_bytes());
        out[64..96].copy_from_slice(self.target_create_operation_id.as_bytes());
        out[96..].copy_from_slice(self.author_account_id.as_bytes());
        out
    }
}

/// [`RoomScopedPollDefinitionStateUnsigned::seal_aad`] before the state exists.
#[must_use]
pub fn definition_seal_aad(
    header: &PollDefinitionSealHeader,
    device_id: DeviceId,
    device_generation: u32,
) -> Vec<u8> {
    let mut aad = b"hub.room-scoped-poll-definition.v1".to_vec();
    aad.extend_from_slice(&header.key_material());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&device_generation.to_be_bytes());
    aad
}

/// A poll definition with its author's device signature under
/// `SignatureDomain::RoomScopedPollDefinitionState`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollDefinitionState {
    pub version: WireVersion,
    pub unsigned: RoomScopedPollDefinitionStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomScopedPollDefinitionState {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedPollShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedPollShapeError::ZeroSignature);
        }
        Ok(())
    }

    /// BLAKE3 of the canonical signed bytes: the id every device uses to pick
    /// the smallest of several valid definitions for one target.
    pub fn state_id(&self) -> Result<[u8; 32], CanonicalWireError> {
        Ok(*blake3::hash(&encode_canonical_body(self)?).as_bytes())
    }
}

/// Exact maximum canonical [`RoomScopedPollDefinitionStateUnsigned`]. The
/// design's own bound counts ten bytes more than the exact encoding, so this
/// constant keeps the stated wire bound.
pub const ROOM_SCOPED_POLL_DEFINITION_UNSIGNED_BYTES: usize = 5_199;

/// Exact maximum canonical [`RoomScopedPollDefinitionState`].
pub const ROOM_SCOPED_POLL_DEFINITION_BYTES: usize =
    1 + ROOM_SCOPED_POLL_DEFINITION_UNSIGNED_BYTES + 64;

/// Exact maximum canonical [`PollVotePayload`]: `1 + 2 + 256 = 259`.
pub const POLL_VOTE_PAYLOAD_BYTES: usize = 1 + 2 + SMALL_EXTENSION_BYTES;

/// The most ciphertext bytes a sealed vote carries: its payload and tag.
pub const POLL_VOTE_CIPHERTEXT_BYTES: usize = POLL_VOTE_PAYLOAD_BYTES + POLL_SEAL_TAG_BYTES;

/// What a vote seals: the voter's whole current choice set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PollVotePayload {
    pub version: WireVersion,
    pub choices: PollChoices,
    pub ext: PollVoteExt,
}

impl PollVotePayload {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedPollShapeError::VersionMismatch);
        }
        if self.choices & !POLL_CHOICE_BITS != 0 {
            return Err(RoomScopedPollShapeError::InvalidChoices);
        }
        if self.ext.encoded_len() > SMALL_EXTENSION_BYTES
            || self.ext.entries() > MAX_EXTENSION_ENTRIES
        {
            return Err(RoomScopedPollShapeError::ExtensionTooLarge);
        }
        Ok(())
    }
}

impl private::Sealed for PollVotePayload {}
impl CanonicalBody for PollVotePayload {
    const BODY_NAME: &'static str = "room-scoped-poll-vote-payload-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = POLL_VOTE_PAYLOAD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid poll vote payload"))
    }
}

extensions! {
    /// A poll vote payload's extension region. Every field a later build adds
    /// takes an even, ignorable number.
    pub struct PollVoteExt {}
}

/// A vote sealed under its target message's epoch key
/// (`hub_crypto::seal_poll_vote`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedPollVote {
    pub nonce: [u8; POLL_SEAL_NONCE_BYTES],
    pub ciphertext: BoundedBytes<POLL_VOTE_CIPHERTEXT_BYTES>,
}

extensions! {
    /// A poll vote state's extension region. Every field a later build adds
    /// takes an even, ignorable number.
    pub struct PollVoteStateExt {}
}

/// What a voter's device signs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollVoteStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub voter_account_id: AccountId,
    /// The voter's membership incarnation the state was made under.
    pub membership_operation_id: RoomOperationId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    /// One more than the greatest revision of this key its device had seen.
    pub revision: u64,
    /// The voter's signed time: compared with the poll's effective end.
    pub voted_at_ms: u64,
    pub sealed: SealedPollVote,
    pub ext: PollVoteStateExt,
}

impl RoomScopedPollVoteStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        validate_state_header(
            self.version,
            &PollStateHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target: self.target_create_operation_id,
                actor: self.voter_account_id,
                membership: self.membership_operation_id,
                device_id: self.device_id,
                device_generation: self.device_generation,
            },
        )?;
        if self.revision == 0 || self.voted_at_ms == 0 {
            return Err(RoomScopedPollShapeError::ZeroRevision);
        }
        if self.sealed.ciphertext.len() < POLL_SEAL_TAG_BYTES + 2 {
            return Err(RoomScopedPollShapeError::InvalidSealedBody);
        }
        validate_state_ext(&self.ext)?;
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

    /// The bytes its sealed vote authenticates: every clear field the seal
    /// binds the vote to.
    #[must_use]
    pub fn seal_aad(&self) -> Vec<u8> {
        vote_seal_aad(
            &PollVoteSealHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target_create_operation_id: self.target_create_operation_id,
                voter_account_id: self.voter_account_id,
            },
            self.device_id,
            self.device_generation,
            self.revision,
            self.voted_at_ms,
        )
    }
}

/// The key a vote's seal derives from, beside the target's epoch key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollVoteSealHeader {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub voter_account_id: AccountId,
}

impl PollVoteSealHeader {
    /// The 128 bytes the vote's key derives from.
    #[must_use]
    pub fn key_material(&self) -> [u8; 128] {
        let mut out = [0_u8; 128];
        out[..32].copy_from_slice(self.room_id.as_bytes());
        out[32..64].copy_from_slice(self.channel_id.as_bytes());
        out[64..96].copy_from_slice(self.target_create_operation_id.as_bytes());
        out[96..].copy_from_slice(self.voter_account_id.as_bytes());
        out
    }
}

/// [`RoomScopedPollVoteStateUnsigned::seal_aad`] before the state exists.
#[must_use]
pub fn vote_seal_aad(
    header: &PollVoteSealHeader,
    device_id: DeviceId,
    device_generation: u32,
    revision: u64,
    voted_at_ms: u64,
) -> Vec<u8> {
    let mut aad = b"hub.room-scoped-poll-vote.v1".to_vec();
    aad.extend_from_slice(&header.key_material());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(&device_generation.to_be_bytes());
    aad.extend_from_slice(&revision.to_be_bytes());
    aad.extend_from_slice(&voted_at_ms.to_be_bytes());
    aad
}

/// A poll vote with its voter's device signature under
/// `SignatureDomain::RoomScopedPollVoteState`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollVoteState {
    pub version: WireVersion,
    pub unsigned: RoomScopedPollVoteStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomScopedPollVoteState {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedPollShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedPollShapeError::ZeroSignature);
        }
        Ok(())
    }
}

/// Exact maximum canonical [`RoomScopedPollVoteStateUnsigned`].
pub const ROOM_SCOPED_POLL_VOTE_UNSIGNED_BYTES: usize = 1
    + 6 * 32
    + 5
    + 10
    + 10
    + POLL_SEAL_NONCE_BYTES
    + 2
    + POLL_VOTE_CIPHERTEXT_BYTES
    + SMALL_EXTENSION_BYTES;

/// Exact maximum canonical [`RoomScopedPollVoteState`].
pub const ROOM_SCOPED_POLL_VOTE_BYTES: usize = 1 + ROOM_SCOPED_POLL_VOTE_UNSIGNED_BYTES + 64;

const _: () = assert!(
    ROOM_SCOPED_POLL_VOTE_UNSIGNED_BYTES == 775 && ROOM_SCOPED_POLL_VOTE_BYTES == 840,
    "a poll vote state's stated wire bounds"
);

extensions! {
    /// A poll end state's extension region. Every field a later build adds
    /// takes an even, ignorable number.
    pub struct PollEndStateExt {}
}

/// What a poll author's device signs to close the poll early. Not sealed: the
/// end time is public to readers, and the signature is what matters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollEndStateUnsigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub target_create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    /// The author's membership incarnation the state was made under.
    pub membership_operation_id: RoomOperationId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub ended_at_ms: u64,
    pub ext: PollEndStateExt,
}

impl RoomScopedPollEndStateUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        validate_state_header(
            self.version,
            &PollStateHeader {
                room_id: self.room_id,
                channel_id: self.channel_id,
                target: self.target_create_operation_id,
                actor: self.author_account_id,
                membership: self.membership_operation_id,
                device_id: self.device_id,
                device_generation: self.device_generation,
            },
        )?;
        if self.ended_at_ms == 0 {
            return Err(RoomScopedPollShapeError::InvalidEnd);
        }
        validate_state_ext(&self.ext)?;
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
}

/// A poll end with its author's device signature under
/// `SignatureDomain::RoomScopedPollEndState`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollEndState {
    pub version: WireVersion,
    pub unsigned: RoomScopedPollEndStateUnsigned,
    pub device_signature: Ed25519Signature,
}

impl RoomScopedPollEndState {
    pub fn validate_shape(&self) -> Result<(), RoomScopedPollShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedPollShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedPollShapeError::ZeroSignature);
        }
        Ok(())
    }
}

/// Exact maximum canonical [`RoomScopedPollEndStateUnsigned`].
pub const ROOM_SCOPED_POLL_END_UNSIGNED_BYTES: usize = 1 + 6 * 32 + 5 + 10 + SMALL_EXTENSION_BYTES;

/// Exact maximum canonical [`RoomScopedPollEndState`].
pub const ROOM_SCOPED_POLL_END_BYTES: usize = 1 + ROOM_SCOPED_POLL_END_UNSIGNED_BYTES + 64;

const _: () = assert!(
    ROOM_SCOPED_POLL_END_UNSIGNED_BYTES == 464 && ROOM_SCOPED_POLL_END_BYTES == 529,
    "a poll end state's stated wire bounds"
);

fn validate_state_header(
    version: WireVersion,
    header: &PollStateHeader,
) -> Result<(), RoomScopedPollShapeError> {
    if version.code() != WireVersion::new().code() {
        return Err(RoomScopedPollShapeError::VersionMismatch);
    }
    if [
        header.room_id.as_bytes(),
        header.channel_id.as_bytes(),
        header.target.as_bytes(),
        header.actor.as_bytes(),
        header.membership.as_bytes(),
        header.device_id.as_bytes(),
    ]
    .iter()
    .any(|id| all_zero(id.as_slice()))
    {
        return Err(RoomScopedPollShapeError::ZeroSelector);
    }
    if header.device_generation == 0 {
        return Err(RoomScopedPollShapeError::ZeroRevision);
    }
    Ok(())
}

/// The clear selectors every poll state shares, checked by
/// [`validate_state_header`].
struct PollStateHeader {
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: RoomOperationId,
    actor: AccountId,
    membership: RoomOperationId,
    device_id: DeviceId,
    device_generation: u32,
}

fn validate_state_ext(ext: &dyn ExtensionRegion) -> Result<(), RoomScopedPollShapeError> {
    if ext.encoded_len() > SMALL_EXTENSION_BYTES || ext.entries() > MAX_EXTENSION_ENTRIES {
        return Err(RoomScopedPollShapeError::ExtensionTooLarge);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl private::Sealed for RoomScopedPollDefinitionStateUnsigned {}
impl CanonicalBody for RoomScopedPollDefinitionStateUnsigned {
    const BODY_NAME: &'static str = "room-scoped-poll-definition-state-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_DEFINITION_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid room scoped poll definition state"))
    }
}

impl private::Sealed for RoomScopedPollDefinitionState {}
impl CanonicalBody for RoomScopedPollDefinitionState {
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }
    const BODY_NAME: &'static str = "room-scoped-poll-definition-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_DEFINITION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape().map_err(|_| {
            CanonicalShapeError::new("invalid signed room scoped poll definition state")
        })
    }
}

impl private::Sealed for RoomScopedPollVoteStateUnsigned {}
impl CanonicalBody for RoomScopedPollVoteStateUnsigned {
    const BODY_NAME: &'static str = "room-scoped-poll-vote-state-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_VOTE_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid room scoped poll vote state"))
    }
}

impl private::Sealed for RoomScopedPollVoteState {}
impl CanonicalBody for RoomScopedPollVoteState {
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }
    const BODY_NAME: &'static str = "room-scoped-poll-vote-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_VOTE_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid signed room scoped poll vote state"))
    }
}

impl private::Sealed for RoomScopedPollEndStateUnsigned {}
impl CanonicalBody for RoomScopedPollEndStateUnsigned {
    const BODY_NAME: &'static str = "room-scoped-poll-end-state-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_END_UNSIGNED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid room scoped poll end state"))
    }
}

impl private::Sealed for RoomScopedPollEndState {}
impl CanonicalBody for RoomScopedPollEndState {
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }
    const BODY_NAME: &'static str = "room-scoped-poll-end-state-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_POLL_END_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid signed room scoped poll end state"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomScopedPollShapeError {
    #[error("poll state version does not match the current wire version")]
    VersionMismatch,
    #[error("poll state ids must not be zero")]
    ZeroSelector,
    #[error("poll state generation and revision must be nonzero")]
    ZeroRevision,
    #[error("poll state sealed body is too short")]
    InvalidSealedBody,
    #[error("poll definition payload is invalid")]
    InvalidDefinition,
    #[error("poll vote sets a choice bit past the largest poll")]
    InvalidChoices,
    #[error("poll end time must be nonzero")]
    InvalidEnd,
    #[error("poll state extension region is over its caps")]
    ExtensionTooLarge,
    #[error("poll state device signature must not be zero")]
    ZeroSignature,
}

impl From<DirectMessagePollError> for RoomScopedPollShapeError {
    fn from(_: DirectMessagePollError) -> Self {
        Self::InvalidDefinition
    }
}

/// One poll choice as a count, for holders that keep a `u16` bitset.
#[must_use]
pub const fn choices_has(choices: PollChoices, option: usize) -> bool {
    option < POLL_OPTIONS && choices & (1 << option) != 0
}

/// The number of options a set of choices selects.
#[must_use]
pub const fn choices_count(choices: PollChoices) -> u32 {
    choices.count_ones()
}
