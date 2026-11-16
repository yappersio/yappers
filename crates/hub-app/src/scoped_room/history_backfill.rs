//! Matched ranged history (P-RANGED-HISTORY, the join history window): a
//! device that joined a Space with a window of 7 or 30 days holds each
//! channel's writer chains from a seed at or below the window's start
//! instead of from their first operation.
//!
//! ## Seeds
//!
//! A chain's seed is an operation carrying an anchor (an `ANCHORED`, or an
//! `OPENED` naming one), or the chain's first: every position above it is
//! judged under the anchor in force there, exactly as on a device holding the
//! whole chain, so verdicts never depend on how much history a device holds.
//! Writers anchor again at least daily, so a seed lies at most about a day
//! below the window's start. A seed's floor comes from its signed body alone:
//! no unsigned tuple a peer sends ever makes one.
//!
//! ## Pages
//!
//! One request per Space is outstanding at a time (this module's [`Book`]),
//! bound by a nonce to the window and cursor it was asked under. A page
//! carries runs of whole chain links: the run its cursor stopped in, then
//! runs of at most eight more chains, each starting at its seed and named in
//! the page's `floors`. The page is checked whole ([`validate_page`]) and
//! lands whole or not at all: a cold chain's floor, a run below a floor, the
//! operations above and the cursor commit together. What this device cannot
//! link (a run starting above its tip) is left to ordinary repair or to a
//! later page.
//!
//! ## Below a floor
//!
//! A chain held from a floor fills upward below it, page by page, as its
//! lower segment (`hub_store::RoomScopedLowerSegment`): a seeded run below
//! the floor starts the segment, the next page goes on from its top, which
//! is the cursor, and the segment merges with the floor once it reaches the
//! floor's previous operation. A run may go on along another branch from a
//! held position within the segment, as a peer holding a fork serves it.
//! Nothing but a matched page's validated runs fills a lower segment
//! (`super::index`): a fork arriving otherwise waits.
//!
//! A run below a floor this device cannot link -- a seed off the segment (a
//! gap above its top, or a start below it), a run resting on nothing held,
//! a run reaching the floor's position off the floor's own link -- is no
//! peer's fault: it ends its page there, and the cursor moves back to the
//! segment's top, so the next request asks upward from it. A page that
//! would leave the cursor where it was gives its session up for ranged
//! history, never closing the session. A pass to the start that finishes
//! with a floor left goes round again, a bounded number of laps
//! ([`Book::finished_pass`]).
//!
//! ## Sources run out
//!
//! A pass whose laps ran out with a floor still left found no source holding
//! more: its cursor stays done, so ordinary sync serves the channel as usual,
//! but the channel is not complete. A session of a peer that served none of
//! those laps opens one more round for it alone, a bounded number of rounds
//! ([`Book::register`], [`Book::rearm`]); the peers that did serve one are
//! not asked again. A walk from the start ([`Book::mirror_walk`]) finds such
//! channels again from their floors, so a restart or a mirroring change
//! forgets none of them.
//!
//! A window's pass ends the same way when its last page leaves a chain held
//! from a floor created after the window's start: an honest peer holding
//! less than the window (its own shorter one) ends its chains there, and so
//! can any peer that chooses to. The channel's backfill is then not
//! complete: the peer that served it counts as tried, and a session of
//! another peer gets a round from the window's start, within the same
//! [`MAX_ROUNDS`] ([`Book::finished_pass`]). A window's pass goes no laps:
//! the peer that served it would serve the same pages again.
//!
//! ## Live traffic first, within a bound
//!
//! Each live admission holds history back for a second
//! ([`Book::live`]), but a steady stream holds it back for at most
//! [`LIVE_DEFER_MAX`] at a time: then history gets at least a second of its
//! own before live traffic holds it back again, so a busy Space's backfill
//! always goes on.
//!
//! ## Lanes and ordinary sync
//!
//! While a windowed Space's channel backfills, ordinary pulls ask its topic
//! for governance and objects only, and a gap of a chain this device holds
//! nothing of waits for its seed instead of being repaired from the chain's
//! start ([`Book::lane_source`]). When no session can serve pages, the
//! channel falls back to ordinary full-history pulls.
//!
//! ## Passes to the start
//!
//! While this device mirrors a windowed Space
//! (`super::ScopedRoomUseCases::is_mirrored`), each channel is asked for
//! from its start instead of the window's, under the same pages, budget and
//! checks, and its cursor is marked as that pass's (`full`). The window's
//! own cursor counts as no cursor for it, so turning the mirror on widens at
//! once; turning it off counts the mirror's cursor as done, which stops
//! further pages and keeps what is held, and turning it on again resumes
//! where the pass stopped. A Space whose window widened to `All` is served
//! by ordinary sync, which never asks below a floor: its channels holding a
//! window's cursor run the same pass to the start, mirrored or not, the
//! window change having restarted their cursors as such
//! (`hub_store::Store::put_room_scoped_history_window`). Both walk the
//! Space's readable channels a bounded batch at a time
//! ([`Book::mirror_walk`]), from a position kept until its selection is
//! cancelled.
use super::{
    ScopedRoomError, authoring, governance, index, objects,
    sync::{ScopedSyncError, WriterQueue},
};
use crate::HubApp;
use hub_core::{
    channel_publication::ChannelPublicationKind,
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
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

pub(super) const ACTIVATED: bool = true;
/// Whether this device backfills `room`'s channels to their start under
/// `window`: while it mirrors the Space, whatever its window, and under
/// `All`, whose pass fills what an earlier window left below its floors.
pub(super) fn to_start(app: &Arc<HubApp>, room: RoomId, window: RoomScopedHistoryWindow) -> bool {
    !window.windowed() || app.scoped_rooms().is_mirrored(room)
}
/// Whether `cursor` ends its channel's backfill for the pass `full` names:
/// a mirror's once its own cursor is done; the window's once either cursor
/// is, a mirror's pass covering every window.
fn finished(cursor: RoomScopedBackfillCursor, full: bool) -> bool {
    if full {
        cursor.full && cursor.done
    } else {
        cursor.done || cursor.full
    }
}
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
/// How many more laps a channel's pass to the start goes when it finishes
/// with a chain still held from a floor, and the byte debt the first one
/// waits behind, doubling with each lap.
const MAX_LAPS: u8 = 3;
const LAP_DEBT: u64 = RATE * 30;
/// The index and floor rows the check after a pass reads at most.
const LAP_CHECK_WORK: usize = 16_384;
/// How many more rounds a channel whose laps ran out with a floor left gets,
/// each for one peer that served none of them, until the window or mirroring
/// changes.
const MAX_ROUNDS: u8 = 2;
/// How many channels whose pass is done one step of a walk from the start
/// checks for a floor left ([`index::channel_floored`]).
const RECHECK_CHANNELS: usize = 8;
/// How long one live admission holds history back, and the most a steady
/// stream of them does before history gets a turn.
const LIVE_QUIET: Duration = Duration::from_secs(1);
const LIVE_DEFER_MAX: Duration = Duration::from_secs(3);
/// How long a page that cannot land yet waits for its sources before it is
/// tried again, and how long it may keep failing before its session is
/// given up for ranged history and another one, or the full-history
/// fallback, takes over.
const PARK_RETRY: Duration = Duration::from_secs(30);
/// M7: how many times one session is asked for the same page, 15 seconds
/// apart, before its peer counts as serving this Space no ranged history and
/// another session, or the full-history fallback, takes the request over.
const MAX_UNANSWERED: u8 = 4;
/// S9: how long a session stays marked unable to serve one channel's ranged
/// history before it may be asked again.
const CHANNEL_UNAVAILABLE_FOR: Duration = Duration::from_secs(300);
const PARK_GIVE_UP: Duration = Duration::from_secs(120);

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
    /// Whether it belongs to a mirror's pass to each chain's start.
    pub(super) full: bool,
    retry_due: Instant,
    attempts: u8,
    /// When its page first failed to land, while it keeps failing.
    parked_since: Option<Instant>,
}
impl Outstanding {
    /// The position its pass goes on from: its cursor's, when the cursor
    /// belongs to the same pass, else the channel's start.
    pub(super) fn before(&self) -> Option<(u64, RoomOperationId)> {
        self.cursor
            .filter(|cursor| cursor.full == self.full)
            .and_then(|cursor| cursor.before)
    }
}
struct Topic {
    channel: RoomChannelId,
    priority: u8,
    serial: u64,
    /// The one session a round for a new source asks it of ([`Book::rearm`]);
    /// `None` for any.
    session: Option<u64>,
}
impl Topic {
    fn serves(&self, id: u64) -> bool {
        self.session.is_none_or(|session| session == id)
    }
}
/// The peers that served a channel's pass to the start that finished with a
/// floor left, and the rounds it went for new sources.
#[derive(Default)]
struct Sources {
    tried: BTreeSet<AccountId>,
    rounds: u8,
}
/// A page as its session read it, with the operations the read left out as
/// unknown to this build (P-FORWARD-COMPAT), which its cursor goes on past.
pub(super) struct HeldPage {
    pub(super) page: RoomScopedHistoryPage,
    pub(super) not_understood: Vec<RoomOperationId>,
}
struct Room {
    sessions: BTreeMap<u64, (AccountId, Capability)>,
    topics: BTreeMap<RoomScopeId, Topic>,
    selected: Option<Outstanding>,
    held: Option<HeldPage>,
    debt: u64,
    debt_at: Instant,
    live_until: Option<Instant>,
    /// When the stream of live admissions holding history back now began.
    live_since: Option<Instant>,
    serial: u64,
    fallback: BTreeSet<RoomScopeId>,
    /// Topics handed to ordinary full-history pulls once no session could
    /// serve them pages, until the window changes.
    fell_back: BTreeSet<RoomScopeId>,
    /// M8: each session that serves one channel no ranged history -- its
    /// pages stalled, never landed or were never answered -- with that
    /// channel and when it was given up; S9: the mark expires, so the session
    /// serves the channel again later. The session goes on serving the
    /// Space's other channels meanwhile.
    unavailable: BTreeMap<(u64, RoomChannelId), Instant>,
    blocked: BTreeSet<u64>,
    /// A parked page's source fence, and when it is tried again regardless.
    waiting_source: Option<((u64, u64), Instant)>,
    index_wait: BTreeMap<u64, RoomChannelId>,
    /// A mirror's walk of the Space's channels ([`Book::mirror_walk`]): the
    /// last one it inspected, and when it goes on; `None` once it passed the
    /// last or nothing is mirrored.
    walk_after: Option<RoomChannelId>,
    walk_due: Option<Instant>,
    /// Counts [`Book::cancel`]s, so a walk read before one never lands.
    generation: u64,
    /// The laps each channel's pass to the start went round again since
    /// the last [`Book::cancel`] ([`Book::finished_pass`]).
    laps: BTreeMap<RoomChannelId, u8>,
    /// Since the last [`Book::cancel`], each channel whose pass finished
    /// with a floor left: who served it, and its rounds for new sources.
    sources: BTreeMap<RoomChannelId, Sources>,
    /// The channels whose laps ran out with a floor left, each with the
    /// session of a new source a round waits to be opened for
    /// ([`Book::rearm`]).
    rearm: BTreeMap<RoomChannelId, u64>,
    /// The walk from the start checks the channels whose pass is done for a
    /// floor left: the first walk, and the first after each [`Book::cancel`].
    recheck: bool,
}
impl Room {
    fn new(now: Instant) -> Self {
        Self {
            sessions: BTreeMap::new(),
            topics: BTreeMap::new(),
            selected: None,
            held: None,
            debt: 0,
            debt_at: now,
            live_until: None,
            live_since: None,
            serial: 0,
            fallback: BTreeSet::new(),
            fell_back: BTreeSet::new(),
            unavailable: BTreeMap::new(),
            blocked: BTreeSet::new(),
            waiting_source: None,
            index_wait: BTreeMap::new(),
            walk_after: None,
            walk_due: Some(now),
            generation: 0,
            laps: BTreeMap::new(),
            sources: BTreeMap::new(),
            rearm: BTreeMap::new(),
            recheck: true,
        }
    }
    /// Notes that `channel`'s laps ran out with a floor left, and asks a
    /// round of the first session whose peer served none of them, while
    /// rounds are left.
    fn ran_out(&mut self, channel: RoomChannelId) {
        let (rounds, tried) = self
            .sources
            .get(&channel)
            .map(|sources| (sources.rounds, sources.tried.clone()))
            .unwrap_or_default();
        if rounds >= MAX_ROUNDS || self.rearm.contains_key(&channel) {
            return;
        }
        if let Some(id) = self
            .sessions
            .iter()
            .find(|(id, (peer, capability))| {
                *capability != Capability::Unavailable
                    && !self.channel_marked_unavailable(**id, channel, Instant::now())
                    && !tried.contains(peer)
            })
            .map(|(id, _)| *id)
        {
            self.rearm.insert(channel, id);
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
    /// M8/S9: whether session `id`'s mark against serving `channel` is still
    /// live; an expired one is ignored.
    fn channel_marked_unavailable(&self, id: u64, channel: RoomChannelId, now: Instant) -> bool {
        self.unavailable
            .get(&(id, channel))
            .is_some_and(|given_up| {
                now.saturating_duration_since(*given_up) < CHANNEL_UNAVAILABLE_FOR
            })
    }
    /// M8/S9: whether session `id` may serve `channel` pages.
    fn serves_channel(&self, id: u64, channel: RoomChannelId, now: Instant) -> bool {
        self.sessions
            .get(&id)
            .is_some_and(|(_, capability)| *capability != Capability::Unavailable)
            && !self.channel_marked_unavailable(id, channel, now)
    }
    /// M8/S9: whether no session may serve `channel` pages.
    fn channel_unavailable(&self, channel: RoomChannelId, now: Instant) -> bool {
        !self.sessions.is_empty()
            && self
                .sessions
                .keys()
                .all(|id| !self.serves_channel(*id, channel, now))
    }
    /// M8/S9: see [`Book::unsupported_channel`].
    fn give_up_channel(
        &mut self,
        id: u64,
        channel: RoomChannelId,
        topic: RoomScopeId,
        now: Instant,
    ) {
        self.unavailable.insert((id, channel), now);
        if self
            .selected
            .as_ref()
            .is_some_and(|selected| selected.session == id && selected.channel == channel)
        {
            self.selected = None;
            self.held = None;
            self.waiting_source = None;
        }
        if self.channel_unavailable(channel, now) {
            self.fallback.insert(topic);
        }
    }
    fn all_unavailable(&self) -> bool {
        !self.sessions.is_empty()
            && self
                .sessions
                .values()
                .all(|(_, capability)| *capability == Capability::Unavailable)
    }
}

/// Where a channel's writer lanes come from on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaneSource {
    /// Ordinary sync, from each chain's start: a Space without a window, or
    /// a channel no session can serve pages of.
    Ordinary,
    /// Ranged history; `outstanding` while the channel's backfill runs.
    Ranged { outstanding: bool },
}

#[derive(Default)]
pub(super) struct Book {
    rooms: Mutex<BTreeMap<RoomId, Room>>,
    wakes: Mutex<BTreeMap<RoomId, Arc<tokio::sync::Notify>>>,
    serial: std::sync::atomic::AtomicU64,
}
impl Book {
    /// Diagnostic reads only: never selects a topic, advances a cursor or wakes work.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn trace_state(
        &self,
        app: &HubApp,
        room_id: RoomId,
        channel: Option<RoomChannelId>,
        stage: &'static str,
    ) {
        if !crate::swarm_hooks::sync_trace_enabled() {
            return;
        }
        let now = Instant::now();
        // Copy only bounded metadata. Release the Book guard before Store reads,
        // formatting or logging, so diagnostics introduce no new lock ordering.
        let (channel, snapshot) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms.get(&room_id);
            let channel =
                channel.or_else(|| room?.selected.as_ref().map(|selected| selected.channel));
            let snapshot = room.map(|room| {
                (
                    room.selected.clone(),
                    room.held.is_some(),
                    room.sessions.clone(),
                    room.topics
                        .iter()
                        .map(|(topic, state)| (*topic, state.channel, state.priority))
                        .collect::<Vec<_>>(),
                    room.blocked.clone(),
                    room.index_wait.clone(),
                    room.waiting_source,
                    room.debt,
                    room.live_until,
                    room.fallback.clone(),
                    room.fell_back.clone(),
                )
            });
            (channel, snapshot)
        };
        let window = app.store().room_scoped_history_window(room_id);
        let cursor =
            channel.map(|channel| app.store().room_scoped_backfill_cursor(room_id, channel));
        let state = snapshot.map(|(selected, held, sessions, topics, blocked, index_wait, waiting_source, debt, live_until, fallback, fell_back)| {
            let sessions: Vec<_> = sessions.into_iter().map(|(id, (peer, capability))| {
                let capability = match capability { Capability::Unknown => "unknown", Capability::Bound => "bound", Capability::Unavailable => "unavailable" };
                (id, crate::swarm_hooks::sync_trace_hex(peer.as_bytes()), capability)
            }).collect();
            let topics: Vec<_> = topics.into_iter().map(|(topic, channel, priority)| (crate::swarm_hooks::sync_trace_hex(topic.as_bytes()), crate::swarm_hooks::sync_trace_hex(channel.as_bytes()), priority)).collect();
            let selected_channel = selected.as_ref().map(|selected| selected.channel);
            let selected = selected.map(|selected| format!(
                "session={} peer={} channel={} nonce={:?} since={} window={:?} cursor={:?} attempts={} retry_ms={} parked_ms={:?}",
                selected.session,
                crate::swarm_hooks::sync_trace_hex(selected.peer.as_bytes()),
                crate::swarm_hooks::sync_trace_hex(selected.channel.as_bytes()),
                selected.nonce, selected.since, selected.window, selected.cursor, selected.attempts,
                selected.retry_due.saturating_duration_since(now).as_millis(),
                selected.parked_since.map(|at| now.saturating_duration_since(at).as_millis()),
            ));
            (
                (selected, selected_channel, held, topics, sessions),
                (blocked, index_wait, waiting_source),
                (debt, live_until.map(|at| at.saturating_duration_since(now).as_millis()), fallback, fell_back),
            )
        });
        super::sync_trace::state(Some(room_id), channel, stage, &(window, cursor, state));
    }

    pub(super) fn wake(&self, room: RoomId) -> Arc<tokio::sync::Notify> {
        self.wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room)
            .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
            .clone()
    }
    /// A new session of `peer` in `room`. A peer that served none of the
    /// laps of a channel whose laps ran out with a floor left gets a round
    /// of it ([`Self::rearm`]), while rounds are left.
    pub(super) fn register(&self, room: RoomId, peer: AccountId, now: Instant) -> u64 {
        let id = self
            .serial
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .checked_add(1)
            .expect("history session id exhausted");
        {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms.entry(room).or_insert_with(|| Room::new(now));
            room.sessions.insert(id, (peer, Capability::Unknown));
            let ran_out: Vec<_> = room
                .sources
                .iter()
                .filter(|(channel, sources)| {
                    room.laps.get(*channel).is_some_and(|lap| *lap >= MAX_LAPS)
                        && sources.rounds < MAX_ROUNDS
                        && !sources.tried.contains(&peer)
                        && !room.rearm.contains_key(*channel)
                })
                .map(|(channel, _)| *channel)
                .collect();
            for channel in ran_out {
                room.rearm.insert(channel, id);
            }
        }
        self.wake(room).notify_waiters();
        id
    }
    pub(super) fn unregister(&self, room: RoomId, id: u64) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.sessions.remove(&id);
            room.unavailable.retain(|(session, _), _| *session != id);
            room.blocked.remove(&id);
            room.index_wait.remove(&id);
            // A round left by its session goes on with any.
            room.rearm.retain(|_, session| *session != id);
            for topic in room.topics.values_mut() {
                if topic.session == Some(id) {
                    topic.session = None;
                }
            }
            if room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
            {
                room.selected = None;
                room.held = None;
                room.waiting_source = None;
            }
            if room.all_unavailable() {
                room.fallback.extend(room.topics.keys().copied());
            }
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    /// Selects `channel` for ranged history, first by `priority`, then by
    /// when it was selected; `false` when [`MAX_TOPICS`] others wait.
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
        // A round for one session stays that session's.
        let session = room.topics.get(&topic).and_then(|topic| topic.session);
        room.topics.insert(
            topic,
            Topic {
                channel,
                priority,
                serial: room.serial,
                session,
            },
        );
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    /// Where `topic`'s writer lanes come from on this device. A channel of a
    /// windowed Space whose backfill is not done is selected here, when
    /// first asked about, unless no session can serve its pages. A channel
    /// of an `All` Space whose pass to the start is not done is selected
    /// too, its lanes staying ordinary sync's.
    pub(super) fn lane_source(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        topic: RoomScopeId,
    ) -> Result<LaneSource, ScopedSyncError> {
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(room) = rooms.get(&room_id) {
                if room.all_unavailable() || room.fell_back.contains(&topic) {
                    return Ok(LaneSource::Ordinary);
                }
                if window.windowed() && room.topics.contains_key(&topic) {
                    return Ok(LaneSource::Ranged { outstanding: true });
                }
            }
        }
        if !window.windowed()
            && !store
                .room_scoped_backfill_cursors_held(room_id)
                .map_err(ScopedRoomError::from)?
        {
            return Ok(LaneSource::Ordinary);
        }
        let Some(channel) = store
            .room_scoped_known_scope(room_id, topic)
            .map_err(ScopedRoomError::from)?
            .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
            .and_then(|scope| scope.channel_id)
        else {
            return Ok(LaneSource::Ordinary);
        };
        let full = to_start(app, room_id, window);
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if !window.windowed() {
            // Under `All`, ordinary sync holds every chain from its tip up
            // and repairs every gap above a floor while a pass a window's
            // cursor left fills below the floors beside it.
            if cursor.is_some_and(|cursor| !finished(cursor, full)) {
                let _selected = self.select(room_id, channel, 1)?;
            }
            return Ok(LaneSource::Ordinary);
        }
        if cursor.is_some_and(|cursor| finished(cursor, full)) {
            return Ok(LaneSource::Ranged { outstanding: false });
        }
        // A channel past the selection bound still waits for its turn.
        let _selected = self.select(room_id, channel, 1)?;
        Ok(LaneSource::Ranged { outstanding: true })
    }
    /// Whether a lane gap at a chain of `scope` (`device`, `generation`)
    /// waits for its channel's backfill rather than an ordinary repair: the
    /// backfill runs and this device holds nothing of the chain, which a
    /// repair would ask for from its start, past the window.
    pub(super) fn holds_cold(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        scope: &RoomScopeIdBody,
        device: DeviceId,
        generation: u32,
    ) -> Result<bool, ScopedSyncError> {
        if scope.kind != RoomScopeKind::WRITER_LANE {
            return Ok(false);
        }
        let Some(channel) = scope.channel_id else {
            return Ok(false);
        };
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
        if self.lane_source(app, room_id, topic)? != (LaneSource::Ranged { outstanding: true }) {
            return Ok(false);
        }
        let lane = derive_room_scope_id(scope)?;
        let store = app.store();
        let floor = store
            .room_scoped_lane_floor(lane, device, generation)
            .map_err(ScopedRoomError::from)?;
        let tip = if floor.is_none() {
            index::lane_chain_tip(store, lane, device, generation)?
        } else {
            None
        };
        let held = floor.is_none() && tip.is_none();
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::sync_trace_enabled() {
            super::sync_trace::state(
                Some(room_id),
                Some(channel),
                "history_cold_decision",
                &(
                    crate::swarm_hooks::sync_trace_hex(lane.as_bytes()),
                    crate::swarm_hooks::sync_trace_hex(device.as_bytes()),
                    generation,
                    &floor,
                    &tip,
                    held,
                ),
            );
        }
        Ok(held)
    }
    pub(super) fn cancel(&self, room: RoomId) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            room.selected = None;
            room.held = None;
            room.topics.clear();
            room.fallback.clear();
            room.fell_back.clear();
            room.unavailable.clear();
            room.waiting_source = None;
            room.blocked.clear();
            room.index_wait.clear();
            room.walk_after = None;
            room.walk_due = Some(Instant::now());
            room.generation = room.generation.wrapping_add(1);
            room.laps.clear();
            room.sources.clear();
            room.rearm.clear();
            room.recheck = true;
        }
        drop(rooms);
        self.wake(room).notify_waiters();
    }
    /// A live admission in `room`: history waits [`LIVE_QUIET`] behind it,
    /// but a stream of them that began [`LIVE_DEFER_MAX`] ago holds history
    /// back no further. Once history had a quiet second, whether it took it
    /// or had nothing to do, the next admission begins a new stream.
    pub(super) fn live(&self, room: RoomId, now: Instant) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room) {
            if room
                .live_until
                .is_none_or(|until| now.saturating_duration_since(until) >= LIVE_QUIET)
            {
                room.live_since = Some(now);
            }
            let since = *room.live_since.get_or_insert(now);
            room.live_until = Some((now + LIVE_QUIET).min(since + LIVE_DEFER_MAX));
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
        // A round for this session waits to be opened.
        if room.rearm.values().any(|session| *session == id) {
            return Some(now);
        }
        if room.held.is_some()
            && room
                .selected
                .as_ref()
                .is_some_and(|selected| selected.session == id)
        {
            let ready = room.waiting_source.map_or(now, |(_, retry)| retry.max(now));
            return Some(room.live_until.map_or(ready, |live| live.max(ready)));
        }
        if let Some(selected) = &room.selected {
            return (selected.session == id).then(|| {
                selected
                    .retry_due
                    .max(room.live_until.unwrap_or(now))
                    .max(room.due(now))
            });
        }
        if room.sessions.get(&id)?.1 == Capability::Unavailable {
            return None;
        }
        if room.topics.is_empty() {
            // A mirror's walk going on, or a first look whether one is due.
            return room.walk_due;
        }
        // Every channel selected waits for another session's round, or this
        // session serves it no pages.
        if !room.topics.values().any(|topic| {
            topic.serves(id) && !room.channel_marked_unavailable(id, topic.channel, Instant::now())
        }) {
            return None;
        }
        Some(room.due(now))
    }
    /// Only successful WriterQueue ownership records a nonce/cursor/phase.
    pub(super) fn request(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        id: u64,
        queue: &WriterQueue,
        now: Instant,
    ) -> Result<bool, ScopedSyncError> {
        let window = app
            .store()
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let full = to_start(app, room_id, window);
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
            // M7: a peer that never answers keeps no request of the channel.
            if selected.attempts >= MAX_UNANSWERED {
                let (channel, topic) = (selected.channel, selected.topic);
                room.give_up_channel(id, channel, topic, now);
                drop(rooms);
                self.wake(room_id).notify_waiters();
                return Ok(false);
            }
            if let Err(error) =
                super::index::require_scope_permission_fresh(app.store(), room_id, selected.channel)
            {
                if matches!(error, ScopedRoomError::Pending { .. }) {
                    room.index_wait.insert(id, selected.channel);
                    #[cfg(feature = "swarm-hooks")]
                    {
                        let channel = selected.channel;
                        let nonce = selected.nonce;
                        drop(rooms);
                        super::sync_trace::state(
                            Some(room_id),
                            Some(channel),
                            "history_request_index_wait",
                            &(id, nonce, &error),
                        );
                    }
                    return Ok(false);
                }
                return Err(error.into());
            }
            let cursor = app
                .store()
                .room_scoped_backfill_cursor(room_id, selected.channel)
                .map_err(ScopedRoomError::from)?;
            let local = app.scoped_room_runtime.local_account_id(app.store())?;
            let state = governance::state(app, room_id)?;
            let from = objects::channel_objects_from(app, room_id, local, selected.channel)?;
            if window != selected.window
                || cursor != selected.cursor
                || full != selected.full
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
                    before: selected.before(),
                    max_ops: selected.max_ops,
                    ext: RoomScopedHistoryExt {
                        request_nonce: Some(selected.nonce),
                        order: Some(2),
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
            .filter(|(_, job)| {
                job.serves(id) && !room.channel_marked_unavailable(id, job.channel, Instant::now())
            })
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
        let cursor = app
            .store()
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if cursor.is_some_and(|cursor| finished(cursor, full)) {
            room.topics.remove(&topic);
            return Ok(false);
        }
        let Some(entitlement) = objects::channel_objects_from(app, room_id, local, channel)? else {
            room.topics.remove(&topic);
            return Ok(false);
        };
        // A mirror asks from each chain's start; the entitlement still
        // bounds what it reads.
        let since = if full {
            entitlement
        } else {
            window.since_ms.max(entitlement)
        };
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
            full,
            retry_due: now + Duration::from_secs(15),
            attempts: 1,
            parked_since: None,
        };
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::HistoryPull(RoomScopedHistoryPull {
                topic,
                since_ms: since,
                before: selected.before(),
                max_ops: selected.max_ops,
                ext: RoomScopedHistoryExt {
                    request_nonce: Some(nonce),
                    order: Some(2),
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
    /// `not_understood` names the operations its read left out.
    pub(super) fn receive(
        &self,
        room_id: RoomId,
        id: u64,
        page: RoomScopedHistoryPage,
        not_understood: Vec<RoomOperationId>,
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
        if page.ext.request_nonce != Some(selected.nonce) || room.held.is_some() {
            return Ok(false);
        }
        room.replenish(now);
        room.debt = room.debt.saturating_add(bytes);
        if let Some((_, capability)) = room.sessions.get_mut(&id) {
            *capability = Capability::Bound;
        }
        room.held = Some(HeldPage {
            page,
            not_understood,
        });
        room.waiting_source = None;
        drop(rooms);
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_history_page(bytes);
        self.wake(room_id).notify_waiters();
        Ok(true)
    }
    pub(super) fn take_ready(
        &self,
        room_id: RoomId,
        id: u64,
        now: Instant,
    ) -> Option<(Outstanding, HeldPage)> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&room_id)?;
        if room.live_until.is_some_and(|live| live > now)
            || room.waiting_source.is_some_and(|(_, retry)| retry > now)
        {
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
        if let Some(room) = rooms.get_mut(&room_id)
            && room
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
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
    /// Slice D: a pass to the start, whose last page session `id` served,
    /// finished `channel`. When one of the channel's chains is still held
    /// from a floor -- a segment the pass merged at a seed above the
    /// chain's start, a chain no peer served -- the pass goes round again
    /// from the channel's start, at most [`MAX_LAPS`] times until the window
    /// or mirroring changes, each lap behind twice the byte debt of the one
    /// before; a lap of a round for one session is that session's. Once the
    /// laps ran out, a session of a peer that served none of them gets a
    /// round ([`Self::rearm`]). Reads at most [`LAP_CHECK_WORK`] rows; a
    /// channel too large to check is taken as floored. A window's pass from
    /// `since` is [`Self::finished_window_pass`]'s.
    pub(super) fn finished_pass(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        channel: RoomChannelId,
        id: u64,
        since: u64,
    ) -> Result<(), ScopedSyncError> {
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        if !to_start(app, room_id, window) {
            return self.finished_window_pass(app, room_id, channel, id, since);
        }
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        // Under `All` a finished pass leaves no cursor; a mirror's is done.
        let finished = match cursor {
            Some(cursor) => cursor.full && cursor.done,
            None => !window.windowed(),
        };
        if !finished
            || index::channel_floored(store, room_id, channel, None, LAP_CHECK_WORK)? == Some(false)
        {
            return Ok(());
        }
        let (lap, pinned) = {
            let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let room = rooms
                .entry(room_id)
                .or_insert_with(|| Room::new(Instant::now()));
            let peer = room.sessions.get(&id).map(|(peer, _)| *peer);
            let sources = room.sources.entry(channel).or_default();
            sources.tried.extend(peer);
            let pinned = (sources.rounds > 0).then_some(id);
            let lap = room.laps.get(&channel).copied().unwrap_or(0);
            if lap >= MAX_LAPS {
                room.ran_out(channel);
                drop(rooms);
                self.wake(room_id).notify_waiters();
                return Ok(());
            }
            (lap, pinned)
        };
        let restart = RoomScopedBackfillCursor {
            before: None,
            done: false,
            full: true,
        };
        if !store
            .compare_and_put_room_scoped_backfill_cursor(room_id, channel, window, cursor, restart)
            .map_err(ScopedRoomError::from)?
        {
            return Ok(());
        }
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(room_id)
            .or_insert_with(|| Room::new(Instant::now()));
        room.laps.insert(channel, lap + 1);
        room.debt = room.debt.saturating_add(LAP_DEBT << lap);
        room.serial = room
            .serial
            .checked_add(1)
            .expect("history topic serial exhausted");
        room.topics.insert(
            topic,
            Topic {
                channel,
                priority: 2,
                serial: room.serial,
                session: pinned.filter(|id| room.sessions.contains_key(id)),
            },
        );
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(())
    }
    /// A window's pass from `since`, whose last page session `id` served,
    /// finished `channel`. When one of the channel's chains is still held
    /// from a floor created after `since`, the serving peer ended it above
    /// the window: the channel's backfill is not complete. The peer counts as
    /// tried, and a session of a peer that served none of it gets a round
    /// from the window's start ([`Room::ran_out`], [`Self::register`],
    /// [`Self::rearm`]), at most [`MAX_ROUNDS`] until the window changes;
    /// meanwhile the cursor stays done, so ordinary sync serves the channel.
    /// Reads at most [`LAP_CHECK_WORK`] rows; a channel too large to check is
    /// taken as floored.
    fn finished_window_pass(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        channel: RoomChannelId,
        id: u64,
        since: u64,
    ) -> Result<(), ScopedSyncError> {
        let store = app.store();
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        if !cursor.is_some_and(|cursor| cursor.done && !cursor.full) {
            return Ok(());
        }
        // L9: a pass that left this device holding no chain of the channel
        // at all proves nothing either: an empty channel, or a peer that
        // served nothing. Another peer is asked once, within the rounds.
        let mut work = LAP_CHECK_WORK;
        let holds_none = match index::history_next_chain(store, room_id, channel, None, &mut work) {
            Ok(chain) => chain.is_none(),
            Err(ScopedRoomError::ActionAdmissionUnavailable) => false,
            Err(error) => return Err(error.into()),
        };
        if !holds_none
            && index::channel_floored(store, room_id, channel, Some(since), LAP_CHECK_WORK)?
                == Some(false)
        {
            return Ok(());
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(room_id)
            .or_insert_with(|| Room::new(Instant::now()));
        let peer = room.sessions.get(&id).map(|(peer, _)| *peer);
        room.sources.entry(channel).or_default().tried.extend(peer);
        // No laps: the peer that served the pass would serve the same pages again.
        room.laps.insert(channel, MAX_LAPS);
        room.ran_out(channel);
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(())
    }
    /// Opens each round waiting in `room_id` ([`Room::rearm`]): a channel
    /// whose pass is still done goes again from its start (a window's pass
    /// from the window's) for that session
    /// alone, behind a lap's byte debt doubling with each round, with one
    /// more lap after it. A session gone by then leaves the round to any.
    pub(super) fn rearm(&self, app: &Arc<HubApp>, room_id: RoomId) -> Result<(), ScopedSyncError> {
        let (pending, generation) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(room) = rooms.get(&room_id) else {
                return Ok(());
            };
            if room.rearm.is_empty() {
                return Ok(());
            }
            let pending: Vec<_> = room
                .rearm
                .iter()
                .map(|(channel, id)| (*channel, *id))
                .collect();
            (pending, room.generation)
        };
        let store = app.store();
        let window = store
            .room_scoped_history_window(room_id)
            .map_err(ScopedRoomError::from)?;
        let full = to_start(app, room_id, window);
        let restart = RoomScopedBackfillCursor {
            before: None,
            done: false,
            full,
        };
        let mut opened = Vec::new();
        for (channel, id) in pending {
            let cursor = store
                .room_scoped_backfill_cursor(room_id, channel)
                .map_err(ScopedRoomError::from)?;
            // Only a round of the pass this device runs now reopens.
            let finished = match cursor {
                Some(cursor) => cursor.full == full && cursor.done,
                None => !window.windowed(),
            };
            let reopened = finished
                && store
                    .compare_and_put_room_scoped_backfill_cursor(
                        room_id, channel, window, cursor, restart,
                    )
                    .map_err(ScopedRoomError::from)?;
            let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
            opened.push((channel, id, topic, reopened));
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return Ok(());
        };
        if room.generation != generation {
            return Ok(());
        }
        for (channel, id, topic, reopened) in opened {
            if room.rearm.get(&channel) != Some(&id) {
                continue;
            }
            room.rearm.remove(&channel);
            if !reopened {
                continue;
            }
            let sources = room.sources.entry(channel).or_default();
            sources.rounds = sources.rounds.saturating_add(1);
            let rounds = sources.rounds;
            let session = room.sessions.get(&id).map(|(peer, _)| (id, *peer));
            if let Some((_, peer)) = session {
                sources.tried.insert(peer);
            }
            room.laps.insert(channel, MAX_LAPS - 1);
            room.debt = room.debt.saturating_add(LAP_DEBT << rounds);
            room.serial = room
                .serial
                .checked_add(1)
                .expect("history topic serial exhausted");
            room.topics.insert(
                topic,
                Topic {
                    channel,
                    priority: 2,
                    serial: room.serial,
                    session: session.map(|(id, _)| id),
                },
            );
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
        Ok(())
    }
    /// Holds `page`, which cannot land yet, until its sources move or
    /// [`PARK_RETRY`] passes. A page that kept failing for [`PARK_GIVE_UP`]
    /// gives its session up for ranged history instead.
    pub(super) fn park(
        &self,
        app: &HubApp,
        room_id: RoomId,
        request: &Outstanding,
        page: HeldPage,
        now: Instant,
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
        let mut give_up = false;
        if let Some(room) = rooms.get_mut(&room_id)
            && let Some(selected) = room.selected.as_mut().filter(|selected| {
                selected.session == request.session && selected.nonce == request.nonce
            })
        {
            let since = *selected.parked_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= PARK_GIVE_UP {
                give_up = true;
            } else {
                room.held = Some(page);
                room.waiting_source = Some(((revision, authority), now + PARK_RETRY));
            }
        }
        drop(rooms);
        if give_up {
            self.unsupported_channel(room_id, request.session, request.channel, request.topic);
        }
        #[cfg(feature = "swarm-hooks")]
        self.trace_state(
            app,
            room_id,
            Some(request.channel),
            if give_up {
                "history_park_give_up"
            } else {
                "history_park"
            },
        );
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
        if let Some(room) = rooms.get_mut(&room_id)
            && room
                .waiting_source
                .is_some_and(|(fence, _)| fence != (revision, authority))
        {
            room.waiting_source = None;
            changed = true;
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_waiters();
            #[cfg(feature = "swarm-hooks")]
            self.trace_state(app, room_id, None, "history_source_changed");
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
            #[cfg(feature = "swarm-hooks")]
            super::sync_trace::state(Some(room_id), None, "history_index_ready", &channels);
        }
    }
    /// Whether `room_id` has no ranged history to drive: nothing selected,
    /// asked for or handed to the fallback.
    pub(super) fn idle(&self, room_id: RoomId) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_none_or(|room| {
                room.topics.is_empty()
                    && room.selected.is_none()
                    && room.fallback.is_empty()
                    && room.rearm.is_empty()
            })
    }
    /// Whether session `id`'s request waits for room in its writer queue.
    pub(super) fn waits_for_capacity(&self, room_id: RoomId, id: u64) -> bool {
        self.rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_some_and(|room| room.blocked.contains(&id))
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
    /// M8: session `id` serves `channel` (`topic`) no ranged history: its
    /// request goes to another session, or once none is left to the
    /// full-history fallback; the session goes on with other channels.
    pub(super) fn unsupported_channel(
        &self,
        room_id: RoomId,
        id: u64,
        channel: RoomChannelId,
        topic: RoomScopeId,
    ) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&room_id) {
            room.give_up_channel(id, channel, topic, Instant::now());
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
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
                room.waiting_source = None;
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
        // M8: a topic falls back once no session serves its channel.
        let channels: BTreeMap<RoomScopeId, Option<RoomChannelId>> = room
            .fallback
            .iter()
            .map(|topic| (*topic, room.topics.get(topic).map(|job| job.channel)))
            .collect();
        let (topics, recovered): (Vec<_>, Vec<_>) =
            channels.into_iter().partition(|(_, channel)| {
                room.all_unavailable()
                    || channel
                        .is_some_and(|channel| room.channel_unavailable(channel, Instant::now()))
            });
        room.fallback.clear();
        let topics: Vec<RoomScopeId> = topics.into_iter().map(|(topic, _)| topic).collect();
        for topic in &topics {
            room.topics.remove(topic);
            room.fell_back.insert(*topic);
        }
        // S9: a channel whose marks expired may take ranged history again.
        for (topic, _) in recovered {
            room.fell_back.remove(&topic);
        }
        topics
    }
    /// A pass to the start's walk of its Space's channels: while this
    /// device mirrors the windowed `room_id`, or holds it under `All` with a
    /// window's cursors left, and no channel is selected, the readable
    /// channels after the walk's position whose pass to the start is not
    /// done, at most [`MAX_TOPICS`], are selected behind every channel asked
    /// about. The walk goes on as they complete and ends past the last
    /// channel; [`Self::cancel`] starts it again. A Space with neither ends
    /// it at once. One cursor read per channel passed, once per walk. The
    /// first walk, and the first after each cancel, also finds the mirrored
    /// channels whose pass is done with a floor left, at most
    /// [`RECHECK_CHANNELS`] a step, and has a round asked for each
    /// ([`Room::ran_out`]).
    pub(super) fn mirror_walk(&self, app: &Arc<HubApp>, room_id: RoomId) {
        let now = Instant::now();
        let (after, generation, recheck) = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(room) = rooms.get(&room_id) else {
                return;
            };
            if room.walk_due.is_none_or(|due| due > now)
                || !room.topics.is_empty()
                || room.selected.is_some()
                || room.all_unavailable()
            {
                return;
            }
            (room.walk_after, room.generation, room.recheck)
        };
        let walked = mirror_channels_after(app, room_id, after, recheck);
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&room_id) else {
            return;
        };
        if room.generation != generation {
            return;
        }
        let channels = match walked {
            Ok(Some(step)) => {
                room.walk_after = step.last;
                if step.channels.is_empty() && !step.more {
                    room.walk_due = None;
                    room.recheck = false;
                }
                for channel in step.floored {
                    room.laps.insert(channel, MAX_LAPS);
                    room.ran_out(channel);
                }
                step.channels
            }
            Ok(None) => {
                room.walk_due = None;
                room.recheck = false;
                return;
            }
            Err(error) => {
                tracing::debug!(?error, "mirror history walk deferred");
                room.walk_due = Some(now + PARK_RETRY);
                return;
            }
        };
        for (topic, channel) in channels {
            if room.fell_back.contains(&topic) {
                continue;
            }
            room.serial = room
                .serial
                .checked_add(1)
                .expect("history topic serial exhausted");
            room.topics.insert(
                topic,
                Topic {
                    channel,
                    priority: 2,
                    serial: room.serial,
                    session: None,
                },
            );
        }
        drop(rooms);
        self.wake(room_id).notify_waiters();
    }
}

/// One step of a mirror's walk.
struct MirrorWalkStep {
    /// The last channel it inspected.
    last: Option<RoomChannelId>,
    /// The channels, with their topics, it selects.
    channels: Vec<(RoomScopeId, RoomChannelId)>,
    /// The channels whose pass is done with a floor left.
    floored: Vec<RoomChannelId>,
    /// It stopped before the last channel.
    more: bool,
}

/// The next readable channels of `room_id` after `after` whose pass to the
/// start is not done, at most [`MAX_TOPICS`]: of a mirrored, windowed Space
/// every such channel, and of an `All` Space those a window's pass left a
/// cursor on. With `recheck`, a mirrored windowed Space's channels whose
/// pass is done are checked for a floor left too, at most
/// [`RECHECK_CHANNELS`]. `None` when this device neither mirrors the
/// windowed Space nor keeps a cursor of the `All` one, which ordinary sync
/// holds whole.
fn mirror_channels_after(
    app: &Arc<HubApp>,
    room_id: RoomId,
    after: Option<RoomChannelId>,
    recheck: bool,
) -> Result<Option<MirrorWalkStep>, ScopedSyncError> {
    let store = app.store();
    let windowed = store
        .room_scoped_history_window(room_id)
        .map_err(ScopedRoomError::from)?
        .windowed();
    let passes = if windowed {
        app.scoped_rooms().is_mirrored(room_id)
    } else {
        store
            .room_scoped_backfill_cursors_held(room_id)
            .map_err(ScopedRoomError::from)?
    };
    if !passes {
        return Ok(None);
    }
    let local = app.scoped_room_runtime.local_account_id(store)?;
    let state = governance::state(app, room_id)?;
    let mut step = MirrorWalkStep {
        last: after,
        channels: Vec::new(),
        floored: Vec::new(),
        more: false,
    };
    let mut checked = 0;
    for (channel, _) in state.channels_after(after) {
        if step.channels.len() == MAX_TOPICS || checked == RECHECK_CHANNELS {
            step.more = true;
            break;
        }
        step.last = Some(channel);
        if !history_readable(&state, local, channel) {
            continue;
        }
        let cursor = store
            .room_scoped_backfill_cursor(room_id, channel)
            .map_err(ScopedRoomError::from)?;
        let done = match cursor {
            Some(cursor) => finished(cursor, true),
            // Under `All`, a channel no window's pass reached holds no floor.
            None => !windowed,
        };
        if done {
            if recheck && windowed {
                checked += 1;
                if index::channel_floored(store, room_id, channel, None, LAP_CHECK_WORK)?
                    == Some(true)
                {
                    step.floored.push(channel);
                }
            }
            continue;
        }
        let topic = derive_room_scope_id(&authoring::channel_scope(room_id, channel))?;
        step.channels.push((topic, channel));
    }
    Ok(Some(step))
}

/// A matched page as this device admits it: the runs it can link, and the
/// commit context binding them to the request's window and cursor.
pub(super) struct AdmissiblePage {
    pub(super) operations: Vec<SignedRoomScopedOperation>,
    pub(super) context: hub_store::RoomScopedHistoryAdmissionContext,
    /// The page would leave its cursor where it was: its peer keeps serving
    /// a run below a floor this device cannot link.
    pub(super) stalled: bool,
}

/// One chain's run in a page: positions `first..=last` of the page's
/// operations, each linking to the one before.
struct Run {
    scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    first: usize,
    last: usize,
    seed: Option<hub_core::room_scoped_session::RoomScopedHistoryFloor>,
}

/// Whether a run below `floor` reaches the floor's position, if at all, by
/// the floor's own link: the floor's previous operation just below it, and
/// the floor's operation there. A run that does not -- another branch, as an
/// honest peer holding a fork may serve -- cannot close the floor.
fn closes_exactly(
    operations: &[SignedRoomScopedOperation],
    run: &Run,
    floor: hub_store::RoomScopedLaneFloor,
) -> bool {
    let first = operations[run.first].unsigned.id_body.author_seq;
    let Some(previous) = usize::try_from(floor.seq - 1 - first)
        .ok()
        .and_then(|below| run.first.checked_add(below))
        .filter(|position| *position <= run.last)
    else {
        return true;
    };
    let at_floor = previous + 1;
    operations[previous].unsigned.operation_id == floor.previous
        && (at_floor > run.last || operations[at_floor].unsigned.operation_id == floor.operation_id)
}

/// Where a run below its chain's floor goes on within the chain's lower
/// segment `lower`: the page position of its first operation this device
/// does not hold -- past the run's end when it holds them all -- once that
/// operation rests on a held position within the segment, at most one past
/// its top: the top's next link, or another branch the page goes on along.
/// `None` when it does not: the run starts below the segment's start or past
/// the position after its top, or rests on nothing held. At most one row
/// read per operation of the run.
fn lower_link(
    store: &hub_store::Store,
    operations: &[SignedRoomScopedOperation],
    run: &Run,
    lower: hub_store::RoomScopedLowerSegment,
) -> Result<Option<usize>, ScopedSyncError> {
    let next = lower.top_seq.saturating_add(1);
    let first = operations[run.first].unsigned.id_body.author_seq;
    if first < lower.start() || first > next {
        return Ok(None);
    }
    let held = |operation_id| {
        store
            .room_scoped_durable_operation(run.scope, operation_id)
            .map(|held| held.is_some())
            .map_err(ScopedRoomError::from)
    };
    let mut at = run.first;
    while at <= run.last && held(operations[at].unsigned.operation_id)? {
        at += 1;
    }
    if at > run.last {
        return Ok(Some(at));
    }
    let body = &operations[at].unsigned.id_body;
    if body.author_seq <= lower.start() || body.author_seq > next {
        return Ok(None);
    }
    let rests = at > run.first
        || match body.previous_operation_id {
            Some(previous) => held(previous)?,
            None => false,
        };
    Ok(rests.then_some(at))
}

/// Request matching has no effect on signature, author, anchor or object
/// entitlement admission. Validate the current selector before that path.
///
/// A page is a sequence of runs, one per chain, each of whole links. Every
/// run starts at its chain's seed, which carries an anchor or is the chain's
/// first and is named in the page's floors, except a first run going on from
/// the request's cursor. Of the runs, this device admits those it can link
/// (see the module doc); the rest wait for ordinary repair. Below a floor a
/// run links to the chain's lower segment or starts it, and reaches the
/// floor only by its own link ([`closes_exactly`], [`lower_link`]). One that
/// cannot -- this device's segment on another branch, a fork's run -- ends
/// the page there and moves the cursor back; a page that would not move it
/// is `stalled`, and its session serves this Space no ranged history. When
/// the page's read left out `not_understood`, operations unknown to this
/// build (P-FORWARD-COMPAT), with what followed them on their chains, its
/// continuation may name what was left out, and the cursor goes on past it.
pub(super) fn validate_page(
    app: &Arc<HubApp>,
    room: RoomId,
    request: &Outstanding,
    page: &RoomScopedHistoryPage,
    not_understood: &[RoomOperationId],
) -> Result<AdmissiblePage, ScopedSyncError> {
    if request.topic != page.topic
        || page.ext.request_nonce != Some(request.nonce)
        || page.operations.len() > usize::from(request.max_ops)
    {
        return Err(ScopedSyncError::Protocol("stale or unmatched history page"));
    }
    let store = app.store();
    if store
        .room_scoped_history_window(room)
        .map_err(ScopedRoomError::from)?
        != request.window
        || store
            .room_scoped_backfill_cursor(room, request.channel)
            .map_err(ScopedRoomError::from)?
            != request.cursor
        || to_start(app, room, request.window) != request.full
    {
        return Err(ScopedRoomError::Pending { missing: 1 }.into());
    }
    // The revision the commit is bound to, read before any chain state the
    // page is judged by, so a change in between refuses the commit.
    let revision = store
        .room_scoped_revision(room)
        .map_err(ScopedRoomError::from)?;
    super::index::require_scope_permission_fresh(store, room, request.channel)?;
    let local = app.scoped_room_runtime.local_account_id(store)?;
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
    let operations = page.operations.as_slice();
    let mut runs: Vec<Run> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut chains = BTreeSet::new();
    for (position, operation) in operations.iter().enumerate() {
        operation
            .validate_integrity()
            .map_err(|_| ScopedSyncError::Protocol("history ORIGINAL integrity failure"))?;
        let body = &operation.unsigned.id_body;
        if body.scope.room_id != room
            || body.scope.kind != RoomScopeKind::WRITER_LANE
            || body.scope.channel_id != Some(request.channel)
            || body.scope.subject_account_id != Some(body.author_account_id)
            || !seen.insert(operation.unsigned.operation_id)
        {
            return Err(ScopedSyncError::Protocol(
                "history page scope violation or repeat",
            ));
        }
        let scope = derive_room_scope_id(&body.scope)?;
        if let Some(stored) = store
            .room_scoped_durable_operation(scope, operation.unsigned.operation_id)
            .map_err(ScopedRoomError::from)?
            && stored != *operation
        {
            return Err(ScopedSyncError::Protocol(
                "history duplicate differs from signed ORIGINAL",
            ));
        }
        let chain = (scope, body.author_device_id, body.author_device_generation);
        match runs.last_mut() {
            Some(run) if (run.scope, run.device, run.generation) == chain => {
                let before = &operations[run.last];
                if before.unsigned.id_body.author_seq.checked_add(1) != Some(body.author_seq)
                    || body.previous_operation_id != Some(before.unsigned.operation_id)
                {
                    return Err(ScopedSyncError::Protocol(
                        "history run breaks its chain's link",
                    ));
                }
                run.last = position;
            }
            _ => {
                if !chains.insert(chain) {
                    return Err(ScopedSyncError::Protocol("history page returns to a chain"));
                }
                runs.push(Run {
                    scope,
                    device: body.author_device_id,
                    generation: body.author_device_generation,
                    first: position,
                    last: position,
                    seed: None,
                });
            }
        }
    }
    for floor in page.floors.as_slice() {
        let run = runs
            .iter_mut()
            .find(|run| operations[run.first].unsigned.operation_id == floor.operation_id)
            .ok_or(ScopedSyncError::Protocol(
                "history floor names no run's first operation",
            ))?;
        let seed = &operations[run.first];
        let body = &seed.unsigned.id_body;
        let chain = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
            &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
                version: WireVersion::new(),
                scope: body.scope,
                account_id: body.author_account_id,
                device_id: body.author_device_id,
                device_generation: body.author_device_generation,
            },
        )?;
        if chain != floor.chain
            || body.author_seq != floor.seq
            || (body.author_seq != 1 && !index::carries_anchor(seed))
            || run.seed.replace(*floor).is_some()
        {
            return Err(ScopedSyncError::Protocol(
                "history seed is not its run's anchored first operation",
            ));
        }
    }
    let cursor = request.before();
    for (position, run) in runs.iter().enumerate() {
        let first = &operations[run.first].unsigned.id_body;
        let continues = position == 0
            && first.previous_operation_id.is_some_and(|previous| {
                cursor == Some((first.author_seq.saturating_sub(1), previous))
            });
        if run.seed.is_none() && !continues {
            return Err(ScopedSyncError::Protocol(
                "history run neither seeded nor continued",
            ));
        }
    }
    let last = operations.last().map(|operation| {
        (
            operation.unsigned.id_body.author_seq,
            operation.unsigned.operation_id,
        )
    });
    if page.next.is_some() && page.next != last && not_understood.is_empty() {
        return Err(ScopedSyncError::Protocol(
            "history continuation does not name the page's last position",
        ));
    }
    // Which runs this device can link, the seeds that move its floors, and
    // the run below a floor, with the chain's segment, the page stops at.
    let mut admitted = Vec::new();
    let mut seeds = Vec::new();
    let mut stop = None;
    for (place, run) in runs.iter().enumerate() {
        let held = store
            .room_scoped_lane_chain(run.scope, run.device, run.generation)
            .map_err(ScopedRoomError::from)?;
        let floor = held.map(|(floor, _)| floor);
        let tip = index::lane_chain_tip(store, run.scope, run.device, run.generation)?;
        let first = operations[run.first].unsigned.id_body.author_seq;
        let mut from = run.first;
        let (links, seeded) = match (tip, floor) {
            (_, Some(floor)) if first < floor.seq => {
                let lower = held.and_then(|(_, lower)| lower);
                let start = if closes_exactly(operations, run, floor) {
                    match lower {
                        // A seeded run starts the chain's lower segment.
                        None => run.seed.map(|_| run.first),
                        Some(lower) => lower_link(store, operations, run, lower)?,
                    }
                } else {
                    None
                };
                let Some(start) = start else {
                    stop = Some((place, lower));
                    break;
                };
                from = start;
                (true, lower.is_none())
            }
            (Some((tip, _)), _) => (first <= tip.saturating_add(1), false),
            (None, None) => (run.seed.is_some(), true),
            (None, Some(_)) => (false, false),
        };
        if !links {
            continue;
        }
        if from <= run.last {
            admitted.extend_from_slice(&operations[from..=run.last]);
        }
        if seeded && let Some(seed) = run.seed {
            seeds.push(seed);
        }
    }
    // A run below a floor this device cannot link ends the page: what came
    // before it lands, and the pass asks again from the chain's segment top,
    // or from the end of the run before it, or where the request stood.
    let (next, stalled) = match stop {
        Some((place, lower)) => {
            let before = match lower {
                Some(lower) => Some((lower.top_seq, lower.top)),
                None if place > 0 => {
                    let last = &operations[runs[place - 1].last];
                    Some((last.unsigned.id_body.author_seq, last.unsigned.operation_id))
                }
                None => request.before(),
            };
            (
                RoomScopedBackfillCursor {
                    before,
                    done: false,
                    full: request.full,
                },
                before == request.before(),
            )
        }
        None => (
            RoomScopedBackfillCursor {
                before: page.next,
                done: page.next.is_none(),
                full: request.full,
            },
            false,
        ),
    };
    let mut entitlement = objects::ObjectEntitlement::new(local);
    let mut allowed = BTreeMap::new();
    let mut required = BTreeSet::new();
    let admitted_ids: BTreeSet<_> = admitted
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    for operation in operations {
        if operation.unsigned.id_body.operation_kind
            == hub_core::room_operation::RoomOperationKind::MESSAGE
        {
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(operation)
                    .map_err(|_| ScopedSyncError::Protocol("history publication body invalid"))?;
            // SW-24: an attachment origin's commitment names its blob, which
            // travels as content, never as a channel object: a page neither
            // owes one for it nor may carry one.
            if publication.kind == ChannelPublicationKind::ATTACHMENT {
                continue;
            }
            if entitlement.sends(app, room, operation)? {
                let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
                    &publication.commitment,
                )?;
                if admitted_ids.contains(&operation.unsigned.operation_id) {
                    required.insert(digest);
                }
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
    for digest in &required {
        if !supplied.contains(digest)
            && !store
                .room_scoped_object_exists(*digest)
                .map_err(ScopedRoomError::from)?
        {
            return Err(ScopedRoomError::Pending { missing: 1 }.into());
        }
    }
    let context = hub_store::RoomScopedHistoryAdmissionContext {
        room,
        channel: request.channel,
        window: request.window,
        expected_cursor: request.cursor,
        next,
        expected_room_revision: revision,
        required_operations: admitted
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect(),
        required_scopes: admitted
            .iter()
            .map(|operation| {
                derive_room_scope_id(&operation.unsigned.id_body.scope)
                    .map(|scope| (operation.unsigned.operation_id, scope))
            })
            .collect::<Result<_, _>>()?,
        seeds,
    };
    Ok(AdmissiblePage {
        operations: admitted,
        context,
        stalled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S9: a session's mark against one channel expires, so a silent peer is
    /// tried again later instead of forcing the fallback for the session's
    /// whole life.
    #[test]
    fn a_channel_unavailability_mark_expires() {
        let start = Instant::now();
        let mut room = Room::new(start);
        let channel = RoomChannelId::from_bytes([4; 32]);
        let topic = RoomScopeId::from_bytes([5; 32]);
        room.sessions
            .insert(1, (AccountId::from_bytes([6; 32]), Capability::Unknown));
        room.give_up_channel(1, channel, topic, start);
        assert!(!room.serves_channel(1, channel, start));
        assert!(room.channel_unavailable(channel, start));
        let later = start + CHANNEL_UNAVAILABLE_FOR;
        assert!(room.serves_channel(1, channel, later));
        assert!(!room.channel_unavailable(channel, later));
    }

    /// C1-02: live admissions go first, but a steady stream of them -- one every 200 ms, as
    /// a busy Space's chat brings -- holds a selected channel's history back for at most
    /// [`LIVE_DEFER_MAX`] at a time: it is due again within every
    /// `LIVE_DEFER_MAX + LIVE_QUIET` (a held page waits behind the same `live_until`).
    #[test]
    fn a_steady_stream_of_live_admissions_leaves_history_a_turn() {
        let book = Book::default();
        let room = RoomId::from_bytes([1; 32]);
        let start = Instant::now();
        let id = book.register(room, AccountId::from_bytes([2; 32]), start);
        assert!(
            book.select(room, RoomChannelId::from_bytes([3; 32]), 1)
                .unwrap()
        );
        let step = Duration::from_millis(200);
        let mut turns = Vec::new();
        for index in 0..100u32 {
            let now = start + step * index;
            book.live(room, now);
            let due = book
                .next_due(room, id, now)
                .expect("the channel is selected");
            if index == 0 {
                assert!(due > now, "a live admission goes first");
            }
            if due <= now {
                turns.push(now);
            }
        }
        assert!(!turns.is_empty(), "twenty seconds of chat starve history");
        let window = LIVE_DEFER_MAX + LIVE_QUIET;
        let mut last = start;
        for turn in &turns {
            assert!(
                turn.saturating_duration_since(last) <= window,
                "history waited {:?}",
                turn.saturating_duration_since(last)
            );
            last = *turn;
        }
        assert!(
            (start + step * 99).saturating_duration_since(last) <= window,
            "history is never held back longer than {window:?}"
        );
    }
}
