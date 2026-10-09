//! KB4: ORIGINAL-bound bundle verification and only-own-device key parts.
use super::{ScopedRoomError, authoring, governance};
use crate::HubApp;
use hub_core::{
    channel_epoch_key_grant::KeyGrantor,
    codec::encode_canonical_body,
    ids::{DeviceId, RoomId},
    key_bundle::{KeyBundleChunk, KeyBundleHeader, header_matches},
    room_scoped_control::{
        ChannelKeyEpochAnnouncementAction, DecodedRoomScopedControlAction,
        decode_room_scoped_control_action,
    },
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, derive_channel_epoch_key_commitment};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::RoomScopedKeyPart;
use std::collections::BTreeMap;

/// Rollout remains OFF until desktop custody selection and all equivalence
/// gates land. Tests can exercise the real sealer branch directly.
pub(super) const BUNDLE_ROTATIONS_ENABLED: bool = false;

pub(super) fn epoch_original(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<Option<(ChannelKeyEpochAnnouncementAction, KeyGrantor)>, ScopedRoomError> {
    let line = epoch.epoch_id_body.channel_id;
    let scope = if state.is_space_line_epoch(epoch.epoch_id) {
        authoring::space_scope(state.room_id())
    } else {
        authoring::channel_scope(state.room_id(), line)
    };
    let Some(operation) = app.store().room_scoped_durable_operation(
        hub_core::room_scope::derive_room_scope_id(&scope)?,
        epoch.operation_id,
    )?
    else {
        return Ok(None);
    };
    if operation.validate_integrity().is_err()
        || operation.unsigned.operation_id != epoch.operation_id
        || operation.unsigned.id_body.scope != scope
    {
        return Ok(None);
    }
    let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
        decode_room_scoped_control_action(&operation)
    else {
        return Ok(None);
    };
    if action.epoch != epoch.epoch_id_body || action.key_commitment != epoch.key_commitment {
        return Ok(None);
    }
    let body = &operation.unsigned.id_body;
    Ok(Some((
        action,
        KeyGrantor {
            account_id: body.author_account_id,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
            manifest_id: body.author_manifest_id,
        },
    )))
}

pub(super) fn original(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<Option<(ChannelKeyEpochAnnouncementAction, KeyGrantor)>, ScopedRoomError> {
    Ok(epoch_original(app, state, epoch)?.filter(|(action, _)| action.ext.key_bundle.is_some()))
}

pub(super) fn pending_epoch(
    app: &HubApp,
    room: RoomId,
    hash: [u8; 32],
    pending: &Pending,
) -> Result<
    Option<(
        ScopedChannelKeyEpoch,
        ChannelKeyEpochAnnouncementAction,
        KeyGrantor,
    )>,
    ScopedRoomError,
> {
    let state = governance::state(app, room)?;
    let line = pending.epoch.epoch_id_body.channel_id;
    let Some(epoch) = state.channel_key_epoch_by_id(line, pending.epoch.epoch_id) else {
        return Ok(None);
    };
    if let Some((action, grantor)) = original(app, &state, epoch)?
        && action
            .ext
            .key_bundle
            .is_some_and(|bundle| bundle.hash == hash)
        && action == pending.action
        && grantor == pending.grantor
    {
        return Ok(Some((*epoch, action, grantor)));
    }
    Ok(None)
}

pub(super) fn verified_header(
    header: &KeyBundleHeader,
    bytes: &[u8],
    epoch: &ScopedChannelKeyEpoch,
    action: &ChannelKeyEpochAnnouncementAction,
    grantor: KeyGrantor,
) -> bool {
    let Some(commitment) = action.ext.key_bundle else {
        return false;
    };
    let total = header
        .chunks
        .as_slice()
        .iter()
        .fold(bytes.len() as u64, |size, chunk| {
            size + u64::from(chunk.bytes)
        });
    header_matches(header, bytes, &commitment)
        && total == u64::from(commitment.bytes)
        && header.room_id == epoch.epoch_id_body.room_id
        && header.line_id == epoch.epoch_id_body.channel_id
        && header.epoch_id == epoch.epoch_id
        && header.grantor() == grantor
}

pub(super) fn own_part(
    header: &KeyBundleHeader,
    chunk: &KeyBundleChunk,
    index: usize,
    bytes: &[u8],
    device: DeviceId,
) -> Option<RoomScopedKeyPart> {
    if header.chunk_for(device) != Some(index) || !chunk.matches(header, index, bytes) {
        return None;
    }
    let (group, grant) = chunk.entry(device)?;
    let mut own = group.clone();
    own.devices = hub_core::bounded::BoundedVec::new(vec![grant.clone()]).ok()?;
    Some(RoomScopedKeyPart {
        bundle_hash: hub_core::key_bundle::derive_key_bundle_hash(
            &encode_canonical_body(header).ok()?,
        ),
        grantor: header.grantor(),
        group: own,
    })
}

pub(super) fn open_part(
    app: &HubApp,
    device: &DeviceKeyBundle,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    part: &RoomScopedKeyPart,
) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
    let Some((action, grantor)) = original(app, state, epoch)? else {
        return Ok(None);
    };
    if action
        .ext
        .key_bundle
        .is_none_or(|bundle| bundle.hash != part.bundle_hash)
        || part.grantor != grantor
    {
        return Ok(None);
    }
    let local = app.scoped_rooms().local_account_id()?;
    let line = epoch.epoch_id_body.channel_id;
    let membership = if state.is_space_line_epoch(epoch.epoch_id) {
        state.membership(local)
    } else {
        state.channel_lane_basis(line, local)
    };
    if membership != Some(part.group.recipient_membership_operation_id)
        || part.group.target_account_id != local
    {
        return Ok(None);
    }
    let Some(grant) = part.group.device(device.device_id()) else {
        return Ok(None);
    };
    let aad = part.group.aad(
        epoch.epoch_id,
        &part.grantor,
        grant,
        device.encryption_key().key_id(),
    );
    let Ok((key, _)) = hub_crypto::open_compact_key_grant(device, &aad, grant) else {
        return Ok(None);
    };
    Ok(
        (derive_channel_epoch_key_commitment(epoch.epoch_id, &key) == epoch.key_commitment)
            .then_some(key),
    )
}

pub(super) fn open_saved_part(
    app: &HubApp,
    device: &DeviceKeyBundle,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
    let Some(part) = app.store().room_scoped_key_part(
        state.room_id(),
        epoch.epoch_id_body.channel_id,
        epoch.epoch_id,
    )?
    else {
        return Ok(None);
    };
    open_part(app, device, state, epoch, &part)
}

pub(super) struct Pending {
    pub epoch: ScopedChannelKeyEpoch,
    pub action: ChannelKeyEpochAnnouncementAction,
    pub grantor: KeyGrantor,
    pub header: Option<KeyBundleHeader>,
}
pub(super) type Headers = BTreeMap<[u8; 32], Pending>;
