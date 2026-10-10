//! Moderation controls of P-MODERATION-SCALE: a member's purge, a channel's
//! prune, a channel's slow mode and the Space's new-member posting wait.
//!
//! Each is one governance record, never one per message. All four kinds are
//! critical (odd codes): they change what content counts, so a build that
//! does not know one stores it without effect and stops managing the Space,
//! while it keeps reading and posting.
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{AccountId, RoomOperationId},
    limits::{
        CHANNEL_SLOW_MODE_MAX_SECONDS, NEW_MEMBER_WAIT_MAX_MINUTES, ROOM_CONTENT_PRUNE_KEPT,
        SMALL_EXTENSION_BYTES,
    },
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const MEMBER_PURGED_KIND_CODE: u16 = 45;
pub const CONTENT_PRUNED_KIND_CODE: u16 = 47;
pub const CHANNEL_SLOW_MODE_SET_KIND_CODE: u16 = 49;
pub const NEW_MEMBER_WAIT_SET_KIND_CODE: u16 = 51;

/// Version byte, subject account, a `u64` varint and the extension region.
pub const MEMBER_PURGED_ACTION_BYTES: usize = 1 + 32 + 10 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u64` varint, the kept list's one-byte length and its ids,
/// and the extension region.
pub const CONTENT_PRUNED_ACTION_BYTES: usize =
    1 + 10 + 1 + ROOM_CONTENT_PRUNE_KEPT * 32 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u16` varint and the extension region.
pub const CHANNEL_SLOW_MODE_SET_ACTION_BYTES: usize = 1 + 3 + SMALL_EXTENSION_BYTES;
/// Version byte, a `u16` varint and the extension region.
pub const NEW_MEMBER_WAIT_SET_ACTION_BYTES: usize = 1 + 3 + SMALL_EXTENSION_BYTES;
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
    pub seconds: u16,
    pub ext: OpaqueExtensions,
}

/// `NEW_MEMBER_WAIT_SET`, in the Space scope: a member's message create has
/// no effect within `minutes` after it joined; 0 turns the wait off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomNewMemberWaitSetAction {
    pub version: WireVersion,
    pub minutes: u16,
    pub ext: OpaqueExtensions,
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

impl RoomChannelSlowModeSetAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.seconds > CHANNEL_SLOW_MODE_MAX_SECONDS {
            return Err(CanonicalShapeError::new("slow mode interval is too long"));
        }
        Ok(())
    }
}

impl RoomNewMemberWaitSetAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.minutes > NEW_MEMBER_WAIT_MAX_MINUTES {
            return Err(CanonicalShapeError::new("new-member wait is too long"));
        }
        Ok(())
    }
}

macro_rules! moderation_body {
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

moderation_body!(
    RoomMemberPurgedAction,
    "room-member-purged-action-v1",
    MEMBER_PURGED_ACTION_BYTES
);
moderation_body!(
    RoomContentPrunedAction,
    "room-content-pruned-action-v1",
    CONTENT_PRUNED_ACTION_BYTES
);
moderation_body!(
    RoomChannelSlowModeSetAction,
    "room-channel-slow-mode-set-action-v1",
    CHANNEL_SLOW_MODE_SET_ACTION_BYTES
);
moderation_body!(
    RoomNewMemberWaitSetAction,
    "room-new-member-wait-set-action-v1",
    NEW_MEMBER_WAIT_SET_ACTION_BYTES
);
