//! Fixed encrypted-content container vocabulary from ADR 0027.

use crate::{
    domains::{AadDomain, TranscriptError, aad_transcript},
    ids::ContentId,
};

mod descriptor;

pub use descriptor::{ContentDescriptorBinding, ContentFileName, ContentKind, ContentShapeError};

pub const CONTENT_CONTAINER_MAGIC: &[u8; 8] = b"HUBFILE\0";
pub const CONTENT_CONTAINER_VERSION: u16 = 1;
pub const CONTENT_CIPHER_SUITE: u16 = 1;
pub const CONTENT_CONTAINER_HEADER_BYTES: usize = 84;
pub const CONTENT_MANIFEST_PLAINTEXT_BYTES: usize = 88;
pub const CONTENT_AEAD_TAG_BYTES: usize = 16;
pub const CONTENT_MANIFEST_CIPHERTEXT_BYTES: usize =
    CONTENT_MANIFEST_PLAINTEXT_BYTES + CONTENT_AEAD_TAG_BYTES;
pub const CONTENT_CONTAINER_PREFIX_BYTES: usize =
    CONTENT_CONTAINER_HEADER_BYTES + CONTENT_MANIFEST_CIPHERTEXT_BYTES;
pub const CONTENT_CHUNK_PLAINTEXT_BYTES: u32 = 1_048_576;
/// About 4 TiB of plaintext: the most chunks whose ciphertext size still fits the 6-byte
/// varint the attachment references budget for `plaintext_bytes` and `ciphertext_bytes`
/// (below 2^42); a file transfer between devices is not held to a smaller size.
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const CONTENT_MAX_CHUNKS: u64 = (1 << 22) - 64;
/// bound: object -- the size of one item; nothing accumulates.
pub const CONTENT_MAX_PLAINTEXT_BYTES: u64 =
    (CONTENT_CHUNK_PLAINTEXT_BYTES as u64) * CONTENT_MAX_CHUNKS;
/// bound: object -- the size of one item; nothing accumulates.
pub const CONTENT_MAX_CIPHERTEXT_BYTES: u64 = CONTENT_CONTAINER_PREFIX_BYTES as u64
    + CONTENT_MAX_PLAINTEXT_BYTES
    + (CONTENT_MAX_CHUNKS * CONTENT_AEAD_TAG_BYTES as u64);
pub const CONTENT_MANIFEST_NONCE_COUNTER: u64 = u64::MAX;

const HEADER_DIGEST_CONTEXT: &str = "hub.content-header-digest.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentContainerHeader {
    pub content_id: ContentId,
    pub nonce_prefix: [u8; 16],
    pub plaintext_bytes: u64,
    pub chunk_count: u64,
}

impl ContentContainerHeader {
    pub fn new(
        content_id: ContentId,
        nonce_prefix: [u8; 16],
        plaintext_bytes: u64,
    ) -> Result<Self, ContentFormatError> {
        let chunk_count = content_chunk_count(plaintext_bytes)?;
        Ok(Self {
            content_id,
            nonce_prefix,
            plaintext_bytes,
            chunk_count,
        })
    }

    #[must_use]
    pub fn encode(self) -> [u8; CONTENT_CONTAINER_HEADER_BYTES] {
        let mut encoded = [0_u8; CONTENT_CONTAINER_HEADER_BYTES];
        encoded[0..8].copy_from_slice(CONTENT_CONTAINER_MAGIC);
        encoded[8..10].copy_from_slice(&CONTENT_CONTAINER_VERSION.to_le_bytes());
        encoded[10..12].copy_from_slice(&CONTENT_CIPHER_SUITE.to_le_bytes());
        encoded[12..16].copy_from_slice(&(CONTENT_CONTAINER_HEADER_BYTES as u32).to_le_bytes());
        encoded[16..48].copy_from_slice(self.content_id.as_bytes());
        encoded[48..64].copy_from_slice(&self.nonce_prefix);
        encoded[64..68].copy_from_slice(&CONTENT_CHUNK_PLAINTEXT_BYTES.to_le_bytes());
        encoded[68..76].copy_from_slice(&self.plaintext_bytes.to_le_bytes());
        encoded[76..84].copy_from_slice(&self.chunk_count.to_le_bytes());
        encoded
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, ContentFormatError> {
        if encoded.len() != CONTENT_CONTAINER_HEADER_BYTES {
            return Err(ContentFormatError::InvalidHeaderLength);
        }
        if &encoded[0..8] != CONTENT_CONTAINER_MAGIC {
            return Err(ContentFormatError::InvalidMagic);
        }
        let version = read_u16(encoded, 8);
        if version != CONTENT_CONTAINER_VERSION {
            return Err(ContentFormatError::UnsupportedVersion(version));
        }
        let suite = read_u16(encoded, 10);
        if suite != CONTENT_CIPHER_SUITE {
            return Err(ContentFormatError::UnsupportedCipherSuite(suite));
        }
        if read_u32(encoded, 12) != CONTENT_CONTAINER_HEADER_BYTES as u32 {
            return Err(ContentFormatError::InvalidHeaderLength);
        }
        if read_u32(encoded, 64) != CONTENT_CHUNK_PLAINTEXT_BYTES {
            return Err(ContentFormatError::InvalidChunkSize);
        }

        let plaintext_bytes = read_u64(encoded, 68);
        let chunk_count = read_u64(encoded, 76);
        if content_chunk_count(plaintext_bytes)? != chunk_count {
            return Err(ContentFormatError::ChunkCountMismatch);
        }
        let mut content_id = [0_u8; 32];
        content_id.copy_from_slice(&encoded[16..48]);
        let mut nonce_prefix = [0_u8; 16];
        nonce_prefix.copy_from_slice(&encoded[48..64]);
        Ok(Self {
            content_id: ContentId::from_bytes(content_id),
            nonce_prefix,
            plaintext_bytes,
            chunk_count,
        })
    }

    #[must_use]
    pub fn digest(self) -> [u8; 32] {
        blake3::derive_key(HEADER_DIGEST_CONTEXT, &self.encode())
    }

    #[must_use]
    pub fn manifest_nonce(self) -> [u8; 24] {
        self.nonce(CONTENT_MANIFEST_NONCE_COUNTER)
    }

    pub fn chunk_nonce(self, chunk_index: u64) -> Result<[u8; 24], ContentFormatError> {
        self.chunk_plaintext_len(chunk_index)?;
        Ok(self.nonce(chunk_index))
    }

    pub fn manifest_aad(self) -> Result<Vec<u8>, TranscriptError> {
        aad_transcript(AadDomain::ContentManifest, &self.encode())
    }

    pub fn chunk_aad(self, chunk_index: u64) -> Result<Vec<u8>, ContentFormatError> {
        let plaintext_len = self.chunk_plaintext_len(chunk_index)?;
        let mut body = [0_u8; 44];
        body[0..32].copy_from_slice(&self.digest());
        body[32..40].copy_from_slice(&chunk_index.to_le_bytes());
        body[40..44].copy_from_slice(&plaintext_len.to_le_bytes());
        aad_transcript(AadDomain::ContentChunk, &body).map_err(ContentFormatError::Transcript)
    }

    pub fn chunk_plaintext_len(self, chunk_index: u64) -> Result<u32, ContentFormatError> {
        if chunk_index >= self.chunk_count {
            return Err(ContentFormatError::ChunkIndexOutOfRange);
        }
        if chunk_index + 1 < self.chunk_count {
            return Ok(CONTENT_CHUNK_PLAINTEXT_BYTES);
        }
        let preceding = chunk_index
            .checked_mul(u64::from(CONTENT_CHUNK_PLAINTEXT_BYTES))
            .ok_or(ContentFormatError::SizeOverflow)?;
        let remaining = self
            .plaintext_bytes
            .checked_sub(preceding)
            .ok_or(ContentFormatError::SizeOverflow)?;
        u32::try_from(remaining).map_err(|_| ContentFormatError::SizeOverflow)
    }

    pub fn ciphertext_bytes(self) -> Result<u64, ContentFormatError> {
        let tags = self
            .chunk_count
            .checked_mul(CONTENT_AEAD_TAG_BYTES as u64)
            .ok_or(ContentFormatError::SizeOverflow)?;
        (CONTENT_CONTAINER_PREFIX_BYTES as u64)
            .checked_add(self.plaintext_bytes)
            .and_then(|size| size.checked_add(tags))
            .ok_or(ContentFormatError::SizeOverflow)
    }

    pub fn chunk_record_offset(self, chunk_index: u64) -> Result<u64, ContentFormatError> {
        self.chunk_plaintext_len(chunk_index)?;
        let record_bytes = u64::from(CONTENT_CHUNK_PLAINTEXT_BYTES)
            .checked_add(CONTENT_AEAD_TAG_BYTES as u64)
            .ok_or(ContentFormatError::SizeOverflow)?;
        (CONTENT_CONTAINER_PREFIX_BYTES as u64)
            .checked_add(
                chunk_index
                    .checked_mul(record_bytes)
                    .ok_or(ContentFormatError::SizeOverflow)?,
            )
            .ok_or(ContentFormatError::SizeOverflow)
    }

    fn nonce(self, counter: u64) -> [u8; 24] {
        let mut nonce = [0_u8; 24];
        nonce[..16].copy_from_slice(&self.nonce_prefix);
        nonce[16..].copy_from_slice(&counter.to_be_bytes());
        nonce
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentManifest {
    pub content_id: ContentId,
    pub plaintext_blake3: [u8; 32],
    pub plaintext_bytes: u64,
    pub chunk_count: u64,
}

impl ContentManifest {
    #[must_use]
    pub fn for_header(header: ContentContainerHeader, plaintext_blake3: [u8; 32]) -> Self {
        Self {
            content_id: header.content_id,
            plaintext_blake3,
            plaintext_bytes: header.plaintext_bytes,
            chunk_count: header.chunk_count,
        }
    }

    #[must_use]
    pub fn encode(self) -> [u8; CONTENT_MANIFEST_PLAINTEXT_BYTES] {
        let mut encoded = [0_u8; CONTENT_MANIFEST_PLAINTEXT_BYTES];
        encoded[0..2].copy_from_slice(&CONTENT_CONTAINER_VERSION.to_le_bytes());
        encoded[2..4].copy_from_slice(&0_u16.to_le_bytes());
        encoded[4..36].copy_from_slice(self.content_id.as_bytes());
        encoded[36..68].copy_from_slice(&self.plaintext_blake3);
        encoded[68..76].copy_from_slice(&self.plaintext_bytes.to_le_bytes());
        encoded[76..80].copy_from_slice(&CONTENT_CHUNK_PLAINTEXT_BYTES.to_le_bytes());
        encoded[80..88].copy_from_slice(&self.chunk_count.to_le_bytes());
        encoded
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, ContentFormatError> {
        if encoded.len() != CONTENT_MANIFEST_PLAINTEXT_BYTES {
            return Err(ContentFormatError::InvalidManifest);
        }
        if read_u16(encoded, 0) != CONTENT_CONTAINER_VERSION || read_u16(encoded, 2) != 0 {
            return Err(ContentFormatError::InvalidManifest);
        }
        if read_u32(encoded, 76) != CONTENT_CHUNK_PLAINTEXT_BYTES {
            return Err(ContentFormatError::InvalidManifest);
        }
        let mut content_id = [0_u8; 32];
        content_id.copy_from_slice(&encoded[4..36]);
        let mut plaintext_blake3 = [0_u8; 32];
        plaintext_blake3.copy_from_slice(&encoded[36..68]);
        Ok(Self {
            content_id: ContentId::from_bytes(content_id),
            plaintext_blake3,
            plaintext_bytes: read_u64(encoded, 68),
            chunk_count: read_u64(encoded, 80),
        })
    }

    pub fn validate_for(self, header: ContentContainerHeader) -> Result<(), ContentFormatError> {
        if self.content_id != header.content_id
            || self.plaintext_bytes != header.plaintext_bytes
            || self.chunk_count != header.chunk_count
        {
            return Err(ContentFormatError::ManifestMismatch);
        }
        Ok(())
    }
}

pub fn content_chunk_count(plaintext_bytes: u64) -> Result<u64, ContentFormatError> {
    if plaintext_bytes > CONTENT_MAX_PLAINTEXT_BYTES {
        return Err(ContentFormatError::PlaintextTooLarge);
    }
    if plaintext_bytes == 0 {
        return Ok(0);
    }
    Ok(((plaintext_bytes - 1) / u64::from(CONTENT_CHUNK_PLAINTEXT_BYTES)) + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentFormatError {
    #[error("content container header length is invalid")]
    InvalidHeaderLength,
    #[error("content container magic is invalid")]
    InvalidMagic,
    #[error("content container version is unsupported: {0}")]
    UnsupportedVersion(u16),
    #[error("content cipher suite is unsupported: {0}")]
    UnsupportedCipherSuite(u16),
    #[error("content chunk size is invalid")]
    InvalidChunkSize,
    #[error("content plaintext exceeds the format limit")]
    PlaintextTooLarge,
    #[error("content chunk count does not match plaintext size")]
    ChunkCountMismatch,
    #[error("content manifest is invalid")]
    InvalidManifest,
    #[error("content manifest does not match its header")]
    ManifestMismatch,
    #[error("content chunk index is out of range")]
    ChunkIndexOutOfRange,
    #[error("content size arithmetic overflowed")]
    SizeOverflow,
    #[error("content AAD transcript is invalid")]
    Transcript(#[from] TranscriptError),
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("validated width"),
    )
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("validated width"),
    )
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("validated width"),
    )
}

#[cfg(test)]
mod size_bound_tests {
    use super::*;

    /// The largest file's sizes stay inside the 6-byte varints the attachment references
    /// budget (`channel_message_payload`, `direct_message`).
    #[test]
    fn the_largest_file_fits_a_six_byte_varint() {
        const _: () = assert!(CONTENT_MAX_PLAINTEXT_BYTES < 1 << 42);
        const _: () = assert!(CONTENT_MAX_CIPHERTEXT_BYTES < 1 << 42);
        const _: () = assert!(CONTENT_MAX_PLAINTEXT_BYTES > 4_000_000_000_000);
        assert_eq!(
            content_chunk_count(CONTENT_MAX_PLAINTEXT_BYTES),
            Ok(CONTENT_MAX_CHUNKS)
        );
    }
}
