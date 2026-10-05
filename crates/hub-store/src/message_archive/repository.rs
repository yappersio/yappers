use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, schema};

use super::{
    codec::decode_record,
    keys::{
        conversation_index_range, conversation_key, decode_conversation_index_key,
        decode_delivery_marker, decode_sequence, decode_timeline_key, delivery_index_key,
        record_key, timeline_key, timeline_range, validate_conversation,
    },
    model::{
        ArchivedMessage, MAX_MESSAGE_ARCHIVE_PAGE, MessageArchiveCursor, MessageArchivePage,
        MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
    },
    retention::{
        conversation_records_in_write, durable_write, load_conversation_usage_in_read,
        load_global_usage_in_read, load_global_usage_in_write, persist_global_usage,
        remove_record_in_write,
    },
};

impl MessageArchiveRepository<'_> {
    /// Bounded ascending account scan for cold RAM reconstruction, never a per-message retention sweep.
    /// Returns existing validated sealed records unchanged; caller decrypts only with its own device key.
    pub fn scan_account_page(
        &self,
        account_id: AccountId,
        after_seq: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<ArchivedMessage>, Option<u64>), MessageArchiveStoreError> {
        if account_id.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(MessageArchiveStoreError::InvalidConversation);
        }
        if !(1..=MAX_MESSAGE_ARCHIVE_PAGE).contains(&limit) {
            return Err(MessageArchiveStoreError::InvalidPage);
        }
        if after_seq == Some(0) {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        if after_seq == Some(u64::MAX) {
            return Ok((Vec::new(), None));
        }
        let start = record_key(account_id, after_seq.unwrap_or(0) + 1);
        let end = record_key(account_id, u64::MAX);
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let records = read
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        let mut messages = Vec::with_capacity(limit);
        let mut has_more = false;
        for row in records
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
            let (stored_account, sequence) = super::keys::decode_record_key(key.value())?;
            if stored_account != account_id {
                return Err(MessageArchiveStoreError::Corrupt(
                    "account scan escaped its key prefix",
                ));
            }
            let message = decode_record(stored_account, sequence, value.value())?;
            if messages.len() == limit {
                has_more = true;
                break;
            }
            messages.push(message);
        }
        let next = has_more.then(|| {
            messages
                .last()
                .expect("nonempty bounded page")
                .archive_seq()
        });
        Ok((messages, next))
    }

    /// The newest-first page of the conversation with `peer_account_id` older than `before` in
    /// its timeline (P-MULTI-DEVICE-DM, D3): ordered by when each message was written, then by
    /// archive sequence.
    pub fn page(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        before: Option<MessageArchiveCursor>,
        limit: usize,
    ) -> Result<MessageArchivePage, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        if !(1..=MAX_MESSAGE_ARCHIVE_PAGE).contains(&limit)
            || before.is_some_and(|cursor| cursor.created_at_ms == 0 || cursor.archive_seq == 0)
        {
            return Err(MessageArchiveStoreError::InvalidPage);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let timeline = read
            .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
            .map_err(StoreError::from)?;
        let index = read
            .open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)
            .map_err(StoreError::from)?;
        let records = read
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        let (start, end) = timeline_range(account_id, peer_account_id);
        let end = before.map_or(end, |cursor| {
            timeline_key(
                account_id,
                peer_account_id,
                cursor.created_at_ms,
                cursor.archive_seq,
            )
        });
        let rows = match before {
            Some(_) => timeline.range(start.as_slice()..end.as_slice()),
            None => timeline.range(start.as_slice()..=end.as_slice()),
        }
        .map_err(StoreError::from)?;
        let mut messages = Vec::with_capacity(limit);
        let mut has_more = false;
        for row in rows.rev() {
            let (key, delivery) = row.map_err(StoreError::from)?;
            let (stored_account, stored_peer, created_at_ms, archive_seq) =
                decode_timeline_key(key.value())?;
            let delivery_id = decode_delivery_marker(delivery.value())?;
            let record = records
                .get(record_key(stored_account, archive_seq).as_slice())
                .map_err(StoreError::from)?
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "timeline record is missing",
                ))?;
            let message = decode_record(stored_account, archive_seq, record.value())?;
            if message.peer_account_id != stored_peer
                || message.delivery_id != delivery_id
                || message.created_at_ms != created_at_ms
            {
                return Err(MessageArchiveStoreError::Corrupt(
                    "timeline does not match its record",
                ));
            }
            if messages.len() == limit {
                has_more = true;
                break;
            }
            messages.push(message);
        }
        let cursor_key = conversation_key(account_id, peer_account_id);
        let cursors = read
            .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
            .map_err(StoreError::from)?;
        let read_through_seq = cursors
            .get(cursor_key.as_slice())
            .map_err(StoreError::from)?
            .map(|cursor| cursor.value());
        // Query-only own floor: a display/unread bound, not a mark_read_through input.
        // The persisted table and public marking gate still
        // name incoming records, so unchanged older startup audits remain valid.
        // Scan the complete bounded conversation, independent of this history page.
        let (own_start, own_end) = conversation_index_range(account_id, peer_account_id);
        let mut own_floor = None;
        for row in index
            .range(own_start.as_slice()..=own_end.as_slice())
            .map_err(StoreError::from)?
            .rev()
        {
            let (key, delivery) = row.map_err(StoreError::from)?;
            let (stored_account, stored_peer, seq) = decode_conversation_index_key(key.value())?;
            let stored_delivery = decode_delivery_marker(delivery.value())?;
            let record = records
                .get(record_key(stored_account, seq).as_slice())
                .map_err(StoreError::from)?
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "own floor record is missing",
                ))?;
            let message = decode_record(stored_account, seq, record.value())?;
            if stored_account != account_id
                || stored_peer != peer_account_id
                || message.peer_account_id != stored_peer
                || message.delivery_id != stored_delivery
            {
                return Err(MessageArchiveStoreError::Corrupt(
                    "own floor index does not match its record",
                ));
            }
            if message.direction == LocalMessageDirection::Outgoing {
                own_floor = Some(seq);
                break;
            }
        }
        // Duplicate/backdated authoring cannot change the archive sequence of a held
        // delivery. A foreign arrival after this exact own sequence stays unread.
        let read_through_seq = read_through_seq.into_iter().chain(own_floor).max();
        let next_before = has_more
            .then(|| messages.last().map(ArchivedMessage::cursor))
            .flatten();
        Ok(MessageArchivePage {
            messages,
            next_before,
            read_through_seq,
        })
    }

    /// The DM `account_id` archived under `delivery_id` (test round 1, T20),
    /// in whichever conversation it lies: one point read of the delivery
    /// index and one of its record. `None` when none is archived -- never
    /// received, removed by retention, or its conversation cleared.
    pub fn message(
        &self,
        account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Option<ArchivedMessage>, MessageArchiveStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let deliveries = read
            .open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)
            .map_err(StoreError::from)?;
        let Some(sequence) = deliveries
            .get(delivery_index_key(account_id, delivery_id).as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(None);
        };
        let archive_seq = decode_sequence(sequence.value())?;
        let records = read
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        let record = records
            .get(record_key(account_id, archive_seq).as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "delivery index record is missing",
            ))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.delivery_id != delivery_id {
            return Err(MessageArchiveStoreError::Corrupt(
                "delivery index does not match its record",
            ));
        }
        Ok(Some(message))
    }

    /// The newest-first page of the conversation with `peer_account_id` that
    /// holds the DM archived under `delivery_id` (test round 1, T20): at most
    /// half of `limit` newer messages, then that DM and older ones, `limit`
    /// in all where the conversation holds that many. With it, whether
    /// messages newer than the page remain. `None` when no DM of this
    /// conversation is archived under `delivery_id`.
    pub fn page_around(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        limit: usize,
    ) -> Result<Option<(MessageArchivePage, bool)>, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        if !(1..=MAX_MESSAGE_ARCHIVE_PAGE).contains(&limit) {
            return Err(MessageArchiveStoreError::InvalidPage);
        }
        let Some(target) = self.message(account_id, delivery_id)? else {
            return Ok(None);
        };
        if target.peer_account_id != peer_account_id {
            return Ok(None);
        }
        let newer_limit = limit / 2;
        let before = {
            let read = self
                .store
                .database()
                .begin_read()
                .map_err(StoreError::from)?;
            let timeline = read
                .open_table(schema::MESSAGE_ARCHIVE_TIMELINE)
                .map_err(StoreError::from)?;
            let start = timeline_key(
                account_id,
                peer_account_id,
                target.created_at_ms,
                target.archive_seq,
            );
            let (_, end) = timeline_range(account_id, peer_account_id);
            let mut before = None;
            // The target's own row first, then its newer neighbours: the one
            // just past the newest the page keeps bounds the page.
            for (position, row) in timeline
                .range(start.as_slice()..=end.as_slice())
                .map_err(StoreError::from)?
                .enumerate()
            {
                let (key, _) = row.map_err(StoreError::from)?;
                if position > newer_limit {
                    let (_, _, created_at_ms, archive_seq) = decode_timeline_key(key.value())?;
                    before = Some(MessageArchiveCursor {
                        created_at_ms,
                        archive_seq,
                    });
                    break;
                }
            }
            before
        };
        let page = self.page(account_id, peer_account_id, before, limit)?;
        Ok(Some((page, before.is_some())))
    }

    pub fn usage(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<MessageArchiveUsage, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let global = load_global_usage_in_read(&read)?;
        let conversation =
            load_conversation_usage_in_read(&read, conversation_key(account_id, peer_account_id))?
                .unwrap_or_default();
        Ok(MessageArchiveUsage {
            total_messages: global.records,
            total_encoded_bytes: global.bytes,
            conversation_messages: conversation.records,
            conversation_encoded_bytes: conversation.bytes,
        })
    }

    pub fn mark_read_through(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        archive_seq: u64,
    ) -> Result<u64, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        if archive_seq == 0 {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let record_key = record_key(account_id, archive_seq);
        let records = write
            .open_table(schema::MESSAGE_ARCHIVE_RECORDS)
            .map_err(StoreError::from)?;
        let record = records
            .get(record_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(MessageArchiveStoreError::InvalidCursor)?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.peer_account_id != peer_account_id
            || message.direction != LocalMessageDirection::Incoming
        {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        drop(record);
        drop(records);
        let key = conversation_key(account_id, peer_account_id);
        let mut cursors = write
            .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
            .map_err(StoreError::from)?;
        let current = cursors
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value())
            .unwrap_or(0);
        let next = current.max(archive_seq);
        cursors
            .insert(key.as_slice(), next)
            .map_err(StoreError::from)?;
        drop(cursors);
        write.commit().map_err(StoreError::from)?;
        Ok(next)
    }

    pub fn clear_conversation(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<u64, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let records = conversation_records_in_write(&write, account_id, peer_account_id)?;
        let mut global = load_global_usage_in_write(&write)?;
        let removed = u64::try_from(records.len())
            .map_err(|_| MessageArchiveStoreError::Corrupt("archive count overflow"))?;
        for record in &records {
            remove_record_in_write(&write, record)?;
            global.remove(record.encoded_bytes)?;
        }
        let conversation_key = conversation_key(account_id, peer_account_id);
        write
            .open_table(schema::MESSAGE_ARCHIVE_CONVERSATION_USAGE)
            .map_err(StoreError::from)?
            .remove(conversation_key.as_slice())
            .map_err(StoreError::from)?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)
            .map_err(StoreError::from)?
            .remove(conversation_key.as_slice())
            .map_err(StoreError::from)?;
        persist_global_usage(&write, global)?;
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}
