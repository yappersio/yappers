//! Frozen first-contact request encryption; no I/O or persistence. I03/I15:
//! exact signed RequestPlain bytes, the complete per-store header and the intent
//! seed reproduce one seal. Opening establishes ciphertext binding, not friendship.

use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    limits::ALLOWED_CLOCK_SKEW_MS,
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake, ciphertext_size},
        ids::{AllocationId, GrantId, StoreId},
        request::{RequestBootstrap, RequestCopyKind, RequestPlain},
    },
    wire::X25519PublicKey,
};
use zeroize::Zeroizing;

use super::{
    MailboxRecipientKey, MailboxSecret, copy_id, keys::derive, seal::RetryEntropy, tx,
    verify_request_bootstrap,
};
use crate::{CryptoError, provider};

const INFO: &[u8] = b"hub.mailbox.request-seal.v1";
/// Signed request lifetime in corrected Unix milliseconds: one day minus allowed skew.
pub const REQUEST_LIFETIME_MS: u64 = 86_400_000 - ALLOWED_CLOCK_SKEW_MS;

/// Builds the exact per-store header from a root-verified recipient request bootstrap.
/// The caller persists this header, signed RequestPlain bytes and intent seed before Put.
/// A deliberately new accepted epoch uses a new header with the same signed request bytes.
pub fn request_header(
    bootstrap: &RequestBootstrap,
    store: StoreId,
    request: &RequestPlain,
) -> Result<CopyHeader, CryptoError> {
    crate::canonical::understood_body(bootstrap)?;
    crate::canonical::understood_body(request)?;
    if request.ext.mailbox.is_none() {
        return Err(CryptoError::InvalidProtocolBody);
    }
    verify_request_bootstrap(
        request.recipient,
        &bootstrap
            .unsigned_bytes()
            .map_err(crate::canonical::error)?,
        bootstrap.root_signature,
    )?;
    provider::validate_hpke_public_key(X25519PublicKey::from_bytes(bootstrap.request_key))?;
    let entry = bootstrap
        .entries
        .as_slice()
        .iter()
        .map(|bytes| bytes.decode())
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::canonical::error)?
        .into_iter()
        .find(|entry| entry.store_id == store)
        .ok_or(CryptoError::SelectorMismatch)?;
    if entry.entry_id == [0; 16] || request.request_id == [0; 16] {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(CopyHeader {
        copy_id: copy_id(
            &bootstrap.copy_key,
            store,
            &request.request_id,
            0,
            RequestCopyKind::PLAIN.code(),
        )?,
        grant_id: GrantId::from_bytes(entry.entry_id),
        epoch: bootstrap.epoch,
        not_after: request_deadline(request)?,
        wake: Wake::MESSAGE,
        size_class: SizeClass::KIB_4,
        ext: Default::default(),
    })
}

/// Seals frozen signed RequestPlain and header bytes through the existing HPKE provider.
/// Emits exactly 4096 ciphertext bytes and empty Copy.ext. Only Admission may change on retry.
/// Signature/latest-authority validation and corrected-time expiry remain caller requirements.
pub fn seal_request(
    bootstrap: &RequestBootstrap,
    store: StoreId,
    frozen_header: &[u8],
    frozen_request: &[u8],
    intent_seed: &[u8; 32],
) -> Result<Copy, CryptoError> {
    let request =
        decode_canonical_body::<RequestPlain>(frozen_request).map_err(crate::canonical::error)?;
    let expected = request_header(bootstrap, store, &request)?;
    if frozen_header != encode_canonical_body(&expected).map_err(crate::canonical::error)? {
        return Err(CryptoError::SelectorMismatch);
    }
    let plaintext = frame_request(frozen_request)?;
    let mut entropy = RetryEntropy::new(request_entropy(
        intent_seed,
        store,
        frozen_header,
        frozen_request,
    )?);
    let aad = tx(
        "hub.mailbox.request-seal.v1",
        &[store.as_bytes(), frozen_header],
    )?;
    let (enc, ciphertext) = super::hpke::seal(
        X25519PublicKey::from_bytes(bootstrap.request_key),
        INFO,
        aad,
        &plaintext,
        &mut entropy,
    )?;
    Ok(Copy {
        header: CanonicalBytes::from_bytes(frozen_header.to_vec())
            .map_err(crate::canonical::error)?,
        enc,
        ciphertext: BoundedBytes::new(ciphertext).map_err(|_| CryptoError::PayloadTooLarge)?,
        ext: Default::default(),
    })
}

/// Keys for one explicitly selected, accepted request epoch at one store.
/// Construct from current or retained authenticated MRS state, never an untrusted header epoch.
pub struct RequestReceiver {
    account: AccountId,
    store: StoreId,
    epoch: u32,
    entry: [u8; 16],
    recipient: MailboxRecipientKey,
    copy_key: Zeroizing<[u8; 32]>,
}

impl RequestReceiver {
    /// Derives a matched request entry, HPKE key and copy key for an accepted epoch.
    pub fn derive(
        secret: &MailboxSecret,
        store: StoreId,
        allocation: AllocationId,
        epoch: u32,
        account: AccountId,
    ) -> Result<Self, CryptoError> {
        Ok(Self {
            account,
            store,
            epoch,
            entry: secret.request_entry(store, allocation, epoch)?,
            recipient: secret.request_key(epoch)?,
            copy_key: secret.request_copy_key(epoch)?,
        })
    }

    /// Opens a fixed-class request and checks store, accepted epoch/entry, recipient,
    /// deterministic copy identity, signed deadline equality and all-zero padding.
    /// Returns exact canonical bytes in wiping storage. Unknown remains Unsupported;
    /// Callers must verify sender signatures, accepted current authority with pending
    /// devices excluded until activated, and expiry against corrected current time.
    pub fn open(&self, copy: &Copy) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        crate::canonical::understood_body(copy)?;
        let header = copy.header.decode().map_err(crate::canonical::error)?;
        if header.size_class != SizeClass::KIB_4
            || copy.ciphertext.len() != request_ciphertext_bytes()?
        {
            return Err(CryptoError::InvalidProtocolBody);
        }
        if header.epoch != self.epoch
            || header.grant_id.as_bytes() != &self.entry
            || header.wake != Wake::MESSAGE
        {
            return Err(CryptoError::SelectorMismatch);
        }
        let aad = tx(
            "hub.mailbox.request-seal.v1",
            &[self.store.as_bytes(), copy.header.as_bytes()],
        )?;
        let plaintext = super::hpke::open(
            &self.recipient.0,
            INFO,
            &copy.enc,
            copy.ciphertext.as_slice(),
            &aad,
        )?;
        let exact = unframe_request(&plaintext)?;
        let request =
            decode_canonical_body::<RequestPlain>(&exact).map_err(crate::canonical::error)?;
        if request.request_id == [0; 16]
            || request.recipient != self.account
            || header.copy_id
                != copy_id(
                    &self.copy_key,
                    self.store,
                    &request.request_id,
                    0,
                    RequestCopyKind::PLAIN.code(),
                )?
            || header.not_after != request_deadline(&request)?
        {
            return Err(CryptoError::SelectorMismatch);
        }
        Ok(exact)
    }
}

pub(super) fn request_entropy(
    seed: &[u8; 32],
    store: StoreId,
    header: &[u8],
    request: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let hash = blake3::hash(request);
    derive(
        seed,
        b"hub.mailbox.retry.v1",
        "request-entropy",
        &[store.as_bytes(), header, hash.as_bytes()],
    )
}

pub(super) fn frame_request(request: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if request.len() > RequestPlain::MAX_BODY_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    let length = u32::try_from(request.len()).map_err(|_| CryptoError::PayloadTooLarge)?;
    let plaintext_bytes = request_ciphertext_bytes()? - 16;
    let mut plaintext = Zeroizing::new(Vec::with_capacity(plaintext_bytes));
    plaintext.extend_from_slice(&length.to_be_bytes());
    plaintext.extend_from_slice(request);
    plaintext.resize(plaintext_bytes, 0);
    Ok(plaintext)
}

fn unframe_request(plaintext: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if plaintext.len() != request_ciphertext_bytes()? - 16 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let prefix = plaintext
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let length =
        usize::try_from(u32::from_be_bytes(prefix)).map_err(|_| CryptoError::PayloadTooLarge)?;
    if length > RequestPlain::MAX_BODY_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    let end = length.checked_add(4).ok_or(CryptoError::PayloadTooLarge)?;
    let request = plaintext
        .get(4..end)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let padding = plaintext
        .get(end..)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(Zeroizing::new(request.to_vec()))
}

fn request_deadline(request: &RequestPlain) -> Result<u64, CryptoError> {
    request
        .created_at
        .checked_add(REQUEST_LIFETIME_MS)
        .ok_or(CryptoError::InvalidProtocolBody)
}

fn request_ciphertext_bytes() -> Result<usize, CryptoError> {
    ciphertext_size(SizeClass::KIB_4).map_err(|_| CryptoError::InvalidProtocolBody)
}
