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
//! 6e E2: a link device may ask a join for proof of work first
//! ([`RoomJoinLinkWorkAsk`], a join-link answer): the difficulty, and a seed
//! it rotates, which the work binds to with the room, the link and the
//! requester's account (`hub_crypto::join_link_work_challenge`). The
//! requester asks again with [`RoomJoinLinkWork`]. Only the link device
//! checks it, before anything else of the join; no record carries it.

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{RoomId, RoomOperationId},
    limits::{
        ROOM_JOIN_LINK_CREATED_ACTION_BYTES, ROOM_JOIN_LINK_MAX_USES,
        ROOM_JOIN_LINK_POSSESSION_BYTES, ROOM_JOIN_LINK_REVOKED_ACTION_BYTES,
        SMALL_EXTENSION_BYTES,
    },
    request_work::{RequestWork, is_published_work_bits},
    wire::{Ed25519PublicKey, Ed25519Signature, RoomScopedSessionTranscriptDigest, WireVersion},
};
use serde::{Deserialize, Serialize};

pub const JOIN_LINK_CREATED_KIND_CODE: u16 = 42;
pub const JOIN_LINK_REVOKED_KIND_CODE: u16 = 44;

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
    pub ext: OpaqueExtensions,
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
    /// The key is nonzero, an expiry nonzero, and a use limit 1 to
    /// [`ROOM_JOIN_LINK_MAX_USES`].
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.link_key.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("join link key is zero"));
        }
        if self.expires_at_ms == Some(0) {
            return Err(CanonicalShapeError::new("join link expiry is zero"));
        }
        if self
            .max_uses
            .is_some_and(|uses| uses == 0 || uses > ROOM_JOIN_LINK_MAX_USES)
        {
            return Err(CanonicalShapeError::new(
                "join link use limit is out of range",
            ));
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinLinkPossession {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub link_operation_id: RoomOperationId,
    pub transcript_digest: RoomScopedSessionTranscriptDigest,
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

macro_rules! join_link_body {
    ($body:ty, $name:literal, $limit:ident) => {
        impl private::Sealed for $body {}
        impl CanonicalBody for $body {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $limit;
            const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
            fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                Some(&self.ext)
            }
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                <$body>::validate_shape(self)
            }
        }
    };
}

join_link_body!(
    RoomJoinLinkCreatedAction,
    "room-join-link-created-action-v1",
    ROOM_JOIN_LINK_CREATED_ACTION_BYTES
);
join_link_body!(
    RoomJoinLinkRevokedAction,
    "room-join-link-revoked-action-v1",
    ROOM_JOIN_LINK_REVOKED_ACTION_BYTES
);

impl private::Sealed for RoomJoinLinkPossession {}
impl CanonicalBody for RoomJoinLinkPossession {
    const BODY_NAME: &'static str = "room-join-link-possession-v1";
    const MAX_BODY_BYTES: usize = ROOM_JOIN_LINK_POSSESSION_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomJoinLinkPossession::validate_shape(self)
    }
}
