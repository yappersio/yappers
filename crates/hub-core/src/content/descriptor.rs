use crate::codec::canonical_body;
use crate::wire::closed_u16_registry;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedString,
    ids::{CiphertextBlobHash, ContentId},
    limits::CONTENT_FILE_NAME_BYTES,
    wire::{KeyWrapSuite, WireVersion},
};

use super::{
    CONTENT_CIPHER_SUITE, CONTENT_CONTAINER_PREFIX_BYTES, CONTENT_CONTAINER_VERSION,
    CONTENT_MAX_CIPHERTEXT_BYTES,
};

pub type ContentFileName = BoundedString<CONTENT_FILE_NAME_BYTES>;

closed_u16_registry!(
    ContentKind {
        FILE = 1,
    }
    error: ContentShapeError = |_| ContentShapeError::UnsupportedContentKind
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentDescriptorBinding {
    pub version: WireVersion,
    pub content_id: ContentId,
    pub content_kind: ContentKind,
    pub container_version: u16,
    pub cipher_suite: u16,
    pub key_wrap_suite: KeyWrapSuite,
    pub revision: u32,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub expires_at_ms: Option<u64>,
}

impl ContentDescriptorBinding {
    pub fn validate_shape(&self) -> Result<(), ContentShapeError> {
        if self.content_kind != ContentKind::FILE {
            return Err(ContentShapeError::UnsupportedContentKind);
        }
        if self.container_version != CONTENT_CONTAINER_VERSION
            || self.cipher_suite != CONTENT_CIPHER_SUITE
            || self.key_wrap_suite != KeyWrapSuite::new()
        {
            return Err(ContentShapeError::UnsupportedSuite);
        }
        if self.revision == 0 {
            return Err(ContentShapeError::ZeroRevision);
        }
        if self.ciphertext_bytes < CONTENT_CONTAINER_PREFIX_BYTES as u64
            || self.ciphertext_bytes > CONTENT_MAX_CIPHERTEXT_BYTES
        {
            return Err(ContentShapeError::InvalidCiphertextSize);
        }
        Ok(())
    }
}

canonical_body!(
    ContentDescriptorBinding,
    "content-descriptor-binding-v1",
    256,
    ContentDescriptorBinding::validate_shape
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentShapeError {
    #[error("content kind is unsupported")]
    UnsupportedContentKind,
    #[error("content format or crypto suite is unsupported")]
    UnsupportedSuite,
    #[error("content descriptor revision must be at least one")]
    ZeroRevision,
    #[error("content ciphertext size is invalid")]
    InvalidCiphertextSize,
}
