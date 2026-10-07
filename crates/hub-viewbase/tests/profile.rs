mod domain {
    use hub_core::{
        domain::{AccountOperationPayload, ProfileSet},
        governance::SignedOp,
        ids::{AccountId, OperationId},
    };

    #[allow(dead_code)]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum DecodedDomainBody {
        ProfileSet(ProfileSet),
        Other,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DecodedDomainOperation {
        operation: SignedOp,
        payload: AccountOperationPayload,
        body: DecodedDomainBody,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct CausalDomainNode {
        operation_id: OperationId,
        account_id: AccountId,
        previous_operation_id: Option<OperationId>,
        causal_parents: Box<[OperationId]>,
    }

    impl CausalDomainNode {
        pub fn from_decoded(operation: &DecodedDomainOperation) -> Self {
            Self {
                operation_id: operation.operation.unsigned.operation_id,
                account_id: operation.operation.unsigned.id_body.account_id,
                previous_operation_id: operation.operation.unsigned.id_body.previous_operation_id,
                causal_parents: operation.payload.causal_parents.as_slice().into(),
            }
        }

        pub fn operation_id(&self) -> OperationId {
            self.operation_id
        }
        pub fn account_id(&self) -> AccountId {
            self.account_id
        }
        pub fn previous_operation_id(&self) -> Option<OperationId> {
            self.previous_operation_id
        }
        pub fn causal_parents(&self) -> &[OperationId] {
            &self.causal_parents
        }
    }

    impl DecodedDomainOperation {
        pub fn new(
            operation: SignedOp,
            payload: AccountOperationPayload,
            body: DecodedDomainBody,
        ) -> Self {
            Self {
                operation,
                payload,
                body,
            }
        }

        pub fn operation(&self) -> &SignedOp {
            &self.operation
        }

        pub fn payload(&self) -> &AccountOperationPayload {
            &self.payload
        }

        pub fn body(&self) -> &DecodedDomainBody {
            &self.body
        }

        pub fn body_mut(&mut self) -> &mut DecodedDomainBody {
            &mut self.body
        }
    }
}

#[path = "../src/profile.rs"]
mod profile;

use domain::{DecodedDomainBody, DecodedDomainOperation};
use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
    wire::{AccountOperationKind, DeviceOperationKind, Ed25519Signature, WireVersion},
};
use profile::{
    ProfileBufferReason, ProfileLimits, ProfileReduceError, ProfileReduction,
    ProfileRejectionReason, reduce_profile, reduce_profile_with_external_causal_and_limits,
};

#[test]
fn full_profile_reducer_enforces_injected_input_graph_and_traversal_limits() {
    let first = operation(1, account(), 1, None, &[], 1, &[], "first");
    let second = operation(2, account(), 2, Some(id(1)), &[1], 2, &[1], "second");
    let merge = operation(3, account(), 3, Some(id(2)), &[1, 2], 3, &[2], "merge");
    let operations = [first, second, merge];
    let nodes: Vec<_> = operations
        .iter()
        .map(domain::CausalDomainNode::from_decoded)
        .collect();
    let exact = ProfileLimits {
        max_input_operations: 3,
        max_graph_edges: 3,
        max_traversal_steps: 1,
    };
    let reduce = |limits| {
        reduce_profile_with_external_causal_and_limits(
            account(),
            &operations,
            &[],
            &nodes,
            &[],
            limits,
        )
    };

    assert!(reduce(exact).is_ok());
    assert_eq!(
        reduce(ProfileLimits {
            max_input_operations: 2,
            ..exact
        }),
        Err(ProfileReduceError::InputTooLarge {
            actual: 3,
            limit: 2,
        })
    );
    assert_eq!(
        reduce(ProfileLimits {
            max_graph_edges: 2,
            ..exact
        }),
        Err(ProfileReduceError::GraphWorkExceeded { limit: 2 })
    );
    assert_eq!(
        reduce(ProfileLimits {
            max_traversal_steps: 0,
            ..exact
        }),
        Err(ProfileReduceError::TraversalWorkExceeded { limit: 0 })
    );
}

#[test]
fn genesis_profile_is_presented() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "alice");
    let result = reduce_profile(account(), &[genesis]).unwrap();

    assert_eq!(accepted_ids(&result), vec![id(1)]);
    assert_eq!(result.heads, vec![id(1)]);
    assert!(result.buffered.is_empty());
    assert!(result.rejected.is_empty());
    assert_eq!(result.profile.unwrap().display_name.as_str(), "alice");
}

#[test]
fn optional_profile_fields_are_preserved_in_snapshot() {
    let mut genesis = operation(1, account(), 1, None, &[], 1, &[], "alice");
    let DecodedDomainBody::ProfileSet(profile) = genesis.body_mut() else {
        unreachable!("profile fixture")
    };
    profile.about = Some(BoundedString::new("about alice".to_owned()).unwrap());
    profile.status = Some(BoundedString::new("online".to_owned()).unwrap());
    profile.small_avatar = Some(BoundedBytes::new(vec![1, 2, 3]).unwrap());

    let snapshot = reduce_profile(account(), &[genesis])
        .unwrap()
        .profile
        .expect("profile snapshot");

    assert_eq!(snapshot.about.unwrap().as_str(), "about alice");
    assert_eq!(snapshot.status.unwrap().as_str(), "online");
    assert_eq!(snapshot.small_avatar.unwrap().as_slice(), &[1, 2, 3]);
}

#[test]
fn linear_update_supersedes_ancestor() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "alice");
    let update = operation(2, account(), 2, Some(id(1)), &[1], 2, &[1], "alice 2");
    let result = reduce_profile(account(), &[update, genesis]).unwrap();

    assert_eq!(accepted_ids(&result), vec![id(1), id(2)]);
    assert_eq!(result.profile.unwrap().operation_id, id(2));
}

#[test]
fn missing_parent_buffers() {
    let update = operation(2, account(), 2, Some(id(99)), &[99], 2, &[99], "waiting");
    let result = reduce_profile(account(), &[update]).unwrap();

    assert!(result.accepted.is_empty());
    assert_eq!(
        result.buffered[0].reason,
        ProfileBufferReason::MissingEvidence(vec![id(99)])
    );
    assert!(result.profile.is_none());
}

#[test]
fn unknown_relationship_reference_buffers_later_profile() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let relationship = other_operation(2, account(), 2, Some(id(1)), &[99]);
    let update = operation(3, account(), 3, Some(id(2)), &[1], 2, &[1], "updated");
    let result = reduce_profile(account(), &[update, relationship, genesis]).unwrap();

    assert_eq!(accepted_ids(&result), vec![id(1)]);
    assert_eq!(
        result.buffered[0].reason,
        ProfileBufferReason::MissingEvidence(vec![id(99)])
    );
    assert!(result.rejected.is_empty());
    assert_eq!(result.profile.unwrap().operation_id, id(1));
}

#[test]
fn present_foreign_relationship_reference_is_profile_neutral() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let relationship = other_operation(2, account(), 2, Some(id(1)), &[99]);
    let foreign = other_operation(99, AccountId::from_bytes([8; 32]), 1, None, &[]);
    let update = operation(3, account(), 3, Some(id(2)), &[1], 2, &[1], "updated");
    let result = reduce_profile(account(), &[foreign, update, relationship, genesis]).unwrap();

    assert_eq!(accepted_ids(&result), vec![id(1), id(3)]);
    assert!(result.buffered.is_empty());
    assert!(result.rejected.is_empty());
    assert_eq!(result.profile.unwrap().operation_id, id(3));
}

#[test]
fn later_local_profile_evidence_resolves_without_speculative_accept() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let relationship = other_operation(2, account(), 2, Some(id(1)), &[99]);
    let stale_update = operation(3, account(), 3, Some(id(2)), &[1], 2, &[1], "stale");

    let incomplete = reduce_profile(
        account(),
        &[stale_update.clone(), relationship.clone(), genesis.clone()],
    )
    .unwrap();
    assert_eq!(accepted_ids(&incomplete), vec![id(1)]);
    assert_eq!(
        incomplete.buffered[0].reason,
        ProfileBufferReason::MissingEvidence(vec![id(99)])
    );

    let arrived = operation(99, account(), 1, None, &[1], 2, &[1], "concurrent");
    let full = [genesis, relationship, stale_update, arrived];
    let baseline = reduce_profile(account(), &full).unwrap();
    assert_eq!(accepted_ids(&baseline), vec![id(1), id(99)]);
    assert!(baseline.buffered.is_empty());
    assert_eq!(
        baseline.rejected[0].reason,
        ProfileRejectionReason::IncompleteFrontier {
            expected: vec![id(99)],
            actual: vec![id(1)],
        }
    );
    for order in permutations4() {
        let input = order.map(|index| full[index].clone());
        assert_eq!(reduce_profile(account(), &input).unwrap(), baseline);
    }
}

#[test]
fn local_neutral_causal_chain_preserves_complete_profile_frontier() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let first_neutral = other_operation(2, account(), 1, None, &[1]);
    let second_neutral = other_operation(3, account(), 1, None, &[2]);
    let incomplete = operation(4, account(), 1, None, &[3], 1, &[], "false genesis");
    let complete = operation(5, account(), 1, None, &[1, 3], 2, &[1], "updated");
    let operations = [genesis, first_neutral, second_neutral, incomplete, complete];

    let baseline = reduce_profile(account(), &operations).unwrap();
    assert_eq!(accepted_ids(&baseline), vec![id(1), id(5)]);
    assert!(baseline.buffered.is_empty());
    assert_eq!(
        baseline.rejected[0].reason,
        ProfileRejectionReason::IncompleteFrontier {
            expected: vec![id(1)],
            actual: vec![],
        }
    );
    assert_eq!(baseline.profile.as_ref().unwrap().operation_id, id(5));

    for order in permutations5() {
        let input = order.map(|index| operations[index].clone());
        assert_eq!(reduce_profile(account(), &input).unwrap(), baseline);
    }
}

#[test]
fn incomplete_concurrent_frontier_rejects_merge() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let left = operation(2, account(), 1, None, &[1], 2, &[1], "left");
    let right = operation(3, account(), 1, None, &[1], 2, &[1], "right");
    let merge = operation(4, account(), 1, None, &[2, 3], 3, &[2], "merge");
    let result = reduce_profile(account(), &[merge, right, genesis, left]).unwrap();

    assert_eq!(
        result.rejected[0].reason,
        ProfileRejectionReason::IncompleteFrontier {
            expected: vec![id(2), id(3)],
            actual: vec![id(2)],
        }
    );
}

#[test]
fn invalid_revision_rejects_update() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let update = operation(2, account(), 1, None, &[1], 7, &[1], "wrong");
    let result = reduce_profile(account(), &[update, genesis]).unwrap();

    assert_eq!(
        result.rejected[0].reason,
        ProfileRejectionReason::InvalidRevision {
            expected: 2,
            actual: 7,
        }
    );
    assert_eq!(result.profile.unwrap().operation_id, id(1));
}

#[test]
fn concurrent_profiles_use_greatest_revision_then_operation_id() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let lower_id = operation(2, account(), 1, None, &[1], 2, &[1], "lower");
    let higher_id = operation(3, account(), 1, None, &[1], 2, &[1], "higher");
    let result = reduce_profile(account(), &[higher_id, genesis, lower_id]).unwrap();

    assert_eq!(result.accepted.len(), 3);
    assert_eq!(result.heads, vec![id(2), id(3)]);
    assert_eq!(result.profile.unwrap().operation_id, id(3));
}

#[test]
fn arrival_permutations_converge() {
    let operations = [
        operation(1, account(), 1, None, &[], 1, &[], "genesis"),
        operation(2, account(), 1, None, &[1], 2, &[1], "left"),
        operation(3, account(), 1, None, &[1], 2, &[1], "right"),
    ];
    let baseline = reduce_profile(account(), &operations).unwrap();
    for order in permutations3() {
        let input = order.map(|index| operations[index].clone());
        assert_eq!(reduce_profile(account(), &input).unwrap(), baseline);
    }
}

#[test]
fn redundant_causal_ancestor_does_not_expand_frontier() {
    let genesis = operation(1, account(), 1, None, &[], 1, &[], "genesis");
    let second = operation(2, account(), 1, None, &[1], 2, &[1], "second");
    let third = operation(3, account(), 1, None, &[1, 2], 3, &[2], "third");
    let result = reduce_profile(account(), &[third, genesis, second]).unwrap();

    assert!(result.rejected.is_empty());
    assert_eq!(result.profile.unwrap().operation_id, id(3));
}

#[test]
fn deep_source_chain_is_stack_safe() {
    const DEPTH: u32 = 20_000;
    let mut operations = Vec::with_capacity(DEPTH as usize);
    operations.push(operation(1, account(), 1, None, &[], 1, &[], "profile"));
    for revision in 2..=DEPTH {
        operations.push(operation(
            revision,
            account(),
            u64::from(revision),
            Some(id(revision - 1)),
            &[revision - 1],
            u64::from(revision),
            &[revision - 1],
            "profile",
        ));
    }

    let result = reduce_profile(account(), &operations).unwrap();
    assert_eq!(result.accepted.len(), DEPTH as usize);
    assert_eq!(result.profile.unwrap().operation_id, id(DEPTH));
}

#[test]
fn missing_evidence_tracking_accepts_thirty_three_and_sentinels_thirty_four() {
    let thirty_two: Vec<_> = (101..=132).collect();
    let neutral = other_operation(1, account(), 1, Some(id(100)), &thirty_two);
    let waiting = operation(2, account(), 2, Some(id(1)), &[1], 1, &[], "waiting");
    let boundary = reduce_profile(account(), &[neutral.clone(), waiting]).unwrap();
    assert!(matches!(
        &boundary.buffered[0].reason,
        ProfileBufferReason::MissingEvidence(ids) if ids.len() == 33
    ));

    let one_more = other_operation(2, account(), 1, Some(id(133)), &[]);
    let overflow = operation(3, account(), 2, None, &[1, 2], 1, &[], "overflow");
    let over_limit = reduce_profile(account(), &[neutral, one_more, overflow]).unwrap();
    assert_eq!(
        over_limit.buffered[0].reason,
        ProfileBufferReason::MissingEvidenceLimitExceeded { limit: 33 }
    );
}

#[test]
fn thirty_two_profile_frontier_is_accepted() {
    let mut operations = vec![operation(1, account(), 1, None, &[], 1, &[], "root")];
    for operation_id in 2..=33 {
        operations.push(operation(
            operation_id,
            account(),
            2,
            Some(id(1)),
            &[1],
            2,
            &[1],
            "branch",
        ));
    }
    let causal_parents: Vec<_> = (2..=33).collect();
    let profile_parents: Vec<_> = (2..=33).collect();
    operations.push(operation(
        34,
        account(),
        3,
        None,
        &causal_parents,
        3,
        &profile_parents,
        "merged",
    ));

    let result = reduce_profile(account(), &operations).unwrap();
    assert!(result.rejected.is_empty(), "{:?}", result.rejected);
    assert_eq!(result.profile.unwrap().operation_id, id(34));
}

#[test]
fn thirty_three_profile_frontier_uses_overflow_sentinel() {
    let mut operations = vec![operation(1, account(), 1, None, &[], 1, &[], "root")];
    for operation_id in 2..=34 {
        operations.push(operation(
            operation_id,
            account(),
            1,
            None,
            &[1],
            2,
            &[1],
            "branch",
        ));
    }
    let causal_parents: Vec<_> = (2..=33).collect();
    let profile_parents: Vec<_> = (2..=33).collect();
    operations.push(operation(
        35,
        account(),
        2,
        Some(id(34)),
        &causal_parents,
        3,
        &profile_parents,
        "too-wide",
    ));

    let result = reduce_profile(account(), &operations).unwrap();
    assert_eq!(
        result.rejected[0].reason,
        ProfileRejectionReason::ProfileFrontierLimitExceeded { limit: 32 }
    );
}

#[test]
fn wrong_owner_rejects_with_typed_reason() {
    let foreign = operation(
        1,
        AccountId::from_bytes([8; 32]),
        1,
        None,
        &[],
        1,
        &[],
        "other",
    );
    let result = reduce_profile(account(), &[foreign]).unwrap();

    assert_eq!(
        result.rejected[0].reason,
        ProfileRejectionReason::WrongAccount
    );
}

fn account() -> AccountId {
    AccountId::from_bytes([1; 32])
}

fn id(value: u32) -> OperationId {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&value.to_be_bytes());
    OperationId::from_bytes(bytes)
}

#[allow(clippy::too_many_arguments)]
fn operation(
    operation_id: u32,
    owner: AccountId,
    source_seq: u64,
    previous: Option<OperationId>,
    causal_parents: &[u32],
    revision: u64,
    profile_parents: &[u32],
    display_name: &str,
) -> DecodedDomainOperation {
    let causal_parents = ids(causal_parents);
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision,
        profile_parents: OperationCausalParents::new(ids(profile_parents)).unwrap(),
        display_name: BoundedString::new(display_name.to_owned()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(causal_parents).unwrap(),
        operation_body: AccountOperationBody::new(Vec::new()).unwrap(),
    };
    decoded_operation(
        operation_id,
        owner,
        source_seq,
        previous,
        payload,
        DecodedDomainBody::ProfileSet(profile),
    )
}

fn other_operation(
    operation_id: u32,
    owner: AccountId,
    source_seq: u64,
    previous: Option<OperationId>,
    causal_parents: &[u32],
) -> DecodedDomainOperation {
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::CONTACT_REQUESTED,
        causal_parents: OperationCausalParents::new(ids(causal_parents)).unwrap(),
        operation_body: AccountOperationBody::new(Vec::new()).unwrap(),
    };
    decoded_operation(
        operation_id,
        owner,
        source_seq,
        previous,
        payload,
        DecodedDomainBody::Other,
    )
}

fn decoded_operation(
    operation_id: u32,
    owner: AccountId,
    source_seq: u64,
    previous: Option<OperationId>,
    payload: AccountOperationPayload,
    body: DecodedDomainBody,
) -> DecodedDomainOperation {
    DecodedDomainOperation::new(
        SignedOp {
            version: WireVersion::new(),
            unsigned: SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: id(operation_id),
                id_body: OperationIdBody {
                    version: WireVersion::new(),
                    account_id: owner,
                    scope_id: ScopeId::from_bytes([2; 32]),
                    document_id: DocumentId::from_bytes([3; 32]),
                    author_device_id: DeviceId::from_bytes([6; 32]),
                    author_device_generation: 1,
                    author_manifest_id: ManifestId::from_bytes([4; 32]),
                    source_seq,
                    previous_operation_id: previous,
                    created_at_ms: u64::from(operation_id) * 1_000,
                    carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
                    schema_version: 1,
                    payload: DomainOperationPayload::new(Vec::new()).unwrap(),
                },
            },
            device_signature: Ed25519Signature::from_bytes([5; 64]),
        },
        payload,
        body,
    )
}

fn ids(values: &[u32]) -> Vec<OperationId> {
    values.iter().copied().map(id).collect()
}

fn accepted_ids(result: &ProfileReduction) -> Vec<OperationId> {
    result
        .accepted
        .iter()
        .map(|evidence| evidence.operation_id)
        .collect()
}

fn permutations3() -> [[usize; 3]; 6] {
    [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
}

fn permutations4() -> [[usize; 4]; 8] {
    [
        [0, 1, 2, 3],
        [0, 2, 3, 1],
        [1, 3, 0, 2],
        [1, 2, 3, 0],
        [2, 0, 3, 1],
        [2, 3, 1, 0],
        [3, 0, 1, 2],
        [3, 2, 1, 0],
    ]
}

fn permutations5() -> Vec<[usize; 5]> {
    let mut permutations = Vec::with_capacity(120);
    for first in 0..5 {
        for second in 0..5 {
            for third in 0..5 {
                for fourth in 0..5 {
                    for fifth in 0..5 {
                        let candidate = [first, second, third, fourth, fifth];
                        let unique: std::collections::BTreeSet<_> = candidate.into_iter().collect();
                        if unique.len() == candidate.len() {
                            permutations.push(candidate);
                        }
                    }
                }
            }
        }
    }
    permutations
}
