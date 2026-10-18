use super::*;

/// Every allocator row decodes, and every pending delivery's packet sequence has its sender's
/// allocator at or past it, so the next enqueue never reuses a sequence. Reads the allocators (one
/// per local sender) and the pending rows (bounded by the pending quota).
pub(crate) fn audit_packet_allocators(database: &redb::Database) -> Result<(), OutboxStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
    let revisions = read
        .open_table(schema::OUTBOX_REVISIONS)
        .map_err(StoreError::from)?;
    let allocators = read
        .open_table(schema::PACKET_ALLOCATORS)
        .map_err(StoreError::from)?;
    for entry in allocators.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != 68 {
            return Err(OutboxStoreError::Corrupt(
                "packet allocator key length is invalid",
            ));
        }
        decode_allocator(value.value())?;
    }
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let meta = decode_meta(value.value())?;
        if meta.state != OutboxState::Pending {
            continue;
        }
        let delivery_id = decode_delivery_id_key(key.value())?;
        let revision = revisions
            .get(revision_key(delivery_id, meta.active_revision).as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "active outbox revision is missing",
            ))?;
        let envelope = decode_revision(revision.value())?;
        let allocator = allocators
            .get(sender_key(meta.sender).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_allocator(value.value()))
            .transpose()?;
        if allocator.is_none_or(|last_seq| last_seq < envelope.packet_seq) {
            return Err(OutboxStoreError::Corrupt(
                "packet allocator is missing or behind a pending delivery",
            ));
        }
    }
    Ok(())
}

pub(crate) fn audit_delivery_history(database: &redb::Database) -> Result<(), OutboxStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
    let revisions = read
        .open_table(schema::OUTBOX_REVISIONS)
        .map_err(StoreError::from)?;
    let attempts = read
        .open_table(schema::OUTBOX_ATTEMPTS)
        .map_err(StoreError::from)?;
    let receipts = read
        .open_table(schema::OUTBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    let usage = read
        .open_table(schema::OUTBOX_USAGE)
        .map_err(StoreError::from)?;

    let mut actual_usage = Usage::default();
    let mut pending_count = 0_usize;
    let mut terminal_count = 0_usize;
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let delivery_id = decode_delivery_id_key(key.value())?;
        let meta = decode_meta(value.value())?;
        match meta.state {
            OutboxState::Pending => {
                pending_count += 1;
                if pending_count > MAX_PENDING_DELIVERIES as usize {
                    return Err(OutboxStoreError::Corrupt(
                        "pending delivery history exceeds quota",
                    ));
                }
                actual_usage.count += 1;
                actual_usage.bytes = actual_usage
                    .bytes
                    .checked_add(meta.envelope_bytes)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage bytes overflow"))?;
                let mut observed_bytes = 0_u64;
                for revision_number in 0..=meta.active_revision {
                    let key = revision_key(delivery_id, revision_number);
                    let revision = revisions
                        .get(key.as_slice())
                        .map_err(StoreError::from)?
                        .ok_or(OutboxStoreError::Corrupt(
                            "outbox revision history has a gap",
                        ))?;
                    observed_bytes = observed_bytes
                        .checked_add(revision.value().len() as u64)
                        .ok_or(OutboxStoreError::Corrupt("revision size overflow"))?;
                    let envelope = decode_revision(revision.value())?;
                    validate_envelope(
                        &envelope,
                        OutboxAllocation {
                            delivery_id,
                            delivery_revision: revision_number,
                            packet_seq: envelope.packet_seq,
                            nonce: envelope.nonce,
                        },
                        meta.sender,
                        meta.to_account,
                    )
                    .map_err(|_| {
                        OutboxStoreError::Corrupt("stored envelope identity is invalid")
                    })?;
                }
                if let Some(source) = revisions
                    .get(payload_source_key(delivery_id).as_slice())
                    .map_err(StoreError::from)?
                {
                    decode_payload_source(source.value())?;
                    observed_bytes = observed_bytes
                        .checked_add(source.value().len() as u64)
                        .ok_or(OutboxStoreError::Corrupt("payload source size overflow"))?;
                }
                if observed_bytes != meta.envelope_bytes {
                    return Err(OutboxStoreError::Corrupt(
                        "outbox metadata byte count does not match revisions",
                    ));
                }
            }
            _ => {
                terminal_count += 1;
                if terminal_count > MAX_TERMINAL_DELIVERIES {
                    return Err(OutboxStoreError::Corrupt(
                        "terminal delivery history exceeds quota",
                    ));
                }
                for revision_number in 0..=meta.active_revision {
                    if revisions
                        .get(revision_key(delivery_id, revision_number).as_slice())
                        .map_err(StoreError::from)?
                        .is_some()
                    {
                        return Err(OutboxStoreError::Corrupt(
                            "terminal delivery retains payload revision",
                        ));
                    }
                }
                if revisions
                    .get(payload_source_key(delivery_id).as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                {
                    return Err(OutboxStoreError::Corrupt(
                        "terminal delivery retains payload source",
                    ));
                }
            }
        }
        audit_delivery_attempts(&attempts, delivery_id, meta)?;
        audit_delivery_receipts(&receipts, delivery_id, meta)?;
    }

    let persisted_usage = usage
        .get(USAGE_KEY)
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
    if decode_usage(persisted_usage.value())? != actual_usage {
        return Err(OutboxStoreError::Corrupt("outbox usage index mismatch"));
    }
    audit_revision_rows(&outbox, &revisions)?;
    audit_attempt_rows(&outbox, &attempts)?;
    audit_receipt_rows(&outbox, &receipts)?;
    Ok(())
}

fn decode_delivery_id_key(key: &[u8]) -> Result<DeliveryId, OutboxStoreError> {
    Ok(DeliveryId::from_bytes(key.try_into().map_err(|_| {
        OutboxStoreError::Corrupt("outbox key length is invalid")
    })?))
}

fn retained_attempt_range(attempt_count: u32) -> std::ops::RangeInclusive<u32> {
    attempt_count
        .saturating_sub(MAX_ATTEMPTS_PER_DELIVERY - 1)
        .max(1)..=attempt_count
}

fn audit_delivery_attempts(
    attempts: &impl ReadableTable<&'static [u8], &'static [u8]>,
    delivery_id: DeliveryId,
    meta: DeliveryMeta,
) -> Result<(), OutboxStoreError> {
    for attempt_number in retained_attempt_range(meta.attempt_count) {
        let attempt = attempts
            .get(attempt_key(delivery_id, attempt_number).as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox attempt history has a gap",
            ))?;
        let (attempted_at_ms, _) = decode_attempt(attempt.value())?;
        if attempt_number == meta.attempt_count && Some(attempted_at_ms) != meta.last_attempt_at_ms
        {
            return Err(OutboxStoreError::Corrupt(
                "outbox latest attempt disagrees with metadata",
            ));
        }
    }
    Ok(())
}

fn audit_delivery_receipts(
    receipts: &impl ReadableTable<&'static [u8], &'static [u8]>,
    delivery_id: DeliveryId,
    meta: DeliveryMeta,
) -> Result<(), OutboxStoreError> {
    let mut start = [0_u8; 52];
    start[..16].copy_from_slice(delivery_id.as_bytes());
    let mut end = [0xff_u8; 52];
    end[..16].copy_from_slice(delivery_id.as_bytes());
    let mut count = 0_usize;
    for entry in receipts
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        validate_archived_receipt(key.value(), value.value(), delivery_id, meta)?;
        count += 1;
        if count > 1 {
            break;
        }
    }
    let expected = usize::from(meta.state == OutboxState::Delivered);
    if count != expected {
        return Err(OutboxStoreError::Corrupt(
            "terminal delivery receipt archive count is invalid",
        ));
    }
    Ok(())
}

fn validate_archived_receipt(
    key: &[u8],
    value: &[u8],
    delivery_id: DeliveryId,
    meta: DeliveryMeta,
) -> Result<(), OutboxStoreError> {
    if key.len() != 52 {
        return Err(OutboxStoreError::Corrupt("receipt archive key is invalid"));
    }
    let receipt: Receipt = decode_canonical_body(value)
        .map_err(|_| OutboxStoreError::Corrupt("receipt archive is not canonical"))?;
    let unsigned = &receipt.unsigned;
    if unsigned.status != ReceiptStatus::RECEIVED
        || unsigned.delivery_id != delivery_id
        || unsigned.delivery_revision > meta.active_revision
        || unsigned.sender_account != meta.sender.account_id
        || unsigned.receiver_account != meta.to_account
        || key[16..20] != unsigned.delivery_revision.to_be_bytes()
        || key[20..] != *unsigned.packet_id.as_bytes()
    {
        return Err(OutboxStoreError::Corrupt(
            "receipt archive does not match delivery metadata",
        ));
    }
    Ok(())
}

fn audit_revision_rows(
    outbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    revisions: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(), OutboxStoreError> {
    let mut count = 0_usize;
    for entry in revisions.iter().map_err(StoreError::from)? {
        let (key, _) = entry.map_err(StoreError::from)?;
        let key = key.value();
        if key.len() != 20 {
            return Err(OutboxStoreError::Corrupt("outbox revision key is invalid"));
        }
        count += 1;
        if count > MAX_PENDING_DELIVERIES as usize * (MAX_REVISIONS_PER_DELIVERY as usize + 1) {
            return Err(OutboxStoreError::Corrupt(
                "outbox revision history exceeds quota",
            ));
        }
        let meta = outbox
            .get(&key[..16])
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt("orphan outbox revision"))?;
        let meta = decode_meta(meta.value())?;
        let revision = u32::from_be_bytes(key[16..].try_into().expect("fixed revision key"));
        if meta.state != OutboxState::Pending
            || (revision != PAYLOAD_SOURCE_REVISION && revision > meta.active_revision)
        {
            return Err(OutboxStoreError::Corrupt("orphan outbox revision"));
        }
        if revision == PAYLOAD_SOURCE_REVISION {
            let value = revisions
                .get(key)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("payload source disappeared"))?;
            decode_payload_source(value.value())?;
        }
    }
    Ok(())
}

fn audit_attempt_rows(
    outbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    attempts: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(), OutboxStoreError> {
    let mut count = 0_usize;
    for entry in attempts.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let key = key.value();
        if key.len() != 20 {
            return Err(OutboxStoreError::Corrupt("outbox attempt key is invalid"));
        }
        count += 1;
        if count
            > (MAX_PENDING_DELIVERIES as usize + MAX_TERMINAL_DELIVERIES)
                * MAX_ATTEMPTS_PER_DELIVERY as usize
        {
            return Err(OutboxStoreError::Corrupt(
                "outbox attempt history exceeds quota",
            ));
        }
        decode_attempt(value.value())?;
        let meta = outbox
            .get(&key[..16])
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt("orphan outbox attempt"))?;
        let meta = decode_meta(meta.value())?;
        let attempt = u32::from_be_bytes(key[16..].try_into().expect("fixed attempt key"));
        if !retained_attempt_range(meta.attempt_count).contains(&attempt) {
            return Err(OutboxStoreError::Corrupt("orphan outbox attempt"));
        }
    }
    Ok(())
}

fn audit_receipt_rows(
    outbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    receipts: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(), OutboxStoreError> {
    let mut count = 0_usize;
    for entry in receipts.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let key = key.value();
        if key.len() != 52 {
            return Err(OutboxStoreError::Corrupt("receipt archive key is invalid"));
        }
        count += 1;
        if count > MAX_TERMINAL_DELIVERIES {
            return Err(OutboxStoreError::Corrupt("receipt archive exceeds quota"));
        }
        let delivery_id = DeliveryId::from_bytes(key[..16].try_into().expect("fixed receipt key"));
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt("orphan receipt archive"))?;
        let meta = decode_meta(meta.value())?;
        if meta.state != OutboxState::Delivered {
            return Err(OutboxStoreError::Corrupt("orphan receipt archive"));
        }
        validate_archived_receipt(key, value.value(), delivery_id, meta)?;
    }
    Ok(())
}
