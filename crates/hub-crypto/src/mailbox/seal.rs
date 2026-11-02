//! Exact-retry outer HPKE sealing through the existing provider. No I/O.
//! MB-RETRY: frozen header, whole Inner hash and seed bind deterministic encryption;
//! authenticated length and zero padding prevent ambiguous inner plaintexts.

use hub_core::{
    codec::{CanonicalBody, decode_canonical_body},
    mailbox::{
        copy::{
            CopyHeader, INNER_LENGTH_PREFIX_BYTES, Inner, OUTER_TAG_BYTES, ciphertext_size,
            size_class_for_inner,
        },
        ids::StoreId,
        inspect::{InspectedInner, inspect_inner},
    },
    wire::X25519PublicKey,
};
use zeroize::Zeroizing;

use super::{MailboxRecipientKey, keys::derive, tx};
use crate::{CryptoError, EntropyError, EntropySource};

const INFO: &[u8] = b"hub.mailbox.outer.v1";

/// Public encrypted outer components; recipient keys and plaintext are never retained.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedOuter {
    /// X25519 HPKE encapsulated public key.
    pub enc: [u8; 32],
    /// Exact size-class ciphertext including the Poly1305 tag.
    pub ciphertext: Vec<u8>,
}

/// Derives exactly 32 bytes consumed by the existing PreseededHpkeRng provider.
/// `inner_hash` is BLAKE3 of the complete frozen canonical Inner, including authority and ext.
pub fn retry_entropy(
    intent_seed: &[u8; 32],
    store: StoreId,
    frozen_header: &[u8],
    inner_hash: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    decode_canonical_body::<CopyHeader>(frozen_header).map_err(crate::canonical::error)?;
    derive(
        intent_seed,
        b"hub.mailbox.retry.v1",
        "hpke-entropy",
        &[store.as_bytes(), frozen_header, inner_hash],
    )
}

/// Seals a committed canonical Inner and header; retries with equal inputs are identical.
/// Fails on noncanonical input, unknown classes, deadline mismatch or class overflow.
pub fn seal_outer(
    recipient: X25519PublicKey,
    store: StoreId,
    frozen_header: &[u8],
    frozen_inner: &[u8],
    intent_seed: &[u8; 32],
) -> Result<SealedOuter, CryptoError> {
    let header =
        decode_canonical_body::<CopyHeader>(frozen_header).map_err(crate::canonical::error)?;
    let inner = decode_canonical_body::<Inner>(frozen_inner).map_err(crate::canonical::error)?;
    if header.not_after != inner.not_after {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let ciphertext_size =
        ciphertext_size(header.size_class).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let minimum =
        size_class_for_inner(frozen_inner.len()).map_err(|_| CryptoError::PayloadTooLarge)?;
    if hub_core::mailbox::copy::ciphertext_size(minimum)
        .map_err(|_| CryptoError::PayloadTooLarge)?
        > ciphertext_size
    {
        return Err(CryptoError::PayloadTooLarge);
    }
    let plaintext_size = ciphertext_size
        .checked_sub(OUTER_TAG_BYTES)
        .ok_or(CryptoError::PayloadTooLarge)?;
    let required = frozen_inner
        .len()
        .checked_add(INNER_LENGTH_PREFIX_BYTES)
        .ok_or(CryptoError::PayloadTooLarge)?;
    if required > plaintext_size || frozen_inner.len() > Inner::MAX_BODY_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    let length = u32::try_from(frozen_inner.len()).map_err(|_| CryptoError::PayloadTooLarge)?;
    let mut plaintext = Zeroizing::new(Vec::with_capacity(plaintext_size));
    plaintext.extend_from_slice(&length.to_be_bytes());
    plaintext.extend_from_slice(frozen_inner);
    plaintext.resize(plaintext_size, 0);
    let inner_hash = blake3::hash(frozen_inner);
    let mut entropy = RetryEntropy::new(retry_entropy(
        intent_seed,
        store,
        frozen_header,
        inner_hash.as_bytes(),
    )?);
    let aad = tx("hub.mailbox.outer.v1", &[store.as_bytes(), frozen_header])?;
    let (enc, ciphertext) = super::hpke::seal(recipient, INFO, aad, &plaintext, &mut entropy)?;
    Ok(SealedOuter { enc, ciphertext })
}

/// Opens and inspects canonical Inner bytes, requiring the authenticated outer
/// deadline to match. Unknown application kinds remain opaque for the caller;
/// the receive authority pipeline must still authorize the inspected artifact.
pub fn open_outer(
    recipient: &MailboxRecipientKey,
    store: StoreId,
    canonical_header: &[u8],
    sealed: &SealedOuter,
) -> Result<InspectedInner, CryptoError> {
    let header =
        decode_canonical_body::<CopyHeader>(canonical_header).map_err(crate::canonical::error)?;
    if sealed.ciphertext.len()
        != ciphertext_size(header.size_class).map_err(|_| CryptoError::InvalidProtocolBody)?
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let aad = tx(
        "hub.mailbox.outer.v1",
        &[store.as_bytes(), canonical_header],
    )?;
    let plaintext = super::hpke::open(&recipient.0, INFO, &sealed.enc, &sealed.ciphertext, &aad)?;
    let prefix: [u8; INNER_LENGTH_PREFIX_BYTES] = plaintext
        .get(..INNER_LENGTH_PREFIX_BYTES)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let length =
        usize::try_from(u32::from_be_bytes(prefix)).map_err(|_| CryptoError::PayloadTooLarge)?;
    if length > Inner::MAX_BODY_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    let end = length
        .checked_add(INNER_LENGTH_PREFIX_BYTES)
        .ok_or(CryptoError::PayloadTooLarge)?;
    let inner = plaintext
        .get(INNER_LENGTH_PREFIX_BYTES..end)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let padding = plaintext
        .get(end..)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let inspected = inspect_inner(inner).map_err(crate::canonical::error)?;
    if inspected.not_after() != header.not_after {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(inspected)
}

pub(super) struct RetryEntropy(Option<Zeroizing<[u8; 32]>>);

impl RetryEntropy {
    pub(super) fn new(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(Some(seed))
    }
}

impl EntropySource for RetryEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        let seed = self.0.take().ok_or(EntropyError::Unavailable)?;
        if destination.len() != seed.len() {
            return Err(EntropyError::Unavailable);
        }
        destination.copy_from_slice(seed.as_ref());
        Ok(())
    }
}
