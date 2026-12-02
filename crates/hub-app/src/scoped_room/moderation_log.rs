//! Bounded local audit reads. Cursors walk retained index keys, not time order;
//! each page is sorted by the signed author's timestamp only after scanning.
//! Message deletions appear only once they took effect and only for another
//! member's message; governance rows keep their effective, without-effect or
//! held standing.
use super::{ScopedRoomError, ScopedRoomUseCases, governance, index, member_profiles};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomScopedDenialKind,
        decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::{RoomScopedIndexTable as Table, gov_records_key};

pub const MAX_MODERATION_LOG_ROWS: usize = 100;
const SCAN_BUDGET: usize = 512;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedModerationLogCursor {
    pub governance_done: bool,
    pub governance_after: Option<RoomOperationId>,
    pub scope_after: Option<RoomScopeId>,
    pub active_scope: Option<RoomScopeId>,
    pub position_after: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub struct ScopedModerationLogRow {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub actor_account_id: AccountId,
    pub actor_display_name: Option<String>,
    pub action: &'static str,
    pub status: &'static str,
    pub reason: Option<&'static str>,
    pub target_account_id: Option<AccountId>,
    pub channel_id: Option<RoomChannelId>,
    pub target_operation_id: Option<RoomOperationId>,
    pub role_id: Option<RoomOperationId>,
    /// ADR 0066 section 7: whether the local account, the Space's owner,
    /// may void this loss.
    pub voidable: bool,
    /// ADR 0066 key custody: this device first stored the record after it
    /// already held a later loss of its author's standing -- the "arrived
    /// after removal" note, so the owner can revoke what it gave. Local only.
    pub arrived_after_removal: bool,
    /// Moderation pack: when a timeout row's timeout ends.
    pub until_ms: Option<u64>,
    /// Moderation pack: a join guard row's join rate, link joins per
    /// minutes; `None` without a rate.
    pub join_rate: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub struct ScopedModerationLogPage {
    pub rows: Vec<ScopedModerationLogRow>,
    pub partial: bool,
    pub next_cursor: Option<ScopedModerationLogCursor>,
}

fn permitted(state: &GovernanceState, local: AccountId) -> bool {
    state.is_member(local)
        && state.permission_of(local).is_some_and(|held| {
            [
                RoomPermissions::DELETE_OTHERS_MESSAGES,
                RoomPermissions::KICK,
                RoomPermissions::BAN,
                RoomPermissions::UNBAN,
                RoomPermissions::MODERATE_MESSAGES,
                RoomPermissions::MODERATE_MEMBERS,
                RoomPermissions::MANAGE_SPACE,
            ]
            .into_iter()
            .any(|bit| held.contains(bit))
        })
}

/// The scope id just below `scope`, so a page after it starts at `scope` itself; `None` for the
/// lowest id, where a page from the start does.
fn scope_before(scope: RoomScopeId) -> Option<RoomScopeId> {
    let mut bytes = *scope.as_bytes();
    for byte in bytes.iter_mut().rev() {
        if *byte > 0 {
            *byte -= 1;
            return Some(RoomScopeId::from_bytes(bytes));
        }
        *byte = u8::MAX;
    }
    None
}

fn rejected() -> ScopedRoomError {
    ScopedRoomError::Rejected(ScopedRejectReason::PermissionRevoked)
}

fn row(operation: &SignedRoomScopedOperation) -> ScopedModerationLogRow {
    let body = &operation.unsigned.id_body;
    ScopedModerationLogRow {
        operation_id: operation.unsigned.operation_id,
        created_at_ms: body.created_at_ms,
        actor_account_id: body.author_account_id,
        actor_display_name: None,
        action: "space_updated",
        status: "effective",
        reason: None,
        target_account_id: None,
        channel_id: body.scope.channel_id,
        target_operation_id: None,
        role_id: None,
        voidable: false,
        arrived_after_removal: false,
        until_ms: None,
        join_rate: None,
    }
}

impl ScopedRoomUseCases {
    pub fn moderation_log(
        &self,
        room_id: RoomId,
        cursor: Option<ScopedModerationLogCursor>,
    ) -> Result<ScopedModerationLogPage, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !permitted(&state, local) {
            return Err(rejected());
        }
        let marks = governance::marks(&self.app, room_id)?;
        let mut cursor = cursor.unwrap_or_default();
        if cursor.position_after.as_ref().is_some_and(|position| {
            position.len() != 108
                || cursor
                    .active_scope
                    .is_none_or(|scope| !position.starts_with(scope.as_bytes()))
        }) {
            return Err(rejected());
        }
        let mut rows = Vec::new();
        let mut budget = SCAN_BUDGET;
        let mut partial = false;
        if !cursor.governance_done {
            let start = gov_records_key(
                room_id,
                cursor
                    .governance_after
                    .unwrap_or(RoomOperationId::from_bytes([0; 32])),
            );
            let end = gov_records_key(room_id, RoomOperationId::from_bytes([255; 32]));
            let records = self.app.store().room_scoped_index_range(
                Table::GovRecords,
                &start,
                &end,
                budget + 1 + usize::from(cursor.governance_after.is_some()),
            )?;
            let mut exhausted = true;
            for (key, value) in records {
                if cursor.governance_after.is_some() && key == start {
                    continue;
                }
                if budget == 0 || rows.len() == MAX_MODERATION_LOG_ROWS {
                    exhausted = false;
                    break;
                }
                budget -= 1;
                let Some(id) = key
                    .get(32..64)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(RoomOperationId::from_bytes)
                else {
                    partial = true;
                    continue;
                };
                cursor.governance_after = Some(id);
                let Some(scope) = value
                    .get(..32)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(RoomScopeId::from_bytes)
                else {
                    partial = true;
                    continue;
                };
                let Some(operation) = self.app.store().room_scoped_durable_operation(scope, id)?
                else {
                    partial = true;
                    continue;
                };
                if operation.unsigned.id_body.scope.room_id != room_id {
                    partial = true;
                    continue;
                }
                if let Some(entry) =
                    self.moderation_governance_row(&state, &marks, local, &operation)?
                {
                    rows.push(entry);
                }
            }
            cursor.governance_done = exhausted;
        }
        let content_ready = index::index_ready(self.app.store(), room_id)
            && self
                .app
                .store()
                .room_scoped_index_get(Table::IndexMeta, &hub_store::index_meta_key(room_id))?
                .is_some();
        let mut content_done = false;
        let mut content_reader = index::ModerationLogReader::new(&self.app, room_id);
        if cursor.governance_done && !content_ready {
            partial = true;
            content_done = true;
        }
        while cursor.governance_done
            && content_ready
            && budget > 0
            && rows.len() < MAX_MODERATION_LOG_ROWS
        {
            // A page that ended inside a scope resumes in that scope itself (R2-03): a writer
            // lane admitted since, whose id sorts before it, is read by the next fresh read.
            let after = match cursor.active_scope {
                Some(active) => scope_before(active),
                None => cursor.scope_after,
            };
            let scopes = self
                .app
                .store()
                .room_scoped_known_scopes_page(room_id, after, 1)?;
            let Some(scope) = scopes.first() else {
                content_done = true;
                break;
            };
            let scope_id = derive_room_scope_id(scope)?;
            if cursor.active_scope.is_some_and(|active| active != scope_id) {
                return Err(rejected());
            }
            budget -= 1;
            let readable = scope.kind == RoomScopeKind::WRITER_LANE
                && scope
                    .channel_id
                    .is_some_and(|channel| state.channel_access(local, channel).is_some());
            if !readable {
                cursor.scope_after = Some(scope_id);
                cursor.active_scope = None;
                cursor.position_after = None;
                continue;
            }
            let mut start = vec![0; 108];
            start[..32].copy_from_slice(scope_id.as_bytes());
            let mut end = vec![255; 108];
            end[..32].copy_from_slice(scope_id.as_bytes());
            if let Some(after) = &cursor.position_after {
                start.clone_from(after);
            }
            cursor.active_scope = Some(scope_id);
            let records = self.app.store().room_scoped_index_range(
                Table::ChainPositions,
                &start,
                &end,
                budget + 1 + usize::from(cursor.position_after.is_some()),
            )?;
            let mut exhausted = true;
            for (key, _) in records {
                if cursor.position_after.is_some() && key == start {
                    continue;
                }
                if budget == 0 || rows.len() == MAX_MODERATION_LOG_ROWS {
                    exhausted = false;
                    break;
                }
                budget -= 1;
                let previous_position = cursor.position_after.replace(key.clone());
                let Some(id) = key
                    .get(76..108)
                    .and_then(|bytes| bytes.try_into().ok())
                    .map(RoomOperationId::from_bytes)
                else {
                    partial = true;
                    continue;
                };
                let Some(operation) = self
                    .app
                    .store()
                    .room_scoped_durable_operation(scope_id, id)?
                else {
                    partial = true;
                    continue;
                };
                if operation.unsigned.id_body.scope != *scope {
                    partial = true;
                    continue;
                }
                if operation.unsigned.id_body.operation_kind
                    != hub_core::room_operation::RoomOperationKind::MODERATION
                {
                    continue;
                }
                let tombstone = match content_reader.tombstone(&operation, &mut budget)? {
                    index::ModerationTombstoneRead::Read(Some(tombstone)) => tombstone,
                    index::ModerationTombstoneRead::Read(None) => {
                        partial = true;
                        continue;
                    }
                    index::ModerationTombstoneRead::RetryNextPage => {
                        cursor.position_after = previous_position;
                        budget = 0;
                        exhausted = false;
                        break;
                    }
                };
                let channel = scope.channel_id.expect("readable writer scope");
                if !state
                    .channel_history(local, channel)
                    .is_some_and(|history| history.shows(tombstone.original_created_at_ms))
                {
                    continue;
                }
                // Only a deletion that took effect is a moderation action (R2-02, R2-05): a
                // member deleting their own message is self-service, and a tombstone the rules
                // gave no effect (an unauthorized one, or one still awaiting evidence) deleted
                // nothing, so it never puts a row in the log.
                if tombstone.target_account == operation.unsigned.id_body.author_account_id
                    || tombstone.status != "effective"
                {
                    continue;
                }
                let mut entry = row(&operation);
                entry.action = "message_deleted";
                entry.status = tombstone.status;
                entry.reason = tombstone.reason;
                entry.target_operation_id = Some(tombstone.target);
                entry.target_account_id = Some(tombstone.target_account);
                rows.push(entry);
            }
            if exhausted {
                cursor.scope_after = Some(scope_id);
                cursor.active_scope = None;
                cursor.position_after = None;
            }
        }
        let next_cursor = (!cursor.governance_done || !content_done).then_some(cursor);
        partial |= next_cursor.is_some();
        let names = member_profiles::member_display_names(
            &self.app,
            room_id,
            &state,
            local,
            rows.iter().map(|entry| entry.actor_account_id),
        );
        for entry in &mut rows {
            entry.actor_display_name = names
                .get(&entry.actor_account_id)
                .map(|name| name.chars().take(128).collect());
        }
        rows.sort_by(|a, b| {
            (b.created_at_ms, b.operation_id).cmp(&(a.created_at_ms, a.operation_id))
        });
        // The room lock kept admission fixed for the complete readonly projection.
        if self.local_account_id()? != local
            || !permitted(&*governance::state(&self.app, room_id)?, local)
        {
            return Err(rejected());
        }
        Ok(ScopedModerationLogPage {
            rows,
            partial,
            next_cursor,
        })
    }

    fn moderation_governance_row(
        &self,
        state: &GovernanceState,
        marks: &std::collections::BTreeSet<RoomOperationId>,
        local: AccountId,
        operation: &SignedRoomScopedOperation,
    ) -> Result<Option<ScopedModerationLogRow>, ScopedRoomError> {
        let Ok(action) = decode_room_scoped_control_action(operation) else {
            return Ok(None);
        };
        let mut entry = row(operation);
        let action_kind = action.clone();
        entry.action = match action {
            Action::Denial(value) if value.kind == RoomScopedDenialKind::GRANT_REVOKED => {
                entry.target_account_id = Some(value.subject_account_id);
                "member_kicked"
            }
            Action::Denial(value) if value.kind == RoomScopedDenialKind::ACCOUNT_BANNED => {
                entry.target_account_id = Some(value.subject_account_id);
                "member_banned"
            }
            Action::ObservedUnban(value) => {
                entry.target_account_id = Some(value.subject_account_id);
                "member_unbanned"
            }
            Action::SpaceUpdated(_)
            | Action::SpaceAvatarSet(_)
            | Action::SpaceJoinPolicySet(_)
            | Action::SpaceHistoryPolicySet(_) => "space_updated",
            Action::SpaceArchived(_) => "space_archived",
            Action::ChannelCreated(_) => "channel_created",
            Action::ChannelUpdated(_) | Action::ChannelPlacementSet(_) => "channel_updated",
            Action::ChannelArchived(_) => "channel_archived",
            Action::ChannelAccessGranted(_) | Action::ChannelAccessRevoked(_) => {
                "channel_access_changed"
            }
            Action::CategoryCreated(_) => "category_created",
            Action::CategoryUpdated(_) => "category_updated",
            Action::CategoryArchived(_) => "category_archived",
            Action::RoleDefined(_) => {
                entry.role_id = Some(entry.operation_id);
                "role_created"
            }
            Action::RoleUpdated(value) => {
                entry.role_id = Some(value.role_id);
                "role_updated"
            }
            Action::RoleDeleted(value) => {
                entry.role_id = Some(value.role_id);
                "role_deleted"
            }
            Action::RoleAssigned(value) => {
                entry.role_id = Some(value.role_id);
                entry.target_account_id = Some(value.subject_account_id);
                "role_assigned"
            }
            Action::RoleUnassigned(value) => {
                entry.target_operation_id = Some(value.assignment_operation_id);
                if let Some(Action::RoleAssigned(assigned)) =
                    self.moderation_reference(operation, value.assignment_operation_id)?
                {
                    entry.role_id = Some(assigned.role_id);
                    entry.target_account_id = Some(assigned.subject_account_id);
                }
                "role_unassigned"
            }
            Action::AdminAppointed(value) => {
                entry.target_account_id = Some(value.subject_account_id);
                "admin_appointed"
            }
            Action::AdminRemoved(value) => {
                entry.target_operation_id = Some(value.appointment_operation_id);
                if let Some(Action::AdminAppointed(appointed)) =
                    self.moderation_reference(operation, value.appointment_operation_id)?
                {
                    entry.target_account_id = Some(appointed.subject_account_id);
                }
                "admin_removed"
            }
            Action::OwnershipOffered(value) => {
                entry.target_account_id = Some(value.new_owner_account_id);
                "ownership_offered"
            }
            // ADR 0063: the heir took the offer; the old owner is the
            // offer's author.
            Action::OwnershipAccepted(value) => {
                entry.target_operation_id = Some(value.offer_operation_id);
                "ownership_accepted"
            }
            Action::OwnershipOfferClosed(value) => {
                entry.target_operation_id = Some(value.offer_operation_id);
                "ownership_offer_closed"
            }
            Action::WordFilterSet(_) | Action::WordFilterEntriesSet(_) => "word_filter_changed",
            // P-MODERATION-SCALE: a purge names its subject; a prune and
            // slow mode their channel, as the record's scope does.
            Action::MemberPurged(value) => {
                entry.target_account_id = Some(value.subject_account_id);
                "member_purged"
            }
            Action::ContentPruned(_) => "content_pruned",
            // ADR 0066 section 7: a mask change can take bits from every
            // member, and the owner's void names the loss it undoes.
            Action::SpaceEveryonePermissionsSet(_)
            | Action::ChannelPermissionOverrideSet(_)
            | Action::CategoryPermissionOverrideSet(_) => "permissions_changed",
            Action::LossVoided(value) => {
                entry.target_operation_id = Some(value.loss_operation_id);
                "loss_voided"
            }
            Action::ChannelSlowModeSet(_) => "slow_mode_set",
            Action::NewMemberWaitSet(_) => "new_member_wait_set",
            // Moderation pack: a timeout names its subject and its end; a
            // lift is a version ending at 0.
            Action::MemberTimedOut(value) => {
                entry.target_account_id = Some(value.subject_account_id);
                if value.until_ms == 0 {
                    "member_timeout_lifted"
                } else {
                    entry.until_ms = Some(value.until_ms);
                    "member_timed_out"
                }
            }
            Action::SpaceJoinGuardSet(value) => {
                entry.join_rate =
                    (value.max_joins > 0).then_some((value.max_joins, value.per_minutes));
                if value.lockdown {
                    "space_locked_down"
                } else {
                    "join_guard_set"
                }
            }
            // Soundboard: a sound pack record names its sound, the add's own
            // operation id.
            Action::SpaceSoundAdded(_) => {
                entry.target_operation_id = Some(entry.operation_id);
                "sound_added"
            }
            Action::SpaceSoundUpdated(value) => {
                entry.target_operation_id = Some(value.sound_id);
                "sound_updated"
            }
            Action::SpaceSoundRemoved(value) => {
                entry.target_operation_id = Some(value.sound_id);
                "sound_removed"
            }
            // Space onboarding: a save, or turning it off.
            Action::OnboardingSet(value) => {
                if value.enabled {
                    "onboarding_set"
                } else {
                    "onboarding_disabled"
                }
            }
            _ => return Ok(None),
        };
        if let Some(channel) = entry.channel_id
            && (state.channel_access(local, channel).is_none()
                || !state
                    .channel_history(local, channel)
                    .is_some_and(|history| history.shows(entry.created_at_ms)))
        {
            return Ok(None);
        }
        entry.arrived_after_removal = marks.contains(&entry.operation_id);
        if !state.is_admitted(entry.operation_id) {
            entry.status = "held";
            entry.reason = Some("awaiting_evidence");
        } else if !state.is_effective(entry.operation_id) {
            entry.status = "without_effect";
            entry.reason = Some("rules_without_effect");
        } else {
            entry.voidable =
                state.owner_account_id() == Some(local) && hub_room::is_voidable(&action_kind);
        }
        Ok(Some(entry))
    }

    fn moderation_reference(
        &self,
        operation: &SignedRoomScopedOperation,
        id: RoomOperationId,
    ) -> Result<Option<Action>, ScopedRoomError> {
        let scope = derive_room_scope_id(&operation.unsigned.id_body.scope)?;
        Ok(self
            .app
            .store()
            .room_scoped_durable_operation(scope, id)?
            .and_then(|reference| decode_room_scoped_control_action(&reference).ok()))
    }
}
