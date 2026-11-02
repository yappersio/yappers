//! Scoped ACK scan failures never authorize holding or suppress unrelated receive work.

use super::{ack_key, acknowledgements::require_holding_in_write, storage};
use crate::mailbox::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError, decode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        inbox::AckEntry,
        storage_types::client_receive::{ClientAckRow, ReceiveAckState},
    },
};
use redb::{ReadableTable, WriteTransaction};

/// One local row failed inspection; its contents confer no ACK permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveScanIssue {
    /// Future critical semantics remain byte-identical and receive no effect.
    Unsupported,
    /// A malformed row was skipped without blocking later rows.
    Invalid,
    /// A due entry had no corresponding row and was removed.
    Orphan,
    /// Identity, state or holder proof disagreed with its index.
    Misbound,
    /// A declared local value exceeded its decoding budget.
    TooLarge,
    /// An index was removed while inconsistent accounting was conservatively retained.
    Accounting,
}
/// A finite ACK selection, including scoped evidence of unusable local rows.
pub struct AckPage {
    /// Independently authenticated pending dispositions, at most 64.
    pub entries: Vec<CanonicalBytes<AckEntry, 99>>,
    /// Issues found while examining at most 64 due entries.
    pub issues: Vec<ReceiveScanIssue>,
}
/// Independent confirmations do not roll back when another submitted row is gone.
pub struct AckConfirmation {
    /// Exact matching rows whose confirmation committed.
    pub applied: usize,
    /// Invalid, missing or concurrently changed rows skipped without effects.
    pub issues: Vec<ReceiveScanIssue>,
}
pub(super) fn issue(error: MailboxError) -> MailboxResult<ReceiveScanIssue> {
    Ok(match error {
        error @ MailboxError::Store(_) => return Err(error),
        MailboxError::Unsupported(_) | MailboxError::Canonical(CanonicalWireError::Unknown(_)) => {
            ReceiveScanIssue::Unsupported
        }
        MailboxError::Canonical(CanonicalWireError::BodyTooLarge { .. }) => {
            ReceiveScanIssue::TooLarge
        }
        MailboxError::NotFound => ReceiveScanIssue::Orphan,
        MailboxError::Integrity(_)
        | MailboxError::ImmutableConflict
        | MailboxError::StateChanged => ReceiveScanIssue::Misbound,
        _ => ReceiveScanIssue::Invalid,
    })
}
pub(super) fn load(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<Option<ClientAckRow>> {
    let raw = tx.open_table(schema::MAILBOX_RECEIVE_ACKS)?;
    let Some(raw) = raw.get(ack_key(account, store, id).as_slice())? else {
        return Ok(None);
    };
    let row: ClientAckRow = decode_canonical_body(raw.value())?;
    if row.account != account || row.store != store || row.copy_id != id {
        return Err(MailboxError::Integrity("ACK ownership"));
    }
    require_holding_in_write(tx, &row)?;
    Ok(Some(row))
}
pub(super) fn remove_due(
    tx: &WriteTransaction,
    key: &[u8],
    issues: &mut Vec<ReceiveScanIssue>,
) -> MailboxResult<()> {
    let mut due = tx.open_table(schema::MAILBOX_RECEIVE_ACK_DUE)?;
    if due.remove(key)?.is_some() {
        release_receive(tx, key.len(), 0, issues)?;
    }
    Ok(())
}
pub(super) fn release_receive(
    tx: &WriteTransaction,
    key_len: usize,
    value_len: usize,
    issues: &mut Vec<ReceiveScanIssue>,
) -> MailboxResult<()> {
    if let Err(error) = storage::charge(tx, storage::RECEIVE, key_len, Some(value_len), None) {
        match error {
            error @ MailboxError::Store(_) => return Err(error),
            _ => issues.push(ReceiveScanIssue::Accounting),
        }
    }
    Ok(())
}
pub(super) fn scan(
    tx: &WriteTransaction,
    account: AccountId,
    store: StoreId,
    limit: usize,
) -> MailboxResult<AckPage> {
    let prefix = [account.as_bytes().as_slice(), store.as_bytes()].concat();
    let end = storage::prefix_end(&prefix);
    let due = tx.open_table(schema::MAILBOX_RECEIVE_ACK_DUE)?;
    let mut keys = Vec::new();
    let mut page = AckPage {
        entries: Vec::new(),
        issues: Vec::new(),
    };
    // Repair keys are bounded independently of corrupt redb value lengths.
    // The normal key is 80 bytes; up to 4 KiB permits scoped malformed-key repair.
    for entry in due.range(prefix.as_slice()..end.as_slice())?.take(64) {
        let (key, _) = entry?;
        if key.value().len() > 4096 {
            page.issues.push(ReceiveScanIssue::TooLarge);
            continue;
        }
        keys.push(key.value().to_vec());
    }
    drop(due);
    for key in keys {
        if page.entries.len() == limit {
            break;
        }
        let id = key
            .get(48..80)
            .filter(|_| key.len() == 80)
            .and_then(|bytes| bytes.try_into().ok())
            .map(CopyId::from_bytes);
        let result = match id {
            Some(id) => {
                load(tx, account, store, id).and_then(|row| row.ok_or(MailboxError::NotFound))
            }
            None => Err(MailboxError::Integrity("ACK index shape")),
        };
        match result {
            Ok(row) if row.state == ReceiveAckState::PENDING => {
                page.entries.push(CanonicalBytes::from_value(&AckEntry {
                    copy_id: row.copy_id,
                    disposition: row.disposition,
                    ext: Default::default(),
                })?)
            }
            Ok(_) => {
                page.issues.push(ReceiveScanIssue::Misbound);
                remove_due(tx, &key, &mut page.issues)?;
            }
            Err(error) => {
                let failure = issue(error)?;
                page.issues.push(failure);
                remove_due(tx, &key, &mut page.issues)?;
            }
        }
    }
    Ok(page)
}
impl MailboxRepository<'_> {
    /// Reads a bounded ACK page and removes orphan/misbound due entries. Unknown
    /// metadata remains byte-identical and never grants an acknowledgement.
    pub fn pending_ack_page(
        &self,
        account: AccountId,
        store: StoreId,
        limit: usize,
    ) -> MailboxResult<AckPage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("ACK batch size"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let page = scan(&tx, account, store, limit)?;
        tx.commit()?;
        Ok(page)
    }
}
