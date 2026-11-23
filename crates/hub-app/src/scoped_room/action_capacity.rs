//! Committed local membership plus directory-only discovery, never uncommitted signing.
use super::{ScopedRoomError, governance};
use crate::{HubApp, action_limits::ActionReservation};
use hub_core::ids::{AccountId, RoomId, RoomOperationId};
use hub_room::GovernanceState;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

fn effective(
    state: &GovernanceState,
    account: AccountId,
    directory: Option<&BTreeSet<RoomOperationId>>,
) -> bool {
    if state.is_archived() || state.is_banned(account) {
        return false;
    }
    if state.is_member(account) {
        return true;
    }
    // A directory-only sibling can name a membership this device has not
    // fetched yet. A known founding operation ended locally is not exempt.
    directory.is_some_and(|heads| {
        heads
            .iter()
            .any(|membership| !state.founds_incarnation(*membership, account))
    })
}
fn directory(
    view: &hub_viewbase::ValidatedAccountViewCheckpoint,
) -> BTreeMap<RoomId, BTreeSet<RoomOperationId>> {
    let mut rooms = BTreeMap::<RoomId, BTreeSet<RoomOperationId>>::new();
    for entry in view
        .checkpoint()
        .snapshot
        .id_body
        .space_directory
        .as_slice()
    {
        rooms
            .entry(entry.room_id)
            .or_default()
            .insert(entry.membership_operation_id);
    }
    rooms
}

pub(super) fn committed_membership(state: &GovernanceState, account: AccountId) -> Option<bool> {
    (state.is_member(account)
        || state.ever_member(account)
        || state.is_banned(account)
        || state.is_archived())
    .then(|| state.is_member(account) && !state.is_banned(account) && !state.is_archived())
}

fn room_live(
    app: &HubApp,
    room: RoomId,
    account: AccountId,
    directory: Option<&BTreeSet<RoomOperationId>>,
) -> Result<bool, ScopedRoomError> {
    match governance::committed_state(app, room) {
        Ok(state) => Ok(effective(&state, account, directory)),
        Err(ScopedRoomError::SpaceNotFound { .. }) => Ok(directory.is_some()),
        Err(error) => Err(error),
    }
}
impl HubApp {
    pub(crate) fn refresh_space_action_occupancy(&self) -> Result<AccountId, ScopedRoomError> {
        let account = self.scoped_room_runtime.local_account_id(self.store())?;
        let (view, receipt) = self
            .action_projection(account)
            .map_err(|_| ScopedRoomError::ActionAdmissionUnavailable)?;
        if !self.action_slots.space_initialized(account) {
            let _seed = self
                .action_slots
                .seed
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !self.action_slots.space_initialized(account) {
                let started = self.action_slots.serial();
                let directory = directory(&view);
                let mut known = self.store().room_scoped_known_rooms()?;
                known.extend(directory.keys().copied());
                known.sort();
                known.dedup();
                let mut live = BTreeSet::new();
                for room in known {
                    if room_live(self, room, account, directory.get(&room))? {
                        live.insert(room);
                    }
                }
                self.action_slots.seed_spaces(
                    account,
                    started,
                    live,
                    directory,
                    receipt.generation(),
                );
            }
        }
        let generation = self.action_slots.directory_generation(account);
        if generation != receipt.generation() {
            let (_, old) = self.action_slots.directory_state(account);
            let started = self.action_slots.serial();
            let next = directory(&view);
            let mut changed = old
                .keys()
                .chain(next.keys())
                .copied()
                .collect::<BTreeSet<_>>();
            changed.retain(|room| old.get(room) != next.get(room));
            let mut changes = Vec::new();
            for room in changed {
                changes.push((room, room_live(self, room, account, next.get(&room))?));
            }
            self.action_slots.refresh_directory(
                account,
                started,
                receipt.generation(),
                next,
                changes,
            );
        }
        Ok(account)
    }
    pub(crate) fn reserve_space_action(
        &self,
        room: RoomId,
    ) -> Result<ActionReservation, ScopedRoomError> {
        let account = self.refresh_space_action_occupancy()?;
        self.action_slots.reserve_space(account, room)
    }
    pub(crate) fn check_space_action(&self, room: RoomId) -> Result<(), ScopedRoomError> {
        let account = self.refresh_space_action_occupancy()?;
        self.action_slots.check_space(account, room)
    }

    /// Test-only seam for `scoped_room::idle_space_cost_tests`; removed with `SPACE_SOFT_CAP`.
    #[cfg(test)]
    pub(crate) fn set_space_soft_cap_for_test(&self, cap: Option<usize>) {
        self.action_slots.set_space_soft_cap_for_test(cap);
    }
}
