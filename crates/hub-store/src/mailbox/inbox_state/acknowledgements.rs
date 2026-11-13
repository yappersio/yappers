//! Per-copy ACK work is created only after verified addressing and durable effects.

use super::super::{MailboxError, MailboxRepository, MailboxResult, schema};
use super::{ack_key, held_key, storage};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        inbox::{AckDisposition, AckEntry},
        storage_types::client_receive::{ClientAckRow, ClientHeldIdentity, ReceiveAckState},
    },
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

impl MailboxRepository<'_> {
    /// Returns only a disposition proved by an earlier authenticated durable receive.
    /// A Stored answer requires its held-identity row; raw outer headers never suffice.
    pub fn held_disposition(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<Option<AckDisposition>> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_RECEIVE_ACKS)?;
        let row = table
            .get(ack_key(account, store, id).as_slice())?
            .map(|row| decode_canonical_body::<ClientAckRow>(row.value()))
            .transpose()?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.account != account || row.store != store || row.copy_id != id {
            return Err(MailboxError::Integrity("ACK row ownership"));
        }
        require_holding_in_read(&read, &row)?;
        Ok(Some(row.disposition))
    }
    /// Requeues an exact known copy after a repeated Pending response; no history replay.
    pub fn queue_known_ack(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<()> {
        let write = crate::durable_write(&self.store.database())?;
        let key = ack_key(account, store, id);
        let mut table = write.open_table(schema::MAILBOX_RECEIVE_ACKS)?;
        let old = table
            .get(key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let mut row = decode_canonical_body::<ClientAckRow>(&old)?;
        if row.account != account || row.store != store || row.copy_id != id {
            return Err(MailboxError::Integrity("ACK row ownership"));
        }
        require_holding_in_write(&write, &row)?;
        row.state = ReceiveAckState::PENDING;
        let bytes = encode_canonical_body(&row)?;
        storage::charge(
            &write,
            storage::RECEIVE,
            key.len(),
            Some(old.len()),
            Some(bytes.len()),
        )?;
        table.insert(key.as_slice(), bytes.as_slice())?;
        drop(table);
        queue_due(&write, &key)?;
        write.commit()?;
        Ok(())
    }
    /// Reads a bounded batch of independently pending store bits.
    pub fn pending_acks(
        &self,
        account: AccountId,
        store: StoreId,
        limit: usize,
    ) -> MailboxResult<Vec<CanonicalBytes<AckEntry, 99>>> {
        Ok(self.pending_ack_page(account, store, limit)?.entries)
    }
    /// Confirms only the exact submitted dispositions; an uncertain response leaves them pending.
    pub fn acknowledge_entries(
        &self,
        account: AccountId,
        store: StoreId,
        entries: &[CanonicalBytes<AckEntry, 99>],
    ) -> MailboxResult<super::AckConfirmation> {
        if entries.len() > 64 {
            return Err(MailboxError::InvalidInput("ACK batch size"));
        }
        let write = crate::durable_write(&self.store.database())?;
        let mut outcome = super::AckConfirmation {
            applied: 0,
            issues: Vec::new(),
        };
        for entry in entries {
            let entry = match entry.decode() {
                Ok(entry) => entry,
                Err(error) => {
                    outcome.issues.push(super::ack_scan::issue(error.into())?);
                    continue;
                }
            };
            let key = ack_key(account, store, entry.copy_id);
            let mut row = match super::ack_scan::load(&write, account, store, entry.copy_id) {
                Ok(Some(row)) => row,
                Ok(None) => {
                    outcome.issues.push(super::ReceiveScanIssue::Orphan);
                    super::ack_scan::remove_due(&write, &key, &mut outcome.issues)?;
                    continue;
                }
                Err(error) => {
                    outcome.issues.push(super::ack_scan::issue(error)?);
                    super::ack_scan::remove_due(&write, &key, &mut outcome.issues)?;
                    continue;
                }
            };
            if row.disposition != entry.disposition {
                outcome.issues.push(super::ReceiveScanIssue::Misbound);
                continue;
            }
            let old_len = encode_canonical_body(&row)?.len();
            // MC-2: a confirmed REJECTED or NOT_ADDRESSED ACK leaves the store's listing and
            // has no message behind it, so its row holds nothing more unless sibling catch-up
            // still waits on it. A STORED row stays until its deadline: it answers a relisted
            // copy without another GET.
            if row.disposition != AckDisposition::STORED && !row.catchup_pending {
                storage::charge(&write, storage::RECEIVE, key.len(), Some(old_len), None)?;
                // A2: a store listing the copy again is answered from a tombstone, no GET.
                super::skips::tombstone(
                    &write,
                    account,
                    store,
                    row.copy_id,
                    row.disposition,
                    row.identity,
                    row.not_after,
                )?;
                write
                    .open_table(schema::MAILBOX_RECEIVE_ACKS)?
                    .remove(key.as_slice())?;
                super::ack_scan::remove_due(&write, &key, &mut outcome.issues)?;
                outcome.applied += 1;
                continue;
            }
            row.state = ReceiveAckState::ACKED;
            let bytes = encode_canonical_body(&row)?;
            if bytes.len() != old_len {
                storage::charge(
                    &write,
                    storage::RECEIVE,
                    key.len(),
                    Some(old_len),
                    Some(bytes.len()),
                )?;
            }
            write
                .open_table(schema::MAILBOX_RECEIVE_ACKS)?
                .insert(key.as_slice(), bytes.as_slice())?;
            super::ack_scan::remove_due(&write, &key, &mut outcome.issues)?;
            outcome.applied += 1;
        }
        write.commit()?;
        Ok(outcome)
    }
}

pub(crate) fn persist_ack(tx: &WriteTransaction, row: &ClientAckRow) -> MailboxResult<()> {
    let key = ack_key(row.account, row.store, row.copy_id);
    let mut table = tx.open_table(schema::MAILBOX_RECEIVE_ACKS)?;
    let previous = table
        .get(key.as_slice())?
        .map(|raw| decode_canonical_body::<ClientAckRow>(raw.value()))
        .transpose()?;
    if let Some(mut old) = previous {
        if old.account != row.account
            || old.store != row.store
            || old.copy_id != row.copy_id
            || old.identity != row.identity
            || old.disposition != row.disposition
            || !compatible_deadline(tx, &old, row.not_after)?
        {
            return Err(MailboxError::ImmutableConflict);
        }
        if row.state == ReceiveAckState::PENDING {
            old.state = ReceiveAckState::PENDING;
            table.insert(key.as_slice(), encode_canonical_body(&old)?.as_slice())?;
            drop(table);
            queue_due(tx, &key)?;
        }
        return Ok(());
    }
    let bytes = encode_canonical_body(row)?;
    storage::charge(tx, storage::RECEIVE, key.len(), None, Some(bytes.len()))?;
    table.insert(key.as_slice(), bytes.as_slice())?;
    drop(table);
    if row.state == ReceiveAckState::PENDING {
        queue_due(tx, &key)?;
    }
    Ok(())
}
pub(super) fn queue_due(tx: &WriteTransaction, key: &[u8]) -> MailboxResult<bool> {
    let mut due = tx.open_table(schema::MAILBOX_RECEIVE_ACK_DUE)?;
    if due.get(key)?.is_none() {
        match storage::charge(tx, storage::RECEIVE, key.len(), None, Some(0)) {
            Ok(()) => {}
            Err(super::super::MailboxError::Capacity(_)) => return Ok(false),
            Err(error) => return Err(error),
        }
        due.insert(key, &[][..])?;
    }
    Ok(true)
}

fn validate_held(row: &ClientAckRow, held: &ClientHeldIdentity) -> MailboxResult<()> {
    if held.account != row.account
        || held.not_after != row.not_after && held.ext.live_received != Some(true)
        || super::identity(
            held.account,
            held.peer,
            held.logical_id,
            held.revision,
            held.kind,
        ) != row.identity
    {
        return Err(MailboxError::Integrity("held identity mismatch"));
    }
    Ok(())
}
pub(super) fn compatible_deadline(
    tx: &WriteTransaction,
    row: &ClientAckRow,
    not_after: u64,
) -> MailboxResult<bool> {
    if row.not_after == not_after {
        return Ok(true);
    }
    if row.disposition != AckDisposition::STORED {
        return Ok(false);
    }
    let held = tx
        .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
        .get(held_key(row.account, &row.identity).as_slice())?
        .map(|raw| decode_canonical_body::<ClientHeldIdentity>(raw.value()))
        .transpose()?;
    match held {
        Some(held) if held.ext.live_received == Some(true) => {
            validate_held(row, &held)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}
fn require_holding_in_read(tx: &redb::ReadTransaction, row: &ClientAckRow) -> MailboxResult<()> {
    if row.disposition != AckDisposition::STORED {
        return Ok(());
    }
    let held = tx
        .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
        .get(held_key(row.account, &row.identity).as_slice())?
        .map(|raw| decode_canonical_body::<ClientHeldIdentity>(raw.value()))
        .transpose()?;
    if let Some(held) = held {
        return validate_held(row, &held);
    }
    if !super::super::requests::held_control_in_read(
        tx,
        row.account,
        row.store,
        row.copy_id,
        row.identity,
    )? {
        return Err(MailboxError::Integrity("ACK lacks held identity"));
    }
    Ok(())
}
pub(super) fn require_holding_in_write(
    tx: &WriteTransaction,
    row: &ClientAckRow,
) -> MailboxResult<()> {
    if row.disposition != AckDisposition::STORED {
        return Ok(());
    }
    let held = tx
        .open_table(schema::MAILBOX_RECEIVE_IDENTITIES)?
        .get(held_key(row.account, &row.identity).as_slice())?
        .map(|raw| decode_canonical_body::<ClientHeldIdentity>(raw.value()))
        .transpose()?;
    if let Some(held) = held {
        return validate_held(row, &held);
    }
    if !super::super::requests::held_control_in_write(
        tx,
        row.account,
        row.store,
        row.copy_id,
        row.identity,
    )? {
        return Err(MailboxError::Integrity("ACK lacks held identity"));
    }
    Ok(())
}
