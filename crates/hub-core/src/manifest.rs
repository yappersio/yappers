//! Stable device authority, expiring route, and manifest wire bodies.

mod address;
pub use address::{DeviceRouteHintMode, DirectRouteAddress};
mod current;
mod proof;
pub use current::{
    DeviceManifest, MANIFEST_ID_MAX_ENCODING_BYTES, MANIFEST_MAX_ENCODING_BYTES,
    ManifestExtensions, ManifestIdBody, derive_manifest_id,
};
pub use proof::{GovernanceProofOperations, ManifestGovernanceProof};

use crate::codec::canonical_body;

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalWireError, WireBody},
    governance::GovernanceRefs,
    ids::{AccountId, DeviceId, DeviceRouteEnvelopeDigest, IrohEndpointId, ManifestId},
    limits::{
        ACTIVE_DEVICES, DEVICE_MANIFEST_BODY_BYTES, DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
        DEVICE_ROUTE_UNSIGNED_BODY_BYTES, DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES,
        MANIFEST_PROOF_BYTES, RELAY_URL_BYTES, RELAY_URLS,
    },
    message::MessageType,
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};

pub type DirectAddresses =
    BoundedVec<BoundedString<DIRECT_ADDRESS_STRING_BYTES>, ENDPOINT_DIRECT_ADDRESSES>;
pub type RelayUrls = BoundedVec<BoundedString<RELAY_URL_BYTES>, RELAY_URLS>;
pub type DeviceRouteDirectAddresses = BoundedVec<DirectRouteAddress, ENDPOINT_DIRECT_ADDRESSES>;
pub type ActiveDevices = BoundedVec<ActiveDeviceEntry, ACTIVE_DEVICES>;
pub type ManifestProofBytes = BoundedBytes<MANIFEST_PROOF_BYTES>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRouteUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub route_generation: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub hint_mode: DeviceRouteHintMode,
    pub direct_addresses: DeviceRouteDirectAddresses,
    pub relay_urls: RelayUrls,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRouteEnvelope {
    pub version: WireVersion,
    pub unsigned: DeviceRouteUnsigned,
    pub device_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveDeviceEntry {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub iroh_endpoint_id: IrohEndpointId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpointUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub governance_heads: GovernanceRefs,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpoint {
    pub version: WireVersion,
    pub unsigned: DeviceManifestCheckpointUnsigned,
    pub root_signature: Ed25519Signature,
}

impl DeviceRouteUnsigned {
    pub fn validate_shape(&self) -> Result<(), DeviceRouteShapeError> {
        crate::validation::validate_device_selector(
            self.account_id,
            self.device_id,
            self.device_generation,
        )
        .map_err(|issue| match issue {
            crate::validation::DeviceSelectorIssue::AccountId => {
                DeviceRouteShapeError::ZeroAccountId
            }
            crate::validation::DeviceSelectorIssue::DeviceId => DeviceRouteShapeError::ZeroDeviceId,
            crate::validation::DeviceSelectorIssue::DeviceGeneration => {
                DeviceRouteShapeError::ZeroDeviceGeneration
            }
        })?;
        if self.route_generation == 0 {
            return Err(DeviceRouteShapeError::ZeroRouteGeneration);
        }
        if self.issued_at_ms == 0
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms > 600_000
        {
            return Err(DeviceRouteShapeError::InvalidLifetime);
        }
        if self
            .direct_addresses
            .as_slice()
            .iter()
            .any(|address| address.port() == 0)
        {
            return Err(DeviceRouteShapeError::ZeroDirectAddressPort);
        }
        if !self
            .direct_addresses
            .as_slice()
            .windows(2)
            .all(|pair| pair[0] < pair[1])
        {
            return Err(DeviceRouteShapeError::DirectAddressesNotSortedUnique);
        }
        if !self
            .relay_urls
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
        {
            return Err(DeviceRouteShapeError::RelayUrlsNotSortedUnique);
        }
        for relay in self.relay_urls.as_slice() {
            let parsed = url::Url::parse(relay.as_str())
                .map_err(|_| DeviceRouteShapeError::InvalidRelayUrl)?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || parsed.fragment().is_some()
                || parsed.as_str() != relay.as_str()
            {
                return Err(DeviceRouteShapeError::InvalidRelayUrl);
            }
        }
        let expected = match (self.direct_addresses.is_empty(), self.relay_urls.is_empty()) {
            (true, true) => DeviceRouteHintMode::ENDPOINT_ONLY,
            (false, true) => DeviceRouteHintMode::DIRECT_ONLY,
            (true, false) => DeviceRouteHintMode::RELAY_ONLY,
            (false, false) => DeviceRouteHintMode::DIRECT_AND_RELAY,
        };
        if self.hint_mode != expected {
            return Err(DeviceRouteShapeError::HintModeMismatch);
        }
        Ok(())
    }
}

impl DeviceRouteEnvelope {
    pub fn validate_shape(&self) -> Result<(), DeviceRouteShapeError> {
        self.unsigned.validate_shape()?;
        if self.device_signature.as_ref().iter().all(|byte| *byte == 0) {
            return Err(DeviceRouteShapeError::ZeroDeviceSignature);
        }
        Ok(())
    }
}

impl DeviceManifestCheckpointUnsigned {
    pub fn validate_head_order(&self) -> Result<(), ManifestShapeError> {
        if self.account_id.as_ref().iter().all(|byte| *byte == 0) {
            return Err(ManifestShapeError::ZeroAccountId);
        }
        if self.manifest_id.as_ref().iter().all(|byte| *byte == 0) {
            return Err(ManifestShapeError::ZeroManifestId);
        }
        if self.manifest_generation == 0 {
            return Err(ManifestShapeError::ZeroManifestGeneration);
        }
        if self
            .governance_heads
            .as_slice()
            .iter()
            .any(|head| head.as_ref().iter().all(|byte| *byte == 0))
        {
            return Err(ManifestShapeError::ZeroGovernanceHead);
        }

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

impl DeviceManifestCheckpoint {
    pub fn validate_shape(&self) -> Result<(), ManifestShapeError> {
        self.unsigned.validate_head_order()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestShapeError {
    #[error("account id must not be all zero")]
    ZeroAccountId,
    #[error("manifest generation must be at least one")]
    ZeroManifestGeneration,
    #[error("manifest id must not be all zero")]
    ZeroManifestId,
    #[error("governance head must not be all zero")]
    ZeroGovernanceHead,
    #[error("device id must not be all zero")]
    ZeroDeviceId,
    #[error("device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("signing public key must not be all zero")]
    ZeroSigningPublicKey,
    #[error("encryption public key must not be all zero")]
    ZeroEncryptionPublicKey,
    #[error("Iroh EndpointId must not be all zero")]
    ZeroIrohEndpointId,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeviceRouteShapeError {
    #[error("account id must not be all zero")]
    ZeroAccountId,
    #[error("device id must not be all zero")]
    ZeroDeviceId,
    #[error("device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("device signature must not be all zero")]
    ZeroDeviceSignature,
    #[error("route generation must be at least one")]
    ZeroRouteGeneration,
    #[error("route lifetime must be nonzero and at most ten minutes")]
    InvalidLifetime,
    #[error("direct route address port must be nonzero")]
    ZeroDirectAddressPort,
    #[error("direct route addresses must be strictly sorted and unique")]
    DirectAddressesNotSortedUnique,
    #[error("relay URLs must be strictly sorted and unique")]
    RelayUrlsNotSortedUnique,
    #[error("relay URL must be canonical absolute HTTP(S) without credentials or fragment")]
    InvalidRelayUrl,
    #[error("route hint mode does not match supplied direct and relay hints")]
    HintModeMismatch,
}

pub fn derive_device_route_envelope_digest(
    envelope: &DeviceRouteEnvelope,
) -> Result<DeviceRouteEnvelopeDigest, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(envelope)?;
    Ok(DeviceRouteEnvelopeDigest::from_bytes(blake3::derive_key(
        "hub.device-route-envelope-digest.v1",
        &canonical,
    )))
}

canonical_body!(
    DeviceRouteUnsigned,
    "device-route-unsigned-v1",
    DEVICE_ROUTE_UNSIGNED_BODY_BYTES,
    DeviceRouteUnsigned::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    DeviceRouteEnvelope,
    "device-route-envelope-v1",
    DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
    DeviceRouteEnvelope::validate_shape;
    nested = |value: &DeviceRouteEnvelope| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    DeviceManifestCheckpointUnsigned,
    "device-manifest-checkpoint-unsigned-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpointUnsigned::validate_head_order;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    DeviceManifestCheckpoint,
    "device-manifest-checkpoint-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpoint::validate_shape;
    nested = |value: &DeviceManifestCheckpoint| crate::codec::validate_nested_body(&value.unsigned)
);

impl WireBody for DeviceRouteEnvelope {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceRoute;
}
