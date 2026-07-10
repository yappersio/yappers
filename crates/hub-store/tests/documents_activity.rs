use hub_core::ids::{AccountId, DocumentId};
use hub_store::{ActivityStoreError, DocumentStoreError, MAX_ACTIVITY_RECORDS_PER_ACCOUNT, Store};

#[test]
fn document_and_checkpoint_cas_survive_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let document_id = DocumentId::from_bytes([7; 32]);
    let store = Store::open(Some(temp.path())).expect("store");

    let first = store
        .documents()
        .compare_and_replace(document_id, None, b"doc-v1")
        .expect("create document");
    assert_eq!(first.revision, 1);
    let checkpoint = store
        .documents()
        .replace_checkpoint(document_id, None, first.revision, b"checkpoint-v1")
        .expect("create checkpoint");
    assert_eq!(checkpoint.checkpoint_revision, 1);

    let second = store
        .documents()
        .compare_and_replace(document_id, Some(first.revision), b"doc-v2")
        .expect("replace document");
    assert!(matches!(
        store.documents().replace_checkpoint(
            document_id,
            Some(checkpoint.checkpoint_revision),
            first.revision,
            b"stale"
        ),
        Err(DocumentStoreError::DocumentRevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    let second_checkpoint = store
        .documents()
        .replace_checkpoint(
            document_id,
            Some(checkpoint.checkpoint_revision),
            second.revision,
            b"checkpoint-v2",
        )
        .expect("replace checkpoint");
    drop(store);

    let reopened = Store::open(Some(temp.path())).expect("reopen");
    assert_eq!(
        reopened.documents().get(document_id).unwrap(),
        Some(second.clone())
    );
    assert_eq!(
        reopened.documents().checkpoint(document_id).unwrap(),
        Some(second_checkpoint)
    );
    assert_eq!(
        reopened.documents().list().unwrap(),
        vec![hub_store::DocumentSummary {
            document_id,
            revision: second.revision,
            byte_len: second.bytes.len(),
        }]
    );
}

#[test]
fn stale_document_and_checkpoint_cas_do_not_mutate_rows() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let document_id = DocumentId::from_bytes([8; 32]);
    let document = store
        .documents()
        .compare_and_replace(document_id, None, b"trusted bytes")
        .unwrap();
    let checkpoint = store
        .documents()
        .replace_checkpoint(document_id, None, document.revision, b"trusted checkpoint")
        .unwrap();

    assert!(matches!(
        store
            .documents()
            .compare_and_replace(document_id, None, b"overwrite"),
        Err(DocumentStoreError::DocumentConflict { .. })
    ));
    assert!(matches!(
        store.documents().replace_checkpoint(
            document_id,
            None,
            document.revision,
            b"overwrite checkpoint"
        ),
        Err(DocumentStoreError::CheckpointConflict { .. })
    ));
    assert_eq!(store.documents().get(document_id).unwrap(), Some(document));
    assert_eq!(
        store.documents().checkpoint(document_id).unwrap(),
        Some(checkpoint)
    );
}

#[test]
fn document_repository_enforces_value_and_count_bounds() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let oversized = vec![0_u8; hub_store::MAX_DOCUMENT_BYTES + 1];
    assert!(matches!(
        store
            .documents()
            .compare_and_replace(DocumentId::from_bytes([255; 32]), None, &oversized),
        Err(DocumentStoreError::DocumentTooLarge)
    ));

    for index in 0..hub_store::MAX_DOCUMENTS {
        let mut bytes = [0_u8; 32];
        bytes[..8].copy_from_slice(&index.to_be_bytes());
        store
            .documents()
            .compare_and_replace(DocumentId::from_bytes(bytes), None, b"bounded")
            .expect("insert bounded document");
    }
    assert!(matches!(
        store.documents().compare_and_replace(
            DocumentId::from_bytes([254; 32]),
            None,
            b"over quota"
        ),
        Err(DocumentStoreError::DocumentQuotaExceeded)
    ));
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

#[test]
fn repositories_keep_accounts_and_documents_independent() {
    let temp = tempfile::tempdir().expect("tempdir");
    let store = Store::open(Some(temp.path())).expect("store");
    let first_document = DocumentId::from_bytes([1; 32]);
    let second_document = DocumentId::from_bytes([2; 32]);
    store
        .documents()
        .compare_and_replace(second_document, None, b"second")
        .unwrap();
    store
        .documents()
        .compare_and_replace(first_document, None, b"first")
        .unwrap();
    let listed = store.documents().list().unwrap();
    assert_eq!(listed[0].document_id, first_document);
    assert_eq!(listed[1].document_id, second_document);

    let first_account = AccountId::from_bytes([3; 32]);
    let second_account = AccountId::from_bytes([4; 32]);
    store.activity().append(first_account, 1, b"a").unwrap();
    store.activity().append(second_account, 2, b"b").unwrap();
    assert_eq!(store.activity().recent(first_account, 50).unwrap().len(), 1);
    assert_eq!(
        store.activity().recent(second_account, 50).unwrap().len(),
        1
    );
}
