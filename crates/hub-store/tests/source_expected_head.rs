use std::sync::{Arc, Barrier};

use hub_core::{
    bounded::BoundedBytes,
    governance::{OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_operation_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
    wire::{DeviceOperationKindV1, Ed25519SignatureV1, WireVersionV1},
};
use hub_store::{SourceSelector, SourceStoreError, Store};

fn operation(seq: u64, previous: Option<OperationId>, marker: u8) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: AccountId::from_bytes([1; 32]),
        scope_id: ScopeId::from_bytes([2; 32]),
        document_id: DocumentId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        source_seq: seq,
        previous_operation_id: previous,
        created_at_ms: 1_000 + u64::from(marker),
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![marker]).unwrap(),
    };
    SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned: SignedOpUnsignedV1 {
            version: WireVersionV1::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([marker; 64]),
    }
}

fn selector() -> SourceSelector {
    SourceSelector {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([4; 32]),
        device_generation: 1,
    }
}

#[test]
fn source_expected_head_survives_restart_and_rejects_stale_append() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let first = operation(1, None, 10);
    let first_head = store.sources().append(&first, None).expect("append first");
    let second = operation(2, Some(first_head.operation_id), 11);
    let second_head = store
        .sources()
        .append(&second, Some(first_head))
        .expect("append second");

    let stale = operation(2, Some(first_head.operation_id), 12);
    assert!(matches!(
        store.sources().append(&stale, Some(first_head)),
        Err(SourceStoreError::HeadConflict {
            expected: Some(expected),
            actual: Some(actual),
        }) if expected == first_head && actual == second_head
    ));
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.sources().head(selector()).unwrap(),
        Some(second_head)
    );
    assert_eq!(
        reopened.sources().load_chain(selector()).unwrap(),
        vec![first, second]
    );
}

#[test]
fn concurrent_same_head_allows_exactly_one_append() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Arc::new(Store::open(Some(temp.path())).expect("store"));
    let first = operation(1, None, 20);
    let head = store.sources().append(&first, None).expect("first");
    let barrier = Arc::new(Barrier::new(3));
    let candidates = [
        operation(2, Some(head.operation_id), 21),
        operation(2, Some(head.operation_id), 22),
    ];
    let handles: Vec<_> = candidates
        .into_iter()
        .map(|candidate| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store.sources().append(&candidate, Some(head))
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(SourceStoreError::HeadConflict { .. })))
            .count(),
        1
    );
    assert_eq!(store.sources().load_chain(selector()).unwrap().len(), 2);
}

#[test]
fn mismatched_link_does_not_mutate_head() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let first = operation(1, None, 30);
    let head = store.sources().append(&first, None).expect("first");
    let wrong = operation(3, Some(head.operation_id), 31);
    assert!(matches!(
        store.sources().append(&wrong, Some(head)),
        Err(SourceStoreError::SourceLinkMismatch)
    ));
    assert_eq!(store.sources().head(selector()).unwrap(), Some(head));
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.sources().load_chain(selector()).unwrap(),
        vec![first]
    );
    let valid = operation(2, Some(head.operation_id), 32);
    reopened
        .sources()
        .append(&valid, Some(head))
        .expect("valid append after aborted transaction");
    assert_eq!(reopened.sources().load_chain(selector()).unwrap().len(), 2);
}

#[test]
fn paged_rebuild_covers_the_complete_chain_with_bounded_reads() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let first = operation(1, None, 40);
    let head1 = store.sources().append(&first, None).unwrap();
    let second = operation(2, Some(head1.operation_id), 41);
    let head2 = store.sources().append(&second, Some(head1)).unwrap();
    let third = operation(3, Some(head2.operation_id), 42);
    let head3 = store.sources().append(&third, Some(head2)).unwrap();

    let page1 = store.sources().load_page(selector(), 1, 2).unwrap();
    assert_eq!(page1.operations, vec![first, second]);
    assert_eq!(page1.next_source_seq, Some(3));
    assert_eq!(page1.chain_head, Some(head3));
    let page2 = store
        .sources()
        .load_page(selector(), page1.next_source_seq.unwrap(), 2)
        .unwrap();
    assert_eq!(page2.operations, vec![third]);
    assert_eq!(page2.next_source_seq, None);
    assert_eq!(page2.chain_head, Some(head3));
}
