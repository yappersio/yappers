//! Immutable diagnostic fingerprint of every persisted table row, not physical
//! redb allocator/header bytes. No database handles, keys or values are exposed.
use crate::{Store, StoreError};
use redb::{
    Key, ReadTransaction, ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition,
    TableHandle, Value,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const CONTEXT: &str = "hub.persisted-rows-fingerprint.v1";
// Explicit byte-family inventory. Schema additions/type changes must update this
// diagnostic, and cannot be silently treated as absent or skipped tables.
const BYTE_TABLE_NAMES: &[&str] = &[
    "account_backup_adoptions",
    "account_backup_friends",
    "account_block_intervals",
    "account_blocks",
    "account_view_dirty_peers",
    "account_view_header",
    "account_view_peers",
    "account_view_state",
    "account_core_anchors",
    "audio_sessions",
    "backup_held_copies",
    "backup_held_meta",
    "backup_holder_checks",
    "backup_trust_records",
    "chat_lock_attempts",
    "chat_lock_settings",
    "checkpoints",
    "contact_last_known_names",
    "content_lease_contents",
    "content_lease_expiries",
    "content_leases",
    "content_pin_due",
    "content_pin_hashes",
    "content_pin_reconciliation",
    "content_pins",
    "content_quarantines",
    "device_routes",
    "dm_file_references",
    "dm_sibling_carrier",
    "dm_sibling_carrier_order",
    "document_account_index",
    "document_account_state",
    "document_origin_descriptors",
    "documents",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "hub_card_current",
    "hub_cards",
    "inbox",
    "inbox_compaction",
    "inbox_receipts",
    "inbox_retention",
    "inbox_usage",
    "local_diagnostic_allocators",
    "local_diagnostics",
    "local_hub_cards",
    "local_packet_activity",
    "local_source_heads",
    "local_source_log",
    "local_source_prune_cursors",
    "local_source_usage",
    "manifest_candidate_state",
    "manifest_candidates",
    "manifest_state",
    "manifests",
    "message_archive_attachments",
    "message_archive_conversation_usage",
    "message_archive_conversations",
    "message_archive_copied_order",
    "message_archive_copied_tombstones",
    "message_archive_cursors",
    "message_archive_deliveries",
    "message_archive_dm_pin_author_live",
    "message_archive_dm_pin_dropped",
    "message_archive_dm_pin_live_by_author",
    "message_archive_dm_pin_pending",
    "message_archive_dm_pin_pending_order",
    "message_archive_dm_pinned_by_time",
    "message_archive_dm_pins",
    "message_archive_edits",
    "message_archive_incoming_tips",
    "message_archive_local_cleared_deliveries",
    "message_archive_local_clears",
    "message_archive_log",
    "message_archive_log_meta",
    "message_archive_pending",
    "message_archive_pending_cleanup",
    "message_archive_poll_ends",
    "message_archive_poll_owed",
    "message_archive_poll_tallies",
    "message_archive_poll_votes",
    "message_archive_polls",
    "message_archive_quarantine",
    "message_archive_reactions",
    "message_archive_records",
    "message_archive_timeline",
    "message_archive_tombstones",
    "message_archive_usage",
    "mirror_content_interests",
    "mirror_room_interests",
    "mirror_room_progress",
    "outbox",
    "outbox_attempts",
    "outbox_automatic",
    "outbox_follow_ups",
    "outbox_receipts",
    "outbox_revisions",
    "outbox_terminal_index",
    "own_account_backup_versions",
    "own_room_link_keys",
    "packet_allocators",
    "pairing_bootstraps",
    "pairing_catch_up",
    "parked_backup_relationships",
    "parked_unknown",
    "peer_governance_directory_usage",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_sync_states",
    "pending_account_restore",
    "pending_send_receipts",
    "pending_send_requests",
    "pending_sends",
    "physical_blob_eligible",
    "physical_blob_gc_claims",
    "physical_blob_lease_blobs",
    "physical_blob_lease_expiries",
    "physical_blob_leases",
    "physical_blob_owner_locators",
    "physical_blob_owners",
    "physical_blob_records",
    "profile_cache",
    "profile_card_publications",
    "profile_search_index",
    "receipt_allocators",
    "relationship_direction_usage",
    "relationship_directory_usage",
    "relationship_event_publication",
    "relationship_events",
    "relationship_evicted_inbound",
    "relationship_inbound_order",
    "relationship_inbound_order_allocator",
    "relationship_inbound_order_peers",
    "relationship_inbound_sources",
    "relationship_lane_index",
    "relationship_lane_reduction",
    "relationship_peer_reservations",
    "relationship_publication",
    "relationship_request_nodes",
    "relationship_retired_incarnations",
    "relationship_staging",
    "relationship_usage",
    "replay",
    "replay_bindings",
    "replay_order",
    "replay_usage",
    "restore_backup_search",
    "restore_rendezvous_grants_held",
    "restore_rendezvous_grants_sent",
    "restored_ignores",
    "room_scoped_admission_objects",
    "room_scoped_admission_scopes",
    "room_scoped_anchor_times",
    "room_scoped_attachment_refs",
    "room_scoped_automod_fingerprints",
    "room_scoped_backfill_cursors",
    "room_scoped_chain_rows",
    "room_scoped_chain_touches",
    "room_scoped_decrypt_queue",
    "room_scoped_deletion_rooms",
    "room_scoped_delivery_watermarks",
    "room_scoped_durable_operations",
    "room_scoped_fallout",
    "room_scoped_fingerprints",
    "room_scoped_gov_attestations",
    "room_scoped_gov_chains",
    "room_scoped_gov_checkpoints",
    "room_scoped_gov_dependents",
    "room_scoped_gov_frontiers",
    "room_scoped_gov_positions",
    "room_scoped_gov_records",
    "room_scoped_gov_stubs",
    "room_scoped_gov_subjects",
    "room_scoped_history_window",
    "room_scoped_index_meta",
    "room_scoped_join_denials",
    "room_scoped_join_refusals",
    "room_scoped_join_requests",
    "room_scoped_key_bundles",
    "room_scoped_key_grants",
    "room_scoped_key_history_grants",
    "room_scoped_key_parts",
    "room_scoped_lane_anchors",
    "room_scoped_lane_floors",
    "room_scoped_lanes",
    "room_scoped_last_seen",
    "room_scoped_late_unread",
    "room_scoped_member_names",
    "room_scoped_member_profiles",
    "room_scoped_mentions",
    "room_scoped_message_payload_refs",
    "room_scoped_object_budgets",
    "room_scoped_object_reclaims",
    "room_scoped_object_references",
    "room_scoped_objectless",
    "room_scoped_op_rows",
    "room_scoped_outgoing_joins",
    "room_scoped_owed_join_seals",
    "room_scoped_owed_rotation",
    "room_scoped_pending_leaves",
    "room_scoped_poll_definitions",
    "room_scoped_poll_ends",
    "room_scoped_poll_tallies",
    "room_scoped_poll_votes",
    "room_scoped_poll_voters",
    "room_scoped_postings",
    "room_scoped_reaction_chips",
    "room_scoped_reaction_reactors",
    "room_scoped_reaction_states",
    "room_scoped_read_markers",
    "room_scoped_refusals",
    "room_scoped_room_origin",
    "room_scoped_seal_holders",
    "room_scoped_seal_recipients",
    "room_scoped_touches",
    "space_image_releases",
    "space_private_report_meta",
    "space_private_report_rates",
    "space_private_report_statuses",
    "space_private_reports",
    "space_wake_cleared_registration_counts",
    "space_wake_cleared_registrations",
    "space_wake_members",
    "space_wake_registration_counts",
    "space_wake_registrations",
    "space_wake_routes",
    "storage_unshare",
    "thread_local_state",
    "dm_history_share_incoming",
    "dm_history_share_outgoing",
    "peer_device_first_seen",
    "webxdc_storage",
    "webxdc_instances",
    "webxdc_instance_messages",
    "webxdc_updates",
    "webxdc_update_usage",
    "webxdc_author_purges",
    "webxdc_update_authors",
    "webxdc_update_cursors",
    "webxdc_dm_pace",
    "webxdc_recent_authors",
    "webxdc_pending_updates",
    "webxdc_removed_instances",
    "webxdc_opened_app_rooms",
    "webxdc_activity",
    "webxdc_activity_at",
    "webxdc_opened_at",
    "webxdc_hosted_instances",
    "webxdc_instances_revision",
    "webxdc_owed_packets",
    "webxdc_accepted_updates",
    "webxdc_owed_setups",
    "webxdc_storage_aside",
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistedRowsFingerprint {
    pub table_count: usize,
    pub row_count: u64,
    pub digest: [u8; 32],
}

/// The four read-only views the release gate records, read without opening a
/// writable store or running a migration.
pub struct ReadOnlyFingerprints {
    pub full: PersistedRowsFingerprint,
    pub data: PersistedRowsFingerprint,
    pub data_table_names: Vec<String>,
    pub table_digests: BTreeMap<String, String>,
}

/// Reads every fingerprint view from `data_dir/hub.redb` with a read-only
/// database handle. A schema this build cannot read is refused by redb itself;
/// no migration or table creation runs.
pub fn read_only_fingerprints(data_dir: &Path) -> Result<ReadOnlyFingerprints, StoreError> {
    let path = data_dir.join("hub.redb");
    let database = crate::database_handle::open_database_file(&path, true)?;
    let read = database.begin_read()?;
    Ok(ReadOnlyFingerprints {
        full: fingerprint_read(&read, &[])?,
        data: fingerprint_read(&read, OPERATIONAL_TABLES)?,
        data_table_names: data_table_names_from(&read)?,
        table_digests: table_digests_from(&read)?,
    })
}
/// Rows a launch may rewrite without user action: delivery, replay, sync, leases, presence and
/// audit bookkeeping. The data fingerprint leaves them out so an update's user rows can be
/// compared exactly; the full fingerprint still covers every table.
const OPERATIONAL_TABLES: &[&str] = &[
    "account_view_dirty_peers",
    "account_view_header",
    "account_view_peers",
    "account_view_state",
    "audio_sessions",
    "content_lease_contents",
    "content_lease_expiries",
    "content_leases",
    "content_pin_due",
    "content_pin_reconciliation",
    "content_pin_usage",
    "device_routes",
    "document_account_index",
    "hub_card_current",
    "hub_cards",
    "inbox",
    "inbox_compaction",
    "inbox_receipts",
    "inbox_retention",
    "inbox_usage",
    "local_diagnostic_allocators",
    "local_diagnostics",
    "local_hub_cards",
    "local_packet_activity",
    "local_source_heads",
    "local_source_log",
    "local_source_prune_cursors",
    "local_source_usage",
    "mailbox_acquisition_budgets",
    "mailbox_acquisition_evidence",
    "mailbox_authorities",
    "mailbox_checks",
    "mailbox_control",
    "mailbox_control_jobs",
    "mailbox_fetch_evidence",
    "mailbox_fetch_hints",
    "mailbox_own_grants",
    "mailbox_quarantine",
    "mailbox_quarantine_usage",
    "mailbox_receipt_evidence",
    "mailbox_receipt_intents",
    "mailbox_receipt_usage",
    "mailbox_receive_ack_due",
    "mailbox_receive_acks",
    "mailbox_receive_identities",
    "mailbox_receive_skips",
    "mailbox_receive_usage",
    "mailbox_restore_jobs",
    "mailbox_restore_pages",
    "mailbox_retained_secrets",
    "mailbox_send_artifact",
    "mailbox_send_created",
    "mailbox_send_due",
    "mailbox_send_inner",
    "mailbox_send_meta",
    "mailbox_send_usage",
    "mailbox_store_control",
    "mailbox_sync",
    "mailbox_tickets",
    "mailbox_updates",
    "message_archive_copied_order",
    "message_archive_cursors",
    "message_archive_incoming_tips",
    "message_archive_log",
    "message_archive_log_meta",
    "message_archive_pending",
    "message_archive_pending_cleanup",
    "message_archive_poll_tallies",
    "message_archive_usage",
    "meta",
    "mirror_content_interests",
    "mirror_room_interests",
    "mirror_room_progress",
    "outbox",
    "outbox_attempts",
    "outbox_automatic",
    "outbox_follow_ups",
    "outbox_pending_due",
    "outbox_pending_routes",
    "outbox_receipts",
    "outbox_revisions",
    "outbox_terminal_index",
    "outbox_usage",
    "packet_allocators",
    "peer_device_first_seen",
    "peer_governance_directory_usage",
    "peer_governance_evidence",
    "peer_governance_frontier",
    "peer_governance_refresh",
    "peer_governance_room_recency",
    "peer_governance_staging",
    "peer_governance_usage",
    "peer_sync_states",
    "physical_blob_eligible",
    "physical_blob_gc_claims",
    "physical_blob_lease_blobs",
    "physical_blob_lease_expiries",
    "physical_blob_leases",
    "profile_cache",
    "profile_search_index",
    "receipt_allocators",
    "replay",
    "replay_bindings",
    "replay_order",
    "replay_usage",
    "room_scoped_backfill_cursors",
    "room_scoped_chain_touches",
    "room_scoped_decrypt_queue",
    "room_scoped_delivery_watermarks",
    "room_scoped_history_window",
    "room_scoped_last_seen",
    "room_scoped_late_unread",
    "room_scoped_poll_tallies",
    "room_scoped_poll_voters",
    "room_scoped_read_markers",
    "room_scoped_touches",
    "space_image_releases",
    "space_wake_cleared_registration_counts",
    "space_wake_cleared_registrations",
    "space_wake_members",
    "space_wake_registration_counts",
    "space_wake_registrations",
    "space_wake_routes",
    "store_audit_state",
    // Mini apps: an update waiting for its instance message, the recent-author causal index,
    // which app rooms this device pulls the lanes of, and the Space purge markers, brought to
    // the Space's governance again whenever they differ.
    "webxdc_author_purges",
    "webxdc_dm_pace",
    "webxdc_activity",
    "webxdc_activity_at",
    "webxdc_hosted_instances",
    "webxdc_opened_app_rooms",
    "webxdc_opened_at",
    "webxdc_instances_revision",
    // What waits to be sent leaves as soon as a launch sends it.
    "webxdc_accepted_updates",
    "webxdc_owed_packets",
    "webxdc_owed_setups",
    "webxdc_pending_updates",
    "webxdc_recent_authors",
    "webxdc_update_usage",
];
/// Every table this schema holds that is the user's data. The release gate compares
/// all of them across an update; a new schema table must be added here or to
/// [`OPERATIONAL_TABLES`], and the classification test fails until it is.
#[cfg(test)]
const USER_DATA_TABLES: &[&str] = &[
    "account_backup_adoptions",
    "account_backup_friends",
    "account_block_intervals",
    "account_blocks",
    "account_core_anchors",
    "account_evidence_revision",
    "backup_held_copies",
    "backup_held_meta",
    "backup_holder_checks",
    "backup_trust_records",
    "chat_lock_attempts",
    "chat_lock_settings",
    "chat_locks",
    "checkpoints",
    "contact_last_known_names",
    "content_pin_hashes",
    "content_pins",
    "content_quarantines",
    "content_resource_policy",
    "dm_file_references",
    "dm_history_share_incoming",
    "dm_history_share_outgoing",
    "dm_sibling_carrier",
    "dm_sibling_carrier_order",
    "document_account_state",
    "document_origin_descriptors",
    "document_recovery",
    "documents",
    "friend_safety_verifications",
    "governance",
    "governance_frontier",
    "governance_referenced",
    "manifest_candidate_state",
    "manifest_candidates",
    "manifest_state",
    "manifests",
    "message_archive_attachments",
    "message_archive_clear_through_ms",
    "message_archive_conversation_usage",
    "message_archive_conversations",
    "message_archive_copied_counts",
    "message_archive_copied_tombstones",
    "message_archive_deliveries",
    "message_archive_dm_pin_author_live",
    "message_archive_dm_pin_dropped",
    "message_archive_dm_pin_live_by_author",
    "message_archive_dm_pin_pending",
    "message_archive_dm_pin_pending_order",
    "message_archive_dm_pinned_by_time",
    "message_archive_dm_pins",
    "message_archive_edits",
    "message_archive_local_clear_jobs",
    "message_archive_local_cleared_deliveries",
    "message_archive_local_clears",
    "message_archive_own_floors",
    "message_archive_poll_ends",
    "message_archive_poll_owed",
    "message_archive_poll_votes",
    "message_archive_polls",
    "message_archive_quarantine",
    "message_archive_reactions",
    "message_archive_read_cursors",
    "message_archive_read_through_ms",
    "message_archive_records",
    "message_archive_timeline",
    "message_archive_tombstones",
    "own_account_backup_versions",
    "own_room_link_keys",
    "pairing_bootstraps",
    "pairing_catch_up",
    "parked_backup_relationships",
    "parked_unknown",
    "pending_account_restore",
    "pending_send_receipts",
    "pending_send_requests",
    "pending_sends",
    "physical_blob_owner_locators",
    "physical_blob_owners",
    "physical_blob_records",
    "profile_card_publications",
    "relationship_direction_usage",
    "relationship_directory_usage",
    "relationship_event_publication",
    "relationship_events",
    "relationship_evicted_inbound",
    "relationship_inbound_order",
    "relationship_inbound_order_allocator",
    "relationship_inbound_order_peers",
    "relationship_inbound_sources",
    "relationship_lane_index",
    "relationship_lane_reduction",
    "relationship_peer_reservations",
    "relationship_publication",
    "relationship_request_nodes",
    "relationship_retired_incarnations",
    "relationship_staging",
    "relationship_usage",
    "restore_backup_search",
    "restore_rendezvous_grants_held",
    "restore_rendezvous_grants_sent",
    "restored_ignores",
    "room_scoped_admission_objects",
    "room_scoped_admission_scopes",
    "room_scoped_anchor_times",
    "room_scoped_attachment_refs",
    "room_scoped_automod_fingerprints",
    "room_scoped_chain_rows",
    "room_scoped_deletion_rooms",
    "room_scoped_durable_operations",
    "room_scoped_fallout",
    "room_scoped_fingerprints",
    "room_scoped_gov_attestations",
    "room_scoped_gov_chains",
    "room_scoped_gov_checkpoints",
    "room_scoped_gov_dependents",
    "room_scoped_gov_frontiers",
    "room_scoped_gov_positions",
    "room_scoped_gov_records",
    "room_scoped_gov_stubs",
    "room_scoped_gov_subjects",
    "room_scoped_index_meta",
    "room_scoped_join_denials",
    "room_scoped_join_refusals",
    "room_scoped_join_requests",
    "room_scoped_key_bundles",
    "room_scoped_key_grants",
    "room_scoped_key_history_grants",
    "room_scoped_key_parts",
    "room_scoped_lane_anchors",
    "room_scoped_lane_floors",
    "room_scoped_lanes",
    "room_scoped_member_names",
    "room_scoped_member_profiles",
    "room_scoped_mentions",
    "room_scoped_message_payload_refs",
    "room_scoped_object_budgets",
    "room_scoped_object_reclaims",
    "room_scoped_object_references",
    "room_scoped_objectless",
    "room_scoped_op_rows",
    "room_scoped_outgoing_joins",
    "room_scoped_owed_join_seals",
    "room_scoped_owed_rotation",
    "room_scoped_pending_leaves",
    "room_scoped_poll_definitions",
    "room_scoped_poll_ends",
    "room_scoped_poll_votes",
    "room_scoped_postings",
    "room_scoped_reaction_chips",
    "room_scoped_reaction_reactors",
    "room_scoped_reaction_states",
    "room_scoped_refusals",
    "room_scoped_room_origin",
    "room_scoped_seal_holders",
    "room_scoped_seal_recipients",
    "space_private_report_meta",
    "space_private_report_rates",
    "space_private_report_statuses",
    "space_private_reports",
    // The person's own choice not to reshare a file or a chat: kept across an update.
    "storage_unshare",
    "thread_local_state",
    "webxdc_instance_messages",
    "webxdc_instances",
    "webxdc_removed_instances",
    "webxdc_storage",
    "webxdc_storage_aside",
    "webxdc_update_authors",
    "webxdc_update_cursors",
    "webxdc_updates",
];
impl Store {
    /// O(total persisted bytes), diagnostic/test use only: not a hot-path read or
    /// authority proof. One read transaction supplies the entire consistent view.
    /// Inventory/type mismatch is an error, never a partial "unchanged" result.
    pub fn persisted_rows_fingerprint(&self) -> Result<PersistedRowsFingerprint, StoreError> {
        let read = self.database().begin_read()?;
        fingerprint_read(&read, &[])
    }

    /// The same fingerprint over the user-data tables only: operational tables that a launch may
    /// rewrite without user action (including `meta`, where the fixture's migration marker lives)
    /// are skipped. A release gate compares this across an update; the full fingerprint is still
    /// recorded beside it.
    pub fn persisted_data_fingerprint(&self) -> Result<PersistedRowsFingerprint, StoreError> {
        let read = self.database().begin_read()?;
        fingerprint_read(&read, OPERATIONAL_TABLES)
    }

    /// The user-data table names an update must preserve, derived from the store's
    /// actual schema rather than a hand-kept list in the gate.
    pub fn persisted_data_table_names(&self) -> Result<Vec<String>, StoreError> {
        let read = self.database().begin_read()?;
        data_table_names_from(&read)
    }

    /// The operational tables this store actually has, so the gate can verify
    /// that its reviewed exclusion list matches the running build.
    pub fn persisted_operational_table_names(&self) -> Result<Vec<String>, StoreError> {
        let read = self.database().begin_read()?;
        operational_table_names_from(&read)
    }

    /// One digest per table, so a failed data comparison can name the table that changed.
    pub fn persisted_table_digests(&self) -> Result<BTreeMap<String, String>, StoreError> {
        let read = self.database().begin_read()?;
        table_digests_from(&read)
    }
}

fn data_table_names_from(read: &ReadTransaction) -> Result<Vec<String>, StoreError> {
    let mut names: Vec<String> = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .filter(|name| !OPERATIONAL_TABLES.contains(&name.as_str()))
        .collect();
    names.sort();
    Ok(names)
}

fn operational_table_names_from(read: &ReadTransaction) -> Result<Vec<String>, StoreError> {
    let mut names: Vec<String> = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .filter(|name| OPERATIONAL_TABLES.contains(&name.as_str()))
        .collect();
    names.sort();
    Ok(names)
}

fn table_digests_from(read: &ReadTransaction) -> Result<BTreeMap<String, String>, StoreError> {
    let actual: BTreeSet<String> = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect();
    let mut digests = BTreeMap::new();
    for name in actual {
        let mut hasher = blake3::Hasher::new_derive_key(CONTEXT);
        hash_named_table(read, &mut hasher, &name)?;
        digests.insert(
            name,
            data_encoding::HEXLOWER.encode(hasher.finalize().as_bytes()),
        );
    }
    Ok(digests)
}

fn fingerprint_read(
    read: &ReadTransaction,
    skip_tables: &[&str],
) -> Result<PersistedRowsFingerprint, StoreError> {
    let actual: BTreeSet<String> = read
        .list_tables()?
        .map(|table| table.name().to_owned())
        .collect();
    let mut hasher = blake3::Hasher::new_derive_key(CONTEXT);
    let hashed_tables = actual
        .iter()
        .filter(|name| !skip_tables.contains(&name.as_str()))
        .count();
    hasher.update(&(hashed_tables as u64).to_be_bytes());
    let mut row_count = 0_u64;
    for name in &actual {
        if skip_tables.contains(&name.as_str()) {
            continue;
        }
        let rows = hash_named_table(read, &mut hasher, name)?;
        row_count = row_count.checked_add(rows).ok_or(StoreError::Corrupt(
            "persisted-row fingerprint count overflow",
        ))?;
    }
    hasher.update(&row_count.to_be_bytes());
    Ok(PersistedRowsFingerprint {
        table_count: hashed_tables,
        row_count,
        digest: *hasher.finalize().as_bytes(),
    })
}
fn hash_named_table(
    read: &ReadTransaction,
    hasher: &mut blake3::Hasher,
    name: &str,
) -> Result<u64, StoreError> {
    match name {
        "meta" => hash_table::<&str, u64>(read, hasher, name),
        "content_pin_usage" | "store_audit_state" => hash_table::<&str, u64>(read, hasher, name),
        "content_resource_policy" | "outbox_usage" => hash_table::<&str, &[u8]>(read, hasher, name),
        "account_evidence_revision"
        | "chat_locks"
        | "document_recovery"
        | "friend_safety_verifications"
        | "message_archive_clear_through_ms"
        | "message_archive_copied_counts"
        | "message_archive_local_clear_jobs"
        | "message_archive_own_floors"
        | "message_archive_read_cursors"
        | "message_archive_read_through_ms"
        | "outbox_pending_due"
        | "outbox_pending_routes"
        | "peer_governance_room_recency" => hash_table::<&[u8], u64>(read, hasher, name),
        known
            if BYTE_TABLE_NAMES.contains(&known)
                || crate::mailbox::schema::TABLES
                    .iter()
                    .any(|table| table.name() == known) =>
        {
            hash_table::<&[u8], &[u8]>(read, hasher, name)
        }
        _ => Err(StoreError::Corrupt(
            "persisted-row fingerprint table type is unregistered",
        )),
    }
}

fn hash_table<K: Key + 'static, V: Value + 'static>(
    read: &ReadTransaction,
    hasher: &mut blake3::Hasher,
    name: &str,
) -> Result<u64, StoreError> {
    hash_bytes(hasher, name.as_bytes());
    let table = read.open_table(TableDefinition::<K, V>::new(name))?;
    let expected_count = table.len()?;
    hasher.update(&expected_count.to_be_bytes());
    let mut count = 0_u64;
    for row in table.iter()? {
        let (key, value) = row?;
        let key_value = key.value();
        let value_value = value.value();
        let key_bytes = K::as_bytes(&key_value);
        let value_bytes = V::as_bytes(&value_value);
        hash_bytes(hasher, key_bytes.as_ref());
        hash_bytes(hasher, value_bytes.as_ref());
        count = count.checked_add(1).ok_or(StoreError::Corrupt(
            "persisted-row fingerprint count overflow",
        ))?;
    }
    if count != expected_count {
        return Err(StoreError::Corrupt(
            "persisted-row fingerprint row count differs",
        ));
    }
    Ok(count)
}
fn hash_bytes(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema;
    /// Every table of a fresh store is either the user's data or an explicitly reviewed
    /// operational table; a new schema table fails until it is classified.
    #[test]
    fn every_schema_table_is_classified_as_user_data_or_operational() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let read = store.database().begin_read().unwrap();
        let actual: BTreeSet<String> = read
            .list_tables()
            .unwrap()
            .map(|table| table.name().to_owned())
            .collect();
        let operational: BTreeSet<&str> = OPERATIONAL_TABLES.iter().copied().collect();
        assert_eq!(
            operational.len(),
            OPERATIONAL_TABLES.len(),
            "duplicate operational name"
        );
        let user: BTreeSet<&str> = USER_DATA_TABLES.iter().copied().collect();
        assert_eq!(
            user.len(),
            USER_DATA_TABLES.len(),
            "duplicate user table name"
        );
        let unclassified: Vec<&String> = actual
            .iter()
            .filter(|name| !operational.contains(name.as_str()) && !user.contains(name.as_str()))
            .collect();
        assert!(
            unclassified.is_empty(),
            "tables are not classified as user data or operational: {unclassified:?}"
        );
        for name in &operational {
            assert!(
                actual.contains(*name),
                "operational table {name} does not exist"
            );
        }
        for name in &user {
            assert!(actual.contains(*name), "user table {name} does not exist");
        }
        assert_eq!(
            store.persisted_data_table_names().unwrap(),
            user.iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>(),
            "the data table names differ from the reviewed user list"
        );
        assert_eq!(
            store.persisted_operational_table_names().unwrap(),
            operational
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>(),
            "the operational table names differ from the reviewed list"
        );
    }

    #[test]
    fn fingerprint_covers_exact_schema_inventory_and_all_typed_families() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let first = store.persisted_rows_fingerprint().unwrap();
        assert_eq!(
            first.table_count,
            275 + crate::mailbox::schema::TABLES.len()
        );
        assert_eq!(store.persisted_rows_fingerprint().unwrap(), first);
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::CONTENT_PIN_USAGE)
            .unwrap()
            .insert("test", 11)
            .unwrap();
        write
            .open_table(schema::OUTBOX_USAGE)
            .unwrap()
            .insert("test", b"value".as_slice())
            .unwrap();
        write
            .open_table(schema::ACCOUNT_EVIDENCE_REVISION)
            .unwrap()
            .insert(b"test".as_slice(), 12)
            .unwrap();
        write
            .open_table(schema::ACCOUNT_BLOCKS)
            .unwrap()
            .insert(b"test".as_slice(), b"value".as_slice())
            .unwrap();
        for table in crate::mailbox::schema::TABLES {
            write
                .open_table(table)
                .unwrap()
                .insert(b"test".as_slice(), b"mailbox-value".as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        let changed = store.persisted_rows_fingerprint().unwrap();
        assert_ne!(changed.digest, first.digest);
        assert_eq!(
            changed.row_count,
            first.row_count + 4 + crate::mailbox::schema::TABLES.len() as u64
        );
    }
    #[test]
    fn the_data_fingerprint_skips_operational_tables() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let before = store.persisted_data_fingerprint().unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::META)
            .unwrap()
            .insert("test-marker", 1)
            .unwrap();
        write
            .open_table(schema::INBOX)
            .unwrap()
            .insert(b"inbox-key".as_slice(), b"inbox-value".as_slice())
            .unwrap();
        write.commit().unwrap();
        assert_eq!(store.persisted_data_fingerprint().unwrap(), before);

        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::CHAT_LOCKS)
            .unwrap()
            .insert(b"dm-lock".as_slice(), 7)
            .unwrap();
        write.commit().unwrap();
        assert_ne!(store.persisted_data_fingerprint().unwrap(), before);
    }

    #[test]
    fn read_only_views_match_the_open_store_without_migrating() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let full = store.persisted_rows_fingerprint().unwrap();
        let data = store.persisted_data_fingerprint().unwrap();
        let names = store.persisted_data_table_names().unwrap();
        let digests = store.persisted_table_digests().unwrap();
        drop(store);
        let views = read_only_fingerprints(dir.path()).unwrap();
        assert_eq!(views.full, full);
        assert_eq!(views.data, data);
        assert_eq!(views.data_table_names, names);
        assert_eq!(views.table_digests, digests);
    }

    #[test]
    fn unknown_table_is_refused_instead_of_silently_omitted() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(
                "unregistered_test_table",
            ))
            .unwrap();
        write.commit().unwrap();
        assert!(store.persisted_rows_fingerprint().is_err());
    }
}
