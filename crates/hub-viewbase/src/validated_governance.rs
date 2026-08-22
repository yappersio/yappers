use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    ids::{AccountId, GovernanceOpId},
    manifest::DeviceManifest,
    manifest_authority::{ManifestAuthorityCommitment, ManifestAuthorityShapeError},
};

use crate::governance::MAX_GOVERNANCE_OPERATIONS;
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
    operations: Arc<[RootGovernanceEnvelope]>,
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

impl ValidatedGovernanceClosure {
    /// Validates one complete account closure once and retains every reusable authority artifact.
    pub fn validate(
        account_id: AccountId,
        operations: impl IntoIterator<Item = RootGovernanceEnvelope>,
    ) -> Result<Self, ValidatedGovernanceClosureError> {
        let mut operations = operations
            .into_iter()
            .take(MAX_GOVERNANCE_OPERATIONS + 1)
            .collect::<Vec<_>>();
        if operations.len() > MAX_GOVERNANCE_OPERATIONS {
            return Err(ValidatedGovernanceClosureError::InputLimit {
                actual: operations.len(),
                limit: MAX_GOVERNANCE_OPERATIONS,
            });
        }
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        reject_duplicate_ids(&operations)?;

        let complete_governance = validate_complete_governance(account_id, &operations)?;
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
        let governance_cas_snapshot = governance_cas_snapshot(&manifest);

        Ok(Self(Arc::new(ValidatedGovernanceClosureInner {
            account_id,
            operations: Arc::from(operations),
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
    pub fn operations(&self) -> &[RootGovernanceEnvelope] {
        &self.0.operations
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
}

fn reject_duplicate_ids(
    operations: &[RootGovernanceEnvelope],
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

fn governance_cas_snapshot(manifest: &DeviceManifest) -> GovernanceCasSnapshot {
    let bytes = encode_canonical_body(manifest).expect("validated manifest is canonical");
    GovernanceCasSnapshot::Current {
        manifest_id: manifest.manifest_id,
        manifest_generation: manifest.id_body.generation,
        governance_heads: manifest.id_body.governance_heads.clone(),
        commitment_fingerprint: blake3::derive_key(GOVERNANCE_CAS_FINGERPRINT_DOMAIN, &bytes),
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId},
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
            &governance_cas_snapshot(closure.manifest())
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
        conflicting.root_signature = tamper(conflicting.root_signature);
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
        differing.root_signature = tamper(differing.root_signature);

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
        operation.root_signature = tamper(operation.root_signature);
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
        mailbox: MailboxInboxId,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                root: AccountMnemonic::import(MNEMONIC)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap(),
                mailbox: MailboxInboxId::from_bytes([8; 32]),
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
        ) -> RootGovernanceEnvelope {
            let device = device(marker);
            self.root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(device_id(marker).into_bytes()),
                    self.mailbox,
                    parents,
                    logical_height,
                )
                .unwrap()
        }

        fn chain(&self, length: usize) -> Vec<RootGovernanceEnvelope> {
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
