//! Matched ranged-history ownership. Activation stays off until source-proof
//! and compatibility gates pass; the ordinary sync path remains available.
use super::{
    ScopedRoomError, authoring, governance, objects,
    sync::{ScopedSyncError, WriterQueue},
};
use crate::HubApp;
use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomScopeId},
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedHistoryExt, RoomScopedHistoryPage,
        RoomScopedHistoryPull,
    },
    wire::WireVersion,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_store::{RoomScopedBackfillCursor, RoomScopedHistoryWindow};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

pub(super) const ACTIVATED: bool = false;
fn history_readable(
    state: &hub_room::GovernanceState,
    account: AccountId,
    channel: RoomChannelId,
) -> bool {
    state.is_member(account)
        && !state.is_archived()
        && !state.is_channel_archived(channel)
        && state.channel_lane_basis(channel, account).is_some()
        && state
            .channel_permissions(account, channel)
            .is_some_and(|mask| {
                mask.contains(hub_core::room_permissions::RoomPermissions::VIEW_CHANNEL)
            })
}
const RATE: u64 = 256 * 1024;
/// The most operations one request asks for: the most a valid `HistoryPull`
/// may name.
const PAGE_OPS: u16 = hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS as u16;
const _: () =
    assert!(hub_core::limits::ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS <= u16::MAX as usize);
const MAX_TOPICS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capability {
    Unknown,
    Bound,
    Unavailable,
}
#[derive(Clone)]
pub(super) struct Outstanding {
    pub(super) session: u64,
    pub(super) peer: AccountId,
    pub(super) topic: RoomScopeId,
    pub(super) channel: RoomChannelId,
    pub(super) window: RoomScopedHistoryWindow,
    pub(super) cursor: Option<RoomScopedBackfillCursor>,
    pub(super) since: u64,
    pub(super) nonce: [u8; 16],
    pub(super) max_ops: u16,
    retry_due: Instant,
    attempts: u8,
}
struct Topic {
    channel: RoomChannelId,
    priority: u8,
    serial: u64,
}
struct Room {
    sessions: BTreeMap<u64, (AccountId, Capability)>,
    topics: BTreeMap<RoomScopeId, Topic>,
    ranged: BTreeSet<RoomScopeId>,
    selected: Option<Outstanding>,
    held: Option<RoomScopedHistoryPage>,
    debt: u64,
    debt_at: Instant,
    live_until: Option<Instant>,
    serial: u64,
    fallback: BTreeSet<RoomScopeId>,
    blocked: BTreeSet<u64>,
    waiting_source: Option<(u64, u64)>,
    index_wait: BTreeMap<u64, RoomChannelId>,
}
impl Room {
    fn new(now: Instant) -> Self {
        Self {
            sessions: BTreeMap::new(),
            topics: BTreeMap::new(),
            ranged: BTreeSet::new(),
            selected: None,
            held: None,
            debt: 0,
            debt_at: now,
            live_until: None,
            serial: 0,
            fallback: BTreeSet::new(),
            blocked: BTreeSet::new(),
            waiting_source: None,
            index_wait: BTreeMap::new(),
        }
    }
    fn replenish(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.debt_at).as_nanos();
        let credit = (elapsed.saturating_mul(u128::from(RATE)) / 1_000_000_000)
            .min(u128::from(u64::MAX)) as u64;
        self.debt = self.debt.saturating_sub(credit);
        self.debt_at = now;
    }
    fn due(&self, now: Instant) -> Instant {
        let nanos = u128::from(self.debt)
            .saturating_mul(1_000_000_000)
            .div_ceil(u128::from(RATE));
        let debt = now + Duration::from_nanos(nanos.min(u128::from(u64::MAX)) as u64);
        self.live_until.map_or(debt, |live| live.max(debt))
    }
    fn all_unavailable(&self) -> bool {
        !self.sessions.is_empty()
            && self
                .sessions
                .values()
                .all(|(_, capability)| *capability == Capability::Unavailable)
    }
}
#[derive(Default)]
pub(super) struct Book {
    rooms: Mutex<BTreeMap<RoomId, Room>>,
    wakes: Mutex<BTreeMap<RoomId, Arc<tokio::sync::Notify>>>,
    serial: std::sync::atomic::AtomicU64,
}
impl Book {
    pub(super) fn wake(&self, room: RoomId) -> Arc<tokio::sync::Notify> {
        self.wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room)
            .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
            .clone()
    }
    pub(super) fn register(&self, room: RoomId, peer: AccountId, now: Instant) -> u64 {
        let id = self
            .serial
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .checked_add(1)
            .expect("history session id exhausted");
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room)
            .or_insert_with(|| Room::new(now))
            .sessions
            .insert(id, (peer, Capability::Unknown));
        self.wake(room).notify_waiters();
        id
    }
    pub(super) fn unregister(&self, room: RoomId, id: u64) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.sessions.remove(&id);
            room.blocked.remove(&id);
            room.index_wait.remove(&id);
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
            {
                room.selected = None;
                room.held = None;
            }
            if room.all_unavailable() {
                room.fallback.extend(room.topics.keys().copied());
            }
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    /// Selects `channel` for ranged history. Only tests select while
    /// [`ACTIVATED`] is off: no production path asks for a range yet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn select(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        priority: u8,
    ) -> Result<bool, ScopedSyncError> {
        let room_id = room;
        let topic = derive_room_scope_id(&authoring::channel_scope(room, channel))?;
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(room)
            .or_insert_with(|| Room::new(Instant::now()));
        if !room.topics.contains_key(&topic) && room.topics.len() >= MAX_TOPICS {
            return Ok(false);
        }
        room.serial = room
            .serial
            .checked_add(1)
            .expect("history topic serial exhausted");
        room.ranged.insert(topic);
        room.topics.insert(
            topic,
            Topic {
                channel,
                priority,
                serial: room.serial,
            },
        );
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    pub(super) fn cancel(&self, room: RoomId) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.selected = None;
            room.held = None;
            room.topics.clear();
            room.ranged.clear();
            room.fallback.clear();
            room.waiting_source = None;
            room.blocked.clear();
            room.index_wait.clear();
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    pub(super) fn live(&self, room: RoomId, now: Instant) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.live_until = Some(now + Duration::from_secs(1));
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    pub(super) fn next_due(&self, room: RoomId, id: u64, now: Instant) -> Option<Instant> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&room)?;
        room.replenish(now);
        if room.blocked.contains(&id) || room.index_wait.contains_key(&id) {
            return None;
        }
        if room.held.is_some()
            && room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
        {
            if room.waiting_source.is_some() {
                return None;
            }
            return Some(room.live_until.map_or(now, |live| live.max(now)));
        }
        if let Some(selected) = &room.selected {
            return (selected.session == id).then(|| {
                selected
                    .retry_due
                    .max(room.live_until.unwrap_or(now))
                    .max(room.due(now))
            });
        }
        if room.topics.is_empty() || room.sessions.get(&id)?.1 == Capability::Unavailable {
            return None;
        }
        Some(room.due(now))
    }
    /// Only successful WriterQueue ownership records a nonce/cursor/phase.
    pub(super) fn request(
        &self,
        app: &HubApp,
        room_id: RoomId,
        id: u64,
        queue: &WriterQueue,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(false);
        };
        room.replenish(now);
        let Some((peer, capability)) = room.sessions.get(&id).copied() else {
            return Ok(false);
        };
        if capability == Capability::Unavailable
            || room.blocked.contains(&id)
            || room.due(now) > now
        {
            return Ok(false);
        }
        if let Some(selected) = room.selected.as_ref() {
            if selected.session != id || room.held.is_some() || selected.retry_due > now {
                return Ok(false);
            }
            if let Err(error) =
                super::index::require_scope_permission_fresh(app.store(), room_id, selected.channel)
            {
                if matches!(error, ScopedRoomError::Pending { .. }) {
                    room.index_wait.insert(id, selected.channel);
                    return Ok(false);
                }
                return Err(error.into());
            }
            let window = app
                .store()
                .room_scoped_history_window(room_id)
                .map_err(ScopedRoomError::from)?;
            let cursor = app
                .store()
                .room_scoped_backfill_cursor(room_id, selected.channel)
                .map_err(ScopedRoomError::from)?;
            let local = app.scoped_room_runtime.local_account_id(app.store())?;
            let state = governance::state(app, room_id)?;
            let from = objects::channel_objects_from(app, room_id, local, selected.channel)?;
            if window != selected.window
                || cursor != selected.cursor
                || !history_readable(&state, local, selected.channel)
                || from.is_none_or(|from| from > selected.since)
            {
                room.selected = None;
                room.held = None;
                room.waiting_source = None;
                return Ok(false);
            }
            let frame = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                    topic: selected.topic,
                    since_ms: selected.since,
                    before: selected.cursor.and_then(|cursor| cursor.before),
                    max_ops: selected.max_ops,
                    ext: RoomScopedHistoryExt {
                        request_nonce: Some(selected.nonce),
                        ..Default::default()
                    },
                }),
            };
            if !queue.enqueue_bulk(frame)? {
                room.blocked.insert(id);
                return Ok(false);
            }
            let selected = room.selected.as_mut().expect("owned request");
            selected.attempts = selected.attempts.saturating_add(1);
            selected.retry_due = now + Duration::from_secs(15);
            return Ok(true);
        }
        let Some((topic, job)) = room
            .topics
            .iter()
            .min_by_key(|(_, job)| (job.priority, job.serial))
        else {
            return Ok(false);
        };
        let (topic, channel) = (*topic, job.channel);
        if let Err(error) =
            super::index::require_scope_permission_fresh(app.store(), room_id, channel)
        {
            if matches!(error, ScopedRoomError::Pending { .. }) {
                room.index_wait.insert(id, channel);
                return Ok(false);
            }
            return Err(error.into());
        }
        let local = app.scoped_room_runtime.local_account_id(app.store())?;
        let state = governance::state(app, room_id)?;
        if !history_readable(&state, local, channel) || !history_readable(&state, peer, channel) {
            room.topics.remove(&topic);
            return Ok(false);
        }
        let window = app
            .store()
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let cursor = app
            .store()
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if cursor.is_some_and(|cursor| cursor.done) {
            room.topics.remove(&topic);
            return Ok(false);
        }
        let Some(entitlement) = objects::channel_objects_from(app, room_id, local, channel)? else {
            room.topics.remove(&topic);
            return Ok(false);
        };
        let since = window.since_ms.max(entitlement);
        let mut nonce = [0; 16];
        OsEntropy
            .fill(&mut nonce)
            .map_err(|_| ScopedSyncError::Protocol("history nonce entropy unavailable"))?;
        if nonce == [0; 16] {
            nonce[0] = 1;
        }
        let selected = Outstanding {
            session: id,
            peer,
            topic,
            channel,
            window,
            cursor,
            since,
            nonce,
            max_ops: PAGE_OPS,
            retry_due: now + Duration::from_secs(15),
            attempts: 1,
        };
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                topic,
                since_ms: since,
                before: cursor.and_then(|cursor| cursor.before),
                max_ops: selected.max_ops,
                ext: RoomScopedHistoryExt {
                    request_nonce: Some(nonce),
                    ..Default::default()
                },
            }),
        };
        if !queue.enqueue_bulk(frame)? {
            room.blocked.insert(id);
            return Ok(false);
        }
        room.selected = Some(selected);
        Ok(true)
    }
    /// An owned bounded canonical page consumes the shared Space byte debt.
    pub(super) fn receive(
        &self,
        room_id: RoomId,
        id: u64,
        page: RoomScopedHistoryPage,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        // The page moves into its frame to be measured and back out: a page
        // can be a full session batch, so it is never copied.
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPage(page),
        };
        let bytes = encode_canonical_body(&frame)?.len() as u64;
        let RoomScopedFrameKind::HistoryPage(page) = frame.kind else {
            unreachable!("the frame was built from a history page");
        };
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(false);
        };
        let Some(selected) = room.selected.as_ref() else {
            return Ok(false);
        };
        if selected.session != id || selected.topic != page.topic {
            return Ok(false);
        }
        if page.ext.request_nonce.is_none() {
            drop(rooms);
            self.unsupported(room_id, id);
            return Ok(false);
        }
        if page.ext.request_nonce != Some(selected.nonce) || room.held.is_some() {
            return Ok(false);
        }
        room.replenish(now);
        room.debt = room.debt.saturating_add(bytes);
        if let Some((_, capability)) = room.sessions.get_mut(&id) {
            *capability = Capability::Bound;
        }
        room.held = Some(page);
        room.waiting_source = None;
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    pub(super) fn take_ready(
        &self,
        room_id: RoomId,
        id: u64,
        now: Instant,
    ) -> Option<(Outstanding, RoomScopedHistoryPage)> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&room_id)?;
        if room.live_until.is_some_and(|live| live > now) {
            return None;
        }
        let selected = room.selected.as_ref()?;
        if selected.session != id {
            return None;
        }
        Some((selected.clone(), room.held.take()?))
    }
    pub(super) fn settled(&self, room_id: RoomId, id: u64, nonce: [u8; 16], complete: bool) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id && selected.nonce == nonce)
            {
                let selected = room.selected.take().expect("matched request");
                room.held = None;
                room.waiting_source = None;
                if complete {
                    room.topics.remove(&selected.topic);
                }
            }
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    pub(super) fn park(
        &self,
        app: &HubApp,
        room_id: RoomId,
        request: &Outstanding,
        page: RoomScopedHistoryPage,
    ) -> Result<(), ScopedSyncError> {
        let revision = app
            .store()
            .room_scoped_revision(room_id)
            .map_err(ScopedRoomError::from)?;
        let authority = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            if room.selected.as_ref().is_some_and(|selected| {
                selected.session == request.session && selected.nonce == request.nonce
            }) {
                room.held = Some(page);
                room.waiting_source = Some((revision, authority));
            }
        }
        Ok(())
    }
    pub(super) fn source_event(
        &self,
        app: &HubApp,
        room_id: RoomId,
    ) -> Result<(), ScopedSyncError> {
        let revision = app
            .store()
            .room_scoped_revision(room_id)
            .map_err(ScopedRoomError::from)?;
        let authority = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        if let Some(room) = rooms.get_mut(&room_id) {
            if room
                .waiting_source
                .is_some_and(|fence| fence != (revision, authority))
            {
                room.waiting_source = None;
                changed = true;
            }
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_waiters();
        }
        Ok(())
    }
    pub(super) fn index_room_ready(&self, app: &HubApp, room_id: RoomId) {
        let candidates = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            rooms
                .get(&room_id)
                .map(|room| {
                    room.index_wait
                        .values()
                        .copied()
                        .chain(
                            room.selected
                                .as_ref()
                                .filter(|_| room.waiting_source.is_some())
                                .map(|selected| selected.channel),
                        )
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default()
        };
        let ready = candidates
            .into_iter()
            .filter(|channel| {
                super::index::require_scope_permission_fresh(app.store(), room_id, *channel).is_ok()
            })
            .collect();
        self.index_ready_event(room_id, &ready);
    }
    pub(super) fn index_ready_event(&self, room_id: RoomId, channels: &BTreeSet<RoomChannelId>) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        if let Some(room) = rooms.get_mut(&room_id) {
            room.index_wait.retain(|_, channel| {
                let touched = channels.contains(channel);
                changed |= touched;
                !touched
            });
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| channels.contains(&selected.channel))
                && room.waiting_source.is_some()
            {
                room.waiting_source = None;
                changed = true;
            }
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_waiters();
        }
    }
    pub(super) fn unblocked(&self, room_id: RoomId, id: u64) {
        if let Some(room) = self
            .rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&room_id)
        {
            room.blocked.remove(&id);
        }
    }
    pub(super) fn unsupported(&self, room_id: RoomId, id: u64) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            if let Some((_, capability)) = room.sessions.get_mut(&id) {
                *capability = Capability::Unavailable;
            }
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
            {
                room.selected = None;
                room.held = None;
            }
            if room.all_unavailable() {
                room.fallback.extend(room.topics.keys().copied());
            }
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    pub(super) fn fallback(&self, room_id: RoomId) -> Vec<RoomScopeId> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Vec::new();
        };
        if !room.all_unavailable() {
            return Vec::new();
        }
        let topics = std::mem::take(&mut room.fallback)
            .into_iter()
            .collect::<Vec<_>>();
        for topic in &topics {
            room.topics.remove(topic);
        }
        topics
    }
    pub(super) fn ranged_topic(&self, room_id: RoomId, topic: RoomScopeId) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_some_and(|room| {
                room.ranged.contains(&topic)
                    && room
                        .sessions
                        .values()
                        .any(|(_, capability)| *capability != Capability::Unavailable)
            })
    }
}

/// Request matching has no effect on signature, author, anchor or object
/// entitlement admission. Validate the current selector before that path.
pub(super) fn validate_page(
    app: &HubApp,
    room: RoomId,
    request: &Outstanding,
    page: &RoomScopedHistoryPage,
    now_ms: u64,
) -> Result<hub_store::RoomScopedHistoryAdmissionContext, ScopedSyncError> {
    if request.topic != page.topic
        || page.ext.request_nonce != Some(request.nonce)
        || page.operations.len() > usize::from(request.max_ops)
    {
        return Err(ScopedSyncError::Protocol("stale or unmatched history page"));
    }
    if app
        .store()
        .room_scoped_history_window(room)
        .map_err(ScopedRoomError::from)?
        != request.window
        || app
            .store()
            .room_scoped_backfill_cursor(room, request.channel)
            .map_err(ScopedRoomError::from)?
            != request.cursor
    {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    super::index::require_scope_permission_fresh(app.store(), room, request.channel)?;
    let local = app.scoped_room_runtime.local_account_id(app.store())?;
    let state = governance::state(app, room)?;
    if !history_readable(&state, local, request.channel)
        || !history_readable(&state, request.peer, request.channel)
    {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    let Some(from) = objects::channel_objects_from(app, room, local, request.channel)? else {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    };
    if from > request.since {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    let mut previous = request.cursor.and_then(|cursor| cursor.before);
    let mut seen = BTreeSet::new();
    let mut chains = BTreeSet::new();
    for operation in page.operations.as_slice() {
        operation
            .validate_integrity()
            .map_err(|_| ScopedSyncError::Protocol("history ORIGINAL integrity failure"))?;
        let body = &operation.unsigned.id_body;
        let chain = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: body.scope,
                account_id: body.author_account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
        )?;
        chains.insert(chain);
        if chains.len() > 8 {
            return Err(ScopedSyncError::Protocol(
                "history page exceeds existing chain/floor contract",
            ));
        }
        let position = (
            body.created_at_ms.min(now_ms),
            operation.unsigned.operation_id,
        );
        if body.scope.room_id != room
            || body.scope.kind != RoomScopeKind::WRITER_LANE
            || body.scope.channel_id != Some(request.channel)
            || body.scope.subject_account_id != Some(body.author_account_id)
            || position.0 < request.since
            || previous.is_some_and(|before| position >= before)
            || !seen.insert(operation.unsigned.operation_id)
        {
            return Err(ScopedSyncError::Protocol(
                "history page order/window/scope violation",
            ));
        }
        let scope = derive_room_scope_id(&body.scope)?;
        if let Some(stored) = app
            .store()
            .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
            .map_err(ScopedRoomError::from)?
        {
            if stored != *operation {
                return Err(ScopedSyncError::Protocol(
                    "history duplicate differs from signed ORIGINAL",
                ));
            }
        }
        previous = Some(position);
    }
    if page.next.is_some() && (page.operations.is_empty() || page.next != previous) {
        return Err(ScopedSyncError::Protocol(
            "history continuation does not advance exactly",
        ));
    }
    if page.next.is_some() && !page.floors.is_empty() {
        return Err(ScopedSyncError::Protocol(
            "nonterminal history page claims final floors",
        ));
    }
    let mut entitlement = objects::ObjectEntitlement::new(local);
    let mut allowed = BTreeMap::new();
    for operation in page.operations.as_slice() {
        if operation.unsigned.id_body.operation_kind
            == hub_core::room_operation::RoomOperationKind::MESSAGE
        {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(operation)
                    .map_err(|_| ScopedSyncError::Protocol("history publication body invalid"))?;
            if entitlement.sends(app, room, operation)? {
                let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
                    &publication.commitment,
                )?;
                allowed.insert(digest, publication.commitment);
            }
        }
    }
    let mut supplied = BTreeSet::new();
    for object in page.objects.as_slice() {
        let digest =
            hub_core::channel_object::derive_channel_object_commitment_digest(&object.commitment)?;
        if allowed.get(&digest) != Some(&object.commitment) || !supplied.insert(digest) {
            return Err(ScopedSyncError::Protocol(
                "history object lacks exact current entitled publication",
            ));
        }
    }
    for digest in allowed.keys() {
        if !supplied.contains(digest)
            && !app
                .store()
                .room_scoped_object_exists(*digest)
                .map_err(ScopedRoomError::from)?
        {
            return Err(ScopedRoomError::Pending { missing: 1 }.into());
        }
    }
    Ok(hub_store::RoomScopedHistoryAdmissionContext {
        room,
        channel: request.channel,
        window: request.window,
        expected_cursor: request.cursor,
        next: RoomScopedBackfillCursor {
            before: page.next,
            done: page.next.is_none(),
        },
        expected_room_revision: app
            .store()
            .room_scoped_revision(room)
            .map_err(ScopedRoomError::from)?,
        requested_since: request.since,
        required_operations: page
            .operations
            .as_slice()
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect(),
        required_scopes: page
            .operations
            .as_slice()
            .iter()
            .map(|operation| {
                derive_room_scope_id(&operation.unsigned.id_body.scope)
                    .map(|scope| (operation.unsigned.operation_id, scope))
            })
            .collect::<Result<_, _>>()?,
        final_floors: page.floors.as_slice().to_vec(),
    })
}
