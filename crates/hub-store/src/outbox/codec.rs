use super::*;

const DELIVERY_OWNER_OFFSET: usize = META_BYTES - 1;

pub(super) fn sender_key(sender: SenderSelector) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(sender.account_id.as_bytes());
    key.extend_from_slice(sender.device_id.as_bytes());
    key.extend_from_slice(&sender.device_generation.to_be_bytes());
    key
}

pub(super) fn nonce_key(sender: SenderSelector, nonce: &[u8; 24]) -> Vec<u8> {
    let mut key = sender_key(sender);
    key.extend_from_slice(nonce);
    key
}

pub(super) fn sequence_key(sender: SenderSelector, packet_seq: u64) -> Vec<u8> {
    let mut key = sender_key(sender);
    key.extend_from_slice(&packet_seq.to_be_bytes());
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
    if last_seq == 0 || last_seq > MAX_PACKET_SEQUENCES {
        return Err(OutboxStoreError::Corrupt(
            "packet allocator is outside quota",
        ));
    }
    Ok(last_seq)
}

pub(super) fn encode_nonce_evidence(packet_seq: u64, packet_id: PacketId) -> [u8; 42] {
    let mut bytes = [0_u8; 42];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&packet_seq.to_be_bytes());
    bytes[10..].copy_from_slice(packet_id.as_bytes());
    bytes
}

pub(super) fn decode_nonce_evidence(bytes: &[u8]) -> Result<(u64, PacketId), OutboxStoreError> {
    if bytes.len() != 42 || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "packet nonce evidence is invalid",
        ));
    }
    let packet_seq = u64::from_be_bytes(bytes[2..10].try_into().expect("fixed nonce sequence"));
    if packet_seq == 0 {
        return Err(OutboxStoreError::Corrupt(
            "packet nonce evidence has zero sequence",
        ));
    }
    Ok((
        packet_seq,
        PacketId::from_bytes(bytes[10..].try_into().expect("fixed nonce evidence")),
    ))
}

pub(super) fn encode_sequence_evidence(nonce: &[u8; 24], packet_id: PacketId) -> [u8; 58] {
    let mut bytes = [0_u8; 58];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..26].copy_from_slice(nonce);
    bytes[26..].copy_from_slice(packet_id.as_bytes());
    bytes
}

pub(super) fn decode_sequence_evidence(
    bytes: &[u8],
) -> Result<([u8; 24], PacketId), OutboxStoreError> {
    if bytes.len() != 58 || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "packet sequence evidence is invalid",
        ));
    }
    Ok((
        bytes[2..26].try_into().expect("fixed sequence nonce"),
        PacketId::from_bytes(bytes[26..].try_into().expect("fixed sequence packet id")),
    ))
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

pub(super) fn encode_evidence_usage(count: u64) -> [u8; 10] {
    let mut bytes = [0_u8; 10];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&count.to_be_bytes());
    bytes
}

pub(super) fn decode_evidence_usage(bytes: &[u8]) -> Result<u64, OutboxStoreError> {
    if bytes.len() != 10 || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt(
            "packet evidence usage is invalid",
        ));
    }
    let count = u64::from_be_bytes(bytes[2..].try_into().expect("fixed evidence usage"));
    if count > MAX_PACKET_SEQUENCES {
        return Err(OutboxStoreError::Corrupt(
            "packet evidence usage exceeds quota",
        ));
    }
    Ok(count)
}

pub(super) fn encode_meta(meta: DeliveryMeta) -> [u8; META_BYTES] {
    let mut bytes = [0_u8; META_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2] = match meta.state {
        OutboxState::Pending => 1,
        OutboxState::Delivered => 2,
        OutboxState::Cancelled => 3,
        OutboxState::Expired => 4,
        OutboxState::DeadLetter => 5,
    };
    bytes[3..35].copy_from_slice(meta.sender.account_id.as_bytes());
    bytes[35..67].copy_from_slice(meta.sender.device_id.as_bytes());
    bytes[67..71].copy_from_slice(&meta.sender.device_generation.to_be_bytes());
    bytes[71..103].copy_from_slice(meta.to_account.as_bytes());
    bytes[103..107].copy_from_slice(&meta.active_revision.to_be_bytes());
    bytes[107..115].copy_from_slice(&meta.created_at_ms.to_be_bytes());
    bytes[115..119].copy_from_slice(&meta.attempt_count.to_be_bytes());
    bytes[119..127].copy_from_slice(&meta.next_retry_at_ms.to_be_bytes());
    bytes[127..135].copy_from_slice(&meta.envelope_bytes.to_be_bytes());
    encode_optional_time(meta.last_attempt_at_ms, &mut bytes[135..144]);
    encode_optional_time(meta.terminal_at_ms, &mut bytes[144..153]);
    if let Some(copy) = meta.mailbox_copy {
        bytes[153] = 1;
        bytes[154..158].copy_from_slice(&copy.delivery_revision.to_be_bytes());
        bytes[158..190].copy_from_slice(copy.mailbox_endpoint_id.as_bytes());
        bytes[190..222].copy_from_slice(copy.mailbox_inbox_id.as_bytes());
        bytes[222..254].copy_from_slice(copy.submission_capability_id.as_bytes());
        bytes[254..262].copy_from_slice(&copy.acknowledged_at_ms.to_be_bytes());
        bytes[262..270].copy_from_slice(&copy.requested_copy_expires_at_ms.to_be_bytes());
    }
    bytes[DELIVERY_OWNER_OFFSET] = match meta.owner {
        DeliveryOwner::Generic => 1,
        DeliveryOwner::RoomInvite => 2,
        DeliveryOwner::RoomJoinRequest => 3,
        DeliveryOwner::RoomJoinGrant => 4,
    };
    bytes
}

pub(super) fn encode_optional_time(value: Option<u64>, destination: &mut [u8]) {
    destination[0] = u8::from(value.is_some());
    destination[1..].copy_from_slice(&value.unwrap_or(0).to_be_bytes());
}

pub(super) fn decode_optional_time(
    flag: u8,
    bytes: &[u8],
) -> Result<Option<u64>, OutboxStoreError> {
    let value = u64::from_be_bytes(bytes.try_into().expect("fixed optional time"));
    match (flag, value) {
        (0, 0) => Ok(None),
        (1, value) => Ok(Some(value)),
        _ => Err(OutboxStoreError::Corrupt(
            "outbox optional timestamp is invalid",
        )),
    }
}

pub(super) fn decode_meta(bytes: &[u8]) -> Result<DeliveryMeta, OutboxStoreError> {
    if bytes.len() != META_BYTES || bytes[..2] != VALUE_VERSION.to_be_bytes() {
        return Err(OutboxStoreError::Corrupt("outbox metadata is invalid"));
    }
    let state = match bytes[2] {
        1 => OutboxState::Pending,
        2 => OutboxState::Delivered,
        3 => OutboxState::Cancelled,
        4 => OutboxState::Expired,
        5 => OutboxState::DeadLetter,
        _ => return Err(OutboxStoreError::Corrupt("outbox state is invalid")),
    };
    let sender = SenderSelector {
        account_id: AccountId::from_bytes(bytes[3..35].try_into().expect("fixed slice")),
        device_id: DeviceId::from_bytes(bytes[35..67].try_into().expect("fixed slice")),
        device_generation: u32::from_be_bytes(bytes[67..71].try_into().expect("fixed slice")),
    };
    if sender.device_generation == 0 {
        return Err(OutboxStoreError::Corrupt(
            "outbox sender generation is zero",
        ));
    }
    let envelope_bytes = u64::from_be_bytes(bytes[127..135].try_into().expect("fixed slice"));
    if envelope_bytes > MAX_PENDING_BYTES
        || (state == OutboxState::Pending && envelope_bytes == 0)
        || (state != OutboxState::Pending && envelope_bytes != 0)
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata envelope size is invalid",
        ));
    }
    let active_revision = u32::from_be_bytes(bytes[103..107].try_into().expect("fixed slice"));
    if active_revision >= MAX_REVISIONS_PER_DELIVERY {
        return Err(OutboxStoreError::Corrupt(
            "outbox active revision exceeds quota",
        ));
    }
    let attempt_count = u32::from_be_bytes(bytes[115..119].try_into().expect("fixed slice"));
    let last_attempt_at_ms = decode_optional_time(bytes[135], &bytes[136..144])?;
    let terminal_at_ms = decode_optional_time(bytes[144], &bytes[145..153])?;
    let mailbox_copy = match bytes[153] {
        0 if bytes[154..DELIVERY_OWNER_OFFSET]
            .iter()
            .all(|byte| *byte == 0) =>
        {
            None
        }
        1 => {
            let copy = OutboxMailboxCopyState {
                delivery_revision: u32::from_be_bytes(
                    bytes[154..158].try_into().expect("fixed mailbox revision"),
                ),
                mailbox_endpoint_id: IrohEndpointId::from_bytes(
                    bytes[158..190].try_into().expect("fixed mailbox endpoint"),
                ),
                mailbox_inbox_id: MailboxInboxId::from_bytes(
                    bytes[190..222].try_into().expect("fixed mailbox inbox"),
                ),
                submission_capability_id: CapabilityId::from_bytes(
                    bytes[222..254]
                        .try_into()
                        .expect("fixed mailbox capability"),
                ),
                acknowledged_at_ms: u64::from_be_bytes(
                    bytes[254..262].try_into().expect("fixed mailbox ack time"),
                ),
                requested_copy_expires_at_ms: u64::from_be_bytes(
                    bytes[262..270].try_into().expect("fixed mailbox expiry"),
                ),
            };
            if state != OutboxState::Pending
                || copy.delivery_revision != active_revision
                || copy.requested_copy_expires_at_ms <= copy.acknowledged_at_ms
            {
                return Err(OutboxStoreError::Corrupt(
                    "outbox mailbox copy state is invalid",
                ));
            }
            Some(copy)
        }
        _ => {
            return Err(OutboxStoreError::Corrupt(
                "outbox mailbox copy flag is invalid",
            ));
        }
    };
    let owner = match bytes[DELIVERY_OWNER_OFFSET] {
        1 => DeliveryOwner::Generic,
        2 => DeliveryOwner::RoomInvite,
        3 => DeliveryOwner::RoomJoinRequest,
        4 => DeliveryOwner::RoomJoinGrant,
        _ => {
            return Err(OutboxStoreError::Corrupt(
                "outbox delivery owner is invalid",
            ));
        }
    };
    if (attempt_count == 0) != last_attempt_at_ms.is_none()
        || (state == OutboxState::Pending) != terminal_at_ms.is_none()
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata timestamps are inconsistent",
        ));
    }
    Ok(DeliveryMeta {
        state,
        owner,
        sender,
        to_account: AccountId::from_bytes(bytes[71..103].try_into().expect("fixed slice")),
        active_revision,
        created_at_ms: u64::from_be_bytes(bytes[107..115].try_into().expect("fixed slice")),
        attempt_count,
        next_retry_at_ms: u64::from_be_bytes(bytes[119..127].try_into().expect("fixed slice")),
        envelope_bytes,
        last_attempt_at_ms,
        terminal_at_ms,
        mailbox_copy,
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(owner: DeliveryOwner) -> DeliveryMeta {
        DeliveryMeta {
            state: OutboxState::Pending,
            owner,
            sender: SenderSelector {
                account_id: AccountId::from_bytes([1; 32]),
                device_id: DeviceId::from_bytes([2; 32]),
                device_generation: 1,
            },
            to_account: AccountId::from_bytes([3; 32]),
            active_revision: 0,
            created_at_ms: 1,
            attempt_count: 0,
            next_retry_at_ms: 1,
            envelope_bytes: 1,
            last_attempt_at_ms: None,
            terminal_at_ms: None,
            mailbox_copy: None,
        }
    }

    #[test]
    fn delivery_owner_round_trips() {
        for owner in [
            DeliveryOwner::Generic,
            DeliveryOwner::RoomInvite,
            DeliveryOwner::RoomJoinRequest,
            DeliveryOwner::RoomJoinGrant,
        ] {
            assert_eq!(decode_meta(&encode_meta(meta(owner))).unwrap().owner, owner);
        }
    }

    #[test]
    fn delivery_owner_rejects_unknown_tag() {
        let mut bytes = encode_meta(meta(DeliveryOwner::Generic));
        bytes[DELIVERY_OWNER_OFFSET] = 99;
        assert!(matches!(
            decode_meta(&bytes),
            Err(OutboxStoreError::Corrupt(
                "outbox delivery owner is invalid"
            ))
        ));
    }
}
