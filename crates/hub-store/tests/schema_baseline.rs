use std::collections::BTreeSet;

use hub_store::{CURRENT_SCHEMA_VERSION, Store, StoreError};
use redb::{ReadableDatabase, TableDefinition, TableHandle};

const EXPECTED_TABLES: [&str; 68] = [
    "meta",
    "local_source_log",
    "local_source_heads",
    "local_source_usage",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "manifests",
    "manifest_candidates",
    "pairing_bootstraps",
    "pairing_catch_up",
    "outbox",
    "outbox_revisions",
    "outbox_usage",
    "outbox_attempts",
    "packet_allocators",
    "packet_nonces",
    "packet_sequences",
    "packet_evidence_usage",
    "inbox",
    "replay",
    "replay_bindings",
    "receipt_allocators",
    "inbox_receipts",
    "outbox_receipts",
    "documents",
    "document_recovery",
    "checkpoints",
    "peer_sync_states",
    "local_diagnostics",
    "local_diagnostic_allocators",
    "profile_cache",
    "profile_search_index",
    "activity_publications",
    "activity_retention_ready",
    "transport_bindings",
    "hub_cards",
    "local_mailbox_routes",
    "local_mailbox_route_grace",
    "mailbox_route_grace",
    "relationship_events",
    "relationship_lane_index",
    "relationship_lane_reduction",
    "relationship_lane_quarantine",
    "relationship_selector_quarantine",
    "relationship_quarantine_frontier",
    "relationship_usage",
    "relationship_peer_reservations",
    "relationship_directory_usage",
    "relationship_publication",
    "relationship_event_publication",
    "relationship_staging",
    "account_view_checkpoints",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_governance_directory_usage",
    "room_core",
    "room_freeze_openings",
    "room_genesis_freeze_openings",
    "room_channel_index",
    "room_segment",
    "room_peer_sync_states",
    "room_durability_books",
    "room_outbox",
    "room_join_requests",
];

#[test]
fn fresh_baseline_reopens_with_plain_table_names() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let read = database.begin_read().unwrap();
    let names = read
        .list_tables()
        .unwrap()
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        names,
        EXPECTED_TABLES.into_iter().map(str::to_owned).collect()
    );
    drop(read);
    drop(database);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
}

#[test]
fn stale_prerelease_schema_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 2)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 2,
            supported: 1
        })
    ));
}

#[test]
fn stale_baseline_without_document_recovery_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], u64>::new("document_recovery"))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
}

#[test]
fn missing_or_extra_table_is_rejected_without_repair() {
    for extra in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        let table = TableDefinition::<&[u8], &[u8]>::new(if extra {
            "outbox_v1"
        } else {
            "local_diagnostics"
        });
        if extra {
            write.open_table(table).unwrap();
        } else {
            assert!(write.delete_table(table).unwrap());
        }
        write.commit().unwrap();
        drop(database);

        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::TableSetMismatch)
        ));
    }
}
