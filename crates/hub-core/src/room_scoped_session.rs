//! Canonical carriers for one authenticated scoped room session (ADR 0055
//! "Scoped room session carriers"): ALPN `/hub/room-scoped/1`, the
//! Hello/Proof/Ready handshake, and the post-handshake `RoomScopedFrame`.
//!
//! Shape and bounds only. No session driver, transport binding, live-push
//! scheduling, anti-entropy or admission exists here; a decoded frame proves
//! nothing about signature, current permission, causal closure or accepted
//! membership. This mirrors the non-claims `room_scoped_support_fetch`
//! already states for its own request/response carriers, which this module
//! wraps unmodified as two of its frame tags.
//!
//! ADR 0055 plan slice M11b (owner decision 36) adds the frames live fan-out
//! and digest anti-entropy travel in: an eager push, an announcement, a graft
//! and a prune for one topic's PlumTree (`hub_net::room_gossip`), and one
//! heads digest per Space or channel. A topic is a Space's governance scope,
//! or one channel's authority scope with its writer lanes, named by that
//! scope's id ([`derive_room_scoped_gossip_topic`]). These are carriers too:
//! a push proves that its operations belong to its topic, never that either
//! peer may read the topic or that the operations were admitted.
//!
//! Plan milestone M12 (ADR 0055 owner decision 43) adds voice presence on a
//! voice channel's topic: a frame of device-signed voice states
//! ([`crate::voice_state`]) and a request for the states a peer holds. A
//! decoded frame proves that its states are well formed and belong to the
//! topic, never that they are signed, current or from a participant who may
//! join the channel.
//!
//! Plan slice M07e1 (ADR 0055 owner decision 57) adds the delivery evidence
//! frame `OpsAdmitted`: the ids of operations of one writer lane its sender
//! admitted from a push. A decoded frame proves that the lane and ids are
//! well formed, never that the sender holds any of them.
//!
//! Plan slice S44a (ADR 0055 owner decisions 77, 78 and 82) adds online
//! presence on a Space's governance topic -- a frame of device-signed
//! presence states ([`crate::presence_state`]) and a request for the states
//! a peer holds -- and typing on a channel's topic, one device-signed typing
//! signal ([`crate::typing_signal`]) per frame. A decoded frame proves that
//! its states or signal are well formed and belong to the topic, never that
//! they are signed, current or from a member who may send them.
//!
//! Plan slice S47b (ADR 0039) adds member display names on a Space's
//! governance topic: a frame of device-signed redacted member profile cards
//! ([`crate::room_member_profile_card`]) and a request for the cards a peer
//! holds. A decoded frame proves that its cards are well formed and belong
//! to the topic, never that they are signed or from a member.
//!
//! P-PRESENCE-SCALE adds, on a Space's governance topic: presence states on
//! the Space's own presence gossip tree (a push, an announcement, a graft and
//! a prune, apart from the operation tree of the same topic), a paged
//! presence request and its end, a presence query for named accounts and its
//! answer, the channel a device views, and a request for the cards of named
//! accounts newer than the asker holds; on a channel's topic, a request for
//! its viewers and their answer, and a notice that an operation mentions the
//! receiver. A decoded frame proves its shape alone.
//!
//! ADR 0055 plan slice S46g (the S46 design's section 6.1) adds the streaming
//! topic pull: a request for one window of a topic's operations above the
//! requester's chain tips -- its authority part, its writer lanes, both, or
//! the channel objects of named publications -- and the end of each window.
//! A decoded request proves that its tips, window and ranges are well
//! formed, never that the requester may read the topic or holds the chains
//! it names.
//!
//! Owner decision R-FRIEND-1 (2026-10-06) takes the friend code out of member
//! cards and adds a request for the session's peer's friend invite and its
//! answer. A decoded answer proves only that it carries at most a friend
//! invite's worth of bytes.

use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_object::ChannelObjectCommitment,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        WireBody, encode_canonical_body, extensions, private,
    },
    content::{CONTENT_CONTAINER_PREFIX_BYTES, CONTENT_MAX_CIPHERTEXT_BYTES},
    governance::GovernanceEnvelope,
    governance_checkpoint::{
        CHECKPOINT_PAGE_BYTES, CheckpointList, MAX_CHECKPOINT_PROOF_DEPTH,
        SignedCheckpointAttestation, checkpoint_page_entries,
    },
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, ContentId, DeviceId, ManifestId,
        RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    limits::{
        CHECKPOINT_ATTESTATIONS_KEPT, CHECKPOINT_STUB_DETAILS_PER_PAGE, QR_HUB_CARD_PAYLOAD_BYTES,
        ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES, ROOM_SCOPED_JOIN_LINK_NOTE_BYTES,
        ROOM_SCOPED_JOIN_LINK_NOTE_CHARS, ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS,
        ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES, ROOM_SCOPED_SESSION_CONTROL_TTL_MS,
        ROOM_SCOPED_SESSION_FRAME_BYTES, ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES,
        ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS, ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND,
        ROOM_SCOPED_SESSION_HEADS_PER_PAGE, ROOM_SCOPED_SESSION_HELLO_BYTES,
        ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES, ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS,
        ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES, ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED,
        ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS, ROOM_SCOPED_SESSION_NOT_HELD_CHAINS,
        ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES, ROOM_SCOPED_SESSION_OBJECT_FETCH_IDS,
        ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH,
        ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS, ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS,
        ROOM_SCOPED_SESSION_PRESENCE_STATES, ROOM_SCOPED_SESSION_PROOF_BYTES,
        ROOM_SCOPED_SESSION_REQUESTED_SCOPES, ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS,
        ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW, ROOM_SCOPED_SESSION_TRANSCRIPT_BYTES,
        ROOM_SCOPED_SESSION_VIEWERS, ROOM_SCOPED_SESSION_VOICE_STATES,
        ROOM_SCOPED_SESSION_WANT_OPERATIONS,
    },
    manifest_authority::ManifestAuthorityCommitment,
    message::MessageType,
    presence_state::SignedPresenceState,
    room_join_link::{
        RoomJoinLinkProof, RoomJoinLinkWork, RoomJoinLinkWorkAsk, SignedRoomJoinLinkRequest,
    },
    room_member_profile_card::RoomMemberProfileCard,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_reaction::{ROOM_SCOPED_REACTION_STATE_BYTES, RoomScopedReactionState},
    room_scoped_support_fetch::{
        RoomScopedSupportFetchError, RoomScopedSupportFetchRequest, RoomScopedSupportFetchResponse,
    },
    room_target_join::SignedRoomTargetJoinRequest,
    space_blob_get::{SpaceBlobChunkRanges, validate_chunk_ranges},
    typing_signal::SignedTypingSignal,
    voice_state::SignedVoiceState,
    wire::{
        Ed25519PublicKey, Ed25519Signature, RoomScopedAttachmentPermitNonce,
        RoomScopedSessionExporterBinding, RoomScopedSessionNonce,
        RoomScopedSessionTranscriptDigest, WireVersion,
    },
};

/// See how other ALPNs are declared (`crate::ALPN_*`); this re-exports the
/// same value under the name the implementation plan uses.
pub use crate::ALPN_ROOM_SCOPED_SESSION as ROOM_SCOPED_SESSION_ALPN;

pub type RoomScopedSessionScopes =
    BoundedVec<RoomScopeIdBody, ROOM_SCOPED_SESSION_REQUESTED_SCOPES>;
pub type RoomScopedHeadsList = BoundedVec<RoomOperationId, ROOM_SCOPED_SESSION_HEADS_PER_PAGE>;
pub type RoomScopedOpsList =
    BoundedVec<SignedRoomScopedOperation, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS>;
pub type RoomScopedObjectBatch =
    BoundedVec<RoomScopedObjectPush, ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH>;
pub type RoomScopedWantOpsList = BoundedVec<RoomOperationId, ROOM_SCOPED_SESSION_WANT_OPERATIONS>;
/// Plan slice M07e1: the operation ids one [`RoomScopedFrameKind::OpsAdmitted`]
/// names.
pub type RoomScopedAdmittedOpsList =
    BoundedVec<RoomOperationId, ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS>;
pub type RoomScopedObjectFetchList = BoundedVec<ContentId, ROOM_SCOPED_SESSION_OBJECT_FETCH_IDS>;
/// P-KEY-BUNDLE: the part indexes one [`RoomScopedFrameKind::KeyBundleFetch`] asks for.
pub type RoomScopedKeyBundleParts = BoundedVec<u16, ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS>;
/// P-KEY-BUNDLE: one key bundle part's bytes, as [`RoomScopedFrameKind::KeyBundlePart`] carries
/// them.
pub type RoomScopedKeyBundlePartBytes = BoundedBytes<ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES>;
/// R-FRIEND-1: the canonical HubCard bytes a
/// [`RoomScopedFrameKind::MemberInviteResponse`] carries, at most what a friend
/// invite holds.
pub type RoomScopedMemberInviteCard = BoundedBytes<QR_HUB_CARD_PAYLOAD_BYTES>;
/// P-SPACE-CHECKPOINTS section 6: the attestations one
/// [`RoomScopedFrameKind::CheckpointAttestations`] carries.
pub type RoomScopedCheckpointAttestations =
    BoundedVec<SignedCheckpointAttestation, CHECKPOINT_ATTESTATIONS_KEPT>;
/// One bounded page of the G11 peer account-authority exchange (see
/// `AuthorityPage` on [`RoomScopedFrameKind`]).
pub type RoomScopedAuthorityEnvelopes =
    BoundedVec<GovernanceEnvelope, ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES>;
/// ADR 0055 plan slice S25b2, owner decision 23: a join-link requester's
/// bounded, self-asserted display name -- see [`RoomScopedFrameKind::JoinLinkRequest`].
/// Bytes alone are bounded here; [`RoomScopedFrameKind::validate_shape`] additionally
/// requires it nonempty with no control characters, the same split
/// `RoomSpaceCreatedAction`'s own `name` field already uses.
pub type RoomScopedJoinLinkDisplayName = BoundedString<ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES>;
/// A join-link requester's optional, self-asserted note to whoever decides the request -- see
/// [`RoomScopedFrameKind::JoinLinkRequest`]. Bytes alone are bounded here;
/// [`RoomScopedFrameKind::validate_shape`] additionally requires it nonempty, trimmed, at most
/// [`ROOM_SCOPED_JOIN_LINK_NOTE_CHARS`] characters and free of control characters other than a
/// line break.
pub type RoomScopedJoinLinkNote = BoundedString<ROOM_SCOPED_JOIN_LINK_NOTE_BYTES>;

extensions! {
    /// A [`RoomScopedFrameKind::JoinLinkRequest`]'s extension region (P-FORWARD-COMPAT).
    pub struct JoinLinkRequestExt {
        /// The requester's note, ignorable: an older issuer shows the request without it.
        2 => note: RoomScopedJoinLinkNote,
        /// 6e E1: the requester's proof that it holds the key of the link it dialed through,
        /// critical: a device that cannot check it must not treat the request as a link join.
        5 => proof: RoomJoinLinkProof,
        /// 6e E2: the proof of work the link device asked for, ignorable: a device that asks
        /// none has no use for it.
        6 => work: RoomJoinLinkWork,
        /// TH-36: the request as the requester's device signed it, critical: a link device
        /// stores, and every device holding `invite` relays, only a signed request.
        7 => request: Box<SignedRoomJoinLinkRequest>,
        /// #35: when the requester first asked, ignorable: a requester waiting on its request
        /// asks again with it, and a link device holding a denial of that first request answers
        /// it refused instead of storing the request anew. A device that knows it not stores it.
        8 => pending_since_ms: u64,
    }
}

/// 6e E1 (R-SPACE-3): one join request a device holding `invite` stored,
/// relayed to the other devices that may decide it -- see
/// [`RoomScopedFrameKind::JoinRequestRelay`]. TH-36: `request` is the request
/// exactly as its requester's device signed it, with that device's
/// root-signed authorization, so a receiver checks the requester's own
/// words, never the relaying member's. `denied` relays a denial: a receiver
/// drops its own copy of the request, unless it holds a newer one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedRelayedJoinRequest {
    pub request: SignedRoomJoinLinkRequest,
    pub denied: bool,
}

impl RoomScopedRelayedJoinRequest {
    /// The account that asked.
    #[must_use]
    pub const fn requester_account_id(&self) -> AccountId {
        self.request.statement.requester_account_id
    }
}

/// The requests one [`RoomScopedFrameKind::JoinRequestRelay`] carries,
/// strictly ascending by account.
pub type RoomScopedRelayedJoinRequests =
    BoundedVec<RoomScopedRelayedJoinRequest, ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES>;

/// P-RANGED-HISTORY D3: one writer-lane chain the responder of a `WantOps`
/// holds only from a floor above what was asked: nothing of the chain below
/// `held_from` is held there, so the asker turns to another peer for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedNotHeld {
    pub lane_scope: RoomScopeId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub held_from: u64,
}

/// The chains an `OpsPush` names not held below a floor, ascending by chain.
pub type RoomScopedNotHeldChains =
    BoundedVec<RoomScopedNotHeld, ROOM_SCOPED_SESSION_NOT_HELD_CHAINS>;

extensions! {
    /// An [`RoomScopedFrameKind::OpsPush`]'s extension region (P-RANGED-HISTORY D3).
    pub struct OpsPushExt {
        /// The asked chains the responder holds only from a floor, ignorable: an older asker
        /// stops at what it got.
        2 => not_held_below: RoomScopedNotHeldChains,
        /// B2 opening evidence. Even field 4 is ignorable by old peers.
        4 => opening_catalog: RoomScopedOpeningCatalogPage,
        /// Confirms the peer's entire catalog round was matched or pulled locally.
        6 => opening_complete: RoomScopedAuthorityRequestNonce,
    }
}

/// Reuses the hello's eight-scope page bound and the admitted-op batch's
/// 64-page bound. Pages are empty OpsPush carriers within the frozen 638-byte
/// region ceiling, never combined with a full not-held list.
pub const ROOM_SCOPED_OPENING_PAGE_ENTRIES: usize = ROOM_SCOPED_SESSION_REQUESTED_SCOPES;
pub const ROOM_SCOPED_OPENING_MAX_PAGES: usize = ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS;
pub const ROOM_SCOPED_OPENING_MAX_TOPICS: usize =
    ROOM_SCOPED_OPENING_PAGE_ENTRIES * ROOM_SCOPED_OPENING_MAX_PAGES;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOpeningEntry {
    pub topic: RoomScopeId,
    pub digest: RoomScopedHeadsDigest,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedOpeningCatalogPage {
    pub round: RoomScopedAuthorityRequestNonce,
    pub page: u16,
    pub last: bool,
    pub entries: BoundedVec<RoomScopedOpeningEntry, ROOM_SCOPED_OPENING_PAGE_ENTRIES>,
}
impl RoomScopedOpeningCatalogPage {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if all_zero(self.round.as_bytes())
            || usize::from(self.page) >= ROOM_SCOPED_OPENING_MAX_PAGES
            || (!self.last && self.entries.len() != ROOM_SCOPED_OPENING_PAGE_ENTRIES)
            || self
                .entries
                .as_slice()
                .iter()
                .any(|entry| all_zero(entry.topic.as_bytes()))
            || self
                .entries
                .as_slice()
                .windows(2)
                .any(|pair| pair[0].topic >= pair[1].topic)
        {
            return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
        }
        Ok(())
    }
}

/// One detached-object push: a commitment plus its exact inline ciphertext.
/// Up to 16 KiB per owner decision item 10 ("the author grants keys to every
/// current authorized device"); this carrier proves neither authority to
/// publish nor that any device actually holds the matching content key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedObjectPush {
    pub commitment: ChannelObjectCommitment,
    pub ciphertext: BoundedBytes<ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES>,
}

impl RoomScopedObjectPush {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        self.commitment
            .validate_shape()
            .map_err(|_| RoomScopedSessionShapeError::InvalidObject)?;
        if self.ciphertext.len() as u64 != self.commitment.binding.ciphertext_bytes {
            return Err(RoomScopedSessionShapeError::ObjectCiphertextLengthMismatch);
        }
        Ok(())
    }
}

/// Handshake role; each side binds its own signature domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedSessionRole(u16);

impl RoomScopedSessionRole {
    pub const INITIATOR: Self = Self(1);
    pub const RESPONDER: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedSessionShapeError> {
        match code {
            1 => Ok(Self::INITIATOR),
            2 => Ok(Self::RESPONDER),
            _ => Err(RoomScopedSessionShapeError::UnknownRole),
        }
    }
}

impl Serialize for RoomScopedSessionRole {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedSessionRole {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// Closed session-close registry. `6` is reserved and unassigned; `BUSY`
/// stays numerically aligned with `RoomScopedSupportFetchRefusal::BUSY`
/// (owner decisions items 7 and 12).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedCloseCode(u16);

impl RoomScopedCloseCode {
    pub const DONE: Self = Self(1);
    pub const UNAUTHORIZED: Self = Self(2);
    pub const LIMIT: Self = Self(3);
    pub const PROTOCOL: Self = Self(4);
    pub const VERSION: Self = Self(5);
    pub const BUSY: Self = Self(7);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedSessionShapeError> {
        match code {
            1 | 2 | 3 | 4 | 5 | 7 => Ok(Self(code)),
            _ => Err(RoomScopedSessionShapeError::UnknownCloseCode),
        }
    }
}

impl Serialize for RoomScopedCloseCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedCloseCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// Lower/upper bound for `Close`'s `retry_after_ms` when `code == BUSY`
/// (ADR 0055 owner decision item 12 / gap G14).
pub const ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS: std::ops::RangeInclusive<u32> = 250..=5_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHello {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub manifest_id: ManifestId,
    pub device_signing_public_key: Ed25519PublicKey,
    /// The scopes the sender wants to synchronize in this room session.
    /// Manifest authority itself is exchanged separately through the
    /// existing manifest-authority pages (owner decision "Authority
    /// exchange" -- G11), not embedded here.
    pub requested_scopes: RoomScopedSessionScopes,
    pub nonce: RoomScopedSessionNonce,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

impl RoomScopedHello {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        if all_zero(self.room_id.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroRoomId);
        }
        if all_zero(self.account_id.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroAccountId);
        }
        if all_zero(self.device_id.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroDeviceId);
        }
        if self.device_generation == 0 {
            return Err(RoomScopedSessionShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.manifest_id.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroManifestId);
        }
        if all_zero(self.device_signing_public_key.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroSigningKey);
        }
        if self.requested_scopes.is_empty()
            || self
                .requested_scopes
                .as_slice()
                .iter()
                .any(|scope| scope.validate_shape().is_err() || scope.room_id != self.room_id)
        {
            return Err(RoomScopedSessionShapeError::InvalidRequestedScopes);
        }
        if all_zero(self.nonce.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroNonce);
        }
        if self.issued_at_ms == 0
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms > ROOM_SCOPED_SESSION_CONTROL_TTL_MS
        {
            return Err(RoomScopedSessionShapeError::InvalidLifetime);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedTranscript {
    pub version: WireVersion,
    pub initiator: RoomScopedHello,
    pub responder: RoomScopedHello,
}

impl RoomScopedTranscript {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        self.initiator.validate_shape()?;
        self.responder.validate_shape()?;
        if self.initiator.room_id != self.responder.room_id {
            return Err(RoomScopedSessionShapeError::RoomMismatch);
        }
        if self.initiator.nonce == self.responder.nonce {
            return Err(RoomScopedSessionShapeError::NonceReuse);
        }
        if (
            self.initiator.account_id,
            self.initiator.device_id,
            self.initiator.device_generation,
        ) == (
            self.responder.account_id,
            self.responder.device_id,
            self.responder.device_generation,
        ) {
            return Err(RoomScopedSessionShapeError::DeviceReuse);
        }
        Ok(())
    }

    #[must_use]
    pub fn hello(&self, role: RoomScopedSessionRole) -> &RoomScopedHello {
        if role == RoomScopedSessionRole::INITIATOR {
            &self.initiator
        } else {
            &self.responder
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedProofUnsigned {
    pub version: WireVersion,
    pub role: RoomScopedSessionRole,
    pub transcript_digest: RoomScopedSessionTranscriptDigest,
    pub exporter_binding: RoomScopedSessionExporterBinding,
}

impl RoomScopedProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroTranscriptDigest);
        }
        if all_zero(self.exporter_binding.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroExporterBinding);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoomScopedProof {
    pub version: WireVersion,
    pub unsigned: RoomScopedProofUnsigned,
    pub device_signature: Ed25519Signature,
}

impl SignedRoomScopedProof {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroSignature);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReady {
    pub version: WireVersion,
    pub transcript_digest: RoomScopedSessionTranscriptDigest,
}

impl RoomScopedReady {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroTranscriptDigest);
        }
        Ok(())
    }
}

pub fn derive_room_scoped_session_transcript_digest(
    transcript: &RoomScopedTranscript,
) -> Result<RoomScopedSessionTranscriptDigest, CanonicalWireError> {
    let canonical = encode_canonical_body(transcript)?;
    Ok(RoomScopedSessionTranscriptDigest::from_bytes(
        blake3::derive_key("hub.room-scoped-session-transcript-digest.v1", &canonical),
    ))
}

/// TH-36: a join-link display name as a signed request carries it: nonempty, trimmed and
/// free of control characters (its bytes are bounded by its type).
#[must_use]
pub fn is_join_link_display_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.chars().any(char::is_control)
}

/// Whether `note` is a well-shaped [`RoomScopedJoinLinkNote`]: nonempty, already trimmed, within
/// both bounds, and free of control characters other than a line break. A caller trims a typed
/// note first and sends an empty one as none.
#[must_use]
pub fn is_join_link_note(note: &str) -> bool {
    !note.is_empty()
        && note.len() <= ROOM_SCOPED_JOIN_LINK_NOTE_BYTES
        && note.trim() == note
        && note.chars().count() <= ROOM_SCOPED_JOIN_LINK_NOTE_CHARS
        && note.chars().all(|c| c == '\n' || !c.is_control())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

fn validate_operation_id_selector(
    ids: &[RoomOperationId],
) -> Result<(), RoomScopedSessionShapeError> {
    if ids.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    if ids.iter().any(|id| all_zero(id.as_bytes())) || ids.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    Ok(())
}

fn validate_gossip_topic(topic: &RoomScopeId) -> Result<(), RoomScopedSessionShapeError> {
    if all_zero(topic.as_bytes()) {
        return Err(RoomScopedSessionShapeError::InvalidGossipTopic);
    }
    Ok(())
}

fn validate_gossip_round(round: u16) -> Result<(), RoomScopedSessionShapeError> {
    if round > ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND {
        return Err(RoomScopedSessionShapeError::InvalidGossipRound);
    }
    Ok(())
}

/// The same selector rules as [`validate_operation_id_selector`], applied to
/// the announced ids, plus a bounded round for each.
fn validate_gossip_announcements(
    announcements: &[RoomScopedGossipAnnouncement],
) -> Result<(), RoomScopedSessionShapeError> {
    if announcements.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    if announcements
        .iter()
        .any(|announcement| all_zero(announcement.operation_id.as_bytes()))
        || announcements
            .windows(2)
            .any(|pair| pair[0].operation_id >= pair[1].operation_id)
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    for announcement in announcements {
        validate_gossip_round(announcement.round)?;
    }
    Ok(())
}

/// Every pushed operation must pass integrity and belong to `topic`.
fn validate_gossip_push_entries(
    topic: &RoomScopeId,
    entries: &[RoomScopedGossipPushEntry],
) -> Result<(), RoomScopedSessionShapeError> {
    if entries.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptyGossipPush);
    }
    for entry in entries {
        validate_gossip_round(entry.round)?;
        let operation = &entry.operation;
        operation
            .validate_integrity()
            .map_err(|_| RoomScopedSessionShapeError::InvalidOperation)?;
        let operation_topic = derive_room_scoped_gossip_topic(&operation.unsigned.id_body.scope)
            .map_err(|_| RoomScopedSessionShapeError::InvalidOperation)?;
        if operation_topic != Some(*topic) {
            return Err(RoomScopedSessionShapeError::GossipTopicMismatch);
        }
    }
    Ok(())
}

/// Every voice state must be well formed and belong to `topic`, its channel's
/// topic, and the states run strictly ascending by account then device, so a
/// frame carries at most one state per participant device.
fn validate_voice_states(
    topic: &RoomScopeId,
    states: &[SignedVoiceState],
) -> Result<(), RoomScopedSessionShapeError> {
    if states.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptyVoiceStates);
    }
    for state in states {
        state
            .validate_shape()
            .map_err(|_| RoomScopedSessionShapeError::InvalidVoiceState)?;
        let state_topic = state
            .unsigned
            .topic()
            .map_err(|_| RoomScopedSessionShapeError::InvalidVoiceState)?;
        if state_topic != *topic {
            return Err(RoomScopedSessionShapeError::VoiceStateTopicMismatch);
        }
    }
    let ascending = states.windows(2).all(|pair| {
        let (first, second) = (&pair[0].unsigned, &pair[1].unsigned);
        (first.account_id, first.device_id) < (second.account_id, second.device_id)
    });
    if !ascending {
        return Err(RoomScopedSessionShapeError::InvalidVoiceStateOrder);
    }
    Ok(())
}

/// Every presence state must be well formed and belong to `topic`, its
/// Space's governance topic, and the states run strictly ascending by
/// account then device, so a frame carries at most one state per device.
fn validate_presence_states(
    topic: &RoomScopeId,
    states: &[SignedPresenceState],
) -> Result<(), RoomScopedSessionShapeError> {
    if states.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptyPresenceStates);
    }
    for state in states {
        state
            .validate_shape()
            .map_err(|_| RoomScopedSessionShapeError::InvalidPresenceState)?;
        let state_topic = state
            .unsigned
            .topic()
            .map_err(|_| RoomScopedSessionShapeError::InvalidPresenceState)?;
        if state_topic != *topic {
            return Err(RoomScopedSessionShapeError::PresenceStateTopicMismatch);
        }
    }
    let ascending = states.windows(2).all(|pair| {
        let (first, second) = (&pair[0].unsigned, &pair[1].unsigned);
        (first.account_id, first.device_id) < (second.account_id, second.device_id)
    });
    if !ascending {
        return Err(RoomScopedSessionShapeError::InvalidPresenceStateOrder);
    }
    Ok(())
}

/// P-PRESENCE-SCALE D1: every pushed presence state must be well formed and
/// belong to `topic`, its Space's governance topic, at a bounded round.
fn validate_presence_push_entries(
    topic: &RoomScopeId,
    entries: &[RoomScopedPresencePushEntry],
) -> Result<(), RoomScopedSessionShapeError> {
    if entries.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptyPresenceStates);
    }
    for entry in entries {
        validate_gossip_round(entry.round)?;
        entry
            .state
            .validate_shape()
            .map_err(|_| RoomScopedSessionShapeError::InvalidPresenceState)?;
        let state_topic = entry
            .state
            .unsigned
            .topic()
            .map_err(|_| RoomScopedSessionShapeError::InvalidPresenceState)?;
        if state_topic != *topic {
            return Err(RoomScopedSessionShapeError::PresenceStateTopicMismatch);
        }
    }
    Ok(())
}

/// P-PRESENCE-SCALE: a list of accounts runs strictly ascending, without a
/// zero id, and is empty only when `allow_empty`.
fn validate_account_list(
    accounts: &[AccountId],
    allow_empty: bool,
) -> Result<(), RoomScopedSessionShapeError> {
    if accounts.is_empty() && !allow_empty {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    if accounts.iter().any(|account| all_zero(account.as_bytes()))
        || accounts.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    Ok(())
}

/// Plan slice S47b: every member profile card must be well formed and belong
/// to `topic`, its Space's governance topic, and the cards run strictly
/// ascending by account, so a frame carries at most one card per member.
/// #51: a `ReactionStates` frame's states: at least one, each well formed
/// and of the frame's topic, strictly ascending by (target, reactor).
fn validate_reaction_states(
    topic: &RoomScopeId,
    states: &[RoomScopedReactionState],
) -> Result<(), RoomScopedSessionShapeError> {
    if states.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    for state in states {
        if state.validate_shape().is_err() || state.unsigned.topic().ok().as_ref() != Some(topic) {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
    }
    let key = |state: &RoomScopedReactionState| {
        (
            state.unsigned.target_create_operation_id,
            state.unsigned.reactor_account_id,
        )
    };
    if states.windows(2).any(|pair| key(&pair[0]) >= key(&pair[1])) {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    Ok(())
}

fn validate_member_profile_cards(
    topic: &RoomScopeId,
    cards: &[RoomMemberProfileCard],
) -> Result<(), RoomScopedSessionShapeError> {
    if cards.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptyMemberProfileCards);
    }
    for card in cards {
        card.validate_shape()
            .map_err(|_| RoomScopedSessionShapeError::InvalidMemberProfileCard)?;
        let card_topic = card
            .unsigned
            .topic()
            .map_err(|_| RoomScopedSessionShapeError::InvalidMemberProfileCard)?;
        if card_topic != *topic {
            return Err(RoomScopedSessionShapeError::MemberProfileCardTopicMismatch);
        }
    }
    if cards
        .windows(2)
        .any(|pair| pair[0].unsigned.account_id >= pair[1].unsigned.account_id)
    {
        return Err(RoomScopedSessionShapeError::InvalidMemberProfileCardOrder);
    }
    Ok(())
}

/// The typing signal must be well formed and belong to `topic`, its
/// channel's topic.
fn validate_typing_signal(
    topic: &RoomScopeId,
    signal: &SignedTypingSignal,
) -> Result<(), RoomScopedSessionShapeError> {
    signal
        .validate_shape()
        .map_err(|_| RoomScopedSessionShapeError::InvalidTypingSignal)?;
    let signal_topic = signal
        .unsigned
        .topic()
        .map_err(|_| RoomScopedSessionShapeError::InvalidTypingSignal)?;
    if signal_topic != *topic {
        return Err(RoomScopedSessionShapeError::TypingSignalTopicMismatch);
    }
    Ok(())
}

/// ADR 0055 plan slice S23c1, owner decision 21: closed refusal registry for
/// `RoomScopedFrameKind::AttachmentPermitResponse`. Each value names exactly
/// one failed grant condition -- see `hub_app::scoped_room`'s own provider
/// grant path for exactly how each is decided; this carrier only shapes and
/// bounds the wire value, never the decision itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedAttachmentPermitRefusal(u16);

impl RoomScopedAttachmentPermitRefusal {
    /// The named origin does not resolve, on this device's own locally
    /// admitted state, to an admitted `ATTACHMENT` publication at all --
    /// unknown, not yet synced, or admitted as some other kind of channel
    /// object or control action.
    pub const NOT_AN_ATTACHMENT: Self = Self(1);
    /// The origin resolves to an admitted `ATTACHMENT` publication, but its
    /// writer scope is not among the requesting peer's currently visible
    /// scopes (owner decision 21: "the same visibility the sync session
    /// already computes for the attachment's writer scope").
    pub const SCOPE_NOT_VISIBLE: Self = Self(2);
    /// The origin is valid and visible, but this device holds no local
    /// ciphertext custody (`PhysicalBlobOwnerKind::ScopedAttachment`) for
    /// its content id, or its one-use permit book is full for now: either
    /// way it cannot serve the ciphertext, and the requester tries another
    /// holder.
    pub const NOT_CUSTODIED: Self = Self(3);
    /// This device found no currently admitted, non-deleted message in the
    /// origin's own channel that still references it -- either every such
    /// reference has actually been deleted, or this device cannot currently
    /// decrypt enough of the channel to confirm one either way; both read
    /// the same refusal here, since a grantor that cannot prove liveness
    /// must refuse exactly as if it had proven absence.
    pub const NOT_LIVE: Self = Self(4);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedSessionShapeError> {
        match code {
            1..=4 => Ok(Self(code)),
            _ => Err(RoomScopedSessionShapeError::UnknownAttachmentPermitRefusal),
        }
    }
}

impl Serialize for RoomScopedAttachmentPermitRefusal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedAttachmentPermitRefusal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// ADR 0055 plan slice S23c1: what a grant hands the requester -- exactly
/// enough to issue the Blob GET itself (owner decision 21: "carrying what
/// the requester needs to issue the Blob GET: at least the blob hash and
/// size"). `content_id` rides along too, redundant with what the
/// requester's own already-decrypted message reference claims, so it can
/// cross-check the grant against that claim before trusting either (the
/// same "re-state and cross-check" shape `hub_net::SpaceBlobPermitAuthority`
/// already uses for its own legacy fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedAttachmentPermitGrant {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
}

impl RoomScopedAttachmentPermitGrant {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if all_zero(self.content_id.as_bytes())
            || all_zero(self.ciphertext_blob_hash.as_bytes())
            || !(CONTENT_CONTAINER_PREFIX_BYTES as u64..=CONTENT_MAX_CIPHERTEXT_BYTES)
                .contains(&self.ciphertext_bytes)
        {
            return Err(RoomScopedSessionShapeError::InvalidAttachmentPermitGrant);
        }
        Ok(())
    }
}

/// A permit response's closed answer: granted (with what the requester
/// needs to fetch), or refused with a typed reason. Manually tagged, the
/// same shape `RoomScopedSupportFetchResponseKind` already uses for its own
/// "value or typed refusal" carrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedAttachmentPermitResult {
    Granted(RoomScopedAttachmentPermitGrant),
    Refused(RoomScopedAttachmentPermitRefusal),
}

impl RoomScopedAttachmentPermitResult {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        match self {
            Self::Granted(grant) => grant.validate_shape(),
            Self::Refused(_) => Ok(()),
        }
    }
}

impl Serialize for RoomScopedAttachmentPermitResult {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::Granted(grant) => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(grant)?;
            }
            Self::Refused(refusal) => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(refusal)?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomScopedAttachmentPermitResult {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ResultVisitor;
        impl<'de> Visitor<'de> for ResultVisitor {
            type Value = RoomScopedAttachmentPermitResult;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged scoped attachment permit result")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                match tag {
                    1 => {
                        let grant = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedAttachmentPermitResult::Granted(grant))
                    }
                    2 => {
                        let refusal = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedAttachmentPermitResult::Refused(refusal))
                    }
                    _ => Err(de::Error::custom(
                        "unknown scoped attachment permit result tag",
                    )),
                }
            }
        }
        deserializer.deserialize_tuple(2, ResultVisitor)
    }
}

/// ADR 0055 plan slice S25b2, owner decision 23: closed refusal registry for
/// `RoomScopedFrameKind::JoinLinkResponse`. Each value names exactly one
/// reason a link device declined a `JoinLinkRequest` -- see
/// `hub_app::scoped_room`'s own join-link issuer path for exactly how each is
/// decided; this carrier only shapes and bounds the wire value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedJoinLinkRefusal(u16);

impl RoomScopedJoinLinkRefusal {
    /// The Space's current join policy is `INVITE_ONLY`: it accepts neither
    /// stored requests nor immediate approval.
    pub const POLICY_CLOSED: Self = Self(1);
    /// The policy is `OPEN`, so this request was approved at once, but the
    /// local account answering it does not hold the invite permission needed
    /// to author the resulting targeted invite.
    pub const NOT_PERMITTED: Self = Self(2);
    /// The device's local pending-request book (or its per-room slice) is
    /// already at its bound.
    pub const REQUEST_BOOK_FULL: Self = Self(3);
    /// The requesting account already holds Space membership; it has no
    /// reason to request one.
    pub const ALREADY_MEMBER: Self = Self(4);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedSessionShapeError> {
        match code {
            1..=4 => Ok(Self(code)),
            _ => Err(RoomScopedSessionShapeError::UnknownJoinLinkRefusal),
        }
    }
}

impl Serialize for RoomScopedJoinLinkRefusal {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedJoinLinkRefusal {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// A `JoinLinkResponse`'s closed answer (ADR 0055 plan slice S25b2, owner
/// decision 23): the requester is handed a targeted invite to redeem in this
/// same session (`InviteIssued`), its request was stored durably for later
/// approval (`RequestStored`), or it was refused outright with a typed
/// reason. Manually tagged, the same shape [`RoomScopedAttachmentPermitResult`]
/// already uses for its own "value, unit, or typed refusal" carrier.
#[derive(Clone, Debug, PartialEq, Eq)]
// Keep the signed protocol value inline rather than allocating for each issued invite.
#[allow(clippy::large_enum_variant)]
pub enum RoomScopedJoinLinkResult {
    /// A targeted `TARGET_INVITE_CREATED` operation naming the requester,
    /// signed by the issuing device's own account. The receiver must verify
    /// this independently (admitted shape, this room, this account, signed
    /// by the session's authenticated peer) before trusting it for
    /// anything -- see `hub_app::scoped_room::join`'s own requester path.
    InviteIssued(SignedRoomScopedOperation),
    /// The request was stored durably; the requester learns the outcome by
    /// reconnecting later (owner decision 23: nothing is pushed to it).
    RequestStored,
    Refused(RoomScopedJoinLinkRefusal),
    /// 6e E2: the request must carry proof of work of this difficulty, bound
    /// to this seed; the requester asks again, in a new session, with it.
    WorkRequired(RoomJoinLinkWorkAsk),
}

impl RoomScopedJoinLinkResult {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        match self {
            Self::InviteIssued(operation) => operation
                .validate_integrity()
                .map_err(|_| RoomScopedSessionShapeError::InvalidJoinLinkInvite),
            Self::WorkRequired(ask) if !ask.is_well_formed() => {
                Err(RoomScopedSessionShapeError::InvalidSelector)
            }
            Self::RequestStored | Self::Refused(_) | Self::WorkRequired(_) => Ok(()),
        }
    }
}

impl Serialize for RoomScopedJoinLinkResult {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(2)?;
        match self {
            Self::InviteIssued(operation) => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(operation)?;
            }
            Self::RequestStored => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(&())?;
            }
            Self::Refused(refusal) => {
                tuple.serialize_element(&3_u16)?;
                tuple.serialize_element(refusal)?;
            }
            Self::WorkRequired(ask) => {
                tuple.serialize_element(&4_u16)?;
                tuple.serialize_element(ask)?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomScopedJoinLinkResult {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ResultVisitor;
        impl<'de> Visitor<'de> for ResultVisitor {
            type Value = RoomScopedJoinLinkResult;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged scoped join-link result")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                match tag {
                    1 => {
                        let operation = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedJoinLinkResult::InviteIssued(operation))
                    }
                    2 => {
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedJoinLinkResult::RequestStored)
                    }
                    3 => {
                        let refusal = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedJoinLinkResult::Refused(refusal))
                    }
                    4 => {
                        let ask = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        Ok(RoomScopedJoinLinkResult::WorkRequired(ask))
                    }
                    _ => Err(de::Error::custom("unknown scoped join-link result tag")),
                }
            }
        }
        deserializer.deserialize_tuple(2, ResultVisitor)
    }
}

/// ADR 0055 plan slice S27a: fresh nonce a requester contributes to its own
/// `RoomScopedFrameKind::AuthorityRequest`, echoed back on every
/// `AuthorityResponsePage`/`AuthorityUnavailable` answering it. Several
/// requests for different accounts can be outstanding on one session at
/// once (`hub_app::scoped_room::sync`'s own module doc, "Account authority
/// relay"), so `account_id` alone cannot correlate an answer back to its
/// own request; this nonce is what does. Defined here rather than in
/// `hub_core::wire` (whose own `fixed_wire_bytes!` macro this mirrors byte
/// for byte) because that macro is private to its own module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedAuthorityRequestNonce([u8; 32]);

impl RoomScopedAuthorityRequestNonce {
    pub const BYTE_LEN: usize = 32;

    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub const fn into_bytes(self) -> [u8; 32] {
        self.0
    }
}

impl AsRef<[u8]> for RoomScopedAuthorityRequestNonce {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl Serialize for RoomScopedAuthorityRequestNonce {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(32)?;
        for byte in self.0 {
            tuple.serialize_element(&byte)?;
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomScopedAuthorityRequestNonce {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NonceVisitor;
        impl<'de> Visitor<'de> for NonceVisitor {
            type Value = [u8; 32];
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("exactly 32 bytes")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut bytes = [0_u8; 32];
                for (index, byte) in bytes.iter_mut().enumerate() {
                    *byte = sequence
                        .next_element()?
                        .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                }
                Ok(bytes)
            }
        }
        deserializer.deserialize_tuple(32, NonceVisitor).map(Self)
    }
}

/// ADR 0055 plan slice S27a: the bounded payload of one `AuthorityResponsePage`
/// frame -- reuses exactly the shape `AuthorityPage` already carries (see
/// that variant's own doc: commitment plus one bounded governance-envelope
/// page, page index, last), bundled into its own struct so it fits inside
/// `RoomScopedFrameKind`'s own four-slot manual tagged-tuple encoding
/// alongside `AuthorityResponsePage`'s own extra `account_id`/`nonce`
/// correlation pair. Proves shape only, exactly like `AuthorityPage`: per
/// envelope integrity and account binding, and that `commitment` is itself
/// well-formed -- never that the accumulated closure matches `commitment`,
/// that `commitment` is authentic, or that any authority is granted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedAuthorityResponsePage {
    pub commitment: ManifestAuthorityCommitment,
    pub envelopes: RoomScopedAuthorityEnvelopes,
    pub page_index: u32,
    pub last: bool,
}

/// ADR 0055 plan slice M11b (owner decision 36): one eagerly pushed operation
/// and the delivery round its sender pushes it at, one entry of a
/// [`RoomScopedFrameKind::GossipPush`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedGossipPushEntry {
    pub round: u16,
    pub operation: SignedRoomScopedOperation,
}

/// ADR 0055 plan slice M11b: one operation announced without its body and the
/// round its announcer would push it at, one entry of a
/// [`RoomScopedFrameKind::GossipIHave`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RoomScopedGossipAnnouncement {
    pub operation_id: RoomOperationId,
    pub round: u16,
}

pub type RoomScopedGossipPushEntries =
    BoundedVec<RoomScopedGossipPushEntry, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS>;
pub type RoomScopedGossipAnnouncements =
    BoundedVec<RoomScopedGossipAnnouncement, ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS>;
/// Plan milestone M12: the signed states one [`RoomScopedFrameKind::VoiceState`]
/// carries.
pub type RoomScopedVoiceStates = BoundedVec<SignedVoiceState, ROOM_SCOPED_SESSION_VOICE_STATES>;
/// Plan slice S44a: the signed states one
/// [`RoomScopedFrameKind::PresenceState`] carries.
pub type RoomScopedPresenceStates =
    BoundedVec<SignedPresenceState, ROOM_SCOPED_SESSION_PRESENCE_STATES>;
/// Plan slice S47b: the member profile cards one
/// [`RoomScopedFrameKind::MemberProfiles`] carries.
pub type RoomScopedMemberProfileCards =
    BoundedVec<RoomMemberProfileCard, ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS>;

/// #51: the most reaction states one `ReactionStates` frame carries, and the
/// most targets one `ReactionStatesWant` names.
pub const ROOM_SCOPED_SESSION_REACTION_STATES: usize = 64;
const _: () = assert!(
    ROOM_SCOPED_SESSION_REACTION_STATES < 1 << 7
        && 1 + 2 + 32 + 1 + ROOM_SCOPED_SESSION_REACTION_STATES * ROOM_SCOPED_REACTION_STATE_BYTES
            <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "a full reaction states frame must fit the scoped session frame budget"
);
/// #51: the reaction states one [`RoomScopedFrameKind::ReactionStates`] carries.
pub type RoomScopedReactionStates =
    BoundedVec<RoomScopedReactionState, ROOM_SCOPED_SESSION_REACTION_STATES>;
/// #51: the targets one [`RoomScopedFrameKind::ReactionStatesWant`] names.
pub type RoomScopedReactionTargets =
    BoundedVec<RoomOperationId, ROOM_SCOPED_SESSION_REACTION_STATES>;

/// P-PRESENCE-SCALE D1: one eagerly pushed presence state and the delivery
/// round its sender pushes it at, one entry of a
/// [`RoomScopedFrameKind::PresencePush`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPresencePushEntry {
    pub round: u16,
    pub state: SignedPresenceState,
}

/// P-PRESENCE-SCALE D1: the states one [`RoomScopedFrameKind::PresencePush`]
/// carries.
pub type RoomScopedPresencePushEntries =
    BoundedVec<RoomScopedPresencePushEntry, ROOM_SCOPED_SESSION_PRESENCE_STATES>;
/// P-PRESENCE-SCALE D1: the accounts one [`RoomScopedFrameKind::PresenceQuery`]
/// names, or its answer shows online.
pub type RoomScopedPresenceQueryAccounts =
    BoundedVec<AccountId, ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS>;
/// P-PRESENCE-SCALE D2: the accounts one [`RoomScopedFrameKind::Viewers`]
/// names.
pub type RoomScopedViewers = BoundedVec<AccountId, ROOM_SCOPED_SESSION_VIEWERS>;
/// P-ATTACHMENT-SWARM: the attachment content ids one
/// [`RoomScopedFrameKind::ObjectHave`] names.
pub type RoomScopedObjectHaves = BoundedVec<ContentId, ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS>;

/// P-PRESENCE-SCALE section 3: one account whose card a
/// [`RoomScopedFrameKind::MemberCardsRequest`] asks for, and the profile
/// revision of the card the asker holds, 0 for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RoomScopedWantedCard {
    pub account_id: AccountId,
    pub held_revision: u64,
}

/// P-PRESENCE-SCALE section 3: the cards one
/// [`RoomScopedFrameKind::MemberCardsRequest`] asks for.
pub type RoomScopedWantedCards =
    BoundedVec<RoomScopedWantedCard, ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED>;

/// ADR 0055 plan slice M11b: what a [`RoomScopedFrameKind::HeadsDigest`]
/// carries; see [`derive_room_scoped_heads_digest`] for what it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomScopedHeadsDigest([u8; 32]);

impl RoomScopedHeadsDigest {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// BLAKE3 derive-key context of [`derive_room_scoped_heads_digest`].
pub const ROOM_SCOPED_HEADS_DIGEST_CONTEXT: &str = "hub.room-scoped-heads-digest.v1";

/// ADR 0055 plan slice M11b (owner decision 36): the live fan-out topic an
/// operation in `scope` travels on, which also names the unit a
/// [`RoomScopedFrameKind::HeadsDigest`] covers. A Space's governance scope is
/// its own topic; a channel's authority scope and every writer lane in that
/// channel share the channel authority scope's id; admin control and account
/// catalog scopes belong to no topic. Expects a shape-valid `scope`.
pub fn derive_room_scoped_gossip_topic(
    scope: &RoomScopeIdBody,
) -> Result<Option<RoomScopeId>, CanonicalWireError> {
    let topic = match scope.kind {
        RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY => *scope,
        RoomScopeKind::WRITER_LANE => RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: scope.room_id,
            channel_id: scope.channel_id,
            subject_account_id: None,
            authority_grant_id: None,
        },
        _ => return Ok(None),
    };
    derive_room_scope_id(&topic).map(Some)
}

/// ADR 0055 plan slice M11b: the digest one topic's
/// [`RoomScopedFrameKind::HeadsDigest`] carries, which both ends compute with
/// this function over the heads of the topic's scopes. The input is canonical
/// whatever order `scope_heads` arrives in: every (scope id, head) pair is
/// collected, sorted by scope id then head and deduplicated, and BLAKE3 in
/// derive-key mode under [`ROOM_SCOPED_HEADS_DIGEST_CONTEXT`] hashes the
/// 32-byte `topic` followed by each pair as its 32-byte scope id and 32-byte
/// head. A scope without heads adds nothing, so a scope one side has never
/// seen written and one it holds empty agree. Which scopes belong to `topic`,
/// and which of them the peer may read, is the caller's to decide.
pub fn derive_room_scoped_heads_digest<'a>(
    topic: RoomScopeId,
    scope_heads: impl IntoIterator<Item = (RoomScopeId, &'a [RoomOperationId])>,
) -> RoomScopedHeadsDigest {
    let mut pairs: Vec<(RoomScopeId, RoomOperationId)> = scope_heads
        .into_iter()
        .flat_map(|(scope, heads)| heads.iter().map(move |head| (scope, *head)))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    let mut hasher = blake3::Hasher::new_derive_key(ROOM_SCOPED_HEADS_DIGEST_CONTEXT);
    hasher.update(topic.as_bytes());
    for (scope, head) in &pairs {
        hasher.update(scope.as_bytes());
        hasher.update(head.as_bytes());
    }
    RoomScopedHeadsDigest(*hasher.finalize().as_bytes())
}

/// ADR 0055 plan slice S46g: which part of a topic a
/// [`RoomScopedFrameKind::TopicPull`] asks for. `AUTHORITY` is the topic's
/// governance scope -- the Space's, or a channel's authority scope -- and
/// `LANES` a channel's writer lanes; `ALL` is the authority part and then
/// the lanes. `OBJECTS` asks for the channel objects of the publications its
/// tips name, which the requester holds without them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedTopicPullPart(u16);

impl RoomScopedTopicPullPart {
    pub const AUTHORITY: Self = Self(1);
    pub const LANES: Self = Self(2);
    pub const OBJECTS: Self = Self(3);
    pub const ALL: Self = Self(4);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    pub const fn from_code(code: u16) -> Result<Self, RoomScopedSessionShapeError> {
        match code {
            1..=4 => Ok(Self(code)),
            _ => Err(RoomScopedSessionShapeError::UnknownTopicPullPart),
        }
    }
}

impl Serialize for RoomScopedTopicPullPart {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomScopedTopicPullPart {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

/// ADR 0055 plan slice S46g: one position of one author chain a
/// [`RoomScopedTopicPull`] names -- the chain (its scope's id, the author's
/// device and that device's generation), a sequence and the operation there.
/// For every part but `OBJECTS` it is the requester's tip of the chain, what
/// the responder sends above; for `OBJECTS`, a publication whose object the
/// requester lacks. Ordered by chain, then sequence, then operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RoomScopedTopicPullTip {
    pub chain: RoomScopeId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub seq: u64,
    pub operation_id: RoomOperationId,
}

/// The tips one [`RoomScopedTopicPull`] names.
pub type RoomScopedTopicPullTips =
    BoundedVec<RoomScopedTopicPullTip, ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS>;

/// ADR 0055 plan slice S46g: what one [`RoomScopedFrameKind::TopicPull`]
/// asks for, bundled so it fits the frame's four slots.
///
/// A fresh pull (`continuation` unset) names the requester's tips in pages,
/// `tips_page` counting from zero and `last_tips_page` set on the last; the
/// responder answers once the last page is in. A continuation asks for the
/// next window of the pull the topic already has, and names no tips. At most
/// `window` operations come back, 1 to
/// [`ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW`]. `objects_from` is the earliest
/// creation time whose channel objects the requester reads: none come with a
/// publication created before it. An `OBJECTS` pull names its publications
/// as tips, in one page, at most `window` of them, and the creation times
/// `objects_from..objects_until` they lie in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedTopicPull {
    pub topic: RoomScopeId,
    pub part: RoomScopedTopicPullPart,
    pub tips: RoomScopedTopicPullTips,
    pub tips_page: u16,
    pub last_tips_page: bool,
    pub window: u16,
    pub continuation: bool,
    pub objects_from: Option<u64>,
    pub objects_until: Option<u64>,
}

impl RoomScopedTopicPull {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        validate_gossip_topic(&self.topic)?;
        if self.window == 0 || usize::from(self.window) > ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW {
            return Err(RoomScopedSessionShapeError::InvalidTopicPullWindow);
        }
        let tips = self.tips.as_slice();
        if tips.iter().any(|tip| {
            all_zero(tip.chain.as_bytes())
                || all_zero(tip.device_id.as_bytes())
                || all_zero(tip.operation_id.as_bytes())
                || tip.seq == 0
        }) || tips.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(RoomScopedSessionShapeError::InvalidTopicPullTips);
        }
        if self.continuation
            && (!tips.is_empty()
                || self.tips_page != 0
                || !self.last_tips_page
                || self.objects_from.is_some()
                || self.objects_until.is_some()
                || self.part == RoomScopedTopicPullPart::OBJECTS)
        {
            return Err(RoomScopedSessionShapeError::InvalidTopicPullContinuation);
        }
        if self.part == RoomScopedTopicPullPart::OBJECTS {
            let ranged = matches!(
                (self.objects_from, self.objects_until),
                (Some(from), Some(until)) if from < until
            );
            if !ranged
                || tips.is_empty()
                || tips.len() > usize::from(self.window)
                || self.tips_page != 0
                || !self.last_tips_page
            {
                return Err(RoomScopedSessionShapeError::InvalidTopicPullObjectsRange);
            }
        } else if self.objects_until.is_some() {
            return Err(RoomScopedSessionShapeError::InvalidTopicPullObjectsRange);
        }
        Ok(())
    }
}

/// Session-frame tags. Serde enum ordinals are never relied on -- the manual
/// tagged-tuple encoding below matches the one `room_scoped_support_fetch`'s
/// request/response kinds already use. The tag is open (P-FORWARD-COMPAT D3,
/// D6): a frame naming a tag this build does not know decodes as
/// `CanonicalWireError::Unknown`, which a responder answers with
/// [`Self::Unsupported`] when it was a request and drops when it was a notice.
#[derive(Clone, Debug, PartialEq, Eq)]
// Session carriers stay inline; boxing would allocate for bounded protocol responses.
#[allow(clippy::large_enum_variant)]
pub enum RoomScopedFrameKind {
    Heads {
        scope: RoomScopeIdBody,
        generation: RoomScopeGenerationIdBody,
        heads: RoomScopedHeadsList,
        page: u16,
    },
    OpsPush {
        ops: RoomScopedOpsList,
        objects: RoomScopedObjectBatch,
        ext: OpsPushExt,
    },
    WantOps {
        operation_ids: RoomScopedWantOpsList,
    },
    SupportFetchRequest(RoomScopedSupportFetchRequest),
    SupportFetchResponse(RoomScopedSupportFetchResponse),
    ObjectFetch {
        object_ids: RoomScopedObjectFetchList,
    },
    Objects {
        objects: RoomScopedObjectBatch,
    },
    JoinRequest(SignedRoomTargetJoinRequest, RoomOperationId),
    JoinAccepted(SignedRoomScopedOperation),
    Close {
        code: RoomScopedCloseCode,
        retry_after_ms: Option<u32>,
    },
    /// One page of the S11a peer account-authority exchange (owner
    /// decision/gap G11): a page of the exchanged account's root-governance
    /// closure, bound to `commitment` (whose own `account_id` names the
    /// exchanged account, so it is not repeated as a separate field). A
    /// receiver accumulates every page up to and including the one with
    /// `last == true`, then validates the concatenated envelopes against
    /// `commitment` (`ManifestAuthorityCommitment::validate_envelopes`) and
    /// the peer's current manifest before constructing
    /// `hub_room::AcceptedRoomAccountAuthority`. This frame proves shape
    /// only: per-envelope integrity and account binding, and that
    /// `commitment` is itself well-formed -- never that the accumulated
    /// closure matches `commitment`, that `commitment` is authentic, or that
    /// any authority is granted.
    AuthorityPage {
        commitment: ManifestAuthorityCommitment,
        envelopes: RoomScopedAuthorityEnvelopes,
        page_index: u32,
        last: bool,
    },
    /// ADR 0055 plan slice S23c1, owner decision 21: requests a one-use
    /// permit to GET one scoped `ATTACHMENT` origin's ciphertext blob over
    /// the Blob protocol, granted (or refused) entirely inside this
    /// authenticated session rather than through a separate preflight
    /// protocol the way the legacy Space attachment path needs one. `nonce`
    /// correlates this request with its `AttachmentPermitResponse`: the
    /// origin id alone cannot, since several requests for the same origin
    /// can be outstanding on one session at once (see
    /// `RoomScopedAttachmentPermitNonce`'s own doc). `chunk_ranges` are
    /// exactly the ranges of the Blob GET the requester is about to send:
    /// the permit is reserved for that one intent and redeemed only by a GET
    /// naming the same ranges, so a download resumed after a partial one asks
    /// for the missing remainder alone.
    AttachmentPermitRequest {
        origin_operation_id: RoomOperationId,
        nonce: RoomScopedAttachmentPermitNonce,
        chunk_ranges: SpaceBlobChunkRanges,
    },
    /// The answer to one `AttachmentPermitRequest`, echoing back its own
    /// `origin_operation_id`/`nonce` alongside the grant or refusal. A
    /// required, must-deliver frame on the granting side -- never a
    /// droppable live push -- exactly like a `WantOps` response.
    AttachmentPermitResponse {
        origin_operation_id: RoomOperationId,
        nonce: RoomScopedAttachmentPermitNonce,
        result: RoomScopedAttachmentPermitResult,
    },
    /// ADR 0055 plan slice S25b2, owner decision 23: a non-member link
    /// holder's first frame on the join stream, alongside (or instead of)
    /// [`Self::JoinRequest`] -- see `hub_app::scoped_room::join`'s own module
    /// doc for exactly which peers may send this and how the issuer answers.
    /// `display_name` and the note in `ext` are entirely self-asserted and
    /// unverified. `ext` ends the frame.
    JoinLinkRequest {
        display_name: Option<RoomScopedJoinLinkDisplayName>,
        ext: JoinLinkRequestExt,
    },
    /// The answer to one `JoinLinkRequest`.
    JoinLinkResponse {
        result: RoomScopedJoinLinkResult,
    },
    /// ADR 0055 plan slice S27a (owner decisions 17, 19, 24): requests that
    /// this session's own peer relay `account_id`'s accepted account
    /// authority -- its own account-governance closure plus current
    /// manifest -- the same shape the S11a handshake's own `AuthorityPage`
    /// exchanges for the session's two peers, extended here to any third
    /// account the peer may have accepted. `nonce` correlates this request
    /// with its own `AuthorityResponsePage`/`AuthorityUnavailable` answer,
    /// the same role `RoomScopedAuthorityRequestNonce`'s own doc describes.
    /// See `hub_app::scoped_room::sync`'s own module doc ("Account
    /// authority relay") for exactly who may ask, who may answer, and why:
    /// an authority is self-certifying (rebuildable from nothing but its
    /// own governance envelopes), so any member holding it may safely
    /// relay it to any other member with standing to ask.
    AuthorityRequest {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
    },
    /// One page of the account authority `account_id`/`nonce` requested,
    /// echoing both back alongside the page itself
    /// ([`RoomScopedAuthorityResponsePage`]). A receiver accumulates pages
    /// by strictly increasing `page_index` until `last`, exactly as
    /// `AuthorityPage` is accumulated, then validates the concatenated
    /// envelopes against the accumulated `commitment` and builds
    /// `hub_room::AcceptedRoomAccountAuthority` -- the identical
    /// construction the S11a handshake itself uses, minus that handshake's
    /// own extra device-key binding check, which only makes sense for the
    /// session's own authenticated peer, never a third account being
    /// relayed. Must-deliver on the answering side, never dropped as a
    /// live push, exactly like a `WantOps` response.
    AuthorityResponsePage {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
        page: RoomScopedAuthorityResponsePage,
    },
    /// The answering peer either is not itself a member of this room, the
    /// requested `account_id` is not (or was never) a member of this room,
    /// or the peer simply does not hold that account's authority. The
    /// requester does not learn which: either way it falls back to a
    /// bounded retry, another connected session, or gives up (see the
    /// module doc above and `hub_app::scoped_room::sync`'s own "Account
    /// authority relay" section).
    AuthorityUnavailable {
        account_id: AccountId,
        nonce: RoomScopedAuthorityRequestNonce,
    },
    /// ADR 0055 plan slice M11b (owner decision 36): an eager push along
    /// `topic`'s PlumTree. Each entry is one operation with the delivery
    /// round it travels at, and `objects` are their companion channel
    /// objects, under `OpsPush`'s own bounds and object rules. Every
    /// operation must belong to `topic` ([`derive_room_scoped_gossip_topic`]);
    /// nothing here shows that either peer may read it. Operations pulled
    /// with `WantOps` keep travelling in `OpsPush`, never here.
    GossipPush {
        topic: RoomScopeId,
        entries: RoomScopedGossipPushEntries,
        objects: RoomScopedObjectBatch,
    },
    /// A lazy push: announces operations without their bodies, 1 to 256
    /// strictly ascending nonzero operation ids, each with the round its
    /// announcer would push it at.
    GossipIHave {
        topic: RoomScopeId,
        announcements: RoomScopedGossipAnnouncements,
    },
    /// Asks the receiver to push `topic` eagerly to the sender from now on
    /// and, naming an operation, to push that one.
    GossipGraft {
        topic: RoomScopeId,
        operation_id: Option<RoomOperationId>,
        round: u16,
    },
    /// Asks the receiver to only announce `topic` to the sender from now on.
    GossipPrune {
        topic: RoomScopeId,
    },
    /// Digest anti-entropy for one Space or channel, named by its topic id:
    /// the sender's [`derive_room_scoped_heads_digest`] over the heads of the
    /// unit's scopes. A receiver whose own digest differs answers with its
    /// digest and `request` set, and the sender then sends per-scope `Heads`
    /// for the unit.
    HeadsDigest {
        topic: RoomScopeId,
        digest: RoomScopedHeadsDigest,
        request: bool,
    },
    /// Plan milestone M12 (ADR 0055 owner decision 43): voice presence on a
    /// voice channel's topic, 1 to 16 device-signed states of participants in
    /// that channel, strictly ascending by account then device. A device
    /// sends it only to peers that may read the channel and forwards a state
    /// only after verifying and admitting it; nothing here shows either.
    VoiceState {
        topic: RoomScopeId,
        states: RoomScopedVoiceStates,
    },
    /// Asks the receiver for the voice states it currently holds for the
    /// channel `topic` names, as a device does on joining the channel.
    VoiceStateRequest {
        topic: RoomScopeId,
    },
    /// Plan slice M07e1 (ADR 0055 owner decision 57): delivery evidence. The
    /// sender admitted, from a push, the operations `operation_ids` names --
    /// 1 to 64 strictly ascending nonzero ids -- in the writer lane `scope`,
    /// and the receiver authored them. Unsigned: only the session's own
    /// authenticated peer is believed, and nobody forwards it. Nothing here
    /// shows that the sender holds any of them.
    OpsAdmitted {
        scope: RoomScopeIdBody,
        operation_ids: RoomScopedAdmittedOpsList,
    },
    /// Plan slice S44a (ADR 0055 owner decisions 77 and 78): online presence
    /// on a Space's governance topic, 1 to 32 device-signed states of its
    /// members' devices, strictly ascending by account then device. A device
    /// sends it only to peers that read the Space topic and forwards a state
    /// only after verifying and admitting it; nothing here shows either.
    PresenceState {
        topic: RoomScopeId,
        states: RoomScopedPresenceStates,
    },
    /// Asks the receiver for the presence states it currently holds for the
    /// Space `topic` names, and with `with_last_seen` also for its last-seen
    /// evidence, as a device whose presence book is cold does: one page of
    /// them, of the accounts after `after` (P-PRESENCE-SCALE). The answer's
    /// states come in `PresenceState` frames, then a `PresenceRequestEnd`.
    PresenceRequest {
        topic: RoomScopeId,
        with_last_seen: bool,
        after: Option<AccountId>,
    },
    /// Plan slice S44a (ADR 0055 owner decision 82): one device-signed typing
    /// signal on its text channel's topic. A device sends it only to peers
    /// that read the channel and forwards it only after verifying and
    /// admitting it; nothing here shows either.
    Typing {
        topic: RoomScopeId,
        signal: SignedTypingSignal,
    },
    /// Plan slice S37f (ADR 0055 owner decision 68): the answer of a
    /// responder that holds the session's peer for a current member to that
    /// peer's `JoinRequest` or `JoinLinkRequest` -- a device of the account,
    /// recovered from its seed or holding no state of the Space, redeeming a
    /// link. It carries nothing: the session goes on as an ordinary member
    /// session, and the responder's heads follow it.
    JoinAlreadyMember,
    /// Plan slice S47b (ADR 0039): 1 to 8 device-signed redacted member
    /// profile cards on a Space's governance topic, strictly ascending by
    /// account. A device sends it only to peers that read the Space topic and
    /// forwards a card only after verifying and admitting it; nothing here
    /// shows either.
    MemberProfiles {
        topic: RoomScopeId,
        cards: RoomScopedMemberProfileCards,
    },
    // 32 named the whole-Space card request, gone with P-PRESENCE-SCALE;
    // never reuse it.
    /// ADR 0055 plan slice S46g (the S46 design's section 6.1): asks for one
    /// window of the topic the pull names -- see [`RoomScopedTopicPull`].
    /// The operations answering it travel in `OpsPush` frames, then one
    /// `TopicPullEnd`. Nothing here shows that the requester may read the
    /// topic or holds the chains it names.
    TopicPull(RoomScopedTopicPull),
    /// Ends one window of a `TopicPull` of `topic`: `sent` operations came
    /// before it, and `complete` says that nothing of the pull remains.
    TopicPullEnd {
        topic: RoomScopeId,
        sent: u16,
        complete: bool,
    },
    /// P-FORWARD-COMPAT D6: the answer to a request whose tag `kind` this
    /// responder does not know, as HTTP answers 501. The session goes on.
    Unsupported {
        kind: u16,
    },
    /// P-PRESENCE-SCALE D1: an eager push along the Space's presence gossip
    /// tree, apart from its operation tree: 1 to 32 device-signed presence
    /// states of the Space `topic` names, each with its delivery round. A
    /// device forwards a state only after verifying and admitting it;
    /// nothing here shows either.
    PresencePush {
        topic: RoomScopeId,
        entries: RoomScopedPresencePushEntries,
    },
    /// A lazy push along the presence tree: 1 to 256 strictly ascending
    /// presence gossip ids (`presence_state::derive_presence_gossip_id`),
    /// each with the round its announcer would push it at.
    PresenceIHave {
        topic: RoomScopeId,
        announcements: RoomScopedGossipAnnouncements,
    },
    /// Asks the receiver to push the presence tree eagerly to the sender
    /// from now on and, naming a state, to push that one.
    PresenceGraft {
        topic: RoomScopeId,
        state_id: Option<RoomOperationId>,
        round: u16,
    },
    /// Asks the receiver to only announce the presence tree to the sender
    /// from now on.
    PresencePrune {
        topic: RoomScopeId,
    },
    /// Ends the answer to one `PresenceRequest`: `next` names the account
    /// the next page starts after, `None` when nothing remains.
    PresenceRequestEnd {
        topic: RoomScopeId,
        next: Option<AccountId>,
    },
    /// P-PRESENCE-SCALE D1: asks the receiver, a device that holds the
    /// Space's presence book, which of 1 to 64 strictly ascending accounts
    /// are online, and how many members are.
    PresenceQuery {
        topic: RoomScopeId,
        accounts: RoomScopedPresenceQueryAccounts,
    },
    /// The answer to one `PresenceQuery`: the asked accounts that are
    /// online, strictly ascending, and how many members are online in all,
    /// at least as many. Unsigned: only the session's own peer is believed.
    PresenceQueryAnswer {
        topic: RoomScopeId,
        online_count: u32,
        online: RoomScopedPresenceQueryAccounts,
    },
    /// P-PRESENCE-SCALE D2: the channel of the Space `topic` names that the
    /// sender's device views now, `None` for none. Unsigned and never
    /// forwarded: it speaks for the session's own peer alone.
    Viewing {
        topic: RoomScopeId,
        channel: Option<RoomChannelId>,
    },
    /// Asks the receiver which accounts it knows to view the channel `topic`
    /// names.
    ViewersQuery {
        topic: RoomScopeId,
    },
    /// The answer to one `ViewersQuery`: 0 to 16 strictly ascending
    /// accounts the receiver knows to view the channel.
    Viewers {
        topic: RoomScopeId,
        viewers: RoomScopedViewers,
    },
    /// P-PRESENCE-SCALE section 3: asks the receiver for the cards of 1 to
    /// 64 strictly ascending accounts of the Space `topic` names, each newer
    /// than the profile revision the asker holds. The answer comes in
    /// `MemberProfiles` frames, and leaves out what it holds no newer card
    /// of.
    MemberCardsRequest {
        topic: RoomScopeId,
        wanted: RoomScopedWantedCards,
    },
    /// P-PRESENCE-SCALE D4: the operation `operation_id`, in the channel
    /// `topic` names, mentions the receiver's account. A notice: the
    /// receiver notifies only once it holds the operation and the mention
    /// holds there.
    MentionNotice {
        topic: RoomScopeId,
        operation_id: RoomOperationId,
    },
    /// P-ATTACHMENT-SWARM: the sender's device holds the ciphertext of the
    /// attachments `objects` names -- 1 to 16 strictly ascending nonzero
    /// content ids -- in the channel `topic` names, and may serve them. A
    /// notice, sent only to peers that read the channel and never forwarded:
    /// it speaks for the session's own peer alone, and a permit request still
    /// decides whether that peer serves.
    ObjectHave {
        topic: RoomScopeId,
        objects: RoomScopedObjectHaves,
    },
    /// P-KEY-BUNDLE: asks for parts of the key bundle `hash` names -- 0 its
    /// header, `i + 1` its chunk `i` -- from a peer that holds it as its
    /// sealer or a custodian. Any member may be served: every part is
    /// ciphertext to its devices, checked against the epoch's announcement.
    KeyBundleFetch {
        hash: [u8; 32],
        parts: RoomScopedKeyBundleParts,
    },
    /// P-KEY-BUNDLE: one part of the key bundle `hash` names, as held, in
    /// answer to a [`Self::KeyBundleFetch`]; a part not held is not sent.
    KeyBundlePart {
        hash: [u8; 32],
        index: u16,
        bytes: RoomScopedKeyBundlePartBytes,
    },
    /// P-SPACE-CHECKPOINTS section 6: 1 to 8 device-signed attestations of
    /// governance checkpoints of the Space `topic` names, strictly ascending
    /// by (checkpoint, account, device). A notice, sent by the devices first
    /// in rank to their session peers; a receiver keeps one only after
    /// checking its signature, its author's standing and the checkpoint's
    /// verdict.
    CheckpointAttestations {
        topic: RoomScopeId,
        attestations: RoomScopedCheckpointAttestations,
    },
    /// SC4c: request/answer carriers. Pages are bulk data; neither shape
    /// validation nor a peer's claim authorizes importing their contents.
    CheckpointPagesRequest(RoomScopedCheckpointPagesRequest),
    CheckpointPages(RoomScopedCheckpointPages),
    HistoryPull(RoomScopedHistoryPull),
    HistoryPage(RoomScopedHistoryPage),
    /// 6e E1 (R-SPACE-3): join requests the sender, a device holding
    /// `invite`, stored or denied, 1 to 16 strictly ascending by account, on
    /// the Space's governance topic. A notice, sent only to session peers whose
    /// account holds `invite` too and never forwarded: it speaks for the
    /// session's own peer alone, and a relayed request grants nothing -- an
    /// approval is an ordinary invite only its target may accept. `ext` ends
    /// the frame.
    JoinRequestRelay {
        topic: RoomScopeId,
        entries: RoomScopedRelayedJoinRequests,
        ext: OpaqueExtensions,
    },
    /// R-FRIEND-1 (owner decision, 2026-10-06): asks the session's peer for
    /// its account's friend invite, for a friend request from a Space the two
    /// share, since member cards carry no friend code. `nonce`, sixteen
    /// bytes the requester picks, not all zero, correlates the answer.
    /// Nothing here shows that the requester may have the invite: the peer's
    /// device decides.
    MemberInviteRequest {
        nonce: [u8; 16],
    },
    /// The answer to one `MemberInviteRequest`, echoing its `nonce`: the
    /// canonical bytes of the peer account's HubCard as its friend invite
    /// carries it, or `None`, one answer for every refusal. The requester
    /// checks that the bytes make a friend invite naming the session's peer.
    MemberInviteResponse {
        nonce: [u8; 16],
        invite: Option<RoomScopedMemberInviteCard>,
    },
    /// Review finding 2: the sender's `device` at `device_generation`
    /// cannot open any key of the epoch `epoch_id` of the channel `topic`
    /// names that counts as sealed to it. A notice to session peers, once
    /// per epoch; a `manage_channels` holder stops counting those keys for
    /// the device and seals it the epoch again.
    KeyWanted {
        topic: RoomScopeId,
        epoch_id: ChannelKeyEpochId,
        device_id: DeviceId,
        device_generation: u32,
    },
    /// #51: reaction states of the channel `topic` names, each the latest
    /// its sender holds of its (target, reactor), strictly ascending by
    /// them: a live update, a push beside a history page, or the answer to a
    /// `ReactionStatesWant`. Nothing here shows a state is signed or counts.
    ReactionStates {
        topic: RoomScopeId,
        states: RoomScopedReactionStates,
    },
    /// #51: asks for the reaction states the peer holds of `targets`,
    /// strictly ascending message creates of the channel `topic` names.
    ReactionStatesWant {
        topic: RoomScopeId,
        targets: RoomScopedReactionTargets,
    },
    /// A tag this build does not know. Only decoding produces it, and the
    /// codec reports such a frame as `CanonicalWireError::Unknown` without
    /// reading past the tag, so no decoded frame carries it and no build
    /// sends it.
    Unknown {
        tag: u16,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedCheckpointPagesRequest {
    pub checkpoint: RoomOperationId,
    pub list: u8,
    pub page: u32,
    pub ext: OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedCheckpointStubDetail {
    pub operation: RoomOperationId,
    pub scope: RoomScopeIdBody,
    pub account: AccountId,
    pub device: DeviceId,
    pub generation: u32,
    pub depth: u32,
    pub body_bytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedCheckpointPages {
    pub checkpoint: RoomOperationId,
    pub list: u8,
    pub page: u32,
    pub page_count: u32,
    pub page_bytes: BoundedBytes<CHECKPOINT_PAGE_BYTES>,
    pub proof: BoundedVec<[u8; 32], MAX_CHECKPOINT_PROOF_DEPTH>,
    pub stub_details: BoundedVec<RoomScopedCheckpointStubDetail, CHECKPOINT_STUB_DETAILS_PER_PAGE>,
    pub ext: OpaqueExtensions,
}

impl RoomScopedCheckpointPagesRequest {
    fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if all_zero(self.checkpoint.as_bytes()) || CheckpointList::from_code(self.list).is_none() {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
        Ok(())
    }
}

impl RoomScopedCheckpointPages {
    fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        RoomScopedCheckpointPagesRequest {
            checkpoint: self.checkpoint,
            list: self.list,
            page: self.page,
            ext: Default::default(),
        }
        .validate_shape()?;
        if self.page_count == 0 || self.page >= self.page_count || self.page_bytes.is_empty() {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
        let entries = checkpoint_page_entries(self.page_bytes.as_slice())
            .ok_or(RoomScopedSessionShapeError::InvalidSelector)?;
        if entries.is_empty()
            || entries.iter().any(|entry| entry.is_empty())
            || entries.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
        if self.list == CheckpointList::Stubs.code() {
            if entries.len() != self.stub_details.len()
                || self
                    .stub_details
                    .as_slice()
                    .windows(2)
                    .any(|pair| pair[0].operation >= pair[1].operation)
            {
                return Err(RoomScopedSessionShapeError::InvalidSelector);
            }
            for detail in self.stub_details.as_slice() {
                if detail.scope.validate_shape().is_err()
                    || !matches!(
                        detail.scope.kind,
                        RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
                    )
                    || all_zero(detail.operation.as_bytes())
                    || all_zero(detail.account.as_bytes())
                    || all_zero(detail.device.as_bytes())
                    || detail.generation == 0
                    || detail.body_bytes == 0
                    || u64::from(detail.body_bytes)
                        > crate::limits::ROOM_OPERATION_BODY_BYTES as u64
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
            }
        } else if !self.stub_details.is_empty() {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
        Ok(())
    }
}

crate::codec::extensions! {
    /// RH3b request correlation only, required: a page echoes its pull's
    /// nonce. A nonce proves no permission, Original, floor or object
    /// entitlement.
    pub struct RoomScopedHistoryExt {
        2 => request_nonce: [u8;16],
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryPull {
    pub topic: RoomScopeId,
    pub since_ms: u64,
    pub before: Option<(u64, RoomOperationId)>,
    pub max_ops: u16,
    pub ext: RoomScopedHistoryExt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryFloor {
    pub chain: crate::ids::ChainRef,
    pub seq: u64,
    pub operation_id: RoomOperationId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedHistoryPage {
    pub topic: RoomScopeId,
    pub operations: RoomScopedOpsList,
    pub objects: RoomScopedObjectBatch,
    pub next: Option<(u64, RoomOperationId)>,
    pub floors: BoundedVec<RoomScopedHistoryFloor, ROOM_SCOPED_SESSION_NOT_HELD_CHAINS>,
    pub ext: RoomScopedHistoryExt,
}

impl RoomScopedFrameKind {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        match self {
            Self::CheckpointPagesRequest(request) => request.validate_shape(),
            Self::CheckpointPages(response) => response.validate_shape(),
            Self::HistoryPull(pull) => {
                validate_gossip_topic(&pull.topic)?;
                if pull.ext.request_nonce.is_none_or(|nonce| nonce == [0; 16])
                    || pull.max_ops == 0
                    || usize::from(pull.max_ops) > ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS
                    || pull.before.is_some_and(|(_, id)| all_zero(id.as_bytes()))
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::HistoryPage(page) => {
                validate_gossip_topic(&page.topic)?;
                if page.ext.request_nonce.is_none_or(|nonce| nonce == [0; 16])
                    || page.next.is_some_and(|(_, id)| all_zero(id.as_bytes()))
                    || page.operations.as_slice().iter().any(|operation| {
                        let scope = &operation.unsigned.id_body.scope;
                        scope.kind != RoomScopeKind::WRITER_LANE
                            || derive_room_scoped_gossip_topic(scope).ok() != Some(Some(page.topic))
                    })
                    || page
                        .floors
                        .as_slice()
                        .windows(2)
                        .any(|pair| pair[0].chain >= pair[1].chain)
                    || page.floors.as_slice().iter().any(|floor| {
                        floor.seq == 0
                            || all_zero(floor.chain.as_bytes())
                            || all_zero(floor.operation_id.as_bytes())
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                // Apply the ordinary payload checks by reference. A history
                // page can carry the whole frame budget; cloning it solely to
                // validate would duplicate every operation body/ciphertext.
                for operation in page.operations.as_slice() {
                    operation
                        .validate_integrity()
                        .map_err(|_| RoomScopedSessionShapeError::InvalidOperation)?;
                }
                for object in page.objects.as_slice() {
                    object.validate_shape()?;
                }
                Ok(())
            }
            Self::Heads {
                scope,
                generation,
                heads,
                page: _,
            } => {
                scope
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidScope)?;
                generation
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidScope)?;
                if generation.scope_id
                    != derive_room_scope_id(scope)
                        .map_err(|_| RoomScopedSessionShapeError::InvalidScope)?
                {
                    return Err(RoomScopedSessionShapeError::InvalidScope);
                }
                if heads.as_slice().iter().any(|id| all_zero(id.as_bytes()))
                    || heads.as_slice().windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidHeads);
                }
                Ok(())
            }
            Self::OpsPush { ops, objects, ext } => {
                if let Some(round) = &ext.opening_complete
                    && (all_zero(round.as_bytes())
                        || !ops.is_empty()
                        || !objects.is_empty()
                        || ext.not_held_below.is_some()
                        || ext.opening_catalog.is_some())
                {
                    return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                }
                if let Some(catalog) = &ext.opening_catalog {
                    catalog.validate_shape()?;
                    if !ops.is_empty() || !objects.is_empty() || ext.not_held_below.is_some() {
                        return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                    }
                }
                for op in ops.as_slice() {
                    op.validate_integrity()
                        .map_err(|_| RoomScopedSessionShapeError::InvalidOperation)?;
                }
                for object in objects.as_slice() {
                    object.validate_shape()?;
                }
                if let Some(chains) = &ext.not_held_below {
                    let chain = |entry: &RoomScopedNotHeld| {
                        (entry.lane_scope, entry.device_id, entry.device_generation)
                    };
                    let chains = chains.as_slice();
                    if chains.iter().any(|entry| {
                        all_zero(entry.lane_scope.as_bytes())
                            || all_zero(entry.device_id.as_bytes())
                            || entry.device_generation == 0
                            || entry.held_from <= 1
                    }) || chains
                        .windows(2)
                        .any(|pair| chain(&pair[0]) >= chain(&pair[1]))
                    {
                        return Err(RoomScopedSessionShapeError::InvalidNotHeld);
                    }
                }
                Ok(())
            }
            Self::WantOps { operation_ids } => {
                validate_operation_id_selector(operation_ids.as_slice())
            }
            Self::SupportFetchRequest(request) => request
                .validate_shape()
                .map_err(RoomScopedSessionShapeError::SupportFetch),
            Self::SupportFetchResponse(response) => response
                .validate_shape()
                .map_err(RoomScopedSessionShapeError::SupportFetch),
            Self::ObjectFetch { object_ids } => {
                if object_ids.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if object_ids
                    .as_slice()
                    .iter()
                    .any(|id| all_zero(id.as_bytes()))
                    || object_ids
                        .as_slice()
                        .windows(2)
                        .any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::Objects { objects } => {
                for object in objects.as_slice() {
                    object.validate_shape()?;
                }
                Ok(())
            }
            Self::JoinRequest(request, invite_operation_id) => {
                request
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidJoinRequest)?;
                if all_zero(invite_operation_id.as_bytes())
                    || request.unsigned.invite_operation_id != *invite_operation_id
                {
                    return Err(RoomScopedSessionShapeError::InvalidJoinRequest);
                }
                Ok(())
            }
            Self::JoinAccepted(operation) => operation
                .validate_integrity()
                .map_err(|_| RoomScopedSessionShapeError::InvalidJoinAcceptance),
            Self::Close {
                code,
                retry_after_ms,
            } => match (*code == RoomScopedCloseCode::BUSY, retry_after_ms) {
                (true, Some(value)) if ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS.contains(value) => {
                    Ok(())
                }
                (true, _) => Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter),
                (false, None) => Ok(()),
                (false, Some(_)) => Err(RoomScopedSessionShapeError::InvalidCloseRetryAfter),
            },
            Self::AuthorityPage {
                commitment,
                envelopes,
                page_index: _,
                last: _,
            } => {
                commitment
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAuthorityCommitment)?;
                let envelopes = envelopes.as_slice();
                if envelopes.is_empty()
                    || envelopes.windows(2).any(|pair| {
                        pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id
                    })
                    || envelopes.iter().any(|envelope| {
                        envelope.unsigned.id_body.account_id != commitment.account_id
                            || envelope.validate_integrity().is_err()
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes);
                }
                Ok(())
            }
            Self::AttachmentPermitRequest {
                origin_operation_id,
                nonce,
                chunk_ranges,
            } => {
                if all_zero(origin_operation_id.as_bytes())
                    || all_zero(nonce.as_bytes())
                    || validate_chunk_ranges(chunk_ranges).is_err()
                {
                    return Err(RoomScopedSessionShapeError::InvalidAttachmentPermitRequest);
                }
                Ok(())
            }
            Self::AttachmentPermitResponse {
                origin_operation_id,
                nonce,
                result,
            } => {
                if all_zero(origin_operation_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAttachmentPermitResponse);
                }
                result
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAttachmentPermitResponse)
            }
            Self::JoinLinkRequest { display_name, ext } => {
                if let Some(display_name) = display_name {
                    let display_name = display_name.as_str();
                    if display_name.is_empty() || display_name.chars().any(char::is_control) {
                        return Err(RoomScopedSessionShapeError::InvalidJoinLinkDisplayName);
                    }
                }
                if let Some(note) = &ext.note
                    && !is_join_link_note(note.as_str())
                {
                    return Err(RoomScopedSessionShapeError::InvalidJoinLinkNote);
                }
                if ext.proof.is_some_and(|proof| !proof.is_well_formed())
                    || ext.work.is_some_and(|work| !work.is_well_formed())
                    || ext
                        .request
                        .as_ref()
                        .is_some_and(|request| request.validate_shape().is_err())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::JoinLinkResponse { result } => result.validate_shape(),
            Self::AuthorityRequest { account_id, nonce } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                Ok(())
            }
            Self::AuthorityResponsePage {
                account_id,
                nonce,
                page,
            } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                page.commitment
                    .validate_shape()
                    .map_err(|_| RoomScopedSessionShapeError::InvalidAuthorityCommitment)?;
                if page.commitment.account_id != *account_id {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityCommitment);
                }
                let envelopes = page.envelopes.as_slice();
                if envelopes.is_empty()
                    || envelopes.windows(2).any(|pair| {
                        pair[0].unsigned.governance_op_id >= pair[1].unsigned.governance_op_id
                    })
                    || envelopes.iter().any(|envelope| {
                        envelope.unsigned.id_body.account_id != *account_id
                            || envelope.validate_integrity().is_err()
                    })
                {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityEnvelopes);
                }
                Ok(())
            }
            Self::AuthorityUnavailable { account_id, nonce } => {
                if all_zero(account_id.as_bytes()) || all_zero(nonce.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidAuthorityRequest);
                }
                Ok(())
            }
            Self::GossipPush {
                topic,
                entries,
                objects,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_push_entries(topic, entries.as_slice())?;
                for object in objects.as_slice() {
                    object.validate_shape()?;
                }
                Ok(())
            }
            Self::GossipIHave {
                topic,
                announcements,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_announcements(announcements.as_slice())
            }
            Self::GossipGraft {
                topic,
                operation_id,
                round,
            } => {
                validate_gossip_topic(topic)?;
                if operation_id.is_some_and(|id| all_zero(id.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                validate_gossip_round(*round)
            }
            Self::GossipPrune { topic } => validate_gossip_topic(topic),
            Self::HeadsDigest {
                topic,
                digest,
                request: _,
            } => {
                validate_gossip_topic(topic)?;
                if all_zero(digest.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidHeadsDigest);
                }
                Ok(())
            }
            Self::VoiceState { topic, states } => {
                validate_gossip_topic(topic)?;
                validate_voice_states(topic, states.as_slice())
            }
            Self::VoiceStateRequest { topic } => validate_gossip_topic(topic),
            Self::OpsAdmitted {
                scope,
                operation_ids,
            } => {
                if scope.validate_shape().is_err() || scope.kind != RoomScopeKind::WRITER_LANE {
                    return Err(RoomScopedSessionShapeError::InvalidOpsAdmittedScope);
                }
                validate_operation_id_selector(operation_ids.as_slice())
            }
            Self::PresenceState { topic, states } => {
                validate_gossip_topic(topic)?;
                validate_presence_states(topic, states.as_slice())
            }
            Self::PresenceRequest {
                topic,
                with_last_seen: _,
                after,
            } => {
                validate_gossip_topic(topic)?;
                if after.is_some_and(|after| all_zero(after.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::Typing { topic, signal } => {
                validate_gossip_topic(topic)?;
                validate_typing_signal(topic, signal)
            }
            Self::JoinAlreadyMember => Ok(()),
            Self::MemberProfiles { topic, cards } => {
                validate_gossip_topic(topic)?;
                validate_member_profile_cards(topic, cards.as_slice())
            }
            Self::TopicPull(pull) => pull.validate_shape(),
            Self::TopicPullEnd {
                topic,
                sent,
                complete: _,
            } => {
                validate_gossip_topic(topic)?;
                if usize::from(*sent) > ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW {
                    return Err(RoomScopedSessionShapeError::InvalidTopicPullEnd);
                }
                Ok(())
            }
            Self::Unsupported { kind } => {
                if *kind == 0 {
                    return Err(RoomScopedSessionShapeError::InvalidUnsupportedKind);
                }
                Ok(())
            }
            Self::PresencePush { topic, entries } => {
                validate_gossip_topic(topic)?;
                validate_presence_push_entries(topic, entries.as_slice())
            }
            Self::PresenceIHave {
                topic,
                announcements,
            } => {
                validate_gossip_topic(topic)?;
                validate_gossip_announcements(announcements.as_slice())
            }
            Self::PresenceGraft {
                topic,
                state_id,
                round,
            } => {
                validate_gossip_topic(topic)?;
                if state_id.is_some_and(|id| all_zero(id.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                validate_gossip_round(*round)
            }
            Self::PresencePrune { topic } | Self::ViewersQuery { topic } => {
                validate_gossip_topic(topic)
            }
            Self::PresenceRequestEnd { topic, next } => {
                validate_gossip_topic(topic)?;
                if next.is_some_and(|next| all_zero(next.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::PresenceQuery { topic, accounts } => {
                validate_gossip_topic(topic)?;
                validate_account_list(accounts.as_slice(), false)
            }
            Self::PresenceQueryAnswer {
                topic,
                online_count,
                online,
            } => {
                validate_gossip_topic(topic)?;
                validate_account_list(online.as_slice(), true)?;
                if usize::try_from(*online_count).is_ok_and(|count| count < online.len()) {
                    return Err(RoomScopedSessionShapeError::InvalidPresenceQueryAnswer);
                }
                Ok(())
            }
            Self::Viewing { topic, channel } => {
                validate_gossip_topic(topic)?;
                if channel.is_some_and(|channel| all_zero(channel.as_bytes())) {
                    return Err(RoomScopedSessionShapeError::InvalidViewingChannel);
                }
                Ok(())
            }
            Self::Viewers { topic, viewers } => {
                validate_gossip_topic(topic)?;
                validate_account_list(viewers.as_slice(), true)
            }
            Self::MemberCardsRequest { topic, wanted } => {
                validate_gossip_topic(topic)?;
                let accounts: Vec<AccountId> = wanted
                    .as_slice()
                    .iter()
                    .map(|wanted| wanted.account_id)
                    .collect();
                validate_account_list(&accounts, false)
            }
            Self::MentionNotice {
                topic,
                operation_id,
            } => {
                validate_gossip_topic(topic)?;
                if all_zero(operation_id.as_bytes()) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ObjectHave { topic, objects } => {
                validate_gossip_topic(topic)?;
                let objects = objects.as_slice();
                if objects.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if objects.iter().any(|object| all_zero(object.as_bytes()))
                    || objects.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::KeyBundleFetch { hash, parts } => {
                let parts = parts.as_slice();
                if all_zero(hash) || parts.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if parts.windows(2).any(|pair| pair[0] >= pair[1]) {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::KeyBundlePart { hash, bytes, .. } => {
                if all_zero(hash) || bytes.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                Ok(())
            }
            Self::CheckpointAttestations {
                topic,
                attestations,
            } => {
                validate_gossip_topic(topic)?;
                let attestations = attestations.as_slice();
                if attestations.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                let order = |attestation: &SignedCheckpointAttestation| {
                    let unsigned = attestation.unsigned;
                    (
                        unsigned.checkpoint_operation_id,
                        unsigned.account_id,
                        unsigned.device_id,
                    )
                };
                if attestations
                    .iter()
                    .any(|attestation| attestation.validate_shape().is_err())
                    || attestations
                        .windows(2)
                        .any(|pair| order(&pair[0]) >= order(&pair[1]))
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::JoinRequestRelay { topic, entries, .. } => {
                validate_gossip_topic(topic)?;
                let entries = entries.as_slice();
                if entries.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if entries
                    .windows(2)
                    .any(|pair| pair[0].requester_account_id() >= pair[1].requester_account_id())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                if entries
                    .iter()
                    .any(|entry| entry.request.validate_shape().is_err())
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::MemberInviteRequest { nonce } => {
                if *nonce == [0; 16] {
                    return Err(RoomScopedSessionShapeError::InvalidMemberInvite);
                }
                Ok(())
            }
            Self::MemberInviteResponse { nonce, invite } => {
                if *nonce == [0; 16] || invite.as_ref().is_some_and(|invite| invite.is_empty()) {
                    return Err(RoomScopedSessionShapeError::InvalidMemberInvite);
                }
                Ok(())
            }
            Self::KeyWanted {
                epoch_id,
                device_id,
                device_generation,
                ..
            } => {
                if epoch_id.as_bytes() == &[0; 32]
                    || device_id.as_bytes() == &[0; 32]
                    || *device_generation == 0
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::ReactionStates { topic, states } => {
                validate_gossip_topic(topic)?;
                validate_reaction_states(topic, states.as_slice())
            }
            Self::ReactionStatesWant { topic, targets } => {
                validate_gossip_topic(topic)?;
                let targets = targets.as_slice();
                if targets.is_empty() {
                    return Err(RoomScopedSessionShapeError::EmptySelector);
                }
                if targets.iter().any(|target| target.as_bytes() == &[0; 32])
                    || targets.windows(2).any(|pair| pair[0] >= pair[1])
                {
                    return Err(RoomScopedSessionShapeError::InvalidSelector);
                }
                Ok(())
            }
            Self::Unknown { tag } => Err(RoomScopedSessionShapeError::UnknownFrameKind(*tag)),
        }
    }

    /// The frame's extension region, for the shapes that carry one.
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        match self {
            Self::JoinLinkRequest { ext, .. } => Some(ext),
            Self::OpsPush { ext, .. } => Some(ext),
            Self::CheckpointPagesRequest(request) => Some(&request.ext),
            Self::CheckpointPages(response) => Some(&response.ext),
            Self::HistoryPull(pull) => Some(&pull.ext),
            Self::HistoryPage(page) => Some(&page.ext),
            Self::JoinRequestRelay { ext, .. } => Some(ext),
            _ => None,
        }
    }
}

// Manual tagged encoding: every variant is a uniform (tag, slot0..slot3)
// 5-tuple so decoding never depends on Serde's own enum ordinal; unused
// slots for a variant carry a zero-byte unit, exactly as
// `room_scoped_support_fetch`'s request/response kinds already pad theirs.
impl Serialize for RoomScopedFrameKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(5)?;
        match self {
            Self::Heads {
                scope,
                generation,
                heads,
                page,
            } => {
                tuple.serialize_element(&1_u16)?;
                tuple.serialize_element(scope)?;
                tuple.serialize_element(generation)?;
                tuple.serialize_element(heads)?;
                tuple.serialize_element(page)?;
            }
            Self::OpsPush { ops, objects, ext } => {
                tuple.serialize_element(&2_u16)?;
                tuple.serialize_element(ops)?;
                tuple.serialize_element(objects)?;
                tuple.serialize_element(ext)?;
                tuple.serialize_element(&())?;
            }
            Self::WantOps { operation_ids } => {
                tuple.serialize_element(&3_u16)?;
                tuple.serialize_element(operation_ids)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::SupportFetchRequest(request) => {
                tuple.serialize_element(&4_u16)?;
                tuple.serialize_element(request)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::SupportFetchResponse(response) => {
                tuple.serialize_element(&5_u16)?;
                tuple.serialize_element(response)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::ObjectFetch { object_ids } => {
                tuple.serialize_element(&6_u16)?;
                tuple.serialize_element(object_ids)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::Objects { objects } => {
                tuple.serialize_element(&7_u16)?;
                tuple.serialize_element(objects)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::JoinRequest(request, invite_operation_id) => {
                tuple.serialize_element(&8_u16)?;
                tuple.serialize_element(request)?;
                tuple.serialize_element(invite_operation_id)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::JoinAccepted(operation) => {
                tuple.serialize_element(&9_u16)?;
                tuple.serialize_element(operation)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::Close {
                code,
                retry_after_ms,
            } => {
                tuple.serialize_element(&10_u16)?;
                tuple.serialize_element(code)?;
                tuple.serialize_element(retry_after_ms)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::AuthorityPage {
                commitment,
                envelopes,
                page_index,
                last,
            } => {
                tuple.serialize_element(&11_u16)?;
                tuple.serialize_element(commitment)?;
                tuple.serialize_element(envelopes)?;
                tuple.serialize_element(page_index)?;
                tuple.serialize_element(last)?;
            }
            Self::AttachmentPermitRequest {
                origin_operation_id,
                nonce,
                chunk_ranges,
            } => {
                tuple.serialize_element(&12_u16)?;
                tuple.serialize_element(origin_operation_id)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(chunk_ranges)?;
                tuple.serialize_element(&())?;
            }
            Self::AttachmentPermitResponse {
                origin_operation_id,
                nonce,
                result,
            } => {
                tuple.serialize_element(&13_u16)?;
                tuple.serialize_element(origin_operation_id)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(result)?;
                tuple.serialize_element(&())?;
            }
            Self::JoinLinkRequest { display_name, ext } => {
                tuple.serialize_element(&14_u16)?;
                tuple.serialize_element(display_name)?;
                tuple.serialize_element(ext)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::JoinLinkResponse { result } => {
                tuple.serialize_element(&15_u16)?;
                tuple.serialize_element(result)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::AuthorityRequest { account_id, nonce } => {
                tuple.serialize_element(&16_u16)?;
                tuple.serialize_element(account_id)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::AuthorityResponsePage {
                account_id,
                nonce,
                page,
            } => {
                tuple.serialize_element(&17_u16)?;
                tuple.serialize_element(account_id)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(page)?;
                tuple.serialize_element(&())?;
            }
            Self::AuthorityUnavailable { account_id, nonce } => {
                tuple.serialize_element(&18_u16)?;
                tuple.serialize_element(account_id)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::GossipPush {
                topic,
                entries,
                objects,
            } => {
                tuple.serialize_element(&19_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(entries)?;
                tuple.serialize_element(objects)?;
                tuple.serialize_element(&())?;
            }
            Self::GossipIHave {
                topic,
                announcements,
            } => {
                tuple.serialize_element(&20_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(announcements)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::GossipGraft {
                topic,
                operation_id,
                round,
            } => {
                tuple.serialize_element(&21_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(operation_id)?;
                tuple.serialize_element(round)?;
                tuple.serialize_element(&())?;
            }
            Self::GossipPrune { topic } => {
                tuple.serialize_element(&22_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::HeadsDigest {
                topic,
                digest,
                request,
            } => {
                tuple.serialize_element(&23_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(digest)?;
                tuple.serialize_element(request)?;
                tuple.serialize_element(&())?;
            }
            Self::VoiceState { topic, states } => {
                tuple.serialize_element(&24_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(states)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::VoiceStateRequest { topic } => {
                tuple.serialize_element(&25_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::OpsAdmitted {
                scope,
                operation_ids,
            } => {
                tuple.serialize_element(&26_u16)?;
                tuple.serialize_element(scope)?;
                tuple.serialize_element(operation_ids)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceState { topic, states } => {
                tuple.serialize_element(&27_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(states)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceRequest {
                topic,
                with_last_seen,
                after,
            } => {
                tuple.serialize_element(&28_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(with_last_seen)?;
                tuple.serialize_element(after)?;
                tuple.serialize_element(&())?;
            }
            Self::Typing { topic, signal } => {
                tuple.serialize_element(&29_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(signal)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::JoinAlreadyMember => {
                tuple.serialize_element(&30_u16)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::MemberProfiles { topic, cards } => {
                tuple.serialize_element(&31_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(cards)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::TopicPull(pull) => {
                tuple.serialize_element(&33_u16)?;
                tuple.serialize_element(pull)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::TopicPullEnd {
                topic,
                sent,
                complete,
            } => {
                tuple.serialize_element(&34_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(sent)?;
                tuple.serialize_element(complete)?;
                tuple.serialize_element(&())?;
            }
            Self::Unsupported { kind } => {
                tuple.serialize_element(&35_u16)?;
                tuple.serialize_element(kind)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresencePush { topic, entries } => {
                tuple.serialize_element(&36_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(entries)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceIHave {
                topic,
                announcements,
            } => {
                tuple.serialize_element(&37_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(announcements)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceGraft {
                topic,
                state_id,
                round,
            } => {
                tuple.serialize_element(&38_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(state_id)?;
                tuple.serialize_element(round)?;
                tuple.serialize_element(&())?;
            }
            Self::PresencePrune { topic } => {
                tuple.serialize_element(&39_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceRequestEnd { topic, next } => {
                tuple.serialize_element(&40_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(next)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceQuery { topic, accounts } => {
                tuple.serialize_element(&41_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(accounts)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::PresenceQueryAnswer {
                topic,
                online_count,
                online,
            } => {
                tuple.serialize_element(&42_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(online_count)?;
                tuple.serialize_element(online)?;
                tuple.serialize_element(&())?;
            }
            Self::Viewing { topic, channel } => {
                tuple.serialize_element(&43_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(channel)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::ViewersQuery { topic } => {
                tuple.serialize_element(&44_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::Viewers { topic, viewers } => {
                tuple.serialize_element(&45_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(viewers)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::MemberCardsRequest { topic, wanted } => {
                tuple.serialize_element(&46_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(wanted)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::MentionNotice {
                topic,
                operation_id,
            } => {
                tuple.serialize_element(&47_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(operation_id)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::ObjectHave { topic, objects } => {
                tuple.serialize_element(&48_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(objects)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::KeyBundleFetch { hash, parts } => {
                tuple.serialize_element(&49_u16)?;
                tuple.serialize_element(hash)?;
                tuple.serialize_element(parts)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::KeyBundlePart { hash, index, bytes } => {
                tuple.serialize_element(&50_u16)?;
                tuple.serialize_element(hash)?;
                tuple.serialize_element(index)?;
                tuple.serialize_element(bytes)?;
                tuple.serialize_element(&())?;
            }
            Self::CheckpointAttestations {
                topic,
                attestations,
            } => {
                tuple.serialize_element(&51_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(attestations)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::CheckpointPagesRequest(request) => {
                tuple.serialize_element(&52_u16)?;
                tuple.serialize_element(request)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::CheckpointPages(response) => {
                tuple.serialize_element(&53_u16)?;
                tuple.serialize_element(response)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::HistoryPull(pull) => {
                tuple.serialize_element(&54_u16)?;
                tuple.serialize_element(pull)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::HistoryPage(page) => {
                tuple.serialize_element(&55_u16)?;
                tuple.serialize_element(page)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::JoinRequestRelay {
                topic,
                entries,
                ext,
            } => {
                tuple.serialize_element(&56_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(entries)?;
                tuple.serialize_element(ext)?;
                tuple.serialize_element(&())?;
            }
            Self::MemberInviteRequest { nonce } => {
                tuple.serialize_element(&57_u16)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::MemberInviteResponse { nonce, invite } => {
                tuple.serialize_element(&58_u16)?;
                tuple.serialize_element(nonce)?;
                tuple.serialize_element(invite)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::KeyWanted {
                topic,
                epoch_id,
                device_id,
                device_generation,
            } => {
                tuple.serialize_element(&59_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(epoch_id)?;
                tuple.serialize_element(device_id)?;
                tuple.serialize_element(device_generation)?;
            }
            Self::ReactionStates { topic, states } => {
                tuple.serialize_element(&60_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(states)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::ReactionStatesWant { topic, targets } => {
                tuple.serialize_element(&61_u16)?;
                tuple.serialize_element(topic)?;
                tuple.serialize_element(targets)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
            Self::Unknown { tag } => {
                tuple.serialize_element(tag)?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
                tuple.serialize_element(&())?;
            }
        }
        tuple.end()
    }
}

impl<'de> Deserialize<'de> for RoomScopedFrameKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KindVisitor;
        impl<'de> Visitor<'de> for KindVisitor {
            type Value = RoomScopedFrameKind;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a tagged scoped room session frame kind")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let tag = sequence
                    .next_element::<u16>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let value = match tag {
                    1 => {
                        let scope = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let generation = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let heads = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        let page = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::Heads {
                            scope,
                            generation,
                            heads,
                            page,
                        }
                    }
                    2 => {
                        let ops = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let objects = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let ext = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::OpsPush { ops, objects, ext }
                    }
                    3 => {
                        let operation_ids = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::WantOps { operation_ids }
                    }
                    4 => {
                        let request = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::SupportFetchRequest(request)
                    }
                    5 => {
                        let response = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::SupportFetchResponse(response)
                    }
                    6 => {
                        let object_ids = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::ObjectFetch { object_ids }
                    }
                    7 => {
                        let objects = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::Objects { objects }
                    }
                    8 => {
                        let request = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let invite_operation_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::JoinRequest(request, invite_operation_id)
                    }
                    9 => {
                        let operation = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::JoinAccepted(operation)
                    }
                    10 => {
                        let code = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let retry_after_ms = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::Close {
                            code,
                            retry_after_ms,
                        }
                    }
                    11 => {
                        let commitment = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let envelopes = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let page_index = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        let last = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AuthorityPage {
                            commitment,
                            envelopes,
                            page_index,
                            last,
                        }
                    }
                    12 => {
                        let origin_operation_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let chunk_ranges = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AttachmentPermitRequest {
                            origin_operation_id,
                            nonce,
                            chunk_ranges,
                        }
                    }
                    13 => {
                        let origin_operation_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let result = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AttachmentPermitResponse {
                            origin_operation_id,
                            nonce,
                            result,
                        }
                    }
                    14 => {
                        let display_name = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let ext = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::JoinLinkRequest { display_name, ext }
                    }
                    15 => {
                        let result = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::JoinLinkResponse { result }
                    }
                    16 => {
                        let account_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AuthorityRequest { account_id, nonce }
                    }
                    17 => {
                        let account_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let page = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AuthorityResponsePage {
                            account_id,
                            nonce,
                            page,
                        }
                    }
                    18 => {
                        let account_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::AuthorityUnavailable { account_id, nonce }
                    }
                    19 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let entries = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let objects = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::GossipPush {
                            topic,
                            entries,
                            objects,
                        }
                    }
                    20 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let announcements = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::GossipIHave {
                            topic,
                            announcements,
                        }
                    }
                    21 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let operation_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let round = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::GossipGraft {
                            topic,
                            operation_id,
                            round,
                        }
                    }
                    22 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::GossipPrune { topic }
                    }
                    23 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let digest = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let request = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::HeadsDigest {
                            topic,
                            digest,
                            request,
                        }
                    }
                    24 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let states = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::VoiceState { topic, states }
                    }
                    25 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::VoiceStateRequest { topic }
                    }
                    26 => {
                        let scope = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let operation_ids = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::OpsAdmitted {
                            scope,
                            operation_ids,
                        }
                    }
                    27 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let states = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::PresenceState { topic, states }
                    }
                    28 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let with_last_seen = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let after = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::PresenceRequest {
                            topic,
                            with_last_seen,
                            after,
                        }
                    }
                    29 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let signal = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::Typing { topic, signal }
                    }
                    30 => {
                        for index in 1..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::JoinAlreadyMember
                    }
                    31 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let cards = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::MemberProfiles { topic, cards }
                    }
                    33 => {
                        let pull = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::TopicPull(pull)
                    }
                    34 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let sent = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let complete = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::TopicPullEnd {
                            topic,
                            sent,
                            complete,
                        }
                    }
                    35 => {
                        let kind = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::Unsupported { kind }
                    }
                    36 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let entries = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::PresencePush { topic, entries }
                    }
                    37 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let announcements = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::PresenceIHave {
                            topic,
                            announcements,
                        }
                    }
                    38 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let state_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let round = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::PresenceGraft {
                            topic,
                            state_id,
                            round,
                        }
                    }
                    39 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::PresencePrune { topic }
                    }
                    40 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let next = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::PresenceRequestEnd { topic, next }
                    }
                    41 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let accounts = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::PresenceQuery { topic, accounts }
                    }
                    42 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let online_count = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let online = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::PresenceQueryAnswer {
                            topic,
                            online_count,
                            online,
                        }
                    }
                    43 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let channel = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::Viewing { topic, channel }
                    }
                    44 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::ViewersQuery { topic }
                    }
                    45 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let viewers = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::Viewers { topic, viewers }
                    }
                    46 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let wanted = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::MemberCardsRequest { topic, wanted }
                    }
                    47 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let operation_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::MentionNotice {
                            topic,
                            operation_id,
                        }
                    }
                    48 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let objects = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::ObjectHave { topic, objects }
                    }
                    49 => {
                        let hash = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let parts = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::KeyBundleFetch { hash, parts }
                    }
                    50 => {
                        let hash = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let index = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let bytes = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::KeyBundlePart { hash, index, bytes }
                    }
                    51 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let attestations = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::CheckpointAttestations {
                            topic,
                            attestations,
                        }
                    }
                    52 => {
                        let request = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::CheckpointPagesRequest(request)
                    }
                    53 => {
                        let response = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::CheckpointPages(response)
                    }
                    54 => {
                        let pull = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::HistoryPull(pull)
                    }
                    55 => {
                        let page = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::HistoryPage(page)
                    }
                    56 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let entries = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let ext = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        sequence
                            .next_element::<()>()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::JoinRequestRelay {
                            topic,
                            entries,
                            ext,
                        }
                    }
                    57 => {
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        for index in 2..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::MemberInviteRequest { nonce }
                    }
                    58 => {
                        let nonce = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let invite = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        RoomScopedFrameKind::MemberInviteResponse { nonce, invite }
                    }
                    59 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let epoch_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                        let device_id = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(3, &self))?;
                        let device_generation = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(4, &self))?;
                        RoomScopedFrameKind::KeyWanted {
                            topic,
                            epoch_id,
                            device_id,
                            device_generation,
                        }
                    }
                    60 | 61 => {
                        let topic = sequence
                            .next_element()?
                            .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                        let kind = if tag == 60 {
                            RoomScopedFrameKind::ReactionStates {
                                topic,
                                states: sequence
                                    .next_element()?
                                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
                            }
                        } else {
                            RoomScopedFrameKind::ReactionStatesWant {
                                topic,
                                targets: sequence
                                    .next_element()?
                                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
                            }
                        };
                        for index in 3..=4 {
                            sequence
                                .next_element::<()>()?
                                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
                        }
                        kind
                    }
                    // Not this build's to read past: the frame stops here,
                    // and the codec reports it unknown.
                    tag => RoomScopedFrameKind::Unknown { tag },
                };
                Ok(value)
            }
        }
        deserializer.deserialize_tuple(5, KindVisitor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedFrame {
    pub version: WireVersion,
    pub kind: RoomScopedFrameKind,
}

impl RoomScopedFrame {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if self.version.code() != WireVersion::new().code() {
            return Err(RoomScopedSessionShapeError::VersionMismatch);
        }
        self.kind.validate_shape()
    }
}

impl private::Sealed for RoomScopedHello {}
impl CanonicalBody for RoomScopedHello {
    const BODY_NAME: &'static str = "room-scoped-hello-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_HELLO_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedHello::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped hello"))
    }
}

impl private::Sealed for RoomScopedTranscript {}
impl CanonicalBody for RoomScopedTranscript {
    const BODY_NAME: &'static str = "room-scoped-transcript-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_TRANSCRIPT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedTranscript::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped transcript"))
    }
}

impl private::Sealed for RoomScopedProofUnsigned {}
impl CanonicalBody for RoomScopedProofUnsigned {
    const BODY_NAME: &'static str = "room-scoped-proof-unsigned-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedProofUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped proof"))
    }
}

impl private::Sealed for SignedRoomScopedProof {}
impl CanonicalBody for SignedRoomScopedProof {
    const BODY_NAME: &'static str = "room-scoped-proof-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedRoomScopedProof::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed room scoped proof"))
    }
}

impl private::Sealed for RoomScopedReady {}
impl CanonicalBody for RoomScopedReady {
    const BODY_NAME: &'static str = "room-scoped-ready-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedReady::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped ready"))
    }
}

impl private::Sealed for RoomScopedFrame {}
impl CanonicalBody for RoomScopedFrame {
    const BODY_NAME: &'static str = "room-scoped-frame-v1";
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_BYTES;
    const MAX_EXTENSION_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        self.kind.extensions()
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedFrame::validate_shape(self).map_err(|error| match error {
            RoomScopedSessionShapeError::UnknownFrameKind(tag) => CanonicalShapeError::unknown(tag),
            _ => CanonicalShapeError::new("invalid room scoped frame"),
        })
    }
}

impl WireBody for RoomScopedHello {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

impl WireBody for SignedRoomScopedProof {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

impl WireBody for RoomScopedReady {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

impl WireBody for RoomScopedFrame {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedSessionShapeError {
    #[error("room scoped session carrier version does not match the current wire version")]
    VersionMismatch,
    #[error("room scoped session role code is unknown")]
    UnknownRole,
    #[error("room scoped session close code is unknown")]
    UnknownCloseCode,
    #[error("room scoped hello room id must not be zero")]
    ZeroRoomId,
    #[error("room scoped hello account id must not be zero")]
    ZeroAccountId,
    #[error("room scoped hello device id must not be zero")]
    ZeroDeviceId,
    #[error("room scoped hello device generation must be nonzero")]
    ZeroDeviceGeneration,
    #[error("room scoped hello manifest id must not be zero")]
    ZeroManifestId,
    #[error("room scoped hello device signing key must not be zero")]
    ZeroSigningKey,
    #[error("room scoped hello requested scopes must be nonempty, valid, and within this room")]
    InvalidRequestedScopes,
    #[error("room scoped hello nonce must not be zero")]
    ZeroNonce,
    #[error("room scoped hello issued/expiry window is invalid")]
    InvalidLifetime,
    #[error("room scoped session peers selected different rooms")]
    RoomMismatch,
    #[error("room scoped session peers reused one nonce")]
    NonceReuse,
    #[error("room scoped session peers reused one account/device/generation")]
    DeviceReuse,
    #[error("room scoped session transcript digest must not be zero")]
    ZeroTranscriptDigest,
    #[error("room scoped session exporter binding must not be zero")]
    ZeroExporterBinding,
    #[error("room scoped session proof signature must not be zero")]
    ZeroSignature,
    #[error("room scoped heads scope or generation is invalid or does not match")]
    InvalidScope,
    #[error("room scoped heads must be nonzero, strictly sorted and bounded")]
    InvalidHeads,
    #[error("room scoped operation push entry failed integrity checks")]
    InvalidOperation,
    #[error("room scoped object push entry is invalid")]
    InvalidObject,
    #[error("room scoped object push ciphertext length does not match its commitment")]
    ObjectCiphertextLengthMismatch,
    #[error("room scoped id selector must not be empty")]
    EmptySelector,
    #[error("room scoped id selector must be nonzero and strictly sorted")]
    InvalidSelector,
    #[error("room scoped join request is invalid or does not match its invite reference")]
    InvalidJoinRequest,
    #[error("room scoped join acceptance failed integrity checks")]
    InvalidJoinAcceptance,
    #[error("room scoped close retry-after is invalid for its code")]
    InvalidCloseRetryAfter,
    #[error("room scoped authority-page commitment is malformed")]
    InvalidAuthorityCommitment,
    #[error("room scoped authority-page envelopes are invalid, empty, or not strictly sorted")]
    InvalidAuthorityEnvelopes,
    #[error("room scoped attachment permit refusal code is unknown")]
    UnknownAttachmentPermitRefusal,
    #[error("room scoped attachment permit grant content id, hash or byte count is invalid")]
    InvalidAttachmentPermitGrant,
    #[error(
        "room scoped attachment permit request origin id or nonce must not be zero and its chunk \
         ranges must be canonical"
    )]
    InvalidAttachmentPermitRequest,
    #[error("room scoped attachment permit response is invalid or does not match its request")]
    InvalidAttachmentPermitResponse,
    #[error("room scoped join-link refusal code is unknown")]
    UnknownJoinLinkRefusal,
    #[error("room scoped join-link display name must be nonempty with no control characters")]
    InvalidJoinLinkDisplayName,
    #[error(
        "room scoped join-link note must be nonempty, trimmed, within its character bound and \
         free of control characters other than a line break"
    )]
    InvalidJoinLinkNote,
    /// P-RANGED-HISTORY D3.
    #[error(
        "room scoped not-held chains must be nonzero, held from above position 1 and ascending"
    )]
    InvalidNotHeld,
    #[error("room scoped join-link invite operation failed integrity checks")]
    InvalidJoinLinkInvite,
    #[error("room scoped authority request/unavailable account id or nonce must not be zero")]
    InvalidAuthorityRequest,
    #[error("room scoped gossip topic must not be zero")]
    InvalidGossipTopic,
    #[error("room scoped gossip round exceeds the highest delivery round")]
    InvalidGossipRound,
    #[error("room scoped gossip push must carry at least one operation")]
    EmptyGossipPush,
    #[error("room scoped gossip push operation does not belong to the frame's topic")]
    GossipTopicMismatch,
    #[error("room scoped heads digest must not be zero")]
    InvalidHeadsDigest,
    #[error("room scoped voice state frame must carry at least one state")]
    EmptyVoiceStates,
    #[error("room scoped voice state is malformed")]
    InvalidVoiceState,
    #[error("room scoped voice state does not belong to the frame's topic")]
    VoiceStateTopicMismatch,
    #[error("room scoped voice states must be strictly ascending by account then device")]
    InvalidVoiceStateOrder,
    #[error("room scoped presence state frame must carry at least one state")]
    EmptyPresenceStates,
    #[error("room scoped presence state is malformed")]
    InvalidPresenceState,
    #[error("room scoped presence state does not belong to the frame's topic")]
    PresenceStateTopicMismatch,
    #[error("room scoped presence states must be strictly ascending by account then device")]
    InvalidPresenceStateOrder,
    #[error("room scoped typing signal is malformed")]
    InvalidTypingSignal,
    #[error("room scoped typing signal does not belong to the frame's topic")]
    TypingSignalTopicMismatch,
    #[error("room scoped ops-admitted scope must be a valid writer lane")]
    InvalidOpsAdmittedScope,
    #[error("room scoped member profiles frame must carry at least one card")]
    EmptyMemberProfileCards,
    #[error("room scoped member profile card is malformed")]
    InvalidMemberProfileCard,
    #[error("room scoped member profile card does not belong to the frame's topic")]
    MemberProfileCardTopicMismatch,
    #[error("room scoped member profile cards must be strictly ascending by account")]
    InvalidMemberProfileCardOrder,
    /// R-FRIEND-1.
    #[error("room scoped member invite nonce must not be zero and a present invite not empty")]
    InvalidMemberInvite,
    #[error("room scoped presence query answer counts fewer online members than it names")]
    InvalidPresenceQueryAnswer,
    #[error("room scoped viewing notice names a zero channel")]
    InvalidViewingChannel,
    #[error("room scoped topic pull part code is unknown")]
    UnknownTopicPullPart,
    #[error("room scoped topic pull window must be 1 to 256 operations")]
    InvalidTopicPullWindow,
    #[error("room scoped topic pull tips must be nonzero and strictly ascending")]
    InvalidTopicPullTips,
    #[error("room scoped topic pull continuation names tips, ranges or objects")]
    InvalidTopicPullContinuation,
    #[error("room scoped topic pull objects range is missing, empty or misplaced")]
    InvalidTopicPullObjectsRange,
    #[error("room scoped topic pull end counts more operations than a window holds")]
    InvalidTopicPullEnd,
    #[error("room scoped unsupported answer names no frame kind")]
    InvalidUnsupportedKind,
    #[error("room scoped frame kind {0} is unknown to this build")]
    UnknownFrameKind(u16),
    #[error(transparent)]
    SupportFetch(#[from] RoomScopedSupportFetchError),
}

#[cfg(test)]
mod checkpoint_page_carrier_tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};

    fn golden(value: &str) -> Vec<u8> {
        let value = value.trim();
        (0..value.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn checkpoint_page_carriers_have_frozen_goldens_and_bounded_shapes() {
        let request = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::CheckpointPagesRequest(RoomScopedCheckpointPagesRequest {
                checkpoint: RoomOperationId::from_bytes([0x44; 32]),
                list: 1,
                page: 0,
                ext: Default::default(),
            }),
        };
        let bytes = encode_canonical_body(&request).unwrap();
        assert_eq!(
            bytes,
            golden(include_str!(
                "../../../testdata/wire-v1/governance-checkpoint-pages-request.hex"
            ))
        );
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
            request
        );
        let response = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::CheckpointPages(RoomScopedCheckpointPages {
                checkpoint: RoomOperationId::from_bytes([0x44; 32]),
                list: 2,
                page: 0,
                page_count: 1,
                page_bytes: BoundedBytes::new(vec![0, 0, 0, 1, 7]).unwrap(),
                proof: BoundedVec::new(vec![]).unwrap(),
                stub_details: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            }),
        };
        let bytes = encode_canonical_body(&response).unwrap();
        assert_eq!(
            bytes,
            golden(include_str!(
                "../../../testdata/wire-v1/governance-checkpoint-pages-response.hex"
            ))
        );
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
            response
        );
        if let RoomScopedFrameKind::CheckpointPages(mut malformed) = response.kind {
            malformed.page = malformed.page_count;
            assert!(malformed.validate_shape().is_err());
            malformed.page = 0;
            malformed.list = CheckpointList::Stubs.code();
            assert!(
                malformed.validate_shape().is_err(),
                "one stub entry must carry exactly one detail"
            );
        }
        assert!(
            BoundedBytes::<CHECKPOINT_PAGE_BYTES>::new(vec![0; CHECKPOINT_PAGE_BYTES + 1]).is_err()
        );
        assert!(
            BoundedVec::<[u8; 32], MAX_CHECKPOINT_PROOF_DEPTH>::new(vec![
                [0; 32];
                MAX_CHECKPOINT_PROOF_DEPTH
                    + 1
            ])
            .is_err()
        );
    }
}

#[cfg(test)]
mod history_carrier_tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};
    fn bytes(value: &str) -> Vec<u8> {
        let value = value.trim();
        (0..value.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
            .collect()
    }
    fn bound() -> RoomScopedHistoryExt {
        RoomScopedHistoryExt {
            request_nonce: Some([0x71; 16]),
            ..Default::default()
        }
    }
    #[test]
    fn history_pull_and_final_empty_page_goldens_are_canonical() {
        let pull = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                topic: RoomScopeId::from_bytes([0x66; 32]),
                since_ms: 30,
                before: None,
                max_ops: 8,
                ext: bound(),
            }),
        };
        let encoded = encode_canonical_body(&pull).unwrap();
        assert_eq!(
            encoded,
            bytes(include_str!(
                "../../../testdata/wire-v1/space-history-pull-bound.hex"
            ))
        );
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            pull
        );
        let page = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPage(RoomScopedHistoryPage {
                topic: RoomScopeId::from_bytes([0x66; 32]),
                operations: RoomScopedOpsList::new(vec![]).unwrap(),
                objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
                next: None,
                floors: BoundedVec::new(vec![]).unwrap(),
                ext: bound(),
            }),
        };
        let encoded = encode_canonical_body(&page).unwrap();
        assert_eq!(
            encoded,
            bytes(include_str!(
                "../../../testdata/wire-v1/space-history-page-empty-bound.hex"
            ))
        );
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&encoded).unwrap(),
            page
        );
        if let RoomScopedFrameKind::HistoryPull(mut malformed) = pull.kind {
            malformed.max_ops = 0;
            assert!(
                RoomScopedFrameKind::HistoryPull(malformed)
                    .validate_shape()
                    .is_err()
            );
        }
    }
}

#[cfg(test)]
mod history_request_nonce_tests {
    use super::*;
    use crate::codec::{decode_canonical_body, encode_canonical_body};
    fn hex(text: &str) -> Vec<u8> {
        let text = text.trim();
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }
    #[test]
    fn history_request_and_page_require_their_request_nonce() {
        for bound in [
            include_str!("../../../testdata/wire-v1/space-history-pull-bound.hex"),
            include_str!("../../../testdata/wire-v1/space-history-page-empty-bound.hex"),
        ] {
            let bytes = hex(bound);
            let mut frame = decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap();
            assert_eq!(encode_canonical_body(&frame).unwrap(), bytes);
            let mut unbound = frame.clone();
            match &mut unbound.kind {
                RoomScopedFrameKind::HistoryPull(pull) => pull.ext.request_nonce = None,
                RoomScopedFrameKind::HistoryPage(page) => page.ext.request_nonce = None,
                _ => panic!("history golden"),
            }
            assert!(unbound.validate_shape().is_err());
            assert!(encode_canonical_body(&unbound).is_err());
            // The unbound encoding is the bound one without its extension region.
            let unbound_bytes = &bytes[..bytes.len() - 19];
            assert!(decode_canonical_body::<RoomScopedFrame>(unbound_bytes).is_err());
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(decode_canonical_body::<RoomScopedFrame>(&trailing).is_err());
            let mut malformed = bytes.clone();
            *malformed.last_mut().unwrap() = 0;
            // A changed nonce is another valid request, not authority. Only
            // a wrong size/trailing entry is a canonical codec error.
            assert_ne!(
                decode_canonical_body::<RoomScopedFrame>(&malformed).unwrap(),
                frame
            );
            let mut wrong_size = bytes;
            let length_at = wrong_size.len() - 17;
            wrong_size[length_at] = 17;
            wrong_size.push(1);
            assert!(decode_canonical_body::<RoomScopedFrame>(&wrong_size).is_err());
            let ext = match &mut frame.kind {
                RoomScopedFrameKind::HistoryPull(pull) => &mut pull.ext,
                RoomScopedFrameKind::HistoryPage(page) => &mut page.ext,
                _ => unreachable!(),
            };
            ext.request_nonce = Some([0; 16]);
            assert!(frame.validate_shape().is_err());
        }
    }
}

#[cfg(test)]
mod pending_since_tests {
    //! #35: `pending_since_ms` is an ignorable field of a join-link request's
    //! extension region: a reader that knows it not keeps the rest.

    use super::*;
    use crate::codec::ExtensionRegion;

    extensions! {
        /// The region as a build from before `pending_since_ms` reads it.
        pub struct JoinLinkRequestExtBefore {
            2 => note: RoomScopedJoinLinkNote,
            5 => proof: RoomJoinLinkProof,
            6 => work: RoomJoinLinkWork,
            7 => request: Box<SignedRoomJoinLinkRequest>,
        }
    }

    #[test]
    fn a_reader_without_pending_since_skips_it_and_keeps_the_rest() {
        let note = RoomScopedJoinLinkNote::new("Hi".to_owned()).unwrap();
        let newer = JoinLinkRequestExt {
            note: Some(note.clone()),
            pending_since_ms: Some(1_234),
            ..JoinLinkRequestExt::default()
        };
        let bytes = postcard::to_allocvec(&newer).unwrap();
        let older: JoinLinkRequestExtBefore = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(older.note, Some(note));
        assert_eq!(older.unknown.len(), 1);
        assert_eq!(older.unknown_critical(), None);
        let again: JoinLinkRequestExt = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(again, newer);
    }
}
