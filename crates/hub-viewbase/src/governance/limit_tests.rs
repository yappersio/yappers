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

#[test]
fn repeated_activation_chain_is_linear_and_keeps_only_the_first_activation() {
    use super::test_support::*;
    let root = root();
    let device = device(42);
    let authorization = authorize(&root, &device, vec![], 0, 2);
    let template = activate(&root, &device, &authorization);
    let mut operations = vec![authorization];
    for height in 1..=6_000 {
        let mut unsigned = template.unsigned.clone();
        // Redundant ancestor parents must not multiply work along the chain.
        let mut parents = operations
            .iter()
            .rev()
            .take(4)
            .map(|op| op.unsigned.governance_op_id)
            .collect::<Vec<_>>();
        parents.sort_unstable();
        unsigned.id_body.parents = hub_core::governance::GovernanceRefs::new(parents).unwrap();
        unsigned.id_body.logical_height = height;
        unsigned.governance_op_id =
            hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
        let activation = device.sign_mailbox_activation(unsigned).unwrap();
        operations.push(activation);
    }
    let mut steps = 0;
    let reduced = reduce::validate_complete_governance_with_work(
        root.account_id(),
        &operations,
        30_000,
        &mut steps,
    )
    .unwrap();
    assert!(steps < 20_000, "{steps} ancestry steps");
    // Finding #4: one activation stands per device generation and authorization: the first,
    // which every later one saw. The repeats are refused, the authority stays valid.
    let first = operations[1].unsigned.governance_op_id;
    assert_eq!(reduced.reduction().rejected.len(), operations.len() - 2);
    assert_eq!(reduced.reduction().accepted.len(), 2);
    let generation = &reduced.reduction().devices[0].generations[0];
    assert!(generation.active);
    assert_eq!(generation.activation_id, Some(first));
    operations.reverse();
    assert_eq!(
        validate_complete_governance(root.account_id(), &operations).unwrap(),
        reduced
    );
}

#[test]
fn activation_work_does_not_scan_concurrent_root_authorizations() {
    use super::test_support::*;
    let root = root();
    let initial = device(31);
    let target = device(42);
    let genesis = authorize(&root, &initial, vec![], 0, 1);
    let template = authorize(
        &root,
        &target,
        vec![genesis.unsigned.governance_op_id],
        1,
        2,
    );
    let mut operations = vec![genesis];
    for marker in 0..24_u8 {
        let mut unsigned = template.unsigned.clone();
        // Different committed envelope extensions; identical authorization payloads.
        unsigned.id_body.ext = postcard::from_bytes(&[3, 2, 1, marker]).unwrap();
        unsigned.governance_op_id =
            hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
        operations.push(root.sign_mailbox_governance(unsigned).unwrap());
    }
    let authorization = operations[1..]
        .iter()
        .min_by_key(|op| op.unsigned.governance_op_id)
        .unwrap()
        .clone();
    let template = activate(&root, &target, &authorization);
    let mut parent = authorization.unsigned.governance_op_id;
    for height in 2..102 {
        let mut unsigned = template.unsigned.clone();
        unsigned.id_body.parents = hub_core::governance::GovernanceRefs::new(vec![parent]).unwrap();
        unsigned.id_body.logical_height = height;
        unsigned.governance_op_id =
            hub_core::governance::derive_governance_op_id(&unsigned.id_body).unwrap();
        let operation = target.sign_mailbox_activation(unsigned).unwrap();
        parent = operation.unsigned.governance_op_id;
        operations.push(operation);
    }
    let mut steps = 0;
    let reduced = reduce::validate_complete_governance_with_work(
        root.account_id(),
        &operations,
        6_000,
        &mut steps,
    )
    .unwrap();
    assert!(steps < 1_000, "{steps} ancestry steps");
    assert!(reduced.authority_snapshot().is_ok());
    // Finding #4: only the first of the chained activations stands.
    assert_eq!(reduced.reduction().rejected.len(), 99);
    assert_eq!(reduced.reduction().accepted.len(), operations.len() - 99);
    assert!(
        reduced
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == target.device_id())
            .unwrap()
            .generations[0]
            .active
    );
    operations.reverse();
    assert_eq!(
        validate_complete_governance(root.account_id(), &operations).unwrap(),
        reduced
    );
}
