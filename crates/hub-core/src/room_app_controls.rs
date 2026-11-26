//! The app-room pin of plan slice S1 (note 33, section 5): one channel's
//! current mini-app bundle and state epoch.
//!
//! A pin is a latest-state record: one per channel, each overwriting the one
//! before. Its authority is `INSTALL_APP`; a new pin with the same
//! `state_epoch` is an upgrade that keeps state, a new epoch starts empty
//! state. The bundle itself travels as an `ATTACHMENT` object and is checked
//! against `bundle` before it is unpacked.
//!
//! # Modes
//!
//! A pin's flags byte ([`RoomChannelAppFlags`]) sets the app room's mode (Yapps contract,
//! section 1): shared (no flag), ledger ([`RoomChannelAppFlags::LEDGER`]) or host
//! ([`RoomChannelAppFlags::HOST`]); both together are refused. In ledger mode:
//!
//! - moderation never removes an author's past app updates; a kick or ban
//!   only stops future writes;
//! - the state epoch moves only forward by one, and only with a carry (ext field 4) that keeps
//!   the mode (`hub_room::app_pin_refusal`).
//!
//! The mode changes only with a new epoch. A ledger or host pin names the key requests are
//! sealed to (`host_key`, ext field 6) and may name up to four delegates (ext field 8):
//! accounts that serve for the pin's author. The host is always the pin's author, never the
//! bundle's developer.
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

/// The pin's extension region cap, its length prefix included: room for the bundle message
/// (35), the carry (77), the host key (35) and four delegates (132) with framing, about 280,
/// and for the small fields a later build adds. It cannot grow after the 0.0.2 tag.
pub const ROOM_CHANNEL_APP_SET_EXTENSION_BYTES: usize = 512;

/// The most delegates one pin names.
pub const ROOM_CHANNEL_APP_DELEGATES: usize = 4;

/// A pin's mode flags, one byte on the wire: bit 0 [`Self::LEDGER`], bit 1 [`Self::HOST`]
/// (see the module documentation). Both together are malformed. Every other bit is unknown to
/// this build, so a value that sets one is refused as a whole (`UnknownKind`): a later build
/// may define any of them to change what a pin means, and silently ignoring it would let two
/// builds judge the same pin differently. The same byte layout is the `flags` of an instance
/// message's `AppModeMeta` (`crate::webxdc_records`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomChannelAppFlags(u8);

impl RoomChannelAppFlags {
    /// Shared mode: every member who may write in the chat writes state.
    pub const OFF: Self = Self(0);
    /// Ledger mode: the keeper orders every writer's entries; moderation never removes an
    /// author's past updates and the epoch moves only with a carry.
    pub const LEDGER: Self = Self(1);
    /// Host mode: only the host (the pin's author) and its delegates write state; every other
    /// member sends private requests.
    pub const HOST: Self = Self(2);
    const KNOWN_BITS: u8 = Self::LEDGER.0 | Self::HOST.0;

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

    /// Whether every bit set is one this build knows. A reserved bit makes the whole pin
    /// unknown, so a later build's mode restriction is never silently ignored here.
    #[must_use]
    pub const fn is_known(self) -> bool {
        self.0 & !Self::KNOWN_BITS == 0
    }

    /// Whether the flags name one mode at most: never ledger and host together.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 & Self::KNOWN_BITS != Self::KNOWN_BITS
    }

    /// Whether ledger mode is on.
    #[must_use]
    pub const fn is_ledger(self) -> bool {
        self.0 & Self::LEDGER.0 != 0
    }

    /// Whether host mode is on.
    #[must_use]
    pub const fn is_host(self) -> bool {
        self.0 & Self::HOST.0 != 0
    }

    /// Whether a mode other than shared is on: the instance then has an authority that holds
    /// a host key.
    #[must_use]
    pub const fn has_authority(self) -> bool {
        self.0 & Self::KNOWN_BITS != 0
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
        /// Compaction (Yapps contract 4.1): the epoch starts from this state blob, an
        /// attachment of the named message, as its first update. Even: every 0.0.2 reader
        /// implements it, and one that cannot fetch the blob waits, as for a missing bundle.
        4 => carry: crate::webxdc_records::AppCarry,
        /// The X25519 public key requests to the host are sealed to. Required with a mode
        /// flag, refused without one.
        6 => host_key: [u8; 32],
        /// Accounts that serve for the pin's author (normally the Space's mirror): distinct,
        /// never zero, at most [`ROOM_CHANNEL_APP_DELEGATES`], only with a mode flag. A new pin
        /// revokes them.
        8 => delegates: crate::bounded::BoundedVec<crate::ids::AccountId, ROOM_CHANNEL_APP_DELEGATES>,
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
    /// The app room's mode; see the module documentation.
    pub flags: RoomChannelAppFlags,
    pub name: RoomChannelName,
    pub icon_hash: Option<CiphertextBlobHash>,
    pub ext: RoomChannelAppSetExt,
}

impl RoomChannelAppSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.flags.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(u16::from(
                self.flags.bits(),
            )));
        }
        if !self.flags.is_valid() {
            return Err(RoomScopedControlShapeError::InvalidChannelApp);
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
        if let Some(carry) = &self.ext.carry {
            carry
                .validate_shape()
                .map_err(|_| RoomScopedControlShapeError::InvalidChannelApp)?;
        }
        let authority = self.flags.has_authority();
        if authority != self.ext.host_key.is_some()
            || self.ext.host_key.is_some_and(|key| key == [0; 32])
        {
            return Err(RoomScopedControlShapeError::InvalidChannelApp);
        }
        if let Some(delegates) = &self.ext.delegates {
            let delegates = delegates.as_slice();
            if !authority
                || delegates.iter().enumerate().any(|(index, delegate)| {
                    delegate.as_bytes() == &[0; 32] || delegates[..index].contains(delegate)
                })
            {
                return Err(RoomScopedControlShapeError::InvalidChannelApp);
            }
        }
        Ok(())
    }
}

canonical_body!(
    RoomChannelAppSetAction,
    "room-channel-app-set-action-v1",
    ROOM_CHANNEL_APP_SET_ACTION_BYTES + ROOM_CHANNEL_APP_SET_EXTENSION_BYTES,
    RoomChannelAppSetAction::validate_shape => |error| match error {
        RoomScopedControlShapeError::UnknownKind(code) => CanonicalShapeError::unknown(code),
        RoomScopedControlShapeError::ZeroIdentifier => {
            CanonicalShapeError::new("channel app pin names a zero hash")
        }
        RoomScopedControlShapeError::InvalidChannelApp => {
            CanonicalShapeError::new("channel app pin bundle, mode, carry or authority is out of bounds")
        }
        _ => CanonicalShapeError::new("invalid channel app pin"),
    };
    ext = ROOM_CHANNEL_APP_SET_EXTENSION_BYTES
);
