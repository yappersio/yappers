use hub_core::ids::{AccountId, DeliveryId, DeviceId, PacketId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    codec::{
        decode_allocator, decode_delivery_binding, decode_inbox_record, decode_packet_binding,
        decode_receipt, decode_replay,
    },
    compaction_index::{
        compaction_index_key, decode_compaction_index_key, decode_compaction_index_value,
        encode_compaction_index_value,
    },
    persistence::{
        delivery_key, packet_binding, packet_key, receiver_key, replay_binding_key,
        sender_selector, validate_receipt,
    },
    processing_index::{
        ProcessingIndexValue, decode_processing_cursor, decode_processing_index_key,
        decode_processing_index_value, encode_processing_index_value, is_processing_cursor_key,
        processing_cursor_key, processing_index_key,
    },
    replay_usage::{ReplayUsage, load_usage_in_read as load_replay_usage_in_read},
    repository::{
        DELIVERY_KEY_PREFIX, InboxReceiverSelector, MAX_INBOX_BYTES, MAX_INBOX_PACKETS,
        MAX_REPLAY_BINDINGS, MAX_REPLAY_SENDERS, PACKET_KEY_PREFIX, ProcessingState,
        REPLAY_BINDING_KEY_BYTES, SenderSelector,
    },
    usage::load_usage_in_read,
};

pub(crate) fn audit_inbox(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let states = read.open_table(schema::REPLAY)?;
    let sender_rows = states.len()?;
    if sender_rows > MAX_REPLAY_SENDERS {
        return Err(StoreError::Corrupt("replay sender count exceeds quota"));
    }
    let bindings = read.open_table(schema::REPLAY_BINDINGS)?;
    let binding_rows = bindings.len()?;
    if binding_rows > MAX_REPLAY_BINDINGS {
        return Err(StoreError::Corrupt("replay binding count exceeds quota"));
    }
    let mut replay_bytes = 0_u64;
    let mut observed = std::collections::BTreeMap::<Vec<u8>, (u64, u64)>::new();
    let mut replay_by_packet = std::collections::BTreeMap::new();
    for entry in bindings.iter()? {
        let (key, value) = entry?;
        replay_bytes = replay_bytes
            .checked_add(u64::try_from(value.value().len()).map_err(|_| {
                StoreError::Corrupt("replay binding length does not fit usage counter")
            })?)
            .ok_or(StoreError::Corrupt("replay byte count overflow"))?;
        if key.value().len() != REPLAY_BINDING_KEY_BYTES {
            return Err(StoreError::Corrupt("replay binding key is invalid"));
        }
        let state_key = &key.value()[..68];
        let sequence = u64::from_be_bytes(key.value()[68..].try_into().expect("fixed slice"));
        let generation = u32::from_be_bytes(key.value()[64..68].try_into().expect("fixed slice"));
        if generation == 0 || sequence == 0 {
            return Err(StoreError::Corrupt("replay binding selector is invalid"));
        }
        let binding = decode_packet_binding(value.value())
            .map_err(|_| StoreError::Corrupt("replay binding value is invalid"))?;
        let sender = SenderSelector {
            account_id: AccountId::from_bytes(key.value()[..32].try_into().expect("fixed slice")),
            device_id: DeviceId::from_bytes(key.value()[32..64].try_into().expect("fixed slice")),
            device_generation: generation,
        };
        if replay_by_packet
            .insert(binding.packet_id, (sender, binding))
            .is_some()
        {
            return Err(StoreError::Corrupt(
                "packet id has multiple replay bindings",
            ));
        }
        let entry = observed.entry(state_key.to_vec()).or_default();
        entry.0 = entry
            .0
            .checked_add(1)
            .ok_or(StoreError::Corrupt("replay binding count overflow"))?;
        entry.1 = entry.1.max(sequence);
    }
    let mut state_count = 0_usize;
    for entry in states.iter()? {
        let (key, value) = entry?;
        replay_bytes = replay_bytes
            .checked_add(u64::try_from(value.value().len()).map_err(|_| {
                StoreError::Corrupt("replay state length does not fit usage counter")
            })?)
            .ok_or(StoreError::Corrupt("replay byte count overflow"))?;
        if key.value().len() != 68 {
            return Err(StoreError::Corrupt("replay sender key is invalid"));
        }
        let state = decode_replay(value.value())
            .map_err(|_| StoreError::Corrupt("replay sender state is invalid"))?;
        let Some((binding_count, highest_seen)) = observed.get(key.value()) else {
            return Err(StoreError::Corrupt("replay sender state has no bindings"));
        };
        if (*binding_count, *highest_seen) != (state.binding_count, state.highest_seen) {
            return Err(StoreError::Corrupt(
                "replay sender state disagrees with bindings",
            ));
        }
        state_count += 1;
    }
    if state_count != observed.len() {
        return Err(StoreError::Corrupt("replay binding has no sender state"));
    }
    let replay_usage = load_replay_usage_in_read(&read)?;
    if replay_usage
        != (ReplayUsage {
            sender_rows,
            binding_rows,
            total_bytes: replay_bytes,
        })
    {
        return Err(StoreError::Corrupt(
            "replay usage disagrees with authoritative rows",
        ));
    }
    let inbox = read.open_table(schema::INBOX)?;
    let receipts = read.open_table(schema::INBOX_RECEIPTS)?;
    let mut present_packet_ids = std::collections::BTreeSet::new();
    let mut embedded_receipts = std::collections::BTreeMap::new();
    for entry in inbox.iter()? {
        let (key, value) = entry?;
        if key.value().first() != Some(&PACKET_KEY_PREFIX) {
            continue;
        }
        let record = decode_inbox_record(value.value())
            .map_err(|_| StoreError::Corrupt("inbox packet record is invalid"))?;
        if packet_key(record.envelope.packet_id).as_slice() != key.value() {
            return Err(StoreError::Corrupt("inbox packet key disagrees"));
        }
        present_packet_ids.insert(record.envelope.packet_id);
        embedded_receipts.insert(record.envelope.packet_id, record.receipt);
    }
    let mut referenced_deliveries = std::collections::BTreeSet::new();
    let mut expected_allocators = std::collections::BTreeMap::new();
    for (packet_id, (sender, binding)) in &replay_by_packet {
        let indexed_receipt = receipts
            .get(packet_id.as_bytes().as_slice())?
            .map(|value| decode_receipt(value.value()))
            .transpose()
            .map_err(|_| StoreError::Corrupt("replay binding receipt is invalid"))?;
        let receipt = match indexed_receipt.as_ref() {
            Some(receipt) => receipt,
            None if present_packet_ids.contains(packet_id) => {
                embedded_receipts.get(packet_id).ok_or(StoreError::Corrupt(
                    "present inbox packet receipt is missing",
                ))?
            }
            None => {
                return Err(StoreError::Corrupt(
                    "compacted replay binding receipt evidence is missing",
                ));
            }
        };
        let unsigned = &receipt.unsigned;
        if unsigned.packet_id != *packet_id
            || unsigned.delivery_id != binding.delivery_id
            || unsigned.delivery_revision != binding.delivery_revision
            || unsigned.sender_account != sender.account_id
        {
            return Err(StoreError::Corrupt("replay binding receipt disagrees"));
        }
        if unsigned.receipt_seq == 0 {
            return Err(StoreError::Corrupt("inbox receipt sequence is zero"));
        }
        let allocator_key = receiver_key(InboxReceiverSelector {
            account_id: unsigned.receiver_account,
            device_id: unsigned.receiving_device,
            device_generation: unsigned.receiving_device_generation,
        });
        expected_allocators
            .entry(allocator_key.to_vec())
            .and_modify(|sequence: &mut u64| *sequence = (*sequence).max(unsigned.receipt_seq))
            .or_insert(unsigned.receipt_seq);
        let key = delivery_key(binding.delivery_id);
        let delivery = inbox.get(key.as_slice())?.ok_or(StoreError::Corrupt(
            "replay binding delivery row is missing",
        ))?;
        let delivery = decode_delivery_binding(delivery.value())
            .map_err(|_| StoreError::Corrupt("replay binding delivery row is invalid"))?;
        if delivery.sender != *sender || delivery.recipient_account != unsigned.receiver_account {
            return Err(StoreError::Corrupt("replay binding delivery row disagrees"));
        }
        referenced_deliveries.insert(key.to_vec());
    }
    let allocators = read.open_table(schema::RECEIPT_ALLOCATORS)?;
    if allocators.len()? > MAX_REPLAY_SENDERS {
        return Err(StoreError::Corrupt("receipt allocator count exceeds quota"));
    }
    let mut observed_allocators = std::collections::BTreeMap::new();
    for entry in allocators.iter()? {
        let (key, value) = entry?;
        let generation = if key.value().len() == 68 {
            u32::from_be_bytes(key.value()[64..].try_into().expect("fixed slice"))
        } else {
            0
        };
        let sequence = decode_allocator(value.value())
            .map_err(|_| StoreError::Corrupt("receipt allocator is invalid"))?;
        if generation == 0 || sequence == u64::MAX {
            return Err(StoreError::Corrupt("receipt allocator is invalid"));
        }
        observed_allocators.insert(key.value().to_vec(), sequence);
    }
    if observed_allocators != expected_allocators {
        return Err(StoreError::Corrupt(
            "receipt allocators disagree with receipt evidence",
        ));
    }
    let mut packet_count = 0_u64;
    let mut inbox_bytes = 0_u64;
    let mut expected_processing = std::collections::BTreeMap::new();
    let mut expected_compaction = std::collections::BTreeMap::new();
    for entry in inbox.iter()? {
        let (key, value) = entry?;
        inbox_bytes = inbox_bytes
            .checked_add(value.value().len() as u64)
            .ok_or(StoreError::Corrupt("inbox byte count overflow"))?;
        match key.value().first() {
            Some(&PACKET_KEY_PREFIX) => {
                packet_count += 1;
                let record = decode_inbox_record(value.value())
                    .map_err(|_| StoreError::Corrupt("inbox packet record is invalid"))?;
                if packet_key(record.envelope.packet_id).as_slice() != key.value() {
                    return Err(StoreError::Corrupt("inbox packet key disagrees"));
                }
                let expected = match record.processing {
                    ProcessingState::Pending => Some((0, 0)),
                    ProcessingState::Claimed {
                        generation,
                        lease_until_ms,
                    } if generation > 0 && lease_until_ms > 0 => Some((lease_until_ms, generation)),
                    ProcessingState::Processed => {
                        let received_at_ms = record.receipt.unsigned.received_at_ms;
                        let index_key =
                            compaction_index_key(received_at_ms, record.envelope.packet_id);
                        let index_value = encode_compaction_index_value(
                            received_at_ms,
                            record.envelope.packet_id,
                        );
                        if expected_compaction
                            .insert(index_key.to_vec(), index_value.to_vec())
                            .is_some()
                        {
                            return Err(StoreError::Corrupt(
                                "inbox compaction index has duplicate packet rows",
                            ));
                        }
                        None
                    }
                    ProcessingState::Claimed { .. } => {
                        return Err(StoreError::Corrupt("inbox processing claim is invalid"));
                    }
                };
                if let Some((ready_at_ms, claim_generation)) = expected {
                    let index_key = processing_index_key(ready_at_ms, record.envelope.packet_id);
                    let index_value =
                        encode_processing_index_value(ProcessingIndexValue { claim_generation });
                    if expected_processing
                        .insert(index_key.to_vec(), index_value.to_vec())
                        .is_some()
                    {
                        return Err(StoreError::Corrupt(
                            "inbox processing index has duplicate packet rows",
                        ));
                    }
                }
                let receiver = InboxReceiverSelector {
                    account_id: record.receipt.unsigned.receiver_account,
                    device_id: record.receipt.unsigned.receiving_device,
                    device_generation: record.receipt.unsigned.receiving_device_generation,
                };
                validate_receipt(&record.envelope, receiver, None, &record.receipt)
                    .map_err(|_| StoreError::Corrupt("inbox receipt direction is invalid"))?;
                if let Some(indexed) =
                    receipts.get(record.envelope.packet_id.as_bytes().as_slice())?
                {
                    let indexed = super::codec::decode_indexed_receipt(indexed.value())
                        .map_err(|_| StoreError::Corrupt("inbox receipt is invalid"))?;
                    if indexed.receipt != record.receipt
                        || indexed.envelope_commitment
                            != super::codec::derive_envelope_commitment(&record.envelope)
                                .map_err(|_| {
                                    StoreError::Corrupt("inbox envelope commitment is invalid")
                                })?
                    {
                        return Err(StoreError::Corrupt("inbox receipt indexes disagree"));
                    }
                }
                let sender = sender_selector(&record.envelope);
                let evidence = bindings
                    .get(replay_binding_key(sender, record.envelope.packet_seq).as_slice())?
                    .ok_or(StoreError::Corrupt(
                        "inbox packet replay evidence is missing",
                    ))?;
                let evidence = decode_packet_binding(evidence.value())
                    .map_err(|_| StoreError::Corrupt("inbox replay evidence is invalid"))?;
                if evidence != packet_binding(&record.envelope) {
                    return Err(StoreError::Corrupt("inbox replay evidence disagrees"));
                }
            }
            Some(&DELIVERY_KEY_PREFIX) => {
                decode_delivery_binding(value.value())
                    .map_err(|_| StoreError::Corrupt("inbox delivery binding is invalid"))?;
                if !referenced_deliveries.contains(key.value()) {
                    return Err(StoreError::Corrupt(
                        "inbox delivery binding has no replay reference",
                    ));
                }
            }
            _ => return Err(StoreError::Corrupt("inbox key prefix is invalid")),
        }
    }
    for entry in receipts.iter()? {
        let (key, value) = entry?;
        if key.value().len() != 32 {
            return Err(StoreError::Corrupt("inbox receipt key is invalid"));
        }
        inbox_bytes = inbox_bytes
            .checked_add(value.value().len() as u64)
            .ok_or(StoreError::Corrupt("inbox byte count overflow"))?;
        let indexed = super::codec::decode_indexed_receipt(value.value())
            .map_err(|_| StoreError::Corrupt("inbox receipt is invalid"))?;
        let receipt = indexed.receipt;
        if receipt.unsigned.packet_id.as_bytes() != key.value() {
            return Err(StoreError::Corrupt("inbox receipt key disagrees"));
        }
        if !replay_by_packet.contains_key(&receipt.unsigned.packet_id) {
            return Err(StoreError::Corrupt("inbox receipt has no replay binding"));
        }
    }
    let processing = read.open_table(schema::INBOX_PROCESSING)?;
    let cursor = processing
        .get(processing_cursor_key())?
        .ok_or(StoreError::Corrupt("inbox processing cursor is missing"))?;
    decode_processing_cursor(cursor.value())
        .map_err(|_| StoreError::Corrupt("inbox processing cursor is invalid"))?;
    let mut observed_processing = std::collections::BTreeMap::new();
    for entry in processing.iter()? {
        let (key, value) = entry?;
        if is_processing_cursor_key(key.value()) {
            continue;
        }
        decode_processing_index_key(key.value())
            .map_err(|_| StoreError::Corrupt("inbox processing index key is invalid"))?;
        decode_processing_index_value(value.value())
            .map_err(|_| StoreError::Corrupt("inbox processing index value is invalid"))?;
        if observed_processing
            .insert(key.value().to_vec(), value.value().to_vec())
            .is_some()
        {
            return Err(StoreError::Corrupt(
                "inbox processing index has duplicate row",
            ));
        }
    }
    if observed_processing != expected_processing {
        return Err(StoreError::Corrupt(
            "inbox processing index disagrees with packet states",
        ));
    }
    let compaction = read.open_table(schema::INBOX_COMPACTION)?;
    let mut observed_compaction = std::collections::BTreeMap::new();
    for entry in compaction.iter()? {
        let (key, value) = entry?;
        let selector = decode_compaction_index_key(key.value())
            .map_err(|_| StoreError::Corrupt("inbox compaction index key is invalid"))?;
        let value_selector = decode_compaction_index_value(value.value())
            .map_err(|_| StoreError::Corrupt("inbox compaction index value is invalid"))?;
        if selector != value_selector {
            return Err(StoreError::Corrupt(
                "inbox compaction index key and value disagree",
            ));
        }
        if observed_compaction
            .insert(key.value().to_vec(), value.value().to_vec())
            .is_some()
        {
            return Err(StoreError::Corrupt(
                "inbox compaction index has duplicate row",
            ));
        }
    }
    if observed_compaction != expected_compaction {
        return Err(StoreError::Corrupt(
            "inbox compaction index disagrees with packet states",
        ));
    }
    if packet_count > MAX_INBOX_PACKETS || inbox_bytes > MAX_INBOX_BYTES {
        return Err(StoreError::Corrupt("inbox quota is exceeded"));
    }
    let usage = load_usage_in_read(&read)?;
    if usage.packet_rows != packet_count || usage.total_bytes != inbox_bytes {
        return Err(StoreError::Corrupt(
            "inbox usage disagrees with authoritative rows",
        ));
    }
    Ok(())
}

pub(crate) fn audit_relationship_receipt_reference(
    read: &redb::ReadTransaction,
    packet_id: PacketId,
    delivery_id: DeliveryId,
    delivery_revision: u32,
    sender_account: AccountId,
    receiver_account: AccountId,
) -> Result<(), StoreError> {
    let table = read.open_table(schema::INBOX_RECEIPTS)?;
    let value = table
        .get(packet_id.as_bytes().as_slice())?
        .ok_or(StoreError::Corrupt(
            "relationship publication receipt evidence is missing",
        ))?;
    let receipt = decode_receipt(value.value())
        .map_err(|_| StoreError::Corrupt("relationship publication receipt is invalid"))?;
    let unsigned = &receipt.unsigned;
    if unsigned.packet_id != packet_id
        || unsigned.delivery_id != delivery_id
        || unsigned.delivery_revision != delivery_revision
        || unsigned.sender_account != sender_account
        || unsigned.receiver_account != receiver_account
    {
        return Err(StoreError::Corrupt(
            "relationship publication receipt evidence disagrees",
        ));
    }
    Ok(())
}

pub(crate) fn audit_first_packet_receipt(
    read: &redb::ReadTransaction,
    packet_id: PacketId,
    receiver_account: AccountId,
) -> Result<(), StoreError> {
    let table = read.open_table(schema::INBOX_RECEIPTS)?;
    let value = table
        .get(packet_id.as_bytes().as_slice())?
        .ok_or(StoreError::Corrupt(
            "relationship first-publication receipt is missing",
        ))?;
    let receipt = decode_receipt(value.value())
        .map_err(|_| StoreError::Corrupt("relationship first-publication receipt is invalid"))?;
    if receipt.unsigned.packet_id != packet_id
        || receipt.unsigned.receiver_account != receiver_account
    {
        return Err(StoreError::Corrupt(
            "relationship first-publication receipt disagrees",
        ));
    }
    Ok(())
}
