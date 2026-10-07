//! B1 bounded scheduling metadata. No packet decisions or wire state lives here.
use super::{Instant, RetryState, RoomId, SessionKey};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};

pub(super) const ROOM_BOOK_CAP: usize = 4_096;
pub(super) const DIRTY_ROOM_CAP: usize = 512;
pub(super) const AUDIT_ROOMS_PER_PASS: usize = 8;
const RETRY_KEYS_CAP: usize = 65_536;

#[derive(Default)]
pub(super) struct RoomWork {
    initialized: bool,
    known: BTreeSet<RoomId>,
    dirty: BTreeSet<RoomId>,
    audit_cursor: Option<RoomId>,
    rotation_cursor: Option<RoomId>,
    overflow_audit: bool,
}
impl RoomWork {
    pub(super) fn replace_known(&mut self, rooms: impl IntoIterator<Item = RoomId>) {
        let known: BTreeSet<_> = rooms.into_iter().take(ROOM_BOOK_CAP).collect();
        let added: Vec<_> = known.difference(&self.known).copied().collect();
        self.known = known;
        self.initialized = true;
        for room in added {
            self.mark(room);
        }
        self.dirty.retain(|room| self.known.contains(room));
    }
    pub(super) fn known_len(&self) -> usize {
        self.known.len()
    }
    pub(super) fn initialized(&self) -> bool {
        self.initialized
    }
    pub(super) fn dirty_len(&self) -> usize {
        self.dirty.len()
    }
    pub(super) fn dirty_rooms(&self) -> &BTreeSet<RoomId> {
        &self.dirty
    }
    pub(super) fn mark(&mut self, room: RoomId) {
        if self.known.contains(&room) || self.known.len() < ROOM_BOOK_CAP {
            self.known.insert(room);
        }
        if self.dirty.contains(&room) {
            return;
        }
        if self.dirty.len() < DIRTY_ROOM_CAP {
            self.dirty.insert(room);
        } else {
            self.overflow_audit = true;
        }
    }
    pub(super) fn audit_after_lag(&mut self) {
        self.overflow_audit = true;
    }
    pub(super) fn take_pass(&mut self, audit: bool) -> (BTreeSet<RoomId>, usize) {
        let mut rooms = std::mem::take(&mut self.dirty);
        let overflow = std::mem::take(&mut self.overflow_audit);
        let auditing = audit || overflow;
        let mut audited = 0;
        if auditing {
            let selected: Vec<_> = match self.audit_cursor {
                Some(cursor) => self
                    .known
                    .range((Excluded(cursor), Unbounded))
                    .chain(self.known.range(..=cursor))
                    .take(AUDIT_ROOMS_PER_PASS)
                    .copied()
                    .collect(),
                None => self
                    .known
                    .iter()
                    .take(AUDIT_ROOMS_PER_PASS)
                    .copied()
                    .collect(),
            };
            for room in selected {
                self.audit_cursor = Some(room);
                rooms.insert(room);
                audited += 1;
            }
        }
        (rooms, audited)
    }
    pub(super) fn next_rotation(&mut self) -> Option<RoomId> {
        let next = self
            .rotation_cursor
            .and_then(|cursor| {
                self.known
                    .range((Excluded(cursor), Unbounded))
                    .next()
                    .copied()
            })
            .or_else(|| self.known.first().copied());
        self.rotation_cursor = next;
        next
    }
}

/// Update-key deadline priority queue: remove the old deadline on replacement,
/// so obsolete retry timers never accumulate. The order is a timer heap's order.
#[derive(Default)]
pub(super) struct RetryBook {
    states: BTreeMap<SessionKey, RetryState>,
    route_rooms: BTreeMap<RoomId, usize>,
    route_keys: BTreeSet<SessionKey>,
    route_cursor: Option<RoomId>,
    deadlines: BTreeSet<(Instant, SessionKey)>,
    overflow_floor: Option<RetryState>,
}
pub(super) trait RetryStore {
    fn get(&self, key: &SessionKey) -> Option<&RetryState>;
    fn remove(&mut self, key: &SessionKey) -> Option<RetryState>;
    fn insert(&mut self, key: SessionKey, state: RetryState);
}
impl RetryStore for BTreeMap<SessionKey, RetryState> {
    fn get(&self, key: &SessionKey) -> Option<&RetryState> {
        BTreeMap::get(self, key)
    }
    fn remove(&mut self, key: &SessionKey) -> Option<RetryState> {
        BTreeMap::remove(self, key)
    }
    fn insert(&mut self, key: SessionKey, state: RetryState) {
        BTreeMap::insert(self, key, state);
    }
}
impl RetryStore for RetryBook {
    fn get(&self, key: &SessionKey) -> Option<&RetryState> {
        self.states.get(key).or(self.overflow_floor.as_ref())
    }
    fn remove(&mut self, key: &SessionKey) -> Option<RetryState> {
        let old = self.states.remove(key)?;
        self.deadlines.remove(&(old.next_attempt_at, *key));
        self.note_connected(*key);
        Some(old)
    }
    fn insert(&mut self, key: SessionKey, state: RetryState) {
        if !self.states.contains_key(&key) && self.states.len() >= RETRY_KEYS_CAP {
            // Keep bounded metadata without bypassing an untracked pair's wait.
            // Saturation conservatively cools unknown pairs until its deadline.
            if self
                .overflow_floor
                .as_ref()
                .is_none_or(|old| old.next_attempt_at < state.next_attempt_at)
            {
                self.overflow_floor = Some(state);
            }
            return;
        }
        if let Some(old) = self.states.insert(key, state) {
            self.deadlines.remove(&(old.next_attempt_at, key));
        }
        if (self.route_rooms.contains_key(&key.0) || self.route_rooms.len() < ROOM_BOOK_CAP)
            && self.route_keys.insert(key)
        {
            *self.route_rooms.entry(key.0).or_default() += 1;
        }
        self.deadlines
            .insert((self.states[&key].next_attempt_at, key));
    }
}
impl RetryBook {
    pub(super) fn note_connected(&mut self, key: SessionKey) {
        if let Some(state) = self.states.get(&key) {
            self.deadlines.remove(&(state.next_attempt_at, key));
        }
        if !self.route_keys.remove(&key) {
            return;
        }
        if let Some(count) = self.route_rooms.get_mut(&key.0) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.route_rooms.remove(&key.0);
            }
        }
    }

    pub(super) fn route_changed_rooms(&mut self) -> Vec<RoomId> {
        let rooms: Vec<_> = match self.route_cursor {
            Some(cursor) => self
                .route_rooms
                .range((Excluded(cursor), Unbounded))
                .chain(self.route_rooms.range(..=cursor))
                .take(DIRTY_ROOM_CAP)
                .map(|(room, _)| *room)
                .collect(),
            None => self
                .route_rooms
                .keys()
                .take(DIRTY_ROOM_CAP)
                .copied()
                .collect(),
        };
        if let Some(last) = rooms.last() {
            self.route_cursor = Some(*last);
        }
        rooms
    }

    pub(super) fn next_due(&self) -> Option<Instant> {
        self.deadlines
            .first()
            .map(|(at, _)| *at)
            .into_iter()
            .chain(
                self.overflow_floor
                    .as_ref()
                    .map(|state| state.next_attempt_at),
            )
            .min()
    }
    pub(super) fn take_due(&mut self, now: Instant) -> (BTreeSet<RoomId>, bool) {
        let mut rooms = BTreeSet::new();
        for _ in 0..256 {
            if !self.deadlines.first().is_some_and(|(at, _)| *at <= now) {
                break;
            }
            let (_, key) = self.deadlines.pop_first().unwrap();
            rooms.insert(key.0);
        }
        let overflow = self
            .overflow_floor
            .as_ref()
            .is_some_and(|state| state.next_attempt_at <= now);
        if overflow {
            self.overflow_floor = None;
        }
        (rooms, overflow)
    }
}

#[cfg(test)]
mod tests {
    use super::super::SessionPeer;
    use super::*;
    use hub_core::ids::AccountId;
    use std::time::Duration;
    fn room(index: u16) -> RoomId {
        let mut bytes = [1; 32];
        bytes[..2].copy_from_slice(&index.to_be_bytes());
        RoomId::from_bytes(bytes)
    }
    #[test]
    fn an_idle_event_pass_touches_no_room_and_audit_is_flat_at_ten_and_two_hundred() {
        for count in [10, 200] {
            let mut book = RoomWork::default();
            book.replace_known((0..count).map(room));
            assert_eq!(book.take_pass(false).0.len(), count as usize);
            assert!(book.take_pass(false).0.is_empty());
            let (selected, audited) = book.take_pass(true);
            assert_eq!(selected.len(), 8);
            assert_eq!(audited, 8);
        }
    }
    #[test]
    fn dirty_overflow_stays_bounded_and_audits_wrap() {
        let mut book = RoomWork::default();
        for index in 0..600 {
            book.mark(room(index));
        }
        assert_eq!(book.dirty.len(), DIRTY_ROOM_CAP);
        let (rooms, audit) = book.take_pass(false);
        assert!(rooms.len() <= DIRTY_ROOM_CAP + 8);
        assert_eq!(audit, 8);
        let mut seen = BTreeSet::new();
        for _ in 0..75 {
            seen.extend(book.take_pass(true).0);
        }
        assert_eq!(seen.len(), 600);
    }
    #[test]
    fn replacing_a_retry_deadline_never_keeps_stale_entries() {
        let mut book = RetryBook::default();
        let now = Instant::now();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        for millis in 1..200 {
            book.insert(
                key,
                RetryState {
                    attempts: millis as u32,
                    next_attempt_at: now + Duration::from_millis(millis),
                },
            );
        }
        assert_eq!(book.states.len(), 1);
        assert_eq!(book.deadlines.len(), 1);
        assert!(book.take_due(now + Duration::from_millis(198)).0.is_empty());
        assert_eq!(
            book.take_due(now + Duration::from_millis(199)).0,
            BTreeSet::from([room(1)])
        );
    }
    #[test]
    fn due_retry_work_is_bounded_and_remaining_deadlines_keep_the_wakeup() {
        let mut book = RetryBook::default();
        let now = Instant::now();
        for index in 0..300_u16 {
            book.insert(
                (
                    room(index),
                    SessionPeer::Member(AccountId::from_bytes([2; 32])),
                ),
                RetryState {
                    attempts: 1,
                    next_attempt_at: now,
                },
            );
        }
        assert_eq!(book.take_due(now).0.len(), 256);
        assert_eq!(book.next_due(), Some(now));
        assert_eq!(book.take_due(now).0.len(), 44);
        assert_eq!(book.next_due(), None);
    }
    #[test]
    fn audit_clears_overflow_and_repeated_dirty_marks_do_not_overflow() {
        let mut book = RoomWork::default();
        for index in 0..512 {
            book.mark(room(index));
        }
        book.mark(room(1));
        assert!(!book.overflow_audit);
        book.mark(room(513));
        assert!(book.overflow_audit);
        book.take_pass(true);
        assert!(!book.overflow_audit);
        assert!(book.take_pass(false).0.is_empty());
    }
    #[test]
    fn route_hints_only_wake_failed_rooms_and_success_removes_the_hint() {
        let mut book = RetryBook::default();
        let now = Instant::now();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        for attempts in 1..3 {
            book.insert(
                key,
                RetryState {
                    attempts,
                    next_attempt_at: now + Duration::from_secs(5),
                },
            );
        }
        assert_eq!(book.route_changed_rooms(), vec![room(1)]);
        book.note_connected(key);
        assert!(book.route_changed_rooms().is_empty());
        assert_eq!(book.next_due(), None, "a live session has no retry timer");
        assert!(
            book.get(&key).is_some(),
            "a connection retains short-session backoff history"
        );
        book.insert(
            key,
            RetryState {
                attempts: 3,
                next_attempt_at: now + Duration::from_secs(5),
            },
        );
        assert_eq!(book.route_changed_rooms(), vec![room(1)]);
        book.remove(&key);
        assert!(book.route_changed_rooms().is_empty());
    }
}
