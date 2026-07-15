use std::sync::{Arc, Barrier};

use hub_core::{
    codec::encode_canonical_body,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{DeviceId, GovernanceOpId},
    wire::{Ed25519Signature, SparseMerkleRoot},
};
use hub_crypto::{AccountMnemonic, RootSigningKey};
use hub_store::{GovernanceStoreError, Store};
use redb::{ReadableTable, TableDefinition};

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
) -> RootGovernanceEnvelope {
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

fn id(operation: &RootGovernanceEnvelope) -> GovernanceOpId {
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
    invalid.root_signature = Ed25519Signature::from_bytes([0; 64]);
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
fn paged_load_rejects_corrupt_persisted_root_signature() {
    const OPERATIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance");

    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let mut operation = operation(&root, 72, vec![], 0);
    let operation_id = id(&operation);
    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&operation, &[]).unwrap();
    let database_path = store.database_path();
    drop(store);

    operation.root_signature = Ed25519Signature::from_bytes([0; 64]);
    let canonical = encode_canonical_body(&operation).expect("canonical");
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&canonical);
    let mut key = Vec::with_capacity(64);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(operation_id.as_bytes());

    let database = redb::Database::open(database_path).expect("open raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(OPERATIONS).expect("operations table");
        table.insert(key.as_slice(), encoded.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened.governance().load_page(account_id, None, 1),
        Err(GovernanceStoreError::Corrupt(
            "governance root signature is invalid"
        ))
    ));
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
fn continuation_verifies_each_loaded_operation_signature() {
    const OPERATIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance");

    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let first = operation(&root, 76, vec![], 0);
    let second = operation(&root, 77, vec![], 0);
    let store = Store::open(Some(temp.path())).expect("store");
    let frontier = store.governance().append(&first, &[]).unwrap();
    store.governance().append(&second, &frontier).unwrap();
    let first_page = store
        .governance()
        .load_page(account_id, None, 1)
        .expect("audited first page");
    let cursor = first_page.next_operation_id.expect("continuation");

    let mut ordered = [first, second];
    ordered.sort_by_key(id);
    let mut corrupt = ordered[1].clone();
    corrupt.root_signature = Ed25519Signature::from_bytes([0; 64]);
    let corrupt_id = id(&corrupt);
    let canonical = encode_canonical_body(&corrupt).expect("canonical");
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&(canonical.len() as u32).to_be_bytes());
    encoded.extend_from_slice(&canonical);
    let mut key = Vec::with_capacity(64);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(corrupt_id.as_bytes());
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).expect("open raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(OPERATIONS).expect("operations table");
        table.insert(key.as_slice(), encoded.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened
            .governance()
            .load_continuation_page(account_id, cursor, &first_page.frontier, 1),
        Err(GovernanceStoreError::Corrupt(
            "governance root signature is invalid"
        ))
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

#[test]
fn omitted_unreferenced_head_is_reported_as_corruption() {
    const FRONTIER: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance_frontier");

    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let first = operation(&root, 50, vec![], 0);
    let second = operation(&root, 51, vec![], 0);
    let store = Store::open(Some(temp.path())).expect("store");
    let first_frontier = store.governance().append(&first, &[]).unwrap();
    let full_frontier = store.governance().append(&second, &first_frontier).unwrap();
    assert_eq!(full_frontier.len(), 2);
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).expect("open raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(FRONTIER).expect("frontier table");
        let existing = table
            .get(account_id.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        let mut omitted = existing[..4 + GovernanceOpId::BYTE_LEN].to_vec();
        omitted[2..4].copy_from_slice(&1_u16.to_be_bytes());
        table
            .insert(account_id.as_bytes().as_slice(), omitted.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened.governance().frontier(account_id),
        Err(GovernanceStoreError::Corrupt(
            "governance frontier omits an unreferenced head"
        ))
    ));
}

#[test]
fn paged_load_rejects_missing_frontier_row() {
    const FRONTIER: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance_frontier");

    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let genesis = operation(&root, 71, vec![], 0);
    let store = Store::open(Some(temp.path())).expect("store");
    store.governance().append(&genesis, &[]).unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).expect("open raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(FRONTIER).expect("frontier table");
        assert!(
            table
                .remove(account_id.as_bytes().as_slice())
                .unwrap()
                .is_some()
        );
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened.governance().load_page(account_id, None, 1),
        Err(GovernanceStoreError::Corrupt(
            "governance frontier omits an unreferenced head"
        ))
    ));
}

#[test]
fn missing_internal_parent_is_reported_as_corruption() {
    const OPERATIONS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance");

    let temp = tempfile::tempdir().expect("tempdir");
    let root = root();
    let account_id = root.account_id();
    let parent = operation(&root, 60, vec![], 0);
    let parent_id = id(&parent);
    let child = operation(&root, 61, vec![parent_id], 1);
    let store = Store::open(Some(temp.path())).expect("store");
    let frontier = store.governance().append(&parent, &[]).unwrap();
    store.governance().append(&child, &frontier).unwrap();
    let database_path = store.database_path();
    drop(store);

    let database = redb::Database::open(database_path).expect("open raw database");
    let write = database.begin_write().expect("write");
    {
        let mut table = write.open_table(OPERATIONS).expect("operations table");
        let mut key = Vec::with_capacity(64);
        key.extend_from_slice(account_id.as_bytes());
        key.extend_from_slice(parent_id.as_bytes());
        table.remove(key.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert!(matches!(
        reopened.governance().frontier(account_id),
        Err(GovernanceStoreError::Corrupt(
            "governance operation references a missing parent"
        ))
    ));
}
