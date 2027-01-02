//! Process-local bookkeeping for scoped-room admission (ADR 0055 plan slice
//! S6): accepted account authorities for rooms this process is authoring or
//! importing into, a small bounded pending buffer for
//! [`super::ScopedRoomUseCases::import_operations`], and (K2b, owner
//! decision 20) a process-local cache of this device's own already-opened
//! channel epoch keys, (ADR 0055 plan slice S46m) each room's governance
//! evaluator (see `super::governance`), and
//! (ADR 0055 plan slices M11c and M11d) each room's gossip driver, the only
//! live fan-out (see `super::gossip`), (plan slice V4) voice presence (see
//! `super::voice_presence`), (plan slices S44e and S45b) online presence and
//! typing (see `super::space_presence` and `super::typing`), (plan slice
//! P3) the accepted-authority cache (see `super::authority_cache`) and the
//! local account id, and (SYNC-ROBUST SR-A1) each room's single-flight
//! repairs and topic pulls (see `super::repair`), which learn of every drop
//! the pending buffer makes, so an overflow never loses anything for good.
//!
//! None of these maps are durable. The authority and pending-buffer gaps are
//! deliberate, recorded ones: the real G11 authority exchange
//! (manifest-authority pages over the scoped room session, S8-S11) is out of
//! scope for S6, so this registry is the in-process substitute a caller
//! (today, a test moving operations between two `HubApp` instances)
//! populates directly through
//! [`super::ScopedRoomUseCases::register_account_authority`]. See the S6
//! report for the exact follow-up this defers. The epoch key cache is a pure
//! performance amortization, never the sole record of a key: every entry is
//! always re-derivable from a durable, restart-safe grant sealed to this
//! device by a writer-lane `KEYS_SEALED` (ADR 0055 plan slice S46a; see
//! `super::mod`'s `resolve_channel_epoch_key`), so losing this cache (a
//! restart, or simply never having warmed it) costs one extra HPKE-open,
//! never data.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
};

use hub_core::{
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    room_scope::derive_room_scope_id,
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::ChannelEpochKey;
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState, VerifiedRoomScopedOperation};
use hub_store::{RoomScopedAdmissionObject, RoomScopedRoomOrigin, Store};
use tokio::sync::{Notify, broadcast, watch};

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, gossip, index, projection};
use crate::HubApp;

/// Bounds the combined pending buffer (already-buffered plus newly supplied)
/// for one room across [`super::ScopedRoomUseCases::import_operations`]
/// calls, so a caller that never resolves a dependency cannot grow it
/// without bound. Past it an admission drops the oldest buffered
/// operations, each with a typed rejection
/// (`super::ScopedAdmissionRejectReason::PendingBufferFull`), and never
/// fails the whole call (ADR 0055 plan slice S37d).
pub(super) const MAX_PENDING_IMPORT_OPERATIONS: usize = 256;

/// #6: the share of a room's pending buffer the operations one peer's sessions brought may
/// hold ([`PendingScopedOperation::origin`]): past it that peer's oldest go first, so a peer
/// pushing operations that can never be admitted takes at most half the buffer, and never
/// pushes out what another peer brought.
pub(super) const MAX_PENDING_PER_ORIGIN: usize = MAX_PENDING_IMPORT_OPERATIONS / 2;

/// R-SYNC-6: how many not-yet-admitted peers' authorities this app holds in memory at once
/// ([`ScopedRoomRuntime::hold_unadmitted`]): a requester's authority waits there through its
/// one join session, so this bounds the requesters this device serves at a time.
const MAX_UNADMITTED_AUTHORITIES: usize = 256;
/// How long a Space this device joined counts as just joined ([`ScopedRoomRuntime::joining`]).
const JOINING_SPAN: std::time::Duration = std::time::Duration::from_secs(600);
/// The most Spaces counted as just joined at once.
const MAX_JOINING: usize = 64;

/// ADR 0055 plan slice S37d: how many operations, per room, an admission
/// remembers dropping because their author's manifest never arrived
/// ([`ScopedRoomRuntime::note_stale_expired`]), the oldest forgotten first.
const MAX_STALE_EXPIRED_PER_ROOM: usize = 1_024;

/// Bounds the combined ciphertext bytes of every pending entry's own
/// buffered companion objects, for one room (ADR 0055 plan slice S11b1's
/// own fix -- see [`PendingScopedOperation`]: a pending operation must keep
/// its own companion channel object until it is finally admitted or
/// rejected, not just its bare operation id, or a message admitted a round
/// after its own object first arrived would have that ciphertext silently
/// and permanently dropped, since a later "chase" `WantOps`/`OpsPush` round
/// names only the missing reference and never re-supplies it). Computed as
/// G10's inline ciphertext cap
/// ([`hub_core::limits::ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`]) times
/// [`MAX_PENDING_IMPORT_OPERATIONS`], the worst case where every pending
/// entry carries one maximum-size object. Exceeding it evicts the oldest
/// whole entry (operation plus its own objects) rather than erroring: a
/// room that is simply behind on causal history should keep making room for
/// its newest pending work, not refuse it outright.
pub(super) const MAX_PENDING_IMPORT_OBJECT_BYTES: usize =
    hub_core::limits::ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES * MAX_PENDING_IMPORT_OPERATIONS;

/// One still-pending operation, together with the exact companion channel
/// objects it was supplied alongside on the `admit_batch` call that most
/// recently could not admit it. Carrying these here -- rather than the bare
/// operation id the pending buffer held before the original S11b1 fix -- is
/// what lets a later call that finally resolves the missing reference still
/// commit the object alongside the now-admitted operation, even though that
/// later call's own inbound batch (a targeted `WantOps` chase naming only
/// the missing reference) never re-supplies it. An operation that the
/// reducer ends up rejecting instead of admitting never becomes one of
/// these (its objects are dropped, exactly as an outright rejection already
/// dropped the operation itself). A sealed channel epoch key is an ordinary
/// operation now (ADR 0055 plan slice S27b2, decision 26), so it
/// needs no separate carry-forward treatment here: it is authorized and
/// admitted exactly like any other operation.
#[derive(Clone, Debug)]
pub(super) struct PendingScopedOperation {
    /// L2: when it first went pending, kept across the admissions that
    /// judge it again ([`super::admission::SCOPED_PENDING_REFERENCE_WAIT`]).
    pub(super) since: tokio::time::Instant,
    pub(super) operation: SignedRoomScopedOperation,
    /// ADR 0055 plan slice S46d (design section 4.1, "one signature check
    /// per operation"): the proof its signature verified, once it did, so a
    /// later admission of it checks its signature no more.
    pub(super) token: Option<VerifiedRoomScopedOperation>,
    pub(super) objects: Vec<RoomScopedAdmissionObject>,
    /// ADR 0055 plan slice S37d: how long and how often the operation has
    /// waited on its author's authority -- a newer one, while it names a
    /// manifest no authority this device holds for that account shows, or
    /// any, while this device holds none (see [`PendingWait`]); `None` while
    /// it waits on anything else.
    pub(super) stale: Option<PendingWait>,
    /// ADR 0055 plan slice S46m: the peer whose session it arrived over, if
    /// any, whose budget of rejected governance records its rejection spends
    /// when a later admission releases it (`super::governance::admit`).
    pub(super) origin: Option<AccountId>,
    /// PB-A (Phase B item 2): the operations its last judgement found
    /// missing -- its `MissingReference`'s -- the admission of any of which
    /// wakes it ([`ScopedRoomRuntime::pending_woken_by`]). Empty while it
    /// waits on anything else, or on more than
    /// [`MAX_PENDING_WAITS_PER_ENTRY`]: then only an admission judging the
    /// whole buffer judges it again.
    pub(super) waits_on: Vec<RoomOperationId>,
}

/// PB-A (Phase B item 2): how long a room admitting in woken mode
/// (`super::admission::AdmitMode::Woken`) goes at most before one of its
/// admissions judges its whole pending buffer again -- the backstop for any
/// wait no operation id names.
pub(super) const PENDING_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// PB-A (Phase B item 2): the most operation ids one pending entry is woken
/// by ([`PendingScopedOperation::waits_on`]); one naming more waits for a
/// sweep instead.
pub(super) const MAX_PENDING_WAITS_PER_ENTRY: usize = 64;

/// PB-A (review M2): how many admissions of a room judge only part of its
/// pending buffer before one judges it whole again, however little time
/// passed: the backstop [`PENDING_SWEEP_INTERVAL`] cannot give where
/// admissions follow each other with no time passing, as on a paused test
/// clock.
pub(super) const PENDING_SWEEP_GROUPS: u32 = 64;

/// PB-A (Phase B item 2): one room's pending buffer -- its entries, oldest
/// first -- with its wake-up index: for each operation an entry waits on,
/// the entries waiting on it. Rebuilt from the entries whenever they change,
/// which bounds it by the buffer's own bound times
/// [`MAX_PENDING_WAITS_PER_ENTRY`].
#[derive(Default)]
struct RoomPending {
    entries: Vec<PendingScopedOperation>,
    waiters: HashMap<RoomOperationId, Vec<RoomOperationId>>,
    /// When an admission last judged the whole buffer, on the tokio clock.
    last_sweep: Option<tokio::time::Instant>,
    /// An admission moved the room's governance: the next one judges the
    /// whole buffer.
    sweep_requested: bool,
    /// PB-A (review M2): the admissions that judged part of the buffer since
    /// one last judged it whole.
    groups_since_sweep: u32,
}

/// PB-A (review M2): what a room's trailing sweep
/// ([`ScopedRoomRuntime::arm_trailing_sweep`]) does when it wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TrailingSweep {
    /// The pending buffer is empty: nothing to judge, and the sweep is
    /// disarmed.
    Done,
    /// An admission judged the whole buffer since the sweep was armed: it
    /// sleeps until the next sweep is due.
    Wait(tokio::time::Instant),
    /// A sweep is due: the sweep is disarmed, and runs.
    Run,
}

impl RoomPending {
    fn reindex(&mut self) {
        self.waiters.clear();
        for entry in &self.entries {
            let waiter = entry.operation.unsigned.operation_id;
            for missing in &entry.waits_on {
                self.waiters.entry(*missing).or_default().push(waiter);
            }
        }
    }

    /// When the room's next admission judges the whole buffer at `now` or
    /// after: `None` when it does at `now` -- asked to, never swept, or
    /// [`PENDING_SWEEP_INTERVAL`] or [`PENDING_SWEEP_GROUPS`] passed -- else
    /// when the interval passes.
    fn next_sweep(&self, now: tokio::time::Instant) -> Option<tokio::time::Instant> {
        if self.sweep_requested || self.groups_since_sweep >= PENDING_SWEEP_GROUPS {
            return None;
        }
        let due = self.last_sweep? + PENDING_SWEEP_INTERVAL;
        (due > now).then_some(due)
    }

    /// Every entry `dropped` leaves waiting on nothing that may still come --
    /// waiting on one of them, or on one this drops in turn -- with the
    /// dropped operation it waited on, in the order found.
    fn dependents_of(
        &self,
        dropped: impl IntoIterator<Item = RoomOperationId>,
    ) -> Vec<(RoomOperationId, RoomOperationId)> {
        let mut gone: BTreeSet<RoomOperationId> = BTreeSet::new();
        let mut walk: Vec<RoomOperationId> = dropped.into_iter().collect();
        gone.extend(walk.iter().copied());
        let mut dependents = Vec::new();
        while let Some(missing) = walk.pop() {
            for waiter in self.waiters.get(&missing).into_iter().flatten() {
                if gone.insert(*waiter) {
                    dependents.push((*waiter, missing));
                    walk.push(*waiter);
                }
            }
        }
        dependents
    }
}

/// PB-A (Phase B item 2): what [`ScopedRoomRuntime::apply_pending`] dropped
/// beyond what its admission decided, and the buffer it left.
#[derive(Debug, Default)]
pub(super) struct AppliedPending {
    /// Entries dropped because what they wait on was dropped, with the
    /// dropped operation each waited on.
    pub(super) dependency_dropped: Vec<(RoomOperationId, RoomOperationId)>,
    /// Entries dropped, oldest first, for the buffer's own bound.
    pub(super) trimmed: Vec<RoomOperationId>,
    /// Of those trimmed, what rests on them, and the entries evicted past
    /// the object bound, the operations whose signatures verified, which
    /// the caller schedules for repair (`super::repair`), as an overflow,
    /// each with the session it arrived over.
    pub(super) overflowed: Vec<(SignedRoomScopedOperation, Option<AccountId>)>,
    /// Every operation the buffer holds now.
    pub(super) ids: BTreeSet<RoomOperationId>,
}

/// Test-only (PB-A): how many operations' admission stamps one app keeps
/// ([`ScopedRoomRuntime::admitted_at`]), the oldest forgotten first.
#[cfg(test)]
const MAX_ADMITTED_STAMPS: usize = 65_536;

/// B15: the opened channel epoch keys one runtime keeps.
const CHANNEL_EPOCH_KEYS_KEPT: usize = 1_024;

/// B15: this device's opened channel epoch keys, at most
/// [`CHANNEL_EPOCH_KEYS_KEPT`], the least recently used leaving first.
#[derive(Default)]
pub(super) struct EpochKeyCache {
    keys: BTreeMap<ChannelKeyEpochId, (Arc<ChannelEpochKey>, u64)>,
    /// Every key's id by its last use, oldest first.
    uses: BTreeMap<u64, ChannelKeyEpochId>,
    next_use: u64,
}

impl EpochKeyCache {
    /// The key of `epoch_id`, which counts as a use.
    fn get(&mut self, epoch_id: ChannelKeyEpochId) -> Option<Arc<ChannelEpochKey>> {
        let use_now = self.next_use;
        let (key, last_use) = self.keys.get_mut(&epoch_id)?;
        self.uses.remove(last_use);
        *last_use = use_now;
        self.uses.insert(use_now, epoch_id);
        self.next_use += 1;
        Some(Arc::clone(key))
    }

    /// Caches `key` for `epoch_id`, keeping one already cached, and returns
    /// the shared handle; past [`CHANNEL_EPOCH_KEYS_KEPT`] the least recently
    /// used goes.
    fn insert(
        &mut self,
        epoch_id: ChannelKeyEpochId,
        key: ChannelEpochKey,
    ) -> Arc<ChannelEpochKey> {
        if let Some(cached) = self.get(epoch_id) {
            return cached;
        }
        let key = Arc::new(key);
        self.keys
            .insert(epoch_id, (Arc::clone(&key), self.next_use));
        self.uses.insert(self.next_use, epoch_id);
        self.next_use += 1;
        while self.keys.len() > CHANNEL_EPOCH_KEYS_KEPT
            && let Some((_, oldest)) = self.uses.pop_first()
        {
            self.keys.remove(&oldest);
        }
        key
    }

    /// Test-only: forgets every key.
    #[cfg(test)]
    fn clear(&mut self) {
        self.keys.clear();
        self.uses.clear();
    }
}

/// Test-only (PB-A): when an admission's commit newly admitted each
/// operation, on the tokio clock, with the order they came in.
#[cfg(test)]
#[derive(Default)]
struct AdmittedStamps {
    at: HashMap<RoomOperationId, tokio::time::Instant>,
    order: VecDeque<RoomOperationId>,
}

/// ADR 0055 plan slices S37d and S37g: one pending operation's wait on what
/// may never arrive -- a newer authority of its author, which the authority
/// relay fetches only as an account's newest one, or a loss of its revoked
/// signing device -- so an operation that waits so must not hold a pending
/// slot, and have its peers asked again, forever. Counted by
/// `super::admission`, which drops the operation once both bounds pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PendingWait {
    /// When an admission first found the operation waiting so.
    pub(super) since: tokio::time::Instant,
    /// The admissions that judged it again since, and the authority rounds
    /// its author was asked in (`super::sync`'s anti-entropy tick).
    pub(super) attempts: u32,
}

/// #6: of the pending operations `entries`, each with the peer it came from and oldest
/// first, those the buffer's bounds drop: past [`MAX_PENDING_PER_ORIGIN`], each peer's
/// oldest; then, while the buffer holds more than [`MAX_PENDING_IMPORT_OPERATIONS`], the
/// oldest of whichever source holds the most (operations with no peer count as one source),
/// so a peer within its fair part loses nothing while another holds more.
pub(super) fn over_bounds(
    entries: impl IntoIterator<Item = (RoomOperationId, Option<AccountId>)>,
) -> BTreeSet<RoomOperationId> {
    let mut sources: BTreeMap<Option<AccountId>, VecDeque<RoomOperationId>> = BTreeMap::new();
    let mut held = 0_usize;
    for (operation_id, origin) in entries {
        sources.entry(origin).or_default().push_back(operation_id);
        held += 1;
    }
    let mut over = BTreeSet::new();
    for (origin, held) in &mut sources {
        while origin.is_some() && held.len() > MAX_PENDING_PER_ORIGIN {
            over.extend(held.pop_front());
        }
    }
    let mut excess = held
        .saturating_sub(over.len())
        .saturating_sub(MAX_PENDING_IMPORT_OPERATIONS);
    while excess > 0 {
        let Some(held) = sources.values_mut().max_by_key(|held| held.len()) else {
            break;
        };
        over.extend(held.pop_front());
        excess -= 1;
    }
    over
}

fn pending_object_bytes(entries: &[PendingScopedOperation]) -> usize {
    entries
        .iter()
        .flat_map(|entry| entry.objects.iter())
        .map(|object| object.ciphertext.len())
        .sum()
}

/// Bounds one room's live-admission broadcast (ADR 0055 plan slice S11b1):
/// how many [`ScopedLiveAdmission`] events a subscriber -- the room's
/// gossip driver, or (ADR 0055 plan slice S34d) the sweep watcher
/// (`super::sweep`) -- may fall behind by before
/// [`tokio::sync::broadcast::error::RecvError::Lagged`]. Generous for one
/// room's realistic live traffic; what a lagging subscriber missed travels
/// by anti-entropy alone: the gossip driver recomputes its topic neighbours
/// (see `super::gossip`'s module doc), and a lagging sweep watcher just
/// sweeps every channel it holds, since it cannot tell what it missed (see
/// `super::sweep`'s module doc).
const SCOPED_ROOM_LIVE_BROADCAST_CAPACITY: usize = 256;

/// Bounds the authority-change broadcast (ADR 0055 plan slice S37e): how
/// many changed accounts a sweep watcher may fall behind by before it checks
/// every member's devices instead (see `super::sweep`).
const SCOPED_AUTHORITY_CHANGE_CAPACITY: usize = 256;

/// ADR 0055 plan slice S37e: every account whose accepted authority this
/// app newly holds with another current manifest -- a device added or
/// revoked, or an account learned for the first time -- or, for the local
/// account, whose governance changed. Each sweep watcher (`super::sweep`)
/// subscribes, and checks the changed account's devices in every channel of
/// its room: a key sealed to each active device lacking it, a rotation away
/// from one revoked.
pub(super) struct ScopedAuthorityChanges {
    sender: broadcast::Sender<AccountId>,
    pub(super) journal: super::key_bundle_sources::AuthorityJournal,
}

impl Default for ScopedAuthorityChanges {
    fn default() -> Self {
        Self {
            sender: broadcast::channel(SCOPED_AUTHORITY_CHANGE_CAPACITY).0,
            journal: Default::default(),
        }
    }
}

impl ScopedAuthorityChanges {
    /// Announces that `account_id`'s authority changed. Nobody listening is
    /// no error: a watcher that starts later checks its room's devices when
    /// it starts.
    pub(super) fn publish(&self, account_id: AccountId) {
        self.journal.publish(account_id);
        let _ = self.sender.send(account_id);
    }

    /// Every change announced from now on.
    pub(super) fn subscribe(&self) -> broadcast::Receiver<AccountId> {
        self.sender.subscribe()
    }
}

/// ADR 0055 plan slices S37c and S37d: a counter every change of the local
/// account's own membership of a Space moves -- a Space created, joined, left
/// or taken away, here or admitted from elsewhere -- which each session
/// runtime watches to keep the account's Space directory. A watch rather
/// than a broadcast: a runtime needs to know only that something changed
/// since it last looked, however often.
pub(super) struct ScopedMembershipChanges {
    sender: watch::Sender<u64>,
}

impl Default for ScopedMembershipChanges {
    fn default() -> Self {
        Self {
            sender: watch::channel(0).0,
        }
    }
}

impl ScopedMembershipChanges {
    /// Announces a change of the local account's membership of some Space.
    pub(super) fn publish(&self) {
        self.sender
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// A receiver that sees every change from now on.
    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.sender.subscribe()
    }
}

/// Local scheduling hints, not protocol state. Lag is recovered by bounded audit.
#[derive(Clone, Copy, Debug)]
pub(super) enum ScopedRuntimeEvent {
    PushWake,
    Room(RoomId),
    Priority(RoomId),
    Activity(RoomId),
    /// A batch of `Activity` held something authored on this device: the
    /// session runtime rearms that room's parked redials (C3-05).
    Authored(RoomId),
    MentionNotice {
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation_id: RoomOperationId,
    },
    Viewing {
        before: Option<RoomId>,
        after: Option<RoomId>,
        first_told: bool,
    },
    /// The phone app went to or came back from the background: the session budget profile
    /// changes with it.
    MobileBackground,
    SessionFinished {
        room_id: RoomId,
        task_id: tokio::task::Id,
    },
}
pub(super) struct ScopedRuntimeEvents(tokio::sync::broadcast::Sender<ScopedRuntimeEvent>);
impl Default for ScopedRuntimeEvents {
    fn default() -> Self {
        Self(tokio::sync::broadcast::channel(512).0)
    }
}
impl ScopedRuntimeEvents {
    pub(super) fn publish(&self, event: ScopedRuntimeEvent) {
        let _ = self.0.send(event);
    }
    pub(super) fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ScopedRuntimeEvent> {
        self.0.subscribe()
    }
}

/// How one live-admitted operation reached this device (ADR 0055 plan slice
/// M11c), which decides what the room's gossip driver (`super::gossip`) does
/// with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScopedAdmissionPath {
    /// Authored here, or the joiner's acceptance the issuer of a join
    /// exchange admitted: the driver starts a broadcast.
    Broadcast,
    /// Arrived by eager push from `from` at delivery round `round`: the
    /// driver forwards it along the topic's tree.
    Pushed { from: AccountId, round: u16 },
    /// Released from the pending buffer by a later admission: the driver
    /// forwards it with the sender and round it remembered, if it first
    /// arrived by eager push.
    Released,
    /// Pulled through anti-entropy, or imported: never re-broadcast; the
    /// driver nudges the room's other sessions with its scope's heads
    /// instead (ADR 0055 plan slice M11d).
    Pulled,
}

/// One operation of a [`ScopedLiveAdmission`] and how it was admitted.
#[derive(Clone, Debug)]
pub(super) struct ScopedLiveOperation {
    pub(super) operation: SignedRoomScopedOperation,
    pub(super) path: ScopedAdmissionPath,
}

/// One live-admitted batch, published by every authoring and inbound
/// admission commit path (`super::mod::ScopedRoomUseCases::commit_one`,
/// `super::admission::ScopedRoomUseCases::admit_batch_with_arrival` and the
/// two entry points over it) to `room_id`'s live-admission broadcast (ADR
/// 0055 plan slices M11c and M11d), read by two subscribers: the room's
/// gossip driver, which fans it out to the room's sessions without waiting
/// for the next anti-entropy tick, and (ADR 0055 plan slice S34d) the sweep
/// watcher (`super::sweep`), which schedules a sweep from it. Carries only
/// the newly admitted operations, each with its [`ScopedAdmissionPath`],
/// which decides what the driver's fan-out core is fed and lets the sweep
/// watcher skip what this device authored itself.
///
/// ADR 0055 plan slice S26: `origin` is the peer account whose session this
/// batch arrived on -- `Some` for anything admitted from a peer's session
/// (the ordinary sync loop's own inbound `OpsPush` and `GossipPush`
/// handling, the re-admission a relayed authority starts, and the join
/// exchange's issuer-side acceptance admission), `None` for anything
/// committed locally (`commit_one`, i.e. this device's own authoring) or
/// admitted through the plain, peer-unaware `admit_batch` (every existing
/// test's own direct import). The driver leaves that peer out of the heads
/// nudge it sends for what the batch pulled (plan slice M11d): it already
/// holds those operations.
#[derive(Clone, Debug)]
pub(super) struct ScopedLiveAdmission {
    pub(super) operations: Vec<ScopedLiveOperation>,
    pub(super) origin: Option<AccountId>,
}

/// `AcceptedRoomAccountAuthority` is deliberately not `Clone` (it revalidates
/// a full governance closure at construction, so a caller is not meant to
/// casually duplicate one); this registry, like the authority cache, keeps it
/// behind an `Arc` and hands back shared references, which the store's
/// admission commits take as they are (ADR 0055 plan slice P3; see
/// [`super::ScopedRoomUseCases::resolve_authority`]).
/// `pub(crate)`: `HubApp` (crate root) holds one of these per app instance
/// and must be able to name the type in its own struct definition and
/// default-construct it; only [`super`] (`scoped_room`) calls its methods.
/// P-SPACE-SCALE SS5: what a channel's keys were found complete under. The weak reference
/// keeps the governance's allocation, so a later state is never mistaken for it.
struct CompleteChannelKeys {
    state: Weak<GovernanceState>,
    seal_generation: u64,
}

/// The most epochs this device remembers having asked a key for
/// ([`ScopedRoomRuntime::note_key_wanted`]).
const KEYS_WANTED: usize = 1_024;

#[derive(Default)]
pub(crate) struct ScopedRoomRuntime {
    pub(super) dashboard: Mutex<super::dashboard::DashboardCache>,
    /// 2026-11-30 review: the earliest due time of this device's own uploads
    /// of replaced Space images that wait for their replacement to settle, a
    /// cache of `hub_store::SpaceImageRelease`'s rows (`super::space_covers`);
    /// 0 after a start, so the first pass reads them.
    pub(super) next_image_release_ms: std::sync::atomic::AtomicU64,
    /// Own uploads of replaced Space images whose wait could not be noted (the store refused
    /// the row): kept until the next settle pass notes them again.
    pub(super) unnoted_image_releases: Mutex<
        Vec<(
            RoomId,
            hub_store::SpaceImageSlot,
            hub_store::SpaceImageRelease,
        )>,
    >,
    pub(super) pin_projection: Mutex<super::pins::projection::PinBook>,
    pub(super) report_maintenance: OnceLock<super::reporting::Maintenance>,
    #[cfg(test)]
    pub(super) first_control: Mutex<Option<hub_core::room_scoped_session::RoomScopedFrame>>,
    #[cfg(test)]
    pub(super) catch_up_first: Mutex<Option<hub_core::room_scoped_session::RoomScopedFrameKind>>,
    #[cfg(test)]
    pub(super) catch_up_sent: Mutex<Vec<hub_core::room_scoped_session::RoomScopedFrameKind>>,
    #[cfg(test)]
    pub(super) catch_up_transient: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub(super) catch_up_reception_full: std::sync::atomic::AtomicBool,
    /// Once set, every Space directory read of the session runtime's own fails.
    #[cfg(test)]
    pub(super) runtime_directory_unread: std::sync::atomic::AtomicBool,
    /// Each catch-up's end: its peer, outcome and the BUSY delay its close named.
    #[cfg(test)]
    pub(super) catch_up_ended: Mutex<Vec<(AccountId, super::join_catch_up::Recovered, u32)>>,
    pub(super) join_catch_ups: super::join_catch_up::CatchUps,
    #[cfg(test)]
    pub(super) unavailable_join_admissions: std::sync::atomic::AtomicUsize,
    group_calls: super::group_calls::GroupCalls,
    session_priorities: crate::scoped_session_priorities::ScopedSessionPriorityStore,
    runtime_events: ScopedRuntimeEvents,
    cached_mirrors: Arc<super::cached_mirror_runtime::CachedMirrorBook>,
    /// ROOM-D01 holders: whole-bundle fetches this device runs at once, across
    /// every session; see `super::key_bundle_holders::HolderFetchSlots`.
    holder_fetch_slots: super::key_bundle_holders::HolderFetchSlots,
    /// External findings 5, C15-C17: the blocking-pool lanes session serves run in.
    pub(super) serve_lanes: super::sync::ServeLanes,
    /// Multi-account Seeder: the budget every seeder shares, set as this app's seeder starts.
    seeder_budget: OnceLock<Arc<crate::SeederBudget>>,
    #[cfg(test)]
    local_member_cap: std::sync::atomic::AtomicUsize,
    authorities: Mutex<BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>>,
    /// ADR 0062 R6: per room, each account this device holds a device removal of, to its current
    /// manifest -- what `AuthorityHeads` tells session peers.
    removal_heads: Mutex<BTreeMap<RoomId, BTreeMap<AccountId, hub_core::ids::ManifestId>>>,
    /// R-SYNC-6: the authorities of `Requester` and `Invitee` peers, which the store keeps only
    /// once their account is admitted; see [`Self::hold_unadmitted`].
    unadmitted: Mutex<VecDeque<Arc<AcceptedRoomAccountAuthority>>>,
    /// Review G3-04: the same for `CatchUp` peers, apart, so a stranger flood never evicts a
    /// requester's or invitee's.
    catch_up_unadmitted: Mutex<VecDeque<Arc<AcceptedRoomAccountAuthority>>>,
    /// Spaces this process joined lately: when, and the issuer's account and endpoint it joined
    /// through. See [`Self::note_joining`].
    joining: Mutex<
        BTreeMap<
            RoomId,
            (
                tokio::time::Instant,
                AccountId,
                hub_core::ids::IrohEndpointId,
            ),
        >,
    >,
    /// ADR 0055 plan slice P3: every authority this app resolved from the
    /// store, local or a peer's, while its inputs are unchanged; see
    /// [`Self::authority_cache`].
    authority_cache: super::authority_cache::AuthorityCache,
    /// Audit NET-02 follow-up: the bytes of every account-authority closure
    /// this app is receiving at once, handshakes and relays together; see
    /// [`Self::authority_reception`].
    authority_reception: super::authority_budget::AuthorityReceptionBudget,
    /// ADR 0055 plan slice P3: the local account id, once the store's
    /// identity names one; see [`Self::local_account_id`].
    local_account_id: OnceLock<AccountId>,
    /// Cold Ready-index own read reconciliation; app-owned, account-bound, max 128 rooms.
    own_read_ready: Mutex<VecDeque<(AccountId, RoomId, hub_store::RoomScopedReadHintEvidence)>>,
    /// PB-A: each room's pending buffer with its wake-up index
    /// ([`RoomPending`]).
    pending: Mutex<BTreeMap<RoomId, RoomPending>>,
    /// Lazily created per room, exactly like `pending` above; a room with no
    /// live subscriber yet has no entry, and publishing to one is a no-op
    /// rather than an error (`broadcast::Sender::send` failing only means
    /// nobody is currently listening).
    live: Mutex<BTreeMap<RoomId, broadcast::Sender<ScopedLiveAdmission>>>,
    /// K2b (decision 20): this device's own already-opened channel
    /// epoch keys, by epoch id. `ChannelEpochKey` is not `Clone` (hub-crypto
    /// deliberately exposes no way to duplicate or read out one's raw
    /// bytes), so entries are kept behind an `Arc`, the same "shared
    /// reference, rebuild only where required" shape `authorities` above
    /// already uses for its own non-`Clone` secret-bearing value. B15: at most
    /// [`CHANNEL_EPOCH_KEYS_KEPT`], the least recently used leaving first; a
    /// key not cached is opened again from this device's durable grant.
    channel_epoch_keys: Mutex<EpochKeyCache>,
    audience_roots: Mutex<BTreeMap<[u8; 32], super::audience_keys::AudienceRoots>>,
    /// ADR 0055 plan slices S46f and S46a: the epochs none of whose
    /// counting grants to this device gave the announced key, until the
    /// room's governance or those grants change; see
    /// [`Self::epoch_key_failures`].
    epoch_key_failures: super::derived::EpochKeyFailures,
    /// ADR 0055 plan slice S46e (the S46 design's M8): the channel topics
    /// of a synced Space whose first catch-up this device has settled -- a
    /// read marker written or found -- so an equal digest on every
    /// anti-entropy tick costs one set lookup there, not a read of every
    /// known scope; see
    /// [`super::ScopedRoomUseCases::note_channel_caught_up_on_exchange`].
    caught_up_topics: Mutex<BTreeSet<(RoomId, RoomScopeId)>>,
    /// ADR 0055 plan slice S23c1, decision 21: one-use permits this
    /// device has granted for a scoped `ATTACHMENT` Blob GET, memory-only
    /// and TTL-bound. Kept here -- reached through `HubApp` (via
    /// `super::sync`'s grant path) exactly the way `channel_epoch_keys`
    /// above already is --
    /// rather than threaded as a parameter through every `super::sync`
    /// session call, since `crate::content_serve`'s own serve-time
    /// interception (a separate task, spawned once per account
    /// rather than once per scoped session) needs to reach the exact same
    /// book a session's own grant reserved into, and it already holds
    /// `Arc<HubApp>` for everything else it needs. `ScopedAttachmentPermitBook`
    /// is `Clone` (an `Arc<Mutex<..>>` handle), so this field's own value
    /// never needs replacing, only cloning out to a caller that wants its
    /// own handle.
    attachment_permits: hub_net::ScopedAttachmentPermitBook,
    /// ADR 0055 plan slice S46m: each room's subject-model governance, its
    /// evaluator loaded on first use from the store; see
    /// [`Self::governances`].
    governances: Arc<super::governance::RoomGovernances>,
    /// ADR 0055 plan slice M11c: each room's gossip driver, started by the
    /// room's first session; see [`Self::gossip_room`].
    gossip_rooms: Mutex<BTreeMap<RoomId, gossip::ScopedGossipRoom>>,
    /// ADR 0055 plan slice S34f: the introductions use cases ask of this
    /// app's session runtimes; see [`Self::introductions`].
    introductions: super::session_runtime::ScopedIntroductions,
    /// Plan slice V4 (ADR 0055 decision 45): who is in which voice
    /// channel, in memory only; see [`Self::voice_presence`].
    voice_presence: super::voice_presence::ScopedVoicePresence,
    /// Plan slice S44e (ADR 0055 decisions 77 to 81): who of each
    /// Space's members is online, in memory; see [`Self::space_presence`].
    space_presence: super::space_presence::ScopedSpacePresence,
    /// Plan slice S45b (ADR 0055 decisions 82 and 83): who is typing
    /// in which text channel, in memory only; see [`Self::typing`].
    typing: super::typing::ScopedTyping,
    /// Plan slice S47b (ADR 0039): the Spaces this app asked for member
    /// profile cards in; see [`Self::member_profiles`].
    member_profiles: super::member_profiles::ScopedMemberProfiles,
    /// P-PRESENCE-SCALE D2: what this device has on screen and what each
    /// session peer views; see [`Self::viewing`].
    viewing: super::viewing::ScopedViewing,
    /// Yapps realtime in text channels: the live sessions this device
    /// joined and what each session peer is live in; see [`Self::app_live`].
    app_live: super::app_live::ScopedAppLive,
    /// The scale lab: why each operation last waited in a pending buffer;
    /// see [`Self::lab_note_pending`].
    #[cfg(feature = "scale-lab")]
    lab_pending: Mutex<HashMap<RoomOperationId, (String, Vec<RoomOperationId>)>>,
    /// P-PRESENCE-SCALE D4: the mention notices waiting for a session with
    /// their account; see [`Self::mentions`].
    mentions: super::mention_notice::ScopedMentions,
    /// Bot interactions on both sides; see [`Self::bot_interactions`].
    bot_interactions: super::bot_interactions::ScopedBotInteractions,
    /// P-ATTACHMENT-SWARM: the attachments session peers announced they
    /// hold; see [`Self::attachment_holders`].
    attachment_holders: super::attachment_holders::ScopedAttachmentHolders,
    /// P6-S4: the rooms whose dropped attachment references wait to be
    /// released; see `super::attachment_release`.
    pub(super) attachment_releases: super::attachment_release::Releases,
    /// The Yapp data cleanup's schedule; see `super::yapp_cleanup`.
    pub(super) yapp_cleanup: super::yapp_cleanup::YappCleanup,
    /// How this device answered the attachment permit requests it served;
    /// see [`Self::attachment_permit_answers`].
    attachment_permit_answers: super::attachment_permit::PermitAnswers,
    /// The Space downloads waiting for a holder; see
    /// [`Self::attachment_retries`].
    attachment_retries: Arc<super::attachment_retries::AttachmentRetryBook>,
    /// ADR 0055 plan slice S37e: see [`Self::authority_changes`].
    authority_changes: ScopedAuthorityChanges,
    bundle_sources: super::key_bundle_sources::Sources,
    history_backfill: super::history_backfill::Book,
    /// ADR 0055 plan slices S37c and S37d: see [`Self::membership_changes`].
    membership_changes: ScopedMembershipChanges,
    relay_pin_changes: watch::Sender<u64>,
    /// R7-4: per Space, the pinned relays this device trusts in privacy mode; see
    /// [`Self::relay_trusted_spaces`].
    relay_trusted_spaces: Mutex<BTreeMap<RoomId, BTreeSet<iroh::RelayUrl>>>,
    /// #35: see [`Self::outgoing_join_wake`].
    outgoing_join_wake: tokio::sync::Notify,
    /// Review finding 2: see [`Self::note_key_wanted`].
    keys_wanted: Mutex<BTreeSet<(ChannelKeyEpochId, DeviceId, u32)>>,
    /// #51: see [`Self::reaction_outbox`].
    reaction_outbox: super::reaction_sync::ReactionOutbox,
    /// Polls: see [`Self::poll_outbox`].
    poll_outbox: super::poll_sync::PollOutbox,
    /// ADR 0055 plan slice S37f: see [`Self::removal_notices`].
    removal_notices: super::join::ScopedRemovalNotices,
    /// ADR 0055 plan slice S37d: per room, the operations an admission
    /// dropped because their author's manifest never arrived, oldest first;
    /// see [`Self::note_stale_expired`].
    stale_expired: Mutex<BTreeMap<RoomId, VecDeque<RoomOperationId>>>,
    /// ADR 0055 plan slice S37g: per room, the topics whose last digest
    /// exchange with a peer of another account found this device holding
    /// every head the peer held; see [`Self::note_digest_exchange`].
    caught_up: Mutex<BTreeMap<RoomId, Arc<BTreeSet<RoomScopeId>>>>,
    /// ADR 0062 N1: the rooms whose session opening with a peer of another account completed --
    /// every scope that peer shows this device matched or pulled -- since the store was last
    /// lost; see [`Self::note_room_opened`].
    opened_rooms: Mutex<BTreeSet<RoomId>>,
    /// SPC-02: the rooms whose session opening exchange with any peer completed since this
    /// process started; see [`Self::note_room_exchanged`].
    exchanged_rooms: Mutex<BTreeSet<RoomId>>,
    /// P-SPACE-SCALE SS6: per room and topic, how many equal digest exchanges with a peer of
    /// another account this device has had; see [`Self::equal_exchanges`].
    equal_exchanges: Mutex<BTreeMap<(RoomId, RoomScopeId), u64>>,
    /// P-SPACE-SCALE SS5: per room, how many times the index wrote a seal's key-grant rows; see
    /// [`Self::seal_generation`].
    seal_generations: Mutex<BTreeMap<RoomId, u64>>,
    /// P-SPACE-SCALE SS5: the channels whose keys were last found complete, with the governance
    /// and seal generation they were found complete under; see [`Self::channel_keys_complete`].
    complete_channels: Mutex<BTreeMap<(RoomId, RoomChannelId), CompleteChannelKeys>>,
    /// SEC-1: per room and channel, the epoch this device first saw an exposure
    /// on and when; see [`Self::note_exposure`].
    exposure_first_seen: Mutex<BTreeMap<(RoomId, RoomChannelId), (ChannelKeyEpochId, u64)>>,
    /// ADR 0055 plan slice S46g: per room, how many operations its pending
    /// buffer ever dropped unadmitted; see [`Self::pending_drops`].
    pending_drops: Mutex<BTreeMap<RoomId, u64>>,
    /// OR-3: per room, the earliest signed time of the content its index
    /// holds back as dated ahead, as far as this app knows; see
    /// [`Self::note_content_due`].
    content_due: Mutex<BTreeMap<RoomId, u64>>,
    /// OR-3: wakes the due-content task when content is held back earlier
    /// than its timer; see [`Self::note_content_due`].
    content_due_wake: Notify,
    /// OR-3: the timer the due-content task armed last; see
    /// [`Self::publish_content_deadline`].
    content_deadline: watch::Sender<Option<u64>>,
    /// SP-4: how many of the store's relayed commits are on disk, as the
    /// relayed flusher last found; see [`Self::relayed_durable`].
    relayed_durable: watch::Sender<u64>,
    /// SW-16: the store's relayed epoch whose reopen this runtime handled;
    /// see [`Self::forget_what_a_store_reopen_lost`].
    store_epoch: Mutex<u64>,
    /// ADR 0055 plan slice S37c: the local account's Space directory, folded
    /// from the account view it was read from; see
    /// [`super::ScopedRoomUseCases::space_directory`].
    space_directory: Mutex<Option<super::space_directory::CachedSpaceDirectory>>,
    /// ADR 0055 plan slice S37f: per Space known only from the directory,
    /// how the session runtime is getting on with it; see
    /// [`Self::bootstrap_report`].
    bootstraps: Mutex<BTreeMap<RoomId, BootstrapReport>>,
    /// Plan slice S40: the local account's blocks as last read; see
    /// [`Self::blocks`].
    blocks: super::blocks::ScopedBlocks,
    /// Test round 1, T34: the word filter's compiled matchers and what each
    /// message revision matched; see [`Self::word_filters`].
    word_filters: super::word_filter::ScopedWordFilters,
    /// 6e E2 and E3: the work and surge mode of the joins through this
    /// device's links; see [`Self::join_guard`].
    join_guard: super::join_guard::JoinGuard,
    /// SR-A1: each room's repairs and topic pulls across its sessions; see
    /// [`Self::repairs`].
    repairs: super::repair::Repairs,
    /// R-NET-1: the endpoints the account's router gives a handshake budget
    /// of their own; see [`Self::known_peers`].
    known_peers: hub_net::KnownPeerEndpoints,
    /// PB-A (Phase B item 1): each room's admission queue; see
    /// [`Self::admission_queues`].
    admission_queues: super::admission::AdmissionQueues,
    /// PB-A (review M2): the rooms whose trailing sweep is armed, at most
    /// one each; see [`Self::arm_trailing_sweep`].
    trailing_sweeps: Mutex<BTreeSet<RoomId>>,
    /// Test-only (PB-A, review M1): how many passes the content step of the
    /// last admission ran; see [`Self::content_passes`].
    #[cfg(test)]
    content_passes: std::sync::atomic::AtomicUsize,
    /// Test-only (SR-A1): per room, the most operations its pending buffer
    /// held after any admission; see [`Self::pending_peak`].
    #[cfg(test)]
    pending_peaks: Mutex<BTreeMap<RoomId, usize>>,
    /// Test-only (PB-A): when an admission's commit newly admitted each
    /// operation; see [`Self::admitted_at`].
    #[cfg(test)]
    admitted_stamps: Mutex<AdmittedStamps>,
    /// Test-only: how many times arrivals handed each operation to admission
    /// (`super::admission`), what the gossip tests bound per delivered
    /// message.
    #[cfg(test)]
    admissions: Mutex<BTreeMap<hub_core::ids::RoomOperationId, u64>>,
    /// Test-only: the content index writer's knobs (`super::index`).
    #[cfg(test)]
    index_knobs: super::index::IndexTestKnobs,
}

impl ScopedRoomRuntime {
    pub(crate) fn invalidate_dashboard(&self, scopes: &[crate::StateInvalidationScope]) {
        self.dashboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .invalidate(scopes);
    }

    /// The bot swarm's memory breakdown (`crate::swarm_hooks`): the entries
    /// of the in-memory tables this runtime keeps across every Space, by
    /// name. Each lock is taken alone, so the counts are of slightly
    /// different moments.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) fn swarm_memory_components(&self) -> Vec<(&'static str, usize)> {
        fn len<T>(table: &Mutex<T>, count: impl FnOnce(&T) -> usize) -> usize {
            count(&*table.lock().unwrap_or_else(PoisonError::into_inner))
        }
        // The rooms' own tables are read after the registry's lock is let go.
        let rooms: Vec<gossip::ScopedGossipRoom> = self
            .gossip_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let (mut seen, mut digests, mut recent) = (0, 0, 0);
        for room in &rooms {
            let (room_seen, room_digests, room_recent) = room.swarm_entries();
            seen += room_seen;
            digests += room_digests;
            recent += room_recent;
        }
        let gossip_rooms = rooms.len();
        let (presence_rooms, presence_held, presence_last_seen, presence_shown) =
            self.space_presence.swarm_entries();
        let (governance_rooms, governance_records) = self.governances.swarm_entries();
        vec![
            ("authorities", len(&self.authorities, |map| map.len())),
            (
                "unadmitted_authorities",
                len(&self.unadmitted, |queue| queue.len()),
            ),
            (
                "authority_cache_accounts",
                self.authority_cache.swarm_entries(),
            ),
            (
                "own_read_ready",
                len(&self.own_read_ready, |queue| queue.len()),
            ),
            ("pending_rooms", len(&self.pending, |map| map.len())),
            ("live_broadcast_rooms", len(&self.live, |map| map.len())),
            (
                "channel_epoch_keys",
                len(&self.channel_epoch_keys, |cache| cache.keys.len()),
            ),
            ("audience_roots", len(&self.audience_roots, |map| map.len())),
            (
                "caught_up_topics",
                len(&self.caught_up_topics, |set| set.len()),
            ),
            (
                "caught_up_digest_topics",
                len(&self.caught_up, |map| {
                    map.values().map(|set| set.len()).sum()
                }),
            ),
            ("keys_wanted", len(&self.keys_wanted, |set| set.len())),
            (
                "stale_expired_operations",
                len(&self.stale_expired, |map| {
                    map.values().map(|queue| queue.len()).sum()
                }),
            ),
            (
                "equal_exchanges",
                len(&self.equal_exchanges, |map| map.len()),
            ),
            (
                "complete_channels",
                len(&self.complete_channels, |map| map.len()),
            ),
            ("bootstraps", len(&self.bootstraps, |map| map.len())),
            (
                "exchanged_rooms",
                len(&self.exchanged_rooms, |rooms| rooms.len()),
            ),
            ("gossip_rooms", gossip_rooms),
            ("gossip_seen_operations", seen),
            ("gossip_cached_digests", digests),
            ("gossip_recent_operations", recent),
            ("presence_rooms", presence_rooms),
            ("presence_device_states", presence_held),
            ("presence_last_seen", presence_last_seen),
            ("presence_shown", presence_shown),
            // B2: the Spaces whose governance graph and state are loaded,
            // and the records their evaluators hold.
            ("governance_rooms", governance_rooms),
            ("governance_records", governance_records),
        ]
    }

    pub(super) fn group_calls(&self) -> &super::group_calls::GroupCalls {
        &self.group_calls
    }

    pub(super) fn local_member_cap(&self) -> usize {
        #[cfg(test)]
        {
            let cap = self
                .local_member_cap
                .load(std::sync::atomic::Ordering::Relaxed);
            if cap != 0 {
                return cap;
            }
        }
        hub_core::limits::MAX_SPACE_MEMBERS
    }

    #[cfg(test)]
    pub(super) fn set_local_member_cap(&self, cap: usize) {
        assert!(cap > 0);
        self.local_member_cap
            .store(cap, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn own_read_ready(&self, account: AccountId, room: RoomId) -> bool {
        self.own_read_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|(held_account, held_room, _)| (*held_account, *held_room) == (account, room))
    }

    pub(super) fn own_read_ready_at_revision(
        &self,
        account: AccountId,
        room: RoomId,
        revision: hub_store::RoomScopedReadHintEvidence,
    ) -> bool {
        self.own_read_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(account, room, revision))
    }

    #[cfg(test)]
    pub(super) fn note_own_read_ready(&self, account: AccountId, room: RoomId) {
        self.note_own_read_ready_at_revision(
            account,
            room,
            hub_store::RoomScopedReadHintEvidence::default(),
        );
    }

    pub(super) fn note_own_read_ready_at_revision(
        &self,
        account: AccountId,
        room: RoomId,
        revision: hub_store::RoomScopedReadHintEvidence,
    ) {
        let mut ready = self
            .own_read_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        ready.retain(|(held_account, held_room, _)| (*held_account, *held_room) != (account, room));
        if ready.len() >= 128 {
            ready.pop_front();
        }
        ready.push_back((account, room, revision));
    }

    pub(super) fn invalidate_own_read_ready(&self, account: AccountId, room: RoomId) {
        self.own_read_ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(held_account, held_room, _)| (*held_account, *held_room) != (account, room));
    }

    /// R-SYNC-6: holds the authority a `Requester` or `Invitee` handshake brought, in memory
    /// only, until its account is admitted ([`Self::take_unadmitted`]). Bounded by
    /// [`MAX_UNADMITTED_AUTHORITIES`], the oldest dropped first: a stranger flood costs no store
    /// space, and an evicted requester only handshakes again.
    pub(super) fn hold_unadmitted(&self, authority: Arc<AcceptedRoomAccountAuthority>) {
        hold_in(&self.unadmitted, authority);
    }

    /// Notes that this device just joined `room` through `issuer`'s device at `endpoint`: until
    /// its history arrives it may hold nothing of the Space, so a member dialing it is a
    /// `CatchUp` peer, whose catch-up must bring the Space to it rather than wait for a proof
    /// only the Space's state could judge, and the session runtime redials `issuer` while it
    /// holds nothing. Kept for [`JOINING_SPAN`], at most [`MAX_JOINING`] Spaces.
    pub(super) fn note_joining(
        &self,
        room: RoomId,
        issuer: AccountId,
        endpoint: hub_core::ids::IrohEndpointId,
    ) {
        let mut joining = self.joining.lock().unwrap_or_else(PoisonError::into_inner);
        let now = tokio::time::Instant::now();
        joining.retain(|_, (at, _, _)| now.saturating_duration_since(*at) < JOINING_SPAN);
        if joining.len() >= MAX_JOINING
            && let Some(oldest) = joining
                .iter()
                .min_by_key(|(_, (at, _, _))| *at)
                .map(|(room, _)| *room)
        {
            joining.remove(&oldest);
        }
        joining.insert(room, (now, issuer, endpoint));
    }

    /// The issuer this device joined `room` through, within [`JOINING_SPAN`].
    pub(super) fn joining_issuer(&self, room: RoomId) -> Option<AccountId> {
        self.joining
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room)
            .filter(|(at, _, _)| at.elapsed() < JOINING_SPAN)
            .map(|(_, issuer, _)| *issuer)
    }

    /// Every Space joined within [`JOINING_SPAN`], with the issuer it joined through.
    pub(super) fn joining_issuers(
        &self,
    ) -> Vec<(RoomId, AccountId, hub_core::ids::IrohEndpointId)> {
        self.joining
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, (at, _, _))| at.elapsed() < JOINING_SPAN)
            .map(|(room, (_, issuer, endpoint))| (*room, *issuer, *endpoint))
            .collect()
    }

    /// [`Self::hold_unadmitted`] for a `CatchUp` peer, in its own book.
    pub(super) fn hold_catch_up_unadmitted(&self, authority: Arc<AcceptedRoomAccountAuthority>) {
        hold_in(&self.catch_up_unadmitted, authority);
    }

    /// Verified handshake authority, still memory-only until membership is admitted. A pair
    /// sits in one of the two books only: its handshake's visibility chose which.
    pub(super) fn held_unadmitted(
        &self,
        room: RoomId,
        account: AccountId,
    ) -> Option<Arc<AcceptedRoomAccountAuthority>> {
        [&self.unadmitted, &self.catch_up_unadmitted]
            .into_iter()
            .find_map(|book| {
                book.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .find(|held| (held.room_id(), held.account_id()) == (room, account))
                    .cloned()
            })
    }

    /// The authority held for `account_id` in `room_id`, removed from the book.
    pub(super) fn take_unadmitted(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Option<Arc<AcceptedRoomAccountAuthority>> {
        [&self.unadmitted, &self.catch_up_unadmitted]
            .into_iter()
            .find_map(|book| {
                let mut book = book.lock().unwrap_or_else(PoisonError::into_inner);
                let index = book.iter().position(|held| {
                    (held.room_id(), held.account_id()) == (room_id, account_id)
                })?;
                book.remove(index)
            })
    }

    /// ADR 0062 R6: remembers `authority`'s current manifest for its room when its account
    /// removed a device, the newest [`hub_core::room_scoped_session::ROOM_SCOPED_AUTHORITY_HEADS`]
    /// accounts by id kept.
    pub(super) fn note_removal_head(&self, authority: &AcceptedRoomAccountAuthority) {
        if authority.removed_devices().next().is_none() {
            return;
        }
        let mut heads = self
            .removal_heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let room = heads.entry(authority.room_id()).or_default();
        room.insert(
            authority.account_id(),
            authority.current_manifest().manifest_id,
        );
        while room.len() > hub_core::room_scoped_session::ROOM_SCOPED_AUTHORITY_HEADS {
            room.pop_first();
        }
    }

    /// ADR 0062 R6: the removal heads of `room_id` ([`Self::note_removal_head`]).
    pub(super) fn removal_heads(
        &self,
        room_id: RoomId,
    ) -> Vec<hub_core::room_scoped_session::RoomScopedAuthorityHead> {
        let heads = self
            .removal_heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        heads
            .get(&room_id)
            .into_iter()
            .flatten()
            .map(|(account_id, manifest_id)| {
                hub_core::room_scoped_session::RoomScopedAuthorityHead {
                    account_id: *account_id,
                    manifest_id: *manifest_id,
                }
            })
            .collect()
    }

    /// The commitment of the authority registered for each of `accounts` in
    /// `room_id`, in order, under one lock of the registry.
    pub(super) fn registered_commitments(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Vec<Option<hub_core::manifest_authority::ManifestAuthorityCommitment>> {
        let authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        accounts
            .iter()
            .map(|account_id| {
                authorities
                    .get(&(room_id, *account_id))
                    .map(|authority| authority.commitment().clone())
            })
            .collect()
    }

    pub(super) fn register(&self, authority: Arc<AcceptedRoomAccountAuthority>) {
        self.note_removal_head(&authority);
        let key = (authority.room_id(), authority.account_id());
        let mut authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let changed = authorities
            .get(&key)
            .is_none_or(|old| old.commitment() != authority.commitment());
        authorities.insert(key, authority);
        drop(authorities);
        if changed {
            self.authority_changes.publish(key.1);
        }
    }

    /// Test-only: drops the authority registered for `account_id` in
    /// `room_id`, as a device that admitted the account's governance by
    /// another's handed authority holds none of its own.
    #[cfg(test)]
    pub(super) fn forget_authority_for_test(&self, room_id: RoomId, account_id: AccountId) {
        self.authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(room_id, account_id));
    }

    /// The authority registered for this room/account pair, validated once
    /// when it was built. `None` when nothing is registered, never a bare
    /// missing-value error, so the caller decides how to classify that
    /// absence (see `ScopedRoomError::AuthorityUnavailable`).
    pub(super) fn registered(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Option<Arc<AcceptedRoomAccountAuthority>> {
        let authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        authorities.get(&(room_id, account_id)).cloned()
    }

    /// ADR 0055 plan slice P3: the cache every authority resolved from the
    /// store goes through (`super::authority_cache`).
    pub(super) const fn authority_cache(&self) -> &super::authority_cache::AuthorityCache {
        &self.authority_cache
    }

    /// Audit NET-02 follow-up: the one budget every closure this app
    /// receives reserves its declared bytes in (`super::authority_budget`).
    pub(super) const fn authority_reception(
        &self,
    ) -> &super::authority_budget::AuthorityReceptionBudget {
        &self.authority_reception
    }

    /// The local account id (ADR 0055 plan slice P3), read from `store`'s
    /// local identity the first time it names one and remembered for this
    /// app's lifetime after: a store's local identity is installed at most
    /// once -- installing another over it is refused -- and never removed,
    /// so the id cannot change under a running app, while the read audits
    /// the identity against the vault, governance and manifests each time.
    /// Its absence is never remembered: until an account exists, every call
    /// reads the store again.
    pub(super) fn local_account_id(&self, store: &Store) -> Result<AccountId, ScopedRoomError> {
        if let Some(account_id) = self.local_account_id.get() {
            return Ok(*account_id);
        }
        let account_id = store
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id();
        Ok(*self.local_account_id.get_or_init(|| account_id))
    }

    /// A copy of the room's currently buffered pending operations (each with
    /// its own companion objects), left in place. Reading without removing
    /// means an error partway through `import_operations` never silently
    /// drops operations a previous call had already accepted as pending.
    pub(super) fn peek_pending(&self, room_id: RoomId) -> Vec<PendingScopedOperation> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .get(&room_id)
            .map(|room| room.entries.clone())
            .unwrap_or_default()
    }

    /// Runs `update` over the room's pending buffer in place, under its
    /// lock, with no copy of it (ADR 0055 plan slice S37d); an empty buffer
    /// left behind removes the room's entry. The companion-object bound of
    /// [`Self::set_pending`] needs no check: `update` only ever removes or
    /// changes entries. PB-A: the wake-up index follows what `update`
    /// removed.
    pub(super) fn update_pending<R>(
        &self,
        room_id: RoomId,
        update: impl FnOnce(&mut Vec<PendingScopedOperation>) -> R,
    ) -> R {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let room = pending.entry(room_id).or_default();
        let before = room.entries.len();
        let result = update(&mut room.entries);
        if room.entries.len() != before {
            room.reindex();
        }
        if room.entries.is_empty() {
            pending.remove(&room_id);
        }
        result
    }

    /// PB-A (Phase B item 2): whether an admission of `room_id` in woken
    /// mode at `now` judges the room's whole pending buffer: once
    /// [`PENDING_SWEEP_INTERVAL`] passed since one last did, once
    /// [`PENDING_SWEEP_GROUPS`] admissions judged only part of it, or once an
    /// admission moved the room's governance since. An empty buffer is swept
    /// for nothing.
    pub(super) fn pending_sweep_due(&self, room_id: RoomId, now: tokio::time::Instant) -> bool {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .get(&room_id)
            .is_none_or(|room| room.next_sweep(now).is_none())
    }

    /// PB-A (Phase B item 2): makes the next admission of `room_id` judge its
    /// whole pending buffer.
    pub(super) fn request_pending_sweep(&self, room_id: RoomId) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = pending.get_mut(&room_id) {
            room.sweep_requested = true;
        }
    }

    /// PB-A (review M2): arms `room_id`'s trailing sweep -- the admission of
    /// its whole pending buffer that follows, with no further traffic, one
    /// that judged only part of it -- unless one is armed already or the
    /// buffer is empty; whether it did. At most one is armed per room, until
    /// it wakes ([`Self::trailing_sweep`]).
    pub(super) fn arm_trailing_sweep(&self, room_id: RoomId) -> bool {
        // The armed set is locked first, here and when a trailing sweep
        // wakes, so none misses what an admission leaves meanwhile.
        let mut armed = self
            .trailing_sweeps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let buffered = {
            let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending
                .get(&room_id)
                .is_some_and(|room| !room.entries.is_empty())
        };
        buffered && armed.insert(room_id)
    }

    /// PB-A (review M2): what `room_id`'s armed trailing sweep does, woken at
    /// `now` ([`TrailingSweep`]); it is disarmed unless it waits on.
    pub(super) fn trailing_sweep(
        &self,
        room_id: RoomId,
        now: tokio::time::Instant,
    ) -> TrailingSweep {
        let mut armed = self
            .trailing_sweeps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let step = {
            let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            match pending.get(&room_id) {
                Some(room) if !room.entries.is_empty() => match room.next_sweep(now) {
                    Some(due) => TrailingSweep::Wait(due),
                    None => TrailingSweep::Run,
                },
                _ => TrailingSweep::Done,
            }
        };
        if !matches!(step, TrailingSweep::Wait(_)) {
            armed.remove(&room_id);
        }
        step
    }

    /// PB-A (Phase B item 2, review M1): copies of the entries of `room_id`'s
    /// pending buffer that `operation_ids` wake, oldest first: each that is
    /// one of them -- handed to admission again -- or waits on one of them,
    /// or on one this wakes in turn, so a buffered chain wakes whole, however
    /// long, and joins one pass of its admission in chain order. Bounded by
    /// the buffer: each entry is visited once.
    pub(super) fn pending_woken_by<'a>(
        &self,
        room_id: RoomId,
        operation_ids: impl IntoIterator<Item = &'a RoomOperationId>,
    ) -> Vec<PendingScopedOperation> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = pending.get(&room_id) else {
            return Vec::new();
        };
        let mut woken: BTreeSet<RoomOperationId> = BTreeSet::new();
        let mut walk: VecDeque<RoomOperationId> = VecDeque::new();
        for operation_id in operation_ids {
            if woken.insert(*operation_id) {
                walk.push_back(*operation_id);
            }
        }
        while let Some(operation_id) = walk.pop_front() {
            for waiter in room.waiters.get(&operation_id).into_iter().flatten() {
                if woken.insert(*waiter) {
                    walk.push_back(*waiter);
                }
            }
        }
        room.entries
            .iter()
            .filter(|entry| woken.contains(&entry.operation.unsigned.operation_id))
            .cloned()
            .collect()
    }

    /// Test-only (PB-A): makes every entry of `room_id`'s pending buffer wait
    /// on nothing an operation id names, as one waiting on more than
    /// [`MAX_PENDING_WAITS_PER_ENTRY`] does.
    #[cfg(test)]
    pub(super) fn forget_pending_waits(&self, room_id: RoomId) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = pending.get_mut(&room_id) {
            for entry in &mut room.entries {
                entry.waits_on.clear();
            }
            room.reindex();
        }
    }

    /// PB-A (Phase B item 2): copies of the entries of `room_id`'s pending
    /// buffer `keep` picks, oldest first.
    pub(super) fn pending_where(
        &self,
        room_id: RoomId,
        keep: impl Fn(&PendingScopedOperation) -> bool,
    ) -> Vec<PendingScopedOperation> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .get(&room_id)
            .map(|room| {
                room.entries
                    .iter()
                    .filter(|entry| keep(entry))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// PB-A (Phase B item 2): every operation `room_id`'s pending buffer
    /// holds.
    pub(super) fn pending_ids(&self, room_id: RoomId) -> BTreeSet<RoomOperationId> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending
            .get(&room_id)
            .map(|room| {
                room.entries
                    .iter()
                    .map(|entry| entry.operation.unsigned.operation_id)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// PB-A (Phase B item 2): applies what one admission of `room_id` that
    /// judged only part of the pending buffer decided. Every entry of
    /// `touched` -- what it was handed, and what it took from the buffer --
    /// is replaced by its own entry in `updated`, still pending there, or
    /// else leaves; an entry of `updated` the buffer did not hold joins at
    /// its end. Then every entry waiting on an operation of `dropped`, which
    /// the admission dropped unadmitted, leaves with what waits on it in
    /// turn; the oldest entries past [`MAX_PENDING_IMPORT_OPERATIONS`] leave
    /// with what waits on them; and the oldest past the object bound leave,
    /// as [`Self::set_pending`] evicts them. The admission reports what this
    /// dropped ([`AppliedPending`]).
    pub(super) fn apply_pending(
        &self,
        room_id: RoomId,
        touched: &BTreeSet<RoomOperationId>,
        updated: Vec<PendingScopedOperation>,
        dropped: &BTreeSet<RoomOperationId>,
    ) -> AppliedPending {
        let mut applied = AppliedPending::default();
        let (evicted, held) = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            let room = pending.entry(room_id).or_default();
            room.groups_since_sweep = room.groups_since_sweep.saturating_add(1);
            let mut fresh: BTreeMap<RoomOperationId, PendingScopedOperation> = BTreeMap::new();
            let mut order = Vec::with_capacity(updated.len());
            for entry in updated {
                let operation_id = entry.operation.unsigned.operation_id;
                order.push(operation_id);
                fresh.insert(operation_id, entry);
            }
            let mut entries = Vec::with_capacity(room.entries.len() + fresh.len());
            for entry in std::mem::take(&mut room.entries) {
                let operation_id = entry.operation.unsigned.operation_id;
                if let Some(replacement) = fresh.remove(&operation_id) {
                    entries.push(replacement);
                } else if !touched.contains(&operation_id) {
                    entries.push(entry);
                }
            }
            entries.extend(
                order
                    .into_iter()
                    .filter_map(|operation_id| fresh.remove(&operation_id)),
            );
            room.entries = entries;
            room.reindex();
            // What waited on an operation the admission dropped goes with it.
            let dependents = room.dependents_of(dropped.iter().copied());
            let gone: BTreeSet<RoomOperationId> = dependents
                .iter()
                .map(|(operation_id, _)| *operation_id)
                .collect();
            room.entries
                .retain(|entry| !gone.contains(&entry.operation.unsigned.operation_id));
            applied.dependency_dropped = dependents;
            // The buffer's own bounds (#6: each peer's share first, then the
            // whole buffer's, taken from the peers holding the most): the
            // oldest go, with what waits on them, and each whose signature
            // verified is repaired (SR-A1).
            let over = over_bounds(
                room.entries
                    .iter()
                    .map(|entry| (entry.operation.unsigned.operation_id, entry.origin)),
            );
            if !over.is_empty() {
                room.reindex();
                applied.trimmed = room
                    .entries
                    .iter()
                    .map(|entry| entry.operation.unsigned.operation_id)
                    .filter(|operation_id| over.contains(operation_id))
                    .collect();
                let trimmed_dependents = room.dependents_of(applied.trimmed.iter().copied());
                let mut overflow: BTreeSet<RoomOperationId> =
                    applied.trimmed.iter().copied().collect();
                overflow.extend(
                    trimmed_dependents
                        .iter()
                        .map(|(operation_id, _)| *operation_id),
                );
                applied.dependency_dropped.extend(trimmed_dependents);
                let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut room.entries)
                    .into_iter()
                    .partition(|entry| overflow.contains(&entry.operation.unsigned.operation_id));
                room.entries = kept;
                applied.overflowed.extend(
                    gone.into_iter()
                        .filter(|entry| entry.token.is_some())
                        .map(|entry| (entry.operation, entry.origin)),
                );
            }
            let mut evicted = 0;
            while pending_object_bytes(&room.entries) > MAX_PENDING_IMPORT_OBJECT_BYTES
                && !room.entries.is_empty()
            {
                let entry = room.entries.remove(0);
                evicted += 1;
                if entry.token.is_some() {
                    applied.overflowed.push((entry.operation, entry.origin));
                }
            }
            room.reindex();
            applied.ids = room
                .entries
                .iter()
                .map(|entry| entry.operation.unsigned.operation_id)
                .collect();
            let held = room.entries.len();
            if held == 0 {
                pending.remove(&room_id);
            }
            (evicted, held)
        };
        #[cfg(test)]
        {
            let mut peaks = self
                .pending_peaks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let peak = peaks.entry(room_id).or_insert(0);
            *peak = (*peak).max(held);
        }
        #[cfg(not(test))]
        let _ = held;
        self.note_pending_drops(
            room_id,
            applied.dependency_dropped.len() + applied.trimmed.len() + evicted,
        );
        applied
    }

    /// ADR 0055 plan slice S37d: remembers that an admission dropped each of
    /// `operation_ids` in `room_id` because its author's manifest never
    /// arrived, so the same operation offered again while the manifest is
    /// still unknown is rejected at once rather than waiting the whole
    /// bound over, which a chase fetching it back would otherwise repeat
    /// forever. Bounded per room; the oldest is forgotten first.
    pub(super) fn note_stale_expired(
        &self,
        room_id: RoomId,
        operation_ids: impl IntoIterator<Item = RoomOperationId>,
    ) {
        let mut expired = self
            .stale_expired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let remembered = expired.entry(room_id).or_default();
        for operation_id in operation_ids {
            if remembered.contains(&operation_id) {
                continue;
            }
            if remembered.len() == MAX_STALE_EXPIRED_PER_ROOM {
                remembered.pop_front();
            }
            remembered.push_back(operation_id);
        }
    }

    /// Whether an admission of `room_id` dropped `operation_id` because its
    /// author's manifest never arrived ([`Self::note_stale_expired`]).
    pub(super) fn stale_expired(&self, room_id: RoomId, operation_id: RoomOperationId) -> bool {
        let expired = self
            .stale_expired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        expired
            .get(&room_id)
            .is_some_and(|remembered| remembered.contains(&operation_id))
    }

    /// ADR 0055 plan slice S46g: counts `count` more operations `room_id`'s
    /// pending buffer dropped unadmitted -- trimmed past its bound, expired,
    /// or dropped with what they wait on.
    pub(super) fn note_pending_drops(&self, room_id: RoomId, count: usize) {
        if count == 0 {
            return;
        }
        let mut drops = self
            .pending_drops
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let dropped = drops.entry(room_id).or_insert(0);
        *dropped = dropped.saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        tracing::debug!(
            room = %crate::latency_trace::Short(room_id.as_bytes()),
            count,
            total = *dropped,
            "scoped admission: the pending buffer dropped operations unadmitted"
        );
    }

    /// ADR 0055 plan slice S46g: how many operations `room_id`'s pending
    /// buffer dropped unadmitted so far ([`Self::note_pending_drops`]). A
    /// topic pull counts as a catch-up only when this did not grow while it
    /// ran (`super::sync`'s "Topic pulls").
    pub(super) fn pending_drops(&self, room_id: RoomId) -> u64 {
        let drops = self
            .pending_drops
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        drops.get(&room_id).copied().unwrap_or(0)
    }

    /// SP-4: publishes `durable`, how many of the store's relayed commits are
    /// on disk now, waking every session holding delivery evidence back
    /// (`super::writer`). It never goes down.
    pub(super) fn publish_relayed_durable(&self, durable: u64) {
        self.relayed_durable.send_if_modified(|published| {
            let moved = durable > *published;
            *published = (*published).max(durable);
            moved
        });
    }

    /// SW-16: the store opened its database again in place after an I/O
    /// error, as relayed epoch `epoch`, losing every relayed commit not on
    /// disk then -- operations, index rows, key bundles, member profile
    /// cards, last seen. What this runtime keeps of what the database held
    /// goes with them, once per epoch, so the next push, pull and digest
    /// round read the store again: each room's gossip duplicate table and
    /// cached digests, which would drop the lost operations as already
    /// admitted and state heads the store no longer holds; the topics found
    /// caught up, which a device loss waits for, and those whose first
    /// catch-up settled; the channels whose keys were found complete; the
    /// epochs whose grants failed to open; the accepted authorities; and
    /// each Space's member profile names, so the cards the store lost are
    /// asked for again. Each room's governance evaluator is loaded again at
    /// its first use after the reopen (`super::governance`). Returns whether
    /// `epoch` was new.
    pub(super) fn forget_what_a_store_reopen_lost(&self, epoch: u64) -> bool {
        {
            let mut handled = self
                .store_epoch
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if *handled >= epoch {
                return false;
            }
            *handled = epoch;
        }
        let rooms: Vec<gossip::ScopedGossipRoom> = self
            .gossip_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for room in rooms {
            room.forget_what_the_store_lost();
        }
        self.caught_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.opened_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.caught_up_topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.complete_channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.epoch_key_failures.forget_what_the_store_lost();
        self.authority_cache.forget_what_the_store_lost();
        self.member_profiles.forget_what_the_store_lost();
        *self
            .dashboard
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Default::default();
        *self
            .pin_projection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Default::default();
        true
    }

    /// SP-4: how many of the store's relayed commits are on disk, as last
    /// published, and every later publication.
    pub(super) fn relayed_durable(&self) -> watch::Receiver<u64> {
        self.relayed_durable.subscribe()
    }

    /// OR-3: `room_id`'s index holds content back until `created_at_ms`
    /// (`super::index::ContentStanding::NotDue`): the room's earliest such
    /// time is kept, so a release runs once it is due. One earlier than every
    /// held time so far wakes the due-content task to move its timer
    /// (`super::due_content`).
    pub(super) fn note_content_due(&self, room_id: RoomId, created_at_ms: u64) {
        let earlier = {
            let mut due = self
                .content_due
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let earliest = due.values().min().copied();
            due.entry(room_id)
                .and_modify(|held| *held = (*held).min(created_at_ms))
                .or_insert(created_at_ms);
            earliest.is_none_or(|earliest| created_at_ms < earliest)
        };
        if earlier {
            self.content_due_wake.notify_one();
        }
    }

    /// OR-3: the earliest time any room holds content back until, `None`
    /// while none holds any.
    pub(super) fn earliest_content_due(&self) -> Option<u64> {
        self.content_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .min()
            .copied()
    }

    /// OR-3: what wakes the due-content task when content is held back
    /// earlier than its timer (`super::due_content`).
    pub(super) fn content_due_wake(&self) -> &Notify {
        &self.content_due_wake
    }

    /// OR-3: the due-content task armed its timer for `deadline_ms`, or none
    /// for `None`; every arming is published, an unchanged one included.
    pub(super) fn publish_content_deadline(&self, deadline_ms: Option<u64>) {
        self.content_deadline.send_replace(deadline_ms);
    }

    /// Test-only: every timer the due-content task arms, as it arms it.
    #[cfg(test)]
    pub(super) fn content_deadline(&self) -> watch::Receiver<Option<u64>> {
        self.content_deadline.subscribe()
    }

    /// OR-3: `room_id`'s earliest held-back time as the store gives it after
    /// a release, `None` once it holds none.
    pub(super) fn set_content_due(&self, room_id: RoomId, created_at_ms: Option<u64>) {
        let mut due = self
            .content_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match created_at_ms {
            Some(created_at_ms) => {
                due.insert(room_id, created_at_ms);
            }
            None => {
                due.remove(&room_id);
            }
        }
    }

    /// OR-3: whether `room_id` holds content back that is due at `now_ms`:
    /// dated at most `ALLOWED_CLOCK_SKEW_MS` past it.
    pub(super) fn content_due_by(&self, room_id: RoomId, now_ms: u64) -> bool {
        let bound = now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        self.content_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&room_id)
            .is_some_and(|earliest| *earliest <= bound)
    }

    /// OR-3: the rooms holding content back that is due at `now_ms`.
    pub(super) fn content_due_rooms(&self, now_ms: u64) -> Vec<RoomId> {
        let bound = now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        self.content_due
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, earliest)| **earliest <= bound)
            .map(|(room_id, _)| *room_id)
            .collect()
    }

    /// ADR 0055 plan slice S37g: remembers how this device's last digest
    /// exchange on `topic` of `room_id` with a peer of another account ended:
    /// `equal`, it held every head the peer held of the topic, which a device
    /// loss waits for (`super::denial`'s "Device losses"). A sibling's digest
    /// is never noted: a fresh device of the same account can be as far
    /// behind as this one. Returns whether the exchange found `topic` caught up where the last
    /// one had not.
    pub(super) fn note_digest_exchange(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        equal: bool,
    ) -> bool {
        let mut caught_up = self
            .caught_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let topics = Arc::make_mut(caught_up.entry(room_id).or_default());
        let newly = if equal {
            topics.insert(topic)
        } else {
            topics.remove(&topic);
            false
        };
        drop(caught_up);
        if equal {
            let mut exchanges = self
                .equal_exchanges
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let count = exchanges.entry((room_id, topic)).or_default();
            *count = count.saturating_add(1);
        }
        newly
    }

    /// P-SPACE-SCALE SS5: notes that the index wrote the key-grant rows of a seal of `room_id`,
    /// a new one or one whose standing changed: every channel of the room found complete before
    /// is checked again ([`Self::channel_keys_complete`]).
    pub(super) fn note_seal_written(&self, room_id: RoomId) {
        let mut generations = self
            .seal_generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let generation = generations.entry(room_id).or_default();
        *generation = generation.wrapping_add(1);
    }

    /// P-SPACE-SCALE SS5: `room_id`'s seal generation ([`Self::note_seal_written`]).
    pub(super) fn seal_generation(&self, room_id: RoomId) -> u64 {
        let generations = self
            .seal_generations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        generations.get(&room_id).copied().unwrap_or(0)
    }

    /// P-SPACE-SCALE SS5: whether `channel_id` of `room_id` was found complete -- its current
    /// epoch fresh and every reader of its whole history holding every epoch -- under exactly
    /// `state` and the room's present seal generation: chat traffic changes neither, so a
    /// manage-channels holder's sends then cost no scan. Not persisted: the first check after a
    /// start scans once.
    pub(super) fn channel_keys_complete(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &Arc<GovernanceState>,
    ) -> bool {
        let seal_generation = self.seal_generation(room_id);
        let complete = self
            .complete_channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        complete.get(&(room_id, channel_id)).is_some_and(|found| {
            found.seal_generation == seal_generation
                && std::ptr::eq(found.state.as_ptr(), Arc::as_ptr(state))
        })
    }

    /// P-SPACE-SCALE SS5: notes `channel_id` of `room_id` complete under `state` and
    /// `seal_generation`, read before the checks that found it so.
    pub(super) fn note_channel_keys_complete(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state: &Arc<GovernanceState>,
        seal_generation: u64,
    ) {
        let mut complete = self
            .complete_channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        complete.insert(
            (room_id, channel_id),
            CompleteChannelKeys {
                state: Arc::downgrade(state),
                seal_generation,
            },
        );
    }

    /// SEC-1: notes that this device saw `channel_id` of `room_id` exposed on
    /// `epoch_id` at `now_ms`, and returns when that exposure was first seen.
    /// The same epoch keeps its first sight; a different one starts afresh.
    pub(super) fn note_exposure(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
        now_ms: u64,
    ) -> u64 {
        let mut seen = self
            .exposure_first_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match seen.entry((room_id, channel_id)) {
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get().0 == epoch_id {
                    entry.get().1
                } else {
                    entry.insert((epoch_id, now_ms));
                    now_ms
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert((epoch_id, now_ms));
                now_ms
            }
        }
    }

    /// SEC-1: when this device first saw `channel_id` of `room_id` exposed on
    /// `epoch_id`; an entry from an earlier epoch is no longer current and is
    /// dropped here.
    pub(super) fn exposure_first_seen(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<u64> {
        let mut seen = self
            .exposure_first_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (room_id, channel_id);
        match seen.get(&key) {
            Some((stored, first_seen_ms)) if *stored == epoch_id => Some(*first_seen_ms),
            Some(_) => {
                seen.remove(&key);
                None
            }
            None => None,
        }
    }

    /// SEC-1: forgets `channel_id` of `room_id`'s exposure, since it is no
    /// longer exposed or a new epoch already covers it; returns whether an
    /// entry was there.
    pub(super) fn forget_exposure(&self, room_id: RoomId, channel_id: RoomChannelId) -> bool {
        self.exposure_first_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(room_id, channel_id))
            .is_some()
    }

    /// SEC-1: the earliest first-seen time of `room_id`'s exposures that is
    /// later than `after_ms`, for the watcher to arm the next notice after one
    /// fell due.
    pub(super) fn next_exposure_first_seen(&self, room_id: RoomId, after_ms: u64) -> Option<u64> {
        self.exposure_first_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|((room, _), _)| *room == room_id)
            .map(|(_, (_, first_seen_ms))| *first_seen_ms)
            .filter(|first_seen_ms| *first_seen_ms > after_ms)
            .min()
    }

    /// P-SPACE-SCALE SS6: how many equal digest exchanges on `topic` of `room_id` with a peer of
    /// another account this device has had ([`Self::note_digest_exchange`]). A sweep step
    /// deferred by its rank acts only once this grew after it was deferred: what an earlier rank
    /// sealed has then had its chance to arrive (`super::sweep`'s "Who acts").
    pub(super) fn equal_exchanges(&self, room_id: RoomId, topic: RoomScopeId) -> u64 {
        let exchanges = self
            .equal_exchanges
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        exchanges.get(&(room_id, topic)).copied().unwrap_or(0)
    }

    /// ADR 0062 N1: a session opening of `room_id` with a peer of another account completed:
    /// this device holds every scope of the room that peer shows it, every channel authority
    /// scope it may read among them. Returns whether it is the room's first.
    pub(super) fn note_room_opened(&self, room_id: RoomId) -> bool {
        self.opened_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(room_id)
    }

    /// Whether a session opening of `room_id` with a peer of another account completed
    /// ([`Self::note_room_opened`]).
    pub(super) fn room_opened(&self, room_id: RoomId) -> bool {
        self.opened_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&room_id)
    }

    /// SPC-02: a session of this process completed its opening exchange in `room_id` -- both
    /// sides acknowledged a whole catalog, so this device holds what the peer showed it and the
    /// peer holds what this device showed. Returns whether it is the room's first since this
    /// process started.
    pub(super) fn note_room_exchanged(&self, room_id: RoomId) -> bool {
        self.exchanged_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(room_id)
    }

    /// Whether a session of this process completed its opening exchange in `room_id`
    /// ([`Self::note_room_exchanged`]).
    pub(super) fn room_exchanged(&self, room_id: RoomId) -> bool {
        self.exchanged_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&room_id)
    }

    /// Whether this device's last digest exchange on `topic` of `room_id`
    /// with a peer of another account found it caught up
    /// ([`Self::note_digest_exchange`]).
    pub(super) fn caught_up(&self, room_id: RoomId, topic: RoomScopeId) -> bool {
        let caught_up = self
            .caught_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        caught_up
            .get(&room_id)
            .is_some_and(|topics| topics.contains(&topic))
    }

    /// Replaces the room's pending buffer wholesale with the outcome of one
    /// completed `import_operations` round. An empty list removes the entry
    /// rather than storing an empty `Vec`. If the combined companion-object
    /// bytes across `entries` would exceed
    /// [`MAX_PENDING_IMPORT_OBJECT_BYTES`], the oldest whole entries (in
    /// `entries`' own order) are evicted -- operation and objects together
    /// -- until back within bound, per that constant's own doc comment. SR-A1:
    /// returns the evicted operations whose signatures verified, which the
    /// caller schedules for repair (`super::repair`). PB-A: the caller judged
    /// the whole buffer, which counts as the room's latest sweep.
    pub(super) fn set_pending(
        &self,
        room_id: RoomId,
        mut entries: Vec<PendingScopedOperation>,
    ) -> Vec<SignedRoomScopedOperation> {
        let mut evicted = Vec::new();
        let mut dropped = 0;
        while pending_object_bytes(&entries) > MAX_PENDING_IMPORT_OBJECT_BYTES
            && !entries.is_empty()
        {
            let entry = entries.remove(0);
            dropped += 1;
            if entry.token.is_some() {
                evicted.push(entry.operation);
            }
        }
        self.note_pending_drops(room_id, dropped);
        #[cfg(test)]
        {
            let mut peaks = self
                .pending_peaks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let peak = peaks.entry(room_id).or_insert(0);
            *peak = (*peak).max(entries.len());
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.is_empty() {
            pending.remove(&room_id);
        } else {
            let room = pending.entry(room_id).or_default();
            room.entries = entries;
            room.reindex();
            room.last_sweep = Some(tokio::time::Instant::now());
            room.sweep_requested = false;
            room.groups_since_sweep = 0;
        }
        evicted
    }

    /// Test-only (PB-A, review M1): records how many passes the content step
    /// of an admission ran.
    #[cfg(test)]
    pub(super) fn note_content_passes(&self, passes: usize) {
        self.content_passes
            .store(passes, std::sync::atomic::Ordering::SeqCst);
    }

    /// Test-only (PB-A, review M1): how many passes the content step of the
    /// last admission ran.
    #[cfg(test)]
    pub(super) fn content_passes(&self) -> usize {
        self.content_passes
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Test-only (SR-A1): the most operations `room_id`'s pending buffer
    /// held after any admission.
    #[cfg(test)]
    pub(super) fn pending_peak(&self, room_id: RoomId) -> usize {
        let peaks = self
            .pending_peaks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        peaks.get(&room_id).copied().unwrap_or(0)
    }

    /// Test-only (PB-A): stamps `operations`, which an admission's commit
    /// newly admitted, as admitted `at`.
    #[cfg(test)]
    pub(super) fn note_admitted_at(
        &self,
        operations: impl IntoIterator<Item = RoomOperationId>,
        at: tokio::time::Instant,
    ) {
        let mut stamps = self
            .admitted_stamps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for operation_id in operations {
            if stamps.at.insert(operation_id, at).is_none() {
                stamps.order.push_back(operation_id);
            }
            if stamps.order.len() > MAX_ADMITTED_STAMPS
                && let Some(oldest) = stamps.order.pop_front()
            {
                stamps.at.remove(&oldest);
            }
        }
    }

    /// Test-only (PB-A): when an admission's commit newly admitted
    /// `operation_id`, on the tokio clock -- when it was delivered here, not
    /// when a subscriber to the room's live admissions saw it -- if this app
    /// admitted it among its last [`MAX_ADMITTED_STAMPS`].
    #[cfg(test)]
    pub(super) fn admitted_at(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<tokio::time::Instant> {
        let stamps = self
            .admitted_stamps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        stamps.at.get(&operation_id).copied()
    }

    /// Subscribes to `room_id`'s live-admission broadcast, creating it (with
    /// [`SCOPED_ROOM_LIVE_BROADCAST_CAPACITY`]) if this is the first
    /// subscriber. The room's gossip driver and (ADR 0055 plan slice S34d)
    /// its sweep watcher (`super::sweep`) each subscribe as they start, for
    /// their own lifetime.
    pub(super) fn subscribe_live(
        &self,
        room_id: RoomId,
    ) -> broadcast::Receiver<ScopedLiveAdmission> {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        live.entry(room_id)
            .or_insert_with(|| broadcast::channel(SCOPED_ROOM_LIVE_BROADCAST_CAPACITY).0)
            .subscribe()
    }

    /// Publishes one newly admitted batch to every current subscriber of
    /// `room_id`'s live broadcast. A no-op when `admission` names no
    /// operations, or when nobody currently subscribes (the room runs no
    /// gossip driver yet, so no session to push to; the next connected
    /// session's own initial heads exchange will still discover this
    /// content).
    pub(super) fn publish_live(&self, room_id: RoomId, admission: ScopedLiveAdmission) {
        if admission.operations.is_empty() {
            return;
        }
        if admission.operations.iter().any(|live| {
            matches!(
                live.path,
                ScopedAdmissionPath::Broadcast | ScopedAdmissionPath::Pushed { .. }
            )
        }) {
            let channel = admission
                .operations
                .iter()
                .find_map(|live| live.operation.unsigned.id_body.scope.channel_id);
            self.history_backfill
                .live(room_id, channel, tokio::time::Instant::now());
        }
        if admission.operations.iter().any(|live| {
            matches!(
                live.operation.unsigned.id_body.scope.kind,
                hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE
                    | hub_core::room_scope::RoomScopeKind::CHANNEL_AUTHORITY
            )
        }) {
            self.runtime_events
                .publish(ScopedRuntimeEvent::Room(room_id));
        }
        if admission
            .operations
            .iter()
            .any(|live| matches!(live.path, ScopedAdmissionPath::Broadcast))
        {
            self.runtime_events
                .publish(ScopedRuntimeEvent::Authored(room_id));
        }
        self.runtime_events
            .publish(ScopedRuntimeEvent::Activity(room_id));
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        let sender = live
            .entry(room_id)
            .or_insert_with(|| broadcast::channel(SCOPED_ROOM_LIVE_BROADCAST_CAPACITY).0);
        // No receivers is exactly as unexceptional as no subscriber ever
        // having connected; the error carries the dropped value back, which
        // is discarded deliberately.
        let _ = sender.send(admission);
    }

    /// This device's own cached, already-opened key for `epoch_id`, if
    /// [`Self::cache_channel_epoch_key`] has ever stored one this process
    /// run. `None` is never itself meaningful evidence -- see
    /// `super::mod::ScopedRoomUseCases::resolve_channel_epoch_key`'s own
    /// durable fallback.
    pub(super) fn cached_audience_roots(
        &self,
        id: [u8; 32],
    ) -> Option<super::audience_keys::AudienceRoots> {
        self.audience_roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned()
    }
    pub(super) fn cache_audience_roots(
        &self,
        id: [u8; 32],
        keys: (
            hub_crypto::audience_key::AudienceRootKey,
            Option<hub_crypto::audience_key::AudienceHistoryRootKey>,
        ),
    ) -> super::audience_keys::AudienceRoots {
        let mut cache = self
            .audience_roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (key, history) = keys;
        let entry = cache.entry(id).or_insert_with(|| (Arc::new(key), None));
        if entry.1.is_none() {
            entry.1 = history.map(Arc::new);
        }
        entry.clone()
    }

    pub(super) fn cached_channel_epoch_key(
        &self,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<Arc<ChannelEpochKey>> {
        self.channel_epoch_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(epoch_id)
    }

    #[cfg(test)]
    pub(super) fn forget_cached_channel_epoch_keys_for_test(&self) {
        self.channel_epoch_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Caches `key` for `epoch_id` and returns the shared handle every
    /// caller (this one and any later `cached_channel_epoch_key` lookup)
    /// uses from then on for this process run. A concurrent caller that
    /// already cached a (necessarily identical, since `epoch_id` derives
    /// the key's own identity) value keeps that existing entry rather than
    /// being overwritten, so every caller ends up sharing one `Arc`.
    pub(super) fn cache_channel_epoch_key(
        &self,
        epoch_id: ChannelKeyEpochId,
        key: ChannelEpochKey,
    ) -> Arc<ChannelEpochKey> {
        self.channel_epoch_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(epoch_id, key)
    }

    /// ADR 0055 plan slice S46f: the epochs whose sealed grants all failed
    /// to open on this device (`super::derived::EpochKeyFailures`).
    pub(super) const fn epoch_key_failures(&self) -> &super::derived::EpochKeyFailures {
        &self.epoch_key_failures
    }

    /// Whether `topic` of `room_id` had its first catch-up settled (see
    /// `caught_up_topics`).
    pub(super) fn topic_caught_up(&self, room_id: RoomId, topic: RoomScopeId) -> bool {
        self.caught_up_topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(room_id, topic))
    }

    /// Records that `topic` of `room_id` had its first catch-up settled.
    pub(super) fn note_topic_caught_up(&self, room_id: RoomId, topic: RoomScopeId) {
        self.caught_up_topics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((room_id, topic));
    }

    /// ADR 0055 plan slice S23c1: this device's own scoped attachment
    /// permit book (see this field's own doc comment for why it lives
    /// here). `pub(crate)`, unlike every other accessor on this type --
    /// `crate::content_serve` (outside `scoped_room`) needs to reach it
    /// too, to consume at serve time exactly the permit a scoped session's
    /// grant reserved.
    pub(crate) const fn attachment_permits(&self) -> &hub_net::ScopedAttachmentPermitBook {
        &self.attachment_permits
    }

    /// ADR 0055 plan slice S46m: every room's governance
    /// (`super::governance`).
    pub(super) fn governances(&self) -> &Arc<super::governance::RoomGovernances> {
        &self.governances
    }

    /// ADR 0055 plan slice S34f: the introductions a use case asks of the
    /// local account's session runtime once it gives accounts a private
    /// channel (see `super::session_runtime::ScopedIntroductions`).
    pub(super) const fn introductions(&self) -> &super::session_runtime::ScopedIntroductions {
        &self.introductions
    }

    /// Plan slice V4: this app's voice presence -- every voice state it holds
    /// and this device's own participation (`super::voice_presence`).
    pub(super) const fn voice_presence(&self) -> &super::voice_presence::ScopedVoicePresence {
        &self.voice_presence
    }

    /// Plan slice S44e: this app's online presence -- every Space's book,
    /// this device's sharing setting and announcement
    /// (`super::space_presence`).
    pub(super) const fn space_presence(&self) -> &super::space_presence::ScopedSpacePresence {
        &self.space_presence
    }

    /// Plan slice S45b: this app's typing book (`super::typing`).
    pub(super) const fn typing(&self) -> &super::typing::ScopedTyping {
        &self.typing
    }

    /// Plan slice S47b: this app's member profile exchange
    /// (`super::member_profiles`).
    pub(super) const fn member_profiles(&self) -> &super::member_profiles::ScopedMemberProfiles {
        &self.member_profiles
    }

    /// P-PRESENCE-SCALE D2: this app's viewing book (`super::viewing`).
    /// Multi-account Seeder: this app's Space sessions take their permits from `budget`.
    pub(crate) fn use_seeder_budget(&self, budget: Arc<crate::SeederBudget>) {
        let _ = self.seeder_budget.set(budget);
    }

    /// One live session's permit from the seeder budget: `Ok(None)` for an app that is no
    /// seeder, `Err(())` when every seeder permit is taken.
    pub(super) fn seeder_session_permit(
        &self,
    ) -> Result<Option<tokio::sync::OwnedSemaphorePermit>, ()> {
        match self.seeder_budget.get() {
            None => Ok(None),
            Some(budget) => budget.session_permit().map(Some).ok_or(()),
        }
    }

    pub(super) const fn viewing(&self) -> &super::viewing::ScopedViewing {
        &self.viewing
    }

    /// Yapps realtime in text channels (`super::app_live`).
    pub(super) const fn app_live(&self) -> &super::app_live::ScopedAppLive {
        &self.app_live
    }

    /// The scale lab: notes why each operation `report` left pending waits.
    #[cfg(feature = "scale-lab")]
    pub(super) fn lab_note_pending(&self, report: &super::admission::ScopedAdmissionReport) {
        let mut pending = self
            .lab_pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for waiting in &report.pending {
            let missing = match &waiting.reason {
                super::admission::ScopedAdmissionPendingReason::MissingReference { missing } => {
                    missing
                        .iter()
                        .map(|(_, operation_id)| *operation_id)
                        .collect()
                }
                _ => Vec::new(),
            };
            pending.insert(
                waiting.operation_id,
                (format!("{:?}", waiting.reason), missing),
            );
        }
    }

    /// The scale lab: why `operation_id` last waited in a pending buffer,
    /// and the operations it was missing.
    #[cfg(feature = "scale-lab")]
    pub(super) fn lab_pending_reason(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<(String, Vec<RoomOperationId>)> {
        self.lab_pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&operation_id)
            .cloned()
    }

    /// P-PRESENCE-SCALE D4: the mention notices waiting for a session
    /// (`super::mention_notice`).
    pub(super) const fn mentions(&self) -> &super::mention_notice::ScopedMentions {
        &self.mentions
    }

    /// Bot interactions: the calls this device waits on and, for a bot, the calls its script
    /// holds (`super::bot_interactions`).
    pub(super) const fn bot_interactions(&self) -> &super::bot_interactions::ScopedBotInteractions {
        &self.bot_interactions
    }

    /// P-ATTACHMENT-SWARM: this app's holder book
    /// (`super::attachment_holders`).
    pub(super) const fn attachment_holders(
        &self,
    ) -> &super::attachment_holders::ScopedAttachmentHolders {
        &self.attachment_holders
    }

    /// How this device answered the attachment permit requests its sessions
    /// served (`super::attachment_permit`).
    pub(super) const fn attachment_permit_answers(
        &self,
    ) -> &super::attachment_permit::PermitAnswers {
        &self.attachment_permit_answers
    }

    /// The Space downloads waiting for a holder
    /// (`super::attachment_retries`): the account network's retry task works
    /// them off, the projection reads them as waiting.
    pub(crate) const fn attachment_retries(
        &self,
    ) -> &Arc<super::attachment_retries::AttachmentRetryBook> {
        &self.attachment_retries
    }

    /// R-NET-1: the endpoints this app's account router knows. The account
    /// network names the account's devices and its contacts' devices, the
    /// session runtime its Space members'; the account network reaches it
    /// through [`crate::HubApp::known_peer_endpoints`].
    pub(super) const fn known_peers(&self) -> &hub_net::KnownPeerEndpoints {
        &self.known_peers
    }

    /// ADR 0055 plan slice S37e: the authority-change broadcast the sweep
    /// watchers read ([`ScopedAuthorityChanges`]).
    pub(super) fn history_backfill(&self) -> &super::history_backfill::Book {
        &self.history_backfill
    }

    pub(super) fn bundle_sources(&self) -> &super::key_bundle_sources::Sources {
        &self.bundle_sources
    }

    pub(super) const fn authority_changes(&self) -> &ScopedAuthorityChanges {
        &self.authority_changes
    }

    /// ADR 0055 plan slices S37c and S37d: the local account's membership
    /// counter the session runtimes watch ([`ScopedMembershipChanges`]).
    pub(crate) const fn session_priorities(
        &self,
    ) -> &crate::scoped_session_priorities::ScopedSessionPriorityStore {
        &self.session_priorities
    }
    /// Marks `room` for the next pass of every Space session runtime: a candidate a
    /// words-only restore learned (`crate::account_restore::spaces`).
    pub(crate) fn mark_room(&self, room: RoomId) {
        self.runtime_events.publish(ScopedRuntimeEvent::Room(room));
    }
    pub(crate) fn request_push_catchup(&self) {
        self.runtime_events.publish(ScopedRuntimeEvent::PushWake);
    }
    /// Tells every Space session runtime that the phone app's background state changed.
    pub(crate) fn mobile_background_changed(&self) {
        self.runtime_events
            .publish(ScopedRuntimeEvent::MobileBackground);
    }
    pub(crate) fn notify_session_priority_changed(&self, room: RoomId) {
        self.runtime_events
            .publish(ScopedRuntimeEvent::Priority(room));
    }
    pub(super) fn note_pending_mention(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        operation: RoomOperationId,
    ) {
        self.runtime_events
            .publish(ScopedRuntimeEvent::MentionNotice {
                room_id: room,
                channel_id: channel,
                operation_id: operation,
            });
    }
    pub(crate) fn notify_cached_mirror_changed(&self, room: RoomId) {
        self.cached_mirrors.changed(Some(room));
    }
    pub(super) fn cached_mirrors(&self) -> Arc<super::cached_mirror_runtime::CachedMirrorBook> {
        Arc::clone(&self.cached_mirrors)
    }
    /// ROOM-D01 holders: the device-wide whole-bundle fetch slots, shared by
    /// every session; see [`super::key_bundle_holders::HolderFetchSlots`].
    pub(super) fn holder_fetch_slots(&self) -> &super::key_bundle_holders::HolderFetchSlots {
        &self.holder_fetch_slots
    }
    pub(super) const fn runtime_events(&self) -> &ScopedRuntimeEvents {
        &self.runtime_events
    }

    pub(super) const fn membership_changes(&self) -> &ScopedMembershipChanges {
        &self.membership_changes
    }

    pub(super) const fn relay_pin_changes(&self) -> &watch::Sender<u64> {
        &self.relay_pin_changes
    }

    /// R7-4: per Space, the pinned relays the user said to trust, a device-local choice
    /// (`ScopedRoomUseCases::set_relay_trusted_spaces`); in privacy mode only these pins
    /// join the relay choice (`super::infrastructure::space_relay_choice`).
    pub(super) const fn relay_trusted_spaces(
        &self,
    ) -> &Mutex<BTreeMap<RoomId, BTreeSet<iroh::RelayUrl>>> {
        &self.relay_trusted_spaces
    }

    /// #51: the debounce, forward budget and wants of reaction states
    /// (`super::reaction_sync`).
    pub(super) fn reaction_outbox(&self) -> &super::reaction_sync::ReactionOutbox {
        &self.reaction_outbox
    }

    /// Polls: the debounce, forward budget and wants of poll states
    /// (`super::poll_sync`).
    pub(super) fn poll_outbox(&self) -> &super::poll_sync::PollOutbox {
        &self.poll_outbox
    }

    /// Review finding 2: whether this device has not yet asked for a key of
    /// `epoch` (`super::key_wanted::want`), noting that it now has. At most
    /// [`KEYS_WANTED`] exact (epoch, device, generation) requests are kept.
    pub(super) fn note_key_wanted(
        &self,
        epoch: ChannelKeyEpochId,
        device: DeviceId,
        generation: u32,
    ) -> bool {
        let mut wanted = self
            .keys_wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let request = (epoch, device, generation);
        if wanted.contains(&request) {
            return false;
        }
        if wanted.len() >= KEYS_WANTED {
            wanted.pop_first();
        }
        wanted.insert(request)
    }

    /// Never-brick SP-7: forgets a request [`Self::note_key_wanted`] noted but
    /// no session took, so the next failed open asks again.
    pub(super) fn forget_key_wanted(
        &self,
        epoch: ChannelKeyEpochId,
        device: DeviceId,
        generation: u32,
    ) {
        self.keys_wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(epoch, device, generation));
    }

    /// #35: wakes the task asking about this device's pending join requests
    /// (`super::outgoing_join`) when a row changes.
    pub(super) const fn outgoing_join_wake(&self) -> &tokio::sync::Notify {
        &self.outgoing_join_wake
    }

    /// ADR 0055 plan slice S37f: the removal notices this app serves
    /// (`super::join::ScopedRemovalNotices`).
    pub(super) const fn removal_notices(&self) -> &super::join::ScopedRemovalNotices {
        &self.removal_notices
    }

    /// ADR 0055 plan slice S37c: the cached directory fold, which
    /// `super::space_directory` alone reads and replaces.
    pub(super) const fn space_directory_cache(
        &self,
    ) -> &Mutex<Option<super::space_directory::CachedSpaceDirectory>> {
        &self.space_directory
    }

    /// ADR 0055 plan slice S37f: how the session runtime is getting on with
    /// `room_id`, a Space known only from the directory, and when this device
    /// last tried to reach a member there; `None` when no runtime has
    /// reported on it.
    pub(super) fn bootstrap_report(&self, room_id: RoomId) -> Option<BootstrapReport> {
        let bootstraps = self
            .bootstraps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        bootstraps.get(&room_id).copied()
    }

    /// ADR 0055 plan slice S37f: replaces every reported bootstrap with
    /// `states`, the session runtime's view after one reconcile pass, keeping
    /// each Space's last attempt ([`merge_bootstrap_reports`]); an empty map
    /// clears them all, as the runtime does when it stops.
    pub(super) fn set_bootstrap_states(&self, states: BTreeMap<RoomId, super::ScopedSyncingState>) {
        let now_ms = super::session_runtime::current_time_ms();
        let mut bootstraps = self
            .bootstraps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *bootstraps = merge_bootstrap_reports(&bootstraps, states, now_ms);
    }

    /// #75: the user asked to try `room_id` again at `now_ms`: its last
    /// attempt is now. A Space no runtime reports on is left alone.
    pub(super) fn note_bootstrap_retry(&self, room_id: RoomId, now_ms: u64) {
        let mut bootstraps = self
            .bootstraps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(report) = bootstraps.get_mut(&room_id) {
            report.last_attempt_ms = Some(now_ms);
        }
    }

    /// Plan slice S40: the local account's blocks (`super::blocks`).
    /// `pub(crate)`: `HubApp::publish_state_invalidation` marks them stale.
    pub(crate) const fn blocks(&self) -> &super::blocks::ScopedBlocks {
        &self.blocks
    }

    /// Test round 1, T34: this app's word-filter cache
    /// (`super::word_filter`).
    pub(super) const fn word_filters(&self) -> &super::word_filter::ScopedWordFilters {
        &self.word_filters
    }

    /// 6e E2 and E3: this app's join guard (`super::join_guard`).
    pub(super) const fn join_guard(&self) -> &super::join_guard::JoinGuard {
        &self.join_guard
    }

    /// SR-A1: every room's single-flight repairs and topic pulls
    /// (`super::repair`).
    pub(super) const fn repairs(&self) -> &super::repair::Repairs {
        &self.repairs
    }

    /// PB-A (Phase B item 1): every room's admission queue, which admits
    /// what a room's sessions receive off the async workers
    /// (`super::admission`'s `queue`).
    pub(super) const fn admission_queues(&self) -> &super::admission::AdmissionQueues {
        &self.admission_queues
    }

    /// ADR 0055 plan slice M11c: `room_id`'s gossip driver, started now when
    /// the room has none running -- for its first session, or the first
    /// after a driver ended.
    pub(super) fn gossip_room(
        &self,
        app: &Arc<HubApp>,
        room_id: RoomId,
    ) -> Result<gossip::ScopedGossipRoom, ScopedRoomError> {
        let mut rooms = self
            .gossip_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get(&room_id)
            && room.is_running()
        {
            return Ok(room.clone());
        }
        // B6: rooms whose driver ended let go of their tables.
        rooms.retain(|_, room| room.is_running());
        let room = gossip::ScopedGossipRoom::start(app, room_id)?;
        rooms.insert(room_id, room.clone());
        Ok(room)
    }

    /// Test-only: counts one hand-off to admission of each of `operations`,
    /// all of them one arrival's.
    #[cfg(test)]
    pub(super) fn count_admissions(&self, operations: &[SignedRoomScopedOperation]) {
        let mut admissions = self
            .admissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for operation in operations {
            *admissions
                .entry(operation.unsigned.operation_id)
                .or_default() += 1;
        }
    }

    /// Test-only: how many times arrivals have handed `operation_id` to
    /// admission so far.
    #[cfg(test)]
    pub(super) fn admissions_of(&self, operation_id: hub_core::ids::RoomOperationId) -> u64 {
        let admissions = self
            .admissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        admissions.get(&operation_id).copied().unwrap_or(0)
    }

    /// Test-only (SR-A1): every hand-off to admission counted so far, and
    /// how many distinct operations they were -- the duplicate admission
    /// ratio's two sides.
    #[cfg(test)]
    pub(super) fn admission_totals(&self) -> (u64, usize) {
        let admissions = self
            .admissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (admissions.values().sum(), admissions.len())
    }

    /// Test-only: the content index writer's knobs (`super::index`).
    #[cfg(test)]
    pub(super) const fn index_knobs(&self) -> &super::index::IndexTestKnobs {
        &self.index_knobs
    }

    /// Test-only: what `room_id`'s gossip duplicate table holds for
    /// `operation_id`, or `None` when the room runs no driver or the table
    /// has no entry for it.
    #[cfg(test)]
    pub(super) fn gossip_seen(
        &self,
        room_id: RoomId,
        operation_id: hub_core::ids::RoomOperationId,
    ) -> Option<gossip::SeenState> {
        let rooms = self
            .gossip_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        rooms.get(&room_id)?.seen(operation_id)
    }
}

impl ScopedRoomUseCases {
    /// ADR 0055 plan slice S46e (design section 3.7, M8; review round 1,
    /// fix round 2): the first time a *channel* topic's exchange with ANY
    /// peer -- a sibling device of the same account included -- is `equal`
    /// (an equal digest, or a `TopicPull` that ends complete), writes this
    /// device's local read marker at that channel's newest listed row, if
    /// it holds none there yet and `room_id` is a Space this device
    /// *synced* ([`super::read_marker`]'s own `mark_channel_caught_up`,
    /// gated on `RoomScopedRoomOrigin::Synced`, review round 1's M1). A
    /// Space-topic exchange, or one that is not `equal`, is a no-op.
    ///
    /// Deliberately *not* [`ScopedRoomRuntime::note_digest_exchange`]'s own
    /// in-memory S37g record, nor the device-loss statements that record
    /// depends on: those stay other-account-only, since a sibling's own
    /// digest can never itself evidence a device loss (a fresh sibling
    /// device can be as far behind as this one) -- exactly the opposite of
    /// this marker, whose own design scenario *is* a sibling syncing a
    /// Space. `super::sync`'s own `note_topic_exchange` calls this for
    /// every peer, at both of its own two triggers, and calls
    /// [`ScopedRoomRuntime::note_digest_exchange`] directly, still gated on
    /// another account, alongside it; see this slice's report.
    pub(super) fn note_channel_caught_up_on_exchange(
        &self,
        room_id: RoomId,
        topic: RoomScopeId,
        equal: bool,
    ) -> Result<(), ScopedRoomError> {
        let runtime = &self.app.scoped_room_runtime;
        if !equal || runtime.topic_caught_up(room_id, topic) {
            return Ok(());
        }
        // Cheap checks before the Space's channels are read: only a synced
        // Space's channel topics are ever marked (M1), never its Space topic.
        let store = self.app.store();
        let synced = store
            .room_scoped_room_origin(room_id)?
            .is_some_and(|record| record.origin == RoomScopedRoomOrigin::Synced);
        if !synced || topic == derive_room_scope_id(&authoring::space_scope(room_id))? {
            return Ok(());
        }
        for channel_id in projection::known_channel_ids(&self.app, room_id)? {
            if index::channel_topic(room_id, channel_id)? == topic {
                if self.mark_channel_caught_up(room_id, channel_id) {
                    runtime.note_topic_caught_up(room_id, topic);
                }
                break;
            }
        }
        Ok(())
    }
}

/// Holds `authority` in `book`, replacing the pair's older one, the oldest dropped first past
/// [`MAX_UNADMITTED_AUTHORITIES`].
fn hold_in(
    book: &Mutex<VecDeque<Arc<AcceptedRoomAccountAuthority>>>,
    authority: Arc<AcceptedRoomAccountAuthority>,
) {
    let mut unadmitted = book.lock().unwrap_or_else(PoisonError::into_inner);
    unadmitted.retain(|held| {
        (held.room_id(), held.account_id()) != (authority.room_id(), authority.account_id())
    });
    if unadmitted.len() >= MAX_UNADMITTED_AUTHORITIES {
        unadmitted.pop_front();
    }
    unadmitted.push_back(authority);
}

/// ADR 0055 plan slice S37f, #75: what the session runtime last reported on
/// one Space it bootstraps, and when this device last tried to reach a member
/// there (`None` while it never did since the runtime started).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BootstrapReport {
    pub(super) state: super::ScopedSyncingState,
    pub(super) last_attempt_ms: Option<u64>,
}

/// The reports after a reconcile pass reported `states` at `now_ms`: a Space
/// that is connecting, or stopped connecting since `previous`, was last tried
/// now; any other keeps its earlier attempt. A Space `states` leaves out is
/// dropped.
fn merge_bootstrap_reports(
    previous: &BTreeMap<RoomId, BootstrapReport>,
    states: BTreeMap<RoomId, super::ScopedSyncingState>,
    now_ms: Option<u64>,
) -> BTreeMap<RoomId, BootstrapReport> {
    use super::ScopedSyncingState::Connecting;
    states
        .into_iter()
        .map(|(room_id, state)| {
            let before = previous.get(&room_id);
            let earlier = before.and_then(|report| report.last_attempt_ms);
            let was_trying = before.is_some_and(|report| report.state == Connecting);
            let last_attempt_ms = if state == Connecting || was_trying {
                now_ms.or(earlier)
            } else {
                earlier
            };
            (
                room_id,
                BootstrapReport {
                    state,
                    last_attempt_ms,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod bootstrap_report_tests {
    use super::*;
    use crate::scoped_room::ScopedSyncingState::{Connecting, NoPeerReachable};

    fn room(byte: u8) -> RoomId {
        RoomId::from_bytes([byte; 32])
    }

    #[test]
    fn a_space_keeps_the_time_it_was_last_tried() {
        let first = merge_bootstrap_reports(
            &BTreeMap::new(),
            BTreeMap::from([(room(1), Connecting), (room(2), NoPeerReachable)]),
            Some(100),
        );
        assert_eq!(first[&room(1)].last_attempt_ms, Some(100));
        assert_eq!(
            first[&room(2)].last_attempt_ms,
            None,
            "a Space nothing was dialed for was never tried"
        );
        let stopped = merge_bootstrap_reports(
            &first,
            BTreeMap::from([(room(1), NoPeerReachable), (room(2), NoPeerReachable)]),
            Some(200),
        );
        assert_eq!(
            stopped[&room(1)],
            BootstrapReport {
                state: NoPeerReachable,
                last_attempt_ms: Some(200)
            },
            "the attempt ran until the runtime gave it up"
        );
        let later = merge_bootstrap_reports(
            &stopped,
            BTreeMap::from([(room(1), NoPeerReachable)]),
            Some(900),
        );
        assert_eq!(later[&room(1)].last_attempt_ms, Some(200));
        assert!(
            !later.contains_key(&room(2)),
            "a Space no longer reported is dropped"
        );
    }

    #[test]
    fn a_retry_marks_only_a_reported_space() {
        let runtime = ScopedRoomRuntime::default();
        runtime.bootstraps.lock().unwrap().insert(
            room(1),
            BootstrapReport {
                state: NoPeerReachable,
                last_attempt_ms: None,
            },
        );
        runtime.note_bootstrap_retry(room(1), 500);
        runtime.note_bootstrap_retry(room(2), 500);
        assert_eq!(
            runtime.bootstrap_report(room(1)).unwrap().last_attempt_ms,
            Some(500)
        );
        assert_eq!(runtime.bootstrap_report(room(2)), None);
    }
}

#[cfg(test)]
mod own_read_ready_tests {
    use super::*;

    #[test]
    fn cold_read_registry_is_app_owned_account_bound_bounded_and_does_not_retain_restart_state() {
        let runtime = ScopedRoomRuntime::default();
        let account = AccountId::from_bytes([1; 32]);
        let other = AccountId::from_bytes([2; 32]);
        let first = RoomId::from_bytes([1; 32]);
        for index in 1..=129_u8 {
            runtime.note_own_read_ready(account, RoomId::from_bytes([index; 32]));
        }
        assert_eq!(runtime.own_read_ready.lock().unwrap().len(), 128);
        assert!(!runtime.own_read_ready(account, first));
        let last = RoomId::from_bytes([129; 32]);
        assert!(runtime.own_read_ready(account, last));
        assert!(!runtime.own_read_ready(other, last));
        runtime.note_own_read_ready(account, last);
        assert_eq!(
            runtime.own_read_ready.lock().unwrap().len(),
            128,
            "same-key observation never duplicates a slot"
        );
        assert!(
            !ScopedRoomRuntime::default().own_read_ready(account, last),
            "restart/app replacement must revalidate its own store"
        );
    }
}

#[cfg(test)]
mod epoch_key_cache_tests {
    use hub_crypto::OsEntropy;

    use super::*;

    /// B15: the opened epoch keys stay at most [`CHANNEL_EPOCH_KEYS_KEPT`],
    /// the least recently used leaving first, and a key cached twice keeps
    /// its first handle.
    #[test]
    fn the_epoch_key_cache_keeps_its_most_recently_used() {
        let mut cache = EpochKeyCache::default();
        let id = |index: u32| {
            let mut bytes = [0x4b; 32];
            bytes[..4].copy_from_slice(&index.to_be_bytes());
            ChannelKeyEpochId::from_bytes(bytes)
        };
        let key = || ChannelEpochKey::generate(&mut OsEntropy).expect("a key");
        let first = cache.insert(id(0), key());
        assert!(Arc::ptr_eq(&first, &cache.insert(id(0), key())));
        let kept = u32::try_from(CHANNEL_EPOCH_KEYS_KEPT).unwrap();
        for index in 1..kept {
            cache.insert(id(index), key());
        }
        // Used again, the first is the most recent; the second is the oldest.
        assert!(cache.get(id(0)).is_some());
        cache.insert(id(kept), key());
        assert_eq!(cache.keys.len(), CHANNEL_EPOCH_KEYS_KEPT);
        assert_eq!(cache.uses.len(), CHANNEL_EPOCH_KEYS_KEPT);
        assert!(cache.get(id(0)).is_some(), "the recently used stays");
        assert!(cache.get(id(1)).is_none(), "the least recently used went");
    }
}
