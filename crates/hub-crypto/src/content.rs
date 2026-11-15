//! Chunk-authenticated encrypted content container from ADR 0027.

use std::{
    fmt,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::atomic::{AtomicBool, Ordering},
};

use chacha20poly1305::{
    Tag, XChaCha20Poly1305, XNonce,
    aead::{AeadInOut, KeyInit},
};
use hkdf::Hkdf;
use hub_core::{
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_HEADER_BYTES, CONTENT_MANIFEST_CIPHERTEXT_BYTES,
        CONTENT_MANIFEST_PLAINTEXT_BYTES, ContentContainerHeader, ContentFormatError,
        ContentManifest,
    },
    ids::ContentId,
};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::EntropySource;

mod source;

pub use source::{
    MAX_SEALED_CONTENT_SOURCE_BYTES, SealedContentSource, SealedContentSourceError,
    open_content_source, seal_content_source,
};

const CONTAINER_KEY_INFO: &[u8] = b"hub.content-container-key.v1";

pub struct ContentKey(Zeroizing<[u8; 32]>);

impl ContentKey {
    #[must_use]
    pub fn from_secret_bytes(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }

    pub(crate) fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// A copy of the key's secret bytes, for a message that carries the key
    /// to its recipients inside its own end-to-end encryption: a DM's files
    /// (test round 1, T29h).
    #[must_use]
    pub fn to_secret_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.0)
    }
}

impl fmt::Debug for ContentKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ContentKey([REDACTED])")
    }
}

pub struct EncryptedContent {
    pub header: ContentContainerHeader,
    pub manifest: ContentManifest,
    pub ciphertext_bytes: u64,
    content_key: ContentKey,
}

impl EncryptedContent {
    #[must_use]
    pub const fn content_id(&self) -> ContentId {
        self.header.content_id
    }

    #[must_use]
    pub const fn content_key(&self) -> &ContentKey {
        &self.content_key
    }

    #[must_use]
    pub fn into_content_key(self) -> ContentKey {
        self.content_key
    }
}

impl fmt::Debug for EncryptedContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EncryptedContent")
            .field("header", &self.header)
            .field("manifest", &self.manifest)
            .field("ciphertext_bytes", &self.ciphertext_bytes)
            .field("content_key", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedContent {
    content_id: ContentId,
    plaintext_blake3: [u8; 32],
    plaintext_bytes: u64,
}

impl VerifiedContent {
    #[must_use]
    pub const fn content_id(&self) -> ContentId {
        self.content_id
    }

    #[must_use]
    pub const fn plaintext_blake3(&self) -> &[u8; 32] {
        &self.plaintext_blake3
    }

    #[must_use]
    pub const fn plaintext_bytes(&self) -> u64 {
        self.plaintext_bytes
    }
}

/// Encrypts exactly `plaintext_bytes` from `reader` into a new/truncated writer.
///
/// The caller owns temporary-file creation and truncation. This function leaves
/// the writer cursor at the exact end of the completed container.
pub fn encrypt_content_container(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut (impl Write + Seek),
    entropy: &mut impl EntropySource,
) -> Result<EncryptedContent, ContentCryptoError> {
    let mut content_id = [0_u8; 32];
    entropy
        .fill(&mut content_id)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy
        .fill(&mut content_key[..])
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    let mut nonce_prefix = [0_u8; 16];
    entropy
        .fill(&mut nonce_prefix)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;

    encrypt_content_container_with_material(
        reader,
        plaintext_bytes,
        writer,
        ContentId::from_bytes(content_id),
        ContentKey::from_secret_bytes(content_key),
        nonce_prefix,
    )
}

/// Narrow variant of [`encrypt_content_container`] for callers whose content
/// ID is derived rather than random, such as ADR 0055 channel objects whose
/// commitment requires the content ID to equal a value derived from identity.
///
/// Otherwise identical: the content key and nonce prefix are still freshly
/// drawn from `entropy`, and existing callers of [`encrypt_content_container`]
/// are unaffected.
pub(crate) fn encrypt_content_container_with_content_id(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut (impl Write + Seek),
    content_id: ContentId,
    entropy: &mut impl EntropySource,
) -> Result<EncryptedContent, ContentCryptoError> {
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy
        .fill(&mut content_key[..])
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    let mut nonce_prefix = [0_u8; 16];
    entropy
        .fill(&mut nonce_prefix)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;

    encrypt_content_container_with_material(
        reader,
        plaintext_bytes,
        writer,
        content_id,
        ContentKey::from_secret_bytes(content_key),
        nonce_prefix,
    )
}

/// The BLAKE3 hash of exactly `plaintext_bytes` from `reader`, for callers
/// that stream-encrypt into a sink that cannot seek back: the container
/// manifest sits before the chunks, so its plaintext hash must be known
/// before the first ciphertext byte is written.
pub fn plaintext_content_hash(
    reader: &mut impl Read,
    plaintext_bytes: u64,
) -> Result<[u8; 32], ContentCryptoError> {
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 65_536];
    let mut remaining = plaintext_bytes;
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buffer.len() as u64))
            .expect("chunk read length is bounded by a small fixed buffer");
        reader
            .read_exact(&mut buffer[..want])
            .map_err(ContentCryptoError::from)?;
        hasher.update(&buffer[..want]);
        remaining -= want as u64;
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Narrow variant of [`encrypt_content_container_with_content_id`] for
/// callers whose content key is deterministically derived rather than drawn
/// fresh, such as an ADR 0055 channel-epoch message key. The nonce prefix is
/// still freshly drawn from `entropy`; only the content key is supplied.
pub(crate) fn encrypt_content_container_with_key(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut (impl Write + Seek),
    content_id: ContentId,
    content_key: ContentKey,
    entropy: &mut impl EntropySource,
) -> Result<EncryptedContent, ContentCryptoError> {
    let mut nonce_prefix = [0_u8; 16];
    entropy
        .fill(&mut nonce_prefix)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;

    encrypt_content_container_with_material(
        reader,
        plaintext_bytes,
        writer,
        content_id,
        content_key,
        nonce_prefix,
    )
}

/// The streaming counterpart of [`encrypt_content_container`]: draws a fresh
/// content id, content key and nonce prefix, and writes a complete container
/// to a plain `Write` with the manifest already known, so an import stream
/// needs no seek and the caller hashes the plaintext once ahead of it with
/// [`plaintext_content_hash`]. The plaintext is hashed again as it is
/// encrypted; a source that changed since the caller's pass is refused with
/// [`ContentCryptoError::PlaintextHashMismatch`]. The ciphertext hash comes
/// from the blob import.
pub fn encrypt_content_container_stream(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut impl Write,
    plaintext_blake3: [u8; 32],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedContent, ContentCryptoError> {
    let mut content_id = [0_u8; 32];
    entropy
        .fill(&mut content_id)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    let mut content_key = Zeroizing::new([0_u8; 32]);
    entropy
        .fill(&mut content_key[..])
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    let mut nonce_prefix = [0_u8; 16];
    entropy
        .fill(&mut nonce_prefix)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    encrypt_content_container_stream_with_material(
        reader,
        plaintext_bytes,
        writer,
        ContentId::from_bytes(content_id),
        ContentKey::from_secret_bytes(content_key),
        plaintext_blake3,
        nonce_prefix,
    )
}

/// The streaming counterpart of [`encrypt_content_container_with_key`]:
/// writes a complete container to a plain `Write` with the manifest already
/// known, so an import stream needs no seek and the caller hashes the
/// plaintext once ahead of it. The ciphertext hash comes from the blob import.
pub(crate) fn encrypt_content_container_stream_with_key(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut impl Write,
    content_id: ContentId,
    content_key: ContentKey,
    plaintext_blake3: [u8; 32],
    entropy: &mut impl EntropySource,
) -> Result<EncryptedContent, ContentCryptoError> {
    let mut nonce_prefix = [0_u8; 16];
    entropy
        .fill(&mut nonce_prefix)
        .map_err(|_| ContentCryptoError::EntropyUnavailable)?;
    encrypt_content_container_stream_with_material(
        reader,
        plaintext_bytes,
        writer,
        content_id,
        content_key,
        plaintext_blake3,
        nonce_prefix,
    )
}

fn encrypt_content_container_stream_with_material(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut impl Write,
    content_id: ContentId,
    content_key: ContentKey,
    plaintext_blake3: [u8; 32],
    nonce_prefix: [u8; 16],
) -> Result<EncryptedContent, ContentCryptoError> {
    let header = ContentContainerHeader::new(content_id, nonce_prefix, plaintext_bytes)?;
    let container_key = derive_container_key(&content_key, content_id)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&container_key[..])
        .map_err(|_| ContentCryptoError::KeyDerivationFailed)?;

    writer.write_all(&header.encode())?;
    let manifest = ContentManifest::for_header(header, plaintext_blake3);
    let mut manifest_ciphertext = Zeroizing::new(manifest.encode());
    let manifest_aad = header.manifest_aad().map_err(ContentFormatError::from)?;
    let manifest_tag = cipher
        .encrypt_inout_detached(
            &XNonce::from(header.manifest_nonce()),
            &manifest_aad,
            (&mut manifest_ciphertext[..]).into(),
        )
        .map_err(|_| ContentCryptoError::EncryptionFailed)?;
    writer.write_all(&manifest_ciphertext[..])?;
    writer.write_all(manifest_tag.as_ref())?;

    let mut written = (CONTENT_CONTAINER_HEADER_BYTES + CONTENT_MANIFEST_CIPHERTEXT_BYTES) as u64;
    let mut plaintext_hash = blake3::Hasher::new();
    for chunk_index in 0..header.chunk_count {
        let chunk_len = header.chunk_plaintext_len(chunk_index)? as usize;
        let mut chunk = Zeroizing::new(vec![0_u8; chunk_len]);
        read_exact_plaintext(reader, &mut chunk[..])?;
        plaintext_hash.update(&chunk);
        let nonce = header.chunk_nonce(chunk_index)?;
        let aad = header.chunk_aad(chunk_index)?;
        let tag = cipher
            .encrypt_inout_detached(&XNonce::from(nonce), &aad, (&mut chunk[..]).into())
            .map_err(|_| ContentCryptoError::EncryptionFailed)?;
        writer.write_all(&chunk)?;
        writer.write_all(tag.as_ref())?;
        written = written.saturating_add(chunk_len as u64 + CONTENT_AEAD_TAG_BYTES as u64);
    }
    ensure_plaintext_end(reader)?;
    if *plaintext_hash.finalize().as_bytes() != plaintext_blake3 {
        return Err(ContentCryptoError::PlaintextHashMismatch);
    }
    if written != header.ciphertext_bytes()? {
        return Err(ContentCryptoError::CiphertextSizeMismatch);
    }

    Ok(EncryptedContent {
        header,
        manifest,
        ciphertext_bytes: written,
        content_key,
    })
}

fn encrypt_content_container_with_material(
    reader: &mut impl Read,
    plaintext_bytes: u64,
    writer: &mut (impl Write + Seek),
    content_id: ContentId,
    content_key: ContentKey,
    nonce_prefix: [u8; 16],
) -> Result<EncryptedContent, ContentCryptoError> {
    if writer.stream_position()? != 0 {
        return Err(ContentCryptoError::OutputNotAtStart);
    }
    let header = ContentContainerHeader::new(content_id, nonce_prefix, plaintext_bytes)?;
    let container_key = derive_container_key(&content_key, content_id)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&container_key[..])
        .map_err(|_| ContentCryptoError::KeyDerivationFailed)?;

    writer.write_all(&header.encode())?;
    writer.write_all(&[0_u8; CONTENT_MANIFEST_CIPHERTEXT_BYTES])?;

    let mut plaintext_hash = blake3::Hasher::new();
    for chunk_index in 0..header.chunk_count {
        let chunk_len = header.chunk_plaintext_len(chunk_index)? as usize;
        let mut chunk = Zeroizing::new(vec![0_u8; chunk_len]);
        read_exact_plaintext(reader, &mut chunk[..])?;
        plaintext_hash.update(&chunk);
        let nonce = header.chunk_nonce(chunk_index)?;
        let aad = header.chunk_aad(chunk_index)?;
        let tag = cipher
            .encrypt_inout_detached(&XNonce::from(nonce), &aad, (&mut chunk[..]).into())
            .map_err(|_| ContentCryptoError::EncryptionFailed)?;
        writer.write_all(&chunk)?;
        writer.write_all(tag.as_ref())?;
    }
    ensure_plaintext_end(reader)?;

    let manifest = ContentManifest::for_header(header, *plaintext_hash.finalize().as_bytes());
    let mut manifest_ciphertext = Zeroizing::new(manifest.encode());
    let manifest_aad = header.manifest_aad().map_err(ContentFormatError::from)?;
    let manifest_tag = cipher
        .encrypt_inout_detached(
            &XNonce::from(header.manifest_nonce()),
            &manifest_aad,
            (&mut manifest_ciphertext[..]).into(),
        )
        .map_err(|_| ContentCryptoError::EncryptionFailed)?;

    let end = writer.stream_position()?;
    if end != header.ciphertext_bytes()? {
        return Err(ContentCryptoError::CiphertextSizeMismatch);
    }
    writer.seek(SeekFrom::Start(CONTENT_CONTAINER_HEADER_BYTES as u64))?;
    writer.write_all(&manifest_ciphertext[..])?;
    writer.write_all(manifest_tag.as_ref())?;
    writer.seek(SeekFrom::Start(end))?;

    Ok(EncryptedContent {
        header,
        manifest,
        ciphertext_bytes: end,
        content_key,
    })
}

/// Decrypts into protected staging storage and returns proof of full verification.
///
/// On any error, `writer` may contain unauthenticated partial plaintext and
/// must be discarded. Never pass a user-visible final destination. The caller
/// may expose bytes only after this returns `Ok`, durable sync, and atomic
/// finalization all succeed.
pub fn decrypt_content_container_to_staging(
    reader: &mut impl Read,
    writer: &mut impl Write,
    content_key: &ContentKey,
) -> Result<VerifiedContent, ContentCryptoError> {
    decrypt_content_container_to_staging_cancellable(
        reader,
        writer,
        content_key,
        &AtomicBool::new(false),
    )
}

pub fn decrypt_content_container_to_staging_cancellable(
    reader: &mut impl Read,
    writer: &mut impl Write,
    content_key: &ContentKey,
    cancelled: &AtomicBool,
) -> Result<VerifiedContent, ContentCryptoError> {
    require_not_cancelled(cancelled)?;
    let mut header_bytes = [0_u8; CONTENT_CONTAINER_HEADER_BYTES];
    read_exact_ciphertext(reader, &mut header_bytes)?;
    let header = ContentContainerHeader::decode(&header_bytes)?;
    let container_key = derive_container_key(content_key, header.content_id)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&container_key[..])
        .map_err(|_| ContentCryptoError::KeyDerivationFailed)?;

    let mut manifest_ciphertext = Zeroizing::new([0_u8; CONTENT_MANIFEST_PLAINTEXT_BYTES]);
    read_exact_ciphertext(reader, &mut manifest_ciphertext[..])?;
    let mut manifest_tag = [0_u8; CONTENT_AEAD_TAG_BYTES];
    read_exact_ciphertext(reader, &mut manifest_tag)?;
    let manifest_aad = header.manifest_aad().map_err(ContentFormatError::from)?;
    cipher
        .decrypt_inout_detached(
            &XNonce::from(header.manifest_nonce()),
            &manifest_aad,
            (&mut manifest_ciphertext[..]).into(),
            &Tag::from(manifest_tag),
        )
        .map_err(|_| ContentCryptoError::AuthenticationFailed)?;
    let manifest = ContentManifest::decode(&manifest_ciphertext[..])?;
    manifest.validate_for(header)?;

    let mut plaintext_hash = blake3::Hasher::new();
    for chunk_index in 0..header.chunk_count {
        require_not_cancelled(cancelled)?;
        let chunk_len = header.chunk_plaintext_len(chunk_index)? as usize;
        let mut chunk = Zeroizing::new(vec![0_u8; chunk_len]);
        read_exact_ciphertext(reader, &mut chunk[..])?;
        let mut tag = [0_u8; CONTENT_AEAD_TAG_BYTES];
        read_exact_ciphertext(reader, &mut tag)?;
        let nonce = header.chunk_nonce(chunk_index)?;
        let aad = header.chunk_aad(chunk_index)?;
        cipher
            .decrypt_inout_detached(
                &XNonce::from(nonce),
                &aad,
                (&mut chunk[..]).into(),
                &Tag::from(tag),
            )
            .map_err(|_| ContentCryptoError::AuthenticationFailed)?;
        require_not_cancelled(cancelled)?;
        plaintext_hash.update(&chunk);
        writer.write_all(&chunk)?;
    }
    require_not_cancelled(cancelled)?;
    ensure_ciphertext_end(reader)?;

    if plaintext_hash.finalize().as_bytes() != &manifest.plaintext_blake3 {
        return Err(ContentCryptoError::PlaintextHashMismatch);
    }
    Ok(VerifiedContent {
        content_id: header.content_id,
        plaintext_blake3: manifest.plaintext_blake3,
        plaintext_bytes: header.plaintext_bytes,
    })
}

fn require_not_cancelled(cancelled: &AtomicBool) -> Result<(), ContentCryptoError> {
    if cancelled.load(Ordering::Acquire) {
        Err(ContentCryptoError::Cancelled)
    } else {
        Ok(())
    }
}

fn derive_container_key(
    content_key: &ContentKey,
    content_id: ContentId,
) -> Result<Zeroizing<[u8; 32]>, ContentCryptoError> {
    derive_content_subkey(content_key, content_id, CONTAINER_KEY_INFO)
}

fn derive_content_subkey(
    content_key: &ContentKey,
    content_id: ContentId,
    info: &[u8],
) -> Result<Zeroizing<[u8; 32]>, ContentCryptoError> {
    // SEC-7: `Hkdf::new` drops the extract copy; the SHA-256 cores that hold
    // the HMAC key are `ZeroizeOnDrop`.
    let hkdf = Hkdf::<Sha256>::new(Some(content_id.as_bytes()), content_key.as_bytes());
    let mut output = Zeroizing::new([0_u8; 32]);
    hkdf.expand(info, &mut output[..])
        .map_err(|_| ContentCryptoError::KeyDerivationFailed)?;
    Ok(output)
}

fn read_exact_plaintext(
    reader: &mut impl Read,
    output: &mut [u8],
) -> Result<(), ContentCryptoError> {
    reader
        .read_exact(output)
        .map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => ContentCryptoError::PlaintextSizeMismatch,
            _ => ContentCryptoError::Io(error),
        })
}

fn read_exact_ciphertext(
    reader: &mut impl Read,
    output: &mut [u8],
) -> Result<(), ContentCryptoError> {
    reader
        .read_exact(output)
        .map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => ContentCryptoError::TruncatedCiphertext,
            _ => ContentCryptoError::Io(error),
        })
}

fn ensure_plaintext_end(reader: &mut impl Read) -> Result<(), ContentCryptoError> {
    let mut extra = [0_u8; 1];
    if reader.read(&mut extra)? == 0 {
        Ok(())
    } else {
        Err(ContentCryptoError::PlaintextSizeMismatch)
    }
}

fn ensure_ciphertext_end(reader: &mut impl Read) -> Result<(), ContentCryptoError> {
    let mut extra = [0_u8; 1];
    if reader.read(&mut extra)? == 0 {
        Ok(())
    } else {
        Err(ContentCryptoError::TrailingCiphertext)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentCryptoError {
    #[error("content operation was cancelled")]
    Cancelled,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("content key derivation failed")]
    KeyDerivationFailed,
    #[error("content encryption failed")]
    EncryptionFailed,
    #[error("content authentication failed")]
    AuthenticationFailed,
    #[error("declared plaintext size does not match its source")]
    PlaintextSizeMismatch,
    #[error("ciphertext is truncated")]
    TruncatedCiphertext,
    #[error("ciphertext has trailing bytes")]
    TrailingCiphertext,
    #[error("ciphertext size does not match its header")]
    CiphertextSizeMismatch,
    #[error("content output writer must start at position zero")]
    OutputNotAtStart,
    #[error("plaintext hash does not match the authenticated manifest")]
    PlaintextHashMismatch,
    #[error(transparent)]
    Format(#[from] ContentFormatError),
    #[error("content I/O failed: {0}")]
    Io(#[from] io::Error),
}
