//! Yapps realtime in a group or Space text channel (webxdc
//! `joinRealtimeChannel` for a channel app).
//!
//! A text channel has no voice session, and a device already in a call cannot
//! join a second one, so this carrier does not use voice links. It rides the
//! scoped sync sessions the device already holds with the room's members, the
//! way typing does, and reaches only the devices that joined the same app
//! instance. A group is a scoped room, so one implementation covers groups and
//! Space text channels. App rooms keep their own live session
//! (`super::app_realtime`), DMs their friend link.
//!
//! ## Joining
//!
//! [`ScopedRoomUseCases::join_app_live`] takes a channel instance this device
//! holds (a `WebxdcPlace::Channel` row) whose channel the account reads. It
//! draws a random 16-byte `live_id`, keeps the join in memory, and tells every
//! session of the room whose peer reads the channel `AppLive { on: true }`,
//! renewed on the session's anti-entropy round as `Viewing` is
//! ([`VIEWING_RENEWAL_MS`]); a receiver forgets it after
//! [`VIEWING_EXPIRY_MS`] or when the session ends. The join also asks every
//! such session `AppLiveQuery`.
//!
//! ## Mesh
//!
//! A joined device keeps at least [`APP_LIVE_COVER`] sessions whose peer is
//! live in the instance. An `AppLivePeers` answer names the answerer's own
//! live peers and the accounts it learned from answers in the last minute
//! ([`APP_LIVE_LEARNED_MS`]), at most 16. While a joined instance is below
//! cover, the session runtime dials the accounts learned so that it holds no
//! session with ([`ScopedAppLive::cover_dials`]), as it does for the viewer
//! cover. A session asks again every [`APP_LIVE_ASK_MS`] while below cover,
//! and each new session asks as it starts.
//!
//! ## Sending
//!
//! [`ScopedRoomUseCases::send_app_live`] needs what a typing signal needs plus
//! `SEND_MESSAGE` ([`hub_room::GovernanceState::app_live_standing`]), and no
//! timeout in force. The
//! sender's own byte bucket judges the frame first; then one
//! [`AppRealtimeFrame`] is signed with the next sequence, its `join_id`
//! carrying the `live_id`, and written to every session whose peer is live in
//! the instance, on the writer queue's realtime class: never behind sync, and
//! dropped rather than late (`super::writer`).
//!
//! ## Receiving
//!
//! Cheapest check first: the frame names this session's room and an instance
//! this device joined, in its channel, from a session whose peer reads the
//! channel; its sequence is newer than the watermark of its `(device,
//! live_id)` and that live session was not stopped; the device signature
//! verifies against an active device of the author's current manifest; the
//! author has `app_live_standing` and is not in timeout
//! (`super::member_moderation::timed_out_until`, as its reactions, votes,
//! voice and app writes are refused). A member the local account blocked is heard
//! and forwarded like any other: the app's state is one for every member, and
//! a block only hides (`super::blocks`). Only then the bucket of the sender's
//! device is charged, so a forwarder cannot drain an honest sender's bucket
//! with frames it made up. A frame
//! that passes goes to the local receiver (an inbox of
//! [`APP_LIVE_INBOX_FRAMES`], dropped when full) and, unchanged, to every
//! other session whose peer is live in the instance. A frame larger than
//! [`REALTIME_LARGE_FRAME_BYTES`] reaches direct live peers only and is not
//! forwarded. A dropped frame is never forwarded. Three bucket strikes in a
//! minute stop the sender's `live_id`: nothing more of it is taken or
//! forwarded until it joins again under a new one. A device holds one live
//! session per instance at a time, so a receiver keeps the watermarks of at
//! most [`SENDER_LIVE_IDS`] `live_id`s per device, forgetting the one heard
//! least recently: a device rotating `live_id`s grows nothing here, and its
//! byte bucket, kept per device, holds it whatever `live_id` it names.
//!
//! ## Leaving
//!
//! [`ScopedRoomUseCases::leave_app_live`] tells every session told before
//! `AppLive { on: false }` and drops everything. Closing the view, an account
//! switch, the chat lock, a hidden or left Space and the loss of read access
//! all leave.
//!
//! ## Nothing stored
//!
//! Only memory: the joins, their watermarks and buckets, and what each
//! session peer said it is live in. No row, no parked frame, no mailbox.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use hub_core::{
    app_realtime::{AppRealtimeFrame, AppRealtimeFrameUnsigned},
    bounded::BoundedBytes,
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::{ROOM_SCOPED_SESSION_APP_LIVE_PEERS, VIEWING_EXPIRY_MS, VIEWING_RENEWAL_MS},
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedAppLivePeers, RoomScopedFrame, RoomScopedFrameKind},
    voice_state::VoiceJoinId,
    webxdc::WebxdcInstanceId,
    webxdc_realtime::{RealtimeBucket, RealtimeVerdict, WEBXDC_REALTIME_MAX_BYTES},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, verify_app_realtime_frame_signature};
use hub_room::GovernanceState;
use tokio::sync::mpsc;

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    sync::{WeakWriterQueue, WriterQueue},
    voice_presence::presence_now_ms,
    writer::REALTIME_LARGE_FRAME_BYTES,
};

/// The fewest sessions a joined device keeps whose peer is live in the same
/// instance.
pub(super) const APP_LIVE_COVER: usize = 3;

/// The frames a joined view's inbox holds before the next is dropped.
pub const APP_LIVE_INBOX_FRAMES: usize = 64;

/// How long an account learned from an `AppLivePeers` answer stays a
/// candidate to dial.
pub(super) const APP_LIVE_LEARNED_MS: u64 = 60_000;

/// How often a session asks again while its instance is below cover.
pub(super) const APP_LIVE_ASK_MS: u64 = 30_000;

/// The most instances one session peer is remembered live in: a device has a
/// few Yapps open; more is a flood, and the rest is not kept.
const SESSION_INSTANCES: usize = 16;

/// The most accounts kept learned per joined instance.
const LEARNED_PER_INSTANCE: usize = 64;

/// The most `live_id`s whose watermarks a receiver keeps per sender device:
/// one live session at a time, and a few rejoins.
const SENDER_LIVE_IDS: usize = 4;

/// The numbers sessions register under.
static NEXT_APP_LIVE_SESSION: AtomicU64 = AtomicU64::new(1);

/// Why a live session could not be joined or a frame was not sent.
#[derive(Debug, thiserror::Error)]
pub enum ScopedAppLiveError {
    #[error("the app instance is not this channel's")]
    InstanceMissing,
    #[error("the account does not read the app's channel")]
    NoReadAccess,
    #[error("this device has not joined the app's live session")]
    NotJoined,
    #[error("the account may not send in this channel")]
    NoStanding,
    #[error("the realtime frame is larger than 128,000 bytes")]
    TooLarge,
    #[error("the realtime frame is over the sender's budget and was dropped")]
    OverBudget,
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error("the frame could not be signed")]
    Signing,
}

/// The frames a joined live session receives: payload bytes only.
#[derive(Debug)]
pub struct ScopedAppLiveChannel {
    pub frames: mpsc::Receiver<Vec<u8>>,
}

/// What a receiver keeps of one sender's live session.
struct Watermark {
    last_sequence: u64,
    stopped: bool,
    seen_ms: u64,
}

/// One instance this device joined.
struct Join {
    room_id: RoomId,
    channel_id: RoomChannelId,
    topic: RoomScopeId,
    live_id: [u8; 16],
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    inbox: mpsc::Sender<Vec<u8>>,
    own: RealtimeBucket,
    next_sequence: u64,
    /// Per sender `(device, live_id)`: its newest sequence taken.
    watermarks: BTreeMap<(DeviceId, [u8; 16]), Watermark>,
    /// Per sender device: its byte bucket, whatever its `live_id`.
    buckets: BTreeMap<DeviceId, (RealtimeBucket, u64)>,
    /// Accounts `AppLivePeers` answers named, with when.
    learned: BTreeMap<AccountId, u64>,
    /// When the bookkeeping above was last swept.
    swept_ms: u64,
}

impl Join {
    /// Forgets senders and learned accounts not heard of within the expiry.
    fn sweep(&mut self, now_ms: u64) {
        if now_ms < self.swept_ms.saturating_add(APP_LIVE_ASK_MS) {
            return;
        }
        self.swept_ms = now_ms;
        let fresh = |seen: u64| now_ms < seen.saturating_add(VIEWING_EXPIRY_MS);
        self.watermarks.retain(|_, mark| fresh(mark.seen_ms));
        self.buckets.retain(|_, (_, seen)| fresh(*seen));
        self.learned
            .retain(|_, at| now_ms < at.saturating_add(APP_LIVE_LEARNED_MS));
    }
}

/// What a session peer said it is live in.
#[derive(Clone, Copy)]
struct PeerLive {
    live_id: [u8; 16],
    until_ms: u64,
}

/// One session as the live book holds it.
struct LiveSession {
    peer: AccountId,
    queue: WeakWriterQueue,
    readers: gossip::GossipReaders,
    /// The instances the peer is live in.
    live: BTreeMap<WebxdcInstanceId, PeerLive>,
    /// Per joined instance: the `live_id` this device told the peer, when,
    /// and when it last asked the peer for live accounts.
    told: BTreeMap<WebxdcInstanceId, ([u8; 16], u64)>,
    asked: BTreeMap<WebxdcInstanceId, u64>,
}

impl LiveSession {
    fn live_in(&self, instance: &WebxdcInstanceId, now_ms: u64) -> bool {
        self.live
            .get(instance)
            .is_some_and(|live| now_ms < live.until_ms)
    }
}

#[derive(Default)]
struct LiveBook {
    joins: BTreeMap<WebxdcInstanceId, Join>,
    /// Per room, each running session by its number.
    sessions: BTreeMap<RoomId, BTreeMap<u64, LiveSession>>,
}

impl LiveBook {
    /// The distinct peers of `room_id`'s sessions live in `instance`.
    fn live_peers(&self, room_id: RoomId, instance: &WebxdcInstanceId, now_ms: u64) -> usize {
        self.sessions
            .get(&room_id)
            .into_iter()
            .flat_map(BTreeMap::values)
            .filter(|session| session.live_in(instance, now_ms))
            .map(|session| session.peer)
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// The writer queues of `room_id`'s sessions live in `instance`, but
    /// session `except`.
    fn live_queues(
        &self,
        room_id: RoomId,
        instance: &WebxdcInstanceId,
        except: Option<u64>,
        now_ms: u64,
    ) -> Vec<WriterQueue> {
        self.sessions
            .get(&room_id)
            .into_iter()
            .flat_map(BTreeMap::iter)
            .filter(|(number, session)| {
                Some(**number) != except && session.live_in(instance, now_ms)
            })
            .filter_map(|(_, session)| session.queue.upgrade())
            .collect()
    }
}

/// This app's live book: the joins and what each session peer is live in.
#[derive(Default)]
pub(super) struct ScopedAppLive {
    state: Mutex<LiveBook>,
}

impl ScopedAppLive {
    fn state(&self) -> MutexGuard<'_, LiveBook> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whom the session runtime dials for the live cover of `room_id`: for
    /// each joined instance there with fewer than [`APP_LIVE_COVER`] live
    /// peers, the learned accounts of `candidates` not in `connected`, up to
    /// the shortfall.
    pub(super) fn cover_dials(
        &self,
        room_id: RoomId,
        connected: &BTreeSet<AccountId>,
        candidates: &[AccountId],
    ) -> Vec<AccountId> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let book = self.state();
        let mut dials: Vec<AccountId> = Vec::new();
        for (instance, join) in book
            .joins
            .iter()
            .filter(|(_, join)| join.room_id == room_id)
        {
            let short = APP_LIVE_COVER.saturating_sub(book.live_peers(room_id, instance, now_ms));
            let picked: Vec<AccountId> = candidates
                .iter()
                .copied()
                .filter(|peer| {
                    !connected.contains(peer)
                        && !dials.contains(peer)
                        && join
                            .learned
                            .get(peer)
                            .is_some_and(|at| now_ms < at.saturating_add(APP_LIVE_LEARNED_MS))
                })
                .take(short)
                .collect();
            dials.extend(picked);
        }
        dials
    }

    /// The accounts learned live in `room_id`'s joined instances, newest
    /// first, at most `budget`: candidates the session runtime may dial.
    pub(super) fn candidate_peers(&self, room_id: RoomId, budget: usize) -> Vec<AccountId> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let book = self.state();
        let mut learned: Vec<(u64, AccountId)> = book
            .joins
            .values()
            .filter(|join| join.room_id == room_id)
            .flat_map(|join| join.learned.iter().map(|(peer, at)| (*at, *peer)))
            .filter(|(at, _)| now_ms < at.saturating_add(APP_LIVE_LEARNED_MS))
            .collect();
        learned.sort_unstable_by(|a, b| b.cmp(a));
        let mut seen = BTreeSet::new();
        learned
            .into_iter()
            .filter(|(_, peer)| seen.insert(*peer))
            .take(budget)
            .map(|(_, peer)| peer)
            .collect()
    }

    /// The rooms this device joined an instance in.
    pub(super) fn joined_rooms(&self) -> BTreeSet<RoomId> {
        self.state()
            .joins
            .values()
            .map(|join| join.room_id)
            .collect()
    }
}

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

fn live_frame(
    channel_id: RoomChannelId,
    instance: WebxdcInstanceId,
    live_id: [u8; 16],
    on: bool,
) -> RoomScopedFrame {
    frame(RoomScopedFrameKind::AppLive {
        channel: channel_id,
        instance,
        live_id,
        on,
    })
}

fn query_frame(channel_id: RoomChannelId, instance: WebxdcInstanceId) -> RoomScopedFrame {
    frame(RoomScopedFrameKind::AppLiveQuery {
        channel: channel_id,
        instance,
    })
}

/// Enqueues `frames` on `queue`; a frame that did not encode is logged.
fn send_all(queue: &WriterQueue, frames: Vec<RoomScopedFrame>) {
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame) {
            tracing::debug!(?error, "scoped app live: a frame did not encode");
        }
    }
}

/// Writes `data` to each of `queues` on the realtime class; a refused frame
/// is dropped.
fn send_data(queues: Vec<WriterQueue>, data: &RoomScopedFrame) {
    for queue in queues {
        match queue.enqueue_realtime(data.clone()) {
            Ok(true) => {}
            Ok(false) => tracing::trace!("scoped app live: a frame was dropped for a busy peer"),
            Err(error) => tracing::debug!(?error, "scoped app live: a frame did not encode"),
        }
    }
}

/// One session's part in the live book: registered for the session's
/// lifetime.
pub(super) struct SessionAppLive {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    number: u64,
}

impl Drop for SessionAppLive {
    fn drop(&mut self) {
        let live = self.app.scoped_room_runtime.app_live();
        let mut book = live.state();
        if let Some(sessions) = book.sessions.get_mut(&self.room_id) {
            sessions.remove(&self.number);
            if sessions.is_empty() {
                book.sessions.remove(&self.room_id);
            }
        }
        let short = book.joins.iter().any(|(instance, join)| {
            join.room_id == self.room_id
                && presence_now_ms().is_some_and(|now_ms| {
                    book.live_peers(self.room_id, instance, now_ms) < APP_LIVE_COVER
                })
        });
        drop(book);
        if short {
            self.app
                .scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(self.room_id));
        }
    }
}

impl SessionAppLive {
    /// Registers a session with `peer` in `room_id`, whose topic neighbours
    /// `gossip` knows and which writes to `queue`.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        gossip: &gossip::SessionGossip,
        queue: &WriterQueue,
    ) -> Self {
        let number = NEXT_APP_LIVE_SESSION.fetch_add(1, Ordering::Relaxed);
        app.scoped_room_runtime
            .app_live()
            .state()
            .sessions
            .entry(room_id)
            .or_default()
            .insert(
                number,
                LiveSession {
                    peer,
                    queue: queue.downgrade(),
                    readers: gossip.readers(),
                    live: BTreeMap::new(),
                    told: BTreeMap::new(),
                    asked: BTreeMap::new(),
                },
            );
        Self {
            app: Arc::clone(app),
            room_id,
            peer,
            number,
        }
    }

    /// Tells the peer every instance of the room this device is live in,
    /// unless it was told so less than [`VIEWING_RENEWAL_MS`] ago, and asks
    /// it for live accounts where an instance is below cover and was not
    /// asked within [`APP_LIVE_ASK_MS`]: as the session starts, as the peer
    /// comes to read a topic, and on every anti-entropy round.
    pub(super) fn tell(&self, queue: &WriterQueue) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let live = self.app.scoped_room_runtime.app_live();
        let frames = {
            let mut guard = live.state();
            let book = &mut *guard;
            let mut frames = Vec::new();
            let mut wanted = Vec::new();
            for (instance, join) in book
                .joins
                .iter_mut()
                .filter(|(_, join)| join.room_id == self.room_id)
            {
                join.sweep(now_ms);
                wanted.push((*instance, join.channel_id, join.topic, join.live_id));
            }
            let short: BTreeMap<WebxdcInstanceId, bool> = wanted
                .iter()
                .map(|(instance, ..)| {
                    (
                        *instance,
                        book.live_peers(self.room_id, instance, now_ms) < APP_LIVE_COVER,
                    )
                })
                .collect();
            let Some(session) = book
                .sessions
                .get_mut(&self.room_id)
                .and_then(|sessions| sessions.get_mut(&self.number))
            else {
                return;
            };
            for (instance, channel_id, topic, live_id) in wanted {
                if !session.readers.reads(self.peer, &topic) {
                    continue;
                }
                let fresh = session.told.get(&instance).is_some_and(|(told, at_ms)| {
                    *told == live_id && now_ms < at_ms.saturating_add(VIEWING_RENEWAL_MS)
                });
                if !fresh {
                    session.told.insert(instance, (live_id, now_ms));
                    frames.push(live_frame(channel_id, instance, live_id, true));
                }
                let asked_lately = session
                    .asked
                    .get(&instance)
                    .is_some_and(|at| now_ms < at.saturating_add(APP_LIVE_ASK_MS));
                if short.get(&instance).copied().unwrap_or(false) && !asked_lately {
                    session.asked.insert(instance, now_ms);
                    frames.push(query_frame(channel_id, instance));
                }
            }
            frames
        };
        send_all(queue, frames);
    }

    /// The peer's `AppLive` notice: kept when the peer reads `channel_id`.
    pub(super) fn live(
        &self,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
        live_id: [u8; 16],
        on: bool,
    ) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let Ok(topic) = channel_topic(self.room_id, channel_id) else {
            return;
        };
        let live = self.app.scoped_room_runtime.app_live();
        let mut book = live.state();
        let Some(session) = book
            .sessions
            .get_mut(&self.room_id)
            .and_then(|sessions| sessions.get_mut(&self.number))
        else {
            return;
        };
        if !session.readers.reads(self.peer, &topic) {
            return;
        }
        if !on {
            session
                .live
                .retain(|held, live| !(*held == instance && live.live_id == live_id));
            return;
        }
        session.live.retain(|_, live| now_ms < live.until_ms);
        if !session.live.contains_key(&instance) && session.live.len() >= SESSION_INSTANCES {
            return;
        }
        session.live.insert(
            instance,
            PeerLive {
                live_id,
                until_ms: now_ms.saturating_add(VIEWING_EXPIRY_MS),
            },
        );
    }

    /// Answers the peer's `AppLiveQuery` with the accounts this device knows
    /// to be live in `instance`, the peer left out, at most 16.
    pub(super) fn queried(
        &self,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
        queue: &WriterQueue,
    ) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let Ok(topic) = channel_topic(self.room_id, channel_id) else {
            return;
        };
        let accounts: BTreeSet<AccountId> = {
            let live = self.app.scoped_room_runtime.app_live();
            let book = live.state();
            let Some(session) = book
                .sessions
                .get(&self.room_id)
                .and_then(|sessions| sessions.get(&self.number))
            else {
                return;
            };
            if !session.readers.reads(self.peer, &topic) {
                return;
            }
            let peers = book
                .sessions
                .get(&self.room_id)
                .into_iter()
                .flat_map(BTreeMap::values)
                .filter(|session| session.live_in(&instance, now_ms))
                .map(|session| session.peer);
            let learned = book
                .joins
                .get(&instance)
                .filter(|join| join.room_id == self.room_id && join.channel_id == channel_id)
                .into_iter()
                .flat_map(|join| {
                    join.learned
                        .iter()
                        .filter(|(_, at)| now_ms < at.saturating_add(APP_LIVE_LEARNED_MS))
                        .map(|(peer, _)| *peer)
                });
            let own = book
                .joins
                .get(&instance)
                .filter(|join| join.room_id == self.room_id && join.channel_id == channel_id)
                .map(|join| join.account_id);
            peers
                .chain(learned)
                .chain(own)
                .filter(|account| *account != self.peer)
                .collect()
        };
        let Ok(accounts) = RoomScopedAppLivePeers::new(
            accounts
                .into_iter()
                .take(ROOM_SCOPED_SESSION_APP_LIVE_PEERS)
                .collect(),
        ) else {
            return;
        };
        send_all(
            queue,
            vec![frame(RoomScopedFrameKind::AppLivePeers {
                channel: channel_id,
                instance,
                accounts,
            })],
        );
    }

    /// The peer's `AppLivePeers` answer: the accounts it names are learned
    /// live in `instance` when this device joined it there. Below cover, the
    /// session runtime is woken to dial them.
    pub(super) fn answered(
        &self,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
        accounts: Vec<AccountId>,
    ) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let live = self.app.scoped_room_runtime.app_live();
        let short = {
            let mut guard = live.state();
            let book = &mut *guard;
            let Some(join) = book
                .joins
                .get_mut(&instance)
                .filter(|join| join.room_id == self.room_id && join.channel_id == channel_id)
            else {
                return;
            };
            let local = join.account_id;
            for account in accounts {
                if account == local {
                    continue;
                }
                if !join.learned.contains_key(&account)
                    && join.learned.len() >= LEARNED_PER_INSTANCE
                {
                    let oldest = join
                        .learned
                        .iter()
                        .min_by_key(|(_, at)| **at)
                        .map(|(peer, _)| *peer);
                    if let Some(oldest) = oldest {
                        join.learned.remove(&oldest);
                    }
                }
                join.learned.insert(account, now_ms);
            }
            book.live_peers(self.room_id, &instance, now_ms) < APP_LIVE_COVER
        };
        if short {
            self.app
                .scoped_room_runtime
                .runtime_events()
                .publish(super::registry::ScopedRuntimeEvent::Room(self.room_id));
        }
    }

    /// The peer's `AppLiveData` frame (see the module doc's "Receiving").
    pub(super) fn data(&self, data: AppRealtimeFrame) {
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_app_live_frame();
        let body = &data.unsigned;
        if body.room_id != self.room_id {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let live_id = *body.join_id.as_bytes();
        let sender = (body.sender_device_id, live_id);
        let live = self.app.scoped_room_runtime.app_live();
        // Cheap checks under the lock: a joined instance of this channel, a
        // peer that reads it, a newer sequence of a session not stopped.
        {
            let book = live.state();
            let Some(join) = book.joins.get(&body.instance) else {
                return;
            };
            if join.channel_id != body.channel_id
                || body.sender_device_id == join.device.device_id()
            {
                return;
            }
            let reads = book
                .sessions
                .get(&self.room_id)
                .and_then(|sessions| sessions.get(&self.number))
                .is_some_and(|session| session.readers.reads(self.peer, &join.topic));
            if !reads {
                return;
            }
            if join
                .watermarks
                .get(&sender)
                .is_some_and(|mark| mark.stopped || body.sequence <= mark.last_sequence)
            {
                return;
            }
        }
        // The costly checks, without the lock.
        let Ok(state) = governance::state(&self.app, self.room_id) else {
            return;
        };
        if !state.app_live_standing(body.sender_account_id, body.channel_id)
            || super::member_moderation::timed_out_until(&state, body.sender_account_id, now_ms)
                .is_some()
            || !signed_by_sender(&self.app, &data)
        {
            return;
        }
        let payload_len = body.payload.as_slice().len();
        let (inbox, targets) = {
            let mut guard = live.state();
            let book = &mut *guard;
            let Some(join) = book.joins.get_mut(&body.instance) else {
                return;
            };
            if !join.watermarks.contains_key(&sender) {
                forget_least_recent_live_id(&mut join.watermarks, body.sender_device_id);
            }
            let mark = join.watermarks.entry(sender).or_insert(Watermark {
                last_sequence: 0,
                stopped: false,
                seen_ms: now_ms,
            });
            // Another session may have delivered it meanwhile.
            if mark.stopped || body.sequence <= mark.last_sequence {
                return;
            }
            mark.last_sequence = body.sequence;
            mark.seen_ms = now_ms;
            let (bucket, seen) = join
                .buckets
                .entry(body.sender_device_id)
                .or_insert_with(|| (RealtimeBucket::new(now_ms), now_ms));
            *seen = now_ms;
            match bucket.admit(payload_len, now_ms) {
                RealtimeVerdict::Pass => {}
                RealtimeVerdict::Drop => return,
                RealtimeVerdict::Expel => {
                    if let Some(mark) = join.watermarks.get_mut(&sender) {
                        mark.stopped = true;
                    }
                    return;
                }
            }
            let inbox = join.inbox.clone();
            let targets = if payload_len > REALTIME_LARGE_FRAME_BYTES {
                Vec::new()
            } else {
                book.live_queues(self.room_id, &body.instance, Some(self.number), now_ms)
            };
            (inbox, targets)
        };
        if inbox.try_send(body.payload.as_slice().to_vec()).is_err() {
            tracing::trace!("scoped app live: a frame was dropped for a full inbox");
        }
        if !targets.is_empty() {
            send_data(targets, &frame(RoomScopedFrameKind::AppLiveData(data)));
        }
    }
}

/// Makes room for one more `live_id` of `device`: past [`SENDER_LIVE_IDS`]
/// less one, the watermark heard least recently goes.
fn forget_least_recent_live_id(
    watermarks: &mut BTreeMap<(DeviceId, [u8; 16]), Watermark>,
    device: DeviceId,
) {
    let of_device = (device, [0; 16])..=(device, [0xff; 16]);
    if watermarks.range(of_device.clone()).count() < SENDER_LIVE_IDS {
        return;
    }
    if let Some(oldest) = watermarks
        .range(of_device)
        .min_by_key(|(_, mark)| mark.seen_ms)
        .map(|(key, _)| *key)
    {
        watermarks.remove(&oldest);
    }
}

/// The authority topic of `room_id`'s `channel_id`.
fn channel_topic(
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<RoomScopeId, ScopedRoomError> {
    Ok(derive_room_scope_id(&authoring::channel_scope(
        room_id, channel_id,
    ))?)
}

/// Whether the frame's signature verifies against an active device of its
/// author's current manifest.
fn signed_by_sender(app: &Arc<HubApp>, frame: &AppRealtimeFrame) -> bool {
    let body = &frame.unsigned;
    let Ok(authority) = app
        .scoped_rooms()
        .resolve_authority(body.room_id, body.sender_account_id)
    else {
        return false;
    };
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == body.sender_device_id
                && entry.device_generation == body.sender_device_generation
        })
        .is_some_and(|entry| {
            verify_app_realtime_frame_signature(entry.signing_public_key, frame).is_ok()
        })
}

/// Leaves, after a governance change landed in `room_id`, every instance
/// there whose channel the local account no longer reads.
pub(super) fn end_on_lost_standing(app: &Arc<HubApp>, room_id: RoomId, state: &GovernanceState) {
    let lost: Vec<WebxdcInstanceId> = app
        .scoped_room_runtime
        .app_live()
        .state()
        .joins
        .iter()
        .filter(|(_, join)| {
            join.room_id == room_id
                && state
                    .channel_access(join.account_id, join.channel_id)
                    .is_none()
        })
        .map(|(instance, _)| *instance)
        .collect();
    for instance in lost {
        app.scoped_rooms().leave_app_live(instance);
    }
}

/// Leaves every live session this device joined in `room_id` (see
/// [`ScopedRoomUseCases::leave_app_live`]).
pub(crate) fn leave_room(app: &HubApp, room_id: RoomId) {
    leave_where(app, |_, join| join.room_id == room_id);
}

/// Leaves every joined instance `leaves` picks: each session told of one
/// hears `AppLive { on: false }`, and nothing of it stays.
fn leave_where(app: &HubApp, leaves: impl Fn(&WebxdcInstanceId, &Join) -> bool) {
    let live = app.scoped_room_runtime.app_live();
    let sends = {
        let mut guard = live.state();
        let book = &mut *guard;
        let left: Vec<WebxdcInstanceId> = book
            .joins
            .iter()
            .filter(|(instance, join)| leaves(instance, join))
            .map(|(instance, _)| *instance)
            .collect();
        let mut sends = Vec::new();
        for instance in left {
            let Some(join) = book.joins.remove(&instance) else {
                continue;
            };
            let off = live_frame(join.channel_id, instance, join.live_id, false);
            for session in book
                .sessions
                .get_mut(&join.room_id)
                .into_iter()
                .flat_map(BTreeMap::values_mut)
            {
                session.asked.remove(&instance);
                if session.told.remove(&instance).is_some()
                    && let Some(queue) = session.queue.upgrade()
                {
                    sends.push((queue, off.clone()));
                }
            }
        }
        sends
    };
    for (queue, off) in sends {
        send_all(&queue, vec![off]);
    }
}

impl ScopedRoomUseCases {
    /// Joins the live session of `instance`, a channel app of `room_id`'s
    /// `channel_id` this device holds, whose channel the account reads (see
    /// the module doc's "Joining"). Joining an instance joined already hands
    /// its frames to the new channel and keeps its `live_id`.
    pub fn join_app_live(
        &self,
        device: &Arc<DeviceKeyBundle>,
        room_id: RoomId,
        channel_id: RoomChannelId,
        instance: WebxdcInstanceId,
    ) -> Result<ScopedAppLiveChannel, ScopedAppLiveError> {
        let account_id = self.local_account_id()?;
        let ours = self
            .app
            .webxdc()
            .instance(account_id, &instance)
            .ok()
            .flatten()
            .is_some_and(|record| {
                matches!(record.place, hub_store::WebxdcPlace::Channel { room_id: room, channel_id: channel, .. }
                    if room == room_id && channel == channel_id)
            });
        if !ours {
            return Err(ScopedAppLiveError::InstanceMissing);
        }
        let state = governance::state(&self.app, room_id)?;
        if state.channel_access(account_id, channel_id).is_none() {
            return Err(ScopedAppLiveError::NoReadAccess);
        }
        let topic = channel_topic(room_id, channel_id)?;
        let Some(now_ms) = presence_now_ms() else {
            return Err(ScopedAppLiveError::NotJoined);
        };
        let (inbox, frames) = mpsc::channel(APP_LIVE_INBOX_FRAMES);
        let live = self.app.scoped_room_runtime.app_live();
        {
            let mut book = live.state();
            if let Some(join) = book.joins.get_mut(&instance) {
                join.inbox = inbox;
                return Ok(ScopedAppLiveChannel { frames });
            }
            let mut live_id = [0_u8; 16];
            OsEntropy
                .fill(&mut live_id)
                .map_err(|_| ScopedAppLiveError::Signing)?;
            book.joins.insert(
                instance,
                Join {
                    room_id,
                    channel_id,
                    topic,
                    live_id,
                    account_id,
                    device: Arc::clone(device),
                    inbox,
                    own: RealtimeBucket::new(now_ms),
                    next_sequence: 1,
                    watermarks: BTreeMap::new(),
                    buckets: BTreeMap::new(),
                    learned: BTreeMap::new(),
                    swept_ms: now_ms,
                },
            );
        }
        // Every session of the room hears of it, and is asked.
        self.tell_room(room_id);
        Ok(ScopedAppLiveChannel { frames })
    }

    /// Tells every session of `room_id` what [`SessionAppLive::tell`] would,
    /// for a join that happened outside their loops: each joined instance its
    /// peer reads and was not told yet, with a query.
    fn tell_room(&self, room_id: RoomId) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let live = self.app.scoped_room_runtime.app_live();
        let sends = {
            let mut guard = live.state();
            let book = &mut *guard;
            let joined: Vec<_> = book
                .joins
                .iter()
                .filter(|(_, join)| join.room_id == room_id)
                .map(|(instance, join)| (*instance, join.channel_id, join.topic, join.live_id))
                .collect();
            let mut sends = Vec::new();
            for session in book
                .sessions
                .get_mut(&room_id)
                .into_iter()
                .flat_map(BTreeMap::values_mut)
            {
                let Some(queue) = session.queue.upgrade() else {
                    continue;
                };
                let mut frames = Vec::new();
                for (instance, channel_id, topic, live_id) in &joined {
                    if !session.readers.reads(session.peer, topic)
                        || session
                            .told
                            .get(instance)
                            .is_some_and(|(told, _)| told == live_id)
                    {
                        continue;
                    }
                    session.told.insert(*instance, (*live_id, now_ms));
                    session.asked.insert(*instance, now_ms);
                    frames.push(live_frame(*channel_id, *instance, *live_id, true));
                    frames.push(query_frame(*channel_id, *instance));
                }
                if !frames.is_empty() {
                    sends.push((queue, frames));
                }
            }
            sends
        };
        for (queue, frames) in sends {
            send_all(&queue, frames);
        }
    }

    /// Leaves the live session of `instance`, if this device joined it: every
    /// session told of it hears `AppLive { on: false }`, and nothing of it
    /// stays.
    pub fn leave_app_live(&self, instance: WebxdcInstanceId) {
        leave_where(&self.app, |held, _| *held == instance);
    }

    /// Leaves every live session this device joined in `room_id`.
    pub fn leave_app_live_in(&self, room_id: RoomId) {
        leave_room(&self.app, room_id);
    }

    /// Leaves every live session this device joined.
    pub fn leave_every_app_live(&self) {
        leave_where(&self.app, |_, _| true);
    }

    /// Whether this device takes part in `instance`'s live session.
    #[must_use]
    pub fn app_live_joined(&self, instance: &WebxdcInstanceId) -> bool {
        self.app
            .scoped_room_runtime
            .app_live()
            .state()
            .joins
            .contains_key(instance)
    }

    /// Sends one frame in `instance`'s live session to every session whose
    /// peer is live in it (see the module doc's "Sending").
    pub fn send_app_live(
        &self,
        instance: WebxdcInstanceId,
        payload: Vec<u8>,
    ) -> Result<(), ScopedAppLiveError> {
        if payload.len() > WEBXDC_REALTIME_MAX_BYTES {
            return Err(ScopedAppLiveError::TooLarge);
        }
        let live = self.app.scoped_room_runtime.app_live();
        let (room_id, channel_id, account_id) = live
            .state()
            .joins
            .get(&instance)
            .map(|join| (join.room_id, join.channel_id, join.account_id))
            .ok_or(ScopedAppLiveError::NotJoined)?;
        let now_ms = presence_now_ms().ok_or(ScopedAppLiveError::NotJoined)?;
        let state = governance::state(&self.app, room_id)?;
        if !state.app_live_standing(account_id, channel_id)
            || super::member_moderation::timed_out_until(&state, account_id, now_ms).is_some()
        {
            return Err(ScopedAppLiveError::NoStanding);
        }
        let (data, targets) = {
            let mut guard = live.state();
            let book = &mut *guard;
            let join = book
                .joins
                .get_mut(&instance)
                .ok_or(ScopedAppLiveError::NotJoined)?;
            let over = join.own.admit(payload.len(), now_ms) != RealtimeVerdict::Pass;
            #[cfg(feature = "swarm-hooks")]
            let over = over && !crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_REALTIME_BUCKET);
            if over {
                return Err(ScopedAppLiveError::OverBudget);
            }
            let sequence = join.next_sequence;
            join.next_sequence += 1;
            let unsigned = AppRealtimeFrameUnsigned {
                version: WireVersion::new(),
                room_id,
                channel_id,
                join_id: VoiceJoinId::from_bytes(join.live_id),
                sender_account_id: account_id,
                sender_device_id: join.device.device_id(),
                sender_device_generation: join.device.generation(),
                instance,
                sequence,
                payload: BoundedBytes::new(payload).map_err(|_| ScopedAppLiveError::TooLarge)?,
                ext: OpaqueExtensions::default(),
            };
            let data = join
                .device
                .sign_app_realtime_frame(unsigned)
                .map_err(|_| ScopedAppLiveError::Signing)?;
            (data, book.live_queues(room_id, &instance, None, now_ms))
        };
        send_data(targets, &frame(RoomScopedFrameKind::AppLiveData(data)));
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    /// Test-only: the accounts learned live in `instance`.
    pub(crate) fn learned(app: &Arc<HubApp>, instance: &WebxdcInstanceId) -> BTreeSet<AccountId> {
        app.scoped_room_runtime
            .app_live()
            .state()
            .joins
            .get(instance)
            .map(|join| join.learned.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Test-only: how many sender `(device, live_id)` watermarks `instance`
    /// keeps.
    pub(crate) fn sender_live_ids(app: &Arc<HubApp>, instance: &WebxdcInstanceId) -> usize {
        app.scoped_room_runtime
            .app_live()
            .state()
            .joins
            .get(instance)
            .map_or(0, |join| join.watermarks.len())
    }

    /// Test-only: this device's `live_id` in `instance`.
    pub(crate) fn live_id(app: &Arc<HubApp>, instance: &WebxdcInstanceId) -> Option<[u8; 16]> {
        app.scoped_room_runtime
            .app_live()
            .state()
            .joins
            .get(instance)
            .map(|join| join.live_id)
    }

    /// Test-only: how many of `room_id`'s session peers are live in
    /// `instance` now.
    pub(crate) fn live_peers(
        app: &Arc<HubApp>,
        room_id: RoomId,
        instance: &WebxdcInstanceId,
    ) -> usize {
        presence_now_ms().map_or(0, |now_ms| {
            app.scoped_room_runtime
                .app_live()
                .state()
                .live_peers(room_id, instance, now_ms)
        })
    }
}
