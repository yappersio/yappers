//! Finite durable retry claims count skipped rows and leave cancelled format work retryable.
use super::*;
use crate::mailbox::MailboxScanCursor;
use hub_core::codec::CanonicalBody;

/// Only explicit lifecycle events grant an earlier retry; no timer is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineTrigger {
    /// Foreground/reconnect opportunity honoring the existing retry time.
    Due,
    /// Durable local keys or accepted authority changed; retry PendingKeys now.
    KeysChanged,
    /// A newer interpreter was installed; only rows below FORMAT_LEVEL retry early.
    FormatChanged,
}
/// Disposable exclusive account-prefix position; restarting preserves all retained evidence.
#[derive(Clone)]
pub struct QuarantineCursor(pub(super) MailboxScanCursor);
/// Non-authorizing issue found while examining one bounded local page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineScanIssue {
    /// A local row requires future semantics and remains byte-identical.
    Unsupported,
    /// A malformed/misbound local row is retained while known siblings proceed.
    Invalid,
    /// A corrupt declared local value exceeds the entire scan allowance.
    TooLarge,
}
/// At most64 inspected rows and one MiB of complete encoded local values.
pub struct QuarantineRetryPage {
    /// Exact copies claimed for re-evaluation; custody alone grants no ACK.
    pub rows: Vec<ClientQuarantineRow>,
    /// Rows examined, including unsupported, malformed and not-due values.
    pub scanned: usize,
    /// Complete encoded values inspected before interpretation.
    pub bytes: usize,
    /// Scoped issues, at most one per scanned row.
    pub issues: Vec<QuarantineScanIssue>,
    /// Exclusive continuation when more local rows remain.
    pub next: Option<QuarantineCursor>,
    /// Another explicit opportunity can continue the bounded sweep.
    pub more: bool,
    /// Earliest retained retry found in this bounded page, in corrected milliseconds.
    pub next_retry_ms: Option<u64>,
}
impl MailboxRepository<'_> {
    /// Claims one finite local retry page. Claiming changes only retry time: the
    /// format marker advances after actual interpretation, so cancellation cannot
    /// permanently strand unprocessed future-format ciphertext.
    pub fn claim_quarantine_page(
        &self,
        account: AccountId,
        now_ms: u64,
        after: Option<&QuarantineCursor>,
        trigger: QuarantineTrigger,
        limit: usize,
        byte_limit: usize,
    ) -> MailboxResult<QuarantineRetryPage> {
        if !(1..=64).contains(&limit) || !(1..=1024 * 1024).contains(&byte_limit) {
            return Err(MailboxError::InvalidInput("quarantine retry page"));
        }
        if let Some(after) = after {
            after.0.validate(account.as_bytes(), 80, 43)?;
        }
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        let mut table = write.open_table(schema::MAILBOX_QUARANTINE)?;
        let prefix = account.as_bytes().as_slice();
        let end = storage::prefix_end(prefix);
        let start = after.map_or(prefix, |cursor| cursor.0.key());
        let mut selected = Vec::new();
        let mut scanned = 0;
        let mut bytes = 0;
        let mut last = None;
        let mut more = false;
        let mut issues = Vec::new();
        let mut next_retry_ms: Option<u64> = None;
        for item in table.range(start..end.as_slice())? {
            let (raw_key, raw) = item?;
            if after.is_some_and(|cursor| !cursor.0.includes(raw_key.value())) {
                continue;
            }
            if scanned == limit {
                more = true;
                break;
            }
            if raw_key.value().len() != 80
                || raw.value().len() > ClientQuarantineRow::MAX_BODY_BYTES
            {
                scanned += 1;
                last = MailboxScanCursor::after(raw_key.value(), 32, 80, 43).map(QuarantineCursor);
                issues.push(QuarantineScanIssue::TooLarge);
                if last.is_none() {
                    break;
                }
                continue;
            }
            if raw.value().len() > byte_limit.saturating_sub(bytes) {
                more = true;
                break;
            }
            bytes += raw.value().len();
            scanned += 1;
            last = MailboxScanCursor::after(raw_key.value(), 32, 80, 43).map(QuarantineCursor);
            let mut row = match decode_canonical_body::<ClientQuarantineRow>(raw.value()) {
                Ok(row) => row,
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                    issues.push(QuarantineScanIssue::Unsupported);
                    continue;
                }
                Err(_) => {
                    issues.push(QuarantineScanIssue::Invalid);
                    continue;
                }
            };
            let header = match row.copy.decode().and_then(|c| c.header.decode()) {
                Ok(header) => header,
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                    issues.push(QuarantineScanIssue::Unsupported);
                    continue;
                }
                Err(_) => {
                    issues.push(QuarantineScanIssue::Invalid);
                    continue;
                }
            };
            let id = header.copy_id;
            if row.account != account || key(account, row.store, id).as_slice() != raw_key.value() {
                issues.push(QuarantineScanIssue::Invalid);
                continue;
            }
            let due = row.next_retry_ms <= now_ms;
            if now_ms >= header.not_after
                && (trigger == QuarantineTrigger::Due
                    || now_ms
                        >= header
                            .not_after
                            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS))
            {
                continue;
            }
            if (row.state == QuarantineState::PENDING_KEYS
                && (due || trigger == QuarantineTrigger::KeysChanged))
                || (row.state == QuarantineState::NOT_DUE && due)
                || (row.format_level < hub_core::FORMAT_LEVEL
                    && (due || trigger == QuarantineTrigger::FormatChanged))
            {
                bounds::retry(&mut row, now_ms)?;
                next_retry_ms =
                    Some(next_retry_ms.map_or(row.next_retry_ms, |at| at.min(row.next_retry_ms)));
                selected.push((raw_key.value().to_vec(), raw.value().len(), row));
            } else if row.state == QuarantineState::PENDING_KEYS
                || row.state == QuarantineState::NOT_DUE
                || row.format_level < hub_core::FORMAT_LEVEL
            {
                next_retry_ms =
                    Some(next_retry_ms.map_or(row.next_retry_ms, |at| at.min(row.next_retry_ms)));
            }
        }
        let mut rows = Vec::with_capacity(selected.len());
        for (key, old, row) in selected {
            let encoded = encode_canonical_body(&row)?;
            if let Err(error) =
                bounds::charge_row(&write, &row, key.len(), Some(old), Some(encoded.len()))
            {
                match error {
                    error @ MailboxError::Store(_) => return Err(error),
                    _ => {
                        issues.push(QuarantineScanIssue::Invalid);
                        continue;
                    }
                }
            }
            table.insert(key.as_slice(), encoded.as_slice())?;
            rows.push(row);
        }
        drop(table);
        write.commit()?;
        Ok(QuarantineRetryPage {
            rows,
            scanned,
            bytes,
            issues,
            next: if more { last } else { None },
            more,
            next_retry_ms,
        })
    }
}
