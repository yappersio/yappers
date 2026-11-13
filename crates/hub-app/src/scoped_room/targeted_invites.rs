//! Bounded local read of the targeted invites the local account signed, from
//! any of its devices, for the Invite dialog's "Invites you sent". Cursors
//! walk retained governance record keys, not time order; nothing is signed,
//! fetched, rebuilt or written. Lifecycle is the current effective state, and
//! says nothing about whether the invite's message was ever delivered.
use std::sync::PoisonError;

use super::{ScopedRoomError, ScopedRoomUseCases, channel_settings, governance};
use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId, RoomScopeId},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_room::{GovernanceState, ScopedRejectReason, ScopedSpaceInvite};
use hub_store::{RoomScopedIndexTable as Table, gov_records_key};

const MAX_TARGETED_INVITE_ROWS: usize = 100;
const SCAN_BUDGET: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedTargetedInviteRow {
    pub invite_operation_id: RoomOperationId,
    pub target_account_id: AccountId,
    /// The signed creation time, as the issuing device's clock recorded it.
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    /// `available`, `used`, `revoked`, `expired`, `unusable` (effective but
    /// no longer open, as after a later denial of its target) or `held` (a
    /// retained creation without effect here).
    pub lifecycle: &'static str,
    /// The acceptance that used exactly this invite.
    pub accepted_operation_id: Option<RoomOperationId>,
}

#[derive(Clone, Debug)]
pub struct ScopedTargetedInvitePage {
    pub rows: Vec<ScopedTargetedInviteRow>,
    pub partial: bool,
    /// Continues after the last record this page examined, whatever it was.
    pub next_cursor: Option<RoomOperationId>,
}

fn require_inviter(state: &GovernanceState, local: AccountId) -> Result<(), ScopedRoomError> {
    channel_settings::require_live_space(state)?;
    let may_invite = state.is_member(local)
        && state
            .permission_of(local)
            .is_some_and(|held| held.contains(RoomPermissions::INVITE));
    if !may_invite {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PermissionRevoked,
        ));
    }
    Ok(())
}

fn lifecycle(invite: Option<&ScopedSpaceInvite>, open: bool, now_ms: u64) -> &'static str {
    match invite {
        None => "held",
        Some(invite) if invite.accepted_by.is_some() => "used",
        Some(invite) if invite.cancelled => "revoked",
        Some(invite) if now_ms >= invite.expires_at_ms => "expired",
        Some(_) if open => "available",
        Some(_) => "unusable",
    }
}

fn row(
    state: &GovernanceState,
    local: AccountId,
    operation: &SignedRoomScopedOperation,
    now_ms: u64,
) -> Option<ScopedTargetedInviteRow> {
    let body = &operation.unsigned.id_body;
    if body.author_account_id != local {
        return None;
    }
    let Ok(Action::TargetInviteCreated(action)) = decode_room_scoped_control_action(operation)
    else {
        return None;
    };
    let id = operation.unsigned.operation_id;
    let invite = state.invite(id);
    let open = invite.is_some()
        && state
            .open_invites_to(action.target_account_id, now_ms)
            .any(|(open_id, _)| open_id == id);
    Some(ScopedTargetedInviteRow {
        invite_operation_id: id,
        target_account_id: action.target_account_id,
        issued_at_ms: body.created_at_ms,
        expires_at_ms: action.expires_at_ms,
        lifecycle: lifecycle(invite, open, now_ms),
        accepted_operation_id: invite.and_then(|invite| invite.accepted_by),
    })
}

impl ScopedRoomUseCases {
    /// One page of the targeted invites the local account signed in
    /// `room_id`, for a current member holding `INVITE` of a live Space.
    /// Examines at most 512 retained governance records and returns at most
    /// 100 rows; an empty page with a cursor is not the end of the history.
    pub fn targeted_invites(
        &self,
        room_id: RoomId,
        after: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedTargetedInvitePage, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        require_inviter(&state, local)?;
        let start = gov_records_key(
            room_id,
            after.unwrap_or(RoomOperationId::from_bytes([0; 32])),
        );
        let end = gov_records_key(room_id, RoomOperationId::from_bytes([u8::MAX; 32]));
        let records = self.app.store().room_scoped_index_range(
            Table::GovRecords,
            &start,
            &end,
            SCAN_BUDGET + 1 + usize::from(after.is_some()),
        )?;
        let mut rows = Vec::new();
        let mut partial = false;
        let mut examined = 0;
        let mut last = after;
        let mut exhausted = true;
        for (key, value) in records {
            if after.is_some() && key == start {
                continue;
            }
            if examined == SCAN_BUDGET || rows.len() == MAX_TARGETED_INVITE_ROWS {
                exhausted = false;
                break;
            }
            examined += 1;
            let Some(id) = key
                .get(32..64)
                .and_then(|bytes| bytes.try_into().ok())
                .map(RoomOperationId::from_bytes)
            else {
                partial = true;
                continue;
            };
            last = Some(id);
            let Some(scope) = value
                .get(..32)
                .and_then(|bytes| bytes.try_into().ok())
                .map(RoomScopeId::from_bytes)
            else {
                partial = true;
                continue;
            };
            let Some(operation) = self.app.store().room_scoped_durable_operation(scope, id)? else {
                partial = true;
                continue;
            };
            if operation.unsigned.id_body.scope.room_id != room_id {
                partial = true;
                continue;
            }
            rows.extend(row(&state, local, &operation, now_ms));
        }
        let next_cursor = if exhausted { None } else { last };
        partial |= !exhausted;
        // The room lock kept admission fixed for the whole readonly read.
        if self.local_account_id()? != local {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PermissionRevoked,
            ));
        }
        Ok(ScopedTargetedInvitePage {
            rows,
            partial,
            next_cursor,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invite(accepted: bool, cancelled: bool) -> ScopedSpaceInvite {
        ScopedSpaceInvite {
            issuer_account_id: AccountId::from_bytes([1; 32]),
            issuer_device_id: hub_core::ids::DeviceId::from_bytes([4; 32]),
            target_account_id: AccountId::from_bytes([2; 32]),
            issued_at_ms: 1_000,
            expires_at_ms: 2_000,
            accepted_by: accepted.then_some(RoomOperationId::from_bytes([3; 32])),
            cancelled,
        }
    }

    #[test]
    fn targeted_invite_lifecycle_never_calls_an_unknown_or_used_invite_open() {
        let open = invite(false, false);
        let used = invite(true, false);
        let cancelled = invite(false, true);
        assert_eq!(lifecycle(None, false, 1_500), "held");
        assert_eq!(lifecycle(Some(&used), false, 1_500), "used");
        assert_eq!(lifecycle(Some(&used), false, 2_500), "used");
        assert_eq!(lifecycle(Some(&cancelled), false, 1_500), "revoked");
        assert_eq!(lifecycle(Some(&cancelled), false, 2_500), "revoked");
        assert_eq!(lifecycle(Some(&open), true, 2_000), "expired");
        assert_eq!(lifecycle(Some(&open), true, 1_999), "available");
        assert_eq!(lifecycle(Some(&open), false, 1_500), "unusable");
    }
}
