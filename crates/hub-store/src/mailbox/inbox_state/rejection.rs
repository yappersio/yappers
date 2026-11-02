//! Authenticated local grant refusal ends transport work without claiming custody.

use super::*;
use crate::mailbox::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body},
    mailbox::{
        copy::Copy,
        inbox::AckDisposition,
        storage_types::client_receive::{ClientAckRow, ReceiveAckState},
    },
};
use redb::ReadableTable;

impl MailboxRepository<'_> {
    /// Records REJECTED only after the source grant is bound locally to this
    /// account's contact or own-history authority. This creates no held identity.
    pub fn reject_received_copy(
        &self,
        account: AccountId,
        store: StoreId,
        copy: &CanonicalBytes<Copy, 278762>,
    ) -> MailboxResult<()> {
        let header = copy.decode()?.header.decode()?;
        if self
            .receive_key_candidates(account, store, header.grant_id, header.epoch)?
            .is_empty()
        {
            return Err(MailboxError::PendingAuthority);
        }
        let tx = crate::durable_write(&self.store.database())?;
        reject_copy_in_write(&tx, account, store, copy)?;
        crate::mailbox::quarantine::remove_in_write(&tx, account, store, header.copy_id)?;
        tx.commit()?;
        Ok(())
    }
}
pub(crate) fn reject_copy_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    copy: &CanonicalBytes<Copy, 278762>,
) -> MailboxResult<()> {
    let header = copy.decode()?.header.decode()?;
    let key = ack_key(account, store, header.copy_id);
    if let Some(raw) = tx
        .open_table(schema::MAILBOX_RECEIVE_ACKS)?
        .get(key.as_slice())?
    {
        let row: ClientAckRow = decode_canonical_body(raw.value())?;
        if row.account != account || row.store != store || row.copy_id != header.copy_id {
            return Err(MailboxError::Integrity("rejected copy ownership"));
        }
        // An earlier authenticated outcome is immutable, even after unfriending.
        return acknowledgements::require_holding_in_write(tx, &row);
    }
    persist_ack(
        tx,
        &ClientAckRow {
            account,
            store,
            copy_id: header.copy_id,
            identity: *blake3::hash(copy.as_bytes()).as_bytes(),
            not_after: header.not_after,
            disposition: AckDisposition::REJECTED,
            state: ReceiveAckState::PENDING,
            catchup_pending: false,
            ext: Default::default(),
        },
    )
}
