use super::*;

pub(crate) fn audit_packet_evidence(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let allocators = read.open_table(schema::PACKET_ALLOCATORS)?;
    let sequences = read.open_table(schema::PACKET_SEQUENCES)?;
    let nonces = read.open_table(schema::PACKET_NONCES)?;
    let evidence_usage = read.open_table(schema::PACKET_EVIDENCE_USAGE)?;
    let mut total_sequences = 0_u64;

    for entry in allocators.iter()? {
        let (key, value) = entry?;
        let sender_key = key.value();
        if sender_key.len() != 68 {
            return Err(StoreError::Corrupt(
                "packet allocator key length is invalid",
            ));
        }
        let last_seq = decode_allocator(value.value())
            .map_err(|_| StoreError::Corrupt("packet allocator value is invalid"))?;
        total_sequences = total_sequences
            .checked_add(last_seq)
            .ok_or(StoreError::Corrupt("packet evidence count overflow"))?;
        if total_sequences > MAX_PACKET_SEQUENCES {
            return Err(StoreError::Corrupt("packet evidence global quota exceeded"));
        }
        for packet_seq in 1..=last_seq {
            let mut sequence_key = sender_key.to_vec();
            sequence_key.extend_from_slice(&packet_seq.to_be_bytes());
            let sequence = sequences
                .get(sequence_key.as_slice())?
                .ok_or(StoreError::Corrupt("packet sequence evidence has a gap"))?;
            let (nonce, packet_id) = decode_sequence_evidence(sequence.value())
                .map_err(|_| StoreError::Corrupt("packet sequence evidence is invalid"))?;
            let mut nonce_key = sender_key.to_vec();
            nonce_key.extend_from_slice(&nonce);
            let nonce_evidence = nonces
                .get(nonce_key.as_slice())?
                .ok_or(StoreError::Corrupt("packet nonce evidence is missing"))?;
            if decode_nonce_evidence(nonce_evidence.value())
                .map_err(|_| StoreError::Corrupt("packet nonce evidence is invalid"))?
                != (packet_seq, packet_id)
            {
                return Err(StoreError::Corrupt(
                    "packet allocation evidence is inconsistent",
                ));
            }
        }
    }

    let mut observed_sequences = 0_u64;
    for entry in sequences.iter()? {
        let (key, _) = entry?;
        let key = key.value();
        if key.len() != 76 {
            return Err(StoreError::Corrupt("packet sequence key length is invalid"));
        }
        observed_sequences += 1;
        if observed_sequences > MAX_PACKET_SEQUENCES {
            return Err(StoreError::Corrupt(
                "packet sequence evidence exceeds quota",
            ));
        }
        let allocator = allocators
            .get(&key[..68])?
            .ok_or(StoreError::Corrupt("packet sequence has no allocator"))?;
        let last_seq = decode_allocator(allocator.value())
            .map_err(|_| StoreError::Corrupt("packet allocator value is invalid"))?;
        let packet_seq = u64::from_be_bytes(key[68..].try_into().expect("fixed sequence key"));
        if packet_seq == 0 || packet_seq > last_seq {
            return Err(StoreError::Corrupt("packet sequence exceeds allocator"));
        }
    }
    if observed_sequences != total_sequences {
        return Err(StoreError::Corrupt(
            "packet sequence evidence count mismatch",
        ));
    }
    let mut observed_nonces = 0_u64;
    for entry in nonces.iter()? {
        let (key, value) = entry?;
        let key = key.value();
        if key.len() != 92 {
            return Err(StoreError::Corrupt("packet nonce key length is invalid"));
        }
        observed_nonces += 1;
        if observed_nonces > MAX_PACKET_SEQUENCES {
            return Err(StoreError::Corrupt("packet nonce evidence exceeds quota"));
        }
        let (packet_seq, packet_id) = decode_nonce_evidence(value.value())
            .map_err(|_| StoreError::Corrupt("packet nonce evidence is invalid"))?;
        let mut sequence_key = key[..68].to_vec();
        sequence_key.extend_from_slice(&packet_seq.to_be_bytes());
        let sequence = sequences
            .get(sequence_key.as_slice())?
            .ok_or(StoreError::Corrupt("packet nonce has no sequence evidence"))?;
        let (nonce, sequence_packet_id) = decode_sequence_evidence(sequence.value())
            .map_err(|_| StoreError::Corrupt("packet sequence evidence is invalid"))?;
        if nonce.as_slice() != &key[68..] || sequence_packet_id != packet_id {
            return Err(StoreError::Corrupt(
                "packet nonce reverse index is inconsistent",
            ));
        }
    }
    if observed_nonces != observed_sequences {
        return Err(StoreError::Corrupt("packet nonce evidence count mismatch"));
    }
    let persisted_count = evidence_usage
        .get(EVIDENCE_USAGE_KEY)?
        .ok_or(StoreError::Corrupt("packet evidence usage is missing"))?;
    let persisted_count = decode_evidence_usage(persisted_count.value())
        .map_err(|_| StoreError::Corrupt("packet evidence usage is invalid"))?;
    if persisted_count != total_sequences {
        return Err(StoreError::Corrupt("packet evidence usage count mismatch"));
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

pub(super) fn decode_delivery_id_key(key: &[u8]) -> Result<DeliveryId, OutboxStoreError> {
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
