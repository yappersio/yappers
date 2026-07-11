use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::{OperationIdBodyV1, SignedOpUnsignedV1, SignedOpV1, derive_operation_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, ScopeId},
    limits::SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
    wire::{DeviceOperationKindV1, Ed25519SignatureV1, WireVersionV1},
};
use hub_store::{CURRENT_SCHEMA_VERSION, MAX_SOURCE_PAGE_BYTES, SourceSelector, Store, StoreError};
use redb::{ReadableDatabase, TableDefinition};

const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
const SOURCE_HEADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_heads_v1");
const SOURCE_LOG: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_log_v1");
const SOURCE_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_usage_v1");

fn operation(device: u8, seq: u64, previous: Option<OperationId>, marker: u8) -> SignedOpV1 {
    operation_with_payload(device, seq, previous, marker, 1)
}

fn operation_with_payload(
    device: u8,
    seq: u64,
    previous: Option<OperationId>,
    marker: u8,
    payload_bytes: usize,
) -> SignedOpV1 {
    let id_body = OperationIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: AccountId::from_bytes([1; 32]),
        scope_id: ScopeId::from_bytes([2; 32]),
        document_id: DocumentId::from_bytes([3; 32]),
        author_device_id: DeviceId::from_bytes([device; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        source_seq: seq,
        previous_operation_id: previous,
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

fn selector(device: u8) -> SourceSelector {
    SourceSelector {
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: 1,
    }
}

fn encoded_usage(selector_count: u64, operation_count: u64, encoded_bytes: u64) -> [u8; 26] {
    let mut encoded = [0_u8; 26];
    encoded[..2].copy_from_slice(&1_u16.to_be_bytes());
    encoded[2..10].copy_from_slice(&selector_count.to_be_bytes());
    encoded[10..18].copy_from_slice(&operation_count.to_be_bytes());
    encoded[18..].copy_from_slice(&encoded_bytes.to_be_bytes());
    encoded
}

fn selector_key(device: u8) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(&[1; 32]);
    key.extend_from_slice(&[device; 32]);
    key.extend_from_slice(&1_u32.to_be_bytes());
    key
}

fn operation_key(device: u8, source_seq: u64) -> Vec<u8> {
    let mut key = selector_key(device);
    key.extend_from_slice(&source_seq.to_be_bytes());
    key
}

#[test]
fn append_accounts_bytes_and_failed_append_rolls_back_usage() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = operation(4, 1, None, 10);
    let first_head = store.sources().append(&first, None).unwrap();
    let first_page = store.sources().load_page(selector(4), 1, 1).unwrap();
    let first_usage = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    assert_eq!(first_usage.selector_count, 1);
    assert_eq!(first_usage.operation_count, 1);
    assert_eq!(first_usage.encoded_bytes, first_page.encoded_bytes as u64);

    let invalid = operation(4, 3, Some(first_head.operation_id), 11);
    assert!(store.sources().append(&invalid, Some(first_head)).is_err());
    assert_eq!(
        store
            .sources()
            .usage_snapshot(selector(4).account_id)
            .unwrap(),
        first_usage
    );

    let second = operation(4, 2, Some(first_head.operation_id), 12);
    store.sources().append(&second, Some(first_head)).unwrap();
    let other = operation(6, 1, None, 13);
    store.sources().append(&other, None).unwrap();
    let usage = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    let device_page = store.sources().load_page(selector(4), 1, 8).unwrap();
    let other_page = store.sources().load_page(selector(6), 1, 8).unwrap();
    assert_eq!(usage.selector_count, 2);
    assert_eq!(usage.operation_count, 3);
    assert_eq!(
        usage.encoded_bytes,
        (device_page.encoded_bytes + other_page.encoded_bytes) as u64
    );
}

#[test]
fn version_six_migration_reconstructs_source_usage() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .sources()
        .append(&operation(4, 1, None, 20), None)
        .unwrap();
    store
        .sources()
        .append(&operation(6, 1, None, 21), None)
        .unwrap();
    let expected = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(META)
            .unwrap()
            .insert("schema_version", 6)
            .unwrap();
        write
            .open_table(SOURCE_USAGE)
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(
        reopened
            .sources()
            .usage_snapshot(selector(4).account_id)
            .unwrap(),
        expected
    );
    let backup = redb::Database::create(temp.path().join("backups/hub.redb.pre-v6.bak")).unwrap();
    let read = backup.begin_read().unwrap();
    assert_eq!(
        read.open_table(META)
            .unwrap()
            .get("schema_version")
            .unwrap()
            .map(|version| version.value()),
        Some(6)
    );
}

#[test]
fn restart_rejects_source_usage_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .sources()
        .append(&operation(4, 1, None, 30), None)
        .unwrap();
    let usage = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(SOURCE_USAGE).unwrap();
        let corrupt = encoded_usage(1, 1, usage.encoded_bytes + 1);
        table.insert(&[1_u8; 32][..], corrupt.as_slice()).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("source usage migration audit failed"))
    ));
}

#[test]
fn restart_rejects_source_log_without_head() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .sources()
        .append(&operation(4, 1, None, 40), None)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(SOURCE_HEADS)
            .unwrap()
            .remove(selector_key(4).as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("source usage migration audit failed"))
    ));
}

#[test]
fn restart_rejects_source_head_without_log() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .sources()
        .append(&operation(4, 1, None, 50), None)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let mut orphan_head = [0_u8; 42];
    orphan_head[..2].copy_from_slice(&1_u16.to_be_bytes());
    orphan_head[2..10].copy_from_slice(&1_u64.to_be_bytes());
    orphan_head[10..].copy_from_slice(&[99; 32]);
    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    {
        write
            .open_table(SOURCE_HEADS)
            .unwrap()
            .insert(selector_key(9).as_slice(), orphan_head.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::Corrupt("source usage migration audit failed"))
    ));
}

#[test]
fn source_pages_stop_at_byte_budget_and_continue_from_next_sequence() {
    const RECORDS: u64 = 300;

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::create(&path).unwrap();
    let write = database.begin_write().unwrap();
    let mut previous = None;
    let mut stored_bytes = 0_u64;
    {
        let mut log = write.open_table(SOURCE_LOG).unwrap();
        for source_seq in 1..=RECORDS {
            let operation = operation_with_payload(
                4,
                source_seq,
                previous,
                source_seq as u8,
                SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
            );
            previous = Some(operation.unsigned.operation_id);
            let encoded = encoded_source_value(&operation);
            stored_bytes += encoded.len() as u64;
            log.insert(operation_key(4, source_seq).as_slice(), encoded.as_slice())
                .unwrap();
        }
        let mut head = [0_u8; 42];
        head[..2].copy_from_slice(&1_u16.to_be_bytes());
        head[2..10].copy_from_slice(&RECORDS.to_be_bytes());
        head[10..].copy_from_slice(previous.unwrap().as_bytes());
        write
            .open_table(SOURCE_HEADS)
            .unwrap()
            .insert(selector_key(4).as_slice(), head.as_slice())
            .unwrap();
        let usage = encoded_usage(1, RECORDS, stored_bytes);
        write
            .open_table(SOURCE_USAGE)
            .unwrap()
            .insert(&[1_u8; 32][..], usage.as_slice())
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let start = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    let mut cursor = 1;
    let mut loaded_records = 0_u64;
    let mut loaded_bytes = 0_u64;
    let mut pages = 0;
    loop {
        let page = store
            .sources()
            .load_page(selector(4), cursor, 1_024)
            .unwrap();
        assert!(!page.operations.is_empty());
        assert!(page.encoded_bytes <= MAX_SOURCE_PAGE_BYTES);
        loaded_records += page.operations.len() as u64;
        loaded_bytes += page.encoded_bytes as u64;
        pages += 1;
        match page.next_source_seq {
            Some(next) => {
                assert!(next > cursor);
                cursor = next;
            }
            None => break,
        }
    }
    let end = store
        .sources()
        .usage_snapshot(selector(4).account_id)
        .unwrap();
    assert!(pages > 1);
    assert_eq!(loaded_records, RECORDS);
    assert_eq!(loaded_bytes, stored_bytes);
    assert_eq!(start, end);
}
