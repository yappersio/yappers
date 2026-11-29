//! Review finding 2: a key that does not open.
//!
//! Who holds an epoch's key is read from its seals' holder rows
//! (`index::counted_key_holders`), counting only seals a `manage_channels`
//! holder, or the key's own account, made. A key that such a sealer made
//! but that its device cannot open -- junk from a manager, or a seal gone
//! wrong -- would still count, and nobody would seal that device again. So a
//! device whose counted keys of the current epoch all fail to open says so
//! once per epoch to its session peers ([`want`]): a `KeyWanted` frame, noted
//! as asked only once it was queued to a manager. A
//! `manage_channels` holder that receives it from the device itself
//! ([`received`]) stops counting those seals for that device -- a row per
//! seal in the index meta, written once per (epoch, device) -- and seals it
//! the epoch again in a batch of its own, off the session's task. A seal
//! made after the request counts as any other.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomId, RoomOperationId},
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::{RoomScopedIndexDelta, RoomScopedIndexTable, Store};

use super::{ScopedRoomError, governance, index};
use crate::HubApp;

/// The index meta rows' prefix: `KEY_WANTED ++ epoch ++ device ++
/// generation ++ seal`.
const KEY_WANTED: &[u8] = b"hub.key-wanted.v1";

fn key(epoch: ChannelKeyEpochId, device: DeviceId, generation: u32) -> Vec<u8> {
    let mut key = KEY_WANTED.to_vec();
    key.extend_from_slice(epoch.as_bytes());
    key.extend_from_slice(device.as_bytes());
    key.extend_from_slice(&generation.to_be_bytes());
    key
}

/// The (device, generation, seal) whose keys of `epoch` this device stopped
/// counting ([`received`]).
pub(super) fn is_disowned(
    store: &Store,
    epoch: ChannelKeyEpochId,
    device: DeviceId,
    generation: u32,
    seal: RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    let mut row = key(epoch, device, generation);
    row.extend_from_slice(seal.as_bytes());
    Ok(store
        .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &row)?
        .is_some())
}

pub(super) fn disowned(
    store: &Store,
    epoch: ChannelKeyEpochId,
) -> Result<BTreeSet<(DeviceId, u32, RoomOperationId)>, ScopedRoomError> {
    let mut start = KEY_WANTED.to_vec();
    start.extend_from_slice(epoch.as_bytes());
    let mut end = start.clone();
    end.extend_from_slice(&[u8::MAX; 32 + 4 + 32]);
    let base = start.len();
    let mut disowned = BTreeSet::new();
    for (row, _) in
        store.room_scoped_index_range(RoomScopedIndexTable::IndexMeta, &start, &end, usize::MAX)?
    {
        let Some(rest) = row.get(base..).filter(|rest| rest.len() == 32 + 4 + 32) else {
            continue;
        };
        let device: [u8; 32] = rest[..32].try_into().unwrap_or([0; 32]);
        let generation = u32::from_be_bytes(rest[32..36].try_into().unwrap_or([0; 4]));
        let seal: [u8; 32] = rest[36..].try_into().unwrap_or([0; 32]);
        disowned.insert((
            DeviceId::from_bytes(device),
            generation,
            RoomOperationId::from_bytes(seal),
        ));
    }
    Ok(disowned)
}

/// The current epoch's counted keys all failed to open on `device`: once
/// per epoch, tells every session peer of `state`'s room that holds
/// `manage_channels` (see the module doc).
pub(super) fn want(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    device: &DeviceKeyBundle,
) {
    let channel_id = epoch.epoch_id_body.channel_id;
    if state.channel_key_epoch(channel_id).map(|e| e.epoch_id) != Some(epoch.epoch_id) {
        return;
    }
    let epoch_id = epoch
        .audience
        .filter(|b| state.audience_grantable(b.root_id, b.audience_id))
        .map_or(epoch.epoch_id, |b| b.epoch);
    let room_id = state.room_id();
    let Ok(topic) = index::channel_topic(room_id, channel_id) else {
        return;
    };
    // Never-brick SP-7: the request is noted only once a frame went to a
    // manager, so a device with no manager session now asks again on its next
    // failed open, once one is connected.
    let managers: Vec<_> = app
        .scoped_room_runtime
        .viewing()
        .session_queues(room_id)
        .into_iter()
        .filter(|(peer, _)| manages_channels(state, *peer))
        .map(|(_, queue)| queue)
        .collect();
    if managers.is_empty()
        || !app.scoped_room_runtime.note_key_wanted(
            epoch_id,
            device.device_id(),
            device.generation(),
        )
    {
        return;
    }
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::KeyWanted {
            topic,
            epoch_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        },
    };
    let sent = managers
        .iter()
        .filter(|queue| matches!(queue.enqueue_live(frame.clone()), Ok(true)))
        .count();
    if sent == 0 {
        app.scoped_room_runtime.forget_key_wanted(
            epoch_id,
            device.device_id(),
            device.generation(),
        );
    }
}

fn manages_channels(state: &GovernanceState, account: AccountId) -> bool {
    super::epoch_rotation::may_rotate(state, account)
}

/// `peer`'s `KeyWanted` for its `device_id` at `device_generation` (see the
/// module doc): on a `manage_channels` holder's device, for the current
/// epoch of the channel `topic` names and a device of `peer`'s own, once per
/// (epoch, device), stops counting the seals of that device's keys and
/// returns the channel to seal again ([`reseal`]). Best effort: a failure is
/// logged and dropped.
pub(super) fn disown(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    topic: hub_core::ids::RoomScopeId,
    epoch_id: ChannelKeyEpochId,
    device_id: DeviceId,
    device_generation: u32,
) -> Option<hub_core::ids::RoomChannelId> {
    let result = (|| -> Result<Option<hub_core::ids::RoomChannelId>, ScopedRoomError> {
        let state = governance::state(app, room_id)?;
        let local = app.scoped_room_runtime.local_account_id(app.store())?;
        if !manages_channels(&state, local) || !state.is_member(peer) {
            return Ok(None);
        }
        let Some(channel_id) =
            state
                .channels()
                .map(|(channel_id, _)| channel_id)
                .find(|channel_id| {
                    index::channel_topic(room_id, *channel_id)
                        .is_ok_and(|candidate| candidate == topic)
                })
        else {
            return Ok(None);
        };
        let Some(current) = state.channel_key_epoch(channel_id) else {
            return Ok(None);
        };
        let wanted = current
            .audience
            .filter(|b| state.audience_grantable(b.root_id, b.audience_id))
            .map_or(current.epoch_id, |b| b.epoch);
        if wanted != epoch_id && current.epoch_id != epoch_id {
            return Ok(None);
        }
        let peer_devices = app.scoped_rooms().resolve_authority(room_id, peer)?;
        let own_device = peer_devices
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == device_id && entry.device_generation == device_generation
            });
        let prefix = key(epoch_id, device_id, device_generation);
        let mut end = prefix.clone();
        end.extend_from_slice(&[u8::MAX; 32]);
        let store = app.store();
        let asked_before = !store
            .room_scoped_index_range(RoomScopedIndexTable::IndexMeta, &prefix, &end, 1)?
            .is_empty();
        if !own_device || asked_before {
            return Ok(None);
        }
        let mut seals = index::seals_to_device(store, epoch_id, device_id, device_generation)?;
        if seals.is_empty() {
            if state.is_space_line_epoch(epoch_id) {
                // A missing root grant is also repaired once for this exact device generation.
                seals.push(RoomOperationId::from_bytes([0; 32]));
            } else {
                return Ok(None);
            }
        }
        let mut delta = RoomScopedIndexDelta::for_room(room_id);
        for seal in seals {
            let mut row = prefix.clone();
            row.extend_from_slice(seal.as_bytes());
            delta.put(RoomScopedIndexTable::IndexMeta, &row, &[]);
        }
        store.commit_room_scoped_index(&delta)?;
        // The device's seals stopped counting: who holds the key changed, so
        // a channel found complete before is checked again.
        app.scoped_room_runtime.note_seal_written(room_id);
        Ok(Some(channel_id))
    })();
    match result {
        Ok(channel_id) => channel_id,
        Err(error) => {
            tracing::debug!(room = ?room_id, ?error, "scoped key wanted: not honoured");
            None
        }
    }
}

/// Seals `channel_id`'s current epoch again to `peer`, whose device wanted
/// it ([`disown`]), in a batch of its own, off the session's task.
pub(super) fn reseal(
    app: &Arc<HubApp>,
    device: &Arc<DeviceKeyBundle>,
    room_id: RoomId,
    channel_id: hub_core::ids::RoomChannelId,
    peer: AccountId,
) {
    let (app, device) = (Arc::downgrade(app), Arc::clone(device));
    tokio::task::spawn_blocking(move || {
        // A reseal that starts after the app closed has nothing to seal.
        let Some(app) = app.upgrade() else {
            return;
        };
        let Some(now_ms) = super::session_runtime::current_time_ms() else {
            return;
        };
        if let Err(error) = app
            .scoped_rooms()
            .reseal_wanted_under_room_lock(&device, room_id, channel_id, peer, now_ms)
        {
            tracing::debug!(room = ?room_id, ?error, "scoped key wanted: the reseal failed");
        }
    });
}
