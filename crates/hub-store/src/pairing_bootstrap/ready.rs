use hub_core::{
    codec::decode_canonical_body,
    governance::DeviceAuthorizedPayload,
    ids::{AccountId, AccountViewCheckpointId, CatalogId, DeviceId, ManifestId},
    pairing_bootstrap::PairingBootstrapBundle,
};
use redb::{ReadableTable, Table};

use crate::{StoreError, schema};

use super::{
    MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL, PairingBootstrapSnapshot, PairingBootstrapStage,
    PairingBootstrapStoreError, audit_table, bootstrap_snapshot_in_write,
    value::{decode_value, encode_value},
};

pub(super) const READY_STATE_BYTES: usize = 168;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PairingWriterSelector {
    pub(crate) account_id: AccountId,
    pub(crate) device_id: DeviceId,
    pub(crate) device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingReadyState {
    pub catalog_id: CatalogId,
    pub writer_manifest_id: ManifestId,
    pub checkpoint_id: AccountViewCheckpointId,
    pub writer_device_id: DeviceId,
    pub writer_device_generation: u32,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PairingTargetDevice {
    pub(crate) device_id: DeviceId,
    pub(crate) device_generation: u32,
}

pub(crate) fn enforce_writer_in_write(
    write: &redb::WriteTransaction,
    writer: PairingWriterSelector,
    manifest_id: ManifestId,
) -> Result<(), PairingBootstrapStoreError> {
    enforce_writer(write, writer, Some(manifest_id))
}

pub(crate) fn enforce_writer_selector_in_write(
    write: &redb::WriteTransaction,
    writer: PairingWriterSelector,
) -> Result<(), PairingBootstrapStoreError> {
    enforce_writer(write, writer, None)
}

fn enforce_writer(
    write: &redb::WriteTransaction,
    writer: PairingWriterSelector,
    manifest_id: Option<ManifestId>,
) -> Result<(), PairingBootstrapStoreError> {
    let table = write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    if let Some(value) = table
        .get(writer.account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
    {
        let bootstrap = decode_value(value.value(), writer.account_id)?;
        match bootstrap.stage {
            PairingBootstrapStage::CatchingUp => {
                return Err(PairingBootstrapStoreError::WriterCatchingUp);
            }
            PairingBootstrapStage::Ready => {
                let ready = bootstrap
                    .ready
                    .as_ref()
                    .ok_or(PairingBootstrapStoreError::Corrupt(
                        "ready pairing state is missing",
                    ))?;
                if ready.writer_device_id != writer.device_id
                    || ready.writer_device_generation != writer.device_generation
                    || manifest_id
                        .is_some_and(|manifest_id| manifest_id != ready.writer_manifest_id)
                {
                    return Err(PairingBootstrapStoreError::WriterUnauthorized);
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn mark_ready_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    ready: PairingReadyState,
) -> Result<(), PairingBootstrapStoreError> {
    let current = bootstrap_snapshot_in_write(write, account_id)?
        .ok_or(PairingBootstrapStoreError::InvalidBootstrap)?;
    validate_ready_state(&current.bundle, &ready)?;
    if current.stage == PairingBootstrapStage::Ready {
        return if current.ready == Some(ready) {
            Ok(())
        } else {
            Err(PairingBootstrapStoreError::ReadyConflict)
        };
    }
    let next = PairingBootstrapSnapshot {
        stage: PairingBootstrapStage::Ready,
        ready: Some(ready),
        bundle: current.bundle,
    };
    let encoded = encode_value(&next)?;
    let mut table = write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    replace_within_quota(&mut table, account_id, encoded.as_slice())?;
    Ok(())
}

fn replace_within_quota(
    table: &mut Table<'_, &[u8], &[u8]>,
    account_id: AccountId,
    encoded: &[u8],
) -> Result<(), PairingBootstrapStoreError> {
    let usage = audit_table(table)?;
    let previous_len = table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().len())
        .ok_or(PairingBootstrapStoreError::InvalidBootstrap)?;
    let next_bytes = usage
        .bytes
        .checked_sub(previous_len)
        .and_then(|bytes| bytes.checked_add(encoded.len()))
        .ok_or(PairingBootstrapStoreError::InstallQuotaExceeded)?;
    if next_bytes > MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL {
        return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
    }
    table
        .insert(account_id.as_bytes().as_slice(), encoded)
        .map_err(StoreError::from)?;
    Ok(())
}

pub(crate) fn target_device(
    snapshot: &PairingBootstrapSnapshot,
) -> Result<PairingTargetDevice, PairingBootstrapStoreError> {
    target_device_from_bundle(&snapshot.bundle)
}

fn target_device_from_bundle(
    bundle: &PairingBootstrapBundle,
) -> Result<PairingTargetDevice, PairingBootstrapStoreError> {
    let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        bundle
            .authorization_operation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    Ok(PairingTargetDevice {
        device_id: payload.device_id,
        device_generation: payload.device_generation,
    })
}

pub(super) fn validate_ready_state(
    bundle: &PairingBootstrapBundle,
    ready: &PairingReadyState,
) -> Result<(), PairingBootstrapStoreError> {
    let target = target_device_from_bundle(bundle)?;
    if ready.writer_device_id != target.device_id
        || ready.writer_device_generation != target.device_generation
        || ready.writer_device_generation == 0
        || ready.responder_device_generation == 0
        || ready.writer_device_id == ready.responder_device_id
            && ready.writer_device_generation == ready.responder_device_generation
    {
        return Err(PairingBootstrapStoreError::InvalidBootstrap);
    }
    Ok(())
}

pub(super) fn encode_ready_state(encoded: &mut Vec<u8>, ready: &PairingReadyState) {
    encoded.extend_from_slice(ready.catalog_id.as_bytes());
    encoded.extend_from_slice(ready.writer_manifest_id.as_bytes());
    encoded.extend_from_slice(ready.checkpoint_id.as_bytes());
    encoded.extend_from_slice(ready.writer_device_id.as_bytes());
    encoded.extend_from_slice(&ready.writer_device_generation.to_be_bytes());
    encoded.extend_from_slice(ready.responder_device_id.as_bytes());
    encoded.extend_from_slice(&ready.responder_device_generation.to_be_bytes());
}

pub(super) fn decode_ready_state(
    encoded: &[u8],
) -> Result<PairingReadyState, PairingBootstrapStoreError> {
    if encoded.len() != READY_STATE_BYTES {
        return Err(PairingBootstrapStoreError::Corrupt(
            "ready pairing state length is invalid",
        ));
    }
    Ok(PairingReadyState {
        catalog_id: CatalogId::from_bytes(encoded[0..32].try_into().expect("fixed catalog id")),
        writer_manifest_id: ManifestId::from_bytes(
            encoded[32..64].try_into().expect("fixed manifest id"),
        ),
        checkpoint_id: AccountViewCheckpointId::from_bytes(
            encoded[64..96].try_into().expect("fixed checkpoint id"),
        ),
        writer_device_id: DeviceId::from_bytes(
            encoded[96..128].try_into().expect("fixed writer device id"),
        ),
        writer_device_generation: u32::from_be_bytes(
            encoded[128..132]
                .try_into()
                .expect("fixed writer generation"),
        ),
        responder_device_id: DeviceId::from_bytes(
            encoded[132..164]
                .try_into()
                .expect("fixed responder device id"),
        ),
        responder_device_generation: u32::from_be_bytes(
            encoded[164..168]
                .try_into()
                .expect("fixed responder generation"),
        ),
    })
}
