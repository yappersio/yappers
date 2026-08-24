use hub_core::{
    codec::encode_canonical_body,
    ids::{DeliveryId, PacketId},
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::ReceiptStatus,
};
use redb::ReadableTable;

use crate::{StoreError, schema};

use super::{
    codec::{
        PACKET_BINDING_BYTES, IndexedReceipt, decode_allocator, decode_indexed_receipt,
        decode_replay, derive_envelope_commitment, encode_allocator, encode_receipt_bytes,
    },
    replay_usage::{ReplayUsage, load_usage_in_write as load_replay_usage_in_write},
    repository::{
        DELIVERY_KEY_PREFIX, InboxReceiverSelector, InboxStoreError, MAX_REPLAY_BINDINGS,
        MAX_REPLAY_BYTES, MAX_REPLAY_SENDERS, PACKET_KEY_PREFIX, PacketBinding,
        REPLAY_BINDING_KEY_BYTES, ReplayState, SenderSelector,
    },
    usage::{
        InboxCapacityClass, apply_usage_delta, enforce_usage_limits, load_usage_in_write,
        store_usage_in_write,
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
    envelope: &PacketEnvelope,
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

pub(super) fn next_receipt_sequence(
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
    Ok(next)
}

pub(super) fn persist_receipt_sequence(
    write: &redb::WriteTransaction,
    receiver: InboxReceiverSelector,
    receipt_seq: u64,
) -> Result<(), InboxStoreError> {
    let key = receiver_key(receiver);
    let encoded = encode_allocator(receipt_seq);
    let mut allocators = write
        .open_table(schema::RECEIPT_ALLOCATORS)
        .map_err(StoreError::from)?;
    allocators
        .insert(key.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn lookup_indexed_receipt(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
) -> Result<Option<Receipt>, InboxStoreError> {
    Ok(lookup_indexed_receipt_evidence(write, envelope)?.map(|indexed| indexed.receipt))
}

pub(super) fn lookup_indexed_receipt_evidence(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
) -> Result<Option<IndexedReceipt>, InboxStoreError> {
    let receipts = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    let indexed = receipts
        .get(envelope.packet_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_indexed_receipt(value.value()))
        .transpose()?;
    if let Some(indexed) = indexed.as_ref() {
        if derive_envelope_commitment(envelope)? != indexed.envelope_commitment {
            return Err(InboxStoreError::PacketConflict);
        }
    }
    Ok(indexed)
}

pub(super) fn repair_receipt_index(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
    receipt: &Receipt,
    capacity_class: InboxCapacityClass,
) -> Result<(), InboxStoreError> {
    if let Some(indexed) = lookup_indexed_receipt(write, envelope)? {
        if indexed != *receipt {
            return Err(InboxStoreError::Corrupt("receipt indexes disagree"));
        }
        return Ok(());
    }
    persist_missing_receipt(write, envelope, receipt, capacity_class).map(|_| ())
}

pub(super) fn persist_missing_receipt(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
    receipt: &Receipt,
    capacity_class: InboxCapacityClass,
) -> Result<bool, InboxStoreError> {
    if let Some(indexed) = lookup_indexed_receipt(write, envelope)? {
        if indexed != *receipt {
            return Err(InboxStoreError::Corrupt("receipt indexes disagree"));
        }
        return Ok(false);
    }
    let canonical = encode_canonical_body(receipt)?;
    let encoded = encode_receipt_bytes(&canonical, derive_envelope_commitment(envelope)?)?;
    let usage = reserve_inbox_usage_for_new_rows(
        write,
        0,
        u64::try_from(encoded.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?,
        capacity_class,
    )?;
    persist_preaccounted_new_receipt_bytes(write, envelope.packet_id, &encoded)?;
    store_usage_in_write(write, usage)?;
    Ok(true)
}

pub(super) fn persist_preaccounted_new_receipt_bytes(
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

pub(super) fn reserve_inbox_usage_for_new_rows(
    write: &redb::WriteTransaction,
    packet_rows_added: u64,
    encoded_new_row_bytes: u64,
    capacity_class: InboxCapacityClass,
) -> Result<super::usage::InboxUsage, InboxStoreError> {
    let usage = apply_usage_delta(
        load_usage_in_write(write)?,
        packet_rows_added,
        0,
        encoded_new_row_bytes,
        0,
    )?;
    enforce_usage_limits(usage, capacity_class)?;
    Ok(usage)
}

pub(super) fn enforce_replay_quota(
    write: &redb::WriteTransaction,
    state_key: &[u8],
    replacement_state_bytes: u64,
) -> Result<ReplayUsage, InboxStoreError> {
    let old_state_bytes = {
        let replay = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
        replay
            .get(state_key)
            .map_err(StoreError::from)?
            .map(|value| {
                u64::try_from(value.value().len()).map_err(|_| {
                    InboxStoreError::Corrupt("replay state length does not fit usage counter")
                })
            })
            .transpose()?
    };
    let usage = load_replay_usage_in_write(write)?;
    let sender_rows = usage
        .sender_rows
        .checked_add(u64::from(old_state_bytes.is_none()))
        .ok_or(InboxStoreError::ReplayCountQuotaExceeded)?;
    if sender_rows > MAX_REPLAY_SENDERS {
        return Err(InboxStoreError::ReplayCountQuotaExceeded);
    }
    let binding_rows = usage
        .binding_rows
        .checked_add(1)
        .ok_or(InboxStoreError::ReplayBindingQuotaExceeded)?;
    if binding_rows > MAX_REPLAY_BINDINGS {
        return Err(InboxStoreError::ReplayBindingQuotaExceeded);
    }
    let retained_bytes = usage
        .total_bytes
        .checked_sub(old_state_bytes.unwrap_or(0))
        .ok_or(InboxStoreError::Corrupt(
            "replay byte usage disagrees with sender state",
        ))?;
    let total_bytes = retained_bytes
        .checked_add(replacement_state_bytes)
        .and_then(|value| value.checked_add(PACKET_BINDING_BYTES as u64))
        .ok_or(InboxStoreError::ReplayByteQuotaExceeded)?;
    if total_bytes > MAX_REPLAY_BYTES {
        return Err(InboxStoreError::ReplayByteQuotaExceeded);
    }
    Ok(ReplayUsage {
        sender_rows,
        binding_rows,
        total_bytes,
    })
}

pub(super) fn validate_receiver(
    envelope: &PacketEnvelope,
    receiver: InboxReceiverSelector,
) -> Result<(), InboxStoreError> {
    if receiver.device_generation == 0 || receiver.account_id != envelope.to_account {
        Err(InboxStoreError::ReceiverMismatch)
    } else {
        Ok(())
    }
}

pub(super) fn validate_receipt(
    envelope: &PacketEnvelope,
    receiver: InboxReceiverSelector,
    expected_sequence: Option<u64>,
    receipt: &Receipt,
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
        || unsigned.status != ReceiptStatus::RECEIVED
        || expected_sequence.is_some_and(|sequence| unsigned.receipt_seq != sequence)
    {
        return Err(InboxStoreError::ReceiptMismatch);
    }
    encode_canonical_body(receipt)?;
    Ok(())
}

pub(super) fn sender_selector(envelope: &PacketEnvelope) -> SenderSelector {
    SenderSelector {
        account_id: envelope.from_account,
        device_id: envelope.from_device,
        device_generation: envelope.from_device_generation,
    }
}

pub(super) fn packet_binding(envelope: &PacketEnvelope) -> PacketBinding {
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
