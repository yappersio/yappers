use hub_core::{
    codec::encode_canonical_body,
    ids::{DeliveryId, PacketId},
    packet::PacketEnvelopeV1,
    receipt::ReceiptV1,
    wire::ReceiptStatusV1,
};
use redb::{ReadableTable, ReadableTableMetadata};

use crate::{StoreError, schema};

use super::{
    codec::{
        PACKET_BINDING_BYTES, decode_allocator, decode_receipt, decode_replay, encode_allocator,
        encode_receipt_bytes,
    },
    repository::{
        DELIVERY_KEY_PREFIX, InboxReceiverSelector, InboxStoreError, MAX_INBOX_BYTES,
        MAX_INBOX_PACKETS, MAX_REPLAY_BINDINGS, MAX_REPLAY_BYTES, MAX_REPLAY_SENDERS,
        PACKET_KEY_PREFIX, PacketBinding, REPLAY_BINDING_KEY_BYTES, ReplayState, SenderSelector,
    },
};

pub(super) fn durable_write(
    database: &redb::Database,
) -> Result<redb::WriteTransaction, InboxStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

pub(super) fn prepare_replay_update(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelopeV1,
    _binding: PacketBinding,
) -> Result<ReplayState, InboxStoreError> {
    let sender = sender_selector(envelope);
    let key = replay_key(sender);
    let mut state = {
        let replay = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
        replay
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_replay(value.value()))
            .transpose()?
            .unwrap_or_default()
    };
    state.highest_seen = state.highest_seen.max(envelope.packet_seq);
    state.binding_count = state
        .binding_count
        .checked_add(1)
        .filter(|count| *count <= MAX_REPLAY_BINDINGS)
        .ok_or(InboxStoreError::ReplayBindingQuotaExceeded)?;
    Ok(state)
}

pub(super) fn allocate_receipt_sequence(
    write: &redb::WriteTransaction,
    receiver: InboxReceiverSelector,
) -> Result<u64, InboxStoreError> {
    let key = receiver_key(receiver);
    let current = {
        let allocators = write
            .open_table(schema::RECEIPT_ALLOCATORS)
            .map_err(StoreError::from)?;
        allocators
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_allocator(value.value()))
            .transpose()?
            .unwrap_or(0)
    };
    let next = current
        .checked_add(1)
        .ok_or(InboxStoreError::ReceiptSequenceExhausted)?;
    let encoded = encode_allocator(next);
    let mut allocators = write
        .open_table(schema::RECEIPT_ALLOCATORS)
        .map_err(StoreError::from)?;
    allocators
        .insert(key.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(next)
}

pub(super) fn lookup_indexed_receipt(
    write: &redb::WriteTransaction,
    packet_id: PacketId,
) -> Result<Option<ReceiptV1>, InboxStoreError> {
    let receipts = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    receipts
        .get(packet_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_receipt(value.value()))
        .transpose()
}

pub(super) fn repair_receipt_index(
    write: &redb::WriteTransaction,
    packet_id: PacketId,
    receipt: &ReceiptV1,
) -> Result<(), InboxStoreError> {
    if let Some(indexed) = lookup_indexed_receipt(write, packet_id)? {
        if indexed != *receipt {
            return Err(InboxStoreError::Corrupt("receipt indexes disagree"));
        }
        return Ok(());
    }
    persist_receipt(write, packet_id, receipt)
}

pub(super) fn persist_receipt(
    write: &redb::WriteTransaction,
    packet_id: PacketId,
    receipt: &ReceiptV1,
) -> Result<(), InboxStoreError> {
    let canonical = encode_canonical_body(receipt)?;
    let encoded = encode_receipt_bytes(&canonical)?;
    enforce_inbox_quota(write, 0, encoded.len() as u64)?;
    persist_receipt_bytes(write, packet_id, &encoded)
}

pub(super) fn persist_receipt_bytes(
    write: &redb::WriteTransaction,
    packet_id: PacketId,
    encoded: &[u8],
) -> Result<(), InboxStoreError> {
    let mut receipts = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    receipts
        .insert(packet_id.as_bytes().as_slice(), encoded)
        .map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn enforce_inbox_quota(
    write: &redb::WriteTransaction,
    additional_packets: u64,
    additional_bytes: u64,
) -> Result<(), InboxStoreError> {
    let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
    let mut packets = 0_u64;
    let mut bytes = 0_u64;
    for entry in inbox.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().first() == Some(&PACKET_KEY_PREFIX) {
            packets = packets
                .checked_add(1)
                .ok_or(InboxStoreError::CountQuotaExceeded)?;
        }
        bytes = bytes
            .checked_add(value.value().len() as u64)
            .ok_or(InboxStoreError::ByteQuotaExceeded)?;
    }
    let receipts = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    for entry in receipts.iter().map_err(StoreError::from)? {
        let (_, value) = entry.map_err(StoreError::from)?;
        bytes = bytes
            .checked_add(value.value().len() as u64)
            .ok_or(InboxStoreError::ByteQuotaExceeded)?;
    }
    if packets
        .checked_add(additional_packets)
        .is_none_or(|count| count > MAX_INBOX_PACKETS)
    {
        return Err(InboxStoreError::CountQuotaExceeded);
    }
    if bytes
        .checked_add(additional_bytes)
        .is_none_or(|total| total > MAX_INBOX_BYTES)
    {
        return Err(InboxStoreError::ByteQuotaExceeded);
    }
    Ok(())
}

pub(super) fn enforce_replay_quota(
    write: &redb::WriteTransaction,
    state_key: &[u8],
    replacement_state_bytes: u64,
    add_binding: bool,
) -> Result<(), InboxStoreError> {
    let replay = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
    let old_state_bytes = replay
        .get(state_key)
        .map_err(StoreError::from)?
        .map_or(0, |value| value.value().len() as u64);
    let sender_count = replay.len().map_err(StoreError::from)?;
    if old_state_bytes == 0 && sender_count >= MAX_REPLAY_SENDERS {
        return Err(InboxStoreError::ReplayCountQuotaExceeded);
    }
    let mut total = 0_u64;
    for entry in replay.iter().map_err(StoreError::from)? {
        let (_, value) = entry.map_err(StoreError::from)?;
        total = total
            .checked_add(value.value().len() as u64)
            .ok_or(InboxStoreError::ReplayByteQuotaExceeded)?;
    }
    let bindings = write
        .open_table(schema::REPLAY_BINDINGS)
        .map_err(StoreError::from)?;
    let binding_count = bindings.len().map_err(StoreError::from)?;
    if add_binding && binding_count >= MAX_REPLAY_BINDINGS {
        return Err(InboxStoreError::ReplayBindingQuotaExceeded);
    }
    for entry in bindings.iter().map_err(StoreError::from)? {
        let (_, value) = entry.map_err(StoreError::from)?;
        total = total
            .checked_add(value.value().len() as u64)
            .ok_or(InboxStoreError::ReplayByteQuotaExceeded)?;
    }
    let binding_bytes = if add_binding {
        PACKET_BINDING_BYTES as u64
    } else {
        0
    };
    if total
        .checked_sub(old_state_bytes)
        .and_then(|value| value.checked_add(replacement_state_bytes))
        .and_then(|value| value.checked_add(binding_bytes))
        .is_none_or(|value| value > MAX_REPLAY_BYTES)
    {
        return Err(InboxStoreError::ReplayByteQuotaExceeded);
    }
    Ok(())
}

pub(super) fn validate_receiver(
    envelope: &PacketEnvelopeV1,
    receiver: InboxReceiverSelector,
) -> Result<(), InboxStoreError> {
    if receiver.device_generation == 0 || receiver.account_id != envelope.to_account {
        Err(InboxStoreError::ReceiverMismatch)
    } else {
        Ok(())
    }
}

pub(super) fn validate_receipt(
    envelope: &PacketEnvelopeV1,
    receiver: InboxReceiverSelector,
    expected_sequence: Option<u64>,
    receipt: &ReceiptV1,
) -> Result<(), InboxStoreError> {
    let unsigned = &receipt.unsigned;
    if unsigned.delivery_id != envelope.delivery_id
        || unsigned.delivery_revision != envelope.delivery_revision
        || unsigned.packet_id != envelope.packet_id
        || unsigned.sender_account != envelope.from_account
        || unsigned.receiver_account != envelope.to_account
        || unsigned.receiving_device != receiver.device_id
        || unsigned.receiving_device_generation != receiver.device_generation
        || unsigned.recipient_manifest_id != envelope.recipient_manifest_id
        || unsigned.status != ReceiptStatusV1::RECEIVED
        || expected_sequence.is_some_and(|sequence| unsigned.receipt_seq != sequence)
    {
        return Err(InboxStoreError::ReceiptMismatch);
    }
    encode_canonical_body(receipt)?;
    Ok(())
}

pub(super) fn sender_selector(envelope: &PacketEnvelopeV1) -> SenderSelector {
    SenderSelector {
        account_id: envelope.from_account,
        device_id: envelope.from_device,
        device_generation: envelope.from_device_generation,
    }
}

pub(super) fn packet_binding(envelope: &PacketEnvelopeV1) -> PacketBinding {
    PacketBinding {
        packet_id: envelope.packet_id,
        delivery_id: envelope.delivery_id,
        delivery_revision: envelope.delivery_revision,
    }
}

pub(super) fn packet_key(packet_id: PacketId) -> [u8; 33] {
    let mut key = [0_u8; 33];
    key[0] = PACKET_KEY_PREFIX;
    key[1..].copy_from_slice(packet_id.as_bytes());
    key
}

pub(super) fn delivery_key(delivery_id: DeliveryId) -> [u8; 17] {
    let mut key = [0_u8; 17];
    key[0] = DELIVERY_KEY_PREFIX;
    key[1..].copy_from_slice(delivery_id.as_bytes());
    key
}

pub(super) fn replay_key(sender: SenderSelector) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(sender.account_id.as_bytes());
    key[32..64].copy_from_slice(sender.device_id.as_bytes());
    key[64..].copy_from_slice(&sender.device_generation.to_be_bytes());
    key
}

pub(super) fn replay_binding_key(
    sender: SenderSelector,
    sequence: u64,
) -> [u8; REPLAY_BINDING_KEY_BYTES] {
    let mut key = [0_u8; REPLAY_BINDING_KEY_BYTES];
    key[..68].copy_from_slice(&replay_key(sender));
    key[68..].copy_from_slice(&sequence.to_be_bytes());
    key
}

pub(super) fn receiver_key(receiver: InboxReceiverSelector) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(receiver.account_id.as_bytes());
    key[32..64].copy_from_slice(receiver.device_id.as_bytes());
    key[64..].copy_from_slice(&receiver.device_generation.to_be_bytes());
    key
}
