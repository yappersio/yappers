//! A durable exclusive cursor keeps old/opaque rows from starving later control work.
use super::*;
use hub_core::{bounded::BoundedBytes, mailbox::storage_types::client_ticket::ClientControlCursor};
const SCAN_ROWS: usize = 64;
const SCAN_BYTES: usize = 1024 * 1024;
const RETRY_MS: u64 = 30_000;

/// A stored control could not be used; its original bytes remain intact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlClaimIssue {
    /// Future critical fields/kinds require a later house format.
    Unsupported,
    /// Malformed data or a mismatched storage identity needs scoped repair.
    Invalid,
}
/// One bounded scan can return valid work and independent damaged/unsupported row evidence.
pub struct ControlClaimPage {
    /// At most 64 due rows, with total scanned values bounded by one MiB.
    pub jobs: Vec<ClientControlJob>,
    /// Per-entry failures do not hide later known work.
    pub issues: Vec<ControlClaimIssue>,
    /// More key space remains; the next call resumes the persisted cursor.
    pub more: bool,
    /// Earliest stored retry or expiry among future staged rows in this bounded scan.
    pub retry_at_ms: Option<u64>,
}
impl MailboxRepository<'_> {
    /// Claims a bounded fair offline authority turn; no network work occurs under the writer.
    pub fn claim_control_due(
        &self,
        account: AccountId,
        now_ms: u64,
        limit: usize,
    ) -> MailboxResult<ControlClaimPage> {
        if !(1..=SCAN_ROWS).contains(&limit) {
            return Err(MailboxError::InvalidInput("control claim bound"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let cursor_key = [b"control-cursor/".as_slice(), account.as_bytes()].concat();
        let stored_cursor = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(cursor_key.as_slice())?
            .map(|v| v.value().to_vec());
        let mut cursor = stored_cursor
            .as_deref()
            .map(decode_canonical_body::<ClientControlCursor>)
            .transpose()?
            .unwrap_or(ClientControlCursor {
                account,
                after: None,
                inclusive: false,
                ext: Default::default(),
            });
        if cursor.account != account
            || cursor
                .after
                .as_ref()
                .is_some_and(|v| !v.as_slice().starts_with(account.as_bytes()))
        {
            return Err(MailboxError::Integrity("control scan cursor"));
        }
        let table = tx.open_table(schema::MAILBOX_CONTROL_JOBS)?;
        let start = cursor
            .after
            .as_ref()
            .map_or(account.as_bytes().as_slice(), |v| v.as_slice());
        let mut end = account.as_bytes().to_vec();
        end.extend_from_slice(&[255; 64]);
        let mut due = Vec::new();
        let mut issues = Vec::new();
        let mut seen = 0;
        let mut scanned_bytes = 0_usize;
        let mut more = false;
        let mut retry_at_ms: Option<u64> = None;
        let mut next = None;
        for entry in table.range(start..end.as_slice())? {
            let (key, bytes) = entry?;
            if !cursor.inclusive
                && cursor
                    .after
                    .as_ref()
                    .is_some_and(|v| v.as_slice() == key.value())
            {
                continue;
            }
            if seen == SCAN_ROWS
                || (seen > 0
                    && scanned_bytes
                        .checked_add(bytes.value().len())
                        .is_none_or(|n| n > SCAN_BYTES))
            {
                more = true;
                break;
            }
            seen += 1;
            scanned_bytes = scanned_bytes.saturating_add(bytes.value().len());
            next = next_cursor(key.value(), account)?;
            if next.is_none() {
                issues.push(ControlClaimIssue::Invalid);
                break;
            }
            if key.value().len() != 80 || bytes.value().len() > SCAN_BYTES {
                issues.push(ControlClaimIssue::Invalid);
                continue;
            }
            let mut row = match decode_canonical_body::<ClientControlJob>(bytes.value()) {
                Ok(row) => row,
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                    issues.push(ControlClaimIssue::Unsupported);
                    continue;
                }
                Err(_) => {
                    issues.push(ControlClaimIssue::Invalid);
                    continue;
                }
            };
            if row.account != account
                || control_key(row.account, row.store, row.copy_id).as_slice() != key.value()
            {
                issues.push(ControlClaimIssue::Invalid);
                continue;
            }
            if row.state == ClientControlState::STAGED
                && row.retry_at_ms > now_ms
                && row.not_after > now_ms
            {
                let at = row.retry_at_ms.min(row.not_after);
                retry_at_ms = Some(retry_at_ms.map_or(at, |old| old.min(at)));
            }
            let expired = row.not_after <= now_ms
                && matches!(
                    row.state,
                    ClientControlState::STAGED | ClientControlState::UNSUPPORTED
                );
            if expired
                || (row.state == ClientControlState::STAGED && row.retry_at_ms <= now_ms)
                || (row.state == ClientControlState::UNSUPPORTED
                    && row.format_level < hub_core::FORMAT_LEVEL)
            {
                let retry = match super::super::acquisition::snapshot_retry_at(
                    &tx, account, row.peer, now_ms,
                ) {
                    Ok(retry) => retry,
                    // An opaque peer budget must not hide other peers' due controls.
                    Err(
                        MailboxError::Canonical(_)
                        | MailboxError::Unsupported(_)
                        | MailboxError::Integrity(_),
                    ) => None,
                    Err(error) => return Err(error),
                };
                row.retry_at_ms = retry.unwrap_or_else(|| now_ms.saturating_add(RETRY_MS));
                row.format_level = hub_core::FORMAT_LEVEL;
                if expired {
                    row.state = ClientControlState::REJECTED;
                } else if row.state == ClientControlState::UNSUPPORTED {
                    row.state = ClientControlState::STAGED;
                }
                due.push((key.value().to_vec(), bytes.value().len(), row));
                if due.len() == limit {
                    more = true;
                    break;
                }
            }
        }
        drop(table);
        if more {
            let (after, inclusive) = next.ok_or(MailboxError::Integrity("control continuation"))?;
            cursor.after = Some(after);
            cursor.inclusive = inclusive;
        } else {
            cursor.after = None;
            cursor.inclusive = false;
        }
        let cursor_bytes = encode_canonical_body(&cursor)?;
        let default_cursor = encode_canonical_body(&ClientControlCursor {
            account,
            after: None,
            inclusive: false,
            ext: Default::default(),
        })?;
        let cursor_changed = match stored_cursor {
            Some(old) => old.as_slice() != cursor_bytes.as_slice(),
            None => cursor_bytes.as_slice() != default_cursor.as_slice(),
        };
        let mut changed = cursor_changed;
        if cursor_changed {
            super::super::control::persistence::put(
                &tx,
                schema::MAILBOX_CONTROL,
                &cursor_key,
                &cursor_bytes,
            )?;
        }
        let mut jobs = Vec::new();
        for (key, old, row) in due {
            let bytes = encode_canonical_body(&row)?;
            quarantine::charge_control(&tx, &row, key.len(), Some(old), Some(bytes.len()))?;
            tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
                .insert(key.as_slice(), bytes.as_slice())?;
            changed = true;
            if row.state == ClientControlState::STAGED {
                jobs.push(row);
            }
        }
        if changed {
            crate::db::note_durable_commit();
            tx.commit()?;
        }
        Ok(ControlClaimPage {
            jobs,
            issues,
            more,
            retry_at_ms,
        })
    }
}
fn next_cursor(key: &[u8], account: AccountId) -> MailboxResult<Option<(BoundedBytes<80>, bool)>> {
    if key.len() <= 80 {
        return Ok(Some((
            BoundedBytes::new(key.to_vec())
                .map_err(|_| MailboxError::Integrity("control cursor bound"))?,
            false,
        )));
    }
    // Valid job keys are exactly 80 bytes. Skip an invalid longer-key subtree
    // without skipping the next valid 80-byte key or losing the bad evidence.
    let mut prefix = key
        .get(..80)
        .ok_or(MailboxError::Integrity("control key prefix"))?
        .to_vec();
    for index in (32..prefix.len()).rev() {
        let byte = prefix
            .get_mut(index)
            .ok_or(MailboxError::Integrity("control key position"))?;
        if *byte < 255 {
            *byte += 1;
            prefix.truncate(index + 1);
            return Ok(Some((
                BoundedBytes::new(prefix)
                    .map_err(|_| MailboxError::Integrity("control cursor bound"))?,
                true,
            )));
        }
    }
    if key.starts_with(account.as_bytes()) {
        Ok(None)
    } else {
        Err(MailboxError::Integrity("control cursor account"))
    }
}
