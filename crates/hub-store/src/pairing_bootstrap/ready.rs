use hub_core::{
    codec::decode_canonical_body,
    governance::DeviceAuthorizedPayload,
    ids::{AccountId, AccountViewCheckpointId, CatalogId, DeviceId, ManifestId},
    manifest::DeviceManifest,
    pairing_bootstrap::PairingBootstrapBundle,
};
use hub_viewbase::validate_complete_governance;

use crate::{StoreError, schema};

use super::{
    PairingBootstrapSnapshot, PairingBootstrapStage, PairingBootstrapStoreError, state,
    value::{decode_value, encode_value},
};

pub(super) const READY_STATE_BYTES: usize = 201;

const WRITER_ENABLED: u8 = 1;
const WRITER_DISABLED: u8 = 2;
const PREPARED_WRITER_MANIFEST_DIGEST_DOMAIN: &str =
    "hub.prepared-pairing-writer-manifest-transition.v1";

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

#[derive(Clone, Debug)]
pub(crate) struct PreparedWriterManifestTransition {
    account_id: AccountId,
    expected_manifest_id: ManifestId,
    target_manifest_id: ManifestId,
    mutation: state::PreparedBootstrapMutation,
    proposed_row: Option<Vec<u8>>,
    outcome: PairingWriterManifestOutcome,
    digest: [u8; 32],
    _seal: WriterManifestTransitionSeal,
}

#[derive(Clone, Debug)]
struct WriterManifestTransitionSeal;

pub(crate) struct CheckedWriterManifestTransition<'prepared, 'write> {
    prepared: &'prepared PreparedWriterManifestTransition,
    mutation: state::CheckedBootstrapMutation<'prepared, 'write>,
    _seal: WriterManifestTransitionSeal,
}

impl PreparedWriterManifestTransition {
    pub(crate) const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(crate) const fn target_manifest_id(&self) -> ManifestId {
        self.target_manifest_id
    }

    #[cfg(test)]
    pub(crate) const fn outcome(&self) -> PairingWriterManifestOutcome {
        self.outcome
    }

    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }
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

pub(crate) fn enforce_writer_selector_in_read(
    read: &redb::ReadTransaction,
    writer: PairingWriterSelector,
) -> Result<(), PairingBootstrapStoreError> {
    let bootstrap = super::bootstrap_snapshot_in_read(read, writer.account_id)?;
    enforce_writer_state(bootstrap.as_ref(), writer, None, || {
        let governance = crate::governance::snapshot_in_read(read, writer.account_id)?;
        current_manifest_id(writer.account_id, &governance.operations)
    })
}

fn enforce_writer(
    write: &redb::WriteTransaction,
    writer: PairingWriterSelector,
    manifest_id: Option<ManifestId>,
) -> Result<(), PairingBootstrapStoreError> {
    let bootstrap = super::bootstrap_snapshot_in_write(write, writer.account_id)?;
    enforce_writer_state(bootstrap.as_ref(), writer, manifest_id, || {
        current_manifest_id_in_write(write, writer.account_id)
    })
}

fn enforce_writer_state(
    bootstrap: Option<&PairingBootstrapSnapshot>,
    writer: PairingWriterSelector,
    manifest_id: Option<ManifestId>,
    current_manifest: impl FnOnce() -> Result<ManifestId, PairingBootstrapStoreError>,
) -> Result<(), PairingBootstrapStoreError> {
    if let Some(bootstrap) = bootstrap {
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
                                && current_manifest()? == expected
                    )
                {
                    return Err(PairingBootstrapStoreError::WriterUnauthorized);
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare_writer_manifest_transition_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    expected_manifest_id: ManifestId,
    target_manifest: &DeviceManifest,
) -> Result<PreparedWriterManifestTransition, PairingBootstrapStoreError> {
    let expected_row = raw_row_in_read(read, account_id)?;
    let decision = prepare_writer_manifest_decision(
        account_id,
        expected_manifest_id,
        target_manifest,
        expected_row.as_deref(),
    )?;
    seal_writer_manifest_transition(
        read,
        account_id,
        expected_manifest_id,
        target_manifest.manifest_id,
        expected_row,
        decision,
    )
}

/// Prepare the local ready writer's move to the manifest a local governance commit makes
/// current (SW-27). Only a ready row derives its expected manifest from durable governance;
/// a row still catching up is pinned unchanged and gains writer authority when it turns ready.
pub(crate) fn prepare_governance_writer_manifest_transition_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
) -> Result<PreparedWriterManifestTransition, PairingBootstrapStoreError> {
    let account_id = target_manifest.id_body.account_id;
    let expected_row = raw_row_in_read(read, account_id)?;
    let ready = match expected_row.as_deref() {
        Some(row) => decode_value(row, account_id)?.stage == PairingBootstrapStage::Ready,
        None => false,
    };
    let (expected_manifest_id, decision) = if ready {
        let governance = crate::governance::snapshot_in_read(read, account_id)?;
        let expected_manifest_id = current_manifest_id(account_id, &governance.operations)?;
        let decision = prepare_writer_manifest_decision(
            account_id,
            expected_manifest_id,
            target_manifest,
            expected_row.as_deref(),
        )?;
        (expected_manifest_id, decision)
    } else {
        (
            target_manifest.manifest_id,
            WriterManifestDecision {
                proposed_row: None,
                outcome: PairingWriterManifestOutcome::NotManaged,
            },
        )
    };
    seal_writer_manifest_transition(
        read,
        account_id,
        expected_manifest_id,
        target_manifest.manifest_id,
        expected_row,
        decision,
    )
}

fn seal_writer_manifest_transition(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    expected_manifest_id: ManifestId,
    target_manifest_id: ManifestId,
    expected_row: Option<Vec<u8>>,
    decision: WriterManifestDecision,
) -> Result<PreparedWriterManifestTransition, PairingBootstrapStoreError> {
    let mutation = state::prepare_mutation_in_read(
        read,
        account_id,
        decision.proposed_row.clone().or(expected_row),
    )?;
    let mut prepared = PreparedWriterManifestTransition {
        account_id,
        expected_manifest_id,
        target_manifest_id,
        mutation,
        proposed_row: decision.proposed_row,
        outcome: decision.outcome,
        digest: [0; 32],
        _seal: WriterManifestTransitionSeal,
    };
    prepared.digest = derive_writer_manifest_transition_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn check_prepared_writer_manifest_transition_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedWriterManifestTransition,
) -> Result<CheckedWriterManifestTransition<'prepared, 'write>, PairingBootstrapStoreError> {
    if derive_writer_manifest_transition_digest(prepared) != prepared.digest
        || prepared
            .proposed_row
            .as_deref()
            .is_some_and(|row| prepared.mutation.proposed_row() != Some(row))
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "prepared pairing writer manifest transition is invalid",
        ));
    }
    let mutation = state::check_prepared_in_write(write, &prepared.mutation)?;
    Ok(CheckedWriterManifestTransition {
        prepared,
        mutation,
        _seal: WriterManifestTransitionSeal,
    })
}

pub(crate) fn apply_checked_writer_manifest_transition_in_write(
    checked: CheckedWriterManifestTransition<'_, '_>,
) -> Result<PairingWriterManifestOutcome, PairingBootstrapStoreError> {
    let CheckedWriterManifestTransition {
        prepared,
        mutation,
        _seal: _,
    } = checked;
    if prepared.proposed_row.is_some() {
        state::apply_checked_in_write(mutation)?;
    }
    Ok(prepared.outcome)
}

struct WriterManifestDecision {
    proposed_row: Option<Vec<u8>>,
    outcome: PairingWriterManifestOutcome,
}

fn prepare_writer_manifest_decision(
    account_id: AccountId,
    expected_manifest_id: ManifestId,
    target_manifest: &DeviceManifest,
    expected_row: Option<&[u8]>,
) -> Result<WriterManifestDecision, PairingBootstrapStoreError> {
    let Some(expected_row) = expected_row else {
        return Ok(WriterManifestDecision {
            proposed_row: None,
            outcome: PairingWriterManifestOutcome::NotManaged,
        });
    };
    let current = decode_value(expected_row, account_id)?;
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
        .authorized_target()
        .map_err(|_| PairingBootstrapStoreError::WriterUnauthorized)?;
    if original.device_id != ready.writer_device_id
        || original.device_generation != ready.writer_device_generation
    {
        return Err(PairingBootstrapStoreError::WriterUnauthorized);
    }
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
            return Ok(WriterManifestDecision {
                proposed_row: None,
                outcome: PairingWriterManifestOutcome::AlreadyDisabled,
            });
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
                return Ok(WriterManifestDecision {
                    proposed_row: None,
                    outcome: PairingWriterManifestOutcome::AlreadyCurrent,
                });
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
    Ok(WriterManifestDecision {
        proposed_row: Some(encode_value(&next)?),
        outcome,
    })
}

fn raw_row_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<Vec<u8>>, PairingBootstrapStoreError> {
    let table = read
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    let value = table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?;
    Ok(value.map(|value| value.value().to_vec()))
}

fn derive_writer_manifest_transition_digest(
    prepared: &PreparedWriterManifestTransition,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hash_digest_part(
        &mut hasher,
        PREPARED_WRITER_MANIFEST_DIGEST_DOMAIN.as_bytes(),
    );
    hash_digest_part(&mut hasher, prepared.account_id.as_bytes());
    hash_digest_part(&mut hasher, prepared.expected_manifest_id.as_bytes());
    hash_digest_part(&mut hasher, prepared.target_manifest_id.as_bytes());
    hash_digest_part(&mut hasher, &prepared.mutation.digest());
    hash_digest_part(
        &mut hasher,
        &[writer_manifest_outcome_tag(prepared.outcome)],
    );
    match prepared.proposed_row.as_deref() {
        Some(row) => {
            hash_digest_part(&mut hasher, &[1]);
            hash_digest_part(&mut hasher, row);
        }
        None => hash_digest_part(&mut hasher, &[0]),
    }
    *hasher.finalize().as_bytes()
}

fn writer_manifest_outcome_tag(outcome: PairingWriterManifestOutcome) -> u8 {
    match outcome {
        PairingWriterManifestOutcome::NotManaged => 1,
        PairingWriterManifestOutcome::Advanced => 2,
        PairingWriterManifestOutcome::AlreadyCurrent => 3,
        PairingWriterManifestOutcome::Disabled => 4,
        PairingWriterManifestOutcome::AlreadyDisabled => 5,
    }
}

fn hash_digest_part(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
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
    current_manifest_id(account_id, &governance.operations)
}

fn current_manifest_id(
    account_id: AccountId,
    operations: &[hub_core::governance::GovernanceEnvelope],
) -> Result<ManifestId, PairingBootstrapStoreError> {
    Ok(validate_complete_governance(account_id, operations)?
        .authority_snapshot()?
        .manifest()
        .manifest_id)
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

#[cfg(test)]
#[path = "ready/tests.rs"]
mod prepared_transition_tests;
