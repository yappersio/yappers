//! Moderation controls of P-MODERATION-SCALE: a member's purge, a channel's
//! prune, a channel's slow mode and the Space's new-member posting wait.
//!
//! Since the moderation pack (2026-11-27) also a member's timeout and the
//! Space's join guard (lockdown and join rate).
//!
//! Each is one governance record, never one per message. All six kinds are
//! critical (odd codes): they change what content counts, so a build that
//! does not know one stores it without effect and stops managing the Space,
//! while it keeps reading and posting.
use crate::codec::canonical_body;
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalShapeError, OpaqueExtensions},
    ids::{AccountId, RoomOperationId},
    limits::{ROOM_CONTENT_PRUNE_KEPT, SMALL_EXTENSION_BYTES},
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const MEMBER_PURGED_KIND_CODE: u16 = 45;
pub const CONTENT_PRUNED_KIND_CODE: u16 = 47;
pub const CHANNEL_SLOW_MODE_SET_KIND_CODE: u16 = 49;
pub const NEW_MEMBER_WAIT_SET_KIND_CODE: u16 = 51;
pub const MEMBER_TIMED_OUT_KIND_CODE: u16 = 69;
pub const SPACE_JOIN_GUARD_SET_KIND_CODE: u16 = 71;

/// Version byte, subject account, a `u64` varint and the extension region.
pub const MEMBER_PURGED_ACTION_BYTES: usize = 1 + 32 + 10 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u64` varint, the kept list's one-byte length and its ids,
/// and the extension region.
pub const CONTENT_PRUNED_ACTION_BYTES: usize =
    1 + 10 + 1 + ROOM_CONTENT_PRUNE_KEPT * 32 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u32` varint and the extension region.
pub const CHANNEL_SLOW_MODE_SET_ACTION_BYTES: usize = 1 + 5 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u32` varint and the extension region.
pub const NEW_MEMBER_WAIT_SET_ACTION_BYTES: usize = 1 + 5 + SMALL_EXTENSION_BYTES;
/// Version byte, subject account, a `u64` varint and the extension region.
pub const MEMBER_TIMED_OUT_ACTION_BYTES: usize = 1 + 32 + 10 + SMALL_EXTENSION_BYTES;
/// Version byte, the lockdown flag, three `u32` varints and the extension
/// region.
pub const SPACE_JOIN_GUARD_SET_ACTION_BYTES: usize = 1 + 1 + 5 + 5 + 5 + SMALL_EXTENSION_BYTES;
const _: () = assert!(ROOM_CONTENT_PRUNE_KEPT < 128);

/// `MEMBER_PURGED`, in the Space scope: every message of `subject_account_id`,
/// in every channel, signed at or after `since_ms` and written before the
/// purge has no effect. `since_ms` is the purge's own signed time minus its
/// window, 0 for all of them. It names no channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberPurgedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub since_ms: u64,
    pub ext: OpaqueExtensions,
}

/// `CONTENT_PRUNED`, in one channel's own authority scope: every message of
/// the channel signed before `before_ms` has no effect, except the creates
/// `kept` names -- the pins its author kept, ascending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomContentPrunedAction {
    pub version: WireVersion,
    pub before_ms: u64,
    pub kept: BoundedVec<RoomOperationId, ROOM_CONTENT_PRUNE_KEPT>,
    pub ext: OpaqueExtensions,
}

/// `CHANNEL_SLOW_MODE_SET`, in one channel's own authority scope: a
/// member's message create there has no effect within `seconds` after its
/// previous one; 0 turns slow mode off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelSlowModeSetAction {
    pub version: WireVersion,
    pub seconds: u32,
    pub ext: OpaqueExtensions,
}

/// `NEW_MEMBER_WAIT_SET`, in the Space scope: a member's message create has
/// no effect within `minutes` after it joined; 0 turns the wait off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomNewMemberWaitSetAction {
    pub version: WireVersion,
    pub minutes: u32,
    pub ext: OpaqueExtensions,
}

/// `MEMBER_TIMED_OUT` (moderation pack, 2026-11-27), in the Space scope:
/// `subject_account_id` may not post, react, speak or write to apps until
/// `until_ms`; it keeps its membership, roles and reading. One record per
/// change, the latest signed in force (`hub_room::content_moderation`); 0
/// lifts the timeout early. It names no channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberTimedOutAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub until_ms: u64,
    pub ext: OpaqueExtensions,
}

/// `SPACE_JOIN_GUARD_SET` (moderation pack, 2026-11-27), in the Space scope:
/// the Space's raid protection. While `lockdown` is on no invite takes
/// effect, so nobody new joins. `max_joins` joins through join links per
/// `per_minutes` minutes enter at once and the rest wait for approval; 0
/// for both turns the rate off. `invite_generation` is the Space's invite
/// generation: turning the lockdown on raises it, and a join through an
/// invite or join link minted under an older one has no effect, so the
/// invites out before a lockdown stay dead after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceJoinGuardSetAction {
    pub version: WireVersion,
    pub lockdown: bool,
    pub max_joins: u32,
    pub per_minutes: u32,
    pub invite_generation: u32,
    pub ext: OpaqueExtensions,
}

impl RoomMemberTimedOutAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("timeout subject is zero"));
        }
        Ok(())
    }
}

impl RoomSpaceJoinGuardSetAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if (self.max_joins == 0) != (self.per_minutes == 0) {
            return Err(CanonicalShapeError::new(
                "join rate names a count without a window or a window without a count",
            ));
        }
        Ok(())
    }
}

impl RoomMemberPurgedAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("purge subject is zero"));
        }
        Ok(())
    }
}

impl RoomContentPrunedAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.before_ms == 0 {
            return Err(CanonicalShapeError::new("prune cutoff is zero"));
        }
        let kept = self.kept.as_slice();
        if kept.iter().any(|id| id.as_bytes() == &[0; 32]) {
            return Err(CanonicalShapeError::new("prune keeps a zero id"));
        }
        if kept.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(CanonicalShapeError::new("prune kept ids are not ascending"));
        }
        Ok(())
    }
}

canonical_body!(
    RoomMemberPurgedAction,
    "room-member-purged-action-v1",
    MEMBER_PURGED_ACTION_BYTES,
    RoomMemberPurgedAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomContentPrunedAction,
    "room-content-pruned-action-v1",
    CONTENT_PRUNED_ACTION_BYTES,
    RoomContentPrunedAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomChannelSlowModeSetAction,
    "room-channel-slow-mode-set-action-v1",
    CHANNEL_SLOW_MODE_SET_ACTION_BYTES;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomNewMemberWaitSetAction,
    "room-new-member-wait-set-action-v1",
    NEW_MEMBER_WAIT_SET_ACTION_BYTES;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomMemberTimedOutAction,
    "room-member-timed-out-action-v1",
    MEMBER_TIMED_OUT_ACTION_BYTES,
    RoomMemberTimedOutAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomSpaceJoinGuardSetAction,
    "room-space-join-guard-set-action-v1",
    SPACE_JOIN_GUARD_SET_ACTION_BYTES,
    RoomSpaceJoinGuardSetAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
