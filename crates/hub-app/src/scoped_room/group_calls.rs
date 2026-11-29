//! Device-local attention state for existing, authenticated scoped voice presence.
use super::*;
use std::{collections::BTreeSet, sync::Mutex};

/// How long a group call rings its members' devices, as a DM call rang
/// before #8 shortened that to 30 s.
const GROUP_CALL_RING_TIMEOUT_MS: u64 = 45_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedGroupCall {
    pub room_id: RoomId,
    pub voice_channel_id: RoomChannelId,
    pub participants: Vec<AccountId>,
    pub ringing: bool,
    pub ring_until_ms: Option<u64>,
    pub local_joined: bool,
    pub video: bool,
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
        } else {
            self.book
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .groups
                .remove(&room);
            self.clear(room);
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
    pub(super) fn sample(
        &self,
        room: RoomId,
        voice: RoomChannelId,
        local: AccountId,
        participants: Vec<AccountId>,
        now: u64,
    ) -> ScopedGroupCall {
        self.sample_started(
            room,
            voice,
            local,
            participants,
            Some(Some(now)),
            now,
            false,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Sampling binds the voice selector, local identity, participants, episode timing and media kind."
    )]
    fn sample_started(
        &self,
        room: RoomId,
        voice: RoomChannelId,
        local: AccountId,
        mut participants: Vec<AccountId>,
        // None: no eligible remote; Some(None): eligible with unknown start.
        attention: Option<Option<u64>>,
        now: u64,
        video: bool,
    ) -> ScopedGroupCall {
        let eligible = attention.is_some();
        let earliest = attention.flatten();
        participants.sort_unstable();
        participants.dedup();
        let mut book = self.book.lock().unwrap_or_else(PoisonError::into_inner);
        let joined = participants.contains(&local);
        let quiet = book.dnd || book.muted.contains(&room);
        let timeout = GROUP_CALL_RING_TIMEOUT_MS;
        // Each known group owns its expiry wake; never scan all other groups.
        if book
            .episodes
            .get(&room)
            .is_some_and(|episode| episode.empty_until.is_some_and(|until| now >= until))
        {
            book.episodes.remove(&room);
        }
        if participants.is_empty() {
            if let Some(episode) = book.episodes.get_mut(&room) {
                episode
                    .empty_until
                    .get_or_insert(now.saturating_add(timeout));
            }
        } else if eligible || joined {
            book.episodes.entry(room).or_insert_with(|| Episode {
                deadline: earliest
                    .filter(|start| *start <= now && now < start.saturating_add(timeout))
                    .map(|start| start.saturating_add(timeout)),
                stopped: joined
                    || quiet
                    || earliest
                        .is_none_or(|start| start > now || now >= start.saturating_add(timeout)),
                empty_until: None,
            });
        }
        let mut ringing = false;
        let mut until = None;
        if let Some(episode) = book.episodes.get_mut(&room) {
            if !participants.is_empty() {
                episode.empty_until = None;
            }
            episode.stopped |=
                joined || quiet || episode.deadline.is_some_and(|deadline| now >= deadline);
            ringing = eligible
                && !participants.is_empty()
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
            video,
        };
        let changed = if view.participants.is_empty() {
            book.last.contains_key(&room)
        } else {
            book.last.get(&room) != Some(&view)
        };
        if view.participants.is_empty() {
            book.last.remove(&room);
        } else {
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
    /// P3: whether any known group call rings here now, for the tray window's dormancy.
    pub(super) fn any_ringing(&self) -> bool {
        self.book
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last
            .values()
            .any(|call| call.ringing)
    }
    pub(super) fn refresh(&self, app: &HubApp, room: RoomId) -> Option<ScopedGroupCall> {
        // Ordinary Space presence never loads governance or audits the vault.
        if !self.is_group(room) {
            return None;
        }
        match self.refresh_result(app, room) {
            Ok(view) => Some(view),
            Err(error) => {
                tracing::debug!(?room, ?error, "group call attention could not refresh");
                None
            }
        }
    }
    fn refresh_result(
        &self,
        app: &HubApp,
        room: RoomId,
    ) -> Result<ScopedGroupCall, ScopedRoomError> {
        let result = self.refresh_current(app, room);
        if result.is_err() {
            self.clear(room);
        }
        result
    }
    fn refresh_current(
        &self,
        app: &HubApp,
        room: RoomId,
    ) -> Result<ScopedGroupCall, ScopedRoomError> {
        let state = governance::committed_state(app, room)?;
        let local = app.scoped_room_runtime.local_account_id(app.store())?;
        authoring::require_space_member(&state, room, local)?;
        if state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
            return Err(ScopedRoomError::NotGroup { room_id: room });
        }
        if state.is_archived() {
            return Err(ScopedRoomError::SpaceArchived { room_id: room });
        }
        let slots = state
            .group_channels()
            .ok_or(ScopedRoomError::Pending { missing: 1 })?;
        let voice = derive_room_channel_id(&RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: room,
            nonce: slots.voice_nonce,
        })?;
        if state.voice_standing(local, voice).is_none() {
            return Err(ScopedRoomError::NoVoiceStanding {
                room_id: room,
                channel_id: voice,
                account_id: local,
            });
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
        let blocked = super::blocks::blocked_accounts(app);
        let mut eligible = participants
            .iter()
            .filter(|peer| peer.account_id != local && !blocked.contains(&peer.account_id))
            .peekable();
        let attention = eligible.peek().is_some().then(|| {
            eligible
                .map(|peer| peer.started_at_ms)
                .try_fold(u64::MAX, |first, at| at.map(|at| first.min(at)))
        });
        let video = app
            .scoped_room_runtime
            .voice_presence()
            .participants(room, voice)
            .iter()
            .any(|peer| {
                peer.video
                    && state.is_member(peer.account_id)
                    && super::member_moderation::streams_now(&state, peer.account_id, voice)
            });
        let view = self.sample_started(
            room,
            voice,
            local,
            participants
                .into_iter()
                .map(|peer| peer.account_id)
                .collect(),
            attention,
            super::voice_presence::presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?,
            video,
        );
        Ok(view)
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
            .last
            .contains_key(&room)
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
    /// P3: follows every change of a known group call's attention state.
    pub fn subscribe_group_calls(&self) -> tokio::sync::watch::Receiver<u64> {
        self.app.scoped_room_runtime.group_calls().subscribe()
    }

    /// P3: whether any group call rings on this device now, so a tray-hidden window keeps its
    /// webview awake.
    pub fn group_call_ringing(&self) -> bool {
        self.app.scoped_room_runtime.group_calls().any_ringing()
    }

    pub fn group_call(&self, room: RoomId) -> Result<ScopedGroupCall, ScopedRoomError> {
        self.app
            .scoped_room_runtime
            .group_calls()
            .refresh_result(&self.app, room)
    }

    pub fn decline_group_call(&self, room: RoomId) -> Result<(), ScopedRoomError> {
        self.group_call(room)?;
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
            return Err(ScopedRoomError::AlreadyInCall);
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
        assert!(calls.any_ringing());
        assert_eq!(
            calls
                .sample(room, voice, local, vec![peer], 2_000)
                .ring_until_ms,
            Some(46_000)
        );
        assert!(!calls.sample(room, voice, local, vec![peer], 46_000).ringing);
        assert!(!calls.any_ringing());
        calls.sample(room, voice, local, vec![], 47_000);
        assert!(!calls.sample(room, voice, local, vec![peer], 48_000).ringing);
        assert!(!calls.any_ringing());
        calls.sample(room, voice, local, vec![], 49_000);
        assert!(calls.sample(room, voice, local, vec![peer], 95_000).ringing);
        assert!(calls.any_ringing());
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
    fn group_call_every_known_group_rings_even_with_pending_dirty_notifications() {
        let calls = GroupCalls::default();
        let (_, voice, local, peer) = ids();
        for n in 0..100 {
            let room = RoomId::from_bytes([n; 32]);
            calls.observe_kind(room, Some(hub_core::room_scoped_control::SpaceKind::GROUP));
            calls.changed(room);
        }
        for n in 0..100 {
            let room = RoomId::from_bytes([n; 32]);
            let view = calls.sample(room, voice, local, vec![peer, peer], 1_000);
            assert!(view.ringing);
            assert_eq!(view.participants, vec![peer]);
            assert_eq!(calls.next_due(room), Some(46_000));
            assert_eq!(calls.book.lock().unwrap().last.get(&room), Some(&view));
        }
        assert_eq!(calls.book.lock().unwrap().episodes.len(), 100);
        assert_eq!(calls.take_dirty().len(), 100);
        for n in 0..100 {
            let room = RoomId::from_bytes([n; 32]);
            calls.sample(room, voice, local, vec![], 2_000);
            assert_eq!(calls.next_due(room), Some(47_000));
            calls.sample(room, voice, local, vec![], 47_000);
            assert_eq!(calls.next_due(room), None);
        }
        assert!(calls.book.lock().unwrap().episodes.is_empty());
        assert!(calls.book.lock().unwrap().last.is_empty());
        let room = RoomId::from_bytes([99; 32]);
        assert!(calls.sample(room, voice, local, vec![peer], 48_000).ringing);
        calls.observe_kind(room, None);
        assert!(!calls.is_group(room));
        assert!(!calls.active(room));
        assert!(calls.book.lock().unwrap().last.is_empty());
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
                .sample_started(
                    room,
                    voice,
                    local,
                    vec![peer],
                    Some(Some(1_000)),
                    2_000,
                    false
                )
                .ringing
        );
        calls.decline(room);
        calls.sample_started(room, voice, local, vec![], None, 3_000, false);
        assert!(!calls.active(room));
        assert!(
            !calls
                .sample_started(
                    room,
                    voice,
                    local,
                    vec![peer],
                    Some(Some(1_000)),
                    4_000,
                    false
                )
                .ringing
        );
        let restarted = GroupCalls::default();
        assert!(
            !restarted
                .sample_started(
                    room,
                    voice,
                    local,
                    vec![peer],
                    Some(Some(1_000)),
                    3_601_000,
                    false
                )
                .ringing
        );
        assert!(
            !GroupCalls::default()
                .sample_started(room, voice, local, vec![peer], None, 1_000, false)
                .ringing
        );
    }
    #[test]
    fn video_changes_update_the_same_episode_without_extending_or_restarting_ringing() {
        let calls = GroupCalls::default();
        let (room, voice, local, peer) = ids();
        let first = calls.sample_started(
            room,
            voice,
            local,
            vec![peer],
            Some(Some(1_000)),
            1_000,
            false,
        );
        let video = calls.sample_started(
            room,
            voice,
            local,
            vec![peer],
            Some(Some(1_000)),
            2_000,
            true,
        );
        assert!(first.ringing && video.ringing && video.video);
        assert_eq!(video.ring_until_ms, first.ring_until_ms);
        calls.decline(room);
        let off = calls.sample_started(
            room,
            voice,
            local,
            vec![peer],
            Some(Some(1_000)),
            3_000,
            false,
        );
        let again = calls.sample_started(
            room,
            voice,
            local,
            vec![peer],
            Some(Some(1_000)),
            4_000,
            true,
        );
        assert!(!off.ringing && !again.ringing);
        assert_eq!(again.ring_until_ms, first.ring_until_ms);
    }
}
