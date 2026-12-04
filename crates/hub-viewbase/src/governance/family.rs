//! Current canonical account bodies feed the single bounded governance graph.

use super::*;
use hub_core::{
    codec::CanonicalBody,
    governance::{GovernanceRefs, GovernanceSemantics, GovernanceSigner},
    ids::IrohEndpointId,
    wire::{Ed25519PublicKey, X25519PublicKey},
};

pub(super) trait Authorization: Clone + std::fmt::Debug + PartialEq + Eq {
    fn device_id(&self) -> DeviceId;
    fn generation(&self) -> u32;
    fn signing_key(&self) -> Ed25519PublicKey;
    fn encryption_key(&self) -> X25519PublicKey;
    fn endpoint(&self) -> IrohEndpointId;
}
impl Authorization for DeviceAuthorizedPayload {
    fn device_id(&self) -> DeviceId {
        self.device_id
    }
    fn generation(&self) -> u32 {
        self.device_generation
    }
    fn signing_key(&self) -> Ed25519PublicKey {
        self.signing_public_key
    }
    fn encryption_key(&self) -> X25519PublicKey {
        self.encryption_public_key
    }
    fn endpoint(&self) -> IrohEndpointId {
        self.iroh_endpoint_id
    }
}

/// Borrowed semantic inputs; original bytes remain the signature source.
pub(super) struct Body<'a> {
    pub(super) account_id: AccountId,
    pub(super) parents: &'a GovernanceRefs,
    pub(super) logical_height: u64,
    pub(super) action_kind: u16,
    pub(super) action_schema_version: u16,
    pub(super) action_payload: &'a [u8],
}
pub(super) trait Family: Clone {
    type Envelope: CanonicalBody + Clone;
    type Authorization: Authorization + CanonicalBody;
    fn id(operation: &Self::Envelope) -> GovernanceOpId;
    fn body(operation: &Self::Envelope) -> Body<'_>;
    fn signer(operation: &Self::Envelope) -> GovernanceSigner;
    fn semantics(operation: &Self::Envelope) -> GovernanceSemantics;
    fn integrity(operation: &Self::Envelope) -> bool;
    fn verify(account: AccountId, operation: &Self::Envelope) -> bool;
}

#[derive(Clone)]
pub(super) struct Current;
impl Family for Current {
    type Envelope = GovernanceEnvelope;
    type Authorization = DeviceAuthorizedPayload;
    fn id(operation: &Self::Envelope) -> GovernanceOpId {
        operation.unsigned.governance_op_id
    }
    fn body(operation: &Self::Envelope) -> Body<'_> {
        let body = &operation.unsigned.id_body;
        Body {
            account_id: body.account_id,
            parents: &body.parents,
            logical_height: body.logical_height,
            action_kind: body.action_kind.code(),
            action_schema_version: body.action_schema_version,
            action_payload: body.action_payload.as_slice(),
        }
    }
    fn signer(operation: &Self::Envelope) -> GovernanceSigner {
        operation.signer
    }
    fn semantics(operation: &Self::Envelope) -> GovernanceSemantics {
        operation.semantics()
    }
    fn integrity(operation: &Self::Envelope) -> bool {
        operation.validate_integrity().is_ok()
    }
    fn verify(account: AccountId, operation: &Self::Envelope) -> bool {
        verify_governance_operation_crypto(account, operation).is_ok()
    }
}
