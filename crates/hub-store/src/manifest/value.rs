//! Current manifest row framing retains future fields as read-only canonical Unknown.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::canonical_value::{self, ValueLayoutError};

/// Encodes the exact canonical body under the current bounded storage prefix.
pub(super) fn encode_value(canonical: &[u8]) -> Result<Vec<u8>, ManifestStoreError> {
    if canonical.len() > DEVICE_MANIFEST_BODY_BYTES {
        return Err(ManifestStoreError::InvalidManifest);
    }
    let length = u32::try_from(canonical.len()).map_err(|_| ManifestStoreError::InvalidManifest)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

fn body(encoded: &[u8]) -> Result<&[u8], ManifestStoreError> {
    canonical_value::body(encoded, VALUE_VERSION, DEVICE_MANIFEST_BODY_BYTES).map_err(|error| {
        ManifestStoreError::Corrupt(match error {
            ValueLayoutError::Truncated => "manifest value header is truncated",
            ValueLayoutError::Version => "unsupported manifest value version",
            ValueLayoutError::Size => "manifest value exceeds byte quota",
            ValueLayoutError::Length => "manifest value length mismatch",
        })
    })
}

/// Checks only physical layout for bounded quota accounting, without granting authority.
pub(super) fn validate_encoded_layout(encoded: &[u8]) -> Result<(), ManifestStoreError> {
    body(encoded).map(|_| ())
}

/// Decodes the exact key-bound manifest, preserving a future critical-field result.
pub(super) fn decode_value(
    encoded: &[u8],
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<DeviceManifest, ManifestStoreError> {
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_manifest_decode();
    let manifest =
        decode_canonical_body::<DeviceManifest>(body(encoded)?).map_err(|error| match error {
            CanonicalWireError::Unknown(_) => ManifestStoreError::Canonical(error),
            _ => ManifestStoreError::Corrupt("manifest canonical value is invalid"),
        })?;
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::Corrupt("manifest integrity is invalid"))?;
    if manifest.id_body.account_id != account_id || manifest.manifest_id != manifest_id {
        return Err(ManifestStoreError::Corrupt("manifest storage key mismatch"));
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests;
