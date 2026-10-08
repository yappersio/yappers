//! Bounded same-account recovery handshake.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, extensions, private},
    governance::RootGovernanceEnvelope,
    ids::{AccountId, DeviceId, IrohEndpointId, RecoveryTopicId},
    message::MessageType,
    wire::{RecoveryProof, WireVersion},
};

pub const ACCOUNT_RECOVERY_BODY_BYTES: usize = 64 * 1024;
pub const MAX_RECOVERY_GOVERNANCE_ENVELOPES: usize = 64;
pub type RecoveryGovernanceEnvelopes =
    BoundedVec<RootGovernanceEnvelope, MAX_RECOVERY_GOVERNANCE_ENVELOPES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProbeBody {
    pub version: WireVersion,
    pub topic_id: RecoveryTopicId,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProbe {
    pub body: RecoveryProbeBody,
    pub proof: RecoveryProof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum RecoveryClaimKind {
    Request = 1,
    Response = 2,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimBody {
    pub version: WireVersion,
    pub kind: RecoveryClaimKind,
    pub account_id: AccountId,
    pub topic_id: RecoveryTopicId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub governance: RecoveryGovernanceEnvelopes,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaim {
    pub body: RecoveryClaimBody,
    pub proof: RecoveryProof,
}

impl RecoveryClaimBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.device_generation == 0
            || self.nonce.iter().all(|byte| *byte == 0)
            || self.governance.is_empty()
            || self
                .governance
                .as_slice()
                .iter()
                .any(|operation| operation.unsigned.id_body.account_id != self.account_id)
        {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

impl RecoveryClaim {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        self.body.validate_shape()?;
        if self.proof.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

impl RecoveryProbeBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.nonce.iter().all(|byte| *byte == 0) {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

impl RecoveryProbe {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        self.body.validate_shape()?;
        if self.proof.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

impl private::Sealed for RecoveryProbeBody {}
impl CanonicalBody for RecoveryProbeBody {
    const BODY_NAME: &'static str = "account-recovery-probe-body-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery probe body"))
    }
}

impl private::Sealed for RecoveryProbe {}
impl CanonicalBody for RecoveryProbe {
    const BODY_NAME: &'static str = "account-recovery-probe-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery probe"))
    }
}

impl WireBody for RecoveryProbe {
    const MESSAGE_TYPE: MessageType = MessageType::AccountRecovery;
}

impl private::Sealed for RecoveryClaimBody {}
impl CanonicalBody for RecoveryClaimBody {
    const BODY_NAME: &'static str = "account-recovery-claim-body-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery claim body"))
    }
}

impl private::Sealed for RecoveryClaim {}
impl CanonicalBody for RecoveryClaim {
    const BODY_NAME: &'static str = "account-recovery-claim-v1";
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery claim"))
    }
}

impl WireBody for RecoveryClaim {
    const MESSAGE_TYPE: MessageType = MessageType::AccountRecovery;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryClaimShapeError {
    #[error("same-account recovery claim is invalid")]
    InvalidClaim,
}

/// A claimant fragment is distinct from its missing causal ancestry. Neither
/// fragment count nor an authenticated fragment alone proves device authority.
pub const MAX_RECOVERY_CHAIN_OPERATIONS: usize = 100_000;
pub const MAX_RECOVERY_CHAIN_BYTES: usize = 64 * 1024 * 1024;
pub const RECOVERY_HEADER_EXTENSION_BYTES: usize = 2_064;
pub type RecoveryAuthorityHeads = BoundedVec<crate::ids::GovernanceOpId, 64>;
extensions! {
    /// Current authority roots are distinct from the claimant fragment. They
    /// are MAC-bound dialing/ancestry hints, never unverified authority grants.
    pub struct RecoveryHeaderExt {
        2 => authority_heads: RecoveryAuthorityHeads,
    }
}
impl RecoveryHeaderExt {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.encoded_len() > RECOVERY_HEADER_EXTENSION_BYTES
            || self.authority_heads.as_ref().is_some_and(|heads| {
                heads.is_empty()
                    || heads.as_slice().windows(2).any(|pair| pair[0] >= pair[1])
                    || heads
                        .as_slice()
                        .iter()
                        .any(|head| head.as_bytes() == &[0; 32])
            })
        {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimHeaderBody {
    pub version: WireVersion,
    pub kind: RecoveryClaimKind,
    pub account_id: AccountId,
    pub topic_id: RecoveryTopicId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub operation_count: u32,
    pub aggregate_bytes: u32,
    pub chain_digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimHeader {
    pub body: RecoveryClaimHeaderBody,
    pub proof: RecoveryProof,
    pub ext: RecoveryHeaderExt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimPageBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub topic_id: RecoveryTopicId,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub chain_digest: [u8; 32],
    pub page_index: u32,
    pub governance: RecoveryGovernanceEnvelopes,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimPage {
    pub body: RecoveryClaimPageBody,
    pub proof: RecoveryProof,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAncestryRequestBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub topic_id: RecoveryTopicId,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub requested: BoundedVec<crate::ids::GovernanceOpId, 64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAncestryRequest {
    pub body: RecoveryAncestryRequestBody,
    pub proof: RecoveryProof,
}

// The separate MAC domains distinguish ancestry response framing from claim
// framing even though their bounded metadata and page layouts are identical.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAncestryHeader {
    pub body: RecoveryClaimHeaderBody,
    pub proof: RecoveryProof,
    pub ext: RecoveryHeaderExt,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAncestryPage {
    pub body: RecoveryClaimPageBody,
    pub proof: RecoveryProof,
}

impl RecoveryClaimHeaderBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.device_generation == 0
            || self.nonce == [0; 32]
            || self.chain_digest == [0; 32]
            || self.operation_count == 0
            || self.operation_count as usize > MAX_RECOVERY_CHAIN_OPERATIONS
            || self.aggregate_bytes == 0
            || self.aggregate_bytes as usize > MAX_RECOVERY_CHAIN_BYTES
        {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}
impl RecoveryClaimPageBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.nonce == [0; 32]
            || self.chain_digest == [0; 32]
            || self.governance.is_empty()
            || self.page_index as usize >= MAX_RECOVERY_CHAIN_OPERATIONS
            || self
                .governance
                .as_slice()
                .iter()
                .any(|op| op.unsigned.id_body.account_id != self.account_id)
            || self
                .governance
                .as_slice()
                .windows(2)
                .any(|w| w[0].unsigned.governance_op_id >= w[1].unsigned.governance_op_id)
        {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}
impl RecoveryAncestryRequestBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if self.nonce == [0; 32] || self.requested.as_slice().windows(2).any(|w| w[0] >= w[1]) {
            return Err(RecoveryClaimShapeError::InvalidClaim);
        }
        Ok(())
    }
}

/// Selection checks the signed action target, never inclusion in its ancestry.
pub fn is_claimant_operation(
    op: &RootGovernanceEnvelope,
    device: DeviceId,
    generation: u32,
) -> bool {
    use crate::{codec::decode_canonical_body, governance::*, wire::GovernanceActionKind};
    let payload = op.unsigned.id_body.action_payload.as_slice();
    match op.unsigned.id_body.action_kind {
        GovernanceActionKind::AUTHORIZE => {
            decode_canonical_body::<DeviceAuthorizedPayload>(payload)
                .is_ok_and(|p| p.device_id == device && p.device_generation == generation)
        }
        GovernanceActionKind::REVOKE => decode_canonical_body::<DeviceRevokedPayload>(payload)
            .is_ok_and(|p| p.device_id == device && p.device_generation == generation),
        GovernanceActionKind::REVOKE_WITH_LANES => {
            decode_canonical_body::<DeviceRevokedWithLanesPayload>(payload)
                .is_ok_and(|p| p.device_id == device && p.device_generation == generation)
        }
        _ => false,
    }
}

pub fn recovery_chain_commitment(
    operations: &[RootGovernanceEnvelope],
) -> Result<([u8; 32], u32), CanonicalShapeError> {
    if operations.is_empty()
        || operations.len() > MAX_RECOVERY_CHAIN_OPERATIONS
        || operations
            .windows(2)
            .any(|w| w[0].unsigned.governance_op_id >= w[1].unsigned.governance_op_id)
    {
        return Err(CanonicalShapeError::new(
            "invalid recovery chain ordering/count",
        ));
    }
    let mut hash = blake3::Hasher::new_derive_key("hub.account-recovery-chain.v2");
    let mut size = 0usize;
    for op in operations {
        let bytes = crate::codec::encode_canonical_body(op)
            .map_err(|_| CanonicalShapeError::new("invalid recovery chain operation"))?;
        size = size
            .checked_add(bytes.len())
            .filter(|size| *size <= MAX_RECOVERY_CHAIN_BYTES)
            .ok_or_else(|| CanonicalShapeError::new("recovery chain byte limit"))?;
        hash.update(&(bytes.len() as u32).to_le_bytes());
        hash.update(&bytes);
    }
    Ok((*hash.finalize().as_bytes(), size as u32))
}

macro_rules! recovery_body {
    ($ty:ty, $name:literal) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("invalid recovery paging body"))
            }
        }
    };
}
macro_rules! recovery_frame {
    ($ty:ty, $name:literal) => {
        impl $ty {
            pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
                self.body.validate_shape()?;
                if self.proof.as_bytes() == &[0; 32] {
                    return Err(RecoveryClaimShapeError::InvalidClaim);
                }
                Ok(())
            }
        }
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                CanonicalBody::validate_shape(&self.body)?;
                if self.proof.as_bytes() == &[0; 32] {
                    return Err(CanonicalShapeError::new("empty recovery proof"));
                }
                Ok(())
            }
        }
        impl WireBody for $ty {
            const MESSAGE_TYPE: MessageType = MessageType::AccountRecovery;
        }
    };
}
recovery_body!(
    RecoveryClaimHeaderBody,
    "account-recovery-claim-header-body-v2"
);
recovery_body!(RecoveryClaimPageBody, "account-recovery-claim-page-body-v2");
recovery_body!(
    RecoveryAncestryRequestBody,
    "account-recovery-ancestry-request-body-v2"
);
macro_rules! recovery_header_frame {
    ($ty:ty, $name:literal) => {
        impl $ty {
            pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
                self.body.validate_shape()?;
                self.ext.validate_shape()?;
                if self.proof.as_bytes() == &[0; 32] {
                    return Err(RecoveryClaimShapeError::InvalidClaim);
                }
                Ok(())
            }
        }
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;
            const MAX_EXTENSION_BYTES: usize = RECOVERY_HEADER_EXTENSION_BYTES;
            fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                Some(&self.ext)
            }
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                self.validate_shape()
                    .map_err(|_| CanonicalShapeError::new("invalid recovery header"))
            }
        }
        impl WireBody for $ty {
            const MESSAGE_TYPE: MessageType = MessageType::AccountRecovery;
        }
    };
}
recovery_header_frame!(RecoveryClaimHeader, "account-recovery-claim-header-v2");
recovery_frame!(RecoveryClaimPage, "account-recovery-claim-page-v2");
recovery_frame!(
    RecoveryAncestryRequest,
    "account-recovery-ancestry-request-v2"
);
recovery_header_frame!(
    RecoveryAncestryHeader,
    "account-recovery-ancestry-header-v2"
);
recovery_frame!(RecoveryAncestryPage, "account-recovery-ancestry-page-v2");
