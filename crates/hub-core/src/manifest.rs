//! Stable device authority, expiring route, and manifest wire bodies.

use std::{cmp::Ordering, fmt};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, WireBody, private},
    domains::IdentifierDomain,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{
        AccountId, DeviceId, DeviceRouteEnvelopeDigest, IrohEndpointId, MailboxInboxId, ManifestId,
    },
    limits::{
        ACTIVE_DEVICES, DEVICE_MANIFEST_BODY_BYTES, DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
        DEVICE_ROUTE_UNSIGNED_BODY_BYTES, DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES,
        MANIFEST_PROOF_BYTES, MANIFEST_PROOF_OPERATIONS, RELAY_URL_BYTES, RELAY_URLS,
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
pub type GovernanceProofOperations = BoundedVec<RootGovernanceEnvelope, MANIFEST_PROOF_OPERATIONS>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DeviceRouteHintMode(u8);

impl DeviceRouteHintMode {
    pub const ENDPOINT_ONLY: Self = Self(1);
    pub const DIRECT_ONLY: Self = Self(2);
    pub const RELAY_ONLY: Self = Self(3);
    pub const DIRECT_AND_RELAY: Self = Self(4);

    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::ENDPOINT_ONLY),
            2 => Some(Self::DIRECT_ONLY),
            3 => Some(Self::RELAY_ONLY),
            4 => Some(Self::DIRECT_AND_RELAY),
            _ => None,
        }
    }
}

impl Serialize for DeviceRouteHintMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.code())
    }
}

impl<'de> Deserialize<'de> for DeviceRouteHintMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u8::deserialize(deserializer)?)
            .ok_or_else(|| de::Error::custom("invalid device route hint mode"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DirectRouteAddress {
    Ipv4 { octets: [u8; 4], port: u16 },
    Ipv6 { octets: [u8; 16], port: u16 },
}

impl DirectRouteAddress {
    #[must_use]
    pub const fn family_code(self) -> u8 {
        match self {
            Self::Ipv4 { .. } => 1,
            Self::Ipv6 { .. } => 2,
        }
    }
    #[must_use]
    pub const fn port(self) -> u16 {
        match self {
            Self::Ipv4 { port, .. } | Self::Ipv6 { port, .. } => port,
        }
    }
    fn canonical_cmp(&self, other: &Self) -> Ordering {
        self.family_code()
            .cmp(&other.family_code())
            .then_with(|| match (self, other) {
                (Self::Ipv4 { octets: left, .. }, Self::Ipv4 { octets: right, .. }) => {
                    left.cmp(right)
                }
                (Self::Ipv6 { octets: left, .. }, Self::Ipv6 { octets: right, .. }) => {
                    left.cmp(right)
                }
                _ => Ordering::Equal,
            })
            .then_with(|| self.port().cmp(&other.port()))
    }
}
impl PartialOrd for DirectRouteAddress {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.canonical_cmp(other))
    }
}
impl Ord for DirectRouteAddress {
    fn cmp(&self, other: &Self) -> Ordering {
        self.canonical_cmp(other)
    }
}
impl Serialize for DirectRouteAddress {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut tuple = serializer.serialize_tuple(3)?;
        tuple.serialize_element(&self.family_code())?;
        match self {
            Self::Ipv4 { octets, .. } => tuple.serialize_element(octets)?,
            Self::Ipv6 { octets, .. } => tuple.serialize_element(octets)?,
        }
        tuple.serialize_element(&self.port())?;
        tuple.end()
    }
}
struct DirectRouteAddressVisitor;
impl<'de> Visitor<'de> for DirectRouteAddressVisitor {
    type Value = DirectRouteAddress;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a tagged direct route address")
    }
    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let family = sequence
            .next_element::<u8>()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        match family {
            1 => Ok(DirectRouteAddress::Ipv4 {
                octets: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?,
                port: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
            }),
            2 => Ok(DirectRouteAddress::Ipv6 {
                octets: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?,
                port: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
            }),
            value => Err(de::Error::invalid_value(
                de::Unexpected::Unsigned(u64::from(value)),
                &"direct route address family 1 or 2",
            )),
        }
    }
}
impl<'de> Deserialize<'de> for DirectRouteAddress {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_tuple(3, DirectRouteAddressVisitor)
    }
}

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
pub struct ManifestIdBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub generation: u32,
    pub governance_heads: GovernanceRefs,
    pub active_devices: ActiveDevices,
    pub mailbox_inbox_id: MailboxInboxId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifest {
    pub version: WireVersion,
    pub manifest_id: ManifestId,
    pub id_body: ManifestIdBody,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpointUnsigned {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub manifest_generation: u32,
    pub governance_heads: GovernanceRefs,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifestCheckpoint {
    pub version: WireVersion,
    pub unsigned: DeviceManifestCheckpointUnsigned,
    pub root_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestGovernanceProof {
    pub version: WireVersion,
    pub manifest: DeviceManifest,
    pub governance_operations: GovernanceProofOperations,
    pub checkpoint: Option<DeviceManifestCheckpoint>,
}

impl DeviceRouteUnsigned {
    pub fn validate_shape(&self) -> Result<(), DeviceRouteShapeError> {
        crate::validation::validate_device_selector(
            self.account_id,
            self.device_id,
            self.device_generation,
        )
        .map_err(|issue| match issue {
            crate::validation::DeviceSelectorIssue::ZeroAccountId => {
                DeviceRouteShapeError::ZeroAccountId
            }
            crate::validation::DeviceSelectorIssue::ZeroDeviceId => {
                DeviceRouteShapeError::ZeroDeviceId
            }
            crate::validation::DeviceSelectorIssue::ZeroDeviceGeneration => {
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

impl ManifestIdBody {
    pub fn validate_canonical_order(&self) -> Result<(), ManifestShapeError> {
        if self.account_id.as_ref().iter().all(|byte| *byte == 0) {
            return Err(ManifestShapeError::ZeroAccountId);
        }
        if self.generation == 0 {
            return Err(ManifestShapeError::ZeroManifestGeneration);
        }
        if self.mailbox_inbox_id.as_ref().iter().all(|byte| *byte == 0) {
            return Err(ManifestShapeError::ZeroMailboxInboxId);
        }
        if self
            .governance_heads
            .as_slice()
            .iter()
            .any(|head| head.as_ref().iter().all(|byte| *byte == 0))
        {
            return Err(ManifestShapeError::ZeroGovernanceHead);
        }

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
                if entry.iroh_endpoint_id == other.iroh_endpoint_id {
                    return Err(ManifestShapeError::DuplicateIrohEndpointId);
                }
            }
        }

        for entry in self.active_devices.as_slice() {
            if entry.device_id.as_ref().iter().all(|byte| *byte == 0) {
                return Err(ManifestShapeError::ZeroDeviceId);
            }
            if entry.device_generation == 0 {
                return Err(ManifestShapeError::ZeroDeviceGeneration);
            }
            if entry
                .signing_public_key
                .as_ref()
                .iter()
                .all(|byte| *byte == 0)
            {
                return Err(ManifestShapeError::ZeroSigningPublicKey);
            }
            if entry
                .encryption_public_key
                .as_ref()
                .iter()
                .all(|byte| *byte == 0)
            {
                return Err(ManifestShapeError::ZeroEncryptionPublicKey);
            }
            if entry
                .iroh_endpoint_id
                .as_ref()
                .iter()
                .all(|byte| *byte == 0)
            {
                return Err(ManifestShapeError::ZeroIrohEndpointId);
            }
        }
        Ok(())
    }
}

impl DeviceManifest {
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

impl ManifestGovernanceProof {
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
    #[error("account id must not be all zero")]
    ZeroAccountId,
    #[error("manifest generation must be at least one")]
    ZeroManifestGeneration,
    #[error("manifest id must not be all zero")]
    ZeroManifestId,
    #[error("mailbox inbox id must not be all zero")]
    ZeroMailboxInboxId,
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

pub fn derive_manifest_id(body: &ManifestIdBody) -> Result<ManifestId, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(body)?;
    Ok(ManifestId::from_bytes(blake3::derive_key(
        IdentifierDomain::Manifest.as_str(),
        &canonical,
    )))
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

macro_rules! canonical_body {
    ($type:ty, $name:literal, $max:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
        }
    };
    ($type:ty, $name:literal, $max:expr, $validator:expr) => {
        impl private::Sealed for $type {}

        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self).map_err(|_| CanonicalShapeError::new(concat!("invalid ", $name)))
            }
        }
    };
}

canonical_body!(
    DeviceRouteUnsigned,
    "device-route-unsigned-v1",
    DEVICE_ROUTE_UNSIGNED_BODY_BYTES,
    DeviceRouteUnsigned::validate_shape
);
canonical_body!(
    DeviceRouteEnvelope,
    "device-route-envelope-v1",
    DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
    DeviceRouteEnvelope::validate_shape
);
canonical_body!(
    ManifestIdBody,
    "manifest-id-body-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    ManifestIdBody::validate_canonical_order
);
canonical_body!(
    DeviceManifest,
    "device-manifest-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifest::validate_integrity
);
canonical_body!(
    DeviceManifestCheckpointUnsigned,
    "device-manifest-checkpoint-unsigned-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpointUnsigned::validate_head_order
);
canonical_body!(
    DeviceManifestCheckpoint,
    "device-manifest-checkpoint-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifestCheckpoint::validate_shape
);
canonical_body!(
    ManifestGovernanceProof,
    "manifest-governance-proof-v1",
    MANIFEST_PROOF_BYTES,
    ManifestGovernanceProof::validate_shape
);

impl WireBody for DeviceRouteEnvelope {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceRoute;
}

impl WireBody for DeviceManifest {
    const MESSAGE_TYPE: MessageType = MessageType::DeviceManifest;
}
