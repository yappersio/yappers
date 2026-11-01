//! Durable, coalesced user-read work shares the existing bounded control cursor storage.
use super::super::{MailboxError, MailboxRepository, MailboxResult, control::persistence, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::storage_types::client_ticket::ClientControlCursor,
};
use hub_crypto::DeviceKeyBundle;
use redb::{ReadableDatabase, ReadableTable};

fn key(account: AccountId, peer: Option<AccountId>) -> Vec<u8> {
    let mut key = [b"receipt-read/".as_slice(), account.as_bytes()].concat();
    if let Some(peer) = peer {
        key.extend_from_slice(peer.as_bytes());
    }
    key
}

fn positions(row: &ClientControlCursor) -> MailboxResult<(u64, u64)> {
    let raw = row
        .after
        .as_ref()
        .map(|raw| raw.as_slice())
        .ok_or(MailboxError::Integrity("read receipt cursor"))?;
    let bytes: &[u8; 16] = raw
        .try_into()
        .map_err(|_| MailboxError::Integrity("read receipt cursor"))?;
    let (after, through) = bytes.split_at(8);
    Ok((
        u64::from_be_bytes(
            after
                .try_into()
                .map_err(|_| MailboxError::Integrity("read receipt cursor"))?,
        ),
        u64::from_be_bytes(
            through
                .try_into()
                .map_err(|_| MailboxError::Integrity("read receipt cursor"))?,
        ),
    ))
}

fn set_positions(row: &mut ClientControlCursor, after: u64, through: u64) -> MailboxResult<()> {
    row.after = Some(
        [after.to_be_bytes(), through.to_be_bytes()]
            .concat()
            .try_into()
            .map_err(|_| MailboxError::Integrity("read receipt cursor length"))?,
    );
    Ok(())
}

pub(crate) fn note_read_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    after: u64,
    through: u64,
) -> MailboxResult<()> {
    if after == through || !super::emission_enabled(super::preference_in_write(tx, account))? {
        return Ok(());
    }
    let key = key(account, Some(peer));
    let mut row = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|raw| decode_canonical_body::<ClientControlCursor>(raw.value()))
        .transpose()?
        .unwrap_or(ClientControlCursor {
            account,
            after: None,
            inclusive: false,
            ext: Default::default(),
        });
    let (after, through) = if row.after.is_some() {
        let (old_after, old_through) = positions(&row)?;
        (old_after.min(after), old_through.max(through))
    } else {
        (after, through)
    };
    set_positions(&mut row, after, through)?;
    match persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row)?,
    ) {
        Err(MailboxError::Capacity(super::super::MailboxPool::Control)) => Ok(()),
        result => result,
    }
}

impl MailboxRepository<'_> {
    /// Queues read signals for at most 64 archived items. True requests another bounded turn.
    /// The cursor survives restart; the existing queue enforces held evidence and privacy.
    pub fn stage_read_receipts(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
        now_ms: u64,
        delay_ms: u64,
    ) -> MailboxResult<bool> {
        if !self.receipt_emission_enabled(account)? {
            return Ok(false);
        }
        let prefix = key(account, None);
        let job = {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::MAILBOX_CONTROL)?;
            let next = table.range(prefix.as_slice()..)?.next().transpose()?;
            next.filter(|(key, _)| key.value().starts_with(&prefix))
                .map(|(key, raw)| (key.value().to_vec(), raw.value().to_vec()))
        };
        let Some((key, raw)) = job else {
            return Ok(false);
        };
        let peer = AccountId::from_bytes(
            key.get(prefix.len()..)
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or(MailboxError::Integrity("read receipt peer"))?,
        );
        let mut row: ClientControlCursor = decode_canonical_body(&raw)?;
        if row.account != account {
            return Err(MailboxError::Integrity("read receipt account"));
        }
        let (after, through) = positions(&row)?;
        let (messages, last) = self
            .store
            .message_archive()
            .read_receipt_page(account, peer, after, through)?;
        for message in messages {
            if let Some(receipt) = self
                .store
                .inbox()
                .lookup_activity_display_receipt(message.packet_id())?
            {
                match self.queue_read_receipt(
                    account,
                    peer,
                    message.delivery_id(),
                    receipt.unsigned.delivery_revision,
                    device,
                    now_ms,
                    delay_ms,
                ) {
                    Ok(_)
                    | Err(
                        MailboxError::NotFound
                        | MailboxError::Inbox(crate::InboxStoreError::ContactNotAccepted),
                    ) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let current = write
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|raw| raw.value().to_vec());
        if current.as_deref() == Some(raw.as_slice()) {
            if last >= through {
                persistence::remove(&write, schema::MAILBOX_CONTROL, &key)?;
            } else {
                set_positions(&mut row, last, through)?;
                persistence::put(
                    &write,
                    schema::MAILBOX_CONTROL,
                    &key,
                    &encode_canonical_body(&row)?,
                )?;
            }
        }
        write.commit()?;
        Ok(true)
    }
}
