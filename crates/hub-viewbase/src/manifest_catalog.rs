use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId},
    manifest::{ActiveDeviceEntry, DeviceManifest, DeviceManifestCheckpoint},
    manifest_authority_closure::{ManifestAuthorityClosure, ManifestAuthorityClosureSource},
};
use hub_crypto::{verify_governance_operation_crypto, verify_manifest_checkpoint};

use crate::{
    GovernanceReduceError, ManifestError,
    governance::{
        CompleteGovernance, complete_governance_envelope_digest, reduce_trusted_governance,
    },
    reduce_governance,
};

/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_MANIFEST_GOVERNANCE_OPERATIONS: usize =
    hub_core::limits::GOVERNANCE_OPERATIONS_CEILING;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_MANIFEST_GOVERNANCE_BYTES: usize = hub_core::limits::GOVERNANCE_BYTES_CEILING;
/// Bound class: reachability ceiling. A catalog holds at most one manifest per accepted
/// governance state of one account, plus its current one, and governance never exceeds
/// [`hub_core::limits::GOVERNANCE_OPERATIONS_CEILING`] operations.
///
/// bound: history-pending:gov-checkpoint -- L5: one trusted manifest per accepted governance
/// state, kept for life (bounded only by the L6 ceiling); the governance checkpoint lane
/// removes it.
pub const MAX_TRUSTED_MANIFESTS: usize = hub_core::limits::GOVERNANCE_OPERATIONS_CEILING + 1;
/// Bound class: per-exchange work bound. The most earlier manifests one Space account authority
/// carries (ADR 0055 S37d); an exchange past it carries the newest. Nothing stored depends on it.
///
/// bound: object -- the earlier manifests one exchange carries; past it the newest are carried.
pub const MAX_ROOM_AUTHORITY_HISTORICAL_MANIFESTS: usize = 4_095;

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
    manifests: BTreeMap<ManifestId, DeviceManifest>,
    governance: Arc<BTreeMap<GovernanceOpId, GovernanceEnvelope>>,
    governance_bytes: usize,
}

/// Cached authority boundary for historical manifests under one trusted current manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedManifestAnchor {
    account_id: AccountId,
    manifest_id: ManifestId,
    manifest: Arc<DeviceManifest>,
    closure_ids: Arc<BTreeSet<GovernanceOpId>>,
}

/// Exact historical manifest and ancestor closure validated under one current anchor.
#[derive(Clone, Debug)]
pub struct TrustedHistoricalManifest {
    manifest: Arc<DeviceManifest>,
    anchor_manifest_id: ManifestId,
    closure: Arc<HistoricalClosureSource>,
    closure_source: ManifestAuthorityClosureSource,
}

#[derive(Debug)]
struct HistoricalClosureSource {
    governance: Arc<BTreeMap<GovernanceOpId, GovernanceEnvelope>>,
    operation_ids: Arc<[GovernanceOpId]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedManifest {
    manifest: DeviceManifest,
}

impl TrustedManifestAnchor {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

impl TrustedHistoricalManifest {
    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }

    #[must_use]
    pub const fn anchor_manifest_id(&self) -> ManifestId {
        self.anchor_manifest_id
    }

    #[must_use]
    pub fn operation_ids(&self) -> &[GovernanceOpId] {
        &self.closure.operation_ids
    }

    #[must_use]
    pub fn operations(
        &self,
    ) -> impl DoubleEndedIterator<Item = &GovernanceEnvelope> + ExactSizeIterator {
        self.closure_source.iter()
    }

    #[must_use]
    pub const fn closure_source(&self) -> &ManifestAuthorityClosureSource {
        &self.closure_source
    }
}

impl ManifestAuthorityClosure for HistoricalClosureSource {
    fn len(&self) -> usize {
        self.operation_ids.len()
    }

    fn envelope(&self, index: usize) -> Option<&GovernanceEnvelope> {
        self.operation_ids
            .get(index)
            .and_then(|operation_id| self.governance.get(operation_id))
    }
}

/// M-07: the catalogue's validation settled this manifest.
impl hub_crypto::GovernanceValidatedManifest for ValidatedManifest {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

/// M-07: a trusted anchor is a manifest the catalogue already validated.
impl hub_crypto::GovernanceValidatedManifest for TrustedManifestAnchor {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

/// M-07: a historical manifest validated against its trusted anchor's closure.
impl hub_crypto::GovernanceValidatedManifest for TrustedHistoricalManifest {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

impl ValidatedManifest {
    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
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
        advertised: &DeviceManifest,
        governance: &[GovernanceEnvelope],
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
        advertised: &DeviceManifest,
        governance: &[GovernanceEnvelope],
        trusted_checkpoint: &DeviceManifestCheckpoint,
    ) -> Result<(), ManifestCatalogError> {
        self.validate_and_insert_inner(
            advertised,
            governance,
            Some(trusted_checkpoint),
            ManifestCatalogLimits::PRODUCTION,
        )
    }

    /// Seeds an empty catalog from a crypto-validated complete governance reduction.
    pub fn seed_from_complete_governance(
        &mut self,
        current: &DeviceManifest,
        operations: &[GovernanceEnvelope],
        complete: &CompleteGovernance,
    ) -> Result<(), ManifestCatalogError> {
        self.seed_from_complete_governance_inner(
            current,
            operations,
            complete,
            ManifestCatalogLimits::PRODUCTION,
        )
    }

    /// Validates and inserts a manifest from an explicit trusted anchor's ancestor closure.
    pub fn validate_and_insert_from_trusted_anchor(
        &mut self,
        advertised: &DeviceManifest,
        anchor_manifest_id: ManifestId,
    ) -> Result<(), ManifestCatalogError> {
        let anchor = self.trusted_manifest_anchor(anchor_manifest_id)?;
        self.validate_and_insert_from_trusted_anchor_token(advertised, &anchor)
    }

    /// Builds a reusable authority boundary for historical manifest validation.
    pub fn trusted_manifest_anchor(
        &self,
        manifest_id: ManifestId,
    ) -> Result<TrustedManifestAnchor, ManifestCatalogError> {
        let anchor = self
            .manifest(manifest_id)
            .ok_or(ManifestCatalogError::UnknownTrustedAnchor)?;
        let closure = trusted_manifest_closure(
            anchor.id_body.account_id,
            &anchor.id_body.governance_heads,
            &self.governance,
            None,
            ManifestCatalogLimits::PRODUCTION,
        )?;
        Ok(TrustedManifestAnchor {
            account_id: anchor.id_body.account_id,
            manifest_id,
            manifest: Arc::new(anchor.clone()),
            closure_ids: Arc::new(
                closure
                    .into_iter()
                    .map(|operation| operation.unsigned.governance_op_id)
                    .collect(),
            ),
        })
    }

    /// Validates a historical manifest from a previously created trusted anchor.
    pub fn validate_and_insert_from_trusted_anchor_token(
        &mut self,
        advertised: &DeviceManifest,
        anchor: &TrustedManifestAnchor,
    ) -> Result<(), ManifestCatalogError> {
        let mut validation_work = 0;
        self.validate_and_insert_from_trusted_anchor_token_with_work(
            advertised,
            anchor,
            &mut validation_work,
            MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        )
    }

    /// Inserts manifests this device's store already holds as trusted, each validated against
    /// governance when it was stored. A manifest is a pure function of the governance under its
    /// heads, and governance operations are never removed, so a manifest once validated stays
    /// valid for as long as its heads lie in the anchor's closure: that membership is all this
    /// checks, at a cost linear in the heads. Re-deriving every stored manifest from its whole
    /// ancestor closure summed `1 + 2 + ... + n` operations over an account's `n` pairings and
    /// exhausted the validation work budget after a few hundred of them (never-brick L5): the
    /// account's own view stopped building. Untrusted manifests (a peer's advertisement, an
    /// imported backup) still take [`Self::validate_and_insert_from_trusted_anchor_batch`].
    pub fn insert_store_trusted_batch<'a>(
        &mut self,
        stored: impl IntoIterator<Item = &'a DeviceManifest>,
        anchor: &TrustedManifestAnchor,
    ) -> Result<(), ManifestCatalogError> {
        let trusted_anchor = self
            .manifest(anchor.manifest_id)
            .ok_or(ManifestCatalogError::UnknownTrustedAnchor)?;
        if trusted_anchor.id_body.account_id != anchor.account_id {
            return Err(ManifestCatalogError::AnchorAccountMismatch);
        }
        let anchor_generation = trusted_anchor.id_body.generation;
        // Every device authority a stored manifest lists must be one an authorization in the
        // anchor's closure granted, exactly: one pass over that closure, then a lookup per entry.
        let mut authorized = BTreeMap::new();
        for governance_op_id in anchor.closure_ids.iter() {
            let Some(operation) = self.governance.get(governance_op_id) else {
                continue;
            };
            let body = &operation.unsigned.id_body;
            // A held AUTHORIZE wins over a checkpoint's statement of the same generation.
            let mut grant = |payload: hub_core::governance::DeviceAuthorizedPayload, held: bool| {
                let key = (payload.device_id, payload.device_generation);
                let value = (
                    payload.signing_public_key,
                    payload.encryption_public_key,
                    payload.iroh_endpoint_id,
                );
                if held {
                    authorized.insert(key, value);
                } else {
                    authorized.entry(key).or_insert(value);
                }
            };
            match body.action_kind {
                hub_core::wire::GovernanceActionKind::AUTHORIZE => {
                    if let Ok(payload) = hub_core::codec::decode_canonical_body::<
                        hub_core::governance::DeviceAuthorizedPayload,
                    >(body.action_payload.as_slice())
                    {
                        grant(payload, true);
                    }
                }
                // A pruned governance no longer holds the authorizations below its base: the
                // checkpoint states each generation's selected authorization payload, exactly as
                // the reduction reads it (option C), so a manifest at or above the base listing
                // such a device is checked against that.
                hub_core::wire::GovernanceActionKind::CHECKPOINT => {
                    let Ok(checkpoint) = hub_core::codec::decode_canonical_body::<
                        hub_core::governance::GovernanceCheckpointPayload,
                    >(body.action_payload.as_slice()) else {
                        continue;
                    };
                    for device in checkpoint.devices.as_slice() {
                        for generation in device.generations.as_slice() {
                            if let Some(payload) =
                                generation.authorization.as_ref().and_then(|bytes| {
                                    hub_core::codec::decode_canonical_body::<
                                        hub_core::governance::DeviceAuthorizedPayload,
                                    >(bytes.as_slice())
                                    .ok()
                                })
                                && payload.device_id == device.device_id
                            {
                                grant(payload, false);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // A governance pruned below its base checkpoint no longer holds the heads of a manifest
        // from before it. Such a manifest is below the base: a record naming it is judged
        // against the checkpoint (Blocker 2, option C), never through this catalog, so it is
        // left out. A head this governance never pruned and does not hold still refuses.
        let pruned = self.governance.values().any(|operation| {
            let body = &operation.unsigned.id_body;
            body.action_kind == hub_core::wire::GovernanceActionKind::CHECKPOINT
                && body
                    .parents
                    .as_slice()
                    .iter()
                    .all(|parent| !self.governance.contains_key(parent))
        });
        let mut candidate = BTreeMap::new();
        for manifest in stored {
            manifest
                .validate_integrity()
                .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;
            if manifest.id_body.account_id != anchor.account_id {
                return Err(ManifestCatalogError::AnchorAccountMismatch);
            }
            if pruned
                && manifest
                    .id_body
                    .governance_heads
                    .as_slice()
                    .iter()
                    .any(|head| !self.governance.contains_key(head))
            {
                continue;
            }
            for governance_op_id in manifest.id_body.governance_heads.as_slice() {
                if !anchor.closure_ids.contains(governance_op_id) {
                    return Err(ManifestCatalogError::EvidenceOutsideAnchor {
                        governance_op_id: *governance_op_id,
                    });
                }
            }
            if manifest.id_body.generation > anchor_generation {
                return Err(ManifestCatalogError::ManifestMismatch);
            }
            for entry in manifest.id_body.active_devices.as_slice() {
                if authorized.get(&(entry.device_id, entry.device_generation))
                    != Some(&(
                        entry.signing_public_key,
                        entry.encryption_public_key,
                        entry.iroh_endpoint_id,
                    ))
                {
                    return Err(ManifestCatalogError::ManifestMismatch);
                }
            }
            candidate.insert(manifest.manifest_id, manifest.clone());
        }
        let total = self.manifests.len().saturating_add(candidate.len());
        if total > MAX_TRUSTED_MANIFESTS {
            return Err(ManifestCatalogError::ManifestQuotaExceeded {
                limit: MAX_TRUSTED_MANIFESTS,
            });
        }
        self.manifests.extend(candidate);
        Ok(())
    }

    /// Returns one exact historical manifest and its exact ancestor closure.
    pub fn validate_historical_manifest(
        &self,
        advertised: &DeviceManifest,
        anchor: &TrustedManifestAnchor,
    ) -> Result<TrustedHistoricalManifest, ManifestCatalogError> {
        let mut validation_work = 0;
        self.validate_historical_manifest_with_work(
            advertised,
            anchor,
            &mut validation_work,
            MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        )
    }

    /// Validates a batch under one aggregate ancestor-closure work budget.
    pub fn validate_and_insert_from_trusted_anchor_batch<'a>(
        &mut self,
        advertised: impl IntoIterator<Item = &'a DeviceManifest>,
        anchor: &TrustedManifestAnchor,
    ) -> Result<(), ManifestCatalogError> {
        self.validate_and_insert_from_trusted_anchor_batch_inner(
            advertised,
            anchor,
            MAX_MANIFEST_GOVERNANCE_OPERATIONS,
        )
    }

    pub(crate) fn validate_and_insert_from_trusted_anchor_batch_inner<'a>(
        &mut self,
        advertised: impl IntoIterator<Item = &'a DeviceManifest>,
        anchor: &TrustedManifestAnchor,
        max_validation_operations: usize,
    ) -> Result<(), ManifestCatalogError> {
        let mut candidate = self.clone();
        let mut validation_work = 0;
        for manifest in advertised {
            candidate.validate_and_insert_from_trusted_anchor_token_with_work(
                manifest,
                anchor,
                &mut validation_work,
                max_validation_operations,
            )?;
        }
        *self = candidate;
        Ok(())
    }

    fn validate_and_insert_from_trusted_anchor_token_with_work(
        &mut self,
        advertised: &DeviceManifest,
        anchor: &TrustedManifestAnchor,
        validation_work: &mut usize,
        max_validation_operations: usize,
    ) -> Result<(), ManifestCatalogError> {
        self.validate_historical_manifest_with_work(
            advertised,
            anchor,
            validation_work,
            max_validation_operations,
        )?;

        let is_new_manifest = !self.manifests.contains_key(&advertised.manifest_id);
        if is_new_manifest && self.manifests.len() >= MAX_TRUSTED_MANIFESTS {
            return Err(ManifestCatalogError::ManifestQuotaExceeded {
                limit: MAX_TRUSTED_MANIFESTS,
            });
        }
        self.manifests
            .insert(advertised.manifest_id, advertised.clone());
        Ok(())
    }

    fn validate_historical_manifest_with_work(
        &self,
        advertised: &DeviceManifest,
        anchor: &TrustedManifestAnchor,
        validation_work: &mut usize,
        max_validation_operations: usize,
    ) -> Result<TrustedHistoricalManifest, ManifestCatalogError> {
        advertised
            .validate_integrity()
            .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;

        let trusted_anchor = self
            .manifest(anchor.manifest_id)
            .ok_or(ManifestCatalogError::UnknownTrustedAnchor)?;
        if trusted_anchor.id_body.account_id != anchor.account_id
            || anchor.account_id != advertised.id_body.account_id
        {
            return Err(ManifestCatalogError::AnchorAccountMismatch);
        }
        for governance_op_id in advertised.id_body.governance_heads.as_slice() {
            if !self.governance.contains_key(governance_op_id) {
                return Err(ManifestCatalogError::MissingEvidence {
                    governance_op_id: *governance_op_id,
                });
            }
            if !anchor.closure_ids.contains(governance_op_id) {
                return Err(ManifestCatalogError::EvidenceOutsideAnchor {
                    governance_op_id: *governance_op_id,
                });
            }
        }
        let remaining = max_validation_operations
            .checked_sub(*validation_work)
            .ok_or(ManifestCatalogError::TrustedValidationWorkExceeded {
                actual: *validation_work,
                limit: max_validation_operations,
            })?;
        let closure = trusted_manifest_closure(
            advertised.id_body.account_id,
            &advertised.id_body.governance_heads,
            &self.governance,
            Some(anchor.closure_ids.as_ref()),
            ManifestCatalogLimits {
                max_governance_operations: remaining,
                ..ManifestCatalogLimits::PRODUCTION
            },
        )
        .map_err(|error| match error {
            ManifestCatalogError::InputLimit { actual, .. } => {
                ManifestCatalogError::TrustedValidationWorkExceeded {
                    actual: (*validation_work).saturating_add(actual),
                    limit: max_validation_operations,
                }
            }
            error => error,
        })?;
        *validation_work = validation_work.checked_add(closure.len()).ok_or(
            ManifestCatalogError::TrustedValidationWorkExceeded {
                actual: usize::MAX,
                limit: max_validation_operations,
            },
        )?;
        let reduction = reduce_trusted_governance(advertised.id_body.account_id, &closure)?;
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
        let reduced_manifest = reduction.manifest?;
        let reduced_bytes = encode_canonical_body(&reduced_manifest)
            .map_err(|_| ManifestCatalogError::ManifestMismatch)?;
        let advertised_bytes = encode_canonical_body(advertised)
            .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;
        if reduced_bytes != advertised_bytes {
            return Err(ManifestCatalogError::ManifestMismatch);
        }

        let closure = Arc::new(HistoricalClosureSource {
            governance: Arc::clone(&self.governance),
            operation_ids: closure
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<Vec<_>>()
                .into(),
        });
        let closure_source =
            ManifestAuthorityClosureSource::new(Arc::<HistoricalClosureSource>::clone(&closure));
        Ok(TrustedHistoricalManifest {
            manifest: Arc::new(advertised.clone()),
            anchor_manifest_id: anchor.manifest_id,
            closure,
            closure_source,
        })
    }

    #[must_use]
    pub fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifest> {
        self.manifests.get(&manifest_id)
    }

    /// Every manifest the catalog holds, current and historical.
    pub fn all_manifests(&self) -> impl Iterator<Item = &DeviceManifest> {
        self.manifests.values()
    }

    #[must_use]
    #[cfg(test)]
    pub fn historical_source_shares_catalog_storage(
        &self,
        historical: &TrustedHistoricalManifest,
    ) -> bool {
        Arc::ptr_eq(&self.governance, &historical.closure.governance)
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
    ) -> Option<&ActiveDeviceEntry> {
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
        advertised: &DeviceManifest,
        governance: &[GovernanceEnvelope],
        trusted_checkpoint: Option<&DeviceManifestCheckpoint>,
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
            Arc::make_mut(&mut self.governance)
                .entry(operation.unsigned.governance_op_id)
                .or_insert(operation);
        }
        self.governance_bytes = governance_bytes;
        self.manifests
            .insert(advertised.manifest_id, advertised.clone());
        Ok(())
    }

    pub(crate) fn seed_from_complete_governance_inner(
        &mut self,
        current: &DeviceManifest,
        operations: &[GovernanceEnvelope],
        complete: &CompleteGovernance,
        limits: ManifestCatalogLimits,
    ) -> Result<(), ManifestCatalogError> {
        if !self.manifests.is_empty() || !self.governance.is_empty() {
            return Err(ManifestCatalogError::CatalogAlreadySeeded);
        }
        current
            .validate_integrity()
            .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?;
        let snapshot = complete.authority_snapshot()?;
        if complete.reduction().account_id != current.id_body.account_id
            || snapshot.account_id() != current.id_body.account_id
        {
            return Err(ManifestCatalogError::CompleteGovernanceAccountMismatch);
        }
        if snapshot.manifest() != current {
            return Err(ManifestCatalogError::CompleteGovernanceManifestMismatch);
        }
        if operations.len() > limits.max_governance_operations {
            return Err(ManifestCatalogError::InputLimit {
                actual: operations.len(),
                limit: limits.max_governance_operations,
            });
        }
        preflight_evidence_bytes(operations, 0, limits.max_governance_bytes)?;
        let (closure, governance_bytes) = trusted_seed_closure(
            current.id_body.account_id,
            &current.id_body.governance_heads,
            operations,
            complete,
            limits,
        )?;
        if limits.max_trusted_manifests == 0 {
            return Err(ManifestCatalogError::ManifestQuotaExceeded {
                limit: limits.max_trusted_manifests,
            });
        }

        self.governance = Arc::new(
            closure
                .into_iter()
                .map(|operation| (operation.unsigned.governance_op_id, operation.clone()))
                .collect(),
        );
        self.governance_bytes = governance_bytes;
        self.manifests.insert(current.manifest_id, current.clone());
        Ok(())
    }

    fn checkpoint_evidence<'a>(
        &'a self,
        account_id: AccountId,
        checkpoint: &DeviceManifestCheckpoint,
        input_count: usize,
        input_bytes: usize,
        limits: ManifestCatalogLimits,
    ) -> Result<Vec<&'a GovernanceEnvelope>, ManifestCatalogError> {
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

/// Requires packet authorship entry to remain fully unchanged and currently active.
pub fn evaluate_historical_packet_author(
    historical: &TrustedHistoricalManifest,
    current: &TrustedManifestAnchor,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<(), HistoricalPacketAuthorError> {
    if historical.manifest().id_body.account_id != current.account_id {
        return Err(HistoricalPacketAuthorError::IncomparableAuthority);
    }
    if historical.anchor_manifest_id != current.manifest_id {
        return Err(HistoricalPacketAuthorError::UntrustedHistoricalAuthority);
    }
    let historical_entry = find_active_device(historical.manifest(), device_id, device_generation)
        .ok_or(HistoricalPacketAuthorError::HistoricalAuthorMissing)?;
    let current_entry = find_active_device(current.manifest(), device_id, device_generation)
        .ok_or(HistoricalPacketAuthorError::CurrentAuthorInactive)?;
    if historical_entry != current_entry {
        return Err(HistoricalPacketAuthorError::GovernanceEntryChanged);
    }
    Ok(())
}

fn find_active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> Option<&ActiveDeviceEntry> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HistoricalPacketAuthorError {
    #[error("historical packet authority belongs to a different account")]
    IncomparableAuthority,
    #[error("historical packet authority was not validated under this current anchor")]
    UntrustedHistoricalAuthority,
    #[error("historical manifest does not contain the packet author")]
    HistoricalAuthorMissing,
    #[error("packet author generation is no longer active in the current manifest")]
    CurrentAuthorInactive,
    #[error("packet author governance entry changed after historical authorship")]
    GovernanceEntryChanged,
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
    #[error("manifest catalog can only be seeded once")]
    CatalogAlreadySeeded,
    #[error("complete governance account differs from current manifest account")]
    CompleteGovernanceAccountMismatch,
    #[error("complete governance manifest differs from current manifest")]
    CompleteGovernanceManifestMismatch,
    #[error("supplied governance differs from complete crypto-validated governance")]
    TrustedGovernanceMismatch,
    #[error("advertised manifest has invalid canonical integrity")]
    InvalidAdvertisedManifest,
    #[error("governance evidence is missing for {governance_op_id:?}")]
    MissingEvidence { governance_op_id: GovernanceOpId },
    #[error("trusted governance belongs to a different account: {governance_op_id:?}")]
    TrustedEvidenceAccountMismatch { governance_op_id: GovernanceOpId },
    #[error("trusted manifest anchor is unknown")]
    UnknownTrustedAnchor,
    #[error("trusted manifest anchor belongs to a different account")]
    AnchorAccountMismatch,
    #[error("governance evidence is outside the trusted anchor closure: {governance_op_id:?}")]
    EvidenceOutsideAnchor { governance_op_id: GovernanceOpId },
    #[error("trusted historical manifest validation work exceeds limit: {actual} > {limit}")]
    TrustedValidationWorkExceeded { actual: usize, limit: usize },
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
    advertised: &DeviceManifest,
    governance: &[GovernanceEnvelope],
    anchor_evidence: &[&GovernanceEnvelope],
    trusted_governance: &BTreeMap<GovernanceOpId, GovernanceEnvelope>,
    trusted_governance_bytes: usize,
    limits: ManifestCatalogLimits,
) -> Result<Vec<GovernanceEnvelope>, ManifestCatalogError> {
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
    let mut grouped: BTreeMap<GovernanceOpId, Vec<&GovernanceEnvelope>> = BTreeMap::new();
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
        pending.extend(
            envelope
                .closure_parents(|parent| grouped.contains_key(parent))
                .iter()
                .copied(),
        );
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

fn trusted_seed_closure<'a>(
    account_id: AccountId,
    heads: &hub_core::governance::GovernanceRefs,
    operations: &'a [GovernanceEnvelope],
    complete: &CompleteGovernance,
    limits: ManifestCatalogLimits,
) -> Result<(Vec<&'a GovernanceEnvelope>, usize), ManifestCatalogError> {
    let mut grouped: BTreeMap<GovernanceOpId, Vec<&GovernanceEnvelope>> = BTreeMap::new();
    for operation in operations {
        grouped
            .entry(operation.unsigned.governance_op_id)
            .or_default()
            .push(operation);
    }

    let mut closure = BTreeSet::new();
    let mut selected = BTreeMap::new();
    let mut evidence_bytes = 0_usize;
    let mut pending = heads.as_slice().to_vec();
    while let Some(governance_op_id) = pending.pop() {
        if !closure.insert(governance_op_id) {
            continue;
        }
        let Some(candidates) = grouped.get(&governance_op_id) else {
            return Err(ManifestCatalogError::MissingEvidence { governance_op_id });
        };
        let [operation] = candidates.as_slice() else {
            return Err(ManifestCatalogError::TrustedGovernanceMismatch);
        };
        if operation.unsigned.id_body.account_id != account_id {
            return Err(ManifestCatalogError::CompleteGovernanceAccountMismatch);
        }
        let Some(expected_digest) = complete.trusted_digest(governance_op_id) else {
            return Err(ManifestCatalogError::TrustedGovernanceMismatch);
        };
        let Some(actual_digest) = complete_governance_envelope_digest(operation) else {
            return Err(ManifestCatalogError::TrustedGovernanceMismatch);
        };
        if actual_digest != expected_digest {
            return Err(ManifestCatalogError::TrustedGovernanceMismatch);
        }
        let encoded_len = encode_canonical_body(*operation)
            .map_err(|_| ManifestCatalogError::TrustedGovernanceMismatch)?
            .len();
        evidence_bytes =
            add_evidence_bytes(evidence_bytes, encoded_len, limits.max_governance_bytes)?;
        selected.insert(governance_op_id, *operation);
        pending.extend(
            operation
                .closure_parents(|parent| grouped.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    Ok((selected.into_values().collect(), evidence_bytes))
}

fn trusted_closure<'a>(
    heads: &hub_core::governance::GovernanceRefs,
    governance: &'a BTreeMap<GovernanceOpId, GovernanceEnvelope>,
    input_count: usize,
    input_bytes: usize,
    limits: ManifestCatalogLimits,
) -> Result<Vec<&'a GovernanceEnvelope>, ManifestCatalogError> {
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
                .closure_parents(|parent| governance.contains_key(parent))
                .iter()
                .copied(),
        );
    }
    Ok(closure
        .into_iter()
        .map(|governance_op_id| &governance[&governance_op_id])
        .collect())
}

fn trusted_manifest_closure<'a>(
    account_id: AccountId,
    heads: &hub_core::governance::GovernanceRefs,
    governance: &'a BTreeMap<GovernanceOpId, GovernanceEnvelope>,
    allowed_ids: Option<&BTreeSet<GovernanceOpId>>,
    limits: ManifestCatalogLimits,
) -> Result<Vec<&'a GovernanceEnvelope>, ManifestCatalogError> {
    let mut closure = BTreeSet::new();
    let mut evidence_bytes = 0_usize;
    let mut pending = heads.as_slice().to_vec();
    while let Some(governance_op_id) = pending.pop() {
        if !closure.insert(governance_op_id) {
            continue;
        }
        if closure.len() > limits.max_governance_operations {
            return Err(ManifestCatalogError::InputLimit {
                actual: closure.len(),
                limit: limits.max_governance_operations,
            });
        }
        let operation = governance
            .get(&governance_op_id)
            .ok_or(ManifestCatalogError::MissingEvidence { governance_op_id })?;
        if operation.unsigned.id_body.account_id != account_id {
            return Err(ManifestCatalogError::TrustedEvidenceAccountMismatch { governance_op_id });
        }
        if allowed_ids.is_some_and(|allowed_ids| !allowed_ids.contains(&governance_op_id)) {
            return Err(ManifestCatalogError::EvidenceOutsideAnchor { governance_op_id });
        }
        let encoded_len = encode_canonical_body(operation)
            .map_err(|_| ManifestCatalogError::InvalidAdvertisedManifest)?
            .len();
        evidence_bytes =
            add_evidence_bytes(evidence_bytes, encoded_len, limits.max_governance_bytes)?;
        pending.extend(
            operation
                .closure_parents(|parent| governance.contains_key(parent))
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
    evidence: &[GovernanceEnvelope],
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
    use std::{collections::BTreeMap, sync::Arc};

    use hub_core::{
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, ManifestId},
        manifest::{ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody},
        manifest_authority_closure::ManifestAuthorityClosureSource,
        wire::WireVersion,
    };
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

    use super::{
        HistoricalClosureSource, HistoricalPacketAuthorError, MAX_MANIFEST_GOVERNANCE_BYTES,
        ManifestCatalogError, TrustedHistoricalManifest, TrustedManifestAnchor, add_evidence_bytes,
        evaluate_historical_packet_author,
    };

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

    #[test]
    fn packet_author_compatibility_types_governance_entry_and_generation_changes() {
        let author = device(1, 1);
        let replacement = device(2, 1);
        let historical_manifest = manifest(&author, 10);

        for mutation in [
            EntryMutation::SigningKey,
            EntryMutation::EncryptionKey,
            EntryMutation::EndpointId,
        ] {
            let (historical, mut anchor) = trusted_pair(&historical_manifest);
            let current = Arc::make_mut(&mut anchor.manifest);
            let mut entries = current.id_body.active_devices.as_slice().to_vec();
            let entry = &mut entries[0];
            match mutation {
                EntryMutation::SigningKey => {
                    entry.signing_public_key = replacement.signing_key().public_key();
                }
                EntryMutation::EncryptionKey => {
                    entry.encryption_public_key = replacement.encryption_key().public_key();
                }
                EntryMutation::EndpointId => {
                    entry.iroh_endpoint_id = IrohEndpointId::from_bytes([11; 32]);
                }
            }
            current.id_body.active_devices = ActiveDevices::new(entries).unwrap();
            assert_eq!(
                evaluate_historical_packet_author(
                    &historical,
                    &anchor,
                    author.device_id(),
                    author.generation(),
                ),
                Err(HistoricalPacketAuthorError::GovernanceEntryChanged)
            );
        }

        let (historical, mut anchor) = trusted_pair(&historical_manifest);
        let current = Arc::make_mut(&mut anchor.manifest);
        let mut entries = current.id_body.active_devices.as_slice().to_vec();
        entries[0].device_generation = 2;
        current.id_body.active_devices = ActiveDevices::new(entries).unwrap();
        assert_eq!(
            evaluate_historical_packet_author(
                &historical,
                &anchor,
                author.device_id(),
                author.generation(),
            ),
            Err(HistoricalPacketAuthorError::CurrentAuthorInactive)
        );
    }

    #[derive(Clone, Copy)]
    enum EntryMutation {
        SigningKey,
        EncryptionKey,
        EndpointId,
    }

    fn trusted_pair(
        manifest: &DeviceManifest,
    ) -> (TrustedHistoricalManifest, TrustedManifestAnchor) {
        let manifest = Arc::new(manifest.clone());
        let closure = Arc::new(HistoricalClosureSource {
            governance: Arc::new(BTreeMap::new()),
            operation_ids: Arc::new([]),
        });
        let closure_source =
            ManifestAuthorityClosureSource::new(Arc::<HistoricalClosureSource>::clone(&closure));
        (
            TrustedHistoricalManifest {
                manifest: Arc::clone(&manifest),
                anchor_manifest_id: manifest.manifest_id,
                closure,
                closure_source,
            },
            TrustedManifestAnchor {
                account_id: manifest.id_body.account_id,
                manifest_id: manifest.manifest_id,
                manifest,
                closure_ids: Arc::default(),
            },
        )
    }

    fn manifest(device: &DeviceKeyBundle, endpoint: u8) -> DeviceManifest {
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: ManifestId::from_bytes([3; 32]),
            id_body: ManifestIdBody {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([4; 32]),
                generation: 1,
                governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
                active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    signing_public_key: device.signing_key().public_key(),
                    encryption_public_key: device.encryption_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
                }])
                .unwrap(),
            },
        }
    }

    fn device(marker: u8, generation: u32) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(generation, &mut PatternEntropy(marker)).unwrap()
    }

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }
}
