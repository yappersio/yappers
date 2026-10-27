//! Shared strict canonical checks for current account and mailbox cryptography; no I/O or authority effects.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::CryptoError;
use hub_core::codec::{
    CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body,
};

/// Keeps future semantics distinct from malformed cryptographic input.
pub(crate) fn error(error: CanonicalWireError) -> CryptoError {
    match error {
        CanonicalWireError::Unknown(_) => CryptoError::UnsupportedMailboxBody,
        _ => CryptoError::InvalidProtocolBody,
    }
}

/// Returns exact bytes only after the current reader understands every bounded child.
/// Successful canonical inspection grants no account membership by itself.
pub(crate) fn understood_body<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(value).map_err(error)?;
    decode_canonical_body::<T>(&bytes).map_err(error)?;
    Ok(bytes)
}
