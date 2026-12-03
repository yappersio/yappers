//! Join links as governance records (6e E1): a link's creation and its
//! revocation, in the Space scope, and the possession proof a requester
//! sends the device it dials.
//!
//! A link is a per-link Ed25519 key pair. Its record carries only the public
//! key and the link's policy -- expiry, use limit and whether a join through
//! it waits for approval -- never a secret: members learn no link's private
//! key, and the private seed travels only in the link text. A requester
//! proves possession by signing [`RoomJoinLinkPossession`] -- the room, the
//! link's creation and the digest of the exact authenticated session it
//! dialed -- with the link key ([`RoomJoinLinkProof`], a critical field of
//! the join request). A proof admits nobody on its own: the device it dials
//! checks it once, then mints an ordinary targeted invite naming the link
//! (`RoomTargetInviteExt::link`), which every member judges by the link's
//! record alone.
//!
//! Both kinds are even codes: a build that does not know them stores them
//! without effect and keeps managing the Space. A link's creation founds the
//! link under its own id, as an invite does, and a revocation names it in its
//! body; neither writes a subject.
//!
//! TH-36: the requester's device signs its request -- the Space, its account and device, the
//! link, the time and the name and note it shows ([`RoomJoinLinkRequestStatement`]) -- and
//! carries the root-signed authorization of that device with it
//! ([`SignedRoomJoinLinkRequest`]). A paired device's authorization (schema 2) leaves it pending
//! until the device activates itself, so its request carries that `DEVICE_ACTIVATED` too. The
//! link device keeps it verbatim and every device holding `invite` relays it verbatim, so
//! whoever decides checks the requester's own words against the requester's own root, never a
//! relaying member's.
//!
//! 6e E2: a link device may ask a join for proof of work first
//! ([`RoomJoinLinkWorkAsk`], a join-link answer): the difficulty, and a seed
//! it rotates, which the work binds to with the room, the link and the
//! requester's account (`hub_crypto::join_link_work_challenge`). The
//! requester asks again with [`RoomJoinLinkWork`]. Only the link device
//! checks it, before anything else of the join; no record carries it.

use crate::codec::canonical_body;
use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions,
        decode_canonical_body, extensions, private,
    },
    governance::{
        DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceSigner,
    },
    ids::{AccountId, DeviceId, RoomId, RoomOperationId},
    limits::{
        ROOM_JOIN_LINK_CREATED_ACTION_BYTES, ROOM_JOIN_LINK_POSSESSION_BYTES,
        ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES, ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES,
        ROOM_JOIN_LINK_REQUEST_BYTES, ROOM_JOIN_LINK_REQUEST_STATEMENT_BYTES,
        ROOM_JOIN_LINK_REVOKED_ACTION_BYTES, SMALL_EXTENSION_BYTES,
    },
    request_work::{RequestWork, is_published_work_bits},
    room_scoped_session::{
        RoomScopedJoinLinkDisplayName, RoomScopedJoinLinkNote, is_join_link_display_name,
        is_join_link_note,
    },
    wire::{
        Ed25519PublicKey, Ed25519Signature, GovernanceActionKind,
        RoomScopedSessionTranscriptDigest, WireVersion,
    },
};
use serde::{Deserialize, Serialize};

pub const JOIN_LINK_CREATED_KIND_CODE: u16 = 42;
pub const JOIN_LINK_REVOKED_KIND_CODE: u16 = 44;

extensions! {
    /// A join link's extension region. Field 3 is critical: a build that does
    /// not know it cannot read the link as a plain one. It is used by the
    /// server mirror feature to name the exact least-privilege role the link
    /// grants. Until that feature defines the role, a join through a link
    /// carrying this field is refused (`MirrorRoleUnsupported` in the
    /// evaluator, `MIRROR_ROLE_UNSUPPORTED` on the wire): this build and a
    /// later one must not reduce the same signed record to different roles.
    pub struct RoomJoinLinkCreatedExt {
        3 => mirror_role: RoomOperationId,
        /// Moderation pack: the invite generation the link was created under, absent
        /// for 0. Critical: a link of an older generation than the guard in force mints
        /// no invite with effect.
        5 => generation: u32,
    }
}

/// `JOIN_LINK_CREATED`, in the Space scope: a join link keyed by
/// `link_key`. A join through it has effect only before `expires_at_ms`,
/// judged by the invite's signed time, and only while fewer than `max_uses`
/// invites naming it lie in that invite's causal past; `None` is no expiry
/// and no limit. `requires_approval` asks the device a requester dials to
/// hold the request for a member holding `invite` instead of admitting it
/// at once: a gatekeeper policy, never a verdict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkCreatedAction {
    pub version: WireVersion,
    pub link_key: Ed25519PublicKey,
    pub expires_at_ms: Option<u64>,
    pub max_uses: Option<u16>,
    pub requires_approval: bool,
    pub ext: RoomJoinLinkCreatedExt,
}

/// `JOIN_LINK_REVOKED`, in the Space scope: the link `link_operation_id`
/// creates admits nobody whose invite had seen this.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkRevokedAction {
    pub version: WireVersion,
    pub link_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomJoinLinkCreatedAction {
    /// The key is nonzero, an expiry nonzero, and a use limit nonzero.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.link_key.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("join link key is zero"));
        }
        if self.expires_at_ms == Some(0) {
            return Err(CanonicalShapeError::new("join link expiry is zero"));
        }
        if self.max_uses == Some(0) {
            return Err(CanonicalShapeError::new(
                "join link use limit is out of range",
            ));
        }
        if self
            .ext
            .mirror_role
            .is_some_and(|role| role.as_bytes() == &[0; 32])
        {
            return Err(CanonicalShapeError::new("join link mirror role is zero"));
        }
        Ok(())
    }
}

impl RoomJoinLinkRevokedAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.link_operation_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("revoked join link id is zero"));
        }
        Ok(())
    }
}

/// What a requester signs with a link's key (6e E1): the room, the link's
/// creation and the transcript digest of the authenticated session it opened
/// with the device it asks. The digest binds both sides' accounts, devices
/// and fresh handshake nonces, so a proof holds for that one session only
/// and no other device can replay it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkPossession {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub link_operation_id: RoomOperationId,
    pub transcript_digest: RoomScopedSessionTranscriptDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomJoinLinkPossession {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.link_operation_id.as_bytes() == &[0; 32]
            || self.transcript_digest.as_bytes() == &[0; 32]
        {
            return Err(CanonicalShapeError::new(
                "join link possession names a zero id",
            ));
        }
        Ok(())
    }
}

/// A join request's proof that its sender holds the key of the link
/// `link_operation_id` creates: the link key's signature over the
/// [`RoomJoinLinkPossession`] of the session it travels in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkProof {
    pub link_operation_id: RoomOperationId,
    pub signature: Ed25519Signature,
}

impl RoomJoinLinkProof {
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        self.link_operation_id.as_bytes() != &[0; 32] && self.signature.as_bytes() != &[0; 64]
    }
}

/// TH-36: what a join-link requester's device signs when it asks to join: the Space, its
/// account and device, the link it came through, when it asked (the requester's clock, which
/// the link device checks against its own) and the name and note it shows whoever decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkRequestStatement {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub requester_account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub link_operation_id: RoomOperationId,
    pub requested_at_ms: u64,
    pub display_name: Option<RoomScopedJoinLinkDisplayName>,
    pub note: Option<RoomScopedJoinLinkNote>,
    /// Signed with the statement (P-FORWARD-COMPAT): none known yet.
    pub ext: OpaqueExtensions,
}

impl RoomJoinLinkRequestStatement {
    /// Nonzero ids and time, and a name and note of the join-link request's own shape.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.requester_account_id.as_bytes() == &[0; 32]
            || self.device_id.as_bytes() == &[0; 32]
            || self.link_operation_id.as_bytes() == &[0; 32]
            || self.requested_at_ms == 0
        {
            return Err(CanonicalShapeError::new(
                "join link request names a zero id or time",
            ));
        }
        if self
            .display_name
            .as_ref()
            .is_some_and(|name| !is_join_link_display_name(name.as_str()))
            || self
                .note
                .as_ref()
                .is_some_and(|note| !is_join_link_note(note.as_str()))
        {
            return Err(CanonicalShapeError::new(
                "join link request name or note is malformed",
            ));
        }
        Ok(())
    }
}

/// TH-36: a join-link request as its requester's device signed it, with the root-signed
/// `AUTHORIZE` of that device, which binds the device's key to the requester's account (the
/// account id is the root key), and for a paired device its own `DEVICE_ACTIVATED` of that
/// authorization. Carried verbatim by every device that keeps or relays it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRoomJoinLinkRequest {
    pub statement: RoomJoinLinkRequestStatement,
    pub device_signature: Ed25519Signature,
    pub device_authorization: GovernanceEnvelope,
    /// A paired device's own `DEVICE_ACTIVATED` of that authorization; none for a first device.
    pub device_activation: Option<GovernanceEnvelope>,
}

impl SignedRoomJoinLinkRequest {
    /// The statement's shape, a nonzero signature, and an authorization of at most
    /// [`ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES`] that authorizes the statement's own
    /// device of its own account; for a pairing authorization (schema 2), and only then, that
    /// device's `DEVICE_ACTIVATED` of it, of at most [`ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES`].
    /// The signatures are `hub_crypto`'s to check.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.statement.validate_shape()?;
        if self.device_signature.as_bytes() == &[0; 64] {
            return Err(CanonicalShapeError::new("join link request is unsigned"));
        }
        let authorization = &self.device_authorization.unsigned.id_body;
        let authorized = (authorization.action_kind == GovernanceActionKind::AUTHORIZE
            && authorization.account_id == self.statement.requester_account_id)
            .then(|| {
                decode_canonical_body::<DeviceAuthorizedPayload>(
                    authorization.action_payload.as_slice(),
                )
                .ok()
            })
            .flatten()
            .is_some_and(|payload| {
                payload.device_id == self.statement.device_id
                    && payload.device_generation == self.statement.device_generation
            });
        let bounded = postcard::to_allocvec(&self.device_authorization)
            .is_ok_and(|bytes| bytes.len() <= ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES);
        if !authorized || !bounded {
            return Err(CanonicalShapeError::new(
                "join link request does not carry its device's authorization",
            ));
        }
        let pairing = authorization.action_schema_version == 2;
        let activated = match &self.device_activation {
            None => !pairing,
            Some(activation) => pairing && self.binds_activation(activation),
        };
        if !activated {
            return Err(CanonicalShapeError::new(
                "join link request does not carry its paired device's own activation",
            ));
        }
        Ok(())
    }

    /// Whether `activation` is a device-signed `DEVICE_ACTIVATED` of the carried authorization,
    /// for the statement's own device of its own account, within its bound.
    fn binds_activation(&self, activation: &GovernanceEnvelope) -> bool {
        let body = &activation.unsigned.id_body;
        matches!(activation.signer, GovernanceSigner::Device { .. })
            && body.is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
            && body.account_id == self.statement.requester_account_id
            && decode_canonical_body::<DeviceActivatedPayload>(body.action_payload.as_slice())
                .is_ok_and(|payload| {
                    payload.account_id == self.statement.requester_account_id
                        && payload.device_id == self.statement.device_id
                        && payload.device_generation == self.statement.device_generation
                        && payload.authorization_op_id
                            == self.device_authorization.unsigned.governance_op_id
                })
            && postcard::to_allocvec(activation)
                .is_ok_and(|bytes| bytes.len() <= ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES)
    }
}

impl private::Sealed for RoomJoinLinkRequestStatement {}
impl CanonicalBody for RoomJoinLinkRequestStatement {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-join-link-request-statement-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_JOIN_LINK_REQUEST_STATEMENT_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomJoinLinkRequestStatement::validate_shape(self)
    }
}

impl private::Sealed for SignedRoomJoinLinkRequest {}
impl CanonicalBody for SignedRoomJoinLinkRequest {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.device_authorization)?;
        crate::codec::validate_nested_region(
            &value.statement.ext,
            crate::limits::SMALL_EXTENSION_BYTES,
            "room-join-link-request-statement-v1",
        )?;
        if let Some(activation) = &value.device_activation {
            crate::codec::validate_nested_body(activation)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "room-join-link-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_JOIN_LINK_REQUEST_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        SignedRoomJoinLinkRequest::validate_shape(self)
    }
}

/// 6e E2: the seed a link device hands out for join work, rotated by it.
pub type RoomJoinLinkWorkSeed = [u8; 32];

/// 6e E2: what a link device asks of a join before it decides it: work of at
/// least `bits` leading zero bits, bound to `seed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkWorkAsk {
    pub bits: u8,
    pub seed: RoomJoinLinkWorkSeed,
}

impl RoomJoinLinkWorkAsk {
    /// A published difficulty (`request_work::is_published_work_bits`) and a nonzero seed.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        is_published_work_bits(self.bits) && self.seed != [0; 32]
    }
}

/// 6e E2: a join request's proof of work, made for the seed its link device
/// asked it under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkWork {
    pub seed: RoomJoinLinkWorkSeed,
    pub work: RequestWork,
}

impl RoomJoinLinkWork {
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        self.seed != [0; 32]
    }
}

canonical_body!(
    RoomJoinLinkCreatedAction,
    "room-join-link-created-action-v1",
    ROOM_JOIN_LINK_CREATED_ACTION_BYTES,
    RoomJoinLinkCreatedAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomJoinLinkRevokedAction,
    "room-join-link-revoked-action-v1",
    ROOM_JOIN_LINK_REVOKED_ACTION_BYTES,
    RoomJoinLinkRevokedAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);

impl private::Sealed for RoomJoinLinkPossession {}
impl CanonicalBody for RoomJoinLinkPossession {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-join-link-possession-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_JOIN_LINK_POSSESSION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomJoinLinkPossession::validate_shape(self)
    }
}
