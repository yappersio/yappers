//! The app-room pin of plan slice S1 (note 33, section 5): one channel's
//! current mini-app bundle and state epoch.
//!
//! A pin is a latest-state record: one per channel, each overwriting the one
//! before. Its authority is `INSTALL_APP`; a new pin with the same
//! `state_epoch` is an upgrade that keeps state, a new epoch starts empty
//! state. The bundle itself travels as an `ATTACHMENT` object and is checked
//! against `bundle` before it is unpacked.
use crate::codec::canonical_body;
use crate::{
    codec::{CanonicalShapeError, OpaqueExtensions},
    ids::CiphertextBlobHash,
    limits::{
        CHANNEL_APP_BUNDLE_MAX_BYTES, ROOM_CHANNEL_APP_SET_ACTION_BYTES, ROOM_CHANNEL_NAME_BYTES,
    },
    room_channel::RoomChannelName,
    room_scoped_control::RoomScopedControlShapeError,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

/// Odd code: a build that does not know the pin must stop managing the
/// Space, since the record changes which app and which state epoch its
/// readers run.
pub const CHANNEL_APP_SET_KIND_CODE: u16 = 63;

const _: () = assert!(
    ROOM_CHANNEL_NAME_BYTES < 128,
    "the name length prefix is one byte"
);
const _: () = assert!(
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + crate::limits::SMALL_EXTENSION_BYTES
        <= crate::limits::ROOM_SCOPED_CONTROL_BODY_BYTES
);

/// `CHANNEL_APP_SET`, in one channel's own authority scope: the app room's
/// current bundle, its display name and icon, and the state epoch app updates
/// are admitted under. `bundle` is the hash of the compressed `.xdc` bytes;
/// `size` is their compressed length.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelAppSetAction {
    pub version: WireVersion,
    pub bundle: CiphertextBlobHash,
    pub size: u64,
    pub state_epoch: u32,
    pub name: RoomChannelName,
    pub icon_hash: Option<CiphertextBlobHash>,
    pub ext: OpaqueExtensions,
}

impl RoomChannelAppSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.bundle.as_bytes() == &[0; 32]
            || self
                .icon_hash
                .is_some_and(|icon| icon.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.size == 0 || self.size > CHANNEL_APP_BUNDLE_MAX_BYTES {
            return Err(RoomScopedControlShapeError::InvalidChannelApp);
        }
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        Ok(())
    }
}

canonical_body!(
    RoomChannelAppSetAction,
    "room-channel-app-set-action-v1",
    ROOM_CHANNEL_APP_SET_ACTION_BYTES,
    RoomChannelAppSetAction::validate_shape => |error| match error {
        RoomScopedControlShapeError::ZeroIdentifier => {
            CanonicalShapeError::new("channel app pin names a zero hash")
        }
        RoomScopedControlShapeError::InvalidChannelApp => {
            CanonicalShapeError::new("channel app bundle size is out of bounds")
        }
        _ => CanonicalShapeError::new("invalid channel app pin"),
    };
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
