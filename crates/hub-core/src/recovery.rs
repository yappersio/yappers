//! Bounded same-account recovery handshake.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, WireBody, private},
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
