use std::collections::BTreeSet;

use hub_core::ids::{CiphertextBlobHash, ContentId};
use hub_store::{
    CURRENT_SCHEMA_VERSION, ContentPinOwnerId, ContentPinReason, ContentPinReference,
    PhysicalBlobGcClaimToken, PhysicalBlobKey, PhysicalBlobLeaseToken, PhysicalBlobOwner,
    PhysicalBlobOwnerKind, Store, StoreError,
};
use redb::{ReadableDatabase, ReadableTable, TableDefinition, TableHandle};

#[derive(Debug, PartialEq, Eq)]
struct SchemaSnapshot {
    version: Option<u64>,
    tables: BTreeSet<String>,
    records: Vec<(String, Vec<u8>, Vec<u8>)>,
}

fn schema_snapshot(data_dir: &std::path::Path) -> SchemaSnapshot {
    let database = redb::Database::open(data_dir.join("hub.redb")).unwrap();
    let read = database.begin_read().unwrap();
    let version = read
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .get("schema_version")
        .unwrap()
        .map(|value| value.value());
    let tables: BTreeSet<_> = read
        .list_tables()
        .unwrap()
        .map(|table| table.name().to_owned())
        .collect();
    let mut records = Vec::new();
    for name in [
        "content_pins",
        "physical_blob_records",
        "physical_blob_owners",
        "physical_blob_leases",
        "physical_blob_gc_claims",
        "content_gc_claims",
        "local_diagnostics",
        "local_diagnostic_allocators",
        "room_support_selectors",
        "room_support_documents",
    ] {
        if tables.contains(name) {
            let table = read
                .open_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap();
            for entry in table.iter().unwrap() {
                let (key, value) = entry.unwrap();
                records.push((
                    name.to_owned(),
                    key.value().to_vec(),
                    value.value().to_vec(),
                ));
            }
        }
    }
    assert!(std::fs::read_dir(data_dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("incompatible-data-")
    }));
    SchemaSnapshot {
        version,
        tables,
        records,
    }
}

const EXPECTED_TABLES: [&str; 172] = [
    "room_support_documents",
    "room_support_selectors",
    "room_support_operations",
    "room_support_markers",
    "room_support_pages",
    "room_support_tree_branches",
    "room_support_tree_leaves",
    "room_scoped_checkpoint_accepted",
    "room_scoped_checkpoint_tips",
    "room_scoped_durable_operations",
    "room_scoped_durable_documents",
    "room_scoped_durable_document_index",
    "room_scoped_admission_scopes",
    "room_scoped_admission_heads",
    "room_scoped_admission_objects",
    "room_scoped_admission_revision",
    "room_scoped_read_markers",
    "room_scoped_delivery_watermarks",
    "room_scoped_author_chain_tips",
    "room_scoped_join_requests",
    "room_scoped_mailbox_intake",
    "room_scoped_mailbox_fanout_queue",
    "room_scoped_mailbox_fanout_lanes",
    "room_scoped_mailbox_fanout_handle_key",
    "room_scoped_mailbox_cancel_lanes",
    "room_scoped_mailbox_cancel_recipients",
    "room_scoped_mailbox_cancel_pending",
    "room_scoped_reaction_cache",
    "room_scoped_last_seen",
    "room_scoped_room_origin",
    "room_scoped_member_profiles",
    "profile_card_publications",
    "meta",
    "local_source_log",
    "local_source_heads",
    "local_source_usage",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "manifests",
    "manifest_state",
    "manifest_candidates",
    "manifest_candidate_state",
    "pairing_bootstraps",
    "pairing_bootstrap_state",
    "pairing_catch_up",
    "outbox",
    "outbox_revisions",
    "outbox_usage",
    "outbox_attempts",
    "outbox_terminal_index",
    "packet_allocators",
    "packet_nonces",
    "packet_sequences",
    "packet_evidence_usage",
    "inbox",
    "inbox_processing",
    "inbox_compaction",
    "inbox_usage",
    "replay",
    "replay_bindings",
    "replay_usage",
    "receipt_allocators",
    "inbox_receipts",
    "outbox_receipts",
    "documents",
    "document_account_state",
    "document_recovery",
    "checkpoints",
    "peer_sync_states",
    "local_diagnostics",
    "local_diagnostic_allocators",
    "profile_cache",
    "profile_search_index",
    "activity_publications",
    "activity_publication_usage",
    "activity_publication_order",
    "activity_retention_ready",
    "device_routes",
    "hub_cards",
    "local_mailbox_routes",
    "local_mailbox_route_grace",
    "mailbox_terminal",
    "mailbox_receipt_obligations",
    "mailbox_receipt_obligation_usage",
    "mailbox_receipt_obligation_expiry",
    "mailbox_receipt_obligation_senders",
    "mailbox_receipt_obligation_due",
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
    "account_view_validated_evidence",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_governance_directory_usage",
    "peer_governance_room_recency",
    "hub_card_current",
    "content_transfers",
    "content_pins",
    "content_leases",
    "content_quarantines",
    "content_provider_books",
    "content_resource_policy",
    "physical_blob_records",
    "physical_blob_owners",
    "physical_blob_leases",
    "physical_blob_gc_claims",
    "stream_sessions",
    "stream_resume_state",
    "stream_resume_tickets",
    "audio_sessions",
    "message_archive_records",
    "message_archive_conversations",
    "message_archive_deliveries",
    "message_archive_usage",
    "message_archive_conversation_usage",
    "message_archive_read_cursors",
    "message_archive_timeline",
    "message_archive_log",
    "message_archive_log_meta",
    "message_archive_cursors",
    "message_archive_edits",
    "message_archive_tombstones",
    "message_archive_pending",
    "message_archive_attachments",
    "message_archive_own_floors",
    "message_archive_quarantine",
    "room_scoped_chain_positions",
    "room_scoped_content",
    "room_scoped_chains",
    "room_scoped_held_chains",
    "room_scoped_lanes",
    "room_scoped_timeline",
    "room_scoped_messages",
    "room_scoped_touches",
    "room_scoped_chain_touches",
    "room_scoped_message_ids",
    "room_scoped_epoch_content",
    "room_scoped_key_grants",
    "room_scoped_seal_recipients",
    "room_scoped_fingerprints",
    "room_scoped_scope_revision",
    "room_scoped_fallout",
    "room_scoped_index_meta",
    "room_scoped_loss_snapshots",
    "room_scoped_refusals",
    "room_scoped_decrypt_queue",
    "room_scoped_reaction_winners",
    "room_scoped_reaction_chips",
    "room_scoped_attachment_refs",
    "room_scoped_message_payload_refs",
    "room_scoped_objectless",
    "room_scoped_late_unread",
    "room_scoped_gov_records",
    "room_scoped_gov_positions",
    "room_scoped_gov_subjects",
    "room_scoped_gov_dependents",
    "room_scoped_gov_frontiers",
    "room_scoped_gov_chains",
];

#[test]
fn fresh_baseline_reopens_with_plain_table_names() {
    assert_eq!(CURRENT_SCHEMA_VERSION, 80);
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
fn baseline_forty_three_without_receipt_expiry_is_rejected_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 43)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "mailbox_receipt_obligation_expiry"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_forty_four_without_receipt_scheduling_is_rejected_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 44)
        .unwrap();
    for name in [
        "mailbox_receipt_obligation_senders",
        "mailbox_receipt_obligation_due",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_forty_five_without_support_staging_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"existing-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 45)
        .unwrap();
    for name in [
        "room_support_markers",
        "room_support_pages",
        "room_support_operations",
        "room_support_selectors",
        "room_support_tree_branches",
        "room_support_tree_leaves",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"existing-test-vault");
}

#[test]
fn baseline_forty_six_without_resolved_operations_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema46-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 46)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_support_operations"
            ))
            .unwrap()
    );
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_support_selectors"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema46-test-vault");
}

#[test]
fn baseline_forty_seven_without_selector_index_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema47-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 47)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_support_selectors"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema47-test-vault");
}

#[test]
fn baseline_forty_eight_untagged_support_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema48-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 48)
        .unwrap();
    // The old selector key had no kind byte. Schema rejection precedes audits.
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "room_support_selectors",
        ))
        .unwrap()
        .insert([5_u8; 96].as_slice(), [6_u8; 10].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 48,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema48-test-vault");
}

#[test]
fn baseline_forty_nine_without_document_storage_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema49-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 49)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_support_documents"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema49-test-vault");
}

#[test]
fn baseline_fifty_writer_index_row_format_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema50-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 50)
        .unwrap();
    // Schema 50 stored the writer-index row untagged (no kind-tagged enum).
    // Schema rejection precedes any row decode, so the placeholder bytes
    // below are never interpreted.
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "room_support_documents",
        ))
        .unwrap()
        .insert([7_u8; 74].as_slice(), [8_u8; 16].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 50,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema50-test-vault");
}

#[test]
fn baseline_fifty_one_without_writer_segment_kind_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema51-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 51)
        .unwrap();
    // Schema 51 stored kind-tagged rows without the WRITER_SEGMENT variant.
    // Schema rejection precedes any row decode, so the placeholder bytes
    // below are never interpreted.
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "room_support_documents",
        ))
        .unwrap()
        .insert([7_u8; 74].as_slice(), [8_u8; 16].as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 51,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema51-test-vault");
}

#[test]
fn baseline_fifty_two_without_scoped_checkpoint_acceptance_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema52-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 52)
        .unwrap();
    // Schema 52 predates durable accepted scoped-checkpoint persistence and
    // its tip index; a genuine schema-52 database has neither table.
    for name in [
        "room_scoped_checkpoint_accepted",
        "room_scoped_checkpoint_tips",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema52-test-vault");
}

#[test]
fn baseline_fifty_three_without_durable_scoped_store_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema53-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 53)
        .unwrap();
    // Schema 53 predates the durable per-scope production store for accepted
    // scope-log, writer-index and writer-segment operations and documents; a
    // genuine schema-53 database has none of its three tables.
    for name in [
        "room_scoped_durable_operations",
        "room_scoped_durable_documents",
        "room_scoped_durable_document_index",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema53-test-vault");
}

#[test]
fn baseline_fifty_four_without_scoped_admission_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema54-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 54)
        .unwrap();
    // Schema 54 predates the durable scoped admission batch store (scopes,
    // heads, channel objects and the per-room revision counter); a genuine
    // schema-54 database has none of its four current tables.
    for name in [
        "room_scoped_admission_scopes",
        "room_scoped_admission_heads",
        "room_scoped_admission_objects",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], u64>::new(
                "room_scoped_admission_revision"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema54-test-vault");
}

#[test]
fn baseline_fifty_five_without_epoch_admission_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema55-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 55)
        .unwrap();
    // Schema 55 predates the scoped read-marker table (schema 57, ADR 0055
    // plan slice S7a) and the join-request book (schema 58, slice S25b1); a
    // genuine schema-55 database has neither. The detached epoch-grant
    // tables it also lacked (added in 56) were removed again in schema 59
    // (owner decision 26), so they are no longer part of the difference.
    for name in ["room_scoped_read_markers", "room_scoped_join_requests"] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema55-test-vault");
}

#[test]
fn baseline_fifty_six_without_read_markers_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema56-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 56)
        .unwrap();
    // Schema 56 predates the local, per-device scoped read-marker table
    // (ADR 0055 plan slice S7a); a genuine schema-56 database has none of
    // it.
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_read_markers"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema56-test-vault");
}

#[test]
fn baseline_fifty_seven_without_join_requests_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema57-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 57)
        .unwrap();
    // Schema 57 predates the device-local scoped join-request book (ADR
    // 0055 plan slice S25b1, owner decision 23); a genuine schema-57
    // database has none of it.
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_join_requests"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema57-test-vault");
}

#[test]
fn baseline_fifty_eight_with_epoch_key_grants_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema58-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 58)
        .unwrap();
    // Schema 58 still carries the detached channel epoch key grant/key/
    // announcement tables ADR 0055 plan slice S27b2 (owner decision 26)
    // removes: a genuine schema-58 database has all three, even though a
    // fresh store at the current schema no longer creates them.
    for name in [
        "room_scoped_admission_epoch_key_grants",
        "room_scoped_admission_epoch_keys",
        "room_scoped_admission_epoch_announcements",
    ] {
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(name))
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema58-test-vault");
}

#[test]
fn baseline_fifty_nine_with_legacy_room_tables_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema59-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 59)
        .unwrap();
    // Schema 59 still carries the legacy room protocol's tables, which
    // schema 60 drops without migration: a genuine schema-59 database has
    // all of them, even though a fresh store at the current schema no longer
    // creates any.
    for name in [
        "room_core",
        "room_outbox",
        "room_invite_deliveries",
        "room_account_authority_state",
        "room_attachment_provider_book_index",
        "space_read_markers",
        "space_attachment_records",
    ] {
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(name))
            .unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema59-test-vault");
}

#[test]
fn baseline_sixty_two_without_mailbox_intake_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema62-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 62)
        .unwrap();
    // Schema 62 predates the Space mailbox intake table (ADR 0055 plan
    // slice M07f); a genuine schema-62 database has none of it.
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_mailbox_intake"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema62-test-vault");
}

#[test]
fn baseline_sixty_three_without_mailbox_fanout_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema63-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 63)
        .unwrap();
    // Schema 63 predates the Space mailbox fan-out tables (ADR 0055 plan
    // slice M07g1); a genuine schema-63 database has none of them.
    for name in [
        "room_scoped_mailbox_fanout_queue",
        "room_scoped_mailbox_fanout_lanes",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    assert!(
        write
            .delete_table(TableDefinition::<&str, &[u8]>::new(
                "room_scoped_mailbox_fanout_handle_key"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema63-test-vault");
}

#[test]
fn baseline_sixty_four_without_mailbox_cancel_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema64-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 64)
        .unwrap();
    // Schema 64 predates the Space mailbox cancel records (ADR 0055 plan
    // slice M07h); a genuine schema-64 database has none of them.
    for name in [
        "room_scoped_mailbox_cancel_lanes",
        "room_scoped_mailbox_cancel_recipients",
        "room_scoped_mailbox_cancel_pending",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema64-test-vault");
}

#[test]
fn baseline_seventy_four_with_admission_log_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema74-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 74)
        .unwrap();
    // Schema 74 still held the scoped admission log (ADR 0055 plan slice
    // P2), which plan slice S46h drops in schema 75.
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "room_scoped_admission_log",
        ))
        .unwrap();
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema74-test-vault");
}

#[test]
fn baseline_sixty_six_without_delivery_watermarks_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema66-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 66)
        .unwrap();
    // Schema 66 predates the scoped delivery watermarks (ADR 0055 plan slice
    // M07e1); a genuine schema-66 database has no such table.
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_delivery_watermarks"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema66-test-vault");
}

#[test]
fn baseline_sixty_seven_without_author_chain_tips_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema67-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 67)
        .unwrap();
    // Schema 67 predates the scoped author chain tips (ADR 0055 plan slice
    // P3); a genuine schema-67 database has no such table.
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_author_chain_tips"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema67-test-vault");
}

#[test]
fn baseline_sixty_nine_without_room_scoped_index_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema69-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 69)
        .unwrap();
    // Schema 69 predates the content index tables (ADR 0055 plan slices
    // S46c and S46d, schema 70; its governance tables are deferred to a
    // later slice); a genuine schema-69 database has none of them.
    for name in [
        "room_scoped_chain_positions",
        "room_scoped_content",
        "room_scoped_chains",
        "room_scoped_held_chains",
        "room_scoped_lanes",
        "room_scoped_timeline",
        "room_scoped_messages",
        "room_scoped_touches",
        "room_scoped_chain_touches",
        "room_scoped_message_ids",
        "room_scoped_epoch_content",
        "room_scoped_key_grants",
        "room_scoped_seal_recipients",
        "room_scoped_fingerprints",
        "room_scoped_fallout",
        "room_scoped_index_meta",
        "room_scoped_loss_snapshots",
        "room_scoped_refusals",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], u64>::new(
                "room_scoped_scope_revision"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema69-test-vault");
}

#[test]
fn baseline_seventy_without_profile_tables_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema70-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 70)
        .unwrap();
    // Schema 70 predates the member profile and profile card publication
    // tables (plan slices S47a and S47b, schema 71).
    for name in ["room_scoped_member_profiles", "profile_card_publications"] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(std::fs::read(vault).unwrap(), b"schema70-test-vault");
}

#[test]
fn baseline_seventy_one_without_decrypt_worker_tables_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema71-decrypt-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 71)
        .unwrap();
    // Schema 71 predates the decrypt worker's queue, reaction winners and
    // chips and attachment references (ADR 0055 plan slice S46f, schema 72;
    // its reaction cache kept its name under a new key), and the list of
    // publications stored without their objects (plan slice S46g).
    for name in [
        "room_scoped_decrypt_queue",
        "room_scoped_reaction_winners",
        "room_scoped_reaction_chips",
        "room_scoped_attachment_refs",
        "room_scoped_message_payload_refs",
        "room_scoped_objectless",
        "room_scoped_late_unread",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(
        std::fs::read(vault).unwrap(),
        b"schema71-decrypt-test-vault"
    );
}

#[test]
fn baseline_seventy_two_without_governance_tables_preserves_database_and_vault() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    std::fs::create_dir_all(temp.path().join("vault")).unwrap();
    let vault = temp.path().join("vault/device.vault");
    std::fs::write(&vault, b"schema72-governance-test-vault").unwrap();
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 72)
        .unwrap();
    // Schema 72 predates the subject model's governance tables (ADR 0055
    // plan slice S46m, schema 73).
    for name in [
        "room_scoped_gov_records",
        "room_scoped_gov_positions",
        "room_scoped_gov_subjects",
        "room_scoped_gov_dependents",
        "room_scoped_gov_frontiers",
        "room_scoped_gov_chains",
    ] {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap()
        );
    }
    write.commit().unwrap();
    drop(database);
    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
    assert_eq!(
        std::fs::read(vault).unwrap(),
        b"schema72-governance-test-vault"
    );
}

fn brace_bounded_function<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source.find(signature).unwrap();
    let body_start = start + source[start..].find('{').unwrap();
    let mut depth = 0_usize;
    for (offset, character) in source[body_start..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[start..body_start + offset + 1];
                }
            }
            _ => {}
        }
    }
    panic!("{signature} has no closing brace");
}

#[test]
fn replay_admission_uses_point_loads_and_a_sender_range_without_table_scans() {
    let source = include_str!("../src/inbox/persistence.rs");
    let record = brace_bounded_function(source, "pub(super) fn record_replay_in_write(");
    assert!(record.contains("load_replay_usage_in_write(write)?"));
    assert!(record.contains("load_replay_state(write, &state_key)?"));
    assert!(!record.contains(".iter()"));
    let load = brace_bounded_function(source, "fn load_replay_state(");
    assert!(load.contains(".get(state_key)"));
    assert!(!load.contains(".iter()"));
    // R-FRIEND-5: pruning reads only the sender's own out-of-window bindings.
    let prune = brace_bounded_function(source, "fn prune_compacted_bindings(");
    assert!(prune.contains(".range(start.as_slice()..=end.as_slice())"));
    assert!(!prune.contains(".iter()"));
}

#[test]
fn baseline_thirty_two_table_mismatch_is_rejected_before_recreation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 32)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("stale_v32_table"))
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));

    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_thirty_five_without_inbox_compaction_is_rejected_before_recreation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 35)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new("inbox_compaction"))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));

    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_thirty_six_without_replay_usage_is_rejected_before_recreation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 36)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new("replay_usage"))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));

    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_thirty_seven_without_mailbox_terminal_is_rejected_before_recreation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 37)
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new("mailbox_terminal"))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_thirty_eight_same_table_set_is_rejected_before_current_decode() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 38)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 38,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_twenty_six_is_rejected_before_approval_intent_decode() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(&path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 26)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 26,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[derive(serde::Serialize)]
struct BaselineOnePhysicalLease {
    version: u16,
    token: PhysicalBlobLeaseToken,
    hash: [u8; 32],
    exact_bytes: u64,
    class: u8,
    kind: u8,
    acquired_at_ms: u64,
    expires_at_ms: u64,
}

#[test]
fn baseline_one_physical_lease_is_rejected_before_scoped_lease_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let token = PhysicalBlobLeaseToken::from_bytes([5; 16]);
    let old = BaselineOnePhysicalLease {
        version: 1,
        token,
        hash: [1; 32],
        exact_bytes: 100,
        class: 1,
        kind: 2,
        acquired_at_ms: 1,
        expires_at_ms: 2,
    };
    let mut old_bytes = postcard::to_allocvec(&old).unwrap();
    old_bytes.extend_from_slice(&blake3::derive_key(
        "hub.physical-blob-lease.v1",
        &old_bytes,
    ));

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 1)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("physical_blob_leases"))
        .unwrap()
        .insert(token.as_bytes().as_slice(), old_bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 1,
            supported: CURRENT_SCHEMA_VERSION
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[test]
fn baseline_two_content_pin_without_physical_owner_is_rejected_before_cross_audit() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let content_id = ContentId::from_bytes([61; 32]);
    let hash = CiphertextBlobHash::from_bytes([62; 32]);
    let owner = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(content_id),
    };
    let now_ms = 1_784_067_201_000;

    store
        .content_pins()
        .add_reference(
            content_id,
            hash,
            100,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes([63; 16]),
                reason: ContentPinReason::User,
                created_at_ms: now_ms,
                expires_at_ms: None,
                retain_until_ms: now_ms,
            },
            now_ms,
        )
        .unwrap();
    store
        .physical_blobs()
        .remove_owner(
            PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            100,
            &owner,
            now_ms + 1,
        )
        .unwrap();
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

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 2,
            supported: CURRENT_SCHEMA_VERSION
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[derive(serde::Serialize)]
struct BaselineFourPhysicalGcClaim {
    version: u16,
    hash: [u8; 32],
    exact_bytes: u64,
    record_revision: u64,
    token: PhysicalBlobGcClaimToken,
    claimed_at_ms: u64,
}

#[test]
fn baseline_four_physical_claim_without_tag_snapshot_is_rejected_before_decode() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let key = PhysicalBlobKey::from_bytes([71; 32]);
    let owner = PhysicalBlobOwner {
        kind: PhysicalBlobOwnerKind::Content(ContentId::from_bytes([72; 32])),
    };
    let now_ms = 1_784_067_203_000;
    store
        .physical_blobs()
        .add_owner(key, 100, owner.clone(), now_ms)
        .unwrap();
    let (record, _) = store
        .physical_blobs()
        .remove_owner(key, 100, &owner, now_ms + 1)
        .unwrap();
    let path = store.database_path();
    drop(store);

    let token = PhysicalBlobGcClaimToken::from_bytes([73; 16]);
    let old = BaselineFourPhysicalGcClaim {
        version: 1,
        hash: *key.as_bytes(),
        exact_bytes: record.exact_bytes,
        record_revision: record.revision,
        token,
        claimed_at_ms: record.eligible_after_ms.unwrap(),
    };
    let mut old_bytes = postcard::to_allocvec(&old).unwrap();
    old_bytes.extend_from_slice(&blake3::derive_key(
        "hub.physical-blob-gc-claim.v1",
        &old_bytes,
    ));

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 4)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "physical_blob_gc_claims",
        ))
        .unwrap()
        .insert(key.as_bytes().as_slice(), old_bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 4,
            supported: CURRENT_SCHEMA_VERSION
        })
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
}

#[derive(serde::Serialize)]
struct BaselineFiveContentGcClaim {
    version: u16,
    content_id: [u8; 32],
    token: [u8; 16],
    record_revision: u64,
    hash: [u8; 32],
    ciphertext_bytes: u64,
    claimed_at_ms: u64,
}

#[test]
fn baseline_five_content_gc_claim_is_rejected_before_table_removal() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let content_id = ContentId::from_bytes([74; 32]);
    let old = BaselineFiveContentGcClaim {
        version: 1,
        content_id: *content_id.as_bytes(),
        token: [75; 16],
        record_revision: 2,
        hash: [76; 32],
        ciphertext_bytes: 100,
        claimed_at_ms: 1_784_067_204_000,
    };
    let mut old_bytes = postcard::to_allocvec(&old).unwrap();
    old_bytes.extend_from_slice(&blake3::derive_key(
        "hub.content-gc-claim-store.v1",
        &old_bytes,
    ));

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 5)
        .unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("content_gc_claims"))
        .unwrap()
        .insert(content_id.as_bytes().as_slice(), old_bytes.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::TableSetMismatch)
    ));
    assert_eq!(schema_snapshot(temp.path()), before);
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
        .insert("schema_version", 999)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found,
            supported
        }) if found == 999 && supported == CURRENT_SCHEMA_VERSION
    ));
}

#[test]
fn baseline_forty_one_without_governance_evidence_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 41)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 41,
            supported: CURRENT_SCHEMA_VERSION,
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
fn stale_schema_preserves_retired_room_sync_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .insert("schema_version", 21)
        .unwrap();
    let account_id = [7_u8; 32];
    let mut diagnostic_key = [0_u8; 40];
    diagnostic_key[..32].copy_from_slice(&account_id);
    diagnostic_key[32..].copy_from_slice(&1_u64.to_be_bytes());
    let mut diagnostic = [0_u8; 112];
    diagnostic[..2].copy_from_slice(&1_u16.to_be_bytes());
    diagnostic[2..10].copy_from_slice(&1_u64.to_be_bytes());
    diagnostic[10] = 2;
    diagnostic[11] = 11;
    diagnostic[12] = 3;
    diagnostic[14..16].copy_from_slice(&33_u16.to_be_bytes());
    let checksum = blake3::derive_key("hub-store/local-diagnostic-record/v1", &diagnostic[..80]);
    diagnostic[80..].copy_from_slice(&checksum);
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("local_diagnostics"))
        .unwrap()
        .insert(diagnostic_key.as_slice(), diagnostic.as_slice())
        .unwrap();
    let mut allocator = [0_u8; 10];
    allocator[..2].copy_from_slice(&1_u16.to_be_bytes());
    allocator[2..].copy_from_slice(&1_u64.to_be_bytes());
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "local_diagnostic_allocators",
        ))
        .unwrap()
        .insert(account_id.as_slice(), allocator.as_slice())
        .unwrap();
    write.commit().unwrap();
    drop(database);
    std::fs::create_dir(temp.path().join("vault")).unwrap();
    std::fs::write(temp.path().join("vault").join("device.vault"), b"old").unwrap();
    std::fs::write(temp.path().join("identity.current"), b"old").unwrap();
    std::fs::write(temp.path().join("paired-identity.pending"), b"old").unwrap();

    let before = schema_snapshot(temp.path());
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::UnsupportedSchema {
            found: 21,
            supported: CURRENT_SCHEMA_VERSION,
        })
    ));

    assert_eq!(schema_snapshot(temp.path()), before);
    for relative in [
        "vault/device.vault",
        "identity.current",
        "paired-identity.pending",
    ] {
        assert_eq!(std::fs::read(temp.path().join(relative)).unwrap(), b"old");
    }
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

#[test]
fn missing_schema_repeatedly_rejects_without_moving_identity_or_pairing_data() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    assert!(
        write
            .open_table(TableDefinition::<&str, u64>::new("meta"))
            .unwrap()
            .remove("schema_version")
            .unwrap()
            .is_some()
    );
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("local_diagnostics"))
        .unwrap()
        .insert(&b"retained"[..], &b"unaudited record"[..])
        .unwrap();
    write.commit().unwrap();
    drop(database);
    std::fs::create_dir(temp.path().join("vault")).unwrap();
    let markers = [
        "vault/device.vault",
        "vault/root.vault",
        "identity.current",
        "identity-init.pending",
        "paired-identity.pending",
    ];
    for relative in markers {
        std::fs::write(temp.path().join(relative), relative.as_bytes()).unwrap();
    }
    let before = schema_snapshot(temp.path());
    assert_eq!(before.version, None);
    for _ in 0..2 {
        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::MissingSchema)
        ));
        assert_eq!(schema_snapshot(temp.path()), before);
        for relative in markers {
            assert_eq!(
                std::fs::read(temp.path().join(relative)).unwrap(),
                relative.as_bytes()
            );
        }
    }
}
