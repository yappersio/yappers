use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    governance::RootGovernanceEnvelopeV1,
    ids::{DeviceId, GovernanceOpId, ManifestId},
    manifest::{ActiveDeviceEntryV1, DeviceManifestV1},
};
use hub_crypto::verify_governance_operation_crypto;

use crate::{GovernanceReduceError, ManifestError, reduce_governance};

pub const MAX_MANIFEST_GOVERNANCE_OPERATIONS: usize = 100_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestCatalog {
    manifests: BTreeMap<ManifestId, DeviceManifestV1>,
}

impl ManifestCatalog {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn validate_and_insert(
        &mut self,
        advertised: &DeviceManifestV1,
        governance: &[RootGovernanceEnvelopeV1],
    ) -> Result<(), ManifestCatalogError> {
        validate_advertised_manifest(advertised, governance)?;
        self.manifests
            .insert(advertised.manifest_id, advertised.clone());
        Ok(())
    }

    #[must_use]
    pub fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifestV1> {
        self.manifests.get(&manifest_id)
    }

    #[must_use]
    pub fn active_device(
        &self,
        manifest_id: ManifestId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Option<&ActiveDeviceEntryV1> {
        self.manifest(manifest_id)?
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == device_id && entry.device_generation == device_generation
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestCatalogError {
    #[error("governance input exceeds manifest catalog limit: {actual} > {limit}")]
    InputLimit { actual: usize, limit: usize },
    #[error("advertised manifest has invalid canonical integrity")]
    InvalidAdvertisedManifest,
    #[error("governance evidence is missing for {governance_op_id:?}")]
    MissingEvidence { governance_op_id: GovernanceOpId },
    #[error("governance evidence is invalid for {governance_op_id:?}")]
    InvalidEvidence { governance_op_id: GovernanceOpId },
    #[error("governance evidence was not semantically accepted: {governance_op_id:?}")]
    NonAcceptedEvidence { governance_op_id: GovernanceOpId },
    #[error("governance closure reduction failed")]
    Reduction(#[from] GovernanceReduceError),
    #[error("governance closure cannot derive a manifest: {0}")]
    Manifest(#[from] ManifestError),
    #[error("advertised manifest differs from manifest derived from its governance closure")]
    ManifestMismatch,
}

fn validate_advertised_manifest(
    advertised: &DeviceManifestV1,
    governance: &[RootGovernanceEnvelopeV1],
) -> Result<(), ManifestCatalogError> {
    if governance.len() > MAX_MANIFEST_GOVERNANCE_OPERATIONS {
        return Err(ManifestCatalogError::InputLimit {
            actual: governance.len(),
            limit: MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        });
    }
    advertised
        .validate_integrity()
        .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;

    let account_id = advertised.id_body.account_id;
    let mut grouped: BTreeMap<GovernanceOpId, Vec<&RootGovernanceEnvelopeV1>> = BTreeMap::new();
    for envelope in governance {
        grouped
            .entry(envelope.unsigned.governance_op_id)
            .or_default()
            .push(envelope);
    }

    let mut valid = BTreeMap::new();
    for (governance_op_id, candidates) in &grouped {
        if let Some(envelope) = candidates.iter().copied().find(|envelope| {
            envelope.unsigned.id_body.account_id == account_id
                && verify_governance_operation_crypto(account_id, envelope).is_ok()
        }) {
            valid.insert(*governance_op_id, envelope);
        }
    }

    let mut closure = BTreeSet::new();
    let mut pending = advertised.id_body.governance_heads.as_slice().to_vec();
    while let Some(governance_op_id) = pending.pop() {
        if !closure.insert(governance_op_id) {
            continue;
        }
        let Some(envelope) = valid.get(&governance_op_id) else {
            let error = if grouped.contains_key(&governance_op_id) {
                ManifestCatalogError::InvalidEvidence { governance_op_id }
            } else {
                ManifestCatalogError::MissingEvidence { governance_op_id }
            };
            return Err(error);
        };
        pending.extend(envelope.unsigned.id_body.parents.as_slice().iter().copied());
    }

    let closure_operations: Vec<_> = closure
        .iter()
        .map(|governance_op_id| (*valid[governance_op_id]).clone())
        .collect();
    let reduction = reduce_governance(account_id, &closure_operations)?;
    if let Some(rejected) = reduction.rejected.first() {
        return Err(ManifestCatalogError::NonAcceptedEvidence {
            governance_op_id: rejected.governance_op_id,
        });
    }
    if let Some(buffered) = reduction.buffered.first() {
        return Err(ManifestCatalogError::NonAcceptedEvidence {
            governance_op_id: buffered.governance_op_id,
        });
    }
    let derived = reduction.manifest?;
    if derived != *advertised {
        return Err(ManifestCatalogError::ManifestMismatch);
    }
    Ok(())
}
