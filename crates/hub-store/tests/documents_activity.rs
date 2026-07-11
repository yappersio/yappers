use hub_core::{
    governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_scope_id},
    ids::AccountId,
    wire::{DocumentKindV1, WireVersionV1},
};
use hub_store::{
    ActivityStoreError, CheckpointKind, DocumentDescriptor, DocumentStoreError,
    MAX_ACTIVITY_RECORDS_PER_ACCOUNT, Store,
};

fn descriptor(account: u8, partition: u32) -> DocumentDescriptor {
    let account_id = AccountId::from_bytes([account; 32]);
    DocumentDescriptor::new(
        account_id,
        DocumentIdBodyV1 {
            version: WireVersionV1::new(),
            scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
            document_kind: DocumentKindV1::NOTE,
            partition,
            generation: 1,
        },
    )
    .unwrap()
}

#[test]
fn document_and_checkpoint_cas_survive_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let descriptor = descriptor(7, 1);
    let heads = [[1; 32], [2; 32]];
    let store = Store::open(Some(temp.path())).expect("store");

    let first = store
        .documents()
        .compare_and_replace(&descriptor, None, &heads, b"doc-v1")
        .expect("create document");
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            first.revision,
            &heads,
            CheckpointKind::AutomergeSave,
            b"checkpoint-v1",
        )
        .expect("create checkpoint");
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(first)
    );
    assert_eq!(
        reopened
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn stale_document_and_checkpoint_cas_do_not_mutate_rows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let descriptor = descriptor(8, 1);
    let heads = [[1; 32]];
    let document = store
        .documents()
        .compare_and_replace(&descriptor, None, &heads, b"trusted bytes")
        .unwrap();
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &heads,
            CheckpointKind::TrustedView,
            b"trusted checkpoint",
        )
        .unwrap();

    assert!(matches!(
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[[2; 32]], b"overwrite"),
        Err(DocumentStoreError::DocumentConflict { .. })
    ));
    assert!(matches!(
        store.documents().replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &heads,
            CheckpointKind::AutomergeSave,
            b"overwrite checkpoint",
        ),
        Err(DocumentStoreError::CheckpointConflict { .. })
    ));
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(document)
    );
    assert_eq!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn activity_is_newest_first_and_survives_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([9; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    for marker in 1_u8..=3 {
        let record = store
            .activity()
            .append(account_id, 1_000 + u64::from(marker), &[marker])
            .expect("append activity");
        assert_eq!(record.sequence, u64::from(marker));
    }
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let recent = reopened.activity().recent(account_id, 2).unwrap();
    assert_eq!(
        recent
            .iter()
            .map(|record| (record.sequence, record.metadata[0]))
            .collect::<Vec<_>>(),
        vec![(3, 3), (2, 2)]
    );
    assert!(matches!(
        reopened.activity().recent(account_id, 51),
        Err(ActivityStoreError::InvalidLimit)
    ));
}

#[test]
fn activity_prunes_oldest_at_bounded_quota() {
    let temp = tempfile::tempdir().expect("tempdir");
    let account_id = AccountId::from_bytes([10; 32]);
    let store = Store::open(Some(temp.path())).expect("store");
    for index in 0..=MAX_ACTIVITY_RECORDS_PER_ACCOUNT {
        store
            .activity()
            .append(account_id, index as u64, &(index as u64).to_be_bytes())
            .expect("append bounded activity");
    }

    let newest = store.activity().recent(account_id, 50).unwrap();
    assert_eq!(
        store.activity().retained_count(account_id).unwrap(),
        MAX_ACTIVITY_RECORDS_PER_ACCOUNT
    );
    assert_eq!(newest.len(), 50);
    assert_eq!(newest[0].sequence, 1_001);
    assert_eq!(newest[49].sequence, 952);
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    let newest = reopened.activity().recent(account_id, 50).unwrap();
    assert_eq!(
        reopened.activity().retained_count(account_id).unwrap(),
        MAX_ACTIVITY_RECORDS_PER_ACCOUNT
    );
    assert_eq!(newest[0].sequence, 1_001);
    assert_eq!(newest[49].sequence, 952);
}
