use hub_core::{
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, MailboxInboxId, OperationId},
    wire::{Ed25519Signature, SparseMerkleRoot},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
#[path = "../src/error.rs"]
mod error;
#[allow(dead_code)]
#[path = "../src/governance.rs"]
mod governance;
#[allow(dead_code)]
#[path = "../src/manifest_catalog.rs"]
mod manifest_catalog;

use error::{
    GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
};
use governance::{GovernanceLimits, reduce_governance, reduce_governance_with_limits};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[test]
fn code_three_revoke_preserves_lane_map_commitment() {
    let fixture = Fixture::new();
    let authorize = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let root = SparseMerkleRoot::from_bytes([77; 32]);
    let room_root = SparseMerkleRoot::from_bytes([78; 32]);
    let revoke = fixture.revoke_with_lanes(
        fixture.device_a.device_id(),
        1,
        4,
        Some(OperationId::from_bytes([9; 32])),
        root,
        Some(room_root),
        refs([id(&authorize)]),
        1,
    );
    let reduction = reduce_governance(fixture.account(), &[authorize, revoke]).unwrap();
    let generation = &reduction.devices[0].generations[0];
    assert!(!generation.active);
    assert_eq!(generation.freezes.len(), 1);
    assert_eq!(generation.freezes[0].relationship_lane_map_root, Some(root));
    assert_eq!(generation.freezes[0].room_lane_map_root, Some(room_root));
}

#[test]
fn full_governance_reducer_enforces_injected_count_and_ancestry_limits() {
    let fixture = Fixture::new();
    let authorization = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let exact = GovernanceLimits {
        max_operations: 1,
        max_ancestry_steps: 1,
    };

    assert!(
        reduce_governance_with_limits(
            fixture.account(),
            std::slice::from_ref(&authorization),
            exact,
        )
        .is_ok()
    );
    assert_eq!(
        reduce_governance_with_limits(
            fixture.account(),
            &[authorization.clone(), authorization.clone()],
            exact,
        ),
        Err(GovernanceReduceError::InputLimit {
            actual: 2,
            limit: 1,
        })
    );
    assert_eq!(
        reduce_governance_with_limits(
            fixture.account(),
            std::slice::from_ref(&authorization),
            GovernanceLimits {
                max_ancestry_steps: 0,
                ..exact
            },
        ),
        Err(GovernanceReduceError::AncestryWorkLimit { limit: 0 })
    );

    assert_eq!(
        reduce_governance(fixture.account(), std::slice::from_ref(&authorization)),
        reduce_governance_with_limits(
            fixture.account(),
            std::slice::from_ref(&authorization),
            GovernanceLimits {
                max_operations: governance::MAX_GOVERNANCE_OPERATIONS,
                max_ancestry_steps: governance::MAX_ANCESTRY_STEPS,
            },
        )
    );
}

#[test]
fn arrival_permutations_and_duplicates_converge() {
    let fixture = Fixture::new();
    let device_b = fixture.device(2, 1);
    let first = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let second = fixture.authorize(&device_b, fixture.mailbox, refs([id(&first)]), 1, 11);
    let revoke = fixture.revoke(device_b.device_id(), 1, refs([id(&second)]), 2);
    let operations = [first, second, revoke];

    let baseline = reduce_governance(fixture.account(), &operations).unwrap();
    for order in permutations3() {
        let mut input: Vec<_> = order
            .into_iter()
            .map(|index| operations[index].clone())
            .collect();
        input.push(operations[1].clone());
        assert_eq!(
            reduce_governance(fixture.account(), &input).unwrap(),
            baseline
        );
    }
    assert_eq!(baseline.accepted.len(), 3);
    assert_eq!(baseline.manifest.unwrap().id_body.active_devices.len(), 1);
}

#[test]
fn missing_parent_buffers_and_invalid_parent_rejects_descendant() {
    let fixture = Fixture::new();
    let missing_id = GovernanceOpId::from_bytes([99; 32]);
    let missing_child = fixture.authorize(
        &fixture.device_a,
        fixture.mailbox,
        refs([missing_id]),
        1,
        10,
    );
    let result =
        reduce_governance(fixture.account(), std::slice::from_ref(&missing_child)).unwrap();
    assert_eq!(result.accepted.len(), 0);
    assert_eq!(
        result.buffered[0].reason,
        GovernanceBufferReason::MissingParents(vec![missing_id])
    );

    let mut invalid_parent = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    invalid_parent.root_signature = tamper(invalid_parent.root_signature);
    let child = fixture.authorize(
        &fixture.device(2, 1),
        fixture.mailbox,
        refs([id(&invalid_parent)]),
        1,
        11,
    );
    let result = reduce_governance(fixture.account(), &[child.clone(), invalid_parent]).unwrap();
    assert_eq!(result.rejected.len(), 2);
    assert!(result.rejected.iter().any(|rejected| {
        rejected.governance_op_id == id(&child)
            && matches!(
                rejected.reason,
                GovernanceRejectionReason::InvalidParent { .. }
            )
    }));
}

#[test]
fn public_reducer_rejects_tampered_governance_signature() {
    let fixture = Fixture::new();
    let mut operation = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    operation.root_signature = tamper(operation.root_signature);

    let result = reduce_governance(fixture.account(), std::slice::from_ref(&operation)).unwrap();
    assert_eq!(result.accepted.len(), 0);
    assert_eq!(result.rejected.len(), 1);
    assert_eq!(
        result.rejected[0].reason,
        GovernanceRejectionReason::InvalidCryptography
    );
}

#[test]
fn exact_logical_height_and_wrong_account_fail_closed() {
    let fixture = Fixture::new();
    let root = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let wrong_height = fixture.authorize(
        &fixture.device(2, 1),
        fixture.mailbox,
        refs([id(&root)]),
        7,
        11,
    );
    let result = reduce_governance(fixture.account(), &[wrong_height.clone(), root]).unwrap();
    assert!(result.rejected.iter().any(|rejected| {
        rejected.governance_op_id == id(&wrong_height)
            && rejected.reason
                == GovernanceRejectionReason::InvalidLogicalHeight {
                    expected: 1,
                    actual: 7,
                }
    }));

    let other = Fixture::with_mnemonic(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    );
    let foreign = other.authorize(&other.device_a, other.mailbox, refs([]), 0, 12);
    let result = reduce_governance(fixture.account(), &[foreign]).unwrap();
    assert_eq!(
        result.rejected[0].reason,
        GovernanceRejectionReason::WrongAccount
    );
}

#[test]
fn concurrent_authorize_and_revoke_is_inactive_with_freeze_preserved() {
    let fixture = Fixture::new();
    let authorize = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let revoke = fixture.revoke(fixture.device_a.device_id(), 1, refs([]), 0);

    let result = reduce_governance(fixture.account(), &[revoke, authorize]).unwrap();
    let generation = &result.devices[0].generations[0];
    assert!(!generation.active);
    assert_eq!(generation.freezes.len(), 1);
    assert_eq!(result.manifest, Err(ManifestError::ZeroActiveDevices));
}

#[test]
fn nonempty_freeze_boundary_is_preserved_exactly() {
    let fixture = Fixture::new();
    let authorize = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let frozen_head = OperationId::from_bytes([44; 32]);
    let revoke = fixture.revoke_at(
        fixture.device_a.device_id(),
        1,
        7,
        Some(frozen_head),
        refs([id(&authorize)]),
        1,
    );

    let result = reduce_governance(fixture.account(), &[revoke, authorize]).unwrap();
    let freeze = &result.devices[0].generations[0].freezes[0];
    assert_eq!(freeze.frozen_seq, 7);
    assert_eq!(freeze.frozen_head, Some(frozen_head));
}

#[test]
fn concurrent_conflicting_authorizations_fail_manifest() {
    let fixture = Fixture::new();
    let first = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let second = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 11);
    assert_ne!(id(&first), id(&second));

    let result = reduce_governance(fixture.account(), &[first, second]).unwrap();
    let generation = &result.devices[0].generations[0];
    assert!(generation.conflicting_authorizations);
    assert!(!generation.conflict_resolved);
    assert!(!generation.active);
    assert_eq!(
        result.manifest,
        Err(ManifestError::ConflictingAuthorization)
    );
}

#[test]
fn same_generation_successor_cannot_rotate_authorization_material() {
    let fixture = Fixture::new();
    let first_device = device_with_id(fixture.device_a.device_id(), 1, 31);
    let replacement = device_with_id(fixture.device_a.device_id(), 1, 32);
    let first = fixture.authorize(&first_device, fixture.mailbox, refs([]), 0, 10);
    let successor = fixture.authorize(&replacement, fixture.mailbox, refs([id(&first)]), 1, 11);

    let result = reduce_governance(fixture.account(), &[successor, first]).unwrap();
    let generation = &result.devices[0].generations[0];
    assert_eq!(generation.authorization_ids.len(), 1);
    assert_eq!(
        generation
            .authorization
            .as_ref()
            .unwrap()
            .signing_public_key,
        first_device.signing_key().public_key()
    );
    assert_eq!(result.manifest.unwrap().id_body.active_devices.len(), 1);
}

#[test]
fn next_generation_without_prior_revoke_is_semantic_noop() {
    let fixture = Fixture::new();
    let stable_id = fixture.device_a.device_id();
    let generation_one = device_with_id(stable_id, 1, 31);
    let generation_two = device_with_id(stable_id, 2, 32);
    let authorize_one = fixture.authorize(&generation_one, fixture.mailbox, refs([]), 0, 10);
    let authorize_two = fixture.authorize(
        &generation_two,
        fixture.mailbox,
        refs([id(&authorize_one)]),
        1,
        11,
    );

    let result = reduce_governance(fixture.account(), &[authorize_two, authorize_one]).unwrap();
    let state = &result.devices[0];
    assert_eq!(result.accepted.len(), 2);
    assert_eq!(state.generations.len(), 1);
    assert!(state.generations[0].active);
    assert_eq!(
        result.manifest.unwrap().id_body.active_devices.as_slice()[0].device_generation,
        1
    );
}

#[test]
fn next_generation_must_descend_same_generation_audit_successors() {
    let fixture = Fixture::new();
    let stable_id = fixture.device_a.device_id();
    let generation_one = device_with_id(stable_id, 1, 31);
    let same_generation_successor = device_with_id(stable_id, 1, 32);
    let generation_two = device_with_id(stable_id, 2, 33);
    let first = fixture.authorize(&generation_one, fixture.mailbox, refs([]), 0, 10);
    let successor = fixture.authorize(
        &same_generation_successor,
        fixture.mailbox,
        refs([id(&first)]),
        1,
        11,
    );
    let revoke = fixture.revoke(stable_id, 1, refs([id(&first)]), 1);
    let incomplete =
        fixture.authorize(&generation_two, fixture.mailbox, refs([id(&revoke)]), 2, 12);
    let incomplete_result = reduce_governance(
        fixture.account(),
        &[incomplete, revoke.clone(), successor.clone(), first.clone()],
    )
    .unwrap();
    assert_eq!(incomplete_result.devices[0].generations.len(), 1);
    assert_eq!(
        incomplete_result.manifest,
        Err(ManifestError::ZeroActiveDevices)
    );

    let complete = fixture.authorize(
        &generation_two,
        fixture.mailbox,
        refs([id(&revoke), id(&successor)]),
        2,
        13,
    );
    let complete_result =
        reduce_governance(fixture.account(), &[complete, revoke, successor, first]).unwrap();
    assert_eq!(complete_result.devices[0].generations.len(), 2);
    assert_eq!(
        complete_result
            .manifest
            .unwrap()
            .id_body
            .active_devices
            .as_slice()[0]
            .device_generation,
        2
    );
}

#[test]
fn conflict_requires_causally_complete_revoke_or_later_generation() {
    let fixture = Fixture::new();
    let stable = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let target = fixture.device(2, 1);
    let first = fixture.authorize(&target, fixture.mailbox, refs([]), 0, 11);
    let second = fixture.authorize(&target, fixture.mailbox, refs([]), 0, 12);
    let concurrent = fixture.revoke(target.device_id(), 1, refs([]), 0);
    let unresolved = reduce_governance(
        fixture.account(),
        &[stable.clone(), first.clone(), second.clone(), concurrent],
    )
    .unwrap();
    assert_eq!(
        unresolved.manifest,
        Err(ManifestError::ConflictingAuthorization)
    );

    let mut parents = vec![id(&first), id(&second)];
    parents.sort_unstable();
    let resolving = fixture.revoke(
        target.device_id(),
        1,
        GovernanceRefs::new(parents).unwrap(),
        1,
    );
    let resolved =
        reduce_governance(fixture.account(), &[stable, first, second, resolving]).unwrap();
    let target_state = resolved
        .devices
        .iter()
        .find(|device| device.device_id == target.device_id())
        .unwrap();
    assert!(target_state.generations[0].conflict_resolved);
    assert_eq!(resolved.manifest.unwrap().id_body.active_devices.len(), 1);
}

#[test]
fn semantic_conflict_permutations_converge() {
    let fixture = Fixture::new();
    let stable = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let target = fixture.device(2, 1);
    let first = fixture.authorize(&target, fixture.mailbox, refs([]), 0, 11);
    let second = fixture.authorize(&target, fixture.mailbox, refs([]), 0, 12);
    let mut parents = vec![id(&first), id(&second)];
    parents.sort_unstable();
    let resolving = fixture.revoke(
        target.device_id(),
        1,
        GovernanceRefs::new(parents).unwrap(),
        1,
    );
    let operations = [stable, first, second, resolving];
    let baseline = reduce_governance(fixture.account(), &operations).unwrap();

    for order in all_permutations(operations.len()) {
        let input: Vec<_> = order
            .into_iter()
            .map(|index| operations[index].clone())
            .collect();
        assert_eq!(
            reduce_governance(fixture.account(), &input).unwrap(),
            baseline
        );
    }
}

#[test]
fn concurrent_freeze_constraints_are_all_preserved() {
    let fixture = Fixture::new();
    let authorize = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let first_head = OperationId::from_bytes([41; 32]);
    let second_head = OperationId::from_bytes([42; 32]);
    let first = fixture.revoke_at(
        fixture.device_a.device_id(),
        1,
        4,
        Some(first_head),
        refs([id(&authorize)]),
        1,
    );
    let second = fixture.revoke_at(
        fixture.device_a.device_id(),
        1,
        5,
        Some(second_head),
        refs([id(&authorize)]),
        1,
    );

    let result = reduce_governance(fixture.account(), &[second, authorize, first]).unwrap();
    let mut boundaries: Vec<_> = result.devices[0].generations[0]
        .freezes
        .iter()
        .map(|freeze| (freeze.frozen_seq, freeze.frozen_head))
        .collect();
    boundaries.sort_unstable();
    assert_eq!(
        boundaries,
        vec![(4, Some(first_head)), (5, Some(second_head))]
    );
}

#[test]
fn concurrent_identical_authorizations_choose_smallest_id() {
    let fixture = Fixture::new();
    let base_a = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let base_device = fixture.device(2, 1);
    let base_b = fixture.authorize(&base_device, fixture.mailbox, refs([]), 0, 12);
    let target = fixture.device(3, 1);
    let first = fixture.authorize(&target, fixture.mailbox, refs([id(&base_a)]), 1, 14);
    let second = fixture.authorize(&target, fixture.mailbox, refs([id(&base_b)]), 1, 14);
    let expected = id(&first).min(id(&second));

    let result = reduce_governance(fixture.account(), &[second, base_b, first, base_a]).unwrap();
    let state = result
        .devices
        .iter()
        .find(|device| device.device_id == target.device_id())
        .unwrap();
    assert!(!state.generations[0].conflicting_authorizations);
    assert_eq!(
        state.generations[0].selected_authorization_id,
        Some(expected)
    );
    assert!(state.generations[0].active);
}

#[test]
fn smallest_genesis_authorization_id_establishes_mailbox() {
    let fixture = Fixture::new();
    let other_mailbox = MailboxInboxId::from_bytes([9; 32]);
    let first = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let other_device = fixture.device(2, 1);
    let second = fixture.authorize(&other_device, other_mailbox, refs([]), 0, 11);
    let expected = if id(&first) < id(&second) {
        (fixture.mailbox, fixture.device_a.device_id())
    } else {
        (other_mailbox, other_device.device_id())
    };

    let result = reduce_governance(fixture.account(), &[second, first]).unwrap();
    assert_eq!(result.mailbox_inbox_id, Some(expected.0));
    let manifest = result.manifest.unwrap();
    assert_eq!(manifest.id_body.mailbox_inbox_id, expected.0);
    assert_eq!(manifest.id_body.active_devices.len(), 1);
    assert_eq!(
        manifest.id_body.active_devices.as_slice()[0].device_id,
        expected.1
    );
}

#[test]
fn later_mismatched_mailbox_authorization_is_audit_only() {
    let fixture = Fixture::new();
    let genesis = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let other_device = fixture.device(2, 1);
    let mismatched = fixture.authorize(
        &other_device,
        MailboxInboxId::from_bytes([9; 32]),
        refs([id(&genesis)]),
        1,
        11,
    );

    let result = reduce_governance(fixture.account(), &[mismatched, genesis]).unwrap();
    assert_eq!(result.accepted.len(), 2);
    assert_eq!(result.devices.len(), 1);
    let manifest = result.manifest.unwrap();
    assert_eq!(manifest.id_body.generation, 2);
    assert_eq!(manifest.id_body.active_devices.len(), 1);
    assert_eq!(
        manifest.id_body.active_devices.as_slice()[0].device_id,
        fixture.device_a.device_id()
    );
}

#[test]
fn manifest_rejects_head_and_active_device_quotas() {
    let fixture = Fixture::new();
    let authorize = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let mut many_heads = vec![authorize];
    for byte in 20..=52 {
        many_heads.push(fixture.revoke(DeviceId::from_bytes([byte; 32]), 1, refs([]), 0));
    }
    let result = reduce_governance(fixture.account(), &many_heads).unwrap();
    assert_eq!(
        result.manifest,
        Err(ManifestError::TooManyGovernanceHeads {
            actual: 34,
            limit: 32,
        })
    );

    let mut chain = Vec::new();
    let mut parents = refs([]);
    for byte in 1..=33 {
        let operation = fixture.authorize(
            &fixture.device(byte, 1),
            fixture.mailbox,
            parents,
            u64::from(byte - 1),
            byte,
        );
        parents = refs([id(&operation)]);
        chain.push(operation);
    }
    let result = reduce_governance(fixture.account(), &chain).unwrap();
    assert_eq!(
        result.manifest,
        Err(ManifestError::TooManyActiveDevices {
            actual: 33,
            limit: 32,
        })
    );
}

#[test]
fn manifest_rejects_active_signing_encryption_and_endpoint_reuse() {
    let fixture = Fixture::new();
    let signing_a = device_with_material(DeviceId::from_bytes([21; 32]), 1, 70, 90);
    let signing_b = device_with_material(DeviceId::from_bytes([22; 32]), 1, 70, 91);
    let first = fixture.authorize(&signing_a, fixture.mailbox, refs([]), 0, 10);
    let second = fixture.authorize(&signing_b, fixture.mailbox, refs([]), 0, 11);
    assert_eq!(
        reduce_governance(fixture.account(), &[first, second])
            .unwrap()
            .manifest,
        Err(ManifestError::SigningKeyReuse)
    );

    let encryption_a = device_with_material(DeviceId::from_bytes([23; 32]), 1, 71, 92);
    let encryption_b = device_with_material(DeviceId::from_bytes([24; 32]), 1, 72, 92);
    let first = fixture.authorize(&encryption_a, fixture.mailbox, refs([]), 0, 12);
    let second = fixture.authorize(&encryption_b, fixture.mailbox, refs([]), 0, 13);
    assert_eq!(
        reduce_governance(fixture.account(), &[first, second])
            .unwrap()
            .manifest,
        Err(ManifestError::EncryptionKeyReuse)
    );

    let endpoint_a = device_with_material(DeviceId::from_bytes([25; 32]), 1, 73, 93);
    let endpoint_b = device_with_material(DeviceId::from_bytes([26; 32]), 1, 74, 94);
    let first = fixture.authorize(&endpoint_a, fixture.mailbox, refs([]), 0, 14);
    let second = fixture.authorize(&endpoint_b, fixture.mailbox, refs([]), 0, 14);
    assert_eq!(
        reduce_governance(fixture.account(), &[first, second])
            .unwrap()
            .manifest,
        Err(ManifestError::IrohEndpointIdReuse)
    );
}

#[test]
fn preemptive_revoke_is_noop_when_authorization_descends_from_it() {
    let fixture = Fixture::new();
    let mailbox_device = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let target = fixture.device(2, 1);
    let preemptive = fixture.revoke(target.device_id(), 1, refs([]), 0);
    let mut parents = vec![id(&mailbox_device), id(&preemptive)];
    parents.sort_unstable();
    let authorize = fixture.authorize(
        &target,
        fixture.mailbox,
        GovernanceRefs::new(parents).unwrap(),
        1,
        11,
    );

    let result =
        reduce_governance(fixture.account(), &[authorize, preemptive, mailbox_device]).unwrap();
    let target_state = result
        .devices
        .iter()
        .find(|device| device.device_id == target.device_id())
        .unwrap();
    assert!(target_state.generations[0].active);
    assert!(target_state.generations[0].freezes.is_empty());
    assert_eq!(result.manifest.unwrap().id_body.active_devices.len(), 2);
}

#[test]
fn causally_complete_next_generation_replaces_revoked_generation() {
    let fixture = Fixture::new();
    let stable_id = DeviceId::from_bytes([42; 32]);
    let generation_one = device_with_id(stable_id, 1, 10);
    let generation_two = device_with_id(stable_id, 2, 20);
    let authorize_one = fixture.authorize(&generation_one, fixture.mailbox, refs([]), 0, 10);
    let revoke = fixture.revoke(stable_id, 1, refs([id(&authorize_one)]), 1);
    let authorize_two =
        fixture.authorize(&generation_two, fixture.mailbox, refs([id(&revoke)]), 2, 11);

    let result =
        reduce_governance(fixture.account(), &[authorize_two, authorize_one, revoke]).unwrap();
    let state = &result.devices[0];
    assert_eq!(state.generations.len(), 2);
    assert!(!state.generations[0].active);
    assert!(state.generations[1].active);
    let manifest = result.manifest.unwrap();
    assert_eq!(
        manifest.id_body.active_devices.as_slice()[0].device_generation,
        2
    );
    assert_eq!(manifest.id_body.generation, 3);
}

#[test]
fn revoked_generation_rotation_permutations_converge() {
    let fixture = Fixture::new();
    let stable_id = DeviceId::from_bytes([43; 32]);
    let generation_one = device_with_id(stable_id, 1, 10);
    let generation_two = device_with_id(stable_id, 2, 20);
    let authorize_one = fixture.authorize(&generation_one, fixture.mailbox, refs([]), 0, 10);
    let revoke = fixture.revoke(stable_id, 1, refs([id(&authorize_one)]), 1);
    let authorize_two =
        fixture.authorize(&generation_two, fixture.mailbox, refs([id(&revoke)]), 2, 11);
    let operations = [authorize_one, revoke, authorize_two];
    let baseline = reduce_governance(fixture.account(), &operations).unwrap();

    for order in permutations3() {
        let input: Vec<_> = order
            .into_iter()
            .map(|index| operations[index].clone())
            .collect();
        assert_eq!(
            reduce_governance(fixture.account(), &input).unwrap(),
            baseline
        );
    }
    assert!(baseline.devices[0].generations[1].active);
}

struct Fixture {
    root: RootSigningKey,
    device_a: DeviceKeyBundle,
    mailbox: MailboxInboxId,
}

impl Fixture {
    fn new() -> Self {
        Self::with_mnemonic(MNEMONIC)
    }

    fn with_mnemonic(mnemonic: &str) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        Self {
            root,
            device_a: device_with_id(DeviceId::from_bytes([1; 32]), 1, 1),
            mailbox: MailboxInboxId::from_bytes([8; 32]),
        }
    }

    fn account(&self) -> AccountId {
        self.root.account_id()
    }

    fn device(&self, id_byte: u8, generation: u32) -> DeviceKeyBundle {
        device_with_id(DeviceId::from_bytes([id_byte; 32]), generation, id_byte)
    }

    fn authorize(
        &self,
        device: &DeviceKeyBundle,
        mailbox: MailboxInboxId,
        parents: GovernanceRefs,
        height: u64,
        endpoint_byte: u8,
    ) -> RootGovernanceEnvelope {
        self.root
            .authorize_device(
                device,
                IrohEndpointId::from_bytes([endpoint_byte; 32]),
                mailbox,
                parents,
                height,
            )
            .unwrap()
    }

    fn revoke(
        &self,
        device_id: DeviceId,
        generation: u32,
        parents: GovernanceRefs,
        height: u64,
    ) -> RootGovernanceEnvelope {
        self.revoke_at(device_id, generation, 0, None, parents, height)
    }

    fn revoke_at(
        &self,
        device_id: DeviceId,
        generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        parents: GovernanceRefs,
        height: u64,
    ) -> RootGovernanceEnvelope {
        self.root
            .revoke_device(
                device_id,
                generation,
                frozen_seq,
                frozen_head,
                parents,
                height,
            )
            .unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn revoke_with_lanes(
        &self,
        device_id: DeviceId,
        generation: u32,
        frozen_seq: u64,
        frozen_head: Option<OperationId>,
        relationship_lane_map_root: SparseMerkleRoot,
        room_lane_map_root: Option<SparseMerkleRoot>,
        parents: GovernanceRefs,
        height: u64,
    ) -> RootGovernanceEnvelope {
        self.root
            .revoke_device_with_lanes(
                device_id,
                generation,
                frozen_seq,
                frozen_head,
                relationship_lane_map_root,
                room_lane_map_root,
                parents,
                height,
            )
            .unwrap()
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

fn device_with_id(device_id: DeviceId, generation: u32, key_byte: u8) -> DeviceKeyBundle {
    device_with_material(
        device_id,
        generation,
        key_byte.wrapping_add(50),
        key_byte.wrapping_add(100),
    )
}

fn device_with_material(
    device_id: DeviceId,
    generation: u32,
    signing_byte: u8,
    encryption_byte: u8,
) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        generation,
        &mut ScriptEntropy {
            values: [
                device_id.into_bytes(),
                [signing_byte; 32],
                [encryption_byte; 32],
            ],
            index: 0,
        },
    )
    .unwrap()
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
}

fn id(operation: &RootGovernanceEnvelope) -> GovernanceOpId {
    operation.unsigned.governance_op_id
}

fn tamper(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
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

fn all_permutations(length: usize) -> Vec<Vec<usize>> {
    fn visit(index: usize, values: &mut [usize], output: &mut Vec<Vec<usize>>) {
        if index == values.len() {
            output.push(values.to_vec());
            return;
        }
        for swap_index in index..values.len() {
            values.swap(index, swap_index);
            visit(index + 1, values, output);
            values.swap(index, swap_index);
        }
    }

    let mut values: Vec<_> = (0..length).collect();
    let mut output = Vec::new();
    visit(0, &mut values, &mut output);
    output
}

fn pending_and_activation(fixture: &Fixture) -> (DeviceKeyBundle, Vec<RootGovernanceEnvelope>) {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{DeviceActivatedPayload, DeviceAuthorizedPayload},
        pairing_bootstrap::PairingBootstrapHash,
        wire::WireVersion,
    };
    let first = fixture.authorize(&fixture.device_a, fixture.mailbox, refs([]), 0, 10);
    let joiner = fixture.device(2, 1);
    let old = fixture.authorize(&joiner, fixture.mailbox, refs([id(&first)]), 1, 11);
    let payload: DeviceAuthorizedPayload =
        decode_canonical_body(old.unsigned.id_body.action_payload.as_slice()).unwrap();
    let pending = fixture
        .root
        .authorize_pending_device_payload(payload, refs([id(&first)]), 1)
        .unwrap();
    let activation = joiner
        .signing_key()
        .activate_device(
            DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: fixture.account(),
                device_id: joiner.device_id(),
                device_generation: joiner.generation(),
                authorization_op_id: id(&pending),
                bootstrap_hash: PairingBootstrapHash::from_bytes([91; 32]),
            },
            refs([id(&pending)]),
            2,
        )
        .unwrap();
    (joiner, vec![first, pending, activation])
}

#[test]
fn schema_two_authorization_is_pending_and_absent_from_manifest_until_self_activation() {
    let fixture = Fixture::new();
    let (joiner, nodes) = pending_and_activation(&fixture);
    let pending = reduce_governance(fixture.account(), &nodes[..2]).unwrap();
    let generation = &pending
        .devices
        .iter()
        .find(|device| device.device_id == joiner.device_id())
        .unwrap()
        .generations[0];
    assert!(generation.pending);
    assert!(!generation.active);
    assert_eq!(generation.activation_id, None);
    assert_eq!(pending.manifest.unwrap().id_body.active_devices.len(), 1);
    let active = reduce_governance(fixture.account(), &nodes).unwrap();
    let generation = &active
        .devices
        .iter()
        .find(|device| device.device_id == joiner.device_id())
        .unwrap()
        .generations[0];
    assert!(!generation.pending);
    assert!(generation.active);
    assert_eq!(generation.activation_id, Some(id(&nodes[2])));
    assert_eq!(active.manifest.unwrap().id_body.active_devices.len(), 2);
}

#[test]
fn activation_and_concurrent_revoke_converge_frozen_in_every_arrival_order() {
    let fixture = Fixture::new();
    let (joiner, mut nodes) = pending_and_activation(&fixture);
    let pending_id = id(&nodes[1]);
    nodes.push(fixture.revoke(joiner.device_id(), 1, refs([pending_id]), 2));
    let baseline = reduce_governance(fixture.account(), &nodes).unwrap();
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    let order = [a, b, c, d];
                    if order
                        .into_iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        != 4
                    {
                        continue;
                    }
                    let permuted = order.map(|index| nodes[index].clone());
                    assert_eq!(
                        reduce_governance(fixture.account(), &permuted).unwrap(),
                        baseline
                    );
                }
            }
        }
    }
    let generation = &baseline
        .devices
        .iter()
        .find(|device| device.device_id == joiner.device_id())
        .unwrap()
        .generations[0];
    assert!(!generation.active);
    assert!(!generation.pending);
    assert_eq!(generation.freezes.len(), 1);
    assert_eq!(baseline.manifest.unwrap().id_body.active_devices.len(), 1);
}

#[test]
fn activation_rejects_wrong_key_wrong_authorization_and_frozen_causal_past() {
    use hub_core::{codec::decode_canonical_body, governance::DeviceActivatedPayload};
    let fixture = Fixture::new();
    let (joiner, nodes) = pending_and_activation(&fixture);
    let payload: DeviceActivatedPayload =
        decode_canonical_body(nodes[2].unsigned.id_body.action_payload.as_slice()).unwrap();
    let other = fixture.device(3, 1);
    let wrong_key = other
        .signing_key()
        .activate_device(payload.clone(), refs([id(&nodes[1])]), 2)
        .unwrap();
    let mut wrong_payload = payload.clone();
    wrong_payload.authorization_op_id = id(&nodes[0]);
    let wrong_authorization = joiner
        .signing_key()
        .activate_device(wrong_payload, refs([id(&nodes[1])]), 2)
        .unwrap();
    let freeze = fixture.revoke(joiner.device_id(), 1, refs([id(&nodes[1])]), 2);
    let frozen = joiner
        .signing_key()
        .activate_device(payload, refs([id(&freeze)]), 3)
        .unwrap();
    for invalid in [wrong_key, wrong_authorization, frozen] {
        let mut input = nodes[..2].to_vec();
        input.push(freeze.clone());
        input.push(invalid.clone());
        let reduced = reduce_governance(fixture.account(), &input).unwrap();
        assert!(
            reduced
                .rejected
                .iter()
                .any(|node| node.governance_op_id == id(&invalid)
                    && node.reason == GovernanceRejectionReason::InvalidActivation)
        );
    }
}

#[test]
fn activation_requires_ancestry_and_cannot_be_a_root_action_or_sign_other_actions() {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{DeviceActivatedPayload, GovernanceEnvelope},
    };
    let fixture = Fixture::new();
    let (joiner, nodes) = pending_and_activation(&fixture);
    let payload: DeviceActivatedPayload =
        decode_canonical_body(nodes[2].unsigned.id_body.action_payload.as_slice()).unwrap();
    let no_ancestry = joiner
        .signing_key()
        .activate_device(payload, refs([id(&nodes[0])]), 1)
        .unwrap();
    let mut invalid_signature = nodes[2].clone();
    invalid_signature.root_signature = tamper(invalid_signature.root_signature);
    let root_form = GovernanceEnvelope::Root((*nodes[2]).clone());
    for invalid in [no_ancestry, invalid_signature, root_form] {
        let mut input = nodes[..2].to_vec();
        input.push(invalid.clone());
        let reduced = reduce_governance(fixture.account(), &input).unwrap();
        assert!(
            reduced
                .rejected
                .iter()
                .any(|node| node.governance_op_id == id(&invalid))
        );
        assert_eq!(reduced.manifest.unwrap().id_body.active_devices.len(), 1);
    }
    let GovernanceEnvelope::Device { mut device } = nodes[2].clone() else {
        panic!("device envelope expected")
    };
    device.envelope.unsigned = nodes[0].unsigned.clone();
    assert!(
        GovernanceEnvelope::Device { device }
            .validate_integrity()
            .is_err()
    );
    assert!(
        fixture
            .root
            .sign_governance(nodes[2].unsigned.clone())
            .is_err()
    );
}

#[test]
fn unrelated_key_duplicate_cannot_shadow_the_valid_activation_in_any_arrival_order() {
    use hub_core::{codec::decode_canonical_body, governance::DeviceActivatedPayload};
    let fixture = Fixture::new();
    let (_, nodes) = pending_and_activation(&fixture);
    let payload: DeviceActivatedPayload =
        decode_canonical_body(nodes[2].unsigned.id_body.action_payload.as_slice()).unwrap();
    let unrelated = fixture
        .device(4, 1)
        .signing_key()
        .activate_device(
            payload,
            nodes[2].unsigned.id_body.parents.clone(),
            nodes[2].unsigned.id_body.logical_height,
        )
        .unwrap();
    assert_eq!(id(&unrelated), id(&nodes[2]));
    let baseline = reduce_governance(fixture.account(), &nodes).unwrap();
    for copies in [
        [unrelated.clone(), nodes[2].clone()],
        [nodes[2].clone(), unrelated],
    ] {
        let mut input = nodes[..2].to_vec();
        input.extend(copies);
        assert_eq!(
            reduce_governance(fixture.account(), &input).unwrap(),
            baseline
        );
    }
}

#[test]
fn activation_without_its_authorization_is_buffered_until_the_parent_arrives() {
    let fixture = Fixture::new();
    let (_, nodes) = pending_and_activation(&fixture);
    let buffered =
        reduce_governance(fixture.account(), &[nodes[0].clone(), nodes[2].clone()]).unwrap();
    assert!(buffered.rejected.is_empty());
    assert_eq!(buffered.buffered[0].governance_op_id, id(&nodes[2]));
    assert_eq!(
        buffered.buffered[0].reason,
        GovernanceBufferReason::MissingParents(vec![id(&nodes[1])])
    );
    assert!(
        reduce_governance(fixture.account(), &nodes)
            .unwrap()
            .buffered
            .is_empty()
    );
}
