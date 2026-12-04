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
        decode_canonical_body, encode_canonical_body_preserving_unknown,
    },
    domains::IdentifierDomain,
    governance::{
        DeviceActivatedPayload, DeviceRevokedWithLanesPayload, GovernanceActionPayload,
        GovernanceCheckpointPayload, GovernanceCheckpointSeenPayload, GovernanceRefs,
        GovernanceSigner,
    },
    ids::{AccountId, GovernanceOpId},
    limits::GOVERNANCE_SIGNED_OP_BODY_BYTES,
    validation::require_nonzero,
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

crate::wire::open_u16_registry!(
    /// Open governance actions; retired plain revocation code 2 always fails decoding. Checkpoint
    /// code 5 and checkpoint-seen code 7 are odd: a build that does not read them needs a newer
    /// app.
    GovernanceActionKind {
        AUTHORIZE = 1, REVOKE_WITH_LANES = 3, DEVICE_ACTIVATED = 4, CHECKPOINT = 5,
        CHECKPOINT_SEEN = 7
    } reserved [2]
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
    /// Root for authorization/revocation/checkpoint, device for activation and checkpoint seen.
    pub signer: GovernanceSigner,
    /// Complete canonical signed operation.
    pub unsigned: GovernanceUnsigned,
    /// Signature verified by the existing account crypto boundary.
    pub signature: Ed25519Signature,
}

/// What this build can do with a governance operation (the even/odd rule of
/// [`crate::codec`], applied to action codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GovernanceSemantics {
    /// A kind, schema and signer this build reads.
    Known,
    /// An unknown even kind with a known signer: its signature is checked by the signer it
    /// names and it is accepted as a link that changes no device state. A kind this build knows
    /// at a schema it does not read is never ignorable.
    Ignorable,
    /// An unknown odd kind or schema, a critical payload field this build does not know, or an
    /// unknown signer: this account needs a newer app. The operation is never accepted.
    NeedsNewerApp,
}

impl GovernanceOpIdBody {
    /// Whether this build reads the action's kind and schema; the payload is not consulted.
    #[must_use]
    pub fn action_semantics(&self) -> GovernanceSemantics {
        // A known kind at an unsupported schema is a newer app's action, never a link this
        // build may skip. Only an unknown kind follows the even/odd allocation rule.
        let supported = match self.action_kind {
            GovernanceActionKind::AUTHORIZE => Some(matches!(self.action_schema_version, 1 | 2)),
            GovernanceActionKind::REVOKE_WITH_LANES
            | GovernanceActionKind::DEVICE_ACTIVATED
            | GovernanceActionKind::CHECKPOINT
            | GovernanceActionKind::CHECKPOINT_SEEN => Some(self.action_schema_version == 1),
            _ => None,
        };
        match supported {
            Some(true) => GovernanceSemantics::Known,
            Some(false) => GovernanceSemantics::NeedsNewerApp,
            None if self.action_kind.code().is_multiple_of(2) => GovernanceSemantics::Ignorable,
            None => GovernanceSemantics::NeedsNewerApp,
        }
    }

    /// Whether this is `kind` at a schema this build reads. A known kind at an unknown schema
    /// needs a newer app, so it is never the known action.
    #[must_use]
    pub fn is_known_action(&self, kind: GovernanceActionKind) -> bool {
        self.action_kind == kind && self.action_semantics() == GovernanceSemantics::Known
    }

    /// Preserves existing ancestry/schema rules while validating current action bytes.
    ///
    /// An ignorable action's payload is opaque and passes; a critical unknown reports Unknown.
    /// No signature is verified here.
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
        let semantics = self.action_semantics();
        // Only a checkpoint part may use the payload ceiling; every other action, an unknown
        // ignorable one included, stays within the action payload budget.
        if semantics != GovernanceSemantics::NeedsNewerApp
            && self.action_kind != GovernanceActionKind::CHECKPOINT
            && self.action_payload.len() > crate::limits::GOVERNANCE_ACTION_PAYLOAD_BYTES
        {
            return Err(CanonicalShapeError::new(
                "governance action payload over its budget",
            ));
        }
        match semantics {
            GovernanceSemantics::Known => {}
            GovernanceSemantics::Ignorable => return Ok(()),
            GovernanceSemantics::NeedsNewerApp => {
                return Err(CanonicalShapeError::unknown(self.action_kind.code()));
            }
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
            GovernanceActionKind::CHECKPOINT => {
                // A checkpoint closes the operations below it, so it always has some.
                if parents.is_empty() {
                    return Err(CanonicalShapeError::new("checkpoint without covered heads"));
                }
                decode_canonical_body::<GovernanceCheckpointPayload>(payload)
                    .map_err(child_error)?;
            }
            GovernanceActionKind::CHECKPOINT_SEEN => {
                let seen = decode_canonical_body::<GovernanceCheckpointSeenPayload>(payload)
                    .map_err(child_error)?;
                // It descends from the checkpoint it names, so it always has parents.
                if seen.account_id != self.account_id || parents.is_empty() {
                    return Err(CanonicalShapeError::new(
                        "checkpoint seen account or ancestry mismatch",
                    ));
                }
            }
            unknown => return Err(CanonicalShapeError::unknown(unknown.code())),
        }
        Ok(())
    }
}

impl GovernanceUnsigned {
    /// Validates current payload shape and recomputes the exact operation identity. The identity
    /// is checked even when the action is unknown, so a carrier can pass the bytes through.
    pub fn validate_integrity(&self) -> Result<(), CanonicalShapeError> {
        let shape = self.id_body.validate_shape();
        if shape.is_err_and(|error| error.unknown_part().is_none()) {
            return shape;
        }
        let derived = derive_governance_op_id(&self.id_body).map_err(child_error)?;
        if derived != self.governance_op_id {
            return Err(CanonicalShapeError::new("governance identifier mismatch"));
        }
        shape
    }
}

impl GovernanceEnvelope {
    /// Checks operation integrity and the existing root-versus-device action rule.
    ///
    /// A known action keeps its signer rule; an ignorable one may name either known signer. An
    /// unknown signer reports Unknown with its code. A matching signature and accepted governance
    /// ancestry are still required.
    pub fn validate_integrity(&self) -> Result<(), CanonicalShapeError> {
        let unsigned = self.unsigned.validate_integrity();
        if unsigned.is_err_and(|error| error.unknown_part().is_none()) {
            return unsigned;
        }
        if let GovernanceSigner::Unknown { code, .. } = self.signer {
            return Err(CanonicalShapeError::unknown(code));
        }
        unsigned?;
        let body = &self.unsigned.id_body;
        if body.action_semantics() == GovernanceSemantics::Known
            && matches!(self.signer, GovernanceSigner::Device { .. })
                != (body.is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
                    || body.is_known_action(GovernanceActionKind::CHECKPOINT_SEEN))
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
        encode_canonical_body_preserving_unknown(&Self {
            signer: self.signer,
            unsigned: self.unsigned.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
        })
    }

    /// The parents a closure walk follows from this operation: all of them, except for a
    /// checkpoint whose covered parents the closure does not hold (`held`). That checkpoint is the
    /// closure's root: its covered operations were pruned and it states what they reduce to.
    pub fn closure_parents(&self, held: impl Fn(&GovernanceOpId) -> bool) -> &[GovernanceOpId] {
        let parents = self.unsigned.id_body.parents.as_slice();
        if self.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT
            && !parents.iter().any(held)
        {
            &[]
        } else {
            parents
        }
    }

    /// What this build can do with the operation. Its shape must already be valid.
    #[must_use]
    pub fn semantics(&self) -> GovernanceSemantics {
        match self.validate_integrity() {
            Err(error) if error.unknown_part().is_some() => GovernanceSemantics::NeedsNewerApp,
            _ => self.unsigned.id_body.action_semantics(),
        }
    }
}

/// Hashes the exact current canonical operation body using the existing domain.
pub fn derive_governance_op_id(
    body: &GovernanceOpIdBody,
) -> Result<GovernanceOpId, CanonicalWireError> {
    // An unknown action keeps a checkable identity, so a carrier can pass it through.
    let bytes = encode_canonical_body_preserving_unknown(body)?;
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
