use hub_core::{
    codec::decode_canonical_body,
    governance::DeviceAuthorizedPayload,
    ids::{AccountId, AccountViewCheckpointId, CatalogId, DeviceId, ManifestId},
    pairing_bootstrap::PairingBootstrapBundle,
};
use hub_viewbase::validate_complete_governance;
use redb::{ReadableTable, Table};

use crate::{StoreError, schema};

use super::{
    MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL, PairingBootstrapSnapshot, PairingBootstrapStage,
    PairingBootstrapStoreError, audit_table, bootstrap_snapshot_in_write,
    value::{decode_value, encode_value},
};

pub(super) const READY_STATE_BYTES: usize = 201;

const WRITER_ENABLED: u8 = 1;
const WRITER_DISABLED: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PairingWriterSelector {
    pub(crate) account_id: AccountId,
    pub(crate) device_id: DeviceId,
    pub(crate) device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingReadyState {
    pub catalog_id: CatalogId,
    pub ready_manifest_id: ManifestId,
    pub writer_authority: PairingWriterAuthority,
    pub checkpoint_id: AccountViewCheckpointId,
    pub writer_device_id: DeviceId,
    pub writer_device_generation: u32,
    pub responder_device_id: DeviceId,
    pub responder_device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingWriterAuthority {
    Enabled(ManifestId),
    Disabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingWriterManifestOutcome {
    NotManaged,
    Advanced,
    AlreadyCurrent,
    Disabled,
    AlreadyDisabled,
}

impl PairingWriterAuthority {
    #[must_use]
    pub const fn manifest_id(self) -> Option<ManifestId> {
        match self {
            Self::Enabled(manifest_id) => Some(manifest_id),
            Self::Disabled => None,
        }
    }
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
            PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable => {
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
                    || !matches!(
                        ready.writer_authority,
                        PairingWriterAuthority::Enabled(expected)
                            if manifest_id.is_none_or(|manifest_id| manifest_id == expected)
                                && current_manifest_id_in_write(write, writer.account_id)? == expected
                    )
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

pub(crate) fn advance_writer_manifest_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    expected_manifest_id: ManifestId,
    target_manifest: &hub_core::manifest::DeviceManifest,
) -> Result<PairingWriterManifestOutcome, PairingBootstrapStoreError> {
    let Some(current) = bootstrap_snapshot_in_write(write, account_id)? else {
        return Ok(PairingWriterManifestOutcome::NotManaged);
    };
    let mut ready = current
        .ready
        .ok_or(PairingBootstrapStoreError::WriterCatchingUp)?;
    if current.stage != PairingBootstrapStage::Ready
        || target_manifest.id_body.account_id != account_id
    {
        return Err(PairingBootstrapStoreError::WriterUnauthorized);
    }
    let original = current
        .bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == ready.writer_device_id
                && entry.device_generation == ready.writer_device_generation
        })
        .ok_or(PairingBootstrapStoreError::WriterUnauthorized)?;
    let target = target_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == ready.writer_device_id
                && entry.device_generation == ready.writer_device_generation
        });
    let (next_authority, outcome) = match (ready.writer_authority, target) {
        (PairingWriterAuthority::Disabled, None) => {
            return Ok(PairingWriterManifestOutcome::AlreadyDisabled);
        }
        (PairingWriterAuthority::Disabled, Some(_)) => {
            return Err(PairingBootstrapStoreError::WriterUnauthorized);
        }
        (PairingWriterAuthority::Enabled(current), None) if current == expected_manifest_id => (
            PairingWriterAuthority::Disabled,
            PairingWriterManifestOutcome::Disabled,
        ),
        (PairingWriterAuthority::Enabled(current), Some(target)) => {
            if original.signing_public_key != target.signing_public_key
                || original.encryption_public_key != target.encryption_public_key
            {
                return Err(PairingBootstrapStoreError::WriterUnauthorized);
            }
            if current == target_manifest.manifest_id {
                return Ok(PairingWriterManifestOutcome::AlreadyCurrent);
            }
            if current != expected_manifest_id {
                return Err(PairingBootstrapStoreError::WriterUnauthorized);
            }
            (
                PairingWriterAuthority::Enabled(target_manifest.manifest_id),
                PairingWriterManifestOutcome::Advanced,
            )
        }
        _ => return Err(PairingBootstrapStoreError::WriterUnauthorized),
    };

    ready.writer_authority = next_authority;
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
    Ok(outcome)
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
        || ready.ready_manifest_id != bundle.manifest.manifest_id
        || ready.writer_device_generation == 0
        || ready.responder_device_generation == 0
        || all_zero(ready.catalog_id.as_bytes())
        || all_zero(ready.ready_manifest_id.as_bytes())
        || ready
            .writer_authority
            .manifest_id()
            .is_some_and(|manifest_id| all_zero(manifest_id.as_bytes()))
        || all_zero(ready.checkpoint_id.as_bytes())
        || all_zero(ready.writer_device_id.as_bytes())
        || all_zero(ready.responder_device_id.as_bytes())
        || ready.writer_device_id == ready.responder_device_id
            && ready.writer_device_generation == ready.responder_device_generation
    {
        return Err(PairingBootstrapStoreError::InvalidBootstrap);
    }
    Ok(())
}

pub(super) fn encode_ready_state(encoded: &mut Vec<u8>, ready: &PairingReadyState) {
    encoded.extend_from_slice(ready.catalog_id.as_bytes());
    encoded.extend_from_slice(ready.ready_manifest_id.as_bytes());
    match ready.writer_authority {
        PairingWriterAuthority::Enabled(manifest_id) => {
            encoded.push(WRITER_ENABLED);
            encoded.extend_from_slice(manifest_id.as_bytes());
        }
        PairingWriterAuthority::Disabled => {
            encoded.push(WRITER_DISABLED);
            encoded.extend_from_slice(&[0; ManifestId::BYTE_LEN]);
        }
    }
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
        ready_manifest_id: ManifestId::from_bytes(
            encoded[32..64].try_into().expect("fixed manifest id"),
        ),
        writer_authority: decode_writer_authority(encoded[64], &encoded[65..97])?,
        checkpoint_id: AccountViewCheckpointId::from_bytes(
            encoded[97..129].try_into().expect("fixed checkpoint id"),
        ),
        writer_device_id: DeviceId::from_bytes(
            encoded[129..161]
                .try_into()
                .expect("fixed writer device id"),
        ),
        writer_device_generation: u32::from_be_bytes(
            encoded[161..165]
                .try_into()
                .expect("fixed writer generation"),
        ),
        responder_device_id: DeviceId::from_bytes(
            encoded[165..197]
                .try_into()
                .expect("fixed responder device id"),
        ),
        responder_device_generation: u32::from_be_bytes(
            encoded[197..201]
                .try_into()
                .expect("fixed responder generation"),
        ),
    })
}

fn decode_writer_authority(
    tag: u8,
    encoded_manifest_id: &[u8],
) -> Result<PairingWriterAuthority, PairingBootstrapStoreError> {
    let manifest_bytes: [u8; ManifestId::BYTE_LEN] = encoded_manifest_id
        .try_into()
        .expect("fixed writer manifest id");
    match tag {
        WRITER_ENABLED if !all_zero(&manifest_bytes) => Ok(PairingWriterAuthority::Enabled(
            ManifestId::from_bytes(manifest_bytes),
        )),
        WRITER_DISABLED if all_zero(&manifest_bytes) => Ok(PairingWriterAuthority::Disabled),
        _ => Err(PairingBootstrapStoreError::Corrupt(
            "ready writer authority encoding is invalid",
        )),
    }
}

fn current_manifest_id_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<ManifestId, PairingBootstrapStoreError> {
    let governance = crate::governance::snapshot_in_write(write, account_id)?;
    Ok(
        validate_complete_governance(account_id, &governance.operations)?
            .authority_snapshot()?
            .manifest()
            .manifest_id,
    )
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_encoding_keeps_historical_and_writer_manifests_distinct() {
        let ready = PairingReadyState {
            catalog_id: CatalogId::from_bytes([1; 32]),
            ready_manifest_id: ManifestId::from_bytes([2; 32]),
            writer_authority: PairingWriterAuthority::Enabled(ManifestId::from_bytes([3; 32])),
            checkpoint_id: AccountViewCheckpointId::from_bytes([4; 32]),
            writer_device_id: DeviceId::from_bytes([5; 32]),
            writer_device_generation: 6,
            responder_device_id: DeviceId::from_bytes([7; 32]),
            responder_device_generation: 8,
        };
        let mut encoded = Vec::new();
        encode_ready_state(&mut encoded, &ready);
        assert_eq!(encoded.len(), READY_STATE_BYTES);
        assert_eq!(&encoded[32..64], ready.ready_manifest_id.as_bytes());
        assert_eq!(encoded[64], WRITER_ENABLED);
        assert_eq!(
            &encoded[65..97],
            ready.writer_authority.manifest_id().unwrap().as_bytes()
        );
        assert_eq!(&encoded[97..129], ready.checkpoint_id.as_bytes());
        assert_eq!(&encoded[129..161], ready.writer_device_id.as_bytes());
        assert_eq!(&encoded[161..165], &6_u32.to_be_bytes());
        assert_eq!(&encoded[165..197], ready.responder_device_id.as_bytes());
        assert_eq!(&encoded[197..201], &8_u32.to_be_bytes());
        assert_eq!(decode_ready_state(&encoded).unwrap(), ready);
        assert!(decode_ready_state(&encoded[..168]).is_err());

        let mut disabled = ready;
        disabled.writer_authority = PairingWriterAuthority::Disabled;
        let mut encoded_disabled = Vec::new();
        encode_ready_state(&mut encoded_disabled, &disabled);
        assert_eq!(encoded_disabled[64], WRITER_DISABLED);
        assert!(encoded_disabled[65..97].iter().all(|byte| *byte == 0));
        assert_eq!(decode_ready_state(&encoded_disabled).unwrap(), disabled);

        encoded_disabled[65] = 1;
        assert!(decode_ready_state(&encoded_disabled).is_err());
    }
}
