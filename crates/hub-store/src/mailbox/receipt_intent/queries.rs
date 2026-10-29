//! Bounded receipt obligation reads expose scoped issues and an opaque continuation.

use super::super::MailboxScanCursor;
use super::*;

/// One bounded receipt scan, with continuation independent of due time.
pub struct ReceiptIntentPage {
    /// Exact understood rows; caller selects scheduled, expired or retry work.
    pub entries: Vec<ClientReceiptIntent>,
    /// Same-query continuation, including malformed and unsupported rows.
    pub after: Option<MailboxScanCursor>,
    /// All inspected rows, at most 64.
    pub scanned: usize,
    /// Encoded key/value bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
    /// Scoped damaged/unsupported rows retained byte-for-byte.
    pub issues: Vec<ReceiptScanIssue>,
}
impl MailboxRepository<'_> {
    /// Scans at most 64 obligations and one MiB without manufacturing delivery.
    pub fn receipt_intent_page(
        &self,
        account: AccountId,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<ReceiptIntentPage> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
        let mut page = scan::read(&table, account, after, limit, scan::Kind::Intents)?;
        let mut entries = Vec::new();
        for (key, bytes) in page.rows {
            let Some(row) = scan::decode::<ClientReceiptIntent>(&bytes, &mut page.issues) else {
                continue;
            };
            if row.account != account || receipt_key(&row) != key {
                page.issues.push(ReceiptScanIssue::Invalid);
                continue;
            }
            entries.push(row);
        }
        Ok(ReceiptIntentPage {
            entries,
            after: page.after,
            scanned: page.scanned,
            bytes: page.bytes,
            issues: page.issues,
        })
    }
}
