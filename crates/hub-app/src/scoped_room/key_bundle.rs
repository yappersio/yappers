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

/// How an epoch's key reaches its readers, as far as this device can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EpochSealing {
    /// Inline grants: the counted holder set decides who lacks the key.
    Inline,
    /// A key bundle whose exact ORIGINAL this device verified.
    Bundle,
}

/// [`EpochSealing`] of `epoch`, one ORIGINAL read. A bundle Root this device
/// holds but cannot verify durably fails closed (`Pending`). A device whose
/// governance came from a checkpoint or stubs may hold no record of the
/// announcement at all: while bundle rotations are off nothing authors a
/// bundle, so such an epoch is inline and never pins its channel.
pub(super) fn epoch_sealing(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<EpochSealing, ScopedRoomError> {
    if let Some((action, _)) = epoch_original(app, state, epoch)? {
        return Ok(if action.ext.key_bundle.is_some() {
            EpochSealing::Bundle
        } else {
            EpochSealing::Inline
        });
    }
    #[cfg(test)]
    if HIDE_ORIGINALS.with(std::cell::Cell::get) {
        return Ok(EpochSealing::Inline);
    }
    let held = governance::held_operation(app, state.room_id(), epoch.operation_id)?;
    match held.as_deref().map(decode_room_scoped_control_action) {
        Some(Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action))) => {
            if action.ext.key_bundle.is_none() {
                Ok(EpochSealing::Inline)
            } else {
                Err(ScopedRoomError::Pending { missing: 1 })
            }
        }
        _ if BUNDLE_ROTATIONS_ENABLED => Err(ScopedRoomError::Pending { missing: 1 }),
        _ => Ok(EpochSealing::Inline),
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only: this thread's reads see no ORIGINAL or held announcement for
    /// any epoch, as a device whose governance came from a checkpoint or stubs.
    static HIDE_ORIGINALS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn hide_originals_for_test(hide: bool) {
    HIDE_ORIGINALS.with(|hidden| hidden.set(hide));
}

pub(super) fn epoch_original(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<Option<(ChannelKeyEpochAnnouncementAction, KeyGrantor)>, ScopedRoomError> {
    #[cfg(test)]
    {
        super::epoch_rotation::note_key_refresh_read();
        if HIDE_ORIGINALS.with(std::cell::Cell::get) {
            return Ok(None);
        }
    }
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
        || !governance::exact_effective_original(app, state.room_id(), &operation)?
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
    let local = app.scoped_room_runtime.local_account_id(app.store())?;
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

#[derive(Clone, Copy)]
pub(super) enum DeviceExposureMemo {
    Clear,
    Reached(hub_core::ids::RoomOperationId),
    Unavailable(u64),
}

fn unavailable<T>() -> Result<T, ScopedRoomError> {
    Err(ScopedRoomError::Pending { missing: 1 })
}

/// A present effective loss must still have its exact signed ORIGINAL.
fn loss_original(
    app: &HubApp,
    state: &GovernanceState,
    id: hub_core::ids::RoomOperationId,
) -> Result<Option<hub_room::GovernanceDeviceLoss>, ScopedRoomError> {
    let Some(loss) = state.device_loss(id) else {
        return Ok(None);
    };
    let scope = authoring::space_scope(state.room_id());
    let Some(operation) = app
        .store()
        .room_scoped_durable_operation(hub_core::room_scope::derive_room_scope_id(&scope)?, id)?
    else {
        return Ok(None);
    };
    if operation.validate_integrity().is_err()
        || !governance::exact_effective_original(app, state.room_id(), &operation)?
        || operation.unsigned.operation_id != id
        || operation.unsigned.id_body.scope != scope
    {
        return Ok(None);
    }
    let Ok(DecodedRoomScopedControlAction::DeviceRevoked(action)) =
        decode_room_scoped_control_action(&operation)
    else {
        return Ok(None);
    };
    if action.subject_account_id != loss.subject_account_id
        || action.device_id != loss.device_id
        || action.device_generation != loss.device_generation
        || action.revoking_manifest_id != loss.revoking_manifest_id
    {
        return Ok(None);
    }
    // The operation id commits the entire canonical action/cutoffs. The
    // reducer may additionally derive the Space-chain cutoffs, so its map
    // is intentionally not reconstructed from current lane rows.
    Ok(Some(loss.clone()))
}

/// Signed Original plus its exact account incarnation, not current rows.
fn membership_original(
    app: &HubApp,
    room: RoomId,
    account: hub_core::ids::AccountId,
    membership: hub_core::ids::RoomOperationId,
) -> Result<bool, ScopedRoomError> {
    let scope = authoring::space_scope(room);
    let Some(operation) = app.store().room_scoped_durable_operation(
        hub_core::room_scope::derive_room_scope_id(&scope)?,
        membership,
    )?
    else {
        return Ok(false);
    };
    if operation.validate_integrity().is_err()
        || !governance::exact_effective_original(app, room, &operation)?
        || operation.unsigned.operation_id != membership
        || operation.unsigned.id_body.scope != scope
    {
        return Ok(false);
    }
    Ok(match decode_room_scoped_control_action(&operation) {
        Ok(DecodedRoomScopedControlAction::SpaceCreated(action)) => {
            action.genesis.creator_account_id == account
        }
        Ok(DecodedRoomScopedControlAction::TargetInviteAccepted(action)) => {
            action.target_account_id == account
        }
        _ => false,
    })
}

/// `None` means absent exact local evidence, never "not held". Only one
/// target chunk is point-read. A freshly verified own chunk may supply the
/// same evidence without retaining another reader's ciphertext on disk.
fn device_in_bundle(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    action: &ChannelKeyEpochAnnouncementAction,
    grantor: KeyGrantor,
    loss: &hub_room::GovernanceDeviceLoss,
    supplied: Option<(&KeyBundleHeader, &KeyBundleChunk, &[u8])>,
) -> Result<Option<bool>, ScopedRoomError> {
    let Some(commitment) = action.ext.key_bundle else {
        return Ok(None);
    };
    let header_bytes = app
        .store()
        .room_scoped_key_bundle_part(&commitment.hash, 0)?;
    let decoded_header = header_bytes
        .as_ref()
        .and_then(|bytes| hub_core::codec::decode_canonical_body::<KeyBundleHeader>(bytes).ok());
    let (header, encoded) = if let Some((header, _, _)) = supplied {
        (header, encode_canonical_body(header)?)
    } else if let (Some(header), Some(bytes)) = (decoded_header.as_ref(), header_bytes.as_ref()) {
        (header, bytes.clone())
    } else {
        return Ok(None);
    };
    if !verified_header(header, &encoded, epoch, action, grantor) {
        return Ok(None);
    }
    let Some(index) = header.chunk_for(loss.device_id) else {
        return Ok(Some(false));
    };
    let stored_bytes = if supplied.is_some_and(|(own_header, chunk, bytes)| {
        own_header == header && chunk.matches(header, index, bytes)
    }) {
        None
    } else {
        let part = u16::try_from(index + 1)
            .map_err(|_| ScopedRoomError::Rejected(hub_room::ScopedRejectReason::InvalidPayload))?;
        app.store()
            .room_scoped_key_bundle_part(&commitment.hash, part)?
    };
    let decoded_chunk = stored_bytes
        .as_ref()
        .and_then(|bytes| hub_core::codec::decode_canonical_body::<KeyBundleChunk>(bytes).ok());
    let (chunk, bytes) = if let Some((_, chunk, bytes)) =
        supplied.filter(|(_, chunk, bytes)| chunk.matches(header, index, bytes))
    {
        (chunk, bytes)
    } else if let (Some(chunk), Some(bytes)) = (decoded_chunk.as_ref(), stored_bytes.as_ref()) {
        (chunk, bytes.as_slice())
    } else {
        return Ok(None);
    };
    if !chunk.matches(header, index, bytes) {
        return Ok(None);
    }
    // Inspect every bounded group: a first-entry lookup must not turn an
    // ambiguous same device id in another account's group into false absence.
    let Some(group) = chunk.groups.as_slice().iter().find(|group| {
        group.target_account_id == loss.subject_account_id
            && group.devices.as_slice().iter().any(|device| {
                device.device_id == loss.device_id
                    && device.device_generation == loss.device_generation
            })
    }) else {
        return Ok(Some(false));
    };
    let incarnation = group.recipient_membership_operation_id;
    if !membership_original(app, state.room_id(), group.target_account_id, incarnation)?
        || governance::bundle_membership_before(
            app,
            state.room_id(),
            epoch.epoch_id,
            group.target_account_id,
            incarnation,
        )? != Some(true)
    {
        return Ok(None);
    }
    Ok(Some(true))
}

/// Before any device-exposure positive, refresh the current epoch and its
/// signed Root. Only checked negatives are memoized across sends; a positive
/// also rechecks the exact current loss ORIGINAL before it may rotate.
pub(super) fn current_device_exposure(
    app: &HubApp,
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
) -> Result<Option<hub_core::ids::RoomOperationId>, ScopedRoomError> {
    let Some(expected) = state
        .line_key_epoch(channel)
        .or_else(|| state.channel_key_epoch(channel))
    else {
        return Ok(None);
    };
    let fresh = governance::state(app, state.room_id())?;
    let Some(epoch) = fresh
        .line_key_epoch(channel)
        .or_else(|| fresh.channel_key_epoch(channel))
    else {
        return unavailable();
    };
    if epoch.epoch_id != expected.epoch_id || epoch.operation_id != expected.operation_id {
        return unavailable();
    }
    let Some((action, grantor)) = epoch_original(app, &fresh, epoch)? else {
        return unavailable();
    };
    if action.ext.key_bundle.is_none() {
        return Ok(None);
    }
    if let Some(cached) = governance::bundle_device_exposure_memo(app, &fresh, epoch.epoch_id)? {
        match cached {
            DeviceExposureMemo::Clear => return Ok(None),
            DeviceExposureMemo::Reached(id) => {
                if loss_original(app, &fresh, id)?.is_none() {
                    return unavailable();
                }
                return Ok(Some(id));
            }
            DeviceExposureMemo::Unavailable(generation)
                if generation == app.scoped_room_runtime.seal_generation(state.room_id()) =>
            {
                return unavailable();
            }
            DeviceExposureMemo::Unavailable(_) => {}
        }
    }
    let result = derive_device_exposure(app, &fresh, epoch, &action, grantor, None);
    if matches!(&result, Err(ScopedRoomError::Pending { .. })) {
        governance::remember_unavailable_device_exposure(app, &fresh, epoch.epoch_id)?;
    }
    result
}
fn derive_device_exposure(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    action: &ChannelKeyEpochAnnouncementAction,
    grantor: KeyGrantor,
    supplied: Option<(&KeyBundleHeader, &KeyBundleChunk, &[u8])>,
) -> Result<Option<hub_core::ids::RoomOperationId>, ScopedRoomError> {
    for id in governance::bundle_loss_ids(app, state.room_id())?.iter() {
        let Some(loss) = loss_original(app, state, *id)? else {
            return unavailable();
        };
        match device_in_bundle(app, state, epoch, action, grantor, &loss, supplied)? {
            Some(true) => {
                if !governance::remember_bundle_device_exposure(
                    app,
                    state,
                    epoch.epoch_id,
                    Some(*id),
                )? {
                    return unavailable();
                }
                return Ok(Some(*id));
            }
            Some(false) => {}
            None => return unavailable(),
        }
    }
    if !governance::remember_bundle_device_exposure(app, state, epoch.epoch_id, None)? {
        return unavailable();
    }
    Ok(None)
}

/// The caller already validated ORIGINAL/HPKE/key commitment. We check
/// exact source/hash and current loss again, retaining only the result;
/// no other reader's grant or chunk is persisted with an own part.
pub(super) fn note_verified_own_chunk(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    header: &KeyBundleHeader,
    chunk: &KeyBundleChunk,
    bytes: &[u8],
) -> Result<(), ScopedRoomError> {
    let Some((action, grantor)) = original(app, state, epoch)? else {
        return unavailable();
    };
    let _ = derive_device_exposure(
        app,
        state,
        epoch,
        &action,
        grantor,
        Some((header, chunk, bytes)),
    );
    Ok(())
}
