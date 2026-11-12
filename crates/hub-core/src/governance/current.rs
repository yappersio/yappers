//! Canonical signed governance envelopes and open account action codes.
//!
//! This module performs only shape and identifier validation. It
//! preserves both AUTHORIZE meanings and signer separation; the existing
//! governance reducer remains the sole authority reducer.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::DeviceAuthorizedPayload;
use crate::{
    codec::{
        CanonicalShapeError, CanonicalWireError, OpaqueExtensions, canonical_body, child_error,
        decode_canonical_body, encode_canonical_body,
    },
    domains::IdentifierDomain,
    governance::{
        DeviceActivatedPayload, DeviceRevokedWithLanesPayload, GovernanceActionPayload,
        GovernanceRefs, GovernanceSigner,
    },
    ids::{AccountId, GovernanceOpId},
    limits::GOVERNANCE_SIGNED_OP_BODY_BYTES,
    validation::require_nonzero,
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

crate::wire::open_u16_registry!(
    /// Open governance actions; retired plain revocation code 2 always fails decoding.
    GovernanceActionKind { AUTHORIZE = 1, REVOKE_WITH_LANES = 3, DEVICE_ACTIVATED = 4 } reserved [2]
);
impl crate::codec::ValidateField for GovernanceActionKind {}

/// Existing governance ID input with the field-free current AUTHORIZE payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceOpIdBody {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Nonzero owning account identity.
    pub account_id: AccountId,
    /// Sorted distinct nonzero causal governance parents.
    pub parents: GovernanceRefs,
    /// Zero for genesis, otherwise a positive logical height.
    pub logical_height: u64,
    /// Existing open AUTHORIZE, revocation or activation action code.
    pub action_kind: GovernanceActionKind,
    /// Existing schema: AUTHORIZE 1 is immediate, 2 requires activation.
    pub action_schema_version: u16,
    /// Exact canonical action body including its extension region.
    pub action_payload: GovernanceActionPayload,
    /// Existing final E256 region included in the operation identity.
    pub ext: OpaqueExtensions,
}

/// Existing unsigned governance envelope, with its final identity region forwarded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceUnsigned {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Hash of the exact canonical identity input.
    pub governance_op_id: GovernanceOpId,
    /// Final operation identity input.
    pub id_body: GovernanceOpIdBody,
}

/// Existing signed governance envelope carrying current account payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceEnvelope {
    /// Root for authorization/revocation, device for activation.
    pub signer: GovernanceSigner,
    /// Complete canonical signed operation.
    pub unsigned: GovernanceUnsigned,
    /// Signature verified by the existing account crypto boundary.
    pub signature: Ed25519Signature,
}

impl GovernanceOpIdBody {
    /// Preserves existing ancestry/schema rules while validating current action bytes.
    ///
    /// Unknown action semantics propagate as Unknown; no signature is verified here.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !require_nonzero(self.account_id.as_bytes()) {
            return Err(CanonicalShapeError::new("zero governance account"));
        }
        let parents = self.parents.as_slice();
        if parents.iter().any(|id| !require_nonzero(id.as_bytes()))
            || parents
                .iter()
                .zip(parents.iter().skip(1))
                .any(|(a, b)| a >= b)
        {
            return Err(CanonicalShapeError::new("invalid governance parents"));
        }
        if (parents.is_empty() && self.logical_height != 0)
            || (!parents.is_empty() && self.logical_height == 0)
        {
            return Err(CanonicalShapeError::new("invalid governance height"));
        }
        if !self.action_kind.is_known() {
            return Err(CanonicalShapeError::unknown(self.action_kind.code()));
        }
        if self.action_schema_version != 1
            && !(self.action_kind.code() == GovernanceActionKind::AUTHORIZE.code()
                && self.action_schema_version == 2)
        {
            return Err(CanonicalShapeError::new(
                "unsupported governance action schema",
            ));
        }
        let payload = self.action_payload.as_slice();
        match self.action_kind {
            GovernanceActionKind::AUTHORIZE => {
                decode_canonical_body::<DeviceAuthorizedPayload>(payload).map_err(child_error)?;
            }
            GovernanceActionKind::REVOKE_WITH_LANES => {
                decode_canonical_body::<DeviceRevokedWithLanesPayload>(payload)
                    .map_err(child_error)?;
            }
            GovernanceActionKind::DEVICE_ACTIVATED => {
                let activation = decode_canonical_body::<DeviceActivatedPayload>(payload)
                    .map_err(child_error)?;
                if activation.account_id != self.account_id || parents.is_empty() {
                    return Err(CanonicalShapeError::new(
                        "activation account or ancestry mismatch",
                    ));
                }
            }
            unknown => return Err(CanonicalShapeError::unknown(unknown.code())),
        }
        Ok(())
    }
}

impl GovernanceUnsigned {
    /// Validates current payload shape and recomputes the exact operation identity.
    pub fn validate_integrity(&self) -> Result<(), CanonicalShapeError> {
        self.id_body.validate_shape()?;
        let derived = derive_governance_op_id(&self.id_body).map_err(child_error)?;
        if derived != self.governance_op_id {
            return Err(CanonicalShapeError::new("governance identifier mismatch"));
        }
        Ok(())
    }
}

impl GovernanceEnvelope {
    /// Checks operation integrity and the existing root-versus-device action rule.
    ///
    /// A matching signature and accepted governance ancestry are still required.
    pub fn validate_integrity(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_integrity()?;
        if matches!(self.signer, GovernanceSigner::Device { .. })
            != (self.unsigned.id_body.action_kind.code()
                == GovernanceActionKind::DEVICE_ACTIVATED.code())
        {
            return Err(CanonicalShapeError::new(
                "governance signer/action mismatch",
            ));
        }
        Ok(())
    }

    /// The canonical bytes of this operation's identity: the envelope with its signature
    /// zeroed, so the signed body and the signer count but not the signature. Two verified
    /// copies of one operation (a re-signed copy, security finding #5) have the same identity
    /// bytes; evidence digests that siblings and friends compare hash these, so devices that
    /// keep different copies still agree.
    pub fn identity_bytes(&self) -> Result<Vec<u8>, CanonicalWireError> {
        encode_canonical_body(&Self {
            signer: self.signer,
            unsigned: self.unsigned.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
        })
    }
}

/// Hashes the exact current canonical operation body using the existing domain.
pub fn derive_governance_op_id(
    body: &GovernanceOpIdBody,
) -> Result<GovernanceOpId, CanonicalWireError> {
    let bytes = encode_canonical_body(body)?;
    Ok(GovernanceOpId::from_bytes(blake3::derive_key(
        IdentifierDomain::GovernanceOperation.as_str(),
        &bytes,
    )))
}

canonical_body!(GovernanceOpIdBody, "governance-op-id-body-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES, GovernanceOpIdBody::validate_shape => |error| error;
    ext = 256);
canonical_body!(GovernanceUnsigned, "root-governance-unsigned-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES, GovernanceUnsigned::validate_integrity => |error| error;
    forward_ext = id_body, 256);
canonical_body!(GovernanceEnvelope, "root-governance-v1",
    GOVERNANCE_SIGNED_OP_BODY_BYTES, GovernanceEnvelope::validate_integrity => |error| error;
    nested = |value: &GovernanceEnvelope| crate::codec::validate_nested_body(&value.unsigned));
