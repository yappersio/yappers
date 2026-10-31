//! A disposable B16 job pointer resumes live authority acquisition across restart.
//! This fixed primitive has no wire representation, signature or authority effect.
use super::*;
use hub_core::mailbox::records::RecordKind;

fn hint_key(event: &ClientControlSemanticRow) -> MailboxResult<Vec<u8>> {
    let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
    let node = derive_relationship_mailbox_request_id(&request)?;
    Ok([
        b"live-authority-job/".as_slice(),
        event.account.as_bytes(),
        node.as_bytes(),
    ]
    .concat())
}
impl MailboxRepository<'_> {
    /// Reads a disposable local continuation only; absence never discards raw R.
    pub fn live_request_authority_job(
        &self,
        event: &ClientControlSemanticRow,
    ) -> MailboxResult<Option<[u8; 16]>> {
        let read = self.store.database().begin_read()?;
        let value = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(hint_key(event)?.as_slice())?
            .map(|value| {
                value
                    .value()
                    .try_into()
                    .map_err(|_| MailboxError::Integrity("live authority job pointer"))
            });
        value.transpose()
    }
    /// Binds the continuation to this exact raw event, account, peer and latest
    /// authority family. The pointed ciphertext remains independently verified.
    pub fn set_live_request_authority_job(
        &self,
        event: &ClientControlSemanticRow,
        job: [u8; 16],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let request = decode_canonical_body::<RequestPlain>(event.body.as_slice())?;
        let node = derive_relationship_mailbox_request_id(&request)?;
        let actual = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key(event.account, node).as_slice())?
            .map(|v| decode_canonical_body::<ClientControlSemanticRow>(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        same(&actual, event)?;
        if actual.handled {
            return Err(MailboxError::StateChanged);
        }
        let progress = crate::mailbox::restore::load_job_write(&tx, event.account, job)?
            .ok_or(MailboxError::NotFound)?;
        if progress.peer != event.peer
            || !progress.latest
            || progress.head.decode()?.kind != RecordKind::ACCOUNT_AUTHORITY
        {
            return Err(MailboxError::Integrity("live authority continuation scope"));
        }
        let hint = hint_key(event)?;
        let previous = pointer(&tx, &hint)?;
        crate::mailbox::restore::retention::change_reference(
            &tx,
            event.account,
            previous,
            Some(job),
        )?;
        crate::mailbox::control::persistence::put(&tx, schema::MAILBOX_CONTROL, &hint, &job)?;
        tx.commit()?;
        Ok(())
    }
    /// Removes only this event's cache hint after a changed candidate/binding.
    pub fn clear_live_request_authority_job(
        &self,
        event: &ClientControlSemanticRow,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        remove_in_write(&tx, event)?;
        tx.commit()?;
        Ok(())
    }
}
pub(in crate::mailbox::requests) fn remove_in_write(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
) -> MailboxResult<()> {
    let hint = hint_key(event)?;
    let previous = pointer(tx, &hint)?;
    crate::mailbox::restore::retention::change_reference(tx, event.account, previous, None)?;
    crate::mailbox::control::persistence::remove(tx, schema::MAILBOX_CONTROL, &hint)
}
fn pointer(tx: &redb::WriteTransaction, hint: &[u8]) -> MailboxResult<Option<[u8; 16]>> {
    tx.open_table(schema::MAILBOX_CONTROL)?
        .get(hint)?
        .map(|value| {
            value
                .value()
                .try_into()
                .map_err(|_| MailboxError::Integrity("live authority job pointer"))
        })
        .transpose()
}
