use redb::TableDefinition;

pub(crate) const META: TableDefinition<&str, u64> = TableDefinition::new("meta_v1");
pub(crate) const SOURCE_LOG: TableDefinition<&[u8], &[u8]> = TableDefinition::new("source_log_v1");
pub(crate) const SOURCE_HEADS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("source_heads_v1");
pub(crate) const GOVERNANCE: TableDefinition<&[u8], &[u8]> = TableDefinition::new("governance_v1");
pub(crate) const GOVERNANCE_FRONTIER: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_frontier_v1");
pub(crate) const GOVERNANCE_REFERENCED: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("governance_referenced_v1");
pub(crate) const MANIFESTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("manifests_v1");
pub(crate) const OUTBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("outbox_v1");
pub(crate) const OUTBOX_REVISIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("outbox_revisions_v1");
pub(crate) const INBOX: TableDefinition<&[u8], &[u8]> = TableDefinition::new("inbox_v1");
pub(crate) const REPLAY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("replay_v1");
pub(crate) const RECEIPTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("receipts_v1");
pub(crate) const DOCUMENTS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("documents_v1");
pub(crate) const CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("checkpoints_v1");
pub(crate) const ACTIVITY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("activity_v1");

pub(crate) const SCHEMA_VERSION_KEY: &str = "schema_version";
