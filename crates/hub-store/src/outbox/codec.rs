use super::*;

pub(super) fn sender_key(sender: SenderSelector) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(sender.account_id.as_bytes());
    key.extend_from_slice(sender.device_id.as_bytes());
    key.extend_from_slice(&sender.device_generation.to_be_bytes());
    key
}

pub(super) fn revision_key(delivery_id: DeliveryId, revision: u32) -> [u8; 20] {
    let mut key = [0_u8; 20];
    key[..16].copy_from_slice(delivery_id.as_bytes());
    key[16..].copy_from_slice(&revision.to_be_bytes());
    key
}

pub(super) fn payload_source_key(delivery_id: DeliveryId) -> [u8; 20] {
    revision_key(delivery_id, PAYLOAD_SOURCE_REVISION)
}

pub(super) fn encode_payload_source(source: &[u8]) -> Result<Vec<u8>, OutboxStoreError> {
    if source.is_empty() || source.len() > MAX_PAYLOAD_SOURCE_BYTES {
        return Err(OutboxStoreError::PayloadSourceTooLarge);
    }
    let length =
        u32::try_from(source.len()).map_err(|_| OutboxStoreError::PayloadSourceTooLarge)?;
    let mut bytes = Vec::with_capacity(6 + source.len());
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(source);
    Ok(bytes)
}

pub(super) fn decode_payload_source(bytes: &[u8]) -> Result<&[u8], OutboxStoreError> {
    if bytes.len() < 7 || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "outbox payload source is invalid",
        ));
    }
    let length = usize::try_from(u32::from_be_bytes(
        bytes[2..6].try_into().expect("fixed payload source length"),
    ))
    .map_err(|_| OutboxStoreError::Corrupt("outbox payload source length is invalid"))?;
    if length == 0 || length > MAX_PAYLOAD_SOURCE_BYTES || bytes.len() != 6 + length {
        return Err(OutboxStoreError::Corrupt(
            "outbox payload source length is invalid",
        ));
    }
    Ok(&bytes[6..])
}

pub(super) fn attempt_key(delivery_id: DeliveryId, attempt_number: u32) -> [u8; 20] {
    revision_key(delivery_id, attempt_number)
}

pub(super) fn encode_attempt(attempted_at_ms: u64, next_retry_at_ms: u64) -> [u8; ATTEMPT_BYTES] {
    let mut bytes = [0_u8; ATTEMPT_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&attempted_at_ms.to_be_bytes());
    bytes[10..].copy_from_slice(&next_retry_at_ms.to_be_bytes());
    bytes
}

pub(super) fn decode_attempt(bytes: &[u8]) -> Result<(u64, u64), OutboxStoreError> {
    if bytes.len() != ATTEMPT_BYTES || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "outbox attempt history value is invalid",
        ));
    }
    let attempted_at_ms = u64::from_be_bytes(bytes[2..10].try_into().expect("fixed attempt"));
    let next_retry_at_ms = u64::from_be_bytes(bytes[10..].try_into().expect("fixed attempt"));
    if next_retry_at_ms < attempted_at_ms {
        return Err(OutboxStoreError::Corrupt(
            "outbox attempt retry schedule is invalid",
        ));
    }
    Ok((attempted_at_ms, next_retry_at_ms))
}

pub(super) fn receipt_key(delivery_id: DeliveryId, revision: u32, packet_id: PacketId) -> [u8; 52] {
    let mut key = [0_u8; 52];
    key[..16].copy_from_slice(delivery_id.as_bytes());
    key[16..20].copy_from_slice(&revision.to_be_bytes());
    key[20..].copy_from_slice(packet_id.as_bytes());
    key
}

pub(super) fn encode_allocator(last_seq: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut bytes = [0_u8; ALLOCATOR_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&last_seq.to_be_bytes());
    bytes
}

pub(super) fn decode_allocator(bytes: &[u8]) -> Result<u64, OutboxStoreError> {
    if bytes.len() != ALLOCATOR_BYTES || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt("packet allocator is invalid"));
    }
    let last_seq = u64::from_be_bytes(bytes[2..].try_into().expect("fixed slice"));
    if last_seq == 0 {
        return Err(OutboxStoreError::Corrupt("packet allocator is zero"));
    }
    Ok(last_seq)
}

pub(super) fn encode_usage(usage: Usage) -> [u8; USAGE_BYTES] {
    let mut bytes = [0_u8; USAGE_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&usage.count.to_be_bytes());
    bytes[10..].copy_from_slice(&usage.bytes.to_be_bytes());
    bytes
}

pub(super) fn decode_usage(bytes: &[u8]) -> Result<Usage, OutboxStoreError> {
    if bytes.len() != USAGE_BYTES || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt("outbox usage is invalid"));
    }
    let usage = Usage {
        count: u64::from_be_bytes(bytes[2..10].try_into().expect("fixed slice")),
        bytes: u64::from_be_bytes(bytes[10..].try_into().expect("fixed slice")),
    };
    if usage.count > MAX_PENDING_DELIVERIES || usage.bytes > MAX_PENDING_BYTES {
        return Err(OutboxStoreError::Corrupt("outbox usage exceeds quota"));
    }
    Ok(usage)
}

pub(super) fn encode_revision(canonical: &[u8]) -> Result<Vec<u8>, OutboxStoreError> {
    let len = u32::try_from(canonical.len()).map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
    let mut bytes = Vec::with_capacity(6 + canonical.len());
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(canonical);
    Ok(bytes)
}

pub(super) fn decode_revision(bytes: &[u8]) -> Result<PacketEnvelope, OutboxStoreError> {
    note_history_row_read();
    if bytes.len() < 6 || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "outbox revision header is invalid",
        ));
    }
    let declared = u32::from_be_bytes(bytes[2..6].try_into().expect("fixed slice")) as usize;
    if declared != bytes.len() - 6 {
        return Err(OutboxStoreError::Corrupt("outbox revision length mismatch"));
    }
    decode_canonical_body(&bytes[6..])
        .map_err(|_| OutboxStoreError::Corrupt("outbox revision is not canonical"))
}
