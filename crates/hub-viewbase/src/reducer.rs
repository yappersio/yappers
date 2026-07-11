use std::collections::BTreeSet;

use hub_core::{
    ids::{AccountId, OperationId},
    limits::TRUSTED_SOURCE_HEADS,
    view::{
        AccountViewIdBodyV1, AccountViewSnapshotV1, ActivityViewsV1, ContactViewsV1,
        TrustedSourceHeadV1, TrustedSourceHeadsV1, derive_account_view_id,
    },
    wire::WireVersionV1,
};

use crate::{
    activity::{ActivityProjection, project_activity},
    contacts::{ContactProjection, ContactProjectionError, project_contacts},
    domain::{DocumentCatalog, DomainDecodeResult, decode_domain_operation_iter},
    error::ManifestError,
    external_evidence::ExternalContactEvidenceCatalog,
    governance::CompleteGovernance,
    profile::{ProfileReduceError, ProfileReduction, reduce_profile_with_external},
    source::SourceReduction,
};

pub const MAX_ACCOUNT_SOURCE_OPERATIONS: usize = 1_000_000;

pub struct AccountReducerInput<'a> {
    pub account_id: AccountId,
    pub governance: &'a CompleteGovernance,
    pub sources: &'a [SourceReduction],
    pub documents: &'a DocumentCatalog,
    pub external_contacts: &'a ExternalContactEvidenceCatalog,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountReduction {
    snapshot: AccountViewSnapshotV1,
    domain: DomainDecodeResult,
    profile: ProfileReduction,
    contacts: ContactProjection,
    activity: ActivityProjection,
    contact_operation_indices: Vec<usize>,
}

impl AccountReduction {
    #[must_use]
    pub fn snapshot(&self) -> &AccountViewSnapshotV1 {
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
    pub fn activity(&self) -> &ActivityProjection {
        &self.activity
    }

    pub(crate) fn contact_evidence(
        &self,
    ) -> impl Iterator<Item = &crate::domain::DecodedDomainOperation> {
        self.contact_operation_indices
            .iter()
            .map(|index| &self.domain.decoded[*index])
    }

    pub(crate) fn contact_evidence_len(&self) -> usize {
        self.contact_operation_indices.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountReduceError {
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
    let governance = input.governance.reduction();
    if governance.account_id != input.account_id {
        return Err(AccountReduceError::GovernanceAccountMismatch);
    }
    if input.documents.account_id() != input.account_id {
        return Err(AccountReduceError::DocumentAccountMismatch);
    }
    enforce_source_selector_limit(input.sources.len())?;

    let evidence_count = input.sources.iter().fold(0usize, |total, source| {
        total
            .saturating_add(source.accepted().len())
            .saturating_add(source.buffered().len())
            .saturating_add(source.rejected().len())
    });
    enforce_source_evidence_limit(evidence_count)?;

    let manifest = governance.manifest.clone()?;
    let source_heads = collect_sources(input.account_id, manifest.manifest_id, input.sources)?;
    let accepted_count = input.sources.iter().fold(0usize, |total, source| {
        total.saturating_add(source.accepted().len())
    });
    enforce_domain_evidence_limit(accepted_count, input.external_contacts.operations().len())?;
    let domain = decode_domain_operation_iter(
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
    let profile = reduce_profile_with_external(
        input.account_id,
        &domain.decoded,
        input.external_contacts.operations(),
    )?;
    let contacts = project_contacts(
        input.account_id,
        &domain.decoded,
        input.external_contacts.operations(),
    )?;
    let activity = project_activity(input.account_id, &domain.decoded);
    let contact_operation_indices = domain
        .decoded
        .iter()
        .enumerate()
        .filter_map(|(index, operation)| {
            (!matches!(
                operation.body(),
                crate::domain::DecodedDomainBody::ProfileSet(_)
                    | crate::domain::DecodedDomainBody::PacketActivity(_)
            ))
            .then_some(index)
        })
        .collect();

    let id_body = AccountViewIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: input.account_id,
        manifest,
        source_heads: TrustedSourceHeadsV1::new(source_heads)
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
        profile: profile.profile.clone(),
        contacts: ContactViewsV1::new(contacts.contacts.clone())
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
        activity: ActivityViewsV1::new(activity.activity.clone())
            .map_err(|_| AccountReduceError::SnapshotLimit)?,
    };
    let snapshot = AccountViewSnapshotV1 {
        version: WireVersionV1::new(),
        view_id: derive_account_view_id(&id_body)
            .map_err(|_| AccountReduceError::ViewIdEncoding)?,
        id_body,
    };
    snapshot
        .validate_integrity()
        .map_err(|_| AccountReduceError::InvalidSnapshot)?;

    Ok(AccountReduction {
        snapshot,
        domain,
        profile,
        contacts,
        activity,
        contact_operation_indices,
    })
}

fn collect_sources(
    account_id: AccountId,
    governance_manifest_id: hub_core::ids::ManifestId,
    sources: &[SourceReduction],
) -> Result<Vec<TrustedSourceHeadV1>, AccountReduceError> {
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
        if let Some((source_seq, operation_id)) = head {
            heads.push(TrustedSourceHeadV1 {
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

fn enforce_source_selector_limit(actual: usize) -> Result<(), AccountReduceError> {
    if actual > TRUSTED_SOURCE_HEADS {
        return Err(AccountReduceError::SourceSelectorLimit {
            actual,
            limit: TRUSTED_SOURCE_HEADS,
        });
    }
    Ok(())
}

fn enforce_source_evidence_limit(actual: usize) -> Result<(), AccountReduceError> {
    if actual > MAX_ACCOUNT_SOURCE_OPERATIONS {
        return Err(AccountReduceError::SourceEvidenceLimit {
            actual,
            limit: MAX_ACCOUNT_SOURCE_OPERATIONS,
        });
    }
    Ok(())
}

fn enforce_domain_evidence_limit(
    local_accepted: usize,
    external_contacts: usize,
) -> Result<(), AccountReduceError> {
    let actual = local_accepted.saturating_add(external_contacts);
    if actual > MAX_ACCOUNT_SOURCE_OPERATIONS {
        return Err(AccountReduceError::DomainEvidenceLimit {
            actual,
            limit: MAX_ACCOUNT_SOURCE_OPERATIONS,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_source_limits_accept_boundary_and_reject_plus_one() {
        assert_eq!(enforce_source_selector_limit(TRUSTED_SOURCE_HEADS), Ok(()));
        assert!(matches!(
            enforce_source_selector_limit(TRUSTED_SOURCE_HEADS + 1),
            Err(AccountReduceError::SourceSelectorLimit { .. })
        ));
        assert_eq!(
            enforce_source_evidence_limit(MAX_ACCOUNT_SOURCE_OPERATIONS),
            Ok(())
        );
        assert!(matches!(
            enforce_source_evidence_limit(MAX_ACCOUNT_SOURCE_OPERATIONS + 1),
            Err(AccountReduceError::SourceEvidenceLimit { .. })
        ));
        assert_eq!(
            enforce_domain_evidence_limit(MAX_ACCOUNT_SOURCE_OPERATIONS - 1, 1),
            Ok(())
        );
        assert!(matches!(
            enforce_domain_evidence_limit(MAX_ACCOUNT_SOURCE_OPERATIONS, 1),
            Err(AccountReduceError::DomainEvidenceLimit { .. })
        ));
    }
}
