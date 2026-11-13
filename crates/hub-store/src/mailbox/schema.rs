//! Logical mailbox client tables share hub.redb and its startup/transaction policy.

use redb::TableDefinition;

pub(crate) type BytesTable = TableDefinition<'static, &'static [u8], &'static [u8]>;

pub(crate) const MAILBOX_SEND_META: BytesTable = TableDefinition::new("mailbox_send_meta");
pub(crate) const MAILBOX_SEND_INNER: BytesTable = TableDefinition::new("mailbox_send_inner");
pub(crate) const MAILBOX_SEND_ARTIFACT: BytesTable = TableDefinition::new("mailbox_send_artifact");
pub(crate) const MAILBOX_SEND_DUE: BytesTable = TableDefinition::new("mailbox_send_due");
pub(crate) const MAILBOX_SEND_CREATED: BytesTable = TableDefinition::new("mailbox_send_created");
pub(crate) const MAILBOX_SEND_USAGE: BytesTable = TableDefinition::new("mailbox_send_usage");
pub(crate) const MAILBOX_TICKETS: BytesTable = TableDefinition::new("mailbox_tickets");
pub(crate) const MAILBOX_CONTROL: BytesTable = TableDefinition::new("mailbox_control");
pub(crate) const MAILBOX_SYNC: BytesTable = TableDefinition::new("mailbox_sync");
pub(crate) const MAILBOX_CONTROL_JOBS: BytesTable = TableDefinition::new("mailbox_control_jobs");
pub(crate) const MAILBOX_ACQUISITION_BUDGETS: BytesTable =
    TableDefinition::new("mailbox_acquisition_budgets");
pub(crate) const MAILBOX_ACQUISITION_EVIDENCE: BytesTable =
    TableDefinition::new("mailbox_acquisition_evidence");
pub(crate) const MAILBOX_AUTHORITIES: BytesTable = TableDefinition::new("mailbox_authorities");
pub(crate) const MAILBOX_STORE_CONTROL: BytesTable = TableDefinition::new("mailbox_store_control");
pub(crate) const MAILBOX_OWN_GRANTS: BytesTable = TableDefinition::new("mailbox_own_grants");
pub(crate) const MAILBOX_RETAINED_SECRETS: BytesTable =
    TableDefinition::new("mailbox_retained_secrets");
pub(crate) const MAILBOX_RESTORE_JOBS: BytesTable = TableDefinition::new("mailbox_restore_jobs");
pub(crate) const MAILBOX_RESTORE_PAGES: BytesTable = TableDefinition::new("mailbox_restore_pages");
pub(crate) const MAILBOX_RECEIVE_IDENTITIES: BytesTable =
    TableDefinition::new("mailbox_receive_identities");
pub(crate) const MAILBOX_RECEIVE_ACKS: BytesTable = TableDefinition::new("mailbox_receive_acks");
pub(crate) const MAILBOX_RECEIVE_ACK_DUE: BytesTable =
    TableDefinition::new("mailbox_receive_ack_due");
pub(crate) const MAILBOX_RECEIVE_USAGE: BytesTable = TableDefinition::new("mailbox_receive_usage");
/// Relisted copies answered without another GET: tombstones and deferrals (`inbox_state::skips`).
pub(crate) const MAILBOX_RECEIVE_SKIPS: BytesTable = TableDefinition::new("mailbox_receive_skips");
pub(crate) const MAILBOX_RECEIPT_INTENTS: BytesTable =
    TableDefinition::new("mailbox_receipt_intents");
pub(crate) const MAILBOX_RECEIPT_USAGE: BytesTable = TableDefinition::new("mailbox_receipt_usage");
pub(crate) const MAILBOX_RECEIPT_EVIDENCE: BytesTable =
    TableDefinition::new("mailbox_receipt_evidence");
pub(crate) const MAILBOX_QUARANTINE: BytesTable = TableDefinition::new("mailbox_quarantine");
pub(crate) const MAILBOX_QUARANTINE_USAGE: BytesTable =
    TableDefinition::new("mailbox_quarantine_usage");
pub(crate) const MAILBOX_FETCH_HINTS: BytesTable = TableDefinition::new("mailbox_fetch_hints");
pub(crate) const MAILBOX_FETCH_EVIDENCE: BytesTable =
    TableDefinition::new("mailbox_fetch_evidence");

/// Exact byte-family table inventory shared by initialization and immutable diagnostics.
pub(crate) const MAILBOX_CHECKS: BytesTable = TableDefinition::new("mailbox_checks");
pub(crate) const MAILBOX_UPDATES: BytesTable = TableDefinition::new("mailbox_updates");
pub(crate) const TABLES: [BytesTable; 32] = [
    MAILBOX_CHECKS,
    MAILBOX_UPDATES,
    MAILBOX_SEND_META,
    MAILBOX_SEND_INNER,
    MAILBOX_SEND_ARTIFACT,
    MAILBOX_SEND_DUE,
    MAILBOX_SEND_CREATED,
    MAILBOX_SEND_USAGE,
    MAILBOX_TICKETS,
    MAILBOX_CONTROL,
    MAILBOX_SYNC,
    MAILBOX_CONTROL_JOBS,
    MAILBOX_ACQUISITION_BUDGETS,
    MAILBOX_ACQUISITION_EVIDENCE,
    MAILBOX_AUTHORITIES,
    MAILBOX_STORE_CONTROL,
    MAILBOX_OWN_GRANTS,
    MAILBOX_RETAINED_SECRETS,
    MAILBOX_RESTORE_JOBS,
    MAILBOX_RESTORE_PAGES,
    MAILBOX_RECEIVE_IDENTITIES,
    MAILBOX_RECEIVE_ACKS,
    MAILBOX_RECEIVE_ACK_DUE,
    MAILBOX_RECEIVE_USAGE,
    MAILBOX_RECEIVE_SKIPS,
    MAILBOX_RECEIPT_INTENTS,
    MAILBOX_RECEIPT_USAGE,
    MAILBOX_RECEIPT_EVIDENCE,
    MAILBOX_QUARANTINE,
    MAILBOX_QUARANTINE_USAGE,
    MAILBOX_FETCH_HINTS,
    MAILBOX_FETCH_EVIDENCE,
];

pub(crate) fn open_tables(write: &redb::WriteTransaction) -> crate::StoreResult<()> {
    for table in TABLES {
        write.open_table(table)?;
    }
    Ok(())
}
