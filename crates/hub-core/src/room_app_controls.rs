//! The app-room pin of plan slice S1 (note 33, section 5): one channel's
//! current mini-app bundle and state epoch.
//!
//! A pin is a latest-state record: one per channel, each overwriting the one
//! before. Its authority is `INSTALL_APP`; a new pin with the same
//! `state_epoch` is an upgrade that keeps state, a new epoch starts empty
//! state. The bundle itself travels as an `ATTACHMENT` object and is checked
//! against `bundle` before it is unpacked.
//!
//! # Mode
//!
//! A pin names its app's mode ([`AppMode`], one byte). 0.0.2 runs only
//! [`AppMode::SHARED`]; a pin of any other mode stays a valid pin, its room is
//! kept, and the app shows "needs a newer version" instead of running (the
//! forward rule in `docs/design/webxdc-extensions.md`). The mode changes only
//! with a new epoch (`hub_room::app_pin_refusal`).
use crate::codec::canonical_body;
use crate::{
    codec::{CanonicalShapeError, extensions},
    ids::{CiphertextBlobHash, RoomOperationId},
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
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + ROOM_CHANNEL_APP_SET_EXTENSION_BYTES
        <= crate::limits::ROOM_SCOPED_CONTROL_BODY_BYTES
);

/// The pin's extension region cap, its length prefix included: the bundle message (35) and the
/// carry (77) with framing, and room for the fields a later mode adds. It cannot grow after the
/// 0.0.2 tag.
pub const ROOM_CHANNEL_APP_SET_EXTENSION_BYTES: usize = 512;

pub use crate::webxdc_records::AppMode;

extensions! {
    /// A [`RoomChannelAppSetAction`]'s extension region.
    pub struct RoomChannelAppSetExt {
        /// Webxdc S6r2: the create operation of the channel message whose
        /// `.xdc` attachment is the pinned bundle; members fetch exactly that
        /// file and check it against `bundle`. Even, so ignorable: a reader
        /// that skips it cannot locate the bundle and runs nothing, which
        /// fails closed, and the pin's verdict and checkpoint row do not
        /// depend on it.
        2 => bundle_message: RoomOperationId,
        /// Compaction (Yapps contract 4.1): the epoch starts from this state blob, an
        /// attachment of the named message, as its first update. Even: every 0.0.2 reader
        /// implements it, and one that cannot fetch the blob waits, as for a missing bundle.
        4 => carry: crate::webxdc_records::AppCarry,
    }
}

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
    /// The app's mode; see the module documentation.
    pub mode: AppMode,
    pub name: RoomChannelName,
    pub icon_hash: Option<CiphertextBlobHash>,
    pub ext: RoomChannelAppSetExt,
}

impl RoomChannelAppSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.bundle.as_bytes() == &[0; 32]
            || self
                .icon_hash
                .is_some_and(|icon| icon.as_bytes() == &[0; 32])
            || self
                .ext
                .bundle_message
                .is_some_and(|message| message.as_bytes() == &[0; 32])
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
        if let Some(carry) = &self.ext.carry {
            carry
                .validate_shape()
                .map_err(|_| RoomScopedControlShapeError::InvalidChannelApp)?;
        }
        Ok(())
    }
}

canonical_body!(
    RoomChannelAppSetAction,
    "room-channel-app-set-action-v1",
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + ROOM_CHANNEL_APP_SET_EXTENSION_BYTES,
    RoomChannelAppSetAction::validate_shape => |error| match error {
        RoomScopedControlShapeError::ZeroIdentifier => {
            CanonicalShapeError::new("channel app pin names a zero hash")
        }
        RoomScopedControlShapeError::InvalidChannelApp => {
            CanonicalShapeError::new("channel app pin bundle or carry is out of bounds")
        }
        _ => CanonicalShapeError::new("invalid channel app pin"),
    };
    ext = ROOM_CHANNEL_APP_SET_EXTENSION_BYTES
);
