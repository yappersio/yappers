use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelopeV1,
    receipt::ReceiptV1,
    wire::{PacketNonceV1, ReceiptStatusV1},
};
use hub_crypto::{CryptoError, EntropyError, EntropySource, VerifiedReceiptV1};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const ALLOCATOR_BYTES: usize = 2 + 8;
const USAGE_BYTES: usize = 2 + 8 + 8;
const META_BYTES: usize = 2 + 1 + 32 + 32 + 4 + 32 + 4 + 8 + 4 + 8 + 8 + 1 + 8 + 1 + 8;
const ATTEMPT_BYTES: usize = 2 + 8 + 8;
const MAX_PENDING_DELIVERIES: u64 = 10_000;
const MAX_PENDING_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TERMINAL_DELIVERIES: usize = 10_000;
const MAX_ATTEMPTS_PER_DELIVERY: u32 = 64;
const MAX_ATTEMPT_QUERY: usize = 50;
const MAX_DELIVERY_ID_ATTEMPTS: usize = 4;
const MAX_REVISIONS_PER_DELIVERY: u32 = 8;
const MAX_PACKET_SEQUENCES: u64 = 1_000_000;
const USAGE_KEY: &str = "pending";
const EVIDENCE_USAGE_KEY: &str = "count";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SenderSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxAllocation {
    pub delivery_id: DeliveryId,
    pub delivery_revision: u32,
    pub packet_seq: u64,
    pub nonce: PacketNonceV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxState {
    Pending,
    Delivered,
    Cancelled,
    Expired,
    DeadLetter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxStatus {
    pub state: OutboxState,
    pub attempt_count: u32,
    pub next_retry_at_ms: u64,
    pub last_attempt_at_ms: Option<u64>,
    pub terminal_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxAttempt {
    pub attempt_number: u32,
    pub attempted_at_ms: u64,
    pub next_retry_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxDelivery {
    pub state: OutboxState,
    pub envelope: PacketEnvelopeV1,
    pub attempt_count: u32,
    pub next_retry_at_ms: u64,
}

#[derive(Clone, Copy)]
struct DeliveryMeta {
    state: OutboxState,
    sender: SenderSelector,
    to_account: AccountId,
    active_revision: u32,
    created_at_ms: u64,
    attempt_count: u32,
    next_retry_at_ms: u64,
    envelope_bytes: u64,
    last_attempt_at_ms: Option<u64>,
    terminal_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Usage {
    count: u64,
    bytes: u64,
}

pub struct OutboxRepository<'store> {
    store: &'store Store,
}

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
    let receipt: ReceiptV1 = decode_canonical_body(value)
        .map_err(|_| OutboxStoreError::Corrupt("receipt archive is not canonical"))?;
    let unsigned = &receipt.unsigned;
    if unsigned.status != ReceiptStatusV1::RECEIVED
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
        if count > MAX_PENDING_DELIVERIES as usize * MAX_REVISIONS_PER_DELIVERY as usize {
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
        if meta.state != OutboxState::Pending || revision > meta.active_revision {
            return Err(OutboxStoreError::Corrupt("orphan outbox revision"));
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

impl<'store> OutboxRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn enqueue_new<E, F>(
        &self,
        sender: SenderSelector,
        to_account: AccountId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelopeV1, CryptoError>,
    {
        if sender.device_generation == 0 {
            return Err(OutboxStoreError::InvalidSender);
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut allocators = write
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let mut nonces = write
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let mut sequences = write
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let mut evidence_usage = write
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;

            let usage_bytes = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let usage = usage_bytes
                .as_deref()
                .map(decode_usage)
                .transpose()?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?;
            let evidence_count = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?;
            let evidence_count = decode_evidence_usage(&evidence_count)?;
            if evidence_count >= MAX_PACKET_SEQUENCES {
                return Err(OutboxStoreError::SequenceQuotaExceeded);
            }
            let allocator_key = sender_key(sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let persisted_allocator = allocator_bytes
                .as_deref()
                .map(decode_allocator)
                .transpose()?;
            validate_allocator_evidence(&sequences, &nonces, sender, persisted_allocator)?;
            if usage.count >= MAX_PENDING_DELIVERIES {
                return Err(OutboxStoreError::CountQuotaExceeded);
            }

            let delivery_id = allocate_delivery_id(&outbox, entropy)?;
            let last_seq = persisted_allocator.unwrap_or(0);
            let packet_seq = next_packet_seq(last_seq)?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: 0,
                packet_seq,
                nonce: PacketNonceV1::from_bytes(nonce),
            };
            let envelope = build(allocation, entropy)?;
            validate_envelope(&envelope, allocation, sender, to_account)?;
            let canonical = encode_canonical_body(&envelope)?;
            let encoded_revision = encode_revision(&canonical)?;
            let envelope_bytes = u64::try_from(encoded_revision.len())
                .map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
            let next_bytes = usage
                .bytes
                .checked_add(envelope_bytes)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            if next_bytes > MAX_PENDING_BYTES {
                return Err(OutboxStoreError::ByteQuotaExceeded);
            }

            let nonce_key = nonce_key(sender, envelope.nonce.as_bytes());
            if let Some(existing) = nonces.get(nonce_key.as_slice()).map_err(StoreError::from)? {
                decode_nonce_evidence(existing.value())?;
                return Err(OutboxStoreError::NonceReuse);
            }
            let meta = DeliveryMeta {
                state: OutboxState::Pending,
                sender,
                to_account,
                active_revision: 0,
                created_at_ms: envelope.created_at_ms,
                attempt_count: 0,
                next_retry_at_ms: envelope.created_at_ms,
                envelope_bytes,
                last_attempt_at_ms: None,
                terminal_at_ms: None,
            };
            let meta_bytes = encode_meta(meta);
            let revision_key = revision_key(delivery_id, 0);
            let allocator_value = encode_allocator(packet_seq);
            let usage_value = encode_usage(Usage {
                count: usage.count + 1,
                bytes: next_bytes,
            });
            outbox
                .insert(delivery_id.as_bytes().as_slice(), meta_bytes.as_slice())
                .map_err(StoreError::from)?;
            revisions
                .insert(revision_key.as_slice(), encoded_revision.as_slice())
                .map_err(StoreError::from)?;
            allocators
                .insert(allocator_key.as_slice(), allocator_value.as_slice())
                .map_err(StoreError::from)?;
            let nonce_evidence = encode_nonce_evidence(packet_seq, envelope.packet_id);
            nonces
                .insert(nonce_key.as_slice(), nonce_evidence.as_slice())
                .map_err(StoreError::from)?;
            let sequence_key = sequence_key(sender, packet_seq);
            let sequence_evidence =
                encode_sequence_evidence(envelope.nonce.as_bytes(), envelope.packet_id);
            sequences
                .insert(sequence_key.as_slice(), sequence_evidence.as_slice())
                .map_err(StoreError::from)?;
            let evidence_usage_value = encode_evidence_usage(evidence_count + 1);
            evidence_usage
                .insert(EVIDENCE_USAGE_KEY, evidence_usage_value.as_slice())
                .map_err(StoreError::from)?;
            usage_table
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(delivery)
    }

    pub fn refresh_revision<E, F>(
        &self,
        delivery_id: DeliveryId,
        entropy: &mut E,
        build: F,
    ) -> Result<OutboxDelivery, OutboxStoreError>
    where
        E: EntropySource,
        F: FnOnce(OutboxAllocation, &mut E) -> Result<PacketEnvelopeV1, CryptoError>,
    {
        let write = durable_write(self.store.database())?;
        let delivery;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut allocators = write
                .open_table(schema::PACKET_ALLOCATORS)
                .map_err(StoreError::from)?;
            let mut nonces = write
                .open_table(schema::PACKET_NONCES)
                .map_err(StoreError::from)?;
            let mut sequences = write
                .open_table(schema::PACKET_SEQUENCES)
                .map_err(StoreError::from)?;
            let mut evidence_usage = write
                .open_table(schema::PACKET_EVIDENCE_USAGE)
                .map_err(StoreError::from)?;
            let mut usage_table = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;

            let meta_bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&meta_bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            let next_revision = meta
                .active_revision
                .checked_add(1)
                .filter(|revision| *revision < MAX_REVISIONS_PER_DELIVERY)
                .ok_or(OutboxStoreError::RevisionQuotaExceeded)?;
            let revision_key = revision_key(delivery_id, next_revision);
            if revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::Corrupt(
                    "next outbox revision already exists",
                ));
            }
            let usage_bytes = usage_table
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let usage = decode_usage(&usage_bytes)?;
            let evidence_bytes = evidence_usage
                .get(EVIDENCE_USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet evidence usage is missing",
                ))?
                .value()
                .to_vec();
            let evidence_count = decode_evidence_usage(&evidence_bytes)?;
            if evidence_count >= MAX_PACKET_SEQUENCES {
                return Err(OutboxStoreError::SequenceQuotaExceeded);
            }
            let allocator_key = sender_key(meta.sender);
            let allocator_bytes = allocators
                .get(allocator_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "packet allocator is missing for pending delivery",
                ))?
                .value()
                .to_vec();
            let last_seq = decode_allocator(&allocator_bytes)?;
            validate_allocator_evidence(&sequences, &nonces, meta.sender, Some(last_seq))?;
            let packet_seq = next_packet_seq(last_seq)?;
            let mut nonce = [0_u8; 24];
            entropy.fill(&mut nonce)?;
            let allocation = OutboxAllocation {
                delivery_id,
                delivery_revision: next_revision,
                packet_seq,
                nonce: PacketNonceV1::from_bytes(nonce),
            };
            let envelope = build(allocation, entropy)?;
            validate_envelope(&envelope, allocation, meta.sender, meta.to_account)?;
            let encoded_revision = encode_revision(&encode_canonical_body(&envelope)?)?;
            let revision_bytes = u64::try_from(encoded_revision.len())
                .map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
            let next_bytes = usage
                .bytes
                .checked_add(revision_bytes)
                .filter(|bytes| *bytes <= MAX_PENDING_BYTES)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
            if nonces
                .get(nonce_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::NonceReuse);
            }
            revisions
                .insert(revision_key.as_slice(), encoded_revision.as_slice())
                .map_err(StoreError::from)?;
            let allocator_value = encode_allocator(packet_seq);
            allocators
                .insert(allocator_key.as_slice(), allocator_value.as_slice())
                .map_err(StoreError::from)?;
            let nonce_value = encode_nonce_evidence(packet_seq, envelope.packet_id);
            nonces
                .insert(nonce_key.as_slice(), nonce_value.as_slice())
                .map_err(StoreError::from)?;
            let sequence_key = sequence_key(meta.sender, packet_seq);
            let sequence_value =
                encode_sequence_evidence(envelope.nonce.as_bytes(), envelope.packet_id);
            sequences
                .insert(sequence_key.as_slice(), sequence_value.as_slice())
                .map_err(StoreError::from)?;
            let evidence_value = encode_evidence_usage(evidence_count + 1);
            evidence_usage
                .insert(EVIDENCE_USAGE_KEY, evidence_value.as_slice())
                .map_err(StoreError::from)?;
            let usage_value = encode_usage(Usage {
                count: usage.count,
                bytes: next_bytes,
            });
            usage_table
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.active_revision = next_revision;
            meta.next_retry_at_ms = envelope.created_at_ms;
            meta.envelope_bytes = meta
                .envelope_bytes
                .checked_add(revision_bytes)
                .ok_or(OutboxStoreError::ByteQuotaExceeded)?;
            let meta_value = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), meta_value.as_slice())
                .map_err(StoreError::from)?;
            delivery = OutboxDelivery {
                state: OutboxState::Pending,
                envelope,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(delivery)
    }

    pub fn get(&self, delivery_id: DeliveryId) -> Result<Option<OutboxDelivery>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let sequences = read
            .open_table(schema::PACKET_SEQUENCES)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let meta_bytes = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let Some(meta) = meta_bytes.as_deref().map(decode_meta).transpose()? else {
            return Ok(None);
        };
        if meta.state != OutboxState::Pending {
            return Ok(None);
        }
        let key = revision_key(delivery_id, meta.active_revision);
        let revision = revisions
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "active outbox revision is missing",
            ))?;
        let envelope = decode_revision(revision.value())?;
        validate_envelope(
            &envelope,
            OutboxAllocation {
                delivery_id,
                delivery_revision: meta.active_revision,
                packet_seq: envelope.packet_seq,
                nonce: envelope.nonce,
            },
            meta.sender,
            meta.to_account,
        )
        .map_err(|_| OutboxStoreError::Corrupt("stored envelope identity is invalid"))?;
        let sequence_key = sequence_key(meta.sender, envelope.packet_seq);
        let sequence = sequences
            .get(sequence_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox packet sequence evidence is missing",
            ))?;
        if decode_sequence_evidence(sequence.value())?
            != (*envelope.nonce.as_bytes(), envelope.packet_id)
        {
            return Err(OutboxStoreError::Corrupt(
                "outbox packet sequence evidence is inconsistent",
            ));
        }
        let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
        let nonce = nonces
            .get(nonce_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "outbox packet nonce evidence is missing",
            ))?;
        if decode_nonce_evidence(nonce.value())? != (envelope.packet_seq, envelope.packet_id) {
            return Err(OutboxStoreError::Corrupt(
                "outbox packet nonce evidence is inconsistent",
            ));
        }
        Ok(Some(OutboxDelivery {
            state: meta.state,
            envelope,
            attempt_count: meta.attempt_count,
            next_retry_at_ms: meta.next_retry_at_ms,
        }))
    }

    pub fn status(
        &self,
        delivery_id: DeliveryId,
    ) -> Result<Option<OutboxStatus>, OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        Ok(meta
            .as_deref()
            .map(decode_meta)
            .transpose()?
            .map(|meta| OutboxStatus {
                state: meta.state,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            }))
    }

    pub fn record_attempt(
        &self,
        delivery_id: DeliveryId,
        attempted_at_ms: u64,
        next_retry_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        if next_retry_at_ms < attempted_at_ms {
            return Err(OutboxStoreError::InvalidRetrySchedule);
        }
        let write = durable_write(self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut attempts = write
                .open_table(schema::OUTBOX_ATTEMPTS)
                .map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            meta.attempt_count = meta
                .attempt_count
                .checked_add(1)
                .ok_or(OutboxStoreError::AttemptCountExhausted)?;
            meta.next_retry_at_ms = next_retry_at_ms;
            meta.last_attempt_at_ms = Some(attempted_at_ms);
            let current_attempt_key = attempt_key(delivery_id, meta.attempt_count);
            let attempt_value = encode_attempt(attempted_at_ms, next_retry_at_ms);
            attempts
                .insert(current_attempt_key.as_slice(), attempt_value.as_slice())
                .map_err(StoreError::from)?;
            if meta.attempt_count > MAX_ATTEMPTS_PER_DELIVERY {
                let expired_key =
                    attempt_key(delivery_id, meta.attempt_count - MAX_ATTEMPTS_PER_DELIVERY);
                attempts
                    .remove(expired_key.as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(OutboxStoreError::Corrupt(
                        "outbox retained attempt history has a gap",
                    ))?;
            }
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            status = OutboxStatus {
                state: meta.state,
                attempt_count: meta.attempt_count,
                next_retry_at_ms,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: None,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    pub fn attempt_history(
        &self,
        delivery_id: DeliveryId,
        limit: usize,
    ) -> Result<Vec<OutboxAttempt>, OutboxStoreError> {
        if limit > MAX_ATTEMPT_QUERY {
            return Err(OutboxStoreError::InvalidAttemptLimit);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let meta = outbox
            .get(delivery_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::DeliveryNotFound)
            .and_then(|value| decode_meta(value.value()))?;
        let attempts = read
            .open_table(schema::OUTBOX_ATTEMPTS)
            .map_err(StoreError::from)?;
        let retained_start = meta
            .attempt_count
            .saturating_sub(MAX_ATTEMPTS_PER_DELIVERY - 1)
            .max(1);
        let requested_start = meta
            .attempt_count
            .saturating_sub(u32::try_from(limit).expect("bounded limit") - 1)
            .max(retained_start);
        let mut history = Vec::with_capacity(limit.min(meta.attempt_count as usize));
        for attempt_number in (requested_start..=meta.attempt_count).rev() {
            let key = attempt_key(delivery_id, attempt_number);
            let value = attempts
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "outbox retained attempt history has a gap",
                ))?;
            let (attempted_at_ms, next_retry_at_ms) = decode_attempt(value.value())?;
            history.push(OutboxAttempt {
                attempt_number,
                attempted_at_ms,
                next_retry_at_ms,
            });
        }
        Ok(history)
    }

    pub fn cancel(
        &self,
        delivery_id: DeliveryId,
        cancelled_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::Cancelled, cancelled_at_ms, false)
    }

    pub fn expire(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::Expired, now_ms, true)
    }

    pub fn dead_letter(
        &self,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        self.transition_terminal(delivery_id, OutboxState::DeadLetter, now_ms, true)
    }

    pub fn pending_due(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<OutboxDelivery>, OutboxStoreError> {
        if limit == 0 || limit > 100 {
            return Err(OutboxStoreError::InvalidQueryLimit);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let mut due = Vec::with_capacity(limit);
        for entry in outbox.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let meta = decode_meta(value.value())?;
            if meta.state != OutboxState::Pending || meta.next_retry_at_ms > now_ms {
                continue;
            }
            let delivery_id = DeliveryId::from_bytes(
                key.value()
                    .try_into()
                    .map_err(|_| OutboxStoreError::Corrupt("outbox key length is invalid"))?,
            );
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let envelope = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            due.push(OutboxDelivery {
                state: meta.state,
                envelope: decode_revision(envelope.value())?,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: meta.next_retry_at_ms,
            });
            if due.len() == limit {
                break;
            }
        }
        Ok(due)
    }

    pub fn apply_receipt(
        &self,
        verified: VerifiedReceiptV1,
        observed_at_ms: u64,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let receipt = verified.receipt();
        let unsigned = &receipt.unsigned;
        let canonical_receipt = encode_canonical_body(receipt)?;
        let write = durable_write(self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut receipts = write
                .open_table(schema::OUTBOX_RECEIPTS)
                .map_err(StoreError::from)?;
            let mut attempts = write
                .open_table(schema::OUTBOX_ATTEMPTS)
                .map_err(StoreError::from)?;
            let mut usage = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let meta_bytes = outbox
                .get(unsigned.delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&meta_bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            if unsigned.status != ReceiptStatusV1::RECEIVED
                || unsigned.delivery_revision > meta.active_revision
                || unsigned.sender_account != meta.sender.account_id
                || unsigned.receiver_account != meta.to_account
            {
                return Err(OutboxStoreError::ReceiptMismatch);
            }
            let key = revision_key(unsigned.delivery_id, unsigned.delivery_revision);
            let revision = revisions
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "receipt references a missing outbox revision",
                ))?;
            let envelope = decode_revision(revision.value())?;
            if unsigned.packet_id != envelope.packet_id
                || unsigned.recipient_manifest_id != envelope.recipient_manifest_id
            {
                return Err(OutboxStoreError::ReceiptMismatch);
            }
            drop(revision);
            prune_terminal_history(&mut outbox, &mut receipts, &mut attempts, &revisions)?;
            let usage_bytes = usage
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let current_usage = decode_usage(&usage_bytes)?;
            let next_usage = Usage {
                count: current_usage
                    .count
                    .checked_sub(1)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage count underflow"))?,
                bytes: current_usage
                    .bytes
                    .checked_sub(meta.envelope_bytes)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage bytes underflow"))?,
            };
            let archive_key = receipt_key(
                unsigned.delivery_id,
                unsigned.delivery_revision,
                unsigned.packet_id,
            );
            if receipts
                .get(archive_key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(OutboxStoreError::Corrupt(
                    "receipt archive key already exists for pending delivery",
                ));
            }
            remove_revisions(
                &mut revisions,
                unsigned.delivery_id,
                meta.active_revision,
                meta.envelope_bytes,
            )?;
            receipts
                .insert(archive_key.as_slice(), canonical_receipt.as_slice())
                .map_err(StoreError::from)?;
            let usage_value = encode_usage(next_usage);
            usage
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.state = OutboxState::Delivered;
            meta.next_retry_at_ms = 0;
            meta.envelope_bytes = 0;
            meta.terminal_at_ms = Some(observed_at_ms);
            let encoded = encode_meta(meta);
            outbox
                .insert(
                    unsigned.delivery_id.as_bytes().as_slice(),
                    encoded.as_slice(),
                )
                .map_err(StoreError::from)?;
            status = OutboxStatus {
                state: OutboxState::Delivered,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: 0,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    fn transition_terminal(
        &self,
        delivery_id: DeliveryId,
        target: OutboxState,
        now_ms: u64,
        require_expiry: bool,
    ) -> Result<OutboxStatus, OutboxStoreError> {
        let write = durable_write(self.store.database())?;
        let status;
        {
            let mut outbox = write.open_table(schema::OUTBOX).map_err(StoreError::from)?;
            let mut revisions = write
                .open_table(schema::OUTBOX_REVISIONS)
                .map_err(StoreError::from)?;
            let mut usage = write
                .open_table(schema::OUTBOX_USAGE)
                .map_err(StoreError::from)?;
            let mut receipts = write
                .open_table(schema::OUTBOX_RECEIPTS)
                .map_err(StoreError::from)?;
            let mut attempts = write
                .open_table(schema::OUTBOX_ATTEMPTS)
                .map_err(StoreError::from)?;
            let bytes = outbox
                .get(delivery_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::DeliveryNotFound)?
                .value()
                .to_vec();
            let mut meta = decode_meta(&bytes)?;
            if meta.state != OutboxState::Pending {
                return Err(OutboxStoreError::NotPending);
            }
            let revision_key = revision_key(delivery_id, meta.active_revision);
            let revision = revisions
                .get(revision_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt(
                    "active outbox revision is missing",
                ))?;
            let envelope = decode_revision(revision.value())?;
            if require_expiry
                && envelope
                    .expires_at_ms
                    .is_none_or(|expires_at_ms| expires_at_ms > now_ms)
            {
                return Err(OutboxStoreError::NotExpired);
            }
            drop(revision);
            prune_terminal_history(&mut outbox, &mut receipts, &mut attempts, &revisions)?;
            remove_revisions(
                &mut revisions,
                delivery_id,
                meta.active_revision,
                meta.envelope_bytes,
            )?;
            let usage_bytes = usage
                .get(USAGE_KEY)
                .map_err(StoreError::from)?
                .ok_or(OutboxStoreError::Corrupt("outbox usage index is missing"))?
                .value()
                .to_vec();
            let current_usage = decode_usage(&usage_bytes)?;
            let next_usage = Usage {
                count: current_usage
                    .count
                    .checked_sub(1)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage count underflow"))?,
                bytes: current_usage
                    .bytes
                    .checked_sub(meta.envelope_bytes)
                    .ok_or(OutboxStoreError::Corrupt("outbox usage bytes underflow"))?,
            };
            let usage_value = encode_usage(next_usage);
            usage
                .insert(USAGE_KEY, usage_value.as_slice())
                .map_err(StoreError::from)?;
            meta.state = target;
            meta.next_retry_at_ms = 0;
            meta.envelope_bytes = 0;
            meta.terminal_at_ms = Some(now_ms);
            let encoded = encode_meta(meta);
            outbox
                .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            status = OutboxStatus {
                state: target,
                attempt_count: meta.attempt_count,
                next_retry_at_ms: 0,
                last_attempt_at_ms: meta.last_attempt_at_ms,
                terminal_at_ms: meta.terminal_at_ms,
            };
        }
        write.commit().map_err(StoreError::from)?;
        Ok(status)
    }

    pub fn audit(&self, sender: SenderSelector) -> Result<(), OutboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let outbox = read.open_table(schema::OUTBOX).map_err(StoreError::from)?;
        let revisions = read
            .open_table(schema::OUTBOX_REVISIONS)
            .map_err(StoreError::from)?;
        let nonces = read
            .open_table(schema::PACKET_NONCES)
            .map_err(StoreError::from)?;
        let usage = read
            .open_table(schema::OUTBOX_USAGE)
            .map_err(StoreError::from)?;
        let allocators = read
            .open_table(schema::PACKET_ALLOCATORS)
            .map_err(StoreError::from)?;
        let usage_bytes = usage
            .get(USAGE_KEY)
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let persisted_usage = usage_bytes.as_deref().map(decode_usage).transpose()?;
        let allocator_key = sender_key(sender);
        let allocator_bytes = allocators
            .get(allocator_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        let persisted_allocator = allocator_bytes
            .as_deref()
            .map(decode_allocator)
            .transpose()?;
        audit_indexes(
            &outbox,
            &revisions,
            &nonces,
            persisted_usage,
            sender,
            persisted_allocator,
        )
    }
}

fn validate_allocator_evidence<S, N>(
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

fn audit_indexes<O, R, N>(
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

fn allocate_delivery_id(
    outbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    entropy: &mut impl EntropySource,
) -> Result<DeliveryId, OutboxStoreError> {
    for _ in 0..MAX_DELIVERY_ID_ATTEMPTS {
        let mut bytes = [0_u8; DeliveryId::BYTE_LEN];
        entropy.fill(&mut bytes)?;
        let id = DeliveryId::from_bytes(bytes);
        if outbox
            .get(id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .is_none()
        {
            return Ok(id);
        }
    }
    Err(OutboxStoreError::DeliveryIdCollision)
}

fn next_packet_seq(last_seq: u64) -> Result<u64, OutboxStoreError> {
    if last_seq >= MAX_PACKET_SEQUENCES {
        return Err(OutboxStoreError::SequenceQuotaExceeded);
    }
    Ok(last_seq + 1)
}

fn validate_envelope(
    envelope: &PacketEnvelopeV1,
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

fn durable_write(database: &redb::Database) -> Result<redb::WriteTransaction, OutboxStoreError> {
    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(write)
}

fn prune_terminal_history(
    outbox: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    receipts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    attempts: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    revisions: &redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<(), OutboxStoreError> {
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
    if terminal_count < MAX_TERMINAL_DELIVERIES {
        return Ok(());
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
        let receipt: ReceiptV1 = decode_canonical_body(value.value())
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
    Ok(())
}

fn remove_revisions(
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
    if removed_bytes != expected_bytes {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata byte count does not match revisions",
        ));
    }
    Ok(())
}

fn sender_key(sender: SenderSelector) -> Vec<u8> {
    let mut key = Vec::with_capacity(68);
    key.extend_from_slice(sender.account_id.as_bytes());
    key.extend_from_slice(sender.device_id.as_bytes());
    key.extend_from_slice(&sender.device_generation.to_be_bytes());
    key
}

fn nonce_key(sender: SenderSelector, nonce: &[u8; 24]) -> Vec<u8> {
    let mut key = sender_key(sender);
    key.extend_from_slice(nonce);
    key
}

fn sequence_key(sender: SenderSelector, packet_seq: u64) -> Vec<u8> {
    let mut key = sender_key(sender);
    key.extend_from_slice(&packet_seq.to_be_bytes());
    key
}

fn revision_key(delivery_id: DeliveryId, revision: u32) -> [u8; 20] {
    let mut key = [0_u8; 20];
    key[..16].copy_from_slice(delivery_id.as_bytes());
    key[16..].copy_from_slice(&revision.to_be_bytes());
    key
}

fn attempt_key(delivery_id: DeliveryId, attempt_number: u32) -> [u8; 20] {
    revision_key(delivery_id, attempt_number)
}

fn encode_attempt(attempted_at_ms: u64, next_retry_at_ms: u64) -> [u8; ATTEMPT_BYTES] {
    let mut bytes = [0_u8; ATTEMPT_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&attempted_at_ms.to_be_bytes());
    bytes[10..].copy_from_slice(&next_retry_at_ms.to_be_bytes());
    bytes
}

fn decode_attempt(bytes: &[u8]) -> Result<(u64, u64), OutboxStoreError> {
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

fn receipt_key(delivery_id: DeliveryId, revision: u32, packet_id: PacketId) -> [u8; 52] {
    let mut key = [0_u8; 52];
    key[..16].copy_from_slice(delivery_id.as_bytes());
    key[16..20].copy_from_slice(&revision.to_be_bytes());
    key[20..].copy_from_slice(packet_id.as_bytes());
    key
}

fn encode_allocator(last_seq: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut bytes = [0_u8; ALLOCATOR_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&last_seq.to_be_bytes());
    bytes
}

fn decode_allocator(bytes: &[u8]) -> Result<u64, OutboxStoreError> {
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

fn encode_nonce_evidence(packet_seq: u64, packet_id: PacketId) -> [u8; 42] {
    let mut bytes = [0_u8; 42];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&packet_seq.to_be_bytes());
    bytes[10..].copy_from_slice(packet_id.as_bytes());
    bytes
}

fn decode_nonce_evidence(bytes: &[u8]) -> Result<(u64, PacketId), OutboxStoreError> {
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

fn encode_sequence_evidence(nonce: &[u8; 24], packet_id: PacketId) -> [u8; 58] {
    let mut bytes = [0_u8; 58];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..26].copy_from_slice(nonce);
    bytes[26..].copy_from_slice(packet_id.as_bytes());
    bytes
}

fn decode_sequence_evidence(bytes: &[u8]) -> Result<([u8; 24], PacketId), OutboxStoreError> {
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

fn encode_usage(usage: Usage) -> [u8; USAGE_BYTES] {
    let mut bytes = [0_u8; USAGE_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..10].copy_from_slice(&usage.count.to_be_bytes());
    bytes[10..].copy_from_slice(&usage.bytes.to_be_bytes());
    bytes
}

fn decode_usage(bytes: &[u8]) -> Result<Usage, OutboxStoreError> {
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

fn encode_evidence_usage(count: u64) -> [u8; 10] {
    let mut bytes = [0_u8; 10];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&count.to_be_bytes());
    bytes
}

fn decode_evidence_usage(bytes: &[u8]) -> Result<u64, OutboxStoreError> {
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

fn encode_meta(meta: DeliveryMeta) -> [u8; META_BYTES] {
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
    bytes
}

fn encode_optional_time(value: Option<u64>, destination: &mut [u8]) {
    destination[0] = u8::from(value.is_some());
    destination[1..].copy_from_slice(&value.unwrap_or(0).to_be_bytes());
}

fn decode_optional_time(flag: u8, bytes: &[u8]) -> Result<Option<u64>, OutboxStoreError> {
    let value = u64::from_be_bytes(bytes.try_into().expect("fixed optional time"));
    match (flag, value) {
        (0, 0) => Ok(None),
        (1, value) => Ok(Some(value)),
        _ => Err(OutboxStoreError::Corrupt(
            "outbox optional timestamp is invalid",
        )),
    }
}

fn decode_meta(bytes: &[u8]) -> Result<DeliveryMeta, OutboxStoreError> {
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
    if (attempt_count == 0) != last_attempt_at_ms.is_none()
        || (state == OutboxState::Pending) != terminal_at_ms.is_none()
    {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata timestamps are inconsistent",
        ));
    }
    Ok(DeliveryMeta {
        state,
        sender,
        to_account: AccountId::from_bytes(bytes[71..103].try_into().expect("fixed slice")),
        active_revision,
        created_at_ms: u64::from_be_bytes(bytes[107..115].try_into().expect("fixed slice")),
        attempt_count,
        next_retry_at_ms: u64::from_be_bytes(bytes[119..127].try_into().expect("fixed slice")),
        envelope_bytes,
        last_attempt_at_ms,
        terminal_at_ms,
    })
}

fn encode_revision(canonical: &[u8]) -> Result<Vec<u8>, OutboxStoreError> {
    let len = u32::try_from(canonical.len()).map_err(|_| OutboxStoreError::ByteQuotaExceeded)?;
    let mut bytes = Vec::with_capacity(6 + canonical.len());
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(canonical);
    Ok(bytes)
}

fn decode_revision(bytes: &[u8]) -> Result<PacketEnvelopeV1, OutboxStoreError> {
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

#[derive(Debug, thiserror::Error)]
pub enum OutboxStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error("outbox sender selector is invalid")]
    InvalidSender,
    #[error("outbox delivery does not exist")]
    DeliveryNotFound,
    #[error("outbox delivery is not pending")]
    NotPending,
    #[error("outbox delivery has not reached its signed expiry")]
    NotExpired,
    #[error("outbox retry schedule is invalid")]
    InvalidRetrySchedule,
    #[error("outbox attempt count is exhausted")]
    AttemptCountExhausted,
    #[error("outbox query limit is outside 1..=100")]
    InvalidQueryLimit,
    #[error("outbox attempt-history limit exceeds 50")]
    InvalidAttemptLimit,
    #[error("outbox sender generation reached its packet sequence quota")]
    SequenceQuotaExceeded,
    #[error("outbox delivery id collided repeatedly")]
    DeliveryIdCollision,
    #[error("outbox delivery revision quota exceeded")]
    RevisionQuotaExceeded,
    #[error("outbox envelope does not match its allocated identity")]
    EnvelopeMismatch,
    #[error("verified receipt does not match the pending delivery revision")]
    ReceiptMismatch,
    #[error("outbox nonce was already used by this sender generation")]
    NonceReuse,
    #[error("outbox pending delivery count quota exceeded")]
    CountQuotaExceeded,
    #[error("outbox pending byte quota exceeded")]
    ByteQuotaExceeded,
    #[error("outbox canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("outbox storage is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::ReadableTableMetadata;

    #[test]
    fn packet_sequence_quota_boundary_is_exact() {
        assert_eq!(next_packet_seq(0).unwrap(), 1);
        assert_eq!(
            next_packet_seq(MAX_PACKET_SEQUENCES - 1).unwrap(),
            MAX_PACKET_SEQUENCES
        );
        assert!(matches!(
            next_packet_seq(MAX_PACKET_SEQUENCES),
            Err(OutboxStoreError::SequenceQuotaExceeded)
        ));
    }

    #[test]
    fn terminal_history_prunes_oldest_at_exact_bound() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let write = durable_write(store.database()).unwrap();
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            for sequence in 0..MAX_TERMINAL_DELIVERIES {
                let delivery_id = DeliveryId::from_bytes((sequence as u128).to_be_bytes());
                let meta = DeliveryMeta {
                    state: if sequence == 0 {
                        OutboxState::Delivered
                    } else {
                        OutboxState::Cancelled
                    },
                    sender: SenderSelector {
                        account_id: AccountId::from_bytes([1; 32]),
                        device_id: DeviceId::from_bytes([2; 32]),
                        device_generation: 1,
                    },
                    to_account: AccountId::from_bytes([3; 32]),
                    active_revision: 0,
                    created_at_ms: sequence as u64,
                    attempt_count: 0,
                    next_retry_at_ms: 0,
                    envelope_bytes: 0,
                    last_attempt_at_ms: None,
                    terminal_at_ms: Some(sequence as u64),
                };
                let encoded = encode_meta(meta);
                outbox
                    .insert(delivery_id.as_bytes().as_slice(), encoded.as_slice())
                    .unwrap();
            }
            let mut receipts = write.open_table(schema::OUTBOX_RECEIPTS).unwrap();
            let delivered_id = DeliveryId::from_bytes(0_u128.to_be_bytes());
            let receipt = ReceiptV1 {
                version: hub_core::wire::WireVersionV1::new(),
                unsigned: hub_core::receipt::ReceiptUnsignedV1 {
                    version: hub_core::wire::WireVersionV1::new(),
                    delivery_id: delivered_id,
                    delivery_revision: 0,
                    packet_id: PacketId::from_bytes([4; 32]),
                    sender_account: AccountId::from_bytes([1; 32]),
                    receiver_account: AccountId::from_bytes([3; 32]),
                    receiving_device: DeviceId::from_bytes([5; 32]),
                    receiving_device_generation: 1,
                    recipient_manifest_id: hub_core::ids::ManifestId::from_bytes([6; 32]),
                    receipt_seq: 1,
                    status: hub_core::wire::ReceiptStatusV1::RECEIVED,
                    received_at_ms: 0,
                },
                device_signature: hub_core::wire::Ed25519SignatureV1::from_bytes([7; 64]),
            };
            let receipt_archive_key = receipt_key(delivered_id, 0, receipt.unsigned.packet_id);
            let canonical_receipt = encode_canonical_body(&receipt).unwrap();
            receipts
                .insert(receipt_archive_key.as_slice(), canonical_receipt.as_slice())
                .unwrap();
            let mut attempts = write.open_table(schema::OUTBOX_ATTEMPTS).unwrap();
            let revisions = write.open_table(schema::OUTBOX_REVISIONS).unwrap();
            prune_terminal_history(&mut outbox, &mut receipts, &mut attempts, &revisions).unwrap();
            assert_eq!(outbox.len().unwrap(), (MAX_TERMINAL_DELIVERIES - 1) as u64);
            assert!(
                outbox
                    .get(
                        DeliveryId::from_bytes(0_u128.to_be_bytes())
                            .as_bytes()
                            .as_slice()
                    )
                    .unwrap()
                    .is_none()
            );
            assert!(
                receipts
                    .get(receipt_archive_key.as_slice())
                    .unwrap()
                    .is_none()
            );
        }
        write.commit().unwrap();
    }
}
