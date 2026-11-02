//! Receipt work pages by admission sequence, independently of the displayed timeline order.
use super::{codec::decode_record, keys::*, model::*};
use crate::schema;
use hub_core::ids::AccountId;
use redb::ReadableDatabase;

impl MessageArchiveRepository<'_> {
    pub(crate) fn read_receipt_page(
        &self,
        account: AccountId,
        peer: AccountId,
        after: u64,
        through: u64,
    ) -> Result<(Vec<ArchivedMessage>, u64), MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let start = conversation_index_key(account, peer, after);
        let end = conversation_index_key(account, peer, through);
        let mut messages = Vec::new();
        let mut last = through;
        for entry in index
            .range::<&[u8]>((
                std::ops::Bound::Excluded(start.as_slice()),
                std::ops::Bound::Included(end.as_slice()),
            ))?
            .take(64)
        {
            let (key, _) = entry?;
            let (_, _, seq) = decode_conversation_index_key(key.value())?;
            let raw = records
                .get(record_key(account, seq).as_slice())?
                .ok_or(MessageArchiveStoreError::InvalidRecord)?;
            let message = decode_record(account, seq, raw.value())?;
            last = seq;
            if message.direction() == hub_crypto::LocalMessageDirection::Incoming {
                messages.push(message);
            }
        }
        Ok((messages, last))
    }
}
