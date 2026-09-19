//! Process-local bookkeeping for scoped-room admission (ADR 0055 plan slice
//! S6): accepted account authorities for rooms this process is authoring or
//! importing into, and a small bounded pending buffer for
//! [`super::ScopedRoomUseCases::import_operations`].
//!
//! Neither map is durable. This is a deliberate, recorded gap: the real G11
//! authority exchange (manifest-authority pages over the scoped room
//! session, S8-S11) is out of scope for S6, so this registry is the
//! in-process substitute a caller (today, a test moving operations between
//! two `HubApp` instances) populates directly through
//! [`super::ScopedRoomUseCases::register_account_authority`]. See the S6
//! report for the exact follow-up this defers.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::{
    ids::{AccountId, RoomId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_room::AcceptedRoomAccountAuthority;

use super::ScopedRoomError;

/// Bounds the combined pending buffer (already-buffered plus newly supplied)
/// for one room across [`super::ScopedRoomUseCases::import_operations`]
/// calls. This slice's own scenarios never approach this size; the bound
/// exists so a caller that never resolves a dependency gets a typed refusal
/// instead of unbounded in-memory growth.
pub(super) const MAX_PENDING_IMPORT_OPERATIONS: usize = 256;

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
    pending: Mutex<BTreeMap<RoomId, Vec<SignedRoomScopedOperation>>>,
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

    /// A copy of the room's currently buffered pending operations, left in
    /// place. Reading without removing means an error partway through
    /// `import_operations` never silently drops operations a previous call
    /// had already accepted as pending.
    pub(super) fn peek_pending(&self, room_id: RoomId) -> Vec<SignedRoomScopedOperation> {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.get(&room_id).cloned().unwrap_or_default()
    }

    /// Replaces the room's pending buffer wholesale with the outcome of one
    /// completed `import_operations` round. An empty list removes the entry
    /// rather than storing an empty `Vec`.
    pub(super) fn set_pending(&self, room_id: RoomId, operations: Vec<SignedRoomScopedOperation>) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if operations.is_empty() {
            pending.remove(&room_id);
        } else {
            pending.insert(room_id, operations);
        }
    }
}
