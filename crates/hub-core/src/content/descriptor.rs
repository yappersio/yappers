use crate::codec::{CanonicalShapeError, canonical_body};
use crate::wire::open_u16_registry;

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

open_u16_registry!(
    /// Encrypted content kind. Open: a newer author's kind decodes, and the binding naming it is
    /// unknown to this build.
    ContentKind {
        FILE = 1,
    }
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
        if !self.content_kind.is_known() {
            return Err(ContentShapeError::Unknown(self.content_kind.code()));
        }
        if self.container_version != CONTENT_CONTAINER_VERSION {
            return Err(ContentShapeError::Unknown(self.container_version));
        }
        if self.cipher_suite != CONTENT_CIPHER_SUITE {
            return Err(ContentShapeError::Unknown(self.cipher_suite));
        }
        if let Some(id) = self.key_wrap_suite.unknown_id() {
            return Err(ContentShapeError::Unknown(id));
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
    ContentDescriptorBinding::validate_shape => |error| error.into_canonical(
        "invalid content-descriptor-binding-v1"
    )
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentShapeError {
    /// The binding names a content kind, container version, cipher suite or key-wrap suite
    /// this build does not know.
    #[error("content names code {0} this build does not know")]
    Unknown(u16),
    #[error("content descriptor revision must be at least one")]
    ZeroRevision,
    #[error("content ciphertext size is invalid")]
    InvalidCiphertextSize,
}

impl ContentShapeError {
    /// This error at a canonical boundary: an unknown code stays unknown, anything else is
    /// `invalid`.
    #[must_use]
    pub const fn into_canonical(self, invalid: &'static str) -> CanonicalShapeError {
        match self {
            Self::Unknown(code) => CanonicalShapeError::unknown(code),
            _ => CanonicalShapeError::new(invalid),
        }
    }
}
