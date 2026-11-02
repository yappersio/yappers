//! Non-authorizing inspection of the fixed Inner wrapper around future artifacts.
//!
//! The private envelope repeats Inner's exact fields, order and bounds solely so
//! the house canonical codec can validate the understood wrapper while retaining
//! an unknown application kind. It is not a second public wire schema. Unknown
//! critical fields remain Unknown; inspection never grants receipt eligibility.

use super::authority::OfflineAuthority;
use super::copy::Inner;
use super::copy::InnerKind;
use crate::codec::CanonicalBytes;
use crate::codec::ValidateField;
use crate::{
    bounded::BoundedBytes,
    codec::{
        CanonicalShapeError, CanonicalWireError, OpaqueExtensions, canonical_body,
        decode_canonical_body,
    },
};

#[derive(serde::Serialize, serde::Deserialize)]
struct InnerEnvelope {
    kind: InnerKind,
    not_after: u64,
    authority: Option<CanonicalBytes<OfflineAuthority, 3896>>,
    artifact: BoundedBytes<267662>,
    ext: OpaqueExtensions,
}

canonical_body!(
    InnerEnvelope, "mailbox-inspected-inner", Inner::MAX_BODY_BYTES, validate_envelope;
    ext = Inner::MAX_EXTENSION_BYTES;
    nested = |value: &InnerEnvelope| value.authority.validate_field()
);

fn validate_envelope(value: &InnerEnvelope) -> Result<(), CanonicalShapeError> {
    if value.kind != InnerKind::TICKET_EXCHANGE && value.authority.is_none() {
        return Err(CanonicalShapeError::new(
            "inner requires certified author evidence",
        ));
    }
    Ok(())
}

/// Canonically inspected fixed wrapper and the exact original Inner bytes.
///
/// This type proves only canonical shape and bounded evidence presence. The
/// caller must verify root/activation/revocation, account/contact binding and
/// the OfflineAuthority signature over the artifact before parking or receipts.
pub struct InspectedInner {
    exact: Vec<u8>,
    envelope: InnerEnvelope,
}

impl InspectedInner {
    /// Raw open application kind; an unknown kind grants no interpreted effects.
    pub const fn kind(&self) -> InnerKind {
        self.envelope.kind
    }

    /// Immutable Inner deadline; open_outer checks it against the authenticated header.
    pub const fn not_after(&self) -> u64 {
        self.envelope.not_after
    }

    /// Exact opaque artifact bytes bound by the carried OfflineAuthority.
    pub fn artifact(&self) -> &[u8] {
        self.envelope.artifact.as_slice()
    }

    /// Canonical evidence to verify cryptographically before any durable effect.
    pub const fn authority(&self) -> Option<&CanonicalBytes<OfflineAuthority, 3896>> {
        self.envelope.authority.as_ref()
    }

    /// Complete byte-identical Inner, including its unknown kind and even fields.
    pub fn exact_bytes(&self) -> &[u8] {
        &self.exact
    }

    /// Whether the kind has no currently understood application semantics.
    pub const fn is_unknown_kind(&self) -> bool {
        !self.envelope.kind.is_known()
    }
}

/// Inspects canonical Inner framing without interpreting future artifact kinds.
///
/// Unlike decoding known Inner semantics, this permits raw application kinds
/// above 3 only with bounded OfflineAuthority present. Neither presence nor this
/// return value proves valid signatures, authorization, delivery or read state.
pub fn inspect_inner(bytes: &[u8]) -> Result<InspectedInner, CanonicalWireError> {
    let envelope = decode_canonical_body::<InnerEnvelope>(bytes)?;
    Ok(InspectedInner {
        exact: bytes.to_vec(),
        envelope,
    })
}

#[cfg(test)]
mod tests;
