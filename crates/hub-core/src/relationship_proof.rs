//! Canonical carrier selecting active or frozen relationship-lane evidence.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBody, CanonicalShapeError, encode_canonical_body, private},
    ids::RelationshipEventId,
    limits::RELATIONSHIP_LANE_PROOF_CARRIER_BYTES,
    relationship::RelationshipLaneProof,
    relationship_smt::FrozenRelationshipLaneProof,
    wire::{RelationshipLaneProofKind, WireVersion},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneProofCarrier {
    pub version: WireVersion,
    pub proof_kind: RelationshipLaneProofKind,
    pub active: Option<RelationshipLaneProof>,
    pub frozen: Option<FrozenRelationshipLaneProof>,
}

impl RelationshipLaneProofCarrier {
    #[must_use]
    pub fn active(proof: RelationshipLaneProof) -> Self {
        Self {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::ACTIVE,
            active: Some(proof),
            frozen: None,
        }
    }

    #[must_use]
    pub fn frozen(proof: FrozenRelationshipLaneProof) -> Self {
        Self {
            version: WireVersion::new(),
            proof_kind: RelationshipLaneProofKind::FROZEN,
            active: None,
            frozen: Some(proof),
        }
    }

    /// Returns selected target without granting signature or authority validity.
    pub fn target_event_id(&self) -> Result<RelationshipEventId, RelationshipProofCarrierError> {
        match (self.proof_kind, self.active.as_ref(), self.frozen.as_ref()) {
            (RelationshipLaneProofKind::ACTIVE, Some(proof), None) => Ok(proof.target_event_id),
            (RelationshipLaneProofKind::FROZEN, None, Some(proof)) => Ok(proof.target_event_id),
            _ => Err(RelationshipProofCarrierError::ProofKindMismatch),
        }
    }

    /// Validates selection and nested proof shape only.
    ///
    /// Signatures, manifests, governance, and reducer authority remain separate
    /// trust boundaries.
    pub fn validate_shape(&self) -> Result<(), RelationshipProofCarrierError> {
        match (self.proof_kind, self.active.as_ref(), self.frozen.as_ref()) {
            (RelationshipLaneProofKind::ACTIVE, Some(proof), None) => encode_canonical_body(proof)
                .map(|_| ())
                .map_err(|_| RelationshipProofCarrierError::InvalidActiveProof),
            (RelationshipLaneProofKind::FROZEN, None, Some(proof)) => encode_canonical_body(proof)
                .map(|_| ())
                .map_err(|_| RelationshipProofCarrierError::InvalidFrozenProof),
            _ => Err(RelationshipProofCarrierError::ProofKindMismatch),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RelationshipProofCarrierError {
    #[error("relationship proof kind does not match exactly one selected proof")]
    ProofKindMismatch,
    #[error("active relationship proof shape is invalid")]
    InvalidActiveProof,
    #[error("frozen relationship proof shape is invalid")]
    InvalidFrozenProof,
}

impl private::Sealed for RelationshipLaneProofCarrier {}

impl CanonicalBody for RelationshipLaneProofCarrier {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Some(nested_0) = &value.active {
            crate::codec::validate_nested_body(nested_0)?;
        }
        if let Some(nested_1) = &value.frozen {
            crate::codec::validate_nested_body(nested_1)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "relationship-lane-proof-carrier-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RELATIONSHIP_LANE_PROOF_CARRIER_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.proof_kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.proof_kind.code()));
        }
        RelationshipLaneProofCarrier::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship lane proof carrier"))
    }
}
