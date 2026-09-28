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
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use hub_core::{
    ids::{AccountId, ChannelKeyEpochId, RoomId, RoomOperationId, RoomScopeId},
    room_scope::derive_room_scope_id,
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::ChannelEpochKey;
use hub_room::{AcceptedRoomAccountAuthority, VerifiedRoomScopedOperation};
use hub_store::{RoomScopedAdmissionObject, RoomScopedRoomOrigin, Store};
use tokio::sync::{broadcast, watch};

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
/// G10's inline ciphertext cap (16 KiB) times
/// [`MAX_PENDING_IMPORT_OPERATIONS`], the worst case where every pending
/// entry carries one maximum-size object. Exceeding it evicts the oldest
/// whole entry (operation plus its own objects) rather than erroring: a
/// room that is simply behind on causal history should keep making room for
/// its newest pending work, not refuse it outright.
const MAX_PENDING_IMPORT_OBJECT_BYTES: usize = 16 * 1024 * MAX_PENDING_IMPORT_OPERATIONS;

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
/// operation now (ADR 0055 plan slice S27b2, owner decision 26), so it
/// needs no separate carry-forward treatment here: it is authorized and
/// admitted exactly like any other operation.
#[derive(Clone, Debug)]
pub(super) struct PendingScopedOperation {
    pub(super) operation: SignedRoomScopedOperation,
    /// ADR 0055 plan slice S46d (design section 4.1, "one signature check
    /// per operation"): the proof its signature verified, once it did, so a
    /// later admission of it checks its signature no more.
    pub(super) token: Option<VerifiedRoomScopedOperation>,
    pub(super) objects: Vec<RoomScopedAdmissionObject>,
    /// ADR 0055 plan slice S37d: how long and how often the operation has
    /// waited on a newer authority of its author, while it names a manifest
    /// no authority this device holds for that account shows (see
    /// [`PendingWait`]); `None` while it waits on anything else.
    pub(super) stale: Option<PendingWait>,
    /// ADR 0055 plan slice S37g: how long and how often the operation has
    /// waited for a loss of its revoked signing device, which no authority
    /// brings, so no authority is asked for it; `None` while it waits on
    /// anything else.
    pub(super) uncut: Option<PendingWait>,
    /// ADR 0055 plan slice S46m: the peer whose session it arrived over, if
    /// any, whose budget of rejected governance records its rejection spends
    /// when a later admission releases it (`super::governance::admit`).
    pub(super) origin: Option<AccountId>,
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
}

impl Default for ScopedAuthorityChanges {
    fn default() -> Self {
        Self {
            sender: broadcast::channel(SCOPED_AUTHORITY_CHANGE_CAPACITY).0,
        }
    }
}

impl ScopedAuthorityChanges {
    /// Announces that `account_id`'s authority changed. Nobody listening is
    /// no error: a watcher that starts later checks its room's devices when
    /// it starts.
    pub(super) fn publish(&self, account_id: AccountId) {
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
#[derive(Default)]
pub(crate) struct ScopedRoomRuntime {
    authorities: Mutex<BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>>,
    /// ADR 0055 plan slice P3: every authority this app resolved from the
    /// store, local or a peer's, while its inputs are unchanged; see
    /// [`Self::authority_cache`].
    authority_cache: super::authority_cache::AuthorityCache,
    /// ADR 0055 plan slice P3: the local account id, once the store's
    /// identity names one; see [`Self::local_account_id`].
    local_account_id: OnceLock<AccountId>,
    pending: Mutex<BTreeMap<RoomId, Vec<PendingScopedOperation>>>,
    /// Lazily created per room, exactly like `pending` above; a room with no
    /// live subscriber yet has no entry, and publishing to one is a no-op
    /// rather than an error (`broadcast::Sender::send` failing only means
    /// nobody is currently listening).
    live: Mutex<BTreeMap<RoomId, broadcast::Sender<ScopedLiveAdmission>>>,
    /// K2b (owner decision 20): this device's own already-opened channel
    /// epoch keys, by epoch id. `ChannelEpochKey` is not `Clone` (hub-crypto
    /// deliberately exposes no way to duplicate or read out one's raw
    /// bytes), so entries are kept behind an `Arc`, the same "shared
    /// reference, rebuild only where required" shape `authorities` above
    /// already uses for its own non-`Clone` secret-bearing value.
    channel_epoch_keys: Mutex<BTreeMap<ChannelKeyEpochId, Arc<ChannelEpochKey>>>,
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
    /// ADR 0055 plan slice S23c1, owner decision 21: one-use permits this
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
    governances: super::governance::RoomGovernances,
    /// ADR 0055 plan slice S28b: the reduced Space states of today's fold,
    /// which since plan slice S46m only tests read, as the oracle the
    /// subject model and the content index are compared against.
    #[cfg(test)]
    reduced_states: super::reduced_state_cache::ReducedStateCache,
    /// ADR 0055 plan slice M11c: each room's gossip driver, started by the
    /// room's first session; see [`Self::gossip_room`].
    gossip_rooms: Mutex<BTreeMap<RoomId, gossip::ScopedGossipRoom>>,
    /// ADR 0055 plan slice S34f: the introductions use cases ask of this
    /// app's session runtimes; see [`Self::introductions`].
    introductions: super::session_runtime::ScopedIntroductions,
    /// Plan slice V4 (ADR 0055 owner decision 45): who is in which voice
    /// channel, in memory only; see [`Self::voice_presence`].
    voice_presence: super::voice_presence::ScopedVoicePresence,
    /// Plan slice S44e (ADR 0055 owner decisions 77 to 81): who of each
    /// Space's members is online, in memory; see [`Self::space_presence`].
    space_presence: super::space_presence::ScopedSpacePresence,
    /// Plan slice S45b (ADR 0055 owner decisions 82 and 83): who is typing
    /// in which text channel, in memory only; see [`Self::typing`].
    typing: super::typing::ScopedTyping,
    /// Plan slice S47b (ADR 0039): the Spaces this app asked for member
    /// profile cards in; see [`Self::member_profiles`].
    member_profiles: super::member_profiles::ScopedMemberProfiles,
    /// ADR 0055 plan slice S37e: see [`Self::authority_changes`].
    authority_changes: ScopedAuthorityChanges,
    /// ADR 0055 plan slices S37c and S37d: see [`Self::membership_changes`].
    membership_changes: ScopedMembershipChanges,
    /// ADR 0055 plan slice S37f: see [`Self::removal_notices`].
    removal_notices: super::join::ScopedRemovalNotices,
    /// ADR 0055 plan slice S37d: per room, the operations an admission
    /// dropped because their author's manifest never arrived, oldest first;
    /// see [`Self::note_stale_expired`].
    stale_expired: Mutex<BTreeMap<RoomId, VecDeque<RoomOperationId>>>,
    /// ADR 0055 plan slice S37g: per room, the topics whose last digest
    /// exchange with a peer of another account found this device holding
    /// every head the peer held; see [`Self::note_digest_exchange`].
    caught_up: Mutex<BTreeMap<RoomId, BTreeSet<RoomScopeId>>>,
    /// ADR 0055 plan slice S46g: per room, how many operations its pending
    /// buffer ever dropped unadmitted; see [`Self::pending_drops`].
    pending_drops: Mutex<BTreeMap<RoomId, u64>>,
    /// ADR 0055 plan slice S46d: per room, the proofs of the staged mailbox
    /// intake's operations whose signature verified while they still wait;
    /// see [`Self::take_staged_tokens`].
    staged_tokens: Mutex<BTreeMap<RoomId, BTreeMap<RoomOperationId, VerifiedRoomScopedOperation>>>,
    /// ADR 0055 plan slice S37c: the local account's Space directory, folded
    /// from the account view it was read from; see
    /// [`super::ScopedRoomUseCases::space_directory`].
    space_directory: Mutex<Option<super::space_directory::CachedSpaceDirectory>>,
    /// ADR 0055 plan slice S37f: per Space known only from the directory,
    /// how the session runtime is getting on with it; see
    /// [`Self::bootstrap_state`].
    bootstraps: Mutex<BTreeMap<RoomId, super::ScopedSyncingState>>,
    /// Plan slice S40: the local account's blocks as last read; see
    /// [`Self::blocks`].
    blocks: super::blocks::ScopedBlocks,
    /// SR-A1: each room's repairs and topic pulls across its sessions; see
    /// [`Self::repairs`].
    repairs: super::repair::Repairs,
    /// Test-only (SR-A1): per room, the most operations its pending buffer
    /// held after any admission; see [`Self::pending_peak`].
    #[cfg(test)]
    pending_peaks: Mutex<BTreeMap<RoomId, usize>>,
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
    pub(super) fn register(&self, authority: Arc<AcceptedRoomAccountAuthority>) {
        let key = (authority.room_id(), authority.account_id());
        let mut authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        authorities.insert(key, authority);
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
        pending.get(&room_id).cloned().unwrap_or_default()
    }

    /// Runs `update` over the room's pending buffer in place, under its
    /// lock, with no copy of it (ADR 0055 plan slice S37d); an empty buffer
    /// left behind removes the room's entry. The companion-object bound of
    /// [`Self::set_pending`] needs no check: `update` only ever removes or
    /// changes entries.
    pub(super) fn update_pending<R>(
        &self,
        room_id: RoomId,
        update: impl FnOnce(&mut Vec<PendingScopedOperation>) -> R,
    ) -> R {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let entries = pending.entry(room_id).or_default();
        let result = update(entries);
        if entries.is_empty() {
            pending.remove(&room_id);
        }
        result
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

    /// ADR 0055 plan slice S37g: remembers how this device's last digest
    /// exchange on `topic` of `room_id` with a peer of another account ended:
    /// `equal`, it held every head the peer held of the topic, which a device
    /// loss waits for (`super::denial`'s "Device losses"). A sibling's digest
    /// is never noted: a fresh device of the same account can be as far
    /// behind as this one.
    pub(super) fn note_digest_exchange(&self, room_id: RoomId, topic: RoomScopeId, equal: bool) {
        let mut caught_up = self
            .caught_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let topics = caught_up.entry(room_id).or_default();
        if equal {
            topics.insert(topic);
        } else {
            topics.remove(&topic);
        }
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

    /// ADR 0055 plan slice S46d: the proofs an admission of `room_id` left
    /// for its staged mailbox intake's still waiting operations, removed
    /// here for the next admission to use and leave again.
    pub(super) fn take_staged_tokens(
        &self,
        room_id: RoomId,
    ) -> BTreeMap<RoomOperationId, VerifiedRoomScopedOperation> {
        let mut staged = self
            .staged_tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        staged.remove(&room_id).unwrap_or_default()
    }

    /// ADR 0055 plan slice S46d: keeps `tokens`, the proofs of `room_id`'s
    /// staged operations that still wait, for its next admission; bounded as
    /// the intake is, since each names one of its operations.
    pub(super) fn set_staged_tokens(
        &self,
        room_id: RoomId,
        tokens: BTreeMap<RoomOperationId, VerifiedRoomScopedOperation>,
    ) {
        let mut staged = self
            .staged_tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if tokens.is_empty() {
            staged.remove(&room_id);
        } else {
            staged.insert(room_id, tokens);
        }
    }

    /// Replaces the room's pending buffer wholesale with the outcome of one
    /// completed `import_operations` round. An empty list removes the entry
    /// rather than storing an empty `Vec`. If the combined companion-object
    /// bytes across `entries` would exceed
    /// [`MAX_PENDING_IMPORT_OBJECT_BYTES`], the oldest whole entries (in
    /// `entries`' own order) are evicted -- operation and objects together
    /// -- until back within bound, per that constant's own doc comment. SR-A1:
    /// returns the evicted operations whose signatures verified, which the
    /// caller schedules for repair (`super::repair`).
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
            pending.insert(room_id, entries);
        }
        evicted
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
    pub(super) fn cached_channel_epoch_key(
        &self,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<Arc<ChannelEpochKey>> {
        let cache = self
            .channel_epoch_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.get(&epoch_id).cloned()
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
        let mut cache = self
            .channel_epoch_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache
            .entry(epoch_id)
            .or_insert_with(|| Arc::new(key))
            .clone()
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
    pub(super) const fn governances(&self) -> &super::governance::RoomGovernances {
        &self.governances
    }

    /// ADR 0055 plan slice S28b: the reduced-state cache the test-only fold
    /// oracle folds through.
    #[cfg(test)]
    pub(super) const fn reduced_states(&self) -> &super::reduced_state_cache::ReducedStateCache {
        &self.reduced_states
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

    /// ADR 0055 plan slice S37e: the authority-change broadcast the sweep
    /// watchers read ([`ScopedAuthorityChanges`]).
    pub(super) const fn authority_changes(&self) -> &ScopedAuthorityChanges {
        &self.authority_changes
    }

    /// ADR 0055 plan slices S37c and S37d: the local account's membership
    /// counter the session runtimes watch ([`ScopedMembershipChanges`]).
    pub(super) const fn membership_changes(&self) -> &ScopedMembershipChanges {
        &self.membership_changes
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
    /// `room_id`, a Space known only from the directory; `None` when no
    /// runtime has reported on it.
    pub(super) fn bootstrap_state(&self, room_id: RoomId) -> Option<super::ScopedSyncingState> {
        let bootstraps = self
            .bootstraps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        bootstraps.get(&room_id).copied()
    }

    /// ADR 0055 plan slice S37f: replaces every reported bootstrap with
    /// `states`, the session runtime's view after one reconcile pass; an
    /// empty map clears them all, as the runtime does when it stops.
    pub(super) fn set_bootstrap_states(&self, states: BTreeMap<RoomId, super::ScopedSyncingState>) {
        let mut bootstraps = self
            .bootstraps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *bootstraps = states;
    }

    /// Plan slice S40: the local account's blocks (`super::blocks`).
    /// `pub(crate)`: `HubApp::publish_state_invalidation` marks them stale.
    pub(crate) const fn blocks(&self) -> &super::blocks::ScopedBlocks {
        &self.blocks
    }

    /// SR-A1: every room's single-flight repairs and topic pulls
    /// (`super::repair`).
    pub(super) const fn repairs(&self) -> &super::repair::Repairs {
        &self.repairs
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
        // Cheap checks before any read of the room's known scopes, which
        // hold a writer lane per member and channel: only a synced Space's
        // channel topics are ever marked (M1), never its Space topic.
        let store = self.app.store();
        let synced = store
            .room_scoped_room_origin(room_id)?
            .is_some_and(|record| record.origin == RoomScopedRoomOrigin::Synced);
        if !synced || topic == derive_room_scope_id(&authoring::space_scope(room_id))? {
            return Ok(());
        }
        for channel_id in projection::known_channel_ids(store, room_id)? {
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
