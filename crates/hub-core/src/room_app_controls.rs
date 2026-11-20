//! The app-room pin of plan slice S1 (note 33, section 5): one channel's
//! current mini-app bundle and state epoch.
//!
//! A pin is a latest-state record: one per channel, each overwriting the one
//! before. Its authority is `INSTALL_APP`; a new pin with the same
//! `state_epoch` is an upgrade that keeps state, a new epoch starts empty
//! state. The bundle itself travels as an `ATTACHMENT` object and is checked
//! against `bundle` before it is unpacked.
//!
//! # Ledger mode
//!
//! A pin may turn the channel's ledger mode on
//! ([`RoomChannelAppLedgerFlags::LEDGER`]). In that mode:
//!
//! - moderation never removes an author's past app updates; a kick or ban
//!   only stops future writes (runtime behaviour of the lane slices S5/S6,
//!   not this core record);
//! - a pin that changes `state_epoch` is refused for that channel. The mode
//!   itself is turned off by a pin that keeps the epoch, after which a later
//!   pin may start a new one.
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
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + crate::limits::SMALL_EXTENSION_BYTES
        <= crate::limits::ROOM_SCOPED_CONTROL_BODY_BYTES
);

/// How a pin sets the channel's ledger mode, one byte on the wire: bit 0
/// says the channel's app updates are a ledger (see the module
/// documentation). Every other bit is unknown to this build, so a value that
/// sets one is refused as a whole (`UnknownKind`): a later build may define
/// any of them to change what a pin means, and silently ignoring it would
/// let two builds judge the same pin differently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomChannelAppLedgerFlags(u8);

impl RoomChannelAppLedgerFlags {
    /// The mode is off: moderation may remove past updates and a new pin may
    /// start a new state epoch.
    pub const OFF: Self = Self(0);
    /// Moderation never removes an author's past app updates -- a kick or ban
    /// only stops future writes -- and no pin may change `state_epoch` while
    /// this is set. A pin that keeps the epoch turns it off.
    pub const LEDGER: Self = Self(1);
    const LEDGER_BIT: u8 = Self::LEDGER.0;

    /// The byte as sent.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// The flags `bits` names; every value is accepted and kept, and
    /// [`Self::is_known`] says whether this build can judge it.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Whether every bit set is one this build knows: only
    /// [`Self::LEDGER`]'s. A reserved bit makes the whole pin unknown, so a
    /// later build's mode restriction is never silently ignored here.
    #[must_use]
    pub const fn is_known(self) -> bool {
        self.0 & !Self::LEDGER_BIT == 0
    }

    /// Whether ledger mode is on.
    #[must_use]
    pub const fn is_ledger(self) -> bool {
        self.0 & Self::LEDGER_BIT != 0
    }
}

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
    /// Whether the channel's app updates are a ledger; see the module
    /// documentation.
    pub ledger: RoomChannelAppLedgerFlags,
    pub name: RoomChannelName,
    pub icon_hash: Option<CiphertextBlobHash>,
    pub ext: RoomChannelAppSetExt,
}

impl RoomChannelAppSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.ledger.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(u16::from(
                self.ledger.bits(),
            )));
        }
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
        Ok(())
    }
}

canonical_body!(
    RoomChannelAppSetAction,
    "room-channel-app-set-action-v1",
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + crate::limits::SMALL_EXTENSION_BYTES,
    RoomChannelAppSetAction::validate_shape => |error| match error {
        RoomScopedControlShapeError::UnknownKind(code) => CanonicalShapeError::unknown(code),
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
