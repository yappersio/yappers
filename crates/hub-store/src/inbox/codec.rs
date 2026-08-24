use blake3::Hasher;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
    packet::PacketEnvelope,
    receipt::Receipt,
};

use super::repository::{
    DeliveryBinding, InboxRecord, InboxStoreError, MAX_REPLAY_BINDINGS, PacketBinding,
    ProcessingState, ReplayState, SenderSelector,
};

const VALUE_VERSION: u16 = 1;
const DELIVERY_BINDING_VERSION: u16 = 2;
const RECEIPT_INDEX_VERSION: u16 = 3;
const RECEIPT_INDEX_INTEGRITY_DOMAIN: &str = "hub.inbox-receipt-index-integrity.v1";
const ENVELOPE_COMMITMENT_DOMAIN: &str = "hub.inbox-canonical-envelope-commitment.v1";
pub(super) const INBOX_HEADER_BYTES: usize = 2 + 1 + 8 + 8 + 4 + 4;
pub(super) const RECEIPT_HEADER_BYTES: usize = 2 + 4 + 32 + 32;
pub(super) const DELIVERY_BINDING_BYTES: usize = 2 + 32 + 32 + 4 + 32;
pub(super) const PACKET_BINDING_BYTES: usize = 2 + 32 + 16 + 4;
const REPLAY_STATE_BYTES: usize = 2 + 8 + 8;
const ALLOCATOR_BYTES: usize = 2 + 8;

pub(super) fn encode_inbox_record(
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

pub(super) fn decode_inbox_record(bytes: &[u8]) -> Result<InboxRecord, InboxStoreError> {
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IndexedReceipt {
    pub(super) receipt: Receipt,
    pub(super) envelope_commitment: [u8; 32],
}

pub(super) fn derive_envelope_commitment(
    envelope: &PacketEnvelope,
) -> Result<[u8; 32], InboxStoreError> {
    // Encode the complete packet-id body canonically without first requiring its
    // derived id to match. This lets exact-redelivery comparison classify reused
    // packet ids as PacketConflict before later integrity/receipt validation.
    let canonical_id_body = encode_canonical_body(&envelope.packet_id_body())?;
    let mut hasher = Hasher::new_derive_key(ENVELOPE_COMMITMENT_DOMAIN);
    hasher.update(
        &u64::try_from(canonical_id_body.len())
            .map_err(|_| InboxStoreError::ByteQuotaExceeded)?
            .to_be_bytes(),
    );
    hasher.update(&canonical_id_body);
    hasher.update(envelope.packet_id.as_bytes());
    hasher.update(envelope.device_signature.as_bytes());
    Ok(*hasher.finalize().as_bytes())
}

pub(super) fn encode_receipt_bytes(
    receipt: &[u8],
    envelope_commitment: [u8; 32],
) -> Result<Vec<u8>, InboxStoreError> {
    let length = u32::try_from(receipt.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
    let mut bytes = Vec::with_capacity(RECEIPT_HEADER_BYTES + receipt.len());
    bytes.extend_from_slice(&RECEIPT_INDEX_VERSION.to_be_bytes());
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(&envelope_commitment);
    let mut hasher = Hasher::new_derive_key(RECEIPT_INDEX_INTEGRITY_DOMAIN);
    hasher.update(&envelope_commitment);
    hasher.update(receipt);
    bytes.extend_from_slice(hasher.finalize().as_bytes());
    bytes.extend_from_slice(receipt);
    Ok(bytes)
}

pub(super) fn decode_receipt(bytes: &[u8]) -> Result<Receipt, InboxStoreError> {
    Ok(decode_indexed_receipt(bytes)?.receipt)
}

pub(super) fn decode_indexed_receipt(bytes: &[u8]) -> Result<IndexedReceipt, InboxStoreError> {
    if bytes.len() < RECEIPT_HEADER_BYTES
        || u16::from_be_bytes(bytes[..2].try_into().expect("fixed slice")) != RECEIPT_INDEX_VERSION
    {
        return Err(InboxStoreError::Corrupt("receipt header is invalid"));
    }
    let length = u32::from_be_bytes(bytes[2..6].try_into().expect("fixed slice")) as usize;
    if RECEIPT_HEADER_BYTES.checked_add(length) != Some(bytes.len()) {
        return Err(InboxStoreError::Corrupt("receipt bounds are invalid"));
    }
    let envelope_commitment: [u8; 32] = bytes[6..38]
        .try_into()
        .expect("receipt envelope commitment slice is fixed");
    let canonical = &bytes[RECEIPT_HEADER_BYTES..];
    let mut hasher = Hasher::new_derive_key(RECEIPT_INDEX_INTEGRITY_DOMAIN);
    hasher.update(&envelope_commitment);
    hasher.update(canonical);
    if hasher.finalize().as_bytes().as_slice() != &bytes[38..RECEIPT_HEADER_BYTES] {
        return Err(InboxStoreError::Corrupt(
            "receipt integrity digest is invalid",
        ));
    }
    Ok(IndexedReceipt {
        receipt: decode_canonical_body(canonical)?,
        envelope_commitment,
    })
}

pub(super) fn encode_delivery_binding(binding: DeliveryBinding) -> [u8; DELIVERY_BINDING_BYTES] {
    let mut bytes = [0_u8; DELIVERY_BINDING_BYTES];
    bytes[..2].copy_from_slice(&DELIVERY_BINDING_VERSION.to_be_bytes());
    bytes[2..34].copy_from_slice(binding.sender.account_id.as_bytes());
    bytes[34..66].copy_from_slice(binding.sender.device_id.as_bytes());
    bytes[66..70].copy_from_slice(&binding.sender.device_generation.to_be_bytes());
    bytes[70..102].copy_from_slice(binding.recipient_account.as_bytes());
    bytes
}

pub(super) fn decode_delivery_binding(bytes: &[u8]) -> Result<DeliveryBinding, InboxStoreError> {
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

pub(super) fn encode_packet_binding(binding: PacketBinding) -> [u8; PACKET_BINDING_BYTES] {
    let mut bytes = [0_u8; PACKET_BINDING_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..34].copy_from_slice(binding.packet_id.as_bytes());
    bytes[34..50].copy_from_slice(binding.delivery_id.as_bytes());
    bytes[50..54].copy_from_slice(&binding.delivery_revision.to_be_bytes());
    bytes
}

pub(super) fn decode_packet_binding(bytes: &[u8]) -> Result<PacketBinding, InboxStoreError> {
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

pub(super) fn encode_replay(state: &ReplayState) -> Result<Vec<u8>, InboxStoreError> {
    if state.binding_count == 0 || state.highest_seen == 0 {
        return Err(InboxStoreError::Corrupt("replay state is empty"));
    }
    let mut bytes = Vec::with_capacity(REPLAY_STATE_BYTES);
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&state.highest_seen.to_be_bytes());
    bytes.extend_from_slice(&state.binding_count.to_be_bytes());
    Ok(bytes)
}

pub(super) fn decode_replay(bytes: &[u8]) -> Result<ReplayState, InboxStoreError> {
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

pub(super) fn encode_allocator(sequence: u64) -> [u8; ALLOCATOR_BYTES] {
    let mut bytes = [0_u8; ALLOCATOR_BYTES];
    bytes[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes[2..].copy_from_slice(&sequence.to_be_bytes());
    bytes
}

pub(super) fn decode_allocator(bytes: &[u8]) -> Result<u64, InboxStoreError> {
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
