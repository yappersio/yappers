use super::*;
use crate::{room_scoped_operation::RoomScopedOperationIdBody, wire::Ed25519Signature};

/// A role name is a display name bounded like a channel's: nonempty, free of
/// surrounding whitespace and control characters. Naming a role "Admin"
/// grants nothing of the system Admin class (ADR 0055 plan section 2.4).
fn validate_role_name(name: &RoomChannelName) -> Result<(), RoomScopedControlShapeError> {
    let name = name.as_str();
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(RoomScopedControlShapeError::InvalidDisplayName);
    }
    Ok(())
}

/// A role's colour: an RGB value `0xRRGGBB`, so at most
/// [`RoomRoleColor::MAX_RGB`]. A wire-decoded colour may carry any `u32`;
/// its containing action's shape validation rejects one past the bound, as
/// [`OrderKey::validate_shape`] is checked by its containing action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomRoleColor(u32);

impl RoomRoleColor {
    /// White, the largest RGB value.
    pub const MAX_RGB: u32 = 0x00FF_FFFF;

    /// Wraps `rgb`, refused past [`Self::MAX_RGB`].
    pub fn new(rgb: u32) -> Result<Self, RoomScopedControlShapeError> {
        let color = Self(rgb);
        color.validate_shape()?;
        Ok(color)
    }

    /// The colour as `0xRRGGBB`.
    #[must_use]
    pub const fn rgb(self) -> u32 {
        self.0
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.0 > Self::MAX_RGB {
            return Err(RoomScopedControlShapeError::InvalidRoleColor);
        }
        Ok(())
    }
}

/// The id of an icon of the app's built-in set (test round 1, T10): a
/// role's badge or a channel's icon. Kebab-case ASCII -- words of lowercase
/// letters and digits joined by single hyphens -- of 1 to
/// [`ROOM_ICON_ID_BYTES`] bytes. The id names an icon and nothing else: a
/// client that does not know it shows none. A wire-decoded id is held to the
/// length bound by its `BoundedString`, and to the rest by its containing
/// action's shape validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoomIconId(BoundedString<ROOM_ICON_ID_BYTES>);

impl RoomIconId {
    /// Wraps `id`, refused unless it is a kebab-case ASCII id within the
    /// bound.
    pub fn new(id: String) -> Result<Self, RoomScopedControlShapeError> {
        let icon =
            Self(BoundedString::new(id).map_err(|_| RoomScopedControlShapeError::InvalidIconId)?);
        icon.validate_shape()?;
        Ok(icon)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        let kebab = self.0.as_str().split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        });
        if !kebab {
            return Err(RoomScopedControlShapeError::InvalidIconId);
        }
        Ok(())
    }
}

/// A role's look beside its name (test round 1, T10): its colour and badge,
/// each `None` for the default, both checked when present.
fn validate_role_look(
    color: Option<&RoomRoleColor>,
    badge: Option<&RoomIconId>,
) -> Result<(), RoomScopedControlShapeError> {
    if let Some(color) = color {
        color.validate_shape()?;
    }
    if let Some(badge) = badge {
        badge.validate_shape()?;
    }
    Ok(())
}

/// Defines a Space role (ADR 0055 plan slice S33a, owner decision 30): its
/// display name, the permission mask it gives every holder, and its look --
/// the colour and badge its holders' names show, each optional, and whether
/// the member list shows its holders as a group of their own (`hoist`). The
/// role's id is this operation's own id, so the payload carries none. The
/// mask is a [`RoomPermissions`], which has no bit for the owner-only
/// `appoint_admin` and `transfer_ownership`, so no role can carry them.
/// Whether its author may put these bits into a role is the reducer's
/// decision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleDefinedAction {
    pub version: WireVersion,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    pub color: Option<RoomRoleColor>,
    pub badge: Option<RoomIconId>,
    pub hoist: bool,
    pub ext: OpaqueExtensions,
}

impl RoomRoleDefinedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        validate_role_name(&self.name)?;
        validate_role_look(self.color.as_ref(), self.badge.as_ref())
    }
}

/// Replaces a role's name, mask and look (ADR 0055 plan slice S33a, owner
/// decision 30). An update carries all of them in full, a `None` colour or
/// badge clearing it: of two concurrent updates of one role, neither
/// covering the other, the masks intersect and the name and look of the one
/// with the greatest `(created_at_ms, operation_id)` win, so a partial
/// update would have no single meaning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleUpdatedAction {
    pub version: WireVersion,
    /// The role's `ROLE_DEFINED` operation.
    pub role_id: RoomOperationId,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    pub color: Option<RoomRoleColor>,
    pub badge: Option<RoomIconId>,
    pub hoist: bool,
    pub ext: OpaqueExtensions,
}

impl RoomRoleUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        validate_role_name(&self.name)?;
        validate_role_look(self.color.as_ref(), self.badge.as_ref())
    }
}

/// Deletes a role (ADR 0055 plan slice S33a, owner decision 30): terminal,
/// ending every assignment of it, and an assignment concurrent with the
/// deletion has no effect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleDeletedAction {
    pub version: WireVersion,
    pub role_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleDeletedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Assigns a role to one membership incarnation of its subject (ADR 0055
/// plan slice S33a, owner decision 30): the subject's `TARGET_INVITE_ACCEPTED`
/// operation, as a channel access grant names it. The assignment ends with
/// that incarnation, so a rejoin needs a new one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleAssignedAction {
    pub version: WireVersion,
    pub role_id: RoomOperationId,
    pub subject_account_id: AccountId,
    pub subject_membership_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleAssignedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.role_id.as_bytes() == &[0; 32]
            || self.subject_account_id.as_bytes() == &[0; 32]
            || self.subject_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Removes a role from its subject (ADR 0055 plan slice S33a, owner decision
/// 30), naming the assignment it saw. It ends every assignment of that role
/// to that subject it does not causally precede, so an assignment concurrent
/// with it has no effect and only a later one, which follows it, stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomRoleUnassignedAction {
    pub version: WireVersion,
    pub assignment_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomRoleUnassignedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.assignment_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Makes one membership incarnation of its subject a system Admin (ADR 0055
/// plan slice S33a, owner decision 30): every assignable permission and
/// every channel's retained history. Owner-only; the appointment ends with
/// the incarnation it names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAdminAppointedAction {
    pub version: WireVersion,
    pub subject_account_id: AccountId,
    pub subject_membership_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomAdminAppointedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.subject_account_id.as_bytes() == &[0; 32]
            || self.subject_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Ends an Admin appointment (ADR 0055 plan slice S33a, owner decision 30),
/// naming the appointment it saw; like [`RoomRoleUnassignedAction`] it ends
/// every appointment of that subject it does not causally precede.
/// Owner-only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAdminRemovedAction {
    pub version: WireVersion,
    pub appointment_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomAdminRemovedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.appointment_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Offers the Space's ownership to another member (ADR 0063): the heir and
/// the membership incarnation that makes it a member -- its
/// `TARGET_INVITE_ACCEPTED`, or the Space genesis when the founder is
/// offered the Space back. Only the current owner offers, never to itself,
/// and it keeps every right until the heir's `OWNERSHIP_ACCEPTED` of this
/// offer, which is the new owner's ownership. `account_signature` is the
/// offering account's root signature over [`SpaceTitleRecordSigned`]: a
/// device alone cannot sign it, and no device removal takes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOwnershipOfferedAction {
    pub version: WireVersion,
    pub new_owner_account_id: AccountId,
    pub new_owner_membership_operation_id: RoomOperationId,
    pub account_signature: Ed25519Signature,
    pub ext: OpaqueExtensions,
}

impl RoomOwnershipOfferedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.new_owner_account_id.as_bytes() == &[0; 32]
            || self.new_owner_membership_operation_id.as_bytes() == &[0; 32]
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// The heir's acceptance of an ownership offer (ADR 0063): the Space's new
/// ownership record, which the new owner's records name as their authority,
/// and the old owner's loss. `account_signature` is the heir account's root
/// signature over [`SpaceTitleRecordSigned`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOwnershipAcceptedAction {
    pub version: WireVersion,
    pub offer_operation_id: RoomOperationId,
    pub account_signature: Ed25519Signature,
    pub ext: OpaqueExtensions,
}

impl RoomOwnershipAcceptedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.offer_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Closes an open ownership offer (ADR 0063): the offering account
/// withdraws it, or the heir declines it; a contender of a disputed
/// handover steps back with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOwnershipOfferClosedAction {
    pub version: WireVersion,
    pub offer_operation_id: RoomOperationId,
    pub ext: OpaqueExtensions,
}

impl RoomOwnershipOfferClosedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.offer_operation_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Where a title record sits: its room and its place on its author's
/// device chain (ADR 0063).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitleRecordPlace {
    pub room_id: RoomId,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_seq: u64,
    pub previous_operation_id: Option<RoomOperationId>,
}

/// What a title record's account signature covers (ADR 0063, the
/// `hub.space-title-record.v1` domain): the record's room, kind, author
/// account and its place on its device chain -- so the signature vouches for
/// that chain below it -- and what it hands on or takes: for an offer the
/// heir and its incarnation, for an acceptance the offer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceTitleRecordSigned {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub control_kind: u16,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_seq: u64,
    pub previous_operation_id: Option<RoomOperationId>,
    pub subject_account_id: Option<AccountId>,
    pub subject_operation_id: RoomOperationId,
}

impl SpaceTitleRecordSigned {
    /// The signed body of `action`, a title record at `body`'s place: `None`
    /// for any other action.
    #[must_use]
    pub fn of_action(
        body: &RoomScopedOperationIdBody,
        action: &DecodedRoomScopedControlAction,
    ) -> Option<Self> {
        Self::at(
            TitleRecordPlace {
                room_id: body.scope.room_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                author_device_generation: body.author_device_generation,
                author_seq: body.author_seq,
                previous_operation_id: body.previous_operation_id,
            },
            action,
        )
    }

    /// The signed body of `action`, a title record at `place`, before its
    /// operation exists: what its author's root signs. `None` for any other
    /// action.
    #[must_use]
    pub fn at(place: TitleRecordPlace, action: &DecodedRoomScopedControlAction) -> Option<Self> {
        let (kind, subject_account_id, subject_operation_id) = match action {
            DecodedRoomScopedControlAction::OwnershipOffered(offer) => (
                RoomScopedControlKind::OWNERSHIP_OFFERED,
                Some(offer.new_owner_account_id),
                offer.new_owner_membership_operation_id,
            ),
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => (
                RoomScopedControlKind::OWNERSHIP_ACCEPTED,
                None,
                acceptance.offer_operation_id,
            ),
            _ => return None,
        };
        Some(Self {
            version: WireVersion::new(),
            room_id: place.room_id,
            control_kind: kind.code(),
            author_account_id: place.author_account_id,
            author_device_id: place.author_device_id,
            author_device_generation: place.author_device_generation,
            author_seq: place.author_seq,
            previous_operation_id: place.previous_operation_id,
            subject_account_id,
            subject_operation_id,
        })
    }

    /// The signed body and signature of `operation`, a title record: `None`
    /// for any other operation.
    #[must_use]
    pub fn of_operation(operation: &SignedRoomScopedOperation) -> Option<(Self, Ed25519Signature)> {
        let action = decode_room_scoped_control_action(operation).ok()?;
        let signature = match &action {
            DecodedRoomScopedControlAction::OwnershipOffered(offer) => offer.account_signature,
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
                acceptance.account_signature
            }
            _ => return None,
        };
        Some((
            Self::of_action(&operation.unsigned.id_body, &action)?,
            signature,
        ))
    }
}
