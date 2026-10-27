//! Shared governance limit tests implementation.

use super::*;

#[test]
fn governance_operation_limit_accepts_boundary_and_rejects_plus_one() {
    assert_eq!(
        enforce_governance_operation_limit(MAX_GOVERNANCE_OPERATIONS),
        Ok(())
    );
    assert_eq!(
        enforce_governance_operation_limit(MAX_GOVERNANCE_OPERATIONS + 1),
        Err(GovernanceReduceError::InputLimit {
            actual: MAX_GOVERNANCE_OPERATIONS + 1,
            limit: MAX_GOVERNANCE_OPERATIONS,
        })
    );
}

#[test]
fn governance_ancestry_limit_accepts_boundary_and_rejects_plus_one() {
    let mut boundary_minus_one = MAX_ANCESTRY_STEPS - 1;
    assert_eq!(
        consume_ancestry_step(&mut boundary_minus_one, MAX_ANCESTRY_STEPS),
        Ok(())
    );
    assert_eq!(boundary_minus_one, MAX_ANCESTRY_STEPS);

    let mut boundary = MAX_ANCESTRY_STEPS;
    assert_eq!(
        consume_ancestry_step(&mut boundary, MAX_ANCESTRY_STEPS),
        Err(GovernanceReduceError::AncestryWorkLimit {
            limit: MAX_ANCESTRY_STEPS,
        })
    );
}
