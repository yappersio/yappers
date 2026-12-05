//! B1 bounded scheduling metadata. No packet decisions or wire state lives here.
use super::{
    AccountId, DeviceId, Instant, RetryState, RoomId, SessionKey, SessionPeer, SessionSlot,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::{Excluded, Unbounded};

pub(super) const ROOM_BOOK_CAP: usize = 4_096;
pub(super) const DIRTY_ROOM_CAP: usize = 512;
pub(super) const AUDIT_ROOMS_PER_PASS: usize = 8;
const RETRY_KEYS_CAP: usize = 65_536;
/// C3-05: the least time between two rearms of one room's parked pairs that
/// local posts start ([`RetryBook::rearm_after_post`]), so a burst of posts
/// during a partition that still holds restarts their backoff only once.
const POST_REARM_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
/// The least wait before a route change rearms a parked pair a second time; each later
/// rearm that brought no session doubles it up to [`ROUTE_REARM_CAP`], with jitter. A route
/// invalidation also comes for changes that heal nothing (a mailbox pass, a local refresh):
/// rearming every parked pair on each of them redialed an unreachable peer about every 30 s
/// for days (tester log 2026-12-05). The first rearm after a pair parks is never held.
const ROUTE_REARM_FIRST: std::time::Duration = std::time::Duration::from_secs(30);
const ROUTE_REARM_CAP: std::time::Duration = std::time::Duration::from_secs(30 * 60);

#[derive(Default)]
pub(super) struct RoomWork {
    initialized: bool,
    known: BTreeSet<RoomId>,
    dirty: BTreeSet<RoomId>,
    audit_cursor: Option<RoomId>,
    rotation_cursor: Option<RoomId>,
    overflow_audit: bool,
    audit_remaining: usize,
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
    #[cfg(any(test, feature = "scale-lab"))]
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
    /// Marks every known Space for the next pass: a budget profile change must reach the
    /// sessions of Spaces no other event named.
    pub(super) fn mark_all(&mut self) {
        for room in self.known.clone() {
            self.mark(room);
        }
    }
    pub(super) fn take_pass(&mut self, audit: bool) -> (BTreeSet<RoomId>, usize) {
        let mut rooms = std::mem::take(&mut self.dirty);
        let overflow = std::mem::take(&mut self.overflow_audit);
        if audit || overflow {
            self.audit_remaining = self.known.len();
        }
        let auditing = self.audit_remaining > 0;
        let mut audited = 0;
        if auditing {
            let selected: Vec<_> = match self.audit_cursor {
                Some(cursor) => self
                    .known
                    .range((Excluded(cursor), Unbounded))
                    .chain(self.known.range(..=cursor))
                    .take(AUDIT_ROOMS_PER_PASS.min(self.audit_remaining))
                    .copied()
                    .collect(),
                None => self
                    .known
                    .iter()
                    .take(AUDIT_ROOMS_PER_PASS.min(self.audit_remaining))
                    .copied()
                    .collect(),
            };
            for room in selected {
                self.audit_cursor = Some(room);
                rooms.insert(room);
                audited += 1;
            }
        }
        self.audit_remaining = self.audit_remaining.saturating_sub(audited);
        (rooms, audited)
    }
    pub(super) fn has_pending(&self) -> bool {
        !self.dirty.is_empty() || self.overflow_audit || self.audit_remaining > 0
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
    /// When a local post last rearmed each room's parked pairs, kept only for
    /// [`POST_REARM_INTERVAL`].
    post_rearms: BTreeMap<RoomId, Instant>,
    /// Each tracked pair's route-change rearms since it last connected, and the earliest
    /// time the next may come ([`ROUTE_REARM_FIRST`]); only pairs in `states`.
    route_rearms: BTreeMap<SessionKey, (u32, Instant)>,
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
        if state.attempts < super::MAX_REDIAL_FAILURES {
            self.deadlines.insert((state.next_attempt_at, key));
        }
    }
}
impl RetryBook {
    pub(super) fn note_connected(&mut self, key: SessionKey) {
        self.route_rearms.remove(&key);
        if let Some(state) = self.states.get_mut(&key) {
            self.deadlines.remove(&(state.next_attempt_at, key));
            if state.attempts >= super::MAX_REDIAL_FAILURES {
                state.attempts = 0;
            }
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

    pub(super) fn rearm(&mut self, matches: impl FnMut(&SessionKey) -> bool) -> BTreeSet<RoomId> {
        self.rearm_keys(matches)
            .into_iter()
            .map(|key| key.0)
            .collect()
    }

    /// The parked pairs `matches` takes, rearmed.
    fn rearm_keys(&mut self, mut matches: impl FnMut(&SessionKey) -> bool) -> Vec<SessionKey> {
        let mut rearmed = Vec::new();
        for (key, state) in &mut self.states {
            if state.attempts >= super::MAX_REDIAL_FAILURES && matches(key) {
                super::log_sibling_window_reset(*key, state.attempts);
                state.attempts = 0;
                state.next_attempt_at = Instant::now();
                self.deadlines.insert((state.next_attempt_at, *key));
                rearmed.push(*key);
            }
        }
        rearmed
    }
    /// C3-05: rearms `room`'s pairs that used up their redials once a local
    /// user posts there, since nothing else need tell this device a healed
    /// path is back at the same address. At most once per
    /// [`POST_REARM_INTERVAL`] per room; the rearmed pairs then back off as
    /// usual. Whether any pair was rearmed.
    pub(super) fn rearm_after_post(&mut self, room: RoomId, now: Instant) -> bool {
        self.post_rearms
            .retain(|_, at| now.saturating_duration_since(*at) < POST_REARM_INTERVAL);
        if self.post_rearms.contains_key(&room) {
            return false;
        }
        // Only `room`'s own keys: the lowest key of a room is its lowest member's.
        let lowest = (room, SessionPeer::Member(AccountId::from_bytes([0; 32])));
        let mut rearmed = false;
        for (key, state) in self
            .states
            .range_mut(lowest..)
            .take_while(|(key, _)| key.0 == room)
        {
            if state.attempts >= super::MAX_REDIAL_FAILURES {
                super::log_sibling_window_reset(*key, state.attempts);
                state.attempts = 0;
                state.next_attempt_at = now;
                self.deadlines.insert((now, *key));
                rearmed = true;
            }
        }
        if rearmed {
            self.post_rearms.insert(room, now);
        }
        rearmed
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
        let selected: BTreeSet<_> = rooms.iter().copied().collect();
        let now = Instant::now();
        let states = &self.states;
        self.route_rearms.retain(|key, _| states.contains_key(key));
        let held: BTreeSet<SessionKey> = self
            .route_rearms
            .iter()
            .filter(|(key, (_, not_before))| selected.contains(&key.0) && *not_before > now)
            .map(|(key, _)| *key)
            .collect();
        let rearmed = self.rearm_keys(|key| selected.contains(&key.0) && !held.contains(key));
        for key in rearmed {
            let rearms = self
                .route_rearms
                .get(&key)
                .map_or(1, |(count, _)| count.saturating_add(1));
            let wait = crate::backoff::jittered(ROUTE_REARM_FIRST, ROUTE_REARM_CAP, rearms);
            self.route_rearms.insert(key, (rearms, now + wait));
        }
        self.overflow_floor = None;
        rooms
    }

    /// Tracked route-change rearm entries (test only).
    #[cfg(test)]
    pub(super) fn route_rearm_len(&self) -> usize {
        self.route_rearms.len()
    }

    pub(super) fn next_due(&self) -> Option<Instant> {
        self.deadlines
            .first()
            .map(|(at, _)| *at)
            .into_iter()
            .chain(
                self.overflow_floor
                    .as_ref()
                    .filter(|state| state.attempts < super::MAX_REDIAL_FAILURES)
                    .map(|state| state.next_attempt_at),
            )
            .min()
    }
    pub(super) fn take_due(&mut self, now: Instant) -> (BTreeSet<RoomId>, bool) {
        let mut rooms = BTreeSet::new();
        for _ in 0..256 {
            if self.deadlines.first().is_none_or(|(at, _)| *at > now) {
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

// Explicit fetch/permit service demand has its own bounded update-key lease queue.
// SW-18: a demand names a member's whole account, or one device of it when
// the fetch knows which device holds the content (SW-4b).
const SERVING_KEYS_CAP: usize = 256;
type DemandKey = (SessionKey, Option<DeviceId>);
const SERVICE_IDLE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
const PERMIT_PIN_LIFETIME: std::time::Duration =
    super::super::sync::SCOPED_SYNC_ATTACHMENT_PERMIT_REQUEST_TIMEOUT
        .saturating_add(SERVICE_IDLE_GRACE);
#[derive(Clone, Default)]
pub(super) struct ServingSessions {
    state: std::sync::Arc<std::sync::Mutex<ServingState>>,
    wake: std::sync::Arc<tokio::sync::Notify>,
}
#[derive(Default)]
struct ServingState {
    pairs: BTreeMap<DemandKey, ServiceDemand>,
    deadlines: BTreeSet<(Instant, DemandKey)>,
}
struct ServiceDemand {
    grace_until: Instant,
    pin_until: Instant,
    pins: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl ServiceDemand {
    fn due(&self) -> Instant {
        if self.pins.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            self.pin_until.max(self.grace_until)
        } else {
            self.grace_until
        }
    }
}
pub(super) struct ServingPin {
    book: ServingSessions,
    key: DemandKey,
    pins: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl ServingSessions {
    /// Holds every session with `key`'s peer for an idle grace.
    pub(super) fn hold(&self, key: SessionKey, now: Instant) -> bool {
        self.hold_demand((key, None), now)
    }
    /// SW-18: holds the session with `slot`'s one device alone.
    pub(super) fn hold_device(&self, slot: SessionSlot, now: Instant) -> bool {
        self.hold_demand(((slot.0, slot.1), Some(slot.2)), now)
    }
    fn hold_demand(&self, key: DemandKey, now: Instant) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.pairs.contains_key(&key) && state.pairs.len() >= SERVING_KEYS_CAP {
            return false;
        }
        if let Some(old) = state.pairs.get(&key).map(ServiceDemand::due) {
            state.deadlines.remove(&(old, key));
        }
        let demand = state.pairs.entry(key).or_insert_with(|| ServiceDemand {
            grace_until: now,
            pin_until: now,
            pins: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        demand.grace_until = now + SERVICE_IDLE_GRACE;
        let due = demand.due();
        state.deadlines.insert((due, key));
        drop(state);
        self.wake.notify_one();
        true
    }
    pub(super) fn pin(&self, key: SessionKey, now: Instant) -> Option<ServingPin> {
        self.pin_demand((key, None), now, PERMIT_PIN_LIFETIME)
    }
    /// SW-18: [`Self::pin`] for the session with `slot`'s one device alone.
    pub(super) fn pin_device(&self, slot: SessionSlot, now: Instant) -> Option<ServingPin> {
        self.pin_demand(((slot.0, slot.1), Some(slot.2)), now, PERMIT_PIN_LIFETIME)
    }
    pub(super) fn pin_for(
        &self,
        key: SessionKey,
        now: Instant,
        lifetime: std::time::Duration,
    ) -> Option<ServingPin> {
        self.pin_demand((key, None), now, lifetime)
    }
    fn pin_demand(
        &self,
        key: DemandKey,
        now: Instant,
        lifetime: std::time::Duration,
    ) -> Option<ServingPin> {
        if !self.hold_demand(key, now) {
            return None;
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = state.pairs.get(&key)?.due();
        state.deadlines.remove(&(old, key));
        let demand = state.pairs.get_mut(&key)?;
        demand.pin_until = demand.pin_until.max(now + lifetime);
        demand
            .pins
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let pins = std::sync::Arc::clone(&demand.pins);
        let due = demand.due();
        state.deadlines.insert((due, key));
        drop(state);
        self.wake.notify_one();
        Some(ServingPin {
            book: self.clone(),
            key,
            pins,
        })
    }
    /// Whether any session with `key`'s peer is in demand: the whole
    /// account's, or one of its devices'.
    pub(super) fn needed(&self, key: SessionKey, now: Instant) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pairs
            .range((key, None)..)
            .take_while(|((held, _), _)| *held == key)
            .any(|(_, demand)| demand.due() > now)
    }
    /// SW-18: whether the session with `slot`'s device is in demand: its
    /// account's, or that device's own.
    pub(super) fn needed_device(&self, slot: SessionSlot, now: Instant) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (slot.0, slot.1);
        [(key, None), (key, Some(slot.2))].iter().any(|demand| {
            state
                .pairs
                .get(demand)
                .is_some_and(|demand| demand.due() > now)
        })
    }
    pub(super) fn next_due(&self) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .deadlines
            .first()
            .map(|(until, _)| *until)
    }
    pub(super) async fn changed(&self) {
        self.wake.notified().await
    }
    pub(super) fn take_due(&self, now: Instant) -> BTreeSet<RoomId> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rooms = BTreeSet::new();
        for _ in 0..SERVING_KEYS_CAP {
            let Some((until, key)) = state.deadlines.first().copied() else {
                break;
            };
            if until > now {
                break;
            }
            state.deadlines.pop_first();
            state.pairs.remove(&key);
            rooms.insert(key.0.0);
        }
        rooms
    }
}
impl Drop for ServingPin {
    fn drop(&mut self) {
        let mut state = self
            .book
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let matched = state
            .pairs
            .get(&self.key)
            .is_some_and(|demand| std::sync::Arc::ptr_eq(&demand.pins, &self.pins));
        if !matched {
            self.pins.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        let old = state.pairs[&self.key].due();
        state.deadlines.remove(&(old, self.key));
        self.pins.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        let demand = state.pairs.get_mut(&self.key).unwrap();
        demand.grace_until = Instant::now() + SERVICE_IDLE_GRACE;
        let due = demand.due();
        state.deadlines.insert((due, self.key));
        drop(state);
        self.book.wake.notify_one();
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
            let (mut selected, audited) = book.take_pass(true);
            assert_eq!(selected.len(), 8);
            assert_eq!(audited, 8);
            for _ in 0..100 {
                if !book.has_pending() {
                    break;
                }
                let (next, audited) = book.take_pass(false);
                assert!(audited <= AUDIT_ROOMS_PER_PASS);
                selected.extend(next);
            }
            assert_eq!(selected.len(), count as usize);
            assert!(!book.has_pending());
            assert!(book.take_pass(false).0.is_empty());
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
                    // Reschedule one failure; retry exhaustion is a separate case.
                    attempts: 1,
                    next_attempt_at: now + Duration::from_millis(millis),
                    long_busy: Default::default(),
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
                    long_busy: Default::default(),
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
        let mut covered = BTreeSet::new();
        for _ in 0..100 {
            if !book.has_pending() {
                break;
            }
            covered.extend(book.take_pass(false).0);
        }
        assert!(!book.has_pending());
        assert!(
            covered.contains(&room(513)),
            "overflow cannot rely on a periodic tick"
        );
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
                    long_busy: Default::default(),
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
                long_busy: Default::default(),
            },
        );
        assert_eq!(book.route_changed_rooms(), vec![room(1)]);
        book.remove(&key);
        assert!(book.route_changed_rooms().is_empty());
    }
    #[tokio::test(start_paused = true)]
    async fn service_pin_outlives_idle_grace_and_drop_releases_with_bounded_cleanup() {
        let book = ServingSessions::default();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        assert!(book.hold(key, Instant::now()));
        let pin = book.pin(key, Instant::now()).unwrap();
        tokio::time::advance(std::time::Duration::from_secs(6)).await;
        assert!(book.needed(key, Instant::now()));
        assert!(book.take_due(Instant::now()).is_empty());
        drop(pin);
        assert!(book.needed(key, Instant::now()));
        tokio::time::advance(std::time::Duration::from_secs(5)).await;
        assert_eq!(book.take_due(Instant::now()), BTreeSet::from([room(1)]));
        assert!(!book.needed(key, Instant::now()));
    }
    /// SW-18: a demand for one device of a member holds that device's
    /// session alone; a demand for the account holds every device's.
    #[tokio::test(start_paused = true)]
    async fn a_device_demand_holds_that_devices_session_alone() {
        let book = ServingSessions::default();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        let device = |marker: u8| DeviceId::from_bytes([marker; 32]);
        let pin = book
            .pin_device((key.0, key.1, device(1)), Instant::now())
            .unwrap();
        assert!(book.needed_device((key.0, key.1, device(1)), Instant::now()));
        assert!(!book.needed_device((key.0, key.1, device(2)), Instant::now()));
        assert!(
            book.needed(key, Instant::now()),
            "the account has a session in demand"
        );
        drop(pin);
        assert!(book.hold(key, Instant::now()));
        assert!(book.needed_device((key.0, key.1, device(2)), Instant::now()));
        tokio::time::advance(std::time::Duration::from_secs(6)).await;
        assert_eq!(book.take_due(Instant::now()), BTreeSet::from([room(1)]));
        assert!(!book.needed(key, Instant::now()));
        assert!(!book.needed_device((key.0, key.1, device(1)), Instant::now()));
    }
    #[tokio::test(start_paused = true)]
    async fn expired_service_guard_cannot_release_a_new_pair_epoch_and_book_is_bounded() {
        let book = ServingSessions::default();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        let old = book.pin(key, Instant::now()).unwrap();
        tokio::time::advance(std::time::Duration::from_secs(36)).await;
        book.take_due(Instant::now());
        let new = book.pin(key, Instant::now()).unwrap();
        drop(old);
        assert!(book.needed(key, Instant::now()));
        drop(new);
        for index in 2..257 {
            assert!(book.hold((room(index), key.1), Instant::now()));
        }
        assert!(!book.hold((room(257), key.1), Instant::now()));
        let state = book.state.lock().unwrap();
        assert_eq!(state.pairs.len(), SERVING_KEYS_CAP);
        assert_eq!(state.deadlines.len(), SERVING_KEYS_CAP);
    }
    /// Review G3-04, 0.0.1 test #63: every long BUSY in a row doubles the pair's wait from 5 s
    /// up to `LONG_BUSY_CAP`, so a device that refuses every dial -- one that does not hold the
    /// Space yet -- is not redialed every few seconds for good. A short BUSY neither counts nor
    /// breaks the run; any other end, or a healthy session, does.
    #[test]
    fn long_busy_runs_back_off_exponentially_up_to_the_cap() {
        use super::super::{LONG_BUSY, LONG_BUSY_CAP, SHORT_BUSY, SessionEnd, retry_after_end};
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        let (long, short) = (SessionEnd::Busy(LONG_BUSY), SessionEnd::Busy(SHORT_BUSY));
        let start = Instant::now();
        let end = |book: &mut RetryBook, end: SessionEnd, healthy: bool, at: u64| {
            let now = start + Duration::from_secs(at);
            let floor = match end {
                SessionEnd::Busy(delay) => Some(delay),
                _ => None,
            };
            retry_after_end(book, key, end, healthy, floor, now);
            book.get(&key).unwrap().next_attempt_at - now
        };
        let mut book = RetryBook::default();
        let mut at = 0;
        for n in 0..10_u32 {
            let wait = end(&mut book, long, false, at);
            let floor = (Duration::from_secs(5) * 2_u32.pow(n)).min(LONG_BUSY_CAP);
            assert!(wait >= floor && wait <= floor + floor / 10, "{n} {wait:?}");
            assert_eq!(
                book.get(&key).unwrap().attempts,
                0,
                "the general backoff never grows"
            );
            at += wait.as_secs() + 1;
        }
        // A short BUSY keeps its own floor and the run.
        assert!(end(&mut book, short, false, at) <= Duration::from_secs(1));
        assert!(end(&mut book, long, false, at + 1) >= LONG_BUSY_CAP);
        // Any other end breaks the run, and so does a healthy session.
        end(&mut book, SessionEnd::Transport, false, at + 2);
        let (wait, first) = (end(&mut book, long, false, at + 3), Duration::from_secs(5));
        assert!(wait >= first && wait <= first + first / 10, "{wait:?}");
        end(&mut book, long, true, at + 4);
        assert_eq!(book.get(&key).unwrap().long_busy, Default::default());
    }

    /// SF-1: a peer whose catch-up keeps answering BUSY 500 -- a lasting local fault there --
    /// is redialed at the hint only for the first few in a row; then the pair backs off as
    /// after any failure, until it parks, instead of redialing twice a second for good.
    #[test]
    fn a_run_of_short_busy_ends_backs_off_after_the_first_few() {
        use super::super::{
            MAX_REDIAL_FAILURES, SHORT_BUSY, SHORT_BUSY_AT_HINT, SessionEnd, retry_after_end,
        };
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        let now = Instant::now();
        let mut book = RetryBook::default();
        let short = SessionEnd::Busy(SHORT_BUSY);
        for _ in 0..SHORT_BUSY_AT_HINT {
            retry_after_end(&mut book, key, short, false, Some(SHORT_BUSY), now);
            assert_eq!(book.get(&key).unwrap().attempts, 0);
        }
        for n in 1..=MAX_REDIAL_FAILURES {
            retry_after_end(&mut book, key, short, false, Some(SHORT_BUSY), now);
            assert_eq!(book.get(&key).unwrap().attempts, n, "the backoff grows");
        }
        assert!(
            !book
                .get(&key)
                .unwrap()
                .ready(now + Duration::from_secs(86400)),
            "the pair parks"
        );
        // A healthy session starts the run afresh.
        retry_after_end(&mut book, key, short, true, Some(SHORT_BUSY), now);
        assert_eq!(book.get(&key).unwrap().attempts, 0);
    }

    /// A catch-up's BUSY, short or long, has the pair redial no sooner than its hint -- a short
    /// one at it, with a little jitter -- and never grows its general backoff; any other end
    /// still does.
    #[test]
    fn a_catch_up_busy_redials_at_its_hint_without_growing_the_backoff() {
        use super::super::{LONG_BUSY, SHORT_BUSY, SessionEnd, retry_after_end};
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        let now = Instant::now();
        let mut book = RetryBook::default();
        for _ in 0..20 {
            for hint in [SHORT_BUSY, LONG_BUSY] {
                retry_after_end(
                    &mut book,
                    key,
                    SessionEnd::Busy(hint),
                    false,
                    Some(hint),
                    now,
                );
                let retry = *book.get(&key).unwrap();
                assert_eq!(retry.attempts, 0, "the backoff never grows");
                let wait = retry.next_attempt_at - now;
                assert!(wait >= hint, "{wait:?}");
                if hint == SHORT_BUSY {
                    assert!(wait <= hint + hint / 10, "{wait:?}");
                }
            }
        }
        // Other ends keep the general backoff: a protocol close, a transport failure.
        for (n, end) in [SessionEnd::Protocol, SessionEnd::Transport]
            .into_iter()
            .enumerate()
        {
            retry_after_end(&mut book, key, end, false, None, now);
            assert_eq!(book.get(&key).unwrap().attempts, n as u32 + 1);
        }
        // A BUSY of another length is no catch-up's: it backs off as before.
        let other = SessionEnd::Busy(Duration::from_secs(1));
        retry_after_end(
            &mut book,
            key,
            other,
            false,
            Some(Duration::from_secs(1)),
            now,
        );
        assert_eq!(book.get(&key).unwrap().attempts, 3);
    }
    /// Tester log 2026-12-05: route invalidations every few seconds rearmed an unreachable
    /// sibling and four members each time they parked, so each was dialed about every 30 s
    /// for two days. A storm of route changes now rearms a parked pair once, then only after
    /// a growing wait; a connection starts it over, and the bookkeeping stays one entry per
    /// tracked pair however many failures and route changes come.
    #[tokio::test(start_paused = true)]
    async fn a_route_change_storm_rearms_a_parked_pair_once_per_growing_wait() {
        let mut book = RetryBook::default();
        let sibling = (
            room(1),
            SessionPeer::Sibling(hub_core::ids::DeviceId::from_bytes([7; 32])),
        );
        let park = |book: &mut RetryBook| {
            for _ in 0..super::super::MAX_REDIAL_FAILURES {
                super::super::schedule_retry(book, sibling, Instant::now(), None);
            }
            assert!(!book.get(&sibling).unwrap().ready(Instant::now()));
        };
        park(&mut book);
        book.route_changed_rooms();
        assert!(
            book.get(&sibling).unwrap().ready(Instant::now()),
            "first rearm"
        );
        let mut rearms = 1;
        // Five route changes a minute for two days, the pair failing each dial it gets.
        for _ in 0..(2 * 24 * 60 * 5) {
            tokio::time::advance(Duration::from_secs(12)).await;
            if book.get(&sibling).unwrap().ready(Instant::now()) {
                park(&mut book);
            }
            book.route_changed_rooms();
            if book.get(&sibling).unwrap().attempts == 0 {
                rearms += 1;
            }
        }
        // Waits of 30 s doubling to 30 min: a few dozen rearms in two days, not thousands.
        assert!(rearms < 2 * 24 * 4, "{rearms} rearms");
        assert!(
            rearms > 10,
            "a parked pair is still tried now and then: {rearms}"
        );
        assert!(book.route_rearm_len() <= 1);

        park(&mut book);
        book.note_connected(sibling);
        assert_eq!(
            book.route_rearm_len(),
            0,
            "a connection starts the waits over"
        );
        park(&mut book);
        book.route_changed_rooms();
        assert!(book.get(&sibling).unwrap().ready(Instant::now()));
    }

    #[test]
    fn p8_failed_pairs_park_without_timers_and_only_meaningful_changes_rearm() {
        let mut book = RetryBook::default();
        let now = Instant::now();
        let key = (room(1), SessionPeer::Member(AccountId::from_bytes([2; 32])));
        for _ in 0..super::super::MAX_REDIAL_FAILURES {
            super::super::schedule_retry(&mut book, key, now, None);
        }
        assert_eq!(book.next_due(), None);
        assert!(
            !book
                .get(&key)
                .unwrap()
                .ready(now + Duration::from_secs(86400))
        );
        assert!(book.rearm(|_| false).is_empty());
        assert_eq!(book.next_due(), None);
        assert_eq!(book.route_changed_rooms(), vec![room(1)]);
        assert!(book.get(&key).unwrap().ready(Instant::now()));
        assert!(book.next_due().is_some());
        book.note_connected(key);
        assert_eq!(book.next_due(), None);
    }

    #[test]
    fn p8_dial_deferral_uses_the_token_and_held_slot_deadlines() {
        let now = Instant::now();
        let mut budget = super::super::DialBudget::new(1, now);
        assert!(budget.take(now, 0));
        assert_eq!(
            budget.next_credit(now, [].iter()),
            now + super::super::DIAL_TOKEN_INTERVAL
        );
        let held = [now; super::super::MAX_CONCURRENT_DIALS];
        assert_eq!(
            budget.next_credit(now, held.iter()),
            (now + super::super::DIAL_HOLD).max(now + super::super::DIAL_TOKEN_INTERVAL)
        );
    }
}
