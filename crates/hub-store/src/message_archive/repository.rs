use std::ops::Bound;

use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable};

use crate::schema;

use super::{
    changes::decode_edit,
    codec::decode_record,
    history::LogSubject,
    keys::{
        conversation_index_range, conversation_key, decode_conversation_index_key,
        decode_delivery_marker, decode_sequence, decode_timeline_key, delivery_index_key,
        record_key, timeline_key, timeline_range, validate_conversation,
    },
    model::{
        ArchivedMessage, MAX_MESSAGE_ARCHIVE_PAGE, MessageArchiveCursor,
        MessageArchiveHistoryEntry, MessageArchivePage, MessageArchiveRepository,
        MessageArchiveStoreError, MessageArchiveTimelinePage, MessageArchiveUsage,
    },
    usage::{load_conversation_usage_in_read, load_global_usage_in_read},
};

/// LOW-1: how many rows dated past the due bound a conversation page looks at for this
/// account's own DMs ([`MessageArchiveRepository::page`]).
const OWN_AHEAD_ROWS: usize = MAX_MESSAGE_ARCHIVE_PAGE;

impl MessageArchiveRepository<'_> {
    /// #142: applies one pin record to its target's register; the newer
    /// `(changed_at_ms, pin_delivery_id)` wins. `MissingTarget` when the
    /// target is no live DM of `peer`.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_pin(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
        pinned: bool,
        changed_at_ms: u64,
        pin_delivery_id: DeliveryId,
        actor: AccountId,
    ) -> Result<super::pins::PinOutcome, MessageArchiveStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = super::pins::apply_pin_in_write(
            &write,
            account,
            peer,
            super::pins::ArchivedPin {
                target,
                pinned,
                changed_at_ms,
                pin_delivery_id,
                actor,
            },
        )?;
        if matches!(
            outcome,
            super::pins::PinOutcome::Applied | super::pins::PinOutcome::Pending
        ) {
            write.commit()?;
        }
        Ok(outcome)
    }

    /// #142: one newest-first page of a conversation's pins.
    pub fn pinned_page(
        &self,
        account: AccountId,
        peer: AccountId,
        before: Option<super::pins::DmPinCursor>,
        limit: usize,
    ) -> Result<super::pins::DmPinnedPage, MessageArchiveStoreError> {
        super::pins::pinned_page(self.store, account, peer, before, limit)
    }

    /// #142: one target's register row, when it has one.
    pub fn pin(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<Option<super::pins::ArchivedPin>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS)?;
        let key = super::pins::key(account, peer, target);
        table
            .get(key.as_slice())?
            .map(|row| super::pins::decode(key.as_slice(), row.value()))
            .transpose()
    }

    /// #142: whether one DM's register says pinned.
    pub fn is_pinned(
        &self,
        account: AccountId,
        peer: AccountId,
        target: DeliveryId,
    ) -> Result<bool, MessageArchiveStoreError> {
        super::pins::is_pinned(self.store, account, peer, target)
    }

    /// One page of an account's records in archive sequence, for a paged walk such as the
    /// attachment audience backfill. Returns validated sealed records unchanged; the caller
    /// decrypts only with its own device key.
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
        let read = self.store.database().begin_read()?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let mut messages = Vec::with_capacity(limit);
        let mut next = None;
        let mut has_more = false;
        let cleared = read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?;
        for (scanned, row) in records
            .range(start.as_slice()..=end.as_slice())?
            .take(limit + 1)
            .enumerate()
        {
            if scanned == limit {
                has_more = true;
                break;
            }
            let (key, value) = row?;
            let (stored_account, sequence) = super::keys::decode_record_key(key.value())?;
            if stored_account != account_id {
                return Err(MessageArchiveStoreError::Corrupt(
                    "account scan escaped its key prefix",
                ));
            }
            let message = decode_record(stored_account, sequence, value.value())?;
            next = Some(sequence);
            if sequence
                > super::local_clear::boundary(&cleared, account_id, message.peer_account_id)?
                    .through_seq
            {
                messages.push(message);
            }
        }
        Ok((messages, if has_more { next } else { None }))
    }

    /// The newest-first page of the conversation with `peer_account_id` older than `before` in
    /// its timeline (P-MULTI-DEVICE-DM, D3): ordered by when each message was written, then by
    /// archive sequence, with the newest edit of each message that has one (D4). OR-12: a DM
    /// of the peer written more than `ALLOWED_CLOCK_SKEW_MS` after this device's clock is held,
    /// archived but not listed until it is due, as a Space holds such content (OR-3), so it never
    /// sorts last for good. LOW-1: this account's own DMs list as written, dated ahead too -- by a
    /// sibling whose clock runs ahead, or before this device's clock was set back -- as a Space
    /// shows the local account's own content; at most [`OWN_AHEAD_ROWS`] rows dated ahead are
    /// looked at for them, from the bound up, so a peer's DMs dated far ahead never make a page
    /// walk them all.
    pub fn page(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        before: Option<MessageArchiveCursor>,
        limit: usize,
    ) -> Result<MessageArchivePage, MessageArchiveStoreError> {
        self.page_at(
            account_id,
            peer_account_id,
            before,
            limit,
            super::sibling_changes::local_now_ms()?,
        )
    }

    pub fn page_at(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        before: Option<MessageArchiveCursor>,
        limit: usize,
        now_ms: u64,
    ) -> Result<MessageArchivePage, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        if !(1..=MAX_MESSAGE_ARCHIVE_PAGE).contains(&limit)
            || before.is_some_and(|cursor| cursor.created_at_ms == 0 || cursor.archive_seq == 0)
        {
            return Err(MessageArchiveStoreError::InvalidPage);
        }
        let read = self.store.database().begin_read()?;
        let timeline = read.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?;
        let empty = cleared.through_seq != 0
            && load_conversation_usage_in_read(
                &read,
                conversation_key(account_id, peer_account_id),
            )?
            .unwrap_or_default()
            .records
                == cleared.remaining_records;
        let (start, conversation_end) = timeline_range(account_id, peer_account_id);
        let due = timeline_key(
            account_id,
            peer_account_id,
            now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS),
            u64::MAX,
        );
        let before = before.map(|cursor| {
            timeline_key(
                account_id,
                peer_account_id,
                cursor.created_at_ms,
                cursor.archive_seq,
            )
        });
        // A timeline row's message, checked against its record.
        let message_of =
            |key: &[u8], delivery: &[u8]| -> Result<ArchivedMessage, MessageArchiveStoreError> {
                let (stored_account, stored_peer, created_at_ms, archive_seq) =
                    decode_timeline_key(key)?;
                let delivery_id = decode_delivery_marker(delivery)?;
                let record = records
                    .get(record_key(stored_account, archive_seq).as_slice())?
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
                Ok(message)
            };
        let mut messages = Vec::with_capacity(limit);
        let mut has_more = false;
        // LOW-1: this account's own DMs dated past the bound, newest first.
        let ahead_end = match &before {
            Some(end) if *end <= due => None,
            Some(end) => Some(Bound::Excluded(end.as_slice())),
            None => Some(Bound::Included(conversation_end.as_slice())),
        };
        if let Some(ahead_end) = ahead_end
            && !empty
        {
            let mut own = Vec::new();
            for row in timeline
                .range::<&[u8]>((Bound::Excluded(due.as_slice()), ahead_end))?
                .take(OWN_AHEAD_ROWS)
            {
                let (key, delivery) = row?;
                let message = message_of(key.value(), delivery.value())?;
                if message.archive_seq > cleared.through_seq
                    && message.direction == LocalMessageDirection::Outgoing
                {
                    own.push(message);
                }
            }
            for message in own.into_iter().rev() {
                if messages.len() == limit {
                    has_more = true;
                    break;
                }
                messages.push(message);
            }
        }
        if !has_more && !empty {
            let rows = match before {
                Some(end) if end <= due => timeline.range(start.as_slice()..end.as_slice()),
                _ => timeline.range(start.as_slice()..=due.as_slice()),
            }?;
            for row in rows.rev() {
                let (key, delivery) = row?;
                let message = message_of(key.value(), delivery.value())?;
                if message.archive_seq <= cleared.through_seq {
                    continue;
                }
                if messages.len() == limit {
                    has_more = true;
                    break;
                }
                messages.push(message);
            }
        }
        let edits = read.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
        let mut page_edits = Vec::new();
        for message in &messages {
            let edit = edits.get(delivery_index_key(account_id, message.delivery_id).as_slice())?;
            if let Some(edit) = edit {
                page_edits.push(decode_edit(account_id, message.delivery_id, edit.value())?);
            }
        }
        let cursor_key = conversation_key(account_id, peer_account_id);
        let cursors = read.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
        let read_through_seq = cursors
            .get(cursor_key.as_slice())?
            .map(|cursor| cursor.value());
        // Query-only own floor: a display/unread bound, not a mark_read_through input. The
        // persisted read cursor still names an incoming record. The floor is the conversation's
        // newest own message, kept beside the archive, so a page never walks the conversation.
        let own_floor = read
            .open_table(schema::MESSAGE_ARCHIVE_OWN_FLOORS)?
            .get(cursor_key.as_slice())?
            .map(|floor| floor.value());
        // The floor reads by arrival order only when this device admitted that own message
        // about when it was written: a send here or a sibling's live copy. A sibling's late
        // copy of older history takes a new sequence but says nothing about what was read
        // here, so it reads nothing (D4-01); explicit read marks still do.
        let own_floor = match own_floor {
            Some(floor) => match records.get(record_key(account_id, floor).as_slice())? {
                Some(record) => {
                    let own = decode_record(account_id, floor, record.value())?;
                    let live = own.admitted_at_ms
                        <= own
                            .created_at_ms
                            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
                    live.then_some(floor)
                }
                None => None,
            },
            None => None,
        };
        // Duplicate/backdated authoring cannot change the archive sequence of a held
        // delivery. A foreign arrival after this exact own sequence stays unread.
        let read_through_seq = read_through_seq.into_iter().chain(own_floor).max();
        let read_through_created_at_ms = read
            .open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?
            .get(cursor_key.as_slice())?
            .map(|value| value.value())
            .filter(|through| {
                *through <= now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            });
        let next_before = has_more
            .then(|| messages.last().map(ArchivedMessage::cursor))
            .flatten();
        Ok(MessageArchivePage {
            messages,
            edits: page_edits,
            next_before,
            read_through_seq,
            read_through_created_at_ms,
        })
    }

    /// #182: the newest `max_messages` live messages of `(account_id, peer_account_id)` in
    /// `[since_ms, until_ms]`, strictly before `before`, each followed by its newest edit and
    /// its present reactions: the groups one share page serves.
    pub fn timeline_history_entries(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        since_ms: u64,
        until_ms: u64,
        before: Option<MessageArchiveCursor>,
        max_messages: usize,
    ) -> Result<MessageArchiveTimelinePage, MessageArchiveStoreError> {
        super::keys::validate_conversation(account_id, peer_account_id)?;
        if max_messages == 0 || since_ms > until_ms {
            return Err(MessageArchiveStoreError::InvalidPage);
        }
        let read = self.store.database().begin_read()?;
        let timeline = read.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let edits = read.open_table(schema::MESSAGE_ARCHIVE_EDITS)?;
        // "Clear chat" hides everything through its boundary at once; the reclaim job removes
        // the sealed records later, and a share never serves them meanwhile.
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?;
        let start = timeline_key(account_id, peer_account_id, since_ms, 0);
        let until = timeline_key(account_id, peer_account_id, until_ms, u64::MAX);
        let cursor = before.map(|before| {
            timeline_key(
                account_id,
                peer_account_id,
                before.created_at_ms,
                before.archive_seq,
            )
        });
        let end = match (&cursor, before) {
            (Some(cursor), Some(before)) if before.created_at_ms <= until_ms => {
                Bound::Excluded(cursor.as_slice())
            }
            // A cursor may sit past the grant's approval time (a switched-device resume sends
            // `seq = u64::MAX`): the range still ends at `until_ms`.
            (Some(_), _) => Bound::Excluded(until.as_slice()),
            (None, _) => Bound::Included(until.as_slice()),
        };
        let mut keys = Vec::new();
        let mut rows = timeline
            .range::<&[u8]>((Bound::Included(start.as_slice()), end))?
            .rev();
        for row in rows.by_ref() {
            let (key, delivery) = row?;
            let (_, _, _, archive_seq) = decode_timeline_key(key.value())?;
            if archive_seq == 0 || archive_seq <= cleared.through_seq {
                continue;
            }
            keys.push((archive_seq, delivery.value().to_vec()));
            if keys.len() == max_messages {
                break;
            }
        }
        let exhausted = rows.next().is_none();
        let mut messages = Vec::new();
        for (archive_seq, delivery) in keys {
            let record = records
                .get(record_key(account_id, archive_seq).as_slice())?
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "timeline row names a missing record",
                ))?;
            let message = decode_record(account_id, archive_seq, record.value())?;
            if message.delivery_id()
                != DeliveryId::from_bytes(
                    delivery
                        .as_slice()
                        .try_into()
                        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                )
            {
                return Err(MessageArchiveStoreError::Corrupt(
                    "timeline row does not match its record",
                ));
            }
            let edit = edits
                .get(delivery_index_key(account_id, message.delivery_id()).as_slice())?
                .map(|value| decode_edit(account_id, message.delivery_id(), value.value()))
                .transpose()?;
            messages.push((message, edit));
        }
        drop(timeline);
        drop(records);
        drop(edits);
        drop(read);
        let mut entries = Vec::new();
        for (message, edit) in messages {
            let history_seq = message.archive_seq();
            entries.push(MessageArchiveHistoryEntry::Message {
                history_seq,
                message: message.clone(),
            });
            if let Some(edit) = edit {
                entries.push(MessageArchiveHistoryEntry::Edit { history_seq, edit });
            }
            for reaction in self.reactions(account_id, peer_account_id, message.delivery_id())? {
                entries.push(MessageArchiveHistoryEntry::Reaction {
                    history_seq,
                    reaction,
                });
            }
            if let Some(definition) =
                self.poll_definition(account_id, peer_account_id, message.delivery_id())?
            {
                entries.push(MessageArchiveHistoryEntry::Poll {
                    history_seq,
                    definition,
                });
            }
            for vote in self.poll_votes(account_id, peer_account_id, message.delivery_id())? {
                entries.push(MessageArchiveHistoryEntry::PollVote { history_seq, vote });
            }
            if let Some(end) = self.poll_end(account_id, peer_account_id, message.delivery_id())? {
                entries.push(MessageArchiveHistoryEntry::PollEnd { history_seq, end });
            }
        }
        Ok(MessageArchiveTimelinePage { entries, exhausted })
    }

    /// #182: how many live messages of `(account_id, peer_account_id)` have a creation time in
    /// `[since_ms, until_ms]`, the estimate a signed grant packet carries.
    pub fn count_messages_between(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        since_ms: u64,
        until_ms: u64,
    ) -> Result<u32, MessageArchiveStoreError> {
        super::keys::validate_conversation(account_id, peer_account_id)?;
        if since_ms > until_ms {
            return Ok(0);
        }
        let read = self.store.database().begin_read()?;
        let timeline = read.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?;
        let start = timeline_key(account_id, peer_account_id, since_ms, 0);
        let end = timeline_key(account_id, peer_account_id, until_ms, u64::MAX);
        let mut count = 0_u32;
        for row in timeline.range(start.as_slice()..=end.as_slice())? {
            let (key, _) = row?;
            let (_, _, _, archive_seq) = decode_timeline_key(key.value())?;
            if archive_seq > cleared.through_seq {
                count = count.saturating_add(1);
            }
        }
        Ok(count)
    }

    /// The DM `account_id` archived under `delivery_id` (test round 1, T20),
    /// in whichever conversation it lies: one point read of the delivery
    /// index and one of its record. `None` when none is archived -- never
    /// received, or its conversation cleared.
    /// Whether the archive already holds the record delivered as `delivery_id` for `account`.
    pub(crate) fn has_message(&self, account: AccountId, delivery_id: DeliveryId) -> bool {
        let Ok(read) = self.store.database().begin_read() else {
            return false;
        };
        let Ok(table) = read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES) else {
            return false;
        };
        table
            .get(delivery_index_key(account, delivery_id).as_slice())
            .ok()
            .flatten()
            .is_some()
    }

    pub fn message(
        &self,
        account_id: AccountId,
        delivery_id: DeliveryId,
    ) -> Result<Option<ArchivedMessage>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let deliveries = read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
        let Some(sequence) =
            deliveries.get(delivery_index_key(account_id, delivery_id).as_slice())?
        else {
            return Ok(None);
        };
        let archive_seq = decode_sequence(sequence.value())?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let record = records
            .get(record_key(account_id, archive_seq).as_slice())?
            .ok_or(MessageArchiveStoreError::Corrupt(
                "delivery index record is missing",
            ))?;
        let message = decode_record(account_id, archive_seq, record.value())?;
        if message.delivery_id != delivery_id {
            return Err(MessageArchiveStoreError::Corrupt(
                "delivery index does not match its record",
            ));
        }
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            message.peer_account_id,
        )?;
        Ok((message.archive_seq > cleared.through_seq).then_some(message))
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
            let read = self.store.database().begin_read()?;
            let timeline = read.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
            let start = timeline_key(
                account_id,
                peer_account_id,
                target.created_at_ms,
                target.archive_seq,
            );
            let (_, end) = timeline_range(account_id, peer_account_id);
            let mut before = None;
            let cut = super::local_clear::boundary(
                &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
                account_id,
                peer_account_id,
            )?
            .through_seq;
            let mut position = 0;
            // The target's own row first, then its newer neighbours: the one
            // just past the newest the page keeps bounds the page.
            for row in timeline.range(start.as_slice()..=end.as_slice())? {
                let (key, _) = row?;
                let (_, _, created_at_ms, archive_seq) = decode_timeline_key(key.value())?;
                if archive_seq <= cut {
                    continue;
                }
                if position > newer_limit {
                    before = Some(MessageArchiveCursor {
                        created_at_ms,
                        archive_seq,
                    });
                    break;
                }
                position += 1;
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
        let read = self.store.database().begin_read()?;
        let global = load_global_usage_in_read(&read)?;
        let conversation =
            load_conversation_usage_in_read(&read, conversation_key(account_id, peer_account_id))?
                .unwrap_or_default();
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?;
        Ok(MessageArchiveUsage {
            total_messages: global.records,
            total_encoded_bytes: global.bytes,
            conversation_messages: conversation
                .records
                .saturating_sub(cleared.remaining_records),
            conversation_encoded_bytes: conversation.bytes.saturating_sub(cleared.remaining_bytes),
            conversation_incoming_attachment_bytes: conversation.incoming_attachment_bytes,
        })
    }

    /// The ciphertext bytes the files of this peer's incoming DMs declare, counting only the
    /// messages this device admitted at or after `since_ms` and not cleared from the chat: what
    /// the automatic-download budget reads. Walks the conversation newest first by archive
    /// sequence (admission order) and stops at the first message admitted before `since_ms`, so
    /// the work is the window's messages, never the whole history.
    pub fn incoming_attachment_bytes_since(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        since_ms: u64,
    ) -> Result<u64, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
        let records = read.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let attachments = read.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
        let cut = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?
        .through_seq;
        let (start, end) = conversation_index_range(account_id, peer_account_id);
        let mut total = 0_u64;
        for row in index.range(start.as_slice()..=end.as_slice())?.rev() {
            let (key, _) = row?;
            let (_, _, archive_seq) = decode_conversation_index_key(key.value())?;
            if archive_seq <= cut {
                break;
            }
            let Some(value) = records.get(record_key(account_id, archive_seq).as_slice())? else {
                continue;
            };
            let message = decode_record(account_id, archive_seq, value.value())?;
            if message.admitted_at_ms < since_ms {
                break;
            }
            if message.direction == LocalMessageDirection::Incoming {
                total = total.saturating_add(super::attachments::delivery_attachment_bytes(
                    &attachments,
                    account_id,
                    message.delivery_id,
                )?);
            }
        }
        Ok(total)
    }

    pub fn mark_read_through(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        archive_seq: u64,
    ) -> Result<u64, MessageArchiveStoreError> {
        self.mark_read_through_with_outcome(account_id, peer_account_id, archive_seq)
            .map(|(sequence, _)| sequence)
    }

    pub fn mark_read_through_with_outcome(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        archive_seq: u64,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        self.mark_read_through_with_outcome_at(
            account_id,
            peer_account_id,
            archive_seq,
            super::sibling_changes::local_now_ms()?,
            false,
        )
    }

    /// Marks the conversation read through the incoming DM at `archive_seq`. With
    /// `carry_to_siblings` (P-SIBLING-MAILBOX-CARRIER), a read marker this moves notes its
    /// sibling carrier intent in the same write.
    pub fn mark_read_through_with_outcome_at(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        archive_seq: u64,
        now_ms: u64,
        carry_to_siblings: bool,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        self.mark_read_with_author(
            account_id,
            peer_account_id,
            archive_seq,
            now_ms,
            carry_to_siblings,
            None,
        )
    }
    pub(crate) fn mark_read_with_author(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        archive_seq: u64,
        now_ms: u64,
        carry_to_siblings: bool,
        own_author: Option<&crate::mailbox::send_intent::OwnHistoryAuthor<'_>>,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        if archive_seq == 0 {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        let write = crate::durable_write(&self.store.database())?;
        let record_key = record_key(account_id, archive_seq);
        let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
        let record = records
            .get(record_key.as_slice())?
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
        let mut cursors = write.open_table(schema::MESSAGE_ARCHIVE_READ_CURSORS)?;
        let current = cursors
            .get(key.as_slice())?
            .map(|value| value.value())
            .unwrap_or(0);
        let next = current.max(archive_seq);
        let carrier = carry_to_siblings
            .then(|| super::carrier::carrier_mark_in_write(&write))
            .transpose()?;
        let previous_time = write
            .open_table(schema::MESSAGE_ARCHIVE_READ_THROUGH_MS)?
            .get(key.as_slice())?
            .map(|value| value.value());
        let max_allowed = now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        let previous_time = previous_time.filter(|through| *through <= max_allowed);
        let tip = super::sibling_changes::incoming_tip_in_write(&write, key)?;
        if next == current
            && tip.is_some_and(|tip| {
                tip.grounded
                    && next >= tip.seq
                    && previous_time.is_some_and(|through| through >= tip.prefix_max_created_ms)
            })
        {
            return Ok((current, false));
        }
        cursors.insert(key.as_slice(), next)?;
        drop(cursors);
        crate::mailbox::receipt_intent::note_read_in_write(
            &write,
            account_id,
            peer_account_id,
            current,
            next,
        )
        .map_err(|error| match error {
            crate::mailbox::MailboxError::Store(error) => MessageArchiveStoreError::Store(error),
            _ => MessageArchiveStoreError::InvalidRecord,
        })?;
        // The conversation's incoming tip (schema 98) answers a mark that covers every admitted
        // incoming message without decoding one: no admitted incoming can exist past the tip's
        // sequence, since admissions and this mark serialize on the write lock. A missing or
        // ungrounded tip (a conversation older than the tip table), or a mark of an older
        // message below the tip, takes the exact scan; a scan that reaches the tip's sequence
        // grounds the tip, so the fallback runs once per conversation.
        let through = match tip {
            Some(tip) if tip.grounded && next >= tip.seq => tip.prefix_max_created_ms,
            Some(tip) if tip.grounded => super::sibling_changes::incoming_prefix_time_in_write(
                &write,
                account_id,
                peer_account_id,
                0,
                next,
            )?,
            _ => super::sibling_changes::rebuild_incoming_tip_and_prefix_in_write(
                &write,
                account_id,
                peer_account_id,
                next,
            )?,
        };
        let through = through.max(previous_time.unwrap_or(0)).min(max_allowed);
        let shared_changed = super::sibling_changes::read_through_in_write(
            &write,
            account_id,
            peer_account_id,
            through,
            max_allowed,
        )?;
        if let Some(mark) = carrier {
            super::carrier::note_subject_in_write(
                &write,
                mark,
                LogSubject::Read {
                    account_id,
                    peer_account_id,
                },
                now_ms,
            )?;
        }
        if let Some(author) = own_author {
            super::carrier::mailbox::stage_read_marker_in_write(
                self.store,
                &write,
                author,
                account_id,
                peer_account_id,
            )?;
        }
        write.commit()?;
        Ok((next, next != current || shared_changed))
    }

    pub fn clear_conversation(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<u64, MessageArchiveStoreError> {
        self.clear_conversation_with_outcome(account_id, peer_account_id)
            .map(|(removed, _)| removed)
    }

    pub fn clear_conversation_with_outcome(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        self.clear_conversation_with_outcome_at(
            account_id,
            peer_account_id,
            super::sibling_changes::local_now_ms()?,
        )
    }
}

impl MessageArchiveRepository<'_> {
    /// #37: the newest stamp the conversation with `peer_account_id` shows at `due_ms` (this
    /// device's time plus the skew bound), or its clear floor when that is newer and due: what
    /// a new message's stamp follows, so a message written after a clear is never under the
    /// device-local floor. Cleared index rows are ignored until reclamation removes them.
    pub fn newest_shown_created_at(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        due_ms: u64,
    ) -> Result<Option<u64>, MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        let read = self.store.database().begin_read()?;
        let timeline = read.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        let (start, _) = timeline_range(account_id, peer_account_id);
        let due = timeline_key(account_id, peer_account_id, due_ms, u64::MAX);
        let cleared = super::local_clear::boundary(
            &read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account_id,
            peer_account_id,
        )?;
        let mut newest = None;
        let empty = cleared.through_seq != 0
            && load_conversation_usage_in_read(
                &read,
                conversation_key(account_id, peer_account_id),
            )?
            .unwrap_or_default()
            .records
                == cleared.remaining_records;
        if !empty {
            for row in timeline.range(start.as_slice()..=due.as_slice())?.rev() {
                let (key, _) = row?;
                let (_, _, time, seq) = decode_timeline_key(key.value())?;
                if seq > cleared.through_seq {
                    newest = Some(time);
                    break;
                }
            }
        }
        let floor = read
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?
            .get(conversation_key(account_id, peer_account_id).as_slice())?
            .map(|value| value.value())
            .filter(|floor| *floor <= due_ms);
        Ok(newest.max(floor))
    }
}
