//! Plan slice S44e (ADR 0055 decisions 77 to 81): who of a Space's
//! members is online, when each was last seen, and the link this device
//! holds with them. Online presence is ephemeral: every state lives in this
//! app's memory ([`ScopedSpacePresence`], held by the registry); only an
//! account's last-seen evidence, or its tombstone, is kept, in the store's
//! `room_scoped_last_seen` table (decision 79).
//!
//! ## This device's states
//!
//! While its network runs, a device whose status sharing is on (owner
//! decision 80; [`ScopedRoomUseCases::set_presence_sharing`], on by default)
//! announces itself in each Space it holds a session in: a presence state
//! signed by the device key the sessions run with, under a random
//! incarnation drawn when the book first gets that key -- once per network
//! run, since going offline and the session runtime's stop forget it -- one
//! sequence above the last and created after it. It renews the state while
//! the Space has a session, every [`PRESENCE_RENEWAL_MIN_MS`] (60 s) up to
//! 100 members and in proportion above, at most every ten minutes
//! (P-PRESENCE-SCALE D1, [`hub_core::presence_state::presence_renewal_ms`]);
//! the state names its renewal, and a receiver expires it two and a half
//! renewals after its creation. A new state of this device -- a renewal, or
//! one authored as a session starts -- goes out once on the Space's presence
//! gossip tree (see "Gossip"), and every new session is greeted with the
//! current state as soon as its peer reads the Space topic (see
//! "Sessions").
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
//! state to every session at once and holds until the session runtime
//! starts again: meanwhile no session, renewal or setting brings the key
//! back or authors a state.
//!
//! ## The book
//!
//! Each Space's book holds one state per member device: the latest valid
//! one, an `OFFLINE` one included until it expires. A state counts from its
//! creation time clamped to its receipt, so a future-dated state never lives
//! past its expiry -- two and a half of its renewals -- after receipt. An
//! expired state leaves its device a supersession floor until nothing it
//! superseded can be fresh any more ([`FLOOR_KEEP_MS`] after its creation),
//! so no earlier state of the device is taken again. An account is online
//! while one of its devices holds a state that is not `OFFLINE` and has not
//! expired, and while this device holds a live session with it, its last
//! seen visible and no state of it `HIDDEN` or `OFFLINE`: a live session
//! means online unless the account chose to hide or went offline.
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
//! took meanwhile that outranks them; a read that fails is tried again
//! [`LOAD_RETRY_MS`] later, and until one succeeds the book never stands for
//! the stored rows. Nothing past the
//! [`LAST_SEEN_RETENTION_MS`] (30 days) retention is shown or served, and
//! the book prunes it, in memory and in the store, once a day
//! ([`LAST_SEEN_PRUNE_INTERVAL_MS`]). The local
//! account's own row is online while one of its other devices is, or while
//! sharing is on, this device is not offline and it holds a session in the
//! Space.
//!
//! One task per Space, started by the Space's first session, sweeps expired
//! states and floors at the soonest deadline, authors this device's renewal
//! when due, runs the gossip tree's timers, publishes the book's changes,
//! prunes, sweeps the Space's typing signals (`super::typing`) and,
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
//! session in the Space and no request sent for an expiry -- a
//! `PresenceRequest` (frame 28), asking for last-seen evidence on the
//! Space's first request since its book started (decision 78). A
//! request's first page is answered at most once per
//! [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] per peer, each page with at most
//! [`PRESENCE_SNAPSHOT_PAGE_STATES`] states and [`PRESENCE_ANSWER_PAGE_BYTES`]
//! of them, whole accounts in account order -- the held ones,
//! this device's own while it shares or hides, and, when asked, the evidence
//! and tombstones of every account that is offline -- and a
//! `PresenceRequestEnd` naming the account the next page starts after,
//! which the asker asks for at once (P-PRESENCE-SCALE): no answer is cut
//! short. A page and its end wait for the writer as one unit, so an end never
//! moves the asker past states it was not sent. A device asks only while its
//! book is cold.
//!
//! A `PresenceState` (frame 27) on a topic other than the Space's, or from
//! a peer that may not read it, is dropped whole (decision 37), and so is
//! any state of this device itself. Every other state is validated before
//! anything uses or forwards it, cheapest first: fresh -- at most its
//! expiry plus the allowed skew old or the skew ahead, and not expired --
//! superseding the state or floor the book holds for its device and its
//! account's tombstone, signed by an active device of the author's current
//! manifest, and of a current member. A valid new state is held and, but
//! for an answer's, goes on along the gossip tree (see "Gossip"). States a
//! peer sends within [`ANSWER_WINDOW_MS`] of this device's request are its
//! answer: held, never forwarded, and -- when the request asked for
//! evidence -- a state too old to count as online is taken as last-seen
//! evidence only, within the retention. A `HIDDEN` state too old to count as
//! online is taken as its account's tombstone from any session, at any age
//! within the retention, when it supersedes what the book holds for its
//! device, and is not forwarded either. Every presence frame travels on the
//! writer queue's droppable live class, never the gossip control class, so
//! presence can never take a peer out of a gossip topic.
//!
//! A `PresenceQuery` (frame 41) asks which of up to 64 accounts are online
//! and how many members are: a device that keeps no book of its own -- a
//! phone, later -- asks its upstream desktop for the rows it shows. The
//! answer (`PresenceQueryAnswer`, frame 42) comes from this book alone.
//!
//! ## Gossip
//!
//! P-PRESENCE-SCALE D1: each state crosses each device once. A Space's book
//! drives its own PlumTree core (`hub_net::RoomGossipCore`) on the Space's
//! governance topic, apart from the room's operation tree
//! (`super::gossip`): its neighbours are the peers whose live sessions read
//! the Space topic, its ids are the states' gossip ids
//! ([`hub_core::presence_state::derive_presence_gossip_id`]), and its frames
//! are `PresencePush` (36) with the states in full, `PresenceIHave` (37),
//! `PresenceGraft` (38) and `PresencePrune` (39). A state this device
//! authors starts a broadcast; one taken newly from a push, or sent unasked
//! in a `PresenceState`, goes on as a push from its sender, never back to
//! it, and a push of a state the book already holds prunes its sender --
//! checked by gossip id before anything is validated, so a duplicate costs
//! no signature check and the tree settles instead of flooding -- unless it
//! is the sender's own state, which its greeting may have brought first. An
//! announcement of a state the book holds is not grafted. A graft is
//! answered from the book: the state it names, while it is still the one
//! held for its device. The announcements the tree asks for, and its pushes
//! of other devices' states, wait up to [`PUSH_BATCH`] and go to each peer
//! together -- this device's own goes at once, with its greeting -- in as few
//! `PresencePush` and `PresenceIHave` frames as their bounds allow, each
//! state as the book holds it then: one superseded meanwhile is left out,
//! its successor going on its own, and one pushed to a peer is not also
//! announced to it. The core's timers, and that flush, run on the Space's
//! task.
//!
//! Changes to online status, mirror status, displayed activity or last seen
//! publish `StateInvalidationScope::SpacePresence` for the Space at most
//! once per [`INVALIDATION_INTERVAL_MS`]. Unchanged renewals stay quiet.
//!
//! ## Links
//!
//! The link information of a member (decision 81) is the path and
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
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, LAST_SEEN_RETENTION_MS, PRESENCE_RENEWAL_MAX_MS,
        PRESENCE_RENEWAL_MIN_MS, PRESENCE_REQUEST_MIN_INTERVAL_MS, PRESENCE_SNAPSHOT_PAGE_STATES,
        ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS, ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS,
        ROOM_SCOPED_SESSION_PRESENCE_STATES, SIGNED_PRESENCE_STATE_BYTES,
    },
    presence_state::{
        PresenceActivity, PresenceFlags, PresenceIncarnation, PresenceStateExt,
        PresenceStateUnsigned, SignedPresenceState, derive_presence_gossip_id, presence_renewal_ms,
    },
    room_scope::derive_room_scope_id,
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedGossipAnnouncement,
        RoomScopedGossipAnnouncements, RoomScopedPresencePushEntries, RoomScopedPresencePushEntry,
        RoomScopedPresenceQueryAccounts, RoomScopedPresenceStates,
    },
    typing_signal::SignedTypingSignal,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{RoomGossipAction, RoomGossipAnnouncement, RoomGossipCore, RoomGossipTimer};
use hub_room::GovernanceState;
use hub_store::{
    MAX_ROOM_SCOPED_LAST_SEEN_PER_PUT, RoomScopedLastSeen, RoomScopedLastSeenError, Store,
};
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
    writer::PRESENCE_ANSWER_PAGE_BYTES,
};

/// How long after this device asked a peer for its states the states that
/// peer sends are taken as its answer (see the module doc's "Sessions").
pub(super) const ANSWER_WINDOW_MS: u64 = 10_000;

/// The least time between two presence invalidations of one Space.
pub(super) const INVALIDATION_INTERVAL_MS: u64 = 1_000;

/// How long the pushes and announcements the presence tree asks for wait to
/// go to each peer together (see the module doc's "Gossip"): every state
/// arriving within it shares a frame, and presence is never this urgent.
pub(super) const PUSH_BATCH: Duration = Duration::from_secs(1);
// Catch-up visits four neighbours and at most one bounded id page each per turn.
const CATCHUP_TURN: Duration = Duration::from_millis(50);
const CATCHUP_PEERS_PER_TURN: usize = 4;

/// How long after its creation an expired state stays its device's
/// supersession floor: past it, nothing the state superseded is fresh any
/// more -- not one of the longest renewal, whose fresh age is two and a half
/// renewals and the allowed skew -- even from an author whose clock ran the
/// skew ahead.
const FLOOR_KEEP_MS: u64 = PRESENCE_RENEWAL_MAX_MS * 5 / 2 + 2 * ALLOWED_CLOCK_SKEW_MS;

/// How often a Space's book prunes the last seen past the retention.
pub(super) const LAST_SEEN_PRUNE_INTERVAL_MS: u64 = 24 * 60 * 60 * 1_000;

/// How long after a Space's stored last seen could not be read it is read
/// again.
pub(super) const LOAD_RETRY_MS: u64 = 5_000;

/// The least time between two of a Space's commits that wait for the disk
/// to hold its tombstones: however many come, they cost the store at most
/// one such commit per Space per second.
pub(super) const TOMBSTONE_SYNC_INTERVAL_MS: u64 = 1_000;

/// This app's online presence (see the module doc): each Space's book, this
/// device's sharing setting and the key it announces itself with.
pub(super) struct ScopedSpacePresence {
    state: Mutex<PresenceBook>,
}

impl ScopedSpacePresence {
    /// The bot swarm's memory breakdown (`crate::swarm_hooks`): the Spaces
    /// the book keeps, and summed over them the device states it holds, the
    /// last-seen evidence and what it shows.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn swarm_entries(&self) -> (usize, usize, usize, usize) {
        let book = self.state();
        let (mut held, mut last_seen, mut shown) = (0, 0, 0);
        for room in book.rooms.values() {
            held += room.held.len() + room.floors.len();
            last_seen += room.last_seen.len();
            shown += room.shown.len() + room.ids.len();
        }
        (book.rooms.len(), held, last_seen, shown)
    }
}

impl Default for ScopedSpacePresence {
    fn default() -> Self {
        Self {
            state: Mutex::new(PresenceBook {
                rooms: BTreeMap::new(),
                sharing: Sharing::On,
                local: None,
                offline: false,
                activity: None,
                activity_rooms: ActivityRooms::default(),
            }),
        }
    }
}

/// This device's status sharing (decision 80).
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
    /// Whether this device shares its status (decision 80).
    sharing: Sharing,
    /// The key this device announces itself with, while its network runs.
    local: Option<LocalPresence>,
    /// Whether this device went offline and its session runtime has not
    /// started again since: nothing brings `local` back meanwhile.
    offline: bool,
    /// This device's current activity status (owner-approved 2026-11-30),
    /// or none. Ephemeral: held in this book, never stored.
    activity: Option<PresenceActivity>,
    /// The Spaces whose presence states may carry `activity`.
    activity_rooms: ActivityRooms,
}

/// The least time between two states this device signs early because an account came online
/// in a Space ([`ScopedSpacePresence::admit`]): a crowd arriving costs one state a minute.
const EARLY_RENEWAL_MIN_INTERVAL_MS: u64 = 60_000;

/// Which Spaces may carry this device's activity (see [`PresenceBook::activity`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum ActivityRooms {
    /// Every Space this device's presence reaches.
    All,
    /// Only these Spaces; empty shares nothing.
    Only(BTreeSet<RoomId>),
    /// Only these Spaces, chosen because every member was a friend when the
    /// list was made: a Space leaves it the moment its membership changes or
    /// a non-friend asks for its presence ([`ScopedSpacePresence::revoke_friends_room`]),
    /// before the friends-only list is computed again.
    Friends(BTreeSet<RoomId>),
}

impl Default for ActivityRooms {
    fn default() -> Self {
        Self::Only(BTreeSet::new())
    }
}

fn activity_for<'a>(
    activity: &'a Option<PresenceActivity>,
    rooms: &ActivityRooms,
    room_id: RoomId,
) -> Option<&'a PresenceActivity> {
    match rooms {
        ActivityRooms::All => activity.as_ref(),
        ActivityRooms::Only(rooms) | ActivityRooms::Friends(rooms) => rooms
            .contains(&room_id)
            .then_some(activity.as_ref())
            .flatten(),
    }
}

impl PresenceBook {
    /// The activity this book may show in `room_id`: none while sharing is
    /// off, the device is offline, or the room is not an allowed audience.
    fn activity_for(&self, room_id: RoomId) -> Option<&PresenceActivity> {
        if !self.sharing.is_on() || self.offline {
            return None;
        }
        activity_for(&self.activity, &self.activity_rooms, room_id)
    }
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

    /// This device's state in `room_id` with `flags`, renewed every
    /// `renewal_ms`, created at `created_at_ms`, after `own`, its last one
    /// there: one sequence above `own` within the current incarnation, else
    /// the incarnation's first.
    #[allow(clippy::too_many_arguments)]
    fn sign(
        &self,
        room_id: RoomId,
        own: Option<&SignedPresenceState>,
        flags: PresenceFlags,
        mirror: bool,
        waker: bool,
        renewal_ms: u64,
        created_at_ms: u64,
        activity: Option<PresenceActivity>,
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
            ext: PresenceStateExt {
                mirror: mirror.then_some(()),
                waker: waker.then_some(()),
                renewal_ms: (renewal_ms > PRESENCE_RENEWAL_MIN_MS).then_some(renewal_ms),
                // An offline or hidden state carries no activity (its shape
                // refuses one), so a sign-off or a hide never leaks it.
                activity: activity.filter(|_| !flags.contains(PresenceFlags::OFFLINE)),
                ..PresenceStateExt::default()
            },
        })?)
    }

    /// This device's next state in `room_id` after `own`, its last one
    /// there, with `flags`, renewed every `renewal_ms` (see [`Self::sign`]),
    /// created at `now_ms` or just after `own`, whichever is later.
    #[allow(clippy::too_many_arguments)]
    fn next(
        &self,
        room_id: RoomId,
        own: Option<&SignedPresenceState>,
        flags: PresenceFlags,
        mirror: bool,
        waker: bool,
        renewal_ms: u64,
        now_ms: u64,
        activity: Option<PresenceActivity>,
    ) -> Result<SignedPresenceState, ScopedRoomError> {
        let created_at_ms = own.map_or(now_ms, |own| {
            next_own_stamp(now_ms, own.unsigned.created_at_ms)
        });
        self.sign(
            room_id,
            own,
            flags,
            mirror,
            waker,
            renewal_ms,
            created_at_ms,
            activity,
        )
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
        mirror: bool,
        waker: bool,
        renewal_ms: u64,
        since_ms: u64,
    ) -> Result<SignedPresenceState, ScopedRoomError> {
        if let Some(own) = own
            && self.is_current(own)
            && own.unsigned.flags.contains(PresenceFlags::HIDDEN)
            && own.unsigned.created_at_ms >= since_ms
            && own.unsigned.mirror() == mirror
            && own.unsigned.waker() == waker
        {
            return Ok(own.clone());
        }
        let created_at_ms = own
            .filter(|own| self.is_current(own))
            .map_or(since_ms, |own| {
                since_ms.max(own.unsigned.created_at_ms.saturating_add(1))
            });
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        self.sign(
            room_id,
            own,
            flags,
            mirror,
            waker,
            renewal_ms,
            created_at_ms,
            None,
        )
    }
}

/// Rank only current, visible activities from different devices. Within a
/// kind the most recent report wins.
fn activity_order(activity: &PresenceActivity, created_at_ms: u64) -> (u8, u64) {
    let priority = match activity.kind {
        PresenceActivity::PLAYING => 3,
        PresenceActivity::LISTENING => 2,
        PresenceActivity::USING => 1,
        _ => 0,
    };
    (priority, created_at_ms)
}

/// What the book shows of one account. A renewal with no visible change
/// needs no invalidation. Keep idle accounts small.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shown {
    online: bool,
    mirror: bool,
    last_seen_ms: Option<u64>,
    activity: Option<Box<PresenceActivity>>,
}

#[path = "space_presence/online_count.rs"]
mod online_count;
use online_count::OnlineCount;

/// What a Space's book knows of the Space's stored last seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum StoredLastSeen {
    #[default]
    Unread,
    Reading,
    /// The last read failed at this time: the store may hold rows the book
    /// does not.
    Failed {
        at_ms: u64,
    },
    Read,
}

/// One Space's book.
#[derive(Default)]
struct RoomBook {
    mirror: bool,
    /// Whether this device's own admin switch is on here (#170); a mirror is
    /// a waker regardless.
    waker_opt_in: bool,
    /// Whether this device announced the Space-waker hint here (#170).
    waker: bool,
    online_count: OnlineCount,
    count_state: Weak<hub_room::GovernanceState>,
    count_requested: bool,
    /// The latest valid state of each member device, an `OFFLINE` one
    /// included until it expires.
    held: BTreeMap<(AccountId, DeviceId), HeldPresence>,
    /// Eligible live hints in the election order. Ordinary presence is never
    /// walked when the member planner asks for its first two wakers.
    waker_order: BTreeSet<WakerOrder>,
    /// The supersession floor each device's expired state left, while it
    /// stays ([`FLOOR_KEEP_MS`]).
    floors: BTreeMap<(AccountId, DeviceId), Floor>,
    /// Every held state's expiry and every floor's keep, by time: the next
    /// deadline is the first entry, and expiry visits only the due ones, so an
    /// event never walks the whole book (review R3-C-01).
    expiries: BTreeSet<(u64, (AccountId, DeviceId))>,
    floor_keeps: BTreeSet<(u64, (AccountId, DeviceId))>,
    /// Each account's last-seen evidence -- its newest valid state, with its
    /// clamped creation time -- which is its tombstone when `HIDDEN`. The
    /// stored form is reduced; it never holds an activity label.
    last_seen: BTreeMap<AccountId, RoomScopedLastSeen>,
    /// The full signed state behind each in-memory last seen, for a cold
    /// peer's evidence request only. Only a tombstone's is stored and loaded
    /// back (a HIDDEN state carries no activity), so a restart cannot bring
    /// an old activity back but still serves the hide.
    last_seen_proof: BTreeMap<AccountId, SignedPresenceState>,
    /// Whether the Space's stored last seen was read ([`load_last_seen`]).
    stored: StoredLastSeen,
    /// When the book next prunes the last seen past the retention, once it
    /// tried to read the stored last seen.
    prune_at_ms: Option<u64>,
    /// Whether a tombstone went to the store since the disk last caught up
    /// with it.
    sync_due: bool,
    /// When the disk last caught up with the book's tombstones.
    synced_at_ms: Option<u64>,
    /// What the book showed of each account at its last change; an account
    /// shown offline without a last seen has no entry.
    shown: BTreeMap<AccountId, Shown>,
    /// The device each held state's gossip id names.
    ids: BTreeMap<RoomOperationId, (AccountId, DeviceId)>,
    /// This device's last state in the Space, with its gossip id.
    own: Option<SignedPresenceState>,
    own_id: Option<RoomOperationId>,
    /// How often this device renews its state here (P-PRESENCE-SCALE D1),
    /// by the Space's size as the task last read it; 0 before it did, which
    /// counts as [`PRESENCE_RENEWAL_MIN_MS`].
    renewal_ms: u64,
    /// The Space's presence gossip tree, once this device holds a key.
    gossip: Option<PresenceGossip>,
    /// The Space's sessions that started.
    started: usize,
    /// How many of those run with each peer account: a live session shows
    /// its peer online while no state of it says otherwise
    /// ([`RoomBook::session_online`]).
    sessions: BTreeMap<AccountId, usize>,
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
    /// When this device last answered each peer's first page.
    answered: BTreeMap<AccountId, u64>,
    /// When this device last signed its state early for an account that came online
    /// ([`EARLY_RENEWAL_MIN_INTERVAL_MS`]).
    early_renewal_ms: Option<u64>,
    /// The account each peer's next page starts after, as this device's
    /// last answer named it.
    next_page: BTreeMap<AccountId, AccountId>,
    /// When the book last published an invalidation.
    published_at_ms: Option<u64>,
    /// Whether a change waits for [`INVALIDATION_INTERVAL_MS`] to pass
    /// since the last publication.
    publish_due: bool,
    /// Wakes the Space's task once it runs ([`run_room`]); the task ends
    /// once the book holds another or none.
    wake: Option<Arc<Notify>>,
}

/// One Space's presence gossip tree (see the module doc's "Gossip"): the
/// account it runs as, the core, the neighbours it was told of, and the
/// timers it asked for.
struct PresenceGossip {
    /// Kept so the Space's task still fires the tree's timers once this
    /// device has no key any more (it went offline): a due timer left
    /// unfired would wake the task again at once, without end.
    me: AccountId,
    core: RoomGossipCore,
    neighbours: BTreeSet<AccountId>,
    timers: Vec<(std::time::Instant, RoomGossipTimer)>,
    /// The pushes and announcements waiting for the flush, by peer: each
    /// state's gossip id and round.
    pushes: BTreeMap<AccountId, BTreeMap<RoomOperationId, u16>>,
    announcements: BTreeMap<AccountId, BTreeMap<RoomOperationId, u16>>,
    /// When the waiting frames go, while any wait ([`PUSH_BATCH`]).
    flush_at: Option<tokio::time::Instant>,
    // One cursor per live readable neighbour, never a full copied catalogue.
    catchup: BTreeMap<AccountId, Option<RoomOperationId>>,
    catchup_after: Option<AccountId>,
    catchup_at: Option<tokio::time::Instant>,
}

impl PresenceGossip {
    /// Has the waiting frames go [`PUSH_BATCH`] from now, unless a flush is
    /// due already; whether this armed one.
    fn arm_flush(&mut self) -> bool {
        if self.flush_at.is_some() {
            return false;
        }
        self.flush_at = Some(tokio::time::Instant::now() + PUSH_BATCH);
        true
    }
}

/// What the gossip tree is handed (see the module doc's "Gossip").
enum GossipInput {
    SessionReady(AccountId),
    SnapshotLearned {
        from: AccountId,
        ids: Vec<RoomOperationId>,
    },
    /// States this device authored.
    Broadcast(Vec<RoomOperationId>),
    /// A push from `from` -- a `PresencePush`, or a state the peer sent
    /// unasked -- the states taken newly, with their rounds, and those the
    /// book already held.
    Pushed {
        from: AccountId,
        taken: Vec<(RoomOperationId, u16)>,
        held: Vec<RoomOperationId>,
    },
    /// Announcements from `from`.
    IHave {
        from: AccountId,
        announcements: Vec<RoomScopedGossipAnnouncement>,
    },
    Graft {
        from: AccountId,
        state_id: Option<RoomOperationId>,
        round: u16,
    },
    Prune {
        from: AccountId,
    },
}

/// One state the book holds.
struct HeldPresence {
    state: SignedPresenceState,
    /// When this device received it.
    receipt_ms: u64,
    /// Its gossip id.
    gossip_id: RoomOperationId,
    waker_since_ms: Option<u64>,
}

pub(super) type WakerOrder = (bool, DeviceId, AccountId);

pub(super) struct WakerPresence {
    pub order: WakerOrder,
    pub generation: u32,
    pub available_since_ms: u64,
}

fn waker_order(account: AccountId, device: DeviceId, mirror: bool) -> WakerOrder {
    let (rank, device) = hub_core::space_wake::waker_order_key(device, mirror);
    (rank, device, account)
}

impl HeldPresence {
    fn mirror(&self, now_ms: u64) -> bool {
        self.is_online(now_ms) && self.state.unsigned.mirror()
    }

    fn waker(&self, now_ms: u64) -> bool {
        self.is_online(now_ms) && self.state.unsigned.waker()
    }
    /// Its creation time, clamped to its receipt.
    fn clamped_ms(&self) -> u64 {
        self.state.unsigned.created_at_ms.min(self.receipt_ms)
    }

    fn expires_at_ms(&self) -> u64 {
        #[cfg(test)]
        tests::EXPIRY_READS.with(|reads| reads.set(reads.get() + 1));
        self.clamped_ms()
            .saturating_add(self.state.unsigned.expiry_ms())
    }

    fn is_online(&self, now_ms: u64) -> bool {
        let offline = self.state.unsigned.flags.contains(PresenceFlags::OFFLINE);
        !offline && now_ms < self.expires_at_ms()
    }
}

/// The last state of a device whose held state expired: a later state of
/// the device must supersede it until `keep_until_ms`.
#[derive(Clone)]
struct Floor {
    unsigned: PresenceStateUnsigned,
    keep_until_ms: u64,
}

/// Whether `seen` is a tombstone: a `HIDDEN` state.
fn is_tombstone(seen: &RoomScopedLastSeen) -> bool {
    seen.is_tombstone()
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
    /// Accounts the book shows online and did not before, and those one of
    /// whose devices restarted -- a new incarnation -- while shown online.
    came_online: Vec<AccountId>,
    /// Accounts one of whose devices the book shows online and did not
    /// before, or under a new incarnation, whatever the account's other
    /// devices show.
    device_came_online: Vec<AccountId>,
    /// Signed remote devices whose effective waker hint or order changed.
    wakers_changed: BTreeSet<AccountId>,
}

/// What one change to the book sends, stores and publishes, acted on once
/// the book's lock is released.
#[derive(Default)]
struct Effects {
    /// Gossip frames, each to every session of its peer in its Space whose
    /// peer reads the Space topic, those sessions read as the effects apply.
    to_peers: Vec<(RoomId, AccountId, RoomScopedFrame)>,
    /// The gossip ids of the states [`ScopedSpacePresence::admit`] took
    /// newly, and of those it found already held, in the order handed.
    taken: Vec<RoomOperationId>,
    already_held: Vec<RoomOperationId>,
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
    /// Accounts that came online or one of whose devices did, while another
    /// was online already (gate 72): a Space file waiting for one of them
    /// as its uploader, or as a mirror of its Space, is fetched now.
    holders: BTreeSet<AccountId>,
    /// The Spaces where one of `holders` came online: a mirror of one on this device fetches
    /// the files it waits for now (test 0.0.1 #211).
    holder_rooms: BTreeSet<RoomId>,
    wakers_changed: BTreeMap<RoomId, BTreeSet<AccountId>>,
}

impl Effects {
    /// Sends the frames on the live class to every session still running,
    /// then clears and erases last-seen rows before it stores any -- a put
    /// never goes under an erasure -- has the disk catch up with the
    /// tombstones and prunes the store when asked, and publishes the Spaces'
    /// invalidations.
    fn apply(self, app: &HubApp) {
        let mut queues: BTreeMap<RoomId, Vec<(AccountId, WeakWriterQueue)>> = BTreeMap::new();
        let mut room_queues = |room_id: RoomId| {
            queues
                .entry(room_id)
                .or_insert_with(|| {
                    derive_room_scope_id(&authoring::space_scope(room_id))
                        .map(|topic| weak_session_queues(app, room_id, &topic))
                        .unwrap_or_default()
                })
                .clone()
        };
        for (room_id, state) in &self.announce {
            let Ok(topic) = derive_room_scope_id(&authoring::space_scope(*room_id)) else {
                continue;
            };
            let frames = presence_frames(topic, std::slice::from_ref(state));
            for (_, queue) in room_queues(*room_id) {
                send_frames(&queue, &frames);
            }
        }
        for (room_id, peer, frame) in &self.to_peers {
            for (_, queue) in room_queues(*room_id)
                .into_iter()
                .filter(|(to, _)| to == peer)
            {
                send_frames(&queue, std::slice::from_ref(frame));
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
        // Admission already checked the hint. A withdrawal or expiry must
        // still reach the member after the account loses mirror permission.
        for room_id in self.wakers_changed.into_keys() {
            app.sibling_wake.member_waker_changed(room_id);
        }
        if self.publish.is_empty() && self.holders.is_empty() {
            return;
        }
        let Ok(account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
            return;
        };
        for peer in self.came_online.iter().filter(|peer| **peer != account_id) {
            app.signal_delivery_retry(account_id, *peer);
        }
        // A Space file waiting for its uploader, or a mirror of its Space, is fetched now; so is
        // one a mirror on this device waits for, and a direct message file of theirs.
        super::attachment_retries::holders_came_online(app, account_id, &self.holders);
        let mirrors = app.scoped_room_runtime.cached_mirrors();
        for room_id in &self.holder_rooms {
            mirrors.holder_back(*room_id);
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
        if !change.came_online.is_empty() || !change.device_came_online.is_empty() {
            self.holder_rooms.insert(room_id);
        }
        self.holders.extend(change.came_online.iter().copied());
        self.holders.extend(change.device_came_online);
        self.came_online.extend(change.came_online);
        if !change.wakers_changed.is_empty() {
            self.wakers_changed
                .entry(room_id)
                .or_default()
                .extend(change.wakers_changed);
        }
        if publish {
            self.publish.insert(room_id);
        }
    }
}

impl RoomBook {
    /// How often this device renews its state here (see the field).
    fn renewal_ms(&self) -> u64 {
        self.renewal_ms.max(PRESENCE_RENEWAL_MIN_MS)
    }

    /// How long a state of this device's renewal lives: two and a half
    /// renewals.
    fn expiry_ms(&self) -> u64 {
        self.renewal_ms().saturating_mul(5) / 2
    }

    /// The state the gossip id `id` names: this device's own, or the one
    /// held for its device.
    fn state_by_id(&self, id: RoomOperationId) -> Option<&SignedPresenceState> {
        if self.own_id == Some(id) {
            return self.own.as_ref();
        }
        let key = self.ids.get(&id)?;
        self.held
            .get(key)
            .filter(|held| held.gossip_id == id)
            .map(|held| &held.state)
    }

    /// Whether the book holds the state the gossip id `id` names.
    fn holds_id(&self, id: RoomOperationId) -> bool {
        self.state_by_id(id).is_some()
    }

    /// Sets this device's state to `state`, noting its gossip id; returns
    /// the id.
    fn set_own(&mut self, state: SignedPresenceState) -> Option<RoomOperationId> {
        let id = derive_presence_gossip_id(&state).ok();
        self.own = Some(state);
        self.own_id = id;
        id
    }

    /// Whether one of `account_id`'s devices holds a live state at `now_ms`,
    /// or a live session shows it online until it ends.
    fn refresh_count(&mut self, account: AccountId, now: u64) {
        let until = if self.session_online(account, now) {
            Some(u64::MAX)
        } else {
            self.held
                .range(device_range(account))
                .filter(|(_, held)| held.is_online(now))
                .map(|(_, held)| held.expires_at_ms())
                .max()
        };
        self.online_count.set(account, until);
    }
    fn settle_count(&mut self, now: u64) {
        while let Some(account) = self.online_count.expired(now) {
            self.refresh_count(account, now);
        }
    }

    fn online(&self, account_id: AccountId, now_ms: u64) -> bool {
        self.held
            .range(device_range(account_id))
            .any(|(_, held)| held.is_online(now_ms))
            || self.session_online(account_id, now_ms)
    }

    /// Whether a live session with `account_id` shows it online at `now_ms`
    /// although no fresh state of it does -- its renewal was dropped on the
    /// way, or its device was suspended: the account's last seen is visible
    /// evidence within the retention, and neither it nor any state the book
    /// holds of the account is `HIDDEN` or `OFFLINE`, so an account that
    /// chose to hide or went offline never shows online through a session.
    fn session_online(&self, account_id: AccountId, now_ms: u64) -> bool {
        let quiet = |flags: PresenceFlags| {
            flags.contains(PresenceFlags::HIDDEN) || flags.contains(PresenceFlags::OFFLINE)
        };
        self.sessions.contains_key(&account_id)
            && self
                .last_seen
                .get(&account_id)
                .is_some_and(|seen| is_retained(seen, now_ms) && !quiet(seen.flags))
            && !self
                .held
                .range(device_range(account_id))
                .any(|(_, held)| quiet(held.state.unsigned.flags))
    }

    /// `account_id`'s last seen at `now_ms`: none for a tombstone or past
    /// the retention.
    fn last_seen_ms(&self, account_id: AccountId, now_ms: u64) -> Option<u64> {
        self.last_seen
            .get(&account_id)
            .filter(|seen| !is_tombstone(seen) && is_retained(seen, now_ms))
            .map(|seen| seen.last_seen_ms)
    }

    /// The book holds only the latest state per device. A newer report
    /// from a different device cannot mask an active game.
    fn activity_of(&self, account_id: AccountId, now_ms: u64) -> Option<PresenceActivity> {
        self.held
            .range(device_range(account_id))
            .filter_map(|(_, held)| {
                let state = &held.state.unsigned;
                let activity = state.displayed_activity()?;
                held.is_online(now_ms).then_some((state, activity))
            })
            .max_by_key(|(state, activity)| {
                (
                    activity_order(activity, state.created_at_ms),
                    state.sequence,
                )
            })
            .map(|(_, activity)| activity.clone())
    }

    /// What the book shows of `account_id` at `now_ms`.
    fn shown_of(&self, account_id: AccountId, now_ms: u64) -> Shown {
        let online = self.online(account_id, now_ms);
        let last_seen_ms = self.last_seen_ms(account_id, now_ms).filter(|_| !online);
        Shown {
            online,
            mirror: self
                .held
                .range(device_range(account_id))
                .any(|(_, held)| held.mirror(now_ms)),
            last_seen_ms,
            activity: self.activity_of(account_id, now_ms).map(Box::new),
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
        self.refresh_count(account_id, now_ms);
        let empty = Shown::default();
        let before = self.shown.get(&account_id).unwrap_or(&empty);
        if shown.online && !before.online {
            change.came_online.push(account_id);
        }
        if !shown.online && (before.online || seen_changed) {
            let evidence = self
                .last_seen
                .get(&account_id)
                .filter(|seen| !is_tombstone(seen));
            change.persist.extend(evidence.cloned());
        }
        if before == &shown {
            return;
        }
        change.changed = true;
        if shown == empty {
            self.shown.remove(&account_id);
        } else {
            self.shown.insert(account_id, shown);
        }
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
            .map(RoomScopedLastSeen::unsigned)
            .filter(|tombstone| tombstone.device_id == unsigned.device_id)
            .is_none_or(|tombstone| unsigned.supersedes(&tombstone));
        over_held && over_tombstone
    }

    /// Takes `state`, already validated, at `now_ms`: held when it
    /// supersedes what the book holds for its device. Returns its gossip id
    /// and whether it was taken newly; `None` when the book refused it. The
    /// very state the book holds counts as held already.
    fn admit(
        &mut self,
        state: SignedPresenceState,
        now_ms: u64,
        change: &mut RoomChange,
        waker_permitted: bool,
    ) -> Option<(RoomOperationId, bool)> {
        let gossip_id = derive_presence_gossip_id(&state).ok()?;
        let unsigned = &state.unsigned;
        let key = (unsigned.account_id, unsigned.device_id);
        if self
            .held
            .get(&key)
            .is_some_and(|held| held.gossip_id == gossip_id)
        {
            return Some((gossip_id, false));
        }
        if !self.supersedes_held(unsigned) {
            return None;
        }
        let account_id = unsigned.account_id;
        let incarnation = unsigned.incarnation;
        let mut held = HeldPresence {
            state: state.clone(),
            receipt_ms: now_ms,
            gossip_id,
            waker_since_ms: None,
        };
        let clamped_ms = held.clamped_ms();
        let expires_at_ms = held.expires_at_ms();
        let online = held.is_online(now_ms);
        // The device itself, not only its account: a file it uploaded is fetched from it first,
        // so its return counts while another device of the account is online already. A new
        // incarnation is a restart, a return too, though the state it replaces still reads
        // online: its process ended without an `OFFLINE` state.
        let previous = self.held.get(&key);
        let was_online = previous.filter(|held| held.is_online(now_ms));
        let restarted =
            was_online.is_some_and(|held| held.state.unsigned.incarnation != incarnation);
        let previous_waker = was_online.and_then(|held| {
            let previous = &held.state.unsigned;
            held.waker_since_ms
                .map(|since| ((previous.mirror(), previous.device_generation), since))
        });
        let next_waker = (online && unsigned.waker() && waker_permitted)
            .then(|| (unsigned.mirror(), unsigned.device_generation));
        let waker_changed = previous_waker.map(|(rank, _)| rank) != next_waker
            || (next_waker.is_some() && restarted);
        if let Some((mirror, _)) = next_waker {
            held.waker_since_ms = Some(if waker_changed {
                now_ms
            } else {
                previous_waker.map_or(now_ms, |(_, since)| since)
            });
            self.waker_order
                .insert(waker_order(account_id, key.1, mirror));
        }
        if waker_changed {
            change.wakers_changed.insert(account_id);
        }
        if online && (was_online.is_none() || restarted) {
            change.device_came_online.push(account_id);
        }
        // `refresh` names an account turning online; one a restart left online is named here.
        if online && restarted {
            change.came_online.push(account_id);
        }
        if let Some(replaced) = self.held.insert(key, held) {
            let old_mirror = replaced.state.unsigned.mirror();
            if replaced.waker_since_ms.is_some()
                && next_waker.is_none_or(|(mirror, _)| mirror != old_mirror)
            {
                self.waker_order
                    .remove(&waker_order(account_id, key.1, old_mirror));
            }
            self.ids.remove(&replaced.gossip_id);
            self.expiries.remove(&(replaced.expires_at_ms(), key));
        }
        self.expiries.insert((expires_at_ms, key));
        self.ids.insert(gossip_id, key);
        if let Some(floor) = self.floors.remove(&key) {
            self.floor_keeps.remove(&(floor.keep_until_ms, key));
        }
        let seen_changed = self.note_seen(state, clamped_ms, change);
        self.refresh(account_id, now_ms, seen_changed, change);
        Some((gossip_id, true))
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
        let account_id = state.unsigned.account_id;
        let seen = RoomScopedLastSeen::of_state(seen_ms, &state);
        if is_tombstone(&seen) {
            change.persist.push(seen.clone());
            self.sync_due = true;
        }
        // The full state is only for a cold peer's evidence request during
        // this book's life; the stored row is the reduced record above.
        self.last_seen_proof.insert(account_id, state);
        self.last_seen.insert(account_id, seen);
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

    /// When the stored last seen is read again after a read that failed, as
    /// of `now_ms`; at once when the clock was set back since.
    fn load_retry_ms(&self, now_ms: u64) -> Option<u64> {
        match self.stored {
            StoredLastSeen::Failed { at_ms } if at_ms > now_ms => Some(now_ms),
            StoredLastSeen::Failed { at_ms } => Some(at_ms.saturating_add(LOAD_RETRY_MS)),
            StoredLastSeen::Unread | StoredLastSeen::Reading | StoredLastSeen::Read => None,
        }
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
        let account_id = state.unsigned.account_id;
        if self.note_seen(state, seen_ms, change) {
            self.refresh(account_id, now_ms, true, change);
        }
    }

    /// Drops every floor past its keep and every state that expired at
    /// `now_ms`, each of those leaving its device's floor; only the due
    /// entries are visited.
    fn expire(&mut self, now_ms: u64, change: &mut RoomChange) {
        while let Some(&(at, key)) = self.floor_keeps.first()
            && at <= now_ms
        {
            self.floor_keeps.pop_first();
            self.floors.remove(&key);
        }
        let mut expired = Vec::new();
        while let Some(&(at, key)) = self.expiries.first()
            && at <= now_ms
        {
            self.expiries.pop_first();
            expired.push(key);
        }
        let accounts: BTreeSet<AccountId> =
            expired.iter().map(|(account_id, _)| *account_id).collect();
        for key in &expired {
            if let Some(held) = self.held.remove(key) {
                self.ids.remove(&held.gossip_id);
                let unsigned = held.state.unsigned;
                if held.waker_since_ms.is_some() {
                    self.waker_order
                        .remove(&waker_order(key.0, key.1, unsigned.mirror()));
                    change.wakers_changed.insert(key.0);
                }
                let keep_until_ms = unsigned.created_at_ms.saturating_add(FLOOR_KEEP_MS);
                if now_ms < keep_until_ms {
                    let floor = Floor {
                        unsigned,
                        keep_until_ms,
                    };
                    if let Some(old) = self.floors.insert(*key, floor) {
                        self.floor_keeps.remove(&(old.keep_until_ms, *key));
                    }
                    self.floor_keeps.insert((keep_until_ms, *key));
                }
            }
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
            self.last_seen_proof.remove(&account_id);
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
        self.waker_order
            .retain(|(_, _, account)| !lost.contains(account));
        self.floors
            .retain(|(account_id, _), _| !lost.contains(account_id));
        self.expiries
            .retain(|(_, (account_id, _))| !lost.contains(account_id));
        self.floor_keeps
            .retain(|(_, (account_id, _))| !lost.contains(account_id));
        self.ids
            .retain(|_, (account_id, _)| !lost.contains(account_id));
        for account_id in lost {
            self.sessions.remove(account_id);
            self.online_count.set(*account_id, None);
            if self.last_seen.remove(account_id).is_some() {
                change.erase.push(*account_id);
            }
            self.last_seen_proof.remove(account_id);
            change.changed |= self.shown.remove(account_id).is_some();
            self.answered.remove(account_id);
            self.next_page.remove(account_id);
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

    /// When this device's next state in the Space is due at `now_ms`, if it
    /// announces itself there: at once without a current one, or when its
    /// last was signed on a clock since set back (CLK-A11), else a renewal
    /// after its last.
    fn renewal_due_ms(
        &self,
        sharing: Sharing,
        local: Option<&LocalPresence>,
        now_ms: u64,
    ) -> Option<u64> {
        let local = local.filter(|_| sharing.is_on() && self.started > 0)?;
        match &self.own {
            Some(own)
                if own.unsigned.incarnation == local.incarnation
                    && own.unsigned.mirror() == self.mirror
                    && !own.unsigned.flags.contains(PresenceFlags::OFFLINE)
                    && !own_state_ahead(now_ms, own.unsigned.created_at_ms) =>
            {
                Some(own.unsigned.created_at_ms.saturating_add(self.renewal_ms()))
            }
            _ => Some(0),
        }
    }

    /// Whether the book is cold at `now_ms`: no session started in the
    /// Space, and none ended nor any request went out for an expiry.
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
            effects.persist.extend(evidence.cloned());
            effects.sync |= self.sync_due;
        }
        effects.publish.insert(room_id);
        self.wake();
    }
}

impl RoomBook {
    /// Brings the gossip tree's neighbours to `peers`, fires its due timers
    /// and hands it `input`, as `me`'s, on the Space topic `topic`; the
    /// frames it asks for go into `effects` (see the module doc's "Gossip").
    /// An announcement of a state the book holds is left out, so the tree
    /// never grafts it.
    fn run_gossip(
        &mut self,
        room_id: RoomId,
        topic: RoomScopeId,
        me: AccountId,
        peers: &BTreeSet<AccountId>,
        input: Option<GossipInput>,
        effects: &mut Effects,
    ) {
        let input = match input {
            Some(GossipInput::IHave {
                from,
                announcements,
            }) => {
                let unknown: Vec<RoomScopedGossipAnnouncement> = announcements
                    .into_iter()
                    .filter(|announcement| !self.holds_id(announcement.operation_id))
                    .collect();
                (!unknown.is_empty()).then_some(GossipInput::IHave {
                    from,
                    announcements: unknown,
                })
            }
            other => other,
        };
        // Snapshot answers are held but intentionally never broadcast into the
        // PlumTree cache. Fulfil a named graft from the verified presence book,
        // and still let the core make the neighbour eager without a cache lookup.
        let input = match input {
            Some(GossipInput::Graft {
                from,
                state_id: Some(id),
                round,
            }) => {
                if let Some(state) = self.state_by_id(id).cloned().filter(|state| {
                    peers.contains(&from)
                        && presence_now_ms()
                            .is_some_and(|now_ms| is_live_at(&state.unsigned, now_ms))
                }) {
                    let entries =
                        RoomScopedPresencePushEntries::new(vec![RoomScopedPresencePushEntry {
                            state,
                            round: round.min(hub_net::ROOM_GOSSIP_MAX_ROUND),
                        }])
                        .expect("one grafted state is bounded");
                    effects.to_peers.push((
                        room_id,
                        from,
                        presence_frame(RoomScopedFrameKind::PresencePush { topic, entries }),
                    ));
                    Some(GossipInput::Graft {
                        from,
                        state_id: None,
                        round,
                    })
                } else {
                    // Missing/superseded/expired states cannot be resurrected
                    // from the proto's separate historical cache.
                    Some(GossipInput::Graft {
                        from,
                        state_id: None,
                        round,
                    })
                }
            }
            other => other,
        };
        let now = tokio::time::Instant::now().into_std();
        let gossip = self.gossip.get_or_insert_with(|| PresenceGossip {
            me,
            core: RoomGossipCore::new(me, gossip_seed()),
            neighbours: BTreeSet::new(),
            timers: Vec::new(),
            pushes: BTreeMap::new(),
            announcements: BTreeMap::new(),
            flush_at: None,
            catchup: BTreeMap::new(),
            catchup_after: None,
            catchup_at: None,
        });
        let mut actions = Vec::new();
        let gone: Vec<AccountId> = gossip.neighbours.difference(peers).copied().collect();
        for peer in gone {
            gossip.neighbours.remove(&peer);
            gossip.catchup.remove(&peer);
            actions.extend(gossip.core.neighbour_down(topic, peer, now));
        }
        let new: Vec<AccountId> = peers.difference(&gossip.neighbours).copied().collect();
        for peer in new {
            gossip.neighbours.insert(peer);
            gossip.catchup.insert(peer, None);
            gossip
                .catchup_at
                .get_or_insert(tokio::time::Instant::now() + CATCHUP_TURN);
            actions.extend(gossip.core.neighbour_up(topic, peer, now));
        }
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut gossip.timers)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        gossip.timers = later;
        for (_, timer) in due {
            actions.extend(gossip.core.timer_fired(timer, now));
        }
        match input {
            Some(GossipInput::SessionReady(peer)) => {
                if peers.contains(&peer) {
                    gossip.catchup.insert(peer, None);
                    gossip
                        .catchup_at
                        .get_or_insert(tokio::time::Instant::now() + CATCHUP_TURN);
                }
            }
            Some(GossipInput::SnapshotLearned { from, ids }) => {
                // Do not broadcast full snapshot answers. Let other live
                // neighbours discover these newly verified states by id.
                for peer in peers.iter().filter(|peer| **peer != from) {
                    let announced = gossip.announcements.entry(*peer).or_default();
                    for id in &ids {
                        announced.insert(*id, 0);
                    }
                }
                gossip.arm_flush();
            }
            Some(GossipInput::Broadcast(ids)) => {
                for id in ids {
                    actions.extend(gossip.core.broadcast(topic, id, now));
                }
            }
            Some(GossipInput::Pushed { from, taken, held }) => {
                for (id, round) in taken {
                    actions.extend(gossip.core.admitted_push(topic, from, id, round, now));
                }
                for id in held {
                    actions.extend(gossip.core.duplicate_push(topic, from, id, now));
                }
            }
            Some(GossipInput::IHave {
                from,
                announcements,
            }) => {
                let announcements: Vec<RoomGossipAnnouncement> = announcements
                    .into_iter()
                    .map(|announcement| RoomGossipAnnouncement {
                        operation: announcement.operation_id,
                        round: announcement.round,
                    })
                    .collect();
                actions.extend(gossip.core.ihave(topic, from, &announcements, now));
            }
            Some(GossipInput::Graft {
                from,
                state_id,
                round,
            }) => actions.extend(gossip.core.graft(topic, from, state_id, round, now)),
            Some(GossipInput::Prune { from }) => {
                actions.extend(gossip.core.prune(topic, from, now));
            }
            None => {}
        }
        let own_id = self.own_id;
        let mut scheduled = gossip.catchup_at.is_some() || gossip.flush_at.is_some();
        for action in &actions {
            match action {
                RoomGossipAction::ScheduleTimer { at, timer } => {
                    gossip.timers.push((*at, *timer));
                    scheduled = true;
                }
                // This device's own state goes at once: one per renewal, it
                // shares a frame with nothing, and the session's greeting
                // carries it at the same moment.
                RoomGossipAction::Push { operation, .. } if Some(*operation) == own_id => {}
                RoomGossipAction::Push {
                    to,
                    operation,
                    round,
                    ..
                } => {
                    gossip
                        .pushes
                        .entry(*to)
                        .or_default()
                        .insert(*operation, *round);
                    scheduled |= gossip.arm_flush();
                }
                RoomGossipAction::IHave {
                    to, announcements, ..
                } => {
                    let waiting = gossip.announcements.entry(*to).or_default();
                    for announcement in announcements {
                        waiting.insert(announcement.operation, announcement.round);
                    }
                    scheduled |= gossip.arm_flush();
                }
                _ => {}
            }
        }
        // The Space's task waits for the new timer, or flush, too.
        if scheduled {
            self.wake();
        }
        self.gossip_frames(room_id, topic, actions, effects);
    }

    /// Existing IHave/Graft frames reconcile states predating a new neighbour.
    /// Cursor work is bounded independently of Space/member count; receivers
    /// still validate the fetched original signature, device and membership.
    fn catchup_neighbours(
        &mut self,
        room_id: RoomId,
        topic: RoomScopeId,
        now_ms: u64,
        effects: &mut Effects,
    ) {
        use std::ops::Bound::{Excluded, Unbounded};
        let Some(gossip) = self.gossip.as_mut() else {
            return;
        };
        let now = tokio::time::Instant::now();
        if gossip.catchup_at.is_none_or(|at| at > now) {
            return;
        }
        let mut visited = BTreeSet::new();
        for _ in 0..CATCHUP_PEERS_PER_TURN {
            let next = gossip
                .catchup_after
                .and_then(|after| {
                    gossip
                        .catchup
                        .range((Excluded(after), Unbounded))
                        .find(|(peer, _)| !visited.contains(*peer))
                })
                .or_else(|| {
                    gossip
                        .catchup
                        .iter()
                        .find(|(peer, _)| !visited.contains(*peer))
                })
                .map(|(peer, cursor)| (*peer, *cursor));
            let Some((peer, cursor)) = next else {
                break;
            };
            visited.insert(peer);
            gossip.catchup_after = Some(peer);
            let lower = cursor.map_or(Unbounded, Excluded);
            // Only PAGE+1 keys are examined, including stale entries.
            let ids: Vec<_> = self
                .ids
                .range((lower, Unbounded))
                .take(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS + 1)
                .map(|(id, device)| (*id, *device))
                .collect();
            let more = ids.len() > ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS;
            let page = &ids[..ids.len().min(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS)];
            let announcements: Vec<_> = page
                .iter()
                .filter_map(|(id, device)| {
                    self.held
                        .get(device)
                        .filter(|held| now_ms < held.expires_at_ms())
                        .map(|_| RoomScopedGossipAnnouncement {
                            operation_id: *id,
                            round: 0,
                        })
                })
                .collect();
            if !announcements.is_empty() {
                let announcements = RoomScopedGossipAnnouncements::new(announcements)
                    .expect("catch-up id page is bounded by the frame limit");
                effects.to_peers.push((
                    room_id,
                    peer,
                    presence_frame(RoomScopedFrameKind::PresenceIHave {
                        topic,
                        announcements,
                    }),
                ));
            }
            if more {
                gossip.catchup.insert(peer, page.last().map(|(id, _)| *id));
            } else {
                gossip.catchup.remove(&peer);
            }
        }
        gossip.catchup_at = (!gossip.catchup.is_empty()).then_some(now + CATCHUP_TURN);
    }

    /// Sends every push waiting for the flush once it is due at `now` (see
    /// the module doc's "Gossip"): to each peer, the states it waits for that
    /// the book still holds, in as few frames as their bound allows.
    fn flush_pushes(
        &mut self,
        room_id: RoomId,
        topic: RoomScopeId,
        now: tokio::time::Instant,
        effects: &mut Effects,
    ) {
        let Some(gossip) = self.gossip.as_mut() else {
            return;
        };
        if gossip.flush_at.is_none_or(|at| at > now) {
            return;
        }
        gossip.flush_at = None;
        let pushes = std::mem::take(&mut gossip.pushes);
        let announcements = std::mem::take(&mut gossip.announcements);
        for (to, mut ids) in announcements {
            if let Some(pushed) = pushes.get(&to) {
                ids.retain(|id, _| !pushed.contains_key(id));
            }
            let announced: Vec<RoomScopedGossipAnnouncement> = ids
                .into_iter()
                .filter(|(id, _)| self.holds_id(*id))
                .map(|(operation_id, round)| RoomScopedGossipAnnouncement {
                    operation_id,
                    round,
                })
                .collect();
            for chunk in announced.chunks(ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS) {
                if let Ok(announcements) = RoomScopedGossipAnnouncements::new(chunk.to_vec()) {
                    let kind = RoomScopedFrameKind::PresenceIHave {
                        topic,
                        announcements,
                    };
                    effects.to_peers.push((room_id, to, presence_frame(kind)));
                }
            }
        }
        for (to, ids) in pushes {
            let entries: Vec<RoomScopedPresencePushEntry> = ids
                .into_iter()
                .filter_map(|(id, round)| {
                    self.state_by_id(id)
                        .map(|state| RoomScopedPresencePushEntry {
                            round,
                            state: state.clone(),
                        })
                })
                .collect();
            for chunk in entries.chunks(ROOM_SCOPED_SESSION_PRESENCE_STATES) {
                if let Ok(entries) = RoomScopedPresencePushEntries::new(chunk.to_vec()) {
                    let kind = RoomScopedFrameKind::PresencePush { topic, entries };
                    effects.to_peers.push((room_id, to, presence_frame(kind)));
                }
            }
        }
    }

    /// The frames the gossip tree's `actions` ask for, each to its peer, but
    /// its announcements and the pushes of other devices' states, which wait
    /// for the flush ([`Self::flush_pushes`]).
    fn gossip_frames(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        actions: Vec<RoomGossipAction>,
        effects: &mut Effects,
    ) {
        for action in actions {
            match action {
                RoomGossipAction::Graft {
                    to,
                    operation,
                    round,
                    ..
                } => {
                    let kind = RoomScopedFrameKind::PresenceGraft {
                        topic,
                        state_id: operation,
                        round,
                    };
                    effects.to_peers.push((room_id, to, presence_frame(kind)));
                }
                RoomGossipAction::Prune { to, .. } => {
                    let kind = RoomScopedFrameKind::PresencePrune { topic };
                    effects.to_peers.push((room_id, to, presence_frame(kind)));
                }
                RoomGossipAction::Push {
                    to,
                    operation,
                    round,
                    ..
                } if Some(operation) == self.own_id => {
                    if let Some(state) = &self.own
                        && let Ok(entries) =
                            RoomScopedPresencePushEntries::new(vec![RoomScopedPresencePushEntry {
                                round,
                                state: state.clone(),
                            }])
                    {
                        let kind = RoomScopedFrameKind::PresencePush { topic, entries };
                        effects.to_peers.push((room_id, to, presence_frame(kind)));
                    }
                }
                RoomGossipAction::Push { .. }
                | RoomGossipAction::IHave { .. }
                | RoomGossipAction::ScheduleTimer { .. }
                | RoomGossipAction::Delivered { .. } => {}
            }
        }
    }
}

/// What a session's start sends, and the book it started in.
struct Started {
    /// What wakes the task of the book the session counts in: the session's
    /// end is counted in that book only.
    book: Option<Arc<Notify>>,
    /// The gossip id of this device's new state, for the gossip tree.
    authored: Option<RoomOperationId>,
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
    fn set_mirror(&self, room_id: RoomId, mirror: bool, now_ms: u64, can_sign: bool) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            activity,
            activity_rooms,
            ..
        } = &mut *book;
        let room = rooms.entry(room_id).or_default();
        if room.mirror == mirror {
            return effects;
        }
        room.mirror = mirror;
        let waker = mirror || room.waker_opt_in;
        room.waker = waker;
        if can_sign
            && room.started > 0
            && let Some(local) = local.as_ref()
        {
            let next = match *sharing {
                Sharing::On => local.next(
                    room_id,
                    room.own.as_ref(),
                    PresenceFlags::NONE,
                    mirror,
                    waker,
                    room.renewal_ms(),
                    now_ms,
                    activity_for(activity, activity_rooms, room_id).cloned(),
                ),
                Sharing::Hidden { since_ms } => local.hidden(
                    room_id,
                    room.own.as_ref(),
                    mirror,
                    waker,
                    room.renewal_ms(),
                    since_ms,
                ),
            };
            match next {
                Ok(next) => {
                    room.set_own(next.clone());
                    effects.announce.push((room_id, next));
                }
                Err(error) => tracing::debug!(?error, "mirror presence update did not sign"),
            }
        }
        if room.note_change(now_ms) {
            effects.publish.insert(room_id);
        }
        room.wake();
        effects
    }
    /// Sets this device's Space-waker hint for `room_id` (#170): announces a
    /// new state at once when it can sign, else the next state carries it.
    fn set_waker(&self, room_id: RoomId, waker: bool, now_ms: u64, can_sign: bool) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            activity,
            activity_rooms,
            ..
        } = &mut *book;
        let room = rooms.entry(room_id).or_default();
        let hint = room.mirror || waker;
        room.waker_opt_in = waker;
        if room.waker == hint {
            return effects;
        }
        room.waker = hint;
        if can_sign
            && room.started > 0
            && let Some(local) = local.as_ref()
        {
            let next = match *sharing {
                Sharing::On => local.next(
                    room_id,
                    room.own.as_ref(),
                    PresenceFlags::NONE,
                    room.mirror,
                    hint,
                    room.renewal_ms(),
                    now_ms,
                    activity_for(activity, activity_rooms, room_id).cloned(),
                ),
                Sharing::Hidden { since_ms } => local.hidden(
                    room_id,
                    room.own.as_ref(),
                    room.mirror,
                    hint,
                    room.renewal_ms(),
                    since_ms,
                ),
            };
            match next {
                Ok(next) => {
                    room.set_own(next.clone());
                    effects.announce.push((room_id, next));
                }
                Err(error) => tracing::debug!(?error, "waker presence update did not sign"),
            }
        }
        if room.note_change(now_ms) {
            effects.publish.insert(room_id);
        }
        room.wake();
        effects
    }
    pub(super) fn mirrored_accounts(&self, room_id: RoomId, now_ms: u64) -> BTreeSet<AccountId> {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return BTreeSet::new();
        };
        let mut result: BTreeSet<_> = room
            .held
            .iter()
            .filter(|(_, held)| held.mirror(now_ms))
            .map(|((account, _), _)| *account)
            .collect();
        result.extend(own_mirror(&book, room, now_ms));
        result
    }

    /// Read one candidate so governance and manifest checks can run outside
    /// the presence lock. A caller resumes strictly after its last key.
    pub(super) fn next_waker(
        &self,
        room_id: RoomId,
        after: Option<WakerOrder>,
        now_ms: u64,
        include_local: bool,
    ) -> Option<WakerPresence> {
        use std::ops::Bound::{Excluded, Unbounded};

        let book = self.state();
        let room = book.rooms.get(&room_id)?;
        let remote = room
            .waker_order
            .range((after.map_or(Unbounded, Excluded), Unbounded))
            .find_map(|&(order, device, account)| {
                let held = room.held.get(&(account, device))?;
                held.waker(now_ms).then_some(WakerPresence {
                    order: (order, device, account),
                    generation: held.state.unsigned.device_generation,
                    available_since_ms: held.waker_since_ms?,
                })
            });
        let local = include_local
            .then(|| {
                let (account, device, mirror) = own_waker(&book, room, now_ms)?;
                let order = waker_order(account, device, mirror);
                after
                    .is_none_or(|after| order > after)
                    .then_some(WakerPresence {
                        order,
                        generation: room.own.as_ref()?.unsigned.device_generation,
                        available_since_ms: 0,
                    })
            })
            .flatten();
        remote
            .into_iter()
            .chain(local)
            .min_by_key(|candidate| candidate.order)
    }

    pub(super) fn has_remote_wake_presence(&self, room_id: RoomId) -> bool {
        self.state()
            .rooms
            .get(&room_id)
            .is_some_and(|room| !room.held.is_empty())
    }

    pub(super) fn observed_wake_absence(
        &self,
        room: RoomId,
        account: AccountId,
        device: DeviceId,
        now_ms: u64,
    ) -> bool {
        self.state().rooms.get(&room).is_some_and(|book| {
            let key = (account, device);
            match book.held.get(&key) {
                Some(held) => !held.waker(now_ms),
                None => book.floors.contains_key(&key),
            }
        })
    }

    // A governance change does not require a new signed presence packet.
    // Invalidate both the ordered lookup and the point check used after dials.
    fn revoke_ineligible_wakers(&self, room: RoomId, state: &GovernanceState) -> bool {
        let mut book = self.state();
        let Some(room) = book.rooms.get_mut(&room) else {
            return false;
        };
        let before = room.waker_order.len();
        room.waker_order.retain(|&(_, device, account)| {
            if state.may_mirror(account) {
                return true;
            }
            if let Some(held) = room.held.get_mut(&(account, device)) {
                held.waker_since_ms = None;
            }
            false
        });
        before != room.waker_order.len()
    }

    pub(super) fn current_remote_waker(
        &self,
        room: RoomId,
        account: AccountId,
        device: DeviceId,
        generation: u32,
        now_ms: u64,
    ) -> bool {
        self.state()
            .rooms
            .get(&room)
            .and_then(|book| book.held.get(&(account, device)))
            .is_some_and(|held| {
                held.waker_since_ms.is_some()
                    && held.waker(now_ms)
                    && held.state.unsigned.device_generation == generation
            })
    }

    /// Whether `device_id` of `account_id` shows online in any Space at `now_ms`: one point
    /// read per Space held.
    pub(crate) fn device_online_in_any_space(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        now_ms: u64,
    ) -> bool {
        self.state().rooms.values().any(|room| {
            room.held
                .get(&(account_id, device_id))
                .is_some_and(|held| held.is_online(now_ms))
        })
    }

    /// #69 (decision 2026-12-14): whether one device of `account_id` shows online in
    /// `room_id` at `now_ms` -- its own held state, or this very device -- so a Space wake
    /// skips a live device of the account, never a sleeping phone because a desktop of the
    /// same account is online. One point read.
    pub(super) fn device_online(
        &self,
        room_id: RoomId,
        account_id: AccountId,
        device_id: DeviceId,
        now_ms: u64,
    ) -> bool {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return false;
        };
        let local = book.local.as_ref().is_some_and(|local| {
            local.account_id == account_id
                && local.device.device_id() == device_id
                && room.own.as_ref().is_some_and(|own| {
                    book.sharing.is_on()
                        && !book.offline
                        && room.started > 0
                        && local.is_current(own)
                        && is_live_at(&own.unsigned, now_ms)
                        && !own.unsigned.flags.contains(PresenceFlags::OFFLINE)
                })
        });
        local
            || room
                .held
                .get(&(account_id, device_id))
                .is_some_and(|held| held.is_online(now_ms))
    }

    /// [`Self::mirrored_accounts`] among `accounts` alone: one bounded range of
    /// each account's devices, never a walk of every held presence.
    pub(super) fn mirrored_among(
        &self,
        room_id: RoomId,
        accounts: &BTreeSet<AccountId>,
        now_ms: u64,
    ) -> BTreeSet<AccountId> {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return BTreeSet::new();
        };
        let (first, last) = (
            DeviceId::from_bytes([0; 32]),
            DeviceId::from_bytes([u8::MAX; 32]),
        );
        let mut result: BTreeSet<_> = accounts
            .iter()
            .copied()
            .filter(|account| {
                room.held
                    .range((*account, first)..=(*account, last))
                    .any(|(_, held)| held.mirror(now_ms))
            })
            .collect();
        result.extend(own_mirror(&book, room, now_ms).filter(|own| accounts.contains(own)));
        result
    }

    /// What the book knows of each of `accounts` for a dialer: whether it is online
    /// at `now_ms`, and its last seen. Accounts it knows nothing of are left out.
    /// One bounded lookup per account, never a walk of the book.
    pub(super) fn dial_hints(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
        now_ms: u64,
    ) -> BTreeMap<AccountId, (bool, Option<u64>)> {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return BTreeMap::new();
        };
        accounts
            .iter()
            .filter_map(|account_id| {
                let online = room.online(*account_id, now_ms);
                let last_seen = room.last_seen_ms(*account_id, now_ms);
                (online || last_seen.is_some()).then_some((*account_id, (online, last_seen)))
            })
            .collect()
    }

    /// Test-only: takes `states` in `room_id` at `now_ms`, as a session hands
    /// over states that passed validation.
    #[cfg(test)]
    pub(super) fn admit_validated(
        &self,
        room_id: RoomId,
        states: Vec<SignedPresenceState>,
        now_ms: u64,
    ) {
        let _ = self.admit(room_id, states, Vec::new(), now_ms);
    }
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
    pub(super) fn register(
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

    /// A session in `room_id` with `peer` starts at `now_ms`: counted in its
    /// book, which authors this device's state when due (see the module
    /// doc's "Sessions"). A state of this device that does not sign is left
    /// to the Space's task, or the next session, to try again.
    fn session_started(
        &self,
        room_id: RoomId,
        peer: AccountId,
        now_ms: u64,
        effects: &mut Effects,
    ) -> Started {
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            activity,
            activity_rooms,
            ..
        } = &mut *book;
        let room = rooms.entry(room_id).or_default();
        let cold = room.is_cold(now_ms);
        room.started += 1;
        *room.sessions.entry(peer).or_default() += 1;
        let mut change = RoomChange::default();
        room.refresh(peer, now_ms, false, &mut change);
        // The local account's own row turns online, or the peer does.
        let publish = (room.started == 1 || change.changed) && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        let mut started = Started {
            book: room.wake.clone(),
            authored: None,
            cold,
        };
        let due = room.renewal_due_ms(*sharing, local.as_ref(), now_ms);
        if let (Some(due_ms), Some(local)) = (due, local.as_ref())
            && now_ms >= due_ms
        {
            let renewal_ms = room.renewal_ms();
            match local.next(
                room_id,
                room.own.as_ref(),
                PresenceFlags::NONE,
                room.mirror,
                room.waker,
                renewal_ms,
                now_ms,
                activity_for(activity, activity_rooms, room_id).cloned(),
            ) {
                Ok(next) => {
                    started.authored = room.set_own(next);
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
            match local.hidden(
                room_id,
                room.own.as_ref(),
                room.mirror,
                room.waker,
                room.renewal_ms(),
                since_ms,
            ) {
                Ok(hidden) => {
                    room.set_own(hidden);
                }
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
            room.own
                .as_ref()
                .filter(|own| {
                    let flags = own.unsigned.flags;
                    let shown = if sharing.is_on() {
                        !flags.contains(PresenceFlags::OFFLINE)
                    } else {
                        flags.contains(PresenceFlags::HIDDEN)
                    };
                    local.is_current(own) && shown
                })
                .cloned()
        });
        let request = cold.then(|| {
            let with_last_seen = !room.asked_last_seen;
            room.asked_last_seen = true;
            room.warm_until_ms = Some(now_ms.saturating_add(room.expiry_ms()));
            with_last_seen
        });
        Greeting { state, request }
    }

    /// A session of `room_id` with `peer` that started in the book `book`
    /// names (see [`Started::book`]) ends at `now_ms`: nothing when that book
    /// went, so a session outliving the network's stop never ends one of a
    /// later book's sessions.
    fn session_ended(
        &self,
        room_id: RoomId,
        peer: AccountId,
        book: Option<&Arc<Notify>>,
        now_ms: u64,
    ) -> Effects {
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
        if let Some(count) = room.sessions.get_mut(&peer) {
            *count -= 1;
            if *count == 0 {
                room.sessions.remove(&peer);
            }
        }
        // Its peer may turn offline, its evidence going to the store.
        let mut change = RoomChange::default();
        room.refresh(peer, now_ms, false, &mut change);
        if room.started == 0 {
            room.warm_until_ms = Some(now_ms.saturating_add(room.expiry_ms()));
        }
        // The local account's own row may turn offline.
        if room.started == 0 || change.changed {
            let publish = room.note_change(now_ms);
            effects.merge(room_id, change, publish);
            room.wake();
        }
        effects
    }

    /// Of `ids`, the gossip ids of states `room_id`'s book holds.
    fn held_ids(
        &self,
        room_id: RoomId,
        ids: impl IntoIterator<Item = RoomOperationId>,
    ) -> BTreeSet<RoomOperationId> {
        let book = self.state();
        let Some(room) = book.rooms.get(&room_id) else {
            return BTreeSet::new();
        };
        ids.into_iter().filter(|id| room.holds_id(*id)).collect()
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

    /// Takes `states` and `evidence`, each already validated, in `room_id`
    /// at `now_ms`; the effects name the gossip ids of the states taken
    /// newly and of those already held ([`Effects::taken`]), for the gossip
    /// tree.
    #[cfg(test)]
    fn admit(
        &self,
        room_id: RoomId,
        states: Vec<SignedPresenceState>,
        evidence: Vec<SignedPresenceState>,
        now_ms: u64,
    ) -> Effects {
        self.admit_with_waker_standing(room_id, states, evidence, now_ms, |_| true)
    }

    fn admit_with_waker_standing(
        &self,
        room_id: RoomId,
        states: Vec<SignedPresenceState>,
        evidence: Vec<SignedPresenceState>,
        now_ms: u64,
        waker_permitted: impl Fn(AccountId) -> bool,
    ) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            activity,
            activity_rooms,
            offline,
            ..
        } = &mut *book;
        let room = rooms.entry(room_id).or_default();
        let mut change = RoomChange::default();
        for state in states {
            let eligible = state.unsigned.waker() && waker_permitted(state.unsigned.account_id);
            match room.admit(state, now_ms, &mut change, eligible) {
                Some((gossip_id, true)) => effects.taken.push(gossip_id),
                Some((gossip_id, false)) => effects.already_held.push(gossip_id),
                None => {}
            }
        }
        for state in evidence {
            room.take_evidence(state, now_ms, &mut change);
        }
        // A snapshot from someone else never carries this device's activity (see `answer`), so
        // an account that came online learns it from this device's own next state: signed now,
        // at most once per interval, instead of at the next renewal (up to ten minutes).
        let carries_activity = room
            .own
            .as_ref()
            .is_some_and(|own| own.unsigned.ext.activity.is_some());
        if carries_activity
            && !change.came_online.is_empty()
            && sharing.is_on()
            && !*offline
            && room
                .early_renewal_ms
                .is_none_or(|at| now_ms >= at.saturating_add(EARLY_RENEWAL_MIN_INTERVAL_MS))
            && let Some(signer) = local.as_ref()
        {
            room.early_renewal_ms = Some(now_ms);
            match signer.next(
                room_id,
                room.own.as_ref(),
                PresenceFlags::NONE,
                room.mirror,
                room.waker,
                room.renewal_ms(),
                now_ms,
                activity_for(activity, activity_rooms, room_id).cloned(),
            ) {
                Ok(next) => {
                    room.set_own(next.clone());
                    effects.announce.push((room_id, next));
                }
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: an early state did not sign"
                ),
            }
        }
        let publish = change.changed && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        // A new expiry, flush or publication to wait for.
        room.wake();
        effects
    }

    /// Answers `peer`'s request in `room_id` at `now_ms`, with last-seen
    /// evidence and tombstones when `with_last_seen`: one page of the
    /// accounts after `after`, as [`page_of`] cuts it, and the account the
    /// next page starts after, if any remain. `None` for a first page when this device
    /// answered the peer's first page less than
    /// [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] ago, and for a later page the
    /// last answer did not name.
    fn answer(
        &self,
        room_id: RoomId,
        peer: AccountId,
        with_last_seen: bool,
        after: Option<AccountId>,
        now_ms: u64,
    ) -> Option<(Vec<SignedPresenceState>, Option<AccountId>)> {
        let mut book = self.state();
        let sharing = book.sharing;
        let room = book.rooms.entry(room_id).or_default();
        match after {
            None => {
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
            }
            Some(after) => {
                if room.next_page.get(&peer) != Some(&after) {
                    return None;
                }
            }
        }
        // Another member's state that carries its activity is never handed on: this device
        // cannot know whether the asker is in that member's audience (a friends-only activity),
        // so only the member's own device answers with it, after its own check. The member
        // shows online to the asker once its own next state arrives.
        let mut states: Vec<SignedPresenceState> = room
            .held
            .values()
            .filter(|held| now_ms < held.expires_at_ms())
            .filter(|held| {
                held.state.unsigned.ext.activity.is_none() || held.state.unsigned.account_id == peer
            })
            .map(|held| held.state.clone())
            .collect();
        // This device's own: any while it shares, its hidden one while it
        // hides.
        let own = room
            .own
            .as_ref()
            .filter(|own| sharing.is_on() || own.unsigned.flags.contains(PresenceFlags::HIDDEN))
            .cloned();
        states.extend(own);
        if with_last_seen {
            let offline = room
                .last_seen
                .iter()
                .filter(|(account_id, seen)| {
                    !room.online(**account_id, now_ms) && is_retained(seen, now_ms)
                })
                .filter_map(|(account_id, _)| room.last_seen_proof.get(account_id))
                .cloned();
            states.extend(offline);
        }
        states.retain(|state| after.is_none_or(|after| state.unsigned.account_id > after));
        states.sort_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
        let (page, next) = page_of(states);
        match next {
            Some(next) => room.next_page.insert(peer, next),
            None => room.next_page.remove(&peer),
        };
        Some((page, next))
    }

    /// P-PRESENCE-SCALE D1: the answer to a `PresenceQuery` in `room_id` at
    /// `now_ms`: which of `accounts` are online, and how many accounts are
    /// in all, `local_account_id`'s own row as [`Self::members_shown`]
    /// shows it.
    fn query(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
        local_account_id: AccountId,
        now_ms: u64,
    ) -> (u32, Vec<AccountId>) {
        let mut book = self.state();
        let announces = book.sharing.is_on() && !book.offline;
        let Some(room) = book.rooms.get_mut(&room_id) else {
            return (0, Vec::new());
        };
        room.settle_count(now_ms);
        let local_online = (announces && room.started > 0) || room.online(local_account_id, now_ms);
        let online: Vec<AccountId> = accounts
            .iter()
            .copied()
            .filter(|account_id| {
                if *account_id == local_account_id {
                    local_online
                } else {
                    room.online(*account_id, now_ms)
                }
            })
            .collect();
        // What the book shows may trail `now_ms` by one sweep; the count
        // never names fewer than the answer does.
        let online_count = (room.online_count.len()
            - usize::from(room.online_count.contains(local_account_id))
            + usize::from(local_online))
        .max(online.len());
        (u32::try_from(online_count).unwrap_or(u32::MAX), online)
    }

    /// P-PRESENCE-SCALE D1: `room_id` has `members` members now, which sets
    /// how often this device renews its state there.
    fn note_members(&self, room_id: RoomId, members: usize) {
        if let Some(room) = self.state().rooms.get_mut(&room_id) {
            room.renewal_ms = presence_renewal_ms(members);
        }
    }

    /// Hands `room_id`'s gossip tree `input`, its neighbours brought to
    /// `peers` -- the peers whose live sessions read the Space topic
    /// `topic` -- and its due timers fired, as `me`'s; what it sends goes
    /// into the effects (see the module doc's "Gossip").
    fn gossip(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        me: AccountId,
        peers: &BTreeSet<AccountId>,
        input: Option<GossipInput>,
    ) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        room.run_gossip(room_id, topic, me, peers, input, &mut effects);
        drop(book);
        effects
    }

    /// When `room_id`'s gossip tree next has a timer, or its pushes' flush,
    /// due.
    fn next_timer(&self, room_id: RoomId) -> Option<std::time::Instant> {
        let book = self.state();
        let gossip = book.rooms.get(&room_id)?.gossip.as_ref()?;
        let flush = gossip.flush_at.map(tokio::time::Instant::into_std);
        gossip
            .timers
            .iter()
            .map(|(at, _)| *at)
            .chain(flush)
            .chain(gossip.catchup_at.map(tokio::time::Instant::into_std))
            .min()
    }

    /// Whether `room_id`'s stored last seen is to be read at `now_ms`: `true`
    /// for the one caller that reads it now, and hands over what it read
    /// ([`Self::load`]) or that it failed ([`Self::load_failed`]).
    fn begin_load(&self, room_id: RoomId, now_ms: u64) -> bool {
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        let due = room.stored == StoredLastSeen::Unread
            || room.load_retry_ms(now_ms).is_some_and(|at| now_ms >= at);
        if due {
            room.stored = StoredLastSeen::Reading;
        }
        due
    }

    /// Whether a failed read of `room_id`'s stored last seen is due again at
    /// `now_ms`.
    fn load_retry_due(&self, room_id: RoomId, now_ms: u64) -> bool {
        self.state()
            .rooms
            .get(&room_id)
            .and_then(|room| room.load_retry_ms(now_ms))
            .is_some_and(|at| now_ms >= at)
    }

    /// Notes that reading `room_id`'s stored last seen failed at `now_ms`:
    /// what the book took stays, its daily prune runs, and the rows are read
    /// again [`LOAD_RETRY_MS`] later.
    fn load_failed(&self, room_id: RoomId, now_ms: u64) {
        if let Some(room) = self.state().rooms.get_mut(&room_id) {
            room.stored = StoredLastSeen::Failed { at_ms: now_ms };
            room.prune_at_ms
                .get_or_insert(now_ms.saturating_add(LAST_SEEN_PRUNE_INTERVAL_MS));
            room.wake();
        }
    }

    /// Reads `rows`, `room_id`'s stored last-seen evidence and tombstones,
    /// into its book at `now_ms`, each where it outranks what the book holds
    /// (a stored tombstone replaces a state of its device it supersedes),
    /// and has the book prune daily from now.
    fn load(&self, room_id: RoomId, rows: Vec<RoomScopedLastSeen>, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        room.stored = StoredLastSeen::Read;
        room.prune_at_ms
            .get_or_insert(now_ms.saturating_add(LAST_SEEN_PRUNE_INTERVAL_MS));
        let mut change = RoomChange::default();
        for row in rows {
            let account_id = row.account_id;
            if room.outranks(&row.unsigned(), row.last_seen_ms) {
                // A stored tombstone keeps its signed state, so a hide is
                // still served to a cold peer after a restart; any other row
                // has none, and no older proof may answer for it.
                match row.proof.clone() {
                    Some(proof) => room.last_seen_proof.insert(account_id, proof),
                    None => room.last_seen_proof.remove(&account_id),
                };
                room.last_seen.insert(account_id, row);
                room.refresh(account_id, now_ms, false, &mut change);
            }
        }
        let publish = change.changed && room.note_change(now_ms);
        effects.merge(room_id, change, publish);
        room.wake();
        effects
    }

    /// SW-16: the store opened its database again in place, from the disk,
    /// losing the last seen and tombstones not on it yet. Each book that
    /// read the stored ones holds what the store should: every row of its
    /// Space is cleared, so no erasure the reopen lost comes back, each one
    /// the book holds is stored again, and the disk catches up with its
    /// tombstones after. A book that did not read them yet clears nothing:
    /// what it holds is stored beside them, each row where it outranks the
    /// stored one, and a read that failed is due again at once.
    fn store_reopened(&self) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        for (room_id, room) in &mut book.rooms {
            let read = room.stored == StoredLastSeen::Read;
            if read {
                effects.clear.push(*room_id);
            } else if let StoredLastSeen::Failed { at_ms } = &mut room.stored {
                *at_ms = 0;
                room.wake();
            }
            effects.sync |= read || !room.last_seen.is_empty();
            effects.persist.extend(room.last_seen.values().cloned());
        }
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
    /// soonest expiry, floor, publication, tombstone sync, prune, renewal or
    /// repeated read of the stored last seen of its book;
    /// [`Self::next_timer`] names the gossip tree's.
    fn next_due_ms(&self, room_id: RoomId, now_ms: u64) -> Option<u64> {
        let book = self.state();
        let room = book.rooms.get(&room_id)?;
        let expiries = room.expiries.first().map(|(at, _)| *at).into_iter();
        let floors = room.floor_keeps.first().map(|(at, _)| *at);
        let publish = room
            .published_at_ms
            .filter(|_| room.publish_due)
            .map(|at| at.saturating_add(INVALIDATION_INTERVAL_MS));
        expiries
            .chain(floors)
            .chain(publish)
            .chain(room.sync_due_ms())
            .chain(room.prune_at_ms)
            .chain(room.load_retry_ms(now_ms))
            .chain(room.renewal_due_ms(book.sharing, book.local.as_ref(), now_ms))
            .min()
    }

    /// `room_id`'s due work at `now_ms` (see the module doc's "The book"):
    /// `peers` are the peers whose live sessions read the Space topic
    /// `topic`, the gossip tree's neighbours.
    fn tick(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        peers: &BTreeSet<AccountId>,
        now_ms: u64,
    ) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms,
            sharing,
            local,
            activity,
            activity_rooms,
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

        let due = room.renewal_due_ms(*sharing, local.as_ref(), now_ms);
        let renewal_ms = room.renewal_ms();
        let renewal = match (due, local.as_ref()) {
            (Some(due_ms), Some(signer)) if now_ms >= due_ms => Some(signer.next(
                room_id,
                room.own.as_ref(),
                PresenceFlags::NONE,
                room.mirror,
                room.waker,
                renewal_ms,
                now_ms,
                activity_for(activity, activity_rooms, room_id).cloned(),
            )),
            _ => None,
        };
        let mut broadcast = Vec::new();
        match renewal {
            Some(Ok(next)) => broadcast.extend(room.set_own(next)),
            Some(Err(error)) => {
                tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's renewal did not sign; it stops \
                     announcing itself until its network starts again"
                );
                *local = None;
            }
            None => {}
        }
        // The tree's neighbours, its due timers and this device's renewal; a
        // tree that outlived this device's key -- it went offline, or a
        // renewal did not sign -- still fires its timers.
        let me = local
            .as_ref()
            .map(|local| local.account_id)
            .or_else(|| room.gossip.as_ref().map(|gossip| gossip.me));
        if let Some(me) = me {
            let input = (!broadcast.is_empty()).then_some(GossipInput::Broadcast(broadcast));
            room.run_gossip(room_id, topic, me, peers, input, &mut effects);
        }
        room.catchup_neighbours(room_id, topic, now_ms, &mut effects);
        room.flush_pushes(room_id, topic, tokio::time::Instant::now(), &mut effects);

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
                match local.hidden(
                    *room_id,
                    room.own.as_ref(),
                    room.mirror,
                    room.waker,
                    room.renewal_ms(),
                    since_ms,
                ) {
                    Ok(hidden) => {
                        room.set_own(hidden.clone());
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

    /// Sets this device's activity status (owner-approved 2026-11-30) to
    /// Whether `room_id` shares this device's activity only because every
    /// member was a friend ([`ActivityRooms::Friends`]).
    fn friends_room(&self, room_id: RoomId) -> bool {
        matches!(&self.state().activity_rooms, ActivityRooms::Friends(rooms) if rooms.contains(&room_id))
    }

    /// Takes `room_id` out of a friends-only activity audience at `now_ms`:
    /// its membership changed, or a peer that is no friend asks for its
    /// presence. This device's state there is signed again without the
    /// activity and announced at once, so no stranger is answered with it
    /// before the friends-only list is computed again.
    fn revoke_friends_room(&self, room_id: RoomId, now_ms: u64) -> Effects {
        let mut effects = Effects::default();
        let mut book = self.state();
        let PresenceBook {
            rooms: books,
            local,
            activity_rooms,
            ..
        } = &mut *book;
        let ActivityRooms::Friends(rooms) = activity_rooms else {
            return effects;
        };
        if !rooms.remove(&room_id) {
            return effects;
        }
        let (Some(signer), Some(room)) = (local.as_ref(), books.get_mut(&room_id)) else {
            return effects;
        };
        let Some(own) = room
            .own
            .as_ref()
            .filter(|own| own.unsigned.ext.activity.is_some())
        else {
            return effects;
        };
        match signer.next(
            room_id,
            Some(own),
            own.unsigned.flags,
            room.mirror,
            room.waker,
            room.renewal_ms(),
            now_ms,
            None,
        ) {
            Ok(next) => {
                room.set_own(next.clone());
                effects.announce.push((room_id, next));
                if room.note_change(now_ms) {
                    effects.publish.insert(room_id);
                }
            }
            Err(error) => tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped space presence: the activity could not be withdrawn"
            ),
        }
        effects
    }

    /// `activity` in `rooms` at `now_ms`: a new state is signed and announced
    /// at once for every running Space whose activity differs, so "Playing X"
    /// and its clearing reach peers without waiting for the renewal. Activity
    /// is never signed for a hidden, offline or expired state.
    fn set_activity(
        &self,
        activity: Option<PresenceActivity>,
        rooms: ActivityRooms,
        now_ms: u64,
    ) -> Result<Effects, ScopedRoomError> {
        let mut effects = Effects::default();
        let mut book = self.state();
        if book.activity == activity && book.activity_rooms == rooms {
            return Ok(effects);
        }
        book.activity = activity;
        book.activity_rooms = rooms;
        let PresenceBook {
            rooms: books,
            sharing,
            local,
            activity,
            activity_rooms,
            ..
        } = &mut *book;
        if !sharing.is_on() {
            return Ok(effects);
        }
        let Some(signer) = local.as_ref() else {
            return Ok(effects);
        };
        for (room_id, room) in books.iter_mut() {
            if room.started == 0 {
                continue;
            }
            let desired = activity_for(activity, activity_rooms, *room_id).cloned();
            if room
                .own
                .as_ref()
                .is_some_and(|own| own.unsigned.ext.activity == desired)
            {
                continue;
            }
            match signer.next(
                *room_id,
                room.own.as_ref(),
                PresenceFlags::NONE,
                room.mirror,
                room.waker,
                room.renewal_ms(),
                now_ms,
                desired,
            ) {
                Ok(next) => {
                    room.set_own(next.clone());
                    effects.announce.push((*room_id, next));
                    if room.note_change(now_ms) {
                        effects.publish.insert(*room_id);
                    }
                }
                Err(error) => tracing::debug!(
                    room = ?room_id,
                    ?error,
                    "scoped space presence: this device's activity state did not sign"
                ),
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
                .as_ref()
                .is_some_and(|own| !own.unsigned.flags.contains(PresenceFlags::OFFLINE));
            if !announced {
                continue;
            }
            let renewal_ms = room.renewal_ms();
            match signer.next(
                *room_id,
                room.own.as_ref(),
                PresenceFlags::OFFLINE,
                false,
                false,
                renewal_ms,
                now_ms,
                None,
            ) {
                Ok(next) => {
                    room.set_own(next.clone());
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

    fn online_count(
        &self,
        room_id: RoomId,
        state: &Arc<hub_room::GovernanceState>,
        local: AccountId,
        now: u64,
        blocked: Arc<crate::scoped_room::blocks::BlockedAccounts>,
    ) -> Option<u32> {
        let mut book = self.state();
        let announces = book.sharing.is_on() && !book.offline;
        let Some(room) = book.rooms.get_mut(&room_id) else {
            return Some(0);
        };
        room.settle_count(now);
        room.online_count.blocked(Arc::clone(&blocked));
        if room.online_count.len() > 0
            && !std::ptr::eq(room.count_state.as_ptr(), Arc::as_ptr(state))
        {
            room.count_requested = true;
            room.wake();
            return None;
        }
        let local_extra = announces
            && room.started > 0
            && !blocked.contains(&local)
            && !room.online_count.contains(local);
        Some(
            u32::try_from(room.online_count.visible() + usize::from(local_extra))
                .unwrap_or(u32::MAX),
        )
    }
    fn count_requested(&self, room: RoomId) -> bool {
        self.state()
            .rooms
            .get(&room)
            .is_some_and(|room| room.count_requested)
    }
    fn count_verified(&self, room: RoomId, state: &Arc<hub_room::GovernanceState>) -> bool {
        self.state().rooms.get_mut(&room).is_some_and(|room| {
            room.count_state = Arc::downgrade(state);
            std::mem::take(&mut room.count_requested)
        })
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
    ) -> Vec<(AccountId, bool, Option<u64>, Option<PresenceActivity>)> {
        let book = self.state();
        let room = book.rooms.get(&room_id);
        let announces = book.sharing.is_on() && !book.offline;
        members
            .iter()
            .map(|account_id| {
                let Some(room) = room else {
                    return (*account_id, false, None, None);
                };
                let mut online = room.online(*account_id, now_ms);
                if *account_id == local_account_id {
                    online |= announces && room.started > 0;
                }
                let activity = if online {
                    if *account_id == local_account_id {
                        book.activity_for(room_id).cloned()
                    } else {
                        room.activity_of(*account_id, now_ms)
                    }
                } else {
                    None
                };
                (
                    *account_id,
                    online,
                    room.last_seen_ms(*account_id, now_ms),
                    activity,
                )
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
            .cloned()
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
            .session_ended(self.room_id, self.peer, book.as_ref(), now_ms)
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
        mirror_changed(
            &self.app,
            self.room_id,
            self.app.scoped_rooms().is_mirrored(self.room_id),
        );
        let mut effects = Effects::default();
        let started = presence.session_started(self.room_id, self.peer, now_ms, &mut effects);
        let _ = self.book.set(started.book);
        self.cold.store(started.cold, Ordering::Release);
        effects.apply(&self.app);
        if let Some(authored) = started.authored {
            self.gossip(GossipInput::Broadcast(vec![authored]));
        }
        self.greet(queue);
        self.refresh_neighbours();
    }

    /// Hands the Space's gossip tree `input`, its neighbours read now (see
    /// the module doc's "Gossip").
    fn gossip(&self, input: GossipInput) {
        let peers = space_readers(&self.app, self.room_id, &self.topic);
        self.app
            .scoped_room_runtime
            .space_presence()
            .gossip(self.room_id, self.topic, self.local.0, &peers, Some(input))
            .apply(&self.app);
    }

    fn refresh_neighbours(&self) {
        let peers = space_readers(&self.app, self.room_id, &self.topic);
        self.app
            .scoped_room_runtime
            .space_presence()
            .gossip(
                self.room_id,
                self.topic,
                self.local.0,
                &peers,
                Some(GossipInput::SessionReady(self.peer)),
            )
            .apply(&self.app);
    }

    /// Plan slice S44e: the peer may read `gained` now and could not before
    /// (`gossip::PeerTopicsWatch`); the session greets it once the Space
    /// topic is among them.
    pub(super) fn topics_gained(&self, gained: &BTreeSet<RoomScopeId>, queue: &WriterQueue) {
        if gained.contains(&self.topic) {
            self.greet(queue);
            self.refresh_neighbours();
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
        #[cfg(any(test, feature = "scale-lab"))]
        super::metrics::record_session_event(if cold {
            super::metrics::SessionEvent::PresenceColdGreeting
        } else {
            super::metrics::SessionEvent::PresenceWarmGreeting
        });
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
                after: None,
            }));
        }
        for frame in frames {
            if let Err(error) = queue.enqueue_live(frame) {
                tracing::debug!(?error, "scoped space presence: a frame did not encode");
            }
        }
    }

    /// Takes the states of a `PresenceState` frame the peer sent on `topic`:
    /// each validated before anything uses it, the valid new ones held and,
    /// but for an answer's, passed on along the gossip tree as a push from
    /// the peer, so it never comes back to it, or taken as last-seen
    /// evidence or tombstones (see the module doc's "Sessions"). Nothing
    /// when `topic` is not the Space's or the peer may not read it.
    pub(super) fn received(&self, topic: RoomScopeId, states: Vec<SignedPresenceState>) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::Presence);
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let answering = now_ms < self.answer_until_ms.load(Ordering::Acquire);
        let evidence_open = answering && self.asked_last_seen.load(Ordering::Acquire);
        let (fresh, evidence, standing) = self.validated(states, evidence_open, now_ms);
        if fresh.is_empty() && evidence.is_empty() {
            return;
        }
        let mut effects = self
            .app
            .scoped_room_runtime
            .space_presence()
            .admit_with_waker_standing(self.room_id, fresh, evidence, now_ms, |account| {
                standing
                    .as_ref()
                    .is_some_and(|state| state.may_mirror(account))
            });
        let taken = std::mem::take(&mut effects.taken);
        effects.apply(&self.app);
        if answering && !taken.is_empty() {
            self.gossip(GossipInput::SnapshotLearned {
                from: self.peer,
                ids: taken,
            });
        } else if !taken.is_empty() {
            self.gossip(GossipInput::Pushed {
                from: self.peer,
                taken: taken.into_iter().map(|id| (id, 0)).collect(),
                held: Vec::new(),
            });
        }
    }

    /// P-PRESENCE-SCALE D1: takes a `PresencePush` the peer sent on `topic`,
    /// each state validated as [`Self::received`] does; the ones taken
    /// newly go on along the tree, and a state the book already held prunes
    /// the peer. Nothing when `topic` is not the Space's or the peer may not
    /// read it.
    pub(super) fn pushed(&self, topic: RoomScopeId, entries: Vec<RoomScopedPresencePushEntry>) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = super::metrics::Timer::start(super::metrics::Phase::Presence);
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return;
        }
        let Some(now_ms) = presence_now_ms() else {
            return;
        };
        let presence = self.app.scoped_room_runtime.space_presence();
        let mut rounds = BTreeMap::new();
        let mut states = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Ok(id) = derive_presence_gossip_id(&entry.state) {
                rounds.insert(id, entry.round);
                states.push((id, entry.state));
            }
        }
        // A copy of a state the book holds prunes its sender before anything
        // is validated (see the module doc's "Gossip") -- but the peer's own
        // state, which its greeting may have brought first, shows no second
        // path to it and prunes nothing.
        let held_ids = presence.held_ids(self.room_id, rounds.keys().copied());
        let mut forwarded_held = BTreeSet::new();
        let states = states
            .into_iter()
            .filter(|(id, state)| {
                if !held_ids.contains(id) {
                    return true;
                }
                if state.unsigned.account_id != self.peer {
                    forwarded_held.insert(*id);
                }
                false
            })
            .map(|(_, state)| state)
            .collect();
        let (fresh, _, standing) = self.validated(states, false, now_ms);
        let mut effects = if fresh.is_empty() {
            Effects::default()
        } else {
            presence.admit_with_waker_standing(self.room_id, fresh, Vec::new(), now_ms, |account| {
                standing
                    .as_ref()
                    .is_some_and(|state| state.may_mirror(account))
            })
        };
        let taken: Vec<(RoomOperationId, u16)> = std::mem::take(&mut effects.taken)
            .into_iter()
            .map(|id| (id, rounds.get(&id).copied().unwrap_or(0)))
            .collect();
        let mut held = std::mem::take(&mut effects.already_held);
        held.extend(forwarded_held);
        effects.apply(&self.app);
        if taken.is_empty() && held.is_empty() {
            return;
        }
        self.gossip(GossipInput::Pushed {
            from: self.peer,
            taken,
            held,
        });
    }

    /// P-PRESENCE-SCALE D1: the peer's `PresenceIHave` on `topic`.
    pub(super) fn announced(
        &self,
        topic: RoomScopeId,
        announcements: Vec<RoomScopedGossipAnnouncement>,
    ) {
        if topic == self.topic && self.readers.reads(self.peer, &topic) {
            self.gossip(GossipInput::IHave {
                from: self.peer,
                announcements,
            });
        }
    }

    /// P-PRESENCE-SCALE D1: the peer's `PresenceGraft` on `topic`.
    pub(super) fn grafted(
        &self,
        topic: RoomScopeId,
        state_id: Option<RoomOperationId>,
        round: u16,
    ) {
        if topic == self.topic && self.readers.reads(self.peer, &topic) {
            self.gossip(GossipInput::Graft {
                from: self.peer,
                state_id,
                round,
            });
        }
    }

    /// P-PRESENCE-SCALE D1: the peer's `PresencePrune` on `topic`.
    pub(super) fn pruned(&self, topic: RoomScopeId) {
        if topic == self.topic && self.readers.reads(self.peer, &topic) {
            self.gossip(GossipInput::Prune { from: self.peer });
        }
    }

    /// The states of `states` the book may take at `now_ms`, validated
    /// before anything uses them, cheapest first (see the module doc's
    /// "Sessions"): the fresh ones, and -- when `evidence_open`, or for a
    /// `HIDDEN` state -- those too old to count as online, as last-seen
    /// evidence within the retention.
    fn validated(
        &self,
        states: Vec<SignedPresenceState>,
        evidence_open: bool,
        now_ms: u64,
    ) -> (
        Vec<SignedPresenceState>,
        Vec<SignedPresenceState>,
        Option<Arc<GovernanceState>>,
    ) {
        let presence = self.app.scoped_room_runtime.space_presence();
        let mut space: Option<Option<Arc<GovernanceState>>> = None;
        let mut fresh = Vec::new();
        let mut evidence = Vec::new();
        for state in states {
            let unsigned = &state.unsigned;
            if unsigned.room_id != self.room_id
                || (unsigned.account_id, unsigned.device_id) == self.local
            {
                continue;
            }
            let counts = is_live_at(unsigned, now_ms);
            let hidden = unsigned.flags.contains(PresenceFlags::HIDDEN);
            let evidence_age = now_ms.saturating_sub(unsigned.created_at_ms);
            let as_evidence = !counts
                && (evidence_open || hidden)
                && evidence_age <= LAST_SEEN_RETENTION_MS
                && unsigned.created_at_ms.saturating_sub(now_ms) <= ALLOWED_CLOCK_SKEW_MS;
            if !(counts || as_evidence) {
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(
                    super::metrics::SessionEvent::PresenceRejectFreshness,
                );
                continue;
            }
            if !presence.wants(self.room_id, unsigned, counts, now_ms) {
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(
                    super::metrics::SessionEvent::PresenceRejectSupersession,
                );
                continue;
            }
            if !signed_by_member_device(&self.app, &state) {
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(
                    super::metrics::SessionEvent::PresenceRejectAuthority,
                );
                continue;
            }
            let state_of_space =
                space.get_or_insert_with(|| governance::state(&self.app, self.room_id).ok());
            if !state_of_space
                .as_ref()
                .is_some_and(|space| space.is_member(unsigned.account_id))
            {
                #[cfg(any(test, feature = "scale-lab"))]
                super::metrics::record_session_event(
                    super::metrics::SessionEvent::PresenceRejectMembership,
                );
                continue;
            }
            if counts {
                fresh.push(state);
            } else {
                evidence.push(state);
            }
        }
        (fresh, evidence, space.flatten())
    }

    /// Answers the peer's `PresenceRequest` on `topic` with one page and its
    /// end (see the module doc's "Sessions"): nothing when `topic` is not
    /// the Space's, the peer may not read it, this device answered the
    /// peer's first page less than [`PRESENCE_REQUEST_MIN_INTERVAL_MS`] ago,
    /// or `after` names no page the last answer named.
    pub(super) fn requested(
        &self,
        topic: RoomScopeId,
        with_last_seen: bool,
        after: Option<AccountId>,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        let presence = self.app.scoped_room_runtime.space_presence();
        if presence.friends_room(self.room_id) {
            let friend = self
                .app
                .scoped_room_runtime
                .local_account_id(self.app.store())
                .is_ok_and(|local| {
                    crate::content_contact::require_accepted_contact(&self.app, local, self.peer)
                        .is_ok()
                });
            if !friend {
                presence
                    .revoke_friends_room(self.room_id, now_ms)
                    .apply(&self.app);
            }
        }
        let Some((states, next)) = self.app.scoped_room_runtime.space_presence().answer(
            self.room_id,
            self.peer,
            with_last_seen,
            after,
            now_ms,
        ) else {
            return Ok(());
        };
        queue_answer(queue, topic, &states, next)?;
        Ok(())
    }

    /// The end of one page answering this device's request on `topic`:
    /// while the answer window is open, the next page, when one remains, is
    /// asked for at once, and the window held open for it.
    pub(super) fn request_ended(
        &self,
        topic: RoomScopeId,
        next: Option<AccountId>,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        let Some(next) = next.filter(|_| topic == self.topic) else {
            return Ok(());
        };
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        if now_ms >= self.answer_until_ms.load(Ordering::Acquire) {
            return Ok(());
        }
        self.answer_until_ms
            .store(now_ms.saturating_add(ANSWER_WINDOW_MS), Ordering::Release);
        queue.enqueue_live(presence_frame(RoomScopedFrameKind::PresenceRequest {
            topic,
            with_last_seen: self.asked_last_seen.load(Ordering::Acquire),
            after: Some(next),
        }))?;
        Ok(())
    }

    /// P-PRESENCE-SCALE D1: answers the peer's `PresenceQuery` on `topic`
    /// from this device's book: which of `accounts` are online, and how many
    /// members are. Nothing when `topic` is not the Space's or the peer may
    /// not read it.
    pub(super) fn queried(
        &self,
        topic: RoomScopeId,
        accounts: Vec<AccountId>,
        queue: &WriterQueue,
    ) -> Result<(), ScopedSyncError> {
        if topic != self.topic || !self.readers.reads(self.peer, &topic) {
            return Ok(());
        }
        let Some(now_ms) = presence_now_ms() else {
            return Ok(());
        };
        let (online_count, online) = self.app.scoped_room_runtime.space_presence().query(
            self.room_id,
            &accounts,
            self.local.0,
            now_ms,
        );
        let online = RoomScopedPresenceQueryAccounts::new(
            online
                .into_iter()
                .take(ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS)
                .collect(),
        )
        .map_err(|_| ScopedSyncError::Protocol("presence answer exceeded its bound"))?;
        queue.enqueue_live(presence_frame(RoomScopedFrameKind::PresenceQueryAnswer {
            topic,
            online_count,
            online,
        }))?;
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

/// The local account, when this device's own live state in `room` offers it as
/// a mirror.
fn own_mirror(book: &PresenceBook, room: &RoomBook, now_ms: u64) -> Option<AccountId> {
    let local = book.local.as_ref()?;
    let own = room.own.as_ref()?;
    if book.sharing.is_on()
        && !book.offline
        && room.started > 0
        && local.is_current(own)
        && own.unsigned.account_id == local.account_id
        && is_live_at(&own.unsigned, now_ms)
        && own.unsigned.mirror()
        && !own.unsigned.flags.contains(PresenceFlags::OFFLINE)
    {
        Some(own.unsigned.account_id)
    } else {
        None
    }
}

/// This device's own live account, device and mirror hint when it announced
/// the waker hint here.
fn own_waker(
    book: &PresenceBook,
    room: &RoomBook,
    now_ms: u64,
) -> Option<(AccountId, DeviceId, bool)> {
    let local = book.local.as_ref()?;
    let own = room.own.as_ref()?;
    if book.sharing.is_on()
        && !book.offline
        && room.started > 0
        && local.is_current(own)
        && own.unsigned.account_id == local.account_id
        && is_live_at(&own.unsigned, now_ms)
        && own.unsigned.waker()
        && !own.unsigned.flags.contains(PresenceFlags::OFFLINE)
    {
        Some((
            own.unsigned.account_id,
            local.device.device_id(),
            own.unsigned.mirror(),
        ))
    } else {
        None
    }
}

impl ScopedContactPresence {
    /// Shared by contact dots and live-only actions, regardless of transport.
    #[must_use]
    pub fn visibly_online(&self, partial: bool, direct_until: Option<u64>) -> bool {
        !self.hidden && (self.online || (!partial && direct_until.is_some()))
    }
}

impl ScopedRoomUseCases {
    /// [`Self::mirrored_peers`] among `accounts` alone, with the same
    /// membership, standing and block filters: what a session reconcile asks
    /// of its candidates and covered peers.
    pub(super) fn mirrored_among(
        &self,
        room_id: RoomId,
        accounts: &BTreeSet<AccountId>,
    ) -> BTreeSet<AccountId> {
        if accounts.is_empty() {
            return BTreeSet::new();
        }
        let Some(now_ms) = presence_now_ms() else {
            return BTreeSet::new();
        };
        let Ok(state) = governance::state(&self.app, room_id) else {
            return BTreeSet::new();
        };
        let blocked = super::blocks::blocked_accounts(&self.app);
        self.app
            .scoped_room_runtime
            .space_presence()
            .mirrored_among(room_id, accounts, now_ms)
            .into_iter()
            .filter(|account| state.may_mirror(*account) && !blocked.contains(account))
            .collect()
    }

    /// Fresh verified presence is a routing hint only. Membership, block and
    /// standing filters remain mandatory -- the hint counts only from an
    /// account that may mirror the Space under its current governance
    /// (`GovernanceState::may_mirror`, one member lookup each) -- and every
    /// consumer still verifies the data it fetches.
    pub fn mirrored_peers(&self, room_id: RoomId) -> BTreeSet<AccountId> {
        let Some(now_ms) = presence_now_ms() else {
            return BTreeSet::new();
        };
        let Ok(state) = governance::state(&self.app, room_id) else {
            return BTreeSet::new();
        };
        let blocked = super::blocks::blocked_accounts(&self.app);
        self.app
            .scoped_room_runtime
            .space_presence()
            .mirrored_accounts(room_id, now_ms)
            .into_iter()
            .filter(|account| state.may_mirror(*account) && !blocked.contains(account))
            .collect()
    }
    /// Online accounts without constructing the member projection. None while a changed
    /// membership view awaits the presence owner's verification; it publishes when ready.
    pub fn space_online_count(
        &self,
        room_id: RoomId,
    ) -> Result<Option<u32>, ScopedProjectionError> {
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(local) {
            return Err(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: local,
            }
            .into());
        }
        let now = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        Ok(self.app.scoped_room_runtime.space_presence().online_count(
            room_id,
            &state,
            local,
            now,
            super::blocks::blocked_accounts(&self.app),
        ))
    }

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
        let presence = self.app.scoped_room_runtime.space_presence();
        let mirrors = presence.mirrored_accounts(room_id, now_ms);
        Ok(self.presence_rows(
            room_id,
            &state,
            &members,
            &mirrors,
            local_account_id,
            now_ms,
        ))
    }

    /// The presence of `channel_id`'s current voice participants alone, as
    /// [`Self::space_presence`] gives each, in ascending account order: what
    /// a call's screens show of the people in it -- chiefly the path and
    /// round trip of this device's session with each -- for work and an
    /// answer that grow with the call, never with the Space. Only for a
    /// reader of a live channel, as [`Self::voice_participants`] is.
    pub fn voice_channel_presence(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Vec<ScopedMemberPresence>, ScopedProjectionError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if state.channel_access(local_account_id, channel_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }
        super::channel_settings::require_live_channel(&state, channel_id)?;
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        // Once per Space, as for the whole list, so a row means what it does there.
        load_last_seen(&self.app, room_id);
        Ok(self.participant_presence(room_id, channel_id, &state, local_account_id, now_ms))
    }

    /// [`Self::voice_channel_presence`] under `state`: one lookup per
    /// participant who is a member, nothing per other member.
    pub(super) fn participant_presence(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &GovernanceState,
        local_account_id: AccountId,
        now_ms: u64,
    ) -> Vec<ScopedMemberPresence> {
        let runtime = &self.app.scoped_room_runtime;
        let participants: BTreeSet<AccountId> = runtime
            .voice_presence()
            .participants(room_id, channel_id)
            .into_iter()
            .map(|participant| participant.account_id)
            .filter(|account_id| state.is_member(*account_id))
            .collect();
        let mirrors = runtime
            .space_presence()
            .mirrored_among(room_id, &participants, now_ms);
        let participants: Vec<AccountId> = participants.into_iter().collect();
        self.presence_rows(
            room_id,
            state,
            &participants,
            &mirrors,
            local_account_id,
            now_ms,
        )
    }

    /// The presence of each of `accounts`, members of `room_id`, in their
    /// order (see [`Self::space_presence`]); `mirrors` holds at least those
    /// of them whose fresh state names them a mirror.
    fn presence_rows(
        &self,
        room_id: RoomId,
        state: &GovernanceState,
        accounts: &[AccountId],
        mirrors: &BTreeSet<AccountId>,
        local_account_id: AccountId,
        now_ms: u64,
    ) -> Vec<ScopedMemberPresence> {
        let runtime = &self.app.scoped_room_runtime;
        let shown =
            runtime
                .space_presence()
                .members_shown(room_id, accounts, local_account_id, now_ms);
        let blocked = super::blocks::blocked_accounts(&self.app);
        shown
            .into_iter()
            .map(|(account_id, online, last_seen_ms, activity)| {
                // Plan slice S40: a member the local account blocked reads
                // as one that hides its status.
                let (online, last_seen_ms, activity) = if blocked.contains(&account_id) {
                    (false, None, None)
                } else {
                    (online, last_seen_ms, activity)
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
                    // The badge only for a mirror the Space's governance allows now.
                    mirror: online
                        && !blocked.contains(&account_id)
                        && mirrors.contains(&account_id)
                        && state.may_mirror(account_id),
                    online,
                    last_seen_ms,
                    link,
                    activity: online.then_some(activity).flatten(),
                }
            })
            .collect()
    }

    /// Sets this device's activity status (owner-approved 2026-11-30) to
    /// `activity`, shared only in `audience`'s Spaces: signed into their
    /// presence states at once; `None` clears it. Ephemeral and never
    /// stored; a hidden, offline or expired presence carries none.
    pub fn set_activity(
        &self,
        activity: Option<PresenceActivity>,
        audience: ScopedActivityAudience,
    ) -> Result<(), ScopedRoomError> {
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let rooms = match audience {
            ScopedActivityAudience::Everyone => ActivityRooms::All,
            ScopedActivityAudience::Rooms(rooms) => ActivityRooms::Only(rooms),
            ScopedActivityAudience::Friends(rooms) => ActivityRooms::Friends(rooms),
        };
        self.app
            .scoped_room_runtime
            .space_presence()
            .set_activity(activity, rooms, now_ms)?
            .apply(&self.app);
        Ok(())
    }

    /// Whether this device shares its status (plan slice S44e, ADR 0055
    /// decision 80); on until [`Self::set_presence_sharing`] turns it
    /// off.
    #[must_use]
    pub fn presence_sharing(&self) -> bool {
        self.app.scoped_room_runtime.space_presence().sharing()
    }

    /// Turns this device's status sharing on, with `hidden_since_ms`
    /// `None`, or off since `hidden_since_ms`, the time the user turned it
    /// off (plan slice S44e, ADR 0055 decision 80), which the caller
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

    /// This device goes offline (plan slice S44e, ADR 0055 decision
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
            let now_ms = presence_now_ms();
            let presence_due =
                now_ms.and_then(|now_ms| runtime.space_presence().next_due_ms(room_id, now_ms));
            let typing_due = runtime.typing().next_due_ms(room_id);
            let book_due = presence_due
                .into_iter()
                .chain(typing_due)
                .min()
                .zip(now_ms)
                .map(|(due_ms, now_ms)| {
                    tokio::time::Instant::now()
                        + Duration::from_millis(due_ms.saturating_sub(now_ms))
                });
            let timer_due = runtime
                .space_presence()
                .next_timer(room_id)
                .map(tokio::time::Instant::from_std);
            book_due.into_iter().chain(timer_due).min()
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
                let operations = &admission.operations;
                // A join or any other membership change: a friends-only activity leaves
                // this Space before anything is answered. A role or channel change does not.
                if operations
                    .iter()
                    .any(|admitted| voice_presence::changes_membership(&admitted.operation))
                    && let Some(now_ms) = presence_now_ms()
                {
                    app.scoped_room_runtime
                        .space_presence()
                        .revoke_friends_room(room_id, now_ms)
                        .apply(&app);
                }
                if operations
                    .iter()
                    .any(|admitted| voice_presence::changes_standing(&admitted.operation))
                {
                    drop_lost(&app, room_id);
                    // A saved waker may be offline and absent from the book.
                    if operations.iter().any(|admitted| {
                        admitted.operation.unsigned.id_body.operation_kind
                            == hub_core::room_operation::RoomOperationKind::GOVERNANCE
                    }) {
                        app.sibling_wake.member_waker_changed(room_id);
                    }
                }
            }
            // What the task missed may have removed anyone.
            RoomStep::Admission(Err(broadcast::error::RecvError::Lagged(_))) => {
                drop_lost(&app, room_id);
                app.sibling_wake.member_waker_changed(room_id);
            }
            RoomStep::Admission(Err(broadcast::error::RecvError::Closed)) => {
                app.scoped_room_runtime
                    .space_presence()
                    .release(room_id, &wake);
                return;
            }
            // The book changed, or went: the loop reads it again.
            RoomStep::Woken => {
                if app
                    .scoped_room_runtime
                    .space_presence()
                    .count_requested(room_id)
                {
                    drop_lost(&app, room_id);
                }
            }
            RoomStep::Due => {
                if let Some(now_ms) = presence_now_ms() {
                    tick(&app, room_id, now_ms);
                }
            }
        }
    }
}

/// `room_id`'s due presence and typing work at `now_ms`: the renewal, and
/// the authority cache's size (P2.1), follow the Space's size as it stands
/// now.
pub(super) fn mirror_changed(app: &Arc<HubApp>, room_id: RoomId, mirror: bool) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let can_sign = app
        .scoped_rooms()
        .local_account_id()
        .ok()
        .is_some_and(|account| {
            governance::state(app, room_id).is_ok_and(|state| state.is_member(account))
        });
    app.scoped_room_runtime
        .space_presence()
        .set_mirror(room_id, mirror, now_ms, can_sign)
        .apply(app);
}

/// `room_id`'s Space-waker hint changed (#170): mirrors are wakers
/// automatically, so the hint is the union of the mirror and opt-in sets.
pub(super) fn waker_changed(app: &Arc<HubApp>, room_id: RoomId, waker: bool) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let can_sign = app
        .scoped_rooms()
        .local_account_id()
        .ok()
        .is_some_and(|account| {
            governance::state(app, room_id).is_ok_and(|state| state.is_member(account))
        });
    app.scoped_room_runtime
        .space_presence()
        .set_waker(room_id, waker, now_ms, can_sign)
        .apply(app);
    // The consent setter signals its batch and the waker task is already
    // running when it refreshes this hint. Neither needs a member sweep.
}

pub(super) fn tick(app: &Arc<HubApp>, room_id: RoomId, now_ms: u64) {
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::Presence);
    let runtime = &app.scoped_room_runtime;
    if let Ok(state) = governance::state(app, room_id) {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _walk_timer = super::metrics::Timer::start(super::metrics::Phase::PresenceMemberWalk);
        let members = state.members().count();
        #[cfg(any(test, feature = "swarm-hooks"))]
        drop(_walk_timer);
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_presence_members(members);
        runtime.space_presence().note_members(room_id, members);
        runtime.authority_cache().note_members(room_id, members);
    }
    runtime.member_profiles().expire_idle_word_index(room_id);
    runtime
        .governances()
        .release_digest_scratch(room_id, now_ms);
    if runtime.space_presence().load_retry_due(room_id, now_ms) {
        load_last_seen(app, room_id);
    }
    if let Ok(topic) = derive_room_scope_id(&authoring::space_scope(room_id)) {
        let peers = space_readers(app, room_id, &topic);
        runtime
            .space_presence()
            .tick(room_id, topic, &peers, now_ms)
            .apply(app);
    }
    typing::tick(app, room_id, now_ms);
}

/// The peers whose live sessions in `room_id` read `topic`: the gossip
/// tree's neighbours.
fn space_readers(app: &HubApp, room_id: RoomId, topic: &RoomScopeId) -> BTreeSet<AccountId> {
    app.scoped_room_runtime
        .voice_presence()
        .session_queues(room_id, topic, None, None)
        .into_iter()
        .map(|(peer, _)| peer)
        .collect()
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
        .session_queues(room_id, topic, None, None)
        .into_iter()
        .map(|(peer, queue)| (peer, queue.downgrade()))
        .collect()
}

/// SW-16: the store opened its database again in place after an I/O error,
/// losing the last seen and tombstones not on disk yet: every book stores
/// again what it holds
/// ([`ScopedSpacePresence::store_reopened`]).
pub(super) fn store_reopened(app: &HubApp) {
    app.scoped_room_runtime
        .space_presence()
        .store_reopened()
        .apply(app);
}

/// Reads `room_id`'s stored last seen into its book once per book -- as its
/// first session registers, or as its presence is first asked for -- after
/// pruning every row past the retention, and drops the rows of accounts that
/// are no members any more. A read that fails leaves the book without them
/// until a later call, or the Space's task, reads them again, no sooner than
/// [`LOAD_RETRY_MS`] after.
fn load_last_seen(app: &Arc<HubApp>, room_id: RoomId) {
    load_last_seen_with(app, room_id, |store| store.room_scoped_last_seen(room_id));
}

/// [`load_last_seen`], the rows read with `read`.
pub(super) fn load_last_seen_with(
    app: &Arc<HubApp>,
    room_id: RoomId,
    read: impl FnOnce(&Store) -> Result<Vec<RoomScopedLastSeen>, RoomScopedLastSeenError>,
) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let presence = app.scoped_room_runtime.space_presence();
    if !presence.begin_load(room_id, now_ms) {
        return;
    }
    if let Err(error) = app.store().prune_room_scoped_last_seen(now_ms) {
        tracing::debug!(?error, "scoped space presence: pruning last seen failed");
    }
    match read(app.store()) {
        Ok(rows) => presence.load(room_id, rows, now_ms).apply(app),
        Err(error) => {
            tracing::debug!(
                room = ?room_id,
                ?error,
                "scoped space presence: reading last seen failed; it is read again later"
            );
            presence.load_failed(room_id, now_ms);
        }
    }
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
            if presence.revoke_ineligible_wakers(room_id, &state) {
                app.sibling_wake.member_waker_changed(room_id);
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
            if presence.count_verified(room_id, &state)
                && let Ok(local) = runtime.local_account_id(app.store())
            {
                let _ = app.publish_state_invalidation(
                    local,
                    [StateInvalidationScope::SpacePresence { room_id }],
                );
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
    unsigned.is_fresh_at(now_ms) && now_ms < clamped_ms.saturating_add(unsigned.expiry_ms())
}

/// Whether `state` carries its author device's signature, by the device's
/// key in its account's current manifest.
fn current_member_device(
    app: &Arc<HubApp>,
    unsigned: &PresenceStateUnsigned,
) -> Option<hub_core::manifest::ActiveDeviceEntry> {
    let authority = app
        .scoped_rooms()
        .resolve_authority(unsigned.room_id, unsigned.account_id)
        .ok()?;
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
        .cloned()
}

/// A reduced stored row carries no signature: it is trusted only while the
/// device it names is still active in the author's current manifest.
fn member_device_is_active(app: &Arc<HubApp>, unsigned: &PresenceStateUnsigned) -> bool {
    current_member_device(app, unsigned).is_some()
}

fn signed_by_member_device(app: &Arc<HubApp>, state: &SignedPresenceState) -> bool {
    current_member_device(app, &state.unsigned).is_some_and(|entry| {
        hub_crypto::verify_presence_state_signature(entry.signing_public_key, state).is_ok()
    })
}

/// A fresh random seed for a Space's gossip tree.
fn gossip_seed() -> u64 {
    let mut bytes = [0_u8; 8];
    if let Err(error) = OsEntropy.fill(&mut bytes) {
        tracing::debug!(
            ?error,
            "scoped space presence: no entropy for the gossip seed"
        );
    }
    u64::from_le_bytes(bytes)
}

/// `states`, sorted by account and device, cut to one page of whole
/// accounts: at most [`PRESENCE_SNAPSHOT_PAGE_STATES`] states and
/// [`PRESENCE_ANSWER_PAGE_BYTES`] encoded, and the account the next page
/// starts after, when any remain. An account alone past the bytes is a page
/// of its own, cut only at the most states a page may have.
fn page_of(mut states: Vec<SignedPresenceState>) -> (Vec<SignedPresenceState>, Option<AccountId>) {
    let mut bytes = 0;
    // The states of the accounts that fit whole so far.
    let mut whole = 0;
    let mut cut = None;
    for (index, state) in states.iter().enumerate() {
        if index > 0 && states[index - 1].unsigned.account_id != state.unsigned.account_id {
            whole = index;
        }
        bytes +=
            encode_canonical_body(state).map_or(SIGNED_PRESENCE_STATE_BYTES, |body| body.len());
        let full = index == PRESENCE_SNAPSHOT_PAGE_STATES;
        if full || (bytes > PRESENCE_ANSWER_PAGE_BYTES && whole > 0) {
            cut = Some(if whole > 0 { whole } else { index });
            break;
        }
    }
    let Some(cut) = cut else {
        return (states, None);
    };
    states.truncate(cut);
    let next = states.last().map(|state| state.unsigned.account_id);
    (states, next)
}

/// Queues one page of an answer on `topic`, `states`, and the end naming
/// `next` as one unit ([`WriterQueue::enqueue_answer`]); whether it was
/// queued.
fn queue_answer(
    queue: &WriterQueue,
    topic: RoomScopeId,
    states: &[SignedPresenceState],
    next: Option<AccountId>,
) -> Result<bool, ScopedSyncError> {
    let mut page = presence_frames(topic, states);
    page.push(presence_frame(RoomScopedFrameKind::PresenceRequestEnd {
        topic,
        next,
    }));
    queue.enqueue_answer(page)
}

/// Queues `frames` on `queue` on the live class, while its session runs.
fn send_frames(queue: &WeakWriterQueue, frames: &[RoomScopedFrame]) {
    let Some(queue) = queue.upgrade() else {
        return;
    };
    for frame in frames {
        if let Err(error) = queue.enqueue_live(frame.clone()) {
            tracing::debug!(?error, "scoped space presence: a frame did not encode");
        }
    }
}

/// CLK-A11: whether this device's own state signed at `at_ms` lies beyond the allowed skew ahead
/// of `now_ms`: signed on a clock since set back. Peers refuse it, so it is renewed at once.
pub(super) fn own_state_ahead(now_ms: u64, at_ms: u64) -> bool {
    at_ms > now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
}

/// The time of this device's next ephemeral state (presence, typing, voice) after its last one,
/// signed at `last_ms`: `now_ms`, or just after `last_ms` when that is later -- unless `last_ms`
/// was signed on a clock since set back ([`own_state_ahead`]), when it is `now_ms`, so one state
/// signed on a wrong clock never keeps the next ones in the future (CLK-A11). Within one
/// incarnation or join a state supersedes by sequence, not time.
pub(super) fn next_own_stamp(now_ms: u64, last_ms: u64) -> u64 {
    if own_state_ahead(now_ms, last_ms) {
        now_ms
    } else {
        now_ms.max(last_ms.saturating_add(1))
    }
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
/// order, one state per device, at most [`PRESENCE_SNAPSHOT_PAGE_STATES`] in
/// all and [`ROOM_SCOPED_SESSION_PRESENCE_STATES`] per frame.
pub(super) fn presence_frames(
    topic: RoomScopeId,
    states: &[SignedPresenceState],
) -> Vec<RoomScopedFrame> {
    let mut states = states.to_vec();
    states.sort_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states.dedup_by_key(|state| (state.unsigned.account_id, state.unsigned.device_id));
    states.truncate(PRESENCE_SNAPSHOT_PAGE_STATES);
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

/// The Spaces that may carry this device's activity (see
/// [`ScopedRoomUseCases::set_activity`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedActivityAudience {
    /// Every Space this device shares presence with.
    Everyone,
    /// Only these Spaces.
    Rooms(BTreeSet<RoomId>),
    /// Only these Spaces, because every member is a friend: a Space whose
    /// membership changes, or whose presence a non-friend asks for, leaves
    /// the list at once (the audience is checked when it is used, not only
    /// when it was computed).
    Friends(BTreeSet<RoomId>),
}

/// Privacy-filtered read-side evidence for a current accepted contact. No stored/wire carrier.
#[derive(Clone, Debug)]
pub struct ScopedContactPresence {
    pub account_id: AccountId,
    pub online: bool,
    pub hidden: bool,
    pub visibility_known: bool,
    pub last_seen_ms: Option<u64>,
    /// What the contact is doing now, from the same signed Space evidence
    /// (owner-approved 2026-11-30); a hidden or offline contact never has one.
    pub activity: Option<PresenceActivity>,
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
                        unsigned: last.unsigned(),
                        proof: room.last_seen_proof.get(&peer).cloned(),
                        last_seen_ms: (!is_tombstone(last)).then_some(last.last_seen_ms),
                        online: room.session_online(peer, now_ms),
                        activity: None,
                    });
                }
                for (_, held) in room.held.range(device_range(peer)) {
                    if now_ms < held.expires_at_ms() {
                        evidence.push(ContactPresenceEvidence {
                            unsigned: held.state.unsigned.clone(),
                            proof: Some(held.state.clone()),
                            last_seen_ms: None,
                            online: held.is_online(now_ms),
                            activity: held.state.unsigned.displayed_activity().cloned(),
                        });
                    }
                }
            }
        }
        // A session ending on peer-key retirement leaves held presence until expiry. Revalidate each
        // signed candidate against the current resolved manifest instead of treating that cache as authority.
        evidence.retain(|candidate| match &candidate.proof {
            Some(state) => signed_by_member_device(&self.app, state),
            None => member_device_is_active(&self.app, &candidate.unsigned),
        });
        let blocked = super::blocks::blocked_accounts(&self.app);
        let (visible_online, hidden_accounts, known, seen, activities) =
            contact_evidence_sets(&evidence);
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
                        &activities,
                        &blocked,
                    )
                })
                .collect(),
            partial,
        ))
    }
}

#[derive(Clone)]
struct ContactPresenceEvidence {
    unsigned: PresenceStateUnsigned,
    /// The signed state behind a held observation, when this device still
    /// has one; a loaded reduced row has none and is checked by its active
    /// device identity instead.
    proof: Option<SignedPresenceState>,
    last_seen_ms: Option<u64>,
    online: bool,
    activity: Option<PresenceActivity>,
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
    BTreeMap<AccountId, (u64, PresenceActivity)>,
);

fn contact_evidence_sets(evidence: &[ContactPresenceEvidence]) -> ContactEvidenceSets {
    let mut devices = BTreeMap::<(AccountId, DeviceId, u32), Vec<&ContactPresenceEvidence>>::new();
    for candidate in evidence {
        let state = &candidate.unsigned;
        devices
            .entry((state.account_id, state.device_id, state.device_generation))
            .or_default()
            .push(candidate);
    }
    let mut online = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut known = BTreeSet::new();
    let mut seen = BTreeMap::<AccountId, u64>::new();
    let mut activities = BTreeMap::<AccountId, (u64, PresenceActivity)>::new();
    for ((peer, _, _), candidates) in devices {
        let barriers: Vec<_> = candidates
            .iter()
            .filter(|candidate| candidate.unsigned.flags.contains(PresenceFlags::HIDDEN))
            .collect();
        let mut visible = false;
        // One device may report through several Spaces. Resolve its latest
        // shared activity before comparing it with other devices.
        let mut latest: Option<(u64, &PresenceActivity)> = None;
        for candidate in &candidates {
            let state = &candidate.unsigned;
            if state.flags.contains(PresenceFlags::HIDDEN)
                || !barriers
                    .iter()
                    .all(|hidden| contact_supersedes_hidden(state, &hidden.unsigned))
            {
                continue;
            }
            visible = true;
            known.insert(peer);
            if candidate.online {
                online.insert(peer);
                if let Some(activity) = &candidate.activity
                    && latest.is_none_or(|(at, _)| state.created_at_ms > at)
                {
                    latest = Some((state.created_at_ms, activity));
                }
            }
            if let Some(at) = candidate.last_seen_ms {
                seen.entry(peer)
                    .and_modify(|last| *last = (*last).max(at))
                    .or_insert(at);
            }
        }
        if let Some((at, activity)) = latest
            && activities.get(&peer).is_none_or(|(other_at, other)| {
                activity_order(activity, at) > activity_order(other, *other_at)
            })
        {
            activities.insert(peer, (at, activity.clone()));
        }
        if !visible && !barriers.is_empty() {
            hidden.insert(peer);
        }
    }
    (online, hidden, known, seen, activities)
}

#[allow(clippy::too_many_arguments)]
fn contact_visibility_row(
    peer: AccountId,
    partial: bool,
    online: &BTreeSet<AccountId>,
    hidden: &BTreeSet<AccountId>,
    known: &BTreeSet<AccountId>,
    seen: &BTreeMap<AccountId, u64>,
    activities: &BTreeMap<AccountId, (u64, PresenceActivity)>,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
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
        activity: (online && !hidden)
            .then(|| activities.get(&peer).map(|(_, activity)| activity.clone()))
            .flatten(),
    }
}

/// Test-only: how many held states' expiries this thread read since the
/// last call, for a sibling module's walk counts.
#[cfg(test)]
pub(super) fn take_expiry_reads_for_test() -> usize {
    tests::EXPIRY_READS.with(|reads| reads.replace(0))
}

#[cfg(test)]
mod tests {
    //! The book on its own, fed states that passed validation (plan slice
    //! S44e, P-PRESENCE-SCALE D1): what it holds, shows, stores, answers,
    //! hands its gossip tree and publishes, by the times it is handed.
    //! `space_presence_tests` drives it over real sessions.

    use hub_core::wire::Ed25519Signature;

    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    /// How long a state of the shortest renewal lives.
    const EXPIRY_MS: u64 = PRESENCE_RENEWAL_MIN_MS * 5 / 2;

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
    /// passed it: the book never checks a signature itself. It renews every
    /// minute, the shortest renewal.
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
                ext: PresenceStateExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([1; 64]),
        }
    }

    #[test]
    fn registration_003_remote_waker_changes_exclude_renewals_and_regular_presence() {
        let presence = ScopedSpacePresence::default();
        let mut waker = state(5, 1, 1, 1, PresenceFlags::NONE, NOW);
        waker.unsigned.ext.waker = Some(());
        let regular = state(6, 1, 1, 1, PresenceFlags::NONE, NOW);
        let first = presence.admit(room(), vec![waker.clone(), regular], Vec::new(), NOW);
        assert_eq!(
            first.wakers_changed,
            BTreeMap::from([(room(), BTreeSet::from([account(5)]))])
        );

        waker.unsigned.sequence += 1;
        waker.unsigned.created_at_ms += 1;
        let renewal = presence.admit(room(), vec![waker.clone()], Vec::new(), NOW + 1);
        assert!(renewal.wakers_changed.is_empty());

        waker.unsigned.sequence += 1;
        waker.unsigned.created_at_ms += 1;
        waker.unsigned.ext.waker = None;
        let withdrawn = presence.admit(room(), vec![waker], Vec::new(), NOW + 2);
        assert_eq!(withdrawn.wakers_changed, first.wakers_changed);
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

    fn activity(label: &str) -> PresenceActivity {
        PresenceActivity {
            kind: PresenceActivity::PLAYING,
            label: hub_core::bounded::BoundedString::new(label.to_owned()).unwrap(),
            started_at_ms: Some(NOW),
        }
    }

    #[test]
    fn registration_003_review_eligible_arrivals_visit_a_constant_number_per_drain() {
        let measure = |count| {
            let presence = ScopedSpacePresence::default();
            let _ = take_expiry_reads_for_test();
            for device in 1..=count {
                let mut arriving = state(device, device, 1, 1, PresenceFlags::NONE, NOW);
                arriving.unsigned.ext.waker = Some(());
                presence.admit(room(), vec![arriving], Vec::new(), NOW);
                let first = presence.next_waker(room(), None, NOW, false).unwrap();
                if device > 1 {
                    assert!(
                        presence
                            .next_waker(room(), Some(first.order), NOW, false)
                            .is_some()
                    );
                }
            }
            take_expiry_reads_for_test()
        };
        assert!(measure(100) <= 2 * measure(50) + 5);
    }

    #[test]
    fn space_activity_tracks_live_devices_and_invalidates_only_visible_changes() {
        let mut book = RoomBook::default();
        let game = activity("Game");
        let music = PresenceActivity {
            kind: PresenceActivity::LISTENING,
            ..activity("Song")
        };
        let editor = PresenceActivity {
            kind: PresenceActivity::USING,
            ..activity("Editor")
        };
        let mut update = |device,
                          sequence,
                          at,
                          value: Option<&PresenceActivity>,
                          changed,
                          expected: &PresenceActivity| {
            let mut report = state(1, device, 1, sequence, PresenceFlags::NONE, at);
            report.unsigned.ext.activity = value.cloned();
            let mut change = RoomChange::default();
            assert!(book.admit(report, at, &mut change, true).is_some());
            assert_eq!(change.changed, changed);
            assert_eq!(book.activity_of(account(1), at).as_ref(), Some(expected));
        };
        update(1, 1, NOW, Some(&editor), true, &editor);
        update(1, 2, NOW + 1, Some(&game), true, &game);
        update(1, 3, NOW + 2, Some(&game), false, &game);
        update(2, 1, NOW + 3, Some(&music), false, &game);
        update(3, 1, NOW + 4, Some(&editor), false, &game);
        update(1, 4, NOW + 5, None, true, &music);

        let mut change = RoomChange::default();
        book.expire(NOW + 3 + EXPIRY_MS, &mut change);
        assert!(change.changed);
        assert_eq!(
            book.activity_of(account(1), NOW + 3 + EXPIRY_MS),
            Some(editor)
        );
    }

    #[test]
    fn contact_activity_uses_the_latest_shared_report_per_device_before_ranking() {
        let evidence = |device, tick: u8, kind, label| {
            let at = NOW + u64::from(tick);
            let mut report = state(1, device, 1, 1, PresenceFlags::NONE, at);
            report.unsigned.room_id = RoomId::from_bytes([tick; 32]);
            let value = PresenceActivity {
                kind,
                ..activity(label)
            };
            report.unsigned.ext.activity = Some(value.clone());
            ContactPresenceEvidence {
                unsigned: report.unsigned,
                proof: None,
                last_seen_ms: None,
                online: true,
                activity: Some(value),
            }
        };
        let mut reports = vec![
            evidence(3, 3, PresenceActivity::USING, "Editor"),
            evidence(2, 2, PresenceActivity::LISTENING, "Song"),
            evidence(1, 1, PresenceActivity::PLAYING, "Game"),
        ];
        let pick = |reports: &[ContactPresenceEvidence]| {
            contact_evidence_sets(reports)
                .4
                .remove(&account(1))
                .map(|(_, value)| value)
        };
        assert_eq!(pick(&reports), Some(activity("Game")));
        reports.push(evidence(1, 4, PresenceActivity::USING, "Art"));
        reports.reverse();
        assert_eq!(pick(&reports).unwrap().kind, PresenceActivity::LISTENING);
        reports.retain(|report| {
            report.unsigned.device_id != DeviceId::from_bytes([2; DeviceId::BYTE_LEN])
        });
        assert_eq!(pick(&reports).unwrap().label.as_str(), "Art");
    }

    #[test]
    fn activity_rides_only_an_online_visible_state_of_an_allowed_room() {
        let presence = ScopedSpacePresence::default();
        let mut played = state(0x11, 1, 1, 1, PresenceFlags::NONE, NOW);
        played.unsigned.ext.activity = Some(activity("Counter-Strike 2"));
        presence.admit(room(), vec![played], Vec::new(), NOW);

        let rows = presence.members_shown(room(), &[account(0x11)], account(0xEE), NOW);
        assert_eq!(
            rows[0].3.as_ref().unwrap().label.as_str(),
            "Counter-Strike 2"
        );

        // The same state does not show once it has expired.
        let rows =
            presence.members_shown(room(), &[account(0x11)], account(0xEE), NOW + EXPIRY_MS + 1);
        assert!(rows[0].3.is_none());

        // A hidden state never carries activity.
        let presence = ScopedSpacePresence::default();
        let mut hidden = state(
            0x12,
            1,
            1,
            1,
            PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
            NOW,
        );
        hidden.unsigned.ext.activity = Some(activity("Secret app"));
        presence.admit(room(), vec![hidden], Vec::new(), NOW);
        let rows = presence.members_shown(room(), &[account(0x12)], account(0xEE), NOW);
        assert!(rows[0].3.is_none());
    }

    #[test]
    fn activity_is_shared_only_in_allowed_rooms_and_never_while_hidden() {
        let presence = ScopedSpacePresence::default();
        let mut book = presence.state();
        book.activity = Some(activity("Visual Studio Code"));
        book.activity_rooms = ActivityRooms::Only(BTreeSet::from([room()]));
        assert_eq!(
            activity_for(&book.activity, &book.activity_rooms, room())
                .unwrap()
                .label
                .as_str(),
            "Visual Studio Code"
        );
        assert!(
            activity_for(
                &book.activity,
                &book.activity_rooms,
                RoomId::from_bytes([8; RoomId::BYTE_LEN])
            )
            .is_none()
        );

        book.sharing = Sharing::Hidden { since_ms: NOW };
        assert!(book.activity_for(room()).is_none());
    }

    /// The peers no live session reads the Space topic of.
    fn nobody() -> BTreeSet<AccountId> {
        BTreeSet::new()
    }

    /// The gossip frames `effects` sends to `peer`.
    fn frames_to(effects: &Effects, peer: AccountId) -> Vec<RoomScopedFrameKind> {
        effects
            .to_peers
            .iter()
            .filter(|(room_id, to, _)| *room_id == room() && *to == peer)
            .map(|(_, _, frame)| frame.kind.clone())
            .collect()
    }

    thread_local! {
        /// How many held states' expiries this thread read.
        pub(super) static EXPIRY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// review R3-C-01: with 5,000 member devices held, finding the next
    /// deadline and expiring nothing due read no held state, and an expiry
    /// reads only the due ones; the deadline still follows the book.
    #[test]
    fn deadlines_come_from_the_index_not_a_walk_of_every_held_state() {
        let presence = ScopedSpacePresence::default();
        for account_byte in 1..=250_u8 {
            let states = (1..=20_u8)
                .map(|device| {
                    let created = NOW - u64::from(account_byte) * 100 - u64::from(device);
                    state(
                        account_byte,
                        device,
                        device,
                        1,
                        PresenceFlags::NONE,
                        created,
                    )
                })
                .collect();
            presence.admit(room(), states, Vec::new(), NOW);
        }
        let brute_min = |presence: &ScopedSpacePresence| {
            let book = presence.state();
            let room = &book.rooms[&room()];
            assert_eq!(room.expiries.len(), room.held.len());
            room.held.values().map(HeldPresence::expires_at_ms).min()
        };
        assert_eq!(presence.state().rooms[&room()].held.len(), 5_000);
        let soonest = brute_min(&presence).unwrap();

        EXPIRY_READS.with(|reads| reads.set(0));
        let due = presence.next_due_ms(room(), NOW);
        {
            let mut book = presence.state();
            let room = book.rooms.get_mut(&room()).unwrap();
            room.expire(soonest - 1, &mut RoomChange::default());
        }
        assert_eq!(
            EXPIRY_READS.with(std::cell::Cell::get),
            0,
            "no held state read"
        );
        assert!(due.is_some_and(|due| due <= soonest));

        // The soonest is account 250's device 20; expiring it reads only it.
        {
            let mut book = presence.state();
            let room = book.rooms.get_mut(&room()).unwrap();
            room.expire(soonest, &mut RoomChange::default());
            assert_eq!(room.held.len(), 4_999);
            assert_eq!(room.floors.len(), 1);
        }
        // The expired account's own devices are reread to show it; never the book.
        assert!(EXPIRY_READS.with(std::cell::Cell::get) <= 20 * 8);
        let next = brute_min(&presence).unwrap();
        assert!(next > soonest);
        let book = presence.state();
        let room = &book.rooms[&room()];
        assert_eq!(room.expiries.first().map(|(at, _)| *at), Some(next));
    }

    #[test]
    fn p8_online_counter_tracks_accounts_blocks_expiry_and_removal() {
        let room_id = room();
        let presence = ScopedSpacePresence::default();
        presence.admit(
            room_id,
            vec![
                state(1, 1, 1, 1, PresenceFlags::NONE, NOW),
                state(1, 2, 2, 1, PresenceFlags::NONE, NOW + 10_000),
                state(2, 3, 3, 1, PresenceFlags::NONE, NOW + 10_000),
            ],
            Vec::new(),
            NOW + 10_000,
        );
        {
            let mut book = presence.state();
            let room = book.rooms.get_mut(&room_id).unwrap();
            assert_eq!(room.online_count.len(), 2);
            assert_eq!(
                room.online_count.visible(),
                0,
                "unknown blocks defer presence"
            );
            room.online_count
                .blocked(Arc::new(BTreeSet::from([account(1)]).into()));
            assert_eq!(room.online_count.visible(), 1);
            room.online_count.blocked(Arc::new(BTreeSet::new().into()));
            assert_eq!(room.online_count.visible(), 2);
        }
        presence.admit(
            room_id,
            vec![state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 20_000)],
            Vec::new(),
            NOW + 20_000,
        );
        let mut book = presence.state();
        let room = book.rooms.get_mut(&room_id).unwrap();
        assert_eq!(
            room.online_count.len(),
            2,
            "the other device keeps the account online"
        );
        room.settle_count(NOW + 10_000 + EXPIRY_MS);
        assert_eq!(room.online_count.visible(), 0);
        assert_eq!(room.online_count.len(), 0);
        assert!(room.online_count.expired(u64::MAX).is_none());
        drop(book);
        presence.admit(
            room_id,
            vec![state(
                2,
                3,
                3,
                2,
                PresenceFlags::NONE,
                NOW + EXPIRY_MS + 20_000,
            )],
            Vec::new(),
            NOW + EXPIRY_MS + 20_000,
        );
        let mut book = presence.state();
        let room = book.rooms.get_mut(&room_id).unwrap();
        assert_eq!(room.online_count.visible(), 1);
        room.drop_accounts(&BTreeSet::from([account(2)]), &mut RoomChange::default());
        assert_eq!(room.online_count.visible(), 0);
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
        let effects = presence.admit(room(), both, Vec::new(), NOW + 10_000);
        assert!(
            effects.publish.contains(&room()),
            "the account turned online"
        );
        assert_eq!(
            shown(&presence, alice, NOW + 10_000),
            (true, Some(NOW + 10_000))
        );

        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 20_000);
        let effects = presence.admit(room(), vec![offline], Vec::new(), NOW + 20_000);
        assert!(
            effects.persist.is_empty(),
            "still online through its other device"
        );
        assert_eq!(
            shown(&presence, alice, NOW + 20_000),
            (true, Some(NOW + 20_000))
        );

        let expiry = NOW + 10_000 + EXPIRY_MS;
        let effects = presence.tick(room(), topic(), &nobody(), expiry - 1);
        assert!(effects.persist.is_empty());
        let effects = presence.tick(room(), topic(), &nobody(), expiry);
        assert_eq!(shown(&presence, alice, expiry), (false, Some(NOW + 20_000)));
        let stored: Vec<u64> = effects.persist.iter().map(|row| row.last_seen_ms).collect();
        assert_eq!(stored, vec![NOW + 20_000]);
        assert!(
            effects.publish.contains(&room()),
            "the account turned offline"
        );
    }

    /// P-PRESENCE-SCALE D1: a state lives two and a half of the renewals
    /// its sender names, so a member of a large Space renewing every ten
    /// minutes stays online between renewals.
    #[test]
    fn a_state_lives_for_its_sender_s_renewal() {
        let presence = ScopedSpacePresence::default();
        let mut slow = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        slow.unsigned.ext.renewal_ms = Some(PRESENCE_RENEWAL_MAX_MS);
        presence.admit(room(), vec![slow], Vec::new(), NOW);
        let expiry = NOW + PRESENCE_RENEWAL_MAX_MS * 5 / 2;
        presence.tick(room(), topic(), &nobody(), expiry - 1);
        assert!(shown(&presence, account(1), expiry - 1).0);
        presence.tick(room(), topic(), &nobody(), expiry);
        assert!(!shown(&presence, account(1), expiry).0);
    }

    /// Owner rule (batch 16, item 11): a live session means online unless
    /// its account chose to hide or went offline. A member whose state
    /// expires while its session runs stays online, and counts, until the
    /// session ends; a session again, with no new state yet, shows it online
    /// again; a hiding state ends that at once. A peer the book has no
    /// evidence of is not shown online by its session alone.
    #[test]
    fn a_live_session_keeps_a_member_online_past_its_state_s_expiry() {
        let presence = ScopedSpacePresence::default();
        let alice = account(1);
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), vec![online], Vec::new(), NOW);
        let mut effects = Effects::default();
        presence.session_started(room(), alice, NOW + 1, &mut effects);
        let expiry = NOW + EXPIRY_MS;
        let effects = presence.tick(room(), topic(), &nobody(), expiry);
        assert!(
            effects.persist.is_empty(),
            "still online through its session"
        );
        assert_eq!(shown(&presence, alice, expiry), (true, Some(NOW)));
        assert!(presence.state().rooms[&room()].online_count.contains(alice));

        // The sweep at the expiry published; the end comes an invalidation interval later, so it
        // publishes at once instead of leaving it to the task.
        let ended = expiry + INVALIDATION_INTERVAL_MS;
        let effects = presence.session_ended(room(), alice, None, ended);
        assert!(
            effects.publish.contains(&room()),
            "the account turned offline"
        );
        let stored: Vec<u64> = effects.persist.iter().map(|row| row.last_seen_ms).collect();
        assert_eq!(stored, vec![NOW]);
        assert_eq!(shown(&presence, alice, ended), (false, Some(NOW)));
        assert!(!presence.state().rooms[&room()].online_count.contains(alice));

        let mut effects = Effects::default();
        presence.session_started(room(), alice, expiry + 2_000, &mut effects);
        assert!(
            effects.publish.contains(&room()),
            "the account turned online"
        );
        assert_eq!(shown(&presence, alice, expiry + 2_000), (true, Some(NOW)));
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 2, flags, expiry + 3_000);
        presence.admit(room(), vec![hidden], Vec::new(), expiry + 3_000);
        assert_eq!(shown(&presence, alice, expiry + 3_000), (false, None));

        let bob = account(2);
        presence.session_started(room(), bob, expiry + 4_000, &mut Effects::default());
        assert_eq!(shown(&presence, bob, expiry + 4_000), (false, None));
    }

    /// P-PRESENCE-SCALE D1: this device renews its state once a minute up to
    /// a hundred members, and less often as its Space grows, up to every ten
    /// minutes.
    #[test]
    fn renewal_follows_the_space_size() {
        let presence = ScopedSpacePresence::default();
        let renewal = |members: usize| {
            presence.note_members(room(), members);
            presence.state().rooms[&room()].renewal_ms()
        };
        presence.admit(room(), Vec::new(), Vec::new(), NOW);
        assert_eq!(renewal(1), PRESENCE_RENEWAL_MIN_MS);
        assert_eq!(renewal(100), PRESENCE_RENEWAL_MIN_MS);
        assert_eq!(renewal(500), 300_000);
        assert_eq!(renewal(5_000), PRESENCE_RENEWAL_MAX_MS);
        assert_eq!(
            presence.state().rooms[&room()].expiry_ms(),
            PRESENCE_RENEWAL_MAX_MS * 5 / 2
        );
    }

    /// Test round 1, T33: an account turning online is named, so what the
    /// local account still owes it goes at once; another device of an
    /// account already online, or a device going offline, names nobody.
    #[test]
    fn an_account_turning_online_is_named_for_a_prompt_retry() {
        let presence = ScopedSpacePresence::default();
        let first = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), vec![first], Vec::new(), NOW);
        assert_eq!(effects.came_online, BTreeSet::from([account(1)]));

        let second = state(1, 2, 2, 1, PresenceFlags::NONE, NOW + 1_000);
        let effects = presence.admit(room(), vec![second], Vec::new(), NOW + 1_000);
        assert!(effects.came_online.is_empty(), "already online");

        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 2_000);
        let effects = presence.admit(room(), vec![offline], Vec::new(), NOW + 2_000);
        assert!(effects.came_online.is_empty(), "going offline");
    }

    /// Gate 72 (`r01-d1`/m00447): an uploading device coming back while
    /// another device of its account is online names the account as a
    /// holder, so a download waiting for its file goes at once; a renewal
    /// of a device online already, or a device going offline, names nobody.
    #[test]
    fn a_device_coming_online_beside_an_online_sibling_is_named_a_holder() {
        let presence = ScopedSpacePresence::default();
        let first = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), vec![first], Vec::new(), NOW);
        assert_eq!(effects.holders, BTreeSet::from([account(1)]));

        let uploader = state(1, 2, 2, 1, PresenceFlags::NONE, NOW + 1_000);
        let effects = presence.admit(room(), vec![uploader], Vec::new(), NOW + 1_000);
        assert!(effects.came_online.is_empty(), "the account was online");
        assert_eq!(effects.holders, BTreeSet::from([account(1)]));

        let renewal = state(1, 2, 2, 2, PresenceFlags::NONE, NOW + 2_000);
        let effects = presence.admit(room(), vec![renewal], Vec::new(), NOW + 2_000);
        assert!(effects.holders.is_empty(), "a renewal");

        let offline = state(1, 2, 2, 3, PresenceFlags::OFFLINE, NOW + 3_000);
        let effects = presence.admit(room(), vec![offline], Vec::new(), NOW + 3_000);
        assert!(effects.holders.is_empty(), "going offline");

        let back = state(1, 2, 3, 1, PresenceFlags::NONE, NOW + 4_000);
        let effects = presence.admit(room(), vec![back], Vec::new(), NOW + 4_000);
        assert!(
            effects.came_online.is_empty(),
            "device 1 kept the account online"
        );
        assert_eq!(effects.holders, BTreeSet::from([account(1)]));
    }

    /// A device whose process ended without an `OFFLINE` state -- a crash, a
    /// kill -- and restarts before its last state expires returns under a
    /// new incarnation: its account is named a holder and as come online,
    /// though the replaced state still reads online. A renewal of the same
    /// incarnation names nobody.
    #[test]
    fn a_device_restarting_before_its_state_expires_is_named_as_it_returns() {
        let presence = ScopedSpacePresence::default();
        let crashed = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), vec![crashed], Vec::new(), NOW);
        let renewal = state(1, 1, 1, 2, PresenceFlags::NONE, NOW + 1_000);
        let effects = presence.admit(room(), vec![renewal], Vec::new(), NOW + 1_000);
        assert!(effects.holders.is_empty(), "a renewal");
        assert!(effects.came_online.is_empty(), "a renewal");

        let restarted = state(1, 1, 2, 1, PresenceFlags::NONE, NOW + 2_000);
        let effects = presence.admit(room(), vec![restarted], Vec::new(), NOW + 2_000);
        assert_eq!(effects.holders, BTreeSet::from([account(1)]));
        assert_eq!(effects.came_online, BTreeSet::from([account(1)]));
    }

    /// Plan slice S44e: a state from the future counts from its receipt, so
    /// it never lives past the expiry after it arrived, and its last seen is
    /// its receipt.
    #[test]
    fn a_future_dated_state_counts_from_its_receipt() {
        let presence = ScopedSpacePresence::default();
        let ahead = state(1, 1, 1, 1, PresenceFlags::NONE, NOW + 60_000);
        presence.admit(room(), vec![ahead], Vec::new(), NOW);
        assert_eq!(presence.next_due_ms(room(), NOW), Some(NOW + EXPIRY_MS));
        presence.tick(room(), topic(), &nobody(), NOW + EXPIRY_MS);
        assert_eq!(
            shown(&presence, account(1), NOW + EXPIRY_MS),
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
        presence.admit(room(), vec![online], Vec::new(), NOW);
        let offline = state(1, 1, 1, 2, PresenceFlags::OFFLINE, NOW + 5_000);
        let effects = presence.admit(room(), vec![offline.clone()], Vec::new(), NOW + 5_000);
        assert_eq!(
            shown(&presence, alice, NOW + 5_000),
            (false, Some(NOW + 5_000))
        );
        assert_eq!(effects.persist.len(), 1);
        assert_eq!(
            effects.persist[0],
            RoomScopedLastSeen::of_state(NOW + 5_000, &offline)
        );

        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 3, flags, NOW + 6_000);
        let effects = presence.admit(room(), vec![hidden.clone()], Vec::new(), NOW + 6_000);
        let tombstone = RoomScopedLastSeen::of_state(NOW + 6_000, &hidden);
        assert!(effects.erase.is_empty(), "hiding erases nothing");
        assert_eq!(effects.persist, vec![tombstone.clone()]);
        assert_eq!(shown(&presence, alice, NOW + 6_000), (false, None));
        assert_eq!(presence.last_seen_of(room(), alice), Some(tombstone));
    }

    /// An offline state that carries an activity is refused whole (its shape
    /// forbids one), so neither the book nor the store ever holds its label.
    #[test]
    fn an_offline_state_with_an_activity_is_refused() {
        let directory = tempfile::tempdir().expect("create a data directory");
        let app = HubApp::open(Some(directory.path())).expect("open app");
        let presence = ScopedSpacePresence::default();
        let mut offline = state(1, 1, 1, 1, PresenceFlags::OFFLINE, NOW + 5_000);
        offline.unsigned.ext.activity = Some(activity("A private song"));
        let effects = presence.admit(room(), vec![offline], Vec::new(), NOW + 5_000);
        effects.apply(&app);
        assert!(
            app.store()
                .room_scoped_last_seen(room())
                .expect("read the stored last seen")
                .is_empty()
        );
        assert_eq!(shown(&presence, account(1), NOW + 5_000), (false, None));
    }

    /// B1: a tombstone keeps its signed HIDDEN state in the store, so after a
    /// restart the book still serves the hide to a cold peer asking for last
    /// seen.
    #[test]
    fn after_a_restart_a_hide_is_still_served_to_a_cold_peer() {
        let directory = tempfile::tempdir().expect("create a data directory");
        let app = HubApp::open(Some(directory.path())).expect("open app");
        let presence = ScopedSpacePresence::default();
        let hidden = state(
            1,
            1,
            1,
            3,
            PresenceFlags::OFFLINE | PresenceFlags::HIDDEN,
            NOW + 6_000,
        );
        presence
            .admit(room(), vec![hidden.clone()], Vec::new(), NOW + 6_000)
            .apply(&app);

        // A restart: a fresh book loads the stored rows.
        let restarted = ScopedSpacePresence::default();
        let rows = app
            .store()
            .room_scoped_last_seen(room())
            .expect("read the stored last seen");
        restarted.load(room(), rows, NOW + 7_000);
        let (states, _) = restarted
            .answer(room(), account(9), true, None, NOW + 7_000)
            .expect("a cold peer is answered");
        assert_eq!(states, vec![hidden], "the signed hide is served");
    }

    /// Round-1 review: only a record that writes a membership (a join, leave,
    /// kick, ban or approval) or ends the Space takes a Space out of a
    /// friends-only audience; a role, channel or setting change does not,
    /// so a governance operation no longer costs two re-signs.
    #[test]
    fn only_a_membership_change_revokes_a_friends_only_audience() {
        use hub_core::{
            bounded::BoundedVec,
            ids::RoomOperationId,
            room_scoped_governance::{GovernanceHeader, SubjectKey, SubjectWrite},
        };
        let header = |subjects: Vec<SubjectKey>| GovernanceHeader {
            writes: BoundedVec::new(
                subjects
                    .into_iter()
                    .map(|subject| SubjectWrite {
                        subject,
                        supersedes: BoundedVec::new(Vec::new()).unwrap(),
                    })
                    .collect(),
            )
            .unwrap(),
            reads: BoundedVec::new(Vec::new()).unwrap(),
            authority: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        assert!(voice_presence::header_changes_membership(&header(vec![
            SubjectKey::Member(account(4))
        ])));
        assert!(voice_presence::header_changes_membership(&header(vec![
            SubjectKey::SpaceArchived
        ])));
        let role = RoomOperationId::from_bytes([5; 32]);
        assert!(!voice_presence::header_changes_membership(&header(vec![
            SubjectKey::Role(role)
        ])));
        assert!(!voice_presence::header_changes_membership(&header(vec![
            SubjectKey::Everyone
        ])));
        assert!(!voice_presence::header_changes_membership(&header(
            Vec::new()
        )));
    }

    /// Round-2 review: since others no longer hand on this device's activity, an account
    /// that comes online gets this device's state early -- signed at once, at most once a
    /// minute -- instead of waiting for the next renewal.
    #[test]
    fn an_account_coming_online_gets_this_devices_activity_early() {
        let presence = ScopedSpacePresence::default();
        let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        presence.state().local = Some(LocalPresence {
            device: Arc::new(device),
            account_id: account(7),
            incarnation: PresenceIncarnation::from_bytes([3; 16]),
        });
        presence.session_started(room(), account(8), NOW, &mut Effects::default());
        presence
            .set_activity(
                Some(activity("Counter-Strike 2")),
                ActivityRooms::Only(BTreeSet::from([room()])),
                NOW + 1,
            )
            .unwrap();
        let newcomer = state(9, 1, 1, 1, PresenceFlags::NONE, NOW + 2);
        let effects = presence.admit(room(), vec![newcomer], Vec::new(), NOW + 2);
        assert_eq!(effects.announce.len(), 1, "signed early for the newcomer");
        assert!(effects.announce[0].1.unsigned.ext.activity.is_some());
        let another = state(10, 1, 1, 1, PresenceFlags::NONE, NOW + 3);
        let effects = presence.admit(room(), vec![another], Vec::new(), NOW + 3);
        assert!(effects.announce.is_empty(), "at most once a minute");
        let later = state(
            11,
            1,
            1,
            1,
            PresenceFlags::NONE,
            NOW + 2 + EARLY_RENEWAL_MIN_INTERVAL_MS,
        );
        let effects = presence.admit(
            room(),
            vec![later],
            Vec::new(),
            NOW + 2 + EARLY_RENEWAL_MIN_INTERVAL_MS,
        );
        assert_eq!(effects.announce.len(), 1);
    }

    /// Round-1 review of B2: a member's held state that carries its activity
    /// is never handed on in a snapshot answer, so a stranger asking a friend
    /// of that member learns no one's activity; the member's own device is
    /// the only one that answers with it, after its own audience check.
    #[test]
    fn a_snapshot_answer_hands_on_no_other_members_activity() {
        let presence = ScopedSpacePresence::default();
        let mut playing = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        playing.unsigned.ext.activity = Some(activity("Counter-Strike 2"));
        let quiet = state(2, 1, 1, 1, PresenceFlags::NONE, NOW);
        let _ = presence.admit(room(), vec![playing, quiet.clone()], Vec::new(), NOW);
        assert_eq!(
            presence.state().rooms[&room()].activity_of(account(1), NOW + 1),
            Some(activity("Counter-Strike 2")),
            "this device still shows the member's activity itself"
        );
        let (states, _) = presence
            .answer(room(), account(9), true, None, NOW + 2)
            .expect("the stranger is answered");
        assert!(
            states
                .iter()
                .all(|state| state.unsigned.ext.activity.is_none()),
            "no state answered carries an activity"
        );
        assert!(states.contains(&quiet), "states without one still go");
    }

    /// B2: a friends-only activity leaves a Space the moment a non-friend
    /// asks for its presence (or its membership changes): this device's
    /// state is signed again without it before anything is answered.
    #[test]
    fn a_friends_only_activity_is_withdrawn_before_a_stranger_is_answered() {
        let presence = ScopedSpacePresence::default();
        let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        presence.state().local = Some(LocalPresence {
            device: Arc::new(device),
            account_id: account(7),
            incarnation: PresenceIncarnation::from_bytes([3; 16]),
        });
        presence.session_started(room(), account(8), NOW, &mut Effects::default());
        presence
            .set_activity(
                Some(activity("Counter-Strike 2")),
                ActivityRooms::Friends(BTreeSet::from([room()])),
                NOW + 1,
            )
            .unwrap();
        let own_activity = |presence: &ScopedSpacePresence| {
            presence.state().rooms[&room()]
                .own
                .as_ref()
                .and_then(|own| own.unsigned.ext.activity.clone())
        };
        assert!(own_activity(&presence).is_some());
        assert!(presence.friends_room(room()));

        let effects = presence.revoke_friends_room(room(), NOW + 2);
        assert_eq!(
            effects.announce.len(),
            1,
            "the withdrawal is announced at once"
        );
        assert!(effects.announce[0].1.unsigned.ext.activity.is_none());
        assert!(own_activity(&presence).is_none());
        assert!(!presence.friends_room(room()));
        let (states, _) = presence
            .answer(room(), account(9), false, None, NOW + 3)
            .expect("the stranger is answered");
        assert!(
            states
                .iter()
                .all(|state| state.unsigned.ext.activity.is_none()),
            "no state answered carries the activity"
        );
        // An explicit Spaces list is the person's choice: no revocation.
        presence
            .set_activity(
                Some(activity("Counter-Strike 2")),
                ActivityRooms::Only(BTreeSet::from([room()])),
                NOW + 4,
            )
            .unwrap();
        assert!(
            presence
                .revoke_friends_room(room(), NOW + 5)
                .announce
                .is_empty()
        );
        assert!(own_activity(&presence).is_some());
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
        let both = vec![online.clone(), hidden.clone()];
        presence.admit(room(), both, Vec::new(), NOW + 1_000);
        let old = state(1, 2, 3, 1, PresenceFlags::OFFLINE, NOW - 3_600_000);
        assert!(!presence.wants(room(), &old.unsigned, false, NOW + 2_000));
        presence.admit(room(), Vec::new(), vec![old.clone()], NOW + 2_000);
        assert_eq!(shown(&presence, alice, NOW + 2_000), (false, None));

        let restarted = ScopedSpacePresence::default();
        let tombstone = RoomScopedLastSeen::of_state(NOW + 1_000, &hidden);
        restarted.load(room(), vec![tombstone], NOW + 2_000);
        assert!(
            !restarted.wants(room(), &online.unsigned, true, NOW + 2_000),
            "the hiding device's earlier state is a replay"
        );
        assert!(!restarted.wants(room(), &old.unsigned, false, NOW + 2_000));
        assert_eq!(shown(&restarted, alice, NOW + 2_000), (false, None));

        let other = vec![state(1, 2, 4, 1, PresenceFlags::OFFLINE, NOW + 3_000)];
        restarted.admit(room(), other, Vec::new(), NOW + 3_000);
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
        let batch = vec![hidden, offline.clone()];
        presence
            .admit(room(), batch, Vec::new(), NOW + 2_000)
            .apply(&app);
        let newer = RoomScopedLastSeen::of_state(NOW + 2_000, &offline);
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
    /// newer one's, whatever its sequence; the very state held again is
    /// named as held already, for the gossip tree.
    #[test]
    fn an_older_incarnation_does_not_supersede() {
        let presence = ScopedSpacePresence::default();
        let newer = state(1, 1, 2, 1, PresenceFlags::NONE, NOW + 5_000);
        let effects = presence.admit(room(), vec![newer.clone()], Vec::new(), NOW + 5_000);
        let newer_id = derive_presence_gossip_id(&newer).expect("the state's gossip id");
        assert_eq!(effects.taken, vec![newer_id]);
        let older = state(1, 1, 1, 9, PresenceFlags::OFFLINE, NOW);
        let later = NOW + 5_100;
        let effects = presence.admit(room(), vec![older], Vec::new(), later);
        assert!(effects.publish.is_empty() && effects.persist.is_empty());
        assert!(effects.taken.is_empty() && effects.already_held.is_empty());
        assert!(shown(&presence, account(1), NOW + 5_100).0);
        let effects = presence.admit(room(), vec![newer.clone()], Vec::new(), NOW + 5_200);
        assert!(effects.taken.is_empty());
        assert_eq!(effects.already_held, vec![newer_id]);
        let book = presence.state();
        let held = &book.rooms[&room()].held[&(account(1), newer.unsigned.device_id)];
        assert_eq!(held.state, newer);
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
        presence.admit(room(), vec![online.clone()], Vec::new(), NOW);
        let offline = vec![state(1, 1, 1, 2, PresenceFlags::OFFLINE, ahead_ms + 1)];
        let receipt_ms = NOW + 1_000;
        presence.admit(room(), offline, Vec::new(), receipt_ms);
        let expiry = receipt_ms + EXPIRY_MS;
        presence.tick(room(), topic(), &nobody(), expiry);
        assert!(!presence.holds_state_of(room(), account(1)));

        let replay_ms = expiry + 1;
        assert!(!presence.wants(room(), &online.unsigned, true, replay_ms));
        presence.admit(room(), vec![online.clone()], Vec::new(), replay_ms);
        assert!(!presence.holds_state_of(room(), account(1)));
        assert!(!shown(&presence, account(1), replay_ms).0);

        let kept_ms = ahead_ms + 1 + FLOOR_KEEP_MS;
        presence.tick(room(), topic(), &nobody(), kept_ms - 1);
        assert!(!presence.wants(room(), &online.unsigned, true, kept_ms - 1));
        presence.tick(room(), topic(), &nobody(), kept_ms);
        assert!(
            presence.wants(room(), &online.unsigned, true, kept_ms),
            "the floor goes with its keep"
        );
    }

    /// The states of every `PresencePush` `effects` sends `peer`, frame by
    /// frame.
    fn pushes_to(effects: &Effects, peer: AccountId) -> Vec<Vec<SignedPresenceState>> {
        frames_to(effects, peer)
            .into_iter()
            .filter_map(|kind| match kind {
                RoomScopedFrameKind::PresencePush { entries, .. } => Some(
                    entries
                        .into_inner()
                        .into_iter()
                        .map(|entry| entry.state)
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }

    /// P-PRESENCE-SCALE D1: states taken newly go down the Space's presence
    /// tree to every eager neighbour once, together once [`PUSH_BATCH`] has
    /// passed, and a second copy of one prunes its sender instead of going
    /// anywhere.
    #[tokio::test(start_paused = true)]
    async fn states_go_down_the_tree_once_together_and_a_second_copy_prunes_its_sender() {
        let presence = ScopedSpacePresence::default();
        let me = account(0xEE);
        let peers = BTreeSet::from([account(7), account(8)]);
        let alice = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let bob = state(2, 1, 1, 1, PresenceFlags::NONE, NOW);
        for held in [&alice, &bob] {
            let effects = presence.admit(room(), vec![held.clone()], Vec::new(), NOW);
            let input = GossipInput::Broadcast(effects.taken);
            let effects = presence.gossip(room(), topic(), me, &peers, Some(input));
            assert!(
                pushes_to(&effects, account(7)).is_empty(),
                "waits for the batch"
            );
        }
        tokio::time::advance(PUSH_BATCH).await;
        let effects = presence.tick(room(), topic(), &peers, NOW);
        for peer in [account(7), account(8)] {
            let mut pushed = pushes_to(&effects, peer);
            assert_eq!(pushed.len(), 1, "one frame to {peer:?}");
            pushed[0].sort_by_key(|held| held.unsigned.account_id);
            assert_eq!(pushed[0], vec![alice.clone(), bob.clone()], "each once");
        }

        let again = presence.admit(room(), vec![alice.clone()], Vec::new(), NOW + 10);
        assert!(again.taken.is_empty());
        let input = GossipInput::Pushed {
            from: account(7),
            taken: Vec::new(),
            held: again.already_held,
        };
        let effects = presence.gossip(room(), topic(), me, &peers, Some(input));
        assert!(
            frames_to(&effects, account(7))
                .iter()
                .any(|kind| matches!(kind, RoomScopedFrameKind::PresencePrune { .. })),
            "the second copy prunes its sender"
        );
        tokio::time::advance(PUSH_BATCH).await;
        let effects = presence.tick(room(), topic(), &peers, NOW + 10);
        assert!(
            effects.to_peers.iter().all(|(_, _, frame)| !matches!(
                frame.kind,
                RoomScopedFrameKind::PresencePush { .. }
            )),
            "nothing goes on"
        );
    }

    /// P-PRESENCE-SCALE D1: an announcement of a state the book holds is
    /// never grafted.
    #[test]
    fn an_announcement_of_a_held_state_is_not_grafted() {
        let presence = ScopedSpacePresence::default();
        let me = account(0xEE);
        let peers = BTreeSet::from([account(7)]);
        let alice = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let alice_id = derive_presence_gossip_id(&alice).expect("the state's gossip id");
        presence.admit(room(), vec![alice], Vec::new(), NOW);
        let input = GossipInput::IHave {
            from: account(7),
            announcements: vec![RoomScopedGossipAnnouncement {
                operation_id: alice_id,
                round: 1,
            }],
        };
        let effects = presence.gossip(room(), topic(), me, &peers, Some(input));
        assert!(
            frames_to(&effects, account(7))
                .iter()
                .all(|kind| !matches!(kind, RoomScopedFrameKind::PresenceGraft { .. })),
            "a held state is never asked for"
        );
    }

    /// A tree that outlived this device's key -- it went offline -- still
    /// fires its due timers on the Space's task, which otherwise found the
    /// same timer due at once, again and again, and never let time pass.
    #[tokio::test(start_paused = true)]
    async fn a_tree_without_a_key_still_fires_its_due_timers() {
        let presence = ScopedSpacePresence::default();
        let me = account(0xEE);
        let peers = BTreeSet::from([account(7), account(8)]);
        let alice = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), vec![alice], Vec::new(), NOW);
        let input = GossipInput::Broadcast(effects.taken);
        presence.gossip(room(), topic(), me, &peers, Some(input));
        let due = presence
            .next_timer(room())
            .expect("the tree asks for a timer");
        let wait = due.saturating_duration_since(tokio::time::Instant::now().into_std());
        tokio::time::advance(wait + Duration::from_millis(1)).await;

        // The book holds no key, as after going offline.
        presence.tick(room(), topic(), &peers, NOW + 1_000);
        let now = tokio::time::Instant::now().into_std();
        assert!(
            presence.next_timer(room()).is_none_or(|next| next > now),
            "a due timer was left unfired"
        );
    }

    /// Plan slice S44e: what the book shows is published at most once a
    /// second; a renewal changes nothing and publishes nothing.
    #[test]
    fn invalidations_are_published_at_most_once_a_second() {
        let presence = ScopedSpacePresence::default();
        let alice = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let effects = presence.admit(room(), vec![alice], Vec::new(), NOW);
        assert!(effects.publish.contains(&room()));
        let bob = state(2, 1, 1, 1, PresenceFlags::NONE, NOW + 100);
        let effects = presence.admit(room(), vec![bob], Vec::new(), NOW + 100);
        assert!(effects.publish.is_empty(), "the second change waits");
        assert_eq!(
            presence.next_due_ms(room(), NOW),
            Some(NOW + INVALIDATION_INTERVAL_MS)
        );
        let effects = presence.tick(room(), topic(), &nobody(), NOW + INVALIDATION_INTERVAL_MS);
        assert!(effects.publish.contains(&room()));

        let renewal = state(1, 1, 1, 2, PresenceFlags::NONE, NOW + 60_000);
        let effects = presence.admit(room(), vec![renewal], Vec::new(), NOW + 60_000);
        assert!(effects.publish.is_empty(), "a renewal never publishes");
        let effects = presence.tick(room(), topic(), &nobody(), NOW + 61_000);
        assert!(effects.publish.is_empty());
    }

    /// Plan slice S44e: a first page is answered once a minute per peer,
    /// with the evidence of offline accounts only when it asks for it;
    /// evidence never goes to the gossip tree nor shows online.
    #[test]
    fn requests_are_answered_once_a_minute_and_evidence_stays_here() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let old = state(2, 1, 1, 1, PresenceFlags::NONE, NOW - 3_600_000);
        let effects = presence.admit(room(), vec![online.clone()], vec![old.clone()], NOW);
        let stored: Vec<u64> = effects.persist.iter().map(|row| row.last_seen_ms).collect();
        assert_eq!(
            stored,
            vec![NOW - 3_600_000],
            "evidence of an offline account is stored"
        );
        assert_eq!(effects.taken.len(), 1, "evidence never goes to the tree");
        assert_eq!(
            shown(&presence, account(2), NOW),
            (false, Some(NOW - 3_600_000))
        );

        let answer = presence.answer(room(), account(9), false, None, NOW + 2_000);
        assert_eq!(answer, Some((vec![online.clone()], None)));
        let again = NOW + 2_000 + PRESENCE_REQUEST_MIN_INTERVAL_MS - 1;
        assert_eq!(presence.answer(room(), account(9), true, None, again), None);
        let later = NOW + 2_000 + PRESENCE_REQUEST_MIN_INTERVAL_MS;
        assert_eq!(
            presence.answer(room(), account(9), true, None, later),
            Some((vec![online, old], None))
        );
    }

    /// The member number `index` of a large Space.
    fn numbered(index: u16) -> AccountId {
        let mut bytes = [0_u8; AccountId::BYTE_LEN];
        bytes[..2].copy_from_slice(&index.to_be_bytes());
        bytes[31] = 1;
        AccountId::from_bytes(bytes)
    }

    fn encoded_bytes(states: &[SignedPresenceState]) -> usize {
        states
            .iter()
            .map(|state| encode_canonical_body(state).unwrap().len())
            .sum()
    }

    /// P-PRESENCE-SCALE D1: a large Space's states are answered page by
    /// page, each within the byte budget and never splitting an account, each
    /// later page only after the one before named it.
    #[test]
    fn a_request_is_answered_in_pages_that_never_split_an_account() {
        let presence = ScopedSpacePresence::default();
        let states: Vec<SignedPresenceState> = (0..600_u16)
            .flat_map(|index| {
                let mut first = state(0, 1, 1, 1, PresenceFlags::NONE, NOW);
                first.unsigned.account_id = numbered(index);
                let mut second = first.clone();
                second.unsigned.device_id = DeviceId::from_bytes([2; DeviceId::BYTE_LEN]);
                [first, second]
            })
            .collect();
        presence.admit(room(), states.clone(), Vec::new(), NOW);

        let peer = account(9);
        let (first, next) = presence
            .answer(room(), peer, false, None, NOW + 1)
            .expect("the first page");
        let next = next.expect("a second page");
        assert_eq!(
            first.last().map(|state| state.unsigned.account_id),
            Some(next)
        );
        let stranger = AccountId::from_bytes([0xAB; AccountId::BYTE_LEN]);
        assert_eq!(
            presence.answer(room(), peer, false, Some(stranger), NOW + 2),
            None,
            "a page the last answer did not name"
        );
        let mut answered = first.clone();
        let mut pages = vec![first];
        let mut after = Some(next);
        while let Some(account_id) = after {
            let (page, next) = presence
                .answer(room(), peer, false, Some(account_id), NOW + 2)
                .expect("the page the last answer named");
            assert!(
                page.iter()
                    .all(|state| state.unsigned.account_id > account_id),
                "no account is split"
            );
            answered.extend(page.iter().cloned());
            pages.push(page);
            after = next;
        }
        assert_eq!(answered, states);
        for page in &pages {
            assert!(encoded_bytes(page) <= PRESENCE_ANSWER_PAGE_BYTES);
        }
        // Every page but the last is as full as whole accounts allow.
        let account_bytes = encoded_bytes(&states[..2]);
        for page in &pages[..pages.len() - 1] {
            assert!(encoded_bytes(page) + account_bytes > PRESENCE_ANSWER_PAGE_BYTES);
        }
    }

    /// One account past the byte budget is a page of its own, whole, and the
    /// accounts after it follow.
    #[test]
    fn an_account_past_the_byte_budget_still_makes_progress() {
        let large: Vec<SignedPresenceState> = (0..400_u16)
            .map(|index| {
                let mut device = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
                let mut bytes = [1_u8; DeviceId::BYTE_LEN];
                bytes[..2].copy_from_slice(&index.to_be_bytes());
                device.unsigned.device_id = DeviceId::from_bytes(bytes);
                device
            })
            .collect();
        assert!(encoded_bytes(&large) > PRESENCE_ANSWER_PAGE_BYTES);
        let after = state(2, 1, 1, 1, PresenceFlags::NONE, NOW);
        let mut states = large.clone();
        states.push(after.clone());
        assert_eq!(page_of(states), (large, Some(account(1))));
        assert_eq!(page_of(vec![after.clone()]), (vec![after], None));
    }

    /// A 5,000-member Space reaches an asker whose session writes nothing
    /// while each page waits among more live traffic than the class holds:
    /// no end names an account whose states, or those before it, were shed.
    #[test]
    fn an_answer_s_end_never_outlives_its_states_in_a_stalled_queue() {
        let presence = ScopedSpacePresence::default();
        let members: BTreeSet<AccountId> = (1..=5_000).map(numbered).collect();
        let states = members
            .iter()
            .map(|account_id| {
                let mut online = state(0, 1, 1, 1, PresenceFlags::NONE, NOW);
                online.unsigned.account_id = *account_id;
                online
            })
            .collect();
        presence.admit(room(), states, Vec::new(), NOW);
        let others: Vec<SignedPresenceState> = (1..=32)
            .map(|device| state(0xFE, device, 1, 1, PresenceFlags::NONE, NOW))
            .collect();
        let live = presence_frames(topic(), &others);
        let queue = WriterQueue::new();
        let crowd = || {
            for _ in 0..40 {
                for frame in &live {
                    assert!(queue.enqueue_live(frame.clone()).unwrap());
                }
            }
        };

        let mut received = BTreeSet::new();
        let mut pages = 0;
        let mut after = None;
        loop {
            let (states, next) = presence
                .answer(room(), account(9), false, after, NOW + 1)
                .expect("the page asked for");
            crowd();
            assert!(queue_answer(&queue, topic(), &states, next).unwrap());
            crowd();
            pages += 1;
            let mut end = None;
            for frame in queue.drain_queued_for_test() {
                match frame.kind {
                    RoomScopedFrameKind::PresenceState { states, .. } => {
                        received.extend(states.as_slice().iter().map(|s| s.unsigned.account_id));
                    }
                    RoomScopedFrameKind::PresenceRequestEnd { next, .. } => {
                        assert!(end.replace(next).is_none(), "one end per page");
                        assert!(
                            members
                                .iter()
                                .filter(|member| next.is_none_or(|next| **member <= next))
                                .all(|member| received.contains(member)),
                            "the end skips states that were dropped"
                        );
                    }
                    _ => {}
                }
            }
            after = end.expect("the page's end");
            if after.is_none() {
                break;
            }
        }
        assert!(received.is_superset(&members));
        assert!(pages <= 16, "{pages} pages for 5,000 members");
    }

    /// A page that replaces one still waiting takes its end away with it.
    #[test]
    fn a_later_answer_replaces_what_waits_of_an_earlier_one() {
        let queue = WriterQueue::new();
        let first = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let second = state(2, 1, 1, 1, PresenceFlags::NONE, NOW);
        queue_answer(&queue, topic(), &[first], Some(account(1))).unwrap();
        queue_answer(&queue, topic(), std::slice::from_ref(&second), None).unwrap();
        let kinds: Vec<RoomScopedFrameKind> = queue
            .drain_queued_for_test()
            .into_iter()
            .map(|frame| frame.kind)
            .collect();
        let expected = [
            RoomScopedFrameKind::PresenceState {
                topic: topic(),
                states: RoomScopedPresenceStates::new(vec![second]).unwrap(),
            },
            RoomScopedFrameKind::PresenceRequestEnd {
                topic: topic(),
                next: None,
            },
        ];
        assert_eq!(kinds, expected);
    }

    /// A failed read of the stored last seen is tried again after a pause,
    /// by the Space's task too, and never while another read runs.
    #[test]
    fn a_failed_read_of_the_stored_last_seen_is_due_again_after_a_pause() {
        let presence = ScopedSpacePresence::default();
        assert!(presence.begin_load(room(), NOW));
        assert!(!presence.begin_load(room(), NOW), "one read at a time");
        presence.load_failed(room(), NOW);
        let retry_ms = NOW + LOAD_RETRY_MS;
        assert_eq!(presence.next_due_ms(room(), NOW), Some(retry_ms));
        assert!(!presence.load_retry_due(room(), retry_ms - 1));
        assert!(!presence.begin_load(room(), retry_ms - 1));
        assert!(presence.load_retry_due(room(), NOW - 1), "a clock set back");
        assert!(presence.load_retry_due(room(), retry_ms));
        assert!(presence.begin_load(room(), retry_ms));
        presence.load(room(), Vec::new(), retry_ms);
        assert!(!presence.begin_load(room(), retry_ms + LOAD_RETRY_MS));
        assert!(!presence.load_retry_due(room(), retry_ms + LOAD_RETRY_MS));
    }

    /// A dialer gets one bounded lookup per account: online, last seen, and
    /// accounts the book knows nothing of are left out.
    #[test]
    fn dial_hints_name_online_and_last_seen_accounts_only() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        let offline = state(2, 1, 1, 1, PresenceFlags::OFFLINE, NOW);
        let old = state(3, 1, 1, 1, PresenceFlags::OFFLINE, NOW - 60_000);
        presence.admit(room(), vec![online, offline], vec![old], NOW + 1_000);

        let hints = presence.dial_hints(
            room(),
            &[account(1), account(2), account(3), account(4)],
            NOW + 2_000,
        );
        assert!(hints[&account(1)].0, "a held online state is online");
        assert!(!hints[&account(2)].0, "an offline state is not online");
        assert_eq!(hints[&account(2)].1, Some(NOW));
        assert_eq!(hints[&account(3)].1, Some(NOW - 60_000));
        assert!(!hints.contains_key(&account(4)));
    }

    /// P-PRESENCE-SCALE D1 (replaces the old full-snapshot answer for a
    /// phone): a `PresenceQuery` answer names only the asked accounts that
    /// are online, and how many members are online in all.
    #[test]
    fn presence_query_answers_only_the_asked_accounts_and_the_count() {
        let presence = ScopedSpacePresence::default();
        let online: Vec<SignedPresenceState> = (1..=5)
            .map(|byte| state(byte, 1, 1, 1, PresenceFlags::NONE, NOW))
            .collect();
        let offline = state(6, 1, 1, 1, PresenceFlags::OFFLINE, NOW);
        let mut admitted = online;
        admitted.push(offline);
        presence.admit(room(), admitted, Vec::new(), NOW);

        let asked = [account(2), account(4), account(6), account(7)];
        let (count, online) = presence.query(room(), &asked, account(0xEE), NOW + 1);
        assert_eq!(online, vec![account(2), account(4)]);
        assert_eq!(count, 5, "every online member is counted, asked or not");
        let (count, online) = presence.query(room(), &[], account(0xEE), NOW + 1);
        assert_eq!((count, online), (5, Vec::new()));
    }

    /// Review finding P-5: last seen past the 30-day retention is neither
    /// shown nor served, and the book prunes it -- in memory, and in the
    /// store through its effects -- once a day from its load.
    #[test]
    fn last_seen_past_the_retention_is_hidden_and_pruned_daily() {
        let presence = ScopedSpacePresence::default();
        let seen =
            RoomScopedLastSeen::of_state(NOW, &state(1, 1, 1, 1, PresenceFlags::OFFLINE, NOW));
        let loaded_ms = NOW + LAST_SEEN_RETENTION_MS - 3_600_000;
        presence.load(room(), vec![seen.clone()], loaded_ms);
        assert_eq!(shown(&presence, account(1), loaded_ms), (false, Some(NOW)));
        let prune_ms = loaded_ms + LAST_SEEN_PRUNE_INTERVAL_MS;
        assert_eq!(presence.next_due_ms(room(), NOW), Some(prune_ms));

        let past_ms = NOW + LAST_SEEN_RETENTION_MS + 1;
        assert_eq!(shown(&presence, account(1), past_ms), (false, None));
        assert_eq!(
            presence.answer(room(), account(9), true, None, past_ms),
            Some((Vec::new(), None))
        );
        assert_eq!(presence.last_seen_of(room(), account(1)), Some(seen));

        let effects = presence.tick(room(), topic(), &nobody(), prune_ms);
        assert_eq!(effects.prune_at_ms, Some(prune_ms));
        assert_eq!(presence.last_seen_of(room(), account(1)), None);
        assert_eq!(
            presence.next_due_ms(room(), NOW),
            Some(prune_ms + LAST_SEEN_PRUNE_INTERVAL_MS)
        );
    }

    /// CLK-A11: this device's own state signed on a clock running a year ahead is renewed at
    /// once when the clock is set back, at the corrected time and one sequence on, never held
    /// until the wrong year comes round.
    #[test]
    fn a_clock_set_back_renews_own_presence_at_once() {
        let presence = ScopedSpacePresence::default();
        let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        presence.state().local = Some(LocalPresence {
            device: Arc::new(device),
            account_id: account(7),
            incarnation: PresenceIncarnation::from_bytes([3; 16]),
        });
        let own = |presence: &ScopedSpacePresence| {
            presence.state().rooms[&room()]
                .own
                .as_ref()
                .map(|own| (own.unsigned.sequence, own.unsigned.created_at_ms))
        };
        let ahead_ms = NOW + 365 * 24 * 60 * 60 * 1_000;
        presence.session_started(room(), account(8), ahead_ms, &mut Effects::default());
        assert_eq!(own(&presence), Some((1, ahead_ms)));

        assert_eq!(presence.next_due_ms(room(), NOW), Some(0));
        presence.tick(room(), topic(), &nobody(), NOW);
        assert_eq!(own(&presence), Some((2, NOW)));
    }

    /// Plan slice S44e: only the greeting of a session that started in a
    /// cold book asks, the Space's first request since its book started
    /// asking for last seen too.
    #[test]
    fn a_cold_book_asks_and_a_warm_one_does_not() {
        let presence = ScopedSpacePresence::default();
        let mut effects = Effects::default();
        let mut asks = |now_ms: u64| {
            let started = presence.session_started(room(), account(7), now_ms, &mut effects);
            presence.greeting(room(), started.cold, now_ms).request
        };
        assert_eq!(asks(NOW), Some(true));
        assert_eq!(asks(NOW + 1), None);
        presence.session_ended(room(), account(7), None, NOW + 10);
        presence.session_ended(room(), account(7), None, NOW + 10);
        let warm = NOW + 10 + EXPIRY_MS - 1;
        assert_eq!(asks(warm), None);
        presence.session_ended(room(), account(7), None, warm);
        let cold = warm + EXPIRY_MS;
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
        let joining = presence.session_started(room(), account(7), NOW, &mut effects);
        let other = presence.session_started(room(), account(7), NOW + 1, &mut effects);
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
        presence.admit(room(), vec![offline], Vec::new(), NOW);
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
        presence.admit(room(), vec![online.clone()], Vec::new(), NOW);
        let wake = Arc::new(Notify::new());
        let mut book = presence.state();
        let room_book = book.rooms.get_mut(&room()).expect("the Space's book");
        room_book.wake = Some(Arc::clone(&wake));
        drop(book);
        assert!(presence.runs(room(), &wake));

        let effects = presence.network_stopped();
        let seen = RoomScopedLastSeen::of_state(NOW, &online);
        assert_eq!(effects.persist, vec![seen]);
        assert!(effects.publish.contains(&room()));
        assert!(
            !presence.runs(room(), &wake),
            "the task finds its book gone"
        );
        assert_eq!(shown(&presence, account(1), NOW + 1_000), (false, None));
    }

    /// Review finding R2-1: with the hider's clock 120 s ahead, its
    /// renewal from before it hid outruns the tombstone's receipt time, and
    /// still never replaces the tombstone -- neither as evidence answered to
    /// a restarted book nor in a book that took it before the tombstone
    /// loaded: the device's own order decides.
    #[test]
    fn a_tombstone_outlasts_an_earlier_state_from_a_clock_ahead() {
        let presence = ScopedSpacePresence::default();
        let renewal = state(1, 1, 1, 1, PresenceFlags::NONE, NOW + 120_000);
        presence.admit(room(), vec![renewal.clone()], Vec::new(), NOW);
        let flags = PresenceFlags::OFFLINE | PresenceFlags::HIDDEN;
        let hidden = state(1, 1, 1, 2, flags, NOW + 150_000);
        let receipt_ms = NOW + 30_000;
        presence.admit(room(), vec![hidden.clone()], Vec::new(), receipt_ms);
        let tombstone = RoomScopedLastSeen::of_state(receipt_ms, &hidden);
        assert_eq!(
            presence.last_seen_of(room(), account(1)),
            Some(tombstone.clone())
        );

        // Too old to count as online, answered to a restarted book.
        let answer_ms = NOW + 300_000;
        let answer = || vec![renewal.clone()];
        let restarted = ScopedSpacePresence::default();
        restarted.load(room(), vec![tombstone.clone()], answer_ms);
        assert!(!restarted.wants(room(), &renewal.unsigned, false, answer_ms));
        restarted.admit(room(), Vec::new(), answer(), answer_ms);
        assert_eq!(
            restarted.last_seen_of(room(), account(1)),
            Some(tombstone.clone())
        );
        assert_eq!(shown(&restarted, account(1), answer_ms), (false, None));

        // Taken before the stored tombstone loaded: the tombstone wins.
        let raced = ScopedSpacePresence::default();
        raced.admit(room(), Vec::new(), answer(), answer_ms);
        raced.load(room(), vec![tombstone.clone()], answer_ms);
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
            let effects = presence.admit(room(), Vec::new(), flood, NOW);
            assert!(!effects.sync, "a session never waits for the disk");
            stored += effects.persist.len();
        }
        assert_eq!(stored, 100);
        assert!(!presence.wants(room(), &hidden(50).unsigned, false, NOW));

        assert_eq!(presence.next_due_ms(room(), NOW), Some(0));
        assert!(presence.tick(room(), topic(), &nobody(), NOW).sync);
        presence.admit(room(), Vec::new(), vec![hidden(101)], NOW + 10);
        let second_ms = NOW + TOMBSTONE_SYNC_INTERVAL_MS;
        assert!(
            !presence
                .tick(room(), topic(), &nobody(), second_ms - 1)
                .sync
        );
        assert!(presence.tick(room(), topic(), &nobody(), second_ms).sync);
        assert!(
            !presence
                .tick(room(), topic(), &nobody(), second_ms + 1)
                .sync
        );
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
        let before = presence.session_started(room(), account(7), NOW, &mut effects);
        let first_book = before.book.expect("the book's wake");
        assert!(Arc::ptr_eq(&first_book, &first_wake));

        presence.network_stopped();
        let after = presence.session_started(room(), account(7), NOW + 1, &mut effects);
        let started = |presence: &ScopedSpacePresence| presence.state().rooms[&room()].started;
        // The earlier book's session ends nothing in this one.
        presence.session_ended(room(), account(7), Some(&first_wake), NOW + 2);
        assert_eq!(started(&presence), 1);
        presence.session_ended(room(), account(7), after.book.as_ref(), NOW + 3);
        assert_eq!(started(&presence), 0);
    }

    /// Review finding R2-7: leaving a Space takes its stored last seen with
    /// its book, instead of storing more of it.
    #[test]
    fn leaving_a_space_clears_its_last_seen() {
        let presence = ScopedSpacePresence::default();
        let online = state(1, 1, 1, 1, PresenceFlags::NONE, NOW);
        presence.admit(room(), vec![online], Vec::new(), NOW);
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
        presence.admit(room(), vec![online], Vec::new(), NOW);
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
        let activities = BTreeMap::new();
        let none = BTreeSet::new();
        let visible = contact_visibility_row(
            peer,
            false,
            &online,
            &none,
            &known,
            &seen,
            &activities,
            &super::super::blocks::BlockedAccounts::Known(none.clone()),
        );
        assert!(visible.online);
        assert!(!visible.hidden);
        assert_eq!(visible.last_seen_ms, None);
        let hidden = contact_visibility_row(
            peer,
            false,
            &none,
            &known,
            &known,
            &seen,
            &activities,
            &super::super::blocks::BlockedAccounts::Known(none.clone()),
        );
        assert!(!hidden.online);
        assert!(hidden.hidden);
        assert!(!hidden.visibility_known);
        assert_eq!(hidden.last_seen_ms, None);
        let partial = contact_visibility_row(
            peer,
            true,
            &online,
            &none,
            &known,
            &seen,
            &activities,
            &super::super::blocks::BlockedAccounts::Known(none.clone()),
        );
        assert!(!partial.online);
        assert!(!partial.visibility_known);
        assert_eq!(partial.last_seen_ms, None);
    }
    #[test]
    fn unknown_dm_only_and_blocked_peer_do_not_gain_visibility_from_saved_time() {
        let peer = AccountId::from_bytes([4; 32]);
        let none = BTreeSet::new();
        let seen = BTreeMap::from([(peer, 1000)]);
        let activities = BTreeMap::new();
        let unknown = contact_visibility_row(
            peer,
            false,
            &none,
            &none,
            &none,
            &seen,
            &activities,
            &super::super::blocks::BlockedAccounts::Known(none.clone()),
        );
        assert!(!unknown.online);
        assert!(!unknown.visibility_known);
        assert_eq!(unknown.last_seen_ms, None);
        let blocked = BTreeSet::from([peer]);
        let denied = contact_visibility_row(
            peer,
            false,
            &blocked,
            &none,
            &blocked,
            &seen,
            &activities,
            &super::super::blocks::BlockedAccounts::Known(blocked.clone()),
        );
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
            ext: PresenceStateExt::default(),
        };
        let mut visible = hidden.clone();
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

#[cfg(test)]
mod catchup_bounds_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn catchup_catalogue_work_is_paged_and_canceled_with_the_neighbour() {
        let presence = ScopedSpacePresence::default();
        let room = RoomId::from_bytes([91; 32]);
        let topic = derive_room_scope_id(&authoring::space_scope(room)).unwrap();
        let me = AccountId::from_bytes([92; 32]);
        let peer = AccountId::from_bytes([93; 32]);
        let now_ms = presence_now_ms().unwrap();
        let count = ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS * (CATCHUP_PEERS_PER_TURN + 1) + 3;
        let states = (1..=count)
            .map(|index| {
                let mut account = [94; 32];
                account[..8].copy_from_slice(&(index as u64).to_be_bytes());
                SignedPresenceState {
                    version: WireVersion::new(),
                    unsigned: PresenceStateUnsigned {
                        version: WireVersion::new(),
                        room_id: room,
                        account_id: AccountId::from_bytes(account),
                        device_id: DeviceId::from_bytes([95; 32]),
                        device_generation: 1,
                        incarnation: PresenceIncarnation::from_bytes([96; 16]),
                        sequence: 1,
                        flags: PresenceFlags::NONE,
                        created_at_ms: now_ms,
                        ext: hub_core::presence_state::PresenceStateExt::default(),
                    },
                    device_signature: hub_core::wire::Ed25519Signature::from_bytes([97; 64]),
                }
            })
            .collect();
        // Shape/work-bound test at the private already-validated book boundary.
        // The real-session sparse test separately proves actual device signatures.
        presence.admit(room, states, Vec::new(), now_ms);
        let peers = BTreeSet::from([peer]);
        presence.gossip(room, topic, me, &peers, None);
        tokio::time::advance(CATCHUP_TURN).await;
        let first = presence.tick(room, topic, &peers, now_ms + 50);
        let pages: Vec<_> = first
            .to_peers
            .iter()
            .filter_map(|(_, _, frame)| match &frame.kind {
                RoomScopedFrameKind::PresenceIHave { announcements, .. } => Some(announcements),
                _ => None,
            })
            .collect();
        assert_eq!(
            pages.len(),
            1,
            "each distinct peer gets only one page per turn"
        );
        assert!(
            pages
                .iter()
                .all(|page| page.as_slice().len() <= ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS)
        );
        assert!(
            presence.state().rooms[&room]
                .gossip
                .as_ref()
                .unwrap()
                .catchup
                .contains_key(&peer)
        );
        presence.gossip(room, topic, me, &BTreeSet::new(), None);
        assert!(
            presence.state().rooms[&room]
                .gossip
                .as_ref()
                .unwrap()
                .catchup
                .is_empty()
        );
        tokio::time::advance(CATCHUP_TURN).await;
        let canceled = presence.tick(room, topic, &BTreeSet::new(), now_ms + 100);
        assert!(canceled.to_peers.iter().all(|(_, to, frame)| *to != peer
            || !matches!(frame.kind, RoomScopedFrameKind::PresenceIHave { .. })));
    }
}
