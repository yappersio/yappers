//! Common identity and page-position binding for encrypted mailbox records.
//! No I/O; callers obtain this context from an authenticated RecordHead.

use hub_core::mailbox::ids::StoreId;
use zeroize::Zeroizing;

use super::{keys::derive, tx};
use crate::CryptoError;

/// Exact record page identity shared by authority and recovery page cryptography.
#[derive(Clone, Copy)]
pub struct RecordPageContext<'a> {
    /// Store that owns the record namespace.
    pub store: StoreId,
    /// Publisher-selected immutable candidate record identity.
    pub record_id: &'a [u8; 32],
    /// Zero-based page position within the declared stream.
    pub index: u32,
    /// Nonzero number of pages declared by the record head.
    pub count: u32,
    /// BLAKE3 commitment to the full canonical plaintext stream.
    pub plaintext_hash: &'a [u8; 32],
}

impl RecordPageContext<'_> {
    pub(super) fn aad(&self, domain: &str) -> Result<Vec<u8>, CryptoError> {
        self.with_fields(|fields| tx(domain, fields))
    }

    pub(super) fn recovery_entropy(
        &self,
        seed: &[u8; 32],
    ) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        self.with_fields(|fields| derive(seed, b"hub.mailbox.retry.v1", "recovery-entropy", fields))
    }

    fn with_fields<T>(
        &self,
        encode: impl FnOnce(&[&[u8]]) -> Result<T, CryptoError>,
    ) -> Result<T, CryptoError> {
        if self.count == 0 || self.index >= self.count {
            return Err(CryptoError::InvalidProtocolBody);
        }
        encode(&[
            self.store.as_bytes(),
            self.record_id,
            &self.index.to_be_bytes(),
            &self.count.to_be_bytes(),
            self.plaintext_hash,
        ])
    }
}
