//! Governance checkpoints in the store: a checkpoint prunes what it covers once every live
//! device stated it saw it, so stored governance follows the live devices, not the account's
//! history, and an operation concurrent with the checkpoint still finds its parents.

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeviceId, GovernanceOpId},
};
use hub_crypto::{AccountMnemonic, RootSigningKey};
use hub_viewbase::{governance_checkpoint_payloads, validate_complete_governance};
use redb::ReadableDatabase;

use super::{append_in_write, snapshot_in_read};
use crate::Store;

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn root() -> RootSigningKey {
    AccountMnemonic::import(PHRASE)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
}

fn heads_and_height(store: &Store, root: &RootSigningKey) -> (Vec<GovernanceOpId>, u64) {
    let read = store.database().begin_read().unwrap();
    let snapshot = snapshot_in_read(&read, root.account_id()).unwrap();
    let height = snapshot
        .operations
        .iter()
        .filter(|op| snapshot.frontier.contains(&op.unsigned.governance_op_id))
        .map(|op| op.unsigned.id_body.logical_height + 1)
        .max()
        .unwrap_or(0);
    (snapshot.frontier, height)
}

fn removal(root: &RootSigningKey, parents: &[GovernanceOpId], height: u64) -> GovernanceEnvelope {
    root.revoke_device(
        DeviceId::from_bytes([7; 32]),
        1,
        0,
        None,
        GovernanceRefs::new(parents.to_vec()).unwrap(),
        height,
    )
    .unwrap()
}

fn checkpoint_over_store(store: &Store, root: &RootSigningKey) -> GovernanceEnvelope {
    let read = store.database().begin_read().unwrap();
    let snapshot = snapshot_in_read(&read, root.account_id()).unwrap();
    let complete = validate_complete_governance(root.account_id(), &snapshot.operations).unwrap();
    let payload = governance_checkpoint_payloads(&complete).unwrap().remove(0);
    let (heads, height) = heads_and_height(store, root);
    root.sign_governance_checkpoint(&payload, GovernanceRefs::new(heads).unwrap(), height)
        .unwrap()
}

/// `device`'s checkpoint seen of `checkpoint` over the store's current heads.
fn seen_over_store(
    store: &Store,
    root: &RootSigningKey,
    device: &hub_crypto::DeviceKeyBundle,
    checkpoint: GovernanceOpId,
) -> GovernanceEnvelope {
    let (heads, height) = heads_and_height(store, root);
    seen_over(root, device, checkpoint, heads, height)
}

fn seen_over(
    root: &RootSigningKey,
    device: &hub_crypto::DeviceKeyBundle,
    checkpoint: GovernanceOpId,
    heads: Vec<GovernanceOpId>,
    height: u64,
) -> GovernanceEnvelope {
    device
        .signing_key()
        .sign_checkpoint_seen(
            &hub_core::governance::GovernanceCheckpointSeenPayload {
                version: hub_core::wire::WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                checkpoint_id: checkpoint,
                ext: Default::default(),
            },
            GovernanceRefs::new(heads).unwrap(),
            height,
        )
        .unwrap()
}

/// Appends `operation` over the store's current heads.
fn append_over_heads(store: &Store, root: &RootSigningKey, operation: &GovernanceEnvelope) {
    let (heads, _) = heads_and_height(store, root);
    store.governance().append(operation, &heads).unwrap();
}

fn stored(store: &Store, root: &RootSigningKey) -> Vec<GovernanceEnvelope> {
    let read = store.database().begin_read().unwrap();
    snapshot_in_read(&read, root.account_id())
        .unwrap()
        .operations
}

/// Appends `total` governance operations with a checkpoint every `cadence`: the store never
/// holds more than about one cadence of operations, while the manifest generation keeps counting
/// every operation ever accepted.
fn run_past(total: usize, cadence: usize) -> RunCost {
    super::REDUCED_OPERATIONS.with(|count| count.set(0));
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let root = root();
    let account = root.account_id();
    let first = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(3)).unwrap();
    let genesis = root
        .authorize_device(
            &first,
            hub_core::ids::IrohEndpointId::from_bytes([5; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    store.governance().append(&genesis, &[]).unwrap();
    let mut appended = 1_usize;
    let mut most_stored = 0_usize;
    let mut seens = 0_u64;
    while appended < total {
        let write = store.database().begin_write().unwrap();
        for _ in 0..cadence.saturating_sub(1) {
            let (heads, height) = {
                let snapshot = super::snapshot_in_write(&write, account).unwrap();
                let height = snapshot
                    .operations
                    .iter()
                    .filter(|op| snapshot.frontier.contains(&op.unsigned.governance_op_id))
                    .map(|op| op.unsigned.id_body.logical_height + 1)
                    .max()
                    .unwrap();
                (snapshot.frontier, height)
            };
            let op = removal(&root, &heads, height);
            append_in_write(&write, &op, &heads).unwrap();
            appended += 1;
        }
        write.commit().unwrap();
        most_stored = most_stored.max(stored(&store, &root).len());
        let checkpoint = checkpoint_over_store(&store, &root);
        let (heads, _) = heads_and_height(&store, &root);
        store.governance().append(&checkpoint, &heads).unwrap();
        appended += 1;
        assert!(
            stored(&store, &root).len() > 1,
            "nothing is pruned before the live device saw the checkpoint"
        );
        let seen = seen_over_store(&store, &root, &first, checkpoint.unsigned.governance_op_id);
        append_over_heads(&store, &root, &seen);
        appended += 1;
        seens += 1;
        assert_eq!(
            stored(&store, &root).len(),
            2,
            "once the only live device saw it, the checkpoint prunes what it covers"
        );
    }
    let cost = RunCost {
        appended,
        seens,
        reduced: super::REDUCED_OPERATIONS.with(std::cell::Cell::get),
    };
    assert!(appended > total);
    assert!(most_stored <= cadence + 2, "{most_stored}");
    let operations = stored(&store, &root);
    let complete = validate_complete_governance(account, &operations).unwrap();
    assert_eq!(complete.reduction().accepted_count, appended);
    let manifest = complete.reduction().manifest.clone().unwrap();
    assert_eq!(manifest.id_body.generation as usize, appended);
    assert_eq!(manifest.id_body.active_devices.len(), 1);
    // The store's own consistency checks accept the pruned graph.
    let (heads, height) = heads_and_height(&store, &root);
    store
        .governance()
        .append(&removal(&root, &heads, height), &heads)
        .unwrap();
    cost
}

/// What the store's governance writes reduced over one [`run_past`].
struct RunCost {
    appended: usize,
    seens: u64,
    reduced: u64,
}

struct Fixed(u8);
impl hub_crypto::EntropySource for Fixed {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
        out.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn checkpoints_keep_stored_governance_bounded() {
    run_past(2_000, 64);
}

/// MAJOR 4: appends over a growing history do bounded work each. A root-signed append and a
/// checkpoint reduce nothing; a seen reduces the stored governance once (at most a cadence of
/// operations, the checkpoint and the seen) and prunes from that same reduction. Twice the
/// history costs twice the work.
#[test]
fn appends_over_a_growing_history_do_bounded_work_each() {
    let cadence = 64_u64;
    let once = run_past(1_024, 64);
    let twice = run_past(2_048, 64);
    for cost in [&once, &twice] {
        assert!(
            cost.reduced <= cost.seens * (cadence + 4),
            "one reduction of at most a cadence per seen: {} over {} seens",
            cost.reduced,
            cost.seens
        );
    }
    let per_append = |cost: &RunCost| cost.reduced as f64 / cost.appended as f64;
    assert!(
        per_append(&twice) <= per_append(&once) * 1.1,
        "work per append stays flat: {} then {}",
        per_append(&once),
        per_append(&twice)
    );
}

/// Past twice the old 100,000-operation store wall (L6): 200,001 operations and more.
#[test]
#[ignore = "about a minute in debug; run with --ignored"]
fn two_hundred_thousand_governance_operations_stay_bounded() {
    run_past(200_001, 64);
}

/// A closure pruned at a checkpoint merges into a store that still holds what it covers, and the
/// store prunes there too; one that omits an operation above the checkpoint is refused.
#[test]
fn a_pruned_closure_merges_over_covered_history() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = Store::open(Some(source_dir.path())).unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let target = Store::open(Some(target_dir.path())).unwrap();
    let root = root();
    let first = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(3)).unwrap();
    let genesis = root
        .authorize_device(
            &first,
            hub_core::ids::IrohEndpointId::from_bytes([5; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    for store in [&source, &target] {
        store.governance().append(&genesis, &[]).unwrap();
    }
    let mut ops = vec![genesis.clone()];
    for _ in 0..3 {
        let (heads, height) = heads_and_height(&source, &root);
        let op = removal(&root, &heads, height);
        source.governance().append(&op, &heads).unwrap();
        target.governance().append(&op, &heads).unwrap();
        ops.push(op);
    }
    let checkpoint = checkpoint_over_store(&source, &root);
    let (heads, _) = heads_and_height(&source, &root);
    source.governance().append(&checkpoint, &heads).unwrap();
    let seen = seen_over_store(&source, &root, &first, checkpoint.unsigned.governance_op_id);
    append_over_heads(&source, &root, &seen);
    let (heads, height) = heads_and_height(&source, &root);
    let above = removal(&root, &heads, height);
    source.governance().append(&above, &heads).unwrap();
    let pruned = stored(&source, &root);
    assert_eq!(pruned.len(), 3);

    target
        .governance()
        .merge_closure(&pruned, &[above.unsigned.governance_op_id])
        .unwrap();
    let mut held = stored(&target, &root)
        .into_iter()
        .map(|op| op.unsigned.governance_op_id)
        .collect::<Vec<_>>();
    held.sort_unstable();
    let mut expected = pruned
        .iter()
        .map(|op| op.unsigned.governance_op_id)
        .collect::<Vec<_>>();
    expected.sort_unstable();
    assert_eq!(
        held, expected,
        "the target prunes below the same checkpoint"
    );

    // A closure rooted at the checkpoint that omits the stored operation above it is refused.
    let only_checkpoint = vec![checkpoint.clone()];
    assert!(
        target
            .governance()
            .merge_closure(&only_checkpoint, &[checkpoint.unsigned.governance_op_id])
            .is_err()
    );
}

fn ids(operations: &[GovernanceEnvelope]) -> Vec<GovernanceOpId> {
    let mut ids = operations
        .iter()
        .map(|op| op.unsigned.governance_op_id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

fn manifest_of(store: &Store, root: &RootSigningKey) -> hub_core::manifest::DeviceManifest {
    validate_complete_governance(root.account_id(), &stored(store, root))
        .unwrap()
        .reduction()
        .manifest
        .clone()
        .unwrap()
}

/// What two devices of one account and a peer hold through a checkpoint written while another
/// device signed an operation concurrent with it (`concurrent`): the holder that wrote the
/// checkpoint keeps what it covers until the other device states it saw it, so the concurrent
/// operation still finds its parents when it arrives; a second checkpoint then closes both,
/// and every holder converges on the same pruned governance.
fn prune_then_deliver(
    concurrent: impl Fn(
        &RootSigningKey,
        &hub_crypto::DeviceKeyBundle,
        GovernanceOpId,
        &[GovernanceOpId],
        u64,
    ) -> GovernanceEnvelope,
    other_pending: bool,
) {
    let writer_dir = tempfile::tempdir().unwrap();
    let writer = Store::open(Some(writer_dir.path())).unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let other_store = Store::open(Some(other_dir.path())).unwrap();
    let peer_dir = tempfile::tempdir().unwrap();
    let peer_store = Store::open(Some(peer_dir.path())).unwrap();
    let lagging_dir = tempfile::tempdir().unwrap();
    let lagging_peer = Store::open(Some(lagging_dir.path())).unwrap();
    let local_peer = hub_core::ids::AccountId::from_bytes([77; 32]);
    let root = root();
    let account = root.account_id();
    let first = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(3)).unwrap();
    let other = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(90)).unwrap();
    let genesis = root
        .authorize_device(
            &first,
            hub_core::ids::IrohEndpointId::from_bytes([5; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    let endpoint = hub_core::ids::IrohEndpointId::from_bytes([6; 32]);
    let parents = GovernanceRefs::new(vec![genesis.unsigned.governance_op_id]).unwrap();
    let other_authorization = if other_pending {
        root.authorize_pending_device(&other, endpoint, parents, 1)
    } else {
        root.authorize_device(&other, endpoint, parents, 1)
    }
    .unwrap();
    let mut history = vec![genesis.clone(), other_authorization.clone()];
    for store in [&writer, &other_store] {
        store.governance().append(&genesis, &[]).unwrap();
        append_over_heads(store, &root, &other_authorization);
    }
    for _ in 0..3 {
        let (heads, height) = heads_and_height(&writer, &root);
        let op = removal(&root, &heads, height);
        writer.governance().append(&op, &heads).unwrap();
        other_store.governance().append(&op, &heads).unwrap();
        history.push(op);
    }
    for store in [&peer_store, &lagging_peer] {
        store
            .peer_governance()
            .merge_verified_closure(local_peer, account, &history)
            .unwrap();
    }

    // The other device signs an operation over the shared heads; meanwhile the writer
    // checkpoints them and states it saw its own checkpoint.
    let (shared_heads, shared_height) = heads_and_height(&writer, &root);
    let concurrent = concurrent(
        &root,
        &other,
        other_authorization.unsigned.governance_op_id,
        &shared_heads,
        shared_height,
    );
    other_store
        .governance()
        .append(&concurrent, &shared_heads)
        .unwrap();
    let checkpoint = checkpoint_over_store(&writer, &root);
    append_over_heads(&writer, &root, &checkpoint);
    let writer_seen = seen_over_store(&writer, &root, &first, checkpoint.unsigned.governance_op_id);
    append_over_heads(&writer, &root, &writer_seen);
    assert_eq!(
        stored(&writer, &root).len(),
        history.len() + 2,
        "the other live device has not seen the checkpoint: nothing is pruned"
    );
    let writer_closure = stored(&writer, &root);
    for store in [&peer_store, &lagging_peer] {
        store
            .peer_governance()
            .merge_verified_closure(local_peer, account, &writer_closure)
            .unwrap();
    }
    let peer_held = || {
        peer_store
            .peer_governance()
            .snapshot(local_peer, account)
            .unwrap()
            .unwrap()
            .operations
    };
    assert_eq!(
        peer_held().len(),
        history.len() + 2,
        "a peer prunes on the same rule"
    );

    // The checkpoint reaches the other device, which states it saw it over everything it held,
    // its concurrent operation included. Delivered to the writer, both find their parents.
    let union = [writer_closure.clone(), vec![concurrent.clone()]].concat();
    other_store
        .governance()
        .merge_closure(&union, &ids_frontier(&[&union]))
        .unwrap();
    let other_seen = seen_over_store(
        &other_store,
        &root,
        &other,
        checkpoint.unsigned.governance_op_id,
    );
    append_over_heads(&other_store, &root, &other_seen);
    append_over_heads(&writer, &root, &concurrent);
    append_over_heads(&writer, &root, &other_seen);
    assert_eq!(
        ids(&stored(&writer, &root)),
        ids(&stored(&other_store, &root))
    );
    assert!(
        validate_complete_governance(account, &stored(&writer, &root))
            .unwrap()
            .reduction()
            .base_checkpoint
            .is_none(),
        "the concurrent operation keeps the checkpoint from closing everything"
    );

    peer_store
        .peer_governance()
        .merge_verified_closure(local_peer, account, &stored(&writer, &root))
        .unwrap();

    // A second checkpoint closes both; once both devices saw it, every holder prunes to it.
    let second = checkpoint_over_store(&writer, &root);
    append_over_heads(&writer, &root, &second);
    let writer_seen = seen_over_store(&writer, &root, &first, second.unsigned.governance_op_id);
    append_over_heads(&writer, &root, &writer_seen);
    let writer_closure = stored(&writer, &root);
    other_store
        .governance()
        .merge_closure(&writer_closure, &ids_frontier(&[&writer_closure]))
        .unwrap();
    let other_seen = seen_over_store(
        &other_store,
        &root,
        &other,
        second.unsigned.governance_op_id,
    );
    append_over_heads(&other_store, &root, &other_seen);
    append_over_heads(&writer, &root, &other_seen);
    let pruned = stored(&writer, &root);
    assert_eq!(pruned.len(), 3, "the second checkpoint and both seens");
    assert_eq!(ids(&pruned), ids(&stored(&other_store, &root)));
    assert_eq!(
        manifest_of(&writer, &root),
        manifest_of(&other_store, &root)
    );
    peer_store
        .peer_governance()
        .merge_verified_closure(local_peer, account, &pruned)
        .unwrap();
    assert_eq!(
        ids(&peer_held()),
        ids(&pruned),
        "the peer converges on the pruned closure"
    );
    // F1: a peer that held the first checkpoint but never the concurrent operation nor the
    // other device's seen cannot union the pruned closure (two roots); it adopts it.
    lagging_peer
        .peer_governance()
        .merge_verified_closure(local_peer, account, &pruned)
        .unwrap();
    assert_eq!(
        ids(&lagging_peer
            .peer_governance()
            .snapshot(local_peer, account)
            .unwrap()
            .unwrap()
            .operations),
        ids(&pruned),
        "a peer that missed the concurrent operation adopts the pruned closure"
    );
    // Every operation ever accepted still counts: the history, both checkpoints, the concurrent
    // operation and the four seens.
    assert_eq!(
        validate_complete_governance(account, &pruned)
            .unwrap()
            .reduction()
            .accepted_count,
        history.len() + 7
    );
}

/// The heads of the union of `sets`.
fn ids_frontier(sets: &[&[GovernanceEnvelope]]) -> Vec<GovernanceOpId> {
    let all = sets.concat();
    let parents = all
        .iter()
        .flat_map(|op| op.unsigned.id_body.parents.as_slice().iter().copied())
        .collect::<std::collections::BTreeSet<_>>();
    let mut heads = all
        .iter()
        .map(|op| op.unsigned.governance_op_id)
        .filter(|id| !parents.contains(id))
        .collect::<Vec<_>>();
    heads.sort_unstable();
    heads.dedup();
    heads
}

/// A paired device's activation signed before the checkpoint reached it.
#[test]
fn a_concurrent_activation_arrives_after_the_checkpoint() {
    prune_then_deliver(
        |root, other, authorization, heads, height| {
            other
                .signing_key()
                .activate_device(
                    hub_core::governance::DeviceActivatedPayload {
                        version: hub_core::wire::WireVersion::new(),
                        account_id: root.account_id(),
                        device_id: other.device_id(),
                        device_generation: other.generation(),
                        authorization_op_id: authorization,
                        bootstrap_hash:
                            hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([9; 32]),
                        ext: Default::default(),
                    },
                    GovernanceRefs::new(heads.to_vec()).unwrap(),
                    height,
                )
                .unwrap()
        },
        true,
    );
}

/// A root revocation another device signed before the checkpoint reached it.
#[test]
fn a_concurrent_revocation_arrives_after_the_checkpoint() {
    prune_then_deliver(
        |root, _, _, heads, height| removal(root, heads, height),
        false,
    );
}

/// G3, the monotone floor: a peer that stores a closure pruned at a checkpoint never takes an
/// older pruned closure for it. The two cannot union (two roots), and adopting the older one
/// would drop the newer checkpoint and every operation above it.
#[test]
fn a_peer_never_rolls_back_below_its_stored_checkpoint() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = Store::open(Some(source_dir.path())).unwrap();
    let peer_dir = tempfile::tempdir().unwrap();
    let peer = Store::open(Some(peer_dir.path())).unwrap();
    let local_peer = hub_core::ids::AccountId::from_bytes([77; 32]);
    let root = root();
    let account = root.account_id();
    let first = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(3)).unwrap();
    let genesis = root
        .authorize_device(
            &first,
            hub_core::ids::IrohEndpointId::from_bytes([5; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    source.governance().append(&genesis, &[]).unwrap();
    let mut pruned = Vec::new();
    for _ in 0..2 {
        for _ in 0..3 {
            let (heads, height) = heads_and_height(&source, &root);
            source
                .governance()
                .append(&removal(&root, &heads, height), &heads)
                .unwrap();
        }
        let checkpoint = checkpoint_over_store(&source, &root);
        append_over_heads(&source, &root, &checkpoint);
        let seen = seen_over_store(&source, &root, &first, checkpoint.unsigned.governance_op_id);
        append_over_heads(&source, &root, &seen);
        let held = stored(&source, &root);
        assert_eq!(held.len(), 2, "pruned to the checkpoint and its seen");
        pruned.push(held);
    }
    let held = || {
        peer.peer_governance()
            .snapshot(local_peer, account)
            .unwrap()
            .unwrap()
            .operations
    };

    // Older first, then newer: the newer checkpoint is higher, so it is adopted.
    peer.peer_governance()
        .merge_verified_closure(local_peer, account, &pruned[0])
        .unwrap();
    peer.peer_governance()
        .merge_verified_closure(local_peer, account, &pruned[1])
        .unwrap();
    assert_eq!(ids(&held()), ids(&pruned[1]));

    // The older closure again, replayed: refused, and nothing changes.
    assert!(
        peer.peer_governance()
            .merge_verified_closure(local_peer, account, &pruned[0])
            .is_err()
    );
    assert_eq!(ids(&held()), ids(&pruned[1]));
}

/// GOV-04: a peer that holds the covered history refuses a checkpoint that lies about it, and
/// keeps what it held.
#[test]
fn a_peer_holding_the_covered_history_refuses_a_lying_checkpoint() {
    let peer_dir = tempfile::tempdir().unwrap();
    let peer = Store::open(Some(peer_dir.path())).unwrap();
    let local_peer = hub_core::ids::AccountId::from_bytes([77; 32]);
    let root = root();
    let account = root.account_id();
    let first = hub_crypto::DeviceKeyBundle::generate(1, &mut Fixed(3)).unwrap();
    let genesis = root
        .authorize_device(
            &first,
            hub_core::ids::IrohEndpointId::from_bytes([5; 32]),
            GovernanceRefs::new(vec![]).unwrap(),
            0,
        )
        .unwrap();
    let revoke = removal(&root, &[genesis.unsigned.governance_op_id], 1);
    let full = vec![genesis.clone(), revoke.clone()];
    peer.peer_governance()
        .merge_verified_closure(local_peer, account, &full)
        .unwrap();
    let truth = validate_complete_governance(account, &full).unwrap();
    assert!(!truth.reduction().removed_generations.is_empty());

    // A checkpoint over the true heads stating the table of the history without the removal.
    let without = validate_complete_governance(account, std::slice::from_ref(&genesis)).unwrap();
    let mut payload = governance_checkpoint_payloads(&without).unwrap().remove(0);
    payload.base_accepted_count = 2;
    let lie = root
        .sign_governance_checkpoint(
            &payload,
            GovernanceRefs::new(vec![revoke.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let lie_id = lie.unsigned.governance_op_id;
    let seen = seen_over(&root, &first, lie_id, vec![lie_id], 3);
    let lying = vec![lie, seen];

    assert!(
        peer.peer_governance()
            .merge_verified_closure(local_peer, account, &lying)
            .is_err()
    );
    let held = peer
        .peer_governance()
        .snapshot(local_peer, account)
        .unwrap()
        .unwrap()
        .operations;
    assert_eq!(ids(&held), ids(&full));
}
