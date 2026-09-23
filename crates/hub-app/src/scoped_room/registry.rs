//! Process-local bookkeeping for scoped-room admission (ADR 0055 plan slice
//! S6): accepted account authorities for rooms this process is authoring or
//! importing into, a small bounded pending buffer for
//! [`super::ScopedRoomUseCases::import_operations`], and (K2b, owner
//! decision 20) a process-local cache of this device's own already-opened
//! channel epoch keys, and (ADR 0055 plan slice S28b) the reduced-state
//! cache behind `authoring::fetch_state` (see `super::reduced_state_cache`).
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
//! always re-derivable from this device's own durable, restart-safe
//! `CHANNEL_KEY_EPOCH_SEALED` self-grant, folded from the channel's own
//! operation log (ADR 0055 plan slice S27b2; see `super::mod`'s
//! `resolve_channel_epoch_key`), so losing this cache (a restart, or simply
//! never having warmed it) costs one extra HPKE-open, never data.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    ids::{AccountId, ChannelKeyEpochId, RoomId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::ChannelEpochKey;
use hub_room::AcceptedRoomAccountAuthority;
use hub_store::RoomScopedAdmissionObject;
use tokio::sync::broadcast;

use super::ScopedRoomError;

/// Bounds the combined pending buffer (already-buffered plus newly supplied)
/// for one room across [`super::ScopedRoomUseCases::import_operations`]
/// calls. This slice's own scenarios never approach this size; the bound
/// exists so a caller that never resolves a dependency gets a typed refusal
/// instead of unbounded in-memory growth.
pub(super) const MAX_PENDING_IMPORT_OPERATIONS: usize = 256;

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
    pub(super) objects: Vec<RoomScopedAdmissionObject>,
}

fn pending_object_bytes(entries: &[PendingScopedOperation]) -> usize {
    entries
        .iter()
        .flat_map(|entry| entry.objects.iter())
        .map(|object| object.ciphertext.len())
        .sum()
}

/// Bounds one room's live-admission broadcast (ADR 0055 plan slice S11b1):
/// how many [`ScopedLiveAdmission`] events a lagging subscriber may fall
/// behind by before [`tokio::sync::broadcast::error::RecvError::Lagged`]
/// forces it back to a plain heads exchange (see `super::sync`'s module
/// doc). Generous for one room's realistic live traffic; a session that
/// still cannot keep up simply re-syncs through anti-entropy instead of
/// failing.
const SCOPED_ROOM_LIVE_BROADCAST_CAPACITY: usize = 256;

/// One live-admitted batch, published by every authoring and inbound
/// admission commit path (`super::mod::ScopedRoomUseCases::commit_one`,
/// `super::admission::ScopedRoomUseCases::admit_batch`/`admit_batch_from_peer`)
/// so every connected [`super::sync`] session can push it to peers that may
/// see it without waiting for the next anti-entropy tick. Carries only the
/// newly admitted operations: a subscriber re-resolves each operation's
/// companion channel object fresh from the durable store (the same lookup
/// `super::sync` already performs when serving a `WantOps` request), so
/// this event never goes stale relative to what is actually committed.
///
/// ADR 0055 plan slice S26: `origin` is the peer account whose session this
/// batch arrived on -- `Some` for anything admitted through
/// `admit_batch_from_peer` (the ordinary sync loop's own inbound `OpsPush`
/// handling, and the join exchange's issuer-side acceptance admission),
/// `None` for anything committed locally (`commit_one`, i.e. this device's
/// own authoring) or admitted through the plain, peer-unaware `admit_batch`
/// (every existing test's own direct import). `super::sync::send_live_admission`
/// uses this to skip exactly the one session this batch came from -- an
/// echo back to its own source, which that peer already has and gains
/// nothing from seeing again -- while still relaying it to every other
/// connected session, which is the whole point of live push. A peer
/// account is enough to identify "the session this arrived on": the
/// session runtime's own `install_session` already keeps at most one
/// session per `(RoomId, AccountId)` pair alive at a time, so there is
/// never a second, different session to this same peer that this batch
/// could otherwise have arrived on instead.
#[derive(Clone, Debug)]
pub(super) struct ScopedLiveAdmission {
    pub(super) operations: Vec<SignedRoomScopedOperation>,
    pub(super) origin: Option<AccountId>,
}

/// `AcceptedRoomAccountAuthority` is deliberately not `Clone` (it revalidates
/// a full governance closure at construction, so a caller is not meant to
/// casually duplicate one); this registry keeps it behind an `Arc` so a
/// lookup can hand back a shared reference and the caller rebuilds an owned
/// copy only where the store API actually requires one (see
/// [`super::ScopedRoomUseCases::resolve_authority`]), the same
/// rebuild-from-parts pattern `sync::room_authority` already uses for the
/// legacy path.
/// `pub(crate)`: `HubApp` (crate root) holds one of these per app instance
/// and must be able to name the type in its own struct definition and
/// default-construct it; only [`super`] (`scoped_room`) calls its methods.
#[derive(Default)]
pub(crate) struct ScopedRoomRuntime {
    authorities: Mutex<BTreeMap<(RoomId, AccountId), Arc<AcceptedRoomAccountAuthority>>>,
    pending: Mutex<BTreeMap<RoomId, Vec<PendingScopedOperation>>>,
    /// Lazily created per room, exactly like `pending` above; a room with no
    /// live subscriber yet has no entry, and publishing to one is a no-op
    /// rather than an error (`broadcast::Sender::send` failing only means
    /// nobody is currently listening).
    live: Mutex<BTreeMap<RoomId, broadcast::Sender<ScopedLiveAdmission>>>,
    /// Lazily created per room (ADR 0055 plan slice S11b1, gap G14 / owner
    /// decision 12): one independent [`crate::sync::RoomRecoveryBudget`]
    /// instance per scoped room, guarding inbound sync-session admission the
    /// same way the legacy per-room registry guards inbound recovery
    /// sessions. Reused rather than reinvented; see `super::sync`'s module
    /// doc for exactly how it is acquired and released.
    recovery_budgets: Mutex<BTreeMap<RoomId, Arc<crate::sync::RoomRecoveryBudget>>>,
    /// K2b (owner decision 20): this device's own already-opened channel
    /// epoch keys, by epoch id. `ChannelEpochKey` is not `Clone` (hub-crypto
    /// deliberately exposes no way to duplicate or read out one's raw
    /// bytes), so entries are kept behind an `Arc`, the same "shared
    /// reference, rebuild only where required" shape `authorities` above
    /// already uses for its own non-`Clone` secret-bearing value.
    channel_epoch_keys: Mutex<BTreeMap<ChannelKeyEpochId, Arc<ChannelEpochKey>>>,
    /// ADR 0055 plan slice S23c1, owner decision 21: one-use permits this
    /// device has granted for a scoped `ATTACHMENT` Blob GET, mirroring
    /// `hub_net::SpaceBlobPermitBook`'s own memory-only, TTL-bound shape.
    /// Kept here -- reached through `HubApp` (via `super::sync`'s grant
    /// path) exactly the way `recovery_budgets`/`channel_epoch_keys` above
    /// already are -- rather than threaded as a parameter through every
    /// `super::sync` session call, since `crate::content_serve`'s own
    /// serve-time interception (a separate task, spawned once per account
    /// rather than once per scoped session) needs to reach the exact same
    /// book a session's own grant reserved into, and it already holds
    /// `Arc<HubApp>` for everything else it needs. `ScopedAttachmentPermitBook`
    /// is `Clone` (an `Arc<Mutex<..>>` handle), so this field's own value
    /// never needs replacing, only cloning out to a caller that wants its
    /// own handle.
    attachment_permits: hub_net::ScopedAttachmentPermitBook,
    /// ADR 0055 plan slice S28b: this app's reduced Space states, one per
    /// (room, exact scope set) folded -- a pure performance amortization
    /// like `channel_epoch_keys`, never the record of anything: every entry
    /// is a fold of operations the store holds durably.
    reduced_states: super::reduced_state_cache::ReducedStateCache,
}

impl ScopedRoomRuntime {
    pub(super) fn register(&self, authority: AcceptedRoomAccountAuthority) {
        let key = (authority.room_id(), authority.account_id());
        let mut authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        authorities.insert(key, Arc::new(authority));
    }

    /// Rebuilds an owned `AcceptedRoomAccountAuthority` from the registered
    /// entry's own raw parts (commitment, governance envelopes, historical
    /// manifests), re-running its full construction-time validation. Returns
    /// `Ok(None)` when nothing is registered for this room/account pair,
    /// never a bare missing-value error, so the caller decides how to
    /// classify that absence (see `ScopedRoomError::AuthorityUnavailable`).
    pub(super) fn rebuild(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<AcceptedRoomAccountAuthority>, ScopedRoomError> {
        let authorities = self
            .authorities
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(existing) = authorities.get(&(room_id, account_id)) else {
            return Ok(None);
        };
        let rebuilt = AcceptedRoomAccountAuthority::new(
            room_id,
            account_id,
            existing.commitment().clone(),
            existing.governance_envelopes().to_vec(),
            existing.historical_manifests().to_vec(),
        )?;
        Ok(Some(rebuilt))
    }

    /// A copy of the room's currently buffered pending operations (each with
    /// its own companion objects), left in place. Reading without removing
    /// means an error partway through `import_operations` never silently
    /// drops operations a previous call had already accepted as pending.
    pub(super) fn peek_pending(&self, room_id: RoomId) -> Vec<PendingScopedOperation> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.get(&room_id).cloned().unwrap_or_default()
    }

    /// Replaces the room's pending buffer wholesale with the outcome of one
    /// completed `import_operations` round. An empty list removes the entry
    /// rather than storing an empty `Vec`. If the combined companion-object
    /// bytes across `entries` would exceed
    /// [`MAX_PENDING_IMPORT_OBJECT_BYTES`], the oldest whole entries (in
    /// `entries`' own order) are evicted -- operation and objects together
    /// -- until back within bound, per that constant's own doc comment.
    pub(super) fn set_pending(&self, room_id: RoomId, mut entries: Vec<PendingScopedOperation>) {
        while pending_object_bytes(&entries) > MAX_PENDING_IMPORT_OBJECT_BYTES
            && !entries.is_empty()
        {
            entries.remove(0);
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.is_empty() {
            pending.remove(&room_id);
        } else {
            pending.insert(room_id, entries);
        }
    }

    /// Subscribes to `room_id`'s live-admission broadcast, creating it (with
    /// [`SCOPED_ROOM_LIVE_BROADCAST_CAPACITY`]) if this is the first
    /// subscriber. Every `super::sync` session subscribes exactly once, for
    /// its own lifetime.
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
    /// operations, or when nobody currently subscribes (there is nothing to
    /// hand a live push to; the next connected session's own initial heads
    /// exchange will still discover this content).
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

    /// `room_id`'s independent inbound/outbound recovery budget, created on
    /// first use. Shared by every `super::sync` session for that room, so
    /// the bound (currently two concurrent inbound validation jobs) is
    /// enforced across every peer connecting to it, not per peer.
    pub(super) fn recovery_budget(&self, room_id: RoomId) -> Arc<crate::sync::RoomRecoveryBudget> {
        let mut budgets = self
            .recovery_budgets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        budgets
            .entry(room_id)
            .or_insert_with(|| Arc::new(crate::sync::RoomRecoveryBudget::new(room_id)))
            .clone()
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

    /// ADR 0055 plan slice S23c1: this device's own scoped attachment
    /// permit book (see this field's own doc comment for why it lives
    /// here). `pub(crate)`, unlike every other accessor on this type --
    /// `crate::content_serve` (outside `scoped_room`) needs to reach it
    /// too, to consume at serve time exactly the permit a scoped session's
    /// grant reserved.
    pub(crate) const fn attachment_permits(&self) -> &hub_net::ScopedAttachmentPermitBook {
        &self.attachment_permits
    }

    /// ADR 0055 plan slice S28b: the reduced-state cache
    /// `authoring::fetch_state` folds through.
    pub(super) const fn reduced_states(&self) -> &super::reduced_state_cache::ReducedStateCache {
        &self.reduced_states
    }
}
