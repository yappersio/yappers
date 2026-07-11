use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelopeV1,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId},
    manifest::{ActiveDeviceEntryV1, DeviceManifestCheckpointV1, DeviceManifestV1},
};
use hub_crypto::{verify_governance_operation_crypto, verify_manifest_checkpoint};

use crate::{GovernanceReduceError, ManifestError, reduce_governance};

pub const MAX_MANIFEST_GOVERNANCE_OPERATIONS: usize = 100_000;
pub const MAX_MANIFEST_GOVERNANCE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_TRUSTED_MANIFESTS: usize = 4_096;

#[derive(Clone, Copy)]
pub(crate) struct ManifestCatalogLimits {
    pub max_governance_operations: usize,
    pub max_governance_bytes: usize,
    pub max_trusted_manifests: usize,
}

impl ManifestCatalogLimits {
    const PRODUCTION: Self = Self {
        max_governance_operations: MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        max_governance_bytes: MAX_MANIFEST_GOVERNANCE_BYTES,
        max_trusted_manifests: MAX_TRUSTED_MANIFESTS,
    };
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestCatalog {
    manifests: BTreeMap<ManifestId, DeviceManifestV1>,
    governance: BTreeMap<GovernanceOpId, RootGovernanceEnvelopeV1>,
    governance_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedManifest {
    manifest: DeviceManifestV1,
}

impl ValidatedManifest {
    #[must_use]
    pub fn manifest(&self) -> &DeviceManifestV1 {
        &self.manifest
    }

    #[must_use]
    pub fn manifest_id(&self) -> ManifestId {
        self.manifest.manifest_id
    }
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
        self.validate_and_insert_inner(
            advertised,
            governance,
            None,
            ManifestCatalogLimits::PRODUCTION,
        )
    }

    pub fn validate_and_insert_with_checkpoint(
        &mut self,
        advertised: &DeviceManifestV1,
        governance: &[RootGovernanceEnvelopeV1],
        trusted_checkpoint: &DeviceManifestCheckpointV1,
    ) -> Result<(), ManifestCatalogError> {
        self.validate_and_insert_inner(
            advertised,
            governance,
            Some(trusted_checkpoint),
            ManifestCatalogLimits::PRODUCTION,
        )
    }

    #[must_use]
    pub fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifestV1> {
        self.manifests.get(&manifest_id)
    }

    #[must_use]
    pub fn validated_manifest(&self, manifest_id: ManifestId) -> Option<ValidatedManifest> {
        self.manifests
            .get(&manifest_id)
            .cloned()
            .map(|manifest| ValidatedManifest { manifest })
    }

    #[must_use]
    pub fn active_device(
        &self,
        account_id: AccountId,
        manifest_id: ManifestId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Option<&ActiveDeviceEntryV1> {
        let manifest = self.manifest(manifest_id)?;
        if manifest.id_body.account_id != account_id {
            return None;
        }
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == device_id && entry.device_generation == device_generation
            })
    }

    pub(crate) fn validate_and_insert_inner(
        &mut self,
        advertised: &DeviceManifestV1,
        governance: &[RootGovernanceEnvelopeV1],
        trusted_checkpoint: Option<&DeviceManifestCheckpointV1>,
        limits: ManifestCatalogLimits,
    ) -> Result<(), ManifestCatalogError> {
        let input_bytes = preflight_evidence_bytes(governance, 0, limits.max_governance_bytes)?;
        let anchor_evidence = trusted_checkpoint
            .map(|checkpoint| {
                self.checkpoint_evidence(
                    advertised.id_body.account_id,
                    checkpoint,
                    governance.len(),
                    input_bytes,
                    limits,
                )
            })
            .transpose()?
            .unwrap_or_default();
        let closure = validate_advertised_manifest(
            advertised,
            governance,
            &anchor_evidence,
            &self.governance,
            self.governance_bytes,
            limits,
        )?;

        let is_new_manifest = !self.manifests.contains_key(&advertised.manifest_id);
        if is_new_manifest && self.manifests.len() >= limits.max_trusted_manifests {
            return Err(ManifestCatalogError::ManifestQuotaExceeded {
                limit: limits.max_trusted_manifests,
            });
        }
        let new_operations: Vec<_> = closure
            .iter()
            .filter(|operation| {
                !self
                    .governance
                    .contains_key(&operation.unsigned.governance_op_id)
            })
            .collect();
        if self.governance.len() + new_operations.len() > limits.max_governance_operations {
            return Err(ManifestCatalogError::GovernanceQuotaExceeded {
                limit: limits.max_governance_operations,
            });
        }
        let added_bytes = new_operations
            .iter()
            .try_fold(0_usize, |total, operation| {
                let encoded = encode_canonical_body(*operation)
                    .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;
                total.checked_add(encoded.len()).ok_or(
                    ManifestCatalogError::EvidenceBytesExceeded {
                        limit: limits.max_governance_bytes,
                    },
                )
            })?;
        let governance_bytes = add_evidence_bytes(
            self.governance_bytes,
            added_bytes,
            limits.max_governance_bytes,
        )?;

        for operation in closure {
            self.governance
                .entry(operation.unsigned.governance_op_id)
                .or_insert(operation);
        }
        self.governance_bytes = governance_bytes;
        self.manifests
            .insert(advertised.manifest_id, advertised.clone());
        Ok(())
    }

    fn checkpoint_evidence<'a>(
        &'a self,
        account_id: AccountId,
        checkpoint: &DeviceManifestCheckpointV1,
        input_count: usize,
        input_bytes: usize,
        limits: ManifestCatalogLimits,
    ) -> Result<Vec<&'a RootGovernanceEnvelopeV1>, ManifestCatalogError> {
        verify_manifest_checkpoint(account_id, checkpoint)
            .map_err(|_| ManifestCatalogError::InvalidCheckpoint)?;
        let anchor = self
            .manifest(checkpoint.unsigned.manifest_id)
            .ok_or(ManifestCatalogError::UnknownCheckpoint)?;
        if anchor.id_body.account_id != account_id
            || checkpoint.unsigned.manifest_generation != anchor.id_body.generation
            || checkpoint.unsigned.governance_heads != anchor.id_body.governance_heads
        {
            return Err(ManifestCatalogError::CheckpointMismatch);
        }
        trusted_closure(
            &anchor.id_body.governance_heads,
            &self.governance,
            input_count,
            input_bytes,
            limits,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestCatalogError {
    #[error("governance input exceeds manifest catalog limit: {actual} > {limit}")]
    InputLimit { actual: usize, limit: usize },
    #[error("trusted manifest catalog exceeds {limit} entries")]
    ManifestQuotaExceeded { limit: usize },
    #[error("trusted governance catalog exceeds {limit} operations")]
    GovernanceQuotaExceeded { limit: usize },
    #[error("trusted governance catalog exceeds {limit} canonical bytes")]
    EvidenceBytesExceeded { limit: usize },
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
    #[error("manifest checkpoint signature or account is invalid")]
    InvalidCheckpoint,
    #[error("manifest checkpoint is not already trusted by this catalog")]
    UnknownCheckpoint,
    #[error("manifest checkpoint does not match its trusted manifest")]
    CheckpointMismatch,
}

fn validate_advertised_manifest(
    advertised: &DeviceManifestV1,
    governance: &[RootGovernanceEnvelopeV1],
    anchor_evidence: &[&RootGovernanceEnvelopeV1],
    trusted_governance: &BTreeMap<GovernanceOpId, RootGovernanceEnvelopeV1>,
    trusted_governance_bytes: usize,
    limits: ManifestCatalogLimits,
) -> Result<Vec<RootGovernanceEnvelopeV1>, ManifestCatalogError> {
    let evidence_count = governance.len().checked_add(anchor_evidence.len()).ok_or(
        ManifestCatalogError::InputLimit {
            actual: usize::MAX,
            limit: limits.max_governance_operations,
        },
    )?;
    if evidence_count > limits.max_governance_operations {
        return Err(ManifestCatalogError::InputLimit {
            actual: evidence_count,
            limit: limits.max_governance_operations,
        });
    }
    advertised
        .validate_integrity()
        .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;

    let account_id = advertised.id_body.account_id;
    let mut grouped: BTreeMap<GovernanceOpId, Vec<&RootGovernanceEnvelopeV1>> = BTreeMap::new();
    for envelope in governance.iter().chain(anchor_evidence.iter().copied()) {
        grouped
            .entry(envelope.unsigned.governance_op_id)
            .or_default()
            .push(envelope);
    }

    let mut closure = BTreeSet::new();
    let mut valid = BTreeMap::new();
    let mut new_operation_count = 0_usize;
    let mut catalog_bytes = trusted_governance_bytes;
    let mut pending = advertised.id_body.governance_heads.as_slice().to_vec();
    while let Some(governance_op_id) = pending.pop() {
        if !closure.insert(governance_op_id) {
            continue;
        }
        let Some(candidates) = grouped.get(&governance_op_id) else {
            return Err(ManifestCatalogError::MissingEvidence { governance_op_id });
        };
        let Some(envelope) = candidates.iter().copied().find(|envelope| {
            envelope.unsigned.id_body.account_id == account_id
                && verify_governance_operation_crypto(account_id, envelope).is_ok()
        }) else {
            let error = if grouped.contains_key(&governance_op_id) {
                ManifestCatalogError::InvalidEvidence { governance_op_id }
            } else {
                ManifestCatalogError::MissingEvidence { governance_op_id }
            };
            return Err(error);
        };
        if !trusted_governance.contains_key(&governance_op_id) {
            new_operation_count = new_operation_count.checked_add(1).ok_or(
                ManifestCatalogError::GovernanceQuotaExceeded {
                    limit: limits.max_governance_operations,
                },
            )?;
            if trusted_governance
                .len()
                .checked_add(new_operation_count)
                .ok_or(ManifestCatalogError::GovernanceQuotaExceeded {
                    limit: limits.max_governance_operations,
                })?
                > limits.max_governance_operations
            {
                return Err(ManifestCatalogError::GovernanceQuotaExceeded {
                    limit: limits.max_governance_operations,
                });
            }
            let encoded_len = encode_canonical_body(envelope)
                .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?
                .len();
            catalog_bytes =
                add_evidence_bytes(catalog_bytes, encoded_len, limits.max_governance_bytes)?;
        }
        valid.insert(governance_op_id, envelope);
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
    Ok(closure_operations)
}

fn trusted_closure<'a>(
    heads: &hub_core::governance::GovernanceRefsV1,
    governance: &'a BTreeMap<GovernanceOpId, RootGovernanceEnvelopeV1>,
    input_count: usize,
    input_bytes: usize,
    limits: ManifestCatalogLimits,
) -> Result<Vec<&'a RootGovernanceEnvelopeV1>, ManifestCatalogError> {
    let mut closure = BTreeSet::new();
    let mut evidence_count = input_count;
    let mut evidence_bytes = input_bytes;
    let mut pending = heads.as_slice().to_vec();
    while let Some(governance_op_id) = pending.pop() {
        if !closure.insert(governance_op_id) {
            continue;
        }
        let operation = governance
            .get(&governance_op_id)
            .ok_or(ManifestCatalogError::UnknownCheckpoint)?;
        evidence_count = evidence_count
            .checked_add(1)
            .ok_or(ManifestCatalogError::InputLimit {
                actual: usize::MAX,
                limit: limits.max_governance_operations,
            })?;
        if evidence_count > limits.max_governance_operations {
            return Err(ManifestCatalogError::InputLimit {
                actual: evidence_count,
                limit: limits.max_governance_operations,
            });
        }
        let encoded_len = encode_canonical_body(operation)
            .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?
            .len();
        evidence_bytes =
            add_evidence_bytes(evidence_bytes, encoded_len, limits.max_governance_bytes)?;
        pending.extend(
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .copied(),
        );
    }
    Ok(closure
        .into_iter()
        .map(|governance_op_id| &governance[&governance_op_id])
        .collect())
}

fn preflight_evidence_bytes(
    evidence: &[RootGovernanceEnvelopeV1],
    initial_bytes: usize,
    max_governance_bytes: usize,
) -> Result<usize, ManifestCatalogError> {
    evidence.iter().try_fold(initial_bytes, |total, operation| {
        let Ok(encoded) = encode_canonical_body(operation) else {
            // Invalid candidates have no canonical byte representation. Reachable
            // candidates keep their existing typed authority-validation error.
            return Ok(total);
        };
        add_evidence_bytes(total, encoded.len(), max_governance_bytes)
    })
}

fn add_evidence_bytes(
    current: usize,
    added: usize,
    max_governance_bytes: usize,
) -> Result<usize, ManifestCatalogError> {
    let total = current
        .checked_add(added)
        .ok_or(ManifestCatalogError::EvidenceBytesExceeded {
            limit: max_governance_bytes,
        })?;
    if total > max_governance_bytes {
        return Err(ManifestCatalogError::EvidenceBytesExceeded {
            limit: max_governance_bytes,
        });
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::{MAX_MANIFEST_GOVERNANCE_BYTES, ManifestCatalogError, add_evidence_bytes};

    #[test]
    fn evidence_byte_limit_accepts_boundary_and_rejects_boundary_plus_one() {
        assert_eq!(
            add_evidence_bytes(
                MAX_MANIFEST_GOVERNANCE_BYTES - 1,
                1,
                MAX_MANIFEST_GOVERNANCE_BYTES,
            ),
            Ok(MAX_MANIFEST_GOVERNANCE_BYTES)
        );
        assert_eq!(
            add_evidence_bytes(
                MAX_MANIFEST_GOVERNANCE_BYTES,
                1,
                MAX_MANIFEST_GOVERNANCE_BYTES,
            ),
            Err(ManifestCatalogError::EvidenceBytesExceeded {
                limit: MAX_MANIFEST_GOVERNANCE_BYTES,
            })
        );
    }
}
