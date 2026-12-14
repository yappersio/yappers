//! Optional outward receipt work is independent of the private inbox durability artifact.

mod batching;
mod evidence;
mod incoming;
mod maintenance;
mod queries;
mod reads;
pub(crate) use reads::note_read_in_write;
mod reduce;
mod replay;
mod scan;
mod settlement;
pub use batching::PreparedReceiptBatch;
pub use evidence::{ClaimedReceiptEvidence, ReceiptEvidencePage};
pub use incoming::{PreparedReceiptReceive, ReceiptReceiveCommit};
pub use maintenance::ReceiptCleanupPage;
pub use queries::ReceiptIntentPage;
pub use replay::PreparedReceiptReplay;
pub use scan::{MAX_RECEIPT_SCAN_BYTES, MAX_RECEIPT_SCAN_ROWS, ReceiptScanIssue};
pub(crate) use settlement::settle_batch_in_write;

use super::{MailboxError, MailboxRepository, MailboxResult, inbox_state::storage, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId},
    mailbox::storage_types::client_receive::{
        ClientReceiptIntent, ClientReceiptPreference, ReceiptIntentState,
    },
};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

/// User choice for application delivery/read signals, including live duplicates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiptPreference {
    /// Create bounded receipt work after durable acceptance.
    Enabled,
    /// Emit no live/deferred receipt or hidden positive equivalent.
    Disabled,
}

impl MailboxRepository<'_> {
    /// Checks current outward signal consent without turning future policy into permission.
    /// Unsupported policy disables emission while retaining its raw read-only row;
    /// malformed known policy and actual disk failures remain typed errors.
    pub fn receipt_emission_enabled(&self, account: AccountId) -> MailboxResult<bool> {
        emission_enabled(self.receipt_preference(account))
    }
    /// Reads the local receipt preference; the existing enabled behavior is default.
    pub fn receipt_preference(&self, account: AccountId) -> MailboxResult<ReceiptPreference> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_RECEIPT_USAGE)?;
        let value = table
            .get(preference_key(account).as_slice())?
            .map(|row| decode_canonical_body::<ClientReceiptPreference>(row.value()))
            .transpose()?;
        if value.as_ref().is_some_and(|row| row.account != account) {
            return Err(MailboxError::Integrity("receipt preference ownership"));
        }
        Ok(if value.is_none_or(|value| value.enabled) {
            ReceiptPreference::Enabled
        } else {
            ReceiptPreference::Disabled
        })
    }
    /// Atomically changes outward receipt policy. Workers recheck it before sending,
    /// so old owed/frozen batches never bypass a later disable.
    pub fn set_receipt_preference(
        &self,
        account: AccountId,
        preference: ReceiptPreference,
    ) -> MailboxResult<()> {
        let write = crate::durable_write(&self.store.database())?;
        let mut table = write.open_table(schema::MAILBOX_RECEIPT_USAGE)?;
        let previous = table
            .get(preference_key(account).as_slice())?
            .map(|row| decode_canonical_body::<ClientReceiptPreference>(row.value()))
            .transpose()?;
        if previous.as_ref().is_some_and(|row| row.account != account) {
            return Err(MailboxError::Integrity("receipt preference ownership"));
        }
        let bytes = encode_canonical_body(&ClientReceiptPreference {
            account,
            enabled: preference == ReceiptPreference::Enabled,
            ext: previous.map_or_else(Default::default, |row| row.ext),
        })?;
        table.insert(preference_key(account).as_slice(), bytes.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(())
    }
    /// Settles one bounded batch's exact obligations after its live/store outcome.
    /// False marks expiration; neither outcome creates a reciprocal receipt.
    #[cfg(test)]
    pub fn settle_receipt_intents(
        &self,
        rows: &[ClientReceiptIntent],
        batch: DeliveryId,
        committed: bool,
    ) -> MailboxResult<()> {
        if rows.len() > 64 {
            return Err(MailboxError::InvalidInput("receipt batch size"));
        }
        let write = crate::durable_write(&self.store.database())?;
        settle_in_write(&write, rows, batch, committed)?;
        write.commit()?;
        Ok(())
    }
}

fn emission_enabled(preference: MailboxResult<ReceiptPreference>) -> MailboxResult<bool> {
    match preference {
        Ok(preference) => Ok(preference == ReceiptPreference::Enabled),
        Err(
            MailboxError::Canonical(hub_core::codec::CanonicalWireError::Unknown(_))
            | MailboxError::Unsupported(_),
        ) => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod policy_tests;

fn settle_in_write(
    tx: &WriteTransaction,
    rows: &[ClientReceiptIntent],
    batch: DeliveryId,
    _committed: bool,
) -> MailboxResult<()> {
    for expected in rows {
        let key = receipt_key(expected);
        let mut table = tx.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
        let Some(old) = table.get(key.as_slice())?.map(|row| row.value().to_vec()) else {
            continue;
        };
        let row = decode_canonical_body::<ClientReceiptIntent>(&old)?;
        if receipt_key(&row) != key {
            return Err(MailboxError::Integrity("receipt obligation ownership"));
        }
        if row.batch_id != Some(batch) {
            return Err(MailboxError::StateChanged);
        }
        if row.state == ReceiptIntentState::SETTLED {
            continue;
        }
        // Held identities suppress duplicate DELIVERED obligations; no second
        // lifetime tombstone is needed in this optional work pool.
        storage::charge(tx, storage::RECEIPTS, key.len(), Some(old.len()), None)?;
        table.remove(key.as_slice())?;
    }
    Ok(())
}

pub(crate) fn preference_in_write(
    tx: &WriteTransaction,
    account: AccountId,
) -> MailboxResult<ReceiptPreference> {
    let table = tx.open_table(schema::MAILBOX_RECEIPT_USAGE)?;
    let row = table
        .get(preference_key(account).as_slice())?
        .map(|row| decode_canonical_body::<ClientReceiptPreference>(row.value()))
        .transpose()?;
    if row.as_ref().is_some_and(|row| row.account != account) {
        return Err(MailboxError::Integrity("receipt preference ownership"));
    }
    Ok(if row.is_none_or(|row| row.enabled) {
        ReceiptPreference::Enabled
    } else {
        ReceiptPreference::Disabled
    })
}
pub(crate) fn queue_in_write(
    tx: &WriteTransaction,
    row: &ClientReceiptIntent,
) -> MailboxResult<bool> {
    if preference_in_write(tx, row.account)? == ReceiptPreference::Disabled {
        return Ok(false);
    }
    let key = receipt_key(row);
    let encoded = encode_canonical_body(row)?;
    let mut table = tx.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
    if let Some(old) = table.get(key.as_slice())? {
        let old = decode_canonical_body::<ClientReceiptIntent>(old.value())?;
        if receipt_key(&old) != key {
            return Err(MailboxError::Integrity("receipt obligation ownership"));
        }
        if old.device != row.device || old.generation != row.generation {
            return Err(MailboxError::ImmutableConflict);
        }
        return Ok(false);
    }
    match storage::charge(tx, storage::RECEIPTS, key.len(), None, Some(encoded.len())) {
        Ok(()) => {}
        Err(MailboxError::Capacity(super::MailboxPool::Receipts)) => return Ok(false),
        Err(error) => return Err(error),
    }
    table.insert(key.as_slice(), encoded.as_slice())?;
    Ok(true)
}
/// Marks exactly the entries frozen into a batch in the same transaction as send-intent insertion.
pub(crate) fn mark_sending_in_write(
    tx: &WriteTransaction,
    rows: &[ClientReceiptIntent],
    batch: DeliveryId,
    not_after: u64,
) -> MailboxResult<()> {
    if rows.is_empty() || rows.len() > 64 || not_after == 0 {
        return Err(MailboxError::InvalidInput("receipt batch size"));
    }
    for expected in rows {
        if preference_in_write(tx, expected.account)? == ReceiptPreference::Disabled {
            return Err(MailboxError::StateChanged);
        }
        let key = receipt_key(expected);
        let mut table = tx.open_table(schema::MAILBOX_RECEIPT_INTENTS)?;
        let old = table
            .get(key.as_slice())?
            .map(|row| row.value().to_vec())
            .ok_or(MailboxError::NotFound)?;
        let mut row = decode_canonical_body::<ClientReceiptIntent>(&old)?;
        if encode_canonical_body(expected)? != old || row.state != ReceiptIntentState::OWED {
            return Err(MailboxError::StateChanged);
        }
        row.state = ReceiptIntentState::SENDING;
        row.batch_id = Some(batch);
        row.not_after = not_after;
        let encoded = encode_canonical_body(&row)?;
        storage::charge(
            tx,
            storage::RECEIPTS,
            key.len(),
            Some(old.len()),
            Some(encoded.len()),
        )?;
        table.insert(key.as_slice(), encoded.as_slice())?;
    }
    Ok(())
}
pub(crate) fn receipt_key(row: &ClientReceiptIntent) -> Vec<u8> {
    key(
        row.account,
        row.peer,
        (row.logical_id, row.revision, row.receipt_state),
        (row.device, row.generation),
    )
}
fn key(
    account: AccountId,
    peer: AccountId,
    entry: (DeliveryId, u32, hub_core::mailbox::receipt::ReceiptState),
    issuer: (hub_core::ids::DeviceId, u32),
) -> Vec<u8> {
    [
        account.as_bytes().as_slice(),
        peer.as_bytes(),
        entry.0.as_bytes(),
        &entry.1.to_be_bytes(),
        &entry.2.code().to_be_bytes(),
        issuer.0.as_bytes(),
        &issuer.1.to_be_bytes(),
    ]
    .concat()
}
fn preference_key(account: AccountId) -> Vec<u8> {
    [b"preference/".as_slice(), account.as_bytes()].concat()
}

#[cfg(test)]
pub(crate) mod tests;
