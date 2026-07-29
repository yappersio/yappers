//! Device-local sealing for durable plaintext outbox payloads.

use std::fmt;

use hub_core::{
    bounded::BoundedBytes,
    ids::{AccountId, DeliveryId},
    limits::{INLINE_PLAINTEXT_PAYLOAD_BYTES, PAYLOAD_CIPHERTEXT_BYTES},
    wire::{HpkeEncapsulation, PacketNonce, WireVersion, WrappedKeyCiphertext},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    CryptoError, DeviceKeyBundle, EntropySource,
    provider::{open_payload, seal_payload, unwrap_content_key, wrap_content_key},
};

const RECORD_MAGIC: &[u8; 8] = b"HUBOCMT\0";
const CONTENT_KEY_AAD_DOMAIN: &[u8] = b"hub.local-outbox-content-key-aad.v1";
const PAYLOAD_AAD_DOMAIN: &[u8] = b"hub.local-outbox-payload-aad.v1";
const PLAINTEXT_COMMITMENT_KEY_DOMAIN: &str = "hub.local-outbox-plaintext-commitment-key.v1";
const PLAINTEXT_COMMITMENT_DOMAIN: &[u8] = b"hub.local-outbox-plaintext-commitment.v1";
const PLAINTEXT_COMMITMENT_BYTES: usize = 32;
const AAD_SELECTOR_BYTES: usize = AccountId::BYTE_LEN
    + DeliveryId::BYTE_LEN
    + hub_core::ids::DeviceId::BYTE_LEN
    + size_of::<u32>();

/// Maximum durable encoding accepted by [`SealedOutboxPayload::decode`].
pub const MAX_SEALED_OUTBOX_PAYLOAD_BYTES: usize =
    RECORD_MAGIC.len() + PAYLOAD_CIPHERTEXT_BYTES + 192;

/// Opaque device-local encrypted payload suitable for durable outbox storage.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedOutboxPayload {
    version: WireVersion,
    nonce: PacketNonce,
    encapsulated_key: HpkeEncapsulation,
    wrapped_key: WrappedKeyCiphertext,
    plaintext_commitment: [u8; PLAINTEXT_COMMITMENT_BYTES],
    ciphertext: BoundedBytes<PAYLOAD_CIPHERTEXT_BYTES>,
}

#[derive(Serialize, Deserialize)]
struct SealedOutboxPayloadWire {
    version: WireVersion,
    nonce: PacketNonce,
    encapsulated_key: HpkeEncapsulation,
    wrapped_key: WrappedKeyCiphertext,
    plaintext_commitment: [u8; PLAINTEXT_COMMITMENT_BYTES],
    ciphertext: BoundedBytes<PAYLOAD_CIPHERTEXT_BYTES>,
}

impl SealedOutboxPayload {
    /// Encodes one canonical, bounded durable record.
    pub fn encode(&self) -> Result<Vec<u8>, OutboxPayloadError> {
        self.validate()?;
        let wire = SealedOutboxPayloadWire::from(self);
        let body = postcard::to_allocvec(&wire).map_err(|_| OutboxPayloadError::InvalidEncoding)?;
        let total = RECORD_MAGIC
            .len()
            .checked_add(body.len())
            .ok_or(OutboxPayloadError::InvalidEncoding)?;
        if total > MAX_SEALED_OUTBOX_PAYLOAD_BYTES {
            return Err(OutboxPayloadError::InvalidEncoding);
        }

        let mut encoded = Vec::with_capacity(total);
        encoded.extend_from_slice(RECORD_MAGIC);
        encoded.extend_from_slice(&body);
        Ok(encoded)
    }

    /// Decodes one canonical record without accepting oversized or trailing data.
    pub fn decode(encoded: &[u8]) -> Result<Self, OutboxPayloadError> {
        if encoded.len() > MAX_SEALED_OUTBOX_PAYLOAD_BYTES || !encoded.starts_with(RECORD_MAGIC) {
            return Err(OutboxPayloadError::InvalidEncoding);
        }
        let body = &encoded[RECORD_MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<SealedOutboxPayloadWire>(body)
            .map_err(|_| OutboxPayloadError::InvalidEncoding)?;
        if !trailing.is_empty() {
            return Err(OutboxPayloadError::InvalidEncoding);
        }
        let canonical =
            postcard::to_allocvec(&wire).map_err(|_| OutboxPayloadError::InvalidEncoding)?;
        if canonical.as_slice() != body {
            return Err(OutboxPayloadError::InvalidEncoding);
        }

        let payload = Self::from(wire);
        payload.validate()?;
        Ok(payload)
    }

    /// Encrypted payload length, including XChaCha20-Poly1305 tag.
    #[must_use]
    pub fn ciphertext_len(&self) -> usize {
        self.ciphertext.len()
    }

    /// Opaque per-delivery plaintext commitment for local integrity audits.
    ///
    /// Commitments are content-keyed and cannot be compared across deliveries.
    #[must_use]
    pub const fn plaintext_commitment(&self) -> &[u8; 32] {
        &self.plaintext_commitment
    }

    fn validate(&self) -> Result<(), OutboxPayloadError> {
        if self.version != WireVersion::new()
            || !(16..=PAYLOAD_CIPHERTEXT_BYTES).contains(&self.ciphertext.len())
        {
            return Err(OutboxPayloadError::InvalidEncoding);
        }
        Ok(())
    }
}

impl fmt::Debug for SealedOutboxPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SealedOutboxPayload")
            .field("version", &self.version)
            .field("ciphertext_bytes", &self.ciphertext.len())
            .field("protected_material", &"[REDACTED]")
            .finish()
    }
}

impl From<&SealedOutboxPayload> for SealedOutboxPayloadWire {
    fn from(payload: &SealedOutboxPayload) -> Self {
        Self {
            version: payload.version,
            nonce: payload.nonce,
            encapsulated_key: payload.encapsulated_key,
            wrapped_key: payload.wrapped_key,
            plaintext_commitment: payload.plaintext_commitment,
            ciphertext: payload.ciphertext.clone(),
        }
    }
}

impl From<SealedOutboxPayloadWire> for SealedOutboxPayload {
    fn from(payload: SealedOutboxPayloadWire) -> Self {
        Self {
            version: payload.version,
            nonce: payload.nonce,
            encapsulated_key: payload.encapsulated_key,
            wrapped_key: payload.wrapped_key,
            plaintext_commitment: payload.plaintext_commitment,
            ciphertext: payload.ciphertext,
        }
    }
}

/// Seals plaintext to the same device that owns the durable outbox.
pub fn seal_outbox_payload(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    delivery_id: DeliveryId,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<SealedOutboxPayload, OutboxPayloadError> {
    if plaintext.len() > INLINE_PLAINTEXT_PAYLOAD_BYTES {
        return Err(OutboxPayloadError::PayloadTooLarge);
    }

    let mut nonce = [0_u8; 24];
    entropy
        .fill(&mut nonce)
        .map_err(|_| OutboxPayloadError::EntropyUnavailable)?;
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy
        .fill(&mut content_key[..])
        .map_err(|_| OutboxPayloadError::EntropyUnavailable)?;

    let plaintext_commitment = plaintext_commitment(&content_key, plaintext);
    let key_aad = binding_aad(CONTENT_KEY_AAD_DOMAIN, device, account_id, delivery_id);
    let payload_aad = payload_aad(device, account_id, delivery_id, &plaintext_commitment);
    let (encapsulated_key, wrapped_key) = wrap_content_key(
        device.encryption_key().public_key(),
        &content_key,
        &key_aad,
        entropy,
    )
    .map_err(map_seal_error)?;
    let ciphertext = seal_payload(&content_key, &nonce, plaintext, &payload_aad)
        .map_err(|_| OutboxPayloadError::SealFailed)?;

    Ok(SealedOutboxPayload {
        version: WireVersion::new(),
        nonce: PacketNonce::from_bytes(nonce),
        encapsulated_key: HpkeEncapsulation::from_bytes(encapsulated_key),
        wrapped_key: WrappedKeyCiphertext::from_bytes(wrapped_key),
        plaintext_commitment,
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| OutboxPayloadError::SealFailed)?,
    })
}

/// Opens plaintext only under the same device and selector binding used to seal it.
pub fn open_outbox_payload(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    delivery_id: DeliveryId,
    payload: &SealedOutboxPayload,
) -> Result<Vec<u8>, OutboxPayloadError> {
    payload.validate()?;
    let key_aad = binding_aad(CONTENT_KEY_AAD_DOMAIN, device, account_id, delivery_id);
    let content_key = unwrap_content_key(
        device.encryption_key().recipient_secret(),
        payload.encapsulated_key.as_bytes(),
        payload.wrapped_key.as_bytes(),
        &key_aad,
    )
    .map_err(|_| OutboxPayloadError::OpenFailed)?;
    let payload_aad = payload_aad(
        device,
        account_id,
        delivery_id,
        &payload.plaintext_commitment,
    );
    let plaintext = open_payload(
        &content_key,
        payload.nonce.as_bytes(),
        payload.ciphertext.as_slice(),
        &payload_aad,
    )
    .map_err(|_| OutboxPayloadError::OpenFailed)?;
    if plaintext.len() > INLINE_PLAINTEXT_PAYLOAD_BYTES {
        return Err(OutboxPayloadError::OpenFailed);
    }
    if plaintext_commitment(&content_key, &plaintext) != payload.plaintext_commitment {
        return Err(OutboxPayloadError::OpenFailed);
    }
    Ok(plaintext)
}

fn plaintext_commitment(
    content_key: &[u8; 32],
    plaintext: &[u8],
) -> [u8; PLAINTEXT_COMMITMENT_BYTES] {
    let commitment_key = Zeroizing::new(blake3::derive_key(
        PLAINTEXT_COMMITMENT_KEY_DOMAIN,
        content_key,
    ));
    let mut hasher = Zeroizing::new(blake3::Hasher::new_keyed(&commitment_key));
    hasher.update(PLAINTEXT_COMMITMENT_DOMAIN);
    hasher.update(plaintext);
    *hasher.finalize().as_bytes()
}

fn payload_aad(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    delivery_id: DeliveryId,
    plaintext_commitment: &[u8; PLAINTEXT_COMMITMENT_BYTES],
) -> Vec<u8> {
    let mut aad = binding_aad(PAYLOAD_AAD_DOMAIN, device, account_id, delivery_id);
    aad.reserve(PLAINTEXT_COMMITMENT_BYTES);
    aad.extend_from_slice(plaintext_commitment);
    aad
}

fn binding_aad(
    domain: &[u8],
    device: &DeviceKeyBundle,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Vec<u8> {
    let mut aad = Vec::with_capacity(domain.len() + AAD_SELECTOR_BYTES);
    aad.extend_from_slice(domain);
    aad.extend_from_slice(account_id.as_bytes());
    aad.extend_from_slice(delivery_id.as_bytes());
    aad.extend_from_slice(device.device_id().as_bytes());
    aad.extend_from_slice(&device.generation().to_be_bytes());
    aad
}

fn map_seal_error(error: CryptoError) -> OutboxPayloadError {
    match error {
        CryptoError::EntropyUnavailable => OutboxPayloadError::EntropyUnavailable,
        _ => OutboxPayloadError::SealFailed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OutboxPayloadError {
    #[error("local outbox plaintext exceeds the inline payload limit")]
    PayloadTooLarge,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("local outbox payload sealing failed")]
    SealFailed,
    #[error("local outbox payload opening failed")]
    OpenFailed,
    #[error("local outbox payload encoding is invalid")]
    InvalidEncoding,
}
