use super::*;
use redb::ReadableTableMetadata;

pub(super) fn validate_allocator_evidence<S, N>(
    sequences: &S,
    nonces: &N,
    sender: SenderSelector,
    persisted_allocator: Option<u64>,
) -> Result<(), OutboxStoreError>
where
    S: ReadableTable<&'static [u8], &'static [u8]>,
    N: ReadableTable<&'static [u8], &'static [u8]>,
{
    let Some(last_seq) = persisted_allocator else {
        let mut start = sender_key(sender);
        start.extend_from_slice(&0_u64.to_be_bytes());
        let mut end = sender_key(sender);
        end.extend_from_slice(&u64::MAX.to_be_bytes());
        let sequence_exists = sequences
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .is_some();
        let mut nonce_start = sender_key(sender);
        nonce_start.extend_from_slice(&[0; 24]);
        let mut nonce_end = sender_key(sender);
        nonce_end.extend_from_slice(&[0xff; 24]);
        let nonce_exists = nonces
            .range(nonce_start.as_slice()..=nonce_end.as_slice())
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .is_some();
        if sequence_exists || nonce_exists {
            return Err(OutboxStoreError::Corrupt(
                "packet allocator is missing for existing sequence evidence",
            ));
        }
        return Ok(());
    };
    if last_seq == 0 || last_seq > MAX_PACKET_SEQUENCES {
        return Err(OutboxStoreError::Corrupt(
            "packet allocator is outside quota",
        ));
    }
    let sequence_key = sequence_key(sender, last_seq);
    let sequence = sequences
        .get(sequence_key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "latest packet sequence evidence is missing",
        ))?;
    let (nonce, packet_id) = decode_sequence_evidence(sequence.value())?;
    let nonce_key = nonce_key(sender, &nonce);
    let nonce_evidence = nonces
        .get(nonce_key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "latest packet nonce evidence is missing",
        ))?;
    if decode_nonce_evidence(nonce_evidence.value())? != (last_seq, packet_id) {
        return Err(OutboxStoreError::Corrupt(
            "latest packet allocation evidence is inconsistent",
        ));
    }
    Ok(())
}

pub(super) fn audit_indexes<O, R, N>(
    outbox: &O,
    revisions: &R,
    nonces: &N,
    persisted_usage: Option<Usage>,
    sender: SenderSelector,
    persisted_allocator: Option<u64>,
) -> Result<(), OutboxStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
    N: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut actual_usage = Usage::default();
    let mut sender_max_seq = None::<u64>;
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let delivery_id = DeliveryId::from_bytes(
            key.value()
                .try_into()
                .map_err(|_| OutboxStoreError::Corrupt("outbox key length is invalid"))?,
        );
        let meta = decode_meta(value.value())?;
        if meta.state != OutboxState::Pending {
            continue;
        }
        actual_usage.count = actual_usage
            .count
            .checked_add(1)
            .ok_or(OutboxStoreError::Corrupt("outbox usage count overflow"))?;
        actual_usage.bytes = actual_usage
            .bytes
            .checked_add(meta.envelope_bytes)
            .ok_or(OutboxStoreError::Corrupt("outbox usage bytes overflow"))?;
        if actual_usage.count > MAX_PENDING_DELIVERIES || actual_usage.bytes > MAX_PENDING_BYTES {
            return Err(OutboxStoreError::Corrupt("outbox rows exceed quota"));
        }
        let mut revision_bytes = 0_u64;
        for revision_number in 0..=meta.active_revision {
            let revision_key = revision_key(delivery_id, revision_number);
            let revision = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox revision history has a gap",
                ))?;
            revision_bytes = revision_bytes
                .checked_add(
                    u64::try_from(revision.value().len())
                        .map_err(|_| OutboxStoreError::Corrupt("revision size overflow"))?,
                )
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
            .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
            let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
            let evidence = nonces
                .get(nonce_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet nonce evidence is missing",
                ))?;
            if decode_nonce_evidence(evidence.value())? != (envelope.packet_seq, envelope.packet_id)
            {
                return Err(OutboxStoreError::Corrupt(
                    "packet nonce evidence references the wrong packet",
                ));
            }
            if meta.sender == sender {
                sender_max_seq = Some(sender_max_seq.map_or(envelope.packet_seq, |current| {
                    current.max(envelope.packet_seq)
                }));
            }
        }
        if let Some(source) = revisions
            .get(payload_source_key(delivery_id).as_slice())
            .map_err(StoreError::from)?
        {
            decode_payload_source(source.value())?;
            revision_bytes = revision_bytes
                .checked_add(
                    u64::try_from(source.value().len())
                        .map_err(|_| OutboxStoreError::Corrupt("payload source size overflow"))?,
                )
                .ok_or(OutboxStoreError::Corrupt("payload source size overflow"))?;
        }
        if revision_bytes != meta.envelope_bytes {
            return Err(OutboxStoreError::Corrupt(
                "outbox metadata byte count does not match revisions",
            ));
        }
    }
    match persisted_usage {
        Some(usage) if usage == actual_usage => {}
        None if actual_usage == Usage::default() => {}
        _ => return Err(OutboxStoreError::Corrupt("outbox usage index mismatch")),
    }
    let mut nonce_range_start = sender_key(sender);
    nonce_range_start.extend_from_slice(&[0; 24]);
    let mut nonce_range_end = sender_key(sender);
    nonce_range_end.extend_from_slice(&[0xff; 24]);
    let mut evidence_max_seq = None::<u64>;
    let mut evidence_count = 0_u64;
    for entry in nonces
        .range(nonce_range_start.as_slice()..=nonce_range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (_, value) = entry.map_err(StoreError::from)?;
        evidence_count += 1;
        if evidence_count > MAX_PACKET_SEQUENCES {
            return Err(OutboxStoreError::Corrupt(
                "packet nonce evidence exceeds quota",
            ));
        }
        let (packet_seq, _) = decode_nonce_evidence(value.value())?;
        evidence_max_seq =
            Some(evidence_max_seq.map_or(packet_seq, |current| current.max(packet_seq)));
    }
    let required_allocator = match (sender_max_seq, evidence_max_seq) {
        (Some(outbox_seq), Some(evidence_seq)) => Some(outbox_seq.max(evidence_seq)),
        (Some(seq), None) | (None, Some(seq)) => Some(seq),
        (None, None) => None,
    };
    match (required_allocator, persisted_allocator) {
        (Some(max_seq), Some(allocator)) if allocator >= max_seq => {}
        (None, None) => {}
        _ => {
            return Err(OutboxStoreError::Corrupt(
                "packet allocator is missing or behind outbox rows",
            ));
        }
    }
    Ok(())
}

pub(super) fn allocate_delivery_id(
    outbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    ownerships: &impl ReadableTable<&'static [u8], &'static [u8]>,
    entropy: &mut impl EntropySource,
) -> Result<DeliveryId, OutboxStoreError> {
    for _ in 0..MAX_DELIVERY_ID_ATTEMPTS {
        let mut bytes = [0_u8; DeliveryId::BYTE_LEN];
        entropy.fill(&mut bytes)?;
        let id = DeliveryId::from_bytes(bytes);
        let live = outbox
            .get(id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .is_some();
        let retained =
            crate::room_invite_delivery::delivery_ownership_from_table(ownerships, id)?.is_some();
        if !live && !retained {
            return Ok(id);
        }
    }
    Err(OutboxStoreError::DeliveryIdCollision)
}

pub(super) fn next_packet_seq(last_seq: u64) -> Result<u64, OutboxStoreError> {
    if last_seq >= MAX_PACKET_SEQUENCES {
        return Err(OutboxStoreError::SequenceQuotaExceeded);
    }
    Ok(last_seq + 1)
}

pub(super) fn validate_envelope(
    envelope: &PacketEnvelope,
    allocation: OutboxAllocation,
    sender: SenderSelector,
    to_account: AccountId,
) -> Result<(), OutboxStoreError> {
    envelope
        .validate_integrity()
        .map_err(|_| OutboxStoreError::EnvelopeMismatch)?;
    if envelope.delivery_id != allocation.delivery_id
        || envelope.delivery_revision != allocation.delivery_revision
        || envelope.packet_seq != allocation.packet_seq
        || envelope.nonce != allocation.nonce
        || envelope.from_account != sender.account_id
        || envelope.from_device != sender.device_id
        || envelope.from_device_generation != sender.device_generation
        || envelope.to_account != to_account
    {
        return Err(OutboxStoreError::EnvelopeMismatch);
    }
    Ok(())
}

pub(super) fn durable_write(
    database: &redb::Database,
) -> Result<redb::WriteTransaction, OutboxStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

pub(super) fn prune_terminal_history(
    write: &redb::WriteTransaction,
    outbox: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    receipts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    attempts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    revisions: &redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<(), OutboxStoreError> {
    prune_terminal_history_inner(write, outbox, receipts, attempts, revisions, false).map(|_| ())
}

pub(super) fn prune_terminal_generic_for_capacity(
    write: &redb::WriteTransaction,
    outbox: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    receipts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    attempts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    revisions: &redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<bool, OutboxStoreError> {
    prune_terminal_history_inner(write, outbox, receipts, attempts, revisions, true)
}

fn prune_terminal_history_inner(
    write: &redb::WriteTransaction,
    outbox: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    receipts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    attempts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    revisions: &redb::Table<'_, &'static [u8], &'static [u8]>,
    generic_capacity: bool,
) -> Result<bool, OutboxStoreError> {
    // Total rows upper-bound terminal rows; below the limit there is no history
    // to prune. Capacity recovery still scans for eligible generic deliveries.
    if !generic_capacity && outbox.len().map_err(StoreError::from)? < MAX_TERMINAL_DELIVERIES as u64
    {
        return Ok(false);
    }
    let mut terminal_count = 0_usize;
    let mut oldest = None::<(u64, DeliveryId, DeliveryMeta)>;
    for entry in outbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let meta = decode_meta(value.value())?;
        let Some(terminal_at_ms) = meta.terminal_at_ms else {
            continue;
        };
        terminal_count = terminal_count
            .checked_add(1)
            .ok_or(OutboxStoreError::Corrupt("terminal history count overflow"))?;
        if terminal_count > MAX_TERMINAL_DELIVERIES {
            return Err(OutboxStoreError::Corrupt(
                "terminal delivery history exceeds quota",
            ));
        }
        if generic_capacity && meta.owner != DeliveryOwner::Generic {
            continue;
        }
        let delivery_id = DeliveryId::from_bytes(
            key.value()
                .try_into()
                .map_err(|_| OutboxStoreError::Corrupt("outbox key length is invalid"))?,
        );
        if oldest
            .as_ref()
            .is_none_or(|(time, id, _)| (terminal_at_ms, delivery_id) < (*time, *id))
        {
            oldest = Some((terminal_at_ms, delivery_id, meta));
        }
    }
    if (!generic_capacity && terminal_count < MAX_TERMINAL_DELIVERIES)
        || (generic_capacity && oldest.is_none())
    {
        return Ok(false);
    }
    let (_, delivery_id, meta) = oldest.ok_or(OutboxStoreError::Corrupt(
        "terminal history count has no oldest row",
    ))?;
    for revision in 0..=meta.active_revision {
        let key = revision_key(delivery_id, revision);
        if revisions
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .is_some()
        {
            return Err(OutboxStoreError::Corrupt(
                "terminal delivery retains payload revision",
            ));
        }
    }

    let mut receipt_start = [0_u8; 52];
    receipt_start[..16].copy_from_slice(delivery_id.as_bytes());
    let mut receipt_end = [0xff_u8; 52];
    receipt_end[..16].copy_from_slice(delivery_id.as_bytes());
    let mut receipt_keys = Vec::new();
    for entry in receipts
        .range(receipt_start.as_slice()..=receipt_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let key_bytes: [u8; 52] = key
            .value()
            .try_into()
            .map_err(|_| OutboxStoreError::Corrupt("receipt archive key is invalid"))?;
        let receipt: Receipt = decode_canonical_body(value.value())
            .map_err(|_| OutboxStoreError::Corrupt("receipt archive is not canonical"))?;
        if receipt.unsigned.delivery_id != delivery_id
            || key_bytes[16..20] != receipt.unsigned.delivery_revision.to_be_bytes()
            || key_bytes[20..] != *receipt.unsigned.packet_id.as_bytes()
        {
            return Err(OutboxStoreError::Corrupt(
                "receipt archive key does not match receipt",
            ));
        }
        receipt_keys.push(key_bytes);
    }
    let expected_receipts = usize::from(meta.state == OutboxState::Delivered);
    if receipt_keys.len() != expected_receipts {
        return Err(OutboxStoreError::Corrupt(
            "terminal delivery receipt archive count is invalid",
        ));
    }
    room_invite::prune_terminal_in_write(write, meta.owner, meta.sender.account_id, delivery_id)?;
    room_join_request::prune_terminal_in_write(
        write,
        meta.owner,
        meta.sender.account_id,
        delivery_id,
    )?;
    room_join_grant::prune_terminal_in_write(
        write,
        meta.owner,
        meta.sender.account_id,
        delivery_id,
    )?;
    for key in receipt_keys {
        receipts.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    let first_attempt = meta
        .attempt_count
        .saturating_sub(MAX_ATTEMPTS_PER_DELIVERY - 1)
        .max(1);
    for attempt_number in first_attempt..=meta.attempt_count {
        let key = attempt_key(delivery_id, attempt_number);
        attempts
            .remove(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "terminal attempt history has a gap",
            ))?;
    }
    outbox
        .remove(delivery_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(OutboxStoreError::Corrupt(
            "terminal delivery disappeared during pruning",
        ))?;
    Ok(true)
}

pub(super) fn remove_revisions(
    revisions: &mut redb::Table<&[u8], &[u8]>,
    delivery_id: DeliveryId,
    active_revision: u32,
    expected_bytes: u64,
) -> Result<(), OutboxStoreError> {
    let mut removed_bytes = 0_u64;
    for revision in 0..=active_revision {
        let key = revision_key(delivery_id, revision);
        let removed = revisions
            .remove(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox revision history has a gap",
            ))?;
        removed_bytes = removed_bytes
            .checked_add(
                u64::try_from(removed.value().len())
                    .map_err(|_| OutboxStoreError::Corrupt("revision size overflow"))?,
            )
            .ok_or(OutboxStoreError::Corrupt("revision size overflow"))?;
    }
    let source_key = payload_source_key(delivery_id);
    if let Some(source) = revisions
        .remove(source_key.as_slice())
        .map_err(StoreError::from)?
    {
        decode_payload_source(source.value())?;
        removed_bytes = removed_bytes
            .checked_add(
                u64::try_from(source.value().len())
                    .map_err(|_| OutboxStoreError::Corrupt("payload source size overflow"))?,
            )
            .ok_or(OutboxStoreError::Corrupt("payload source size overflow"))?;
    }
    if removed_bytes != expected_bytes {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata byte count does not match revisions",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use hub_core::ids::{AccountId, DeliveryId, RoomId, RoomOperationId};
    use hub_crypto::EntropyError;

    use super::*;

    struct ScriptedEntropy(VecDeque<u8>);

    impl EntropySource for ScriptedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            let byte = self.0.pop_front().expect("scripted entropy exhausted");
            destination.fill(byte);
            Ok(())
        }
    }

    #[test]
    fn allocator_retries_retained_typed_owner_collision() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let write = store.database().begin_write().unwrap();
        let retained_id = DeliveryId::from_bytes([41; DeliveryId::BYTE_LEN]);
        crate::room_invite_delivery::claim_delivery_in_write(
            &write,
            crate::room_invite_delivery::DeliveryOwnership {
                owner: DeliveryOwner::RoomInvite,
                local_account_id: AccountId::from_bytes([1; AccountId::BYTE_LEN]),
                delivery_id: retained_id,
                room_id: RoomId::from_bytes([2; RoomId::BYTE_LEN]),
                invite_operation_id: RoomOperationId::from_bytes([3; RoomOperationId::BYTE_LEN]),
            },
        )
        .unwrap();
        let outbox = write.open_table(schema::OUTBOX).unwrap();
        let ownerships = write.open_table(schema::ROOM_INVITE_DELIVERIES).unwrap();
        let mut entropy = ScriptedEntropy(VecDeque::from([41, 42]));

        let allocated = allocate_delivery_id(&outbox, &ownerships, &mut entropy).unwrap();

        assert_eq!(
            allocated,
            DeliveryId::from_bytes([42; DeliveryId::BYTE_LEN])
        );
    }
}
