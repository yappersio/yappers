use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelopeV1,
    receipt::ReceiptV1,
    wire::ReceiptStatusV1,
};
use hub_crypto::{CryptoError, VerifiedPacketV1, VerifiedReceiptV1};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const DELIVERY_BINDING_VERSION: u16 = 2;
const PACKET_KEY_PREFIX: u8 = b'p';
const DELIVERY_KEY_PREFIX: u8 = b'd';
const INBOX_HEADER_BYTES: usize = 2 + 1 + 8 + 8 + 4 + 4;
const RECEIPT_HEADER_BYTES: usize = 2 + 4;
const DELIVERY_BINDING_BYTES: usize = 2 + 32 + 32 + 4 + 32;
const PACKET_BINDING_BYTES: usize = 2 + 32 + 16 + 4;
const REPLAY_STATE_BYTES: usize = 2 + 8 + 8;
const ALLOCATOR_BYTES: usize = 2 + 8;
const REPLAY_BINDING_KEY_BYTES: usize = 32 + 32 + 4 + 8;

pub const MAX_INBOX_PACKETS: u64 = 10_000;
pub const MAX_INBOX_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_REPLAY_SENDERS: u64 = 10_000;
pub const MAX_REPLAY_BINDINGS: u64 = 1_000_000;
pub const MAX_REPLAY_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxReceiveKind {
    NewDelivery,
    DuplicateDelivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InboxReceiverSelector {
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct InboxReceiveContext<'a> {
    pub envelope: &'a PacketEnvelopeV1,
    pub receipt_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxReceiveOutcome {
    pub receipt: ReceiptV1,
    pub kind: InboxReceiveKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxProcessingClaim {
    pub envelope: PacketEnvelopeV1,
    pub claim_generation: u64,
    pub lease_until_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaySnapshot {
    pub highest_seen: u64,
    pub binding_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SenderSelector {
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeliveryBinding {
    sender: SenderSelector,
    recipient_account: AccountId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PacketBinding {
    packet_id: PacketId,
    delivery_id: DeliveryId,
    delivery_revision: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ReplayState {
    highest_seen: u64,
    binding_count: u64,
}

#[derive(Clone, Debug)]
struct InboxRecord {
    envelope: PacketEnvelopeV1,
    receipt: ReceiptV1,
    processing: ProcessingState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ProcessingState {
    #[default]
    Pending,
    Claimed {
        generation: u64,
        lease_until_ms: u64,
    },
    Processed,
}

pub struct InboxRepository<'store> {
    store: &'store Store,
}

impl<'store> InboxRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn receive<F>(
        &self,
        verified: &VerifiedPacketV1,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceiptV1, InboxStoreError>,
    {
        let receiver = InboxReceiverSelector {
            account_id: verified.receiver_account(),
            device_id: verified.receiving_device(),
            device_generation: verified.receiving_device_generation(),
        };
        let envelope = verified.envelope();
        validate_receiver(envelope, receiver)?;
        let canonical_envelope = encode_canonical_body(envelope)?;
        let packet_key = packet_key(envelope.packet_id);
        let write = durable_write(self.store.database())?;

        let existing = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(packet_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_inbox_record(value.value()))
                .transpose()?
        };
        if let Some(record) = existing {
            if &record.envelope != envelope {
                return Err(InboxStoreError::PacketConflict);
            }
            validate_receipt(envelope, receiver, None, &record.receipt)?;
            repair_receipt_index(&write, envelope.packet_id, &record.receipt)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(InboxReceiveOutcome {
                receipt: record.receipt,
                kind: InboxReceiveKind::DuplicateDelivery,
            });
        }

        let sender = sender_selector(envelope);
        let sequence_key = replay_binding_key(sender, envelope.packet_seq);
        let existing_sequence = {
            let bindings = write
                .open_table(schema::REPLAY_BINDINGS)
                .map_err(StoreError::from)?;
            bindings
                .get(sequence_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_packet_binding(value.value()))
                .transpose()?
        };
        let packet_binding = packet_binding(envelope);
        if let Some(existing_binding) = existing_sequence {
            if existing_binding != packet_binding {
                return Err(InboxStoreError::ReplayConflict);
            }
            if let Some(receipt) = lookup_indexed_receipt(&write, envelope.packet_id)? {
                validate_receipt(envelope, receiver, None, &receipt)?;
                write.commit().map_err(StoreError::from)?;
                return Ok(InboxReceiveOutcome {
                    receipt,
                    kind: InboxReceiveKind::DuplicateDelivery,
                });
            }
            let receipt_seq = allocate_receipt_sequence(&write, receiver)?;
            let verified_receipt = build_receipt(InboxReceiveContext {
                envelope,
                receipt_seq,
            })?;
            let receipt = verified_receipt.into_inner();
            validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;
            persist_receipt(&write, envelope.packet_id, &receipt)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(InboxReceiveOutcome {
                receipt,
                kind: InboxReceiveKind::DuplicateDelivery,
            });
        }

        let delivery_key = delivery_key(envelope.delivery_id);
        let prior_delivery = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(delivery_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_delivery_binding(value.value()))
                .transpose()?
        };
        let expected_delivery = DeliveryBinding {
            sender,
            recipient_account: envelope.to_account,
        };
        if prior_delivery.is_some_and(|prior| prior != expected_delivery) {
            return Err(InboxStoreError::DeliveryConflict);
        }

        let replay = prepare_replay_update(&write, envelope, packet_binding)?;
        let kind = if prior_delivery.is_some() {
            InboxReceiveKind::DuplicateDelivery
        } else {
            InboxReceiveKind::NewDelivery
        };
        let receipt_seq = allocate_receipt_sequence(&write, receiver)?;
        let verified_receipt = build_receipt(InboxReceiveContext {
            envelope,
            receipt_seq,
        })?;
        let receipt = verified_receipt.into_inner();
        validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;

        let canonical_receipt = encode_canonical_body(&receipt)?;
        let complete = encode_inbox_record(
            &canonical_envelope,
            &canonical_receipt,
            if kind == InboxReceiveKind::DuplicateDelivery {
                ProcessingState::Processed
            } else {
                ProcessingState::Pending
            },
        )?;
        let encoded_receipt = encode_receipt_bytes(&canonical_receipt)?;
        let delivery_bytes = if prior_delivery.is_none() {
            DELIVERY_BINDING_BYTES as u64
        } else {
            0
        };
        enforce_inbox_quota(
            &write,
            1,
            complete.len() as u64 + encoded_receipt.len() as u64 + delivery_bytes,
        )?;
        enforce_replay_quota(
            &write,
            replay_key(sender).as_slice(),
            encode_replay(&replay)?.len() as u64,
            true,
        )?;

        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .insert(packet_key.as_slice(), complete.as_slice())
                .map_err(StoreError::from)?;
            if prior_delivery.is_none() {
                let encoded = encode_delivery_binding(expected_delivery);
                inbox
                    .insert(delivery_key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
            }
        }
        {
            let encoded = encode_packet_binding(packet_binding);
            let mut bindings = write
                .open_table(schema::REPLAY_BINDINGS)
                .map_err(StoreError::from)?;
            bindings
                .insert(sequence_key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        {
            let encoded = encode_replay(&replay)?;
            let key = replay_key(sender);
            let mut states = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
            states
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        persist_receipt_bytes(&write, envelope.packet_id, &encoded_receipt)?;
        write.commit().map_err(StoreError::from)?;
        Ok(InboxReceiveOutcome { receipt, kind })
    }

    pub fn lookup_receipt(
        &self,
        packet_id: PacketId,
    ) -> Result<Option<ReceiptV1>, InboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let receipts = read
            .open_table(schema::INBOX_RECEIPTS)
            .map_err(StoreError::from)?;
        receipts
            .get(packet_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_receipt(value.value()))
            .transpose()
    }

    pub fn replay_snapshot(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<Option<ReplaySnapshot>, InboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let replay = read.open_table(schema::REPLAY).map_err(StoreError::from)?;
        let key = replay_key(SenderSelector {
            account_id,
            device_id,
            device_generation,
        });
        replay
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| {
                let state = decode_replay(value.value())?;
                Ok(ReplaySnapshot {
                    highest_seen: state.highest_seen,
                    binding_count: state.binding_count,
                })
            })
            .transpose()
    }

    pub fn claim_pending_processing(
        &self,
        now_ms: u64,
        lease_until_ms: u64,
        limit: usize,
    ) -> Result<Vec<InboxProcessingClaim>, InboxStoreError> {
        if !(1..=100).contains(&limit) {
            return Err(InboxStoreError::InvalidQueryLimit);
        }
        if lease_until_ms <= now_ms {
            return Err(InboxStoreError::InvalidProcessingLease);
        }
        let write = durable_write(self.store.database())?;
        let claims = {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let mut candidates = Vec::with_capacity(limit);
            for entry in inbox.iter().map_err(StoreError::from)? {
                let (key, value) = entry.map_err(StoreError::from)?;
                if key.value().first() != Some(&PACKET_KEY_PREFIX) {
                    continue;
                }
                let record = decode_inbox_record(value.value())?;
                let prior_generation = match record.processing {
                    ProcessingState::Pending => 0,
                    ProcessingState::Claimed {
                        generation,
                        lease_until_ms,
                    } if lease_until_ms <= now_ms => generation,
                    ProcessingState::Claimed { .. } | ProcessingState::Processed => continue,
                };
                candidates.push((key.value().to_vec(), record, prior_generation));
                if candidates.len() == limit {
                    break;
                }
            }
            let mut claims = Vec::with_capacity(candidates.len());
            for (key, record, prior_generation) in candidates {
                let generation = prior_generation
                    .checked_add(1)
                    .ok_or(InboxStoreError::ProcessingClaimExhausted)?;
                let envelope = encode_canonical_body(&record.envelope)?;
                let receipt = encode_canonical_body(&record.receipt)?;
                let encoded = encode_inbox_record(
                    &envelope,
                    &receipt,
                    ProcessingState::Claimed {
                        generation,
                        lease_until_ms,
                    },
                )?;
                inbox
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                claims.push(InboxProcessingClaim {
                    envelope: record.envelope,
                    claim_generation: generation,
                    lease_until_ms,
                });
            }
            claims
        };
        write.commit().map_err(StoreError::from)?;
        Ok(claims)
    }

    pub fn mark_processed(
        &self,
        packet_id: PacketId,
        claim_generation: u64,
    ) -> Result<bool, InboxStoreError> {
        let key = packet_key(packet_id);
        let write = durable_write(self.store.database())?;
        let updated = {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let Some(bytes) = inbox
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
            else {
                return Ok(false);
            };
            let record = decode_inbox_record(&bytes)?;
            if matches!(
                record.processing,
                ProcessingState::Claimed { generation, .. } if generation == claim_generation
            ) {
                let envelope = encode_canonical_body(&record.envelope)?;
                let receipt = encode_canonical_body(&record.receipt)?;
                let encoded = encode_inbox_record(&envelope, &receipt, ProcessingState::Processed)?;
                inbox
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                true
            } else {
                false
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(updated)
    }

    pub fn compact_payloads_through(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        packet_seq: u64,
    ) -> Result<u64, InboxStoreError> {
        let sender = SenderSelector {
            account_id,
            device_id,
            device_generation,
        };
        let write = durable_write(self.store.database())?;
        let keys = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let mut keys = Vec::new();
            for entry in inbox.iter().map_err(StoreError::from)? {
                let (key, value) = entry.map_err(StoreError::from)?;
                if key.value().first() != Some(&PACKET_KEY_PREFIX) {
                    continue;
                }
                let record = decode_inbox_record(value.value())?;
                if sender_selector(&record.envelope) == sender
                    && record.envelope.packet_seq <= packet_seq
                    && record.processing == ProcessingState::Processed
                {
                    keys.push(key.value().to_vec());
                }
            }
            keys
        };
        let removed = u64::try_from(keys.len()).map_err(|_| InboxStoreError::CountQuotaExceeded)?;
        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            for key in keys {
                inbox.remove(key.as_slice()).map_err(StoreError::from)?;
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

fn durable_write(database: &redb::Database) -> Result<redb::WriteTransaction, InboxStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

fn prepare_replay_update(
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

fn allocate_receipt_sequence(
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

fn lookup_indexed_receipt(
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

fn repair_receipt_index(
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

fn persist_receipt(
    write: &redb::WriteTransaction,
    packet_id: PacketId,
    receipt: &ReceiptV1,
) -> Result<(), InboxStoreError> {
    let canonical = encode_canonical_body(receipt)?;
    let encoded = encode_receipt_bytes(&canonical)?;
    enforce_inbox_quota(write, 0, encoded.len() as u64)?;
    persist_receipt_bytes(write, packet_id, &encoded)
}

fn persist_receipt_bytes(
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

fn enforce_inbox_quota(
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

fn enforce_replay_quota(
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

fn validate_receiver(
    envelope: &PacketEnvelopeV1,
    receiver: InboxReceiverSelector,
) -> Result<(), InboxStoreError> {
    if receiver.device_generation == 0 || receiver.account_id != envelope.to_account {
        Err(InboxStoreError::ReceiverMismatch)
    } else {
        Ok(())
    }
}

fn validate_receipt(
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

fn sender_selector(envelope: &PacketEnvelopeV1) -> SenderSelector {
    SenderSelector {
        account_id: envelope.from_account,
        device_id: envelope.from_device,
        device_generation: envelope.from_device_generation,
    }
}

fn packet_binding(envelope: &PacketEnvelopeV1) -> PacketBinding {
    PacketBinding {
        packet_id: envelope.packet_id,
        delivery_id: envelope.delivery_id,
        delivery_revision: envelope.delivery_revision,
    }
}

fn packet_key(packet_id: PacketId) -> [u8; 33] {
    let mut key = [0_u8; 33];
    key[0] = PACKET_KEY_PREFIX;
    key[1..].copy_from_slice(packet_id.as_bytes());
    key
}

fn delivery_key(delivery_id: DeliveryId) -> [u8; 17] {
    let mut key = [0_u8; 17];
    key[0] = DELIVERY_KEY_PREFIX;
    key[1..].copy_from_slice(delivery_id.as_bytes());
    key
}

fn replay_key(sender: SenderSelector) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(sender.account_id.as_bytes());
    key[32..64].copy_from_slice(sender.device_id.as_bytes());
    key[64..].copy_from_slice(&sender.device_generation.to_be_bytes());
    key
}

fn replay_binding_key(sender: SenderSelector, sequence: u64) -> [u8; REPLAY_BINDING_KEY_BYTES] {
    let mut key = [0_u8; REPLAY_BINDING_KEY_BYTES];
    key[..68].copy_from_slice(&replay_key(sender));
    key[68..].copy_from_slice(&sequence.to_be_bytes());
    key
}

fn receiver_key(receiver: InboxReceiverSelector) -> [u8; 68] {
    let mut key = [0_u8; 68];
    key[..32].copy_from_slice(receiver.account_id.as_bytes());
    key[32..64].copy_from_slice(receiver.device_id.as_bytes());
    key[64..].copy_from_slice(&receiver.device_generation.to_be_bytes());
    key
}

fn encode_inbox_record(
    envelope: &[u8],
    receipt: &[u8],
    processing: ProcessingState,
) -> Result<Vec<u8>, InboxStoreError> {
    let envelope_len =
        u32::try_from(envelope.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
    let receipt_len =
        u32::try_from(receipt.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
    let mut bytes = Vec::with_capacity(INBOX_HEADER_BYTES + envelope.len() + receipt.len());
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    let (state, generation, lease_until_ms) = match processing {
        ProcessingState::Pending => (0, 0, 0),
        ProcessingState::Claimed {
            generation,
            lease_until_ms,
        } if generation > 0 && lease_until_ms > 0 => (1, generation, lease_until_ms),
        ProcessingState::Processed => (2, 0, 0),
        ProcessingState::Claimed { .. } => {
            return Err(InboxStoreError::Corrupt(
                "inbox processing claim is invalid",
            ));
        }
    };
    bytes.push(state);
    bytes.extend_from_slice(&generation.to_be_bytes());
    bytes.extend_from_slice(&lease_until_ms.to_be_bytes());
    bytes.extend_from_slice(&envelope_len.to_be_bytes());
    bytes.extend_from_slice(&receipt_len.to_be_bytes());
    bytes.extend_from_slice(envelope);
    bytes.extend_from_slice(receipt);
    Ok(bytes)
}

fn decode_inbox_record(bytes: &[u8]) -> Result<InboxRecord, InboxStoreError> {
    if bytes.len() < INBOX_HEADER_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt("inbox record header is invalid"));
    }
    let generation = u64::from_be_bytes(bytes[3..11].try_into().expect("fixed claim generation"));
    let lease_until_ms = u64::from_be_bytes(bytes[11..19].try_into().expect("fixed claim lease"));
    let processing = match (bytes[2], generation, lease_until_ms) {
        (0, 0, 0) => ProcessingState::Pending,
        (1, generation, lease_until_ms) if generation > 0 && lease_until_ms > 0 => {
            ProcessingState::Claimed {
                generation,
                lease_until_ms,
            }
        }
        (2, 0, 0) => ProcessingState::Processed,
        _ => {
            return Err(InboxStoreError::Corrupt(
                "inbox processing state is invalid",
            ));
        }
    };
    let envelope_len = u32::from_be_bytes(bytes[19..23].try_into().expect("fixed slice")) as usize;
    let receipt_len = u32::from_be_bytes(bytes[23..27].try_into().expect("fixed slice")) as usize;
    if INBOX_HEADER_BYTES
        .checked_add(envelope_len)
        .and_then(|value| value.checked_add(receipt_len))
        != Some(bytes.len())
        || receipt_len == 0
    {
        return Err(InboxStoreError::Corrupt("inbox record bounds are invalid"));
    }
    let envelope_end = INBOX_HEADER_BYTES + envelope_len;
    let envelope = decode_canonical_body(&bytes[INBOX_HEADER_BYTES..envelope_end])?;
    let receipt = decode_canonical_body(&bytes[envelope_end..])?;
    Ok(InboxRecord {
        envelope,
        receipt,
        processing,
    })
}

fn encode_receipt_bytes(receipt: &[u8]) -> Result<Vec<u8>, InboxStoreError> {
    let length = u32::try_from(receipt.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
    let mut bytes = Vec::with_capacity(RECEIPT_HEADER_BYTES + receipt.len());
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(receipt);
    Ok(bytes)
}

fn decode_receipt(bytes: &[u8]) -> Result<ReceiptV1, InboxStoreError> {
    if bytes.len() < RECEIPT_HEADER_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt("receipt header is invalid"));
    }
    let length = u32::from_be_bytes(bytes[2..6].try_into().expect("fixed slice")) as usize;
    if RECEIPT_HEADER_BYTES.checked_add(length) != Some(bytes.len()) {
        return Err(InboxStoreError::Corrupt("receipt bounds are invalid"));
    }
    Ok(decode_canonical_body(&bytes[RECEIPT_HEADER_BYTES..])?)
}

fn encode_delivery_binding(binding: DeliveryBinding) -> [u8; DELIVERY_BINDING_BYTES] {
    let mut bytes = [0_u8; DELIVERY_BINDING_BYTES];
    bytes[..2].copy_from_slice(&DELIVERY_BINDING_VERSION.to_be_bytes());
    bytes[2..34].copy_from_slice(binding.sender.account_id.as_bytes());
    bytes[34..66].copy_from_slice(binding.sender.device_id.as_bytes());
    bytes[66..70].copy_from_slice(&binding.sender.device_generation.to_be_bytes());
    bytes[70..102].copy_from_slice(binding.recipient_account.as_bytes());
    bytes
}

fn decode_delivery_binding(bytes: &[u8]) -> Result<DeliveryBinding, InboxStoreError> {
    if bytes.len() != DELIVERY_BINDING_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice"))
            != DELIVERY_BINDING_VERSION
    {
        return Err(InboxStoreError::Corrupt("delivery binding is invalid"));
    }
    let binding = DeliveryBinding {
        sender: SenderSelector {
            account_id: AccountId::from_bytes(bytes[2..34].try_into().expect("fixed slice")),
            device_id: DeviceId::from_bytes(bytes[34..66].try_into().expect("fixed slice")),
            device_generation: u32::from_be_bytes(bytes[66..70].try_into().expect("fixed slice")),
        },
        recipient_account: AccountId::from_bytes(bytes[70..102].try_into().expect("fixed slice")),
    };
    if binding.sender.device_generation == 0 {
        return Err(InboxStoreError::Corrupt(
            "delivery sender generation is zero",
        ));
    }
    Ok(binding)
}

fn encode_packet_binding(binding: PacketBinding) -> [u8; PACKET_BINDING_BYTES] {
    let mut bytes = [0_u8; PACKET_BINDING_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..34].copy_from_slice(binding.packet_id.as_bytes());
    bytes[34..50].copy_from_slice(binding.delivery_id.as_bytes());
    bytes[50..54].copy_from_slice(&binding.delivery_revision.to_be_bytes());
    bytes
}

fn decode_packet_binding(bytes: &[u8]) -> Result<PacketBinding, InboxStoreError> {
    if bytes.len() != PACKET_BINDING_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt("packet binding is invalid"));
    }
    Ok(PacketBinding {
        packet_id: PacketId::from_bytes(bytes[2..34].try_into().expect("fixed slice")),
        delivery_id: DeliveryId::from_bytes(bytes[34..50].try_into().expect("fixed slice")),
        delivery_revision: u32::from_be_bytes(bytes[50..54].try_into().expect("fixed slice")),
    })
}

fn encode_replay(state: &ReplayState) -> Result<Vec<u8>, InboxStoreError> {
    if state.binding_count == 0 || state.highest_seen == 0 {
        return Err(InboxStoreError::Corrupt("replay state is empty"));
    }
    let mut bytes = Vec::with_capacity(REPLAY_STATE_BYTES);
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&state.highest_seen.to_be_bytes());
    bytes.extend_from_slice(&state.binding_count.to_be_bytes());
    Ok(bytes)
}

fn decode_replay(bytes: &[u8]) -> Result<ReplayState, InboxStoreError> {
    if bytes.len() != REPLAY_STATE_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt("replay header is invalid"));
    }
    let highest_seen = u64::from_be_bytes(bytes[2..10].try_into().expect("fixed slice"));
    let binding_count = u64::from_be_bytes(bytes[10..18].try_into().expect("fixed slice"));
    if highest_seen == 0 || binding_count == 0 || binding_count > MAX_REPLAY_BINDINGS {
        return Err(InboxStoreError::Corrupt("replay bounds are invalid"));
    }
    Ok(ReplayState {
        highest_seen,
        binding_count,
    })
}

fn encode_allocator(sequence: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut bytes = [0_u8; ALLOCATOR_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&sequence.to_be_bytes());
    bytes
}

fn decode_allocator(bytes: &[u8]) -> Result<u64, InboxStoreError> {
    if bytes.len() != ALLOCATOR_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != VALUE_VERSION
    {
        return Err(InboxStoreError::Corrupt("receipt allocator is invalid"));
    }
    let sequence = u64::from_be_bytes(bytes[2..].try_into().expect("fixed slice"));
    if sequence == 0 {
        return Err(InboxStoreError::Corrupt("receipt allocator is zero"));
    }
    Ok(sequence)
}

pub(crate) fn audit_inbox(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let states = read.open_table(schema::REPLAY)?;
    if states.len()? > MAX_REPLAY_SENDERS {
        return Err(StoreError::Corrupt("replay sender count exceeds quota"));
    }
    let bindings = read.open_table(schema::REPLAY_BINDINGS)?;
    if bindings.len()? > MAX_REPLAY_BINDINGS {
        return Err(StoreError::Corrupt("replay binding count exceeds quota"));
    }
    let mut observed = std::collections::BTreeMap::<Vec<u8>, (u64, u64)>::new();
    for entry in bindings.iter()? {
        let (key, value) = entry?;
        if key.value().len() != REPLAY_BINDING_KEY_BYTES {
            return Err(StoreError::Corrupt("replay binding key is invalid"));
        }
        let state_key = &key.value()[..68];
        let sequence = u64::from_be_bytes(key.value()[68..].try_into().expect("fixed slice"));
        let generation = u32::from_be_bytes(key.value()[64..68].try_into().expect("fixed slice"));
        if generation == 0 || sequence == 0 {
            return Err(StoreError::Corrupt("replay binding selector is invalid"));
        }
        decode_packet_binding(value.value())
            .map_err(|_| StoreError::Corrupt("replay binding value is invalid"))?;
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
    let inbox = read.open_table(schema::INBOX)?;
    let receipts = read.open_table(schema::INBOX_RECEIPTS)?;
    let allocators = read.open_table(schema::RECEIPT_ALLOCATORS)?;
    if allocators.len()? > MAX_REPLAY_SENDERS {
        return Err(StoreError::Corrupt("receipt allocator count exceeds quota"));
    }
    for entry in allocators.iter()? {
        let (key, value) = entry?;
        let generation = if key.value().len() == 68 {
            u32::from_be_bytes(key.value()[64..].try_into().expect("fixed slice"))
        } else {
            0
        };
        if generation == 0 || decode_allocator(value.value()).is_err() {
            return Err(StoreError::Corrupt("receipt allocator is invalid"));
        }
    }
    let mut packet_count = 0_u64;
    let mut inbox_bytes = 0_u64;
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
                let receiver = InboxReceiverSelector {
                    account_id: record.receipt.unsigned.receiver_account,
                    device_id: record.receipt.unsigned.receiving_device,
                    device_generation: record.receipt.unsigned.receiving_device_generation,
                };
                validate_receipt(&record.envelope, receiver, None, &record.receipt)
                    .map_err(|_| StoreError::Corrupt("inbox receipt direction is invalid"))?;
                audit_receipt_allocator(&allocators, &record.receipt)?;
                if let Some(indexed) =
                    receipts.get(record.envelope.packet_id.as_bytes().as_slice())?
                {
                    let indexed = decode_receipt(indexed.value())
                        .map_err(|_| StoreError::Corrupt("inbox receipt is invalid"))?;
                    if indexed != record.receipt {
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
        let receipt = decode_receipt(value.value())
            .map_err(|_| StoreError::Corrupt("inbox receipt is invalid"))?;
        if receipt.unsigned.packet_id.as_bytes() != key.value() {
            return Err(StoreError::Corrupt("inbox receipt key disagrees"));
        }
        audit_receipt_allocator(&allocators, &receipt)?;
    }
    if packet_count > MAX_INBOX_PACKETS || inbox_bytes > MAX_INBOX_BYTES {
        return Err(StoreError::Corrupt("inbox quota is exceeded"));
    }
    Ok(())
}

fn audit_receipt_allocator(
    allocators: &impl ReadableTable<&'static [u8], &'static [u8]>,
    receipt: &ReceiptV1,
) -> Result<(), StoreError> {
    let unsigned = &receipt.unsigned;
    let key = receiver_key(InboxReceiverSelector {
        account_id: unsigned.receiver_account,
        device_id: unsigned.receiving_device,
        device_generation: unsigned.receiving_device_generation,
    });
    let allocated = allocators
        .get(key.as_slice())?
        .ok_or(StoreError::Corrupt("inbox receipt allocator is missing"))?;
    let allocated = decode_allocator(allocated.value())
        .map_err(|_| StoreError::Corrupt("receipt allocator is invalid"))?;
    if allocated < unsigned.receipt_seq {
        return Err(StoreError::Corrupt("inbox receipt exceeds allocator"));
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum InboxStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("inbox canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("packet id is already bound to different envelope bytes")]
    PacketConflict,
    #[error("delivery id is already bound to a different sender or recipient")]
    DeliveryConflict,
    #[error("sender sequence is already bound to a different packet/delivery/revision")]
    ReplayConflict,
    #[error("receiver selector does not match packet direction")]
    ReceiverMismatch,
    #[error("receipt does not match persisted packet, direction, receiver, or sequence")]
    ReceiptMismatch,
    #[error("receipt sequence allocator is exhausted")]
    ReceiptSequenceExhausted,
    #[error("inbox packet count quota exceeded")]
    CountQuotaExceeded,
    #[error("inbox byte quota exceeded")]
    ByteQuotaExceeded,
    #[error("replay sender count quota exceeded")]
    ReplayCountQuotaExceeded,
    #[error("replay binding count quota exceeded")]
    ReplayBindingQuotaExceeded,
    #[error("replay byte quota exceeded")]
    ReplayByteQuotaExceeded,
    #[error("inbox query limit is outside 1..=100")]
    InvalidQueryLimit,
    #[error("inbox processing lease must end after now")]
    InvalidProcessingLease,
    #[error("inbox processing claim generation is exhausted")]
    ProcessingClaimExhausted,
    #[error("inbox storage is corrupt: {0}")]
    Corrupt(&'static str),
}
