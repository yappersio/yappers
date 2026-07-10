use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelopeV1,
    wire::PacketNonceV1,
};
use hub_crypto::{CryptoError, EntropyError, EntropySource};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const ALLOCATOR_BYTES: usize = 2 + 8;
const USAGE_BYTES: usize = 2 + 8 + 8;
const META_BYTES: usize = 2 + 1 + 32 + 32 + 4 + 32 + 4 + 8 + 4 + 8 + 8;
const MAX_PENDING_DELIVERIES: u64 = 10_000;
const MAX_PENDING_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DELIVERY_ID_ATTEMPTS: usize = 4;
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
                attempt_count: 0,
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
        let key = revision_key(delivery_id, meta.active_revision);
        let revision = revisions
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "active outbox revision is missing",
            ))?;
        if u64::try_from(revision.value().len()).ok() != Some(meta.envelope_bytes) {
            return Err(OutboxStoreError::Corrupt(
                "outbox metadata byte count does not match revision",
            ));
        }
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
        if envelope.created_at_ms != meta.created_at_ms {
            return Err(OutboxStoreError::Corrupt(
                "outbox metadata creation time does not match revision",
            ));
        }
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
        let revision_key = revision_key(delivery_id, meta.active_revision);
        let revision = revisions
            .get(revision_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "active outbox revision is missing",
            ))?;
        if u64::try_from(revision.value().len()).ok() != Some(meta.envelope_bytes) {
            return Err(OutboxStoreError::Corrupt(
                "outbox metadata byte count does not match revision",
            ));
        }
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
        if envelope.created_at_ms != meta.created_at_ms {
            return Err(OutboxStoreError::Corrupt(
                "outbox metadata creation time does not match revision",
            ));
        }
        let nonce_key = nonce_key(meta.sender, envelope.nonce.as_bytes());
        let evidence = nonces
            .get(nonce_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(OutboxStoreError::Corrupt(
                "packet nonce evidence is missing",
            ))?;
        if decode_nonce_evidence(evidence.value())? != (envelope.packet_seq, envelope.packet_id) {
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
    bytes[2] = 1;
    bytes[3..35].copy_from_slice(meta.sender.account_id.as_bytes());
    bytes[35..67].copy_from_slice(meta.sender.device_id.as_bytes());
    bytes[67..71].copy_from_slice(&meta.sender.device_generation.to_be_bytes());
    bytes[71..103].copy_from_slice(meta.to_account.as_bytes());
    bytes[103..107].copy_from_slice(&meta.active_revision.to_be_bytes());
    bytes[107..115].copy_from_slice(&meta.created_at_ms.to_be_bytes());
    bytes[115..119].copy_from_slice(&meta.attempt_count.to_be_bytes());
    bytes[119..127].copy_from_slice(&meta.next_retry_at_ms.to_be_bytes());
    bytes[127..135].copy_from_slice(&meta.envelope_bytes.to_be_bytes());
    bytes
}

fn decode_meta(bytes: &[u8]) -> Result<DeliveryMeta, OutboxStoreError> {
    if bytes.len() != META_BYTES || bytes[..2] != VALUE_VERSION.to_be_bytes() || bytes[2] != 1 {
        return Err(OutboxStoreError::Corrupt("outbox metadata is invalid"));
    }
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
    if envelope_bytes == 0 || envelope_bytes > MAX_PENDING_BYTES {
        return Err(OutboxStoreError::Corrupt(
            "outbox metadata envelope size is invalid",
        ));
    }
    Ok(DeliveryMeta {
        state: OutboxState::Pending,
        sender,
        to_account: AccountId::from_bytes(bytes[71..103].try_into().expect("fixed slice")),
        active_revision: u32::from_be_bytes(bytes[103..107].try_into().expect("fixed slice")),
        created_at_ms: u64::from_be_bytes(bytes[107..115].try_into().expect("fixed slice")),
        attempt_count: u32::from_be_bytes(bytes[115..119].try_into().expect("fixed slice")),
        next_retry_at_ms: u64::from_be_bytes(bytes[119..127].try_into().expect("fixed slice")),
        envelope_bytes,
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
    #[error("outbox sender generation reached its packet sequence quota")]
    SequenceQuotaExceeded,
    #[error("outbox delivery id collided repeatedly")]
    DeliveryIdCollision,
    #[error("outbox envelope does not match its allocated identity")]
    EnvelopeMismatch,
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
}
