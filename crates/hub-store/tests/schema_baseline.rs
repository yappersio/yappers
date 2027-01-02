use std::collections::BTreeSet;

use hub_core::ids::{AccountId, DeviceId, PacketId};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{
    CURRENT_SCHEMA_VERSION, CopiedArchiveMessage, MessageArchiveInsertOutcome, Store, StoreError,
};
use redb::{ReadableDatabase, ReadableTable, TableDefinition, TableHandle};

#[derive(Debug, PartialEq, Eq)]
struct SchemaSnapshot {
    version: Option<u64>,
    tables: BTreeSet<String>,
    records: Vec<(String, Vec<u8>, Vec<u8>)>,
}

fn schema_snapshot(data_dir: &std::path::Path) -> SchemaSnapshot {
    let database = hub_store::open_database_file(data_dir.join("hub.redb"), false).unwrap();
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

const EXPECTED_TABLES: [&str; 307] = [
    "mailbox_checks",
    "mailbox_updates",
    "space_private_report_meta",
    "space_private_reports",
    "space_private_report_statuses",
    "space_private_report_rates",
    "message_archive_pending_cleanup",
    "message_archive_local_clears",
    "message_archive_local_clear_jobs",
    "message_archive_local_cleared_deliveries",
    "physical_blob_owner_locators",
    "mirror_room_progress",
    "mirror_room_interests",
    "mirror_content_interests",
    "message_archive_reactions",
    "message_archive_polls",
    "message_archive_poll_votes",
    "message_archive_poll_tallies",
    "message_archive_poll_ends",
    "message_archive_poll_owed",
    "message_archive_dm_pins",
    "message_archive_dm_pinned_by_time",
    "message_archive_dm_pin_pending",
    "message_archive_dm_pin_pending_order",
    "message_archive_dm_pin_live_by_author",
    "message_archive_dm_pin_author_live",
    "message_archive_dm_pin_dropped",
    "own_account_backup_versions",
    "pending_account_restore",
    "room_scoped_durable_operations",
    "room_scoped_admission_scopes",
    "room_scoped_anchor_times",
    "room_scoped_admission_objects",
    "room_scoped_read_markers",
    "room_scoped_delivery_watermarks",
    "room_scoped_deletion_rooms",
    "space_image_releases",
    "room_scoped_join_requests",
    "room_scoped_join_denials",
    "room_scoped_join_refusals",
    "room_scoped_last_seen",
    "room_scoped_room_origin",
    "room_scoped_member_profiles",
    "room_scoped_member_names",
    "profile_card_publications",
    "meta",
    "local_source_log",
    "local_source_heads",
    "local_source_usage",
    "local_source_prune_cursors",
    "friend_safety_verifications",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "manifests",
    "manifest_state",
    "manifest_candidates",
    "manifest_candidate_state",
    "pairing_bootstraps",
    "pairing_catch_up",
    "outbox",
    "outbox_revisions",
    "outbox_usage",
    "outbox_attempts",
    "outbox_automatic",
    "outbox_follow_ups",
    "outbox_terminal_index",
    "outbox_pending_routes",
    "outbox_pending_due",
    "store_audit_state",
    "packet_allocators",
    "inbox",
    "inbox_compaction",
    "inbox_usage",
    "inbox_retention",
    "replay",
    "replay_bindings",
    "replay_usage",
    "replay_order",
    "receipt_allocators",
    "inbox_receipts",
    "outbox_receipts",
    "documents",
    "document_account_index",
    "document_account_state",
    "document_origin_descriptors",
    "document_recovery",
    "checkpoints",
    "peer_sync_states",
    "local_diagnostics",
    "local_diagnostic_allocators",
    "profile_cache",
    "profile_search_index",
    "local_packet_activity",
    "device_routes",
    "hub_cards",
    "local_hub_cards",
    "mailbox_send_meta",
    "mailbox_send_inner",
    "mailbox_send_artifact",
    "mailbox_send_due",
    "mailbox_send_created",
    "mailbox_send_usage",
    "mailbox_tickets",
    "mailbox_control",
    "mailbox_control_jobs",
    "mailbox_acquisition_budgets",
    "mailbox_acquisition_evidence",
    "mailbox_authorities",
    "mailbox_store_control",
    "mailbox_own_grants",
    "mailbox_retained_secrets",
    "mailbox_restore_jobs",
    "mailbox_restore_pages",
    "mailbox_sync",
    "mailbox_receive_identities",
    "mailbox_receive_acks",
    "mailbox_receive_ack_due",
    "mailbox_receive_usage",
    "mailbox_receive_skips",
    "mailbox_receipt_intents",
    "mailbox_receipt_usage",
    "mailbox_receipt_evidence",
    "mailbox_quarantine",
    "mailbox_quarantine_usage",
    "mailbox_fetch_hints",
    "mailbox_fetch_evidence",
    "relationship_events",
    "relationship_lane_index",
    "relationship_lane_reduction",
    "relationship_usage",
    "relationship_peer_reservations",
    "relationship_request_nodes",
    "relationship_retired_incarnations",
    "restored_ignores",
    "restore_backup_search",
    "relationship_inbound_order_allocator",
    "relationship_inbound_order",
    "relationship_inbound_order_peers",
    "relationship_inbound_sources",
    "relationship_evicted_inbound",
    "relationship_directory_usage",
    "relationship_publication",
    "relationship_event_publication",
    "relationship_staging",
    "account_view_header",
    "account_core_anchors",
    "account_evidence_revision",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_governance_directory_usage",
    "peer_governance_room_recency",
    "hub_card_current",
    "content_pins",
    "content_leases",
    "content_pin_usage",
    "content_lease_contents",
    "content_lease_expiries",
    "content_quarantines",
    "content_resource_policy",
    "physical_blob_records",
    "physical_blob_owners",
    "physical_blob_leases",
    "physical_blob_lease_blobs",
    "physical_blob_lease_expiries",
    "physical_blob_gc_claims",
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
    "message_archive_read_through_ms",
    "message_archive_clear_through_ms",
    "message_archive_copied_tombstones",
    "message_archive_incoming_tips",
    "message_archive_copied_order",
    "message_archive_copied_counts",
    "room_scoped_chain_rows",
    "room_scoped_lanes",
    "room_scoped_touches",
    "room_scoped_chain_touches",
    "room_scoped_key_grants",
    "room_scoped_seal_recipients",
    "room_scoped_key_history_grants",
    "room_scoped_key_parts",
    "room_scoped_key_bundles",
    "room_scoped_fingerprints",
    "room_scoped_fallout",
    "room_scoped_index_meta",
    "room_scoped_refusals",
    "room_scoped_decrypt_queue",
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
    "room_scoped_lane_anchors",
    "room_scoped_mentions",
    "room_scoped_automod_fingerprints",
    "room_scoped_object_reclaims",
    "room_scoped_object_budgets",
    "room_scoped_object_references",
    "thread_local_state",
    "room_scoped_op_rows",
    "room_scoped_postings",
    "room_scoped_gov_checkpoints",
    "room_scoped_gov_attestations",
    "parked_backup_relationships",
    "parked_unknown",
    "room_scoped_gov_stubs",
    "account_blocks",
    "room_scoped_lane_floors",
    "room_scoped_history_window",
    "room_scoped_backfill_cursors",
    "account_backup_adoptions",
    "account_backup_friends",
    "backup_trust_records",
    "backup_held_copies",
    "backup_held_meta",
    "backup_holder_checks",
    "own_room_link_keys",
    "restore_rendezvous_grants_held",
    "restore_rendezvous_grants_sent",
    "account_block_intervals",
    "content_pin_due",
    "content_pin_hashes",
    "physical_blob_eligible",
    "pending_sends",
    "pending_send_requests",
    "pending_send_receipts",
    "dm_sibling_carrier",
    "dm_sibling_carrier_order",
    "account_view_state",
    "account_view_peers",
    "room_scoped_outgoing_joins",
    "room_scoped_owed_join_seals",
    "room_scoped_owed_rotation",
    "room_scoped_pending_leaves",
    "room_scoped_seal_holders",
    "room_scoped_reaction_states",
    "room_scoped_reaction_reactors",
    "account_view_dirty_peers",
    "room_scoped_poll_definitions",
    "room_scoped_poll_votes",
    "room_scoped_poll_voters",
    "room_scoped_poll_tallies",
    "room_scoped_poll_ends",
    "content_pin_reconciliation",
    "chat_locks",
    "chat_lock_settings",
    "chat_lock_attempts",
    "dm_file_references",
    "contact_last_known_names",
    "dm_history_share_incoming",
    "dm_history_share_outgoing",
    "peer_device_first_seen",
    "space_wake_cleared_registration_counts",
    "space_wake_cleared_registrations",
    "space_wake_members",
    "space_wake_registration_counts",
    "space_wake_registrations",
    "space_wake_routes",
    "webxdc_storage",
    "webxdc_instances",
    "webxdc_instance_messages",
    "webxdc_updates",
    "webxdc_update_usage",
    "webxdc_update_authors",
    "webxdc_update_cursors",
    "webxdc_dm_pace",
    "webxdc_recent_authors",
    "webxdc_pending_updates",
    "webxdc_removed_instances",
    "webxdc_opened_app_rooms",
    "webxdc_hosted_instances",
    "webxdc_activity",
    "webxdc_activity_at",
    "webxdc_opened_at",
    "webxdc_instances_revision",
    "webxdc_owed_packets",
    "webxdc_accepted_updates",
    "webxdc_owed_setups",
    "webxdc_storage_aside",
    "webxdc_author_purges",
    "storage_unshare",
    "relationship_direction_usage",
];

fn table_names(path: std::path::PathBuf) -> BTreeSet<String> {
    let database = hub_store::open_database_file(path, false).unwrap();
    let read = database.begin_read().unwrap();
    let names = read
        .list_tables()
        .unwrap()
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    drop(read);
    drop(database);
    names
}

#[test]
fn fresh_store_has_exactly_the_expected_tables_and_reopens() {
    assert_eq!(CURRENT_SCHEMA_VERSION, 1);
    assert_eq!(hub_store::MIN_READER_SCHEMA_VERSION, 1);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let path = store.database_path();
    drop(store);

    let expected: BTreeSet<String> = EXPECTED_TABLES.into_iter().map(str::to_owned).collect();
    let names = table_names(path);
    let missing: Vec<_> = expected.difference(&names).collect();
    let extra: Vec<_> = names.difference(&expected).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "missing: {missing:?}; extra: {extra:?}"
    );

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(reopened.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let path = reopened.database_path();
    drop(reopened);
    assert_eq!(
        table_names(path),
        expected,
        "a second open leaves every table of the fresh store in place"
    );
}

/// The identity, pairing and vault files a refused store's directory keeps as they were.
const MARKERS: [&str; 5] = [
    "vault/device.vault",
    "vault/root.vault",
    "identity.current",
    "identity-init.pending",
    "paired-identity.pending",
];

fn write_markers(data_dir: &std::path::Path) {
    std::fs::create_dir_all(data_dir.join("vault")).unwrap();
    for relative in MARKERS {
        std::fs::write(data_dir.join(relative), relative.as_bytes()).unwrap();
    }
}

fn assert_markers(data_dir: &std::path::Path) {
    for relative in MARKERS {
        assert_eq!(
            std::fs::read(data_dir.join(relative)).unwrap(),
            relative.as_bytes()
        );
    }
}

/// A fresh store whose meta row is rewritten to `version`, with one opaque local diagnostic.
fn store_at_version(data_dir: &std::path::Path, version: u64) -> redb::Database {
    store_at_stamp(data_dir, version, version)
}

/// A fresh store stamped `version` with reader level `min_reader`, with one opaque local
/// diagnostic.
fn store_at_stamp(data_dir: &std::path::Path, version: u64, min_reader: u64) -> redb::Database {
    let path = Store::open(Some(data_dir)).unwrap().database_path();
    let database = hub_store::open_database_file(path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write
            .open_table(TableDefinition::<&str, u64>::new("meta"))
            .unwrap();
        meta.insert("schema_version", version).unwrap();
        meta.insert("min_reader_level", min_reader).unwrap();
    }
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new("local_diagnostics"))
        .unwrap()
        .insert(&b"retained"[..], &b"unaudited record"[..])
        .unwrap();
    write.commit().unwrap();
    database
}

/// A store below the first shipped schema, and the one-time pre-release generation this
/// baseline squashes, are refused as schemas to start fresh from -- before decoding account
/// rows. Repeated attempts leave the database and its identity/vault files unchanged.
#[test]
fn pre_baseline_and_pre_release_stores_are_refused_without_touching_the_store() {
    for version in [0, 139] {
        let temp = tempfile::tempdir().unwrap();
        drop(store_at_version(temp.path(), version));
        write_markers(temp.path());
        let before = schema_snapshot(temp.path());
        assert_eq!(before.version, Some(version));
        for _ in 0..2 {
            assert!(
                matches!(
                    Store::open(Some(temp.path())),
                    Err(StoreError::UnsupportedSchema { found, supported })
                        if found == version && supported == CURRENT_SCHEMA_VERSION
                ),
                "version {version}"
            );
            assert_eq!(schema_snapshot(temp.path()), before);
            assert_markers(temp.path());
        }
    }
}

/// A store a newer build stamped with a reader level above this build's version is good data
/// this build cannot read: it is refused as "update the app", never as a schema to start fresh
/// from; its stamp, tables and rows and the identity and vault files stay as they were.
#[test]
fn a_store_stamped_above_this_reader_asks_for_an_update_and_stays_untouched() {
    for (version, min_reader) in [
        (CURRENT_SCHEMA_VERSION + 1, CURRENT_SCHEMA_VERSION + 1),
        (u64::MAX, CURRENT_SCHEMA_VERSION + 1),
        (u64::MAX, u64::MAX),
    ] {
        let temp = tempfile::tempdir().unwrap();
        drop(store_at_stamp(temp.path(), version, min_reader));
        write_markers(temp.path());
        let before = schema_snapshot(temp.path());
        for _ in 0..2 {
            let error = Store::open(Some(temp.path())).err().unwrap();
            assert!(
                matches!(error, StoreError::NeedsNewerApp(_)),
                "{version}/{min_reader}: {error:?}"
            );
            assert_eq!(
                error.failure_kind(),
                hub_store::StoreFailureKind::NeedsNewerApp
            );
            assert_markers(temp.path());
            assert_eq!(schema_snapshot(temp.path()), before);
        }
        let database = hub_store::open_database_file(temp.path().join("hub.redb"), false).unwrap();
        let read = database.begin_read().unwrap();
        let meta = read
            .open_table(TableDefinition::<&str, u64>::new("meta"))
            .unwrap();
        assert_eq!(
            meta.get("min_reader_level").unwrap().unwrap().value(),
            min_reader
        );
    }
}

/// A newer build that only added to the format keeps the reader level: this build opens its
/// store and leaves the newer stamp in place.
#[test]
fn a_newer_store_within_this_reader_level_opens_and_keeps_its_stamp() {
    let temp = tempfile::tempdir().unwrap();
    drop(store_at_stamp(
        temp.path(),
        CURRENT_SCHEMA_VERSION + 1,
        CURRENT_SCHEMA_VERSION,
    ));
    for _ in 0..2 {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION + 1);
    }
    let database = hub_store::open_database_file(temp.path().join("hub.redb"), false).unwrap();
    let read = database.begin_read().unwrap();
    let meta = read
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap();
    assert_eq!(
        meta.get("min_reader_level").unwrap().unwrap().value(),
        CURRENT_SCHEMA_VERSION
    );
}

/// A fresh store stamps the reader level; a meta key this build does not know (one a newer build
/// added) never refuses the store, and a store without the reader level is not this schema.
#[test]
fn the_reader_level_is_stamped_and_unknown_meta_keys_are_tolerated() {
    let temp = tempfile::tempdir().unwrap();
    let path = Store::open(Some(temp.path())).unwrap().database_path();
    let database = hub_store::open_database_file(&path, false).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write
            .open_table(TableDefinition::<&str, u64>::new("meta"))
            .unwrap();
        assert_eq!(
            meta.get("min_reader_level").unwrap().unwrap().value(),
            hub_store::MIN_READER_SCHEMA_VERSION
        );
        meta.insert("a_newer_builds_key", 7).unwrap();
    }
    write.commit().unwrap();
    drop(database);
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    drop(store);

    let database = hub_store::open_database_file(&path, false).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&str, u64>::new("meta"))
        .unwrap()
        .remove("min_reader_level")
        .unwrap();
    write.commit().unwrap();
    drop(database);
    assert!(matches!(
        Store::open(Some(temp.path())),
        Err(StoreError::MissingSchema)
    ));
}

/// A store stamped at this version by an earlier build of it can lack a table added since; the
/// next open creates every missing current table, so a DM history page that joins the mini app
/// update table reads instead of failing.
#[test]
fn a_same_stamp_store_without_the_mini_app_tables_gains_them_and_dm_history_loads() {
    const TABLES: [&str; 9] = [
        "webxdc_instances",
        "webxdc_instance_messages",
        "webxdc_updates",
        "webxdc_update_usage",
        "webxdc_update_authors",
        "webxdc_update_cursors",
        "webxdc_recent_authors",
        "webxdc_pending_updates",
        "webxdc_removed_instances",
    ];
    let temp = tempfile::tempdir().unwrap();
    let database = store_at_version(temp.path(), CURRENT_SCHEMA_VERSION);
    let write = database.begin_write().unwrap();
    for name in TABLES {
        assert!(
            write
                .delete_table(TableDefinition::<&[u8], &[u8]>::new(name))
                .unwrap(),
            "{name} must exist before the delete"
        );
    }
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    let account = AccountId::from_bytes([7; 32]);
    let peer = AccountId::from_bytes([8; 32]);
    let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let body =
        hub_core::direct_message::DirectMessage::encode_text("history row", None, [4; 16]).unwrap();
    let inserted = store
        .message_archive()
        .admit_copied(
            &device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([3; 32]),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Incoming,
                delivery_id: hub_core::direct_message::dm_delivery_id(peer, &[4; 16]),
                packet_id: PacketId::from_bytes([5; 32]),
                created_at_ms: 1_000,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &body,
            },
            1_000,
            &mut OsEntropy,
        )
        .unwrap();
    assert!(
        matches!(inserted, MessageArchiveInsertOutcome::Inserted { .. }),
        "the history row must be stored: {inserted:?}"
    );
    let page = store
        .message_archive()
        .history_page(account, 0, 64, usize::MAX)
        .expect("DM history must load from a store that gained the mini app tables");
    assert_eq!(
        page.entries.len(),
        1,
        "the DM history page must hold its row"
    );
    let path = store.database_path();
    drop(store);

    let database = hub_store::open_database_file(path, false).unwrap();
    let read = database.begin_read().unwrap();
    let names = read
        .list_tables()
        .unwrap()
        .map(|table| table.name().to_owned())
        .collect::<BTreeSet<_>>();
    for name in TABLES {
        assert!(names.contains(name), "{name} was not created on open");
    }
}

/// S-8: a store stamped at this version keeps a table this build does not know and gains every
/// current table it lacks: the table set never refuses a store.
#[test]
fn an_unknown_table_is_kept_and_a_missing_table_is_added_to_a_same_stamp_store() {
    let temp = tempfile::tempdir().unwrap();
    let database = store_at_version(temp.path(), CURRENT_SCHEMA_VERSION);
    let write = database.begin_write().unwrap();
    let unknown = TableDefinition::<&[u8], &[u8]>::new("outbox_v1");
    write
        .open_table(unknown)
        .unwrap()
        .insert(&b"kept"[..], &b"row"[..])
        .unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new("dm_sibling_carrier"))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);
    for _ in 0..2 {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
        let path = store.database_path();
        drop(store);
        let database = hub_store::open_database_file(path, false).unwrap();
        let read = database.begin_read().unwrap();
        let names = read
            .list_tables()
            .unwrap()
            .map(|table| table.name().to_owned())
            .collect::<BTreeSet<_>>();
        let mut expected = EXPECTED_TABLES
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        expected.insert("outbox_v1".to_owned());
        let missing: Vec<_> = expected.difference(&names).collect();
        let extra: Vec<_> = names.difference(&expected).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "missing: {missing:?}; extra: {extra:?}"
        );
        assert_eq!(
            read.open_table(unknown)
                .unwrap()
                .get(&b"kept"[..])
                .unwrap()
                .unwrap()
                .value(),
            b"row"
        );
    }
}

/// A store a newer build stamped within this reader level keeps that stamp and gains this
/// build's missing table, empty: only the exact-version open skips the write.
#[test]
fn a_newer_store_within_this_reader_level_gains_a_missing_table() {
    let temp = tempfile::tempdir().unwrap();
    let database = store_at_stamp(
        temp.path(),
        CURRENT_SCHEMA_VERSION + 1,
        CURRENT_SCHEMA_VERSION,
    );
    let write = database.begin_write().unwrap();
    assert!(
        write
            .delete_table(TableDefinition::<&[u8], &[u8]>::new(
                "room_scoped_outgoing_joins"
            ))
            .unwrap()
    );
    write.commit().unwrap();
    drop(database);

    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION + 1);
    assert!(store.outgoing_joins().unwrap().is_empty());
}

#[test]
fn missing_schema_repeatedly_rejects_without_moving_identity_or_pairing_data() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let path = store.database_path();
    drop(store);
    let database = hub_store::open_database_file(path, false).unwrap();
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

#[test]
fn fresh_schema_never_creates_a_verified_signature_cache() {
    let temp = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        drop(Store::open(Some(temp.path())).unwrap());
        assert!(
            !schema_snapshot(temp.path())
                .tables
                .contains("account_verified_signatures")
        );
    }
}
