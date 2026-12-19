//! Each room's governance through the subject model (ADR 0055 plan slice
//! S46m, the S46 design's sections 3.1, 4.1 and 3.3).
//!
//! **One evaluator per room.** A room's [`GovernanceEvaluator`] lives in
//! memory, loaded on first use from the room's stored governance records
//! (`room_scoped_gov_records`, one pass). It holds the stored records and
//! the records still waiting to be judged, never one it rejected: nothing
//! unstored ever decides another record's verdict. Every governance read
//! goes through the [`GovernanceState`] it keeps, shared behind an `Arc`
//! until the next change ([`state`]) and brought up to date by the parts a
//! change reached (P-SPACE-CHECKPOINTS slice SC1); nothing folds a scope.
//!
//! **Uncommitted changes.** A writer -- an admission or a use case, holding
//! the room's lock ([`RoomOwner`]) -- changes the evaluator before its
//! commit lands. Until then every other thread reads the state from before
//! the writer's first change; the writer itself reads its own. A commit
//! that lands ends that ([`landed`], [`committed`]); a writer that lets go
//! of the room's lock first, on any error, drops the evaluator, so the next
//! use reloads it from the store ([`RoomLock`]).
//!
//! **Admission (stage 2).** [`admit`] decodes each governance candidate's
//! header off its body -- a body without one is refused -- and inserts every
//! candidate whose named records this device holds or the batch carries;
//! one naming a record neither holds waits on it, fetched by the WantOps
//! chase, without entering the evaluator. What the evaluator admits, with
//! effect or without, or holds, is stored; one it keeps waiting stays in
//! the pending buffer. One it rejects is never stored, and leaves the
//! evaluator at once (`hub_room::GovernanceEvaluator::remove`), with any
//! unstored record the insert made rejected: what read them is judged
//! again, never the room reloaded. A record a waiting one released that is
//! no candidate any more -- dropped from the pending buffer meanwhile -- is
//! stored too, from the evaluator's own copy
//! ([`AdmittedGovernance::released`]).
//!
//! **Rejection budget.** A peer that sends a room more than
//! [`REJECTION_BUDGET`] governance records the evaluator rejects within
//! [`REJECTION_WINDOW`] -- judged on arrival, or later, released from the
//! pending buffer, which keeps whose they were -- has the rest of what it
//! sent dropped unjudged that window ([`GovernanceOutcome::Throttled`]), to
//! be pulled again later: a flood of signed but invalid records costs the
//! room a bounded amount of judging under its lock.
//!
//! **Authoring.** While the room holds a critical record this build cannot
//! apply whose author holds `MANAGE_SPACE` now, [`sign`] refuses key
//! rotations and access grants alone, except on the owner's devices
//! ([`ScopedRoomError::KeysNeedUpdate`]).
//! [`sign`] signs a record with the header the evaluator
//! drafts (`hub_room::GovernanceEvaluator::draft_header`), inserts it, and
//! refuses it unless it is effective -- what the fold's `require_admit`
//! checked before. A refused record leaves the evaluator again at once: when
//! it was the use case's only uncommitted record, nothing remains and the
//! room is not reloaded; records signed before it stay, still uncommitted,
//! and the next use after they are let go loads the room again. Records a
//! later [`sign`] does not chain after were abandoned, and leave with the
//! evaluator.
//!
//! **Store rows.** [`rows`] writes the governance records and positions
//! rows of the records a commit stores, and the records rows of every stored
//! record whose standing it changes, in the commit's own transaction: O(those
//! records), never the scope. The other governance tables wait for a reader.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LockResult, Mutex, MutexGuard, PoisonError, TryLockError, TryLockResult},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

use hub_core::{
    bounded::BoundedBytes,
    channel_key_epoch::derive_channel_key_epoch_id,
    codec::encode_canonical_body,
    ids::{
        AccountId, ChainRef, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId,
    },
    room_operation::{RoomOperationCausalParents, RoomOperationKind},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomGovernanceCheckpointAction,
        RoomOwnershipAcceptedAction, RoomOwnershipOfferClosedAction, RoomOwnershipOfferedAction,
        RoomScopedControlAction, RoomScopedControlKind, SpaceTitleRecordSigned,
        decode_room_scoped_control_action,
    },
    room_scoped_governance::{GovernanceHeader, GovernanceRecord, decode_governance_record},
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
        derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{
    AcceptedRoomAccountAuthority, CheckpointDigest, FUTURE_DATED_MS, Frontier, GovernanceDraft,
    GovernanceEvaluator, GovernanceInput, GovernanceReference, GovernanceRefusal,
    GovernanceRejectReason, GovernanceState, GovernanceStub, GovernanceVerdict, GovernanceWait,
    ScopedRejectReason, governance_chain_ref, has_frontier,
};
use hub_store::{
    RoomScopedIndexDelta, RoomScopedIndexTable as Table, gov_checkpoints_key, gov_frontiers_key,
    gov_positions_key, gov_records_key, gov_stubs_key,
};

use super::{ScopedRoomError, authoring};
use crate::HubApp;

/// One room's evaluator, and what its readers and writers share.
pub(super) struct RoomGovernance {
    evaluator: GovernanceEvaluator,
    /// The generation of the store's database it was loaded from (SW-16):
    /// one the store opened again since may have lost records it holds.
    generation: u64,
    // Only exact cold-load equality or a matching Store writer outcome advances this.
    mirror_stamp: Option<hub_store::MirrorGovernanceStamp>,
    /// The clock the evaluator judges future dates against, which only
    /// ever moves forward.
    now_ms: u64,
    /// Test-only: how many states this app built, across reloads, and the
    /// last one handed out.
    #[cfg(test)]
    builds: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(test)]
    last_state: Option<Arc<GovernanceState>>,
    /// The writer whose changes have not landed yet, if any.
    uncommitted: Option<Uncommitted>,
    /// Reporting checked this evaluator's committed state once since it was loaded.
    reports_seen: bool,
    /// The records this device authored and inserted but has not committed
    /// yet, and every stored record whose standing their insertion changed.
    authored: BTreeMap<RoomOperationId, GovernanceInput>,
    authored_changed: BTreeSet<RoomOperationId>,
    /// Derived from ORIGINAL governance; invalidated on every verdict flip.
    line_cache: BTreeMap<(RoomChannelId, RoomChannelId, Vec<RoomOperationId>), RoomChannelId>,
    bundle_cache: BTreeMap<hub_core::ids::ChannelKeyEpochId, Option<hub_room::BundleEpochStanding>>,
    // Only checked ciphertext-derived absence/reach proofs; never an unknown.
    bundle_device_exposure:
        BTreeMap<hub_core::ids::ChannelKeyEpochId, super::key_bundle::DeviceExposureMemo>,
    /// Perf #1: per authored, uncommitted epoch announcement, the staged key
    /// bundle it names, listed by the commit that carries the announcement
    /// ([`take_bundle_listings`]) and dropped with it when it does not land.
    bundle_listings: BTreeMap<RoomOperationId, hub_store::KeyBundleListing>,
    /// ADR 0066 key custody: the stored records this device first stored
    /// after it already held a loss of their author's standing signed later
    /// than they claim -- the "arrived after removal" note. Local only,
    /// never synced: kept in each one's records row ([`ARRIVED_AFTER_REMOVAL`])
    /// and empty for a governance built from records alone. Shared, so a
    /// key-serving loop reads it once ([`marks`]).
    arrived_after_removal: Arc<BTreeSet<RoomOperationId>>,
    /// ADR 0066 key custody: when this device began holding the Space's
    /// governance ([`held_since_key`]). A loss signed before it is history
    /// this device caught up on, never one it held before a record arrived.
    held_since: Option<u64>,
    /// Whether [`Self::held_since`] was set by this run and its row is not
    /// committed yet.
    held_since_unwritten: bool,
    #[cfg(test)]
    line_walks: usize,
}

/// The bit of a records row's standing byte that keeps the record's "arrived
/// after removal" note ([`RoomGovernance::arrived_after_removal`]).
const ARRIVED_AFTER_REMOVAL: u8 = 0x80;
/// A records row's standing byte's offset: after its scope, chain and
/// sequence.
const STANDING_AT: usize = 72;
/// The `IndexMeta` tag of the row keeping when this device began holding a
/// Space's governance ([`held_since_key`]).
const HELD_SINCE_TAG: u8 = 0x7b;

/// ADR 0066 key custody: the `IndexMeta` row keeping when this device began
/// holding `room_id`'s governance, its local clock then, big-endian. A loss
/// signed before it reached this device as catch-up, with the history it
/// came with, so nothing is marked against it (`arrives_after_removal`, the
/// content index's message note). Local only; written once.
pub(super) fn held_since_key(room_id: RoomId) -> Vec<u8> {
    let mut key = room_id.as_bytes().to_vec();
    key.push(HELD_SINCE_TAG);
    key
}

/// When this device began holding `room_id`'s governance, if it recorded it.
pub(super) fn held_since(
    store: &hub_store::Store,
    room_id: RoomId,
) -> Result<Option<u64>, ScopedRoomError> {
    Ok(store
        .room_scoped_index_get(Table::IndexMeta, &held_since_key(room_id))?
        .and_then(|raw| <[u8; 8]>::try_from(raw.as_slice()).ok())
        .map(u64::from_be_bytes))
}

/// A writer's changes to a room's evaluator before its commit lands (see
/// the module documentation).
struct Uncommitted {
    /// The thread holding the room's lock that made them.
    writer: ThreadId,
    /// The state before the first of them, which every other thread reads
    /// meanwhile and the content index plans an authored batch's fallout
    /// against.
    before: Arc<GovernanceState>,
}

impl RoomGovernance {
    fn insert(&mut self, inputs: Vec<GovernanceInput>) -> hub_room::InsertReport {
        let report = self.evaluator.insert(inputs);
        if !report.changed.is_empty() {
            self.line_cache.clear();
            self.bundle_cache.clear();
            self.bundle_device_exposure.clear();
        }
        report
    }

    fn remove(&mut self, ids: &[RoomOperationId]) -> hub_room::RemoveReport {
        let report = self.evaluator.remove(ids);
        if !report.changed.is_empty() || !report.removed.is_empty() {
            self.line_cache.clear();
            self.bundle_cache.clear();
            self.bundle_device_exposure.clear();
        }
        report
    }

    /// The state now, kept by the evaluator one change at a time
    /// (P-SPACE-CHECKPOINTS slice SC1): the same `Arc` while nothing changed.
    /// A test build checks every new state against one built from nothing.
    fn state(&mut self) -> Arc<GovernanceState> {
        let state = self.evaluator.current_state();
        #[cfg(test)]
        if self
            .last_state
            .as_ref()
            .is_none_or(|last| !Arc::ptr_eq(last, &state))
        {
            self.builds
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let full = self.evaluator.state();
            if let Some(part) = state.first_difference(&full) {
                panic!("the kept governance state differs from a full build in {part}");
            }
            self.last_state = Some(Arc::clone(&state));
        }
        state
    }

    /// The state this thread reads: the one from before a writer's
    /// uncommitted changes unless this thread is that writer.
    fn read(&mut self) -> Arc<GovernanceState> {
        if let Some(uncommitted) = &self.uncommitted
            && uncommitted.writer != thread::current().id()
        {
            return Arc::clone(&uncommitted.before);
        }
        self.state()
    }

    /// Opens this thread's uncommitted changes, unless open already: the
    /// state now is what other threads read until they land.
    fn begin(&mut self) {
        if self.uncommitted.is_none() {
            let before = self.state();
            self.uncommitted = Some(Uncommitted {
                writer: thread::current().id(),
                before,
            });
        }
    }

    /// Whether a writer other than this thread left changes that never
    /// landed: only one that did not hold the room's lock could.
    /// NW-1: whether this evaluator holds nothing a load from the store would not give back:
    /// no record at all, and no writer's change, authored record or unwritten row in flight.
    /// A room this device does not know holds nothing, so its slot is let go after each use.
    fn holds_nothing(&self) -> bool {
        self.uncommitted.is_none()
            && self.authored.is_empty()
            && self.bundle_listings.is_empty()
            && !self.held_since_unwritten
            && self.evaluator.verdicts().next().is_none()
    }

    fn foreign(&self) -> bool {
        self.uncommitted
            .as_ref()
            .is_some_and(|uncommitted| uncommitted.writer != thread::current().id())
    }

    /// Records that the writer's changes landed.
    fn land(&mut self) -> (bool, Option<Arc<GovernanceState>>) {
        let before = self.uncommitted.take().map(|pending| pending.before);
        let relay_changed = before.as_ref().is_some_and(|before| {
            let after = self.evaluator.current_state();
            before.infrastructure() != after.infrastructure()
                || before.is_archived() != after.is_archived()
        });
        self.authored.clear();
        self.authored_changed.clear();
        self.held_since_unwritten = false;
        (relay_changed, before)
    }

    fn advance(&mut self, now_ms: u64) -> BTreeSet<RoomOperationId> {
        if now_ms <= self.now_ms {
            return BTreeSet::new();
        }
        self.now_ms = now_ms;
        let changed = self.evaluator.set_now(now_ms);
        if !changed.is_empty() {
            self.line_cache.clear();
            self.bundle_cache.clear();
            self.bundle_device_exposure.clear();
        }
        changed
    }
}

/// Every room's governance, each loaded on first use (see the module
/// documentation). Held by `registry::ScopedRoomRuntime`.
#[derive(Default)]
pub(super) struct RoomGovernances {
    rooms: Mutex<BTreeMap<RoomId, Arc<Mutex<Option<RoomGovernance>>>>>,
    /// Test-only: how many states the rooms built ([`state_builds`]).
    #[cfg(test)]
    builds: Arc<std::sync::atomic::AtomicU64>,
    /// Each room and peer to the governance records of the peer's the
    /// room's evaluator rejected in the peer's current window.
    rejections: Mutex<BTreeMap<(RoomId, AccountId), Rejections>>,
    /// Test-only: the clock admission judges future dates against, set
    /// with [`set_admission_clock`]; unset, nothing a test signs waits.
    #[cfg(test)]
    clock: Mutex<Option<u64>>,
    /// Test-only: how many times a room's evaluator was loaded from the
    /// store ([`loads`]).
    #[cfg(test)]
    loads: Arc<std::sync::atomic::AtomicU64>,
}

impl RoomGovernances {
    fn slot(&self, room_id: RoomId) -> Arc<Mutex<Option<RoomGovernance>>> {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(rooms.entry(room_id).or_default())
    }

    /// B2, the bot swarm's memory breakdown (`crate::swarm_hooks`): the
    /// rooms whose governance is loaded, and the records their evaluators
    /// hold. A room busy at the time is skipped, never waited for.
    #[cfg(feature = "swarm-hooks")]
    pub(super) fn swarm_entries(&self) -> (usize, usize) {
        let slots: Vec<_> = self
            .rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(Arc::clone)
            .collect();
        let (mut rooms, mut records) = (0, 0);
        for slot in slots {
            if let Ok(guard) = slot.try_lock()
                && let Some(governance) = guard.as_ref()
            {
                rooms += 1;
                records += governance.evaluator.verdicts().count();
            }
        }
        (rooms, records)
    }

    /// NW-1: forgets `room_id`'s slot when it is `slot`, the map and the caller are its only
    /// holders (no writer's [`RoomOwner`], no other use in flight: each takes its own `Arc`
    /// under this same lock) and `idle` says it holds nothing. A stranger's handshake for a
    /// random room id this device does not know so leaves nothing behind.
    fn release_if_idle(
        &self,
        room_id: RoomId,
        slot: &Arc<Mutex<Option<RoomGovernance>>>,
        idle: impl FnOnce() -> bool,
    ) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if rooms
            .get(&room_id)
            .is_some_and(|held| Arc::ptr_eq(held, slot))
            && Arc::strong_count(slot) == 2
            && idle()
        {
            rooms.remove(&room_id);
        }
    }

    /// NW-16: whether `room_id`'s governance is held in memory, which a room this device
    /// knows keeps and one it does not never does past its use.
    pub(super) fn holds(&self, room_id: RoomId) -> bool {
        self.existing_slot(room_id).is_some()
    }

    /// `room_id`'s slot when one was ever made, without making it.
    fn existing_slot(&self, room_id: RoomId) -> Option<Arc<Mutex<Option<RoomGovernance>>>> {
        let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        rooms.get(&room_id).map(Arc::clone)
    }

    pub(super) fn current_state(&self, room: RoomId) -> Option<Arc<GovernanceState>> {
        let slot = self.existing_slot(room)?;
        let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
        guard.as_mut().map(RoomGovernance::read)
    }

    /// Drops the nested evaluator a room's last checkpoint digest kept for
    /// its successor once it has been idle a minute: never loads a room and
    /// never waits on a busy one.
    pub(super) fn release_digest_scratch(&self, room: RoomId, now_ms: u64) {
        let Some(slot) = self.existing_slot(room) else {
            return;
        };
        let mut guard = match slot.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        if let Some(governance) = guard.as_mut() {
            governance.evaluator.release_digest_scratch(now_ms);
        }
    }

    /// How many more of `origin`'s governance records `room_id`'s evaluator
    /// may reject in the window running at `now`.
    fn remaining(&self, room_id: RoomId, origin: AccountId, now: Instant) -> u32 {
        let rejections = self
            .rejections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match rejections.get(&(room_id, origin)) {
            Some(window) if now.duration_since(window.since) < REJECTION_WINDOW => {
                REJECTION_BUDGET.saturating_sub(window.count)
            }
            _ => REJECTION_BUDGET,
        }
    }

    /// Counts `count` records of `origin`'s that `room_id`'s evaluator
    /// rejected at `now` against its budget, logging when that spends it.
    /// Windows run out as they are met again.
    fn charge(&self, room_id: RoomId, origin: AccountId, count: u32, now: Instant) {
        let mut rejections = self
            .rejections
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        rejections.retain(|_, window| now.duration_since(window.since) < REJECTION_WINDOW);
        let window = rejections.entry((room_id, origin)).or_insert(Rejections {
            since: now,
            count: 0,
        });
        let before = window.count;
        window.count = window.count.saturating_add(count);
        if before < REJECTION_BUDGET && window.count >= REJECTION_BUDGET {
            tracing::warn!(
                room = ?room_id,
                peer = ?origin,
                rejected = window.count,
                "scoped governance: a peer spent its budget of rejected records; what it sends \
                 is dropped unjudged until its window ends"
            );
        }
    }
}

/// How many governance records of one peer's a room's evaluator may reject
/// within [`REJECTION_WINDOW`] before the rest the peer sends that window is
/// dropped unjudged. An honest device sends none -- a record resting on
/// another's standing is stored without effect, never rejected -- so any is
/// a bug or an attack; 32 lets one pull's worth of a broken client's records
/// be judged and logged whole, while a flood costs the room at most 32
/// removals a minute per peer on top of judging what it sent before.
pub(super) const REJECTION_BUDGET: u32 = 32;

/// How long a peer's budget of rejected governance records runs: one
/// minute, two anti-entropy rounds, so what it drops is pulled again soon
/// after.
pub(super) const REJECTION_WINDOW: Duration = Duration::from_secs(60);

/// One peer's rejected governance records in one room's current window.
struct Rejections {
    since: Instant,
    count: u32,
}

/// A room's lock, which every writer of the room -- an admission or a use
/// case -- takes, paired with the room's governance: see [`RoomLock`].
pub(super) struct RoomOwner {
    room_id: RoomId,
    lock: Arc<Mutex<()>>,
    governance: Arc<Mutex<Option<RoomGovernance>>>,
    governances: Arc<RoomGovernances>,
}

/// `room_id`'s lock `lock` paired with its governance.
pub(super) fn room_owner(app: &HubApp, room_id: RoomId, lock: Arc<Mutex<()>>) -> RoomOwner {
    let governances = Arc::clone(app.scoped_room_runtime.governances());
    RoomOwner {
        room_id,
        lock,
        governance: governances.slot(room_id),
        governances,
    }
}

impl Drop for RoomOwner {
    /// NW-1: a writer that left its room holding nothing (a stranger's catch-up into a room
    /// this device does not know, say) leaves no slot behind. A slot in use now is kept.
    fn drop(&mut self) {
        self.governances
            .release_if_idle(self.room_id, &self.governance, || {
                self.governance
                    .try_lock()
                    .is_ok_and(|guard| guard.as_ref().is_none_or(RoomGovernance::holds_nothing))
            });
    }
}

impl RoomOwner {
    /// Takes the room's lock, as `Mutex::lock` does.
    pub(super) fn lock(&self) -> LockResult<RoomLock<'_>> {
        match self.lock.lock() {
            Ok(guard) => Ok(self.held(guard)),
            Err(poisoned) => Err(PoisonError::new(self.held(poisoned.into_inner()))),
        }
    }

    /// Takes the room's lock if no one holds it, as `Mutex::try_lock` does.
    pub(super) fn try_lock(&self) -> TryLockResult<RoomLock<'_>> {
        match self.lock.try_lock() {
            Ok(guard) => Ok(self.held(guard)),
            Err(TryLockError::Poisoned(poisoned)) => Err(TryLockError::Poisoned(PoisonError::new(
                self.held(poisoned.into_inner()),
            ))),
            Err(TryLockError::WouldBlock) => Err(TryLockError::WouldBlock),
        }
    }

    fn held<'a>(&'a self, guard: MutexGuard<'a, ()>) -> RoomLock<'a> {
        RoomLock {
            room_id: self.room_id,
            governance: &self.governance,
            _guard: guard,
        }
    }
}

/// Pure actor/Store parity capsule. No ACL, GET or custody authority is inferred.
pub(super) struct MirrorActorRead {
    state: Arc<GovernanceState>,
    source: hub_store::MirrorCustodySourceSnapshot,
    future_dated: bool,
}
impl MirrorActorRead {
    pub(super) fn state(&self) -> &Arc<GovernanceState> {
        &self.state
    }
    /// Whether the evaluator holds a record waiting for its clock: the state may then change
    /// with the clock alone, no store write marking it.
    pub(super) fn holds_future_dated(&self) -> bool {
        self.future_dated
    }
    pub(super) fn source(&self) -> &hub_store::MirrorCustodySourceSnapshot {
        &self.source
    }
}
fn mirror_owner_matches(app: &HubApp, held: &RoomLock<'_>, room: RoomId) -> bool {
    let slot = app.scoped_room_runtime.governances().slot(room);
    held.room_id == room && std::ptr::eq(held.governance, Arc::as_ptr(&slot))
}

/// Explicit cold preparation only, called on a blocking background path.
/// A cache loaded before fence bootstrap cannot be silently stamped current.
/// This can reload history once; ordinary proof lookups never reload a stale cache.
/// Background cold load occurs OFF the room owner. Installation is brief and
/// refuses pending/authored memory or any intervening exact source revision.
pub(super) fn prepare_mirror_actor_detached(
    app: &Arc<HubApp>,
    room: RoomId,
) -> Result<bool, ScopedRoomError> {
    let mut loaded = load(app, room)?;
    let Some(stamp) = loaded.mirror_stamp else {
        return Ok(false);
    };
    let _ = loaded.state(); // projection rebuild is off-owner too
    let owner = app.scoped_rooms().room_owner(room)?;
    let held = owner.lock().unwrap_or_else(PoisonError::into_inner);
    if !mirror_owner_matches(app, &held, room)
        || app.store().mirror_governance_stamp(room).ok() != Some(stamp)
    {
        return Ok(false);
    }
    let mut slot = held
        .governance
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if slot.as_ref().is_some_and(|actor| {
        actor.uncommitted.is_some()
            || !actor.authored.is_empty()
            || !actor.authored_changed.is_empty()
    }) {
        return Ok(false);
    }
    // Held state generation and original-source stamp are both captured here.
    *slot = Some(loaded);
    Ok(true)
}

// Inactive mirror actor preparation: only the proof tests drive it; the runtime does not.
#[cfg(test)]
pub(super) fn prepare_mirror_actor_held(
    app: &HubApp,
    held: &RoomLock<'_>,
) -> Result<bool, ScopedRoomError> {
    if !mirror_owner_matches(app, held, held.room_id) {
        return Ok(false);
    }
    let mut slot = held
        .governance
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if slot
        .as_ref()
        .is_some_and(|actor| actor.uncommitted.is_some())
    {
        return Ok(false);
    }
    let actor = load(app, held.room_id)?;
    let ready = actor.mirror_stamp.is_some();
    *slot = Some(actor);
    Ok(ready)
}

pub(super) fn mirror_actor_read_held(
    app: &HubApp,
    held: &RoomLock<'_>,
    source: hub_store::MirrorCustodySourceSnapshot,
) -> Result<Option<MirrorActorRead>, ScopedRoomError> {
    let room = source.target().room_id;
    if !mirror_owner_matches(app, held, room) {
        return Ok(None);
    }
    let mut slot = held
        .governance
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(actor) = slot.as_mut() else {
        return Ok(None);
    };
    if actor.uncommitted.is_some()
        || actor.mirror_stamp != Some(source.governance_stamp())
        || actor.generation != app.store().database_generation()
    {
        return Ok(None);
    }
    Ok(Some(MirrorActorRead {
        state: actor.state(),
        source,
        future_dated: actor.evaluator.has_future_dated(),
    }))
}

/// ALL App commits, including content-only, update parity from exact writer
/// before/after evidence. External/unwitnessed changes leave proof unavailable.
pub(super) fn note_mirror_commit(
    app: &HubApp,
    room: RoomId,
    outcome: &hub_store::RoomScopedAdmissionOutcome,
) {
    let slot = app.scoped_room_runtime.governances().slot(room);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(actor) = guard.as_mut() else {
        return;
    };
    actor.mirror_stamp = outcome
        .mirror_governance_commit()
        .filter(|commit| actor.mirror_stamp == Some(commit.before()))
        .map(|commit| commit.after());
}

/// A writer's hold on its room. Let go of with changes to the room's
/// evaluator that never landed -- an error anywhere between an [`admit`] or
/// a [`sign`] and its commit, except a refused record that was the only one
/// uncommitted -- it drops the evaluator, so the next use reloads it from
/// the store; the lock is released after.
pub(super) struct RoomLock<'a> {
    room_id: RoomId,
    governance: &'a Mutex<Option<RoomGovernance>>,
    _guard: MutexGuard<'a, ()>,
}

impl Drop for RoomLock<'_> {
    fn drop(&mut self) {
        let mut governance = self
            .governance
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if governance
            .as_ref()
            .is_some_and(|governance| governance.uncommitted.is_some())
        {
            *governance = None;
        } else if let Some(governance) = governance.as_mut() {
            // A listing whose announcement no commit carried under this lock
            // is never written.
            governance.bundle_listings.clear();
        }
    }
}

/// Perf #1: holds `listing`, the staged key bundle the authored, uncommitted
/// announcement `announcement` names, for the commit that carries the
/// announcement: it is listed in that commit's write, never before
/// ([`take_bundle_listings`]). Dropped with the room lock when no commit
/// carries the announcement.
pub(super) fn hold_bundle_listing(
    app: &HubApp,
    room_id: RoomId,
    announcement: RoomOperationId,
    listing: hub_store::KeyBundleListing,
) -> Result<(), ScopedRoomError> {
    with(app, room_id, |governance| {
        governance.bundle_listings.insert(announcement, listing);
        Ok(())
    })
}

/// Perf #1: the listings held for the announcements among `operations`,
/// taken for the commit that writes them.
pub(super) fn take_bundle_listings(
    app: &HubApp,
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
) -> Result<Vec<hub_store::KeyBundleListing>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(operations
            .iter()
            .filter_map(|operation| {
                governance
                    .bundle_listings
                    .remove(&operation.unsigned.operation_id)
            })
            .collect())
    })
}

/// This device's clock as admissions read it, before any server agreement
/// ([`admission_now_ms`]), never below the time floor (D14, CLK-A20).
#[cfg(not(test))]
fn admission_raw_ms(_app: &HubApp) -> Option<u64> {
    Some(hub_core::time::lift_to_floor(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
            }),
    ))
}

/// Test-only: the clock a test set ([`set_admission_clock`]), if any.
#[cfg(test)]
fn admission_raw_ms(app: &HubApp) -> Option<u64> {
    *app.scoped_room_runtime
        .governances()
        .clock
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The time an admission judges future-dated records against (ADR 0055
/// design section 3.1.6): this device's clock when it admits, or our servers'
/// time when they agree it is later
/// ([`crate::message_clock::MessageClock::gate_now_ms`], CLK-2): a clock far
/// behind would otherwise hold every record of the Space, and refuse every
/// own record signed after them, until it is set right. An author's own
/// records move the evaluator's clock to the time they are signed at, at
/// most [`FUTURE_DATED_MS`] past this one ([`sign`]); the clock never moves
/// back. In a test that set no clock, the end of time, so a test's
/// fixtures, whatever times they carry, never wait.
fn admission_now_ms(app: &HubApp) -> Result<u64, ScopedRoomError> {
    Ok(admission_raw_ms(app).map_or(u64::MAX, |raw_ms| app.message_clock().gate_now_ms(raw_ms)))
}

/// CLK-1: the latest time an own governance record may rest on
/// ([`authoring::governance_step`]): the admission clock plus the
/// future-dated slack, only while our servers agree on the time, so this
/// clock is known to be right. Without that agreement a clock far behind
/// could not be told from records signed far ahead, and nothing is moved.
fn own_chain_bound_ms(app: &HubApp) -> Option<u64> {
    let raw_ms = admission_raw_ms(app)?;
    let clock = app.message_clock();
    clock
        .agrees(raw_ms)
        .then(|| clock.gate_now_ms(raw_ms).saturating_add(FUTURE_DATED_MS))
}

/// ADR 0066 key custody: the time a device that holds nothing of a Space yet
/// records as when it began holding it ([`held_since_key`]): its clock.
#[cfg(not(test))]
fn held_since_now(app: &HubApp) -> Result<u64, ScopedRoomError> {
    admission_now_ms(app)
}

/// Test-only: the clock a test set ([`set_admission_clock`]), else the start
/// of time, so a test's fixtures hold every Space from before any loss.
#[cfg(test)]
fn held_since_now(app: &HubApp) -> Result<u64, ScopedRoomError> {
    let clock = app
        .scoped_room_runtime
        .governances()
        .clock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Ok(clock.unwrap_or(0))
}

/// OR-3: the clock the content index holds content dated ahead against --
/// the one admissions judge future-dated governance records against, so a
/// test's clock ([`set_admission_clock`]) sets both -- or, when our servers
/// put it behind (#37), the corrected time: a slow device does not hold
/// everyone's messages, and the bound is never stricter than its own clock.
pub(super) fn content_clock_ms(app: &HubApp) -> Result<u64, ScopedRoomError> {
    let raw_ms = admission_now_ms(app)?;
    Ok(raw_ms.max(app.message_clock().now_ms(raw_ms)))
}

/// SEC-1: the clock an owed rotation judges its line's coalescing window by:
/// this device's clock.
#[cfg(not(test))]
pub(super) fn owed_rotation_clock_ms(_app: &HubApp) -> Option<u64> {
    super::session_runtime::current_time_ms()
}

/// Test-only: the clock a test set ([`set_admission_clock`]), else this
/// device's, so a paused-clock test judges the window on its own clock
/// rather than on how fast the machine ran.
#[cfg(test)]
pub(super) fn owed_rotation_clock_ms(app: &HubApp) -> Option<u64> {
    let clock = *app
        .scoped_room_runtime
        .governances()
        .clock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    clock.or_else(super::session_runtime::current_time_ms)
}

/// Test-only: sets the clock this app's admissions judge future-dated
/// records against, for rooms loaded from now on.
#[cfg(test)]
pub(super) fn set_admission_clock(app: &HubApp, now_ms: u64) {
    let mut clock = app
        .scoped_room_runtime
        .governances()
        .clock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    *clock = Some(now_ms);
}

/// Test-only: how many governance states this app built so far, every room
/// and reload counted: what the cost guards bound.
#[cfg(test)]
pub(super) fn state_builds(app: &HubApp) -> u64 {
    app.scoped_room_runtime
        .governances()
        .builds
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// Test-only: how many times this app loaded a room's evaluator from the
/// store, every room counted.
#[cfg(test)]
pub(super) fn loads(app: &HubApp) -> u64 {
    app.scoped_room_runtime
        .governances()
        .loads
        .load(std::sync::atomic::Ordering::Relaxed)
}

/// Test-only: every record `room_id`'s evaluator holds, with its verdict.
#[cfg(test)]
pub(super) fn verdicts(
    app: &HubApp,
    room_id: RoomId,
) -> Result<BTreeMap<RoomOperationId, GovernanceVerdict>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance
            .evaluator
            .verdicts()
            .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
            .collect())
    })
}

/// Test-only: the heads of `subject` in `scope` among the records the
/// room's evaluator holds, ascending by id.
#[cfg(test)]
pub(super) fn subject_heads(
    app: &HubApp,
    scope: RoomScopeIdBody,
    subject: &hub_core::room_scoped_governance::SubjectKey,
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    with(app, scope.room_id, |governance| {
        Ok(governance.evaluator.subject_heads(subject, &scope).heads)
    })
}

/// A record's frontier on one chain: the chain, its highest sequence there
/// and its maximal records.
#[cfg(test)]
pub(super) type FrontierRow = (
    RoomOperationId,
    hub_core::ids::ChainRef,
    u64,
    Vec<RoomOperationId>,
);

/// Test-only: the frontier of `loss` by chain, or of every stored record
/// when `None`, off the room's evaluator.
#[cfg(test)]
pub(super) fn frontiers(
    app: &HubApp,
    room_id: RoomId,
    loss: Option<RoomOperationId>,
) -> Result<Vec<FrontierRow>, ScopedRoomError> {
    with(app, room_id, |governance| {
        let evaluator = &governance.evaluator;
        let records: Vec<RoomOperationId> = match loss {
            Some(loss) => vec![loss],
            None => evaluator
                .verdicts()
                .filter(|(_, verdict)| storable(verdict))
                .map(|(operation_id, _)| operation_id)
                .collect(),
        };
        Ok(records
            .into_iter()
            .flat_map(|record| {
                evaluator
                    .frontier_rows(record)
                    .into_iter()
                    .map(move |(chain, highest, maxima)| (record, chain, highest, maxima))
            })
            .collect())
    })
}

/// The frontier the governance frontiers table holds of the stored loss or
/// channel record `operation_id`: `None` when it holds none, or a row that
/// does not read, which the evaluator then derives anew.
fn stored_frontier(
    app: &HubApp,
    operation_id: RoomOperationId,
) -> Result<Option<Frontier>, ScopedRoomError> {
    let rows = app.store().room_scoped_index_range(
        Table::GovFrontiers,
        &gov_frontiers_key(operation_id, ChainRef::from_bytes([0; 32])),
        &gov_frontiers_key(operation_id, ChainRef::from_bytes([u8::MAX; 32])),
        usize::MAX,
    )?;
    let mut chains = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        let Some(chain) = id_at(&key, 32) else {
            return Ok(None);
        };
        let maxima = value.get(8..).unwrap_or_default();
        if maxima.is_empty() || !maxima.len().is_multiple_of(32) {
            return Ok(None);
        }
        let operations = maxima
            .chunks_exact(32)
            .filter_map(|bytes| bytes.try_into().ok().map(RoomOperationId::from_bytes))
            .collect();
        chains.push((ChainRef::from_bytes(chain), operations));
    }
    Ok((!chains.is_empty()).then(|| Frontier::from_chains(chains)))
}

/// Every checkpoint digest the governance checkpoints table holds of
/// `room_id`, verified when its checkpoint was stored. Loading does not walk
/// their past.
fn stored_digests_checked(
    app: &HubApp,
    room_id: RoomId,
    complete: &mut bool,
) -> Result<BTreeMap<RoomOperationId, CheckpointDigest>, ScopedRoomError> {
    let rows = app.store().room_scoped_index_range(
        Table::GovCheckpoints,
        &gov_checkpoints_key(room_id, RoomOperationId::from_bytes([0; 32])),
        &gov_checkpoints_key(room_id, RoomOperationId::from_bytes([u8::MAX; 32])),
        usize::MAX,
    )?;
    let mut digests = BTreeMap::new();
    for (key, value) in rows {
        if key.len() != 64 {
            *complete = false;
        }
        let Some(id) = id_at(&key, 32) else {
            *complete = false;
            continue;
        };
        let Some(digest) = CheckpointDigest::from_bytes(&value) else {
            *complete = false;
            continue;
        };
        digests.insert(RoomOperationId::from_bytes(id), digest);
    }
    Ok(digests)
}

/// The stubs of the records pruned from `scopes` (P-SPACE-CHECKPOINTS slice
/// SC4b). A stub that no longer reads is left out, logged: the record it
/// stood for then waits as a missing one would.
fn stored_stubs_checked(
    app: &HubApp,
    scopes: &BTreeSet<RoomScopeId>,
    complete: &mut bool,
) -> Result<BTreeMap<RoomOperationId, GovernanceStub>, ScopedRoomError> {
    let mut stubs = BTreeMap::new();
    for scope_id in scopes {
        let rows = app.store().room_scoped_index_range(
            Table::GovStubs,
            &gov_stubs_key(*scope_id, RoomOperationId::from_bytes([0; 32])),
            &gov_stubs_key(*scope_id, RoomOperationId::from_bytes([u8::MAX; 32])),
            usize::MAX,
        )?;
        for (key, value) in rows {
            if key.len() != 64 {
                *complete = false;
                continue;
            }
            let Some(operation_id) = id_at(&key, 32).map(RoomOperationId::from_bytes) else {
                *complete = false;
                continue;
            };
            match GovernanceStub::from_bytes(&value) {
                Some(stub)
                    if derive_room_scope_id(&stub.scope).ok() == Some(*scope_id)
                        && matches!(
                            stub.scope.kind,
                            RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
                        ) =>
                {
                    stubs.insert(operation_id, stub);
                }
                _ => {
                    *complete = false;
                    tracing::warn!(operation = ?operation_id,
                        "scoped governance: a stored stub is malformed");
                }
            }
        }
    }
    Ok(stubs)
}

/// Test-only: how many governance record bodies [`load`] decoded, every room
/// and load counted: one per stored record.
#[cfg(test)]
static LOAD_RECORD_DECODES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Test-only: [`LOAD_RECORD_DECODES`].
#[cfg(test)]
pub(super) fn load_record_decodes() -> u64 {
    LOAD_RECORD_DECODES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Test-only: starts the [`LOAD_RECORD_DECODES`] count again.
#[cfg(test)]
pub(super) fn reset_load_record_decodes() {
    LOAD_RECORD_DECODES.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// `room_id`'s evaluator rebuilt from its stored governance records (see
/// [`load_in_store`]), off a runtime worker ([`crate::run_store_work`]): a
/// cold start's replays no longer hold the async executor while they run.
fn load(app: &HubApp, room_id: RoomId) -> Result<RoomGovernance, ScopedRoomError> {
    crate::run_store_work(|| load_in_store(app, room_id))
}

/// [`load`] itself: one insert over the stored records, taking the frontiers
/// and checkpoint digests the governance tables keep instead of deriving
/// them again (P-SPACE-CHECKPOINTS slice SC2), and the stubs of the records
/// pruned (slice SC4b). A stored record that no longer reads is left out,
/// logged. Each record body is decoded once, and each scope's operations are
/// read in one read transaction.
fn load_in_store(app: &HubApp, room_id: RoomId) -> Result<RoomGovernance, ScopedRoomError> {
    #[cfg(any(test, feature = "swarm-hooks"))]
    let _timer = super::metrics::Timer::start(super::metrics::Phase::SpaceLoad);
    #[cfg(test)]
    app.scoped_room_runtime
        .governances()
        .loads
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let store = app.store();
    // SW-16: read before anything else, so an evaluator read across a
    // reopen of the database is loaded again on its next use.
    let generation = store.database_generation();
    let mirror_before = store.mirror_governance_stamp(room_id).ok();
    let mut mirror_complete = true;
    let rows = store.room_scoped_index_range(
        Table::GovRecords,
        &gov_records_key(room_id, RoomOperationId::from_bytes([0; 32])),
        &gov_records_key(room_id, RoomOperationId::from_bytes([u8::MAX; 32])),
        usize::MAX,
    )?;
    let mut inputs = Vec::with_capacity(rows.len());
    let mut frontiers = BTreeMap::new();
    let mut scopes = BTreeSet::new();
    let mut arrived_after_removal = BTreeSet::new();
    // One read transaction per scope, not one per record.
    let mut readers: BTreeMap<RoomScopeId, hub_store::RoomScopedDurableScopeReader> =
        BTreeMap::new();
    for (key, value) in rows {
        if key.len() != 64 || value.len() < 73 {
            mirror_complete = false;
        }
        let (Some(operation_id), Some(scope_id)) = (id_at(&key, 32), id_at(&value, 0)) else {
            mirror_complete = false;
            tracing::warn!(
                room = ?room_id,
                "scoped governance: a stored record's row is malformed"
            );
            continue;
        };
        let operation_id = RoomOperationId::from_bytes(operation_id);
        let scope_id = RoomScopeId::from_bytes(scope_id);
        scopes.insert(scope_id);
        let reader = match readers.entry(scope_id) {
            std::collections::btree_map::Entry::Occupied(reader) => reader.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(store.room_scoped_durable_scope_reader(scope_id)?)
            }
        };
        let Some(operation) = reader.operation(operation_id)? else {
            mirror_complete = false;
            tracing::warn!(
                room = ?room_id,
                operation = ?operation_id,
                "scoped governance: a stored record's operation is missing"
            );
            continue;
        };
        // Decode the record's body once: its header restores the input, and
        // its action says what the frontier and checkpoint tables hold of it.
        let record = match decode_governance_record(&operation) {
            Ok(record) => record,
            Err(refusal) => {
                mirror_complete = false;
                tracing::warn!(
                    room = ?room_id,operation = ?operation_id,?refusal,
                    "scoped governance: a stored record's header does not decode"
                );
                continue;
            }
        };
        #[cfg(test)]
        LOAD_RECORD_DECODES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let action = record.decode_action();
        if value
            .get(STANDING_AT)
            .is_some_and(|standing| *standing & ARRIVED_AFTER_REMOVAL != 0)
        {
            arrived_after_removal.insert(operation_id);
        }
        let derives_frontier = action.is_ok_and(|action| {
            has_frontier(&action)
                || matches!(
                    action,
                    DecodedRoomScopedControlAction::GovernanceCheckpoint(_)
                )
        });
        if derives_frontier && let Some(frontier) = stored_frontier(app, operation_id)? {
            frontiers.insert(operation_id, frontier);
        }
        match GovernanceInput::from_record(Arc::new(operation), record) {
            Ok(input) => inputs.push(input),
            Err(refusal) => {
                mirror_complete = false;
                tracing::warn!(
                    room = ?room_id,operation = ?operation_id,?refusal,
                    "scoped governance: a stored record's header does not decode"
                );
            }
        }
    }
    let now_ms = admission_now_ms(app)?;
    let mut evaluator = GovernanceEvaluator::new(room_id, now_ms);
    // ADR 0068: a checkpoint's digest is stored only once this device
    // recomputed it; an effective checkpoint without one is not missing.
    let digests = stored_digests_checked(app, room_id, &mut mirror_complete)?;
    evaluator.seed(frontiers, digests);
    let stubs = stored_stubs_checked(app, &scopes, &mut mirror_complete)?;
    evaluator.seed_stubs(stubs);
    evaluator.insert(inputs);
    let mirror_after = store.mirror_governance_stamp(room_id).ok();
    Ok(RoomGovernance {
        mirror_stamp: mirror_before.filter(|stamp| mirror_complete && Some(*stamp) == mirror_after),
        evaluator,
        generation,
        now_ms,
        #[cfg(test)]
        builds: Arc::clone(&app.scoped_room_runtime.governances().builds),
        #[cfg(test)]
        last_state: None,
        uncommitted: None,
        reports_seen: false,
        authored: BTreeMap::new(),
        authored_changed: BTreeSet::new(),
        line_cache: BTreeMap::new(),
        bundle_cache: BTreeMap::new(),
        bundle_device_exposure: BTreeMap::new(),
        bundle_listings: BTreeMap::new(),
        arrived_after_removal: Arc::new(arrived_after_removal),
        held_since: held_since(store, room_id)?,
        held_since_unwritten: false,
        #[cfg(test)]
        line_walks: 0,
    })
}

/// The evaluator in `slot`, `room_id`'s, loaded when it is not in memory.
///
/// SW-16: the store may have opened its database again in place since the
/// evaluator was loaded, from the disk, losing the relayed records not on
/// it yet; the evaluator may hold some of them, and nothing may be judged
/// against what the store no longer has. It is loaded again from the store,
/// as at a restart, and sync brings the lost records back like any missing
/// one. Changes of this thread's that did not land rest on what it held:
/// they are refused, every later use of this writer's with them, and the
/// evaluator goes once it lets go of the room's lock ([`with`],
/// [`RoomLock`]). While another thread's writer holds the room's lock, its
/// evaluator stays for the readers as it is until that commit lands or
/// fails; the next use after that loads the room again.
fn current<'slot>(
    app: &HubApp,
    room_id: RoomId,
    slot: &'slot mut Option<RoomGovernance>,
) -> Result<&'slot mut RoomGovernance, ScopedRoomError> {
    // CLK-2: an evaluator whose clock an agreed server time moved past what
    // admission allows now (the offset lapsed, the clock was set back) loads
    // again on this clock, so no server-derived time stays in it.
    if let Some(governance) = slot.as_ref()
        && !governance.foreign()
        && governance.uncommitted.is_none()
        && governance.now_ms > admission_now_ms(app)?.saturating_add(FUTURE_DATED_MS)
    {
        *slot = None;
    }
    if let Some(governance) = slot.as_ref() {
        let generation = app.store().database_generation();
        if governance.generation != generation {
            if governance.foreign() {
                return Ok(slot.as_mut().expect("the evaluator checked above"));
            }
            if governance.uncommitted.is_some() {
                return Err(ScopedRoomError::StoreReopened);
            }
            *slot = None;
        }
    }
    if slot.is_none() {
        *slot = Some(load(app, room_id)?);
    }
    slot.as_mut()
        .ok_or(ScopedRoomError::SpaceNotFound { room_id })
}

/// The 32 bytes of `bytes` at `at`, if it holds them.
fn id_at(bytes: &[u8], at: usize) -> Option<[u8; 32]> {
    bytes.get(at..at + 32)?.try_into().ok()
}

/// `room_id`'s governance as [`state`] reads it, only when it is in memory and current: never a
/// load from the store and never a wait on a writer holding the room's evaluator, so a reader
/// that may do without a room (an account's shared Spaces) never folds one or holds a send up.
pub(super) fn loaded_state(app: &HubApp, room_id: RoomId) -> Option<Arc<GovernanceState>> {
    let slot = app
        .scoped_room_runtime
        .governances()
        .existing_slot(room_id)?;
    let mut guard = match slot.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return None,
    };
    let governance = guard.as_mut()?;
    if governance.generation != app.store().database_generation() && !governance.foreign() {
        return None;
    }
    Some(governance.read())
}

/// A capacity reader never observes this thread's own uncommitted signing.
pub(super) fn committed_state(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Arc<GovernanceState>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(match &governance.uncommitted {
            Some(pending) => Arc::clone(&pending.before),
            None => governance.state(),
        })
    })
}

/// Runs `f` on `room_id`'s evaluator, loading it first when it is not in
/// memory. Routine Pending/Rejected results keep it; other errors reload it --
/// save a reopen of the store under this thread's changes that did not land
/// ([`current`]): they stay, so every later use of this writer's is refused
/// too, until it lets go of the room's lock ([`RoomLock`]), never loaded
/// afresh without them part way through.
fn with<T>(
    app: &HubApp,
    room_id: RoomId,
    f: impl FnOnce(&mut RoomGovernance) -> Result<T, ScopedRoomError>,
) -> Result<T, ScopedRoomError> {
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let mut cold = None;
    let result = current(app, room_id, &mut guard).and_then(|governance| {
        if governance.uncommitted.is_none()
            && !std::mem::replace(&mut governance.reports_seen, true)
        {
            cold = Some(governance.state());
        }
        let result = f(governance);
        if result.is_ok() {
            let kind = governance.uncommitted.as_ref().map_or_else(
                || governance.evaluator.current_state().space_kind(),
                |pending| pending.before.space_kind(),
            );
            app.scoped_room_runtime
                .group_calls()
                .observe_kind(room_id, kind);
        }
        result
    });
    if result.as_ref().is_err_and(|error| {
        !matches!(
            error,
            ScopedRoomError::StoreReopened
                | ScopedRoomError::Pending { .. }
                | ScopedRoomError::Rejected(_)
        )
    }) {
        *guard = None;
    }
    if guard.as_ref().is_none_or(RoomGovernance::holds_nothing) {
        app.scoped_room_runtime
            .governances()
            .release_if_idle(room_id, &slot, || true);
    }
    drop(guard);
    if let Some(state) = cold {
        super::reporting::permissions_changed(app, room_id, None, &state, true);
    }
    result
}

/// Test-only: the clock `room_id`'s loaded evaluator judges future-dated
/// records against, if it is loaded.
#[cfg(test)]
pub(super) fn evaluator_now_ms(app: &HubApp, room_id: RoomId) -> Option<u64> {
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    slot.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|governance| governance.now_ms)
}

/// Test-only: how many rooms hold a governance slot.
#[cfg(test)]
pub(super) fn rooms_tracked(app: &HubApp) -> usize {
    app.scoped_room_runtime
        .governances()
        .rooms
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len()
}

/// Test-only: drops `room_id`'s evaluator, so the next use reloads it from
/// the store.
#[cfg(test)]
pub(super) fn reload(app: &HubApp, room_id: RoomId) {
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// `room_id`'s governance as every read sees it now (see the module
/// documentation): updated once per change, shared.
pub(super) fn state(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Arc<GovernanceState>, ScopedRoomError> {
    with(app, room_id, |governance| Ok(governance.read()))
}

/// Where `device`'s next channel creation in `room_id` stands at `at_ms` (hostile audit review
/// of land/c2, B1.3): its own newest Space record's signed time, which a creation is never dated
/// before, how full its creation bucket is, and whether the signed-time rate is reached.
pub(super) fn own_creation_standing(
    app: &HubApp,
    room_id: RoomId,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    at_ms: u64,
) -> Result<hub_room::OwnCreationStanding, ScopedRoomError> {
    let chain = hub_core::room_scoped_governance::derive_room_scoped_chain_ref(
        &hub_core::room_scoped_governance::RoomScopedChainRefIdBody {
            version: hub_core::wire::WireVersion::new(),
            scope: authoring::space_scope(room_id),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        },
    )?;
    with(app, room_id, |governance| {
        Ok(governance.evaluator.own_creation_standing(
            &chain,
            (account_id, device.device_id(), device.generation()),
            at_ms,
        ))
    })
}

/// Whether an anchor naming `heads` holds the loss `loss` in `room_id`'s
/// governance (P-SPACE-AUTHZ): what the content index reads a lane's anchors
/// by.
pub(super) fn anchor_holds(
    app: &HubApp,
    room_id: RoomId,
    heads: &[RoomOperationId],
    loss: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance.evaluator.anchor_holds(heads, loss))
    })
}

/// Resolve moderation subjects with the same causal conflict rules as current governance.
pub(super) fn records_at(
    app: &HubApp,
    room: RoomId,
    heads: &[RoomOperationId],
    subjects: &[hub_core::room_scoped_governance::SubjectKey],
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    with(app, room, |governance| {
        Ok(governance.evaluator.records_at(heads, subjects))
    })
}

/// The Space heads the stored channel-scope record `operation_id`'s anchor
/// names in `room_id`'s governance (P-SPACE-AUTHZ), `None` for a record
/// without one.
pub(super) fn record_anchor_heads(
    app: &HubApp,
    room_id: RoomId,
    operation_id: RoomOperationId,
) -> Result<Option<Vec<RoomOperationId>>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance.evaluator.record_anchor_heads(operation_id))
    })
}

/// The key line `channel` was on in `room_id`'s governance an anchor naming
/// `heads` was written under (P-KEY-BUNDLE: content is judged by its line
/// at its anchor).
pub(super) fn channel_line_at(
    app: &HubApp,
    room_id: RoomId,
    channel: RoomChannelId,
    space_line: RoomChannelId,
    heads: &[RoomOperationId],
) -> Result<RoomChannelId, ScopedRoomError> {
    with(app, room_id, |governance| {
        // Anchor halves are codec-bounded to four heads each. Larger internal
        // queries remain correct but cannot grow a cache entry.
        if heads.len() > 2 * hub_core::limits::ROOM_SCOPED_ANCHOR_HEADS {
            #[cfg(test)]
            {
                governance.line_walks += 1;
            }
            return Ok(governance
                .evaluator
                .channel_line_at(channel, space_line, heads));
        }
        let mut normalized = heads.to_vec();
        normalized.sort_unstable();
        normalized.dedup();
        let key = (channel, space_line, normalized);
        if let Some(line) = governance.line_cache.get(&key) {
            return Ok(*line);
        }
        let line = governance
            .evaluator
            .channel_line_at(channel, space_line, &key.2);
        #[cfg(test)]
        {
            governance.line_walks += 1;
        }
        if governance.line_cache.len() >= 4096 {
            governance.line_cache.clear();
        }
        governance.line_cache.insert(key, line);
        Ok(line)
    })
}

/// Whether an anchor naming `heads` holds one naming `earlier`, in
/// `room_id`'s governance (P-SPACE-AUTHZ).
pub(super) fn anchor_covers(
    app: &HubApp,
    room_id: RoomId,
    heads: &[RoomOperationId],
    earlier: &[RoomOperationId],
) -> Result<bool, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance.evaluator.anchor_covers(heads, earlier))
    })
}

/// The previous checkpoint a checkpoint written now in `room_id`'s Space
/// scope, or `channel`'s, names, once one is due (P-SPACE-CHECKPOINTS
/// section 3, slice SC5): `Some(None)` for the scope's first.
pub(super) fn checkpoint_due(
    app: &HubApp,
    room_id: RoomId,
    channel: Option<RoomChannelId>,
    author: AccountId,
) -> Result<Option<Option<RoomOperationId>>, ScopedRoomError> {
    with(app, room_id, |governance| {
        if !governance.evaluator.checkpoint_authoring_ready(channel) {
            return Ok(None);
        }
        Ok(governance.evaluator.checkpoint_due(channel, author))
    })
}

/// `room_id`'s newest effective Space checkpoint whose roots this device
/// recomputed and found equal (ADR 0068), and its state root.
pub(super) fn newest_checkpoint(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Option<(RoomOperationId, [u8; 32])>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance
            .evaluator
            .newest_checkpoint(None)
            .map(|(operation_id, digest)| (operation_id, digest.state_root)))
    })
}

/// The state root of `checkpoint`, a checkpoint of `room_id` with effect
/// here whose roots this device recomputed and found equal (ADR 0068): the
/// recomputation runs now when it is cheap or the replay credit covers it.
/// `None` for any other record, a root that differs, and one not recomputed
/// yet.
pub(super) fn verified_checkpoint(
    app: &HubApp,
    room_id: RoomId,
    checkpoint: RoomOperationId,
) -> Result<Option<[u8; 32]>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(governance
            .evaluator
            .verified_checkpoint(checkpoint)
            .map(|digest| digest.state_root))
    })
}

/// `room_id`'s governance before the records this device signed through
/// [`sign`] and has not committed yet: [`state`] while there are none.
pub(super) fn state_before_authored(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Arc<GovernanceState>, ScopedRoomError> {
    with(app, room_id, |governance| {
        Ok(match &governance.uncommitted {
            Some(uncommitted) => Arc::clone(&uncommitted.before),
            None => governance.state(),
        })
    })
}

/// What refuses a record this device authored: the reason the evaluator
/// gives it, as the fold's `require_admit` reported one.
fn authored_refusal(verdict: Option<&GovernanceVerdict>) -> ScopedRoomError {
    match verdict {
        Some(GovernanceVerdict::NoEffect(reason))
        | Some(GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason))) => {
            ScopedRoomError::Rejected(*reason)
        }
        Some(GovernanceVerdict::Pending(GovernanceWait::Missing(missing))) => {
            ScopedRoomError::Pending {
                missing: missing.len(),
            }
        }
        Some(GovernanceVerdict::Held | GovernanceVerdict::Pending(_)) | None => {
            ScopedRoomError::Pending { missing: 0 }
        }
        Some(GovernanceVerdict::Reject(_) | GovernanceVerdict::Effective) => {
            ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload)
        }
    }
}

/// Review of never-brick SP-3: the key management this build signs no more,
/// on any device but the owner's, while the room's governance holds a
/// critical record it cannot apply whose author holds `MANAGE_SPACE` now
/// (`hub_room::GovernanceState::keys_held_back_for`):
/// a key rotation (an owed rotation's payment is one) and a channel access
/// grant. Such a record may narrow who reads the channels under a rule this
/// build cannot read, so sealing keys under the member list it knows could
/// reach someone that rule removed. A channel's first epoch, every other
/// record and every verdict go on.
fn manages_keys(action: &DecodedRoomScopedControlAction) -> bool {
    match action {
        DecodedRoomScopedControlAction::ChannelKeyEpoch(announcement) => {
            announcement.epoch.previous_epoch_id.is_some()
        }
        DecodedRoomScopedControlAction::ChannelAccessGranted(_) => true,
        _ => false,
    }
}

/// Signs `control`, a governance action, as `author`'s `device`'s next
/// record in `scope` after `batch` -- the uncommitted records of the same
/// batch authored before it, in dependency order
/// ([`authoring::next_step_after`]) -- with the header the room's evaluator
/// drafts, and inserts it there (see the module documentation). Refused,
/// with the reason the fold's `require_admit` gave, unless the evaluator
/// finds it effective. A channel's genesis carries no channel proof; every
/// other channel record does.
pub(super) fn sign(
    app: &HubApp,
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    sign_with_pending(
        app, device, None, scope, author, control, batch, now_ms, false, None,
    )
}

/// [`sign`] for a title record (ADR 0063 F7), an ownership offer or
/// acceptance: `root`, the author account's root key, signs the record at
/// its place on the device chain before the device signs the operation.
pub(super) fn sign_title_record(
    app: &HubApp,
    device: &DeviceKeyBundle,
    root: &hub_crypto::RootSigningKey,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let scope = authoring::space_scope(author.room_id());
    sign_with_pending(
        app,
        device,
        Some(root),
        scope,
        author,
        control,
        batch,
        now_ms,
        false,
        None,
    )
}

/// [`sign`] for a fix of `removed`'s past (ADR 0062 N2): its causal parents leave out every
/// record `removed` signed at or after its removal.
#[allow(clippy::too_many_arguments)]
pub(super) fn sign_device_past_fix(
    app: &HubApp,
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    removed: authoring::RemovedDevice,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    sign_with_pending(
        app,
        device,
        None,
        scope,
        author,
        control,
        batch,
        now_ms,
        false,
        Some(removed),
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "The signature binds account authority and scope to an exact pending batch and creation time."
)]
fn sign_with_pending(
    app: &HubApp,
    device: &DeviceKeyBundle,
    root: Option<&hub_crypto::RootSigningKey>,
    scope: RoomScopeIdBody,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
    allow_pending: bool,
    excluding: Option<authoring::RemovedDevice>,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    // Multi-account Seeder: a serving-only app signs no governance record.
    if app.serving_only() {
        return Err(ScopedRoomError::ServingOnly);
    }
    let room_id = scope.room_id;
    let account_id = author.account_id();
    // P-SPACE-AUTHZ section 1: a channel-scope record names the Space
    // governance it was written under, whose losses take from it.
    let anchored;
    let control = match scope.channel_id {
        Some(_) => {
            let held = state(app, room_id)?;
            let anchor = authoring::current_anchor_after(app.store(), &held, room_id, None, batch)?;
            anchored = control.clone().anchored(anchor);
            &anchored
        }
        None => control,
    };
    let (author_seq, previous, causal_parents) =
        authoring::next_step_after(app.store(), scope, account_id, device, batch)?;
    let causal_parents = match excluding {
        Some(removed) => {
            authoring::parents_before_removal(app.store(), scope, causal_parents, removed)?
        }
        None => causal_parents,
    };
    let real_ms = admission_now_ms(app)?;
    let bound_ms = own_chain_bound_ms(app);
    let envelope = match scope.channel_id {
        Some(channel_id) if control.kind != RoomScopedControlKind::CHANNEL_CREATED => {
            authoring::channel_grant_authority(room_id, channel_id)?
        }
        _ => authoring::space_authority(room_id)?,
    };
    let action = control.decode()?;
    let chained: BTreeSet<RoomOperationId> = batch
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    // Uncommitted records this record does not chain after were abandoned,
    // as another thread's are: only a writer not holding the room's lock
    // leaves any, and they leave with the evaluator.
    let abandoned = guard.as_ref().is_some_and(|governance| {
        governance.foreign()
            || !governance
                .authored
                .keys()
                .all(|operation_id| chained.contains(operation_id))
    });
    if abandoned {
        *guard = None;
    }
    let governance = current(app, room_id, &mut guard)?;
    if manages_keys(&action)
        && governance
            .evaluator
            .current_state()
            .keys_held_back_for(account_id)
    {
        return Err(ScopedRoomError::KeysNeedUpdate { room_id });
    }
    let opened = governance.uncommitted.is_none();
    governance.begin();
    // The author's own record is not future-dated to itself, but its clock
    // never moves the evaluator's past what admission would allow.
    governance.advance(real_ms.max(now_ms.min(real_ms.saturating_add(FUTURE_DATED_MS))));
    let authoring::GovernanceStep {
        author_seq,
        previous,
        causal_parents,
        floor_ms,
    } = authoring::governance_step(
        app.store(),
        scope,
        batch,
        (author_seq, previous, causal_parents),
        bound_ms,
        &|chain, at_most_ms| governance.evaluator.chain_newest_within(chain, at_most_ms),
    )?;
    let draft = GovernanceDraft {
        scope,
        author_account_id: account_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_seq,
        action: &action,
    };
    let header = governance.evaluator.draft_header(&draft)?;
    let mut control = match &action {
        DecodedRoomScopedControlAction::GovernanceCheckpoint(placeholder) => {
            let parents = &causal_parents;
            let mut committed =
                committed_checkpoint(governance, scope, placeholder, &header, previous, parents)?;
            // A channel checkpoint keeps the anchor it was written under.
            committed.ext = control.ext.clone();
            committed
        }
        _ => control.clone(),
    };
    // ADR 0062 H4: never dated before what it names, whatever this clock says.
    let stamp = now_ms.max(floor_ms);
    // Review G2: a loss is never dated before what it names, beyond the
    // slack, which every member refuses; never-brick SP-1: nor is a channel
    // creation; GOV-01/GOV-10: nor a join guard or onboarding version.
    let stamp = if hub_room::is_clock_bounded(&action)
        || matches!(action, DecodedRoomScopedControlAction::ChannelCreated(_))
    {
        let anchor: Vec<RoomOperationId> = control
            .ext
            .anchor
            .as_ref()
            .map(|anchor| anchor.space.as_slice().to_vec())
            .unwrap_or_default();
        governance
            .evaluator
            .named_signed_at(&header, &action, &anchor)
            .map_or(stamp, |named| {
                stamp.max(named.saturating_sub(FUTURE_DATED_MS))
            })
    } else {
        stamp
    };
    let mut id_body = RoomScopedOperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        scope,
        author_account_id: account_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: signing_manifest(author, device),
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority: envelope,
        created_at_ms: stamp,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(encode_canonical_body(&GovernanceRecord {
            header: header.clone(),
            action: control.clone(),
        })?)?,
    };
    // ADR 0063 F7: the author account's root signs the digest of the whole
    // id body with the title record's signature zeroed, so the signature
    // binds the authority, parents and time too; a title record never leaves
    // unsigned.
    if matches!(
        action,
        DecodedRoomScopedControlAction::OwnershipOffered(_)
            | DecodedRoomScopedControlAction::OwnershipAccepted(_)
            | DecodedRoomScopedControlAction::OwnershipOfferClosed(_)
    ) {
        let root = root.ok_or(ScopedRoomError::Rejected(
            ScopedRejectReason::InvalidOwnershipOfferContext,
        ))?;
        let title = SpaceTitleRecordSigned::of_id_body(&id_body).ok_or(
            ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload),
        )?;
        let signature = root.sign_space_title_record(&title)?;
        let ext = control.ext.clone();
        control = match &action {
            DecodedRoomScopedControlAction::OwnershipOffered(offer) => {
                RoomScopedControlAction::ownership_offered(&RoomOwnershipOfferedAction {
                    account_signature: signature,
                    ..offer.clone()
                })?
            }
            DecodedRoomScopedControlAction::OwnershipAccepted(acceptance) => {
                RoomScopedControlAction::ownership_accepted(&RoomOwnershipAcceptedAction {
                    account_signature: signature,
                    ..acceptance.clone()
                })?
            }
            DecodedRoomScopedControlAction::OwnershipOfferClosed(close) => {
                RoomScopedControlAction::ownership_offer_closed(&RoomOwnershipOfferClosedAction {
                    account_signature: signature,
                    ..close.clone()
                })?
            }
            _ => unreachable!("judged a title record above"),
        };
        control.ext = ext;
        id_body.operation_body = BoundedBytes::new(encode_canonical_body(&GovernanceRecord {
            header,
            action: control,
        })?)?;
    }
    let operation_id = derive_room_scoped_operation_id(&id_body)?;
    let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
        version: WireVersion::new(),
        operation_id,
        id_body,
    })?;
    let input = GovernanceInput::from_operation(Arc::new(signed.clone()))
        .map_err(|_| ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload))?;
    let report = governance.insert(vec![input.clone()]);

    let verdict = governance.evaluator.verdict(operation_id);
    let pending_allowed = allow_pending
        && matches!(
            action,
            DecodedRoomScopedControlAction::TargetInviteCreated(_)
                | DecodedRoomScopedControlAction::JoinLinkCreated(_)
        )
        && verdict
            == Some(&GovernanceVerdict::NoEffect(
                ScopedRejectReason::GroupApprovalRequired,
            ));
    #[cfg(any(test, feature = "swarm-hooks"))]
    let pending_allowed = pending_allowed || super::swarm_hooks_historical_signer();
    // The modified-client fixture must be able to deliver the actual signed
    // invite even when our own evaluator already knows it has no effect.
    #[cfg(test)]
    let pending_allowed = pending_allowed
        || (matches!(
            action,
            DecodedRoomScopedControlAction::TargetInviteCreated(_)
        ) && super::pacing::MODIFIED_CLIENT.with(std::cell::Cell::get)
            && verdict
                == Some(&GovernanceVerdict::NoEffect(
                    ScopedRejectReason::OnboardingPending,
                )));
    if !report.refused.is_empty()
        || (verdict != Some(&GovernanceVerdict::Effective) && !pending_allowed)
    {
        let refusal = authored_refusal(verdict);
        // Nothing names a record just signed, so it leaves alone.
        governance.remove(&[operation_id]);
        if opened {
            // The refused record was the use case's only uncommitted one:
            // removing it leaves the evaluator as one that never saw it, so
            // the room need not be reloaded when the lock is let go.
            debug_assert!(governance.authored.is_empty());
            governance.uncommitted = None;
        }
        return Err(refusal);
    }
    governance.authored.insert(operation_id, input);
    governance.authored_changed.extend(report.changed);
    Ok(signed)
}

/// The manifest `device` signs under: the account's current one. Under the swarm hooks'
/// historical signer (ADR 0062 round 3, a removed device as a thief's modified client would sign)
/// it is the newest manifest that still lists the device.
fn signing_manifest(
    author: &AcceptedRoomAccountAuthority,
    device: &DeviceKeyBundle,
) -> hub_core::ids::ManifestId {
    #[cfg(any(test, feature = "swarm-hooks"))]
    if super::swarm_hooks_historical_signer()
        && let Some(manifest) = author
            .manifests()
            .all_manifests()
            .filter(|manifest| {
                author
                    .manifests()
                    .active_device(
                        author.account_id(),
                        manifest.manifest_id,
                        device.device_id(),
                        device.generation(),
                    )
                    .is_some()
            })
            .max_by_key(|manifest| manifest.id_body.generation)
    {
        return manifest.manifest_id;
    }
    let _ = device;
    author.current_manifest().manifest_id
}

/// The checkpoint `placeholder` names, with the commitments of the causal
/// past its record will have (P-SPACE-CHECKPOINTS section 2): its previous
/// operation, its causal parents and the records its header names, as every
/// device recomputes it.
fn committed_checkpoint(
    governance: &mut RoomGovernance,
    scope: RoomScopeIdBody,
    placeholder: &RoomGovernanceCheckpointAction,
    header: &GovernanceHeader,
    previous: Option<RoomOperationId>,
    causal_parents: &RoomOperationCausalParents,
) -> Result<RoomScopedControlAction, ScopedRoomError> {
    let mut roots: Vec<RoomOperationId> = causal_parents.as_slice().to_vec();
    roots.extend(previous);
    for write in header.writes.as_slice() {
        roots.extend(write.supersedes.as_slice().iter().copied());
    }
    for read in header.reads.as_slice() {
        roots.extend(read.seen.as_slice().iter().copied());
    }
    roots.extend(header.authority.as_slice().iter().copied());
    roots.sort_unstable();
    roots.dedup();
    // A due counter alone cannot sign commitments the current nested reducer
    // cannot yet reconstruct. Recheck here under the room owner, including
    // callers that did not go through sweep scheduling.
    if !governance
        .evaluator
        .checkpoint_authoring_ready(scope.channel_id)
    {
        return Err(ScopedRoomError::Pending { missing: 0 });
    }
    // Bring the kept state up to the records this writer already inserted, so
    // the digest can come from it when the roots cover the live graph (B6).
    let _ = governance.state();
    let digest = governance
        .evaluator
        .checkpoint_digest_at_naming(scope, &roots, placeholder.previous)
        .ok_or(ScopedRoomError::Pending { missing: 0 })?;
    Ok(RoomScopedControlAction::governance_checkpoint(
        &RoomGovernanceCheckpointAction {
            version: WireVersion::new(),
            rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION,
            previous: placeholder.previous,
            covered_chains: digest.covered_chains,
            covered_root: digest.covered_root,
            state_rows: digest.state_rows,
            state_root: digest.state_root,
            stub_count: digest.stub_count,
            stub_root: digest.stub_root,
            ext: placeholder.ext.clone(),
        },
    )?)
}

/// What the governance of a batch this device authored needs at its
/// commit: the epochs whose standing it moved, whose content the content
/// index judges again, and the governance tables' rows.
pub(super) struct AuthoredGovernance {
    pub(super) changed_epochs: BTreeSet<(RoomChannelId, ChannelKeyEpochId)>,
    pub(super) changed_content: BTreeSet<RoomOperationId>,
    pub(super) rows: RoomScopedIndexDelta,
}

/// The governance of `operations`, a batch of records this device signed
/// through [`sign`], at its commit to `revision`, in the order the commit
/// stores them ([`stored_order`]): `None` when the batch holds no
/// governance record. A governance record [`sign`] did not insert is
/// refused as waiting.
pub(super) fn authored(
    app: &HubApp,
    room_id: RoomId,
    operations: &[SignedRoomScopedOperation],
    revision: u64,
) -> Result<Option<AuthoredGovernance>, ScopedRoomError> {
    let records: Vec<SignedRoomScopedOperation> = operations
        .iter()
        .filter(|operation| {
            operation.unsigned.id_body.operation_kind == RoomOperationKind::GOVERNANCE
        })
        .cloned()
        .collect();
    if records.is_empty() {
        return Ok(None);
    }
    let stored = stored_order(&records);
    with(app, room_id, |governance| {
        let unsigned = stored
            .iter()
            .any(|operation_id| !governance.authored.contains_key(operation_id));
        if unsigned {
            return Err(ScopedRoomError::Pending { missing: 0 });
        }
        let changed = governance.authored_changed.clone();
        let changed_epochs = epochs_of(&governance.evaluator, stored.iter().chain(&changed));
        let rows = table_rows(governance, room_id, &stored, &changed, revision)?;
        Ok(Some(AuthoredGovernance {
            changed_epochs,
            changed_content: content_changes(&governance.evaluator, &changed),
            rows,
        }))
    })
}

/// Records that the authored `operations` were committed: they leave the
/// uncommitted set, and once none is left the changes have landed.
pub(super) fn committed(app: &HubApp, room_id: RoomId, operations: &[SignedRoomScopedOperation]) {
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(governance) = guard.as_mut() else {
        return;
    };
    if operations.iter().any(|operation| {
        matches!(
            operation.unsigned.id_body.scope.kind,
            RoomScopeKind::SPACE_GOVERNANCE | RoomScopeKind::CHANNEL_AUTHORITY
        )
    }) {
        governance.bundle_device_exposure.retain(|_, memo| {
            !matches!(memo, super::key_bundle::DeviceExposureMemo::Unavailable(_))
        });
    }
    for operation in operations {
        governance.authored.remove(&operation.unsigned.operation_id);
    }
    if !governance.authored.is_empty() {
        return;
    }
    let (relay_changed, before) = governance.land();
    if relay_changed {
        app.scoped_room_runtime
            .relay_pin_changes()
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    let cold = !std::mem::replace(&mut governance.reports_seen, true);
    let state = governance.read();
    drop(guard);
    super::reporting::permissions_changed(app, room_id, before.as_deref(), &state, cold);
    super::space_covers::release_replaced_images(app, room_id, before.as_deref(), &state);
}

/// Records that the commit of an admission that went through [`admit`]
/// landed, or that it had nothing to commit.
pub(super) fn landed(app: &HubApp, room_id: RoomId) {
    let slot = app.scoped_room_runtime.governances().slot(room_id);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(governance) = guard.as_mut() else {
        return;
    };
    let (relay_changed, before) = governance.land();
    if relay_changed {
        app.scoped_room_runtime
            .relay_pin_changes()
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    let cold = !std::mem::replace(&mut governance.reports_seen, true);
    let state = governance.read();
    drop(guard);
    super::reporting::permissions_changed(app, room_id, before.as_deref(), &state, cold);
    super::space_covers::release_replaced_images(app, room_id, before.as_deref(), &state);
}

/// How admission's stage 2 judged one governance candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum GovernanceOutcome {
    /// Admitted, with effect or without, or held: stored.
    Store,
    /// Waiting on the named records, with the scope each is asked in; an
    /// empty list waits on time or on records the pending buffer holds.
    Pending(Vec<(RoomScopeIdBody, RoomOperationId)>),
    /// Never stored: its header does not decode, or the evaluator rejects
    /// it.
    Reject(GovernanceRejection),
    /// Past the store bound of its removed author's chain (erratum E6):
    /// never stored, pulled again once the bound moves.
    Refused,
    /// Sent by a peer that spent its budget of rejected records
    /// ([`REJECTION_BUDGET`]): dropped unjudged, pulled again later.
    Throttled,
}

/// Why admission's stage 2 rejected a governance candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GovernanceRejection {
    /// Its body carries no header that decodes, or one naming no authority
    /// where its kind needs one.
    InvalidHeader,
    /// The evaluator's own reason.
    Evaluator(GovernanceRejectReason),
}

/// What admission's stage 2 did (see the module documentation).
pub(super) struct AdmittedGovernance {
    /// Each candidate's outcome, in the order they were handed in.
    pub(super) outcomes: Vec<(SignedRoomScopedOperation, GovernanceOutcome)>,
    /// Records no candidate carried that this admission made storable:
    /// ones an earlier admission left waiting in the evaluator after the
    /// pending buffer dropped them.
    pub(super) released: Vec<SignedRoomScopedOperation>,
    /// Every stored record whose standing the batch changed.
    pub(super) changed: BTreeSet<RoomOperationId>,
    pub(super) changed_content: BTreeSet<RoomOperationId>,
    /// The epochs whose announcement's standing the batch changed.
    pub(super) changed_epochs: BTreeSet<(RoomChannelId, ChannelKeyEpochId)>,
    /// PB-A (review m4): what the batch's rejections spend of each peer's
    /// budget, which admission spends ([`charge`]) only once nothing of it
    /// can fail any more.
    pub(super) charges: GovernanceCharges,
}

/// PB-A (review m4): the rejections one batch charged each peer, judged at
/// `at` ([`AdmittedGovernance::charges`]).
pub(super) struct GovernanceCharges {
    charged: BTreeMap<AccountId, u32>,
    at: Instant,
}

/// PB-A (review m4): spends `charges` against the budgets of `room_id`'s
/// peers, once the admission that judged them can no longer fail: one that
/// fails is judged again, and must charge nobody twice.
pub(super) fn charge(app: &HubApp, room_id: RoomId, charges: GovernanceCharges) {
    let governances = app.scoped_room_runtime.governances();
    for (origin, count) in charges.charged {
        governances.charge(room_id, origin, count, charges.at);
    }
}

fn content_changes(
    evaluator: &GovernanceEvaluator,
    changed: &BTreeSet<RoomOperationId>,
) -> BTreeSet<RoomOperationId> {
    changed
        .iter()
        .copied()
        .filter(|id| {
            evaluator
                .stored(*id)
                .is_none_or(|input| !super::index::content_neutral(&input.operation))
        })
        .collect()
}

/// Of `records`, the channel key epochs one of them announces, by channel:
/// the epochs whose standing moved when their standing did.
fn epochs_of<'a>(
    evaluator: &GovernanceEvaluator,
    records: impl Iterator<Item = &'a RoomOperationId>,
) -> BTreeSet<(RoomChannelId, ChannelKeyEpochId)> {
    let mut epochs = BTreeSet::new();
    for operation_id in records {
        let Some(input) = evaluator.stored(*operation_id) else {
            continue;
        };
        if let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(announcement)) =
            decode_room_scoped_control_action(&input.operation)
            && let Ok(epoch_id) = derive_channel_key_epoch_id(&announcement.epoch)
        {
            epochs.insert((announcement.epoch.channel_id, epoch_id));
        }
    }
    epochs
}

/// Whether a verdict means the record is stored.
fn storable(verdict: &GovernanceVerdict) -> bool {
    verdict.is_admitted() || *verdict == GovernanceVerdict::Held
}

/// Whether the store holds `operation_id`, a record the evaluator holds.
fn durable(app: &HubApp, evaluator: &GovernanceEvaluator, operation_id: RoomOperationId) -> bool {
    evaluator
        .stored(operation_id)
        .is_some_and(|input| stored_durably(app, &input.operation))
}

/// Whether the store holds `operation`.
fn stored_durably(app: &HubApp, operation: &SignedRoomScopedOperation) -> bool {
    derive_room_scope_id(&operation.unsigned.id_body.scope).is_ok_and(|scope_id| {
        app.store()
            .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
            .is_ok_and(|stored| stored.is_some())
    })
}

/// Of `inputs`, the candidates the evaluator does not hold that name a
/// record neither it nor the batch holds, each with what it waits on and
/// the scope each is asked in; one naming such a waiting candidate waits
/// with it.
fn lacking(
    evaluator: &GovernanceEvaluator,
    inputs: &BTreeMap<RoomOperationId, GovernanceInput>,
) -> BTreeMap<RoomOperationId, Vec<(RoomScopeIdBody, RoomOperationId)>> {
    let mut missing: BTreeMap<RoomOperationId, Vec<(RoomScopeIdBody, RoomOperationId)>> =
        BTreeMap::new();
    loop {
        let known = |id: RoomOperationId| {
            evaluator.verdict(id).is_some()
                || (inputs.contains_key(&id) && !missing.contains_key(&id))
        };
        let mut newly = Vec::new();
        for (operation_id, input) in inputs {
            if missing.contains_key(operation_id) || evaluator.verdict(*operation_id).is_some() {
                continue;
            }
            let lacking: Vec<(RoomScopeIdBody, RoomOperationId)> = input
                .references()
                .into_iter()
                .filter(|(id, _)| !known(*id))
                .map(|(id, reference)| (asked_scope(input, reference), id))
                .collect();
            if !lacking.is_empty() {
                newly.push((*operation_id, lacking));
            }
        }
        if newly.is_empty() {
            return missing;
        }
        missing.extend(newly);
    }
}

/// The device clock warning: what `candidates`' signed times say of this device's raw clock
/// ([`crate::message_clock::MessageClock::note_peer_signed`]), counting only records whose
/// signatures verified and whose author is another current member of the room by `state`, so a
/// stranger's records say nothing. They are read before admission: a record dated past the
/// allowed skew is never admitted, which is the very evidence. The account's runtime is told
/// when the warning changed.
fn note_peer_times(
    app: &HubApp,
    candidates: &[SignedRoomScopedOperation],
    state: &GovernanceState,
) {
    let Some(raw_ms) = admission_raw_ms(app) else {
        return;
    };
    let Ok(local) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let mut changed = false;
    for operation in candidates {
        let body = &operation.unsigned.id_body;
        if body.author_account_id != local && state.is_member(body.author_account_id) {
            changed |= app.message_clock().note_peer_signed(
                body.author_account_id,
                body.created_at_ms,
                raw_ms,
            );
        }
    }
    if changed {
        let _ =
            app.publish_state_invalidation(local, [crate::StateInvalidationScope::MessageClock]);
    }
}

/// Admission's stage 2 for `candidates`, the governance candidates whose
/// signatures verified (see the module documentation). `origins` names the
/// peer each candidate came from, if any -- over this call's session, or an
/// earlier call's for one the pending buffer held -- whose budget its
/// rejection spends. The caller holds the room's lock and ends the changes
/// with [`landed`] once its commit lands.
pub(super) fn admit(
    app: &HubApp,
    room_id: RoomId,
    candidates: Vec<SignedRoomScopedOperation>,
    origins: &BTreeMap<RoomOperationId, AccountId>,
) -> Result<AdmittedGovernance, ScopedRoomError> {
    let governances = app.scoped_room_runtime.governances();
    let now = Instant::now();
    // What each peer may still have rejected this window, spent as the
    // batch is judged: once it is gone, the peer's other candidates are
    // dropped unjudged.
    let mut remaining: BTreeMap<AccountId, u32> = candidates
        .iter()
        .filter_map(|operation| origins.get(&operation.unsigned.operation_id).copied())
        .map(|origin| (origin, governances.remaining(room_id, origin, now)))
        .collect();
    let mut charged: BTreeMap<AccountId, u32> = BTreeMap::new();
    let slot = governances.slot(room_id);
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if guard
        .as_ref()
        .is_some_and(|governance| governance.uncommitted.is_some())
    {
        *guard = None;
    }
    let governance = current(app, room_id, &mut guard)?;
    note_peer_times(app, &candidates, &governance.read());
    governance.begin();
    // ADR 0066 key custody: which candidates this device holds already, so
    // only a record first stored now may be marked as arrived after removal.
    let held_before: BTreeSet<RoomOperationId> = candidates
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .filter(|operation_id| governance.evaluator.verdict(*operation_id).is_some())
        .collect();
    let mut changed = governance.advance(admission_now_ms(app)?);
    let mut outcomes: Vec<(SignedRoomScopedOperation, Option<GovernanceOutcome>)> = Vec::new();
    let mut inputs: BTreeMap<RoomOperationId, GovernanceInput> = BTreeMap::new();
    for operation in candidates {
        let operation_id = operation.unsigned.operation_id;
        let origin = origins.get(&operation_id);
        if origin.is_some_and(|origin| remaining.get(origin) == Some(&0)) {
            outcomes.push((operation, Some(GovernanceOutcome::Throttled)));
            continue;
        }
        match GovernanceInput::from_operation(Arc::new(operation.clone())) {
            Ok(input) => {
                inputs.insert(operation_id, input);
                outcomes.push((operation, None));
            }
            Err(_) => {
                spend(&mut remaining, &mut charged, origin);
                outcomes.push((
                    operation,
                    Some(GovernanceOutcome::Reject(
                        GovernanceRejection::InvalidHeader,
                    )),
                ));
            }
        }
    }
    // The candidates the evaluator does not hold yet go in, save those
    // waiting on a record neither it nor the batch holds, each once what it
    // names of the batch is in ([`Plan`]): judged as it goes in, so no more
    // of a peer's go in than its budget has left. Every unstored record an
    // insert made rejected leaves again, with every record naming it: a
    // candidate among those is judged again without it, and a stored one
    // waits on it again, as after a reload. Only what read them is judged
    // again; every round inserts a record for good, refuses one or rejects
    // one, so the rounds end.
    let mut rejected: BTreeMap<RoomOperationId, GovernanceRejectReason> = BTreeMap::new();
    let mut refused: BTreeMap<RoomOperationId, GovernanceRefusal> = BTreeMap::new();
    let (mut missing, mut plan) = {
        let Some(governance) = guard.as_mut() else {
            return Err(ScopedRoomError::SpaceNotFound { room_id });
        };
        let missing = lacking(&governance.evaluator, &inputs);
        let plan = Plan::new(&governance.evaluator, &inputs, &missing, &refused);
        (missing, plan)
    };
    loop {
        let Some(governance) = guard.as_mut() else {
            return Err(ScopedRoomError::SpaceNotFound { room_id });
        };
        let mut taken: BTreeMap<AccountId, u32> = BTreeMap::new();
        let mut picked: Vec<RoomOperationId> = Vec::new();
        for operation_id in &plan.ready {
            if let Some(origin) = origins.get(operation_id) {
                let left = remaining.get(origin).copied().unwrap_or(0);
                let count = taken.entry(*origin).or_default();
                if *count >= left {
                    continue;
                }
                *count += 1;
            }
            picked.push(*operation_id);
        }
        if picked.is_empty() {
            break;
        }
        let ready: Vec<GovernanceInput> = picked
            .iter()
            .filter_map(|operation_id| inputs.get(operation_id).cloned())
            .collect();
        let report = governance.insert(ready);
        refused.extend(report.refused.iter().copied());
        changed.extend(report.changed.iter().copied());
        let evicted: Vec<(RoomOperationId, GovernanceRejectReason)> = report
            .changed
            .iter()
            .filter_map(
                |operation_id| match governance.evaluator.verdict(*operation_id) {
                    Some(GovernanceVerdict::Reject(reason)) => Some((*operation_id, *reason)),
                    _ => None,
                },
            )
            .filter(|(operation_id, _)| !durable(app, &governance.evaluator, *operation_id))
            .collect();
        if evicted.is_empty() {
            for operation_id in picked {
                plan.done(operation_id);
            }
            continue;
        }
        let evicted_ids: BTreeSet<RoomOperationId> = evicted
            .iter()
            .map(|(operation_id, _)| *operation_id)
            .collect();
        for (operation_id, reason) in evicted {
            let names_evicted = inputs.get(&operation_id).is_some_and(|input| {
                input
                    .references()
                    .iter()
                    .any(|(named, _)| evicted_ids.contains(named))
            });
            if !names_evicted && inputs.remove(&operation_id).is_some() {
                rejected.insert(operation_id, reason);
                spend(&mut remaining, &mut charged, origins.get(&operation_id));
            }
        }
        let evicted_ids: Vec<RoomOperationId> = evicted_ids.into_iter().collect();
        let removal = governance.remove(&evicted_ids);
        changed.extend(removal.changed);
        let stored: Vec<GovernanceInput> = removal
            .removed
            .into_iter()
            .filter(|input| stored_durably(app, &input.operation))
            .collect();
        if !stored.is_empty() {
            changed.extend(governance.insert(stored).changed);
        }
        missing = lacking(&governance.evaluator, &inputs);
        plan = Plan::new(&governance.evaluator, &inputs, &missing, &refused);
    }
    let Some(governance) = guard.as_mut() else {
        return Err(ScopedRoomError::SpaceNotFound { room_id });
    };
    changed.retain(|operation_id| governance.evaluator.verdict(*operation_id).is_some());
    let candidate_ids: BTreeSet<RoomOperationId> = outcomes
        .iter()
        .map(|(operation, _)| operation.unsigned.operation_id)
        .collect();
    let mut dropped: BTreeMap<AccountId, usize> = BTreeMap::new();
    let mut resolved = Vec::with_capacity(outcomes.len());
    for (operation, outcome) in outcomes {
        let operation_id = operation.unsigned.operation_id;
        // Never inserted: its peer's budget ran out, or it names a
        // candidate that did, which it waits on in the pending buffer.
        let unjudged = !rejected.contains_key(&operation_id)
            && !missing.contains_key(&operation_id)
            && !refused.contains_key(&operation_id)
            && governance.evaluator.verdict(operation_id).is_none();
        let exhausted = origins
            .get(&operation_id)
            .is_some_and(|origin| remaining.get(origin) == Some(&0));
        let outcome = match (outcome, rejected.get(&operation_id)) {
            (Some(outcome), _) => outcome,
            (None, Some(reason)) => {
                GovernanceOutcome::Reject(GovernanceRejection::Evaluator(*reason))
            }
            (None, None) if unjudged && exhausted => GovernanceOutcome::Throttled,
            (None, None) if unjudged => GovernanceOutcome::Pending(Vec::new()),
            (None, None) => match (missing.remove(&operation_id), refused.get(&operation_id)) {
                (Some(lacking), _) => GovernanceOutcome::Pending(lacking),
                (None, Some(GovernanceRefusal::StoreBound | GovernanceRefusal::Settled)) => {
                    GovernanceOutcome::Refused
                }
                (None, Some(_)) => GovernanceOutcome::Reject(GovernanceRejection::InvalidHeader),
                (None, None) => judged(&governance.evaluator, &operation),
            },
        };
        if outcome == GovernanceOutcome::Throttled
            && let Some(origin) = origins.get(&operation_id)
        {
            *dropped.entry(*origin).or_default() += 1;
        }
        resolved.push((operation, outcome));
    }
    // ADR 0066 key custody: the first batch this device holds the Space by
    // starts its catch-up; only a loss signed after that start marks.
    let held_since = match governance.held_since {
        Some(since) => since,
        None => {
            let since = held_since_now(app)?;
            governance.held_since = Some(since);
            governance.held_since_unwritten = true;
            since
        }
    };
    let after = governance.state();
    for (operation, _) in &resolved {
        let operation_id = operation.unsigned.operation_id;
        if !held_before.contains(&operation_id)
            && governance.evaluator.verdict(operation_id).is_some()
            && arrives_after_removal(&after, operation, held_since)
        {
            Arc::make_mut(&mut governance.arrived_after_removal).insert(operation_id);
        }
    }
    for (origin, dropped) in dropped {
        tracing::debug!(
            room = ?room_id,
            peer = ?origin,
            dropped,
            "scoped governance: dropping a throttled peer's governance records unjudged"
        );
    }
    // PB-A (review m4): spent by admission once it cannot fail ([`charge`]).
    let charges = GovernanceCharges { charged, at: now };
    let released: Vec<SignedRoomScopedOperation> = changed
        .iter()
        .filter(|operation_id| !candidate_ids.contains(*operation_id))
        .filter(|operation_id| {
            governance
                .evaluator
                .verdict(**operation_id)
                .is_some_and(storable)
        })
        .filter(|operation_id| !durable(app, &governance.evaluator, **operation_id))
        .filter_map(|operation_id| governance.evaluator.stored(*operation_id))
        .map(|input| (*input.operation).clone())
        .collect();
    let changed_epochs = epochs_of(&governance.evaluator, changed.iter());
    Ok(AdmittedGovernance {
        outcomes: resolved,
        released,
        changed_content: content_changes(&governance.evaluator, &changed),
        changed,
        changed_epochs,
        charges,
    })
}

/// ADR 0066 key custody: whether `operation`, a record this device stores for
/// the first time, gives access or power -- a channel access grant, a role
/// assignment, an Admin appointment, a role write or a permission write that
/// allows a bit -- while `state` already holds a loss of its author's
/// standing signed later than the record claims and later than `held_since`,
/// when this device began holding the Space: a loss it caught up on with the
/// history it came with marks nothing. Such a record keeps its effect; the
/// device only marks it, and serves no epoch key on it alone
/// ([`served_reader`]).
fn arrives_after_removal(
    state: &GovernanceState,
    operation: &SignedRoomScopedOperation,
    held_since: u64,
) -> bool {
    let body = &operation.unsigned.id_body;
    if state
        .latest_standing_loss_at(body.author_account_id)
        .is_none_or(|loss_at| loss_at <= body.created_at_ms.max(held_since))
    {
        return false;
    }
    match decode_room_scoped_control_action(operation) {
        Ok(
            DecodedRoomScopedControlAction::ChannelAccessGranted(_)
            | DecodedRoomScopedControlAction::RoleAssigned(_)
            | DecodedRoomScopedControlAction::AdminAppointed(_)
            | DecodedRoomScopedControlAction::RoleDefined(_)
            | DecodedRoomScopedControlAction::RoleUpdated(_)
            | DecodedRoomScopedControlAction::SpaceEveryonePermissionsSet(_),
        ) => true,
        Ok(DecodedRoomScopedControlAction::ChannelPermissionOverrideSet(value)) => {
            value.allow != hub_core::room_permissions::RoomPermissions::NONE
        }
        Ok(DecodedRoomScopedControlAction::CategoryPermissionOverrideSet(value)) => {
            value.allow != hub_core::room_permissions::RoomPermissions::NONE
        }
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: how many times this thread read a room's marks ([`marks`]).
    static MARK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: how many times this thread read a room's marks since the last
/// call.
#[cfg(test)]
pub(super) fn take_mark_reads_for_test() -> usize {
    MARK_READS.with(|reads| reads.replace(0))
}

/// ADR 0066 key custody: the governance records this device marked as
/// arrived after removal in `room_id` ([`arrives_after_removal`]), from
/// memory and shared: a key-serving loop reads it once, then judges every
/// reader with [`served_reader`] without another read.
pub(super) fn marks(
    app: &HubApp,
    room_id: RoomId,
) -> Result<Arc<BTreeSet<RoomOperationId>>, ScopedRoomError> {
    #[cfg(test)]
    MARK_READS.with(|reads| reads.set(reads.get() + 1));
    with(app, room_id, |governance| {
        Ok(Arc::clone(&governance.arrived_after_removal))
    })
}

/// ADR 0066 key custody: whether this device serves `channel_id`'s epoch
/// keys to `account_id` -- seals or reseals one to it -- in `state`: while
/// its access there stands, unless every source of it rests on a record in
/// `marks` ([`marks`]). Reads no store and allocates nothing. Local serving
/// policy only: governance, and so every verdict, is unchanged. A grant a
/// removed manager signs afterwards and backdates reaches every holder that
/// already held the loss marked, so none of them serves its grantee a key;
/// an honest grant signed just before the loss but reaching a holder only
/// after it waits, there, for the owner to grant again.
pub(super) fn served_reader(
    marks: &BTreeSet<RoomOperationId>,
    state: &GovernanceState,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> bool {
    state.channel_access(account_id, channel_id).is_some()
        && (marks.is_empty()
            || !state.access_only_through(account_id, channel_id, |record| marks.contains(&record)))
}

/// The order admission's stage 2 inserts one batch's candidates in: each
/// once every candidate it names is in the evaluator, or refused, so every
/// candidate is judged as it goes in.
struct Plan {
    /// Each candidate still to go in, whose named candidates are all in, by
    /// id.
    ready: BTreeSet<RoomOperationId>,
    /// Each other candidate still to go in, to how many of the candidates it
    /// names are not in yet.
    blocked: BTreeMap<RoomOperationId, usize>,
    /// Each candidate not in yet, to the candidates naming it.
    dependents: BTreeMap<RoomOperationId, Vec<RoomOperationId>>,
}

impl Plan {
    /// The plan of `inputs` the evaluator does not hold, save those
    /// `missing` names or `refused` refused.
    fn new(
        evaluator: &GovernanceEvaluator,
        inputs: &BTreeMap<RoomOperationId, GovernanceInput>,
        missing: &BTreeMap<RoomOperationId, Vec<(RoomScopeIdBody, RoomOperationId)>>,
        refused: &BTreeMap<RoomOperationId, GovernanceRefusal>,
    ) -> Self {
        let waiting = |operation_id: &RoomOperationId| {
            inputs.contains_key(operation_id)
                && !missing.contains_key(operation_id)
                && !refused.contains_key(operation_id)
                && evaluator.verdict(*operation_id).is_none()
        };
        let mut plan = Self {
            ready: BTreeSet::new(),
            blocked: BTreeMap::new(),
            dependents: BTreeMap::new(),
        };
        for (operation_id, input) in inputs {
            if !waiting(operation_id) {
                continue;
            }
            let mut blockers: Vec<RoomOperationId> = input
                .references()
                .into_iter()
                .map(|(named, _)| named)
                .filter(|named| named != operation_id && waiting(named))
                .collect();
            blockers.sort_unstable();
            blockers.dedup();
            if blockers.is_empty() {
                plan.ready.insert(*operation_id);
                continue;
            }
            plan.blocked.insert(*operation_id, blockers.len());
            for blocker in blockers {
                plan.dependents
                    .entry(blocker)
                    .or_default()
                    .push(*operation_id);
            }
        }
        plan
    }

    /// Records that `operation_id` went in, or was refused: what named it
    /// may follow.
    fn done(&mut self, operation_id: RoomOperationId) {
        self.ready.remove(&operation_id);
        for dependent in self.dependents.remove(&operation_id).unwrap_or_default() {
            if let Some(count) = self.blocked.get_mut(&dependent) {
                *count -= 1;
                if *count == 0 {
                    self.blocked.remove(&dependent);
                    self.ready.insert(dependent);
                }
            }
        }
    }
}

/// Spends one of `origin`'s rejections, if the record came from a peer:
/// from what its budget has left this batch, and into what it is charged.
fn spend(
    remaining: &mut BTreeMap<AccountId, u32>,
    charged: &mut BTreeMap<AccountId, u32>,
    origin: Option<&AccountId>,
) {
    let Some(origin) = origin else {
        return;
    };
    if let Some(left) = remaining.get_mut(origin) {
        *left = left.saturating_sub(1);
    }
    let count = charged.entry(*origin).or_default();
    *count = count.saturating_add(1);
}

/// The outcome of a candidate the evaluator now holds.
fn judged(
    evaluator: &GovernanceEvaluator,
    operation: &SignedRoomScopedOperation,
) -> GovernanceOutcome {
    let scope = operation.unsigned.id_body.scope;
    match evaluator.verdict(operation.unsigned.operation_id) {
        Some(verdict) if storable(verdict) => GovernanceOutcome::Store,
        Some(GovernanceVerdict::Reject(reason)) => {
            GovernanceOutcome::Reject(GovernanceRejection::Evaluator(*reason))
        }
        Some(GovernanceVerdict::Pending(GovernanceWait::Missing(missing))) => {
            GovernanceOutcome::Pending(missing.iter().map(|id| (scope, *id)).collect())
        }
        Some(GovernanceVerdict::Pending(GovernanceWait::Dependency)) => {
            let body = &operation.unsigned.id_body;
            let parents = body
                .previous_operation_id
                .iter()
                .chain(body.causal_parents.as_slice())
                .map(|parent| (scope, *parent))
                .collect();
            GovernanceOutcome::Pending(parents)
        }
        Some(_) | None => GovernanceOutcome::Pending(Vec::new()),
    }
}

/// The scope a record `input` names through `reference` is asked for in: a
/// parent, a superseded or seen head, and what an access revocation or an
/// unpin names, in the record's own scope; everything else -- its named
/// authority, an invite, a membership, a role, a grant of one, a loss -- in
/// the Space's, which every member reads.
fn asked_scope(input: &GovernanceInput, reference: GovernanceReference) -> RoomScopeIdBody {
    let body = &input.operation.unsigned.id_body;
    let own = match reference {
        GovernanceReference::Parent
        | GovernanceReference::Supersedes
        | GovernanceReference::Seen => true,
        GovernanceReference::Action => {
            body.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                && matches!(
                    decode_room_scoped_control_action(&input.operation),
                    Ok(DecodedRoomScopedControlAction::ChannelAccessRevoked(_)
                        | DecodedRoomScopedControlAction::MessageUnpinned(_))
                )
        }
        GovernanceReference::Authority | GovernanceReference::Anchor => false,
    };
    if own {
        body.scope
    } else {
        authoring::space_scope(body.scope.room_id)
    }
}

/// The governance tables' rows (the design's section 3.3) of `stored`, the
/// records one commit stores in this order -- their records and positions
/// rows, and for a loss or a channel's record of one its derived frontier
/// -- and the records rows of every other stored record whose standing
/// `changed` names, at the room revision `revision` that commit reaches. A
/// checkpoint among them whose recomputation is done keeps it too
/// (P-SPACE-CHECKPOINTS slice SC2), so a restart never recomputes it.
pub(super) fn rows(
    app: &HubApp,
    room_id: RoomId,
    stored: &[RoomOperationId],
    changed: &BTreeSet<RoomOperationId>,
    revision: u64,
) -> Result<RoomScopedIndexDelta, ScopedRoomError> {
    with(app, room_id, |governance| {
        table_rows(governance, room_id, stored, changed, revision)
    })
}

/// [`rows`] over an evaluator already in hand.
fn table_rows(
    governance: &RoomGovernance,
    room_id: RoomId,
    stored: &[RoomOperationId],
    changed: &BTreeSet<RoomOperationId>,
    revision: u64,
) -> Result<RoomScopedIndexDelta, ScopedRoomError> {
    let evaluator = &governance.evaluator;
    let mut delta = RoomScopedIndexDelta::for_room(room_id);
    if governance.held_since_unwritten
        && !stored.is_empty()
        && let Some(since) = governance.held_since
    {
        delta.put(
            Table::IndexMeta,
            &held_since_key(room_id),
            &since.to_be_bytes(),
        );
    }
    let mut touched: Vec<RoomOperationId> = stored.to_vec();
    touched.extend(changed.iter().filter(|id| !stored.contains(id)));
    for operation_id in touched {
        let Some(input) = evaluator.stored(operation_id) else {
            continue;
        };
        let Some(verdict) = evaluator.verdict(operation_id) else {
            continue;
        };
        if !storable(verdict) {
            continue;
        }
        let body = &input.operation.unsigned.id_body;
        let scope_id = derive_room_scope_id(&body.scope)?;
        let Some(chain) = governance_chain_ref(body) else {
            continue;
        };
        let mut record = Vec::with_capacity(96);
        record.extend_from_slice(scope_id.as_bytes());
        record.extend_from_slice(chain.as_bytes());
        record.extend_from_slice(&body.author_seq.to_be_bytes());
        let arrived = governance.arrived_after_removal.contains(&operation_id);

        record.push(standing_code(verdict) | if arrived { ARRIVED_AFTER_REMOVAL } else { 0 });
        let written: Vec<Vec<u8>> = input
            .header
            .writes
            .as_slice()
            .iter()
            .map(|write| encode_canonical_body(&write.subject))
            .collect::<Result<_, _>>()?;
        record.push(u8::try_from(written.len()).unwrap_or(u8::MAX));
        for subject in &written {
            let length = u16::try_from(subject.len()).unwrap_or(u16::MAX);
            record.extend_from_slice(&length.to_be_bytes());
            record.extend_from_slice(subject);
        }
        // P-SPACE-CHECKPOINTS SC4b: the rest of the row is the newest losses
        // seen, which a prune carries into the record's stub.
        for loss in evaluator.newest_losses(operation_id) {
            record.extend_from_slice(loss.as_bytes());
        }
        delta.put(
            Table::GovRecords,
            &gov_records_key(room_id, operation_id),
            &record,
        );
        if let Some(digest) = evaluator.checkpoint_digest(operation_id) {
            delta.put(
                Table::GovCheckpoints,
                &gov_checkpoints_key(room_id, operation_id),
                &digest.to_bytes(),
            );
        }
        if let Some(position) = stored.iter().position(|id| *id == operation_id) {
            for (chain, highest, maxima) in evaluator.frontier_rows(operation_id) {
                let mut value = Vec::with_capacity(8 + 32 * maxima.len());
                value.extend_from_slice(&highest.to_be_bytes());
                for maximal in &maxima {
                    value.extend_from_slice(maximal.as_bytes());
                }
                delta.put(
                    Table::GovFrontiers,
                    &gov_frontiers_key(operation_id, chain),
                    &value,
                );
            }
            let mut value = Vec::with_capacity(48);
            value.extend_from_slice(&revision.to_be_bytes());
            value.extend_from_slice(&u32::try_from(position).unwrap_or(u32::MAX).to_be_bytes());
            value.extend_from_slice(body.author_device_id.as_bytes());
            value.extend_from_slice(&body.author_device_generation.to_be_bytes());
            delta.put(
                Table::GovPositions,
                &gov_positions_key(scope_id, chain, body.author_seq, operation_id),
                &value,
            );
        }
    }
    Ok(delta)
}

/// A stored record's standing in its row: with effect, without, or held.
fn standing_code(verdict: &GovernanceVerdict) -> u8 {
    match verdict {
        GovernanceVerdict::Effective => 0,
        GovernanceVerdict::NoEffect(_) => 1,
        _ => 2,
    }
}

/// Of `operations`, one batch's records, an order in which each comes after
/// its previous operation and causal parents among them: the order a
/// commit stores them in, which the governance positions record.
pub(super) fn stored_order(operations: &[SignedRoomScopedOperation]) -> Vec<RoomOperationId> {
    let ids: BTreeSet<RoomOperationId> = operations
        .iter()
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    let mut placed: BTreeSet<RoomOperationId> = BTreeSet::new();
    let mut order = Vec::with_capacity(operations.len());
    while order.len() < operations.len() {
        let before = order.len();
        for operation in operations {
            let operation_id = operation.unsigned.operation_id;
            if placed.contains(&operation_id) {
                continue;
            }
            let body = &operation.unsigned.id_body;
            let ready = body
                .previous_operation_id
                .iter()
                .chain(body.causal_parents.as_slice())
                .all(|parent| !ids.contains(parent) || placed.contains(parent));
            if ready {
                placed.insert(operation_id);
                order.push(operation_id);
            }
        }
        if order.len() == before {
            for operation in operations {
                if placed.insert(operation.unsigned.operation_id) {
                    order.push(operation.unsigned.operation_id);
                }
            }
        }
    }
    order
}

#[cfg(test)]
mod stub_scope_ownership_tests {
    use super::*;

    #[test]
    fn wrong_scope_stub_does_not_hide_signed_genesis_or_bless_cold_mirror_state() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("stub-original-scope");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let created = app
            .scoped_rooms()
            .create_space(unlocked.signing_device(), "Scope", 1_000)
            .unwrap();
        let scope = super::super::authoring::space_scope(created.room_id);
        let scope_id = derive_room_scope_id(&scope).unwrap();
        let before = load(&app, created.room_id).unwrap();
        let mut wrong = before.evaluator.stub(created.genesis_operation_id).unwrap();
        wrong.scope.room_id = RoomId::from_bytes([201; 32]);
        let raw = wrong.to_bytes();
        let key = gov_stubs_key(scope_id, created.genesis_operation_id);
        let mut delta = RoomScopedIndexDelta::for_room(created.room_id);
        delta.put(Table::GovStubs, &key, &raw);
        app.store().commit_room_scoped_index(&delta).unwrap();
        // Cold production loader rejects container/provenance disagreement;
        // the still-held signed original remains usable and the cache is not current proof.
        let after = load(&app, created.room_id).unwrap();
        assert_eq!(
            after.evaluator.verdict(created.genesis_operation_id),
            Some(&GovernanceVerdict::Effective)
        );
        assert!(
            after
                .evaluator
                .state()
                .first_difference(&before.evaluator.state())
                .is_none()
        );
        assert!(after.mirror_stamp.is_none());
        assert_eq!(
            app.store()
                .room_scoped_index_get(Table::GovStubs, &key)
                .unwrap(),
            Some(raw)
        );
        unlocked.lock();
    }
}

#[cfg(test)]
pub(super) fn channel_line_walks(app: &HubApp, room: RoomId) -> usize {
    with(app, room, |governance| Ok(governance.line_walks)).expect("load line-walk count")
}

/// Once per ORIGINAL governance revision/epoch, never once per message.
pub(super) fn bundle_epoch_standing(
    app: &HubApp,
    room: RoomId,
    epoch: hub_core::ids::ChannelKeyEpochId,
) -> Result<Option<hub_room::BundleEpochStanding>, ScopedRoomError> {
    with(app, room, |governance| {
        if let Some(cached) = governance.bundle_cache.get(&epoch) {
            return Ok(cached.clone());
        }
        let state = governance.state();
        let result = governance.evaluator.bundle_epoch_standing(&state, epoch);
        if governance.bundle_cache.len() >= 4096 {
            governance.bundle_cache.clear();
        }
        governance.bundle_cache.insert(epoch, result.clone());
        Ok(result)
    })
}

pub(super) fn bundle_reader_owed(
    app: &HubApp,
    room: RoomId,
    epoch: ChannelKeyEpochId,
    account: AccountId,
) -> Result<Option<bool>, ScopedRoomError> {
    with(app, room, |governance| {
        let state = governance.state();
        Ok(governance
            .evaluator
            .bundle_reader_owed(&state, epoch, account))
    })
}

pub(super) fn bundle_device_exposure_memo(
    app: &HubApp,
    state: &GovernanceState,
    epoch: hub_core::ids::ChannelKeyEpochId,
) -> Result<Option<super::key_bundle::DeviceExposureMemo>, ScopedRoomError> {
    with(app, state.room_id(), |governance| {
        Ok(std::ptr::eq(governance.state().as_ref(), state)
            .then(|| governance.bundle_device_exposure.get(&epoch).cloned())
            .flatten())
    })
}
pub(super) fn remember_clear_device_exposure(
    app: &HubApp,
    state: &GovernanceState,
    epoch: hub_core::ids::ChannelKeyEpochId,
) -> Result<bool, ScopedRoomError> {
    with(app, state.room_id(), |governance| {
        if !std::ptr::eq(governance.state().as_ref(), state) {
            return Ok(false);
        }
        if governance.bundle_device_exposure.len() >= 4096 {
            governance.bundle_device_exposure.clear();
        }
        governance
            .bundle_device_exposure
            .insert(epoch, super::key_bundle::DeviceExposureMemo::Clear);
        Ok(true)
    })
}
pub(super) fn remember_unavailable_device_exposure(
    app: &HubApp,
    state: &GovernanceState,
    epoch: hub_core::ids::ChannelKeyEpochId,
) -> Result<(), ScopedRoomError> {
    let generation = app.scoped_room_runtime.seal_generation(state.room_id());
    with(app, state.room_id(), |governance| {
        if std::ptr::eq(governance.state().as_ref(), state) {
            if governance.bundle_device_exposure.len() >= 4096 {
                governance.bundle_device_exposure.clear();
            }
            governance.bundle_device_exposure.insert(
                epoch,
                super::key_bundle::DeviceExposureMemo::Unavailable(generation),
            );
        }
        Ok(())
    })
}
pub(super) fn forget_unavailable_device_exposure(
    app: &HubApp,
    room: RoomId,
) -> Result<(), ScopedRoomError> {
    with(app, room, |governance| {
        governance.bundle_device_exposure.retain(|_, memo| {
            !matches!(memo, super::key_bundle::DeviceExposureMemo::Unavailable(_))
        });
        Ok(())
    })
}
pub(super) fn bundle_membership_before(
    app: &HubApp,
    room: RoomId,
    epoch: hub_core::ids::ChannelKeyEpochId,
    account: AccountId,
    membership: RoomOperationId,
) -> Result<Option<bool>, ScopedRoomError> {
    with(app, room, |governance| {
        let state = governance.state();
        Ok(governance
            .evaluator
            .bundle_membership_before(&state, epoch, account, membership))
    })
}
/// The signed record `operation_id` as `room`'s evaluator holds it -- committed,
/// or this device's own not yet landed -- or `None` for one it holds only as a
/// checkpoint stub, or not at all. One in-memory lookup, no store read.
pub(super) fn held_operation(
    app: &HubApp,
    room: RoomId,
    operation_id: RoomOperationId,
) -> Result<Option<Arc<SignedRoomScopedOperation>>, ScopedRoomError> {
    with(app, room, |governance| {
        Ok(governance
            .evaluator
            .stored(operation_id)
            .map(|input| input.operation))
    })
}

pub(super) fn exact_effective_original(
    app: &HubApp,
    room: RoomId,
    operation: &SignedRoomScopedOperation,
) -> Result<bool, ScopedRoomError> {
    with(app, room, |governance| {
        Ok(governance
            .evaluator
            .verdict(operation.unsigned.operation_id)
            == Some(&GovernanceVerdict::Effective)
            && governance
                .evaluator
                .stored(operation.unsigned.operation_id)
                .is_some_and(|input| input.operation.as_ref() == operation))
    })
}

pub(super) fn remember_account_revocation_exposure(
    app: &HubApp,
    state: &GovernanceState,
    proof: super::key_bundle::AccountRevocationExposure,
) -> Result<bool, ScopedRoomError> {
    with(app, state.room_id(), |governance| {
        if !std::ptr::eq(governance.state().as_ref(), state) {
            return Ok(false);
        }
        if governance.bundle_device_exposure.len() >= 4096 {
            governance.bundle_device_exposure.clear();
        }
        governance.bundle_device_exposure.insert(
            proof.epoch,
            super::key_bundle::DeviceExposureMemo::AccountRevocation(Arc::new(proof)),
        );
        Ok(true)
    })
}

pub(super) fn discard_authored(app: &HubApp, room: RoomId) {
    let slot = app.scoped_room_runtime.governances().slot(room);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub(super) fn sign_group_request(
    app: &HubApp,
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    batch: &[SignedRoomScopedOperation],
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    sign_with_pending(
        app, device, None, scope, author, control, batch, now_ms, true, None,
    )
}

#[cfg(test)]
mod cache_resilience_tests {
    use super::*;

    #[test]
    fn routine_refusals_keep_the_committed_evaluator_but_store_faults_drop_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("p8-governance");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let room = app
            .scoped_rooms()
            .create_space(unlocked.signing_device(), "cache", 1000)
            .unwrap()
            .room_id;
        let before = committed_state(&app, room).unwrap();
        for refusal in [
            ScopedRoomError::Pending { missing: 1 },
            ScopedRoomError::Rejected(ScopedRejectReason::InvalidPayload),
        ] {
            assert!(with::<()>(&app, room, |_| Err(refusal)).is_err());
            assert!(Arc::ptr_eq(&before, &committed_state(&app, room).unwrap()));
        }
        assert!(
            with::<()>(&app, room, |_| Err(hub_store::StoreError::Corrupt(
                "p8 read failure"
            )
            .into()))
            .is_err()
        );
        let slot = app.scoped_room_runtime.governances().slot(room);
        assert!(slot.lock().unwrap().is_none());
        let reopened = committed_state(&app, room).unwrap();
        assert!(!Arc::ptr_eq(&before, &reopened));
    }
}
