//! ADR 0062 R3: a sibling fixes a removed device's past in each Space.
//!
//! An active device of the account authors, in the Space scope of every Space it holds, one
//! `DEVICE_PAST_FIXED` record for each device its account removed. The fix names the top of each
//! chain of that device this store holds -- the Space scope's, channel scopes' and writer lanes'
//! -- at the moment the fix is written: a persisted snapshot of what the sibling knew. Every
//! member's evaluator and content index then judge the removed device's records against the
//! first fixes: what no first fix keeps has no effect, whatever date its signer claims, and a
//! chain no first fix names keeps nothing (fail-closed, H2). Nothing is held and no
//! channel-scope record is written, so nothing can wait on a channel the removed device founded.
//!
//! It runs when this device learns of a removal (`super::sweep`, its own account's authority
//! changing) and when it completes catching up on a Space (`super::sync`, the Space scope's
//! digest exchange with another account turning equal), never on each digest (H6). It waits only
//! for the Space scope, never for channels: a channel this store lacks gets no top. The fix
//! itself is the memo: a device that fixed a removed device in a Space never authors another
//! there, across restarts too (C1). Each active sibling authors its own; one that had seen
//! another's keeps nothing new, but the governance records it names are stored without effect,
//! so a sibling that built on one, unaware of the removal, is never wedged.

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, RoomId},
    limits::ROOM_DEVICE_PAST_TOPS,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{RoomDevicePastFixedAction, RoomDevicePastTop, RoomScopedControlAction},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance};

#[cfg(test)]
thread_local! {
    /// Test-only: the chunk size [`complete_device_past_fixes`] uses in place
    /// of [`ROOM_DEVICE_PAST_TOPS`], so a test reaches several chunks with a
    /// few tops.
    pub(super) static DEVICE_PAST_TOPS_LIMIT: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// [`ROOM_DEVICE_PAST_TOPS`], or a test's own bound.
fn device_past_tops_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = DEVICE_PAST_TOPS_LIMIT.with(std::cell::Cell::get) {
        return limit;
    }
    ROOM_DEVICE_PAST_TOPS
}

/// Whether `account_id` reads a live channel whose authority scope `known`
/// lacks: one point access read per channel, never the channel's full reader
/// set, so the check costs channels rather than channels times members.
pub(super) fn missing_channel_scope(
    state: &hub_room::GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
    known: &[hub_core::room_scope::RoomScopeIdBody],
) -> bool {
    state.channels().any(|(channel_id, _)| {
        !state.is_channel_archived(channel_id)
            && state.channel_lane_basis(channel_id, account_id).is_some()
            && !known.contains(&authoring::channel_scope(room_id, channel_id))
    })
}

impl ScopedRoomUseCases {
    /// Authors, as `device`, the fixes of the pasts of its account's removed devices that
    /// `room_id` has none of yet (see the module doc). Nothing while this device is not caught up
    /// on the Space scope, while its own account is no member or the Space is deleted, or while
    /// this device is itself removed. Returns how many fixes it committed.
    pub(super) fn complete_device_past_fixes(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<usize, ScopedRoomError> {
        let author = self.local_account_authority(room_id)?;
        let account_id = author.account_id();
        let own = (device.device_id(), device.generation());
        if author.device_removed_at(own.0, own.1).is_some() {
            return Ok(0);
        }
        let state = governance::state(&self.app, room_id)?;
        // The memo (C1, H6): a removed device this device fixed here needs no second fix.
        let removed: Vec<authoring::RemovedDevice> = author
            .removed_devices()
            .filter(|(removed, _)| {
                *removed != own && !state.device_fixed_by(account_id, removed.0, removed.1, own)
            })
            .map(
                |((device_id, generation), removed_at_ms)| authoring::RemovedDevice {
                    account_id,
                    device_id,
                    generation,
                    removed_at_ms,
                },
            )
            .collect();
        if removed.is_empty() || !state.is_member(account_id) || state.is_archived() {
            return Ok(0);
        }
        let space = authoring::space_scope(room_id);
        let space_id = derive_room_scope_id(&space)?;
        // N1: caught up on the Space, and every scope a peer of another account shows this
        // device held -- the channels' authority scopes among them.
        let runtime = &self.app.scoped_room_runtime;
        if !runtime.caught_up(room_id, space_id) || !runtime.room_opened(room_id) {
            return Ok(0);
        }
        let store = self.app.store();
        let known = store.room_scoped_known_scopes(room_id)?;
        // N1: every channel this account reads has its authority scope held here, so no
        // channel's founding records go unnamed. A presence check, not a catch-up.
        if missing_channel_scope(&state, room_id, account_id, &known) {
            return Ok(0);
        }
        let mut scopes = vec![space];
        scopes.extend(known.into_iter().filter(|scope| {
            scope.channel_id.is_some()
                && (scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                    || (scope.kind == RoomScopeKind::WRITER_LANE
                        && scope.subject_account_id == Some(account_id)))
        }));
        let mut committed = 0;
        for removed in removed {
            let mut tops: Vec<RoomDevicePastTop> = Vec::new();
            for scope in &scopes {
                if let Some((author_seq, operation_id)) =
                    authoring::top_before_removal(store, *scope, removed)?
                {
                    tops.push(RoomDevicePastTop {
                        scope_id: derive_room_scope_id(scope)?,
                        author_seq,
                        operation_id,
                    });
                }
            }
            tops.sort_by_key(|top| top.scope_id);
            // N1: one author's several fixes all count, so every chain gets its top.
            let chunks: Vec<&[RoomDevicePastTop]> = if tops.is_empty() {
                vec![&[]]
            } else {
                tops.chunks(device_past_tops_limit()).collect()
            };
            let mut controls = Vec::with_capacity(chunks.len());
            for chunk in chunks {
                let action = RoomDevicePastFixedAction {
                    version: WireVersion::new(),
                    subject_account_id: account_id,
                    device_id: removed.device_id,
                    device_generation: removed.generation,
                    tops: BoundedVec::new(chunk.to_vec())?,
                    ext: Default::default(),
                };
                action.validate_shape()?;
                controls.push(RoomScopedControlAction::device_past_fixed(&action)?);
            }
            // One batch: a fix the memo then hides must never be half-written.
            committed += self
                .author_device_past_fixes(device, room_id, &controls, removed, now_ms)?
                .len();
            tracing::info!(
                room = ?room_id,
                "scoped rooms: fixed the past of a device the account removed"
            );
        }
        Ok(committed)
    }

    /// [`Self::complete_device_past_fixes`] for every Space this device holds whose own
    /// account is a member; a failure is logged and the next catch-up retries.
    pub fn complete_all_device_past_fixes(&self, device: &DeviceKeyBundle, now_ms: u64) -> usize {
        let Ok(rooms) = self.app.store().room_scoped_known_rooms() else {
            return 0;
        };
        let account: Option<AccountId> = self.local_account_id().ok();
        let mut committed = 0;
        for room_id in rooms {
            if account.is_none() {
                break;
            }
            match self.complete_device_past_fixes(device, room_id, now_ms) {
                Ok(count) => committed += count,
                Err(error) => tracing::warn!(
                    room = ?room_id,
                    ?error,
                    "scoped rooms: fixing a removed device's past failed; the next catch-up retries"
                ),
            }
        }
        committed
    }
}
