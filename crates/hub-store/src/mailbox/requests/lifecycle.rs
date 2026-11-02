//! Retained expired controls and disposable acquisition selection never grant an early ACK.
use super::*;
impl MailboxRepository<'_> {
    /// Point-reads exact durably staged control evidence before any offline authority acquisition.
    pub fn control_job(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<Option<ClientControlJob>> {
        let read = self.store.database().begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_CONTROL_JOBS)?
            .get(control_key(account, store, id).as_slice())?
            .map(|v| decode_canonical_body::<ClientControlJob>(v.value()))
            .transpose()?;
        if row
            .as_ref()
            .is_some_and(|row| row.account != account || row.store != store || row.copy_id != id)
        {
            return Err(MailboxError::Integrity("control job identity"));
        }
        Ok(row)
    }
    /// Makes an expired unresolved control terminal while retaining exact signed and encrypted evidence.
    pub fn expire_control(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
        now: u64,
    ) -> MailboxResult<()> {
        update(self, account, store, id, |row| {
            if row.not_after > now {
                return Err(MailboxError::StateChanged);
            }
            row.state = ClientControlState::REJECTED;
            row.authority_job = None;
            Ok(())
        })
    }
    /// Releases a stale latest-head continuation and its encrypted staging reference.
    pub fn clear_control_authority_job(
        &self,
        account: AccountId,
        store: StoreId,
        id: CopyId,
    ) -> MailboxResult<()> {
        update(self, account, store, id, |row| {
            row.authority_job = None;
            Ok(())
        })
    }
}
fn update(
    repo: &MailboxRepository<'_>,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    change: impl FnOnce(&mut ClientControlJob) -> MailboxResult<()>,
) -> MailboxResult<()> {
    let tx = crate::durable_write(&repo.store.database())?;
    let key = control_key(account, store, id);
    let old = tx
        .open_table(schema::MAILBOX_CONTROL_JOBS)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec())
        .ok_or(MailboxError::NotFound)?;
    let mut row = decode_canonical_body::<ClientControlJob>(&old)?;
    if row.account != account || row.store != store || row.copy_id != id {
        return Err(MailboxError::Integrity("control lifecycle identity"));
    }
    if row.state == ClientControlState::VERIFIED {
        return Ok(());
    }
    let previous = row.authority_job;
    change(&mut row)?;
    super::super::restore::retention::change_reference(&tx, account, previous, row.authority_job)?;
    let bytes = encode_canonical_body(&row)?;
    quarantine::charge_control(&tx, &row, key.len(), Some(old.len()), Some(bytes.len()))?;
    tx.open_table(schema::MAILBOX_CONTROL_JOBS)?
        .insert(key.as_slice(), bytes.as_slice())?;
    tx.commit()?;
    Ok(())
}
