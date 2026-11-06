//! ADR 0062 R3: a sibling fixes a removed device's past in each Space.
//!
//! An active device of the account authors, in the Space scope of every Space it holds, a
//! `DEVICE_PAST_FIXED` record for each device its account removed: its causal past bounds the
//! removed device's Space-scope chain, and it names the top of each chain of that device this
//! store holds in the Space's channel scopes and writer lanes. Every member's evaluator then
//! judges the removed device's records against the fixes: what no fix keeps has no effect,
//! whatever date its signer claims. Nothing is held and no channel-scope record is written, so
//! nothing can wait on a channel the removed device founded.
//!
//! It runs once this device has caught up on the Space and on every channel another account
//! reads with it (the digest exchange of `super::sync`), as its own account's authority changes
//! (`super::sweep`, the moment a removal lands) and on each equal digest. A fix is authored when
//! the Space has none of the device yet, or when this store knows a chain of the device past
//! what the fixes already name; several fixes combine by union, so a fuller one only widens.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomScopeId},
    limits::ROOM_DEVICE_PAST_TOPS,
    room_scope::{RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{RoomDevicePastFixedAction, RoomDevicePastTop, RoomScopedControlAction},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance};
use crate::StateInvalidationScope;

impl ScopedRoomUseCases {
    /// Authors, as `device`, the fixes of the pasts of its account's removed devices that
    /// `room_id` still needs (see the module doc). Nothing while this device is not caught up on
    /// the Space and the channels another account reads with it, while its own account is no
    /// member or the Space is deleted, or while this device is itself removed. Returns how many
    /// fixes it committed.
    pub(super) fn complete_device_past_fixes(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<usize, ScopedRoomError> {
        let author = self.local_account_authority(room_id)?;
        let account_id = author.account_id();
        let removed: Vec<(DeviceId, u32)> = author
            .removed_devices()
            .map(|(device, _)| device)
            .filter(|removed| *removed != (device.device_id(), device.generation()))
            .collect();
        if removed.is_empty()
            || author
                .device_removed_at(device.device_id(), device.generation())
                .is_some()
        {
            return Ok(0);
        }
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(account_id) || state.is_archived() {
            return Ok(0);
        }
        let runtime = &self.app.scoped_room_runtime;
        let space = authoring::space_scope(room_id);
        if !runtime.caught_up(room_id, derive_room_scope_id(&space)?) {
            return Ok(0);
        }
        let channels: BTreeSet<RoomChannelId> =
            state.channels().map(|(channel_id, _)| channel_id).collect();
        for channel_id in &channels {
            let channel = authoring::channel_scope(room_id, *channel_id);
            let readers = state.channel_readers(*channel_id);
            let waits = readers.contains(&account_id)
                && readers.iter().any(|reader| *reader != account_id)
                && !state.is_channel_archived(*channel_id);
            if waits && !runtime.caught_up(room_id, derive_room_scope_id(&channel)?) {
                return Ok(0);
            }
        }
        let store = self.app.store();
        let scopes: Vec<_> = store
            .room_scoped_known_scopes(room_id)?
            .into_iter()
            .filter(|scope| {
                scope.channel_id.is_some()
                    && (scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                        || (scope.kind == RoomScopeKind::WRITER_LANE
                            && scope.subject_account_id == Some(account_id)))
            })
            .collect();
        let mut committed = 0;
        let mut checked = runtime
            .device_pasts_fixed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        for (device_id, generation) in removed {
            if !checked.insert((room_id, device_id, generation)) {
                continue;
            }
            let mut tops: BTreeMap<RoomScopeId, RoomDevicePastTop> = BTreeMap::new();
            for scope in &scopes {
                let (next, tip) =
                    authoring::next_author_step(store, *scope, account_id, device_id, generation)?;
                if let Some(operation_id) = tip {
                    let scope_id = derive_room_scope_id(scope)?;
                    tops.insert(
                        scope_id,
                        RoomDevicePastTop {
                            scope_id,
                            author_seq: next - 1,
                            operation_id,
                        },
                    );
                }
            }
            let fixed = state.device_fixed(account_id, device_id, generation);
            let fuller: Vec<RoomDevicePastTop> = tops
                .into_values()
                .filter(|top| {
                    !fixed
                        || state
                            .device_fixed_top(account_id, device_id, generation, top.scope_id)
                            .is_none_or(|known| top.author_seq > known)
                })
                .collect();
            if fixed && fuller.is_empty() {
                continue;
            }
            let chunks: Vec<&[RoomDevicePastTop]> = if fuller.is_empty() {
                vec![&[]]
            } else {
                fuller.chunks(ROOM_DEVICE_PAST_TOPS).collect()
            };
            for chunk in chunks {
                let action = RoomDevicePastFixedAction {
                    version: WireVersion::new(),
                    subject_account_id: account_id,
                    device_id,
                    device_generation: generation,
                    tops: BoundedVec::new(chunk.to_vec())?,
                    ext: Default::default(),
                };
                action.validate_shape()?;
                let control = RoomScopedControlAction::device_past_fixed(&action)?;
                self.author_space_setting(
                    device,
                    room_id,
                    &control,
                    vec![StateInvalidationScope::Space { room_id }],
                    now_ms,
                )?;
                committed += 1;
            }
            tracing::info!(
                room = ?room_id,
                "scoped rooms: fixed the past of a device the account removed"
            );
        }
        *runtime
            .device_pasts_fixed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = checked;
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
