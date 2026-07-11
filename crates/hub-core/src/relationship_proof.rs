//! Canonical V2 carrier selecting active or frozen relationship-lane evidence.

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalBodyV2, CanonicalShapeError, encode_canonical_body, private},
    ids::RelationshipEventId,
    limits::RELATIONSHIP_LANE_PROOF_CARRIER_V2_BYTES,
    relationship::RelationshipLaneProofV1,
    relationship_smt::FrozenRelationshipLaneProofV1,
    wire::{RelationshipLaneProofKindV2, WireVersionV2},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipLaneProofCarrierV2 {
    pub version: WireVersionV2,
    pub proof_kind: RelationshipLaneProofKindV2,
    pub active: Option<RelationshipLaneProofV1>,
    pub frozen: Option<FrozenRelationshipLaneProofV1>,
}

impl RelationshipLaneProofCarrierV2 {
    #[must_use]
    pub fn active(proof: RelationshipLaneProofV1) -> Self {
        Self {
            version: WireVersionV2::new(),
            proof_kind: RelationshipLaneProofKindV2::ACTIVE,
            active: Some(proof),
            frozen: None,
        }
    }

    #[must_use]
    pub fn frozen(proof: FrozenRelationshipLaneProofV1) -> Self {
        Self {
            version: WireVersionV2::new(),
            proof_kind: RelationshipLaneProofKindV2::FROZEN,
            active: None,
            frozen: Some(proof),
        }
    }

    /// Returns selected target without granting signature or authority validity.
    pub fn target_event_id(&self) -> Result<RelationshipEventId, RelationshipProofCarrierError> {
        match (self.proof_kind, self.active.as_ref(), self.frozen.as_ref()) {
            (RelationshipLaneProofKindV2::ACTIVE, Some(proof), None) => Ok(proof.target_event_id),
            (RelationshipLaneProofKindV2::FROZEN, None, Some(proof)) => Ok(proof.target_event_id),
            _ => Err(RelationshipProofCarrierError::ProofKindMismatch),
        }
    }

    /// Validates selection and nested proof shape only.
    ///
    /// Signatures, manifests, governance, and reducer authority remain separate
    /// trust boundaries.
    pub fn validate_shape(&self) -> Result<(), RelationshipProofCarrierError> {
        match (self.proof_kind, self.active.as_ref(), self.frozen.as_ref()) {
            (RelationshipLaneProofKindV2::ACTIVE, Some(proof), None) => {
                encode_canonical_body(proof)
                    .map(|_| ())
                    .map_err(|_| RelationshipProofCarrierError::InvalidActiveProof)
            }
            (RelationshipLaneProofKindV2::FROZEN, None, Some(proof)) => {
                encode_canonical_body(proof)
                    .map(|_| ())
                    .map_err(|_| RelationshipProofCarrierError::InvalidFrozenProof)
            }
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

impl private::SealedV2 for RelationshipLaneProofCarrierV2 {}

impl CanonicalBodyV2 for RelationshipLaneProofCarrierV2 {
    const BODY_NAME: &'static str = "relationship-lane-proof-carrier-v2";
    const MAX_BODY_BYTES: usize = RELATIONSHIP_LANE_PROOF_CARRIER_V2_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RelationshipLaneProofCarrierV2::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid relationship lane proof carrier v2"))
    }
}
