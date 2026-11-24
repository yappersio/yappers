use super::*;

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

/// P-KEY-BUNDLE: the part indexes one [`RoomScopedFrameKind::KeyBundleFetch`] asks for.
pub type RoomScopedKeyBundleParts = BoundedVec<u16, ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS>;
/// P-KEY-BUNDLE: one key bundle part's bytes, as [`RoomScopedFrameKind::KeyBundlePart`] carries
/// them.
pub type RoomScopedKeyBundlePartBytes = BoundedBytes<ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES>;
/// R-FRIEND-1: canonical current FriendDiscovery bytes carried by
/// [`RoomScopedFrameKind::MemberInviteResponse`]. The existing response bound
/// remains independent of the larger direct-code text limit.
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

/// Why [`typed_join_link_text`] refused a join-link display name or note.
#[derive(Debug, thiserror::Error)]
pub enum JoinLinkTextError {
    #[error(transparent)]
    Limit(#[from] crate::bounded::LimitError),
    #[error("join link text is malformed")]
    Malformed,
}

/// A join-link request's display name and note as typed: each trimmed, a blank one as none, and
/// both held to the request's shape before any network work.
pub fn typed_join_link_text(
    display_name: Option<&str>,
    note: Option<&str>,
) -> Result<
    (
        Option<RoomScopedJoinLinkDisplayName>,
        Option<RoomScopedJoinLinkNote>,
    ),
    JoinLinkTextError,
> {
    let display_name = display_name
        .map(|name| typed_join_text(name, is_join_link_display_name))
        .transpose()?
        .flatten();
    let note = note
        .map(|note| typed_join_text(note, is_join_link_note))
        .transpose()?
        .flatten();
    Ok((display_name, note))
}

fn typed_join_text<const N: usize>(
    value: &str,
    valid: fn(&str) -> bool,
) -> Result<Option<BoundedString<N>>, JoinLinkTextError> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let text = BoundedString::new(value.to_owned())?;
    if !valid(text.as_str()) {
        return Err(JoinLinkTextError::Malformed);
    }
    Ok(Some(text))
}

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
        /// ADR 0066: one chain's opening this reader needs for a signed cut.
        8 => cut_want: crate::room_cut::CutRequest,
        /// ADR 0066: the opening answering such a request.
        10 => cut_answer: crate::room_cut::CutAnswer,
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
/// Up to 32 KiB per owner decision item 10 ("the author grants keys to every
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
            .map_err(|error| match error {
                crate::channel_object::ChannelObjectShapeError::Unknown(code) => {
                    RoomScopedSessionShapeError::UnknownObject(UnknownPart::Kind(code))
                }
                _ => RoomScopedSessionShapeError::InvalidObject,
            })?;
        if self.ciphertext.len() as u64 != self.commitment.binding.ciphertext_bytes {
            return Err(RoomScopedSessionShapeError::ObjectCiphertextLengthMismatch);
        }
        Ok(())
    }
}

closed_u16_registry!(
    /// Handshake role; each side binds its own signature domain.
    RoomScopedSessionRole {
        INITIATOR = 1,
        RESPONDER = 2,
    }
    error: RoomScopedSessionShapeError = |_| RoomScopedSessionShapeError::UnknownRole
);

open_u16_registry!(
    /// Session-close registry. `6` is reserved and unassigned; `BUSY` stays
    /// numerically aligned with its former support-fetch meaning (owner
    /// decisions items 7 and 12). `DORMANT` is reserved now for the dormancy
    /// work: this build understands it as a benign "this Space is sleeping,
    /// do not dial until a wake" close, so a later build may send it without
    /// an older build reading it as a protocol violation. Open: a later close
    /// code is read as `PROTOCOL`, so it never makes a frame malformed.
    RoomScopedCloseCode {
        DONE = 1,
        UNAUTHORIZED = 2,
        LIMIT = 3,
        PROTOCOL = 4,
        VERSION = 5,
        BUSY = 7,
        DORMANT = 8,
    }
    reserved [6]
);

impl RoomScopedCloseCode {
    /// The close code a reader acts on: a code this build does not know reads
    /// as [`Self::PROTOCOL`].
    #[must_use]
    pub const fn reader_code(self) -> Self {
        if self.is_known() {
            self
        } else {
            Self::PROTOCOL
        }
    }
}

/// Lower/upper bound for `Close`'s `retry_after_ms` when `code == BUSY`
/// (ADR 0055 owner decision item 12 / gap G14).
pub const ROOM_SCOPED_SESSION_CLOSE_RETRY_AFTER_MS: std::ops::RangeInclusive<u32> = 250..=5_000;

/// What a device's build supports in a scoped session, a bit set. A bit this
/// build does not know is kept and means nothing here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomScopedSessionFeatures(u16);

impl RoomScopedSessionFeatures {
    pub const NONE: Self = Self(0);
    /// The device takes a further session handshake on a new bidirectional
    /// stream of a live connection. Reserved: no build sets it yet.
    pub const SESSIONS_PER_CONNECTION: Self = Self(1);

    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    #[must_use]
    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    /// Whether every feature of `features` is set here.
    #[must_use]
    pub const fn contains(self, features: Self) -> bool {
        self.0 & features.0 == features.0
    }
}

extensions! {
    /// A hello's extension region. Every field is ignorable.
    pub struct RoomScopedHelloExt {
        /// What the sender's build supports; absent means none.
        2 => session_features: RoomScopedSessionFeatures,
    }
}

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
    pub ext: RoomScopedHelloExt,
}

impl RoomScopedHello {
    /// What the sender's build supports, none when the field is absent.
    #[must_use]
    pub fn session_features(&self) -> RoomScopedSessionFeatures {
        self.ext.session_features.unwrap_or_default()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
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
            || self.requested_scopes.as_slice().iter().any(|scope| {
                scope.validate_session_shape().is_err() || scope.room_id != self.room_id
            })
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
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomScopedProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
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
        self.unsigned.validate_shape()?;
        if all_zero(self.device_signature.as_bytes()) {
            return Err(RoomScopedSessionShapeError::ZeroSignature);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedReady {
    pub version: WireVersion,
    pub transcript_digest: RoomScopedSessionTranscriptDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomScopedReady {
    pub fn validate_shape(&self) -> Result<(), RoomScopedSessionShapeError> {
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

#[cfg(test)]
mod join_text_tests {
    use super::*;

    #[test]
    fn dormant_close_code_is_reserved_and_unknown_codes_stay_protocol() {
        assert_eq!(RoomScopedCloseCode::DORMANT.code(), 8);
        assert!(RoomScopedCloseCode::DORMANT.is_known());
        assert_eq!(
            RoomScopedCloseCode::DORMANT.reader_code(),
            RoomScopedCloseCode::DORMANT
        );
        let future = RoomScopedCloseCode::from_code(99).unwrap();
        assert!(!future.is_known());
        assert_eq!(future.reader_code(), RoomScopedCloseCode::PROTOCOL);
    }

    #[test]
    fn typed_join_text_normalizes_bounds_and_checks_shape() {
        let display_name = |v: &str| {
            typed_join_text::<ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES>(
                v,
                is_join_link_display_name,
            )
        };
        let note =
            |v: &str| typed_join_text::<ROOM_SCOPED_JOIN_LINK_NOTE_BYTES>(v, is_join_link_note);
        assert!(display_name("  ").unwrap().is_none());
        assert_eq!(display_name(" Ada ").unwrap().unwrap().as_str(), "Ada");
        assert!(matches!(
            display_name(&"x".repeat(65)),
            Err(JoinLinkTextError::Limit(_))
        ));
        assert!(matches!(
            display_name("bad\nname"),
            Err(JoinLinkTextError::Malformed)
        ));
        assert_eq!(note(" Hi\nthere ").unwrap().unwrap().as_str(), "Hi\nthere");
        for value in ["bad\tnote".to_owned(), "x".repeat(281)] {
            assert!(matches!(note(&value), Err(JoinLinkTextError::Malformed)));
        }
    }
}
