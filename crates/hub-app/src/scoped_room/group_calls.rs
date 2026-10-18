//! Device-local attention state for existing, authenticated scoped voice presence.
use super::*;
use std::{collections::BTreeSet, sync::Mutex};

/// How long a group call rings its members' devices, as a DM call rang
/// before #8 shortened that to 30 s.
const GROUP_CALL_RING_TIMEOUT_MS: u64 = 45_000;

const MAX_ACTIVE_GROUP_CALLS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedGroupCall {
    pub room_id: RoomId,
    pub voice_channel_id: RoomChannelId,
    pub participants: Vec<AccountId>,
    pub ringing: bool,
    pub ring_until_ms: Option<u64>,
    pub local_joined: bool,
}

#[derive(Default)]
struct Episode {
    deadline: Option<u64>,
    stopped: bool,
    empty_until: Option<u64>,
}

#[derive(Default)]
struct Book {
    groups: BTreeSet<RoomId>,
    episodes: BTreeMap<RoomId, Episode>,
    muted: BTreeSet<RoomId>,
    dnd: bool,
    dirty: BTreeSet<RoomId>,
    last: BTreeMap<RoomId, ScopedGroupCall>,
}

pub(super) struct GroupCalls {
    book: Mutex<Book>,
    changes: tokio::sync::watch::Sender<u64>,
}
impl Default for GroupCalls {
    fn default() -> Self {
        Self {
            book: Mutex::new(Book::default()),
            changes: tokio::sync::watch::Sender::new(0),
        }
    }
}

impl GroupCalls {
    pub(super) fn observe_kind(
        &self,
        room: RoomId,
        kind: Option<hub_core::room_scoped_control::SpaceKind>,
    ) {
        if kind == Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
            self.book
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .groups
                .insert(room);
        }
    }
    fn is_group(&self, room: RoomId) -> bool {
        self.book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .groups
            .contains(&room)
    }
    #[cfg(test)]
    fn sample(
        &self,
        room: RoomId,
        voice: RoomChannelId,
        local: AccountId,
        participants: Vec<AccountId>,
        now: u64,
    ) -> ScopedGroupCall {
        self.sample_started(room, voice, local, participants, Some(now), now)
    }
    fn sample_started(
        &self,
        room: RoomId,
        voice: RoomChannelId,
        local: AccountId,
        mut participants: Vec<AccountId>,
        earliest: Option<u64>,
        now: u64,
    ) -> ScopedGroupCall {
        participants.sort_unstable();
        participants.dedup();
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let joined = participants.contains(&local);
        let quiet = book.dnd || book.muted.contains(&room);
        let timeout = GROUP_CALL_RING_TIMEOUT_MS;
        book.episodes
            .retain(|_, episode| episode.empty_until.is_none_or(|until| now < until));
        if participants.is_empty() {
            if let Some(episode) = book.episodes.get_mut(&room) {
                episode
                    .empty_until
                    .get_or_insert(now.saturating_add(timeout));
            }
        } else if !book.episodes.contains_key(&room)
            && book.episodes.len()
                + book
                    .dirty
                    .iter()
                    .filter(|room| !book.episodes.contains_key(room))
                    .count()
                < MAX_ACTIVE_GROUP_CALLS
        {
            book.episodes.insert(
                room,
                Episode {
                    deadline: earliest
                        .filter(|start| *start <= now && now < start.saturating_add(timeout))
                        .map(|start| start.saturating_add(timeout)),
                    stopped: joined
                        || quiet
                        || earliest.is_none_or(|start| {
                            start > now || now >= start.saturating_add(timeout)
                        }),
                    empty_until: None,
                },
            );
        }
        let mut ringing = false;
        let mut until = None;
        if let Some(episode) = book.episodes.get_mut(&room) {
            if !participants.is_empty() {
                episode.empty_until = None;
            }
            episode.stopped |=
                joined || quiet || episode.deadline.is_some_and(|deadline| now >= deadline);
            ringing = !participants.is_empty()
                && !episode.stopped
                && episode.deadline.is_some_and(|deadline| now < deadline);
            until = episode.deadline;
        }
        let view = ScopedGroupCall {
            room_id: room,
            voice_channel_id: voice,
            participants,
            ringing,
            ring_until_ms: until,
            local_joined: joined,
        };
        let changed = if view.participants.is_empty() {
            book.last.contains_key(&room)
        } else {
            book.episodes.contains_key(&room) && book.last.get(&room) != Some(&view)
        };
        if view.participants.is_empty() {
            book.last.remove(&room);
        } else if book.episodes.contains_key(&room) {
            book.last.insert(room, view.clone());
        }
        drop(book);
        if changed {
            self.changed(room);
        }
        view
    }
    fn clear(&self, room: RoomId) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = book.episodes.remove(&room).is_some() | book.last.remove(&room).is_some();
        drop(book);
        if changed {
            self.changed(room);
        }
    }
    fn changed(&self, room: RoomId) {
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        book.dirty.insert(room);
        drop(book);
        self.changes
            .send_modify(|value| *value = value.wrapping_add(1));
    }
    pub(super) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub(super) fn take_dirty(&self) -> BTreeSet<RoomId> {
        std::mem::take(
            &mut self
                .book
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .dirty,
        )
    }
    pub(super) fn refresh(&self, app: &HubApp, room: RoomId) -> Option<ScopedGroupCall> {
        // Ordinary Space presence never loads governance or audits the vault.
        if !self.is_group(room) {
            return None;
        }
        let state = match governance::committed_state(app, room) {
            Ok(state) => state,
            Err(_) => {
                self.clear(room);
                return None;
            }
        };
        let local = match app.scoped_room_runtime.local_account_id(app.store()) {
            Ok(account) => account,
            _ => {
                self.clear(room);
                return None;
            }
        };
        if state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::GROUP)
            || !state.is_member(local)
            || state.is_archived()
        {
            self.clear(room);
            return None;
        }
        let slots = state.group_channels()?;
        let voice = derive_room_channel_id(&RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: room,
            nonce: slots.voice_nonce,
        })
        .ok()?;
        if state.voice_standing(local, voice).is_none() {
            self.clear(room);
            return None;
        }
        let participants: Vec<_> = app
            .scoped_room_runtime
            .voice_presence()
            .live_participations(room, voice)
            .into_iter()
            .filter(|peer| {
                state.is_member(peer.account_id)
                    && state.voice_standing(peer.account_id, voice).is_some()
            })
            .collect();
        let earliest = participants
            .iter()
            .map(|peer| peer.started_at_ms)
            .collect::<Option<Vec<_>>>()
            .and_then(|times| times.into_iter().min());
        let view = self.sample_started(
            room,
            voice,
            local,
            participants
                .into_iter()
                .map(|peer| peer.account_id)
                .collect(),
            earliest,
            super::voice_presence::presence_now_ms()?,
        );
        Some(view)
    }
    pub(super) fn next_due(&self, room: RoomId) -> Option<u64> {
        let book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        book.episodes.get(&room).and_then(|episode| {
            episode
                .empty_until
                .or_else(|| (!episode.stopped).then_some(episode.deadline).flatten())
        })
    }
    pub(super) fn active(&self, room: RoomId) -> bool {
        self.book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .episodes
            .get(&room)
            .is_some_and(|episode| episode.empty_until.is_none())
    }
    fn decline(&self, room: RoomId) {
        if let Some(episode) = self
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .episodes
            .get_mut(&room)
        {
            episode.stopped = true;
        }
    }
}

impl ScopedRoomUseCases {
    pub fn group_call(&self, room: RoomId) -> Result<ScopedGroupCall, ScopedRoomError> {
        self.require_group(room)?;
        self.app
            .scoped_room_runtime
            .group_calls()
            .refresh(&self.app, room)
            .ok_or(ScopedRoomError::Rejected(
                ScopedRejectReason::InvalidPayload,
            ))
    }
    pub fn decline_group_call(&self, room: RoomId) -> Result<(), ScopedRoomError> {
        self.require_group(room)?;
        self.app.scoped_room_runtime.group_calls().decline(room);
        self.app
            .scoped_room_runtime
            .group_calls()
            .refresh(&self.app, room);
        let _ = self.app.publish_state_invalidation(
            self.local_account_id()?,
            [StateInvalidationScope::Space { room_id: room }],
        );
        Ok(())
    }
    pub fn set_group_call_attention(
        &self,
        room: RoomId,
        muted: bool,
        dnd: bool,
    ) -> Result<(), ScopedRoomError> {
        self.require_group(room)?;
        let mut book = self
            .app
            .scoped_room_runtime
            .group_calls()
            .book
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        book.dnd = dnd;
        if muted {
            book.muted.insert(room);
        } else {
            book.muted.remove(&room);
        }
        let active: Vec<_> = book
            .episodes
            .keys()
            .copied()
            .chain(std::iter::once(room))
            .collect();
        drop(book);
        for active_room in active {
            self.app
                .scoped_room_runtime
                .group_calls()
                .refresh(&self.app, active_room);
        }
        Ok(())
    }
    pub fn join_group_call(
        &self,
        device: &Arc<DeviceKeyBundle>,
        room: RoomId,
    ) -> Result<(), ScopedRoomError> {
        let info = self.group_info(room)?;
        if info.syncing {
            return Err(ScopedRoomError::Pending { missing: 1 });
        }
        if self
            .local_voice_channel()
            .is_some_and(|voice| voice != (room, info.voice_channel_id))
            || self.app.dm_calls().current().is_some()
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::VoiceChannelContent,
            ));
        }
        self.join_voice(device, room, info.voice_channel_id)?;
        self.app.scoped_room_runtime.group_calls().decline(room);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids() -> (RoomId, RoomChannelId, AccountId, AccountId) {
        (
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        )
    }
    #[test]
    fn group_call_presence_episode_rings_once_and_times_out() {
        let calls = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        assert!(calls.sample(room, voice, local, vec![peer], 1_000).ringing);
        assert_eq!(
            calls
                .sample(room, voice, local, vec![peer], 2_000)
                .ring_until_ms,
            Some(46_000)
        );
        assert!(!calls.sample(room, voice, local, vec![peer], 46_000).ringing);
        calls.sample(room, voice, local, vec![], 47_000);
        assert!(!calls.sample(room, voice, local, vec![peer], 48_000).ringing);
        calls.sample(room, voice, local, vec![], 49_000);
        assert!(calls.sample(room, voice, local, vec![peer], 95_000).ringing);
    }
    #[test]
    fn group_call_decline_and_sibling_answer_stop_only_this_device_episode() {
        let calls = GroupCalls::default();
        let other = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        calls.sample(room, voice, local, vec![peer], 1_000);
        other.sample(room, voice, local, vec![peer], 1_000);
        calls.decline(room);
        assert!(!calls.sample(room, voice, local, vec![peer], 2_000).ringing);
        assert!(other.sample(room, voice, local, vec![peer], 2_000).ringing);
        assert!(
            !other
                .sample(room, voice, local, vec![peer, local], 3_000)
                .ringing
        );
    }
    #[test]
    fn group_call_empty_queries_do_not_wake_and_authority_cleanup_clears_priority() {
        let calls = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        calls.sample(room, voice, local, vec![], 1_000);
        assert!(calls.take_dirty().is_empty());
        calls.sample(room, voice, local, vec![peer], 2_000);
        assert!(calls.active(room));
        calls.take_dirty();
        calls.clear(room);
        assert!(!calls.active(room));
        assert!(calls.book.lock().unwrap().last.is_empty());
        assert_eq!(calls.take_dirty(), BTreeSet::from([room]));
    }
    #[test]
    fn group_call_resource_cap_is_independent_of_member_count() {
        let calls = GroupCalls::default();
        let (_, voice, local, peer) = ids();
        for n in 0..MAX_ACTIVE_GROUP_CALLS + 1 {
            let room = RoomId::from_bytes([n as u8; 32]);
            assert_eq!(
                calls.sample(room, voice, local, vec![peer], 1_000).ringing,
                n < MAX_ACTIVE_GROUP_CALLS
            );
        }
        assert_eq!(
            calls.book.lock().unwrap().episodes.len(),
            MAX_ACTIVE_GROUP_CALLS
        );
        assert_eq!(
            calls.book.lock().unwrap().last.len(),
            MAX_ACTIVE_GROUP_CALLS
        );
    }
    #[test]
    fn group_call_dnd_and_group_mute_suppress_ring_without_hiding_activity() {
        let calls = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        calls.book.lock().unwrap().dnd = true;
        let view = calls.sample(room, voice, local, vec![peer], 1_000);
        assert!(!view.ringing);
        assert_eq!(view.participants, vec![peer]);
        calls.sample(room, voice, local, vec![], 2_000);
        let mut book = calls.book.lock().unwrap();
        book.dnd = false;
        book.muted.insert(room);
        drop(book);
        assert!(!calls.sample(room, voice, local, vec![peer], 3_000).ringing);
    }

    #[test]
    fn group_call_gap_keeps_decline_and_old_or_unknown_start_never_rings_after_restart() {
        let calls = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        assert!(
            calls
                .sample_started(room, voice, local, vec![peer], Some(1_000), 2_000)
                .ringing
        );
        calls.decline(room);
        calls.sample_started(room, voice, local, vec![], None, 3_000);
        assert!(!calls.active(room));
        assert!(
            !calls
                .sample_started(room, voice, local, vec![peer], Some(1_000), 4_000)
                .ringing
        );
        let restarted = GroupCalls::default();
        assert!(
            !restarted
                .sample_started(room, voice, local, vec![peer], Some(1_000), 3_601_000)
                .ringing
        );
        assert!(
            !GroupCalls::default()
                .sample_started(room, voice, local, vec![peer], None, 1_000)
                .ringing
        );
    }
}
