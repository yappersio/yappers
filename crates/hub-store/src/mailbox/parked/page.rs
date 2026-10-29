//! Bounded account/category scans keep independent replay cursors.

use super::super::MailboxScanCursor;
use super::*;
use redb::ReadableDatabase;

const CURSOR_SCOPE: u8 = 1;
const KEY_BYTES: usize = 73;

/// An unusable row remains intact while independent later content can still replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParkedMailboxIssue {
    /// Future semantics are retained without granting a replay effect.
    Unsupported,
    /// A future envelope cannot be represented as a returned row; its exact bytes stay stored.
    UnsupportedOpaque,
    /// Malformed key/value or inconsistent account/peer binding requires scoped repair.
    Invalid,
    /// An oversized stored value was skipped by length without allocating its body.
    TooLarge,
}

/// One bounded category scan; the cursor includes rows belonging to other accounts.
pub struct ParkedMailboxPage {
    /// Exact current or safely unsupported mailbox rows belonging to this account.
    pub rows: Vec<ParkedMailbox>,
    /// At most one issue per inspected row; bytes are retained in their existing table.
    pub issues: Vec<ParkedMailboxIssue>,
    /// Last inspected fixed house key, including skipped current-level rows.
    pub next: Option<MailboxScanCursor>,
    /// More rows remain after this page or its byte allowance.
    pub more: bool,
    /// Actual index rows inspected, at most 64.
    pub scanned: usize,
    /// Complete encoded key/value bytes admitted to decoding, at most one MiB.
    pub bytes: usize,
}

impl MailboxRepository<'_> {
    /// Scans at most 64 rows and one MiB for a higher-format replay opportunity.
    /// Current-level rows and other accounts advance the cursor without effects.
    pub fn parked_mailbox_page(
        &self,
        account: AccountId,
        before_format: u32,
        after: Option<&MailboxScanCursor>,
        limit: usize,
    ) -> MailboxResult<ParkedMailboxPage> {
        let category = crate::ParkedUnknownCategory::MailboxContent.code();
        if !(1..=MAX_PARKED_MAILBOX_ROWS).contains(&limit) {
            return Err(MailboxError::InvalidInput("parked mailbox page bound"));
        }
        if let Some(after) = after {
            after.validate(&[category], KEY_BYTES, CURSOR_SCOPE)?;
        }
        let database = self.store.database();
        let generation = database.generation();
        let read = database.begin_read()?;
        let table = read.open_table(crate::schema::PARKED_UNKNOWN)?;
        let start = [category];
        let end = [category
            .checked_add(1)
            .ok_or(MailboxError::Integrity("parked category"))?];
        let mut page = ParkedMailboxPage {
            rows: Vec::new(),
            issues: Vec::new(),
            next: None,
            more: false,
            scanned: 0,
            bytes: 0,
        };
        for entry in
            table.range(after.map_or(start.as_slice(), MailboxScanCursor::key)..end.as_slice())?
        {
            let (key, value) = entry?;
            if after.is_some_and(|after| !after.includes(key.value())) {
                continue;
            }
            if page.scanned == limit {
                page.more = true;
                break;
            }
            let charge = key
                .value()
                .len()
                .checked_add(value.value().len())
                .ok_or(MailboxError::Integrity("parked page size"))?;
            if charge <= MAX_PARKED_MAILBOX_BYTES
                && page
                    .bytes
                    .checked_add(charge)
                    .is_none_or(|bytes| bytes > MAX_PARKED_MAILBOX_BYTES)
            {
                page.more = true;
                break;
            }
            page.scanned += 1;
            page.next = MailboxScanCursor::after(key.value(), 1, KEY_BYTES, CURSOR_SCOPE);
            let exhausted = page.next.is_none();
            if key.value().len() > KEY_BYTES {
                page.issues.push(ParkedMailboxIssue::Invalid);
                page.more = !exhausted;
                break;
            }
            if charge > MAX_PARKED_MAILBOX_BYTES {
                page.issues.push(ParkedMailboxIssue::TooLarge);
                if exhausted {
                    break;
                }
                continue;
            }
            page.bytes += charge;
            let key = match crate::ParkedUnknownKey::decode(key.value()) {
                Ok(key) => key,
                Err(_) => {
                    page.issues.push(ParkedMailboxIssue::Invalid);
                    if exhausted {
                        break;
                    }
                    continue;
                }
            };
            let Some((format_level, bytes)) = crate::parked_unknown::decode_value(value.value())
            else {
                page.issues.push(ParkedMailboxIssue::Invalid);
                continue;
            };
            if format_level >= before_format {
                continue;
            }
            let (body, unknown) =
                match decode_canonical_body_preserving_unknown::<ClientParkedMailbox>(&bytes) {
                    Ok(value) => value,
                    Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                        page.issues.push(ParkedMailboxIssue::UnsupportedOpaque);
                        continue;
                    }
                    Err(_) => {
                        page.issues.push(ParkedMailboxIssue::Invalid);
                        continue;
                    }
                };
            if body.peer != key.peer {
                page.issues.push(ParkedMailboxIssue::Invalid);
                continue;
            }
            if body.account != account {
                continue;
            }
            if unknown.is_some() {
                page.issues.push(ParkedMailboxIssue::Unsupported);
            }
            page.rows.push(ParkedMailbox {
                original: crate::ParkedUnknown {
                    key,
                    format_level,
                    bytes,
                },
                body,
                unknown,
                generation,
            });
        }
        Ok(page)
    }
}
