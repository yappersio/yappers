use redb::TableDefinition;

pub(crate) const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
pub(crate) const LEGACY_SOURCE_LOG: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("source_log_v1");
pub(crate) const LEGACY_SOURCE_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("source_heads_v1");
pub(crate) const LEGACY_SOURCE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("source_usage_v1");
pub(crate) const LOCAL_SOURCE_LOG: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_log_v1");
pub(crate) const LOCAL_SOURCE_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_heads_v1");
pub(crate) const LOCAL_SOURCE_USAGE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("local_source_usage_v1");
pub(crate) const GOVERNANCE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance_v1");
pub(crate) const GOVERNANCE_FRONTIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_frontier_v1");
pub(crate) const GOVERNANCE_REFERENCED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_referenced_v1");
pub(crate) const MANIFESTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifests_v1");
pub(crate) const MANIFEST_CANDIDATES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("manifest_candidates_v1");
pub(crate) const OUTBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_v1");
pub(crate) const OUTBOX_REVISIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_revisions_v1");
pub(crate) const OUTBOX_USAGE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("outbox_usage_v1");
pub(crate) const OUTBOX_ATTEMPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_attempts_v1");
pub(crate) const PACKET_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_allocators_v1");
pub(crate) const PACKET_NONCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_nonces_v1");
pub(crate) const PACKET_SEQUENCES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("packet_sequences_v1");
pub(crate) const PACKET_EVIDENCE_USAGE: TableDefinition<&str, &[u8]> =
    TableDefinition::new("packet_evidence_usage_v1");
pub(crate) const INBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_v1");
pub(crate) const REPLAY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_v1");
pub(crate) const REPLAY_BINDINGS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("replay_bindings_v1");
pub(crate) const RECEIPT_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("receipt_allocators_v1");
pub(crate) const INBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("inbox_receipts_v1");
pub(crate) const OUTBOX_RECEIPTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_receipts_v1");
// Retained through the V3 migration. New code must use a direction-specific table.
pub(crate) const RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("receipts_v1");
pub(crate) const LEGACY_DOCUMENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("documents_v1");
pub(crate) const LEGACY_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("checkpoints_v1");
pub(crate) const DOCUMENTS_V2: TableDefinition<&[u8], &[u8]> = TableDefinition::new("documents_v2");
pub(crate) const CHECKPOINTS_V2: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("checkpoints_v2");
pub(crate) const PEER_SYNC_STATES_V1: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("peer_sync_states_v1");
pub(crate) const ACTIVITY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("activity_v1");
pub(crate) const ACTIVITY_ALLOCATORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("activity_allocators_v1");
pub(crate) const TRANSPORT_BINDINGS_V1: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("transport_bindings_v1");
pub(crate) const HUB_CARDS_V1: TableDefinition<&[u8], &[u8]> = TableDefinition::new("hub_cards_v1");

pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";
