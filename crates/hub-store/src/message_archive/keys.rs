use hub_core::ids::{AccountId, DeliveryId};

use super::model::MessageArchiveStoreError;

pub(super) const ACCOUNT_BYTES: usize = AccountId::BYTE_LEN;
pub(super) const DELIVERY_BYTES: usize = DeliveryId::BYTE_LEN;
pub(super) const RECORD_KEY_BYTES: usize = ACCOUNT_BYTES + 8;
pub(super) const CONVERSATION_KEY_BYTES: usize = ACCOUNT_BYTES * 2;
pub(super) const CONVERSATION_INDEX_KEY_BYTES: usize = CONVERSATION_KEY_BYTES + 8;
pub(super) const DELIVERY_INDEX_KEY_BYTES: usize = ACCOUNT_BYTES + DELIVERY_BYTES;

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
