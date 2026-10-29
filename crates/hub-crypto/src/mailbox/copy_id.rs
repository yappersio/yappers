//! Deterministic mailbox identities; no I/O. MB-RETRY: revision is u32BE,
//! open kind is a canonical registry code, and every input has explicit TX framing.

use hub_core::{
    codec::CanonicalBody,
    mailbox::{
        ids::{AllocationId, CopyId, GrantId, SlotId, StoreId},
        receipt::DeviceReceipt,
    },
    wire::Ed25519PublicKey,
};

use super::{mrs::first16, scalar, tx};
use crate::CryptoError;

/// Derives the stable storage copy ID for a 16-byte carrier or receipt identity.
pub fn copy_id(
    key: &[u8; 32],
    store: StoreId,
    logical_id: &[u8; 16],
    revision: u32,
    kind: u16,
) -> Result<CopyId, CryptoError> {
    let transcript = tx(
        "hub.mailbox.copy-id.v1",
        &[
            store.as_bytes(),
            logical_id,
            &revision.to_be_bytes(),
            &scalar(kind)?,
        ],
    )?;
    Ok(CopyId::from_bytes(
        *blake3::keyed_hash(key, &transcript).as_bytes(),
    ))
}

/// Binds a slot to its public key and store; first 16 bytes of the TX hash.
pub fn slot_id(key: Ed25519PublicKey, store: StoreId) -> Result<SlotId, CryptoError> {
    let transcript = tx(
        "hub.mailbox.slot-id.v1",
        &[key.as_bytes(), store.as_bytes()],
    )?;
    first16(blake3::hash(&transcript).as_bytes()).map(SlotId::from_bytes)
}

/// Derives an allocation-bound authority read grant using its public key as tag.
/// Allocation remains private owner state; readers use the ID committed by the
/// verified root-signed authority-access hash, without recomputing this binding.
pub fn authority_read_id(
    allocation: AllocationId,
    key: Ed25519PublicKey,
) -> Result<GrantId, CryptoError> {
    hub_core::mailbox::allocation_binding::grant_id(allocation, key.as_bytes())
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

/// Identifies an exact unsigned receipt set, including its extension bytes.
pub fn receipt_logical_id(canonical_unsigned_receipt: &[u8]) -> Result<[u8; 16], CryptoError> {
    if canonical_unsigned_receipt.len() > DeviceReceipt::MAX_BODY_BYTES {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let transcript = tx("hub.mailbox.receipt-id.v1", &[canonical_unsigned_receipt])?;
    first16(blake3::hash(&transcript).as_bytes())
}

/// Hashes at most two fixed StoreId/service-key/read-grant/read-public-key tuples.
/// Tuples are sorted canonically; duplicate store identities are rejected.
pub fn authority_access_hash(
    seal_key: &[u8; 32],
    tuples: &[[u8; 96]],
) -> Result<[u8; 32], CryptoError> {
    if tuples.is_empty() || tuples.len() > 2 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut tuples = tuples.to_vec();
    tuples.sort_unstable();
    let mut joined = Vec::with_capacity(tuples.len() * 96);
    let mut previous = None;
    for tuple in &tuples {
        let store = first16(tuple)?;
        if previous == Some(store) {
            return Err(CryptoError::InvalidProtocolBody);
        }
        joined.extend_from_slice(tuple);
        previous = Some(store);
    }
    let transcript = tx("hub.mailbox.authority-access.v1", &[seal_key, &joined])?;
    Ok(*blake3::hash(&transcript).as_bytes())
}
