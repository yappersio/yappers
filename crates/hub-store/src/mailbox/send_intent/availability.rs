//! Capacity degradation stays bounded by the existing outbox lifecycle, outside send quota.

use super::*;
use hub_core::mailbox::storage_types::client_availability::ClientSendUnavailable;

/// Optional mailbox authoring outcome; live delivery remains available in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendAvailability {
    /// A durable mailbox intent exists.
    Available,
    /// Optional mailbox quota was exhausted; the house outbox and history committed.
    LiveOnly,
    /// No mailbox authoring decision is retained for this revision.
    Absent,
}
fn key(send: SendKey) -> Vec<u8> {
    [vec![1], send.encode().to_vec()].concat()
}
pub(crate) fn mark_unavailable(tx: &redb::WriteTransaction, send: SendKey) -> MailboxResult<()> {
    let row = ClientSendUnavailable {
        account: send.account,
        logical_id: send.logical_id,
        revision: send.revision,
        ext: Default::default(),
    };
    tx.open_table(schema::MAILBOX_SEND_USAGE)?.insert(
        key(send).as_slice(),
        encode_canonical_body(&row)?.as_slice(),
    )?;
    Ok(())
}
/// Carries a known live-only decision to a new authorized outbox revision.
pub(super) fn carry_unavailable(
    tx: &redb::WriteTransaction,
    old: SendKey,
    next: SendKey,
) -> MailboxResult<()> {
    let raw = tx
        .open_table(schema::MAILBOX_SEND_USAGE)?
        .get(key(old).as_slice())?
        .map(|value| value.value().to_vec());
    if let Some(raw) = raw {
        let mut row: ClientSendUnavailable = decode_canonical_body(&raw)?;
        if row.account != old.account
            || row.logical_id != old.logical_id
            || row.revision != old.revision
        {
            return Err(MailboxError::Integrity("mailbox authoring marker"));
        }
        row.revision = next.revision;
        tx.open_table(schema::MAILBOX_SEND_USAGE)?.insert(
            key(next).as_slice(),
            encode_canonical_body(&row)?.as_slice(),
        )?;
    }
    Ok(())
}
pub(crate) fn prune_outbox_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    logical_id: DeliveryId,
    revision: u32,
) -> MailboxResult<()> {
    for revision in 0..=revision {
        let send = SendKey {
            account,
            logical_id,
            revision,
            kind: InnerKind::PACKET,
        };
        tx.open_table(schema::MAILBOX_SEND_USAGE)?
            .remove(key(send).as_slice())?;
        match persistence::load(tx, send) {
            Ok(row) => super::retirement::remove_in_write(tx, &row)?,
            Err(MailboxError::NotFound | MailboxError::Unsupported(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
impl MailboxRepository<'_> {
    /// Reads the durable capacity outcome for an ordinary house outbox revision.
    pub fn send_availability(&self, send: SendKey) -> MailboxResult<SendAvailability> {
        let read = self.store.database().begin_read()?;
        if let Some(raw) = read
            .open_table(schema::MAILBOX_SEND_USAGE)?
            .get(key(send).as_slice())?
        {
            let row: ClientSendUnavailable = decode_canonical_body(raw.value())?;
            if row.account != send.account
                || row.logical_id != send.logical_id
                || row.revision != send.revision
            {
                return Err(MailboxError::Integrity("mailbox authoring marker"));
            }
            return Ok(SendAvailability::LiveOnly);
        }
        Ok(
            if read
                .open_table(schema::MAILBOX_SEND_META)?
                .get(send.encode().as_slice())?
                .is_some()
            {
                SendAvailability::Available
            } else {
                SendAvailability::Absent
            },
        )
    }
}
