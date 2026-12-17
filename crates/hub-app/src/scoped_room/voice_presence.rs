//! Plan milestone M12, slice V4 (ADR 0055 owner decisions 37, 43 and 45):
//! who is in which voice channel. Presence is ephemeral: every state lives in
//! this app's memory ([`ScopedVoicePresence`], held by the registry) and
//! nothing of it enters the log, the outbox, a mailbox or the store.
//!
//! ## This device's states
//!
//! A device takes part in one voice channel of all its Spaces at most
//! (`ScopedRoomUseCases::join_voice`, `leave_voice` and `set_voice_flags`),
//! and joining needs voice standing there (decision 43). Each participation
//! draws a fresh random join id; each state of it is one sequence above the
//! last, created after the last and signed by the device key. Joining a
//! channel first leaves the one the device is in, with a leaving state, and
//! keeps its mute and deafen flags. While joined, the device repeats its
//! state as a new one every [`VOICE_HEARTBEAT_INTERVAL_MS`] (30 s), and
//! authors at most one state of a participation per
//! [`VOICE_CHANGE_INTERVAL_MS`] (1 s): a mute, deafen, camera or screen
//! change asked for sooner is held back and authored once the second has
//! passed, the latest request winning, while this device's own view shows it
//! at once. Joining and leaving are never held back.
//!
//! ## The book
//!
//! Each Space's book holds one state per account -- one presence per account
//! per Space: the latest valid one, a leaving one included until it expires,
//! so no older state of the participation it ended is ever taken again. A
//! state is live while it does not leave and less than
//! [`VOICE_STATE_EXPIRY_MS`] (75 s) have passed since its creation; this
//! device's own state stays live while it is joined. One task per Space,
//! started by the Space's first session and ending with the app, sweeps
//! expired states at the soonest expiry -- no timer per state -- authors
//! this device's heartbeats and held-back changes when they fall due, and,
//! whenever the Space admits a Space or channel-authority operation (a kick,
//! ban, leave, revoke or role change), drops at once every participant whose
//! voice standing is gone, this device's own participation included.
//!
//! ## Sessions
//!
//! Every session registers with its Space's book ([`SessionVoice`]) and asks
//! its peer for the states of every voice channel both sides read (frame 25,
//! `VoiceStateRequest`) as it starts, and for each further one once its peer
//! may read it, sending its own state there too (plan slice S44e) -- every
//! one, for the first session of a device joining the Space, which starts
//! before the device knows the Space's channels -- as a device also asks
//! every session whose peer reads a channel it joins. A request is answered
//! with the channel's live states when its sender may read the channel, and
//! ignored otherwise.
//!
//! A received `VoiceState` (frame 24) on a topic its sender may not read is
//! dropped whole (decision 37), and so is any state of this device itself.
//! Every other state is validated before anything uses or forwards it
//! (decision 45): fresh -- at most 90 seconds old or the allowed skew ahead,
//! and not expired -- superseding the state the book holds for its account
//! (a higher sequence within one join, or a newer join, which also drops a
//! duplicate by account, join id and sequence), signed by its participant
//! device's key in the account's current manifest, and its participant's
//! current voice standing in the channel. Anything else is dropped silently;
//! supersession is checked first, so a copy already held is never verified
//! again. A valid new state replaces its account's -- ending this device's
//! own participation when it is another device of the same account -- and is
//! forwarded to every other session whose peer may read the channel (its
//! topic's neighbours, [`gossip::GossipReaders`]), never back over the
//! session it came on. The other devices of the account it came from are
//! forwarded it too: each holds a book of its own, and one may hold no
//! session with the device that sent it -- the session runtime keeps one
//! sibling session per Space -- so it sees its own account's call, and the
//! takeover a newer participation means, only through a member of another
//! account. A copy reaching a device that holds it already is not taken, so
//! nothing goes round. Every presence frame travels on the writer
//! queue's control class and is dropped past its budget like any control
//! frame; the next heartbeat repeats what it carried.
//!
//! The Space's online presence and typing signals (plan slices S44e and
//! S45b, `super::space_presence` and `super::typing`) travel over the same
//! sessions: they ask this registry for the queues of a topic's readers
//! ([`ScopedVoicePresence::session_queues`]) and for the transport of the
//! newest session with a peer ([`ScopedVoicePresence::peer_link`]) rather
//! than registering every session again.
//!
//! A change of who is in a channel, or of their flags, publishes a state
//! invalidation for the channel (`StateInvalidationScope::SpaceChannel`) and
//! wakes whoever follows the book's changes ([`ScopedVoicePresence::subscribe_changes`]:
//! this device's voice links, plan slice V5b).
//!
//! ## Media
//!
//! With media attached (`super::voice_links`), leaving stops this device's
//! voice session, and a mute or deafen asked for here is the session's mute
//! or deafen at once, even while the state that shows it is held back.
//!
//! ## Streaming
//!
//! T13 (`docs/design/screen-share.md`): while this device shares its screen
//! in its voice channel, its states carry `STREAMING`, so every reader of the
//! channel shows the badge ([`ScopedRoomUseCases::voice_streamers`]). A mute
//! or deafen change keeps it; joining another channel, or leaving, drops it,
//! as the share ends there. A camera, asked for or live, sets the extension
//! region's video hint instead, so readers place its picture before its
//! stream info arrives.
//!
//! ## Clock
//!
//! States carry wall-clock milliseconds, read here on the Tokio clock
//! ([`presence_now_ms`]): the wall clock itself outside a paused runtime,
//! moved by virtual time inside one, so a test drives heartbeats and expiry
//! by advancing time.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::ROOM_SCOPED_SESSION_VOICE_STATES,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::RoomChannelType,
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedVoiceStates},
    voice_state::{
        PublishedTracks, SignedVoiceState, VoiceFeatures, VoiceJoinId, VoiceStateExt,
        VoiceStateFlags, VoiceStateUnsigned,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{ScopedLink, ScopedLinkTransport};
use tokio::sync::{Notify, broadcast, watch};

use crate::{
    HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope,
    audio_runtime::{CallMember, JoinVerdict, VoiceSpeaker, join_verdict},
};

use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    projection::{self, ScopedVoiceParticipant},
    registry::ScopedLiveAdmission,
    sync::{ScopedSyncError, WeakWriterQueue, WriterQueue},
    voice_links,
};

/// How often a device in a voice channel repeats its state, as a new one.
pub(super) const VOICE_HEARTBEAT_INTERVAL_MS: u64 = 30_000;

const VOICE_JOIN_ADMISSION_WAIT: Duration = Duration::from_secs(2);

#[derive(PartialEq, Eq)]
enum VoiceJoinReadiness {
    Ready,
    AwaitingAuthority,
    Denied,
}

/// How long after its creation a state stops counting, however it arrived:
/// two and a half heartbeats, so one lost heartbeat never drops a
/// participant.
pub(super) const VOICE_STATE_EXPIRY_MS: u64 = 75_000;

/// The least time between two states of one participation this device
/// authors (see the module doc).
const VOICE_CHANGE_INTERVAL_MS: u64 = 1_000;

/// Tells apart the sessions one peer holds with this device at once.
static NEXT_VOICE_SESSION: AtomicU64 = AtomicU64::new(0);

/// Unix milliseconds on the Tokio clock: the wall clock, shifted by however
/// far the Tokio clock runs from the monotonic one. The two agree outside a
/// paused runtime, where this is the wall clock; in a paused test runtime
/// virtual time moves it. `None` when the wall clock is unavailable.
pub(super) fn presence_now_ms() -> Option<u64> {
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let runtime = tokio::time::Instant::now().into_std();
    let monotonic = std::time::Instant::now();
    let shifted = match runtime.checked_duration_since(monotonic) {
        Some(ahead) => wall.checked_add(ahead)?,
        None => wall.checked_sub(monotonic.duration_since(runtime))?,
    };
    u64::try_from(shifted.as_millis())
        .ok()
        .filter(|now_ms| *now_ms != 0)
}

/// This app's voice presence (see the module doc): each Space's book and
/// sessions, and this device's own participation.
pub(super) struct ScopedVoicePresence {
    state: Mutex<PresenceState>,
    /// Counts the changes of who is in which voice channel, and of their
    /// flags, for [`Self::subscribe_changes`].
    changes: watch::Sender<u64>,
}

impl Default for ScopedVoicePresence {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::Sender::new(0),
        }
    }
}

/// This device's own participation, for its voice links (plan slice V5b):
/// the device key it signs with, where it takes part, under which join, and
/// the flags it asks for now.
#[derive(Clone)]
pub(super) struct LocalVoiceParticipation {
    pub(super) device: Arc<DeviceKeyBundle>,
    pub(super) account_id: AccountId,
    pub(super) room_id: RoomId,
    pub(super) channel_id: RoomChannelId,
    pub(super) join_id: VoiceJoinId,
    pub(super) muted: bool,
    pub(super) deafened: bool,
}

/// One live participation the book holds, for voice links (plan slice
/// V5b): its account, the device and generation it takes part from, its
/// channel and its join.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VoiceParticipation {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
    pub(super) channel_id: RoomChannelId,
    pub(super) join_id: VoiceJoinId,
    pub(super) started_at_ms: Option<u64>,
}

impl VoiceParticipation {
    fn of(state: &SignedVoiceState) -> Self {
        let unsigned = &state.unsigned;
        Self {
            account_id: unsigned.account_id,
            device_id: unsigned.device_id,
            device_generation: unsigned.device_generation,
            channel_id: unsigned.channel_id,
            join_id: unsigned.join_id,
            started_at_ms: unsigned.ext.joined_at_ms,
        }
    }
}

#[derive(Default)]
struct PresenceState {
    rooms: BTreeMap<RoomId, RoomPresence>,
    /// This device's own participation, in one voice channel of all its
    /// Spaces at most.
    local: Option<LocalJoin>,
}

/// One Space's book and sessions.
#[derive(Default)]
struct RoomPresence {
    /// The latest valid state of each account, a leaving one included until
    /// it expires.
    held: BTreeMap<AccountId, HeldState>,
    /// Every held state's expiry, by time: the next deadline is the first
    /// entry, so a wake never walks the whole book (R3-C-01).
    expiries: BTreeSet<(u64, AccountId)>,
    /// The Space's live sessions, oldest first.
    sessions: Vec<VoiceSession>,
    /// Wakes the Space's task once it runs ([`run_room`]).
    wake: Option<Arc<Notify>>,
}

/// One state the book holds.
struct HeldState {
    state: SignedVoiceState,
    /// Its channel's topic.
    topic: RoomScopeId,
    /// When its participation began as far as this device knows: the
    /// creation time of the first state of its join the book held.
    since_ms: u64,
}

impl HeldState {
    fn expires_at_ms(&self) -> u64 {
        self.state
            .unsigned
            .created_at_ms
            .saturating_add(VOICE_STATE_EXPIRY_MS)
    }

    /// What a participant list shows of it; nothing for a leaving state.
    fn shown(&self) -> Option<(RoomChannelId, VoiceJoinId, VoiceStateFlags, PublishedTracks)> {
        let unsigned = &self.state.unsigned;
        (!unsigned.flags.contains(VoiceStateFlags::LEAVING)).then_some((
            unsigned.channel_id,
            unsigned.join_id,
            unsigned.flags,
            unsigned.ext.tracks(),
        ))
    }

    /// Whether it is live at `now_ms`, `own_join` being this device's own
    /// participation in the Space, if any.
    fn is_live(&self, own_join: Option<VoiceJoinId>, now_ms: u64) -> bool {
        self.shown().is_some()
            && (own_join == Some(self.state.unsigned.join_id) || now_ms < self.expires_at_ms())
    }
}

/// One session registered with a Space's book.
struct VoiceSession {
    id: u64,
    peer: AccountId,
    queue: WeakWriterQueue,
    readers: gossip::GossipReaders,
    /// The session's link, whose transport [`ScopedVoicePresence::peer_link`]
    /// reads.
    link: Arc<dyn ScopedLink>,
}

/// This device's own participation.
struct LocalJoin {
    device: Arc<DeviceKeyBundle>,
    room_id: RoomId,
    /// Its channel's topic.
    topic: RoomScopeId,
    /// The last state this device authored for it, the one the book holds.
    state: SignedVoiceState,
    /// Flags and media hints asked for before [`VOICE_CHANGE_INTERVAL_MS`] passed
    /// since `state`, authored once it has.
    pending: Option<(VoiceStateFlags, VoiceStateExt)>,
}

impl LocalJoin {
    /// The participation's next state, with `flags`: one sequence above the
    /// last, created at `now_ms` or just after the last, whichever is later.
    fn next(
        &self,
        flags: VoiceStateFlags,
        now_ms: u64,
    ) -> Result<SignedVoiceState, ScopedRoomError> {
        self.next_with(flags, self.ext().clone(), now_ms)
    }

    /// [`Self::next`] with the extension region `ext`.
    fn next_with(
        &self,
        flags: VoiceStateFlags,
        mut ext: VoiceStateExt,
        now_ms: u64,
    ) -> Result<SignedVoiceState, ScopedRoomError> {
        let last = &self.state.unsigned;
        if flags.contains(VoiceStateFlags::LEAVING) {
            // A leaving state carries no track set.
            ext.tracks = None;
        }
        let unsigned = VoiceStateUnsigned {
            sequence: last
                .sequence
                .checked_add(1)
                .ok_or(ScopedRoomError::AuthorSequenceExhausted)?,
            flags,
            created_at_ms: super::space_presence::next_own_stamp(now_ms, last.created_at_ms),
            ext,
            ..last.clone()
        };
        Ok(self.device.sign_voice_state(unsigned)?)
    }

    /// The flags this device asks for now: a held-back change's, else its
    /// last state's.
    fn flags(&self) -> VoiceStateFlags {
        self.pending
            .as_ref()
            .map_or(self.state.unsigned.flags, |(flags, _)| *flags)
    }
    fn ext(&self) -> &VoiceStateExt {
        self.pending
            .as_ref()
            .map_or(&self.state.unsigned.ext, |(_, ext)| ext)
    }
}

/// Frames for some sessions, sent once the book's lock is released.
struct Outgoing {
    queues: Vec<WriterQueue>,
    frames: Vec<RoomScopedFrame>,
}

impl Outgoing {
    fn send(self) {
        for queue in &self.queues {
            for frame in &self.frames {
                if let Err(error) = queue.enqueue_control(frame.clone()) {
                    tracing::debug!(?error, "scoped voice presence: a frame did not encode");
                }
            }
        }
    }
}

/// What one change to the book sends, and the channels whose participant
/// lists it changed, acted on once the book's lock is released.
#[derive(Default)]
struct Effects {
    outgoing: Vec<Outgoing>,
    changed: BTreeMap<RoomId, BTreeSet<RoomChannelId>>,
}

impl Effects {
    /// Sends what the change sends, then tells the book's followers and
    /// publishes a state invalidation for every channel whose participant
    /// list it changed.
    fn apply(self, app: &HubApp) {
        for outgoing in self.outgoing {
            outgoing.send();
        }
        if self.changed.values().any(|channels| !channels.is_empty()) {
            app.scoped_room_runtime
                .voice_presence()
                .changes
                .send_modify(|changes| *changes = changes.wrapping_add(1));
        }
        for room in self.changed.keys() {
            app.scoped_room_runtime.group_calls().refresh(app, *room);
        }
        let scopes: Vec<StateInvalidationScope> = self
            .changed
            .iter()
            .flat_map(|(room_id, channels)| {
                channels
                    .iter()
                    .map(|channel_id| StateInvalidationScope::SpaceChannel {
                        room_id: *room_id,
                        channel_id: *channel_id,
                    })
            })
            .collect();
        if scopes.is_empty() {
            return;
        }
        let Ok(Some(identity)) = app.store().local_identity() else {
            return;
        };
        for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
            let _ = app.publish_state_invalidation(identity.account_id(), chunk.iter().copied());
        }
    }
}

impl RoomPresence {
    /// Holds `state`, `topic` its channel's topic, as its account's, adding
    /// each channel whose participant list that changes to `changed`.
    fn hold(
        &mut self,
        state: SignedVoiceState,
        topic: RoomScopeId,
        changed: &mut BTreeSet<RoomChannelId>,
    ) {
        let account_id = state.unsigned.account_id;
        let previous = self.held.get(&account_id);
        let since_ms = previous
            .filter(|held| held.state.unsigned.join_id == state.unsigned.join_id)
            .map_or(state.unsigned.created_at_ms, |held| held.since_ms);
        let before = previous.and_then(HeldState::shown);
        let held = HeldState {
            state,
            topic,
            since_ms,
        };
        let after = held.shown();
        if before != after {
            changed.extend(before.map(|(channel_id, ..)| channel_id));
            changed.extend(after.map(|(channel_id, ..)| channel_id));
        }
        self.remove_held(account_id);
        self.expiries.insert((held.expires_at_ms(), account_id));
        self.held.insert(account_id, held);
    }

    /// Drops what the book holds of `account_id`, with its expiry.
    fn remove_held(&mut self, account_id: AccountId) -> Option<HeldState> {
        let held = self.held.remove(&account_id)?;
        self.expiries.remove(&(held.expires_at_ms(), account_id));
        Some(held)
    }

    /// The soonest expiry of a held state but this device's own live one
    /// (`own_join`), which never expires while it runs: at most that one
    /// entry is skipped.
    fn next_expiry_ms(&self, own_join: Option<VoiceJoinId>) -> Option<u64> {
        self.expiries
            .iter()
            .find(|(_, account_id)| {
                self.held
                    .get(account_id)
                    .is_none_or(|held| own_join != Some(held.state.unsigned.join_id))
            })
            .map(|(at, _)| *at)
    }

    /// The writer queue of every live session whose peer may read `topic`.
    fn readers_of(&self, topic: &RoomScopeId) -> Vec<WriterQueue> {
        self.session_queues(topic, None, None)
            .into_iter()
            .map(|(_, queue)| queue)
            .collect()
    }

    /// The writer queue of every live session but `except_session` whose
    /// peer may read `topic`: where a state another session brought goes on,
    /// the other devices of its sender's account included (see the module
    /// doc's "Sessions").
    fn readers_but_session(&self, topic: &RoomScopeId, except_session: u64) -> Vec<WriterQueue> {
        self.sessions
            .iter()
            .rev()
            .filter(|session| {
                session.id != except_session && session.readers.reads(session.peer, topic)
            })
            .filter_map(|session| session.queue.upgrade())
            .collect()
    }

    /// [`Self::readers_of`] with each queue's peer, newest session first.
    /// Every session of a peer, not only its newest: each device of a peer
    /// account holds a session of its own (ADR 0055 plan slice S37d) and a
    /// book of its own, so each online device of the account hears what the
    /// account is sent (test round 1, T1).
    fn session_queues(
        &self,
        topic: &RoomScopeId,
        except: Option<AccountId>,
        except_session: Option<u64>,
    ) -> Vec<(AccountId, WriterQueue)> {
        self.sessions
            .iter()
            .rev()
            .filter(|session| {
                Some(session.peer) != except
                    && Some(session.id) != except_session
                    && session.readers.reads(session.peer, topic)
            })
            .filter_map(|session| Some((session.peer, session.queue.upgrade()?)))
            .collect()
    }

    /// Has the Space's task, if it runs, read its next due time again.
    fn wake(&self) {
        if let Some(wake) = &self.wake {
            wake.notify_one();
        }
    }
}

impl ScopedVoicePresence {
    fn state(&self) -> MutexGuard<'_, PresenceState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows the changes of who is in which voice channel, this device
    /// included, and of their flags: the value moves at each change.
    pub(super) fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Plan slices S44e and S45b: the writer queue of every live session in
    /// `room_id` of every peer but `except` that may read `topic`, excluding
    /// `except_session` when forwarding a device's state, with its
    /// peer (see the module doc's "Sessions").
    pub(super) fn session_queues(
        &self,
        room_id: RoomId,
        topic: &RoomScopeId,
        except: Option<AccountId>,
        except_session: Option<u64>,
    ) -> Vec<(AccountId, WriterQueue)> {
        self.state()
            .rooms
            .get(&room_id)
            .map(|room| room.session_queues(topic, except, except_session))
            .unwrap_or_default()
    }

    /// Plan slice S44e (ADR 0055 owner decision 81): the path and round-trip
    /// time of this device's newest live session with `peer` in `room_id`,
    /// read now; `None` without one, or when its link cannot tell.
    pub(super) fn peer_link(
        &self,
        room_id: RoomId,
        peer: AccountId,
    ) -> Option<ScopedLinkTransport> {
        let link = {
            let presence = self.state();
            let room = presence.rooms.get(&room_id)?;
            room.sessions
                .iter()
                .rev()
                .find(|session| session.peer == peer && session.queue.upgrade().is_some())
                .map(|session| Arc::clone(&session.link))?
        };
        link.transport()
    }

    /// Authenticated sync-session identities, independent of presence sharing
    /// and expiry. Only live writer owners count; path reads happen elsewhere.
    pub(super) fn connected_identity_candidates(
        &self,
        limit: usize,
    ) -> Vec<(RoomId, AccountId, hub_core::ids::IrohEndpointId)> {
        let sessions = {
            let state = self.state();
            state
                .rooms
                .iter()
                .flat_map(|(room_id, room)| {
                    room.sessions
                        .iter()
                        .filter(|session| session.queue.upgrade().is_some())
                        .map(|session| (*room_id, session.peer, Arc::clone(&session.link)))
                })
                .take(limit)
                .collect::<Vec<_>>()
        };
        sessions
            .into_iter()
            .map(|(room, peer, link)| (room, peer, link.remote().endpoint_id()))
            .collect()
    }

    /// This device's own last state in `room_id` and its channel's topic,
    /// while it takes part there.
    pub(super) fn own_state(&self, room_id: RoomId) -> Option<(RoomScopeId, SignedVoiceState)> {
        let presence = self.state();
        let join = presence
            .local
            .as_ref()
            .filter(|join| join.room_id == room_id)?;
        Some((join.topic, join.state.clone()))
    }

    /// This device's own participation, if it takes part anywhere.
    pub(super) fn local_participation(&self) -> Option<LocalVoiceParticipation> {
        let presence = self.state();
        let join = presence.local.as_ref()?;
        let unsigned = &join.state.unsigned;
        let flags = join.flags();
        Some(LocalVoiceParticipation {
            device: Arc::clone(&join.device),
            account_id: unsigned.account_id,
            room_id: join.room_id,
            channel_id: unsigned.channel_id,
            join_id: unsigned.join_id,
            muted: flags.contains(VoiceStateFlags::SELF_MUTED),
            deafened: flags.contains(VoiceStateFlags::SELF_DEAFENED),
        })
    }

    /// Every live participation in `channel_id` of `room_id` now, this
    /// device's own included, in account order.
    pub(super) fn live_participations(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Vec<VoiceParticipation> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let presence = self.state();
        let Some(room) = presence.rooms.get(&room_id) else {
            return Vec::new();
        };
        let own_join = own_join(&presence, room_id);
        room.held
            .values()
            .filter(|held| {
                held.state.unsigned.channel_id == channel_id && held.is_live(own_join, now_ms)
            })
            .map(|held| VoiceParticipation::of(&held.state))
            .collect()
    }

    /// `account_id`'s live participation in `room_id` now, if it takes part
    /// there.
    pub(super) fn live_participation(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Option<VoiceParticipation> {
        let now_ms = presence_now_ms()?;
        let presence = self.state();
        let held = presence.rooms.get(&room_id)?.held.get(&account_id)?;
        held.is_live(own_join(&presence, room_id), now_ms)
            .then(|| VoiceParticipation::of(&held.state))
    }

    /// This device joins `channel_id` of `room_id` as `account_id`, under
    /// `join_id`, leaving the channel it is in first; nothing when it is in
    /// `channel_id` already. The new state and a request for the channel's
    /// states go to every session whose peer reads the channel. The state says
    /// this build takes forwarded audio, when the join began and the
    /// `capacity` step it can forward at (P-VOICE-FORWARDERS).
    #[allow(clippy::too_many_arguments)]
    fn join(
        &self,
        device: &Arc<DeviceKeyBundle>,
        account_id: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        join_id: VoiceJoinId,
        capacity: u8,
        now_ms: u64,
    ) -> Result<Effects, ScopedRoomError> {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let mut effects = Effects::default();
        let mut flags = VoiceStateFlags::NONE;
        let mut created_at_ms = now_ms;
        let mut left = None;
        if let Some(previous) = local.as_ref() {
            let unsigned = &previous.state.unsigned;
            if previous.room_id == room_id && unsigned.channel_id == channel_id {
                return Ok(effects);
            }
            let leaving = previous.next(VoiceStateFlags::LEAVING, now_ms)?;
            // The share stays in the channel it was in.
            flags = previous.flags();
            created_at_ms = created_at_ms.max(leaving.unsigned.created_at_ms.saturating_add(1));
            left = Some((previous.room_id, previous.topic, leaving));
        }
        let unsigned = VoiceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            join_id,
            sequence: 1,
            flags,
            created_at_ms,
            ext: VoiceStateExt {
                voice_features: Some(VoiceFeatures::FORWARDED_RECEIVE),
                forward_capacity: (capacity > 0).then_some(capacity),
                joined_at_ms: Some(created_at_ms),
                ..VoiceStateExt::default()
            },
        };
        let topic = unsigned.topic()?;
        let joined = device.sign_voice_state(unsigned)?;

        if let Some((left_room_id, left_topic, leaving)) = left {
            let room = rooms.entry(left_room_id).or_default();
            let frames = state_frames(left_topic, std::slice::from_ref(&leaving));
            room.hold(
                leaving,
                left_topic,
                effects.changed.entry(left_room_id).or_default(),
            );
            effects.outgoing.push(Outgoing {
                queues: room.readers_of(&left_topic),
                frames,
            });
            room.wake();
        }
        let room = rooms.entry(room_id).or_default();
        let mut frames = state_frames(topic, std::slice::from_ref(&joined));
        room.hold(
            joined.clone(),
            topic,
            effects.changed.entry(room_id).or_default(),
        );
        frames.push(voice_frame(RoomScopedFrameKind::VoiceStateRequest {
            topic,
        }));
        effects.outgoing.push(Outgoing {
            queues: room.readers_of(&topic),
            frames,
        });
        room.wake();
        *local = Some(LocalJoin {
            device: Arc::clone(device),
            room_id,
            topic,
            state: joined,
            pending: None,
        });
        Ok(effects)
    }

    /// This device leaves the voice channel it is in with a leaving state;
    /// nothing when it is in none.
    fn leave(&self, now_ms: u64) -> Result<Effects, ScopedRoomError> {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let mut effects = Effects::default();
        let Some(join) = local.as_ref() else {
            return Ok(effects);
        };
        let leaving = join.next(VoiceStateFlags::LEAVING, now_ms)?;
        let (room_id, topic) = (join.room_id, join.topic);
        *local = None;
        let room = rooms.entry(room_id).or_default();
        let frames = state_frames(topic, std::slice::from_ref(&leaving));
        room.hold(leaving, topic, effects.changed.entry(room_id).or_default());
        effects.outgoing.push(Outgoing {
            queues: room.readers_of(&topic),
            frames,
        });
        room.wake();
        Ok(effects)
    }

    /// This device's participation takes `flags`: authored now, or held
    /// back until [`VOICE_CHANGE_INTERVAL_MS`] has passed since its last
    /// state while the Space's task runs to author it then.
    fn set_flags(&self, flags: VoiceStateFlags, now_ms: u64) -> Result<Effects, ScopedRoomError> {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let effects = Effects::default();
        let Some(join) = local.as_mut() else {
            return Err(ScopedRoomError::NotInVoiceChannel);
        };
        if join.flags() == flags {
            return Ok(effects);
        }
        let ext = join.ext().clone();
        publish_local_change(join, rooms, flags, ext, now_ms, true)
    }

    fn media_state(
        &self,
        join_id: VoiceJoinId,
        change: MediaPresence,
        now_ms: u64,
    ) -> Result<Effects, ScopedRoomError> {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let join = local
            .as_mut()
            .filter(|join| join.state.unsigned.join_id == join_id)
            .ok_or(ScopedRoomError::NotInVoiceChannel)?;
        let mut ext = join.ext().clone();
        let flags = join.flags();
        // The hub reports every published track, the screen's sound too.
        let MediaPresence::PublishedTracks(tracks) = change;
        ext.tracks = (!tracks.is_empty()).then_some(tracks);
        if ext == *join.ext() && flags == join.flags() {
            return Ok(Effects::default());
        }
        publish_local_change(join, rooms, flags, ext, now_ms, true)
    }

    /// P-VOICE-FORWARDERS: this device's participation reports `capacity`
    /// and whether it forwards, in a new state at once when either changed;
    /// nothing when it takes part nowhere. Its link manager calls this on a
    /// change only, a capacity change at most every ten seconds.
    pub(super) fn set_forwarding(
        &self,
        app: &HubApp,
        capacity: u8,
        forwarding: bool,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        self.forwarding_state(capacity, forwarding, now_ms)?
            .apply(app);
        Ok(())
    }

    fn forwarding_state(
        &self,
        capacity: u8,
        forwarding: bool,
        now_ms: u64,
    ) -> Result<Effects, ScopedRoomError> {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let effects = Effects::default();
        let Some(join) = local.as_mut() else {
            return Ok(effects);
        };
        let mut ext = join.ext().clone();
        ext.forward_capacity = (capacity > 0).then_some(capacity);
        ext.forwarding = forwarding.then_some(());
        if ext == *join.ext() {
            return Ok(effects);
        }
        let flags = join.flags();
        publish_local_change(join, rooms, flags, ext, now_ms, false)
    }

    /// P-VOICE-FORWARDERS: every live participant of `channel_id` in
    /// `room_id` as the large call's rules read it, this device's own
    /// included, in account order.
    pub(super) fn call_members(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Vec<CallMember> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let presence = self.state();
        let Some(room) = presence.rooms.get(&room_id) else {
            return Vec::new();
        };
        let own_join = own_join(&presence, room_id);
        room.held
            .values()
            .filter(|held| {
                held.state.unsigned.channel_id == channel_id && held.is_live(own_join, now_ms)
            })
            .map(|held| CallMember::of(&held.state))
            .collect()
    }

    /// The Space's due work at `now_ms`: drops every state that expired, this
    /// device's own live one excepted, and authors this device's held-back
    /// change or heartbeat there when due.
    fn tick(&self, room_id: RoomId, now_ms: u64) -> Effects {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let mut effects = Effects::default();
        let Some(room) = rooms.get_mut(&room_id) else {
            return effects;
        };
        let mut changed = BTreeSet::new();
        let own_join = local
            .as_ref()
            .filter(|join| join.room_id == room_id)
            .map(|join| join.state.unsigned.join_id);
        // Only the due entries are visited; this device's own live state stays.
        let due: Vec<(u64, AccountId)> = room
            .expiries
            .iter()
            .take_while(|(at, _)| *at <= now_ms)
            .copied()
            .collect();
        for (_, account_id) in due {
            let own = room
                .held
                .get(&account_id)
                .is_some_and(|held| own_join == Some(held.state.unsigned.join_id));
            if !own && let Some(held) = room.remove_held(account_id) {
                changed.extend(held.shown().map(|(channel_id, ..)| channel_id));
            }
        }

        let mut unsignable = false;
        if let Some(join) = local.as_mut().filter(|join| join.room_id == room_id) {
            let created_at_ms = join.state.unsigned.created_at_ms;
            // CLK-A11: a state signed on a clock since set back is due at once.
            let ahead = super::space_presence::own_state_ahead(now_ms, created_at_ms);
            let change_due =
                ahead || now_ms >= created_at_ms.saturating_add(VOICE_CHANGE_INTERVAL_MS);
            let heartbeat_due =
                ahead || now_ms >= created_at_ms.saturating_add(VOICE_HEARTBEAT_INTERVAL_MS);
            let due = match &join.pending {
                Some((flags, _)) if change_due => Some(*flags),
                None if heartbeat_due => Some(join.state.unsigned.flags),
                _ => None,
            };
            if let Some(flags) = due {
                match join.next(flags, now_ms) {
                    Ok(next) => {
                        join.state = next.clone();
                        join.pending = None;
                        let frames = state_frames(join.topic, std::slice::from_ref(&next));
                        room.hold(next, join.topic, &mut changed);
                        effects.outgoing.push(Outgoing {
                            queues: room.readers_of(&join.topic),
                            frames,
                        });
                    }
                    Err(error) => {
                        tracing::debug!(
                            room = ?room_id,
                            ?error,
                            "scoped voice presence: this device's next state did not sign; it \
                             leaves its voice channel"
                        );
                        changed.insert(join.state.unsigned.channel_id);
                        room.remove_held(join.state.unsigned.account_id);
                        unsignable = true;
                    }
                }
            }
        }
        if unsignable {
            *local = None;
        }
        effects.changed.insert(room_id, changed);
        effects
    }

    /// When the Space's task next has work, in presence milliseconds: the
    /// soonest expiry of a state the book holds, this device's own live one
    /// excepted, or this device's next held-back change or heartbeat there.
    fn next_due_ms(&self, room_id: RoomId, now_ms: u64) -> Option<u64> {
        let presence = self.state();
        let room = presence.rooms.get(&room_id)?;
        let own = presence
            .local
            .as_ref()
            .filter(|join| join.room_id == room_id);
        let expiries = room
            .next_expiry_ms(own.map(|join| join.state.unsigned.join_id))
            .into_iter();
        let local = own.map(|join| {
            let interval = if join.pending.is_some() {
                VOICE_CHANGE_INTERVAL_MS
            } else {
                VOICE_HEARTBEAT_INTERVAL_MS
            };
            let created_at_ms = join.state.unsigned.created_at_ms;
            // CLK-A11: never wait for a state signed on a clock since set back.
            if super::space_presence::own_state_ahead(now_ms, created_at_ms) {
                now_ms
            } else {
                created_at_ms.saturating_add(interval)
            }
        });
        expiries.chain(local).min()
    }

    /// Whether `unsigned` supersedes what the book holds for its account now,
    /// or the book holds nothing for it.
    fn supersedes_held(&self, unsigned: &VoiceStateUnsigned) -> bool {
        let presence = self.state();
        presence
            .rooms
            .get(&unsigned.room_id)
            .and_then(|room| room.held.get(&unsigned.account_id))
            .is_none_or(|held| unsigned.supersedes(&held.state.unsigned))
    }

    /// Takes `states`, each already validated, which the session
    /// `from_session` brought on `topic` in `room_id`: every one still
    /// superseding what the book holds is held, and forwarded over every
    /// other session whose peer may read the channel.
    fn admit(
        &self,
        room_id: RoomId,
        from_session: u64,
        topic: RoomScopeId,
        states: Vec<SignedVoiceState>,
    ) -> Effects {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let room = rooms.entry(room_id).or_default();
        let mut changed = BTreeSet::new();
        let mut taken = Vec::new();
        for state in states {
            let unsigned = &state.unsigned;
            let supersedes = room
                .held
                .get(&unsigned.account_id)
                .is_none_or(|held| unsigned.supersedes(&held.state.unsigned));
            if !supersedes {
                continue;
            }
            // Another device of the local account took part in the Space
            // after this one: one presence per account per Space.
            let replaces_own = local.as_ref().is_some_and(|join| {
                join.room_id == room_id && join.state.unsigned.account_id == unsigned.account_id
            });
            if replaces_own {
                *local = None;
            }
            room.hold(state.clone(), topic, &mut changed);
            taken.push(state);
        }
        let mut effects = Effects::default();
        if !taken.is_empty() {
            effects.outgoing.push(Outgoing {
                queues: room.readers_but_session(&topic, from_session),
                frames: state_frames(topic, &taken),
            });
            // A new expiry to wait for.
            room.wake();
        }
        effects.changed.insert(room_id, changed);
        effects
    }

    /// The live states the book holds on `topic` in `room_id` at `now_ms`.
    fn live_states(
        &self,
        room_id: RoomId,
        topic: &RoomScopeId,
        now_ms: u64,
    ) -> Vec<SignedVoiceState> {
        let presence = self.state();
        let Some(room) = presence.rooms.get(&room_id) else {
            return Vec::new();
        };
        let own_join = presence
            .local
            .as_ref()
            .filter(|join| join.room_id == room_id)
            .map(|join| join.state.unsigned.join_id);
        room.held
            .values()
            .filter(|held| held.topic == *topic && held.is_live(own_join, now_ms))
            .map(|held| held.state.clone())
            .collect()
    }

    /// The flags this device's own participation asks for now, if it takes
    /// part anywhere.
    fn local_flags(&self) -> Option<VoiceStateFlags> {
        self.state().local.as_ref().map(LocalJoin::flags)
    }

    /// T13: `channel_id`'s live participants in `room_id` that share their
    /// screen, by (account id, device id), in account order, this device's
    /// own by the flags it asks for now.
    pub(super) fn streamers(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Vec<(AccountId, DeviceId)> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let presence = self.state();
        let Some(room) = presence.rooms.get(&room_id) else {
            return Vec::new();
        };
        let own = presence
            .local
            .as_ref()
            .filter(|join| join.room_id == room_id);
        let own_join = own.map(|join| join.state.unsigned.join_id);
        room.held
            .values()
            .filter(|held| {
                held.state.unsigned.channel_id == channel_id && held.is_live(own_join, now_ms)
            })
            .filter(|held| {
                let unsigned = &held.state.unsigned;
                own.filter(|join| join.state.unsigned.join_id == unsigned.join_id)
                    .map_or(&unsigned.ext, LocalJoin::ext)
                    .tracks()
                    .contains(PublishedTracks::SCREEN)
            })
            .map(|held| {
                (
                    held.state.unsigned.account_id,
                    held.state.unsigned.device_id,
                )
            })
            .collect()
    }

    /// `channel_id`'s live participants in `room_id`, in account order, this
    /// device's own with the flags it asks for now.
    pub(super) fn participants(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Vec<ScopedVoiceParticipant> {
        let Some(now_ms) = presence_now_ms() else {
            return Vec::new();
        };
        let presence = self.state();
        let Some(room) = presence.rooms.get(&room_id) else {
            return Vec::new();
        };
        let own = presence
            .local
            .as_ref()
            .filter(|join| join.room_id == room_id);
        let own_join = own.map(|join| join.state.unsigned.join_id);
        room.held
            .values()
            .filter(|held| {
                held.state.unsigned.channel_id == channel_id && held.is_live(own_join, now_ms)
            })
            .map(|held| {
                let unsigned = &held.state.unsigned;
                let flags = own
                    .filter(|join| join.state.unsigned.join_id == unsigned.join_id)
                    .map_or(unsigned.flags, LocalJoin::flags);
                ScopedVoiceParticipant {
                    can_stream: false,
                    account_id: unsigned.account_id,
                    // Named by the projection, which reads the Space's cards.
                    display_name: None,
                    device_id: unsigned.device_id,
                    video: own
                        .filter(|join| join.state.unsigned.join_id == unsigned.join_id)
                        .map_or(&unsigned.ext, LocalJoin::ext)
                        .tracks()
                        .contains(PublishedTracks::CAMERA),
                    muted: flags.contains(VoiceStateFlags::SELF_MUTED),
                    deafened: flags.contains(VoiceStateFlags::SELF_DEAFENED),
                    since_ms: held.since_ms,
                    // Flagged by the projection, which reads the blocks.
                    blocked: false,
                }
            })
            .collect()
    }

    /// Test-only: takes `states` on `topic` in `room_id`, as a session hands
    /// over states that passed validation.
    #[cfg(test)]
    pub(super) fn admit_validated(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        states: Vec<SignedVoiceState>,
    ) {
        let _ = self.admit(room_id, 0, topic, states);
    }

    /// Test-only: whether `room_id`'s book holds a state of `account_id`, a
    /// leaving or expired one included -- what tells a sweep or a drop from
    /// a participant list merely leaving an expired state out.
    #[cfg(test)]
    pub(super) fn holds_state_of(&self, room_id: RoomId, account_id: AccountId) -> bool {
        self.state()
            .rooms
            .get(&room_id)
            .is_some_and(|room| room.held.contains_key(&account_id))
    }

    /// Every participation the book shows in `room_id`, expired or not, this
    /// device's own included: its account, channel and join.
    fn participations(&self, room_id: RoomId) -> Vec<(AccountId, RoomChannelId, VoiceJoinId)> {
        let presence = self.state();
        presence
            .rooms
            .get(&room_id)
            .map(|room| {
                room.held
                    .iter()
                    .filter_map(|(account_id, held)| {
                        held.shown()
                            .map(|(channel_id, join_id, ..)| (*account_id, channel_id, join_id))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Drops the participations `lost` names, by account and join, that the
    /// book still holds in `room_id` -- this device's own included.
    fn drop_participations(&self, room_id: RoomId, lost: &[(AccountId, VoiceJoinId)]) -> Effects {
        let mut presence = self.state();
        let PresenceState { rooms, local } = &mut *presence;
        let mut effects = Effects::default();
        let Some(room) = rooms.get_mut(&room_id) else {
            return effects;
        };
        let mut changed = BTreeSet::new();
        for (account_id, join_id) in lost {
            let still_held = room
                .held
                .get(account_id)
                .is_some_and(|held| held.state.unsigned.join_id == *join_id);
            if !still_held {
                continue;
            }
            if let Some(held) = room.remove_held(*account_id) {
                changed.extend(held.shown().map(|(channel_id, ..)| channel_id));
            }
            let own = local.as_ref().is_some_and(|join| {
                join.room_id == room_id && join.state.unsigned.join_id == *join_id
            });
            if own {
                *local = None;
            }
        }
        effects.changed.insert(room_id, changed);
        effects
    }

    /// Registers `session` with `room_id`'s book, starting the Space's task
    /// when it runs none yet.
    fn register(&self, app: &Arc<HubApp>, room_id: RoomId, session: VoiceSession) {
        let mut presence = self.state();
        let room = presence.rooms.entry(room_id).or_default();
        room.sessions.push(session);
        if room.wake.is_some() {
            return;
        }
        let wake = Arc::new(Notify::new());
        let live = app.scoped_room_runtime.subscribe_live(room_id);
        tokio::spawn(run_room(
            Arc::downgrade(app),
            room_id,
            live,
            Arc::clone(&wake),
        ));
        room.wake = Some(wake);
    }

    fn unregister(&self, room_id: RoomId, session: u64) {
        let mut presence = self.state();
        if let Some(room) = presence.rooms.get_mut(&room_id) {
            room.sessions.retain(|registered| registered.id != session);
        }
    }
}

/// One session's part in its Space's voice presence (see the module doc's
/// "Sessions"): registered with the book for the session's lifetime and
/// withdrawn when dropped, however the session ends.
pub(super) struct SessionVoice {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    pub(super) session: u64,
    readers: gossip::GossipReaders,
    /// This device, whose own states are never taken from a peer.
    local: (AccountId, DeviceId),
}

impl Drop for SessionVoice {
    fn drop(&mut self) {
        self.app
            .scoped_room_runtime
            .voice_presence()
            .unregister(self.room_id, self.session);
    }
}

impl SessionVoice {
    /// Registers a session with `peer` over `link`, whose frames go through
    /// `queue` and whose room's topic neighbours `gossip` knows, with its
    /// Space's book, before the session reads its first frame.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        link: &Arc<dyn ScopedLink>,
        queue: &WriterQueue,
        gossip: &gossip::SessionGossip,
        device: &DeviceKeyBundle,
    ) -> Result<Self, ScopedSyncError> {
        let account_id = app
            .store()
            .local_identity()
            .map_err(ScopedRoomError::from)?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        let session = NEXT_VOICE_SESSION.fetch_add(1, Ordering::Relaxed);
        let readers = gossip.readers();
        let registered = VoiceSession {
            id: session,
            peer,
            queue: queue.downgrade(),
            readers: readers.clone(),
            link: Arc::clone(link),
        };
        app.scoped_room_runtime
            .voice_presence()
            .register(app, room_id, registered);
        Ok(Self {
            app: Arc::clone(app),
            room_id,
            peer,
            session,
            readers,
            local: (account_id, device.device_id()),
        })
    }

    /// Asks the peer for the states of every voice channel this device and
    /// the peer both read (frame 25), as the session starts.
    pub(super) fn request_channels(&self, queue: &WriterQueue) -> Result<(), ScopedSyncError> {
        self.request_channels_on(queue, |_| true)
    }

    /// Plan slice S44e: `gained` are the topics the peer may read now and
    /// could not before (`gossip::PeerTopicsWatch`) -- a device joining a
    /// Space knows none of its channels as its first session starts, so it
    /// could neither ask nor be told then. Asks the peer for the states of
    /// every voice channel this device reads among them, and sends it this
    /// device's own state when it takes part in one of them: the peer's own
    /// request, if it sent one, came before it could be answered.
    pub(super) fn topics_gained(
        &self,
        gained: &BTreeSet<RoomScopeId>,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        self.request_channels_on(queue, |topic| gained.contains(topic))?;
        let presence = self.app.scoped_room_runtime.voice_presence();
        if let Some((topic, state)) = presence.own_state(self.room_id)
            && gained.contains(&topic)
            && self.readers.reads(self.peer, &topic)
        {
            for frame in state_frames(topic, &[state]) {
                queue.enqueue_control(frame)?;
            }
        }
        Ok(())
    }

    /// Asks the peer for the states of every voice channel this device and
    /// the peer both read whose topic `wanted` picks (frame 25).
    fn request_channels_on(
        &self,
        queue: &WriterQueue,
        wanted: impl Fn(&RoomScopeId) -> bool,
    ) -> Result<(), ScopedSyncError> {
        let state = governance::state(&self.app, self.room_id)?;
        for channel_id in projection::known_channel_ids(&self.app, self.room_id)? {
            let channel = authoring::channel_scope(self.room_id, channel_id);
            let topic = derive_room_scope_id(&channel)?;
            if !wanted(&topic) || !self.readers.reads(self.peer, &topic) {
                continue;
            }
            // An app room's live session is a voice session too (note 33, S7r2).
            let voice = matches!(
                state.channel_type(channel_id),
                Some(RoomChannelType::VOICE | RoomChannelType::APP)
            );
            if voice && state.channel_access(self.local.0, channel_id).is_some() {
                queue.enqueue_control(voice_frame(RoomScopedFrameKind::VoiceStateRequest {
                    topic,
                }))?;
            }
        }
        Ok(())
    }

    /// Takes the states of a `VoiceState` frame the peer sent on `topic`:
    /// each validated before anything uses it, the valid new ones held and
    /// forwarded (see the module doc's "Sessions"). Nothing when the peer
    /// may not read `topic`.
    pub(super) fn received(&self, topic: RoomScopeId, states: Vec<SignedVoiceState>) {
        if !self.readers.reads(self.peer, &topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let presence = self.app.scoped_room_runtime.voice_presence();
        let valid: Vec<SignedVoiceState> = states
            .into_iter()
            .filter(|state| self.is_valid(presence, state, now_ms))
            .collect();
        if valid.is_empty() {
            return;
        }
        presence
            .admit(self.room_id, self.session, topic, valid)
            .apply(&self.app);
    }

    /// Whether `state` is a fresh state of this session's Space, of another
    /// device than this one, superseding what the book holds for its
    /// account, signed by its participant device and of a participant with
    /// voice standing in its channel -- checked in that order, cheapest
    /// first.
    fn is_valid(
        &self,
        presence: &ScopedVoicePresence,
        state: &SignedVoiceState,
        now_ms: u64,
    ) -> bool {
        let unsigned = &state.unsigned;
        unsigned.room_id == self.room_id
            && (unsigned.account_id, unsigned.device_id) != self.local
            && unsigned.is_fresh_at(now_ms)
            && now_ms < unsigned.created_at_ms.saturating_add(VOICE_STATE_EXPIRY_MS)
            && presence.supersedes_held(unsigned)
            && signed_by_participant(&self.app, state)
            && has_voice_standing(&self.app, unsigned)
    }

    /// Answers the peer's `VoiceStateRequest` for `topic` with the live
    /// states the book holds there, when the peer may read it.
    pub(super) fn requested(
        &self,
        topic: RoomScopeId,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        let states =
            self.app
                .scoped_room_runtime
                .voice_presence()
                .live_states(self.room_id, &topic, now_ms);
        for frame in state_frames(topic, &states) {
            queue.enqueue_control(frame)?;
        }
        Ok(())
    }
}

enum MediaPresence {
    /// The tracks the hub publishes now; presence follows the hub.
    PublishedTracks(PublishedTracks),
}

fn publish_local_change(
    join: &mut LocalJoin,
    rooms: &mut BTreeMap<RoomId, RoomPresence>,
    flags: VoiceStateFlags,
    ext: VoiceStateExt,
    now_ms: u64,
    throttled: bool,
) -> Result<Effects, ScopedRoomError> {
    let mut effects = Effects::default();
    let room = rooms.entry(join.room_id).or_default();
    let changed = effects.changed.entry(join.room_id).or_default();
    changed.insert(join.state.unsigned.channel_id);
    if throttled
        && now_ms
            < join
                .state
                .unsigned
                .created_at_ms
                .saturating_add(VOICE_CHANGE_INTERVAL_MS)
        && room.wake.is_some()
    {
        join.pending = if flags == join.state.unsigned.flags && ext == join.state.unsigned.ext {
            None
        } else {
            Some((flags, ext))
        };
        room.wake();
        return Ok(effects);
    }
    let next = join.next_with(flags, ext, now_ms)?;
    join.state = next.clone();
    join.pending = None;
    let (room_id, topic) = (join.room_id, join.topic);
    let room = rooms.entry(room_id).or_default();
    let frames = state_frames(topic, std::slice::from_ref(&next));
    room.hold(next, topic, effects.changed.entry(room_id).or_default());
    effects.outgoing.push(Outgoing {
        queues: room.readers_of(&topic),
        frames,
    });
    room.wake();
    Ok(effects)
}

impl ScopedRoomUseCases {
    /// Joins `channel_id`, a voice channel of `room_id`, on this device
    /// (plan slice V4, ADR 0055 owner decisions 43 and 45; see
    /// `voice_presence`'s module doc): leaves the voice channel it is in
    /// first, keeping its mute and deafen flags, authors the first state of
    /// a new participation, sends it to every session whose peer reads the
    /// channel and asks each for the channel's states. `device` keeps
    /// signing the participation's heartbeats until it ends. Nothing when
    /// this device is in `channel_id` already. Refused before anything is
    /// signed with [`ScopedRoomError::NoVoiceStanding`] when the local
    /// account has no voice standing there, and with
    /// [`ScopedRoomError::VoiceCallFull`] when the call holds 75 already or
    /// its members' connections cannot carry one more (P-VOICE-FORWARDERS
    /// section 3.10).
    pub fn join_voice(
        &self,
        device: &Arc<DeviceKeyBundle>,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(), ScopedRoomError> {
        let account_id = self.local_account_id()?;
        if governance::committed_state(&self.app, room_id)?
            .voice_standing(account_id, channel_id)
            .is_none()
        {
            return Err(ScopedRoomError::NoVoiceStanding {
                room_id,
                channel_id,
                account_id,
            });
        }
        // A call the person joins ends a mini app's live session first: its
        // silent media must never carry into the call (note 33, S7r3).
        if !self.app.scoped_app_realtime.holds(room_id, channel_id) {
            self.leave_app_realtime()?;
        }
        let presence = self.app.scoped_room_runtime.voice_presence();
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let capacity = voice_links::local_capacity(&self.app, 2);
        let rejoin = presence
            .local_participation()
            .is_some_and(|local| local.room_id == room_id && local.channel_id == channel_id);
        if !rejoin {
            let members: Vec<CallMember> = presence
                .call_members(room_id, channel_id)
                .into_iter()
                .filter(|member| member.speaker.account_id != account_id)
                .collect();
            let joiner = CallMember {
                speaker: VoiceSpeaker {
                    account_id,
                    device_id: device.device_id(),
                },
                features: VoiceFeatures::FORWARDED_RECEIVE,
                capacity,
                forwarding: false,
                joined_at_ms: now_ms,
            };
            let reason = match join_verdict(&members, &joiner) {
                JoinVerdict::Join => None,
                JoinVerdict::CallFull => Some(voice_links::ScopedVoiceCallFull::Participants),
                JoinVerdict::CapacityFull => Some(voice_links::ScopedVoiceCallFull::Capacity),
                JoinVerdict::NeedsUpdate => Some(voice_links::ScopedVoiceCallFull::NeedsUpdate),
            };
            if let Some(reason) = reason {
                return Err(ScopedRoomError::VoiceCallFull {
                    room_id,
                    channel_id,
                    reason,
                });
            }
        }
        let mut join_id = [0_u8; 16];
        OsEntropy.fill(&mut join_id)?;
        presence
            .join(
                device,
                account_id,
                room_id,
                channel_id,
                VoiceJoinId::from_bytes(join_id),
                capacity,
                now_ms,
            )?
            .apply(&self.app);
        Ok(())
    }

    /// Waits for a recent join's local roster and channel authority before
    /// entering the call slot. `join_voice` checks standing again before signing.
    pub async fn await_voice_join_standing(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(), ScopedRoomError> {
        use VoiceJoinReadiness::{AwaitingAuthority, Denied, Ready};

        let account_id = self.local_account_id()?;
        let refusal = || ScopedRoomError::NoVoiceStanding {
            room_id,
            channel_id,
            account_id,
        };
        let runtime = &self.app.scoped_room_runtime;
        let read = || {
            crate::run_store_work(|| -> Result<VoiceJoinReadiness, ScopedRoomError> {
                let recently_joined = runtime.joining_issuer(room_id).is_some();
                // Take the opening flag before reading governance so a completed
                // exchange cannot settle an older snapshot of the channel.
                let opening_settled = recently_joined && runtime.room_exchanged(room_id);
                let state = match governance::committed_state(&self.app, room_id) {
                    Ok(state) => state,
                    Err(ScopedRoomError::SpaceNotFound { .. }) if recently_joined => {
                        return Ok(AwaitingAuthority);
                    }
                    Err(error) => return Err(error),
                };
                if state.voice_standing(account_id, channel_id).is_some() {
                    return Ok(Ready);
                }
                let channel_type = state.channel_type(channel_id);
                if !recently_joined
                    || state.is_archived()
                    || state.is_banned(account_id)
                    || state.is_channel_archived(channel_id)
                    || !matches!(
                        channel_type,
                        None | Some(RoomChannelType::VOICE | RoomChannelType::APP)
                    )
                {
                    return Ok(Denied);
                }
                if !state.is_member(account_id) {
                    // The issuer can confirm a first join before sync delivers
                    // the acceptance back to the local roster.
                    return Ok(if state.founded_here(account_id) {
                        Denied
                    } else {
                        AwaitingAuthority
                    });
                }
                // Opening exchanges settle the peer's channel catalog and heads.
                // A committed epoch may precede a grant in that channel history.
                if (opening_settled && channel_type.is_some())
                    || !state.permission_of(account_id).is_some_and(|permissions| {
                        permissions.contains(RoomPermissions::JOIN_VOICE)
                    })
                {
                    return Ok(Denied);
                }
                Ok(AwaitingAuthority)
            })
        };
        match read()? {
            Ready => return Ok(()),
            Denied => return Err(refusal()),
            AwaitingAuthority => {}
        }
        // Subscribe before the second read to catch a commit or completed
        // opening racing the first.
        let mut live = runtime.subscribe_live(room_id);
        let mut invalidations = self.app.subscribe_state_invalidations();
        let catalog = StateInvalidationScope::SpaceChannels { room_id };
        let wait = async {
            let mut standing = read()?;
            while standing == AwaitingAuthority {
                let changed = tokio::select! {
                    event = live.recv() => match event {
                        Ok(admission) => admission.operations.iter().any(|admitted| {
                            let scope = &admitted.operation.unsigned.id_body.scope;
                            scope.kind == RoomScopeKind::SPACE_GOVERNANCE
                                || (scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                                    && scope.channel_id == Some(channel_id))
                        }),
                        Err(broadcast::error::RecvError::Lagged(_)) => true,
                        Err(broadcast::error::RecvError::Closed) => return Ok(Denied),
                    },
                    event = invalidations.recv() => match event {
                        Ok(change) => change.account_id == account_id
                            && change.scopes.as_slice().contains(&catalog),
                        Err(broadcast::error::RecvError::Lagged(_)) => true,
                        Err(broadcast::error::RecvError::Closed) => return Ok(Denied),
                    },
                };
                if changed {
                    standing = read()?;
                }
            }
            Ok(standing)
        };
        match tokio::time::timeout(VOICE_JOIN_ADMISSION_WAIT, wait)
            .await
            .unwrap_or_else(|_| read())?
        {
            Ready => Ok(()),
            AwaitingAuthority | Denied => Err(refusal()),
        }
    }

    /// The voice channel this device takes part in now, by its Space and
    /// channel ids (plan slice V8); `None` when it is in none. Its flags are
    /// its own entry of [`Self::voice_participants`].
    #[must_use]
    pub fn local_voice_channel(&self) -> Option<(RoomId, RoomChannelId)> {
        self.local_voice_call()
            .map(|local| (local.room_id, local.channel_id))
    }

    /// This device's voice call, as [`Self::local_voice_channel`] with its
    /// join.
    #[must_use]
    pub fn local_voice_join(&self) -> Option<(RoomId, RoomChannelId, VoiceJoinId)> {
        self.local_voice_call()
            .map(|local| (local.room_id, local.channel_id, local.join_id))
    }

    /// This device's participation when it is a voice call: an app room's
    /// live session (note 33, S7r3) runs on a participation too, but it is
    /// no call -- no call strip, no "in a call" state, no voice channel.
    fn local_voice_call(&self) -> Option<LocalVoiceParticipation> {
        self.app
            .scoped_room_runtime
            .voice_presence()
            .local_participation()
            .filter(|local| {
                !self
                    .app
                    .scoped_app_realtime
                    .holds(local.room_id, local.channel_id)
            })
    }

    /// Leaves the voice channel this device is in (plan slice V4) with a
    /// leaving state sent to every session whose peer reads it, and stops
    /// its voice session with every voice link (plan slice V5b); nothing
    /// when it is in none.
    pub fn leave_voice(&self) -> Result<(), ScopedRoomError> {
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let left = self.app.scoped_room_runtime.voice_presence().leave(now_ms);
        voice_links::detach_media(&self.app);
        left?.apply(&self.app);
        Ok(())
    }

    /// Sets this device's own mute and deafen flags in the voice channel it
    /// is in (plan slice V4): a new state of its participation, authored at
    /// once, or -- within a second of its last one -- once that second has
    /// passed, the latest flags asked for winning. With media attached the
    /// voice session mutes and deafens at once (plan slice V5b). A screen
    /// share's `STREAMING` stays as it is. Refused with
    /// [`ScopedRoomError::NotInVoiceChannel`] when it is in none.
    pub fn set_voice_flags(&self, muted: bool, deafened: bool) -> Result<(), ScopedRoomError> {
        let presence = self.app.scoped_room_runtime.voice_presence();
        let mut flags = presence
            .local_flags()
            .unwrap_or(VoiceStateFlags::NONE)
            .without(VoiceStateFlags::SELF_MUTED | VoiceStateFlags::SELF_DEAFENED);
        if muted {
            flags = flags | VoiceStateFlags::SELF_MUTED;
        }
        if deafened {
            flags = flags | VoiceStateFlags::SELF_DEAFENED;
        }
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        presence.set_flags(flags, now_ms)?.apply(&self.app);
        voice_links::set_media_flags(&self.app, muted, deafened);
        Ok(())
    }

    /// T13: who shares their screen in `channel_id` of `room_id` now, by
    /// (account id, device id), this device included: the LIVE badge every
    /// reader of the channel shows, in the channel or not.
    #[must_use]
    pub fn voice_streamers(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Vec<(AccountId, DeviceId)> {
        self.app
            .scoped_room_runtime
            .voice_presence()
            .streamers(room_id, channel_id)
    }
}

/// T13: this device's participation shows the tracks its hub publishes now,
/// or none; nothing when it takes part nowhere.
pub(super) fn set_streaming(app: &HubApp, join_id: VoiceJoinId, tracks: PublishedTracks) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    match app.scoped_room_runtime.voice_presence().media_state(
        join_id,
        MediaPresence::PublishedTracks(tracks),
        now_ms,
    ) {
        Ok(effects) => effects.apply(app),
        Err(error) => tracing::debug!(?error, "scoped share presence did not change"),
    }
}

/// One step of a Space's task, decided inside its `select!` and handled
/// outside it.
enum RoomStep {
    Admission(Result<ScopedLiveAdmission, broadcast::error::RecvError>),
    Blocks(Result<crate::StateInvalidation, broadcast::error::RecvError>),
    Woken,
    Due,
}

/// One Space's presence task (see the module doc's "The book"): holds the
/// app weakly, subscribes to the Space's admission broadcast and ends with
/// it, which the app's end closes.
async fn run_room(
    app: Weak<HubApp>,
    room_id: RoomId,
    mut live: broadcast::Receiver<ScopedLiveAdmission>,
    wake: Arc<Notify>,
) {
    let Some(owner) = app.upgrade() else { return };
    let mut invalidations = owner.subscribe_state_invalidations();
    let local = owner
        .scoped_room_runtime
        .local_account_id(owner.store())
        .ok();
    drop(owner);
    loop {
        let due = {
            let Some(app) = app.upgrade() else {
                return;
            };
            let presence = app.scoped_room_runtime.voice_presence();
            let now_ms = presence_now_ms();
            let voice_due = now_ms.and_then(|now_ms| presence.next_due_ms(room_id, now_ms));
            let ring_due = app.scoped_room_runtime.group_calls().next_due(room_id);
            voice_due
                .into_iter()
                .chain(ring_due)
                .min()
                .zip(now_ms)
                .map(|(due_ms, now_ms)| {
                    tokio::time::Instant::now()
                        + Duration::from_millis(due_ms.saturating_sub(now_ms))
                })
        };
        let step = tokio::select! {
            biased;
            admission = live.recv() => RoomStep::Admission(admission),
            invalidation = invalidations.recv() => RoomStep::Blocks(invalidation),
            () = wake.notified() => RoomStep::Woken,
            () = timer_due(due) => RoomStep::Due,
        };
        let Some(app) = app.upgrade() else {
            return;
        };
        match step {
            RoomStep::Blocks(Ok(event)) => {
                if local.is_some_and(|local| super::blocks::changes_blocks(&event, local)) {
                    app.scoped_room_runtime.group_calls().refresh(&app, room_id);
                }
            }
            RoomStep::Blocks(Err(broadcast::error::RecvError::Lagged(_))) => {
                app.scoped_room_runtime.group_calls().refresh(&app, room_id);
            }
            RoomStep::Blocks(Err(broadcast::error::RecvError::Closed)) => return,
            RoomStep::Admission(Ok(admission)) => {
                let may_change_standing = admission
                    .operations
                    .iter()
                    .any(|admitted| changes_standing(&admitted.operation));
                if may_change_standing {
                    drop_lost_standing(&app, room_id);
                }
                app.scoped_room_runtime.group_calls().refresh(&app, room_id);
            }
            // What the task missed may have changed anyone's standing.
            RoomStep::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                drop_lost_standing(&app, room_id);
                app.scoped_room_runtime.group_calls().refresh(&app, room_id);
            }
            RoomStep::Admission(Err(broadcast::error::RecvError::Closed)) => return,
            // The book changed: the next due time is read again.
            RoomStep::Woken => {}
            RoomStep::Due => {
                if let Some(now_ms) = presence_now_ms() {
                    app.scoped_room_runtime
                        .voice_presence()
                        .tick(room_id, now_ms)
                        .apply(&app);
                    app.scoped_room_runtime.group_calls().refresh(&app, room_id);
                }
            }
        }
    }
}

/// Drops at once every participation in `room_id` whose participant has no
/// voice standing (decision 43) in its channel any more -- a kick, ban,
/// leave, revoke or role change took it -- this device's own included.
fn drop_lost_standing(app: &Arc<HubApp>, room_id: RoomId) {
    let presence = app.scoped_room_runtime.voice_presence();
    let state = match governance::state(app, room_id) {
        Ok(state) => state,
        Err(error) => {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped voice presence: reading the Space's state failed; its participants stay \
                 until the next check"
            );
            return;
        }
    };
    let mut lost = Vec::new();
    for (account_id, channel_id, join_id) in presence.participations(room_id) {
        if state.voice_standing(account_id, channel_id).is_none() {
            lost.push((account_id, join_id));
        }
    }
    if !lost.is_empty() {
        presence.drop_participations(room_id, &lost).apply(app);
    }
    // A mini app's live session rides a participation too (note 33, S7r4).
    super::app_realtime::end_on_lost_standing(app, room_id, &state);
    // So does a Yapp's live session in a text channel the account no longer
    // reads.
    super::app_live::end_on_lost_standing(app, room_id, &state);
}

/// Whether admitting `operation` may change anyone's voice standing: a
/// Space-scope operation (a membership, denial or role) or a
/// channel-authority one (an access grant or revoke).
pub(super) fn changes_standing(operation: &SignedRoomScopedOperation) -> bool {
    matches!(
        operation.unsigned.id_body.scope.kind,
        RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
    )
}

/// Whether admitting `operation` may change who is a member of its Space: a governance record
/// that writes a `MEMBER` subject (a join, leave, kick, ban or approval) or archives the Space,
/// what a friends-only activity audience depends on. A role, channel or setting change does
/// not; a record this build cannot read counts.
pub(super) fn changes_membership(operation: &SignedRoomScopedOperation) -> bool {
    let id_body = &operation.unsigned.id_body;
    if id_body.scope.kind != RoomScopeKind::SPACE_GOVERNANCE
        || id_body.operation_kind != hub_core::room_operation::RoomOperationKind::GOVERNANCE
    {
        return false;
    }
    match hub_core::room_scoped_governance::decode_governance_record(operation) {
        Ok(record) => header_changes_membership(&record.header),
        Err(_) => true,
    }
}

/// Whether a governance header writes a membership or ends the Space ([`changes_membership`]).
pub(super) fn header_changes_membership(
    header: &hub_core::room_scoped_governance::GovernanceHeader,
) -> bool {
    use hub_core::room_scoped_governance::SubjectKey;
    header.writes.as_slice().iter().any(|write| {
        matches!(
            write.subject,
            SubjectKey::Member(_) | SubjectKey::SpaceArchived | SubjectKey::Unknown { .. }
        )
    })
}

/// Whether `state` carries its participant device's signature, by the
/// device's key in its account's current manifest.
fn signed_by_participant(app: &Arc<HubApp>, state: &SignedVoiceState) -> bool {
    let unsigned = &state.unsigned;
    let Ok(authority) = app
        .scoped_rooms()
        .resolve_authority(unsigned.room_id, unsigned.account_id)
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
            entry.device_id == unsigned.device_id
                && entry.device_generation == unsigned.device_generation
        })
        .is_some_and(|entry| {
            hub_crypto::verify_voice_state_signature(entry.signing_public_key, state).is_ok()
        })
}

/// Whether `unsigned`'s participant has voice standing in its channel now,
/// by this device's state.
fn has_voice_standing(app: &HubApp, unsigned: &VoiceStateUnsigned) -> bool {
    governance::state(app, unsigned.room_id).is_ok_and(|state| {
        state
            .voice_standing(unsigned.account_id, unsigned.channel_id)
            .is_some()
    })
}

/// `states` as `VoiceState` frames on `topic`: in account and device order,
/// one state per participant device, at most
/// [`ROOM_SCOPED_SESSION_VOICE_STATES`] per frame.
fn state_frames(topic: RoomScopeId, states: &[SignedVoiceState]) -> Vec<RoomScopedFrame> {
    let mut states = states.to_vec();
    states.sort_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states.dedup_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states
        .chunks(ROOM_SCOPED_SESSION_VOICE_STATES)
        .filter_map(|chunk| RoomScopedVoiceStates::new(chunk.to_vec()).ok())
        .map(|states| voice_frame(RoomScopedFrameKind::VoiceState { topic, states }))
        .collect()
}

fn voice_frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// This device's own join in `room_id`, if it takes part there.
fn own_join(presence: &PresenceState, room_id: RoomId) -> Option<VoiceJoinId> {
    presence
        .local
        .as_ref()
        .filter(|join| join.room_id == room_id)
        .map(|join| join.state.unsigned.join_id)
}

/// Resolves at `deadline`, or never without one.
pub(super) async fn timer_due(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod reaction_forward_tests {
    use super::*;
    use hub_core::{
        bounded::BoundedBytes,
        ids::{IrohEndpointId, RoomOperationId},
        room_scoped_reaction::{RoomScopedReactionStateUnsigned, SealedReactionSet},
    };
    use hub_net::{MemoryNetwork, ScopedDialer, ScopedListener};

    #[tokio::test]
    async fn live_reactions_reach_the_senders_other_session_but_not_unreadable_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let peer = AccountId::from_bytes([1; 32]);
        let room_id = RoomId::from_bytes([2; 32]);
        let state = device
            .sign_room_scoped_reaction_state(RoomScopedReactionStateUnsigned {
                version: WireVersion::new(),
                room_id,
                channel_id: RoomChannelId::from_bytes([3; 32]),
                target_create_operation_id: RoomOperationId::from_bytes([4; 32]),
                reactor_account_id: peer,
                membership_operation_id: RoomOperationId::from_bytes([5; 32]),
                device_id: device.device_id(),
                device_generation: 1,
                revision: 1,
                sealed: SealedReactionSet {
                    nonce: [1; 24],
                    ciphertext: BoundedBytes::new(vec![1; 18]).unwrap(),
                },
                ext: Default::default(),
            })
            .unwrap();
        let topic = state.unsigned.topic().unwrap();
        let network = MemoryNetwork::new();
        let remote = iroh::SecretKey::from_bytes(&[6; 32]).public();
        let listener = network.listen(
            IrohEndpointId::from_bytes(*remote.as_bytes()),
            b"reaction-test",
        );
        let dialer = network.dialer(IrohEndpointId::from_bytes([7; 32]));
        let (outgoing, incoming) = tokio::join!(
            dialer.dial(iroh::EndpointAddr::new(remote), b"reaction-test"),
            listener.accept()
        );
        let link = outgoing.unwrap();
        let _incoming = incoming.unwrap();
        let mut queues = Vec::new();
        let mut received = Vec::new();
        for id in 1..=3 {
            let (queue, frames) = WriterQueue::new_for_test();
            app.scoped_room_runtime
                .voice_presence()
                .state()
                .rooms
                .entry(room_id)
                .or_default()
                .sessions
                .push(VoiceSession {
                    id,
                    peer,
                    queue: queue.downgrade(),
                    readers: gossip::GossipReaders::reading(
                        peer,
                        if id == 3 {
                            RoomScopeId::from_bytes([8; 32])
                        } else {
                            topic
                        },
                    ),
                    link: Arc::clone(&link),
                });
            queues.push(queue);
            received.push(frames);
        }
        // Forward an admitted record from session 1; session 2 is the same account.
        super::super::reaction_sync::forward(&app, room_id, vec![state], Some(1));
        assert!(
            received[0].try_recv().is_err(),
            "no echo to the originating session"
        );
        let forwarded = received[1]
            .try_recv()
            .expect("the account's other device hears it live");
        assert!(matches!(
            forwarded.frame.kind,
            RoomScopedFrameKind::ReactionStates { .. }
        ));
        assert!(
            received[2].try_recv().is_err(),
            "channel readership still gates forwarding"
        );
        drop(queues);
    }
}
