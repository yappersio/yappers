//! Permission controls for accepted P-ROLE-PERMISSIONS-2.
//! Registered only as part of the complete governance/judge/loss/oracle and App dependency.
use crate::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    ids::{RoomCategoryId, RoomOperationId},
    limits::{SMALL_EXTENSION_BYTES, UNKNOWN_SUBJECT_BODY_BYTES},
    room_permissions::RoomPermissions,
    room_scoped_governance::UnknownSubjectBody,
    wire::WireVersion,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

pub const SPACE_EVERYONE_PERMISSIONS_SET_KIND_CODE: u16 = 41;
pub const CHANNEL_PERMISSION_OVERRIDE_SET_KIND_CODE: u16 = 43;
/// ADR 0061: a category's override of one target, in the Space scope. Odd:
/// it changes what members may do in every channel that inherits it.
pub const CATEGORY_PERMISSION_OVERRIDE_SET_KIND_CODE: u16 = 53;
pub const ATTACH_FILES_BIT: u8 = 14;
pub const PIN_MESSAGES_BIT: u8 = 15;
pub const STREAM_BIT: u8 = 16;
pub const CHANNEL_OVERRIDABLE_BITS: u64 = (1 << 12)
    | (1 << ATTACH_FILES_BIT)
    | (1 << PIN_MESSAGES_BIT)
    | (1 << STREAM_BIT)
    | RoomPermissions::CREATE_THREADS.bits()
    | RoomPermissions::SEND_IN_THREADS.bits()
    | RoomPermissions::MANAGE_THREADS.bits();
const _: () = assert!(
    CHANNEL_OVERRIDABLE_BITS == RoomPermissions::CHANNEL_OVERRIDABLE.bits(),
    "one channel-overridable set"
);

/// A future target still fits the unchanged opaque subject body after the
/// 32-byte channel selector and maximal kind/body framing. No new subject
/// tags are registered by this codec-only foundation.
const TARGET_BODY_BYTES: usize = UNKNOWN_SUBJECT_BODY_BYTES - 32 - 4;
const TARGET_BYTES: usize = 3 + 1 + TARGET_BODY_BYTES;
pub const EVERYONE_PERMISSIONS_ACTION_BYTES: usize = 1 + 10 + SMALL_EXTENSION_BYTES;
pub const CHANNEL_PERMISSION_OVERRIDE_ACTION_BYTES: usize =
    1 + TARGET_BYTES + 10 + 10 + SMALL_EXTENSION_BYTES;
pub const CATEGORY_PERMISSION_OVERRIDE_ACTION_BYTES: usize =
    CHANNEL_PERMISSION_OVERRIDE_ACTION_BYTES + 32;
pub const CHANNEL_PERMISSION_SYNC_ACTION_BYTES: usize = 1 + 1 + 32 + SMALL_EXTENSION_BYTES;
const _: () = assert!(TARGET_BODY_BYTES >= 32 && TARGET_BODY_BYTES < 128);
const _: () = assert!(32 + TARGET_BYTES <= UNKNOWN_SUBJECT_BODY_BYTES);

/// Known selectors and bounded future values share the same length-prefixed
/// payload layout, so learning a target never changes its preserved bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoomPermissionOverrideTarget {
    Everyone,
    Role { role_id: RoomOperationId },
    Unknown { code: u16, body: UnknownSubjectBody },
}
impl Serialize for RoomPermissionOverrideTarget {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (code, body) = match self {
            Self::Unknown { code: 1 | 2, .. } => {
                return Err(serde::ser::Error::custom(
                    "known permission target cannot be opaque",
                ));
            }
            Self::Everyone => (1_u16, &[][..]),
            Self::Role { role_id } => (2, role_id.as_bytes().as_slice()),
            Self::Unknown { code, body } => (*code, body.as_slice()),
        };
        let body = BoundedBytes::<TARGET_BODY_BYTES>::new(body.to_vec())
            .map_err(serde::ser::Error::custom)?;
        (code, body).serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for RoomPermissionOverrideTarget {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (code, body) = <(u16, BoundedBytes<TARGET_BODY_BYTES>)>::deserialize(deserializer)?;
        match code {
            1 if body.as_slice().is_empty() => Ok(Self::Everyone),
            2 if body.as_slice().len() == 32 => Ok(Self::Role {
                role_id: RoomOperationId::from_bytes(
                    body.as_slice().try_into().map_err(de::Error::custom)?,
                ),
            }),
            1 | 2 => Err(de::Error::custom(
                "invalid permission override target payload",
            )),
            code => Ok(Self::Unknown {
                code,
                body: UnknownSubjectBody::new(body.as_slice())
                    .ok_or_else(|| de::Error::custom("permission target exceeds subject bound"))?,
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceEveryonePermissionsSetAction {
    pub version: WireVersion,
    pub permissions: RoomPermissions,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelPermissionOverrideSetAction {
    pub version: WireVersion,
    pub target: RoomPermissionOverrideTarget,
    pub allow: RoomPermissions,
    pub deny: RoomPermissions,
    pub ext: OpaqueExtensions,
}
impl RoomChannelPermissionOverrideSetAction {
    fn check(&self) -> Result<(), CanonicalShapeError> {
        check_override(
            self.target,
            self.allow,
            self.deny,
            CHANNEL_PERMISSION_OVERRIDE_SET_KIND_CODE,
        )
    }
}

/// ADR 0061: one target's override of a category, which every channel placed
/// in the category and synced with it reads by reference. Same target and
/// permission rules as a channel override.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryPermissionOverrideSetAction {
    pub version: WireVersion,
    pub category_id: RoomCategoryId,
    pub target: RoomPermissionOverrideTarget,
    pub allow: RoomPermissions,
    pub deny: RoomPermissions,
    pub ext: OpaqueExtensions,
}

/// ADR 0061: `Some(category)` makes the channel follow that category's
/// overrides and sets its own aside ("sync with category"); `None` makes it
/// keep its own. A channel with no such record keeps its own; a move never
/// changes which one applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelPermissionSyncSetAction {
    pub version: WireVersion,
    pub category_id: Option<RoomCategoryId>,
    pub ext: OpaqueExtensions,
}

fn check_override(
    target: RoomPermissionOverrideTarget,
    allow: RoomPermissions,
    deny: RoomPermissions,
    kind_code: u16,
) -> Result<(), CanonicalShapeError> {
    if matches!(target, RoomPermissionOverrideTarget::Role { role_id }
        if role_id.as_bytes() == &[0; 32])
    {
        return Err(CanonicalShapeError::new("permission override role is zero"));
    }
    if allow.bits() & deny.bits() != 0 {
        return Err(CanonicalShapeError::new(
            "permission override allow/deny overlap",
        ));
    }
    let requested = allow.bits() | deny.bits();
    let known_non_overridable = RoomPermissions::ALL_ASSIGNABLE.bits() & !CHANNEL_OVERRIDABLE_BITS;
    if requested & known_non_overridable != 0 {
        return Err(CanonicalShapeError::new(
            "permission is not channel overridable",
        ));
    }
    if matches!(target, RoomPermissionOverrideTarget::Unknown { .. })
        || requested & !CHANNEL_OVERRIDABLE_BITS != 0
    {
        // The action changes authority. Unsupported future target/permission
        // semantics preserve the whole action as critical unknown, never
        // apply just the subset this reader happens to understand.
        return Err(CanonicalShapeError::unknown(kind_code));
    }
    Ok(())
}
impl private::Sealed for RoomSpaceEveryonePermissionsSetAction {}
impl CanonicalBody for RoomSpaceEveryonePermissionsSetAction {
    const BODY_NAME: &'static str = "room-space-everyone-permissions-set-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = EVERYONE_PERMISSIONS_ACTION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
}
impl private::Sealed for RoomChannelPermissionOverrideSetAction {}
impl CanonicalBody for RoomChannelPermissionOverrideSetAction {
    const BODY_NAME: &'static str = "room-channel-permission-override-set-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_PERMISSION_OVERRIDE_ACTION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.check()
    }
}
impl private::Sealed for RoomCategoryPermissionOverrideSetAction {}
impl CanonicalBody for RoomCategoryPermissionOverrideSetAction {
    const BODY_NAME: &'static str = "room-category-permission-override-set-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CATEGORY_PERMISSION_OVERRIDE_ACTION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new(
                "permission override category is zero",
            ));
        }
        check_override(
            self.target,
            self.allow,
            self.deny,
            CATEGORY_PERMISSION_OVERRIDE_SET_KIND_CODE,
        )
    }
}
impl private::Sealed for RoomChannelPermissionSyncSetAction {}
impl CanonicalBody for RoomChannelPermissionSyncSetAction {
    const BODY_NAME: &'static str = "room-channel-permission-sync-set-action-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = CHANNEL_PERMISSION_SYNC_ACTION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self
            .category_id
            .is_some_and(|category| category.as_bytes() == &[0; 32])
        {
            return Err(CanonicalShapeError::new("permission sync category is zero"));
        }
        Ok(())
    }
}
