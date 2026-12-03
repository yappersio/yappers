//! Missing-key/authority custody is bounded separately from authenticated parked content.

mod bounds;
mod claims;
mod cleanup;
mod due;
pub use bounds::{MAX_QUARANTINE_PER_GRANT, MAX_QUARANTINE_PER_PEER};
pub(crate) use bounds::{charge_control, charge_fetch, own_quarantine_scope};
pub use cleanup::{EvidenceCleanupCursor, EvidenceCleanupPage, EvidencePool};
pub use due::QuarantineDuePage;
#[cfg(test)]
mod tests;
pub use claims::{QuarantineCursor, QuarantineRetryPage, QuarantineScanIssue, QuarantineTrigger};

use super::{MailboxError, MailboxRepository, MailboxResult, inbox_state::storage, schema};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        copy::Copy,
        ids::{CopyId, StoreId},
        storage_types::client_receive::{ClientQuarantineRow, QuarantineState},
    },
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

/// Contact quarantine charge boundary; stranger controls and fetch evidence have separate pools.
#[cfg(test)]
pub(crate) fn charge_quarantine_in_write(
    tx: &WriteTransaction,
    key_bytes: usize,
    old: Option<usize>,
    new: Option<usize>,
) -> MailboxResult<()> {
    storage::charge(tx, storage::QUARANTINE, key_bytes, old, new)
}

impl MailboxRepository<'_> {
    /// Retains exact encrypted bytes without granting a positive holder ACK.
    /// Exact retries preserve the first observation; changed bytes under an ID fail.
    pub fn quarantine_copy(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        state: QuarantineState,
        now_ms: u64,
    ) -> MailboxResult<()> {
        self.put_quarantine(account, store, copy, state, now_ms, None, false)
    }
    /// Retains an authenticated copy whose content can never be read as
    /// integrity-blocked evidence and queues its REJECTED ACK in the same write,
    /// so the store stops listing it and its body is not fetched again.
    pub fn block_received_copy(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        now_ms: u64,
    ) -> MailboxResult<()> {
        let state = QuarantineState::INTEGRITY_BLOCKED;
        self.put_quarantine(account, store, copy, state, now_ms, None, true)
    }
    /// Holds exact encrypted bytes whose content is dated past this device's clock skew until
    /// `due_at_ms`, when a due retry admits it, under the custody quotas every quarantined copy
    /// counts against. A copy that cannot come due before its deadline is rejected at once.
    pub fn hold_copy_until_due(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        due_at_ms: u64,
        now_ms: u64,
    ) -> MailboxResult<()> {
        if due_at_ms >= copy.decode()?.header.decode()?.not_after {
            return self.reject_received_copy(account, store, copy);
        }
        let state = QuarantineState::NOT_DUE;
        self.put_quarantine(account, store, copy, state, now_ms, Some(due_at_ms), false)
    }
    #[allow(clippy::too_many_arguments)]
    fn put_quarantine(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
        state: QuarantineState,
        now_ms: u64,
        due_at_ms: Option<u64>,
        reject: bool,
    ) -> MailboxResult<()> {
        let header = copy.decode()?.header.decode()?;
        let id = header.copy_id;
        let peer = match self.receive_key_candidates(account, store, header.grant_id, header.epoch)
        {
            Ok(keys) => keys.first().map(|key| key.peer()),
            Err(error @ MailboxError::Store(_)) => return Err(error),
            Err(_) => None,
        };
        let key = key(account, store, id);
        let write = crate::durable_write(&self.store.database())?;
        let mut table = write.open_table(schema::MAILBOX_QUARANTINE)?;
        let old = table.get(key.as_slice())?.map(|row| row.value().to_vec());
        let previous = old
            .as_deref()
            .map(decode_canonical_body::<ClientQuarantineRow>)
            .transpose()?;
        if let Some(previous) = &previous
            && previous.copy.as_bytes() != copy.as_bytes()
        {
            return Err(MailboxError::ImmutableConflict);
        }
        let mut row = ClientQuarantineRow {
            account,
            store,
            copy: copy.clone(),
            created_at_ms: previous.as_ref().map_or(now_ms, |r| r.created_at_ms),
            next_retry_ms: now_ms.saturating_add(30_000),
            state,
            format_level: hub_core::FORMAT_LEVEL,
            ext: previous
                .as_ref()
                .map_or_else(Default::default, |row| row.ext.clone()),
        };
        if previous.is_none() {
            row.ext.peer = peer;
            row.ext.pool_kind = Some(state.code());
            row.ext.attempts = Some(0);
        }
        if let Some(previous) = &previous {
            row.next_retry_ms = previous.next_retry_ms;
        }
        // A copy refused again once due keeps the claim's backoff.
        if let Some(due_at_ms) = due_at_ms.filter(|due| *due > now_ms) {
            row.next_retry_ms = due_at_ms;
        }
        let encoded = encode_canonical_body(&row)?;
        let charged = bounds::charge_row(
            &write,
            &row,
            key.len(),
            old.as_ref().map(Vec::len),
            Some(encoded.len()),
        );
        // MC-5: a peer that fills its own share has its copy refused; a pool it shares with
        // other friends that is full leaves the copy at the store for a later fetch, so no
        // friend's copy is refused for another's flood.
        if let Err(MailboxError::Capacity(_)) = &charged
            && peer.is_some()
        {
            let own = bounds::own_scope_full(
                &write,
                &row,
                key.len(),
                old.as_ref().map(Vec::len),
                Some(encoded.len()),
            )?;
            // CLK-A18: a not-due copy past a full share waits at the store while it can still be
            // delivered; one due beyond the longest lifetime a store gives a copy cannot be, and
            // is refused now (one due past its own deadline was refused before this).
            let waits = state == QuarantineState::NOT_DUE
                && due_at_ms.is_some_and(|due| {
                    due <= now_ms.saturating_add(hub_core::mailbox::provisioning::MAX_RETENTION_MS)
                });
            if own.is_some() && !waits {
                drop(table);
                super::inbox_state::reject_copy_in_write(&write, account, store, copy)?;
                write.commit()?;
                return Ok(());
            }
            // B1/MB-1: the shared scope that refused the copy is stored with the deferral, so
            // a relisted copy is fetched again only when that exact scope has room. CLK-A18: a
            // copy only dated ahead of this device's clock is no flood of its sender's: a full
            // own share defers it the same way, so a clock behind loses no edit for good.
            let deferred = match own {
                Some(scope) => Some(scope),
                None => bounds::shared_scope_full(
                    &write,
                    &row,
                    key.len(),
                    old.as_ref().map(Vec::len),
                    Some(encoded.len()),
                )?,
            };
            if let Some(scope) = deferred {
                let need = u64::try_from(
                    key.len()
                        .checked_add(encoded.len())
                        .ok_or(MailboxError::Integrity("deferred copy bytes"))?,
                )
                .map_err(|_| MailboxError::Integrity("deferred copy bytes"))?;
                drop(table);
                super::inbox_state::skips::defer(&write, account, store, id, scope, 1, need)?;
                write.commit()?;
                return Err(MailboxError::Capacity(super::MailboxPool::Quarantine));
            }
        }
        charged?;
        table.insert(key.as_slice(), encoded.as_slice())?;
        drop(table);
        if reject {
            super::inbox_state::reject_copy_in_write(&write, account, store, copy)?;
        }
        write.commit()?;
        Ok(())
    }
    /// Returns at most 64 due PendingKeys or NotDue rows, or one-time newer-format retry rows.
    /// Integrity-blocked rows remain visible evidence and need explicit recovery.
    pub fn quarantine_due(
        &self,
        account: AccountId,
        now_ms: u64,
        limit: usize,
    ) -> MailboxResult<Vec<ClientQuarantineRow>> {
        Ok(self.quarantine_due_page(account, now_ms, None, limit)?.rows)
    }
    /// Removes quarantine only after an independently completed durable outcome.
    pub fn clear_quarantine(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<()> {
        let write = crate::durable_write(&self.store.database())?;
        remove_in_write(&write, account, store, id)?;
        write.commit()?;
        Ok(())
    }
}
pub(crate) fn remove_in_write(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<()> {
    let key = key(account, store, id);
    let mut table = tx.open_table(schema::MAILBOX_QUARANTINE)?;
    let old = table.get(key.as_slice())?.map(|row| row.value().to_vec());
    if let Some(old) = old {
        let row: ClientQuarantineRow = decode_canonical_body(&old)?;
        bounds::charge_row(tx, &row, key.len(), Some(old.len()), None)?;
        table.remove(key.as_slice())?;
    }
    Ok(())
}
fn key(account: AccountId, store: StoreId, id: CopyId) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        store.as_bytes(),
        id.as_bytes(),
    ]
    .concat()
}

pub(crate) fn contains_in_write(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<bool> {
    Ok(tx
        .open_table(schema::MAILBOX_QUARANTINE)?
        .get(key(account, store, id).as_slice())?
        .is_some())
}

impl MailboxRepository<'_> {
    /// Claims a bounded offline retry turn before doing crypto or page retrieval.
    /// A failed/cancelled turn cannot hot-loop; newer-format attempts run once.
    /// This never runs automatically inside a phone download opportunity.
    pub fn claim_quarantine_due(
        &self,
        account: AccountId,
        now_ms: u64,
        limit: usize,
    ) -> MailboxResult<Vec<ClientQuarantineRow>> {
        Ok(self
            .claim_quarantine_page(
                account,
                now_ms,
                None,
                QuarantineTrigger::Due,
                limit,
                1024 * 1024,
            )?
            .rows)
    }
}

/// Advances a retained fixture's local schedule without changing its ciphertext or observation.
#[cfg(any(test, feature = "test-support"))]
pub fn make_quarantine_due(
    store: &crate::Store,
    account: AccountId,
    source: StoreId,
    copy: CopyId,
    now: u64,
) -> MailboxResult<()> {
    let tx = crate::durable_write(&store.database())?;
    let key = key(account, source, copy);
    let old = tx
        .open_table(schema::MAILBOX_QUARANTINE)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec())
        .ok_or(MailboxError::NotFound)?;
    let mut row: ClientQuarantineRow = decode_canonical_body(&old)?;
    row.next_retry_ms = now;
    let bytes = encode_canonical_body(&row)?;
    bounds::charge_row(&tx, &row, key.len(), Some(old.len()), Some(bytes.len()))?;
    tx.open_table(schema::MAILBOX_QUARANTINE)?
        .insert(key.as_slice(), bytes.as_slice())?;
    tx.commit()?;
    Ok(())
}
