use super::*;

open_u16_registry!(
    /// ADR 0055 plan slice S23c1, owner decision 21: refusal registry for
    /// `RoomScopedFrameKind::AttachmentPermitResponse`. Each value names exactly
    /// one failed grant condition -- see `hub_app::scoped_room`'s own provider
    /// grant path for exactly how each is decided; this carrier only shapes and
    /// bounds the wire value, never the decision itself.
    RoomScopedAttachmentPermitRefusal {
        /// The named origin does not resolve, on this device's own locally
        /// admitted state, to an admitted `ATTACHMENT` publication at all --
        /// unknown, not yet synced, or admitted as some other kind of channel
        /// object or control action.
        NOT_AN_ATTACHMENT = 1,
        /// The origin resolves to an admitted `ATTACHMENT` publication, but its
        /// writer scope is not among the requesting peer's currently visible
        /// scopes (owner decision 21: "the same visibility the sync session
        /// already computes for the attachment's writer scope").
        SCOPE_NOT_VISIBLE = 2,
        /// The origin is valid and visible, but this device holds no local
        /// ciphertext custody (`PhysicalBlobOwnerKind::ScopedAttachment`) for
        /// its content id: the requester tries another holder.
        NOT_CUSTODIED = 3,
        /// This device found no currently admitted, non-deleted message in the
        /// origin's own channel that still references it -- either every such
        /// reference has actually been deleted, or this device cannot currently
        /// decrypt enough of the channel to confirm one either way; both read
        /// the same refusal here, since a grantor that cannot prove liveness
        /// must refuse exactly as if it had proven absence.
        NOT_LIVE = 4,
        /// This device holds the ciphertext and would grant it, but its one-use
        /// permit book is full for now (the requesting endpoint's, account's or
        /// Space's quota, or the whole book): the requester asks this holder
        /// again later, and other holders meanwhile.
        BUSY = 5,
    }
);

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

open_u16_registry!(
    /// ADR 0055 plan slice S25b2, owner decision 23: refusal registry for
    /// `RoomScopedFrameKind::JoinLinkResponse`. Each value names exactly one
    /// reason a link device declined a `JoinLinkRequest` -- see
    /// `hub_app::scoped_room`'s own join-link issuer path for exactly how each is
    /// decided; this carrier only shapes and bounds the wire value.
    RoomScopedJoinLinkRefusal {
        /// The Space's current join policy is `INVITE_ONLY`: it accepts neither
        /// stored requests nor immediate approval.
        POLICY_CLOSED = 1,
        /// The policy is `OPEN`, so this request was approved at once, but the
        /// local account answering it does not hold the invite permission needed
        /// to author the resulting targeted invite.
        NOT_PERMITTED = 2,
        /// The device's local pending-request book (or its per-room slice) is
        /// already at its bound.
        REQUEST_BOOK_FULL = 3,
        /// The requesting account already holds Space membership; it has no
        /// reason to request one.
        ALREADY_MEMBER = 4,
        /// The link names a server-mirror role this build cannot apply yet;
        /// a later build will define and grant it.
        MIRROR_ROLE_UNSUPPORTED = 5,
    }
);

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
        && 1 + 2
            + 32
            + 1
            + ROOM_SCOPED_SESSION_REACTION_STATES * ROOM_SCOPED_REACTION_STATE_BYTES
            + 1
            + 64
            + 1
            + ROOM_SCOPED_SESSION_REACTION_STATES * 53
            <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "a full reaction states frame must fit the scoped session frame budget"
);
/// #51: the reaction states one [`RoomScopedFrameKind::ReactionStates`] carries.
pub type RoomScopedReactionStates =
    BoundedVec<RoomScopedReactionState, ROOM_SCOPED_SESSION_REACTION_STATES>;
/// #51: one message a [`RoomScopedFrameKind::ReactionStatesWant`] names,
/// with a summary of the reaction states its sender holds of it: how many,
/// and a 16-byte digest of their (reactor, revision, device). A peer whose
/// own summary differs answers with its states of the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReactionSummary {
    pub target: RoomOperationId,
    pub count: u32,
    pub digest: [u8; 16],
}
/// #51: the messages one [`RoomScopedFrameKind::ReactionStatesWant`] names.
pub type RoomScopedReactionTargets =
    BoundedVec<RoomScopedReactionSummary, ROOM_SCOPED_SESSION_REACTION_STATES>;

/// Inclusive next storage key in a reaction catch-up page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RoomScopedReactionCursor {
    pub target: RoomOperationId,
    pub reactor: AccountId,
}

/// The original summaries and the next key, so a response can resume without
/// session-local request state. Live pushes carry no continuation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReactionContinuation {
    pub targets: RoomScopedReactionTargets,
    pub cursor: RoomScopedReactionCursor,
}

/// Polls: the most vote states one `PollStates` frame carries.
pub const ROOM_SCOPED_SESSION_POLL_STATES: usize = 64;
/// Polls: the most targets one `PollStatesWant` frame names.
pub const ROOM_SCOPED_SESSION_POLL_TARGETS: usize = 32;
const _: () = assert!(
    ROOM_SCOPED_SESSION_POLL_STATES < 1 << 7
        && ROOM_SCOPED_SESSION_POLL_TARGETS < 1 << 7
        && 1 + 2
            + 32
            + 1
            + ROOM_SCOPED_POLL_DEFINITION_BYTES
            + 1
            + ROOM_SCOPED_SESSION_POLL_STATES * ROOM_SCOPED_POLL_VOTE_BYTES
            + 1
            + ROOM_SCOPED_POLL_END_BYTES
            + 1
            + 64
            + 64
            <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "a full poll states frame must fit the scoped session frame budget"
);
/// Polls: the vote states one [`RoomScopedFrameKind::PollStates`] carries.
pub type RoomScopedPollVotes = BoundedVec<RoomScopedPollVoteState, ROOM_SCOPED_SESSION_POLL_STATES>;
/// Polls: one poll a `PollStates` frame carries. A nested struct keeps the
/// frame's four-slot tag encoding while its fields serialize in the design's
/// order with no added bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollStatePage {
    pub target: RoomOperationId,
    pub definition: Option<RoomScopedPollDefinitionState>,
    pub votes: RoomScopedPollVotes,
    pub end: Option<RoomScopedPollEndState>,
    pub next: Option<RoomScopedPollCursor>,
}
/// Polls: one message a [`RoomScopedFrameKind::PollStatesWant`] names, with a
/// summary of the poll state its sender holds: the definition's digest, the
/// vote count and digest, and the author's end time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedPollSummary {
    pub target: RoomOperationId,
    pub definition_digest: Option<[u8; 16]>,
    pub votes: (u32, [u8; 16]),
    pub ended_at_ms: Option<u64>,
}
/// Polls: the messages one [`RoomScopedFrameKind::PollStatesWant`] names.
pub type RoomScopedPollTargets =
    BoundedVec<RoomScopedPollSummary, ROOM_SCOPED_SESSION_POLL_TARGETS>;

/// Inclusive next vote key in a poll catch-up page: votes are strictly
/// ascending by (target, voter).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RoomScopedPollCursor {
    pub target: RoomOperationId,
    pub voter: AccountId,
}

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

/// Yapps realtime: the accounts one [`RoomScopedFrameKind::AppLivePeers`]
/// answer names, strictly ascending.
pub type RoomScopedAppLivePeers = BoundedVec<AccountId, ROOM_SCOPED_SESSION_APP_LIVE_PEERS>;
/// P-ATTACHMENT-SWARM: the attachment content ids one
/// [`RoomScopedFrameKind::ObjectHave`] names.
pub type RoomScopedObjectHaves = BoundedVec<ContentId, ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS>;

/// Soundboard: one sound a device holds and the content id its clip blob has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RoomScopedSoundHaveEntry {
    pub sound_id: RoomOperationId,
    pub content_id: ContentId,
}

impl RoomScopedSoundHaveEntry {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
        if all_zero(self.sound_id.as_bytes()) || all_zero(self.content_id.as_bytes()) {
            return Err(RoomScopedSessionShapeError::InvalidSelector);
        }
        Ok(())
    }
}

/// Soundboard: the sounds one [`RoomScopedFrameKind::SoundHave`] names,
/// strictly ascending by sound id.
pub type RoomScopedSoundHaves =
    BoundedVec<RoomScopedSoundHaveEntry, ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS>;

/// P-PRESENCE-SCALE section 3: one account whose card a
/// [`RoomScopedFrameKind::MemberCardsRequest`] asks for, the manifest
/// generation of the card the asker holds (0 for none), its profile revision
/// and, since #150, the seal time of the invite on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RoomScopedWantedCard {
    pub account_id: AccountId,
    /// The manifest generation of the card the asker holds, 0 for none.
    pub held_manifest_generation: u32,
    pub held_revision: u64,
    /// #150: the `sealed_at_ms` of the invite on the card the asker holds, 0
    /// for none.
    pub held_invite_sealed_at_ms: u64,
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

open_u16_registry!(
    /// ADR 0055 plan slice S46g: which part of a topic a
    /// [`RoomScopedFrameKind::TopicPull`] asks for. `AUTHORITY` is the topic's
    /// governance scope -- the Space's, or a channel's authority scope -- and
    /// `LANES` a channel's writer lanes; `ALL` is the authority part and then
    /// the lanes. `OBJECTS` asks for the channel objects of the publications its
    /// tips name, which the requester holds without them.
    RoomScopedTopicPullPart {
        AUTHORITY = 1,
        LANES = 2,
        OBJECTS = 3,
        ALL = 4,
    }
);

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
