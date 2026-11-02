//! Frozen recovery candidates use fixed chunks and independent HPKE page seals.
//! No I/O or publication occurs here; persist the candidate before its first Put.

use hub_core::{
    mailbox::{
        ids::StoreId,
        records::{MAX_RECORD_BYTES, MAX_RECORD_PAGE_BYTES, RecordHead},
    },
    wire::X25519PublicKey,
};
use zeroize::Zeroizing;

use super::{MailboxRecipientKey, RecordPageContext, records::record_digest, seal::RetryEntropy};
use crate::CryptoError;

/// Fixed plaintext chunk size; all except the final chunk have exactly this size.
pub const RECOVERY_CHUNK_BYTES: usize = MAX_RECORD_PAGE_BYTES - 48;
const INFO: &[u8] = b"hub.mailbox.recovery-page.v1";

/// Exact sealed candidate pages and the commitments used in its signed RecordHead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryPages {
    /// BLAKE3 of the complete canonical recovery plaintext stream.
    pub plaintext_hash: [u8; 32],
    /// Fixed-chunk page count, including one nonempty final page.
    pub page_count: u32,
    /// Sum of encrypted page bytes, including each encapsulation and tag.
    pub total_bytes: u32,
    /// Ordered u32BE-length-prefixed encrypted-page digest.
    pub digest: [u8; 32],
    /// Exact enc(32) followed by ciphertext and tag for every page in order.
    pub pages: Vec<Vec<u8>>,
}

/// Seals a nonempty frozen recovery stream with deterministic fixed-chunk pages.
///
/// The caller selects the certified per-store recovery key and persists the
/// random record ID and page seed with the stream or these exact pages before
/// publication. A changed stream requires a fresh candidate identity and seed.
pub fn seal_recovery_pages(
    recipient: X25519PublicKey,
    store: StoreId,
    record_id: &[u8; 32],
    stream: &[u8],
    page_seed: &[u8; 32],
) -> Result<RecoveryPages, CryptoError> {
    let (page_count, total_bytes) = recovery_layout(stream.len())?;
    let plaintext_hash = *blake3::hash(stream).as_bytes();
    let mut pages =
        Vec::with_capacity(usize::try_from(page_count).map_err(|_| CryptoError::PayloadTooLarge)?);
    for (index, chunk) in stream.chunks(RECOVERY_CHUNK_BYTES).enumerate() {
        let context = RecordPageContext {
            store,
            record_id,
            index: u32::try_from(index).map_err(|_| CryptoError::PayloadTooLarge)?,
            count: page_count,
            plaintext_hash: &plaintext_hash,
        };
        pages.push(seal_recovery_page(recipient, page_seed, &context, chunk)?);
    }
    Ok(RecoveryPages {
        plaintext_hash,
        page_count,
        total_bytes,
        digest: record_digest(pages.iter().map(Vec::as_slice))?,
        pages,
    })
}

fn recovery_layout(plaintext_bytes: usize) -> Result<(u32, u32), CryptoError> {
    if plaintext_bytes == 0 {
        return Err(CryptoError::InvalidProtocolBody);
    }
    if plaintext_bytes > MAX_RECORD_BYTES {
        return Err(CryptoError::PayloadTooLarge);
    }
    let count = plaintext_bytes.div_ceil(RECOVERY_CHUNK_BYTES);
    let total = count
        .checked_mul(48)
        .and_then(|n| n.checked_add(plaintext_bytes))
        .filter(|n| *n <= MAX_RECORD_BYTES)
        .ok_or(CryptoError::PayloadTooLarge)?;
    Ok((
        u32::try_from(count).map_err(|_| CryptoError::PayloadTooLarge)?,
        u32::try_from(total).map_err(|_| CryptoError::PayloadTooLarge)?,
    ))
}

/// Opens all declared recovery pages and checks the complete plaintext hash.
///
/// The caller authenticates RecordHead and gathers current publisher authority
/// separately. Only after this succeeds may it decode RecoveryStart/governance
/// from the returned stream; this function does not install recovered state.
pub fn open_recovery_pages(
    recipient: &MailboxRecipientKey,
    store: StoreId,
    head: &RecordHead,
    pages: &[Vec<u8>],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    crate::canonical::understood_body(head)?;
    if head.kind != hub_core::mailbox::records::RecordKind::RECOVERY
        || usize::try_from(head.page_count).ok() != Some(pages.len())
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut total = 0_usize;
    for (index, page) in pages.iter().enumerate() {
        if !(49..=MAX_RECORD_PAGE_BYTES).contains(&page.len())
            || (index + 1 < pages.len() && page.len() != MAX_RECORD_PAGE_BYTES)
        {
            return Err(CryptoError::InvalidProtocolBody);
        }
        total = total
            .checked_add(page.len())
            .filter(|n| *n <= MAX_RECORD_BYTES)
            .ok_or(CryptoError::PayloadTooLarge)?;
    }
    if usize::try_from(head.total_bytes).ok() != Some(total)
        || record_digest(pages.iter().map(Vec::as_slice))? != head.digest
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let overhead = pages
        .len()
        .checked_mul(48)
        .ok_or(CryptoError::PayloadTooLarge)?;
    let plaintext_bytes = total
        .checked_sub(overhead)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let mut stream = Zeroizing::new(Vec::with_capacity(plaintext_bytes));
    for (index, page) in pages.iter().enumerate() {
        let plaintext = open_recovery_page(
            recipient,
            store,
            head,
            u32::try_from(index).map_err(|_| CryptoError::PayloadTooLarge)?,
            page,
        )?;
        stream.extend_from_slice(&plaintext);
    }
    if blake3::hash(&stream).as_bytes() != &head.plaintext_hash {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(stream)
}

/// Opens one fixed-layout recovery page using the existing context and HPKE primitive.
/// This checks only page shape/position and AEAD. The streaming caller must check
/// complete page count, encrypted byte total/digest, plaintext hash and EOF before use.
pub fn open_recovery_page(
    recipient: &MailboxRecipientKey,
    store: StoreId,
    head: &RecordHead,
    index: u32,
    page: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    crate::canonical::understood_body(head)?;
    if head.kind != hub_core::mailbox::records::RecordKind::RECOVERY
        || index >= head.page_count
        || !(49..=MAX_RECORD_PAGE_BYTES).contains(&page.len())
        || (index + 1 < head.page_count && page.len() != MAX_RECORD_PAGE_BYTES)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let context = RecordPageContext {
        store,
        record_id: &head.record_id,
        index,
        count: head.page_count,
        plaintext_hash: &head.plaintext_hash,
    };
    let enc = page
        .get(..32)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let ciphertext = page.get(32..).ok_or(CryptoError::InvalidProtocolBody)?;
    let plaintext = super::hpke::open(
        &recipient.0,
        INFO,
        enc,
        ciphertext,
        &context.aad("hub.mailbox.recovery-page.v1")?,
    )?;
    if plaintext.is_empty()
        || plaintext.len() > RECOVERY_CHUNK_BYTES
        || (index + 1 < head.page_count && plaintext.len() != RECOVERY_CHUNK_BYTES)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    Ok(plaintext)
}

/// Seals one canonical-stream chunk with the frozen recovery page seed and existing context/KDF.
/// The caller must freeze the complete stream hash/count first and persist every exact page before publication.
pub fn seal_recovery_page(
    recipient: X25519PublicKey,
    seed: &[u8; 32],
    context: &RecordPageContext<'_>,
    plaintext: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    if context.count == 0
        || context.index >= context.count
        || plaintext.is_empty()
        || plaintext.len() > RECOVERY_CHUNK_BYTES
        || (context.index + 1 < context.count && plaintext.len() != RECOVERY_CHUNK_BYTES)
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let mut entropy = RetryEntropy::new(context.recovery_entropy(seed)?);
    let aad = context.aad("hub.mailbox.recovery-page.v1")?;
    let (enc, ciphertext) = super::hpke::seal(recipient, INFO, aad, plaintext, &mut entropy)?;
    let mut page = Vec::with_capacity(32 + ciphertext.len());
    page.extend_from_slice(&enc);
    page.extend_from_slice(&ciphertext);
    Ok(page)
}

#[cfg(test)]
mod tests;
