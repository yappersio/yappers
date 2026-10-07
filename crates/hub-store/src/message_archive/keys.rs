use hub_core::ids::{AccountId, DeliveryId, DeviceId};

use super::model::MessageArchiveStoreError;

pub(super) const ACCOUNT_BYTES: usize = AccountId::BYTE_LEN;
pub(super) const DELIVERY_BYTES: usize = DeliveryId::BYTE_LEN;
pub(super) const RECORD_KEY_BYTES: usize = ACCOUNT_BYTES + 8;
pub(super) const CONVERSATION_KEY_BYTES: usize = ACCOUNT_BYTES * 2;
pub(super) const CONVERSATION_INDEX_KEY_BYTES: usize = CONVERSATION_KEY_BYTES + 8;
pub(super) const DELIVERY_INDEX_KEY_BYTES: usize = ACCOUNT_BYTES + DELIVERY_BYTES;
pub(super) const TIMELINE_KEY_BYTES: usize = CONVERSATION_KEY_BYTES + 16;
pub(super) const LOG_ROW_KEY_BYTES: usize = 1 + 8;
pub(super) const HISTORY_CURSOR_KEY_BYTES: usize = ACCOUNT_BYTES + DeviceId::BYTE_LEN;
/// The history log table holds two key spaces: each row under its `history_seq`, and each
/// subject's current row under the subject.
const LOG_ROW_TAG: u8 = 1;
const LOG_SUBJECT_TAG: u8 = 2;

pub(super) fn record_key(account_id: AccountId, archive_seq: u64) -> [u8; RECORD_KEY_BYTES] {
    let mut key = [0; RECORD_KEY_BYTES];
    key[..ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[ACCOUNT_BYTES..].copy_from_slice(&archive_seq.to_be_bytes());
    key
}

pub(super) fn decode_record_key(key: &[u8]) -> Result<(AccountId, u64), MessageArchiveStoreError> {
    if key.len() != RECORD_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let account_id = AccountId::from_bytes(
        key[..ACCOUNT_BYTES]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    let archive_seq = u64::from_be_bytes(
        key[ACCOUNT_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    if archive_seq == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((account_id, archive_seq))
}

pub(super) fn conversation_key(
    account_id: AccountId,
    peer_account_id: AccountId,
) -> [u8; CONVERSATION_KEY_BYTES] {
    let mut key = [0; CONVERSATION_KEY_BYTES];
    key[..ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[ACCOUNT_BYTES..].copy_from_slice(peer_account_id.as_bytes());
    key
}

pub(super) fn decode_conversation_key(
    key: &[u8],
) -> Result<(AccountId, AccountId), MessageArchiveStoreError> {
    if key.len() != CONVERSATION_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let account_id = AccountId::from_bytes(
        key[..ACCOUNT_BYTES]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    let peer_account_id = AccountId::from_bytes(
        key[ACCOUNT_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    validate_conversation(account_id, peer_account_id)?;
    Ok((account_id, peer_account_id))
}

pub(super) fn conversation_index_key(
    account_id: AccountId,
    peer_account_id: AccountId,
    archive_seq: u64,
) -> [u8; CONVERSATION_INDEX_KEY_BYTES] {
    let mut key = [0; CONVERSATION_INDEX_KEY_BYTES];
    key[..CONVERSATION_KEY_BYTES].copy_from_slice(&conversation_key(account_id, peer_account_id));
    key[CONVERSATION_KEY_BYTES..].copy_from_slice(&archive_seq.to_be_bytes());
    key
}

pub(super) fn conversation_index_range(
    account_id: AccountId,
    peer_account_id: AccountId,
) -> (
    [u8; CONVERSATION_INDEX_KEY_BYTES],
    [u8; CONVERSATION_INDEX_KEY_BYTES],
) {
    (
        conversation_index_key(account_id, peer_account_id, 0),
        conversation_index_key(account_id, peer_account_id, u64::MAX),
    )
}

pub(super) fn decode_conversation_index_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, u64), MessageArchiveStoreError> {
    if key.len() != CONVERSATION_INDEX_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let (account_id, peer_account_id) = decode_conversation_key(&key[..CONVERSATION_KEY_BYTES])?;
    let archive_seq = u64::from_be_bytes(
        key[CONVERSATION_KEY_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    if archive_seq == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((account_id, peer_account_id, archive_seq))
}

/// A conversation's timeline row: account, peer, then creation time and archive sequence, so a
/// conversation pages by when its messages were written and backfilled ones land in place.
pub(super) fn timeline_key(
    account_id: AccountId,
    peer_account_id: AccountId,
    created_at_ms: u64,
    archive_seq: u64,
) -> [u8; TIMELINE_KEY_BYTES] {
    let mut key = [0; TIMELINE_KEY_BYTES];
    key[..CONVERSATION_KEY_BYTES].copy_from_slice(&conversation_key(account_id, peer_account_id));
    key[CONVERSATION_KEY_BYTES..CONVERSATION_KEY_BYTES + 8]
        .copy_from_slice(&created_at_ms.to_be_bytes());
    key[CONVERSATION_KEY_BYTES + 8..].copy_from_slice(&archive_seq.to_be_bytes());
    key
}

pub(super) fn timeline_range(
    account_id: AccountId,
    peer_account_id: AccountId,
) -> ([u8; TIMELINE_KEY_BYTES], [u8; TIMELINE_KEY_BYTES]) {
    (
        timeline_key(account_id, peer_account_id, 0, 0),
        timeline_key(account_id, peer_account_id, u64::MAX, u64::MAX),
    )
}

pub(super) fn decode_timeline_key(
    key: &[u8],
) -> Result<(AccountId, AccountId, u64, u64), MessageArchiveStoreError> {
    if key.len() != TIMELINE_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let (account_id, peer_account_id) = decode_conversation_key(&key[..CONVERSATION_KEY_BYTES])?;
    let created_at_ms = u64::from_be_bytes(
        key[CONVERSATION_KEY_BYTES..CONVERSATION_KEY_BYTES + 8]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    let archive_seq = u64::from_be_bytes(
        key[CONVERSATION_KEY_BYTES + 8..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    if created_at_ms == 0 || archive_seq == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok((account_id, peer_account_id, created_at_ms, archive_seq))
}

pub(super) fn log_row_key(history_seq: u64) -> [u8; LOG_ROW_KEY_BYTES] {
    let mut key = [0; LOG_ROW_KEY_BYTES];
    key[0] = LOG_ROW_TAG;
    key[1..].copy_from_slice(&history_seq.to_be_bytes());
    key
}

/// Whether `key` lies in the row key space of the history log table, not its subject index.
pub(super) fn is_log_row_key(key: &[u8]) -> bool {
    key.first() == Some(&LOG_ROW_TAG)
}

pub(super) fn decode_log_row_key(key: &[u8]) -> Result<u64, MessageArchiveStoreError> {
    if key.len() != LOG_ROW_KEY_BYTES || key[0] != LOG_ROW_TAG {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let history_seq = u64::from_be_bytes(
        key[1..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    if history_seq == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(history_seq)
}

/// The subject index key of an encoded log subject.
pub(super) fn log_subject_key(subject: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(1 + subject.len());
    key.push(LOG_SUBJECT_TAG);
    key.extend_from_slice(subject);
    key
}

/// The encoded subject of a subject index key.
pub(super) fn decode_log_subject_key(key: &[u8]) -> Result<&[u8], MessageArchiveStoreError> {
    match key.split_first() {
        Some((&LOG_SUBJECT_TAG, subject)) => Ok(subject),
        _ => Err(MessageArchiveStoreError::InvalidRecord),
    }
}

/// This device's cursor into one sibling's history log, by account and sibling device.
pub(super) fn history_cursor_key(
    account_id: AccountId,
    device_id: DeviceId,
) -> [u8; HISTORY_CURSOR_KEY_BYTES] {
    let mut key = [0; HISTORY_CURSOR_KEY_BYTES];
    key[..ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[ACCOUNT_BYTES..].copy_from_slice(device_id.as_bytes());
    key
}

pub(super) fn delivery_index_key(
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> [u8; DELIVERY_INDEX_KEY_BYTES] {
    let mut key = [0; DELIVERY_INDEX_KEY_BYTES];
    key[..ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[ACCOUNT_BYTES..].copy_from_slice(delivery_id.as_bytes());
    key
}

pub(super) fn decode_delivery_marker(value: &[u8]) -> Result<DeliveryId, MessageArchiveStoreError> {
    Ok(DeliveryId::from_bytes(
        value
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    ))
}

pub(super) fn decode_sequence(value: &[u8]) -> Result<u64, MessageArchiveStoreError> {
    let sequence = u64::from_be_bytes(
        value
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
    );
    if sequence == 0 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(sequence)
}

pub(super) fn validate_conversation(
    account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<(), MessageArchiveStoreError> {
    if account_id == peer_account_id {
        return Err(MessageArchiveStoreError::InvalidConversation);
    }
    Ok(())
}
