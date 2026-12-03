//! Bounded same-account recovery handshake.

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, WireBody, extensions, private},
    governance::GovernanceEnvelope,
    ids::{AccountId, DeviceId, IrohEndpointId, RecoveryTopicId},
    message::MessageType,
    wire::{RecoveryProof, WireVersion, open_u16_registry},
};

pub const ACCOUNT_RECOVERY_BODY_BYTES: usize = 64 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_RECOVERY_GOVERNANCE_ENVELOPES: usize = 64;
pub type RecoveryGovernanceEnvelopes =
    BoundedVec<GovernanceEnvelope, MAX_RECOVERY_GOVERNANCE_ENVELOPES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProbeBody {
    pub version: WireVersion,
    pub topic_id: RecoveryTopicId,
    pub endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryProbe {
    pub body: RecoveryProbeBody,
    pub proof: RecoveryProof,
}

open_u16_registry!(
    /// Which side of a recovery exchange a claim header comes from. The wire code is the
    /// registry code. Open: a header naming a newer build's kind is unknown, never malformed.
    RecoveryClaimKind {
        REQUEST = 1,
        RESPONSE = 2,
    }
);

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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "account-recovery-probe-body-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery probe body"))
    }
}

impl private::Sealed for RecoveryProbe {}
impl CanonicalBody for RecoveryProbe {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.body)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "account-recovery-probe-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ACCOUNT_RECOVERY_BODY_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid account recovery probe"))
    }
}

impl WireBody for RecoveryProbe {
    const MESSAGE_TYPE: MessageType = MessageType::AccountRecovery;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryClaimShapeError {
    #[error("same-account recovery claim is invalid")]
    InvalidClaim,
    #[error("same-account recovery claim kind {0} is unknown to this build")]
    UnknownKind(u16),
}

impl RecoveryClaimShapeError {
    /// This error at a canonical boundary: an unknown kind stays unknown, anything else is
    /// `invalid`.
    #[must_use]
    pub const fn into_canonical(self, invalid: &'static str) -> CanonicalShapeError {
        match self {
            Self::UnknownKind(code) => CanonicalShapeError::unknown(code),
            Self::InvalidClaim => CanonicalShapeError::new(invalid),
        }
    }
}

/// A claimant fragment is distinct from its missing causal ancestry. Neither
/// fragment count nor an authenticated fragment alone proves device authority.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_RECOVERY_CHAIN_OPERATIONS: usize = crate::limits::GOVERNANCE_OPERATIONS_CEILING;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_RECOVERY_CHAIN_BYTES: usize = crate::limits::GOVERNANCE_BYTES_CEILING;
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
    pub ext: RecoveryHeaderExt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryClaimHeader {
    pub body: RecoveryClaimHeaderBody,
    pub proof: RecoveryProof,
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
    pub ext: crate::codec::OpaqueExtensions,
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
    pub ext: crate::codec::OpaqueExtensions,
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
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryAncestryPage {
    pub body: RecoveryClaimPageBody,
    pub proof: RecoveryProof,
}

impl RecoveryClaimHeaderBody {
    pub fn validate_shape(&self) -> Result<(), RecoveryClaimShapeError> {
        if !self.kind.is_known() {
            return Err(RecoveryClaimShapeError::UnknownKind(self.kind.code()));
        }
        self.ext.validate_shape()?;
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
pub fn is_claimant_operation(op: &GovernanceEnvelope, device: DeviceId, generation: u32) -> bool {
    use crate::{codec::decode_canonical_body, governance::*, wire::GovernanceActionKind};
    let payload = op.unsigned.id_body.action_payload.as_slice();
    match op.unsigned.id_body.action_kind {
        GovernanceActionKind::AUTHORIZE => {
            decode_canonical_body::<DeviceAuthorizedPayload>(payload)
                .is_ok_and(|p| p.device_id == device && p.device_generation == generation)
        }
        GovernanceActionKind::REVOKE_WITH_LANES => {
            decode_canonical_body::<DeviceRevokedWithLanesPayload>(payload)
                .is_ok_and(|p| p.device_id == device && p.device_generation == generation)
        }
        // Once the claimant's operations were pruned, the checkpoint part that states its
        // generation stands for them.
        GovernanceActionKind::CHECKPOINT => {
            decode_canonical_body::<GovernanceCheckpointPayload>(payload).is_ok_and(|p| {
                p.devices.as_slice().iter().any(|entry| {
                    entry.device_id == device
                        && (entry.generations.len() >= generation as usize
                            || entry.removed_generations.as_slice().contains(&generation))
                })
            })
        }
        _ => false,
    }
}

pub fn recovery_chain_commitment(
    operations: &[GovernanceEnvelope],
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
    let mut hash = blake3::Hasher::new_derive_key("hub.account-recovery-chain.v1");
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
        canonical_body!(
            $ty,
            $name,
            ACCOUNT_RECOVERY_BODY_BYTES,
            <$ty>::validate_shape => |error| error.into_canonical(concat!("invalid ", $name));
            nested = |value: &$ty| crate::codec::validate_nested_body(&value.body);
            wire = MessageType::AccountRecovery
        );
    };
}
canonical_body!(
    RecoveryClaimHeaderBody,
    "account-recovery-claim-header-body-v1",
    ACCOUNT_RECOVERY_BODY_BYTES,
    RecoveryClaimHeaderBody::validate_shape => |error| error.into_canonical(
        "invalid account-recovery-claim-header-body-v1"
    );
    ext = RECOVERY_HEADER_EXTENSION_BYTES
);
canonical_body!(
    RecoveryClaimPageBody,
    "account-recovery-claim-page-body-v1",
    ACCOUNT_RECOVERY_BODY_BYTES,
    RecoveryClaimPageBody::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &RecoveryClaimPageBody| {
for nested_0 in value.governance.as_slice() {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    RecoveryAncestryRequestBody,
    "account-recovery-ancestry-request-body-v1",
    ACCOUNT_RECOVERY_BODY_BYTES,
    RecoveryAncestryRequestBody::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);

recovery_frame!(RecoveryClaimHeader, "account-recovery-claim-header-v1");
recovery_frame!(RecoveryClaimPage, "account-recovery-claim-page-v1");
recovery_frame!(
    RecoveryAncestryRequest,
    "account-recovery-ancestry-request-v1"
);
recovery_frame!(
    RecoveryAncestryHeader,
    "account-recovery-ancestry-header-v1"
);
recovery_frame!(RecoveryAncestryPage, "account-recovery-ancestry-page-v1");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{CanonicalWireError, UnknownPart, decode_canonical_body};

    fn header(kind: RecoveryClaimKind) -> RecoveryClaimHeaderBody {
        RecoveryClaimHeaderBody {
            version: WireVersion::new(),
            kind,
            account_id: AccountId::from_bytes([1; 32]),
            topic_id: RecoveryTopicId::from_bytes([2; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 1,
            endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            nonce: [5; 32],
            operation_count: 1,
            aggregate_bytes: 1,
            chain_digest: [6; 32],
            ext: RecoveryHeaderExt::default(),
        }
    }

    /// The wire code of a claim kind is its declared registry code, never its declaration index.
    #[test]
    fn claim_kinds_encode_as_their_codes_and_a_newer_kind_is_unknown() {
        for (kind, code) in [
            (RecoveryClaimKind::REQUEST, 1_u8),
            (RecoveryClaimKind::RESPONSE, 2),
        ] {
            assert_eq!(postcard::to_allocvec(&kind).unwrap(), [code]);
            let bytes = crate::codec::encode_canonical_body(&header(kind)).unwrap();
            assert_eq!(bytes[..2], [1, code]);
            assert_eq!(
                decode_canonical_body::<RecoveryClaimHeaderBody>(&bytes).unwrap(),
                header(kind)
            );
        }
        for code in [0_u8, 3] {
            let kind = postcard::from_bytes::<RecoveryClaimKind>(&[code]).unwrap();
            assert!(!kind.is_known());
            let mut bytes = postcard::to_allocvec(&header(kind)).unwrap();
            // The empty region is absent from the canonical encoding.
            assert_eq!(bytes.pop(), Some(0));
            let decoded = decode_canonical_body::<RecoveryClaimHeaderBody>(&bytes);
            assert!(matches!(
                decoded,
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(found)))
                    if found == u16::from(code)
            ));
        }
        // A known kind with a zero nonce stays malformed.
        let mut zero = header(RecoveryClaimKind::REQUEST);
        zero.nonce = [0; 32];
        assert_eq!(
            zero.validate_shape(),
            Err(RecoveryClaimShapeError::InvalidClaim)
        );
    }
}
