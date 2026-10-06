//! Plan slice S44e (ADR 0055 owner decisions 77 to 81): who of a Space's
//! members is online, when each was last seen, and the link this device
//! holds with them. Online presence is ephemeral: every state lives in this
//! app's memory ([`ScopedSpacePresence`], held by the registry); only an
//! account's last-seen evidence, or its tombstone, is kept, in the store's
//! `room_scoped_last_seen` table (owner decision 79).
//!
//! ## This device's states
//!
//! While its network runs, a device whose status sharing is on (owner
//! decision 80; [`ScopedRoomUseCases::set_presence_sharing`], on by default)
//! announces itself in each Space it holds a session in: a presence state
//! signed by the device key the sessions run with, under a random
//! incarnation drawn when the book first gets that key -- once per network
//! run, since going offline and the session runtime's stop forget it -- one
//! sequence above the last and created after it. It repeats the state every
//! [`PRESENCE_HEARTBEAT_INTERVAL_MS`] (60 s) while the Space has a session,
//! and greets every new session with its current state as soon as the
//! session's peer reads the Space topic (see "Sessions").
//!
//! Turning sharing off hides this device from the time it was turned off --
//! never later than now -- which the caller keeps across restarts: each
//! Space's own state becomes an `OFFLINE | HIDDEN` one created at that time,
//! sent to every session then, in the greeting of every session that starts
//! while sharing stays off, and in every answer; nothing else is sent.
//! Turned off with no key -- no network yet, or after going offline -- the
//! hidden states are signed as the next sessions start. This device's own
//! states go to the sessions each Space holds once the book's lock is
//! released, so a session starting meanwhile learns them in its greeting
//! instead of missing them.
//!
//! Going offline ([`ScopedRoomUseCases::go_offline`]) sends one `OFFLINE`
//! state and holds until the session runtime starts again: meanwhile no
//! session, heartbeat or setting brings the key back or authors a state.
//!
//! ## The book
//!
//! Each Space's book holds one state per member device: the latest valid
//! one, an `OFFLINE` one included until it expires. A state counts from its
//! creation time clamped to its receipt, so a future-dated state never lives
//! past [`PRESENCE_EXPIRY_MS`] (150 s) after receipt. An expired state leaves
//! its device a supersession floor until nothing it superseded can be fresh
//! any more ([`FLOOR_KEEP_MS`] after its creation), so no earlier state of
//! the device is taken again. An account is online while one of its devices
//! holds a state that is not `OFFLINE` and has not expired.
//!
//! An account's last seen is the clamped creation time of its newest valid
//! state. When that state is `HIDDEN` it is the account's tombstone instead:
//! it shows no last seen, no older evidence is taken over it, and a state of
//! the hiding device replaces it only when it supersedes it -- a later time
//! is not enough, since the device's clock may run ahead. A tombstone goes
//! to the store as it comes, and the Space's task has the disk catch up with
//! it within [`TOMBSTONE_SYNC_INTERVAL_MS`]; evidence goes there once its
//! account is offline. A Space's stored rows are read back as its first
//! session registers, before it reads a frame, never over anything the book
//! took meanwhile that outranks them. Nothing past the
//! [`LAST_SEEN_RETENTION_MS`] (30 days) retention is shown or served, and
//! the book prunes it, in memory and in the store, once a day
//! ([`LAST_SEEN_PRUNE_INTERVAL_MS`]). The local
//! account's own row is online while one of its other devices is, or while
//! sharing is on, this device is not offline and it holds a session in the
//! Space.
//!
//! One task per Space, started by the Space's first session, sweeps expired
//! states and floors at the soonest deadline, authors this device's
//! heartbeat when due, flushes the forwarding queue, publishes the book's
//! changes, prunes, sweeps the Space's typing signals (`super::typing`) and,
//! whenever the Space admits a Space or channel-authority operation, drops
//! every account that is no member any more, its last-seen row included.
//! Everything runs on deadlines; nothing polls. The Space's presence and
//! typing books go, and its task ends, when the local account is no member
//! any more after the book saw it one -- every stored last seen of the Space
//! going too -- or the session runtime stops -- the last seen of every
//! account shown online going to the store first -- and the Space's next
//! session starts both again. A book that never saw the local account a
//! member stays: a device joining the Space, or joining it again after a
//! removal, runs its first session before it holds its acceptance. A
//! session's end counts only in the book it started in.
//!
//! ## Sessions
//!
//! Every session registers with its Space's book ([`SessionPresence`]) and
//! greets its peer once the peer reads the Space topic: as the session
//! starts, or else as soon as the peer's topics grow to it
//! (`gossip::PeerTopicsWatch`) -- a device joining a Space starts its first
//! session before it holds the Space's state, and reads no peer a member
//! until that session brought it. The greeting is this device's current
//! state and -- only when the book was cold as the session started, with no
//! session in the Space and no request sent for [`PRESENCE_EXPIRY_MS`] -- a
//! `PresenceRequest` (frame 28), asking for last-seen evidence on the
//! Space's first request since its book started (owner decision 78). A
//! new state this device authors as a session starts goes to every
//! session of every other peer that reads the Space topic at once. A
//! request is answered at most once per
//! [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] per peer with at most
//! [`PRESENCE_SNAPSHOT_MAX_STATES`] states: the held ones, this device's own
//! while it shares or hides, and, when asked, the evidence and tombstones of
//! every account that is offline.
//!
//! A `PresenceState` (frame 27) on a topic other than the Space's, or from
//! a peer that may not read it, is dropped whole (decision 37), and so is
//! any state of this device itself. Every other state is validated before
//! anything uses or forwards it, cheapest first: fresh -- at most
//! [`hub_core::limits::PRESENCE_MAX_AGE_MS`] old or the allowed skew ahead,
//! and not expired -- superseding the state or floor the book holds for its
//! device and its account's tombstone, signed by an active device of the
//! author's current manifest, and of a current member. A valid new state is
//! held and queued for forwarding: every [`PRESENCE_FORWARD_BATCH_MS`] (1 s)
//! the queue goes to every session of every peer that reads the Space
//! topic, less the states that peer itself sent here (holder suppression).
//! States a peer sends within [`ANSWER_WINDOW_MS`] of this device's request
//! are its answer: held, not forwarded unless they go offline, and -- when
//! the request asked for evidence -- a state too old to count as online is
//! taken as last-seen evidence only, within the retention. A `HIDDEN` state
//! too old to count as online is taken as its account's tombstone from any
//! session, at any age within the retention, when it supersedes what the
//! book holds for its device, and is not forwarded either.
//! Every presence frame travels on the writer queue's droppable live class,
//! never the gossip control class, so presence can never take a peer out of
//! a gossip topic.
//!
//! A change of who is online, or of an offline account's last seen,
//! publishes `StateInvalidationScope::SpacePresence` for the Space, at most
//! once per [`INVALIDATION_INTERVAL_MS`]; a heartbeat never publishes.
//!
//! ## Links
//!
//! The link information of a member (owner decision 81) is the path and
//! round-trip time of this device's newest live session with it, read from
//! the link at query time (`voice_presence::ScopedVoicePresence::peer_link`),
//! and only for a member that is online; nothing is shown for anyone else.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    ids::{AccountId, DeviceId, RoomId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, LAST_SEEN_RETENTION_MS, PRESENCE_EXPIRY_MS,
        PRESENCE_FORWARD_BATCH_MS, PRESENCE_HEARTBEAT_INTERVAL_MS, PRESENCE_MAX_AGE_MS,
        PRESENCE_REQUEST_MIN_INTERVAL_MS, PRESENCE_SNAPSHOT_MAX_STATES,
        ROOM_SCOPED_SESSION_PRESENCE_STATES,
    },
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateUnsigned, SignedPresenceState,
    },
    room_scope::derive_room_scope_id,
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind, RoomScopedPresenceStates},
    typing_signal::SignedTypingSignal,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_room::GovernanceState;
use hub_store::{MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT, RoomScopedLastSeen};
use tokio::sync::{Notify, broadcast};

use crate::{HubApp, MAX_STATE_INVALIDATION_SCOPES, StateInvalidationScope};

use super::{
    ScopedProjectionError, ScopedRoomError, ScopedRoomUseCases, authoring, gossip, governance,
    member_profiles,
    projection::{ScopedMemberPresence, ScopedPeerLink},
    registry::ScopedLiveAdmission,
    sync::{ScopedSyncError, WeakWriterQueue, WriterQueue},
    typing,
    voice_presence::{self, presence_now_ms},
};

/// How long after this device asked a peer for its states the states that
/// peer sends are taken as its answer (see the module doc's "Sessions").
pub(super) const ANSWER_WINDOW_MS: u64 = 10_000;

/// The least time between two presence invalidations of one Space.
pub(super) const INVALIDATION_INTERVAL_MS: u64 = 1_000;

/// How long after its creation an expired state stays its device's
/// supersession floor: past it, nothing the state superseded is fresh any
/// more, even from an author whose clock ran the allowed skew ahead.
const FLOOR_KEEP_MS: u64 = PRESENCE_MAX_AGE_MS + ALLOWED_CLOCK_SKEW_MS;

/// How often a Space's book prunes the last seen past the retention.
pub(super) const LAST_SEEN_PRUNE_INTERVAL_MS: u64 = 24 * 60 * 60 * 1_000;

/// The least time between two of a Space's commits that wait for the disk
/// to hold its tombstones: however many come, they cost the store at most
/// one such commit per Space per second.
pub(super) const TOMBSTONE_SYNC_INTERVAL_MS: u64 = 1_000;

/// This app's online presence (see the module doc): each Space's book, this
/// device's sharing setting and the key it announces itself with.
pub(super) struct ScopedSpacePresence {
    state: Mutex<PresenceBook>,
}

impl Default for ScopedSpacePresence {
    fn default() -> Self {
        Self {
            state: Mutex::new(PresenceBook {
                rooms: BTreeMap::new(),
                sharing: Sharing::On,
                local: None,
                offline: false,
            }),
        }
    }
}

/// This device's status sharing (owner decision 80).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sharing {
    On,
    /// Off since `since_ms`, the creation time of its hidden states.
    Hidden {
        since_ms: u64,
    },
}

impl Sharing {
    const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

struct PresenceBook {
    rooms: BTreeMap<RoomId, RoomBook>,
    /// Whether this device shares its status (owner decision 80).
    sharing: Sharing,
    /// The key this device announces itself with, while its network runs.
    local: Option<LocalPresence>,
    /// Whether this device went offline and its session runtime has not
    /// started again since: nothing brings `local` back meanwhile.
    offline: bool,
}

/// This device as it announces itself: its device key, its account and
/// its current incarnation.
struct LocalPresence {
    device: Arc<DeviceKeyBundle>,
    account_id: AccountId,
    incarnation: PresenceIncarnation,
}

impl LocalPresence {
    /// Whether `state` is this device's, of its current incarnation.
    fn is_current(&self, state: &SignedPresenceState) -> bool {
        let unsigned = &state.unsigned;
        unsigned.incarnation == self.incarnation
            && unsigned.device_id == self.device.device_id()
            && unsigned.device_generation == self.device.generation()
    }

    /// This device's state in `room_id` with `flags`, created at
    /// `created_at_ms`, after `own`, its last one there: one sequence above
    /// `own` within the current incarnation, else the incarnation's first.
    fn sign(
        &self,
        room_id: RoomId,
        own: Option<&SignedPresenceState>,
        flags: PresenceFlags,
        created_at_ms: u64,
    ) -> Result<SignedPresenceState, ScopedRoomError> {
        let last_sequence = own
            .filter(|own| self.is_current(own))
            .map(|own| own.unsigned.sequence);
        let sequence = match last_sequence {
            Some(last) => last
                .checked_add(1)
                .ok_or(ScopedRoomError::AuthorSequenceExhausted)?,
            None => 1,
        };
        Ok(self.device.sign_presence_state(PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id: self.account_id,
            device_id: self.device.device_id(),
            device_generation: self.device.generation(),
            incarnation: self.incarnation,
            sequence,
            flags,
            created_at_ms,
        })?)
    }

    /// This device's next state in `room_id` after `own`, its last one
    /// there, with `flags` (see [`Self::sign`]), created at `now_ms` or just
    /// after `own`, whichever is later.
    fn next(
        &self,
        room_id: RoomId,
        own: Option<&SignedPresenceState>,
        flags: PresenceFlags,
        now_ms: u64,
    ) -> Result<SignedPresenceState, ScopedRoomError> {
        let created_at_ms = own.map_or(now_ms, |own| {
            now_ms.max(own.unsigned.created_at_ms.saturating_add(1))
        });
        self.sign(room_id, own, flags, created_at_ms)
    }

    /// This device's hidden state in `room_id` while it hides since
    /// `since_ms`: `own`, its last one there, when that already is one of
    /// the current incarnation created since then; else a new `OFFLINE |
    /// HIDDEN` state (see [`Self::sign`]) created at `since_ms`, or just
    /// after `own` when that is of the current incarnation and later.
    fn hidden(
        &self,
        room_id: RoomId,
        own: Option<&SignedPresenceState>,
        since_ms: u64,
    ) -> Result<SignedPresenceState, ScopedRoomError> {
        if let Some(own) = own
            && self.is_current(own)
            && own.unsigned.flags.contains(PresenceFlags::HIDDEN)
            && own.unsigned.created_at_ms >= since_ms
        {
            return Ok(*own);
        }
        let created_at_ms = own
            .filter(|own| self.is_current(own))
            .map_or(since_ms, |own| {
                since_ms.max(own.unsigned.created_at_ms.saturating_add(1))
            });
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        self.sign(room_id, own, flags, created_at_ms)
    }
}

/// What the book shows of one account: whether it is online, and its last
/// seen while it is not. A heartbeat never changes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shown {
    online: bool,
    last_seen_ms: Option<u64>,
}

/// One Space's book.
#[derive(Default)]
struct RoomBook {
    /// The latest valid state of each member device, an `OFFLINE` one
    /// included until it expires.
    held: BTreeMap<(AccountId, DeviceId), HeldPresence>,
    /// The supersession floor each device's expired state left, while it
    /// stays ([`FLOOR_KEEP_MS`]).
    floors: BTreeMap<(AccountId, DeviceId), Floor>,
    /// Each account's last-seen evidence -- its newest valid state, with its
    /// clamped creation time -- which is its tombstone when `HIDDEN`.
    last_seen: BTreeMap<AccountId, RoomScopedLastSeen>,
    /// Whether the Space's stored last seen was read ([`load_last_seen`]).
    loaded: bool,
    /// When the book next prunes the last seen past the retention, once it
    /// read the stored last seen.
    prune_at_ms: Option<u64>,
    /// Whether a tombstone went to the store since the disk last caught up
    /// with it.
    sync_due: bool,
    /// When the disk last caught up with the book's tombstones.
    synced_at_ms: Option<u64>,
    /// What the book showed of each account at its last change; an account
    /// shown offline without a last seen has no entry.
    shown: BTreeMap<AccountId, Shown>,
    /// The held states still to forward, by device.
    pending: BTreeSet<(AccountId, DeviceId)>,
    /// When the forwarding queue is next flushed, while it holds anything.
    flush_at_ms: Option<u64>,
    /// This device's last state in the Space.
    own: Option<SignedPresenceState>,
    /// The Space's sessions that started.
    started: usize,
    /// Until when the book stays warm without a session: set by the last
    /// session's end and by every request this device sends.
    warm_until_ms: Option<u64>,
    /// Whether this device asked for last-seen evidence in the Space since
    /// the book started.
    asked_last_seen: bool,
    /// Whether the book saw the local account a member of the Space: only
    /// then does its being none retire the book
    /// ([`ScopedSpacePresence::note_local_membership`]).
    local_member: bool,
    /// When this device last answered each peer's request.
    answered: BTreeMap<AccountId, u64>,
    /// When the book last published an invalidation.
    published_at_ms: Option<u64>,
    /// Whether a change waits for [`INVALIDATION_INTERVAL_MS`] to pass
    /// since the last publication.
    publish_due: bool,
    /// Wakes the Space's task once it runs ([`run_room`]); the task ends
    /// once the book holds another or none.
    wake: Option<Arc<Notify>>,
}

/// One state the book holds.
struct HeldPresence {
    state: SignedPresenceState,
    /// When this device received it.
    receipt_ms: u64,
    /// The peers that sent this very state here, which the forwarding queue
    /// leaves out.
    holders: BTreeSet<AccountId>,
}

impl HeldPresence {
    /// Its creation time, clamped to its receipt.
    fn clamped_ms(&self) -> u64 {
        self.state.unsigned.created_at_ms.min(self.receipt_ms)
    }

    fn expires_at_ms(&self) -> u64 {
        self.clamped_ms().saturating_add(PRESENCE_EXPIRY_MS)
    }

    fn is_online(&self, now_ms: u64) -> bool {
        let offline = self.state.unsigned.flags.contains(PresenceFlags::OFFLINE);
        !offline && now_ms < self.expires_at_ms()
    }
}

/// The last state of a device whose held state expired: a later state of
/// the device must supersede it until `keep_until_ms`.
#[derive(Clone, Copy)]
struct Floor {
    unsigned: PresenceStateUnsigned,
    keep_until_ms: u64,
}

/// Whether `seen` is a tombstone: a `HIDDEN` state.
fn is_tombstone(seen: &RoomScopedLastSeen) -> bool {
    seen.state.unsigned.flags.contains(PresenceFlags::HIDDEN)
}

/// Whether `seen` is still within the retention at `now_ms`.
fn is_retained(seen: &RoomScopedLastSeen, now_ms: u64) -> bool {
    now_ms.saturating_sub(seen.last_seen_ms) <= LAST_SEEN_RETENTION_MS
}

/// What one change to a Space's book asks for once the lock is released.
#[derive(Default)]
struct RoomChange {
    /// Last-seen rows to put.
    persist: Vec<RoomScopedLastSeen>,
    /// Accounts whose last-seen row goes.
    erase: Vec<AccountId>,
    /// Whether what the book shows changed.
    changed: bool,
    /// Accounts the book shows online and did not before.
    came_online: Vec<AccountId>,
}

/// What one change to the book sends, stores and publishes, acted on once
/// the book's lock is released. Its sessions' queues are held weakly, so a
/// pending send never keeps a session's writer task alive.
#[derive(Default)]
struct Effects {
    outgoing: Vec<(Vec<WeakWriterQueue>, Vec<RoomScopedFrame>)>,
    /// This device's own states, each for every session of its Space whose
    /// peer reads the Space topic, those sessions read as the effects apply:
    /// a session that starts after the book's lock was released learns the
    /// state in its greeting instead.
    announce: Vec<(RoomId, SignedPresenceState)>,
    /// Spaces this device left: every last-seen row of each goes.
    clear: Vec<RoomId>,
    persist: Vec<RoomScopedLastSeen>,
    erase: Vec<(RoomId, AccountId)>,
    /// Whether the disk catches up with the tombstones put so far.
    sync: bool,
    /// When set, the store prunes every last seen past the retention at
    /// this time.
    prune_at_ms: Option<u64>,
    publish: BTreeSet<RoomId>,
    /// Accounts that came online (test round 1, T33): whatever the local
    /// account still owes each goes now, its backoff reset.
    came_online: BTreeSet<AccountId>,
}

impl Effects {
    /// Sends the frames on the live class to every session still running,
    /// then clears and erases last-seen rows before it stores any -- a put
    /// never goes under an erasure -- has the disk catch up with the
    /// tombstones and prunes the store when asked, and publishes the Spaces'
    /// invalidations.
    fn apply(self, app: &HubApp) {
        let announced = self.announce.iter().filter_map(|(room_id, state)| {
            let topic = derive_room_scope_id(&authoring::space_scope(*room_id)).ok()?;
            let queues: Vec<WeakWriterQueue> = weak_session_queues(app, *room_id, &topic)
                .into_iter()
                .map(|(_, queue)| queue)
                .collect();
            Some((queues, presence_frames(topic, &[*state])))
        });
        let outgoing: Vec<(Vec<WeakWriterQueue>, Vec<RoomScopedFrame>)> =
            self.outgoing.into_iter().chain(announced).collect();
        for (queues, frames) in &outgoing {
            for queue in queues.iter().filter_map(WeakWriterQueue::upgrade) {
                for frame in frames {
                    if let Err(error) = queue.enqueue_live(frame.clone()) {
                        tracing::debug!(?error, "scoped space presence: a frame did not encode");
                    }
                }
            }
        }
        for room_id in self.clear {
            if let Err(error) = app.store().clear_room_scoped_last_seen(room_id) {
                tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: the left Space's last seen was not cleared"
                );
            }
        }
        for (room_id, account_id) in self.erase {
            if let Err(error) = app
                .store()
                .delete_room_scoped_last_seen(room_id, account_id)
            {
                tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: last seen was not erased"
                );
            }
        }
        for chunk in self.persist.chunks(MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT) {
            if let Err(error) = app.store().put_room_scoped_last_seen(chunk) {
                tracing::debug!(?error, "scoped space presence: last seen was not stored");
            }
        }
        if self.sync
            && let Err(error) = app.store().sync_room_scoped_last_seen()
        {
            tracing::debug!(
                ?error,
                "scoped space presence: tombstones did not reach the disk"
            );
        }
        if let Some(now_ms) = self.prune_at_ms
            && let Err(error) = app.store().prune_room_scoped_last_seen(now_ms)
        {
            tracing::debug!(?error, "scoped space presence: pruning last seen failed");
        }
        if self.publish.is_empty() && self.came_online.is_empty() {
            return;
        }
        let Ok(account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
            return;
        };
        for peer in self.came_online.iter().filter(|peer| **peer != account_id) {
            app.signal_delivery_retry(account_id, *peer);
        }
        let scopes: Vec<StateInvalidationScope> = self
            .publish
            .iter()
            .map(|room_id| StateInvalidationScope::SpacePresence { room_id: *room_id })
            .collect();
        for chunk in scopes.chunks(MAX_STATE_INVALIDATION_SCOPES) {
            let _ = app.publish_state_invalidation(account_id, chunk.iter().copied());
        }
    }

    /// Adds `change`, `room_id`'s, publishing now when `publish` says so.
    fn merge(&mut self, room_id: RoomId, change: RoomChange, publish: bool) {
        self.persist.extend(change.persist);
        for account_id in change.erase {
            self.erase.push((room_id, account_id));
        }
        self.came_online.extend(change.came_online);
        if publish {
            self.publish.insert(room_id);
        }
    }
}

impl RoomBook {
    /// Whether one of `account_id`'s devices holds a live state at `now_ms`.
    fn online(&self, account_id: AccountId, now_ms: u64) -> bool {
        self.held
            .range(device_range(account_id))
            .any(|(_, held)| held.is_online(now_ms))
    }

    /// `account_id`'s last seen at `now_ms`: none for a tombstone or past
    /// the retention.
    fn last_seen_ms(&self, account_id: AccountId, now_ms: u64) -> Option<u64> {
        self.last_seen
            .get(&account_id)
            .filter(|seen| !is_tombstone(seen) && is_retained(seen, now_ms))
            .map(|seen| seen.last_seen_ms)
    }

    /// What the book shows of `account_id` at `now_ms`.
    fn shown_of(&self, account_id: AccountId, now_ms: u64) -> Shown {
        let online = self.online(account_id, now_ms);
        let last_seen_ms = self.last_seen_ms(account_id, now_ms).filter(|_| !online);
        Shown {
            online,
            last_seen_ms,
        }
    }

    /// Records what the book shows of `account_id` at `now_ms`, when
    /// `seen_changed` its evidence having just changed: the evidence goes to
    /// the store once the account is offline -- a tombstone went there as it
    /// came -- and `change` notes whether what it shows changed, and whether
    /// the account came online.
    fn refresh(
        &mut self,
        account_id: AccountId,
        now_ms: u64,
        seen_changed: bool,
        change: &mut RoomChange,
    ) {
        let shown = self.shown_of(account_id, now_ms);
        let before = self.shown.get(&account_id).copied().unwrap_or_default();
        if shown.online && !before.online {
            change.came_online.push(account_id);
        }
        if !shown.online && (before.online || seen_changed) {
            let evidence = self
                .last_seen
                .get(&account_id)
                .filter(|seen| !is_tombstone(seen));
            change.persist.extend(evidence.copied());
        }
        if shown == Shown::default() {
            self.shown.remove(&account_id);
        } else {
            self.shown.insert(account_id, shown);
        }
        change.changed |= before != shown;
    }

    /// Whether `unsigned` supersedes what the book holds for its device --
    /// its state, else the floor an expired one left -- and is no older
    /// state of the device whose `HIDDEN` state is its account's tombstone.
    fn supersedes_held(&self, unsigned: &PresenceStateUnsigned) -> bool {
        let key = (unsigned.account_id, unsigned.device_id);
        let over_held = match self.held.get(&key) {
            Some(held) => unsigned.supersedes(&held.state.unsigned),
            None => self
                .floors
                .get(&key)
                .is_none_or(|floor| unsigned.supersedes(&floor.unsigned)),
        };
        let over_tombstone = self
            .last_seen
            .get(&unsigned.account_id)
            .filter(|seen| is_tombstone(seen))
            .map(|seen| &seen.state.unsigned)
            .filter(|tombstone| tombstone.device_id == unsigned.device_id)
            .is_none_or(|tombstone| unsigned.supersedes(tombstone));
        over_held && over_tombstone
    }

    /// Takes `state`, already validated, which `from` sent at `now_ms`:
    /// held when it supersedes what the book holds for its device, and
    /// queued for forwarding when `forward` or when it goes offline, which
    /// no answer holds back. The very state the book holds only adds `from`
    /// to its holders.
    fn admit(
        &mut self,
        from: AccountId,
        state: SignedPresenceState,
        now_ms: u64,
        forward: bool,
        change: &mut RoomChange,
    ) {
        let unsigned = state.unsigned;
        let key = (unsigned.account_id, unsigned.device_id);
        if let Some(held) = self.held.get_mut(&key)
            && held.state == state
        {
            held.holders.insert(from);
            return;
        }
        if !self.supersedes_held(&unsigned) {
            return;
        }
        let held = HeldPresence {
            state,
            receipt_ms: now_ms,
            holders: BTreeSet::from([from]),
        };
        let clamped_ms = held.clamped_ms();
        self.held.insert(key, held);
        self.floors.remove(&key);
        if forward || unsigned.flags.contains(PresenceFlags::OFFLINE) {
            self.pending.insert(key);
            self.flush_at_ms
                .get_or_insert(now_ms.saturating_add(PRESENCE_FORWARD_BATCH_MS));
        }
        let seen_changed = self.note_seen(state, clamped_ms, change);
        self.refresh(unsigned.account_id, now_ms, seen_changed, change);
    }

    /// Whether `unsigned`, seen at `seen_ms`, would replace the evidence or
    /// tombstone the book holds for its account
    /// ([`RoomScopedLastSeen::yields_to`]: a tombstone yields to a state of
    /// the device that hid only when that state supersedes it, however far
    /// that device's clock runs ahead).
    fn outranks(&self, unsigned: &PresenceStateUnsigned, seen_ms: u64) -> bool {
        self.last_seen
            .get(&unsigned.account_id)
            .is_none_or(|seen| seen.yields_to(unsigned, seen_ms))
    }

    /// Takes `state` as its account's last seen at `seen_ms` when it
    /// outranks the evidence or tombstone the book holds; a tombstone goes to
    /// the store at once, and the disk catches up with it within
    /// [`TOMBSTONE_SYNC_INTERVAL_MS`]. Whether it was taken.
    fn note_seen(
        &mut self,
        state: SignedPresenceState,
        seen_ms: u64,
        change: &mut RoomChange,
    ) -> bool {
        if !self.outranks(&state.unsigned, seen_ms) {
            return false;
        }
        let seen = RoomScopedLastSeen {
            last_seen_ms: seen_ms,
            state,
        };
        self.last_seen.insert(state.unsigned.account_id, seen);
        if is_tombstone(&seen) {
            change.persist.push(seen);
            self.sync_due = true;
        }
        true
    }

    /// Whether `unsigned`, taken as evidence at `now_ms`, would replace the
    /// last seen or tombstone the book holds for its account; a `HIDDEN` one
    /// must also supersede what the book holds for its device.
    fn newer_evidence(&self, unsigned: &PresenceStateUnsigned, now_ms: u64) -> bool {
        let hides = unsigned.flags.contains(PresenceFlags::HIDDEN);
        self.outranks(unsigned, unsigned.created_at_ms.min(now_ms))
            && (!hides || self.supersedes_held(unsigned))
    }

    /// When the disk is next due to catch up with the book's tombstones.
    fn sync_due_ms(&self) -> Option<u64> {
        self.sync_due.then(|| {
            self.synced_at_ms
                .map_or(0, |at| at.saturating_add(TOMBSTONE_SYNC_INTERVAL_MS))
        })
    }

    /// Takes `state`, already validated, as its account's last-seen evidence
    /// -- its tombstone when `HIDDEN` -- at `now_ms` when it is newer than
    /// what the book holds: never held as online and never forwarded.
    fn take_evidence(&mut self, state: SignedPresenceState, now_ms: u64, change: &mut RoomChange) {
        if !self.newer_evidence(&state.unsigned, now_ms) {
            return;
        }
        let seen_ms = state.unsigned.created_at_ms.min(now_ms);
        if self.note_seen(state, seen_ms, change) {
            self.refresh(state.unsigned.account_id, now_ms, true, change);
        }
    }

    /// Drops every floor past its keep and every state that expired at
    /// `now_ms`, each of those leaving its device's floor.
    fn expire(&mut self, now_ms: u64, change: &mut RoomChange) {
        self.floors.retain(|_, floor| now_ms < floor.keep_until_ms);
        let expired: Vec<(AccountId, DeviceId)> = self
            .held
            .iter()
            .filter(|(_, held)| now_ms >= held.expires_at_ms())
            .map(|(key, _)| *key)
            .collect();
        let accounts: BTreeSet<AccountId> =
            expired.iter().map(|(account_id, _)| *account_id).collect();
        for key in &expired {
            if let Some(held) = self.held.remove(key) {
                let unsigned = held.state.unsigned;
                let keep_until_ms = unsigned.created_at_ms.saturating_add(FLOOR_KEEP_MS);
                if now_ms < keep_until_ms {
                    self.floors.insert(
                        *key,
                        Floor {
                            unsigned,
                            keep_until_ms,
                        },
                    );
                }
            }
            self.pending.remove(key);
        }
        for account_id in accounts {
            self.refresh(account_id, now_ms, false, change);
        }
    }

    /// Drops every last seen past the retention at `now_ms`.
    fn prune(&mut self, now_ms: u64, change: &mut RoomChange) {
        let past: Vec<AccountId> = self
            .last_seen
            .iter()
            .filter(|(_, seen)| !is_retained(seen, now_ms))
            .map(|(account_id, _)| *account_id)
            .collect();
        for account_id in past {
            self.last_seen.remove(&account_id);
            self.refresh(account_id, now_ms, false, change);
        }
    }

    /// Every account the book holds anything of.
    fn accounts(&self) -> BTreeSet<AccountId> {
        self.held
            .keys()
            .chain(self.floors.keys())
            .map(|(account_id, _)| *account_id)
            .chain(self.last_seen.keys().copied())
            .collect()
    }

    /// Drops everything the book holds of `lost`, their last-seen rows
    /// included.
    fn drop_accounts(&mut self, lost: &BTreeSet<AccountId>, change: &mut RoomChange) {
        self.held
            .retain(|(account_id, _), _| !lost.contains(account_id));
        self.floors
            .retain(|(account_id, _), _| !lost.contains(account_id));
        self.pending
            .retain(|(account_id, _)| !lost.contains(account_id));
        for account_id in lost {
            if self.last_seen.remove(account_id).is_some() {
                change.erase.push(*account_id);
            }
            change.changed |= self.shown.remove(account_id).is_some();
            self.answered.remove(account_id);
        }
    }

    /// Notes a change at `now_ms`: whether to publish it now, or once
    /// [`INVALIDATION_INTERVAL_MS`] has passed since the last publication.
    fn note_change(&mut self, now_ms: u64) -> bool {
        let publish_now = self
            .published_at_ms
            .is_none_or(|at| now_ms >= at.saturating_add(INVALIDATION_INTERVAL_MS));
        if publish_now {
            self.published_at_ms = Some(now_ms);
            self.publish_due = false;
        } else {
            self.publish_due = true;
        }
        publish_now
    }

    /// When this device's next state in the Space is due, if it announces
    /// itself there: at once without a current one, else a heartbeat after
    /// its last.
    fn heartbeat_due_ms(&self, sharing: Sharing, local: Option<&LocalPresence>) -> Option<u64> {
        let local = local.filter(|_| sharing.is_on() && self.started > 0)?;
        match &self.own {
            Some(own)
                if own.unsigned.incarnation == local.incarnation
                    && !own.unsigned.flags.contains(PresenceFlags::OFFLINE) =>
            {
                Some(
                    own.unsigned
                        .created_at_ms
                        .saturating_add(PRESENCE_HEARTBEAT_INTERVAL_MS),
                )
            }
            _ => Some(0),
        }
    }

    /// Whether the book is cold at `now_ms`: no session started in the
    /// Space, and none ended nor any request went out for
    /// [`PRESENCE_EXPIRY_MS`].
    fn is_cold(&self, now_ms: u64) -> bool {
        self.started == 0 && self.warm_until_ms.is_none_or(|until| now_ms >= until)
    }

    /// Has the Space's task, if it runs, read its next due time again.
    fn wake(&self) {
        if let Some(wake) = &self.wake {
            wake.notify_one();
        }
    }

    /// Whether `wake` is the book's task's.
    fn runs(&self, wake: &Arc<Notify>) -> bool {
        self.wake.as_ref().is_some_and(|own| Arc::ptr_eq(own, wake))
    }

    /// The book, `room_id`'s, goes (see the module doc's "The book"): as
    /// this device leaves the Space, every stored last seen of it goes too;
    /// else the last seen of every account the book showed online at its
    /// last change -- one whose state expired before the task swept it
    /// included -- goes to the store, and the disk catches up with the
    /// tombstones. The Space's presence is published, and its task is woken
    /// to find the book gone and end.
    fn retire(self, room_id: RoomId, left: bool, effects: &mut Effects) {
        if left {
            effects.clear.push(room_id);
        } else {
            let evidence = self
                .shown
                .iter()
                .filter(|(_, shown)| shown.online)
                .filter_map(|(account_id, _)| self.last_seen.get(account_id))
                .filter(|seen| !is_tombstone(seen));
            effects.persist.extend(evidence.copied());
            effects.sync |= self.sync_due;
        }
        effects.publish.insert(room_id);
        self.wake();
    }
}

/// What a session's start sends, and the book it started in.
struct Started {
    /// What wakes the task of the book the session counts in: the session's
    /// end is counted in that book only.
    book: Option<Arc<Notify>>,
    /// This device's new state, for every session.
    authored: Option<SignedPresenceState>,
    /// Whether the book was cold: the session's greeting asks for the
    /// peer's states.
    cold: bool,
}

/// What a session greets its peer with (see the module doc's "Sessions").
#[derive(Default)]
struct Greeting {
    /// This device's current state in the Space.
    state: Option<SignedPresenceState>,
    /// A request for the peer's states, asking for last-seen evidence when
    /// `true`.
    request: Option<bool>,
}

impl ScopedSpacePresence {
    fn state(&self) -> MutexGuard<'_, PresenceBook> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this device shares its status.
    pub(super) fn sharing(&self) -> bool {
        self.state().sharing.is_on()
    }

    /// The device key this device announces itself with and its account,
    /// while its network runs.
    pub(super) fn local_device(&self) -> Option<(Arc<DeviceKeyBundle>, AccountId)> {
        let book = self.state();
        book.local
            .as_ref()
            .map(|local| (Arc::clone(&local.device), local.account_id))
    }

    /// Has `room_id`'s task, if it runs, read its next due time again: the
    /// typing book's changes wake it too.
    pub(super) fn wake(&self, room_id: RoomId) {
        if let Some(room) = self.state().rooms.get(&room_id) {
            room.wake();
        }
    }

    /// Registers a session in `room_id` running with `device` as
    /// `account_id`'s: installs the key this device announces itself with,
    /// drawing a fresh incarnation when it has none or another key -- never
    /// while this device is offline -- and starts the Space's task when it
    /// runs none yet.
    fn register(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
        account_id: AccountId,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<(), ScopedRoomError> {
        let mut book = self.state();
        let current = book.local.as_ref().is_some_and(|local| {
            local.account_id == account_id
                && local.device.device_id() == device.device_id()
                && local.device.generation() == device.generation()
        });
        if !current && !book.offline {
            book.local = Some(LocalPresence {
                device: Arc::clone(device),
                account_id,
                incarnation: fresh_incarnation()?,
            });
        }
        let room = book.rooms.entry(room_id).or_default();
        if room.wake.is_some() {
            return Ok(());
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
        Ok(())
    }

    /// Whether `wake` is the task of `room_id`'s book: a task whose book
    /// went, or started another, ends.
    fn runs(&self, room_id: RoomId, wake: &Arc<Notify>) -> bool {
        self.state()
            .rooms
            .get(&room_id)
            .is_some_and(|room| room.runs(wake))
    }

    /// `room_id`'s task, `wake`'s, ends: the Space's next session starts
    /// another.
    fn release(&self, room_id: RoomId, wake: &Arc<Notify>) {
        if let Some(room) = self.state().rooms.get_mut(&room_id)
            && room.runs(wake)
        {
            room.wake = None;
        }
    }

    /// A session in `room_id` starts at `now_ms`: counted in its book, which
    /// authors this device's state when due (see the module doc's
    /// "Sessions"). A state of this device that does not sign is left to the
    /// Space's task, or the next session, to try again.
    fn session_started(&self, room_id: RoomId, now_ms: u64, effects: &mut Effects) -> Started {
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            ..
        } = &mut *book;
        let room = rooms.entry(room_id).or_default();
        let cold = room.is_cold(now_ms);
        room.started += 1;
        if room.started == 1 && room.note_change(now_ms) {
            // The local account's own row turns online.
            effects.publish.insert(room_id);
        }
        let mut started = Started {
            book: room.wake.clone(),
            authored: None,
            cold,
        };
        let due = room.heartbeat_due_ms(*sharing, local.as_ref());
        if let (Some(due_ms), Some(local)) = (due, local.as_ref())
            && now_ms >= due_ms
        {
            match local.next(room_id, room.own.as_ref(), PresenceFlags::NONE, now_ms) {
                Ok(next) => {
                    room.own = Some(next);
                    started.authored = Some(next);
                }
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's state did not sign as a session started"
                ),
            }
        }
        // While this device hides, every session's greeting tells it.
        if let (Sharing::Hidden { since_ms }, Some(local)) = (*sharing, local.as_ref()) {
            match local.hidden(room_id, room.own.as_ref(), since_ms) {
                Ok(hidden) => room.own = Some(hidden),
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's hidden state did not sign as a session \
                     started"
                ),
            }
        }
        room.wake();
        started
    }

    /// What a session in `room_id` greets its peer with at `now_ms` (see
    /// the module doc's "Sessions"), `cold` when the book was cold as the
    /// session started: this device's current state there -- its last one
    /// while it shares and is not offline, its hidden one while it hides --
    /// and, when `cold`, a request for the peer's states. Nothing once the
    /// book went.
    fn greeting(&self, room_id: RoomId, cold: bool, now_ms: u64) -> Greeting {
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            ..
        } = &mut *book;
        let Some(room) = rooms.get_mut(&room_id) else {
            return Greeting::default();
        };
        let state = local.as_ref().and_then(|local| {
            room.own.filter(|own| {
                let flags = own.unsigned.flags;
                let shown = if sharing.is_on() {
                    !flags.contains(PresenceFlags::OFFLINE)
                } else {
                    flags.contains(PresenceFlags::HIDDEN)
                };
                local.is_current(own) && shown
            })
        });
        let request = cold.then(|| {
            let with_last_seen = !room.asked_last_seen;
            room.asked_last_seen = true;
            room.warm_until_ms = Some(now_ms.saturating_add(PRESENCE_EXPIRY_MS));
            with_last_seen
        });
        Greeting { state, request }
    }

    /// A session of `room_id` that started in the book `book` names (see
    /// [`Started::book`]) ends at `now_ms`: nothing when that book went, so
    /// a session outliving the network's stop never ends one of a later
    /// book's sessions.
    fn session_ended(&self, room_id: RoomId, book: Option<&Arc<Notify>>, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut presence = self.state();
        let Some(room) = presence.rooms.get_mut(&room_id) else {
            return effects;
        };
        let same_book = match (room.wake.as_ref(), book) {
            (Some(wake), Some(book)) => Arc::ptr_eq(wake, book),
            (None, None) => true,
            _ => false,
        };
        if !same_book {
            return effects;
        }
        room.started = room.started.saturating_sub(1);
        if room.started == 0 {
            room.warm_until_ms = Some(now_ms.saturating_add(PRESENCE_EXPIRY_MS));
            // The local account's own row may turn offline.
            if room.note_change(now_ms) {
                effects.publish.insert(room_id);
            }
            room.wake();
        }
        effects
    }

    /// Whether the book would take `unsigned` at `now_ms` in `room_id`: as a
    /// state when `fresh`, else as last-seen evidence.
    fn wants(
        &self,
        room_id: RoomId,
        unsigned: &PresenceStateUnsigned,
        fresh: bool,
        now_ms: u64,
    ) -> bool {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return true;
        };
        if fresh {
            room.supersedes_held(unsigned)
        } else {
            room.newer_evidence(unsigned, now_ms)
        }
    }

    /// Takes `states` and `evidence`, each already validated, which `from`
    /// sent in `room_id` at `now_ms`, forwarding the states when `forward`.
    fn admit(
        &self,
        room_id: RoomId,
        from: AccountId,
        states: Vec<SignedPresenceState>,
        evidence: Vec<SignedPresenceState>,
        now_ms: u64,
        forward: bool,
    ) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        let mut change = RoomChange::default();
        for state in states {
            room.admit(from, state, now_ms, forward, &mut change);
        }
        for state in evidence {
            room.take_evidence(state, now_ms, &mut change);
        }
        let publish = change.changed && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        // A new expiry, flush or publication to wait for.
        room.wake();
        effects
    }

    /// Answers `peer`'s request in `room_id` at `now_ms`, with last-seen
    /// evidence and tombstones when `with_last_seen`: `None` when this
    /// device answered the peer less than
    /// [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] ago.
    fn answer(
        &self,
        room_id: RoomId,
        peer: AccountId,
        with_last_seen: bool,
        now_ms: u64,
    ) -> Option<Vec<SignedPresenceState>> {
        let mut book = self.state();
        let sharing = book.sharing;
        let room = book.rooms.entry(room_id).or_default();
        let answered_recently = room
            .answered
            .get(&peer)
            .is_some_and(|at| now_ms < at.saturating_add(PRESENCE_REQUEST_MIN_INTERVAL_MS));
        if answered_recently {
            return None;
        }
        room.answered.insert(peer, now_ms);
        room.answered
            .retain(|_, at| now_ms < at.saturating_add(PRESENCE_REQUEST_MIN_INTERVAL_MS));
        let mut states: Vec<SignedPresenceState> = room
            .held
            .values()
            .filter(|held| now_ms < held.expires_at_ms())
            .map(|held| held.state)
            .collect();
        // This device's own: any while it shares, its hidden one while it
        // hides.
        let own = room
            .own
            .filter(|own| sharing.is_on() || own.unsigned.flags.contains(PresenceFlags::HIDDEN));
        states.extend(own);
        if with_last_seen {
            let offline = room
                .last_seen
                .iter()
                .filter(|(account_id, seen)| {
                    !room.online(**account_id, now_ms) && is_retained(seen, now_ms)
                })
                .map(|(_, seen)| seen.state);
            states.extend(offline);
        }
        Some(states)
    }

    /// Whether `room_id`'s stored last seen is still to be read: `true` once
    /// per book, for the caller that reads it.
    fn begin_load(&self, room_id: RoomId) -> bool {
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        !std::mem::replace(&mut room.loaded, true)
    }

    /// Reads `rows`, `room_id`'s stored last-seen evidence and tombstones,
    /// into its book at `now_ms`, each where it outranks what the book holds
    /// (a stored tombstone replaces a state of its device it supersedes),
    /// and has the book prune daily from now.
    fn load(&self, room_id: RoomId, rows: Vec<RoomScopedLastSeen>, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        room.prune_at_ms
            .get_or_insert(now_ms.saturating_add(LAST_SEEN_PRUNE_INTERVAL_MS));
        let mut change = RoomChange::default();
        for row in rows {
            let account_id = row.state.unsigned.account_id;
            if room.outranks(&row.state.unsigned, row.last_seen_ms) {
                room.last_seen.insert(account_id, row);
                room.refresh(account_id, now_ms, false, &mut change);
            }
        }
        let publish = change.changed && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        room.wake();
        effects
    }

    /// Every account `room_id`'s book holds anything of.
    fn accounts(&self, room_id: RoomId) -> BTreeSet<AccountId> {
        self.state()
            .rooms
            .get(&room_id)
            .map(RoomBook::accounts)
            .unwrap_or_default()
    }

    /// Drops everything `room_id`'s book holds of `lost` at `now_ms`.
    fn drop_accounts(&self, room_id: RoomId, lost: &BTreeSet<AccountId>, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let Some(room) = book.rooms.get_mut(&room_id) else {
            return effects;
        };
        let mut change = RoomChange::default();
        room.drop_accounts(lost, &mut change);
        let publish = change.changed && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        effects
    }

    /// Notes whether the local account is a member of `room_id` by the
    /// Space's current state (see the module doc's "The book"): once it is
    /// none after `room_id`'s book saw it one, the book goes, and every
    /// stored last seen of the Space (see `RoomBook::retire`), with what
    /// that asks for; `None` while the book stays.
    fn note_local_membership(&self, room_id: RoomId, member: bool) -> Option<Effects> {
        let mut book = self.state();
        let room = book.rooms.get_mut(&room_id)?;
        if member {
            room.local_member = true;
            return None;
        }
        if !room.local_member {
            return None;
        }
        let room = book.rooms.remove(&room_id)?;
        drop(book);
        let mut effects = Effects::default();
        room.retire(room_id, true, &mut effects);
        Some(effects)
    }

    /// This device's session runtime starts: going offline no longer holds.
    fn network_started(&self) {
        self.state().offline = false;
    }

    /// This device's session runtime stopped: every Space's book goes (see
    /// `RoomBook::retire`), and so do this device's key and incarnation.
    fn network_stopped(&self) -> Effects {
        let mut effects = Effects::default();
        let rooms = {
            let mut book = self.state();
            book.local = None;
            std::mem::take(&mut book.rooms)
        };
        for (room_id, room) in rooms {
            room.retire(room_id, false, &mut effects);
        }
        effects
    }

    /// When `room_id`'s task next has work, in presence milliseconds: the
    /// soonest expiry, floor, flush, publication, tombstone sync, prune or
    /// heartbeat of its book.
    fn next_due_ms(&self, room_id: RoomId) -> Option<u64> {
        let book = self.state();
        let room = book.rooms.get(&room_id)?;
        let expiries = room.held.values().map(HeldPresence::expires_at_ms);
        let floors = room.floors.values().map(|floor| floor.keep_until_ms);
        let publish = room
            .published_at_ms
            .filter(|_| room.publish_due)
            .map(|at| at.saturating_add(INVALIDATION_INTERVAL_MS));
        expiries
            .chain(floors)
            .chain(room.flush_at_ms)
            .chain(publish)
            .chain(room.sync_due_ms())
            .chain(room.prune_at_ms)
            .chain(room.heartbeat_due_ms(book.sharing, book.local.as_ref()))
            .min()
    }

    /// `room_id`'s due work at `now_ms` (see the module doc's "The book"):
    /// `queues` are the writer queues of the Space topic's readers, held
    /// weakly.
    fn tick(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        queues: &[(AccountId, WeakWriterQueue)],
        now_ms: u64,
    ) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            ..
        } = &mut *book;
        let Some(room) = rooms.get_mut(&room_id) else {
            return effects;
        };
        let mut change = RoomChange::default();
        room.expire(now_ms, &mut change);
        if room.sync_due_ms().is_some_and(|at| now_ms >= at) {
            room.sync_due = false;
            room.synced_at_ms = Some(now_ms);
            effects.sync = true;
        }
        if room.prune_at_ms.is_some_and(|at| now_ms >= at) {
            room.prune(now_ms, &mut change);
            room.prune_at_ms = Some(now_ms.saturating_add(LAST_SEEN_PRUNE_INTERVAL_MS));
            effects.prune_at_ms = Some(now_ms);
        }

        let due = room.heartbeat_due_ms(*sharing, local.as_ref());
        let heartbeat = match (due, local.as_ref()) {
            (Some(due_ms), Some(signer)) if now_ms >= due_ms => {
                Some(signer.next(room_id, room.own.as_ref(), PresenceFlags::NONE, now_ms))
            }
            _ => None,
        };
        match heartbeat {
            Some(Ok(next)) => {
                room.own = Some(next);
                effects.outgoing.push((
                    queues.iter().map(|(_, queue)| queue.clone()).collect(),
                    presence_frames(topic, &[next]),
                ));
            }
            Some(Err(error)) => {
                tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's heartbeat did not sign; it stops \
                     announcing itself until its network starts again"
                );
                *local = None;
            }
            None => {}
        }

        if room.flush_at_ms.is_some_and(|at| now_ms >= at) {
            room.flush_at_ms = None;
            let pending = std::mem::take(&mut room.pending);
            let held: Vec<&HeldPresence> = pending
                .iter()
                .filter_map(|key| room.held.get(key))
                .collect();
            for (peer, queue) in queues {
                let states: Vec<SignedPresenceState> = held
                    .iter()
                    .filter(|held| !held.holders.contains(peer))
                    .map(|held| held.state)
                    .collect();
                if !states.is_empty() {
                    effects
                        .outgoing
                        .push((vec![queue.clone()], presence_frames(topic, &states)));
                }
            }
        }

        let publish_due = room.publish_due
            && room
                .published_at_ms
                .is_none_or(|at| now_ms >= at.saturating_add(INVALIDATION_INTERVAL_MS));
        let publish = if publish_due {
            room.note_change(now_ms)
        } else {
            change.changed && room.note_change(now_ms)
        };
        effects.merge(room_id, change, publish);
        effects
    }

    /// Sets this device's status sharing to `sharing` at `now_ms`: hidden,
    /// since no later than `now_ms`, every Space it announced itself in or
    /// holds a session in gets its hidden state, announced to the Space's
    /// sessions once the lock is released ([`Effects::announce`]); on draws
    /// a fresh incarnation and has every Space with a session announce it. A
    /// hidden state that does not sign is left to the next session.
    fn set_sharing(&self, sharing: Sharing, now_ms: u64) -> Result<Effects, ScopedRoomError> {
        let sharing = match sharing {
            Sharing::Hidden { since_ms } => Sharing::Hidden {
                since_ms: since_ms.min(now_ms),
            },
            Sharing::On => Sharing::On,
        };
        let mut effects = Effects::default();
        let mut book = self.state();
        if book.sharing == sharing {
            return Ok(effects);
        }
        book.sharing = sharing;
        let PresenceBook { rooms, local, .. } = &mut *book;
        if sharing.is_on()
            && let Some(local) = local.as_mut()
        {
            local.incarnation = fresh_incarnation()?;
        }
        for (room_id, room) in rooms.iter_mut() {
            if let (Sharing::Hidden { since_ms }, Some(local)) = (sharing, local.as_ref())
                && (room.own.is_some() || room.started > 0)
            {
                match local.hidden(*room_id, room.own.as_ref(), since_ms) {
                    Ok(hidden) => {
                        room.own = Some(hidden);
                        effects.announce.push((*room_id, hidden));
                    }
                    Err(error) => tracing::debug!(
                        room = ?room_id,
                        ?error,
                        "scoped space presence: this device's hidden state did not sign"
                    ),
                }
            }
            if room.started > 0 && room.note_change(now_ms) {
                effects.publish.insert(*room_id);
            }
            room.wake();
        }
        Ok(effects)
    }

    /// This device goes offline at `now_ms`: one `OFFLINE` state to every
    /// session of every Space it announces itself in, announced once the
    /// lock is released ([`Effects::announce`]); it forgets its key and
    /// incarnation, and nothing brings them back until its session runtime
    /// starts again.
    fn go_offline(&self, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        book.offline = true;
        let PresenceBook { rooms, local, .. } = &mut *book;
        let Some(signer) = local.take() else {
            return effects;
        };
        for (room_id, room) in rooms.iter_mut() {
            let announced = room
                .own
                .is_some_and(|own| !own.unsigned.flags.contains(PresenceFlags::OFFLINE));
            if !announced {
                continue;
            }
            match signer.next(*room_id, room.own.as_ref(), PresenceFlags::OFFLINE, now_ms) {
                Ok(next) => {
                    room.own = Some(next);
                    effects.announce.push((*room_id, next));
                }
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's going-offline state did not sign"
                ),
            }
            room.wake();
        }
        effects
    }

    /// What `room_id`'s book shows of each of `members` at `now_ms`, in
    /// their order: online, and the last seen. `local_account_id`'s row is
    /// online too while sharing is on, this device is not offline and a
    /// session of the Space started.
    fn members_shown(
        &self,
        room_id: RoomId,
        members: &[AccountId],
        local_account_id: AccountId,
        now_ms: u64,
    ) -> Vec<(AccountId, bool, Option<u64>)> {
        let book = self.state();
        let room = book.rooms.get(&room_id);
        let announces = book.sharing.is_on() && !book.offline;
        members
            .iter()
            .map(|account_id| {
                let Some(room) = room else {
                    return (*account_id, false, None);
                };
                let mut online = room.online(*account_id, now_ms);
                if *account_id == local_account_id {
                    online |= announces && room.started > 0;
                }
                (*account_id, online, room.last_seen_ms(*account_id, now_ms))
            })
            .collect()
    }

    /// Test-only: whether `room_id`'s book holds a state of `account_id`,
    /// an `OFFLINE` one included.
    #[cfg(test)]
    pub(super) fn holds_state_of(&self, room_id: RoomId, account_id: AccountId) -> bool {
        self.state()
            .rooms
            .get(&room_id)
            .is_some_and(|room| room.held.range(device_range(account_id)).next().is_some())
    }

    /// Test-only: `room_id`'s last-seen evidence or tombstone of
    /// `account_id` in memory.
    #[cfg(test)]
    pub(super) fn last_seen_of(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Option<RoomScopedLastSeen> {
        self.state()
            .rooms
            .get(&room_id)?
            .last_seen
            .get(&account_id)
            .copied()
    }

    /// Test-only: what wakes `room_id`'s task, while one runs for its book.
    #[cfg(test)]
    pub(super) fn task_wake(&self, room_id: RoomId) -> Option<Arc<Notify>> {
        self.state().rooms.get(&room_id)?.wake.clone()
    }
}

/// One session's part in its Space's online presence (see the module doc's
/// "Sessions"): registered with the book for the session's lifetime, and
/// counted as started from [`Self::start`] until dropped, however the
/// session ends.
pub(super) struct SessionPresence {
    app: Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    /// The Space's governance topic, which presence travels on.
    topic: RoomScopeId,
    readers: gossip::GossipReaders,
    /// This device, whose own states and signals are never taken from a
    /// peer.
    local: (AccountId, DeviceId),
    /// The book the session started in ([`Started::book`]), once it started.
    book: OnceLock<Option<Arc<Notify>>>,
    /// Whether the book was cold as the session started
    /// ([`Started::cold`]).
    cold: AtomicBool,
    /// Whether the session greeted its peer.
    greeted: AtomicBool,
    /// Until when the peer's states are its answer to this device's
    /// request, in presence milliseconds; 0 before any request.
    answer_until_ms: AtomicU64,
    /// Whether that request asked for last-seen evidence.
    asked_last_seen: AtomicBool,
}

impl Drop for SessionPresence {
    fn drop(&mut self) {
        let Some(book) = self.book.get() else {
            return;
        };
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        self.app
            .scoped_room_runtime
            .space_presence()
            .session_ended(self.room_id, book.as_ref(), now_ms)
            .apply(&self.app);
    }
}

impl SessionPresence {
    /// Registers a session with `peer`, whose room's topic neighbours
    /// `gossip` knows and which runs with `device`, with its Space's book,
    /// and has the book read the Space's stored last seen, tombstones
    /// included, before the session reads its first frame.
    pub(super) fn join(
        app: &Arc<HubApp>,
        room_id: RoomId,
        peer: AccountId,
        gossip: &gossip::SessionGossip,
        device: &Arc<DeviceKeyBundle>,
    ) -> Result<Self, ScopedSyncError> {
        let account_id = app.scoped_room_runtime.local_account_id(app.store())?;
        let topic = derive_room_scope_id(&authoring::space_scope(room_id))?;
        app.scoped_room_runtime
            .space_presence()
            .register(app, room_id, account_id, device)?;
        load_last_seen(app, room_id);
        Ok(Self {
            app: Arc::clone(app),
            room_id,
            peer,
            topic,
            readers: gossip.readers(),
            local: (account_id, device.device_id()),
            book: OnceLock::new(),
            cold: AtomicBool::new(false),
            greeted: AtomicBool::new(false),
            answer_until_ms: AtomicU64::new(0),
            asked_last_seen: AtomicBool::new(false),
        })
    }

    /// Starts the session's part (see the module doc's "Sessions"): counts
    /// it in the Space's book, sends a new state of this device the book
    /// authors to every session of every other peer, and greets the peer
    /// when it reads the Space topic.
    pub(super) fn start(&self, queue: &WriterQueue) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let presence = self.app.scoped_room_runtime.space_presence();
        let mut effects = Effects::default();
        let started = presence.session_started(self.room_id, now_ms, &mut effects);
        let _ = self.book.set(started.book);
        self.cold.store(started.cold, Ordering::Release);
        if let Some(authored) = started.authored {
            // This session's peer gets it in the greeting.
            let queues = weak_session_queues(&self.app, self.room_id, &self.topic)
                .into_iter()
                .filter(|(peer, _)| *peer != self.peer)
                .map(|(_, queue)| queue)
                .collect();
            effects
                .outgoing
                .push((queues, presence_frames(self.topic, &[authored])));
        }
        effects.apply(&self.app);
        self.greet(queue);
    }

    /// Plan slice S44e: the peer may read `gained` now and could not before
    /// (`gossip::PeerTopicsWatch`); the session greets it once the Space
    /// topic is among them.
    pub(super) fn topics_gained(&self, gained: &BTreeSet<RoomScopeId>, queue: &WriterQueue) {
        if gained.contains(&self.topic) {
            self.greet(queue);
        }
    }

    /// Greets the peer (see the module doc's "Sessions"): this device's
    /// current state, and a request for the peer's states when the book was
    /// cold as the session started. Nothing while the peer does not read the
    /// Space topic, and nothing more once greeted.
    fn greet(&self, queue: &WriterQueue) {
        if self.greeted.load(Ordering::Acquire) || !self.readers.reads(self.peer, &self.topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        self.greeted.store(true, Ordering::Release);
        let cold = self.cold.load(Ordering::Acquire);
        let greeting =
            self.app
                .scoped_room_runtime
                .space_presence()
                .greeting(self.room_id, cold, now_ms);
        let mut frames = presence_frames(self.topic, greeting.state.as_slice());
        if let Some(with_last_seen) = greeting.request {
            let answer_until_ms = now_ms.saturating_add(ANSWER_WINDOW_MS);
            self.answer_until_ms
                .store(answer_until_ms, Ordering::Release);
            self.asked_last_seen
                .store(with_last_seen, Ordering::Release);
            frames.push(presence_frame(RoomScopedFrameKind::PresenceRequest {
                topic: self.topic,
                with_last_seen,
            }));
        }
        for frame in frames {
            if let Err(error) = queue.enqueue_live(frame) {
                tracing::debug!(?error, "scoped space presence: a frame did not encode");
            }
        }
    }

    /// Takes the states of a `PresenceState` frame the peer sent on `topic`:
    /// each validated before anything uses it, the valid new ones held and
    /// queued for forwarding, or taken as last-seen evidence or tombstones
    /// (see the module doc's "Sessions"). Nothing when `topic` is not the
    /// Space's or the peer may not read it.
    pub(super) fn received(&self, topic: RoomScopeId, states: Vec<SignedPresenceState>) {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let answering = now_ms < self.answer_until_ms.load(Ordering::Acquire);
        let evidence_open = answering && self.asked_last_seen.load(Ordering::Acquire);
        let presence = self.app.scoped_room_runtime.space_presence();
        let mut space: Option<Option<Arc<GovernanceState>>> = None;
        let mut fresh = Vec::new();
        let mut evidence = Vec::new();
        for state in states {
            let unsigned = state.unsigned;
            if unsigned.room_id != self.room_id
                || (unsigned.account_id, unsigned.device_id) == self.local
            {
                continue;
            }
            let counts = is_live_at(&unsigned, now_ms);
            let hidden = unsigned.flags.contains(PresenceFlags::HIDDEN);
            let evidence_age = now_ms.saturating_sub(unsigned.created_at_ms);
            let as_evidence = !counts
                && (evidence_open || hidden)
                && evidence_age <= LAST_SEEN_RETENTION_MS
                && unsigned.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS;
            if !(counts || as_evidence)
                || !presence.wants(self.room_id, &unsigned, counts, now_ms)
                || !signed_by_member_device(&self.app, &state)
            {
                continue;
            }
            let state_of_space =
                space.get_or_insert_with(|| governance::state(&self.app, self.room_id).ok());
            if !state_of_space
                .as_ref()
                .is_some_and(|space| space.is_member(unsigned.account_id))
            {
                continue;
            }
            if counts {
                fresh.push(state);
            } else {
                evidence.push(state);
            }
        }
        if fresh.is_empty() && evidence.is_empty() {
            return;
        }
        presence
            .admit(self.room_id, self.peer, fresh, evidence, now_ms, !answering)
            .apply(&self.app);
    }

    /// Answers the peer's `PresenceRequest` on `topic` (see the module doc's
    /// "Sessions"): nothing when `topic` is not the Space's, the peer may
    /// not read it, or this device answered the peer less than
    /// [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] ago.
    pub(super) fn requested(
        &self,
        topic: RoomScopeId,
        with_last_seen: bool,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        let Some(states) = self.app.scoped_room_runtime.space_presence().answer(
            self.room_id,
            self.peer,
            with_last_seen,
            now_ms,
        ) else {
            return Ok(());
        };
        for frame in presence_frames(topic, &states) {
            queue.enqueue_live(frame)?;
        }
        Ok(())
    }

    /// Takes a `Typing` frame's signal the peer sent on `topic` (plan slice
    /// S45b; see `super::typing`'s module doc).
    pub(super) fn typing(&self, topic: RoomScopeId, signal: SignedTypingSignal) {
        typing::received(
            &self.app,
            self.room_id,
            self.peer,
            &self.readers,
            self.local,
            topic,
            signal,
        );
    }
}

impl ScopedRoomUseCases {
    /// Every current member of `room_id` with its online presence (plan
    /// slice S44e; see `space_presence`'s module doc), in ascending account
    /// order: whether it is online, its last seen, and -- only for an online
    /// member this device holds a live session with, never the local
    /// account -- the session's path and round-trip time, read now. A member
    /// the local account blocked reads as one that hides its status: never
    /// online, no last seen (plan slice S40). Refused with
    /// [`ScopedRoomError::NotSpaceMember`] when the local account is no
    /// member, as [`Self::space_members`] is.
    pub fn space_presence(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedMemberPresence>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local_account_id) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local_account_id,
            }
            .into());
        }
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        // What this device last saw before it started, even with no session.
        load_last_seen(&self.app, room_id);
        let members: Vec<AccountId> = state.members().map(|(account_id, _)| account_id).collect();
        let runtime = &self.app.scoped_room_runtime;
        let shown =
            runtime
                .space_presence()
                .members_shown(room_id, &members, local_account_id, now_ms);
        let blocked = super::blocks::blocked_accounts(&self.app);
        Ok(shown
            .into_iter()
            .map(|(account_id, online, last_seen_ms)| {
                // Plan slice S40: a member the local account blocked reads
                // as one that hides its status.
                let (online, last_seen_ms) = if blocked.contains(&account_id) {
                    (false, None)
                } else {
                    (online, last_seen_ms)
                };
                let link = if online && account_id != local_account_id {
                    runtime
                        .voice_presence()
                        .peer_link(room_id, account_id)
                        .map(|transport| ScopedPeerLink {
                            path: transport.path,
                            rtt_ms: transport.rtt_ms,
                        })
                } else {
                    None
                };
                ScopedMemberPresence {
                    account_id,
                    online,
                    last_seen_ms,
                    link,
                }
            })
            .collect())
    }

    /// Whether this device shares its status (plan slice S44e, ADR 0055
    /// owner decision 80); on until [`Self::set_presence_sharing`] turns it
    /// off.
    #[must_use]
    pub fn presence_sharing(&self) -> bool {
        self.app.scoped_room_runtime.space_presence().sharing()
    }

    /// Turns this device's status sharing on, with `hidden_since_ms`
    /// `None`, or off since `hidden_since_ms`, the time the user turned it
    /// off (plan slice S44e, ADR 0055 owner decision 80), which the caller
    /// keeps and hands again as the app opens. Off, every Space this device
    /// announced itself in or holds a session in gets an `OFFLINE | HIDDEN`
    /// state created at that time, sent to its sessions at once and to every
    /// session starting while sharing stays off, so peers show it offline
    /// without a last seen; nothing else is sent. With no network, the
    /// states are signed as the next sessions start. On announces it again
    /// at once, under a fresh incarnation, in every Space it holds a session
    /// in. Nothing when the setting does not change.
    pub fn set_presence_sharing(
        &self,
        hidden_since_ms: Option<u64>,
    ) -> Result<(), ScopedRoomError> {
        let sharing = match hidden_since_ms {
            Some(since_ms) => Sharing::Hidden { since_ms },
            None => Sharing::On,
        };
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        self.app
            .scoped_room_runtime
            .space_presence()
            .set_sharing(sharing, now_ms)?
            .apply(&self.app);
        Ok(())
    }

    /// This device goes offline (plan slice S44e, ADR 0055 owner decision
    /// 77): one `OFFLINE` state to every session of every Space it announces
    /// itself in, enqueued before the sessions end, as the network stops.
    /// Nothing announces it again until its session runtime starts again,
    /// under a fresh incarnation. Best effort: a Space whose state does not
    /// sign is left to expire.
    pub fn go_offline(&self) {
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        self.app
            .scoped_room_runtime
            .space_presence()
            .go_offline(now_ms)
            .apply(&self.app);
    }
}

/// This device's session runtime starts (see the module doc's "This
/// device's states"): going offline no longer holds.
pub(super) fn network_started(app: &HubApp) {
    app.scoped_room_runtime.space_presence().network_started();
}

/// This device's session runtime stopped, its sessions ended: every Space's
/// presence and typing books go and their tasks end (see the module doc's
/// "The book").
pub(super) fn network_stopped(app: &HubApp) {
    app.scoped_room_runtime
        .space_presence()
        .network_stopped()
        .apply(app);
    typing::drop_rooms(app, None);
}

/// One step of a Space's task, decided inside its `select!` and handled
/// outside it.
enum RoomStep {
    Admission(Result<ScopedLiveAdmission, broadcast::error::RecvError>),
    Woken,
    Due,
}

/// One Space's presence and typing task (see the module doc's "The book"):
/// holds the app weakly, subscribes to the Space's admission broadcast, and
/// ends once its book holds another task's wake or none -- the book went --
/// or the broadcast closes. The session that starts it has the book read
/// the stored last seen first ([`SessionPresence::join`]).
async fn run_room(
    app: Weak<HubApp>,
    room_id: RoomId,
    mut live: broadcast::Receiver<ScopedLiveAdmission>,
    wake: Arc<Notify>,
) {
    loop {
        let due = {
            let Some(app) = app.upgrade() else {
                return;
            };
            let runtime = &app.scoped_room_runtime;
            if !runtime.space_presence().runs(room_id, &wake) {
                return;
            }
            let presence_due = runtime.space_presence().next_due_ms(room_id);
            let typing_due = runtime.typing().next_due_ms(room_id);
            presence_due
                .into_iter()
                .chain(typing_due)
                .min()
                .zip(presence_now_ms())
                .map(|(due_ms, now_ms)| {
                    tokio::time::Instant::now()
                        + Duration::from_millis(due_ms.saturating_sub(now_ms))
                })
        };
        let step = tokio::select! {
            biased;
            admission = live.recv() => RoomStep::Admission(admission),
            () = wake.notified() => RoomStep::Woken,
            () = voice_presence::timer_due(due) => RoomStep::Due,
        };
        let Some(app) = app.upgrade() else {
            return;
        };
        match step {
            RoomStep::Admission(Ok(admission)) => {
                let may_change_standing = admission
                    .operations
                    .iter()
                    .any(|admitted| voice_presence::changes_standing(&admitted.operation));
                if may_change_standing {
                    drop_lost(&app, room_id);
                }
            }
            // What the task missed may have removed anyone.
            RoomStep::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                drop_lost(&app, room_id);
            }
            RoomStep::Admission(Err(broadcast::error::RecvError::Closed)) => {
                app.scoped_room_runtime
                    .space_presence()
                    .release(room_id, &wake);
                return;
            }
            // The book changed, or went: the loop reads it again.
            RoomStep::Woken => {}
            RoomStep::Due => {
                if let Some(now_ms) = presence_now_ms() {
                    tick(&app, room_id, now_ms);
                }
            }
        }
    }
}

/// `room_id`'s due presence and typing work at `now_ms`.
fn tick(app: &Arc<HubApp>, room_id: RoomId, now_ms: u64) {
    let runtime = &app.scoped_room_runtime;
    if let Ok(topic) = derive_room_scope_id(&authoring::space_scope(room_id)) {
        let queues = weak_session_queues(app, room_id, &topic);
        runtime
            .space_presence()
            .tick(room_id, topic, &queues, now_ms)
            .apply(app);
    }
    typing::tick(app, room_id, now_ms);
}

/// The writer queue of every live session in `room_id` of every peer that
/// may read `topic`, with its peer, held weakly: the strong queues
/// `session_queues` lends are dropped here, so nothing the book sends later
/// keeps a session's writer task alive.
fn weak_session_queues(
    app: &HubApp,
    room_id: RoomId,
    topic: &RoomScopeId,
) -> Vec<(AccountId, WeakWriterQueue)> {
    app.scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, topic, None)
        .into_iter()
        .map(|(peer, queue)| (peer, queue.downgrade()))
        .collect()
}

/// Reads `room_id`'s stored last seen into its book once per book -- as its
/// first session registers, or as its presence is first asked for -- after
/// pruning every row past the retention, and drops the rows of accounts that
/// are no members any more. A read that fails leaves the book without them,
/// its daily prune scheduled all the same.
fn load_last_seen(app: &Arc<HubApp>, room_id: RoomId) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    if !app.scoped_room_runtime.space_presence().begin_load(room_id) {
        return;
    }
    if let Err(error) = app.store().prune_room_scoped_last_seen(now_ms) {
        tracing::debug!(?error, "scoped space presence: pruning last seen failed");
    }
    let rows = app
        .store()
        .room_scoped_last_seen(room_id)
        .unwrap_or_else(|error| {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped space presence: reading last seen failed; the Space starts without it"
            );
            Vec::new()
        });
    app.scoped_room_runtime
        .space_presence()
        .load(room_id, rows, now_ms)
        .apply(app);
    drop_lost(app, room_id);
}

/// Drops at once everything `room_id`'s book holds of accounts that are no
/// members any more -- a kick, ban or leave removed them -- their last-seen
/// rows and member profile cards (plan slice S47b) included, and every
/// typing signal whose author lost its standing; or, when the local account
/// itself is no member any more after the book saw it one, the Space's whole
/// presence and typing books, which ends its task (see
/// [`ScopedSpacePresence::note_local_membership`]), and its stored member
/// profile cards.
fn drop_lost(app: &Arc<HubApp>, room_id: RoomId) {
    let runtime = &app.scoped_room_runtime;
    let presence = runtime.space_presence();
    match governance::state(app, room_id) {
        Ok(state) => {
            if let Ok(local_account_id) = runtime.local_account_id(app.store())
                && let Some(effects) =
                    presence.note_local_membership(room_id, state.is_member(local_account_id))
            {
                effects.apply(app);
                typing::drop_rooms(app, Some(room_id));
                member_profiles::clear(app, room_id);
                return;
            }
            member_profiles::drop_lost(app, room_id, &state);
            let lost: BTreeSet<AccountId> = presence
                .accounts(room_id)
                .into_iter()
                .filter(|account_id| !state.is_member(*account_id))
                .collect();
            if !lost.is_empty()
                && let Some(now_ms) = presence_now_ms()
            {
                presence.drop_accounts(room_id, &lost, now_ms).apply(app);
            }
        }
        Err(error) => tracing::debug!(
            room = ?room_id,
            ?error,
            "scoped space presence: reading the Space's state failed; its members stay until the \
             next check"
        ),
    }
    typing::drop_lost_standing(app, room_id);
}

/// Whether `unsigned` counts as a state at the receiver's `now_ms`: fresh,
/// and not expired by its creation time clamped to `now_ms`.
fn is_live_at(unsigned: &PresenceStateUnsigned, now_ms: u64) -> bool {
    let clamped_ms = unsigned.created_at_ms.min(now_ms);
    unsigned.is_fresh_at(now_ms) && now_ms < clamped_ms.saturating_add(PRESENCE_EXPIRY_MS)
}

/// Whether `state` carries its author device's signature, by the device's
/// key in its account's current manifest.
fn signed_by_member_device(app: &Arc<HubApp>, state: &SignedPresenceState) -> bool {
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
            hub_crypto::verify_presence_state_signature(entry.signing_public_key, state).is_ok()
        })
}

/// A fresh random incarnation, never all zero.
fn fresh_incarnation() -> Result<PresenceIncarnation, ScopedRoomError> {
    let mut bytes = [0_u8; 16];
    while bytes.iter().all(|byte| *byte == 0) {
        OsEntropy.fill(&mut bytes)?;
    }
    Ok(PresenceIncarnation::from_bytes(bytes))
}

/// Every key of `account_id`'s devices in a book.
fn device_range(account_id: AccountId) -> RangeInclusive<(AccountId, DeviceId)> {
    let first = DeviceId::from_bytes([0; DeviceId::BYTE_LEN]);
    let last = DeviceId::from_bytes([u8::MAX; DeviceId::BYTE_LEN]);
    (account_id, first)..=(account_id, last)
}

/// `states` as `PresenceState` frames on `topic`: in account and device
/// order, one state per device, at most [`PRESENCE_SNAPSHOT_MAX_STATES`] in
/// all and [`ROOM_SCOPED_SESSION_PRESENCE_STATES`] per frame.
pub(super) fn presence_frames(
    topic: RoomScopeId,
    states: &[SignedPresenceState],
) -> Vec<RoomScopedFrame> {
    let mut states = states.to_vec();
    states.sort_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states.dedup_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states.truncate(PRESENCE_SNAPSHOT_MAX_STATES);
    states
        .chunks(ROOM_SCOPED_SESSION_PRESENCE_STATES)
        .filter_map(|chunk| RoomScopedPresenceStates::new(chunk.to_vec()).ok())
        .map(|states| presence_frame(RoomScopedFrameKind::PresenceState { topic, states }))
        .collect()
}

fn presence_frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

/// Privacy-filtered read-side evidence for a current accepted contact. No stored/wire carrier.
#[derive(Clone, Debug)]
pub struct ScopedContactPresence {
    pub account_id: AccountId,
    pub online: bool,
    pub hidden: bool,
    pub visibility_known: bool,
    pub last_seen_ms: Option<u64>,
}

impl ScopedRoomUseCases {
    /// Fresh signed Space states may arrive via relay/gossip: a held direct link is not required.
    pub fn contact_visible_presence(
        &self,
        wanted: &[AccountId],
    ) -> Result<(Vec<ScopedContactPresence>, bool), ScopedProjectionError> {
        let local = self.local_account_id()?;
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let too_many_wanted = wanted.len() > 1024;
        let wanted: BTreeSet<_> = wanted.iter().copied().take(1024).collect();
        let rooms = self
            .app
            .store()
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        // Plan P-SPACE-SCALE R-SPACE-5: left and hidden Spaces are dropped before the 32 are
        // taken, so a left Space with a low id never pushes a live one out.
        let directory = self.space_directory().ok();
        let mut spaces = Vec::new();
        let mut partial = too_many_wanted;
        for room_id in rooms {
            let state = governance::state(&self.app, room_id)?;
            let hidden = directory.as_deref().is_some_and(|directory| {
                super::space_directory::space_hidden(directory, &state, local)
            });
            if !state.is_member(local) || hidden {
                continue;
            }
            if spaces.len() == 32 {
                partial = true;
                break;
            }
            spaces.push((room_id, state));
        }
        let mut evidence = Vec::new();
        for (room_id, state) in spaces {
            let members: BTreeSet<_> = wanted
                .iter()
                .copied()
                .filter(|peer| state.is_member(*peer))
                .collect();
            if members.is_empty() {
                continue;
            }
            load_last_seen(&self.app, room_id);
            // Copy signed observations only. Authority resolution/signature checks do no I/O under this lock.
            let presence = self.app.scoped_room_runtime.space_presence();
            let book = presence.state();
            let Some(room) = book.rooms.get(&room_id) else {
                continue;
            };
            for peer in members {
                if let Some(last) = room
                    .last_seen
                    .get(&peer)
                    .filter(|last| is_retained(last, now_ms))
                {
                    evidence.push(ContactPresenceEvidence {
                        state: last.state,
                        last_seen_ms: (!is_tombstone(last)).then_some(last.last_seen_ms),
                        online: false,
                    });
                }
                for (_, held) in room.held.range(device_range(peer)) {
                    if now_ms < held.expires_at_ms() {
                        evidence.push(ContactPresenceEvidence {
                            state: held.state,
                            last_seen_ms: None,
                            online: held.is_online(now_ms),
                        });
                    }
                }
            }
        }
        // A session ending on peer-key retirement leaves held presence until expiry. Revalidate each
        // signed candidate against the current resolved manifest instead of treating that cache as authority.
        evidence.retain(|candidate| signed_by_member_device(&self.app, &candidate.state));
        let blocked = super::blocks::blocked_accounts(&self.app);
        let (visible_online, hidden_accounts, known, seen) = contact_evidence_sets(&evidence);
        Ok((
            wanted
                .into_iter()
                .map(|peer| {
                    contact_visibility_row(
                        peer,
                        partial,
                        &visible_online,
                        &hidden_accounts,
                        &known,
                        &seen,
                        &blocked,
                    )
                })
                .collect(),
            partial,
        ))
    }
}

#[derive(Clone, Copy)]
struct ContactPresenceEvidence {
    state: SignedPresenceState,
    last_seen_ms: Option<u64>,
    online: bool,
}

/// Same-room sequence comparison stays in the existing protocol. Across rooms, sequences are
/// independent: only a provably later *different incarnation* can retire an old privacy barrier.
/// Sharing re-enable draws that new device-wide incarnation. Ambiguous ordering stays hidden.
fn contact_supersedes_hidden(
    visible: &PresenceStateUnsigned,
    hidden: &PresenceStateUnsigned,
) -> bool {
    if visible.account_id != hidden.account_id
        || visible.device_id != hidden.device_id
        || visible.device_generation != hidden.device_generation
    {
        return false;
    }
    if visible.room_id == hidden.room_id {
        return visible.supersedes(hidden);
    }
    visible.incarnation != hidden.incarnation
        && (visible.created_at_ms, visible.incarnation) > (hidden.created_at_ms, hidden.incarnation)
}

type ContactEvidenceSets = (
    BTreeSet<AccountId>,
    BTreeSet<AccountId>,
    BTreeSet<AccountId>,
    BTreeMap<AccountId, u64>,
);

fn contact_evidence_sets(evidence: &[ContactPresenceEvidence]) -> ContactEvidenceSets {
    let mut devices = BTreeMap::<(AccountId, DeviceId, u32), Vec<&ContactPresenceEvidence>>::new();
    for candidate in evidence {
        let state = &candidate.state.unsigned;
        devices
            .entry((state.account_id, state.device_id, state.device_generation))
            .or_default()
            .push(candidate);
    }
    let mut online = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut known = BTreeSet::new();
    let mut seen = BTreeMap::<AccountId, u64>::new();
    for ((peer, _, _), candidates) in devices {
        let barriers: Vec<_> = candidates
            .iter()
            .filter(|candidate| {
                candidate
                    .state
                    .unsigned
                    .flags
                    .contains(PresenceFlags::HIDDEN)
            })
            .collect();
        let mut visible = false;
        for candidate in &candidates {
            let state = &candidate.state.unsigned;
            if state.flags.contains(PresenceFlags::HIDDEN)
                || !barriers
                    .iter()
                    .all(|hidden| contact_supersedes_hidden(state, &hidden.state.unsigned))
            {
                continue;
            }
            visible = true;
            known.insert(peer);
            if candidate.online {
                online.insert(peer);
            }
            if let Some(at) = candidate.last_seen_ms {
                seen.entry(peer)
                    .and_modify(|last| *last = (*last).max(at))
                    .or_insert(at);
            }
        }
        if !visible && !barriers.is_empty() {
            hidden.insert(peer);
        }
    }
    (online, hidden, known, seen)
}

fn contact_visibility_row(
    peer: AccountId,
    partial: bool,
    online: &BTreeSet<AccountId>,
    hidden: &BTreeSet<AccountId>,
    known: &BTreeSet<AccountId>,
    seen: &BTreeMap<AccountId, u64>,
    blocked: &BTreeSet<AccountId>,
) -> ScopedContactPresence {
    let online = !partial && online.contains(&peer);
    let hidden = blocked.contains(&peer) || !online && hidden.contains(&peer);
    let visibility_known = !partial && !hidden && known.contains(&peer);
    ScopedContactPresence {
        account_id: peer,
        online: online && !hidden,
        hidden,
        visibility_known,
        last_seen_ms: (!hidden && visibility_known && !online)
            .then(|| seen.get(&peer).copied())
            .flatten(),
    }
}

#[cfg(test)]
mod tests {
    //! The book on its own, fed states that passed validation (plan slice
    //! S44e): what it holds, shows, stores, forwards, answers and publishes,
    //! by the times it is handed. `space_presence_tests` drives it over real
    //! sessions.

    use hub_core::wire::Ed25519Signature;
    use tokio::sync::mpsc;

    use super::*;
    use crate::scoped_room::sync::QueuedFrame;

    const NOW: u64 = 1_800_000_000_000;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    fn room() -> RoomId {
        RoomId::from_bytes([9; RoomId::BYTE_LEN])
    }

    fn topic() -> RoomScopeId {
        derive_room_scope_id(&authoring::space_scope(room())).expect("the Space topic")
    }

    /// A state of account `account_byte`'s device `device`, as validation
    /// passed it: the book never checks a signature itself.
    fn state(
        account_byte: u8,
        device: u8,
        incarnation: u8,
        sequence: u64,
        flags: PresenceFlags,
        created_at_ms: u64,
    ) -> SignedPresenceState {
        SignedPresenceState {
            version: WireVersion::new(),
            unsigned: PresenceStateUnsigned {
                version: WireVersion::new(),
                room_id: room(),
                account_id: account(account_byte),
                device_id: DeviceId::from_bytes([device; DeviceId::BYTE_LEN]),
                device_generation: 1,
                incarnation: PresenceIncarnation::from_bytes([incarnation; 16]),
                sequence,
                flags,
                created_at_ms,
            },
            device_signature: Ed25519Signature::from_bytes([1; 64]),
        }
    }

    /// Whether the book shows `account_id` online at `now_ms`, and its last
    /// seen.
    fn shown(
        presence: &ScopedSpacePresence,
        account_id: AccountId,
        now_ms: u64,
    ) -> (bool, Option<u64>) {
        let rows = presence.members_shown(room(), &[account_id], account(0xEE), now_ms);
        (rows[0].1, rows[0].2)
    }

    /// Hands `effects`' frames to their queues, as `Effects::apply` does.
    fn send(effects: &Effects) {
        for (queues, frames) in &effects.outgoing {
            for queue in queues.iter().filter_map(WeakWriterQueue::upgrade) {
                for frame in frames {
                    queue.enqueue_live(frame.clone()).expect("a frame encodes");
                }
            }
        }
    }

    /// The states of every `PresenceState` frame waiting on `frames`, each
    /// frame's apart.
    fn sent_states(
        frames: &mut mpsc::UnboundedReceiver<QueuedFrame>,
    ) -> Vec<Vec<SignedPresenceState>> {
        let mut sent = Vec::new();
        while let Ok(queued) = frames.try_recv() {
            if let RoomScopedFrameKind::PresenceState { states, .. } = queued.frame.kind {
                sent.push(states.into_inner());
            }
        }
        sent
    }

    /// Plan slice S44e: an account is online while one of its devices is;
    /// a device going offline cleanly leaves it online through another, and
    /// once the other's state expires its last seen -- the newest state's
    /// time, the going-offline one included -- goes to the store.
    #[test]
    fn an_account_is_online_while_one_of_its_devices_is() {
        let presence = ScopedSpacePresence::default();
        let alice = account(1);
        let both = vec![
            state(1, 1, 1, 1, PresenceFlags::NONE, NOW),
            state(1, 2, 2, 1, PresenceFlags::NONE, NOW + 10_000),
        ];
        let effects = presence.admit(room(), account(7), both, Vec::new(), NOW + 10_000, true);
        assert!(
            effects.publish.contains(&room()),
            "the account turned online"
        );
        assert_eq!(
            shown(&presence, alice, NOW + 10_000),
            (true, Some(NOW + 10_000))
        );

        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 20_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![offline],
            Vec::new(),
            NOW + 20_000,
            true,
        );
        assert!(
            effects.persist.is_empty(),
            "still online through its other device"
        );
        assert_eq!(
            shown(&presence, alice, NOW + 20_000),
            (true, Some(NOW + 20_000))
        );

        let expiry = NOW + 10_000 + PRESENCE_EXPIRY_MS;
        let effects = presence.tick(room(), topic(), &[], expiry - 1);
        assert!(effects.persist.is_empty());
        let effects = presence.tick(room(), topic(), &[], expiry);
        assert_eq!(shown(&presence, alice, expiry), (false, Some(NOW + 20_000)));
        let stored: Vec<u64> = effects.persist.iter().map(|row| row.last_seen_ms).collect();
        assert_eq!(stored, vec![NOW + 20_000]);
        assert!(
            effects.publish.contains(&room()),
            "the account turned offline"
        );
    }

    /// Test round 1, T33: an account turning online is named, so what the
    /// local account still owes it goes at once; another device of an
    /// account already online, or a device going offline, names nobody.
    #[test]
    fn an_account_turning_online_is_named_for_a_prompt_retry() {
        let presence = ScopedSpacePresence::default();
        let first = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), account(7), vec![first], Vec::new(), NOW, true);
        assert_eq!(effects.came_online, BTreeSet::from([account(1)]));

        let second = state(1, 2, 2, 1, PresenceFlags::NONE, NOW + 1_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![second],
            Vec::new(),
            NOW + 1_000,
            true,
        );
        assert!(effects.came_online.is_empty(), "already online");

        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 2_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![offline],
            Vec::new(),
            NOW + 2_000,
            true,
        );
        assert!(effects.came_online.is_empty(), "going offline");
    }

    /// Plan slice S44e: a state from the future counts from its receipt, so
    /// it never lives past the expiry after it arrived, and its last seen is
    /// its receipt.
    #[test]
    fn a_future_dated_state_counts_from_its_receipt() {
        let presence = ScopedSpacePresence::default();
        let ahead = state(1, 1, 1, 1, PresenceFlags::NONE, NOW + 60_000);
        presence.admit(room(), account(7), vec![ahead], Vec::new(), NOW, true);
        assert_eq!(
            presence.next_due_ms(room()),
            Some(NOW + PRESENCE_FORWARD_BATCH_MS)
        );
        presence.tick(room(), topic(), &[], NOW + PRESENCE_FORWARD_BATCH_MS);
        assert_eq!(presence.next_due_ms(room()), Some(NOW + PRESENCE_EXPIRY_MS));
        presence.tick(room(), topic(), &[], NOW + PRESENCE_EXPIRY_MS);
        assert_eq!(
            shown(&presence, account(1), NOW + PRESENCE_EXPIRY_MS),
            (false, Some(NOW))
        );
    }

    /// Plan slice S44e: an `OFFLINE` state ends presence at once and stores
    /// the last seen; a `HIDDEN` one leaves the account's tombstone, stored
    /// at once and erasing nothing, which shows no last seen.
    #[test]
    fn going_offline_stores_last_seen_and_hiding_leaves_a_tombstone() {
        let presence = ScopedSpacePresence::default();
        let alice = account(1);
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), account(7), vec![online], Vec::new(), NOW, true);
        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 5_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![offline],
            Vec::new(),
            NOW + 5_000,
            true,
        );
        assert_eq!(
            shown(&presence, alice, NOW + 5_000),
            (false, Some(NOW + 5_000))
        );
        assert_eq!(effects.persist.len(), 1);
        assert_eq!(effects.persist[0].last_seen_ms, NOW + 5_000);
        assert_eq!(effects.persist[0].state, offline);

        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 3, flags, NOW + 6_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![hidden],
            Vec::new(),
            NOW + 6_000,
            true,
        );
        let tombstone = RoomScopedLastSeen {
            last_seen_ms: NOW + 6_000,
            state: hidden,
        };
        assert!(effects.erase.is_empty(), "hiding erases nothing");
        assert_eq!(effects.persist, vec![tombstone]);
        assert_eq!(shown(&presence, alice, NOW + 6_000), (false, None));
        assert_eq!(presence.last_seen_of(room(), alice), Some(tombstone));
    }

    /// Review finding P-2: a tombstone refuses every older evidence and
    /// every older state of the device that hid, also once the book starts
    /// again from the store; another device's newer state shows the account
    /// again.
    #[test]
    fn a_tombstone_refuses_older_evidence_and_the_hiding_device_s_older_states() {
        let presence = ScopedSpacePresence::default();
        let alice = account(1);
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 2, flags, NOW + 1_000);
        let both = vec![online, hidden];
        presence.admit(room(), account(7), both, Vec::new(), NOW + 1_000, true);
        let old = state(1, 2, 3, 1, PresenceFlags::OFFLINE, NOW - 3_600_000);
        assert!(!presence.wants(room(), &old.unsigned, false, NOW + 2_000));
        let evidence = vec![old];
        presence.admit(room(), account(8), Vec::new(), evidence, NOW + 2_000, false);
        assert_eq!(shown(&presence, alice, NOW + 2_000), (false, None));

        let restarted = ScopedSpacePresence::default();
        let tombstone = RoomScopedLastSeen {
            last_seen_ms: NOW + 1_000,
            state: hidden,
        };
        restarted.load(room(), vec![tombstone], NOW + 2_000);
        assert!(
            !restarted.wants(room(), &online.unsigned, true, NOW + 2_000),
            "the hiding device's earlier state is a replay"
        );
        assert!(!restarted.wants(room(), &old.unsigned, false, NOW + 2_000));
        assert_eq!(shown(&restarted, alice, NOW + 2_000), (false, None));

        let other = vec![state(1, 2, 4, 1, PresenceFlags::OFFLINE, NOW + 3_000)];
        restarted.admit(room(), account(8), other, Vec::new(), NOW + 3_000, true);
        assert_eq!(
            shown(&restarted, alice, NOW + 3_000),
            (false, Some(NOW + 3_000))
        );
    }

    /// Review finding P-6: a batch in which one device hides and a later
    /// state of another device of the account goes offline stores the newer
    /// row; nothing it stores is erased after it.
    #[test]
    fn a_batch_hiding_one_device_then_another_going_offline_keeps_the_newer_row() {
        let directory = tempfile::tempdir().expect("create a data directory");
        let app = HubApp::open(Some(directory.path())).expect("open app");
        let presence = ScopedSpacePresence::default();
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 1, flags, NOW + 1_000);
        let offline = state(1, 2, 2, 1, PresenceFlags::OFFLINE, NOW + 2_000);
        let batch = vec![hidden, offline];
        presence
            .admit(room(), account(7), batch, Vec::new(), NOW + 2_000, true)
            .apply(&app);
        let newer = RoomScopedLastSeen {
            last_seen_ms: NOW + 2_000,
            state: offline,
        };
        let stored = app
            .store()
            .room_scoped_last_seen(room())
            .expect("read the stored last seen");
        assert_eq!(stored, vec![newer]);
        assert_eq!(
            shown(&presence, account(1), NOW + 2_000),
            (false, Some(NOW + 2_000))
        );
    }

    /// Plan slice S44e: a state of an older incarnation never replaces a
    /// newer one's, whatever its sequence; the very state held again only
    /// adds its sender to the holders.
    #[test]
    fn an_older_incarnation_does_not_supersede() {
        let presence = ScopedSpacePresence::default();
        let newer = state(1, 1, 2, 1, PresenceFlags::NONE, NOW + 5_000);
        presence.admit(
            room(),
            account(7),
            vec![newer],
            Vec::new(),
            NOW + 5_000,
            true,
        );
        let older = state(1, 1, 1, 9, PresenceFlags::OFFLINE, NOW);
        let later = NOW + 5_100;
        let effects = presence.admit(room(), account(8), vec![older], Vec::new(), later, true);
        assert!(effects.publish.is_empty() && effects.persist.is_empty());
        assert!(shown(&presence, account(1), NOW + 5_100).0);
        presence.admit(
            room(),
            account(8),
            vec![newer],
            Vec::new(),
            NOW + 5_200,
            true,
        );
        let book = presence.state();
        let held = &book.rooms[&room()].held[&(account(1), newer.unsigned.device_id)];
        assert_eq!(held.state, newer);
        assert_eq!(held.holders, BTreeSet::from([account(7), account(8)]));
    }

    /// Review finding P-4: an expired state leaves its device a floor until
    /// nothing it superseded can be fresh, so an earlier state of the same
    /// incarnation, future-dated by its author's clock, is not taken again
    /// once the going-offline state after it expired.
    #[test]
    fn an_expired_state_leaves_a_floor_against_its_replay() {
        let presence = ScopedSpacePresence::default();
        let ahead_ms = NOW + 250_000;
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, ahead_ms);
        presence.admit(room(), account(7), vec![online], Vec::new(), NOW, true);
        let offline = vec![state(1, 1, 1, 2, PresenceFlags::OFFLINE, ahead_ms + 1)];
        let receipt_ms = NOW + 1_000;
        presence.admit(room(), account(7), offline, Vec::new(), receipt_ms, true);
        let expiry = receipt_ms + PRESENCE_EXPIRY_MS;
        presence.tick(room(), topic(), &[], expiry);
        assert!(!presence.holds_state_of(room(), account(1)));

        let replay_ms = expiry + 1;
        assert!(!presence.wants(room(), &online.unsigned, true, replay_ms));
        let replay = vec![online];
        presence.admit(room(), account(8), replay, Vec::new(), replay_ms, true);
        assert!(!presence.holds_state_of(room(), account(1)));
        assert!(!shown(&presence, account(1), replay_ms).0);

        let kept_ms = ahead_ms + 1 + FLOOR_KEEP_MS;
        presence.tick(room(), topic(), &[], kept_ms - 1);
        assert!(!presence.wants(room(), &online.unsigned, true, kept_ms - 1));
        presence.tick(room(), topic(), &[], kept_ms);
        assert!(
            presence.wants(room(), &online.unsigned, true, kept_ms),
            "the floor goes with its keep"
        );
    }

    /// Plan slice S44e: new states wait a second and go out batched, each
    /// peer's frame leaving out the states that peer sent here.
    #[test]
    fn forwarding_waits_a_second_and_skips_holders() {
        let presence = ScopedSpacePresence::default();
        let first = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let second = state(2, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), account(7), vec![first], Vec::new(), NOW, true);
        presence.admit(
            room(),
            account(8),
            vec![second],
            Vec::new(),
            NOW + 200,
            true,
        );
        presence.admit(room(), account(8), vec![first], Vec::new(), NOW + 300, true);
        assert_eq!(
            presence.next_due_ms(room()),
            Some(NOW + PRESENCE_FORWARD_BATCH_MS)
        );

        let (to_seven, mut seven) = WriterQueue::new_for_test();
        let (to_eight, mut eight) = WriterQueue::new_for_test();
        let (to_nine, mut nine) = WriterQueue::new_for_test();
        // The test holds the strong queues, as their sessions would.
        let queues = vec![
            (account(7), to_seven.downgrade()),
            (account(8), to_eight.downgrade()),
            (account(9), to_nine.downgrade()),
        ];
        let before = NOW + PRESENCE_FORWARD_BATCH_MS - 1;
        let early = presence.tick(room(), topic(), &queues, before);
        assert!(
            early.outgoing.is_empty(),
            "nothing goes out before the second passes"
        );
        send(&presence.tick(room(), topic(), &queues, NOW + PRESENCE_FORWARD_BATCH_MS));
        assert_eq!(sent_states(&mut seven), vec![vec![second]]);
        assert!(sent_states(&mut eight).is_empty(), "the peer holds both");
        assert_eq!(sent_states(&mut nine), vec![vec![first, second]]);
        send(&presence.tick(
            room(),
            topic(),
            &queues,
            NOW + 2 * PRESENCE_FORWARD_BATCH_MS,
        ));
        assert!(
            sent_states(&mut nine).is_empty(),
            "each state is forwarded once"
        );
    }

    /// Plan slice S44e: what the book shows is published at most once a
    /// second; a heartbeat changes nothing and publishes nothing.
    #[test]
    fn invalidations_are_published_at_most_once_a_second() {
        let presence = ScopedSpacePresence::default();
        let alice = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), account(7), vec![alice], Vec::new(), NOW, false);
        assert!(effects.publish.contains(&room()));
        let bob = state(2, 1, 1, 1, PresenceFlags::NONE, NOW + 100);
        let effects = presence.admit(room(), account(7), vec![bob], Vec::new(), NOW + 100, false);
        assert!(effects.publish.is_empty(), "the second change waits");
        assert_eq!(
            presence.next_due_ms(room()),
            Some(NOW + INVALIDATION_INTERVAL_MS)
        );
        let effects = presence.tick(room(), topic(), &[], NOW + INVALIDATION_INTERVAL_MS);
        assert!(effects.publish.contains(&room()));

        let heartbeat = state(1, 1, 1, 2, PresenceFlags::NONE, NOW + 60_000);
        let effects = presence.admit(
            room(),
            account(7),
            vec![heartbeat],
            Vec::new(),
            NOW + 60_000,
            false,
        );
        assert!(effects.publish.is_empty(), "a heartbeat never publishes");
        let effects = presence.tick(room(), topic(), &[], NOW + 61_000);
        assert!(effects.publish.is_empty());
    }

    /// Plan slice S44e: a request is answered once a minute per peer, with
    /// the evidence of offline accounts only when it asks for it; evidence
    /// is never forwarded nor shown online.
    #[test]
    fn requests_are_answered_once_a_minute_and_evidence_stays_here() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let old = state(2, 1, 1, 1, PresenceFlags::NONE, NOW - 3_600_000);
        let effects = presence.admit(room(), account(7), vec![online], vec![old], NOW, true);
        let stored: Vec<u64> = effects.persist.iter().map(|row| row.last_seen_ms).collect();
        assert_eq!(
            stored,
            vec![NOW - 3_600_000],
            "evidence of an offline account is stored"
        );
        assert_eq!(
            shown(&presence, account(2), NOW),
            (false, Some(NOW - 3_600_000))
        );

        let (to_nine, mut nine) = WriterQueue::new_for_test();
        let queues = vec![(account(9), to_nine.downgrade())];
        send(&presence.tick(room(), topic(), &queues, NOW + PRESENCE_FORWARD_BATCH_MS));
        assert_eq!(
            sent_states(&mut nine),
            vec![vec![online]],
            "evidence is never forwarded"
        );

        let answer = presence.answer(room(), account(9), false, NOW + 2_000);
        assert_eq!(answer, Some(vec![online]));
        let again = NOW + 2_000 + PRESENCE_REQUEST_MIN_INTERVAL_MS - 1;
        assert_eq!(presence.answer(room(), account(9), true, again), None);
        let later = NOW + 2_000 + PRESENCE_REQUEST_MIN_INTERVAL_MS;
        assert_eq!(
            presence.answer(room(), account(9), true, later),
            Some(vec![online, old])
        );
    }

    /// Review finding P-5: last seen past the 30-day retention is neither
    /// shown nor served, and the book prunes it -- in memory, and in the
    /// store through its effects -- once a day from its load.
    #[test]
    fn last_seen_past_the_retention_is_hidden_and_pruned_daily() {
        let presence = ScopedSpacePresence::default();
        let seen = RoomScopedLastSeen {
            last_seen_ms: NOW,
            state: state(1, 1, 1, 1, PresenceFlags::OFFLINE, NOW),
        };
        let loaded_ms = NOW + LAST_SEEN_RETENTION_MS - 3_600_000;
        presence.load(room(), vec![seen], loaded_ms);
        assert_eq!(shown(&presence, account(1), loaded_ms), (false, Some(NOW)));
        let prune_ms = loaded_ms + LAST_SEEN_PRUNE_INTERVAL_MS;
        assert_eq!(presence.next_due_ms(room()), Some(prune_ms));

        let past_ms = NOW + LAST_SEEN_RETENTION_MS + 1;
        assert_eq!(shown(&presence, account(1), past_ms), (false, None));
        assert_eq!(
            presence.answer(room(), account(9), true, past_ms),
            Some(Vec::new())
        );
        assert_eq!(presence.last_seen_of(room(), account(1)), Some(seen));

        let effects = presence.tick(room(), topic(), &[], prune_ms);
        assert_eq!(effects.prune_at_ms, Some(prune_ms));
        assert_eq!(presence.last_seen_of(room(), account(1)), None);
        assert_eq!(
            presence.next_due_ms(room()),
            Some(prune_ms + LAST_SEEN_PRUNE_INTERVAL_MS)
        );
    }

    /// Plan slice S44e: only the greeting of a session that started in a
    /// cold book asks, the Space's first request since its book started
    /// asking for last seen too.
    #[test]
    fn a_cold_book_asks_and_a_warm_one_does_not() {
        let presence = ScopedSpacePresence::default();
        let mut effects = Effects::default();
        let mut asks = |now_ms: u64| {
            let started = presence.session_started(room(), now_ms, &mut effects);
            presence.greeting(room(), started.cold, now_ms).request
        };
        assert_eq!(asks(NOW), Some(true));
        assert_eq!(asks(NOW + 1), None);
        presence.session_ended(room(), None, NOW + 10);
        presence.session_ended(room(), None, NOW + 10);
        let warm = NOW + 10 + PRESENCE_EXPIRY_MS - 1;
        assert_eq!(asks(warm), None);
        presence.session_ended(room(), None, warm);
        let cold = warm + PRESENCE_EXPIRY_MS;
        assert_eq!(asks(cold), Some(false));
    }

    /// Plan slice S44e: a session greeting its peer later -- one of a
    /// device joining the Space, whose peer reads the Space topic only once
    /// the session brought the Space's state -- still asks when the book was
    /// cold as it started, although another session started meanwhile.
    #[test]
    fn a_late_greeting_still_asks_a_book_cold_at_its_start() {
        let presence = ScopedSpacePresence::default();
        let mut effects = Effects::default();
        let joining = presence.session_started(room(), NOW, &mut effects);
        let other = presence.session_started(room(), NOW + 1, &mut effects);
        assert_eq!(presence.greeting(room(), other.cold, NOW + 1).request, None);
        let late = presence.greeting(room(), joining.cold, NOW + 5_000);
        assert_eq!(late.request, Some(true));
        assert_eq!(late.state, None, "no key, nothing to announce");
    }

    /// Plan slice S44e: a removed member's states and last seen go at once.
    #[test]
    fn a_removed_member_is_dropped_with_its_last_seen() {
        let presence = ScopedSpacePresence::default();
        let offline = state(1, 1, 1, 1, PresenceFlags::OFFLINE, NOW);
        presence.admit(room(), account(7), vec![offline], Vec::new(), NOW, true);
        assert_eq!(presence.accounts(room()), BTreeSet::from([account(1)]));
        let lost = BTreeSet::from([account(1)]);
        let effects = presence.drop_accounts(room(), &lost, NOW + 2_000);
        assert_eq!(effects.erase, vec![(room(), account(1))]);
        assert!(effects.publish.contains(&room()));
        assert!(!presence.holds_state_of(room(), account(1)));
        assert_eq!(shown(&presence, account(1), NOW + 2_000), (false, None));
    }

    /// Review finding P-7: the session runtime's stop retires every book:
    /// the last seen of each account shown online goes to the store, each
    /// Space's presence is published, and each task finds its book gone.
    #[test]
    fn a_stopped_network_retires_every_book() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), account(7), vec![online], Vec::new(), NOW, true);
        let wake = Arc::new(Notify::new());
        let mut book = presence.state();
        let room_book = book.rooms.get_mut(&room()).expect("the Space's book");
        room_book.wake = Some(Arc::clone(&wake));
        drop(book);
        assert!(presence.runs(room(), &wake));

        let effects = presence.network_stopped();
        let seen = RoomScopedLastSeen {
            last_seen_ms: NOW,
            state: online,
        };
        assert_eq!(effects.persist, vec![seen]);
        assert!(effects.publish.contains(&room()));
        assert!(
            !presence.runs(room(), &wake),
            "the task finds its book gone"
        );
        assert_eq!(shown(&presence, account(1), NOW + 1_000), (false, None));
    }

    /// Review finding R2-1: with the hider's clock 120 s ahead, its
    /// heartbeat from before it hid outruns the tombstone's receipt time, and
    /// still never replaces the tombstone -- neither as evidence answered to
    /// a restarted book nor in a book that took it before the tombstone
    /// loaded: the device's own order decides.
    #[test]
    fn a_tombstone_outlasts_an_earlier_state_from_a_clock_ahead() {
        let presence = ScopedSpacePresence::default();
        let heartbeat = state(1, 1, 1, 1, PresenceFlags::NONE, NOW + 120_000);
        presence.admit(room(), account(7), vec![heartbeat], Vec::new(), NOW, true);
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 2, flags, NOW + 150_000);
        let receipt_ms = NOW + 30_000;
        let hides = vec![hidden];
        presence.admit(room(), account(7), hides, Vec::new(), receipt_ms, true);
        let tombstone = RoomScopedLastSeen {
            last_seen_ms: receipt_ms,
            state: hidden,
        };
        assert_eq!(presence.last_seen_of(room(), account(1)), Some(tombstone));

        // Too old to count as online, answered to a restarted book.
        let answer_ms = NOW + 300_000;
        let answer = || vec![heartbeat];
        let restarted = ScopedSpacePresence::default();
        restarted.load(room(), vec![tombstone], answer_ms);
        assert!(!restarted.wants(room(), &heartbeat.unsigned, false, answer_ms));
        restarted.admit(room(), account(8), Vec::new(), answer(), answer_ms, false);
        assert_eq!(restarted.last_seen_of(room(), account(1)), Some(tombstone));
        assert_eq!(shown(&restarted, account(1), answer_ms), (false, None));

        // Taken before the stored tombstone loaded: the tombstone wins.
        let raced = ScopedSpacePresence::default();
        raced.admit(room(), account(8), Vec::new(), answer(), answer_ms, false);
        raced.load(room(), vec![tombstone], answer_ms);
        assert_eq!(raced.last_seen_of(room(), account(1)), Some(tombstone));
    }

    /// Review finding R2-2: a flood of tombstones goes to the store as
    /// evidence does, each put without waiting for the disk; the Space's task
    /// has the disk catch up at most once a second. A hidden state that does
    /// not supersede the tombstone of its device is not taken.
    #[test]
    fn a_flood_of_tombstones_costs_at_most_one_sync_a_second() {
        let presence = ScopedSpacePresence::default();
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = |sequence: u64| state(1, 1, 1, sequence, flags, NOW - 3_600_000 + sequence);
        let mut stored = 0;
        for sequence in 1..=100 {
            let flood = vec![hidden(sequence)];
            let effects = presence.admit(room(), account(7), Vec::new(), flood, NOW, false);
            assert!(!effects.sync, "a session never waits for the disk");
            stored += effects.persist.len();
        }
        assert_eq!(stored, 100);
        assert!(!presence.wants(room(), &hidden(50).unsigned, false, NOW));

        assert_eq!(presence.next_due_ms(room()), Some(0));
        assert!(presence.tick(room(), topic(), &[], NOW).sync);
        let more = vec![hidden(101)];
        presence.admit(room(), account(7), Vec::new(), more, NOW + 10, false);
        let second_ms = NOW + TOMBSTONE_SYNC_INTERVAL_MS;
        assert!(!presence.tick(room(), topic(), &[], second_ms - 1).sync);
        assert!(presence.tick(room(), topic(), &[], second_ms).sync);
        assert!(!presence.tick(room(), topic(), &[], second_ms + 1).sync);
    }

    /// Review finding R2-6: a session's end counts only in the book it
    /// started in, so one outliving the network's stop never ends a session
    /// of the next network's book.
    #[test]
    fn a_session_ends_only_in_the_book_it_started_in() {
        let presence = ScopedSpacePresence::default();
        let first_wake = Arc::new(Notify::new());
        let mut book = presence.state();
        book.rooms.entry(room()).or_default().wake = Some(Arc::clone(&first_wake));
        drop(book);
        let mut effects = Effects::default();
        let before = presence.session_started(room(), NOW, &mut effects);
        let first_book = before.book.expect("the book's wake");
        assert!(Arc::ptr_eq(&first_book, &first_wake));

        presence.network_stopped();
        let after = presence.session_started(room(), NOW + 1, &mut effects);
        let started = |presence: &ScopedSpacePresence| presence.state().rooms[&room()].started;
        // The earlier book's session ends nothing in this one.
        presence.session_ended(room(), Some(&first_wake), NOW + 2);
        assert_eq!(started(&presence), 1);
        presence.session_ended(room(), after.book.as_ref(), NOW + 3);
        assert_eq!(started(&presence), 0);
    }

    /// Review finding R2-7: leaving a Space takes its stored last seen with
    /// its book, instead of storing more of it.
    #[test]
    fn leaving_a_space_clears_its_last_seen() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), account(7), vec![online], Vec::new(), NOW, true);
        assert!(presence.note_local_membership(room(), true).is_none());
        let effects = presence
            .note_local_membership(room(), false)
            .expect("the book goes");
        assert_eq!(effects.clear, vec![room()]);
        assert!(effects.persist.is_empty());
        assert!(effects.publish.contains(&room()));
        assert_eq!(shown(&presence, account(1), NOW), (false, None));
    }

    /// Plan slice S44e: a book that never saw the local account a member --
    /// a device joining the Space, before its session brought its
    /// acceptance -- stays, holding what it took, until the account is a
    /// member and then none.
    #[test]
    fn a_book_stays_until_it_saw_the_local_account_a_member() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), account(7), vec![online], Vec::new(), NOW, true);
        assert!(presence.note_local_membership(room(), false).is_none());
        assert!(presence.holds_state_of(room(), account(1)));
        assert!(presence.note_local_membership(room(), true).is_none());
        assert!(presence.note_local_membership(room(), true).is_none());
        assert!(presence.note_local_membership(room(), false).is_some());
        assert!(!presence.holds_state_of(room(), account(1)));
    }
}

#[cfg(test)]
mod contact_visibility_tests {
    use super::*;
    #[test]
    fn signed_visible_online_does_not_require_a_link_but_hidden_and_partial_forbid_last_seen() {
        let peer = AccountId::from_bytes([4; 32]);
        let online = BTreeSet::from([peer]);
        let known = online.clone();
        let seen = BTreeMap::from([(peer, 1000)]);
        let none = BTreeSet::new();
        let visible = contact_visibility_row(peer, false, &online, &none, &known, &seen, &none);
        assert!(visible.online);
        assert!(!visible.hidden);
        assert_eq!(visible.last_seen_ms, None);
        let hidden = contact_visibility_row(peer, false, &none, &known, &known, &seen, &none);
        assert!(!hidden.online);
        assert!(hidden.hidden);
        assert!(!hidden.visibility_known);
        assert_eq!(hidden.last_seen_ms, None);
        let partial = contact_visibility_row(peer, true, &online, &none, &known, &seen, &none);
        assert!(!partial.online);
        assert!(!partial.visibility_known);
        assert_eq!(partial.last_seen_ms, None);
    }
    #[test]
    fn unknown_dm_only_and_blocked_peer_do_not_gain_visibility_from_saved_time() {
        let peer = AccountId::from_bytes([4; 32]);
        let none = BTreeSet::new();
        let seen = BTreeMap::from([(peer, 1000)]);
        let unknown = contact_visibility_row(peer, false, &none, &none, &none, &seen, &none);
        assert!(!unknown.online);
        assert!(!unknown.visibility_known);
        assert_eq!(unknown.last_seen_ms, None);
        let blocked = BTreeSet::from([peer]);
        let denied =
            contact_visibility_row(peer, false, &blocked, &none, &blocked, &seen, &blocked);
        assert!(!denied.online);
        assert!(denied.hidden);
        assert_eq!(denied.last_seen_ms, None);
    }
    #[test]
    fn cross_room_sequences_do_not_override_hidden_but_a_provably_new_incarnation_does() {
        let hidden = PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            account_id: AccountId::from_bytes([2; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([4; 16]),
            sequence: 2,
            flags: PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
            created_at_ms: 1000,
        };
        let mut visible = hidden;
        visible.room_id = RoomId::from_bytes([5; 32]);
        visible.flags = PresenceFlags::NONE;
        visible.sequence = 900;
        visible.created_at_ms = 2000;
        assert!(
            !contact_supersedes_hidden(&visible, &hidden),
            "per-room sequence is not global"
        );
        visible.incarnation = PresenceIncarnation::from_bytes([6; 16]);
        assert!(contact_supersedes_hidden(&visible, &hidden));
        visible.created_at_ms = 999;
        assert!(
            !contact_supersedes_hidden(&visible, &hidden),
            "ambiguous/new-incarnation clock order fails closed"
        );
        visible.room_id = hidden.room_id;
        visible.incarnation = hidden.incarnation;
        visible.sequence = 3;
        assert!(
            contact_supersedes_hidden(&visible, &hidden),
            "same-room sequence still follows the protocol"
        );
        visible.device_generation = 2;
        assert!(!contact_supersedes_hidden(&visible, &hidden));
    }
}
