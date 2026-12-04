use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{AccountId, GovernanceOpId},
    manifest::DeviceManifest,
    manifest_authority::{ManifestAuthorityCommitment, ManifestAuthorityShapeError},
};

use crate::governance::reduce::validate_complete_trusted_governance;
use crate::governance::{MAX_GOVERNANCE_OPERATIONS, same_governance_operation};
use crate::{
    CompleteGovernance, CompleteGovernanceError, GovernanceCasSnapshot, ManifestCatalog,
    ManifestCatalogError, ManifestError, TrustedManifestAnchor, ValidatedManifest,
    validate_complete_governance,
};

const GOVERNANCE_CAS_FINGERPRINT_DOMAIN: &str = "hub.sender-authority-governance-cas.v1";

/// Complete canonical root-verified governance evidence with reusable authority derivatives.
#[derive(Clone, Debug)]
pub struct ValidatedGovernanceClosure(Arc<ValidatedGovernanceClosureInner>);

#[derive(Debug)]
struct ValidatedGovernanceClosureInner {
    account_id: AccountId,
    operations: Arc<[GovernanceEnvelope]>,
    operation_ids: Arc<[GovernanceOpId]>,
    complete_governance: CompleteGovernance,
    manifest: DeviceManifest,
    manifest_authority_commitment: ManifestAuthorityCommitment,
    manifest_catalog: ManifestCatalog,
    validated_manifest: ValidatedManifest,
    trusted_manifest_anchor: TrustedManifestAnchor,
    governance_cas_snapshot: GovernanceCasSnapshot,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ValidatedGovernanceClosureError {
    #[error("validated governance closures belong to different accounts")]
    AccountMismatch,
    #[error("governance input exceeds closure limit: {actual} > {limit}")]
    InputLimit { actual: usize, limit: usize },
    #[error("governance operation id appears more than once: {governance_op_id:?}")]
    DuplicateGovernanceOperation { governance_op_id: GovernanceOpId },
    /// Distinct canonical inputs claimed one operation id before authentication.
    /// This is an input collision, not an equivocation or authentication claim.
    #[error("unauthenticated governance operation id collision: {governance_op_id:?}")]
    GovernanceOperationIdCollision { governance_op_id: GovernanceOpId },
    #[error("governance operation cannot be canonically encoded: {governance_op_id:?}")]
    CanonicalEncoding { governance_op_id: GovernanceOpId },
    #[error(transparent)]
    CompleteGovernance(#[from] CompleteGovernanceError),
    #[error("complete governance contains rejected operation: {governance_op_id:?}")]
    RejectedGovernanceOperation { governance_op_id: GovernanceOpId },
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestAuthorityShapeError),
    #[error(transparent)]
    ManifestCatalog(#[from] ManifestCatalogError),
    #[error("validated manifest missing from seeded catalog")]
    DerivedManifestMissing,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ValidatedGovernanceClosureUnionError {
    #[error("cannot union governance closures for different accounts: {left:?} != {right:?}")]
    AccountMismatch { left: AccountId, right: AccountId },
    #[error("governance operation id collision while unioning closures: {governance_op_id:?}")]
    GovernanceOperationIdCollision { governance_op_id: GovernanceOpId },
    #[error(transparent)]
    Closure(#[from] ValidatedGovernanceClosureError),
}

/// M-07: the manifest of a complete closure validated once.
impl hub_crypto::GovernanceValidatedManifest for ValidatedGovernanceClosure {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        self.manifest()
    }
}

impl ValidatedGovernanceClosure {
    /// Validates one complete account closure once and retains every reusable authority artifact.
    pub fn validate(
        account_id: AccountId,
        operations: impl IntoIterator<Item = GovernanceEnvelope>,
    ) -> Result<Self, ValidatedGovernanceClosureError> {
        Self::validate_with_limit(account_id, operations, MAX_GOVERNANCE_OPERATIONS)
    }

    fn validate_with_limit(
        account_id: AccountId,
        operations: impl IntoIterator<Item = GovernanceEnvelope>,
        limit: usize,
    ) -> Result<Self, ValidatedGovernanceClosureError> {
        let mut operations = operations
            .into_iter()
            .take(limit.saturating_add(1))
            .collect::<Vec<_>>();
        if operations.len() > limit {
            return Err(ValidatedGovernanceClosureError::InputLimit {
                actual: operations.len(),
                limit,
            });
        }
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        reject_duplicate_ids(&operations)?;

        let complete_governance = validate_complete_governance(account_id, &operations)?;
        Self::from_complete(account_id, operations, complete_governance)
    }

    /// Unions two complete closures for one account without rechecking signatures.
    pub fn union(&self, other: &Self) -> Result<Self, ValidatedGovernanceClosureUnionError> {
        self.union_with_limit(other, MAX_GOVERNANCE_OPERATIONS)
    }

    fn union_with_limit(
        &self,
        other: &Self,
        limit: usize,
    ) -> Result<Self, ValidatedGovernanceClosureUnionError> {
        if self.account_id() != other.account_id() {
            return Err(ValidatedGovernanceClosureUnionError::AccountMismatch {
                left: self.account_id(),
                right: other.account_id(),
            });
        }

        let operations = merge_operations(self.operations(), other.operations())?;
        if operations.len() > limit {
            return Err(ValidatedGovernanceClosureUnionError::Closure(
                ValidatedGovernanceClosureError::InputLimit {
                    actual: operations.len(),
                    limit,
                },
            ));
        }
        if operations.as_slice() == self.operations() {
            return Ok(self.clone());
        }
        if operations.as_slice() == other.operations() {
            return Ok(other.clone());
        }

        let operation_refs = operations.iter().collect::<Vec<_>>();
        let complete_governance = validate_complete_trusted_governance(
            self.account_id(),
            &operation_refs,
            &[self.complete_governance(), other.complete_governance()],
        )
        .map_err(ValidatedGovernanceClosureError::from)?;
        Ok(Self::from_complete(
            self.account_id(),
            operations,
            complete_governance,
        )?)
    }

    /// This closure without the operations below its base checkpoint once every live device saw
    /// it (`GovernanceReduction::prunable_base`), or itself otherwise. Its authority is
    /// unchanged: the checkpoint stands for what it covers.
    pub fn pruned_to_base(&self) -> Result<Self, ValidatedGovernanceClosureError> {
        let Some(base) = self.complete_governance().reduction().prunable_base else {
            return Ok(self.clone());
        };
        let mut above = std::collections::BTreeSet::from([base]);
        let mut by_height = self.operations().iter().collect::<Vec<_>>();
        by_height.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
        for operation in by_height {
            if operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .any(|parent| above.contains(parent))
            {
                above.insert(operation.unsigned.governance_op_id);
            }
        }
        if above.len() == self.operations().len() {
            return Ok(self.clone());
        }
        let operations = self
            .operations()
            .iter()
            .filter(|operation| above.contains(&operation.unsigned.governance_op_id))
            .cloned()
            .collect::<Vec<_>>();
        let refs = operations.iter().collect::<Vec<_>>();
        let complete = validate_complete_trusted_governance(
            self.account_id(),
            &refs,
            &[self.complete_governance()],
        )?;
        Self::from_complete(self.account_id(), operations, complete)
    }

    /// `incoming` together with every operation of `self` that descends from `incoming`'s
    /// prunable base, pruned to that base; `None` when `incoming` has no prunable base. Both
    /// closures' signatures were verified, so this reduces once without checking them again.
    pub fn adopt_pruned(
        &self,
        incoming: &Self,
    ) -> Option<Result<Self, ValidatedGovernanceClosureError>> {
        let base = incoming.complete_governance().reduction().prunable_base?;
        if self.account_id() != incoming.account_id() {
            return Some(Err(ValidatedGovernanceClosureError::AccountMismatch));
        }
        let held = incoming
            .operation_ids()
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let extra = self
            .operations()
            .iter()
            .filter(|operation| !held.contains(&operation.unsigned.governance_op_id))
            .collect::<Vec<_>>();
        let mut by_height = incoming
            .operations()
            .iter()
            .chain(extra.iter().copied())
            .collect::<Vec<_>>();
        by_height.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
        let mut above = std::collections::BTreeSet::from([base]);
        for operation in by_height {
            if operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .any(|parent| above.contains(parent))
            {
                above.insert(operation.unsigned.governance_op_id);
            }
        }
        let mut operations = incoming
            .operations()
            .iter()
            .chain(extra)
            .filter(|operation| above.contains(&operation.unsigned.governance_op_id))
            .cloned()
            .collect::<Vec<_>>();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let refs = operations.iter().collect::<Vec<_>>();
        Some(
            validate_complete_trusted_governance(
                self.account_id(),
                &refs,
                &[self.complete_governance(), incoming.complete_governance()],
            )
            .map_err(ValidatedGovernanceClosureError::from)
            .and_then(|complete| Self::from_complete(self.account_id(), operations, complete)),
        )
    }

    fn from_complete(
        account_id: AccountId,
        operations: Vec<GovernanceEnvelope>,
        complete_governance: CompleteGovernance,
    ) -> Result<Self, ValidatedGovernanceClosureError> {
        if let Some(rejected) = complete_governance.reduction().rejected.first() {
            return Err(
                ValidatedGovernanceClosureError::RejectedGovernanceOperation {
                    governance_op_id: rejected.governance_op_id,
                },
            );
        }
        if !complete_governance.reduction().buffered.is_empty()
            || complete_governance.reduction().accepted.len() != operations.len()
        {
            return Err(CompleteGovernanceError::Buffered.into());
        }

        let operation_ids = Arc::from(
            operations
                .iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .collect::<Vec<_>>(),
        );
        let manifest = complete_governance.authority_snapshot()?.manifest().clone();
        let operation_refs = operations.iter().collect::<Vec<_>>();
        let manifest_authority_commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelope_refs(
                &manifest,
                &operation_refs,
            )?;

        let mut manifest_catalog = ManifestCatalog::new();
        manifest_catalog.seed_from_complete_governance(
            &manifest,
            &operations,
            &complete_governance,
        )?;
        let validated_manifest = manifest_catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(ValidatedGovernanceClosureError::DerivedManifestMissing)?;
        let trusted_manifest_anchor =
            manifest_catalog.trusted_manifest_anchor(manifest.manifest_id)?;
        let governance_cas_snapshot = governance_cas_snapshot(&manifest_authority_commitment);

        Ok(Self(Arc::new(ValidatedGovernanceClosureInner {
            account_id,
            operations: Arc::from(operations),
            operation_ids,
            complete_governance,
            manifest,
            manifest_authority_commitment,
            manifest_catalog,
            validated_manifest,
            trusted_manifest_anchor,
            governance_cas_snapshot,
        })))
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.0.account_id
    }

    #[must_use]
    pub fn operations(&self) -> &[GovernanceEnvelope] {
        &self.0.operations
    }

    #[must_use]
    pub fn operation_ids(&self) -> &[GovernanceOpId] {
        &self.0.operation_ids
    }

    #[must_use]
    pub fn complete_governance(&self) -> &CompleteGovernance {
        &self.0.complete_governance
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        &self.0.manifest
    }

    #[must_use]
    pub fn manifest_authority_commitment(&self) -> &ManifestAuthorityCommitment {
        &self.0.manifest_authority_commitment
    }

    #[must_use]
    pub fn manifest_catalog(&self) -> &ManifestCatalog {
        &self.0.manifest_catalog
    }

    #[must_use]
    pub fn validated_manifest(&self) -> &ValidatedManifest {
        &self.0.validated_manifest
    }

    #[must_use]
    pub fn trusted_manifest_anchor(&self) -> &TrustedManifestAnchor {
        &self.0.trusted_manifest_anchor
    }

    #[must_use]
    pub fn governance_cas_snapshot(&self) -> &GovernanceCasSnapshot {
        &self.0.governance_cas_snapshot
    }

    /// Whether this closure holds every operation of `other` -- the same operation, whatever its
    /// signature (finding #5) -- and adds to them only activations its own governance voids
    /// (finding #4). Such a closure grants nothing `other` does not.
    #[must_use]
    pub fn adds_only_void_activations(&self, other: &Self) -> bool {
        let void = &self.complete_governance().reduction().void_activations;
        other.operations().iter().all(|theirs| {
            find_operation(self.operations(), theirs.unsigned.governance_op_id)
                .is_some_and(|ours| same_governance_operation(ours, theirs))
        }) && self.operations().iter().all(|ours| {
            let id = ours.unsigned.governance_op_id;
            find_operation(other.operations(), id).is_some() || void.contains(&id)
        })
    }
}

/// The copy of operation `id` among `operations`, sorted by id.
fn find_operation(
    operations: &[GovernanceEnvelope],
    id: GovernanceOpId,
) -> Option<&GovernanceEnvelope> {
    operations
        .binary_search_by_key(&id, |operation| operation.unsigned.governance_op_id)
        .ok()
        .and_then(|at| operations.get(at))
}

fn merge_operations(
    left: &[GovernanceEnvelope],
    right: &[GovernanceEnvelope],
) -> Result<Vec<GovernanceEnvelope>, ValidatedGovernanceClosureUnionError> {
    let mut merged = Vec::with_capacity(left.len().saturating_add(right.len()));
    let (mut left_index, mut right_index) = (0, 0);
    while left_index < left.len() && right_index < right.len() {
        let left_operation = &left[left_index];
        let right_operation = &right[right_index];
        match left_operation
            .unsigned
            .governance_op_id
            .cmp(&right_operation.unsigned.governance_op_id)
        {
            std::cmp::Ordering::Less => {
                merged.push(left_operation.clone());
                left_index += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(right_operation.clone());
                right_index += 1;
            }
            std::cmp::Ordering::Equal => {
                let governance_op_id = left_operation.unsigned.governance_op_id;
                let left_bytes = encode_canonical_body(left_operation).map_err(|_| {
                    ValidatedGovernanceClosureError::CanonicalEncoding { governance_op_id }
                })?;
                let right_bytes = encode_canonical_body(right_operation).map_err(|_| {
                    ValidatedGovernanceClosureError::CanonicalEncoding { governance_op_id }
                })?;
                // Finding #5: the id does not cover the signature, so a re-signed copy of one
                // operation (same body, same signer) is the same operation: the stored copy is
                // kept. Both copies verified when their closures were validated.
                if left_bytes != right_bytes
                    && !same_governance_operation(left_operation, right_operation)
                {
                    return Err(
                        ValidatedGovernanceClosureUnionError::GovernanceOperationIdCollision {
                            governance_op_id,
                        },
                    );
                }
                merged.push(left_operation.clone());
                left_index += 1;
                right_index += 1;
            }
        }
    }
    merged.extend_from_slice(&left[left_index..]);
    merged.extend_from_slice(&right[right_index..]);
    Ok(merged)
}

fn reject_duplicate_ids(
    operations: &[GovernanceEnvelope],
) -> Result<(), ValidatedGovernanceClosureError> {
    let mut group_start = 0;
    let mut duplicate_governance_op_id = None;
    while group_start < operations.len() {
        let governance_op_id = operations[group_start].unsigned.governance_op_id;
        let mut group_end = group_start + 1;
        while group_end < operations.len()
            && operations[group_end].unsigned.governance_op_id == governance_op_id
        {
            group_end += 1;
        }
        if group_end - group_start > 1 {
            let first = encode_canonical_body(&operations[group_start]).map_err(|_| {
                ValidatedGovernanceClosureError::CanonicalEncoding { governance_op_id }
            })?;
            for operation in &operations[group_start + 1..group_end] {
                let bytes = encode_canonical_body(operation).map_err(|_| {
                    ValidatedGovernanceClosureError::CanonicalEncoding { governance_op_id }
                })?;
                if bytes != first {
                    return Err(
                        ValidatedGovernanceClosureError::GovernanceOperationIdCollision {
                            governance_op_id,
                        },
                    );
                }
            }
            duplicate_governance_op_id.get_or_insert(governance_op_id);
        }
        group_start = group_end;
    }
    match duplicate_governance_op_id {
        Some(governance_op_id) => {
            Err(ValidatedGovernanceClosureError::DuplicateGovernanceOperation { governance_op_id })
        }
        None => Ok(()),
    }
}

fn governance_cas_snapshot(commitment: &ManifestAuthorityCommitment) -> GovernanceCasSnapshot {
    let bytes = encode_canonical_body(commitment).expect("validated commitment is canonical");
    GovernanceCasSnapshot::Current {
        manifest_id: commitment.target_manifest_id,
        manifest_generation: commitment.target_manifest_generation,
        governance_heads: commitment.target_governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use hub_core::{
        governance::GovernanceRefs,
        ids::{DeviceId, GovernanceOpId, IrohEndpointId},
        wire::Ed25519Signature,
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };

    use super::*;
    use crate::governance::{
        GovernanceValidationCounts, governance_validation_counts,
        reset_governance_validation_counts,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[test]
    fn accepts_valid_closure_and_derives_consistent_authority() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        let closure = ValidatedGovernanceClosure::validate(fixture.account(), [operation]).unwrap();

        assert_eq!(closure.complete_governance().reduction().accepted.len(), 1);
        assert_eq!(closure.manifest(), closure.validated_manifest().manifest());
        assert_eq!(
            closure.manifest(),
            closure.trusted_manifest_anchor().manifest()
        );
        assert_eq!(
            closure
                .manifest_catalog()
                .manifest(closure.manifest().manifest_id),
            Some(closure.manifest())
        );
        assert_eq!(
            closure.manifest_authority_commitment().target_manifest_id,
            closure.manifest().manifest_id
        );
        assert_eq!(
            closure.trusted_manifest_anchor().account_id(),
            closure.account_id()
        );
        assert_eq!(
            closure.governance_cas_snapshot(),
            &governance_cas_snapshot(closure.manifest_authority_commitment())
        );
        assert_eq!(
            closure.governance_cas_snapshot(),
            &GovernanceCasSnapshot::Current {
                manifest_id: closure.manifest_authority_commitment().target_manifest_id,
                manifest_generation: closure
                    .manifest_authority_commitment()
                    .target_manifest_generation,
                governance_heads: closure
                    .manifest_authority_commitment()
                    .target_governance_heads
                    .clone(),
                commitment_fingerprint: blake3::derive_key(
                    GOVERNANCE_CAS_FINGERPRINT_DOMAIN,
                    &encode_canonical_body(closure.manifest_authority_commitment()).unwrap(),
                ),
            }
        );
    }

    #[test]
    fn rejects_wrong_expected_account() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        assert!(matches!(
            ValidatedGovernanceClosure::validate(AccountId::from_bytes([9; 32]), [operation]),
            Err(ValidatedGovernanceClosureError::RejectedGovernanceOperation { .. })
        ));
    }

    #[test]
    fn rejects_exact_duplicate_id() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        assert!(matches!(
            ValidatedGovernanceClosure::validate(fixture.account(), [operation.clone(), operation]),
            Err(ValidatedGovernanceClosureError::DuplicateGovernanceOperation { .. })
        ));
    }

    #[test]
    fn collision_wins_over_exact_duplicates_for_one_id_group() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        let mut conflicting = operation.clone();
        conflicting.signature = tamper(conflicting.signature);
        assert!(matches!(
            ValidatedGovernanceClosure::validate(
                fixture.account(),
                [operation.clone(), operation.clone(), conflicting.clone()]
            ),
            Err(ValidatedGovernanceClosureError::GovernanceOperationIdCollision { .. })
        ));
        assert!(matches!(
            ValidatedGovernanceClosure::validate(
                fixture.account(),
                [conflicting, operation.clone(), operation]
            ),
            Err(ValidatedGovernanceClosureError::GovernanceOperationIdCollision { .. })
        ));
    }

    #[test]
    fn later_collision_wins_over_earlier_exact_duplicate_group() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let (earlier, later) = if first.unsigned.governance_op_id < second.unsigned.governance_op_id
        {
            (first, second)
        } else {
            (second, first)
        };
        let mut differing = later.clone();
        differing.signature = tamper(differing.signature);

        assert!(matches!(
            ValidatedGovernanceClosure::validate(
                fixture.account(),
                [earlier.clone(), earlier, later, differing]
            ),
            Err(ValidatedGovernanceClosureError::GovernanceOperationIdCollision { .. })
        ));
    }

    #[test]
    fn rejects_signature_tamper() {
        let fixture = Fixture::new();
        let mut operation = fixture.authorize(1, refs([]), 0);
        operation.signature = tamper(operation.signature);
        assert!(matches!(
            ValidatedGovernanceClosure::validate(fixture.account(), [operation]),
            Err(ValidatedGovernanceClosureError::RejectedGovernanceOperation { .. })
        ));
    }

    #[test]
    fn rejects_buffered_governance() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([GovernanceOpId::from_bytes([7; 32])]), 1);
        assert!(matches!(
            ValidatedGovernanceClosure::validate(fixture.account(), [operation]),
            Err(ValidatedGovernanceClosureError::CompleteGovernance(
                CompleteGovernanceError::Buffered
            ))
        ));
    }

    #[test]
    fn canonicalizes_permutations_deterministically() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let forward = ValidatedGovernanceClosure::validate(
            fixture.account(),
            [first.clone(), second.clone()],
        )
        .unwrap();
        let reverse =
            ValidatedGovernanceClosure::validate(fixture.account(), [second, first]).unwrap();

        assert_eq!(forward.operations(), reverse.operations());
        assert_eq!(forward.operation_ids(), reverse.operation_ids());
        assert_eq!(forward.manifest(), reverse.manifest());
        assert_eq!(
            forward.manifest_authority_commitment(),
            reverse.manifest_authority_commitment()
        );
        assert_eq!(
            forward.governance_cas_snapshot(),
            reverse.governance_cas_snapshot()
        );
    }

    #[test]
    fn union_subset_and_superset_alias_superset_without_validation_work() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let subset =
            ValidatedGovernanceClosure::validate(fixture.account(), [first.clone()]).unwrap();
        let superset =
            ValidatedGovernanceClosure::validate(fixture.account(), [first, second]).unwrap();

        reset_governance_validation_counts();
        let forward = subset.union(&superset).unwrap();
        let reverse = superset.union(&subset).unwrap();

        assert!(std::sync::Arc::ptr_eq(&forward.0, &superset.0));
        assert!(std::sync::Arc::ptr_eq(&reverse.0, &superset.0));
        assert_eq!(forward.operation_ids(), superset.operation_ids());
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts::default()
        );
    }

    #[test]
    fn union_divergent_closures_reduces_once_without_signature_checks() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let left =
            ValidatedGovernanceClosure::validate(fixture.account(), [first.clone()]).unwrap();
        let right =
            ValidatedGovernanceClosure::validate(fixture.account(), [second.clone()]).unwrap();
        let fresh =
            ValidatedGovernanceClosure::validate(fixture.account(), [first, second]).unwrap();

        reset_governance_validation_counts();
        let union = left.union(&right).unwrap();

        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 0,
                reductions: 1,
            }
        );
        assert_eq!(union.operations(), fresh.operations());
        assert_eq!(union.operation_ids(), fresh.operation_ids());
        assert_eq!(union.complete_governance(), fresh.complete_governance());
        assert_eq!(union.manifest(), fresh.manifest());
        assert_eq!(
            union.manifest_authority_commitment(),
            fresh.manifest_authority_commitment()
        );
        assert_eq!(union.manifest_catalog(), fresh.manifest_catalog());
        assert_eq!(union.validated_manifest(), fresh.validated_manifest());
        assert_eq!(
            union.trusted_manifest_anchor(),
            fresh.trusted_manifest_anchor()
        );
        assert_eq!(
            union.governance_cas_snapshot(),
            fresh.governance_cas_snapshot()
        );
    }

    #[test]
    fn union_rejects_account_mismatch() {
        let left_fixture = Fixture::new();
        let right_fixture = Fixture::from_mnemonic(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        );
        let left = ValidatedGovernanceClosure::validate(
            left_fixture.account(),
            [left_fixture.authorize(1, refs([]), 0)],
        )
        .unwrap();
        let right = ValidatedGovernanceClosure::validate(
            right_fixture.account(),
            [right_fixture.authorize(1, refs([]), 0)],
        )
        .unwrap();

        assert!(matches!(
            left.union(&right),
            Err(ValidatedGovernanceClosureUnionError::AccountMismatch { .. })
        ));
    }

    #[test]
    fn union_merge_keeps_the_stored_copy_of_a_re_signed_operation() {
        // Finding #5: the id does not cover the signature. Closures are validated before a
        // union, so both copies verified there; the merge keeps the left (stored) copy of the
        // same body by the same signer, in either order.
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        let mut re_signed = operation.clone();
        re_signed.signature = tamper(re_signed.signature);

        assert_eq!(
            merge_operations(
                std::slice::from_ref(&operation),
                std::slice::from_ref(&re_signed)
            )
            .unwrap(),
            vec![operation.clone()]
        );
        assert_eq!(
            merge_operations(
                std::slice::from_ref(&re_signed),
                std::slice::from_ref(&operation)
            )
            .unwrap(),
            vec![re_signed.clone()]
        );
        assert!(same_governance_operation(&operation, &re_signed));
    }

    #[test]
    fn union_merge_rejects_another_body_or_signer_under_one_id() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        let mut other_body = operation.clone();
        other_body.unsigned.id_body.logical_height += 1;
        let mut other_signer = operation.clone();
        other_signer.signer = hub_core::governance::GovernanceSigner::Device {
            signing_public_key: hub_core::wire::Ed25519PublicKey::from_bytes([7; 32]),
        };

        // Neither copy is the same operation, so the merge refuses it: another body under one
        // id, or a device signer on a root action, never encodes canonically.
        for conflicting in [other_body, other_signer] {
            assert!(!same_governance_operation(&operation, &conflicting));
            assert!(merge_operations(std::slice::from_ref(&operation), &[conflicting]).is_err());
        }
    }

    #[test]
    fn union_operand_permutations_are_deterministic() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let left = ValidatedGovernanceClosure::validate(fixture.account(), [first]).unwrap();
        let right = ValidatedGovernanceClosure::validate(fixture.account(), [second]).unwrap();

        let forward = left.union(&right).unwrap();
        let reverse = right.union(&left).unwrap();

        assert_eq!(forward.operations(), reverse.operations());
        assert_eq!(forward.manifest(), reverse.manifest());
        assert_eq!(
            forward.manifest_authority_commitment(),
            reverse.manifest_authority_commitment()
        );
        assert_eq!(forward.manifest_catalog(), reverse.manifest_catalog());
        assert_eq!(
            forward.trusted_manifest_anchor(),
            reverse.trusted_manifest_anchor()
        );
        assert_eq!(
            forward.governance_cas_snapshot(),
            reverse.governance_cas_snapshot()
        );
    }

    #[test]
    fn validation_small_limit_accepts_boundary_and_rejects_plus_one() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);

        assert!(
            ValidatedGovernanceClosure::validate_with_limit(fixture.account(), [first.clone()], 1,)
                .is_ok()
        );
        assert!(matches!(
            ValidatedGovernanceClosure::validate_with_limit(fixture.account(), [first, second], 1,),
            Err(ValidatedGovernanceClosureError::InputLimit {
                actual: 2,
                limit: 1,
            })
        ));
    }

    #[test]
    fn validation_small_limit_stops_iterator_at_limit_plus_one() {
        let fixture = Fixture::new();
        let operation = fixture.authorize(1, refs([]), 0);
        let consumed = Cell::new(0);
        let operations = std::iter::repeat_with(|| {
            consumed.set(consumed.get() + 1);
            operation.clone()
        });

        assert!(matches!(
            ValidatedGovernanceClosure::validate_with_limit(fixture.account(), operations, 2),
            Err(ValidatedGovernanceClosureError::InputLimit {
                actual: 3,
                limit: 2,
            })
        ));
        assert_eq!(consumed.get(), 3);
    }

    #[test]
    fn union_small_limit_accepts_boundary_and_rejects_before_reduction() {
        let fixture = Fixture::new();
        let first = fixture.authorize(1, refs([]), 0);
        let second = fixture.authorize(2, refs([]), 0);
        let left = ValidatedGovernanceClosure::validate(fixture.account(), [first]).unwrap();
        let right = ValidatedGovernanceClosure::validate(fixture.account(), [second]).unwrap();

        reset_governance_validation_counts();
        assert!(left.union_with_limit(&right, 2).is_ok());
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 0,
                reductions: 1,
            }
        );

        reset_governance_validation_counts();
        assert!(matches!(
            left.union_with_limit(&right, 1),
            Err(ValidatedGovernanceClosureUnionError::Closure(
                ValidatedGovernanceClosureError::InputLimit {
                    actual: 2,
                    limit: 1,
                },
            ))
        ));
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts::default()
        );
    }

    #[test]
    fn clones_alias_one_immutable_allocation() {
        let fixture = Fixture::new();
        let closure = ValidatedGovernanceClosure::validate(
            fixture.account(),
            [fixture.authorize(1, refs([]), 0)],
        )
        .unwrap();
        let clone = closure.clone();
        assert!(Arc::ptr_eq(&closure.0, &clone.0));
    }

    #[test]
    fn validates_513_operations_once_then_reuses_without_work() {
        let fixture = Fixture::new();
        reset_governance_validation_counts();
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account(), fixture.chain(513)).unwrap();
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 513,
                reductions: 1,
            }
        );

        let clone = closure.clone();
        let _ = clone.operations();
        let _ = clone.complete_governance();
        let _ = clone.manifest();
        let _ = clone.manifest_authority_commitment();
        let _ = clone.manifest_catalog();
        let _ = clone.validated_manifest();
        let _ = clone.trusted_manifest_anchor();
        let _ = clone.governance_cas_snapshot();
        assert_eq!(
            governance_validation_counts(),
            GovernanceValidationCounts {
                signature_checks: 513,
                reductions: 1,
            }
        );
    }

    struct Fixture {
        root: RootSigningKey,
    }

    impl Fixture {
        fn new() -> Self {
            Self::from_mnemonic(MNEMONIC)
        }

        fn from_mnemonic(mnemonic: &str) -> Self {
            Self {
                root: AccountMnemonic::import(mnemonic)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap(),
            }
        }

        fn account(&self) -> AccountId {
            self.root.account_id()
        }

        fn authorize(
            &self,
            marker: u16,
            parents: GovernanceRefs,
            logical_height: u64,
        ) -> GovernanceEnvelope {
            let device = device(marker);
            self.root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(device_id(marker).into_bytes()),
                    parents,
                    logical_height,
                )
                .unwrap()
        }

        fn chain(&self, length: usize) -> Vec<GovernanceEnvelope> {
            let mut operations = Vec::with_capacity(length);
            let mut previous = None;
            for index in 0..length {
                let marker = u16::try_from(index / 2 + 1).unwrap();
                let parents = previous.map_or_else(|| refs([]), |id| refs([id]));
                let operation = if index % 2 == 0 {
                    self.authorize(marker, parents, index as u64)
                } else {
                    self.root
                        .revoke_device(device_id(marker), 1, 0, None, parents, index as u64)
                        .unwrap()
                };
                previous = Some(operation.unsigned.governance_op_id);
                operations.push(operation);
            }
            operations
        }
    }

    struct ScriptEntropy {
        values: [[u8; 32]; 3],
        index: usize,
    }

    impl EntropySource for ScriptEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.values[self.index]);
            self.index += 1;
            Ok(())
        }
    }

    fn device(marker: u16) -> DeviceKeyBundle {
        let device_id = device_id(marker);
        let mut signing = device_id.into_bytes();
        signing[0] ^= 0xa5;
        let mut encryption = device_id.into_bytes();
        encryption[1] ^= 0x5a;
        DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [device_id.into_bytes(), signing, encryption],
                index: 0,
            },
        )
        .unwrap()
    }

    fn device_id(marker: u16) -> DeviceId {
        let mut bytes = [0_u8; 32];
        bytes[..2].copy_from_slice(&marker.to_be_bytes());
        bytes[31] = 1;
        DeviceId::from_bytes(bytes)
    }

    fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
        GovernanceRefs::new(ids.into()).unwrap()
    }

    fn tamper(signature: Ed25519Signature) -> Ed25519Signature {
        let mut bytes = signature.into_bytes();
        bytes[0] ^= 1;
        Ed25519Signature::from_bytes(bytes)
    }
}
