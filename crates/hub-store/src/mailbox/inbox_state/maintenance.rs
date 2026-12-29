//! Original transport horizons bound disposable receive metadata and catch-up hints.

use super::super::{MailboxError, MailboxRepository, MailboxResult, MailboxScanCursor, schema};
use super::{ReceiveScanIssue, ack_key, ack_scan, storage};
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        storage_types::client_receive::{ClientAckRow, ClientHeldIdentity},
    },
};
use redb::ReadableTable;

/// Disposable traversal position; restarting from zero never removes unexpired evidence.
#[derive(Clone, Default)]
pub struct ReceiveCleanupCursor {
    phase: u8,
    after: Option<MailboxScanCursor>,
}
/// One bounded receive cleanup result.
pub struct ReceiveCleanupPage {
    /// Rows inspected, at most 64 including retained future rows.
    pub scanned: usize,
    /// Expired metadata rows removed, never message/history records.
    pub removed: usize,
    /// Next disposable position; None completes the current two-table sweep.
    pub next: Option<ReceiveCleanupCursor>,
    /// Unusable local rows retained without preventing later cleanup.
    pub issues: Vec<ReceiveScanIssue>,
}

impl MailboxRepository<'_> {
    /// Clears disposable ACK/held metadata only after the original deadline plus
    /// skew. Catch-up hints share that finite horizon; the independent history
    /// frontiers remain responsible for synchronization after these hints retire.
    pub fn cleanup_receive(
        &self,
        account: AccountId,
        now_ms: u64,
        cursor: ReceiveCleanupCursor,
    ) -> MailboxResult<ReceiveCleanupPage> {
        if cursor.phase > 1 {
            return Err(MailboxError::InvalidInput("receive cleanup cursor"));
        }
        let maximum = if cursor.phase == 0 { 80 } else { 64 };
        let scope = 40 + cursor.phase;
        if let Some(after) = &cursor.after {
            after.validate(account.as_bytes(), maximum, scope)?;
        }
        let write = crate::durable_write(&self.store.database())?;
        let definition = if cursor.phase == 0 {
            schema::MAILBOX_RECEIVE_ACKS
        } else {
            schema::MAILBOX_RECEIVE_IDENTITIES
        };
        let mut table = write.open_table(definition)?;
        let end = storage::prefix_end(account.as_bytes());
        let start = cursor
            .after
            .as_ref()
            .map_or(account.as_bytes().as_slice(), MailboxScanCursor::key);
        let bound = if cursor.phase == 0 {
            ClientAckRow::MAX_BODY_BYTES
        } else {
            ClientHeldIdentity::MAX_BODY_BYTES
        };
        let mut records = Vec::new();
        let mut scanned = 0;
        let mut more = false;
        let mut last = None;
        let mut issues = Vec::new();
        for item in table.range(start..end.as_slice())? {
            let (key, value) = item?;
            if cursor
                .after
                .as_ref()
                .is_some_and(|after| !after.includes(key.value()))
            {
                continue;
            }
            if scanned == 64 {
                more = true;
                break;
            }
            scanned += 1;
            last = MailboxScanCursor::after(key.value(), 32, maximum, scope);
            if key.value().len() != maximum {
                issues.push(ReceiveScanIssue::Misbound);
            } else if value.value().len() > bound {
                issues.push(ReceiveScanIssue::TooLarge);
            } else {
                records.push((key.value().to_vec(), value.value().to_vec()));
            }
            if last.is_none() {
                break;
            }
        }
        let mut removed = 0;
        for (key, bytes) in records {
            let deadline = if cursor.phase == 0 {
                let row = match decode_canonical_body::<ClientAckRow>(&bytes) {
                    Ok(row) => row,
                    Err(error) => {
                        issues.push(ack_scan::issue(error.into())?);
                        continue;
                    }
                };
                if row.account != account || ack_key(account, row.store, row.copy_id) != key {
                    issues.push(ReceiveScanIssue::Misbound);
                    continue;
                }
                row.not_after
            } else {
                let row = match decode_canonical_body::<ClientHeldIdentity>(&bytes) {
                    Ok(row) => row,
                    Err(error) => {
                        issues.push(ack_scan::issue(error.into())?);
                        continue;
                    }
                };
                if row.account != account
                    || super::held_key(
                        account,
                        &super::identity(
                            row.account,
                            row.peer,
                            row.logical_id,
                            row.revision,
                            row.kind,
                        ),
                    ) != key
                {
                    issues.push(ReceiveScanIssue::Misbound);
                    continue;
                }
                match super::super::parked::holds_identity_in_write(&write, &row) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => {
                        issues.push(ack_scan::issue(error)?);
                        continue;
                    }
                }
                // Only an identity charged to its peer's share gives a place back there; an
                // own-history identity with the same peer was charged to the device pool alone.
                if row.ext.peer_share == Some(true)
                    && now_ms
                        > row
                            .not_after
                            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
                {
                    storage::release_peer_share(
                        &write,
                        row.account,
                        row.peer,
                        key.len(),
                        bytes.len(),
                    )?;
                }
                row.not_after
            };
            if now_ms <= deadline.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS) {
                continue;
            }
            if cursor.phase == 0 {
                ack_scan::remove_due(&write, &key, &mut issues)?;
            }
            ack_scan::release_receive(&write, key.len(), bytes.len(), &mut issues)?;
            table.remove(key.as_slice())?;
            removed += 1;
        }
        drop(table);
        if removed > 0 {
            crate::db::note_durable_commit();
            write.commit()?;
        }
        let next = if more {
            Some(ReceiveCleanupCursor {
                phase: cursor.phase,
                after: last,
            })
        } else if cursor.phase == 0 {
            Some(ReceiveCleanupCursor {
                phase: 1,
                after: None,
            })
        } else {
            None
        };
        Ok(ReceiveCleanupPage {
            scanned,
            removed,
            next,
            issues,
        })
    }

    /// Called after independently authorized sibling history has resolved these
    /// gaps; acknowledgement alone never settles catch-up.
    pub fn settle_receive_catchup(
        &self,
        account: AccountId,
        store: StoreId,
        ids: &[CopyId],
    ) -> MailboxResult<()> {
        if ids.len() > 64 {
            return Err(MailboxError::InvalidInput("catch-up batch bound"));
        }
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        let mut table = write.open_table(schema::MAILBOX_RECEIVE_ACKS)?;
        let mut changed = false;
        for id in ids {
            let key = ack_key(account, store, *id);
            let previous = table
                .get(key.as_slice())?
                .map(|row| row.value().to_vec())
                .ok_or(MailboxError::NotFound)?;
            let mut row: ClientAckRow = decode_canonical_body(&previous)?;
            if row.account != account || row.store != store || row.copy_id != *id {
                return Err(MailboxError::Integrity("catch-up ownership"));
            }
            if !row.catchup_pending {
                continue;
            }
            row.catchup_pending = false;
            let bytes = encode_canonical_body(&row)?;
            storage::charge(
                &write,
                storage::RECEIVE,
                key.len(),
                Some(previous.len()),
                Some(bytes.len()),
            )?;
            table.insert(key.as_slice(), bytes.as_slice())?;
            changed = true;
        }
        drop(table);
        if changed {
            crate::db::note_durable_commit();
            write.commit()?;
        }
        Ok(())
    }
}
