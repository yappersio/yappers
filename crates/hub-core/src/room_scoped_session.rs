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

use crate::wire::{closed_u16_registry, open_u16_registry};
use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    app_realtime::AppRealtimeFrame,
    bot_interaction::{BotInteraction, BotInteractionReply},
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_object::ChannelObjectCommitment,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        UnknownPart, WireBody, encode_canonical_body, extensions, private,
    },
    content::{CONTENT_CONTAINER_PREFIX_BYTES, CONTENT_MAX_CIPHERTEXT_BYTES},
    governance::GovernanceEnvelope,
    governance_checkpoint::SignedCheckpointAttestation,
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, ContentId, DeviceId, ManifestId,
        RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    limits::{
        CHECKPOINT_ATTESTATIONS_KEPT, QR_HUB_CARD_PAYLOAD_BYTES,
        ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES, ROOM_SCOPED_JOIN_LINK_NOTE_BYTES,
        ROOM_SCOPED_JOIN_LINK_NOTE_CHARS, ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS,
        ROOM_SCOPED_SESSION_APP_LIVE_PEERS, ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES,
        ROOM_SCOPED_SESSION_CONTROL_TTL_MS, ROOM_SCOPED_SESSION_FRAME_BYTES,
        ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES, ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS,
        ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND, ROOM_SCOPED_SESSION_HEADS_PER_PAGE,
        ROOM_SCOPED_SESSION_HELLO_BYTES, ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS,
        ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES, ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS,
        ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES, ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED,
        ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS, ROOM_SCOPED_SESSION_NOT_HELD_CHAINS,
        ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES, ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS,
        ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH, ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS,
        ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS, ROOM_SCOPED_SESSION_PRESENCE_STATES,
        ROOM_SCOPED_SESSION_PROOF_BYTES, ROOM_SCOPED_SESSION_REQUESTED_SCOPES,
        ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS, ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS,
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
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::{RoomScopedOperationShapeError, SignedRoomScopedOperation},
    room_scoped_poll::{
        ROOM_SCOPED_POLL_DEFINITION_BYTES, ROOM_SCOPED_POLL_END_BYTES, ROOM_SCOPED_POLL_VOTE_BYTES,
        RoomScopedPollDefinitionState, RoomScopedPollEndState, RoomScopedPollVoteState,
    },
    room_scoped_reaction::{ROOM_SCOPED_REACTION_STATE_BYTES, RoomScopedReactionState},
    room_target_join::SignedRoomTargetJoinRequest,
    space_blob_get::{SpaceBlobChunkRanges, validate_chunk_ranges},
    typing_signal::SignedTypingSignal,
    voice_state::SignedVoiceState,
    webxdc::WebxdcInstanceId,
    wire::{
        Ed25519PublicKey, Ed25519Signature, RoomScopedAttachmentPermitNonce,
        RoomScopedSessionExporterBinding, RoomScopedSessionNonce,
        RoomScopedSessionTranscriptDigest, WireVersion,
    },
};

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

/// An operation a frame carries must pass integrity. One naming a scope or grant kind this build
/// does not know is unknown, never malformed (P-FORWARD-COMPAT D3): `malformed` is the error of
/// any other failure.
fn validate_operation_entry(
    operation: &SignedRoomScopedOperation,
    malformed: RoomScopedSessionShapeError,
) -> Result<(), RoomScopedSessionShapeError> {
    match operation.validate_integrity() {
        Ok(()) => Ok(()),
        Err(RoomScopedOperationShapeError::UnknownKind(code)) => Err(
            RoomScopedSessionShapeError::UnknownOperation(UnknownPart::Kind(code)),
        ),
        Err(_) => Err(malformed),
    }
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
        validate_operation_entry(operation, RoomScopedSessionShapeError::InvalidOperation)?;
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

fn validate_reaction_targets(
    targets: &[RoomScopedReactionSummary],
    cursor: Option<&RoomScopedReactionCursor>,
) -> Result<(), RoomScopedSessionShapeError> {
    if targets.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    if targets
        .iter()
        .any(|summary| summary.target.as_bytes() == &[0; 32])
        || targets
            .windows(2)
            .any(|pair| pair[0].target >= pair[1].target)
        || cursor.is_some_and(|cursor| {
            cursor.reactor.as_bytes() == &[0; 32]
                || !targets
                    .iter()
                    .any(|summary| summary.target == cursor.target)
        })
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    Ok(())
}

/// Polls: every carried state must be well formed, belong to `topic` and name
/// the page's `target`; votes run strictly ascending by voter, behind `next`.
fn validate_poll_states(
    topic: &RoomScopeId,
    poll: &RoomScopedPollStatePage,
) -> Result<(), RoomScopedSessionShapeError> {
    let target = poll.target;
    if all_zero(target.as_bytes())
        || (poll.definition.is_none() && poll.end.is_none() && poll.votes.is_empty())
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    if poll.definition.as_ref().is_some_and(|definition| {
        definition.validate_shape().is_err()
            || definition.unsigned.topic().ok().as_ref() != Some(topic)
            || definition.unsigned.target_create_operation_id != target
    }) {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    if poll.end.as_ref().is_some_and(|end| {
        end.validate_shape().is_err()
            || end.unsigned.topic().ok().as_ref() != Some(topic)
            || end.unsigned.target_create_operation_id != target
    }) {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    for vote in poll.votes.as_slice() {
        if vote.validate_shape().is_err()
            || vote.unsigned.topic().ok().as_ref() != Some(topic)
            || vote.unsigned.target_create_operation_id != target
        {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
    }
    if poll
        .votes
        .as_slice()
        .windows(2)
        .any(|pair| pair[0].unsigned.voter_account_id >= pair[1].unsigned.voter_account_id)
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    if let Some(next) = &poll.next
        && (next.target != target
            || all_zero(next.voter.as_bytes())
            || poll
                .votes
                .as_slice()
                .last()
                .is_some_and(|last| last.unsigned.voter_account_id >= next.voter))
    {
        return Err(RoomScopedSessionShapeError::InvalidSelector);
    }
    Ok(())
}

/// Polls: targets run strictly ascending, name a live operation and a nonzero
/// end when present; a cursor names one of them and a nonzero voter.
fn validate_poll_targets(
    targets: &[RoomScopedPollSummary],
    cursor: Option<&RoomScopedPollCursor>,
) -> Result<(), RoomScopedSessionShapeError> {
    if targets.is_empty() {
        return Err(RoomScopedSessionShapeError::EmptySelector);
    }
    if targets
        .iter()
        .any(|summary| summary.target.as_bytes() == &[0; 32] || summary.ended_at_ms == Some(0))
        || targets
            .windows(2)
            .any(|pair| pair[0].target >= pair[1].target)
        || cursor.is_some_and(|cursor| {
            all_zero(cursor.voter.as_bytes())
                || !targets
                    .iter()
                    .any(|summary| summary.target == cursor.target)
        })
    {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedFrame {
    pub version: WireVersion,
    pub kind: RoomScopedFrameKind,
}

impl RoomScopedFrame {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        self.kind.validate_shape()
    }
}

impl private::Sealed for RoomScopedHello {}
impl CanonicalBody for RoomScopedHello {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-scoped-hello-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_HELLO_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedHello::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped hello"))
    }
}

impl private::Sealed for RoomScopedTranscript {}
impl CanonicalBody for RoomScopedTranscript {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.initiator)?;
        crate::codec::validate_nested_body(&value.responder)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "room-scoped-transcript-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_TRANSCRIPT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedTranscript::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped transcript"))
    }
}

impl private::Sealed for RoomScopedProofUnsigned {}
impl CanonicalBody for RoomScopedProofUnsigned {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-scoped-proof-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedProofUnsigned::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped proof"))
    }
}

impl private::Sealed for SignedRoomScopedProof {}
impl CanonicalBody for SignedRoomScopedProof {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "room-scoped-proof-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedRoomScopedProof::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid signed room scoped proof"))
    }
}

impl private::Sealed for RoomScopedReady {}
impl CanonicalBody for RoomScopedReady {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-scoped-ready-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_PROOF_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedReady::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room scoped ready"))
    }
}

impl private::Sealed for RoomScopedFrame {}
impl CanonicalBody for RoomScopedFrame {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        value.kind.validate_nested_regions()?;
        Ok(())
    }

    const BODY_NAME: &'static str = "room-scoped-frame-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        self.kind.extensions()
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomScopedFrame::validate_shape(self).map_err(|error| match error {
            RoomScopedSessionShapeError::UnknownFrameKind(tag) => CanonicalShapeError::unknown(tag),
            RoomScopedSessionShapeError::UnknownScope(code) => CanonicalShapeError::unknown(code),
            RoomScopedSessionShapeError::UnknownObject(part)
            | RoomScopedSessionShapeError::UnknownOperation(part) => {
                CanonicalShapeError::from_unknown(part)
            }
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
    #[error("room scoped heads scope kind {0} is unknown to this build")]
    UnknownScope(u16),
    #[error("room scoped heads scope or generation is invalid or does not match")]
    InvalidScope,
    #[error("room scoped heads must be nonzero, strictly sorted and bounded")]
    InvalidHeads,
    #[error("room scoped operation push entry failed integrity checks")]
    InvalidOperation,
    #[error("room scoped object push entry is invalid")]
    InvalidObject,
    /// P-FORWARD-COMPAT: an object whose identity kind this build does not know is skipped alone.
    #[error("room scoped object push entry names an unknown kind: {0:?}")]
    UnknownObject(UnknownPart),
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
    #[error("room scoped app live frame names a zero channel, instance or live session")]
    InvalidAppLive,
    #[error("room scoped bot interaction or reply is invalid")]
    InvalidBotInteraction,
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
    /// P-FORWARD-COMPAT: an operation the frame carries names a kind this build does not know.
    #[error("room scoped frame carries an operation unknown to this build: {0:?}")]
    UnknownOperation(UnknownPart),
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
            order: Some(1),
            ..Default::default()
        }
    }
    /// Prints the two history vectors after a wire change (W1-W3): run with
    /// `--ignored`.
    #[test]
    #[ignore = "manual golden fixture regeneration"]
    fn print_history_vectors() {
        let hex = |bytes: &[u8]| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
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
        println!(
            "space-history-pull-bound.hex={}",
            hex(&encode_canonical_body(&pull).unwrap())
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
        println!(
            "space-history-page-empty-bound.hex={}",
            hex(&encode_canonical_body(&page).unwrap())
        );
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

#[cfg(test)]
mod tolerant_frame_tests {
    //! P-FORWARD-COMPAT: a frame carrying an operation this build does not know keeps the ones it
    //! knows and names the others; malformed frames stay refused.

    use super::*;
    use crate::{
        codec::{decode_canonical_body, encode_canonical_body_preserving_unknown},
        domains::IdentifierDomain,
        ids::ChainRef,
        room_scoped_operation::{RoomScopedGrantKind, RoomScopedOperationIdBody},
    };

    fn vector(name: &str) -> Vec<u8> {
        let hex = include_str!("../../../testdata/wire-v1/channel-publication-vectors.txt")
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .unwrap();
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    /// A validly shaped writer-lane operation; its signature is never checked here.
    fn known() -> SignedRoomScopedOperation {
        SignedRoomScopedOperation {
            version: WireVersion::new(),
            unsigned: decode_canonical_body(&vector("create.unsigned")).unwrap(),
            device_signature: Ed25519Signature::from_bytes([1; 64]),
        }
    }

    /// `known()` with its id body changed by `change`, carrying the id of what it became.
    fn changed(change: impl FnOnce(&mut RoomScopedOperationIdBody)) -> SignedRoomScopedOperation {
        let mut operation = known();
        change(&mut operation.unsigned.id_body);
        let id_body = &operation.unsigned.id_body;
        let id_body = encode_canonical_body_preserving_unknown(id_body).unwrap();
        operation.unsigned.operation_id = RoomOperationId::from_bytes(blake3::derive_key(
            IdentifierDomain::RoomScopedOperation.as_str(),
            &id_body,
        ));
        operation
    }

    /// A newer build's operation: a critical extension field this build does not know.
    fn critical_field() -> SignedRoomScopedOperation {
        changed(|body| body.ext.unknown.push(7, vec![1]))
    }

    /// A newer build's operation: a scope kind this build does not know.
    fn unknown_scope_kind() -> SignedRoomScopedOperation {
        changed(|body| body.scope.kind = RoomScopeKind::from_code(99).unwrap())
    }

    fn frame(kind: RoomScopedFrameKind) -> Vec<u8> {
        encode_canonical_body_preserving_unknown(&RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        })
        .unwrap()
    }

    /// The bytes of a frame the encoder refuses to write, in canonical form: Postcard's, less the
    /// trailing zero of an empty final region when `region_last` says the frame ends in one.
    fn raw_frame(kind: RoomScopedFrameKind, region_last: bool) -> Vec<u8> {
        let mut bytes = postcard::to_allocvec(&RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        })
        .unwrap();
        if region_last {
            assert_eq!(bytes.pop(), Some(0));
        }
        bytes
    }

    fn ops_push(ops: Vec<SignedRoomScopedOperation>) -> RoomScopedFrameKind {
        RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(ops).unwrap(),
            objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
            ext: OpsPushExt::default(),
        }
    }

    fn topic() -> RoomScopeId {
        derive_room_scoped_gossip_topic(&known().unsigned.id_body.scope)
            .unwrap()
            .unwrap()
    }

    fn gossip_push(operations: Vec<SignedRoomScopedOperation>) -> RoomScopedFrameKind {
        let entries = operations
            .into_iter()
            .map(|operation| RoomScopedGossipPushEntry {
                round: 1,
                operation,
            })
            .collect();
        RoomScopedFrameKind::GossipPush {
            topic: topic(),
            entries: RoomScopedGossipPushEntries::new(entries).unwrap(),
            objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
        }
    }

    fn id(operation: &SignedRoomScopedOperation) -> RoomOperationId {
        operation.unsigned.operation_id
    }

    #[test]
    fn an_ops_push_keeps_the_operations_it_knows_and_names_the_others() {
        let bytes = frame(ops_push(vec![
            known(),
            critical_field(),
            unknown_scope_kind(),
        ]));
        assert!(matches!(
            decode_canonical_body::<RoomScopedFrame>(&bytes),
            Err(CanonicalWireError::Unknown(_))
        ));
        let read = decode_room_scoped_frame(&bytes).unwrap();
        assert_eq!(
            read.frame.unwrap().kind,
            ops_push(vec![known()]),
            "the known operation is kept"
        );
        assert_eq!(
            read.not_understood,
            vec![id(&critical_field()), id(&unknown_scope_kind())]
        );
        // A frame of known operations alone reads as it is.
        let read = decode_room_scoped_frame(&frame(ops_push(vec![known()]))).unwrap();
        assert_eq!(read.frame.unwrap().kind, ops_push(vec![known()]));
        assert!(read.not_understood.is_empty());
    }

    #[test]
    fn a_gossip_push_of_unknown_operations_alone_keeps_nothing() {
        let read =
            decode_room_scoped_frame(&frame(gossip_push(vec![known(), unknown_scope_kind()])))
                .unwrap();
        assert_eq!(read.frame.unwrap().kind, gossip_push(vec![known()]));
        assert_eq!(read.not_understood, vec![id(&unknown_scope_kind())]);
        let read = decode_room_scoped_frame(&frame(gossip_push(vec![critical_field()]))).unwrap();
        assert_eq!(read.frame, None);
        assert_eq!(read.not_understood, vec![id(&critical_field())]);
        let read =
            decode_room_scoped_frame(&frame(RoomScopedFrameKind::JoinAccepted(critical_field())))
                .unwrap();
        assert_eq!(read.frame, None);
        assert_eq!(read.not_understood, vec![id(&critical_field())]);
    }

    /// A page leaves out the unknown operation, what follows it on its chain and the floor of
    /// what it left out, and keeps its cursor, so the next page goes on past them.
    #[test]
    fn a_history_page_leaves_out_an_unknown_operation_and_its_chain_after_it() {
        let after = changed(|body| body.created_at_ms += 1);
        let other_chain = changed(|body| body.author_device_id = DeviceId::from_bytes([0x77; 32]));
        let next = Some((2, id(&other_chain)));
        let page = |operations: Vec<SignedRoomScopedOperation>, floors| {
            RoomScopedFrameKind::HistoryPage(RoomScopedHistoryPage {
                topic: topic(),
                operations: RoomScopedOpsList::new(operations).unwrap(),
                objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
                next,
                floors: BoundedVec::new(floors).unwrap(),
                ext: RoomScopedHistoryExt {
                    request_nonce: Some([0x71; 16]),
                    ..Default::default()
                },
            })
        };
        let floor = RoomScopedHistoryFloor {
            chain: ChainRef::from_bytes([5; 32]),
            seq: 1,
            operation_id: id(&after),
        };
        let bytes = frame(page(
            vec![
                known(),
                critical_field(),
                after.clone(),
                other_chain.clone(),
            ],
            vec![floor],
        ));
        let read = decode_room_scoped_frame(&bytes).unwrap();
        assert_eq!(
            read.frame.unwrap().kind,
            page(vec![known(), other_chain], vec![])
        );
        assert_eq!(read.not_understood, vec![id(&critical_field())]);
    }

    /// H1: a page whose `within` names an operation the tolerant read left
    /// out drops the continuation with it; keeping it would name a position
    /// this build cannot link and fail the whole page in validation.
    #[test]
    fn a_history_page_drops_a_within_that_names_a_left_out_operation() {
        let unknown = critical_field();
        let after = changed(|body| body.created_at_ms += 1);
        let next = Some((2, id(&unknown)));
        let within = Some((2, id(&unknown)));
        let page = RoomScopedHistoryPage {
            topic: topic(),
            operations: RoomScopedOpsList::new(vec![unknown.clone(), after]).unwrap(),
            objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
            next,
            floors: BoundedVec::new(vec![]).unwrap(),
            ext: RoomScopedHistoryExt {
                request_nonce: Some([0x71; 16]),
                within,
                ..Default::default()
            },
        };
        let read =
            decode_room_scoped_frame(&frame(RoomScopedFrameKind::HistoryPage(page))).unwrap();
        let RoomScopedFrameKind::HistoryPage(page) = read.frame.unwrap().kind else {
            panic!("a history page");
        };
        assert_eq!(
            page.ext.within, None,
            "the left-out continuation is dropped"
        );
        assert_eq!(page.next, next, "the cursor still goes on past it");
        assert_eq!(read.not_understood, vec![id(&unknown)]);
    }

    #[test]
    fn malformed_frames_stay_refused_beside_unknown_operations() {
        let refused = |bytes: &[u8]| {
            let error = decode_room_scoped_frame(bytes).unwrap_err();
            assert!(
                !matches!(error, CanonicalWireError::Unknown(_)),
                "{error:?}"
            );
        };
        // An unknown operation whose id is not its own.
        let mut forged = critical_field();
        forged.unsigned.operation_id = id(&known());
        refused(&raw_frame(ops_push(vec![known(), forged]), true));
        // A malformed known operation beside an unknown one.
        let mut broken = known();
        broken.unsigned.operation_id = RoomOperationId::from_bytes([9; 32]);
        refused(&raw_frame(ops_push(vec![broken, critical_field()]), true));
        // Truncated, and with trailing bytes.
        let bytes = frame(ops_push(vec![known(), critical_field()]));
        refused(&bytes[..bytes.len() - 1]);
        let mut trailing = bytes.clone();
        trailing.push(0);
        refused(&trailing);
        // A zero topic, though every operation is left out.
        let mut zero_topic = gossip_push(vec![critical_field()]);
        if let RoomScopedFrameKind::GossipPush { topic, .. } = &mut zero_topic {
            *topic = RoomScopeId::from_bytes([0; 32]);
        }
        refused(&raw_frame(zero_topic, false));
    }

    /// An unknown part of the frame's own -- here a critical field of its region -- leaves the
    /// whole frame unknown, whatever it carries.
    #[test]
    fn a_frame_of_its_own_unknown_stays_unknown_whole() {
        let mut ext = OpsPushExt::default();
        ext.unknown.push(9, vec![]);
        let bytes = frame(RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(vec![known(), critical_field()]).unwrap(),
            objects: RoomScopedObjectBatch::new(vec![]).unwrap(),
            ext,
        });
        assert!(matches!(
            decode_room_scoped_frame(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(9)))
        ));
    }

    /// Property-style: random unknown scope and grant codes enter the operation receive path; no
    /// code panics, the known operation beside each one is kept, and the unknown one is named.
    #[test]
    fn random_unknown_operation_kinds_never_panic_and_keep_the_known_operation() {
        let mut state = 0x9e37_79b9_u32;
        for step in 0..256 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let code = u16::try_from(state % 4_096).unwrap();
            if RoomScopeKind::from_code(code).is_some_and(|kind| kind.is_known())
                || RoomScopedGrantKind::from_code(code).is_some_and(|kind| kind.is_known())
            {
                continue;
            }
            let unknown = if step % 2 == 0 {
                changed(|body| body.scope.kind = RoomScopeKind::from_code(code).unwrap())
            } else {
                changed(|body| {
                    body.authority.authorizing_grant.kind =
                        RoomScopedGrantKind::from_code(code).unwrap()
                })
            };
            let part = unknown
                .unknown_part()
                .expect("an unknown kind is not malformed");
            assert_eq!(part, Some(UnknownPart::Kind(code)));
            let bytes = frame(ops_push(vec![known(), unknown]));
            let read = decode_room_scoped_frame(&bytes).expect("no panic and no malformed");
            assert_eq!(read.frame.unwrap().kind, ops_push(vec![known()]));
            assert_eq!(read.not_understood.len(), 1);
        }
    }

    #[test]
    fn unknown_scope_and_grant_kinds_decode_as_unknown() {
        let operation = unknown_scope_kind();
        assert_eq!(
            operation.unknown_part().unwrap(),
            Some(UnknownPart::Kind(99))
        );
        let bytes = encode_canonical_body_preserving_unknown(&operation).unwrap();
        assert!(matches!(
            decode_canonical_body::<SignedRoomScopedOperation>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
        ));
        let grant = changed(|body| {
            body.authority.authorizing_grant.kind = RoomScopedGrantKind::from_code(98).unwrap();
        });
        assert_eq!(grant.unknown_part().unwrap(), Some(UnknownPart::Kind(98)));
        assert_eq!(known().unknown_part().unwrap(), None);
        assert_eq!(
            critical_field().unknown_part().unwrap(),
            Some(UnknownPart::CriticalField(7))
        );
    }
}

impl RoomScopedAuthorityResponsePage {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for nested_0 in value.envelopes.as_slice() {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }
}

impl RoomScopedFrameKind {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        match value {
            Self::OpsPush { ops, .. } => {
                for nested_0 in (ops).as_slice() {
                    crate::codec::validate_nested_body(nested_0)?;
                }
            }
            Self::JoinRequest(nested_field_0, _) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::JoinAccepted(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::AuthorityPage { envelopes, .. } => {
                for nested_1 in (envelopes).as_slice() {
                    crate::codec::validate_nested_body(nested_1)?;
                }
            }
            Self::JoinLinkResponse { result, .. } => {
                (result).validate_nested_regions()?;
            }
            Self::AuthorityResponsePage { page, .. } => {
                (page).validate_nested_regions()?;
            }
            Self::GossipPush { entries, .. } => {
                for nested_2 in (entries).as_slice() {
                    (nested_2).validate_nested_regions()?;
                }
            }
            Self::Typing { signal, .. } => {
                crate::codec::validate_nested_body(signal)?;
            }
            Self::CheckpointAttestations { attestations, .. } => {
                for nested_3 in (attestations).as_slice() {
                    crate::codec::validate_nested_body(nested_3)?;
                }
            }
            Self::HistoryPage(nested_field_0) => {
                (nested_field_0).validate_nested_regions()?;
            }
            Self::JoinRequestRelay { entries, .. } => {
                for nested_4 in (entries).as_slice() {
                    (nested_4).validate_nested_regions()?;
                }
            }
            Self::AppLiveData(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::BotInteraction(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            Self::BotInteractionReply(nested_field_0) => {
                crate::codec::validate_nested_body(nested_field_0)?;
            }
            _ => {}
        }
        Ok(())
    }
}

impl RoomScopedGossipPushEntry {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.operation)?;
        Ok(())
    }
}

impl RoomScopedHistoryPage {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for nested_0 in value.operations.as_slice() {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }
}

impl RoomScopedJoinLinkResult {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Self::InviteIssued(nested_field_0) = value {
            crate::codec::validate_nested_body(nested_field_0)?;
        }
        Ok(())
    }
}

impl RoomScopedRelayedJoinRequest {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.request)?;
        Ok(())
    }
}

mod handshake;
pub use handshake::*;
mod payloads;
pub use payloads::*;
mod frames;
pub use frames::*;
mod frame_codec;
mod tolerant;
pub use tolerant::*;
