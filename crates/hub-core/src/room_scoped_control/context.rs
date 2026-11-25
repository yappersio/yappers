use super::*;

/// Shape/time checks only. Caller must verify signature, issuer permission,
/// request target, consumption and denial evidence before admitting membership.
/// Replay passes the signed acceptance time, never the receiver's current clock.
pub fn validate_target_invite_acceptance_time(
    invitation: &SignedRoomScopedOperation,
    accepted_at_ms: u64,
) -> Result<(), RoomTargetInviteTimeError> {
    let DecodedRoomScopedControlAction::TargetInviteCreated(invite) =
        decode_room_scoped_control_action(invitation)?
    else {
        return Err(RoomTargetInviteTimeError::NotTargetInvite);
    };
    if accepted_at_ms < invitation.unsigned.id_body.created_at_ms {
        return Err(RoomTargetInviteTimeError::BeforeIssue);
    }
    if accepted_at_ms >= invite.expires_at_ms {
        return Err(RoomTargetInviteTimeError::Expired);
    }
    Ok(())
}

/// Cross-carrier shape, selector and signed acceptance-time consistency only.
/// The acceptance's inline request removes the need for a side-channel
/// request; intake skew is checked separately on arrival, not against
/// acceptance time. Does not verify any signature, authority closure,
/// cancellation or consumption.
pub fn validate_target_invite_acceptance_context(
    invitation: &SignedRoomScopedOperation,
    acceptance: &SignedRoomScopedOperation,
) -> Result<(), RoomTargetInviteContextError> {
    let DecodedRoomScopedControlAction::TargetInviteCreated(invite) =
        decode_room_scoped_control_action(invitation)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    let DecodedRoomScopedControlAction::TargetInviteAccepted(accepted) =
        decode_room_scoped_control_action(acceptance)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    let request = &accepted.request.unsigned;
    if invitation.unsigned.id_body.scope.room_id != request.room_id
        || acceptance.unsigned.id_body.scope.room_id != request.room_id
        || invitation.unsigned.operation_id != request.invite_operation_id
        || accepted.invite_operation_id != invitation.unsigned.operation_id
        || accepted.target_account_id != invite.target_account_id
        || accepted.target_account_id != request.requester_account_id
    {
        return Err(RoomTargetInviteContextError::BindingMismatch);
    }
    let accepted_at_ms = acceptance.unsigned.id_body.created_at_ms;
    validate_target_invite_acceptance_time(invitation, accepted_at_ms)?;
    Ok(())
}

/// Binding only; does not authorize cancellation or establish that the invite
/// is still unconsumed. Those checks require complete authority/causal replay.
pub fn validate_target_invite_cancellation_context(
    invitation: &SignedRoomScopedOperation,
    cancellation: &SignedRoomScopedOperation,
) -> Result<(), RoomTargetInviteContextError> {
    if !matches!(
        decode_room_scoped_control_action(invitation)?,
        DecodedRoomScopedControlAction::TargetInviteCreated(_)
    ) {
        return Err(RoomTargetInviteContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::TargetInviteCancelled(cancelled) =
        decode_room_scoped_control_action(cancellation)?
    else {
        return Err(RoomTargetInviteContextError::WrongAction);
    };
    if invitation.unsigned.id_body.scope.room_id != cancellation.unsigned.id_body.scope.room_id
        || invitation.unsigned.operation_id != cancelled.invite_operation_id
    {
        return Err(RoomTargetInviteContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this genesis is the Space's still-current authority.
pub fn validate_space_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomSpaceCreatedContextError> {
    let DecodedRoomScopedControlAction::SpaceCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomSpaceCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let expected_room_id = derive_room_scoped_room_id(&action.genesis)?;
    if let Some(slots) = action.genesis.group_channels {
        let channel = |nonce| {
            derive_room_channel_id(&RoomChannelIdBody {
                version: action.version,
                room_id: expected_room_id,
                nonce,
            })
        };
        let text = channel(slots.text_nonce)?;
        let voice = channel(slots.voice_nonce)?;
        let key_line = derive_space_key_line_id(expected_room_id);
        if text == voice || text == key_line || voice == key_line {
            return Err(RoomSpaceCreatedContextError::BindingMismatch);
        }
    }
    if body.author_seq != 1
        || body.previous_operation_id.is_some()
        || !body.causal_parents.is_empty()
        || body.authority.authorizing_grant.kind != RoomScopedGrantKind::PUBLIC_GENESIS
        || body.author_account_id != action.genesis.creator_account_id
        || body.author_device_id != action.genesis.creator_device_id
        || body.author_device_generation != action.genesis.creator_device_generation
        || body.scope.room_id != expected_room_id
    {
        return Err(RoomSpaceCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this is the channel's still-current founding operation.
pub fn validate_channel_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomChannelCreatedContextError> {
    let DecodedRoomScopedControlAction::ChannelCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomChannelCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let expected_channel_id = derive_room_channel_id(&action.channel)?;
    if body.scope.channel_id != Some(expected_channel_id)
        || action.channel.room_id != body.scope.room_id
        || body.authority.channel_scope.is_some()
    {
        return Err(RoomChannelCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this is the category's only admitted creation (the reducer checks
/// that; see `ScopedRejectReason::CategoryAlreadyExists`). Unlike
/// `validate_channel_created_context`, there is no per-category authority
/// scope to bind a derived id against -- `CATEGORY_CREATED` lives in the
/// one shared `SPACE_GOVERNANCE` scope -- so the only structural fact this
/// checks is that the carried id body actually names the room this
/// operation is scoped to, exactly as `validate_channel_created_context`
/// rejects a channel body naming a foreign room.
pub fn validate_category_created_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomCategoryCreatedContextError> {
    let DecodedRoomScopedControlAction::CategoryCreated(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomCategoryCreatedContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    if action.category.room_id != body.scope.room_id {
        return Err(RoomCategoryCreatedContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only; does not verify the device signature, issuer permission or
/// that this announcement is the channel's still-current epoch. `previous`
/// must be supplied whenever the announcement itself names a previous epoch
/// (`MEMBERSHIP_CHANGED`/`ROTATED`); its identity must then equal the named
/// `previous_epoch_id` and the announcement's epoch number must be exactly
/// one above it. An initial announcement, naming none, is epoch 1. An epoch
/// so never jumps -- to `u32::MAX` least of all, past which no rotation
/// could follow (deep audit 2026-11-12, M4). Full authority/causal replay of
/// both the announcement and its named predecessor remain required
/// separately.
pub fn validate_channel_key_epoch_context(
    operation: &SignedRoomScopedOperation,
    previous: Option<&ChannelKeyEpochIdBody>,
) -> Result<(), ChannelKeyEpochContextError> {
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(ChannelKeyEpochContextError::WrongAction);
    };
    validate_channel_key_epoch_binding(operation, &action)?;
    match (action.epoch.previous_epoch_id, previous) {
        (None, _) if action.epoch.epoch == 1 => Ok(()),
        (None, _) => Err(ChannelKeyEpochContextError::EpochNotNext),
        (Some(_), None) => Err(ChannelKeyEpochContextError::MissingPreviousEpoch),
        (Some(id), Some(previous)) => {
            if id != derive_channel_key_epoch_id(previous)? {
                return Err(ChannelKeyEpochContextError::BindingMismatch);
            }
            if previous.epoch.checked_add(1) != Some(action.epoch.epoch) {
                return Err(ChannelKeyEpochContextError::EpochNotNext);
            }
            Ok(())
        }
    }
}

/// [`validate_channel_key_epoch_context`] when the named previous epoch is a
/// checkpoint stub: its body is pruned, but the stub keeps its epoch id and
/// number (ROOM-D01). The only facts a successor needs from the predecessor
/// are its id and number; the scope and issuer binding are checked against
/// the successor itself.
pub fn validate_channel_key_epoch_context_after_stub(
    operation: &SignedRoomScopedOperation,
    previous_epoch_id: ChannelKeyEpochId,
    previous_epoch: u32,
) -> Result<(), ChannelKeyEpochContextError> {
    let DecodedRoomScopedControlAction::ChannelKeyEpoch(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(ChannelKeyEpochContextError::WrongAction);
    };
    validate_channel_key_epoch_binding(operation, &action)?;
    if action.epoch.previous_epoch_id != Some(previous_epoch_id) {
        return Err(ChannelKeyEpochContextError::BindingMismatch);
    }
    if previous_epoch.checked_add(1) != Some(action.epoch.epoch) {
        return Err(ChannelKeyEpochContextError::EpochNotNext);
    }
    Ok(())
}

/// The scope, room and issuer binding a channel key epoch announcement needs
/// in either predecessor form.
fn validate_channel_key_epoch_binding(
    operation: &SignedRoomScopedOperation,
    action: &ChannelKeyEpochAnnouncementAction,
) -> Result<(), ChannelKeyEpochContextError> {
    let body = &operation.unsigned.id_body;
    // P-KEY-BUNDLE section 1: a channel's line in its own scope, the Space's
    // line in the Space scope.
    let in_line_scope = match body.scope.kind {
        RoomScopeKind::CHANNEL_AUTHORITY => body.scope.channel_id == Some(action.epoch.channel_id),
        RoomScopeKind::SPACE_GOVERNANCE => {
            action.epoch.channel_id == derive_space_key_line_id(body.scope.room_id)
        }
        _ => false,
    };
    if !in_line_scope
        || body.scope.room_id != action.epoch.room_id
        || body.author_account_id != action.epoch.issuer_account_id
        || body.author_device_id != action.epoch.issuer_device_id
        || body.author_device_generation != action.epoch.issuer_device_generation
    {
        return Err(ChannelKeyEpochContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 owner decision 28): a leave (`MEMBER_LEFT`) is
/// authored by its own subject, and a kick or a ban never is -- leaving is
/// the self-service form of ending one's own membership. Does not verify the
/// device signature, the author's permission, the named membership
/// incarnation or the cutoffs against any history.
pub fn validate_scoped_denial_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::Denial(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let self_authored = operation.unsigned.id_body.author_account_id == action.subject_account_id;
    if self_authored != (action.kind == RoomScopedDenialKind::MEMBER_LEFT) {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0062 R3): a device's past is fixed by another device of its own account,
/// never by the removed device itself. Does not verify that the device was removed, that the
/// author is active, or the tops against any history.
pub fn validate_device_past_fixed_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::DevicePastFixed(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let body = &operation.unsigned.id_body;
    let by_fixed_device = body.author_device_id == action.device_id
        && body.author_device_generation == action.device_generation;
    if body.author_account_id != action.subject_account_id || by_fixed_device {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0063): an ownership offer never names its own author as
/// the heir. Does not verify either signature, that the author owns the
/// Space at the offer, or that the named incarnation is the heir's.
pub fn validate_ownership_offer_context(
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomOwnershipContextError> {
    let DecodedRoomScopedControlAction::OwnershipOffered(action) =
        decode_room_scoped_control_action(operation)?
    else {
        return Err(RoomOwnershipContextError::WrongAction);
    };
    if operation.unsigned.id_body.author_account_id == action.new_owner_account_id {
        return Err(RoomOwnershipContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0063): `acceptance` takes exactly `offer`, an ownership
/// offer of the same room, and its author is the heir the offer names. Does
/// not verify either signature or that the offer stands.
pub fn validate_ownership_acceptance_context(
    offer: &SignedRoomScopedOperation,
    acceptance: &SignedRoomScopedOperation,
) -> Result<(), RoomOwnershipContextError> {
    let DecodedRoomScopedControlAction::OwnershipAccepted(accepted) =
        decode_room_scoped_control_action(acceptance)?
    else {
        return Err(RoomOwnershipContextError::WrongAction);
    };
    let DecodedRoomScopedControlAction::OwnershipOffered(offered) =
        decode_room_scoped_control_action(offer)?
    else {
        return Err(RoomOwnershipContextError::WrongAction);
    };
    let body = &acceptance.unsigned.id_body;
    if accepted.offer_operation_id != offer.unsigned.operation_id
        || body.scope.room_id != offer.unsigned.id_body.scope.room_id
        || body.author_account_id != offered.new_owner_account_id
    {
        return Err(RoomOwnershipContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0063): `close` closes exactly `offer`, an ownership
/// offer of the same room, and its author is the offering account or the
/// heir. Needs no standing, as a leave needs none.
pub fn validate_ownership_offer_closed_context(
    offer: &SignedRoomScopedOperation,
    close: &SignedRoomScopedOperation,
) -> Result<(), RoomOwnershipContextError> {
    let DecodedRoomScopedControlAction::OwnershipOfferClosed(closed) =
        decode_room_scoped_control_action(close)?
    else {
        return Err(RoomOwnershipContextError::WrongAction);
    };
    let DecodedRoomScopedControlAction::OwnershipOffered(offered) =
        decode_room_scoped_control_action(offer)?
    else {
        return Err(RoomOwnershipContextError::WrongAction);
    };
    let body = &close.unsigned.id_body;
    let author = body.author_account_id;
    if closed.offer_operation_id != offer.unsigned.operation_id
        || body.scope.room_id != offer.unsigned.id_body.scope.room_id
        || (author != offer.unsigned.id_body.author_account_id
            && author != offered.new_owner_account_id)
    {
        return Err(RoomOwnershipContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 owner decisions 28, 32 and 33): `record` is a
/// channel's cutoff record of exactly `revocation`, in the same room -- a
/// Space-scope denial, whose own subject the record must name; a Space-scope
/// role unassignment, role update, role deletion or Admin removal; an
/// ownership acceptance (ADR 0063), whose subject -- the old owner, the
/// offer's author -- only a reducer knows; or, in the record's own channel scope, a channel access
/// revocation (plan slice S34c) -- whose subjects (the grant's subject, the
/// role's holders, every member) only a reducer knows. Does not verify either
/// signature, the record author's permission, that an update reduces its
/// role's mask, that the subject lost anything, or the cutoffs against any
/// history.
pub fn validate_revocation_cutoff_context(
    revocation: &SignedRoomScopedOperation,
    record: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedDenialContextError> {
    let DecodedRoomScopedControlAction::RevocationCutoff(cutoff) =
        decode_room_scoped_control_action(record)?
    else {
        return Err(RoomScopedDenialContextError::WrongAction);
    };
    let revocation_body = &revocation.unsigned.id_body;
    let record_body = &record.unsigned.id_body;
    let in_space = revocation_body.scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
    // A channel's own access revocation is recorded in that channel only.
    let in_record_channel = revocation_body.scope == record_body.scope;
    let (subject_bound, scope_bound) = match decode_room_scoped_control_action(revocation)? {
        DecodedRoomScopedControlAction::Denial(denied) => (
            denied.subject_account_id == cutoff.subject_account_id,
            in_space,
        ),
        DecodedRoomScopedControlAction::RoleUnassigned(_)
        | DecodedRoomScopedControlAction::RoleUpdated(_)
        | DecodedRoomScopedControlAction::RoleDeleted(_)
        | DecodedRoomScopedControlAction::AdminRemoved(_)
        | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_)
        // ADR 0061: a category's reduction is a Space loss, recorded on
        // demand in each channel that follows the category.
        | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(_)
        // ADR 0063: an acceptance takes the old owner's title.
        | DecodedRoomScopedControlAction::OwnershipAccepted(_) => (true, in_space),
        DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(_) => {
            (true, in_record_channel)
        }
        DecodedRoomScopedControlAction::ChannelAccessRevoked(_) => (true, in_record_channel),
        _ => return Err(RoomScopedDenialContextError::WrongAction),
    };
    if !scope_bound
        || revocation_body.scope.room_id != record_body.scope.room_id
        || cutoff.revocation_id != revocation.unsigned.operation_id
        || !subject_bound
    {
        return Err(RoomScopedDenialContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S34c, owner decision 32): `revocation`
/// names `grant`, a `CHANNEL_ACCESS_GRANTED` of its own channel -- both live
/// in that one channel's `CHANNEL_AUTHORITY` scope. Does not verify either
/// signature, the revoker's permission or access, that the revocation
/// causally follows the grant, or that the grant is still in force.
pub fn validate_channel_access_revocation_context(
    grant: &SignedRoomScopedOperation,
    revocation: &SignedRoomScopedOperation,
) -> Result<(), RoomChannelAccessContextError> {
    if !matches!(
        decode_room_scoped_control_action(grant)?,
        DecodedRoomScopedControlAction::ChannelAccessGranted(_)
    ) {
        return Err(RoomChannelAccessContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::ChannelAccessRevoked(action) =
        decode_room_scoped_control_action(revocation)?
    else {
        return Err(RoomChannelAccessContextError::WrongAction);
    };
    if grant.unsigned.id_body.scope != revocation.unsigned.id_body.scope
        || grant.unsigned.operation_id != action.grant_operation_id
    {
        return Err(RoomChannelAccessContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30): `operation`
/// -- a `ROLE_UPDATED`, `ROLE_DELETED` or `ROLE_ASSIGNED`, or since plan slice
/// S34c a channel's `CHANNEL_ACCESS_GRANTED` to a role, or since
/// P-ROLE-PERMISSIONS-2 a channel permission override of a role -- names `definition`,
/// a `ROLE_DEFINED` of the same room, as its role. Does not verify either
/// signature, the author's permission, or that the role is still defined.
pub fn validate_role_reference_context(
    definition: &SignedRoomScopedOperation,
    operation: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(definition)?,
        DecodedRoomScopedControlAction::RoleDefined(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let role_id = match decode_room_scoped_control_action(operation)? {
        DecodedRoomScopedControlAction::RoleUpdated(action) => action.role_id,
        DecodedRoomScopedControlAction::RoleDeleted(action) => action.role_id,
        DecodedRoomScopedControlAction::RoleAssigned(action) => action.role_id,
        DecodedRoomScopedControlAction::ChannelAccessGranted(RoomChannelAccessGrantedAction {
            grantee: RoomChannelAccessGrantee::Role { role_id },
            ..
        })
        | DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(
            RoomChannelPermissionOverrideSetAction {
                target: RoomPermissionOverrideTarget::Role { role_id },
                ..
            },
        )
        | DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(
            RoomCategoryPermissionOverrideSetAction {
                target: RoomPermissionOverrideTarget::Role { role_id },
                ..
            },
        ) => role_id,
        _ => return Err(RoomScopedRoleContextError::WrongAction),
    };
    if definition.unsigned.id_body.scope.room_id != operation.unsigned.id_body.scope.room_id
        || definition.unsigned.operation_id != role_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30):
/// `unassignment` names `assignment`, a `ROLE_ASSIGNED` of the same room.
/// Does not verify either signature, the author's permission, or that the
/// assignment is still in force.
pub fn validate_role_unassignment_context(
    assignment: &SignedRoomScopedOperation,
    unassignment: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(assignment)?,
        DecodedRoomScopedControlAction::RoleAssigned(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::RoleUnassigned(action) =
        decode_room_scoped_control_action(unassignment)?
    else {
        return Err(RoomScopedRoleContextError::WrongAction);
    };
    if assignment.unsigned.id_body.scope.room_id != unassignment.unsigned.id_body.scope.room_id
        || assignment.unsigned.operation_id != action.assignment_operation_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S33a, owner decision 30): `removal`
/// names `appointment`, an `ADMIN_APPOINTED` of the same room. Does not
/// verify either signature, that the owner authored either, or that the
/// appointment is still in force.
pub fn validate_admin_removal_context(
    appointment: &SignedRoomScopedOperation,
    removal: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedRoleContextError> {
    if !matches!(
        decode_room_scoped_control_action(appointment)?,
        DecodedRoomScopedControlAction::AdminAppointed(_)
    ) {
        return Err(RoomScopedRoleContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::AdminRemoved(action) =
        decode_room_scoped_control_action(removal)?
    else {
        return Err(RoomScopedRoleContextError::WrongAction);
    };
    if appointment.unsigned.id_body.scope.room_id != removal.unsigned.id_body.scope.room_id
        || appointment.unsigned.operation_id != action.appointment_operation_id
    {
        return Err(RoomScopedRoleContextError::BindingMismatch);
    }
    Ok(())
}

/// Binding only (ADR 0055 plan slice S41a): `unpin` names `pin`, a
/// `MESSAGE_PINNED` of its own channel -- both live in that one channel's
/// `CHANNEL_AUTHORITY` scope. Does not verify either signature, the author's
/// permission or access, that the unpin causally follows the pin, or that
/// the pin is still live.
pub fn validate_message_unpin_context(
    pin: &SignedRoomScopedOperation,
    unpin: &SignedRoomScopedOperation,
) -> Result<(), RoomScopedPinContextError> {
    if !matches!(
        decode_room_scoped_control_action(pin)?,
        DecodedRoomScopedControlAction::MessagePinned(_)
    ) {
        return Err(RoomScopedPinContextError::WrongAction);
    }
    let DecodedRoomScopedControlAction::MessageUnpinned(action) =
        decode_room_scoped_control_action(unpin)?
    else {
        return Err(RoomScopedPinContextError::WrongAction);
    };
    if pin.unsigned.id_body.scope != unpin.unsigned.id_body.scope
        || pin.unsigned.operation_id != action.pin_operation_id
    {
        return Err(RoomScopedPinContextError::BindingMismatch);
    }
    Ok(())
}
