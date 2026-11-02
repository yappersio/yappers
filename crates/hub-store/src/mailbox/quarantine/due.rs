//! Read-only quarantine inspection reports damaged rows independently of known due work.

use super::*;
use crate::mailbox::MailboxScanCursor;
use hub_core::codec::{CanonicalBody, CanonicalWireError};

/// One bounded inspection page; selecting rows grants neither a retry lease nor an ACK.
pub struct QuarantineDuePage {
    /// Understood due rows, at most 64 and one MiB of complete values.
    pub rows: Vec<ClientQuarantineRow>,
    /// Damaged, misbound or future entries withheld without failing the pass.
    pub issues: Vec<QuarantineScanIssue>,
    /// All inspected rows including failures, at most 64.
    pub scanned: usize,
    /// Exclusive bounded continuation when more local rows remain.
    pub next: Option<QuarantineCursor>,
}
impl MailboxRepository<'_> {
    /// Inspects one finite account page without mutating backoff or format claims.
    pub fn quarantine_due_page(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<&QuarantineCursor>,
        limit: usize,
    ) -> MailboxResult<QuarantineDuePage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("quarantine page limit"));
        }
        if let Some(after) = after {
            after.0.validate(account.as_bytes(), 80, 43)?;
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_QUARANTINE)?;
        let end = storage::prefix_end(account.as_bytes());
        let start = after.map_or(account.as_bytes().as_slice(), |c| c.0.key());
        let mut page = QuarantineDuePage {
            rows: Vec::new(),
            issues: Vec::new(),
            scanned: 0,
            next: None,
        };
        let mut bytes = 0_usize;
        let mut last = None;
        for item in table.range(start..end.as_slice())? {
            let (stored_key, raw) = item?;
            if after.is_some_and(|c| !c.0.includes(stored_key.value())) {
                continue;
            }
            if page.scanned == 64 || page.rows.len() == limit {
                page.next = last;
                break;
            }
            if stored_key.value().len() != 80
                || raw.value().len() > ClientQuarantineRow::MAX_BODY_BYTES
            {
                page.scanned += 1;
                page.issues.push(QuarantineScanIssue::TooLarge);
                last =
                    MailboxScanCursor::after(stored_key.value(), 32, 80, 43).map(QuarantineCursor);
                if last.is_none() {
                    break;
                }
                continue;
            }
            if bytes.saturating_add(raw.value().len()) > 1024 * 1024 {
                page.next = last;
                break;
            }
            bytes += raw.value().len();
            page.scanned += 1;
            last = MailboxScanCursor::after(stored_key.value(), 32, 80, 43).map(QuarantineCursor);
            let row = match decode_canonical_body::<ClientQuarantineRow>(raw.value()) {
                Ok(row) => row,
                Err(CanonicalWireError::Unknown(_)) => {
                    page.issues.push(QuarantineScanIssue::Unsupported);
                    continue;
                }
                Err(_) => {
                    page.issues.push(QuarantineScanIssue::Invalid);
                    continue;
                }
            };
            let header = match row.copy.decode().and_then(|c| c.header.decode()) {
                Ok(header) => header,
                Err(CanonicalWireError::Unknown(_)) => {
                    page.issues.push(QuarantineScanIssue::Unsupported);
                    continue;
                }
                Err(_) => {
                    page.issues.push(QuarantineScanIssue::Invalid);
                    continue;
                }
            };
            if row.account != account
                || key(account, row.store, header.copy_id).as_slice() != stored_key.value()
            {
                page.issues.push(QuarantineScanIssue::Invalid);
                continue;
            }
            if now_ms < header.not_after
                && row.next_retry_ms <= now_ms
                && (row.state == QuarantineState::PENDING_KEYS
                    || row.state == QuarantineState::NOT_DUE
                    || row.format_level < hub_core::FORMAT_LEVEL)
            {
                page.rows.push(row);
            }
        }
        Ok(page)
    }
}
