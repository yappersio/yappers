use hub_core::{
    dm_history::{DM_HISTORY_LOG_ID_BYTES, DmHistoryLogId},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
};
use hub_crypto::{LocalMessageDirection, MAX_SEALED_LOCAL_MESSAGE_BYTES, SealedLocalMessage};

use super::model::{
    ArchivedMessage, ArchivedMessageBody, ArchivedMessageOrigin, ConversationUsage, GlobalUsage,
    LogMeta, MessageArchiveStoreError,
};

const VALUE_VERSION: u16 = 1;
/// The row frame version (`crate::canonical_value`) of an archive record. A record's body is
/// `flags (1) ++ origin (1) ++ header ++ [answered delivery id] ++ sealed length (4) ++ sealed
/// ++ checksum`, the checksum covering everything before it. The baseline layout includes the
/// origin byte (#182); no older record shape is read (unreleased, fresh start).
const RECORD_VERSION: u16 = 1;
/// [`RECORD_VERSION`] flag: the record answers another DM (test round 1, T20), and carries the
/// answered delivery's id after `admitted_at_ms`.
const RECORD_FLAG_REPLY: u8 = 1;
/// [`RECORD_VERSION`] flag: the sealed body is [`ArchivedMessageBody::Attachments`] (test round
/// 1, T29h), not text.
const RECORD_FLAG_ATTACHMENTS: u8 = 2;
/// [`RECORD_VERSION`] flag: the sealed body is [`ArchivedMessageBody::Gif`], a DM carrying one
/// GIPHY reference. Exactly one body flag is set.
const RECORD_FLAG_GIF: u8 = 4;
pub(super) const CHECKSUM_BYTES: usize = 32;
const RECORD_HEADER_BYTES: usize = 1
    + 1
    + DeviceId::BYTE_LEN
    + 4
    + AccountId::BYTE_LEN
    + 1
    + DeliveryId::BYTE_LEN
    + PacketId::BYTE_LEN
    + 8
    + 8
    + 4;
const MAX_RECORD_BODY_BYTES: usize =
    RECORD_HEADER_BYTES + DeliveryId::BYTE_LEN + MAX_SEALED_LOCAL_MESSAGE_BYTES + CHECKSUM_BYTES;
const RECORD_CHECKSUM_CONTEXT: &str = "hub.message-archive-record.v1";
const GLOBAL_USAGE_CHECKSUM_CONTEXT: &str = "hub.message-archive-global-usage.v1";
const CONVERSATION_USAGE_CHECKSUM_CONTEXT: &str = "hub.message-archive-conversation-usage.v1";
const LOG_META_CHECKSUM_CONTEXT: &str = "hub.message-archive-log-meta.v1";
const HISTORY_CURSOR_CHECKSUM_CONTEXT: &str = "hub.message-archive-history-cursor.v1";
const LOG_META_BYTES: usize = 2 + DM_HISTORY_LOG_ID_BYTES + 8 + CHECKSUM_BYTES;
const HISTORY_CURSOR_BYTES: usize = 2 + 4 + DM_HISTORY_LOG_ID_BYTES + 8 + CHECKSUM_BYTES;

#[cfg(test)]
thread_local! {
    /// Test-only: how many archive records [`decode_record`] decoded on this thread since the
    /// last [`take_records_decoded`]. The budget tests of a hot path read it, in the
    /// `KNOWN_ROOMS_ROWS_READ` style.
    static MESSAGE_ARCHIVE_RECORDS_DECODED: std::cell::Cell<u64> = const {
        std::cell::Cell::new(0)
    };
}

/// Test-only: what [`MESSAGE_ARCHIVE_RECORDS_DECODED`] counted on this thread, starting the
/// count afresh.
#[cfg(test)]
pub(super) fn take_records_decoded() -> u64 {
    MESSAGE_ARCHIVE_RECORDS_DECODED.take()
}

/// This device's cursor into one sibling's history log: the sibling's device generation and log,
/// and the newest sequence of that log this device admitted through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StoredHistoryCursor {
    pub device_generation: u32,
    pub log_id: DmHistoryLogId,
    pub seq: u64,
}

pub(super) fn encode_record(
    message: &ArchivedMessage,
) -> Result<Vec<u8>, MessageArchiveStoreError> {
    let sealed = message.sealed.encode()?;
    let sealed_len =
        u32::try_from(sealed.len()).map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    let mut body = Vec::with_capacity(
        RECORD_HEADER_BYTES + DeliveryId::BYTE_LEN + sealed.len() + CHECKSUM_BYTES,
    );
    let mut flags = 0;
    if message.reply_to.is_some() {
        flags |= RECORD_FLAG_REPLY;
    }
    match message.body {
        ArchivedMessageBody::Text => {}
        ArchivedMessageBody::Attachments => flags |= RECORD_FLAG_ATTACHMENTS,
        ArchivedMessageBody::Gif => flags |= RECORD_FLAG_GIF,
    }
    body.push(flags);
    body.push(message.origin.code());
    body.extend_from_slice(message.device_id.as_bytes());
    body.extend_from_slice(&message.device_generation.to_be_bytes());
    body.extend_from_slice(message.peer_account_id.as_bytes());
    body.push(direction_code(message.direction));
    body.extend_from_slice(message.delivery_id.as_bytes());
    body.extend_from_slice(message.packet_id.as_bytes());
    body.extend_from_slice(&message.created_at_ms.to_be_bytes());
    body.extend_from_slice(&message.admitted_at_ms.to_be_bytes());
    if let Some(reply_to) = message.reply_to {
        body.extend_from_slice(reply_to.as_bytes());
    }
    body.extend_from_slice(&sealed_len.to_be_bytes());
    body.extend_from_slice(&sealed);
    let checksum = checksum(RECORD_CHECKSUM_CONTEXT, &body);
    body.extend_from_slice(checksum.as_bytes());
    crate::canonical_value::frame(RECORD_VERSION, &body, MAX_RECORD_BODY_BYTES)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)
}

pub(crate) fn decode_record(
    account_id: AccountId,
    archive_seq: u64,
    encoded: &[u8],
) -> Result<ArchivedMessage, MessageArchiveStoreError> {
    #[cfg(test)]
    MESSAGE_ARCHIVE_RECORDS_DECODED.with(|count| count.set(count.get() + 1));
    let encoded = crate::canonical_value::body(encoded, RECORD_VERSION, MAX_RECORD_BODY_BYTES)
        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
    if encoded.len() < RECORD_HEADER_BYTES + CHECKSUM_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(RECORD_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    let flags = reader.u8()?;
    let body_flags = flags & (RECORD_FLAG_ATTACHMENTS | RECORD_FLAG_GIF);
    if flags & !(RECORD_FLAG_REPLY | RECORD_FLAG_ATTACHMENTS | RECORD_FLAG_GIF) != 0
        || body_flags == RECORD_FLAG_ATTACHMENTS | RECORD_FLAG_GIF
        || archive_seq == 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let origin = ArchivedMessageOrigin::from_code(reader.u8()?)
        .ok_or(MessageArchiveStoreError::InvalidRecord)?;
    let has_reply = flags & RECORD_FLAG_REPLY != 0;
    let body = match body_flags {
        RECORD_FLAG_ATTACHMENTS => ArchivedMessageBody::Attachments,
        RECORD_FLAG_GIF => ArchivedMessageBody::Gif,
        _ => ArchivedMessageBody::Text,
    };
    let device_id = DeviceId::from_bytes(reader.array()?);
    let device_generation = reader.u32()?;
    let peer_account_id = AccountId::from_bytes(reader.array()?);
    let direction = decode_direction(reader.u8()?)?;
    let delivery_id = DeliveryId::from_bytes(reader.array()?);
    let packet_id = PacketId::from_bytes(reader.array()?);
    let created_at_ms = reader.u64()?;
    let admitted_at_ms = reader.u64()?;
    let reply_to = if has_reply {
        let reply_to = DeliveryId::from_bytes(reader.array()?);
        if reply_to.as_bytes() == &[0; DeliveryId::BYTE_LEN] || reply_to == delivery_id {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Some(reply_to)
    } else {
        None
    };
    let sealed_len = reader.u32()? as usize;
    if sealed_len > MAX_SEALED_LOCAL_MESSAGE_BYTES || reader.remaining() != sealed_len {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let sealed = SealedLocalMessage::decode(reader.take(sealed_len)?)?;
    if device_generation == 0
        || created_at_ms == 0
        || admitted_at_ms == 0
        || account_id == peer_account_id
        || reader.remaining() != 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(ArchivedMessage {
        account_id,
        device_id,
        device_generation,
        peer_account_id,
        direction,
        delivery_id,
        packet_id,
        created_at_ms,
        admitted_at_ms,
        archive_seq,
        reply_to,
        body,
        origin,
        sealed,
    })
}

pub(super) fn encode_global_usage(usage: GlobalUsage) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(2 + (4 * 8) + CHECKSUM_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&usage.next_seq.to_be_bytes());
    encoded.extend_from_slice(&usage.last_admitted_at_ms.to_be_bytes());
    encoded.extend_from_slice(&usage.records.to_be_bytes());
    encoded.extend_from_slice(&usage.bytes.to_be_bytes());
    let checksum = checksum(GLOBAL_USAGE_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

pub(super) fn decode_global_usage(encoded: &[u8]) -> Result<GlobalUsage, MessageArchiveStoreError> {
    if encoded.len() != 2 + (4 * 8) + CHECKSUM_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(GLOBAL_USAGE_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes()
        != &encoded[body_len..]
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let usage = GlobalUsage {
        next_seq: reader.u64()?,
        last_admitted_at_ms: reader.u64()?,
        records: reader.u64()?,
        bytes: reader.u64()?,
    };
    if usage.next_seq == 0 || reader.remaining() != 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(usage)
}

pub(super) fn encode_conversation_usage(usage: ConversationUsage) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(2 + (5 * 8) + CHECKSUM_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&usage.records.to_be_bytes());
    encoded.extend_from_slice(&usage.bytes.to_be_bytes());
    encoded.extend_from_slice(&usage.incoming_records.to_be_bytes());
    encoded.extend_from_slice(&usage.incoming_bytes.to_be_bytes());
    encoded.extend_from_slice(&usage.incoming_attachment_bytes.to_be_bytes());
    let checksum = checksum(CONVERSATION_USAGE_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

pub(super) fn decode_conversation_usage(
    encoded: &[u8],
) -> Result<ConversationUsage, MessageArchiveStoreError> {
    if encoded.len() != 2 + (5 * 8) + CHECKSUM_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(CONVERSATION_USAGE_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes()
        != &encoded[body_len..]
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let usage = ConversationUsage {
        records: reader.u64()?,
        bytes: reader.u64()?,
        incoming_records: reader.u64()?,
        incoming_bytes: reader.u64()?,
        incoming_attachment_bytes: reader.u64()?,
    };
    if usage.records == 0
        || usage.bytes == 0
        || usage.incoming_records > usage.records
        || usage.incoming_bytes > usage.bytes
        || reader.remaining() != 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(usage)
}

pub(super) fn encode_log_meta(meta: LogMeta) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(LOG_META_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&meta.log_id);
    encoded.extend_from_slice(&meta.next_seq.to_be_bytes());
    let checksum = checksum(LOG_META_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

pub(super) fn decode_log_meta(encoded: &[u8]) -> Result<LogMeta, MessageArchiveStoreError> {
    if encoded.len() != LOG_META_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(LOG_META_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes() != &encoded[body_len..]
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let meta = LogMeta {
        log_id: reader.array()?,
        next_seq: reader.u64()?,
    };
    if meta.log_id == [0; DM_HISTORY_LOG_ID_BYTES] || meta.next_seq == 0 || reader.remaining() != 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(meta)
}

pub(super) fn encode_history_cursor(cursor: StoredHistoryCursor) -> Vec<u8> {
    let mut encoded = Vec::with_capacity(HISTORY_CURSOR_BYTES);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&cursor.device_generation.to_be_bytes());
    encoded.extend_from_slice(&cursor.log_id);
    encoded.extend_from_slice(&cursor.seq.to_be_bytes());
    let checksum = checksum(HISTORY_CURSOR_CHECKSUM_CONTEXT, &encoded);
    encoded.extend_from_slice(checksum.as_bytes());
    encoded
}

pub(super) fn decode_history_cursor(
    encoded: &[u8],
) -> Result<StoredHistoryCursor, MessageArchiveStoreError> {
    if encoded.len() != HISTORY_CURSOR_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let body_len = encoded.len() - CHECKSUM_BYTES;
    if checksum(HISTORY_CURSOR_CHECKSUM_CONTEXT, &encoded[..body_len]).as_bytes()
        != &encoded[body_len..]
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let mut reader = SliceReader::new(&encoded[..body_len]);
    if reader.u16()? != VALUE_VERSION {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let cursor = StoredHistoryCursor {
        device_generation: reader.u32()?,
        log_id: reader.array()?,
        seq: reader.u64()?,
    };
    if cursor.device_generation == 0
        || cursor.log_id == [0; DM_HISTORY_LOG_ID_BYTES]
        || reader.remaining() != 0
    {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(cursor)
}

pub(super) const fn direction_code(direction: LocalMessageDirection) -> u8 {
    match direction {
        LocalMessageDirection::Incoming => 1,
        LocalMessageDirection::Outgoing => 2,
    }
}

pub(super) fn decode_direction(
    value: u8,
) -> Result<LocalMessageDirection, MessageArchiveStoreError> {
    match value {
        1 => Ok(LocalMessageDirection::Incoming),
        2 => Ok(LocalMessageDirection::Outgoing),
        _ => Err(MessageArchiveStoreError::InvalidRecord),
    }
}

pub(super) fn checksum(context: &str, bytes: &[u8]) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    hasher.update(bytes);
    hasher.finalize()
}

pub(super) struct SliceReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> SliceReader<'a> {
    pub(super) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    pub(super) fn take(&mut self, length: usize) -> Result<&'a [u8], MessageArchiveStoreError> {
        let end = self
            .offset
            .checked_add(length)
            .ok_or(MessageArchiveStoreError::InvalidRecord)?;
        let value = self
            .bytes
            .get(self.offset..end)
            .ok_or(MessageArchiveStoreError::InvalidRecord)?;
        self.offset = end;
        Ok(value)
    }

    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], MessageArchiveStoreError> {
        self.take(N)?
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)
    }

    pub(super) fn u8(&mut self) -> Result<u8, MessageArchiveStoreError> {
        Ok(self.array::<1>()?[0])
    }

    pub(super) fn u16(&mut self) -> Result<u16, MessageArchiveStoreError> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(super) fn u32(&mut self) -> Result<u32, MessageArchiveStoreError> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(super) fn u64(&mut self) -> Result<u64, MessageArchiveStoreError> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    pub(super) fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }
}
