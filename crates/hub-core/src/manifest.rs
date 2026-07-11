//! Explicit V1 transport binding and device-manifest wire bodies.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBodyV1, CanonicalShapeError, CanonicalWireError, WireBodyV1, private},
    domains::IdentifierDomain,
    governance::{GovernanceRefsV1, RootGovernanceEnvelopeV1},
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    limits::{
        ACTIVE_DEVICES, DEVICE_MANIFEST_BODY_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES,
        DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES, MANIFEST_PROOF_BYTES,
        MANIFEST_PROOF_OPERATIONS, RELAY_URL_BYTES, RELAY_URLS,
    },
    message::MessageType,
    wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, WireVersionV1, X25519PublicKeyV1},
};

pub type DirectAddressesV1 =
    BoundedVec<BoundedString<DIRECT_ADDRESS_STRING_BYTES>, ENDPOINT_DIRECT_ADDRESSES>;
pub type RelayUrlsV1 = BoundedVec<BoundedString<RELAY_URL_BYTES>, RELAY_URLS>;
pub type ActiveDevicesV1 = BoundedVec<ActiveDeviceEntryV1, ACTIVE_DEVICES>;
pub type ManifestProofBytesV1 = BoundedBytes<MANIFEST_PROOF_BYTES>;
pub type GovernanceProofOperationsV1 =
    BoundedVec<RootGovernanceEnvelopeV1, MANIFEST_PROOF_OPERATIONS>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportBindingUnsignedV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub iroh_endpoint_id: IrohEndpointId,
    pub addressing_generation: u32,
    pub direct_addresses: DirectAddressesV1,
    pub relay_urls: RelayUrlsV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportBindingV1 {
    pub version: WireVersionV1,
    pub unsigned: TransportBindingUnsignedV1,
    pub device_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveDeviceEntryV1 {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub signing_public_key: Ed25519PublicKeyV1,
    pub encryption_public_key: X25519PublicKeyV1,
    pub transport_binding: TransportBindingV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestIdBodyV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub generation: u32,
    pub governance_heads: GovernanceRefsV1,
    pub active_devices: ActiveDevicesV1,
    pub mailbox_inbox_id: MailboxInboxId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestV1 {
    pub version: WireVersionV1,
    pub manifest_id: ManifestId,
    pub id_body: ManifestIdBodyV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpointUnsignedV1 {
    pub version: WireVersionV1,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub governance_heads: GovernanceRefsV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpointV1 {
    pub version: WireVersionV1,
    pub unsigned: DeviceManifestCheckpointUnsignedV1,
    pub root_signature: Ed25519SignatureV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestGovernanceProofV1 {
    pub version: WireVersionV1,
    pub manifest: DeviceManifestV1,
    pub governance_operations: GovernanceProofOperationsV1,
    pub checkpoint: Option<DeviceManifestCheckpointV1>,
}

impl TransportBindingUnsignedV1 {
    pub fn validate_hint_order(&self) -> Result<(), ManifestShapeError> {
        if self.device_generation == 0 {
            return Err(ManifestShapeError::ZeroDeviceGeneration);
        }
        if self.addressing_generation == 0 {
            return Err(ManifestShapeError::ZeroAddressingGeneration);
        }
        if !self
            .direct_addresses
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
        {
            return Err(ManifestShapeError::DirectAddressesNotSortedUnique);
        }
        if !self
            .relay_urls
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
        {
            return Err(ManifestShapeError::RelayUrlsNotSortedUnique);
        }
        Ok(())
    }
}

impl ManifestIdBodyV1 {
    pub fn validate_canonical_order(&self) -> Result<(), ManifestShapeError> {
        if !self
            .governance_heads
            .as_slice()
            .windows(2)
            .all(|pair| pair[0] < pair[1])
        {
            return Err(ManifestShapeError::GovernanceHeadsNotSortedUnique);
        }

        if !self
            .active_devices
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].device_id < pair[1].device_id)
        {
            return Err(ManifestShapeError::ActiveDevicesNotSortedUnique);
        }

        let devices = self.active_devices.as_slice();
        for (index, entry) in devices.iter().enumerate() {
            for other in &devices[index + 1..] {
                if entry.signing_public_key == other.signing_public_key {
                    return Err(ManifestShapeError::DuplicateSigningKey);
                }
                if entry.encryption_public_key == other.encryption_public_key {
                    return Err(ManifestShapeError::DuplicateEncryptionKey);
                }
                if entry.transport_binding.unsigned.iroh_endpoint_id
                    == other.transport_binding.unsigned.iroh_endpoint_id
                {
                    return Err(ManifestShapeError::DuplicateIrohEndpointId);
                }
            }
        }

        for entry in self.active_devices.as_slice() {
            let binding = &entry.transport_binding.unsigned;
            if binding.account_id != self.account_id
                || binding.device_id != entry.device_id
                || binding.device_generation != entry.device_generation
            {
                return Err(ManifestShapeError::TransportBindingSelectorMismatch);
            }
            binding.validate_hint_order()?;
        }
        Ok(())
    }
}

impl DeviceManifestV1 {
    pub fn validate_integrity(&self) -> Result<(), ManifestShapeError> {
        self.id_body.validate_canonical_order()?;
        let derived = derive_manifest_id(&self.id_body)
            .map_err(|_| ManifestShapeError::IdentifierEncodingFailed)?;
        if derived != self.manifest_id {
            return Err(ManifestShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

impl DeviceManifestCheckpointUnsignedV1 {
    pub fn validate_head_order(&self) -> Result<(), ManifestShapeError> {
        if self
            .governance_heads
            .as_slice()
            .windows(2)
            .all(|pair| pair[0] < pair[1])
        {
            Ok(())
        } else {
            Err(ManifestShapeError::GovernanceHeadsNotSortedUnique)
        }
    }
}

impl DeviceManifestCheckpointV1 {
    pub fn validate_shape(&self) -> Result<(), ManifestShapeError> {
        self.unsigned.validate_head_order()
    }
}

impl ManifestGovernanceProofV1 {
    pub fn validate_shape(&self) -> Result<(), ManifestShapeError> {
        self.manifest.validate_integrity()?;
        let operations = self.governance_operations.as_slice();
        if !operations
            .windows(2)
            .all(|pair| pair[0].unsigned.governance_op_id < pair[1].unsigned.governance_op_id)
        {
            return Err(ManifestShapeError::GovernanceProofNotSortedUnique);
        }
        for operation in operations {
            operation
                .validate_integrity()
                .map_err(|_| ManifestShapeError::InvalidGovernanceOperation)?;
        }
        if let Some(checkpoint) = &self.checkpoint {
            checkpoint.validate_shape()?;
            if checkpoint.unsigned.account_id != self.manifest.id_body.account_id
                || checkpoint.unsigned.manifest_id != self.manifest.manifest_id
                || checkpoint.unsigned.manifest_generation != self.manifest.id_body.generation
                || checkpoint.unsigned.governance_heads != self.manifest.id_body.governance_heads
            {
                return Err(ManifestShapeError::CheckpointMismatch);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestShapeError {
    #[error("device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("addressing generation must be at least one")]
    ZeroAddressingGeneration,
    #[error("direct addresses must be strictly sorted and unique")]
    DirectAddressesNotSortedUnique,
    #[error("relay URLs must be strictly sorted and unique")]
    RelayUrlsNotSortedUnique,
    #[error("governance heads must be strictly sorted and unique")]
    GovernanceHeadsNotSortedUnique,
    #[error("active devices must be strictly sorted and unique by id and generation")]
    ActiveDevicesNotSortedUnique,
    #[error("active devices must not reuse a signing public key")]
    DuplicateSigningKey,
    #[error("active devices must not reuse an encryption public key")]
    DuplicateEncryptionKey,
    #[error("active devices must not reuse an Iroh EndpointId")]
    DuplicateIrohEndpointId,
    #[error("transport binding account/device selector does not match its manifest entry")]
    TransportBindingSelectorMismatch,
    #[error("derived manifest id does not match its canonical id body")]
    IdentifierMismatch,
    #[error("canonical manifest id body could not be encoded")]
    IdentifierEncodingFailed,
    #[error("governance proof operations must be strictly sorted and unique by operation id")]
    GovernanceProofNotSortedUnique,
    #[error("governance proof contains an invalid root operation")]
    InvalidGovernanceOperation,
    #[error("manifest checkpoint does not match the proved manifest")]
    CheckpointMismatch,
}

pub fn derive_manifest_id(body: &ManifestIdBodyV1) -> Result<ManifestId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(ManifestId::from_bytes(blake3::derive_key(
        IdentifierDomain::Manifest.as_str(),
        &canonical,
    )))
}

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBodyV1 for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    TransportBindingUnsignedV1,
    "transport-binding-unsigned-v1",
    DEVICE_SYNC_CONTROL_BODY_BYTES,
    TransportBindingUnsignedV1::validate_hint_order
);
canonical_body!(
    TransportBindingV1,
    "transport-binding-v1",
    DEVICE_SYNC_CONTROL_BODY_BYTES,
    |value: &TransportBindingV1| value.unsigned.validate_hint_order()
);
canonical_body!(
    ManifestIdBodyV1,
    "manifest-id-body-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    ManifestIdBodyV1::validate_canonical_order
);
canonical_body!(
    DeviceManifestV1,
    "device-manifest-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestV1::validate_integrity
);
canonical_body!(
    DeviceManifestCheckpointUnsignedV1,
    "device-manifest-checkpoint-unsigned-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpointUnsignedV1::validate_head_order
);
canonical_body!(
    DeviceManifestCheckpointV1,
    "device-manifest-checkpoint-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpointV1::validate_shape
);
canonical_body!(
    ManifestGovernanceProofV1,
    "manifest-governance-proof-v1",
    MANIFEST_PROOF_BYTES,
    ManifestGovernanceProofV1::validate_shape
);

impl WireBodyV1 for TransportBindingV1 {
    const MESSAGE_TYPE: MessageType = MessageType::TransportBinding;
}

impl WireBodyV1 for DeviceManifestV1 {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceManifest;
}
