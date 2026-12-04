//! Canonical account governance admission and trusted stored-evidence projection.

use super::*;

pub fn reduce_governance(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<GovernanceReduction, GovernanceReduceError> {
    reduce_admitted(
        account_id,
        operations.len(),
        operations.iter(),
        GovernanceAdmission::VerifyCrypto,
    )
}

pub(crate) fn reduce_trusted_governance(
    account_id: AccountId,
    operations: &[&GovernanceEnvelope],
) -> Result<GovernanceReduction, GovernanceReduceError> {
    reduce_admitted(
        account_id,
        operations.len(),
        operations.iter().copied(),
        GovernanceAdmission::TrustedCatalog,
    )
}

#[derive(Clone, Copy)]
pub(super) enum GovernanceAdmission {
    VerifyCrypto,
    TrustedCatalog,
}

pub(super) fn reduce_admitted<'a>(
    account_id: AccountId,
    count: usize,
    operations: impl IntoIterator<Item = &'a GovernanceEnvelope>,
    admission: GovernanceAdmission,
) -> Result<GovernanceReduction, GovernanceReduceError> {
    enforce_governance_operation_limit(count)?;
    let (nodes, statuses) = validate_and_dedupe::<Current>(account_id, operations, admission);
    project_reduction(
        account_id,
        reduce_semantic_governance::<Current>(account_id, &nodes, statuses)?,
    )
}

pub fn validate_complete_governance(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<CompleteGovernance, CompleteGovernanceError> {
    validate_complete_governance_with_work(account_id, operations, MAX_ANCESTRY_STEPS, &mut 0)
}
pub(crate) fn validate_complete_governance_with_work(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
    max_steps: usize,
    work: &mut usize,
) -> Result<CompleteGovernance, CompleteGovernanceError> {
    enforce_governance_operation_limit(operations.len())?;
    let (nodes, statuses) = validate_and_dedupe::<Current>(
        account_id,
        operations.iter(),
        GovernanceAdmission::VerifyCrypto,
    );
    let reduction = project_reduction(
        account_id,
        reduce_semantic_governance_with_work::<Current>(
            account_id, &nodes, statuses, max_steps, work,
        )?,
    )?;
    if !reduction.buffered.is_empty() {
        return Err(CompleteGovernanceError::Buffered);
    }
    let trusted_digests = reduction
        .accepted
        .iter()
        .map(|accepted| {
            let digest = node(&nodes, &accepted.governance_op_id)?
                .digest
                .ok_or(GovernanceReduceError::InternalInvariant)?;
            Ok((accepted.governance_op_id, digest))
        })
        .collect::<Result<BTreeMap<_, _>, GovernanceReduceError>>()?;
    Ok(CompleteGovernance {
        reduction,
        trusted_digests: Arc::new(trusted_digests),
    })
}

pub(crate) fn validate_complete_trusted_governance(
    account_id: AccountId,
    operations: &[&GovernanceEnvelope],
    trusted_catalogs: &[&CompleteGovernance],
) -> Result<CompleteGovernance, CompleteGovernanceError> {
    let mut trusted_digests = BTreeMap::new();
    for operation in operations {
        let governance_op_id = operation.unsigned.governance_op_id;
        let digest = complete_governance_envelope_digest(operation)
            .ok_or(CompleteGovernanceError::TrustedCatalogMissing { governance_op_id })?;
        if !trusted_catalogs
            .iter()
            .any(|catalog| catalog.trusted_digest(governance_op_id) == Some(digest))
        {
            return Err(CompleteGovernanceError::TrustedCatalogMissing { governance_op_id });
        }
        trusted_digests.insert(governance_op_id, digest);
    }

    let reduction = reduce_trusted_governance(account_id, operations)?;
    if !reduction.buffered.is_empty() {
        return Err(CompleteGovernanceError::Buffered);
    }
    Ok(CompleteGovernance {
        reduction,
        trusted_digests: Arc::new(trusted_digests),
    })
}

fn project_reduction(
    account_id: AccountId,
    state: SemanticReduction<DeviceAuthorizedPayload>,
) -> Result<GovernanceReduction, GovernanceReduceError> {
    let manifest = derive_manifest(
        account_id,
        state.accepted_count,
        &state.governance_heads,
        &state.devices,
    );
    Ok(GovernanceReduction {
        account_id,
        accepted: state.accepted,
        buffered: state.buffered,
        rejected: state.rejected,
        governance_heads: state.governance_heads,
        devices: state.devices,
        void_activations: state.void_activations,
        accepted_count: state.accepted_count,
        base_checkpoint: state.base_checkpoint,
        prunable_base: state.prunable_base,
        base_unseen_by: state.base_unseen_by,
        above_base: state.above_base,
        accepted_digest: state.accepted_digest,
        removed_generations: state.removed_generations,
        manifest,
    })
}
