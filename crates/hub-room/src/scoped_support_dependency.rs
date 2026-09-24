//! Structural checks for direct dependencies between verified scoped operations.

use hub_core::ids::RoomOperationId;

use crate::VerifiedScopedSupportSignature;

/// Returns the bounded, sorted, unique direct dependency IDs requested by the
/// child. This does not walk history or establish a complete causal closure.
pub fn required_scoped_support_dependencies(
    child: &VerifiedScopedSupportSignature<'_>,
) -> Vec<RoomOperationId> {
    let body = &child.operation().unsigned.id_body;
    let mut dependencies = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        dependencies.push(previous);
    }
    dependencies.sort_unstable();
    dependencies.dedup();
    dependencies
}

/// Checks one directly requested structural edge between signature-provenance
/// verified operations. It grants no permission and proves no transitive
/// closure, cycle freedom, role eligibility, or current device activity.
pub fn validate_scoped_support_dependency(
    child: &VerifiedScopedSupportSignature<'_>,
    parent: &VerifiedScopedSupportSignature<'_>,
) -> Result<(), ScopedSupportDependencyError> {
    let child = &child.operation().unsigned;
    let parent = &parent.operation().unsigned;
    let predecessor = child.id_body.previous_operation_id == Some(parent.operation_id);
    let causal = child
        .id_body
        .causal_parents
        .as_slice()
        .contains(&parent.operation_id);
    if !predecessor && !causal {
        return Err(ScopedSupportDependencyError::UnexpectedDependency);
    }
    if child.id_body.scope != parent.id_body.scope {
        return Err(ScopedSupportDependencyError::ScopeMismatch);
    }

    let same_lane = child.id_body.author_account_id == parent.id_body.author_account_id
        && child.id_body.author_device_id == parent.id_body.author_device_id
        && child.id_body.author_device_generation == parent.id_body.author_device_generation;
    if predecessor
        && (!same_lane
            || parent.id_body.author_seq.checked_add(1) != Some(child.id_body.author_seq))
    {
        return Err(ScopedSupportDependencyError::InvalidPredecessor);
    }
    if causal && same_lane && parent.id_body.author_seq >= child.id_body.author_seq {
        return Err(ScopedSupportDependencyError::InvalidCausalSequence);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedSupportDependencyError {
    #[error("operation is not a direct dependency of the child")]
    UnexpectedDependency,
    #[error("direct dependency scope does not match the child")]
    ScopeMismatch,
    #[error("direct predecessor does not form the next position in the same author lane")]
    InvalidPredecessor,
    #[error("same-lane causal dependency is not earlier than the child")]
    InvalidCausalSequence,
}
