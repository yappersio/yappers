//! Governance checkpoint reducer tests (G1-G5, F1, F2, F4): a device that holds the whole
//! history and one that holds only the newest closing checkpoint and what is above it derive
//! the same devices, heads, manifest and generation, and both equal the keep-everything oracle.

use super::test_support::*;
use super::*;
use hub_core::{
    governance::{GovernanceCheckpointPayload, GovernanceRefs},
    ids::IrohEndpointId,
    relationship_smt::RelationshipLaneMap,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
        out.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

/// Deterministic xorshift for the generated graphs.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn bundle(seed: u8, generation: u32) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(generation, &mut Entropy(seed)).unwrap()
}

fn height(ops: &[GovernanceEnvelope], parents: &[GovernanceOpId]) -> u64 {
    parents
        .iter()
        .map(|parent| {
            ops.iter()
                .find(|op| op.unsigned.governance_op_id == *parent)
                .unwrap()
                .unsigned
                .id_body
                .logical_height
        })
        .max()
        .map_or(0, |height| height + 1)
}

fn refs(mut parents: Vec<GovernanceOpId>) -> GovernanceRefs {
    parents.sort_unstable();
    parents.dedup();
    GovernanceRefs::new(parents).unwrap()
}

fn heads(ops: &[GovernanceEnvelope]) -> Vec<GovernanceOpId> {
    let parents: BTreeSet<_> = ops
        .iter()
        .flat_map(|op| op.unsigned.id_body.parents.as_slice().iter().copied())
        .collect();
    let mut heads: Vec<_> = ops
        .iter()
        .map(|op| op.unsigned.governance_op_id)
        .filter(|id| !parents.contains(id))
        .collect();
    heads.sort_unstable();
    heads
}

fn authorize_at(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    parents: Vec<GovernanceOpId>,
    ops: &[GovernanceEnvelope],
    pending: bool,
) -> GovernanceEnvelope {
    let parents = refs(parents);
    let height = height(ops, parents.as_slice());
    let endpoint = IrohEndpointId::from_bytes(*device.signing_key().public_key().as_bytes());
    if pending {
        root.authorize_pending_device(device, endpoint, parents, height)
            .unwrap()
    } else {
        root.authorize_device(device, endpoint, parents, height)
            .unwrap()
    }
}

fn activate_at(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    authorization: GovernanceOpId,
    parents: Vec<GovernanceOpId>,
    ops: &[GovernanceEnvelope],
) -> GovernanceEnvelope {
    let parents = refs(parents);
    let height = height(ops, parents.as_slice());
    device
        .sign_mailbox_activation(unsigned(
            root.account_id(),
            GovernanceActionKind::DEVICE_ACTIVATED,
            encode_canonical_body(&DeviceActivatedPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                authorization_op_id: authorization,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [9; 32],
                ),
                ext: Default::default(),
            })
            .unwrap(),
            parents.into_inner(),
            height,
            1,
        ))
        .unwrap()
}

fn revoke_at(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    parents: Vec<GovernanceOpId>,
    ops: &[GovernanceEnvelope],
    at_ms: u64,
) -> GovernanceEnvelope {
    let parents = refs(parents);
    let height = height(ops, parents.as_slice());
    root.revoke_device_with_lanes(
        device.device_id(),
        device.generation(),
        0,
        None,
        RelationshipLaneMap::from_heads(&[]).unwrap().root(),
        None,
        parents,
        height,
        at_ms,
    )
    .unwrap()
}

/// A checkpoint over every head of `ops`, stating what they reduce to, in one part.
fn checkpoint(root: &RootSigningKey, ops: &[GovernanceEnvelope]) -> GovernanceEnvelope {
    let parts = checkpoint_parts(root, ops);
    assert_eq!(parts.len(), 1);
    parts.into_iter().next().unwrap()
}

/// Every part of a checkpoint over every head of `ops`, chained.
fn checkpoint_parts(root: &RootSigningKey, ops: &[GovernanceEnvelope]) -> Vec<GovernanceEnvelope> {
    let complete = validate_complete_governance(root.account_id(), ops).unwrap();
    let payloads = governance_checkpoint_payloads(&complete).unwrap();
    let mut parts: Vec<GovernanceEnvelope> = Vec::new();
    for payload in &payloads {
        let part = match parts.last() {
            None => checkpoint_with(root, ops, payload),
            Some(previous) => root
                .sign_governance_checkpoint(
                    payload,
                    refs(vec![previous.unsigned.governance_op_id]),
                    previous.unsigned.id_body.logical_height + 1,
                )
                .unwrap(),
        };
        parts.push(part);
    }
    parts
}

fn checkpoint_with(
    root: &RootSigningKey,
    ops: &[GovernanceEnvelope],
    payload: &GovernanceCheckpointPayload,
) -> GovernanceEnvelope {
    let heads = heads(ops);
    let height = height(ops, &heads);
    root.sign_governance_checkpoint(payload, refs(heads), height)
        .unwrap()
}

/// The operations a device that pruned below `base` holds: the base and its descendants.
fn above(ops: &[GovernanceEnvelope], base: GovernanceOpId) -> Vec<GovernanceEnvelope> {
    let mut kept = BTreeSet::from([base]);
    let mut sorted = ops.to_vec();
    sorted.sort_by_key(|op| op.unsigned.id_body.logical_height);
    for op in &sorted {
        if op
            .unsigned
            .id_body
            .parents
            .as_slice()
            .iter()
            .any(|parent| kept.contains(parent))
        {
            kept.insert(op.unsigned.governance_op_id);
        }
    }
    ops.iter()
        .filter(|op| kept.contains(&op.unsigned.governance_op_id))
        .cloned()
        .collect()
}

/// What every holder must agree on.
fn verdict(reduction: &GovernanceReduction) -> impl PartialEq + std::fmt::Debug {
    (
        reduction.devices.clone(),
        reduction.governance_heads.clone(),
        reduction.manifest.clone(),
        reduction.accepted_count,
        reduction.removed_generations.clone(),
    )
}

fn oracle(account: AccountId, ops: &[GovernanceEnvelope]) -> GovernanceReduction {
    KEEP_EVERYTHING_ORACLE.set(true);
    let reduction = reduce_governance(account, ops);
    KEEP_EVERYTHING_ORACLE.set(false);
    reduction.unwrap()
}

/// Checks every holder of `ops` agrees: the whole history, the pruned closure above the base
/// and the keep-everything oracle.
fn assert_holders_agree(account: AccountId, ops: &[GovernanceEnvelope]) -> usize {
    let full = reduce_governance(account, ops).unwrap();
    assert!(full.buffered.is_empty());
    let expected = oracle(account, ops);
    assert_eq!(
        verdict(&full),
        verdict(&expected),
        "checkpoint-rooted != oracle"
    );
    let Some(base) = full.base_checkpoint else {
        return ops.len();
    };
    let pruned_ops = above(ops, base);
    let pruned = reduce_governance(account, &pruned_ops).unwrap();
    assert!(pruned.buffered.is_empty(), "{:?}", pruned.buffered);
    assert_eq!(pruned.base_checkpoint, Some(base));
    assert_eq!(verdict(&pruned), verdict(&full), "pruned != full");
    // Every operation the pruned holder keeps has the same verdict.
    for node in &pruned.accepted {
        assert!(full.accepted.contains(node));
    }
    pruned_ops.len()
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Unpaired,
    Pending(GovernanceOpId),
    Active,
    Removed,
}

/// Generates pairing, activation, removal, restated removal, stale authorization and
/// checkpoint steps, with concurrent branches, and checks every prefix.
#[test]
fn full_history_pruned_and_oracle_holders_agree_on_generated_graphs() {
    let root = root();
    let account = root.account_id();
    for run in 0..6_u64 {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ (run + 1));
        let seeds: Vec<u8> = (0..5).map(|index| 10 + index * 4).collect();
        let mut generation = vec![0_u32; seeds.len()];
        let mut status = vec![Status::Unpaired; seeds.len()];
        // Genesis: one immediate device.
        let first = bundle(seeds[0], 1);
        let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
        generation[0] = 1;
        status[0] = Status::Active;
        let mut checkpoints = 0;
        for step in 0..60 {
            let current_heads = heads(&ops);
            // Mostly build on every head; sometimes branch from one older operation.
            let parents = if rng.below(5) == 0 && ops.len() > 2 {
                let pick = rng.below(ops.len() as u64) as usize;
                vec![ops[pick].unsigned.governance_op_id]
            } else {
                current_heads.clone()
            };
            let device = rng.below(seeds.len() as u64) as usize;
            let at_ms = 1_000 + step;
            let op = match (rng.below(6), status[device]) {
                (0 | 1, Status::Unpaired | Status::Removed) => {
                    generation[device] += 1;
                    let key = bundle(seeds[device], generation[device]);
                    let pending = rng.below(3) != 0;
                    let op = authorize_at(&root, &key, parents, &ops, pending);
                    status[device] = if pending {
                        Status::Pending(op.unsigned.governance_op_id)
                    } else {
                        Status::Active
                    };
                    op
                }
                (_, Status::Pending(authorization)) if rng.below(2) == 0 => {
                    let key = bundle(seeds[device], generation[device]);
                    let mut parents = parents;
                    parents.push(authorization);
                    status[device] = Status::Active;
                    activate_at(&root, &key, authorization, parents, &ops)
                }
                (2 | 3, Status::Active | Status::Pending(_)) => {
                    let key = bundle(seeds[device], generation[device]);
                    status[device] = Status::Removed;
                    revoke_at(&root, &key, parents, &ops, at_ms)
                }
                // A restated removal, or a stale authorization of an earlier generation.
                (4, Status::Removed) => {
                    let key = bundle(seeds[device], generation[device]);
                    revoke_at(&root, &key, parents, &ops, at_ms)
                }
                (5, _) if generation[device] > 1 && rng.below(4) == 0 => {
                    let key = bundle(seeds[device], generation[device] - 1);
                    authorize_at(&root, &key, parents, &ops, false)
                }
                _ => {
                    if validate_complete_governance(account, &ops).is_err() {
                        continue;
                    }
                    checkpoints += 1;
                    checkpoint(&root, &ops)
                }
            };
            ops.push(op);
            if heads(&ops).len() > GOVERNANCE_HEADS_PARENTS {
                ops.pop();
                continue;
            }
            assert_holders_agree(account, &ops);
        }
        assert!(checkpoints > 0, "run {run} wrote no checkpoint");
    }
}

/// A device that holds the covered operations refuses a checkpoint that states anything other
/// than what they reduce to (G2), and so does everything above it.
#[test]
fn full_history_refuses_a_checkpoint_with_a_wrong_count_digest_or_freeze() {
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let second = bundle(14, 1);
    let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    ops.push(authorize_at(&root, &second, heads(&ops), &ops, false));
    ops.push(revoke_at(&root, &second, heads(&ops), &ops, 77));
    let complete = validate_complete_governance(account, &ops).unwrap();
    let honest = governance_checkpoint_payloads(&complete).unwrap().remove(0);

    let mut wrong_count = honest.clone();
    wrong_count.base_accepted_count += 1;
    let mut wrong_digest = honest.clone();
    wrong_digest.covered_digest[0] ^= 1;
    let mut wrong_freeze = honest.clone();
    let mut devices = wrong_freeze.devices.clone().into_inner();
    for device in &mut devices {
        let mut generations = device.generations.clone().into_inner();
        for generation in &mut generations {
            let mut freezes = generation.freezes.clone().into_inner();
            for freeze in &mut freezes {
                freeze.revoked_at_ms += 1;
            }
            generation.freezes = hub_core::bounded::BoundedVec::new(freezes).unwrap();
        }
        device.generations = hub_core::bounded::BoundedVec::new(generations).unwrap();
    }
    wrong_freeze.devices = hub_core::bounded::BoundedVec::new(devices).unwrap();

    let good = checkpoint_with(&root, &ops, &honest);
    let mut accepted = ops.clone();
    accepted.push(good.clone());
    let reduction = reduce_governance(account, &accepted).unwrap();
    assert!(reduction.rejected.is_empty());
    assert_eq!(
        reduction.base_checkpoint,
        Some(good.unsigned.governance_op_id)
    );

    for payload in [wrong_count, wrong_digest, wrong_freeze] {
        let lying = checkpoint_with(&root, &ops, &payload);
        let mut set = ops.clone();
        set.push(lying.clone());
        let third = bundle(18, 1);
        set.push(authorize_at(&root, &third, heads(&set), &set, false));
        let reduction = reduce_governance(account, &set).unwrap();
        assert!(reduction.rejected.iter().any(|node| {
            node.governance_op_id == lying.unsigned.governance_op_id
                && node.reason == GovernanceRejectionReason::InvalidCheckpoint
        }));
        assert_eq!(
            reduction.rejected.len(),
            2,
            "what rests on it is refused too"
        );
        assert_eq!(reduction.base_checkpoint, None);
    }
}

/// A device that holds only the checkpoint derives the same manifest id and generation (H1,
/// F4) and still knows a removed generation's keys and freeze (F1), and the generation keeps
/// counting through checkpoints.
#[test]
fn a_checkpoint_only_holder_keeps_generation_and_removed_keys() {
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let second = bundle(14, 1);
    let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    ops.push(authorize_at(&root, &second, heads(&ops), &ops, true));
    let authorization = ops[1].unsigned.governance_op_id;
    ops.push(activate_at(
        &root,
        &second,
        authorization,
        heads(&ops),
        &ops,
    ));
    ops.push(revoke_at(&root, &second, heads(&ops), &ops, 99));
    let k1 = checkpoint(&root, &ops);
    ops.push(k1.clone());
    let second_again = bundle(14, 2);
    ops.push(authorize_at(&root, &second_again, heads(&ops), &ops, true));
    let reauthorization = ops.last().unwrap().unsigned.governance_op_id;
    ops.push(activate_at(
        &root,
        &second_again,
        reauthorization,
        heads(&ops),
        &ops,
    ));
    let k2 = checkpoint(&root, &ops);
    ops.push(k2.clone());

    let full = validate_complete_governance(account, &ops).unwrap();
    let pruned_ops = above(&ops, k2.unsigned.governance_op_id);
    assert_eq!(pruned_ops.len(), 1);
    let pruned = validate_complete_governance(account, &pruned_ops).unwrap();
    let full_manifest = full.reduction().manifest.clone().unwrap();
    let pruned_manifest = pruned.reduction().manifest.clone().unwrap();
    assert_eq!(full_manifest, pruned_manifest);
    assert_eq!(full_manifest.id_body.generation as usize, ops.len());
    assert_eq!(full_manifest.id_body.active_devices.len(), 2);
    let removed = pruned
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == second.device_id())
        .unwrap();
    let generation_one = &removed.generations[0];
    assert_eq!(generation_one.freezes.len(), 1);
    assert_eq!(generation_one.freezes[0].revoked_at_ms, 99);
    assert_eq!(
        generation_one
            .authorization
            .as_ref()
            .unwrap()
            .signing_public_key,
        second.signing_key().public_key()
    );

    // A revocation above the pruned checkpoint still freezes generation 2 on both holders.
    let mut more = ops.clone();
    more.push(revoke_at(&root, &second_again, heads(&more), &more, 123));
    let mut pruned_more = pruned_ops.clone();
    pruned_more.push(more.last().unwrap().clone());
    let full = validate_complete_governance(account, &more).unwrap();
    let pruned = validate_complete_governance(account, &pruned_more).unwrap();
    assert_eq!(verdict(full.reduction()), verdict(pruned.reduction()));
    assert_eq!(
        full.reduction()
            .manifest
            .as_ref()
            .unwrap()
            .id_body
            .active_devices
            .len(),
        1
    );
}

/// A repeated or removed activation above the checkpoint is void on both holders, though the
/// activation it repeats, and the removal that saw it, are pruned.
#[test]
fn covered_activations_and_removals_still_void_activations_above_the_checkpoint() {
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let second = bundle(14, 1);
    let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    ops.push(authorize_at(&root, &second, heads(&ops), &ops, true));
    let authorization = ops[1].unsigned.governance_op_id;
    ops.push(activate_at(
        &root,
        &second,
        authorization,
        heads(&ops),
        &ops,
    ));
    let k = checkpoint(&root, &ops);
    ops.push(k.clone());
    ops.push(activate_at(
        &root,
        &second,
        authorization,
        heads(&ops),
        &ops,
    ));
    let repeat = ops.last().unwrap().unsigned.governance_op_id;
    let full = reduce_governance(account, &ops).unwrap();
    assert!(full.void_activations.contains(&repeat));
    assert_holders_agree(account, &ops);
}

/// Code 5 is odd: a build that does not read it needs a newer app; a checkpoint at a schema
/// this build does not read needs a newer app here too, and is never ignored.
#[test]
fn checkpoint_is_critical_for_a_build_that_cannot_read_it() {
    assert_eq!(GovernanceActionKind::CHECKPOINT.code() % 2, 1);
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    let honest = checkpoint(&root, &ops);
    for (kind, schema) in [
        (GovernanceActionKind::CHECKPOINT, 2),
        (GovernanceActionKind::from_code(9).unwrap(), 1),
    ] {
        let mut body = honest.unsigned.id_body.clone();
        body.action_kind = kind;
        body.action_schema_version = schema;
        let unsigned = hub_core::governance::GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: hub_core::governance::derive_governance_op_id(&body).unwrap(),
            id_body: body,
        };
        assert_eq!(
            unsigned.id_body.action_semantics(),
            GovernanceSemantics::NeedsNewerApp
        );
        let future = GovernanceEnvelope {
            signer: hub_core::governance::GovernanceSigner::Root,
            unsigned,
            signature: honest.signature,
        };
        let mut set = ops.clone();
        set.push(future);
        let reduction = reduce_governance(account, &set).unwrap();
        assert!(reduction.needs_newer_app());
        assert_eq!(
            reduction.manifest.unwrap(),
            reduce_governance(account, &ops).unwrap().manifest.unwrap()
        );
    }
}

/// A pruned closure whose root checkpoint lies about nothing still cannot hide an operation
/// below a second, unconnected root: only one root checkpoint is accepted; the other waits on
/// its missing parents.
#[test]
fn only_one_root_checkpoint_seeds_a_pruned_closure() {
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    let k1 = checkpoint(&root, &ops);
    ops.push(k1.clone());
    let second = bundle(14, 1);
    ops.push(authorize_at(&root, &second, heads(&ops), &ops, false));
    let k2 = checkpoint(&root, &ops);
    ops.push(k2.clone());
    let set = vec![k1, k2.clone()];
    let reduction = reduce_governance(account, &set).unwrap();
    assert_eq!(
        reduction.base_checkpoint,
        Some(k2.unsigned.governance_op_id)
    );
    assert_eq!(reduction.buffered.len(), 1);
}

/// A table larger than one operation travels as a chain of parts; a holder of only the parts
/// and what is above them derives what a full-history holder does.
#[test]
fn a_large_device_table_splits_into_parts_and_still_seeds_a_pruned_closure() {
    let root = root();
    let account = root.account_id();
    let mut ops: Vec<GovernanceEnvelope> = Vec::new();
    // Enough removed generations that one part cannot hold the table.
    for index in 0..720_u32 {
        let seed = (index % 60) as u8 * 4 + 10;
        let generation = index / 60 + 1;
        let key = bundle(seed, generation);
        let parents = heads(&ops);
        ops.push(authorize_at(&root, &key, parents, &ops, false));
        if index >= 1 {
            let parents = heads(&ops);
            ops.push(revoke_at(&root, &key, parents, &ops, 5));
        }
    }
    let parts = checkpoint_parts(&root, &ops);
    assert!(parts.len() >= 2, "{} parts", parts.len());
    ops.extend(parts.iter().cloned());
    let full = reduce_governance(account, &ops).unwrap();
    assert!(full.rejected.is_empty());
    assert_eq!(
        full.base_checkpoint,
        Some(parts[0].unsigned.governance_op_id)
    );
    assert_eq!(assert_holders_agree(account, &ops), parts.len());

    // A lost middle part leaves the pruned closure incomplete, never a different authority.
    let mut missing = above(&ops, parts[0].unsigned.governance_op_id);
    missing.retain(|op| op.unsigned.governance_op_id != parts[1].unsigned.governance_op_id);
    let reduction = reduce_governance(account, &missing).unwrap();
    assert!(!reduction.buffered.is_empty());
}

fn seen_at(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    checkpoint: GovernanceOpId,
    parents: Vec<GovernanceOpId>,
    ops: &[GovernanceEnvelope],
) -> GovernanceEnvelope {
    let parents = refs(parents);
    let height = height(ops, parents.as_slice());
    device
        .signing_key()
        .sign_checkpoint_seen(
            &hub_core::governance::GovernanceCheckpointSeenPayload {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                checkpoint_id: checkpoint,
                ext: Default::default(),
            },
            parents,
            height,
        )
        .unwrap()
}

fn rejection(reduction: &GovernanceReduction, id: GovernanceOpId) -> GovernanceRejectionReason {
    reduction
        .rejected
        .iter()
        .find(|node| node.governance_op_id == id)
        .map(|node| node.reason.clone())
        .unwrap()
}

/// A checkpoint seen is accepted only from the live generation it names, with its checkpoint in
/// its past; it changes no device state. The base becomes prunable only once every active or
/// pending generation stated it (or was authorized above it).
#[test]
fn a_checkpoint_is_prunable_once_every_live_generation_saw_it() {
    let root = root();
    let account = root.account_id();
    let active = bundle(10, 1);
    let pending = bundle(40, 1);
    let stranger = bundle(70, 1);
    let mut ops = vec![authorize_at(&root, &active, vec![], &[], false)];
    let pending_auth = authorize_at(
        &root,
        &pending,
        vec![ops[0].unsigned.governance_op_id],
        &ops,
        true,
    );
    ops.push(pending_auth);
    let base = checkpoint(&root, &ops);
    let base_id = base.unsigned.governance_op_id;
    ops.push(base);
    let reduction = reduce_governance(account, &ops).unwrap();
    assert_eq!(reduction.base_checkpoint, Some(base_id));
    assert_eq!(reduction.prunable_base, None, "nobody saw it yet");

    let active_seen = seen_at(&root, &active, base_id, vec![base_id], &ops);
    ops.push(active_seen.clone());
    let reduction = reduce_governance(account, &ops).unwrap();
    assert!(reduction.rejected.is_empty(), "{:?}", reduction.rejected);
    assert_eq!(
        reduction.prunable_base, None,
        "the pending device has not seen it"
    );
    let before = reduce_governance(account, &ops[..3]).unwrap();

    // A key no live generation holds, and a seen whose checkpoint is not in its past, are refused.
    let unbound = seen_at(&root, &stranger, base_id, vec![base_id], &ops);
    let early = seen_at(
        &root,
        &pending,
        base_id,
        vec![ops[1].unsigned.governance_op_id],
        &ops,
    );
    let mut refused = ops.clone();
    refused.extend([unbound.clone(), early.clone()]);
    let reduction = reduce_governance(account, &refused).unwrap();
    assert_eq!(
        rejection(&reduction, unbound.unsigned.governance_op_id),
        GovernanceRejectionReason::UnboundDeviceSigner
    );
    assert_eq!(
        rejection(&reduction, early.unsigned.governance_op_id),
        GovernanceRejectionReason::InvalidCheckpoint
    );

    let pending_seen = seen_at(
        &root,
        &pending,
        base_id,
        vec![active_seen.unsigned.governance_op_id],
        &ops,
    );
    ops.push(pending_seen);
    let full = reduce_governance(account, &ops).unwrap();
    assert!(full.rejected.is_empty(), "{:?}", full.rejected);
    assert_eq!(full.prunable_base, Some(base_id));
    // Seens change no device state, only the generation and heads.
    assert_eq!(full.devices, before.devices);
    assert_eq!(full.removed_generations, before.removed_generations);
    // A holder that pruned below the base agrees, and still sees it prunable.
    assert_holders_agree(account, &ops);
    let pruned = reduce_governance(account, &above(&ops, base_id)).unwrap();
    assert_eq!(pruned.prunable_base, Some(base_id));
}

/// MAJOR 3: a lying checkpoint -- here one that states a removed generation as never frozen --
/// never becomes prunable where the truth is held. Every live device holds the covered history,
/// refuses the lie, and so cannot state it saw it: its checkpoint seen is refused too, and the
/// covered operations stay. Only a holder handed nothing but the lie (which no live device
/// signed a seen for, so no honest store ever pruned to it) reduces from it; the root signed it,
/// and the full holders keep the evidence that refutes it.
#[test]
fn a_lying_checkpoint_is_never_seen_so_nothing_is_pruned_to_it() {
    let root = root();
    let account = root.account_id();
    let live = bundle(10, 1);
    let removed = bundle(14, 1);
    let mut ops = vec![authorize_at(&root, &live, vec![], &[], false)];
    ops.push(authorize_at(&root, &removed, heads(&ops), &ops, false));
    ops.push(revoke_at(&root, &removed, heads(&ops), &ops, 77));
    let complete = validate_complete_governance(account, &ops).unwrap();
    let mut lie = governance_checkpoint_payloads(&complete).unwrap().remove(0);
    let mut devices = lie.devices.clone().into_inner();
    for device in &mut devices {
        let mut generations = device.generations.clone().into_inner();
        for generation in &mut generations {
            generation.freezes = hub_core::bounded::BoundedVec::new(Vec::new()).unwrap();
        }
        device.generations = hub_core::bounded::BoundedVec::new(generations).unwrap();
    }
    lie.devices = hub_core::bounded::BoundedVec::new(devices).unwrap();
    let lying = checkpoint_with(&root, &ops, &lie);
    let lying_id = lying.unsigned.governance_op_id;
    let mut held = ops.clone();
    held.push(lying.clone());
    let seen = seen_at(&root, &live, lying_id, vec![lying_id], &held);
    held.push(seen.clone());

    let reduction = reduce_governance(account, &held).unwrap();
    assert_eq!(
        rejection(&reduction, lying_id),
        GovernanceRejectionReason::InvalidCheckpoint
    );
    assert!(
        reduction
            .rejected
            .iter()
            .any(|node| node.governance_op_id == seen.unsigned.governance_op_id),
        "a seen of a refused checkpoint is refused with it"
    );
    assert_eq!(reduction.base_checkpoint, None);
    assert_eq!(reduction.prunable_base, None);
    // The removal stays in force on the full holder.
    let state = reduction
        .devices
        .iter()
        .find(|device| device.device_id == removed.device_id())
        .unwrap();
    assert!(!state.generations[0].active);
    assert!(!state.generations[0].freezes.is_empty());
}

/// MAJOR 4: a full-history holder checks each checkpoint against what it covers once, not on
/// every reduction, and a set whose checkpoints all fail to close it (an operation concurrent
/// with every one of them) still reduces to the oracle's verdict without a base.
#[test]
fn checkpoint_verdicts_are_reused_across_reductions_and_failing_bases_cost_one_pass() {
    let root = root();
    let account = root.account_id();
    let first = bundle(10, 1);
    let mut ops = vec![authorize_at(&root, &first, vec![], &[], false)];
    let genesis = ops[0].unsigned.governance_op_id;
    let mut checkpoints = 0;
    for round in 0..8_u8 {
        let device = bundle(40 + round, 1);
        ops.push(authorize_at(&root, &device, heads(&ops), &ops, false));
        ops.push(revoke_at(
            &root,
            &device,
            heads(&ops),
            &ops,
            100 + u64::from(round),
        ));
        ops.push(checkpoint(&root, &ops));
        checkpoints += 1;
    }
    let closed = reduce_governance(account, &ops).unwrap();
    assert!(
        closed.base_checkpoint.is_some(),
        "the newest checkpoint closes the set"
    );

    reset_governance_validation_counts();
    let again = reduce_governance(account, &ops).unwrap();
    assert_eq!(verdict(&again), verdict(&closed));
    assert_eq!(
        governance_validation_counts().reductions,
        1,
        "no checkpoint of the {checkpoints} is checked against its covered operations again"
    );

    // An authorization concurrent with every checkpoint: none closes the set.
    let late = bundle(90, 1);
    ops.push(authorize_at(&root, &late, vec![genesis], &ops, false));
    let open = reduce_governance(account, &ops).unwrap();
    assert!(open.base_checkpoint.is_none());
    assert!(open.buffered.is_empty());
    let expected = oracle(account, &ops);
    assert_eq!(verdict(&open), verdict(&expected));
}

/// Distinct keys for many devices: each fill is a fresh hash of a counter.
struct Wide(u64);
impl EntropySource for Wide {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
        for chunk in out.chunks_mut(32) {
            self.0 += 1;
            let hash = blake3::hash(&self.0.to_le_bytes());
            chunk.copy_from_slice(&hash.as_bytes()[..chunk.len()]);
        }
        Ok(())
    }
}

/// An account whose lost device stays authorized and never states it saw a checkpoint, so it
/// never prunes, after `cycles` pairings (authorize, activate, remove), each preceded by a checkpoint when
/// due and followed by the writer's own checkpoint seen, as the pairing approval writes them.
fn blocked_account(cycles: u64) -> (RootSigningKey, Vec<GovernanceEnvelope>) {
    let root = root();
    let account = root.account_id();
    let writer = bundle(10, 1);
    let lost = bundle(20, 1);
    let mut ops = vec![authorize_at(&root, &writer, vec![], &[], false)];
    ops.push(authorize_at(&root, &lost, heads(&ops), &ops, false));
    for cycle in 0..cycles {
        let complete = validate_complete_governance(account, &ops).unwrap();
        if governance_checkpoint_due(&complete) {
            let parts = checkpoint_parts(&root, &ops);
            let last = parts.last().unwrap().unsigned.governance_op_id;
            ops.extend(parts);
            ops.push(seen_at(&root, &writer, last, vec![last], &ops));
            let reduction = reduce_governance(account, &ops).unwrap();
            assert!(reduction.rejected.is_empty(), "{:?}", reduction.rejected);
            assert!(reduction.base_checkpoint.is_some());
            assert_eq!(
                reduction.prunable_base, None,
                "the lost device blocks pruning"
            );
            assert_eq!(reduction.base_unseen_by, vec![(lost.device_id(), 1)]);
        }
        let device = DeviceKeyBundle::generate(1, &mut Wide(cycle * 16)).unwrap();
        let authorization = authorize_at(&root, &device, heads(&ops), &ops, true);
        let authorization_id = authorization.unsigned.governance_op_id;
        ops.push(authorization);
        ops.push(activate_at(
            &root,
            &device,
            authorization_id,
            heads(&ops),
            &ops,
        ));
        ops.push(revoke_at(&root, &device, heads(&ops), &ops, 100 + cycle));
    }
    (root, ops)
}

/// M1: a lost but active device blocks pruning, so every operation stays held. Checkpoints are
/// still due on the operations above the base, not the held ones: each restates no more device
/// generations than operations were added since the one before it, so N pairings write O(N)
/// checkpoint bytes (counting held operations, every pairing past the first checkpoint wrote one
/// whole table). And each checkpoint is checked from the one before it, so a full-history holder
/// with no cached verdict checks every held operation at most once, not once per checkpoint.
#[test]
fn a_blocked_account_checkpoints_and_checks_in_linear_cost() {
    let (root, ops) = blocked_account(100);
    let account = root.account_id();
    let is_checkpoint = |op: &&GovernanceEnvelope| {
        op.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT
    };
    let bytes = |op: &GovernanceEnvelope| encode_canonical_body(op).unwrap().len();
    let checkpoints = ops.iter().filter(is_checkpoint).count();
    let checkpoint_bytes = ops.iter().filter(is_checkpoint).map(bytes).sum::<usize>();
    let other_bytes = ops
        .iter()
        .filter(|op| !is_checkpoint(op))
        .map(bytes)
        .sum::<usize>();
    assert!(
        (2..=4).contains(&checkpoints),
        "{checkpoints} checkpoints over 100 pairings"
    );
    assert!(
        checkpoint_bytes <= other_bytes,
        "{checkpoint_bytes} checkpoint bytes for {other_bytes} other bytes"
    );

    forget_checkpoint_verdicts();
    COVERED_OPERATIONS.set(0);
    let full = reduce_governance(account, &ops).unwrap();
    let covered = COVERED_OPERATIONS.get();
    let below_newest = ops.len() - full.above_base.len();
    assert!(
        covered <= below_newest,
        "{covered} operations checked for {below_newest} below the newest of {checkpoints}"
    );
    assert_eq!(full.prunable_base, None);
    let expected = oracle(account, &ops);
    assert_eq!(verdict(&full), verdict(&expected));
}
