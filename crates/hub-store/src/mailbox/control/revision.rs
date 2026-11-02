//! Local publication-source invalidation is bookkeeping; signed policy still uses its independent reducers.
use super::*;
use hub_core::mailbox::storage_types::client_control::ClientControlRevision;
impl MailboxRepository<'_> {
    /// Point-read witness for scheduling publication after local grant/control decisions change.
    pub fn own_control_revision(&self, account: AccountId) -> MailboxResult<u64> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let bytes = table.get(key(account).as_slice())?;
        decode(account, bytes.as_ref().map(|value| value.value()))
    }
}
pub(in crate::mailbox) fn key(account: AccountId) -> Vec<u8> {
    [b"control-revision/".as_slice(), account.as_bytes()].concat()
}
pub(in crate::mailbox) fn decode(account: AccountId, bytes: Option<&[u8]>) -> MailboxResult<u64> {
    let Some(bytes) = bytes else {
        return Ok(0);
    };
    let row = decode_canonical_body::<ClientControlRevision>(bytes)?;
    if row.account != account {
        return Err(MailboxError::Integrity("control revision account"));
    }
    Ok(row.revision)
}
pub(in crate::mailbox) fn bump(
    tx: &redb::WriteTransaction,
    account: AccountId,
) -> MailboxResult<()> {
    let key = key(account);
    let old = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| decode_canonical_body::<ClientControlRevision>(v.value()))
        .transpose()?;
    let mut row = old.unwrap_or(ClientControlRevision {
        account,
        revision: 0,
        ext: Default::default(),
    });
    if row.account != account {
        return Err(MailboxError::Integrity("control revision account"));
    }
    row.revision = row
        .revision
        .checked_add(1)
        .ok_or(MailboxError::Integrity("control revision overflow"))?;
    persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row)?,
    )
}
