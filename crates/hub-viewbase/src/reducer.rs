use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, DeviceId, OperationId},
    limits::TRUSTED_SOURCE_HEADS,
    view::{
        AccountReductionIdBody, AccountReductionSnapshot, ReducedContactViews, SpaceDirectoryViews,
        TrustedSourceHead, TrustedSourceHeads, derive_account_view_id,
    },
    wire::WireVersion,
};

use crate::{
    checkpoint::{AppliedAccountCheckpoint, RotationOperationClass},
    contacts::{ContactProjection, ContactProjectionError, project_contacts_with_causal},
    domain::{
        DecodedDomainBody, DeviceFeatureProjection, DocumentCatalog, DomainDecodeResult,
        decode_domain_operation_iter, latest_device_features,
    },
    error::ManifestError,
    external_evidence::ExternalContactEvidenceCatalog,
    governance::CompleteGovernance,
    profile::{
        ProfileReduceError, ProfileReduction, ProfileRotation, reduce_profile_with_external_causal,
        reduce_profile_with_rotation,
    },
    source::SourceReduction,
    space_directory::{SpaceDirectoryReduction, reduce_space_directory},
};

pub const MAX_ACCOUNT_SOURCE_OPERATIONS: usize = 1_000_000;

#[derive(Clone, Copy)]
struct AccountLimits {
    max_source_selectors: usize,
    max_source_evidence: usize,
    max_domain_evidence: usize,
}

impl AccountLimits {
    const PRODUCTION: Self = Self {
        max_source_selectors: TRUSTED_SOURCE_HEADS,
        max_source_evidence: MAX_ACCOUNT_SOURCE_OPERATIONS,
        max_domain_evidence: MAX_ACCOUNT_SOURCE_OPERATIONS,
    };
}

pub struct AccountReducerInput<'a> {
    pub account_id: AccountId,
    pub governance: &'a CompleteGovernance,
    pub sources: &'a [SourceReduction],
    pub documents: &'a DocumentCatalog,
    pub external_contacts: &'a ExternalContactEvidenceCatalog,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountReduction {
    snapshot: AccountReductionSnapshot,
    domain: DomainDecodeResult,
    profile: ProfileReduction,
    contacts: ContactProjection,
    space_directory: SpaceDirectoryReduction,
    accepted_source_operations: BTreeSet<OperationId>,
    device_features: BTreeMap<(DeviceId, u32), DeviceFeatureProjection>,
}

impl AccountReduction {
    /// Pure AL6 eligibility from the latest accepted declarations of every device
    /// in this reduction's current validated manifest. This does not authorize a
    /// write: the producer must recheck source heads, document revisions and the
    /// evidence/manifest CAS in its atomic publication transaction.
    pub fn core_rotation_readiness(
        &self,
        governance: &CompleteGovernance,
    ) -> Result<CoreRotationReadiness, CoreRotationGateError> {
        let manifest = governance
            .reduction()
            .manifest
            .as_ref()
            .map_err(|error| CoreRotationGateError::Manifest(error.clone()))?;
        if governance.reduction().account_id != self.snapshot.id_body.account_id
            || manifest != &self.snapshot.id_body.manifest
        {
            return Err(CoreRotationGateError::StaleGovernance);
        }
        if manifest.id_body.active_devices.as_slice().is_empty() {
            return Err(CoreRotationGateError::Manifest(
                ManifestError::ZeroActiveDevices,
            ));
        }
        let mut declarations = BTreeMap::new();
        for device in manifest.id_body.active_devices.as_slice() {
            let selector = (device.device_id, device.device_generation);
            let declaration = self
                .device_features
                .get(&selector)
                .filter(|declaration| self.accepts_source_operation(declaration.operation_id))
                .ok_or(CoreRotationGateError::MissingDeclaration {
                    device_id: device.device_id,
                    device_generation: device.device_generation,
                })?;
            if declaration.features & hub_core::domain::DEVICE_FEATURE_CORE_ROTATION_V1 == 0 {
                return Err(CoreRotationGateError::Unsupported {
                    device_id: device.device_id,
                    device_generation: device.device_generation,
                    operation_id: declaration.operation_id,
                });
            }
            declarations.insert(selector, declaration.clone());
        }
        Ok(CoreRotationReadiness {
            manifest_id: manifest.manifest_id,
            declarations,
        })
    }

    pub fn device_features(&self) -> &BTreeMap<(DeviceId, u32), DeviceFeatureProjection> {
        &self.device_features
    }
    #[must_use]
    pub fn snapshot(&self) -> &AccountReductionSnapshot {
        &self.snapshot
    }

    #[must_use]
    pub fn domain(&self) -> &DomainDecodeResult {
        &self.domain
    }

    #[must_use]
    pub fn profile(&self) -> &ProfileReduction {
        &self.profile
    }

    #[must_use]
    pub fn contacts(&self) -> &ContactProjection {
        &self.contacts
    }

    #[must_use]
    pub fn space_directory(&self) -> &SpaceDirectoryReduction {
        &self.space_directory
    }

    #[must_use]
    pub fn accepts_source_operation(&self, operation_id: OperationId) -> bool {
        self.accepted_source_operations.contains(&operation_id)
    }
}

/// Snapshot of the accepted declarations that made the pure gate pass.
/// Never a substitute for the producer's transactional head/document/evidence CAS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreRotationReadiness {
    manifest_id: hub_core::ids::ManifestId,
    declarations: BTreeMap<(DeviceId, u32), DeviceFeatureProjection>,
}

impl CoreRotationReadiness {
    pub fn manifest_id(&self) -> hub_core::ids::ManifestId {
        self.manifest_id
    }
    pub fn declarations(&self) -> &BTreeMap<(DeviceId, u32), DeviceFeatureProjection> {
        &self.declarations
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CoreRotationGateError {
    #[error("rotation gate was checked against different current governance")]
    StaleGovernance,
    #[error("rotation gate cannot obtain a current manifest: {0}")]
    Manifest(ManifestError),
    #[error(
        "current device {device_id:?} generation {device_generation} has no accepted feature declaration"
    )]
    MissingDeclaration {
        device_id: DeviceId,
        device_generation: u32,
    },
    #[error(
        "current device {device_id:?} generation {device_generation} cleared rotation support in {operation_id:?}"
    )]
    Unsupported {
        device_id: DeviceId,
        device_generation: u32,
        operation_id: OperationId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountReduceError {
    #[error("rotating checkpoint belongs to another account or its source does not accept it")]
    RotationAuthorityUnavailable,
    #[error("rotating checkpoint current set is not completely present")]
    RotationCurrentSetMissing,
    #[error("source operation lacks an account-core descriptor for the rotation barrier")]
    RotationDescriptorMissing,
    #[error("governance reduction belongs to another account")]
    GovernanceAccountMismatch,
    #[error("document catalog belongs to another account")]
    DocumentAccountMismatch,
    #[error("external contact evidence includes the account being reduced")]
    SelfExternalEvidence,
    #[error("combined local and external domain evidence exceeds limit: {actual} > {limit}")]
    DomainEvidenceLimit { actual: usize, limit: usize },
    #[error("source reduction was produced against another governance manifest")]
    StaleSourceReduction,
    #[error("current governance cannot produce a manifest: {0}")]
    Manifest(#[from] ManifestError),
    #[error("source selector count exceeds limit: {actual} > {limit}")]
    SourceSelectorLimit { actual: usize, limit: usize },
    #[error("source evidence count exceeds limit: {actual} > {limit}")]
    SourceEvidenceLimit { actual: usize, limit: usize },
    #[error("source reduction belongs to another account")]
    SourceAccountMismatch,
    #[error("source selector is duplicated")]
    DuplicateSourceSelector,
    #[error("accepted operation {operation_id:?} does not match its source selector")]
    SourceSelectorMismatch { operation_id: OperationId },
    #[error("accepted operation {operation_id:?} appears in multiple source reductions")]
    DuplicateAcceptedOperation { operation_id: OperationId },
    #[error(transparent)]
    Profile(#[from] ProfileReduceError),
    #[error(transparent)]
    Contacts(#[from] ContactProjectionError),
    #[error("account snapshot exceeds a bounded vector limit")]
    SnapshotLimit,
    #[error("account view identifier encoding failed")]
    ViewIdEncoding,
    #[error("constructed account snapshot failed integrity validation")]
    InvalidSnapshot,
}

#[must_use = "account reduction failures must not be ignored"]
pub fn reduce_account(
    input: AccountReducerInput<'_>,
) -> Result<AccountReduction, AccountReduceError> {
    reduce_account_with_limits(input, AccountLimits::PRODUCTION)
}

fn reduce_account_with_limits(
    input: AccountReducerInput<'_>,
    limits: AccountLimits,
) -> Result<AccountReduction, AccountReduceError> {
    reduce_account_inner(input, limits, None)
}

/// Only a checkpoint produced by verified source reduction can supply this barrier.
pub fn reduce_account_with_rotation(
    input: AccountReducerInput<'_>,
    checkpoint: &AppliedAccountCheckpoint,
) -> Result<AccountReduction, AccountReduceError> {
    reduce_account_inner(input, AccountLimits::PRODUCTION, Some(checkpoint))
}

fn reduce_account_inner(
    input: AccountReducerInput<'_>,
    limits: AccountLimits,
    rotation: Option<&AppliedAccountCheckpoint>,
) -> Result<AccountReduction, AccountReduceError> {
    let governance = input.governance.reduction();
    if governance.account_id != input.account_id {
        return Err(AccountReduceError::GovernanceAccountMismatch);
    }
    if input.documents.account_id() != input.account_id {
        return Err(AccountReduceError::DocumentAccountMismatch);
    }
    enforce_source_selector_limit(input.sources.len(), limits.max_source_selectors)?;

    let evidence_count = input.sources.iter().fold(0usize, |total, source| {
        total
            .saturating_add(source.accepted().len())
            .saturating_add(source.buffered().len())
            .saturating_add(source.rejected().len())
    });
    enforce_source_evidence_limit(evidence_count, limits.max_source_evidence)?;

    let manifest = governance.manifest.clone()?;
    let source_heads = collect_sources(input.account_id, manifest.manifest_id, input.sources)?;
    let accepted_source_operations: BTreeSet<_> = input
        .sources
        .iter()
        .flat_map(|source| source.accepted().iter())
        .map(|accepted| accepted.operation().unsigned.operation_id)
        .collect();
    // A rotating checkpoint is authoritative while its own source accepts it, as every operation
    // its device signed before a revocation froze it is.
    let rotation = rotation.filter(|checkpoint| checkpoint.core_generation() >= 2);
    if rotation.is_some_and(|checkpoint| {
        checkpoint.account_id() != input.account_id
            || !accepted_source_operations.contains(&checkpoint.operation_id())
    }) {
        return Err(AccountReduceError::RotationAuthorityUnavailable);
    }
    let accepted_count = input.sources.iter().fold(0usize, |total, source| {
        total.saturating_add(source.accepted().len())
    });
    enforce_domain_evidence_limit(
        accepted_count,
        input.external_contacts.causal_nodes().len(),
        limits.max_domain_evidence,
    )?;
    let mut domain = decode_domain_operation_iter(
        input.account_id,
        input
            .sources
            .iter()
            .flat_map(|source| source.accepted().iter()),
        input.documents,
    );
    if input
        .external_contacts
        .provenance()
        .iter()
        .any(|source| source.account_id == input.account_id)
    {
        return Err(AccountReduceError::SelfExternalEvidence);
    }
    let mut profile_rotation = ProfileRotation::default();
    if let Some(checkpoint) = rotation {
        let current = checkpoint
            .rotating_current_ids()
            .ok_or(AccountReduceError::RotationCurrentSetMissing)?;
        if !current.is_subset(&accepted_source_operations) {
            return Err(AccountReduceError::RotationCurrentSetMissing);
        }
        let mut classes = BTreeMap::new();
        for accepted in input
            .sources
            .iter()
            .flat_map(|source| source.accepted().iter())
        {
            let op = accepted.operation();
            // Account source chains can also contain operations of other documents, such as
            // retired activity; those are outside this checkpoint's rotating core barrier.
            if input
                .documents
                .descriptor(op.unsigned.id_body.document_id)
                .is_none_or(|descriptor| {
                    descriptor.document_kind != hub_core::wire::DocumentKind::ACCOUNT_CORE
                })
            {
                continue;
            }
            let class = checkpoint
                .classify(op, input.documents)
                .ok_or(AccountReduceError::RotationDescriptorMissing)?;
            let id = op.unsigned.operation_id;
            classes.insert(id, class);
            match class {
                RotationOperationClass::CoveredCurrent => {}
                RotationOperationClass::CoveredSuperseded => {
                    profile_rotation.ignored.insert(id);
                }
                RotationOperationClass::Late => {}
                RotationOperationClass::New => {
                    profile_rotation.new.insert(id);
                }
            }
        }
        for op in &mut domain.decoded {
            let id = op.operation().unsigned.operation_id;
            match classes.get(&id) {
                Some(RotationOperationClass::CoveredCurrent) => {
                    op.anchor_at_checkpoint(current);
                    if matches!(op.body(), DecodedDomainBody::ProfileSet(_)) {
                        profile_rotation.current.insert(id);
                        profile_rotation.heads.insert(id);
                    }
                }
                Some(RotationOperationClass::Late)
                    if matches!(op.body(), DecodedDomainBody::ProfileSet(_)) =>
                {
                    profile_rotation.late.insert(id);
                }
                _ => {}
            }
        }
        for op in &domain.decoded {
            if profile_rotation
                .current
                .contains(&op.operation().unsigned.operation_id)
                && let DecodedDomainBody::ProfileSet(profile) = op.body()
            {
                for parent in profile.profile_parents.as_slice() {
                    profile_rotation.heads.remove(parent);
                }
            }
        }
        for node in &mut domain.causal_nodes {
            if matches!(
                classes.get(&node.operation_id()),
                Some(RotationOperationClass::CoveredCurrent)
            ) {
                node.anchor_at_checkpoint(current);
            }
        }
        domain.decoded.retain(|op| {
            !profile_rotation
                .ignored
                .contains(&op.operation().unsigned.operation_id)
        });
    }
    let profile = if rotation.is_some() {
        reduce_profile_with_rotation(
            input.account_id,
            &domain.decoded,
            input.external_contacts.operations(),
            &domain.causal_nodes,
            input.external_contacts.causal_nodes(),
            &profile_rotation,
        )?
    } else {
        reduce_profile_with_external_causal(
            input.account_id,
            &domain.decoded,
            input.external_contacts.operations(),
            &domain.causal_nodes,
            input.external_contacts.causal_nodes(),
        )?
    };
    let contacts = project_contacts_with_causal(
        input.account_id,
        &domain.decoded,
        input.external_contacts.operations(),
        &domain.causal_nodes,
        input.external_contacts.causal_nodes(),
    )?;
    let space_directory = reduce_space_directory(input.account_id, &domain.decoded);
    let id_body = AccountReductionIdBody {
        version: WireVersion::new(),
        account_id: input.account_id,
        manifest,
        source_heads: TrustedSourceHeads::new(source_heads)
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
        profile: profile.profile.clone(),
        contacts: ReducedContactViews::new(contacts.contacts.clone())
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
        space_directory: SpaceDirectoryViews::new(space_directory.entries().to_vec())
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
    };
    let snapshot = AccountReductionSnapshot {
        version: WireVersion::new(),
        view_id: derive_account_view_id(&id_body)
            .map_err(|_| AccountReduceError::ViewIdEncoding)?,
        id_body,
    };
    snapshot
        .validate_integrity()
        .map_err(|_| AccountReduceError::InvalidSnapshot)?;

    Ok(AccountReduction {
        device_features: latest_device_features(&domain.decoded),
        snapshot,
        domain,
        profile,
        contacts,
        space_directory,
        accepted_source_operations,
    })
}

fn collect_sources(
    account_id: AccountId,
    governance_manifest_id: hub_core::ids::ManifestId,
    sources: &[SourceReduction],
) -> Result<Vec<TrustedSourceHead>, AccountReduceError> {
    let mut selectors = BTreeSet::new();
    let mut operation_ids = BTreeSet::new();
    let mut heads = Vec::new();

    for source in sources {
        if source.account_id() != account_id {
            return Err(AccountReduceError::SourceAccountMismatch);
        }
        if source.governance_manifest_id() != Some(governance_manifest_id) {
            return Err(AccountReduceError::StaleSourceReduction);
        }
        let selector = (source.device_id(), source.device_generation());
        if !selectors.insert(selector) {
            return Err(AccountReduceError::DuplicateSourceSelector);
        }

        let mut head: Option<(u64, OperationId)> = None;
        for accepted_operation in source.accepted() {
            let operation = accepted_operation.operation();
            let body = &operation.unsigned.id_body;
            if body.account_id != account_id
                || body.author_device_id != source.device_id()
                || body.author_device_generation != source.device_generation()
            {
                return Err(AccountReduceError::SourceSelectorMismatch {
                    operation_id: operation.unsigned.operation_id,
                });
            }
            if !operation_ids.insert(operation.unsigned.operation_id) {
                return Err(AccountReduceError::DuplicateAcceptedOperation {
                    operation_id: operation.unsigned.operation_id,
                });
            }
            let candidate = (body.source_seq, operation.unsigned.operation_id);
            head = Some(head.map_or(candidate, |current| current.max(candidate)));
        }
        // A covered head stands for the pruned activity operations up to it, so a store with and
        // without them holds the same heads.
        if let Some(covered) = source.covered() {
            let candidate = (covered.source_seq, covered.operation_id);
            head = Some(head.map_or(candidate, |current| current.max(candidate)));
        }
        if let Some((source_seq, operation_id)) = head {
            heads.push(TrustedSourceHead {
                device_id: source.device_id(),
                device_generation: source.device_generation(),
                source_seq,
                operation_id,
            });
        }
    }

    heads.sort_by_key(|head| (head.device_id, head.device_generation));
    Ok(heads)
}

fn enforce_source_selector_limit(
    actual: usize,
    max_source_selectors: usize,
) -> Result<(), AccountReduceError> {
    if actual > max_source_selectors {
        return Err(AccountReduceError::SourceSelectorLimit {
            actual,
            limit: max_source_selectors,
        });
    }
    Ok(())
}

fn enforce_source_evidence_limit(
    actual: usize,
    max_source_evidence: usize,
) -> Result<(), AccountReduceError> {
    if actual > max_source_evidence {
        return Err(AccountReduceError::SourceEvidenceLimit {
            actual,
            limit: max_source_evidence,
        });
    }
    Ok(())
}

fn enforce_domain_evidence_limit(
    local_accepted: usize,
    external_contacts: usize,
    max_domain_evidence: usize,
) -> Result<(), AccountReduceError> {
    let actual = local_accepted.saturating_add(external_contacts);
    if actual > max_domain_evidence {
        return Err(AccountReduceError::DomainEvidenceLimit {
            actual,
            limit: max_domain_evidence,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        governance::{
            DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
            derive_operation_id,
        },
        ids::{DeviceId, DocumentId, MailboxInboxId, ManifestId, ScopeId},
        manifest::{ActiveDevices, ManifestIdBody, derive_manifest_id},
        wire::{DeviceOperationKind, Ed25519Signature, WireVersion},
    };

    fn fixture_manifest(account_id: AccountId) -> hub_core::manifest::DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([9; 32]),
        };
        hub_core::manifest::DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn accepted_operation(
        account_id: AccountId,
        device_id: DeviceId,
        manifest_id: ManifestId,
    ) -> SignedOp {
        let id_body = OperationIdBody {
            version: WireVersion::new(),
            account_id,
            scope_id: ScopeId::from_bytes([1; 32]),
            document_id: DocumentId::from_bytes([2; 32]),
            author_device_id: device_id,
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(Vec::new()).unwrap(),
        };
        SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            },
            device_signature: Ed25519Signature::from_bytes([3; 64]),
        }
    }

    fn reduce_fixture(
        account_id: AccountId,
        governance: &CompleteGovernance,
        sources: &[SourceReduction],
        documents: &DocumentCatalog,
        external_contacts: &ExternalContactEvidenceCatalog,
        limits: AccountLimits,
    ) -> Result<AccountReduction, AccountReduceError> {
        reduce_account_with_limits(
            AccountReducerInput {
                account_id,
                governance,
                sources,
                documents,
                external_contacts,
            },
            limits,
        )
    }

    #[test]
    fn account_source_limits_accept_boundary_and_reject_plus_one() {
        assert_eq!(
            enforce_source_selector_limit(TRUSTED_SOURCE_HEADS, TRUSTED_SOURCE_HEADS),
            Ok(())
        );
        assert!(matches!(
            enforce_source_selector_limit(TRUSTED_SOURCE_HEADS + 1, TRUSTED_SOURCE_HEADS),
            Err(AccountReduceError::SourceSelectorLimit { .. })
        ));
        assert_eq!(
            enforce_source_evidence_limit(
                MAX_ACCOUNT_SOURCE_OPERATIONS,
                MAX_ACCOUNT_SOURCE_OPERATIONS,
            ),
            Ok(())
        );
        assert!(matches!(
            enforce_source_evidence_limit(
                MAX_ACCOUNT_SOURCE_OPERATIONS + 1,
                MAX_ACCOUNT_SOURCE_OPERATIONS,
            ),
            Err(AccountReduceError::SourceEvidenceLimit { .. })
        ));
        assert_eq!(
            enforce_domain_evidence_limit(
                MAX_ACCOUNT_SOURCE_OPERATIONS - 1,
                1,
                MAX_ACCOUNT_SOURCE_OPERATIONS,
            ),
            Ok(())
        );
        assert!(matches!(
            enforce_domain_evidence_limit(
                MAX_ACCOUNT_SOURCE_OPERATIONS,
                1,
                MAX_ACCOUNT_SOURCE_OPERATIONS,
            ),
            Err(AccountReduceError::DomainEvidenceLimit { .. })
        ));
    }

    #[test]
    fn full_account_reducer_enforces_injected_selector_source_and_domain_limits() {
        let account_id = AccountId::from_bytes([7; 32]);
        let manifest = fixture_manifest(account_id);
        let governance = CompleteGovernance::from_test_manifest(account_id, manifest.clone());
        let documents = DocumentCatalog::new(account_id, &[]).unwrap();
        let external = ExternalContactEvidenceCatalog::empty();
        let first_device = DeviceId::from_bytes([1; 32]);
        let second_device = DeviceId::from_bytes([2; 32]);
        let buffered = SourceReduction::from_test_evidence(
            account_id,
            first_device,
            manifest.manifest_id,
            Vec::new(),
            1,
        );
        let empty = SourceReduction::from_test_evidence(
            account_id,
            second_device,
            manifest.manifest_id,
            Vec::new(),
            0,
        );
        let exact = AccountLimits {
            max_source_selectors: 2,
            max_source_evidence: 1,
            max_domain_evidence: 0,
        };

        assert!(
            reduce_fixture(
                account_id,
                &governance,
                &[buffered.clone(), empty.clone()],
                &documents,
                &external,
                exact,
            )
            .is_ok()
        );
        assert_eq!(
            reduce_fixture(
                account_id,
                &governance,
                &[buffered.clone(), empty],
                &documents,
                &external,
                AccountLimits {
                    max_source_selectors: 1,
                    ..exact
                },
            ),
            Err(AccountReduceError::SourceSelectorLimit {
                actual: 2,
                limit: 1,
            })
        );
        assert_eq!(
            reduce_fixture(
                account_id,
                &governance,
                std::slice::from_ref(&buffered),
                &documents,
                &external,
                AccountLimits {
                    max_source_evidence: 0,
                    ..exact
                },
            ),
            Err(AccountReduceError::SourceEvidenceLimit {
                actual: 1,
                limit: 0,
            })
        );

        let accepted = SourceReduction::from_test_evidence(
            account_id,
            first_device,
            manifest.manifest_id,
            vec![accepted_operation(
                account_id,
                first_device,
                manifest.manifest_id,
            )],
            0,
        );
        assert!(
            reduce_fixture(
                account_id,
                &governance,
                std::slice::from_ref(&accepted),
                &documents,
                &external,
                AccountLimits {
                    max_source_selectors: 1,
                    max_source_evidence: 1,
                    max_domain_evidence: 1,
                },
            )
            .is_ok()
        );
        assert_eq!(
            reduce_fixture(
                account_id,
                &governance,
                std::slice::from_ref(&accepted),
                &documents,
                &external,
                AccountLimits {
                    max_source_selectors: 1,
                    max_source_evidence: 1,
                    max_domain_evidence: 0,
                },
            ),
            Err(AccountReduceError::DomainEvidenceLimit {
                actual: 1,
                limit: 0,
            })
        );

        assert_eq!(
            reduce_account(AccountReducerInput {
                account_id,
                governance: &governance,
                sources: &[],
                documents: &documents,
                external_contacts: &external,
            }),
            reduce_fixture(
                account_id,
                &governance,
                &[],
                &documents,
                &external,
                AccountLimits::PRODUCTION,
            )
        );
    }
}
