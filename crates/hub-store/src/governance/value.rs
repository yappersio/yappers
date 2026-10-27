//! Current governance row framing preserves future semantics without granting graph authority.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::*;
use crate::canonical_value::{self, ValueLayoutError};

/// Encodes the exact current canonical body under its bounded storage prefix.
pub(super) fn encode_operation(canonical: &[u8]) -> Result<Vec<u8>, GovernanceStoreError> {
    if canonical.len() > GOVERNANCE_SIGNED_OP_BODY_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance value exceeds byte quota",
        ));
    }
    let length = u32::try_from(canonical.len())
        .map_err(|_| GovernanceStoreError::Corrupt("governance value length overflow"))?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

/// Decodes exact current key-bound authority; future fields remain typed Unknown.
pub(super) fn decode_operation(
    encoded: &[u8],
    account_id: AccountId,
    operation_id: GovernanceOpId,
) -> Result<GovernanceEnvelope, GovernanceStoreError> {
    let body = canonical_value::body(encoded, VALUE_VERSION, GOVERNANCE_SIGNED_OP_BODY_BYTES)
        .map_err(|error| {
            GovernanceStoreError::Corrupt(match error {
                ValueLayoutError::Truncated => "governance value header is truncated",
                ValueLayoutError::Version => "unsupported governance value version",
                ValueLayoutError::Size => "governance value exceeds byte quota",
                ValueLayoutError::Length => "governance value length mismatch",
            })
        })?;
    let envelope =
        decode_canonical_body::<GovernanceEnvelope>(body).map_err(|error| match error {
            CanonicalWireError::Unknown(_) => GovernanceStoreError::Canonical(error),
            _ => GovernanceStoreError::Corrupt("governance canonical value is invalid"),
        })?;
    if envelope.unsigned.id_body.account_id != account_id
        || envelope.unsigned.governance_op_id != operation_id
    {
        return Err(GovernanceStoreError::Corrupt(
            "governance storage key mismatch",
        ));
    }
    verify_governance_operation_crypto(account_id, &envelope)
        .map_err(|_| GovernanceStoreError::Corrupt("governance root signature is invalid"))?;
    Ok(envelope)
}

#[cfg(test)]
mod tests;
