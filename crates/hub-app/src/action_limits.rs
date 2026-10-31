//! Local action admission only. Sync/ingress update occupancy but never consult soft caps.
use crate::{HubApp, RebuildAccountViewError, ScopedRoomError};
use hub_core::{
    ids::{AccountId, RoomId},
    wire::ContactState,
};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub const FRIEND_SOFT_CAP: usize = 3_000;
pub const SPACE_SOFT_CAP: usize = 200;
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
    pending_friends: BTreeMap<AccountId, usize>,
    retirement_after: Option<hub_core::ids::DocumentId>,
}
#[derive(Clone, Copy)]
enum Target {
    Room(RoomId),
    Friend(AccountId),
}
pub(crate) struct ActionReservation {
    book: Arc<ActionSlots>,
    account: AccountId,
    target: Option<Target>,
}
impl Drop for ActionReservation {
    fn drop(&mut self) {
        let Some(target) = self.target else {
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
        let counts = match target {
            Target::Room(room) => {
                if let Some(count) = account.pending_rooms.get_mut(&room) {
                    *count -= 1;
                    if *count == 0 {
                        account.pending_rooms.remove(&room);
                    }
                }
                return;
            }
            Target::Friend(_) => &mut account.pending_friends,
        };
        if let Target::Friend(peer) = target
            && let Some(count) = counts.get_mut(&peer)
        {
            *count -= 1;
            if *count == 0 {
                counts.remove(&peer);
            }
        }
    }
}
impl ActionSlots {
    pub(crate) fn retirement_cursor(
        &self,
        account: AccountId,
    ) -> Option<hub_core::ids::DocumentId> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .accounts
            .get(&account)
            .and_then(|slots| slots.retirement_after)
    }
    pub(crate) fn set_retirement_cursor(
        &self,
        account: AccountId,
        after: Option<hub_core::ids::DocumentId>,
    ) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .accounts
            .entry(account)
            .or_default()
            .retirement_after = after;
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
    pub(crate) fn legacy_eviction_cursor(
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
    pub(crate) fn set_legacy_eviction_cursor(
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
        let account_state = state.accounts.entry(account).or_default();
        if account_state.rooms.contains(&room) {
            return Ok(ActionReservation {
                book: Arc::clone(self),
                account,
                target: None,
            });
        }
        let reserved = account_state
            .pending_rooms
            .keys()
            .filter(|room| !account_state.rooms.contains(room))
            .count();
        if !account_state.pending_rooms.contains_key(&room)
            && account_state.rooms.len() + reserved >= SPACE_SOFT_CAP
        {
            return Err(ScopedRoomError::SpaceLimitReached {
                limit: SPACE_SOFT_CAP,
            });
        }
        let count = account_state.pending_rooms.entry(room).or_default();
        *count = count
            .checked_add(1)
            .ok_or(ScopedRoomError::ActionAdmissionUnavailable)?;
        Ok(ActionReservation {
            book: Arc::clone(self),
            account,
            target: Some(Target::Room(room)),
        })
    }
    pub(crate) fn check_space(
        &self,
        account: AccountId,
        room: RoomId,
    ) -> Result<(), ScopedRoomError> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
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
            >= SPACE_SOFT_CAP
        {
            return Err(ScopedRoomError::SpaceLimitReached {
                limit: SPACE_SOFT_CAP,
            });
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

pub(crate) fn friend_counted(
    view: &ValidatedAccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> bool {
    let contacts = view.checkpoint().snapshot.id_body.contacts.as_slice();
    let Ok(index) = contacts.binary_search_by_key(&peer, |contact| contact.peer_account) else {
        return false;
    };
    let contact = &contacts[index];
    contact.state == ContactState::ACCEPTED
        || contact.state == ContactState::PENDING
            && contact
                .requested
                .as_ref()
                .is_some_and(|request| request.event_account == local)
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
        // Three rebuilds at most, each read back by the next pass; a rebuild whose publication
        // lost to another evidence write runs again in this loop.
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
            if let Err(error) = self.rebuild_account_reduction(account)
                && !crate::account_view_publication::lost_view_publication(&error)
            {
                return Err(error);
            }
        }
        Err(RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged,
        ))
    }
    pub(crate) fn reserve_friend_action(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> Result<ActionReservation, crate::AcceptFriendRequestError> {
        for _ in 0..3 {
            let (view, receipt) = self.friend_view(account, crate::SettleWait::Wait)?;
            let mut state = self
                .action_slots
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !self
                .store()
                .account_views()
                .receipt_is_current(&receipt)
                .map_err(hub_store::AccountViewCheckpointStoreError::Store)?
            {
                continue;
            }
            let slots = state.accounts.entry(account).or_default();
            if friend_counted(&view, account, peer) {
                return Ok(ActionReservation {
                    book: Arc::clone(&self.action_slots),
                    account,
                    target: None,
                });
            }
            let pending = slots
                .pending_friends
                .keys()
                .filter(|peer| !friend_counted(&view, account, **peer))
                .count();
            if !slots.pending_friends.contains_key(&peer)
                && view.live_friend_slots() + pending >= FRIEND_SOFT_CAP
            {
                return Err(crate::AcceptFriendRequestError::FriendLimitReached {
                    limit: FRIEND_SOFT_CAP,
                });
            }
            let count = slots.pending_friends.entry(peer).or_default();
            *count = count
                .checked_add(1)
                .ok_or(crate::AcceptFriendRequestError::RequestCoordinationUnavailable)?;
            return Ok(ActionReservation {
                book: Arc::clone(&self.action_slots),
                account,
                target: Some(Target::Friend(peer)),
            });
        }
        Err(crate::AcceptFriendRequestError::RequestCoordinationUnavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    /// A genuine accepted pair plus simultaneous action reservations reaches
    /// the real production boundary without inventing contact rows or accounts.
    #[test]
    fn friend_action_cap_counts_committed_and_unique_inflight_targets_and_releases_cancellation() {
        assert_eq!(FRIEND_SOFT_CAP, 3_000);
        let fixture = AcceptedFixture::new();
        let account = fixture.local.account_id();
        let peer = fixture.peer.account_id();
        let (view, _) = fixture.app.action_projection(account).unwrap();
        assert_eq!(view.live_friend_slots(), 1);
        let mut held = Vec::new();
        for index in 0..FRIEND_SOFT_CAP - 2 {
            let mut bytes = [0x71; 32];
            bytes[..8].copy_from_slice(&(index as u64).to_le_bytes());
            let target = AccountId::from_bytes(bytes);
            assert_ne!(target, peer);
            held.push(fixture.app.reserve_friend_action(account, target).unwrap());
        }
        let final_target = AccountId::from_bytes([0x72; 32]);
        let other_target = AccountId::from_bytes([0x73; 32]);
        let last = fixture
            .app
            .reserve_friend_action(account, final_target)
            .unwrap();
        let duplicate = fixture
            .app
            .reserve_friend_action(account, final_target)
            .unwrap();
        // Existing accepted and same-target retries do not consume another slot.
        drop(fixture.app.reserve_friend_action(account, peer).unwrap());
        assert!(matches!(
            fixture.app.reserve_friend_action(account, other_target),
            Err(crate::AcceptFriendRequestError::FriendLimitReached {
                limit: FRIEND_SOFT_CAP
            })
        ));
        drop(last);
        assert!(matches!(
            fixture.app.reserve_friend_action(account, other_target),
            Err(crate::AcceptFriendRequestError::FriendLimitReached { .. })
        ));
        drop(duplicate);
        drop(
            fixture
                .app
                .reserve_friend_action(account, other_target)
                .unwrap(),
        );
        drop(held);
        let (after, _) = fixture.app.action_projection(account).unwrap();
        assert_eq!(
            after.live_friend_slots(),
            1,
            "cancelled/sign-only actions must not create contacts"
        );
        drop(
            fixture
                .app
                .reserve_friend_action(account, final_target)
                .unwrap(),
        );
    }
}
