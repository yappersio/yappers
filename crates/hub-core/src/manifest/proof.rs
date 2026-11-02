//! Canonical manifest proof carrier with bounded account and governance children.
//!
//! Pure canonical validation checks ordering, IDs and checkpoint selectors.
//! Root signatures and governance reduction remain in their existing owners.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::DeviceManifest;
use crate::bounded::BoundedVec;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalShapeError;
use crate::codec::OpaqueExtensions;
use crate::codec::canonical_body;
use crate::governance::GovernanceEnvelope;
use crate::limits::MANIFEST_PROOF_BYTES;
use crate::limits::MANIFEST_PROOF_OPERATIONS;
use crate::manifest::DeviceManifestCheckpoint;
use crate::wire::WireVersion;
use serde::{Deserialize, Serialize};

/// Bounded canonical-order governance operations using current action payloads.
pub type GovernanceProofOperations = BoundedVec<GovernanceEnvelope, MANIFEST_PROOF_OPERATIONS>;

/// Existing proof schema with the current manifest and unchanged checkpoint shape.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestGovernanceProof {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Inbox-independent manifest being proved.
    pub manifest: CanonicalBytes<DeviceManifest, 262144>,
    /// Operations sorted by distinct operation ID.
    pub governance_operations: GovernanceProofOperations,
    /// Optional root-signed checkpoint bound to this exact manifest.
    pub checkpoint: Option<DeviceManifestCheckpoint>,
    /// Existing final E256 proof extension region.
    pub ext: OpaqueExtensions,
}

impl std::fmt::Debug for ManifestGovernanceProof {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManifestGovernanceProof")
            .field("manifest_bytes", &self.manifest.as_bytes().len())
            .field("governance_operations", &self.governance_operations.len())
            .field("has_checkpoint", &self.checkpoint.is_some())
            .finish_non_exhaustive()
    }
}

impl ManifestGovernanceProof {
    /// Checks the same proof structure and selector relationships as the current carrier.
    ///
    /// This checks hashes and shape only; it never grants authority by itself.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let manifest = self.manifest.decode().map_err(crate::codec::child_error)?;
        manifest
            .validate_integrity()
            .map_err(|_| CanonicalShapeError::new("invalid manifest"))?;
        let operations = self.governance_operations.as_slice();
        if operations
            .iter()
            .zip(operations.iter().skip(1))
            .any(|(a, b)| a.unsigned.governance_op_id >= b.unsigned.governance_op_id)
        {
            return Err(CanonicalShapeError::new(
                "governance proof is not sorted and distinct",
            ));
        }
        for operation in operations {
            operation.validate_integrity()?;
        }
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid manifest checkpoint"))?;
            let body = &checkpoint.unsigned;
            if body.account_id != manifest.id_body.account_id
                || body.manifest_id != manifest.manifest_id
                || body.manifest_generation != manifest.id_body.generation
                || body.governance_heads != manifest.id_body.governance_heads
            {
                return Err(CanonicalShapeError::new(
                    "manifest checkpoint selectors mismatch",
                ));
            }
        }
        Ok(())
    }
}

canonical_body!(ManifestGovernanceProof, "manifest-governance-proof-v1", MANIFEST_PROOF_BYTES,
ManifestGovernanceProof::validate_shape => |error| error;
ext = 256;
nested = |value: &ManifestGovernanceProof| {
    value.manifest.decode()?;
    for operation in value.governance_operations.as_slice() {
        crate::codec::validate_nested_body(operation)?;
    }
    if let Some(checkpoint) = &value.checkpoint {
        crate::codec::validate_nested_body(checkpoint)?;
    }
    Ok(())
});
