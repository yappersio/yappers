//! 0.0.1 test #185: leaving a Space this device holds too little of to sign
//! the leave -- a Space the account's directory lists that this device is
//! still fetching (`super::space_directory`'s "Needs sync"), as on a device
//! restored from a backup.
//!
//! A leave is the account's own signed `MEMBER_LEFT` against the Space's
//! governance (`super::denial`), which this device can author only once it
//! holds that governance and its state shows the account a member. Until
//! then the leave waits, durably (`hub_store::Store::put_pending_leave`):
//! the Space stays in the account's directory, so the session runtime goes
//! on fetching it from the account's other devices and the hinted members,
//! and every reconcile pass over it ([`ScopedRoomUseCases::complete_pending_leaves`])
//! signs the leave as soon as the state shows the membership. That leave
//! then reaches the members over the very sessions that brought the state,
//! as any leave does, and records the account's `LEFT` (`super::denial`).
//! Meanwhile the Space is shown nowhere: neither the Space list nor the
//! syncing placeholders list it.
//!
//! A state that shows the account no member any more -- a kick, a ban, or a
//! leave made elsewhere -- ends the wait with nothing to sign; the directory
//! upkeep records its `LEFT`. The owner cannot leave its own Space: its
//! leave stops the account holding it instead, as for a deleted Space of
//! its own (`super::space_directory`'s "Upkeep"). An explicit rejoin --
//! accepting an invite, a join link or a Space code for the Space -- ends
//! the wait ([`ScopedRoomUseCases::cancel_pending_leave`]).

use std::collections::BTreeSet;

use hub_core::ids::RoomId;
use hub_crypto::DeviceKeyBundle;

use super::{ScopedRoomError, ScopedRoomUseCases, governance, space_directory};

/// What leaving a Space this device is still fetching did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedLeaveOutcome {
    /// The leave is done here: signed, or, for the owner's own Space, the
    /// account no longer holds it.
    Left,
    /// The leave waits for the Space's state: it is signed and sent as soon
    /// as a member or another device of the account is reached.
    Pending,
}

impl ScopedRoomUseCases {
    /// Leaves `room_id`, a Space this device is still fetching, as `device`
    /// at `now_ms` (see the module doc): at once when this device's state
    /// already shows the membership, else once it does. Refused with
    /// [`ScopedRoomError::SpaceNotFound`] for a Space that needs no sync,
    /// which [`ScopedRoomUseCases::leave_space`] leaves.
    pub fn leave_syncing_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<ScopedLeaveOutcome, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let directory = self.space_directory()?;
        let state = governance::state(&self.app, room_id)?;
        if !space_directory::space_needs_sync(&directory, room_id, Some(&state)) {
            return Err(ScopedRoomError::SpaceNotFound { room_id });
        }
        self.app.store().put_pending_leave(room_id)?;
        let outcome = match self.complete_pending_leave(device, room_id, now_ms) {
            Ok(true) => ScopedLeaveOutcome::Left,
            Ok(false) => ScopedLeaveOutcome::Pending,
            Err(error) => {
                tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped rooms: leaving a Space being fetched failed; the leave waits"
                );
                ScopedLeaveOutcome::Pending
            }
        };
        if outcome == ScopedLeaveOutcome::Pending {
            // Fetch it now rather than at the next retry.
            let runtime = &self.app.scoped_room_runtime;
            runtime.note_bootstrap_retry(room_id, now_ms);
            runtime.request_push_catchup();
        }
        let _ = self.app.publish_state_invalidation(
            local_account_id,
            [crate::StateInvalidationScope::SpaceList],
        );
        Ok(outcome)
    }

    /// Signs every waiting leave of `rooms` (all of them for `None`) whose
    /// Space's state now allows it, as `device` at `now_ms` (see the module
    /// doc). A leave that fails is logged and waits for the next pass.
    pub(super) fn complete_pending_leaves(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        rooms: Option<&BTreeSet<RoomId>>,
    ) {
        // Multi-account Seeder: a leave waits for the account to be open again.
        if self.app.serving_only() {
            return;
        }
        let pending = match self.app.store().pending_leaves() {
            Ok(pending) => pending,
            Err(error) => {
                tracing::warn!(?error, "scoped rooms: reading the waiting leaves failed");
                return;
            }
        };
        for room_id in pending
            .into_iter()
            .filter(|room_id| rooms.is_none_or(|rooms| rooms.contains(room_id)))
        {
            match self.complete_pending_leave(device, room_id, now_ms) {
                Ok(true) => tracing::info!(
                    room = ?room_id,
                    "scoped rooms: a waiting leave of a Space is done"
                ),
                Ok(false) => {}
                Err(error) => tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped rooms: signing a waiting leave failed; it waits for the next pass"
                ),
            }
        }
    }

    /// Ends the wait to leave `room_id`, if any: the account joins it again
    /// explicitly. Best-effort: a row a store fault keeps is logged.
    pub(super) fn cancel_pending_leave(&self, room_id: RoomId) {
        if let Err(error) = self.app.store().remove_pending_leave(room_id) {
            tracing::warn!(
                room = ?room_id,
                ?error,
                "scoped rooms: dropping a waiting leave failed"
            );
        }
    }

    /// The Spaces the account waits to leave here, which no list shows. One
    /// that cannot be read is logged, and shows nothing hidden.
    pub(super) fn pending_leaves(&self) -> BTreeSet<RoomId> {
        match self.app.store().pending_leaves() {
            Ok(pending) => pending.into_iter().collect(),
            Err(error) => {
                tracing::warn!(?error, "scoped rooms: reading the waiting leaves failed");
                BTreeSet::new()
            }
        }
    }

    /// Signs `room_id`'s waiting leave if its state allows it, and drops the
    /// wait once nothing is left to sign: whether the wait ended.
    fn complete_pending_leave(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<bool, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if state.genesis_operation_id().is_some() && state.is_member(local_account_id) {
            if state.owner_account_id() == Some(local_account_id) {
                self.drop_space_from_directory(device, &state, now_ms)?;
            } else {
                self.leave_space(device, room_id, now_ms)?;
            }
        } else if space_directory::space_needs_sync(
            &*self.space_directory()?,
            room_id,
            Some(&state),
        ) {
            // More of the Space is still to come.
            return Ok(false);
        }
        self.app.store().remove_pending_leave(room_id)?;
        Ok(true)
    }
}
