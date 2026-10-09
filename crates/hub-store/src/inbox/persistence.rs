use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelope,
    receipt::Receipt,
    wire::ReceiptStatus,
};
use redb::ReadableTable;

use crate::{StoreError, schema};

use super::{
    codec::{
        IndexedReceipt, PACKET_BINDING_BYTES, decode_allocator, decode_indexed_receipt,
        decode_packet_binding, decode_replay, derive_envelope_commitment, encode_allocator,
        encode_packet_binding, encode_receipt_bytes, encode_replay,
    },
    replay_usage::{
        ReplayUsage, load_usage_in_write as load_replay_usage_in_write,
        store_usage_in_write as store_replay_usage_in_write,
    },
    repository::{
        DELIVERY_KEY_PREFIX, InboxReceiverSelector, InboxStoreError, PACKET_KEY_PREFIX,
        PacketBinding, REPLAY_BINDING_KEY_BYTES, REPLAY_WINDOW, ReplayState, SenderSelector,
    },
    usage::{InboxCapacityClass, apply_usage_delta, enforce_usage_limits, load_usage_in_write},
};

#[cfg(test)]
thread_local! {
    static DURABLE_WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Test-only: how many durable inbox write transactions this thread began.
#[cfg(test)]
pub(super) fn durable_writes_for_test() -> u64 {
    DURABLE_WRITES.get()
}

pub(super) fn durable_write(
    database: &redb::Database,
) -> Result<redb::WriteTransaction, InboxStoreError> {
    #[cfg(test)]
    DURABLE_WRITES.set(DURABLE_WRITES.get() + 1);
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

/// Records an admitted packet in its sender's replay state (R-FRIEND-5). A binding lives while
/// its inbox packet does or while it is within [`REPLAY_WINDOW`] sequence numbers of the
/// sender's highest: each new binding prunes the sender's bindings that left the window and
/// whose packet is compacted, and compaction prunes its own out-of-window ones. An exact repeat
/// of a pruned generic packet is no longer covered; class3 publication evidence is kept
/// separately. So the replay state stays bounded per sender, and past
/// [`super::replay_order::MAX_REPLAY_BINDINGS`] across all senders (R01) the oldest binding
/// goes: no count locks out a new sender.
pub(super) fn record_replay_in_write(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
    binding: PacketBinding,
) -> Result<(), InboxStoreError> {
    let sender = sender_selector(envelope);
    let state_key = replay_key(sender);
    let (current, current_bytes) = load_replay_state(write, &state_key)?;
    let mut state = current.unwrap_or_default();
    let highest_seen = state.highest_seen.max(envelope.packet_seq);
    let mut usage = load_replay_usage_in_write(write)?;
    let encoded = encode_packet_binding(binding);
    let binding_key = replay_binding_key(sender, envelope.packet_seq);
    write
        .open_table(schema::REPLAY_BINDINGS)
        .map_err(StoreError::from)?
        .insert(binding_key.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    super::replay_order::append(write, &binding_key)?;
    super::retention::anchor(write, envelope.packet_id, binding_key.as_slice())?;
    state.highest_seen = highest_seen;
    state.binding_count = increment(state.binding_count)?;
    usage.binding_rows = increment(usage.binding_rows)?;
    usage.total_bytes = add_bytes(usage.total_bytes, PACKET_BINDING_BYTES as u64)?;
    if let Some(floor) = highest_seen.checked_sub(REPLAY_WINDOW) {
        prune_compacted_bindings(write, sender, floor, &mut state, &mut usage)?;
    }
    store_replay_state(write, &state_key, &state, current_bytes, &mut usage)?;
    evict_oldest_bindings(write, &mut usage)?;
    store_replay_usage_in_write(write, usage)
}

/// R01: while all senders together hold more bindings than the bound, drops the oldest binding
/// whose inbox packet is compacted, through the same removal as a window prune, so its receipt
/// evidence and delivery row follow the retention rules. A binding whose packet is still live
/// moves to the newest end instead (the inbox quota bounds those), and one admission examines
/// at most [`super::retention::TURN_ROWS`] bindings. An order row naming no binding is dropped.
fn evict_oldest_bindings(
    write: &redb::WriteTransaction,
    usage: &mut ReplayUsage,
) -> Result<(), InboxStoreError> {
    let mut examined = 0;
    while usage.binding_rows > super::replay_order::binding_limit()
        && examined < super::retention::TURN_ROWS
    {
        let Some(binding_key) = super::replay_order::oldest(write)? else {
            return Ok(());
        };
        examined += 1;
        let binding = write
            .open_table(schema::REPLAY_BINDINGS)
            .map_err(StoreError::from)?
            .get(binding_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_packet_binding(value.value()))
            .transpose()?;
        let Some(binding) = binding else {
            super::replay_order::remove(write, &binding_key)?;
            continue;
        };
        let live = write
            .open_table(schema::INBOX)
            .map_err(StoreError::from)?
            .get(packet_key(binding.packet_id).as_slice())
            .map_err(StoreError::from)?
            .is_some();
        if live {
            super::replay_order::append(write, &binding_key)?;
            continue;
        }
        let sender = binding_sender(&binding_key)?;
        if !drop_binding(write, sender, binding_sequence(&binding_key)?, usage)? {
            return Err(InboxStoreError::Corrupt(
                "replay binding has no sender state",
            ));
        }
    }
    Ok(())
}

/// After compaction removed the inbox packet of `envelope`: drops its replay binding when it
/// has left its sender's window.
pub(super) fn prune_compacted_binding_in_write(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
) -> Result<(), InboxStoreError> {
    let sender = sender_selector(envelope);
    let state_key = replay_key(sender);
    let (Some(mut state), current_bytes) = load_replay_state(write, &state_key)? else {
        return Ok(());
    };
    if envelope.packet_seq.saturating_add(REPLAY_WINDOW) > state.highest_seen {
        return Ok(());
    }
    let mut usage = load_replay_usage_in_write(write)?;
    if remove_binding(write, sender, envelope.packet_seq, &mut state, &mut usage)? {
        store_replay_state(write, &state_key, &state, current_bytes, &mut usage)?;
        store_replay_usage_in_write(write, usage)?;
    }
    Ok(())
}

/// Undoes the binding [`record_replay_in_write`] wrote for `envelope`, for a delivery refused in
/// the same transaction.
pub(super) fn forget_replay_in_write(
    write: &redb::WriteTransaction,
    envelope: &PacketEnvelope,
) -> Result<(), InboxStoreError> {
    let mut usage = load_replay_usage_in_write(write)?;
    if drop_binding(
        write,
        sender_selector(envelope),
        envelope.packet_seq,
        &mut usage,
    )? {
        store_replay_usage_in_write(write, usage)?;
    }
    Ok(())
}

/// Removes the binding of `sender` at `sequence`, and settles the sender: one left with no
/// binding loses its state, and one that lost its highest binding takes its next highest.
/// Returns false, changing nothing, when the sender has no state or no such binding.
fn drop_binding(
    write: &redb::WriteTransaction,
    sender: SenderSelector,
    sequence: u64,
    usage: &mut ReplayUsage,
) -> Result<bool, InboxStoreError> {
    let state_key = replay_key(sender);
    let (Some(mut state), current_bytes) = load_replay_state(write, &state_key)? else {
        return Ok(false);
    };
    if !remove_binding(write, sender, sequence, &mut state, usage)? {
        return Ok(false);
    }
    if state.binding_count == 0 {
        write
            .open_table(schema::REPLAY)
            .map_err(StoreError::from)?
            .remove(state_key.as_slice())
            .map_err(StoreError::from)?;
        usage.sender_rows = usage
            .sender_rows
            .checked_sub(1)
            .ok_or(InboxStoreError::Corrupt("replay sender usage underflow"))?;
        usage.total_bytes = sub_bytes(usage.total_bytes, current_bytes)?;
    } else {
        if sequence == state.highest_seen {
            state.highest_seen = highest_binding_sequence(write, sender)?;
        }
        store_replay_state(write, &state_key, &state, current_bytes, usage)?;
    }
    Ok(true)
}

fn highest_binding_sequence(
    write: &redb::WriteTransaction,
    sender: SenderSelector,
) -> Result<u64, InboxStoreError> {
    let bindings = write
        .open_table(schema::REPLAY_BINDINGS)
        .map_err(StoreError::from)?;
    let start = replay_binding_key(sender, 0);
    let end = replay_binding_key(sender, u64::MAX);
    let (last, _) = bindings
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .next_back()
        .ok_or(InboxStoreError::Corrupt("replay sender binding is missing"))?
        .map_err(StoreError::from)?;
    binding_sequence(last.value())
}

fn binding_sequence(key: &[u8]) -> Result<u64, InboxStoreError> {
    key.get(68..)
        .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
        .map(u64::from_be_bytes)
        .ok_or(InboxStoreError::Corrupt("replay binding key is invalid"))
}

fn binding_sender(key: &[u8]) -> Result<SenderSelector, InboxStoreError> {
    if key.len() != REPLAY_BINDING_KEY_BYTES {
        return Err(InboxStoreError::Corrupt("replay binding key is invalid"));
    }
    Ok(SenderSelector {
        account_id: AccountId::from_bytes(key[..32].try_into().expect("fixed slice")),
        device_id: DeviceId::from_bytes(key[32..64].try_into().expect("fixed slice")),
        device_generation: u32::from_be_bytes(key[64..68].try_into().expect("fixed slice")),
    })
}

fn load_replay_state(
    write: &redb::WriteTransaction,
    state_key: &[u8],
) -> Result<(Option<ReplayState>, u64), InboxStoreError> {
    let replay = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
    let Some(value) = replay.get(state_key).map_err(StoreError::from)? else {
        return Ok((None, 0));
    };
    Ok((
        Some(decode_replay(value.value())?),
        value.value().len() as u64,
    ))
}

fn store_replay_state(
    write: &redb::WriteTransaction,
    state_key: &[u8],
    state: &ReplayState,
    current_bytes: u64,
    usage: &mut ReplayUsage,
) -> Result<(), InboxStoreError> {
    let encoded = encode_replay(state)?;
    if current_bytes == 0 {
        usage.sender_rows = increment(usage.sender_rows)?;
    }
    usage.total_bytes = add_bytes(
        sub_bytes(usage.total_bytes, current_bytes)?,
        encoded.len() as u64,
    )?;
    write
        .open_table(schema::REPLAY)
        .map_err(StoreError::from)?
        .insert(state_key, encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

/// Drops the bindings of `sender` at or below `floor` whose inbox packet is gone.
fn prune_compacted_bindings(
    write: &redb::WriteTransaction,
    sender: SenderSelector,
    floor: u64,
    state: &mut ReplayState,
    usage: &mut ReplayUsage,
) -> Result<(), InboxStoreError> {
    let expired = {
        let bindings = write
            .open_table(schema::REPLAY_BINDINGS)
            .map_err(StoreError::from)?;
        let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
        let start = replay_binding_key(sender, 0);
        let end = replay_binding_key(sender, floor);
        let mut expired = Vec::new();
        for entry in bindings
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            let binding = decode_packet_binding(value.value())?;
            if inbox
                .get(packet_key(binding.packet_id).as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                expired.push(binding_sequence(key.value())?);
            }
        }
        expired
    };
    for sequence in expired {
        remove_binding(write, sender, sequence, state, usage)?;
    }
    Ok(())
}

fn remove_binding(
    write: &redb::WriteTransaction,
    sender: SenderSelector,
    sequence: u64,
    state: &mut ReplayState,
    usage: &mut ReplayUsage,
) -> Result<bool, InboxStoreError> {
    let removed = write
        .open_table(schema::REPLAY_BINDINGS)
        .map_err(StoreError::from)?
        .remove(replay_binding_key(sender, sequence).as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            Ok::<_, InboxStoreError>((
                value.value().len() as u64,
                decode_packet_binding(value.value())?,
            ))
        })
        .transpose()?;
    let Some((bytes, binding)) = removed else {
        return Ok(false);
    };
    super::replay_order::remove(write, &replay_binding_key(sender, sequence))?;
    super::retention::forget_receipt(write, binding.packet_id)?;
    state.binding_count = state
        .binding_count
        .checked_sub(1)
        .ok_or(InboxStoreError::Corrupt("replay binding count underflow"))?;
    usage.binding_rows = usage
        .binding_rows
        .checked_sub(1)
        .ok_or(InboxStoreError::Corrupt("replay binding usage underflow"))?;
    usage.total_bytes = sub_bytes(usage.total_bytes, bytes)?;
    Ok(true)
}

fn increment(value: u64) -> Result<u64, InboxStoreError> {
    value
        .checked_add(1)
        .ok_or(InboxStoreError::Corrupt("replay count overflow"))
}

fn add_bytes(total: u64, bytes: u64) -> Result<u64, InboxStoreError> {
    total
        .checked_add(bytes)
        .ok_or(InboxStoreError::Corrupt("replay byte usage overflow"))
}

fn sub_bytes(total: u64, bytes: u64) -> Result<u64, InboxStoreError> {
    total.checked_sub(bytes).ok_or(InboxStoreError::Corrupt(
        "replay byte usage disagrees with replay rows",
    ))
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
    let live = write
        .open_table(schema::INBOX)
        .map_err(StoreError::from)?
        .get(packet_key(envelope.packet_id).as_slice())
        .map_err(StoreError::from)?
        .is_some();
    if !live && !super::retention::pinned_in_write(write, envelope.packet_id)? {
        let bindings = write
            .open_table(schema::REPLAY_BINDINGS)
            .map_err(StoreError::from)?;
        let binding = bindings
            .get(replay_binding_key(sender_selector(envelope), envelope.packet_seq).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_packet_binding(value.value()))
            .transpose()?;
        if binding != Some(packet_binding(envelope)) {
            return Ok(None);
        }
    }
    let receipts = write
        .open_table(schema::INBOX_RECEIPTS)
        .map_err(StoreError::from)?;
    let indexed = receipts
        .get(envelope.packet_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_indexed_receipt(value.value()))
        .transpose()?;
    if let Some(indexed) = indexed.as_ref()
        && derive_envelope_commitment(envelope)? != indexed.envelope_commitment
    {
        return Err(InboxStoreError::PacketConflict);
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
    _capacity_class: InboxCapacityClass,
) -> Result<bool, InboxStoreError> {
    if let Some(indexed) = lookup_indexed_receipt(write, envelope)? {
        if indexed != *receipt {
            return Err(InboxStoreError::Corrupt("receipt indexes disagree"));
        }
        return Ok(false);
    }
    let canonical = encode_canonical_body(receipt)?;
    let encoded = encode_receipt_bytes(&canonical, derive_envelope_commitment(envelope)?)?;
    persist_preaccounted_new_receipt_bytes(write, envelope.packet_id, &encoded)?;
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
    drop(receipts);
    let receipt = decode_indexed_receipt(encoded)?.receipt;
    super::retention::register_receipt(write, &receipt, encoded.len())?;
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
