//! Authority-page cryptography and encrypted record digest. No I/O. MB-AUTH:
//! page AAD binds store, publisher-selected record ID, index/count and plaintext hash.

use hub_core::mailbox::records::{MAX_RECORD_BYTES, MAX_RECORD_PAGE_BYTES};
use zeroize::Zeroizing;

use super::RecordPageContext;
use crate::{CryptoError, EntropySource, provider};

const AUTHORITY_OVERHEAD: usize = 24 + 16;

/// Seals one authority chunk with a fresh 24-byte nonce; persist the result before publication.
pub fn seal_authority_page(
    key: &[u8; 32],
    context: &RecordPageContext<'_>,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<Vec<u8>, CryptoError> {
    if plaintext.len() > MAX_RECORD_PAGE_BYTES - AUTHORITY_OVERHEAD {
        return Err(CryptoError::PayloadTooLarge);
    }
    let aad = context.aad("hub.mailbox.authority-page.v1")?;
    let mut nonce = [0_u8; 24];
    entropy.fill(&mut nonce)?;
    let ciphertext = provider::seal_payload(key, &nonce, plaintext, &aad)
        .map_err(|_| CryptoError::MailboxSealFailed)?;
    let mut output = Vec::with_capacity(nonce.len() + ciphertext.len());
    output.extend_from_slice(&nonce);
    output.extend_from_slice(&ciphertext);
    Ok(output)
}

/// Opens a bounded authority page; a latest reader obtains plaintext_hash from signed RecordHead.
pub fn open_authority_page(
    key: &[u8; 32],
    context: &RecordPageContext<'_>,
    encoded: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if !(AUTHORITY_OVERHEAD..=MAX_RECORD_PAGE_BYTES).contains(&encoded.len()) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let nonce = encoded
        .get(..24)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let ciphertext = encoded.get(24..).ok_or(CryptoError::InvalidProtocolBody)?;
    let aad = context.aad("hub.mailbox.authority-page.v1")?;
    provider::open_payload(key, nonce, ciphertext, &aad)
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::MailboxOpenFailed)
}

/// Hashes ordered length-prefixed encrypted pages without flattening their total bytes.
pub fn record_digest<'a>(
    pages: impl IntoIterator<Item = &'a [u8]>,
) -> Result<[u8; 32], CryptoError> {
    let mut hasher = blake3::Hasher::new();
    let mut total = 0_usize;
    for page in pages {
        if page.len() > MAX_RECORD_PAGE_BYTES {
            return Err(CryptoError::PayloadTooLarge);
        }
        total = total
            .checked_add(page.len())
            .ok_or(CryptoError::PayloadTooLarge)?;
        if total > MAX_RECORD_BYTES {
            return Err(CryptoError::PayloadTooLarge);
        }
        let size = u32::try_from(page.len()).map_err(|_| CryptoError::PayloadTooLarge)?;
        hasher.update(&size.to_be_bytes());
        hasher.update(page);
    }
    Ok(*hasher.finalize().as_bytes())
}
