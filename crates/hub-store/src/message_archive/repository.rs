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
        conversation_key, decode_delivery_marker, decode_sequence, decode_timeline_key,
        delivery_index_key, record_key, timeline_key, timeline_range, validate_conversation,
    },
    model::{
        ArchivedMessage, MAX_MESSAGE_ARCHIVE_PAGE, MessageArchiveCursor, MessageArchivePage,
        MessageArchiveRepository, MessageArchiveStoreError, MessageArchiveUsage,
    },
    usage::{
        conversation_records_in_write, load_conversation_usage_in_read, load_global_usage_in_read,
    },
};

/// LOW-1: how many rows dated past the due bound a conversation page looks at for this
/// account's own DMs ([`MessageArchiveRepository::page`]).
const OWN_AHEAD_ROWS: usize = MAX_MESSAGE_ARCHIVE_PAGE;

impl MessageArchiveRepository<'_> {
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
        let mut has_more = false;
        for row in records.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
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
        if let Some(ahead_end) = ahead_end {
            let mut own = Vec::new();
            for row in timeline
                .range::<&[u8]>((Bound::Excluded(due.as_slice()), ahead_end))?
                .take(OWN_AHEAD_ROWS)
            {
                let (key, delivery) = row?;
                let message = message_of(key.value(), delivery.value())?;
                if message.direction == LocalMessageDirection::Outgoing {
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
        if !has_more {
            let rows = match before {
                Some(end) if end <= due => timeline.range(start.as_slice()..end.as_slice()),
                _ => timeline.range(start.as_slice()..=due.as_slice()),
            }?;
            for row in rows.rev() {
                let (key, delivery) = row?;
                let message = message_of(key.value(), delivery.value())?;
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

    /// The DM `account_id` archived under `delivery_id` (test round 1, T20),
    /// in whichever conversation it lies: one point read of the delivery
    /// index and one of its record. `None` when none is archived -- never
    /// received, or its conversation cleared.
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
            // The target's own row first, then its newer neighbours: the one
            // just past the newest the page keeps bounds the page.
            for (position, row) in timeline
                .range(start.as_slice()..=end.as_slice())?
                .enumerate()
            {
                let (key, _) = row?;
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
        let read = self.store.database().begin_read()?;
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
            super::carrier::mailbox::stage_marker_in_write(
                self.store,
                &write,
                author,
                account_id,
                peer_account_id,
                true,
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
            false,
        )
    }

    /// Clears the conversation through its newest message. With `carry_to_siblings`
    /// (P-SIBLING-MAILBOX-CARRIER), a clear that changed something notes its sibling carrier
    /// intent in the same write.
    pub fn clear_conversation_with_outcome_at(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        now_ms: u64,
        carry_to_siblings: bool,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        self.clear_with_author(account_id, peer_account_id, now_ms, carry_to_siblings, None)
    }
    pub(crate) fn clear_with_author(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        now_ms: u64,
        carry_to_siblings: bool,
        own_author: Option<&crate::mailbox::send_intent::OwnHistoryAuthor<'_>>,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        validate_conversation(account_id, peer_account_id)?;
        let write = crate::durable_write(&self.store.database())?;
        let carrier = carry_to_siblings
            .then(|| super::carrier::carrier_mark_in_write(&write))
            .transpose()?;
        let records = conversation_records_in_write(&write, account_id, peer_account_id)?;
        // D1-02: the floor the siblings and later copies are cleared through covers the
        // messages the conversation shows now that are stamped a little ahead, up to the causal
        // floor a new message's stamp reaches (`hub_core::message_clock::FLOOR_AHEAD_MS`), or
        // the clear would let an identical copy of such a cleared message back. Past that, a
        // message written after the clear could stamp under the floor and be dropped as
        // cleared, so a message stamped further ahead, or not shown yet, never moves the
        // floor past this device's clock.
        let ahead_ms = now_ms.saturating_add(hub_core::message_clock::FLOOR_AHEAD_MS);
        let (removed, changed) =
            if let Some(newest) = records.iter().map(|record| record.created_at_ms).max() {
                let shown = records
                    .iter()
                    .map(|record| record.created_at_ms)
                    .filter(|created_at_ms| *created_at_ms <= ahead_ms)
                    .max()
                    .unwrap_or(0);
                super::sibling_changes::clear_snapshot_in_write(
                    &write,
                    account_id,
                    peer_account_id,
                    newest.min(now_ms).max(shown),
                    records
                        .iter()
                        .map(|record| record.archive_seq)
                        .max()
                        .unwrap_or(0),
                    ahead_ms,
                )?
            } else {
                (0, false)
            };
        if let Some(mark) = carrier {
            super::carrier::note_subject_in_write(
                &write,
                mark,
                LogSubject::Clear {
                    account_id,
                    peer_account_id,
                },
                now_ms,
            )?;
        }
        if let Some(author) = own_author {
            super::carrier::mailbox::stage_marker_in_write(
                self.store,
                &write,
                author,
                account_id,
                peer_account_id,
                false,
            )?;
        }
        write.commit()?;
        Ok((removed, changed))
    }
}

impl MessageArchiveRepository<'_> {
    /// #37: the newest stamp the conversation with `peer_account_id` shows at `due_ms` (this
    /// device's time plus the skew bound), or its clear floor when that is newer and due: what
    /// a new message's stamp follows, so a message written after a clear is never under the
    /// floor its siblings drop copies through (D1-02). One bounded reverse read of the
    /// timeline's keys and one floor read.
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
        let newest = timeline
            .range(start.as_slice()..=due.as_slice())?
            .next_back()
            .transpose()?;
        let newest = newest
            .map(|(key, _)| {
                decode_timeline_key(key.value()).map(|(_, _, created_at_ms, _)| created_at_ms)
            })
            .transpose()?;
        let floor = read
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?
            .get(conversation_key(account_id, peer_account_id).as_slice())?
            .map(|value| value.value())
            .filter(|floor| *floor <= due_ms);
        Ok(newest.max(floor))
    }
}
