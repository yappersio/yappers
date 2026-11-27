#[path = "support/source.rs"]
mod source_support;

use hub_core::{
    codec::encode_canonical_body, governance::SignedOp, ids::OperationId,
    limits::SIGNED_OP_DOMAIN_PAYLOAD_BYTES,
};
use hub_store::{MAX_SOURCE_PAGE_BYTES, SourceSelector, Store, StoreTableState};
use redb::TableDefinition;
use source_support::LocalSourceAuthor;

const LOCAL_HEADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_heads");
const LOCAL_LOG: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_log");
const LOCAL_USAGE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("local_source_usage");

fn encoded_source_value(operation: &SignedOp) -> Vec<u8> {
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

/// R-STORE-3 phase 2: the open no longer reads the source log; the deferred audit finds a wrong
/// usage row and rebuilds it.
#[test]
fn deferred_audit_rebuilds_a_wrong_local_usage_row() {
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

    let database = hub_store::open_database_file(&path, false).unwrap();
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
    let store = Store::open(Some(temp.path())).unwrap();
    assert!(store.run_deferred_audits().iter().any(|finding| {
        finding.table == "local_source_usage" && finding.state == StoreTableState::Repaired
    }));
    assert_eq!(
        store
            .local_sources()
            .usage_snapshot(selector.account_id)
            .unwrap(),
        usage
    );
}

/// A log without its head, or a head without its log, cannot be rebuilt from: the open still
/// succeeds, and the deferred audit reports the source usage degraded.
#[test]
fn deferred_audit_reports_local_log_without_head_and_head_without_log() {
    for remove_head in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let author = LocalSourceAuthor::new(4);
        let selector = author.selector();
        let operation = author.operation(1, None, 40);
        store.local_sources().append(&operation, None).unwrap();
        let path = store.database_path();
        drop(store);
        let database = hub_store::open_database_file(&path, false).unwrap();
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
        let store = Store::open(Some(temp.path())).unwrap();
        assert!(store.run_deferred_audits().iter().any(|finding| {
            finding.table == "local_source_usage" && finding.state == StoreTableState::Degraded
        }));
    }
}

#[test]
fn local_source_pages_stop_at_byte_budget_and_continue() {
    // More maximal records than one page's byte budget holds.
    const RECORDS: u64 = (MAX_SOURCE_PAGE_BYTES / SIGNED_OP_DOMAIN_PAYLOAD_BYTES + 32) as u64;
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let author = LocalSourceAuthor::new(4);
    let selector = author.selector();
    let database = hub_store::open_database_file(&path, false).unwrap();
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
            let operation = &local;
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
