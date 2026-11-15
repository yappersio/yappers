//! A local clear commits its visibility boundary first; bounded batches reclaim the sealed rows.
use super::{
    codec::{checksum, decode_record},
    keys::*,
    model::*,
    usage::*,
};
use crate::schema;
use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

const BATCH: usize = 64;
pub(super) const REVISION_KEY: &[u8] = b"local-clear-revision";
const CONTEXT: &str = "hub.message-archive-local-clear.v1";
#[derive(Clone, Copy, Default)]
pub(crate) struct Boundary {
    pub(crate) through_seq: u64,
    pub(crate) remaining_records: u64,
    pub(crate) remaining_bytes: u64,
}
impl Boundary {
    fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(56);
        for value in [
            self.through_seq,
            self.remaining_records,
            self.remaining_bytes,
        ] {
            bytes.extend_from_slice(&value.to_be_bytes());
        }
        let hash = checksum(CONTEXT, &bytes);
        bytes.extend_from_slice(hash.as_bytes());
        bytes
    }
    fn decode(bytes: &[u8]) -> Result<Self, MessageArchiveStoreError> {
        if bytes.len() != 56 || checksum(CONTEXT, &bytes[..24]).as_bytes() != &bytes[24..] {
            return Err(MessageArchiveStoreError::Corrupt(
                "invalid local clear boundary",
            ));
        }
        let value = Self {
            through_seq: u64::from_be_bytes(bytes[..8].try_into().unwrap()),
            remaining_records: u64::from_be_bytes(bytes[8..16].try_into().unwrap()),
            remaining_bytes: u64::from_be_bytes(bytes[16..24].try_into().unwrap()),
        };
        if value.through_seq == 0 || (value.remaining_records == 0) != (value.remaining_bytes == 0)
        {
            return Err(MessageArchiveStoreError::Corrupt(
                "invalid local clear counters",
            ));
        }
        Ok(value)
    }
}
pub(crate) fn boundary(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account: AccountId,
    peer: AccountId,
) -> Result<Boundary, MessageArchiveStoreError> {
    Ok(table
        .get(conversation_key(account, peer).as_slice())?
        .map(|row| Boundary::decode(row.value()))
        .transpose()?
        .unwrap_or_default())
}

fn snapshot_floor(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    now_ms: u64,
) -> Result<u64, MessageArchiveStoreError> {
    let key = conversation_key(account, peer);
    let (start, end) = timeline_range(account, peer);
    let ahead = now_ms.saturating_add(hub_core::message_clock::FLOOR_AHEAD_MS);
    let due = timeline_key(account, peer, ahead, u64::MAX);
    let floor = {
        let timeline = write.open_table(schema::MESSAGE_ARCHIVE_TIMELINE)?;
        let newest = timeline
            .range(start.as_slice()..=end.as_slice())?
            .next_back()
            .transpose()?
            .map(|(key, _)| decode_timeline_key(key.value()))
            .transpose()?
            .map_or(0, |(_, _, time, _)| time);
        let shown = timeline
            .range(start.as_slice()..=due.as_slice())?
            .next_back()
            .transpose()?
            .map(|(key, _)| decode_timeline_key(key.value()))
            .transpose()?
            .map_or(0, |(_, _, time, _)| time);
        let prior = write
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?
            .get(key.as_slice())?
            .map_or(0, |row| row.value());
        newest
            .min(now_ms)
            .max(shown)
            .max(if prior <= ahead { prior } else { 0 })
    };
    Ok(floor)
}

fn select_records(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    through_seq: u64,
) -> Result<Vec<RecordMetadata>, MessageArchiveStoreError> {
    let begin = conversation_index_key(account, peer, 0);
    let finish = conversation_index_key(account, peer, through_seq);
    let index = write.open_table(schema::MESSAGE_ARCHIVE_CONVERSATIONS)?;
    let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
    let mut selected = Vec::with_capacity(BATCH);
    for row in index
        .range(begin.as_slice()..=finish.as_slice())?
        .take(BATCH)
    {
        let (key, marker) = row?;
        let (_, _, seq) = decode_conversation_index_key(key.value())?;
        let raw = records.get(record_key(account, seq).as_slice())?.ok_or(
            MessageArchiveStoreError::Corrupt("local clear record missing"),
        )?;
        let message = decode_record(account, seq, raw.value())?;
        if message.peer_account_id != peer
            || message.delivery_id != decode_delivery_marker(marker.value())?
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        selected.push(metadata_from_record(&message, raw.value().len() as u64));
    }
    Ok(selected)
}

impl MessageArchiveRepository<'_> {
    /// Device-only: no history-log row or own-history carrier is authored.
    pub fn clear_conversation_with_outcome_at(
        &self,
        account: AccountId,
        peer: AccountId,
        now_ms: u64,
    ) -> Result<(u64, bool), MessageArchiveStoreError> {
        validate_conversation(account, peer)?;
        if now_ms == 0 {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        let write = crate::durable_write(&self.store.database())?;
        let key = conversation_key(account, peer);
        let usage = load_conversation_usage_in_write(&write, key)?;
        let previous = boundary(
            &write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account,
            peer,
        )?;
        let removed = usage
            .records
            .checked_sub(previous.remaining_records)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "local clear count exceeds usage",
            ))?;
        if removed == 0 {
            return Ok((0, false));
        }
        let through_seq = load_global_usage_in_write(&write)?.next_seq - 1;
        let floor = snapshot_floor(&write, account, peer, now_ms)?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)?
            .insert(key.as_slice(), floor)?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?
            .insert(
                key.as_slice(),
                Boundary {
                    through_seq,
                    remaining_records: usage.records,
                    remaining_bytes: usage.bytes,
                }
                .encode()
                .as_slice(),
            )?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?
            .insert(key.as_slice(), through_seq)?;
        write
            .open_table(schema::MESSAGE_ARCHIVE_INCOMING_TIPS)?
            .remove(key.as_slice())?;
        super::pins::remove_conversation_in_write(&write, account, peer)?;
        {
            let mut usage = write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?;
            let revision = usage
                .get(REVISION_KEY)?
                .map(|row| decode_sequence(row.value()))
                .transpose()?
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(MessageArchiveStoreError::SequenceExhausted)?;
            usage.insert(REVISION_KEY, revision.to_be_bytes().as_slice())?;
        }
        write.commit()?;
        // Small conversations finish immediately. Failure leaves the committed job for restart.
        if let Err(error) = self.reclaim_cleared_batch(account) {
            tracing::warn!(?error, "local clear reclamation deferred");
        }
        Ok((removed, true))
    }

    /// At most 64 sealed records, with no writer held between calls. Startup resumes these jobs.
    pub fn reclaim_cleared_batch(
        &self,
        account: AccountId,
    ) -> Result<(usize, bool), MessageArchiveStoreError> {
        {
            let read = self.store.database().begin_read()?;
            let start = conversation_key(account, AccountId::from_bytes([0; 32]));
            let end = conversation_key(account, AccountId::from_bytes([255; 32]));
            if read
                .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?
                .range(start.as_slice()..=end.as_slice())?
                .next()
                .transpose()?
                .is_none()
            {
                return Ok((0, false));
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let start = conversation_key(account, AccountId::from_bytes([0; 32]));
        let end = conversation_key(account, AccountId::from_bytes([255; 32]));
        let job = write
            .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?
            .range(start.as_slice()..=end.as_slice())?
            .next()
            .transpose()?
            .map(|(key, _)| decode_conversation_key(key.value()))
            .transpose()?;
        let Some((_, peer)) = job else {
            return Ok((0, false));
        };
        let key = conversation_key(account, peer);
        let state = boundary(
            &write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?,
            account,
            peer,
        )?;
        let records = select_records(&write, account, peer, state.through_seq)?;
        if records.is_empty() {
            return Err(MessageArchiveStoreError::Corrupt("empty local clear job"));
        }
        let mut global = load_global_usage_in_write(&write)?;
        let mut usage = load_conversation_usage_in_write(&write, key)?;
        for record in &records {
            remove_record_in_write(&write, record)?;
            global.remove(record.encoded_bytes)?;
            usage.remove(record.encoded_bytes)?;
        }
        persist_global_usage(&write, global)?;
        persist_conversation_usage(&write, key, usage)?;
        let more = write
            .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?
            .range(start.as_slice()..=end.as_slice())?
            .next()
            .transpose()?
            .is_some();
        write.commit()?;
        Ok((records.len(), more))
    }
}

/// Every physical removal adjusts outstanding clear work, including concurrent explicit deletes.
pub(super) fn record_removed(
    write: &redb::WriteTransaction,
    record: &RecordMetadata,
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?;
    let mut state = boundary(&table, record.account_id, record.peer_account_id)?;
    if record.archive_seq > state.through_seq {
        return Ok(());
    }
    state.remaining_records =
        state
            .remaining_records
            .checked_sub(1)
            .ok_or(MessageArchiveStoreError::Corrupt(
                "local clear record underflow",
            ))?;
    state.remaining_bytes = state
        .remaining_bytes
        .checked_sub(record.encoded_bytes)
        .ok_or(MessageArchiveStoreError::Corrupt(
            "local clear byte underflow",
        ))?;
    let key = conversation_key(record.account_id, record.peer_account_id);
    table.insert(key.as_slice(), state.encode().as_slice())?;
    drop(table);
    // Exact suppression also covers far-future originals and a later clock correction.
    write
        .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARED_DELIVERIES)?
        .insert(
            delivery_index_key(record.account_id, record.delivery_id).as_slice(),
            record.peer_account_id.as_bytes().as_slice(),
        )?;
    if state.remaining_records == 0 {
        write
            .open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEAR_JOBS)?
            .remove(key.as_slice())?;
    }
    Ok(())
}
