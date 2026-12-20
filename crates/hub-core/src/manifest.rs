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
            .iter()
            .all(|address| address.is_unicast())
        {
            return Err(DeviceRouteShapeError::UnroutableDirectAddress);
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
        if !self
            .relay_urls
            .as_slice()
            .iter()
            .all(|relay| route_relay_url_allowed(relay.as_str()))
        {
            return Err(DeviceRouteShapeError::InvalidRelayUrl);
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

/// NW-8: whether a signed device route may name `relay`: a canonical `https` URL with a host
/// and no credentials or fragment. A peer dials what a route names with nobody asking, so a
/// plain-`http` relay is refused on any host; only test builds (`cfg(test)`, the `swarm-hooks`
/// feature) take one on a loopback host, their own local relays.
#[must_use]
pub fn route_relay_url_allowed(relay: &str) -> bool {
    url::Url::parse(relay).is_ok_and(|parsed| {
        (parsed.scheme() == "https" || crate::pairing::loopback_http_allowed(&parsed))
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none()
            && is_canonical_spelling(&parsed, relay)
    })
}

/// Whether `relay` is how a build with any `url` release writes `parsed`. `url` 2.5.9 began to
/// write a path's `^` as `%5E`; signed and stored routes from before that keep the `^`, and
/// refusing them would make the stored row unreadable.
fn is_canonical_spelling(parsed: &url::Url, relay: &str) -> bool {
    let (path, query) = relay.split_at(relay.find('?').unwrap_or(relay.len()));
    parsed.as_str() == relay || parsed.as_str() == format!("{}{query}", path.replace('^', "%5E"))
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
    #[error("direct route address must be a unicast address a peer can dial")]
    UnroutableDirectAddress,
    #[error("relay URLs must be strictly sorted and unique")]
    RelayUrlsNotSortedUnique,
    #[error("relay URL must be canonical absolute HTTPS without credentials or fragment")]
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

#[cfg(test)]
mod route_shape_tests {
    use super::*;

    fn route(direct: Vec<DirectRouteAddress>, relays: &[&str]) -> DeviceRouteUnsigned {
        let direct_addresses = DeviceRouteDirectAddresses::new(direct).unwrap();
        let relay_urls = RelayUrls::new(
            relays
                .iter()
                .map(|relay| BoundedString::new((*relay).to_owned()).unwrap())
                .collect(),
        )
        .unwrap();
        let hint_mode = match (direct_addresses.is_empty(), relay_urls.is_empty()) {
            (true, true) => DeviceRouteHintMode::ENDPOINT_ONLY,
            (false, true) => DeviceRouteHintMode::DIRECT_ONLY,
            (true, false) => DeviceRouteHintMode::RELAY_ONLY,
            (false, false) => DeviceRouteHintMode::DIRECT_AND_RELAY,
        };
        DeviceRouteUnsigned {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 1,
            route_generation: 1,
            issued_at_ms: 1,
            expires_at_ms: 2,
            hint_mode,
            direct_addresses,
            relay_urls,
            ext: Default::default(),
        }
    }

    fn v4(octets: [u8; 4]) -> DirectRouteAddress {
        DirectRouteAddress::Ipv4 { octets, port: 4242 }
    }

    /// Up to 0.0.2 (`url` 2.5.8) a `^` in a relay's path was already canonical; `url` 2.5.9
    /// writes `%5E`. Routes signed either way stay valid, and nothing else about the rule moves.
    #[test]
    fn a_relay_path_keeps_the_caret_it_was_signed_with() {
        for relay in [
            "https://relay.example/a^b",
            "https://relay.example/a%5Eb",
            "https://relay.example/^/%5E?q=^",
        ] {
            assert!(route_relay_url_allowed(relay), "{relay}");
        }
        for relay in [
            "https://relay.example/a^b c",
            "https://relay.example/a^/../b",
            "https://RELAY.example/a^b",
            "https://relay.example/a^b#f",
            "https://relay.example/a%5eb{",
            "https://user^@relay.example/",
        ] {
            assert!(!route_relay_url_allowed(relay), "{relay}");
        }
    }

    /// NW-8: a signed route is a frozen format; a peer's route that names a plain-http relay
    /// on any host, or a direct address nobody can be reached at, is refused at the shape, so
    /// no client hands it to iroh to dial.
    #[test]
    fn a_route_naming_a_plain_http_relay_or_an_unroutable_address_is_refused() {
        assert_eq!(
            route(Vec::new(), &["https://relay.example/"]).validate_shape(),
            Ok(())
        );
        assert_eq!(
            route(vec![v4([192, 168, 1, 1]), v4([203, 0, 113, 7])], &[]).validate_shape(),
            Ok(()),
            "LAN and public direct addresses stay (LAN-direct rule)"
        );
        for relay in ["http://relay.example/", "http://192.168.1.1:8080/"] {
            assert_eq!(
                route(Vec::new(), &[relay]).validate_shape(),
                Err(DeviceRouteShapeError::InvalidRelayUrl),
                "{relay}"
            );
        }
        for address in [
            v4([0, 0, 0, 0]),
            v4([224, 0, 0, 1]),
            v4([255, 255, 255, 255]),
            DirectRouteAddress::Ipv6 {
                octets: [0; 16],
                port: 4242,
            },
            DirectRouteAddress::Ipv6 {
                octets: [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
                port: 4242,
            },
        ] {
            assert_eq!(
                route(vec![address], &[]).validate_shape(),
                Err(DeviceRouteShapeError::UnroutableDirectAddress),
                "{address:?}"
            );
        }
    }
}
