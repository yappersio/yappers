//! One bounded current-opening round, not one cooldown per intermediate peer.
use super::*;

// A finite batch under existing one-second dial credit; for twelve online
// members an eight/four split has at most five unconnected peers on the
// source side. Eight distinct attempts cannot stay on that side. This is
// not an all-member delivery guarantee for arbitrarily large Spaces.
const ROUND_PEERS: usize = 8;
#[derive(Default)]
pub(super) struct MaintenanceRounds {
    rooms: BTreeMap<RoomId, Round>,
    cursors: BTreeMap<RoomId, AccountId>,
    proposed: BTreeSet<SessionKey>,
    active: BTreeSet<SessionKey>,
}
struct Round {
    state: Arc<GovernanceState>,
    at: Instant,
    revision: Option<u64>,
    attempted: BTreeSet<AccountId>,
    active: BTreeSet<AccountId>,
    exhausted: bool,
    failed: bool,
}
fn successor(account: AccountId) -> AccountId {
    let mut bytes = *account.as_bytes();
    for byte in bytes.iter_mut().rev() {
        *byte = byte.wrapping_add(1);
        if *byte != 0 {
            break;
        }
    }
    AccountId::from_bytes(bytes)
}
impl MaintenanceRounds {
    pub(super) fn retain(&mut self, eligible: &BTreeSet<RoomId>) {
        self.rooms.retain(|room, _| eligible.contains(room));
        self.cursors.retain(|room, _| eligible.contains(room));
        self.proposed.retain(|key| eligible.contains(&key.0));
    }
    pub(super) fn active_keys(&self) -> Vec<SessionKey> {
        self.active.iter().copied().collect()
    }
    pub(super) fn invalidate(&mut self, room: RoomId) {
        self.rooms.remove(&room);
        self.cursors.remove(&room);
        self.proposed.retain(|key| key.0 != room);
    }
    pub(super) fn invalidate_changed(
        &mut self,
        room: RoomId,
        state: &Arc<GovernanceState>,
    ) -> bool {
        if self
            .rooms
            .get(&room)
            .is_some_and(|round| !Arc::ptr_eq(&round.state, state))
        {
            self.invalidate(room);
            return true;
        }
        false
    }
    pub(super) fn promote(&mut self, key: SessionKey) {
        // A required private reader is now a protected persistent handle.
        // Abandon the old round; its other real attempts stay globally counted
        // but cannot earn completion/cooldown for this changed context.
        self.invalidate(key.0);
        self.active.remove(&key);
    }
    pub(super) fn needs_reserve(&self) -> bool {
        !self.rooms.is_empty() || !self.active.is_empty()
    }
    pub(super) fn clear_proposals(&mut self) {
        self.proposed.clear();
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(super) fn round_count(&self) -> usize {
        self.rooms.len()
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(super) fn attempts(&self, room: RoomId) -> usize {
        self.rooms
            .get(&room)
            .map_or(0, |round| round.attempted.len())
    }
    pub(super) fn contains(&self, room: RoomId) -> bool {
        self.rooms.contains_key(&room)
    }
    pub(super) fn is_proposed(&self, key: SessionKey) -> bool {
        self.proposed.contains(&key)
    }
    pub(super) fn is_active(&self, key: SessionKey) -> bool {
        self.active.contains(&key)
    }
    pub(super) fn prepare(
        &mut self,
        room: RoomId,
        state: Arc<GovernanceState>,
        local: AccountId,
        revision: Option<u64>,
        now: Instant,
    ) {
        if self
            .rooms
            .get(&room)
            .is_some_and(|round| !Arc::ptr_eq(&round.state, &state))
        {
            self.rooms.remove(&room);
            self.cursors.remove(&room);
        }
        self.cursors.entry(room).or_insert_with(|| successor(local));
        self.rooms.entry(room).or_insert_with(|| Round {
            state,
            at: now,
            revision,
            attempted: BTreeSet::new(),
            active: BTreeSet::new(),
            exhausted: false,
            failed: false,
        });
    }
    pub(super) fn advance(&mut self, room: RoomId, peer: AccountId) {
        self.cursors.insert(room, successor(peer));
    }
    pub(super) fn cursor(&self, room: RoomId) -> AccountId {
        self.cursors[&room]
    }
    pub(super) fn attempted(&self, room: RoomId, peer: AccountId) -> bool {
        self.rooms[&room].attempted.contains(&peer)
    }
    pub(super) fn propose(&mut self, key: SessionKey) -> bool {
        if self.active.contains(&key) {
            return false;
        }
        let round = &self.rooms[&key.0];
        if key
            .1
            .member()
            .is_none_or(|peer| round.attempted.contains(&peer))
            || round.exhausted
            || round.attempted.len()
                + self
                    .proposed
                    .iter()
                    .filter(|candidate| candidate.0 == key.0)
                    .count()
                >= ROUND_PEERS
        {
            return false;
        }
        self.proposed.insert(key)
    }
    pub(super) fn start(&mut self, key: SessionKey) -> bool {
        if !self.proposed.remove(&key) {
            return false;
        }
        let Some(peer) = key.1.member() else {
            return false;
        };
        let Some(round) = self.rooms.get_mut(&key.0) else {
            return false;
        };
        round.attempted.insert(peer);
        round.active.insert(peer);
        self.active.insert(key);
        self.cursors.insert(key.0, successor(peer));
        round.exhausted |= round.attempted.len() >= ROUND_PEERS;
        true
    }
    pub(super) fn finish(
        &mut self,
        key: SessionKey,
        complete: bool,
    ) -> Option<Option<(bool, Option<u64>)>> {
        if !self.active.remove(&key) {
            return None;
        }
        let Some(peer) = key.1.member() else {
            return Some(None);
        };
        let Some(round) = self.rooms.get_mut(&key.0) else {
            return Some(None);
        };
        if !round.active.remove(&peer) {
            return Some(None);
        }
        round.failed |= !complete;
        if !round.exhausted || !round.active.is_empty() {
            return Some(None);
        }
        let successful = (!round.failed, round.revision);
        self.rooms.remove(&key.0);
        Some(Some(successful))
    }
    pub(super) fn exhaust(&mut self, room: RoomId) -> Option<(bool, Option<u64>)> {
        let round = self.rooms.get_mut(&room)?;
        round.exhausted = true;
        if !round.active.is_empty() {
            return None;
        }
        let complete = (!round.failed && !round.attempted.is_empty(), round.revision);
        self.rooms.remove(&room);
        Some(complete)
    }
    pub(super) fn expired(&mut self, room: RoomId, now: Instant) -> bool {
        let Some(round) = self.rooms.get(&room) else {
            return false;
        };
        if !round.active.is_empty() || now.duration_since(round.at) < Duration::from_secs(60) {
            return false;
        }
        self.rooms.remove(&room);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn account(value: u8) -> AccountId {
        AccountId::from_bytes([value; 32])
    }
    fn fixture() -> (MaintenanceRounds, RoomId, Arc<GovernanceState>, Instant) {
        let room = RoomId::from_bytes([9; 32]);
        let state = Arc::new(hub_room::GovernanceEvaluator::new(room, 1).state());
        let now = Instant::now();
        let mut rounds = MaintenanceRounds::default();
        rounds.prepare(room, Arc::clone(&state), account(0), Some(1), now);
        (rounds, room, state, now)
    }
    #[test]
    fn capacity_deferral_does_not_advance_or_complete_a_round() {
        let (mut rounds, room, _, _) = fixture();
        let cursor = rounds.cursor(room);
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key));
        rounds.clear_proposals(); // No admitted dial/token: no start call.
        assert_eq!(rounds.cursor(room), cursor);
        assert_eq!(rounds.finish(key, true), None);
        assert!(rounds.contains(room));
        assert!(!rounds.attempted(room, account(1)));
    }
    #[test]
    fn candidate_completion_is_not_whole_round_completion() {
        let (mut rounds, room, _, _) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key) && rounds.start(key));
        assert_eq!(rounds.finish(key, true), Some(None));
        assert!(rounds.contains(room));
        assert_eq!(rounds.exhaust(room), Some((true, Some(1))));
        assert!(!rounds.contains(room));
    }
    #[test]
    fn failed_or_partial_opening_cannot_complete_a_round() {
        let (mut rounds, room, _, _) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key) && rounds.start(key));
        assert_eq!(rounds.finish(key, false), Some(None));
        assert_eq!(rounds.exhaust(room).map(|result| result.0), Some(false));
    }
    #[test]
    fn an_interrupted_policy_removed_handle_releases_active_capacity() {
        let (mut rounds, room, _, _) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key) && rounds.start(key));
        // The bounded runtime reconciliation sees no real visiting handle or
        // visiting task after policy removal and supplies interrupted=false.
        assert_eq!(rounds.finish(key, false), Some(None));
        assert!(!rounds.is_active(key));
        assert_eq!(rounds.exhaust(room).map(|result| result.0), Some(false));
        assert!(!rounds.needs_reserve());
    }
    #[test]
    fn obsolete_maintenance_never_credits_an_ordinary_visit() {
        let (mut rounds, room, _, now) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key) && rounds.start(key));
        rounds.retain(&BTreeSet::new());
        let mut priority = PriorityRuntime::new(5);
        priority.maintenance = rounds;
        priority.inputs.insert(
            room,
            RoomPriorityInput {
                room_id: room,
                pending_mention: false,
                unread_mention: false,
                mirrored: false,
                notification: NotificationPriority::All,
                last_activity: Some(now),
                call_active: false,
            },
        );
        priority.note_visit_end(key, true, now);
        assert_eq!(priority.completed_visits, 0);
        assert_eq!(priority.failed_visits, 0);
        assert!(!priority.last_visit.contains_key(&room));
        assert!(!priority.visit_retry_until.contains_key(&room));
    }
    #[test]
    fn a_round_with_no_actual_opening_is_not_completed() {
        let (mut rounds, room, _, _) = fixture();
        assert_eq!(rounds.exhaust(room).map(|result| result.0), Some(false));
    }

    #[test]
    fn private_reader_promotion_abandons_round_without_visit_credit() {
        let (mut rounds, room, _, now) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        let other = (room, SessionPeer::Member(account(2)));
        assert!(rounds.propose(key) && rounds.start(key));
        assert!(rounds.propose(other) && rounds.start(other));
        rounds.promote(key);
        assert!(!rounds.is_active(key));
        assert!(rounds.is_active(other));
        let mut priority = PriorityRuntime::new(5);
        priority.maintenance = rounds;
        priority.inputs.insert(
            room,
            RoomPriorityInput {
                room_id: room,
                pending_mention: false,
                unread_mention: false,
                mirrored: false,
                notification: NotificationPriority::All,
                last_activity: Some(now),
                call_active: false,
            },
        );
        priority.maintenance_dirty.insert(room);
        priority.note_visit_end(other, true, now);
        assert_eq!(priority.completed_visits, 0);
        assert_eq!(priority.failed_visits, 0);
        assert!(!priority.last_visit.contains_key(&room));
        assert!(!priority.visit_retry_until.contains_key(&room));
        assert!(priority.maintenance_dirty.contains(&room));
        assert!(!priority.maintenance.needs_reserve());
    }

    #[test]
    fn eight_distinct_attempts_bound_round_memory() {
        let (mut rounds, room, _, _) = fixture();
        for value in 1..=8 {
            let key = (room, SessionPeer::Member(account(value)));
            assert!(rounds.propose(key) && rounds.start(key));
            let result = rounds.finish(key, true);
            if value < 8 {
                assert_eq!(result, Some(None));
            } else {
                assert_eq!(result, Some(Some((true, Some(1)))));
            }
        }
        assert!(!rounds.needs_reserve());
    }
    #[test]
    fn audience_change_keeps_old_attempts_in_global_visit_accounting() {
        let (mut rounds, room, _, now) = fixture();
        let key = (room, SessionPeer::Member(account(1)));
        assert!(rounds.propose(key) && rounds.start(key));
        let changed = Arc::new(hub_room::GovernanceEvaluator::new(room, 2).state());
        rounds.prepare(room, changed, account(0), Some(1), now);
        assert!(
            rounds.is_active(key),
            "the real old attempt still consumes capacity"
        );
        rounds.retain(&BTreeSet::new());
        assert!(rounds.is_active(key));
        assert_eq!(rounds.finish(key, true), Some(None));
        assert!(!rounds.needs_reserve());
    }
}
