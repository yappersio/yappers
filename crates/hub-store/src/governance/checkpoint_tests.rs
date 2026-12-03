//! Governance checkpoints in the store: a checkpoint prunes what it covers, so stored
//! governance follows the live devices, not the account's history.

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

fn stored(store: &Store, root: &RootSigningKey) -> Vec<GovernanceEnvelope> {
    let read = store.database().begin_read().unwrap();
    snapshot_in_read(&read, root.account_id())
        .unwrap()
        .operations
}

/// Appends `total` governance operations with a checkpoint every `cadence`: the store never
/// holds more than about one cadence of operations, while the manifest generation keeps counting
/// every operation ever accepted.
fn run_past(total: usize, cadence: usize) {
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
        assert_eq!(
            stored(&store, &root).len(),
            1,
            "the checkpoint prunes what it covers"
        );
    }
    assert!(appended > total);
    assert!(most_stored <= cadence + 1, "{most_stored}");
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
    let (heads, height) = heads_and_height(&source, &root);
    let above = removal(&root, &heads, height);
    source.governance().append(&above, &heads).unwrap();
    let pruned = stored(&source, &root);
    assert_eq!(pruned.len(), 2);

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
