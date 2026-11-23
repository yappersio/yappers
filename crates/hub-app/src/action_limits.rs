//! Local action admission only. Sync/ingress update occupancy but never consult soft caps.
//! Friends have no soft cap (owner 2026-11-22: a large circle never hits a wall).
use crate::{HubApp, RebuildAccountViewError, ScopedRoomError};
use hub_core::ids::{AccountId, RoomId};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub(crate) struct ActionCancellation(pub(crate) tokio_util::sync::CancellationToken);
impl Drop for ActionCancellation {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
#[derive(Default)]
pub(crate) struct ActionSlots {
    state: Mutex<State>,
    pub(crate) seed: Mutex<()>,
}
#[derive(Default)]
struct State {
    accounts: BTreeMap<AccountId, AccountSlots>,
    serial: u64,
    evictions: BTreeMap<AccountId, EvictionState>,
    /// Test-only: a small limit for the admission tests, so they do not build the real 1,024
    /// Spaces. Never compiled into a shipped build.
    #[cfg(test)]
    space_limit_override: Option<usize>,
}
impl State {
    fn space_limit(&self) -> usize {
        #[cfg(test)]
        if let Some(limit) = self.space_limit_override {
            return limit;
        }
        hub_core::limits::SPACE_DIRECTORY_ROOMS
    }
}
struct EvictionState {
    tokens: u32,
    refilled_at_ms: u64,
    active: bool,
    after: Option<u64>,
    legacy_after: Option<hub_core::ids::DocumentId>,
}
pub(crate) struct EvictionReservation {
    book: Arc<ActionSlots>,
    account: AccountId,
    spent: bool,
}
impl EvictionReservation {
    pub(crate) fn spend(&mut self) {
        self.spent = true;
    }
}
impl Drop for EvictionReservation {
    fn drop(&mut self) {
        let mut state = self
            .book
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(eviction) = state.evictions.get_mut(&self.account) {
            eviction.active = false;
            if !self.spent {
                eviction.tokens = (eviction.tokens + 1).min(32);
            }
        }
    }
}
#[derive(Default)]
struct AccountSlots {
    initialized: bool,
    directory_generation: u64,
    directory: BTreeMap<RoomId, BTreeSet<hub_core::ids::RoomOperationId>>,
    rooms: BTreeSet<RoomId>,
    facts: BTreeMap<RoomId, (u64, bool)>,
    pending_rooms: BTreeMap<RoomId, usize>,
}
pub(crate) struct ActionReservation {
    book: Arc<ActionSlots>,
    account: AccountId,
    room: Option<RoomId>,
}
impl Drop for ActionReservation {
    fn drop(&mut self) {
        let Some(room) = self.room else {
            return;
        };
        let mut state = self
            .book
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(account) = state.accounts.get_mut(&self.account) else {
            return;
        };
        if let Some(count) = account.pending_rooms.get_mut(&room) {
            *count -= 1;
            if *count == 0 {
                account.pending_rooms.remove(&room);
            }
        }
    }
}
impl ActionSlots {
    /// Test-only: the admission tests exercise the same refusal at a small limit instead of
    /// building 1,024 Spaces.
    #[cfg(test)]
    pub(crate) fn set_space_limit_for_test(&self, limit: Option<usize>) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .space_limit_override = limit;
    }

    pub(crate) fn reserve_eviction(
        self: &Arc<Self>,
        account: AccountId,
        now_ms: u64,
    ) -> Option<(EvictionReservation, Option<u64>)> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let eviction = state.evictions.entry(account).or_insert(EvictionState {
            tokens: 32,
            refilled_at_ms: now_ms,
            active: false,
            after: None,
            legacy_after: None,
        });
        let minutes = now_ms.saturating_sub(eviction.refilled_at_ms) / 60_000;
        if minutes != 0 {
            eviction.tokens = eviction
                .tokens
                .saturating_add(minutes.min(32) as u32)
                .min(32);
            eviction.refilled_at_ms = eviction.refilled_at_ms.saturating_add(minutes * 60_000);
        }
        if eviction.active || eviction.tokens == 0 {
            return None;
        }
        eviction.active = true;
        eviction.tokens -= 1;
        Some((
            EvictionReservation {
                book: Arc::clone(self),
                account,
                spent: false,
            },
            eviction.after,
        ))
    }
    pub(crate) fn eviction_cursor(&self, account: AccountId, after: Option<u64>) {
        if let Some(eviction) = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .evictions
            .get_mut(&account)
        {
            eviction.after = after;
        }
    }
    pub(crate) fn synced_eviction_cursor(
        &self,
        account: AccountId,
    ) -> Option<hub_core::ids::DocumentId> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .evictions
            .get(&account)
            .and_then(|state| state.legacy_after)
    }
    pub(crate) fn set_synced_eviction_cursor(
        &self,
        account: AccountId,
        after: Option<hub_core::ids::DocumentId>,
    ) {
        if let Some(state) = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .evictions
            .get_mut(&account)
        {
            state.legacy_after = after;
        }
    }
    pub(crate) fn space_initialized(&self, account: AccountId) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .accounts
            .get(&account)
            .is_some_and(|state| state.initialized)
    }
    pub(crate) fn serial(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .serial
    }
    pub(crate) fn seed_spaces(
        &self,
        account: AccountId,
        started: u64,
        mut rooms: BTreeSet<RoomId>,
        directory: BTreeMap<RoomId, BTreeSet<hub_core::ids::RoomOperationId>>,
        generation: u64,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let account = state.accounts.entry(account).or_default();
        if account.initialized {
            return;
        }
        for (&room, &(serial, live)) in &account.facts {
            if serial > started {
                if live {
                    rooms.insert(room);
                } else {
                    rooms.remove(&room);
                }
            }
        }
        account.rooms = rooms;
        account.directory = directory;
        account.directory_generation = generation;
        account.initialized = true;
    }
    pub(crate) fn directory_generation(&self, account: AccountId) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .accounts
            .get(&account)
            .map_or(0, |state| state.directory_generation)
    }
    pub(crate) fn directory_state(
        &self,
        account: AccountId,
    ) -> (
        u64,
        BTreeMap<RoomId, BTreeSet<hub_core::ids::RoomOperationId>>,
    ) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .accounts
            .get(&account)
            .map_or((0, BTreeMap::new()), |account| {
                (account.directory_generation, account.directory.clone())
            })
    }
    pub(crate) fn refresh_directory(
        &self,
        account: AccountId,
        started: u64,
        generation: u64,
        directory: BTreeMap<RoomId, BTreeSet<hub_core::ids::RoomOperationId>>,
        changes: Vec<(RoomId, bool)>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let account = state.accounts.entry(account).or_default();
        if generation < account.directory_generation {
            return;
        }
        for (room, live) in changes {
            if account
                .facts
                .get(&room)
                .is_some_and(|(serial, _)| *serial > started)
            {
                continue;
            }
            if live {
                account.rooms.insert(room);
            } else {
                account.rooms.remove(&room);
            }
        }
        account.directory_generation = generation;
        account.directory = directory;
    }
    /// Held only around synchronous durable commit. No governance lock is
    /// acquired while held; the already-judged post-commit membership is supplied.
    pub(crate) fn space_commit(&self, account: AccountId) -> SpaceCommit<'_> {
        SpaceCommit {
            state: self.state.lock().unwrap_or_else(PoisonError::into_inner),
            account,
        }
    }
    pub(crate) fn reserve_space(
        self: &Arc<Self>,
        account: AccountId,
        room: RoomId,
    ) -> Result<ActionReservation, ScopedRoomError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = state.space_limit();
        let account_state = state.accounts.entry(account).or_default();
        if account_state.rooms.contains(&room) {
            return Ok(ActionReservation {
                book: Arc::clone(self),
                account,
                room: None,
            });
        }
        let reserved = account_state
            .pending_rooms
            .keys()
            .filter(|room| !account_state.rooms.contains(room))
            .count();
        if !account_state.pending_rooms.contains_key(&room)
            && account_state.rooms.len() + reserved >= limit
        {
            return Err(ScopedRoomError::SpaceLimitReached { limit });
        }
        let count = account_state.pending_rooms.entry(room).or_default();
        *count = count
            .checked_add(1)
            .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
        Ok(ActionReservation {
            book: Arc::clone(self),
            account,
            room: Some(room),
        })
    }
    pub(crate) fn check_space(
        &self,
        account: AccountId,
        room: RoomId,
    ) -> Result<(), ScopedRoomError> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = state.space_limit();
        let account = state
            .accounts
            .get(&account)
            .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
        if account.rooms.contains(&room) || account.pending_rooms.contains_key(&room) {
            return Ok(());
        }
        if account.rooms.len()
            + account
                .pending_rooms
                .keys()
                .filter(|room| !account.rooms.contains(room))
                .count()
            >= limit
        {
            return Err(ScopedRoomError::SpaceLimitReached { limit });
        }
        Ok(())
    }
}
pub(crate) struct SpaceCommit<'a> {
    state: MutexGuard<'a, State>,
    account: AccountId,
}
impl SpaceCommit<'_> {
    pub(crate) fn committed(&mut self, room: RoomId, live: bool) {
        self.state.serial = self.state.serial.saturating_add(1);
        let serial = self.state.serial;
        let account = self.state.accounts.entry(self.account).or_default();
        account.facts.insert(room, (serial, live));
        if live {
            account.rooms.insert(room);
        } else {
            account.rooms.remove(&room);
        }
    }
}

impl HubApp {
    pub(crate) fn action_projection(
        &self,
        account: AccountId,
    ) -> Result<
        (
            Arc<ValidatedAccountViewCheckpoint>,
            hub_store::PublishedAccountViewReceipt,
        ),
        RebuildAccountViewError,
    > {
        // Three refreshes at most, each read back by the next pass; a publication that lost to
        // another evidence write runs again in this loop.
        for attempt in 0..4 {
            if let Some((view, receipt)) = self.network_route_changes.published(account)
                && self
                    .store()
                    .account_views()
                    .receipt_is_current(&receipt)
                    .map_err(hub_store::AccountViewCheckpointStoreError::Store)?
            {
                return Ok((view, receipt));
            }
            if attempt == 3 {
                break;
            }
            let view = match self.current_view(account) {
                Ok(view) => view,
                Err(error) if crate::account_view_publication::lost_view_publication(&error) => {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let checkpoint = view.materialize_checkpoint().map_err(|error| {
                RebuildAccountViewError::Store(hub_store::AccountViewCheckpointStoreError::Store(
                    error,
                ))
            })?;
            let (validated, receipt) = self
                .store()
                .account_views()
                .validated_view_for_checkpoint(checkpoint)?;
            self.remember_network_route_projection(Arc::clone(&validated), receipt.clone());
            return Ok((validated, receipt));
        }
        Err(RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::State;

    #[test]
    fn production_space_limit_is_the_directory_bound() {
        assert_eq!(
            State::default().space_limit(),
            hub_core::limits::SPACE_DIRECTORY_ROOMS
        );
    }
}
