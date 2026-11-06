use std::sync::{Arc, Barrier};

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeviceId, GovernanceOpId},
    wire::{Ed25519Signature, SparseMerkleRoot},
};
use hub_crypto::{AccountMnemonic, RootSigningKey};
use hub_store::{GovernanceStoreError, Store};

const PHRASE: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn root() -> RootSigningKey {
    AccountMnemonic::import(PHRASE)
        .expect("mnemonic")
        .derive_root_signing_key()
        .expect("root")
}

fn operation(
    root: &RootSigningKey,
    marker: u8,
    parents: Vec<GovernanceOpId>,
    logical_height: u64,
) -> GovernanceEnvelope {
    root.revoke_device(
        DeviceId::from_bytes([marker; 32]),
        1,
        0,
        None,
        GovernanceRefs::new(parents).expect("bounded parents"),
        logical_height,
    )
    .expect("governance operation")
}

fn id(operation: &GovernanceEnvelope) -> GovernanceOpId {
    operation.unsigned.governance_op_id
}

#[test]
fn governance_dag_survives_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let genesis = operation(&root, 1, vec![], 0);
    let genesis_id = id(&genesis);
    let child = operation(&root, 2, vec![genesis_id], 1);
    let child_id = id(&child);

    let store = Store::open(Some(temp.path())).expect("store");
    assert_eq!(
        store.governance().append(&genesis, &[]).unwrap(),
        vec![genesis_id]
    );
    assert_eq!(
        store.governance().append(&child, &[genesis_id]).unwrap(),
        vec![child_id]
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.governance().frontier(account_id).unwrap(),
        vec![child_id]
    );
    assert_eq!(
        reopened
            .governance()
            .persisted_frontier_token(account_id)
            .unwrap(),
        vec![child_id]
    );
    assert_eq!(
        reopened.governance().get(account_id, genesis_id).unwrap(),
        Some(genesis)
    );
    assert_eq!(
        reopened.governance().get(account_id, child_id).unwrap(),
        Some(child)
    );
}

#[test]
fn fork_updates_sorted_frontier_without_losing_sibling() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let genesis = operation(&root, 1, vec![], 0);
    let genesis_id = id(&genesis);
    let left = operation(&root, 2, vec![genesis_id], 1);
    let right = operation(&root, 3, vec![genesis_id], 1);
    let left_id = id(&left);
    let right_id = id(&right);
    let mut fork = vec![left_id, right_id];
    fork.sort_unstable();

    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&genesis, &[]).unwrap();
    store.governance().append(&left, &[genesis_id]).unwrap();
    assert_eq!(store.governance().append(&right, &[left_id]).unwrap(), fork);
    assert_eq!(store.governance().frontier(account_id).unwrap(), fork);
}

#[test]
fn stale_frontier_rejects_without_mutation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let genesis = operation(&root, 1, vec![], 0);
    let genesis_id = id(&genesis);
    let stale = operation(&root, 2, vec![genesis_id], 1);
    let stale_id = id(&stale);
    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&genesis, &[]).unwrap();

    assert!(matches!(
        store.governance().append(&stale, &[]),
        Err(GovernanceStoreError::FrontierConflict { .. })
    ));
    assert_eq!(
        store.governance().frontier(account_id).unwrap(),
        vec![genesis_id]
    );
    assert_eq!(store.governance().get(account_id, stale_id).unwrap(), None);
}

#[test]
fn missing_parent_and_wrong_height_reject_without_mutation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let genesis = operation(&root, 1, vec![], 0);
    let genesis_id = id(&genesis);
    let missing_id = GovernanceOpId::from_bytes([9; 32]);
    let missing = operation(&root, 2, vec![missing_id], 1);
    let wrong_height = operation(&root, 3, vec![genesis_id], 2);
    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&genesis, &[]).unwrap();

    assert!(matches!(
        store.governance().append(&missing, &[genesis_id]),
        Err(GovernanceStoreError::MissingParent(id)) if id == missing_id
    ));
    assert!(matches!(
        store.governance().append(&wrong_height, &[genesis_id]),
        Err(GovernanceStoreError::LogicalHeightMismatch {
            expected: 1,
            actual: 2
        })
    ));
    assert_eq!(
        store.governance().frontier(account_id).unwrap(),
        vec![genesis_id]
    );
    assert_eq!(
        store.governance().get(account_id, id(&missing)).unwrap(),
        None
    );
    assert_eq!(
        store
            .governance()
            .get(account_id, id(&wrong_height))
            .unwrap(),
        None
    );
}

#[test]
fn invalid_root_signature_rejects_without_mutation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let mut invalid = operation(&root, 70, vec![], 0);
    invalid.signature = Ed25519Signature::from_bytes([0; 64]);
    let operation_id = id(&invalid);
    let store = Store::open(Some(temp.path())).expect("store");

    assert!(matches!(
        store.governance().append(&invalid, &[]),
        Err(GovernanceStoreError::InvalidOperation)
    ));
    assert!(store.governance().frontier(account_id).unwrap().is_empty());
    assert_eq!(
        store.governance().get(account_id, operation_id).unwrap(),
        None
    );
}

#[test]
fn room_freeze_root_rejects_without_mutating_frontier() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let operation = root
        .revoke_device_with_lanes(
            DeviceId::from_bytes([81; 32]),
            1,
            0,
            None,
            SparseMerkleRoot::from_bytes([82; 32]),
            Some(SparseMerkleRoot::from_bytes([83; 32])),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
            1,
        )
        .unwrap();
    let operation_id = id(&operation);
    let store = Store::open(Some(temp.path())).expect("store");

    assert!(matches!(
        store.governance().append(&operation, &[]),
        Err(GovernanceStoreError::RoomFreezePublicationUnavailable)
    ));
    assert!(store.governance().frontier(account_id).unwrap().is_empty());
    assert_eq!(
        store.governance().get(account_id, operation_id).unwrap(),
        None
    );
}

#[test]
fn continuation_rejects_concurrent_frontier_change() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let first = operation(&root, 73, vec![], 0);
    let second = operation(&root, 74, vec![], 0);
    let third = operation(&root, 75, vec![], 0);
    let store = Store::open(Some(temp.path())).expect("store");
    let frontier = store.governance().append(&first, &[]).unwrap();
    store.governance().append(&second, &frontier).unwrap();

    let first_page = store
        .governance()
        .load_page(account_id, None, 1)
        .expect("audited first page");
    let cursor = first_page.next_operation_id.expect("continuation");
    store
        .governance()
        .append(&third, &first_page.frontier)
        .unwrap();

    assert!(matches!(
        store.governance().load_continuation_page(
            account_id,
            cursor,
            &first_page.frontier,
            1
        ),
        Err(GovernanceStoreError::FrontierConflict { expected, actual })
            if expected == first_page.frontier && actual != expected
    ));
}

#[test]
fn concurrent_same_expected_frontier_allows_one_commit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let first = operation(&root, 1, vec![], 0);
    let second = operation(&root, 2, vec![], 0);
    let first_id = id(&first);
    let second_id = id(&second);
    let store = Arc::new(Store::open(Some(temp.path())).expect("store"));
    let barrier = Arc::new(Barrier::new(3));

    let handles = [first, second].map(|operation| {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            barrier.wait();
            store.governance().append(&operation, &[])
        })
    });
    barrier.wait();
    let results = handles.map(|handle| handle.join().expect("join"));

    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(GovernanceStoreError::FrontierConflict { .. })))
            .count(),
        1
    );
    let frontier = store.governance().frontier(account_id).unwrap();
    assert_eq!(frontier.len(), 1);
    assert!(frontier == vec![first_id] || frontier == vec![second_id]);

    let loser = if frontier == vec![first_id] {
        operation(&root, 2, vec![], 0)
    } else {
        operation(&root, 1, vec![], 0)
    };
    let mut converged = vec![first_id, second_id];
    converged.sort_unstable();
    assert_eq!(
        store.governance().append(&loser, &frontier).unwrap(),
        converged
    );
}

#[test]
fn frontier_never_exceeds_the_wire_parent_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let store = Store::open(Some(temp.path())).expect("store");
    let mut frontier = Vec::new();
    for marker in 1..=32 {
        let operation = operation(&root, marker, vec![], 0);
        frontier = store.governance().append(&operation, &frontier).unwrap();
    }
    assert_eq!(frontier.len(), 32);
    let overflow = operation(&root, 33, vec![], 0);
    assert!(matches!(
        store.governance().append(&overflow, &frontier),
        Err(GovernanceStoreError::FrontierQuotaExceeded)
    ));
}
