//! KB4: ORIGINAL-bound bundle verification and only-own-device key parts.
use super::{ScopedRoomError, authoring, governance};
use crate::HubApp;
use hub_core::{
    channel_epoch_key_grant::KeyGrantor,
    codec::encode_canonical_body,
    ids::{DeviceId, RoomId},
    key_bundle::{KeyBundleChunk, KeyBundleHeader, header_matches},
    room_scoped_control::{
        ChannelKeyBundleCommitment, ChannelKeyEpochAnnouncementAction,
        DecodedRoomScopedControlAction, decode_room_scoped_control_action,
    },
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, derive_channel_epoch_key_commitment};
use hub_room::{GovernanceState, ScopedChannelKeyEpoch};
use hub_store::RoomScopedKeyPart;
use std::{collections::BTreeMap, sync::Arc};

/// Bundle custody is on: a rotation to more than 64 readers publishes one
/// key bundle, and each reader stores only its own part. A reader whose
/// authority the sealer lacks stays owed (`epoch_rotation::note_skipped`).
pub(super) const BUNDLE_ROTATIONS_ENABLED: bool = true;

/// Physical channel bindings select their exact root; independently gated channel
/// bundles retain their own line even while the public Space has a root.
pub(super) fn current_sealing_epoch(
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
) -> Option<&ScopedChannelKeyEpoch> {
    match state.channel_key_epoch(channel) {
        Some(epoch) => match epoch.audience {
            Some(binding) => state.channel_key_epoch_by_id(binding.channel, binding.epoch),
            None => Some(epoch),
        },
        None => state.line_key_epoch(channel),
    }
}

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
        return Ok(if epoch.key_bundle.is_some() {
            EpochSealing::Bundle
        } else {
            EpochSealing::Inline
        });
    }
    let held = governance::held_operation(app, state.room_id(), epoch.operation_id)?;
    match held.as_deref().map(decode_room_scoped_control_action) {
        Some(Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action))) => {
            Ok(if action.ext.key_bundle.is_some() {
                EpochSealing::Bundle
            } else {
                EpochSealing::Inline
            })
        }
        _ if epoch.key_bundle.is_some() => Ok(EpochSealing::Bundle),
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
    if action.epoch != epoch.epoch_id_body || action.epoch.key_commitment != epoch.key_commitment {
        return Ok(None);
    }
    let body = &operation.unsigned.id_body;
    Ok(Some((
        *action,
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

pub(super) type PendingEpoch = (
    ScopedChannelKeyEpoch,
    Option<ChannelKeyEpochAnnouncementAction>,
    Option<KeyGrantor>,
);

pub(super) fn pending_epoch(
    app: &HubApp,
    room: RoomId,
    hash: [u8; 32],
    pending: &Pending,
) -> Result<Option<PendingEpoch>, ScopedRoomError> {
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
        && pending
            .action
            .as_ref()
            .is_none_or(|pending| *pending == action)
        && pending.grantor.is_none_or(|pending| pending == grantor)
    {
        return Ok(Some((epoch.clone(), Some(action), Some(grantor))));
    }
    // A checkpoint- or stub-delivered epoch has no ORIGINAL here. Its state
    // still commits the bundle hash, and the reader's own part opens to the
    // committed key; the holder only supplies ciphertext.
    if epoch.key_bundle.is_some_and(|bundle| bundle.hash == hash)
        && pending.action.is_none()
        && pending.grantor.is_none()
    {
        return Ok(Some((epoch.clone(), None, None)));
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
    verified_header_for_commitment(header, bytes, epoch, &commitment, Some(grantor))
}

/// [`verified_header`] against a commitment this device got from trusted
/// epoch state rather than an ORIGINAL. Without the signed action, the
/// grantor must still be the epoch's issuer; its manifest is the header's,
/// but the hash is the state's commitment, so a holder cannot substitute a
/// bundle.
pub(super) fn verified_header_for_commitment(
    header: &KeyBundleHeader,
    bytes: &[u8],
    epoch: &ScopedChannelKeyEpoch,
    commitment: &ChannelKeyBundleCommitment,
    grantor: Option<KeyGrantor>,
) -> bool {
    let total = header
        .chunks
        .as_slice()
        .iter()
        .fold(bytes.len() as u64, |size, chunk| {
            size + u64::from(chunk.bytes)
        });
    let issuer = epoch.epoch_id_body;
    let header_grantor = header.grantor();
    header_matches(header, bytes, commitment)
        && total == u64::from(commitment.bytes)
        && header.room_id == issuer.room_id
        && header.line_id == issuer.channel_id
        && header.epoch_id == epoch.epoch_id
        && (grantor.is_some_and(|grantor| header_grantor == grantor)
            || (grantor.is_none()
                && header_grantor.account_id == issuer.issuer_account_id
                && header_grantor.device_id == issuer.issuer_device_id
                && header_grantor.device_generation == issuer.issuer_device_generation))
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
    open_verified_part(app, device, state, epoch, part)
}

/// Opens `part` against `epoch` and the reader's current membership, without
/// requiring the signed ORIGINAL. The key commitment still authenticates the
/// result: a holder cannot substitute another key. The caller has checked the
/// part's bundle hash and grantor against trusted epoch state.
fn open_verified_part(
    app: &HubApp,
    device: &DeviceKeyBundle,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    part: &RoomScopedKeyPart,
) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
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
    if let Some(root) = &epoch.audience_root {
        let Ok((key, _)) =
            hub_crypto::audience_key::open_audience_root_grant(device, &aad, root, grant)
        else {
            return Ok(None);
        };
        let key = key.channel_key(root, &epoch.epoch_id_body)?;
        return Ok(
            (derive_channel_epoch_key_commitment(&key) == epoch.key_commitment).then_some(key),
        );
    }
    let Ok((key, _)) = hub_crypto::open_compact_key_grant(device, &aad, grant) else {
        return Ok(None);
    };
    Ok((derive_channel_epoch_key_commitment(&key) == epoch.key_commitment).then_some(key))
}

/// [`open_part`] for an epoch this device got from a checkpoint or stub: the
/// part must name the epoch's committed bundle and its issuer, then it opens
/// by the same key commitment.
pub(super) fn open_part_with_commitment(
    app: &HubApp,
    device: &DeviceKeyBundle,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    part: &RoomScopedKeyPart,
    commitment: &ChannelKeyBundleCommitment,
) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
    let issuer = epoch.epoch_id_body;
    if epoch.key_bundle != Some(*commitment)
        || part.bundle_hash != commitment.hash
        || part.grantor.account_id != issuer.issuer_account_id
        || part.grantor.device_id != issuer.issuer_device_id
        || part.grantor.device_generation != issuer.issuer_device_generation
    {
        return Ok(None);
    }
    open_verified_part(app, device, state, epoch, part)
}

pub(super) fn open_saved_part(
    app: &Arc<HubApp>,
    device: &DeviceKeyBundle,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
) -> Result<Option<ChannelEpochKey>, ScopedRoomError> {
    if epoch
        .audience
        .is_some_and(|binding| binding.epoch != epoch.epoch_id)
        && let Some((root_key, _)) =
            app.scoped_rooms()
                .open_audience_roots(device, state, epoch, &[])?
        && let Some(root) = &epoch.audience_root
    {
        let key = root_key.channel_key(root, &epoch.epoch_id_body)?;
        return Ok(
            (derive_channel_epoch_key_commitment(&key) == epoch.key_commitment).then_some(key),
        );
    }
    let Some(part) = app.store().room_scoped_key_part(
        state.room_id(),
        epoch.epoch_id_body.channel_id,
        epoch.epoch_id,
    )?
    else {
        return Ok(None);
    };
    if original(app, state, epoch)?.is_some() {
        return open_part(app, device, state, epoch, &part);
    }
    let Some(commitment) = epoch.key_bundle else {
        return Ok(None);
    };
    open_part_with_commitment(app, device, state, epoch, &part, &commitment)
}

pub(super) struct Pending {
    pub epoch: ScopedChannelKeyEpoch,
    /// The signed announcement, when this device holds its ORIGINAL.
    pub action: Option<ChannelKeyEpochAnnouncementAction>,
    /// The bundle hash from the ORIGINAL or from trusted epoch state.
    pub commitment: ChannelKeyBundleCommitment,
    pub grantor: Option<KeyGrantor>,
    pub header: Option<KeyBundleHeader>,
}
pub(super) type Headers = BTreeMap<[u8; 32], Pending>;

#[derive(Clone)]
pub(super) enum DeviceExposureMemo {
    Clear,
    AccountRevocation(std::sync::Arc<AccountRevocationExposure>),
    Unavailable(u64),
}

fn unavailable<T>() -> Result<T, ScopedRoomError> {
    Err(ScopedRoomError::Pending { missing: 1 })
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
#[allow(clippy::too_many_arguments)]
fn recipient_in_bundle(
    app: &HubApp,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    action: &ChannelKeyEpochAnnouncementAction,
    grantor: KeyGrantor,
    account: hub_core::ids::AccountId,
    device: DeviceId,
    generation: u32,
    supplied: Option<(&KeyBundleHeader, &KeyBundleChunk, &[u8])>,
) -> Result<Option<Option<hub_core::ids::RoomOperationId>>, ScopedRoomError> {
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
    let Some(index) = header.chunk_for(device) else {
        return Ok(Some(None));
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
        group.target_account_id == account
            && group
                .devices
                .as_slice()
                .iter()
                .any(|entry| entry.device_id == device && entry.device_generation == generation)
    }) else {
        return Ok(Some(None));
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
    Ok(Some(Some(incarnation)))
}

/// Before any device-exposure positive, refresh the current epoch and its
/// signed Root. Only checked negatives are memoized across sends; a positive
/// also rechecks the exact current loss ORIGINAL before it may rotate.
pub(super) fn current_device_exposure(
    app: &Arc<HubApp>,
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
) -> Result<Option<DeviceExposureProof>, ScopedRoomError> {
    let Some(expected) = current_sealing_epoch(state, channel) else {
        return Ok(None);
    };
    let fresh = governance::state(app, state.room_id())?;
    let Some(epoch) = current_sealing_epoch(&fresh, channel) else {
        return unavailable();
    };
    if epoch.epoch_id != expected.epoch_id || epoch.operation_id != expected.operation_id {
        return unavailable();
    }
    let Some((action, _)) = epoch_original(app, &fresh, epoch)? else {
        return unavailable();
    };
    if action.ext.key_bundle.is_none() {
        return Ok(None);
    }
    super::index::require_scope_permission_fresh(app.store(), fresh.room_id(), channel)?;
    app.scoped_room_runtime.bundle_sources().note_epoch(
        app,
        Arc::clone(&fresh),
        epoch.epoch_id_body.channel_id,
        epoch.epoch_id,
        epoch.operation_id,
    );
    // No checked-negative can bypass required source discovery/current events.
    let sources = app.scoped_room_runtime.bundle_sources();
    let mut account_exposure_result =
        sources.exposure(app, &fresh, epoch.epoch_id, epoch.operation_id);
    // A membership change just now: capture the few changed accounts here
    // rather than hold the line until the sweep's next source pass.
    if matches!(
        account_exposure_result,
        Err(ScopedRoomError::Pending { .. })
    ) && sources.capture_now(app, fresh.room_id())
    {
        account_exposure_result = sources.exposure(app, &fresh, epoch.epoch_id, epoch.operation_id);
    }
    if let Some(cached) = governance::bundle_device_exposure_memo(app, &fresh, epoch.epoch_id)? {
        match cached {
            DeviceExposureMemo::Clear if matches!(&account_exposure_result, Ok(None)) => {
                return Ok(None);
            }
            DeviceExposureMemo::Clear if account_exposure_result.is_err() => {
                return account_exposure_result.map(|_| None);
            }
            DeviceExposureMemo::Clear => {
                if let Ok(Some(proof)) = &account_exposure_result {
                    if !confirm_current_account_exposure(app, &fresh, channel, epoch, proof)?
                        || !governance::remember_account_revocation_exposure(
                            app,
                            &fresh,
                            proof.clone(),
                        )?
                    {
                        return unavailable();
                    }
                    return Ok(Some(DeviceExposureProof::AccountRevocation(
                        std::sync::Arc::new(proof.clone()),
                    )));
                }
            }
            DeviceExposureMemo::AccountRevocation(proof) => {
                if account_exposure_result
                    .as_ref()
                    .ok()
                    .and_then(|proof| proof.as_ref())
                    == Some(proof.as_ref())
                {
                    if !confirm_current_account_exposure(app, &fresh, channel, epoch, &proof)? {
                        return unavailable();
                    }
                    return Ok(Some(DeviceExposureProof::AccountRevocation(proof)));
                }
            }
            DeviceExposureMemo::Unavailable(generation)
                if !matches!(&account_exposure_result, Ok(Some(_)))
                    && generation == app.scoped_room_runtime.seal_generation(state.room_id()) =>
            {
                return unavailable();
            }
            DeviceExposureMemo::Unavailable(_) => {}
        }
    }
    // ADR 0062: a removed device's exposure is its account's signed removal alone; no Space
    // record of it exists.
    if !governance::remember_clear_device_exposure(app, &fresh, epoch.epoch_id)? {
        governance::remember_unavailable_device_exposure(app, &fresh, epoch.epoch_id)?;
        return unavailable();
    }
    if let Some(proof) = account_exposure_result? {
        if !confirm_current_account_exposure(app, &fresh, channel, epoch, &proof)?
            || !governance::remember_account_revocation_exposure(app, &fresh, proof.clone())?
        {
            return unavailable();
        }
        return Ok(Some(DeviceExposureProof::AccountRevocation(
            std::sync::Arc::new(proof),
        )));
    }
    Ok(None)
}
/// The caller already validated ORIGINAL/HPKE/key commitment. We check
/// exact source/hash and current loss again, retaining only the result;
/// no other reader's grant or chunk is persisted with an own part.
pub(super) fn note_verified_own_chunk(
    app: &Arc<HubApp>,
    state: &GovernanceState,
    epoch: &ScopedChannelKeyEpoch,
    header: &KeyBundleHeader,
    chunk: &KeyBundleChunk,
    bytes: &[u8],
) -> Result<(), ScopedRoomError> {
    // The custody note feeds a manager's exposure proofs from the ORIGINAL.
    // A checkpoint- or stub-delivered epoch has none here: the reader still
    // keeps its own part (the key commitment authenticated it), and only
    // this metadata is skipped. Failing here would drop the part.
    if original(app, state, epoch)?.is_none() {
        return Ok(());
    }
    let fresh = governance::state(app, state.room_id())?;
    let _ = app
        .scoped_room_runtime
        .bundle_sources()
        .note_own_chunk(app, fresh, epoch, header, chunk, bytes);
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DeviceExposureProof {
    AccountRevocation(std::sync::Arc<AccountRevocationExposure>),
}

/// A Root-account revocation (ADR 0062: the only record of a device's
/// removal). In particular, receiving a key never requires a Room chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountRevocationExposure {
    pub account: hub_core::ids::AccountId,
    pub device: DeviceId,
    pub generation: u32,
    pub original: hub_core::governance::GovernanceEnvelope,
    pub freeze: hub_viewbase::FreezeConstraint,
    pub authority_commitment: hub_core::manifest_authority::ManifestAuthorityCommitment,
    pub epoch: hub_core::ids::ChannelKeyEpochId,
    pub epoch_original: hub_core::ids::RoomOperationId,
    pub recipient_incarnation: hub_core::ids::RoomOperationId,
}

/// Validate an effective reduction freeze against its actual Root-signed
/// source. Manifest omission and `active == false` alone prove nothing.
fn removal_source(
    authority: &hub_room::AcceptedRoomAccountAuthority,
    device: DeviceId,
    generation: u32,
    freeze: &hub_viewbase::FreezeConstraint,
) -> Option<hub_core::governance::GovernanceEnvelope> {
    use hub_core::{
        codec::decode_canonical_body, governance::DeviceRevokedWithLanesPayload,
        wire::GovernanceActionKind,
    };
    let envelope = authority
        .governance_envelopes()
        .iter()
        .find(|envelope| envelope.unsigned.governance_op_id == freeze.governance_op_id)?;
    let body = &envelope.unsigned.id_body;
    if body.account_id != authority.account_id() {
        return None;
    }
    let matches = if body.action_kind == GovernanceActionKind::REVOKE_WITH_LANES {
        let payload =
            decode_canonical_body::<DeviceRevokedWithLanesPayload>(body.action_payload.as_slice())
                .ok()?;
        payload.device_id == device
            && payload.device_generation == generation
            && payload.frozen_seq == freeze.frozen_seq
            && payload.frozen_head == freeze.frozen_head
            && payload.relationship_lane_map_root == freeze.relationship_lane_map_root
            && payload.room_lane_map_root == freeze.room_lane_map_root
    } else {
        false
    };
    matches.then(|| envelope.clone())
}

/// The Root-signed source of `freeze`: its removal operation, or, once that was pruned, the
/// base governance checkpoint that states it.
fn exact_account_freeze(
    authority: &hub_room::AcceptedRoomAccountAuthority,
    device: DeviceId,
    generation: u32,
    freeze: &hub_viewbase::FreezeConstraint,
) -> Option<hub_core::governance::GovernanceEnvelope> {
    if let Some(original) = removal_source(authority, device, generation, freeze) {
        return Some(original);
    }
    use hub_core::{
        codec::decode_canonical_body, governance::GovernanceCheckpointPayload,
        wire::GovernanceActionKind,
    };
    // The removal is pruned only below a checkpoint, whose part naming the device states it.
    authority.governance().reduction().base_checkpoint?;
    authority
        .governance_envelopes()
        .iter()
        .find_map(|envelope| {
            let body = &envelope.unsigned.id_body;
            if body.action_kind != GovernanceActionKind::CHECKPOINT
                || body.account_id != authority.account_id()
            {
                return None;
            }
            let payload = decode_canonical_body::<GovernanceCheckpointPayload>(
                body.action_payload.as_slice(),
            )
            .ok()?;
            let entry = payload
                .devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == device)?
                .generations
                .as_slice()
                .get((generation as usize).checked_sub(1)?)?;
            entry
                .freezes
                .as_slice()
                .iter()
                .chain(entry.restatements.as_slice().iter().map(|r| &r.freeze))
                .any(|stated| {
                    stated.governance_op_id == freeze.governance_op_id
                        && stated.frozen_seq == freeze.frozen_seq
                        && stated.frozen_head == freeze.frozen_head
                        && stated.relationship_lane_map_root == freeze.relationship_lane_map_root
                        && stated.room_lane_map_root == freeze.room_lane_map_root
                        && stated.revoked_at_ms == freeze.revoked_at_ms
                })
                .then(|| envelope.clone())
        })
}

/// Targeted account event/sweep entry point. Complete accepted authority
/// supplies the effective freeze set; each probe reads only its target chunk.
pub(super) fn current_account_revocation_exposure(
    app: &Arc<HubApp>,
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
    captured: &hub_room::AcceptedRoomAccountAuthority,
) -> Result<Option<AccountRevocationExposure>, ScopedRoomError> {
    account_revocation_exposure_with_chunk(app, state, channel, captured, None)
}

pub(super) fn account_revocation_exposure_with_chunk(
    app: &Arc<HubApp>,
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
    captured: &hub_room::AcceptedRoomAccountAuthority,
    supplied: Option<(&KeyBundleHeader, &KeyBundleChunk, &[u8])>,
) -> Result<Option<AccountRevocationExposure>, ScopedRoomError> {
    if captured.room_id() != state.room_id() {
        return unavailable();
    }
    super::index::require_scope_permission_fresh(app.store(), state.room_id(), channel)?;
    let current = account_authority(app, state.room_id(), captured.account_id())?;
    if current.commitment() != captured.commitment() {
        return unavailable();
    }
    let fresh = governance::state(app, state.room_id())?;
    let Some(epoch) = current_sealing_epoch(&fresh, channel) else {
        return Ok(None);
    };
    let expected = current_sealing_epoch(state, channel);
    if expected.is_none_or(|expected| {
        expected.epoch_id != epoch.epoch_id || expected.operation_id != epoch.operation_id
    }) {
        return unavailable();
    }
    let Some((action, grantor)) = epoch_original(app, &fresh, epoch)? else {
        return unavailable();
    };
    if action.ext.key_bundle.is_none() {
        return Ok(None);
    }
    for device in &current.governance().reduction().devices {
        for generation in &device.generations {
            for freeze in &generation.freezes {
                let Some(original) = exact_account_freeze(
                    &current,
                    device.device_id,
                    generation.device_generation,
                    freeze,
                ) else {
                    return unavailable();
                };
                match recipient_in_bundle(
                    app,
                    &fresh,
                    epoch,
                    &action,
                    grantor,
                    current.account_id(),
                    device.device_id,
                    generation.device_generation,
                    supplied,
                )? {
                    Some(None) => {}
                    None => return unavailable(),
                    Some(Some(recipient_incarnation)) => {
                        // Re-resolve durable authority and signed current Root after
                        // the chunk read. The source commitment is the fence.
                        let latest = account_authority(app, state.room_id(), current.account_id())?;
                        let latest_state = governance::state(app, state.room_id())?;
                        let latest_epoch = current_sealing_epoch(&latest_state, channel);
                        if latest.commitment() != current.commitment()
                            || latest_epoch.is_none_or(|latest| {
                                latest.epoch_id != epoch.epoch_id
                                    || latest.operation_id != epoch.operation_id
                            })
                            || epoch_original(app, &latest_state, epoch)?.is_none()
                        {
                            return unavailable();
                        }
                        let proof = AccountRevocationExposure {
                            account: current.account_id(),
                            device: device.device_id,
                            generation: generation.device_generation,
                            original,
                            freeze: freeze.clone(),
                            authority_commitment: current.commitment().clone(),
                            epoch: epoch.epoch_id,
                            epoch_original: epoch.operation_id,
                            recipient_incarnation,
                        };
                        return Ok(Some(proof));
                    }
                }
            }
        }
    }
    // A targeted checked-negative may only describe the same source and
    // epoch; callers cannot memoize an absence across a concurrent revoke.
    let latest = account_authority(app, state.room_id(), current.account_id())?;
    let latest_state = governance::state(app, state.room_id())?;
    let latest_epoch = current_sealing_epoch(&latest_state, channel);
    if latest.commitment() != current.commitment()
        || latest_epoch.is_none_or(|latest| {
            latest.epoch_id != epoch.epoch_id || latest.operation_id != epoch.operation_id
        })
        || epoch_original(app, &latest_state, epoch)?.is_none()
    {
        return unavailable();
    }
    Ok(None)
}

fn confirm_current_account_exposure(
    app: &Arc<HubApp>,
    state: &GovernanceState,
    channel: hub_core::ids::RoomChannelId,
    epoch: &ScopedChannelKeyEpoch,
    proof: &AccountRevocationExposure,
) -> Result<bool, ScopedRoomError> {
    let authority = account_authority(app, state.room_id(), proof.account)?;
    let fresh = governance::state(app, state.room_id())?;
    let current = current_sealing_epoch(&fresh, channel);
    Ok(authority.commitment() == &proof.authority_commitment
        && exact_account_freeze(&authority, proof.device, proof.generation, &proof.freeze).as_ref()
            == Some(&proof.original)
        && current.is_some_and(|current| {
            current.epoch_id == epoch.epoch_id && current.operation_id == epoch.operation_id
        })
        && epoch_original(app, &fresh, epoch)?.is_some()
        && app
            .scoped_room_runtime
            .bundle_sources()
            .exposure(app, &fresh, epoch.epoch_id, epoch.operation_id)?
            .as_ref()
            == Some(proof))
}

fn account_authority(
    app: &Arc<HubApp>,
    room: RoomId,
    account: hub_core::ids::AccountId,
) -> Result<Arc<hub_room::AcceptedRoomAccountAuthority>, ScopedRoomError> {
    match app.scoped_rooms().resolve_authority(room, account) {
        Ok(authority) => Ok(authority),
        Err(
            ScopedRoomError::AuthorityUnavailable { .. }
            | ScopedRoomError::AccountAuthorityUnavailable,
        ) => unavailable(),
        Err(error) => Err(error),
    }
}
