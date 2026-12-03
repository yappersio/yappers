//! Permission and history registries for ADR 0055 scoped authority.
//!
//! These scalars describe a grant; they do not authorize its issuer or recipient.
//! Their enclosing signed carrier owns the wire version and authority scope.
//!
//! Both are open (P-FORWARD-COMPAT D3, D8): a permission bit this build does not know is kept
//! and grants nothing, and a history entitlement it does not know makes its body unknown.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::codec::{CanonicalBody, CanonicalShapeError, private};

/// Assignable permissions only. System admin appointment and ownership transfer
/// are owner-only actions and cannot be represented in this mask. A mask keeps the
/// bits a newer build wrote, so a role edit copies them through, but only the bits
/// this build knows ([`Self::ALL_ASSIGNABLE`]) ever grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomPermissions(u64);

impl RoomPermissions {
    pub const NONE: Self = Self(0);
    pub const VIEW_CHANNEL: Self = Self(1 << 0);
    pub const SEND_MESSAGE: Self = Self(1 << 1);
    pub const JOIN_VOICE: Self = Self(1 << 2);
    pub const SPEAK: Self = Self(1 << 3);
    pub const DELETE_OTHERS_MESSAGES: Self = Self(1 << 4);
    pub const INVITE: Self = Self(1 << 5);
    pub const KICK: Self = Self(1 << 6);
    pub const BAN: Self = Self(1 << 7);
    pub const UNBAN: Self = Self(1 << 8);
    pub const MANAGE_CHANNELS: Self = Self(1 << 9);
    pub const MANAGE_ROLES: Self = Self(1 << 10);
    pub const MANAGE_SPACE: Self = Self(1 << 11);
    /// ADR 0055 plan slice S42a: react to a message of a channel one reads,
    /// read-only (announcement) access included, as in comparable chat apps.
    pub const ADD_REACTIONS: Self = Self(1 << 12);
    /// Test round 1, T34: write the Space's word filter and approve a
    /// message it holds for review. The owner and an Admin hold it, as they
    /// hold every bit, and a role can grant it.
    pub const MODERATE_MESSAGES: Self = Self(1 << 13);

    pub const ATTACH_FILES: Self = Self(1 << 14);
    pub const PIN_MESSAGES: Self = Self(1 << 15);
    pub const STREAM: Self = Self(1 << 16);
    /// Rename/avatar/description only; grants no management action.
    pub const EDIT_INFO: Self = Self(1 << 17);
    /// Keep a full copy of the Space on one's devices and serve it to members
    /// (the Space mirror). A Space-level permission no channel override
    /// reaches; MANAGE_SPACE grants the same (see [`Self::grants_mirror`]).
    pub const MIRROR_SPACE: Self = Self(1 << 18);
    /// Pin an app room's mini-app bundle and state epoch (plan slice S1).
    /// The owner and an Admin hold it as they hold every bit, and
    /// MANAGE_SPACE grants it. A channel override cannot set or clear it.
    pub const INSTALL_APP: Self = Self(1 << 19);
    /// Play a soundboard clip in a call of this Space, listen-only included.
    pub const USE_SOUNDBOARD: Self = Self(1 << 20);
    /// Add, rename and remove the Space's soundboard clips.
    pub const MANAGE_SOUNDS: Self = Self(1 << 21);
    /// Add or remove items of the Space sticker pack inside its hidden
    /// expressions channel. Space-wide; no channel override reaches it.
    pub const MANAGE_EXPRESSIONS: Self = Self(1 << 22);
    /// Moderation pack (2026-11-27): put a member in timeout and lift it
    /// (`MEMBER_TIMED_OUT`). The owner and an Admin hold it, as they hold
    /// every bit, and a role can grant it. Space-wide.
    pub const MODERATE_MEMBERS: Self = Self(1 << 23);
    /// Start a thread in a channel, or a post in a forum channel
    /// (docs/design/threads.md). In the Space default; channel-overridable.
    pub const CREATE_THREADS: Self = Self(1 << 24);
    /// Send messages in a channel's threads. In the Space default;
    /// channel-overridable.
    pub const SEND_IN_THREADS: Self = Self(1 << 25);
    /// Rename, archive, lock and hide any thread of a channel.
    pub const MANAGE_THREADS: Self = Self(1 << 26);
    /// What a new Space's members may do with threads by default.
    pub const THREADS_DEFAULT: Self = Self::CREATE_THREADS.union(Self::SEND_IN_THREADS);
    pub const GROUP_MEMBER_BASE: Self = Self::VIEW_CHANNEL
        .union(Self::SEND_MESSAGE)
        .union(Self::JOIN_VOICE)
        .union(Self::SPEAK)
        .union(Self::ADD_REACTIONS)
        .union(Self::ATTACH_FILES)
        .union(Self::STREAM)
        .union(Self::USE_SOUNDBOARD);
    pub const GROUP_MEMBER_DEFAULT: Self = Self::GROUP_MEMBER_BASE.union(Self::INVITE);
    pub const fn is_group_member_mask(self) -> bool {
        self.difference(Self::INVITE.union(Self::EDIT_INFO)).bits()
            == Self::GROUP_MEMBER_BASE.bits()
    }
    pub const CHANNEL_OVERRIDABLE: Self = Self::ADD_REACTIONS
        .union(Self::ATTACH_FILES)
        .union(Self::PIN_MESSAGES)
        .union(Self::STREAM)
        .union(Self::CREATE_THREADS)
        .union(Self::SEND_IN_THREADS)
        .union(Self::MANAGE_THREADS);

    /// Every permission this build knows: bits 0..=26.
    pub const ALL_ASSIGNABLE: Self = Self(0x7ff_ffff);

    /// Any mask, unknown bits included.
    #[must_use]
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    #[must_use]
    pub const fn bits(self) -> u64 {
        self.0
    }

    /// Whether this mask grants every permission `other` names, on the bits this build knows
    /// only: an unknown bit of this mask grants nothing, and one of `other` asks for nothing.
    /// Set containment alone is not an authority or delegation check.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        let wanted = other.0 & Self::ALL_ASSIGNABLE.0;
        self.0 & wanted == wanted
    }

    pub const fn grants_report_moderation(self) -> bool {
        self.0 & (Self::DELETE_OTHERS_MESSAGES.0 | Self::KICK.0 | Self::BAN.0) != 0
    }

    /// Whether this mask lets its holder mirror the Space: MANAGE_SPACE or
    /// MIRROR_SPACE. The owner and Admins hold every bit, so this is the whole
    /// rule once their mask is resolved.
    #[must_use]
    pub const fn grants_mirror(self) -> bool {
        self.contains(Self::MANAGE_SPACE) || self.contains(Self::MIRROR_SPACE)
    }

    /// Every bit either mask holds.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Every bit both masks hold: how concurrent masks for one role resolve
    /// (ADR 0055 owner decision 5).
    #[must_use]
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Every bit this mask holds and `other` does not: what a role update
    /// takes from the mask it replaces (ADR 0055 owner decision 33).
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

// A Postcard varint, so a mask written as a `u16` reads unchanged.
impl Serialize for RoomPermissions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomPermissions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u64::deserialize(deserializer).map(Self)
    }
}

impl private::Sealed for RoomPermissions {}

impl CanonicalBody for RoomPermissions {
    const BODY_NAME: &'static str = "RoomPermissions";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 10;
}

/// Entitlement fixed by the exact access-grant incarnation, or for a join by
/// the Space's history policy in its causal past (ADR 0055 plan slice S35).
/// `ALL_RETAINED` reads every epoch a channel retains; `FROM_GRANT` holds only
/// the epochs from its grant on and is shown only the content from there on
/// (see `hub_room::ScopedChannelHistory` for how that is judged).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomHistoryEntitlement(u16);

impl RoomHistoryEntitlement {
    pub const ALL_RETAINED: Self = Self(1);
    pub const FROM_GRANT: Self = Self(2);

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    /// Whether this build knows the entitlement; a body naming one it does not is unknown.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1 | 2)
    }
}

impl Serialize for RoomHistoryEntitlement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomHistoryEntitlement {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u16::deserialize(deserializer).map(Self)
    }
}

impl private::Sealed for RoomHistoryEntitlement {}

impl CanonicalBody for RoomHistoryEntitlement {
    const BODY_NAME: &'static str = "RoomHistoryEntitlement";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 3;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.is_known() {
            return Err(CanonicalShapeError::unknown(self.0));
        }
        Ok(())
    }
}
