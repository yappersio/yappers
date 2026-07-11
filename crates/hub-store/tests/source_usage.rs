#[path = "support/migration.rs"]
mod migration_support;
#[path = "support/source.rs"]
mod source_support;

use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::{OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_operation_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
    limits::SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    wire::{DeviceOperationKindV1, Ed25519SignatureV1, WireVersionV1},
};
use hub_store::{CURRENT_SCHEMA_VERSION, MAX_SOURCE_PAGE_BYTES, SourceSelector, Store, StoreError};
use migration_support::remove_v12_tables;
use redb::{ReadableDatabase, ReadableTableMetadata, TableDefinition};
use source_support::LocalSourceAuthor;

const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
const LEGACY_HEADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_heads_v1");
const LEGACY_LOG: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_log_v1");
const LEGACY_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_usage_v1");
const LOCAL_HEADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_heads_v1");
const LOCAL_LOG: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_log_v1");
const LOCAL_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_usage_v1");

fn legacy_operation(
    selector: SourceSelector,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
    marker: u8,
    payload_bytes: usize,
) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: selector.account_id,
        scope_id: ScopeId::from_bytes([2; 32]),
        document_id: DocumentId::from_bytes([3; 32]),
        author_device_id: selector.device_id,
        author_device_generation: selector.device_generation,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        source_seq,
        previous_operation_id,
        created_at_ms: 1_000 + u64::from(marker),
        carrier_kind: DeviceOperationKindV1::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![marker; payload_bytes]).unwrap(),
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

fn encoded_source_value(operation: &SignedOpV1) -> Vec<u8> {
    let canonical = encode_canonical_body(operation).unwrap();
    let mut encoded = Vec::with_capacity(6 + canonical.len());
    encoded.extend_from_slice(&1_u16.to_be_bytes());
    encoded.extend_from_slice(&u32::try_from(canonical.len()).unwrap().to_be_bytes());
    encoded.extend_from_slice(&canonical);
    encoded
}

fn encoded_head(source_seq: u64, operation_id: OperationId) -> [u8; 42] {
    let mut encoded = [0_u8; 42];
    encoded[..2].copy_from_slice(&1_u16.to_be_bytes());
    encoded[2..10].copy_from_slice(&source_seq.to_be_bytes());
    encoded[10..].copy_from_slice(operation_id.as_bytes());
    encoded
}

fn encoded_usage(selector_count: u64, operation_count: u64, encoded_bytes: u64) -> [u8; 26] {
    let mut encoded = [0_u8; 26];
    encoded[..2].copy_from_slice(&1_u16.to_be_bytes());
    encoded[2..10].copy_from_slice(&selector_count.to_be_bytes());
    encoded[10..18].copy_from_slice(&operation_count.to_be_bytes());
    encoded[18..].copy_from_slice(&encoded_bytes.to_be_bytes());
    encoded
}

fn selector_key(selector: SourceSelector) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(selector.account_id.as_bytes());
    key.extend_from_slice(selector.device_id.as_bytes());
    key.extend_from_slice(&selector.device_generation.to_be_bytes());
    key
}

fn operation_key(selector: SourceSelector, source_seq: u64) -> Vec<u8> {
    let mut key = selector_key(selector);
    key.extend_from_slice(&source_seq.to_be_bytes());
    key
}

#[test]
fn local_append_accounts_bytes_and_failed_append_rolls_back_usage() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first_author = LocalSourceAuthor::new(4);
    let other_author = LocalSourceAuthor::new(6);
    let selector = first_author.selector();
    let first = first_author.operation(1, None, 10);
    let first_head = store.local_sources().append(&first, None).unwrap();
    let first_page = store.local_sources().load_page(selector, 1, 1).unwrap();
    let first_usage = store
        .local_sources()
        .usage_snapshot(selector.account_id)
        .unwrap();
    assert_eq!(first_usage.selector_count, 1);
    assert_eq!(first_usage.operation_count, 1);
    assert_eq!(first_usage.encoded_bytes, first_page.encoded_bytes as u64);

    let invalid = first_author.operation(3, Some(first_head.operation_id), 11);
    assert!(
        store
            .local_sources()
            .append(&invalid, Some(first_head))
            .is_err()
    );
    assert_eq!(
        store
            .local_sources()
            .usage_snapshot(selector.account_id)
            .unwrap(),
        first_usage
    );

    let second = first_author.operation(2, Some(first_head.operation_id), 12);
    store
        .local_sources()
        .append(&second, Some(first_head))
        .unwrap();
    let other = other_author.operation(1, None, 13);
    store.local_sources().append(&other, None).unwrap();
    let usage = store
        .local_sources()
        .usage_snapshot(selector.account_id)
        .unwrap();
    assert_eq!(usage.selector_count, 2);
    assert_eq!(usage.operation_count, 3);
}

#[test]
fn v7_rows_remain_byte_identical_legacy_quarantine_and_local_tables_start_empty() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let selector = SourceSelector {
        account_id: AccountId::from_bytes([7; 32]),
        device_id: DeviceId::from_bytes([8; 32]),
        device_generation: 1,
    };
    let operation = legacy_operation(selector, 1, None, 9, 3);
    let log_key = operation_key(selector, 1);
    let log_value = encoded_source_value(&operation);
    let head_key = selector_key(selector);
    let head_value = encoded_head(1, operation.unsigned.operation_id);
    let usage_value = encoded_usage(1, 1, log_value.len() as u64);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    remove_v12_tables(&write);
    write
        .open_table(META)
        .unwrap()
        .insert("schema_version", 7)
        .unwrap();
    write
        .open_table(LEGACY_LOG)
        .unwrap()
        .insert(log_key.as_slice(), log_value.as_slice())
        .unwrap();
    write
        .open_table(LEGACY_HEADS)
        .unwrap()
        .insert(head_key.as_slice(), head_value.as_slice())
        .unwrap();
    write
        .open_table(LEGACY_USAGE)
        .unwrap()
        .insert(
            selector.account_id.as_bytes().as_slice(),
            usage_value.as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let migrated = Store::open(Some(temp.path())).unwrap();
    assert_eq!(migrated.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(migrated.local_sources().head(selector).unwrap(), None);
    assert_eq!(
        migrated
            .local_sources()
            .usage_snapshot(selector.account_id)
            .unwrap(),
        Default::default()
    );
    assert!(
        migrated
            .local_sources()
            .list_page(selector.account_id, None, 8)
            .unwrap()
            .entries
            .is_empty()
    );
    drop(migrated);

    let database = redb::Database::create(&path).unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(LEGACY_LOG)
            .unwrap()
            .get(log_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        log_value.as_slice()
    );
    assert_eq!(
        read.open_table(LEGACY_HEADS)
            .unwrap()
            .get(head_key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        head_value.as_slice()
    );
    assert_eq!(
        read.open_table(LEGACY_USAGE)
            .unwrap()
            .get(selector.account_id.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        usage_value.as_slice()
    );
    assert_eq!(read.open_table(LOCAL_LOG).unwrap().len().unwrap(), 0);
    assert_eq!(read.open_table(LOCAL_HEADS).unwrap().len().unwrap(), 0);
    assert_eq!(read.open_table(LOCAL_USAGE).unwrap().len().unwrap(), 0);
}

#[test]
fn version_six_migration_reconstructs_legacy_usage_without_claiming_locality() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let selector = SourceSelector {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([4; 32]),
        device_generation: 1,
    };
    let operation = legacy_operation(selector, 1, None, 20, 1);
    let value = encoded_source_value(&operation);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    remove_v12_tables(&write);
    write
        .open_table(META)
        .unwrap()
        .insert("schema_version", 6)
        .unwrap();
    write
        .open_table(LEGACY_LOG)
        .unwrap()
        .insert(operation_key(selector, 1).as_slice(), value.as_slice())
        .unwrap();
    write
        .open_table(LEGACY_HEADS)
        .unwrap()
        .insert(
            selector_key(selector).as_slice(),
            encoded_head(1, operation.unsigned.operation_id).as_slice(),
        )
        .unwrap();
    write
        .open_table(LEGACY_USAGE)
        .unwrap()
        .retain(|_, _| false)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(reopened.local_sources().head(selector).unwrap(), None);
    drop(reopened);
    let database = redb::Database::create(&path).unwrap();
    let read = database.begin_read().unwrap();
    assert_eq!(
        read.open_table(LEGACY_USAGE)
            .unwrap()
            .get(selector.account_id.as_bytes().as_slice())
            .unwrap()
            .unwrap()
            .value(),
        encoded_usage(1, 1, value.len() as u64).as_slice()
    );
    let backup = redb::Database::create(temp.path().join("backups/hub.redb.pre-v6.bak")).unwrap();
    let backup_read = backup.begin_read().unwrap();
    assert_eq!(
        backup_read
            .open_table(META)
            .unwrap()
            .get("schema_version")
            .unwrap()
            .map(|value| value.value()),
        Some(6)
    );
}

#[test]
fn restart_rejects_local_usage_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let operation = author.operation(1, None, 30);
    store.local_sources().append(&operation, None).unwrap();
    let usage = store
        .local_sources()
        .usage_snapshot(selector.account_id)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(LOCAL_USAGE)
        .unwrap()
        .insert(
            selector.account_id.as_bytes().as_slice(),
            encoded_usage(1, 1, usage.encoded_bytes + 1).as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
    drop(database);
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("source usage migration audit failed"))
    ));
}

#[test]
fn restart_rejects_local_log_without_head_and_head_without_log() {
    for remove_head in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let author = LocalSourceAuthor::new(4);
        let selector = author.selector();
        let operation = author.operation(1, None, 40);
        store.local_sources().append(&operation, None).unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::create(&path).unwrap();
        let write = database.begin_write().unwrap();
        if remove_head {
            write
                .open_table(LOCAL_HEADS)
                .unwrap()
                .remove(selector_key(selector).as_slice())
                .unwrap();
        } else {
            write
                .open_table(LOCAL_LOG)
                .unwrap()
                .remove(operation_key(selector, 1).as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);
        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt("source usage migration audit failed"))
        ));
    }
}

#[test]
fn local_source_pages_stop_at_byte_budget_and_continue() {
    const RECORDS: u64 = 300;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    let mut previous = None;
    let mut stored_bytes = 0_u64;
    {
        let mut log = write.open_table(LOCAL_LOG).unwrap();
        for source_seq in 1..=RECORDS {
            let local = author.operation_with_payload(
                source_seq,
                previous,
                source_seq as u8,
                SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
            );
            let operation = local.operation();
            previous = Some(operation.unsigned.operation_id);
            let encoded = encoded_source_value(operation);
            stored_bytes += encoded.len() as u64;
            log.insert(
                operation_key(selector, source_seq).as_slice(),
                encoded.as_slice(),
            )
            .unwrap();
        }
        write
            .open_table(LOCAL_HEADS)
            .unwrap()
            .insert(
                selector_key(selector).as_slice(),
                encoded_head(RECORDS, previous.unwrap()).as_slice(),
            )
            .unwrap();
        write
            .open_table(LOCAL_USAGE)
            .unwrap()
            .insert(
                selector.account_id.as_bytes().as_slice(),
                encoded_usage(1, RECORDS, stored_bytes).as_slice(),
            )
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let mut cursor = 1;
    let mut loaded_records = 0_u64;
    let mut loaded_bytes = 0_u64;
    let mut pages = 0;
    loop {
        let page = store
            .local_sources()
            .load_page(selector, cursor, 1_024)
            .unwrap();
        assert!(!page.operations.is_empty());
        assert!(page.encoded_bytes <= MAX_SOURCE_PAGE_BYTES);
        loaded_records += page.operations.len() as u64;
        loaded_bytes += page.encoded_bytes as u64;
        pages += 1;
        match page.next_source_seq {
            Some(next) => cursor = next,
            None => break,
        }
    }
    assert!(pages > 1);
    assert_eq!(loaded_records, RECORDS);
    assert_eq!(loaded_bytes, stored_bytes);
}
