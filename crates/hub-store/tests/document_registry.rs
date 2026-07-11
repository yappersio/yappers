use hub_core::{
    codec::encode_canonical_body,
    governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_scope_id},
    ids::{AccountId, DocumentId, ScopeId},
    wire::{DocumentKindV1, WireVersionV1},
};
use hub_store::{
    CURRENT_SCHEMA_VERSION, CheckpointKind, DocumentDescriptor, DocumentStoreError,
    MAX_DOCUMENT_BYTES, MAX_DOCUMENT_HEADS, MAX_DOCUMENT_PAGE_RECORDS, MAX_DOCUMENTS_PER_ACCOUNT,
    Store,
};
use redb::{ReadableDatabase, ReadableTable, TableDefinition};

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

fn descriptor_for(
    account_id: AccountId,
    kind: DocumentKindV1,
    partition: u32,
    generation: u32,
) -> Result<DocumentDescriptor, DocumentStoreError> {
    DocumentDescriptor::new(
        account_id,
        DocumentIdBodyV1 {
            version: WireVersionV1::new(),
            scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
            document_kind: kind,
            partition,
            generation,
        },
    )
}

fn raw_document_value(descriptor: &DocumentDescriptor) -> Vec<u8> {
    let body = encode_canonical_body(&descriptor.id_body).unwrap();
    let mut value = Vec::with_capacity(82 + body.len());
    value.extend_from_slice(&1_u16.to_be_bytes());
    value.extend_from_slice(descriptor.account_id.as_bytes());
    value.extend_from_slice(descriptor.document_id.as_bytes());
    value.extend_from_slice(&1_u64.to_be_bytes());
    value.extend_from_slice(&(body.len() as u16).to_be_bytes());
    value.extend_from_slice(&0_u16.to_be_bytes());
    value.extend_from_slice(&0_u32.to_be_bytes());
    value.extend_from_slice(&body);
    value
}

#[test]
fn v11_document_migrates_through_store_open_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let descriptor = descriptor(31, 9);
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(descriptor.account_id.as_bytes());
    key[32..].copy_from_slice(descriptor.document_id.as_bytes());
    let value = raw_document_value(&descriptor);
    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta_v1"))
        .unwrap()
        .insert("schema_version", 11)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v2"))
        .unwrap()
        .insert(key.as_slice(), value.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .unwrap()
            .descriptor,
        descriptor
    );
    drop(store);
    assert!(
        temp.path()
            .join("backups")
            .join("hub.redb.pre-v11.bak")
            .is_file()
    );

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .unwrap()
            .descriptor,
        descriptor
    );
}

#[test]
fn registry_is_account_scoped_and_paginated() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = descriptor(1, 1);
    let second = descriptor(1, 2);
    let other = descriptor(2, 1);
    for descriptor in [&second, &other, &first] {
        store
            .documents()
            .compare_and_replace(descriptor, None, &[], b"opaque")
            .unwrap();
    }

    let page = store
        .documents()
        .list_page(first.account_id, None, 1)
        .unwrap();
    assert_eq!(page.documents.len(), 1);
    let cursor = page.next_document_id.expect("continuation");
    let rest = store
        .documents()
        .list_page(first.account_id, Some(cursor), 1)
        .unwrap();
    assert_eq!(rest.documents.len(), 1);
    assert_ne!(rest.documents[0].descriptor.document_id, cursor);
    assert!(rest.next_document_id.is_none());
    assert!(matches!(
        store
            .documents()
            .list_page(other.account_id, Some(cursor), 1),
        Err(DocumentStoreError::InvalidPageCursor)
    ));
    assert!(matches!(
        store.documents().list_page(first.account_id, None, 0),
        Err(DocumentStoreError::InvalidPageRequest)
    ));
    assert!(matches!(
        store
            .documents()
            .list_page(first.account_id, None, MAX_DOCUMENT_PAGE_RECORDS + 1),
        Err(DocumentStoreError::InvalidPageRequest)
    ));
}

#[test]
fn descriptor_scope_id_and_generation_fail_closed() {
    let account_id = AccountId::from_bytes([1; 32]);
    let mut body = DocumentIdBodyV1 {
        version: WireVersionV1::new(),
        scope_id: ScopeId::from_bytes([2; 32]),
        document_kind: DocumentKindV1::ACCOUNT_CORE,
        partition: 1,
        generation: 1,
    };
    assert!(matches!(
        DocumentDescriptor::new(account_id, body.clone()),
        Err(DocumentStoreError::InvalidDescriptor)
    ));
    body.partition = 0;
    assert!(matches!(
        DocumentDescriptor::new(account_id, body.clone()),
        Err(DocumentStoreError::InvalidDescriptor)
    ));
    body.scope_id = derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap();
    body.generation = 2;
    assert!(matches!(
        DocumentDescriptor::new(account_id, body.clone()),
        Err(DocumentStoreError::InvalidDescriptor)
    ));
    body.generation = 0;
    assert!(matches!(
        DocumentDescriptor::new(account_id, body),
        Err(DocumentStoreError::InvalidDescriptor)
    ));

    let activity = DocumentIdBodyV1 {
        version: WireVersionV1::new(),
        scope_id: derive_scope_id(&ScopeIdBodyV1::account(account_id)).unwrap(),
        document_kind: DocumentKindV1::ACTIVITY,
        partition: 202607,
        generation: 2,
    };
    assert!(matches!(
        DocumentDescriptor::new(account_id, activity),
        Err(DocumentStoreError::InvalidDescriptor)
    ));

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let valid = descriptor(1, 9);
    let mut wrong_id = valid.clone();
    wrong_id.document_id = DocumentId::from_bytes([9; 32]);
    assert!(matches!(
        store
            .documents()
            .compare_and_replace(&wrong_id, None, &[], b"bytes"),
        Err(DocumentStoreError::InvalidDescriptor)
    ));
}

#[test]
fn activity_partition_is_canonical_yyyymm() {
    let account_id = AccountId::from_bytes([12; 32]);
    for partition in [200001, 200012, 999901, 999912] {
        let descriptor = descriptor_for(account_id, DocumentKindV1::ACTIVITY, partition, 1)
            .expect("valid YYYYMM boundary");
        assert_eq!(descriptor.id_body.partition, partition);
    }
    for partition in [0, 199912, 200000, 200013, 999900, 999913, 1_000_001] {
        assert!(matches!(
            descriptor_for(account_id, DocumentKindV1::ACTIVITY, partition, 1),
            Err(DocumentStoreError::InvalidDescriptor)
        ));
    }
    assert!(matches!(
        descriptor_for(account_id, DocumentKindV1::ACTIVITY, 202607, 2),
        Err(DocumentStoreError::InvalidDescriptor)
    ));

    let rotated_note = descriptor_for(account_id, DocumentKindV1::NOTE, u32::MAX, u32::MAX)
        .expect("note partition and generation stay opaque");
    assert_eq!(rotated_note.id_body.partition, u32::MAX);
    assert_eq!(rotated_note.id_body.generation, u32::MAX);

    let persisted = descriptor_for(account_id, DocumentKindV1::ACTIVITY, 202607, 1).unwrap();
    let expected_id = persisted.document_id;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .documents()
        .compare_and_replace(&persisted, None, &[], b"activity")
        .unwrap();
    drop(store);
    let reopened = Store::open(Some(temp.path())).unwrap();
    let loaded = reopened
        .documents()
        .get(account_id, expected_id)
        .unwrap()
        .unwrap();
    assert_eq!(loaded.descriptor.document_id, expected_id);
    assert_eq!(loaded.descriptor.id_body.partition, 202607);
}

#[test]
fn heads_and_document_size_are_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(3, 1);
    assert!(matches!(
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[[2; 32], [1; 32]], b"bytes",),
        Err(DocumentStoreError::HeadsNotSortedUnique)
    ));
    assert!(matches!(
        store.documents().compare_and_replace(
            &descriptor,
            None,
            &vec![[1; 32]; MAX_DOCUMENT_HEADS + 1],
            b"bytes",
        ),
        Err(DocumentStoreError::TooManyHeads)
    ));
    assert!(matches!(
        store.documents().compare_and_replace(
            &descriptor,
            None,
            &[],
            &vec![0; MAX_DOCUMENT_BYTES + 1],
        ),
        Err(DocumentStoreError::DocumentTooLarge)
    ));
}

#[test]
fn account_quota_is_independent_of_sync_offer_limit() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    for partition in 0..MAX_DOCUMENTS_PER_ACCOUNT as u32 {
        let descriptor = descriptor(4, partition);
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], &[])
            .unwrap();
    }
    let over = descriptor(4, MAX_DOCUMENTS_PER_ACCOUNT as u32);
    assert!(matches!(
        store.documents().compare_and_replace(&over, None, &[], &[]),
        Err(DocumentStoreError::AccountDocumentQuotaExceeded)
    ));
}

#[test]
fn checkpoint_requires_exact_revision_and_heads() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(5, 1);
    let heads = [[1; 32], [2; 32]];
    let document = store
        .documents()
        .compare_and_replace(&descriptor, None, &heads, b"document")
        .unwrap();

    assert!(matches!(
        store.documents().replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &[[3; 32]],
            CheckpointKind::TrustedView,
            b"stale",
        ),
        Err(DocumentStoreError::DocumentHeadsConflict)
    ));
    assert!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .is_none()
    );
    let checkpoint = store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &heads,
            CheckpointKind::TrustedView,
            b"projection",
        )
        .unwrap();
    assert_eq!(checkpoint.kind, CheckpointKind::TrustedView);

    let replacement = store
        .documents()
        .compare_and_replace(
            &descriptor,
            Some(document.revision),
            &[[4; 32]],
            b"new document",
        )
        .unwrap();
    assert!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        store.documents().replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            Some(checkpoint.checkpoint_revision),
            replacement.revision,
            &replacement.heads,
            CheckpointKind::AutomergeSave,
            b"save",
        ),
        Err(DocumentStoreError::CheckpointConflict { .. })
    ));
}

#[test]
fn detach_removes_document_and_checkpoint_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(6, 1);
    let document = store
        .documents()
        .compare_and_replace(&descriptor, None, &[], b"document")
        .unwrap();
    store
        .documents()
        .replace_checkpoint(
            descriptor.account_id,
            descriptor.document_id,
            None,
            document.revision,
            &[],
            CheckpointKind::AutomergeSave,
            b"checkpoint",
        )
        .unwrap();
    assert!(matches!(
        store.documents().detach(
            descriptor.account_id,
            descriptor.document_id,
            document.revision + 1,
        ),
        Err(DocumentStoreError::DocumentRevisionConflict { .. })
    ));
    store
        .documents()
        .detach(
            descriptor.account_id,
            descriptor.document_id,
            document.revision,
        )
        .unwrap();
    assert!(
        store
            .documents()
            .get(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .documents()
            .checkpoint(descriptor.account_id, descriptor.document_id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn startup_audit_rejects_malformed_document_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    drop(store);
    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v2"))
        .unwrap()
        .insert(&[1_u8][..], &[2_u8][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}

#[test]
fn startup_audit_rejects_unsorted_stored_heads() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let descriptor = descriptor(11, 1);
    store
        .documents()
        .compare_and_replace(&descriptor, None, &[[1; 32], [2; 32]], b"bytes")
        .unwrap();
    drop(store);

    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let definition = TableDefinition::<&[u8], &[u8]>::new("documents_v2");
    let mut table = write.open_table(definition).unwrap();
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(descriptor.account_id.as_bytes());
    key[32..].copy_from_slice(descriptor.document_id.as_bytes());
    let mut value = table.get(key.as_slice()).unwrap().unwrap().value().to_vec();
    let descriptor_len = u16::from_be_bytes(value[74..76].try_into().unwrap()) as usize;
    let heads_start = 82 + descriptor_len;
    value[heads_start + 32..heads_start + 64].copy_from_slice(&[1; 32]);
    table.insert(key.as_slice(), value.as_slice()).unwrap();
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}

#[test]
fn startup_audit_rejects_total_quota_before_decoding_values() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    drop(store);
    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v2"))
        .unwrap();
    for index in 0..=hub_store::MAX_DOCUMENTS_TOTAL {
        let mut key = [0_u8; 64];
        key[..8].copy_from_slice(&(index as u64).to_be_bytes());
        table.insert(key.as_slice(), &[0_u8][..]).unwrap();
    }
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}

#[test]
fn startup_audit_rejects_per_account_document_quota() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    drop(store);
    let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
    let write = database.begin_write().unwrap();
    let mut table = write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v2"))
        .unwrap();
    let account_id = AccountId::from_bytes([30; 32]);
    for partition in 0..=MAX_DOCUMENTS_PER_ACCOUNT as u32 {
        let descriptor = descriptor_for(account_id, DocumentKindV1::NOTE, partition, 1).unwrap();
        let mut key = [0_u8; 64];
        key[..32].copy_from_slice(account_id.as_bytes());
        key[32..].copy_from_slice(descriptor.document_id.as_bytes());
        let value = raw_document_value(&descriptor);
        table.insert(key.as_slice(), value.as_slice()).unwrap();
    }
    drop(table);
    write.commit().unwrap();
    drop(database);

    assert!(Store::open(Some(temp.path())).is_err());
}

#[test]
fn startup_audit_rejects_orphan_and_stale_checkpoints() {
    for stale in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let descriptor = descriptor(31, u32::from(stale));
        let document = store
            .documents()
            .compare_and_replace(&descriptor, None, &[[1; 32]], b"document")
            .unwrap();
        store
            .documents()
            .replace_checkpoint(
                descriptor.account_id,
                descriptor.document_id,
                None,
                document.revision,
                &document.heads,
                CheckpointKind::TrustedView,
                b"checkpoint",
            )
            .unwrap();
        drop(store);

        let database = redb::Database::create(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        let mut key = [0_u8; 64];
        key[..32].copy_from_slice(descriptor.account_id.as_bytes());
        key[32..].copy_from_slice(descriptor.document_id.as_bytes());
        if stale {
            let definition = TableDefinition::<&[u8], &[u8]>::new("checkpoints_v2");
            let mut checkpoints = write.open_table(definition).unwrap();
            let mut value = checkpoints
                .get(key.as_slice())
                .unwrap()
                .unwrap()
                .value()
                .to_vec();
            value[74..82].copy_from_slice(&2_u64.to_be_bytes());
            checkpoints
                .insert(key.as_slice(), value.as_slice())
                .unwrap();
        } else {
            write
                .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v2"))
                .unwrap()
                .remove(key.as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);

        assert!(Store::open(Some(temp.path())).is_err());
    }
}

#[test]
fn v8_to_v9_creates_real_pre_migration_backup() {
    let temp = tempfile::tempdir().unwrap();
    let database_path = temp.path().join("hub.redb");
    let database = redb::Database::create(&database_path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta_v1"))
        .unwrap()
        .insert("schema_version", 8)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("documents_v1"))
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("checkpoints_v1"))
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    drop(store);

    let backup = redb::Database::create(temp.path().join("backups/hub.redb.pre-v8.bak")).unwrap();
    let read = backup.begin_read().unwrap();
    assert_eq!(
        read.open_table(TableDefinition::<&str, u64>::new("meta_v1"))
            .unwrap()
            .get("schema_version")
            .unwrap()
            .unwrap()
            .value(),
        8
    );
    assert!(
        read.open_table(TableDefinition::<&[u8], &[u8]>::new("peer_sync_states_v1"))
            .is_err()
    );
}
