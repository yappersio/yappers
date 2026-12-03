//! Shared bounded receipt scans preserve unusable rows and advance safely through corrupt keys.

use super::super::MailboxScanCursor;
use super::*;

/// One receipt row is withheld without suppressing independent later work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptScanIssue {
    /// Future critical metadata remains exact and grants no effects.
    Unsupported,
    /// Malformed or misbound bytes remain available for scoped repair.
    Invalid,
    /// A value exceeded the byte allowance and was skipped without copying its body.
    TooLarge,
}
/// Maximum entries inspected in one receipt opportunity or maintenance page.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_RECEIPT_SCAN_ROWS: usize = 64;
/// Maximum encoded keys and values admitted to one receipt scan.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_RECEIPT_SCAN_BYTES: usize = 1024 * 1024;

pub(super) enum Kind {
    Intents,
    Evidence,
}
impl Kind {
    fn properties(&self) -> (usize, u8) {
        match self {
            Self::Intents => (122, 4),
            Self::Evidence => (48, 5),
        }
    }
}
pub(super) struct Page {
    pub(super) rows: Vec<crate::OwnedRow>,
    pub(super) after: Option<MailboxScanCursor>,
    pub(super) scanned: usize,
    pub(super) bytes: usize,
    pub(super) issues: Vec<ReceiptScanIssue>,
}
pub(super) fn read(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    after: Option<&MailboxScanCursor>,
    limit: usize,
    kind: Kind,
) -> MailboxResult<Page> {
    let (maximum, scope) = kind.properties();
    if !(1..=MAX_RECEIPT_SCAN_ROWS).contains(&limit) {
        return Err(MailboxError::InvalidInput("receipt scan bound"));
    }
    if let Some(after) = after {
        after.validate(account.as_bytes(), maximum, scope)?;
    }
    let end = storage::prefix_end(account.as_bytes());
    let mut page = Page {
        rows: Vec::new(),
        after: None,
        scanned: 0,
        bytes: 0,
        issues: Vec::new(),
    };
    let mut more = false;
    for item in table.range(
        after.map_or(account.as_bytes().as_slice(), MailboxScanCursor::key)..end.as_slice(),
    )? {
        let (key, value) = item?;
        if after.is_some_and(|after| !after.includes(key.value())) {
            continue;
        }
        if page.scanned == limit {
            more = true;
            break;
        }
        let charge = key.value().len().saturating_add(value.value().len());
        if charge <= MAX_RECEIPT_SCAN_BYTES
            && page.bytes.saturating_add(charge) > MAX_RECEIPT_SCAN_BYTES
        {
            more = true;
            break;
        }
        page.scanned += 1;
        page.after = MailboxScanCursor::after(key.value(), 32, maximum, scope);
        if key.value().len() > maximum {
            page.issues.push(ReceiptScanIssue::Invalid);
            more = page.after.is_some();
            break;
        }
        if charge > MAX_RECEIPT_SCAN_BYTES {
            page.issues.push(ReceiptScanIssue::TooLarge);
            continue;
        }
        page.bytes += charge;
        if key.value().len() != maximum {
            page.issues.push(ReceiptScanIssue::Invalid);
            continue;
        }
        page.rows
            .push((key.value().to_vec(), value.value().to_vec()));
    }
    if !more {
        page.after = None;
    }
    Ok(page)
}

pub(super) fn decode<T: hub_core::codec::CanonicalBody>(
    bytes: &[u8],
    issues: &mut Vec<ReceiptScanIssue>,
) -> Option<T> {
    match decode_canonical_body(bytes) {
        Ok(value) => Some(value),
        Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
            issues.push(ReceiptScanIssue::Unsupported);
            None
        }
        Err(_) => {
            issues.push(ReceiptScanIssue::Invalid);
            None
        }
    }
}
