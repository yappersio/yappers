//! Closed permission and history registries for ADR 0055 scoped authority.
//!
//! These scalars describe a grant; they do not authorize its issuer or recipient.
//! Their enclosing signed carrier owns the wire version and authority scope.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::codec::{CanonicalBody, private};

/// Assignable permissions only. System admin appointment and ownership transfer
/// are owner-only actions and cannot be represented in this mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomPermissions(u16);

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
    pub const ALL_ASSIGNABLE: Self = Self(0x3fff);

    pub const fn from_bits(bits: u16) -> Result<Self, RoomPermissionShapeError> {
        if bits & !Self::ALL_ASSIGNABLE.0 != 0 {
            return Err(RoomPermissionShapeError::UnknownPermissionBits);
        }
        Ok(Self(bits))
    }

    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Set containment alone is not an authority or delegation check.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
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

impl Serialize for RoomPermissions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomPermissions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bits(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl private::Sealed for RoomPermissions {}

impl CanonicalBody for RoomPermissions {
    const BODY_NAME: &'static str = "RoomPermissions";
    const MAX_BODY_BYTES: usize = 3;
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

    pub const fn from_code(code: u16) -> Result<Self, RoomPermissionShapeError> {
        match code {
            1 | 2 => Ok(Self(code)),
            _ => Err(RoomPermissionShapeError::UnknownHistoryEntitlement),
        }
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }
}

impl Serialize for RoomHistoryEntitlement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for RoomHistoryEntitlement {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_code(u16::deserialize(deserializer)?).map_err(de::Error::custom)
    }
}

impl private::Sealed for RoomHistoryEntitlement {}

impl CanonicalBody for RoomHistoryEntitlement {
    const BODY_NAME: &'static str = "RoomHistoryEntitlement";
    const MAX_BODY_BYTES: usize = 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomPermissionShapeError {
    #[error("unknown room permission bits")]
    UnknownPermissionBits,
    #[error("unknown room history entitlement")]
    UnknownHistoryEntitlement,
}
