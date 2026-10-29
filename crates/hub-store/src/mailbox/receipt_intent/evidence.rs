//! Bounded exact-row selection leaves interpretation markers unchanged until semantic settlement.

use super::super::MailboxScanCursor;
use super::*;
use hub_core::mailbox::storage_types::client_receive::ClientReceiptEvidence;

/// Closed exact-row claim; only the repository can bind its generation and committed bytes.
pub struct ClaimedReceiptEvidence {
    pub(super) row: ClientReceiptEvidence,
    pub(super) expected: Vec<u8>,
    pub(super) key: Vec<u8>,
    pub(super) generation: u64,
}
impl ClaimedReceiptEvidence {
    /// Exact signed receipt/authority and original transport horizon, never permission by itself.
    pub fn row(&self) -> &ClientReceiptEvidence {
        &self.row
    }
}
/// One finite receipt evidence page, including scoped opaque/damaged entries.
pub struct ReceiptEvidencePage {
    /// Exact claimed rows, at most 64 and one MiB in total.
    pub entries: Vec<ClaimedReceiptEvidence>,
    /// Opaque same-query continuation through current, malformed and future rows.
    pub after: Option<MailboxScanCursor>,
    /// Actual rows inspected, including skipped entries.
    pub scanned: usize,
    /// Encoded bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
    /// Scoped failures retained without erasing their original bytes.
    pub issues: Vec<ReceiptScanIssue>,
}
impl MailboxRepository<'_> {
    /// Selects at most 64 exact signed rows. Selection alone never marks interpretation;
    /// transient authority/lifecycle/store failures remain eligible at this format.
    pub fn claim_receipt_evidence(
        &self,
        account: AccountId,
        after: Option<&MailboxScanCursor>,
    ) -> MailboxResult<ReceiptEvidencePage> {
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let table = read.open_table(schema::MAILBOX_RECEIPT_EVIDENCE)?;
        let mut page = scan::read(&table, account, after, 64, scan::Kind::Evidence)?;
        drop(table);
        let mut entries = Vec::new();
        for (key, bytes) in page.rows {
            let Some(row) = scan::decode::<ClientReceiptEvidence>(&bytes, &mut page.issues) else {
                continue;
            };
            let Some(receipt) = scan::decode::<hub_core::mailbox::receipt::DeviceReceipt>(
                row.receipt.as_bytes(),
                &mut page.issues,
            ) else {
                continue;
            };
            let logical = hub_crypto::mailbox::receipt_logical_id(&receipt.unsigned_bytes()?)?;
            let expected_key = [account.as_bytes().as_slice(), logical.as_slice()].concat();
            if row.account != account
                || row.peer != receipt.recipient
                || receipt.sender != account
                || expected_key != key
            {
                page.issues.push(ReceiptScanIssue::Invalid);
                continue;
            }
            if row.format_level >= hub_core::FORMAT_LEVEL {
                continue;
            }
            entries.push(ClaimedReceiptEvidence {
                row,
                expected: bytes,
                key,
                generation,
            });
        }
        Ok(ReceiptEvidencePage {
            entries,
            after: page.after,
            scanned: page.scanned,
            bytes: page.bytes,
            issues: page.issues,
        })
    }
}
