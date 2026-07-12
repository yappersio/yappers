//! Bounded public pairing-session offer and local QR payload bodies.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    limits::{
        DIRECT_ADDRESS_STRING_BYTES, PAIRING_DIRECT_ADDRESSES, PAIRING_QR_PAYLOAD_BYTES,
        PAIRING_RELAY_URLS, PAIRING_SESSION_OFFER_BYTES, RELAY_URL_BYTES,
    },
    wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
};

pub const PAIRING_SESSION_SECRET_BYTES: usize = 32;

pub type PairingDirectAddresses =
    BoundedVec<BoundedString<DIRECT_ADDRESS_STRING_BYTES>, PAIRING_DIRECT_ADDRESSES>;
pub type PairingRelayUrls = BoundedVec<BoundedString<RELAY_URL_BYTES>, PAIRING_RELAY_URLS>;

#[derive(PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PairingSessionSecret([u8; PAIRING_SESSION_SECRET_BYTES]);

impl PairingSessionSecret {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; PAIRING_SESSION_SECRET_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PAIRING_SESSION_SECRET_BYTES] {
        &self.0
    }
}

impl std::fmt::Debug for PairingSessionSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PairingSessionSecret([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingSessionOffer {
    pub version: WireVersion,
    pub mode: PairingMode,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub initiator_endpoint_id: IrohEndpointId,
    pub initiator_device_id: DeviceId,
    pub proposed_device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub direct_addresses: PairingDirectAddresses,
    pub relay_urls: PairingRelayUrls,
    pub initiator_nonce: PairingNonce,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingQrPayload {
    pub version: WireVersion,
    pub offer: PairingSessionOffer,
    pub session_secret: PairingSessionSecret,
}

impl std::fmt::Debug for PairingSessionOffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingSessionOffer")
            .field("mode", &self.mode)
            .field("direct_address_count", &self.direct_addresses.len())
            .field("relay_url_count", &self.relay_urls.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingQrPayload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingQrPayload")
            .field("mode", &self.offer.mode)
            .field("session_secret", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl PairingSessionOffer {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if self.mode != PairingMode::QR {
            return Err(PairingShapeError::UnsupportedMode);
        }
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if self.expires_at_ms == 0 {
            return Err(PairingShapeError::ZeroExpiry);
        }
        if all_zero(self.initiator_endpoint_id.as_bytes()) {
            return Err(PairingShapeError::ZeroEndpointId);
        }
        if all_zero(self.initiator_device_id.as_bytes()) {
            return Err(PairingShapeError::ZeroDeviceId);
        }
        if self.proposed_device_generation == 0 {
            return Err(PairingShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.signing_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroSigningKey);
        }
        if all_zero(self.encryption_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroEncryptionKey);
        }
        if all_zero(self.initiator_nonce.as_bytes()) {
            return Err(PairingShapeError::ZeroNonce);
        }
        validate_routes(&self.direct_addresses, &self.relay_urls)
    }
}

impl PairingQrPayload {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        self.offer.validate_shape()?;
        if all_zero(self.session_secret.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionSecret);
        }
        Ok(())
    }
}

fn validate_routes(
    direct_addresses: &PairingDirectAddresses,
    relay_urls: &PairingRelayUrls,
) -> Result<(), PairingShapeError> {
    if direct_addresses.is_empty() && relay_urls.is_empty() {
        return Err(PairingShapeError::MissingRoute);
    }
    if direct_addresses.as_slice().iter().any(|value| {
        !value
            .as_str()
            .parse::<SocketAddr>()
            .is_ok_and(|parsed| parsed.to_string() == value.as_str())
    }) || !direct_addresses
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].as_str() < pair[1].as_str())
    {
        return Err(PairingShapeError::InvalidDirectAddresses);
    }
    if relay_urls
        .as_slice()
        .iter()
        .any(|value| !canonical_relay_url(value.as_str()))
        || !relay_urls
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
    {
        return Err(PairingShapeError::InvalidRelayUrls);
    }
    Ok(())
}

fn canonical_relay_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|parsed| {
        parsed.scheme() == "https"
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.path() == "/"
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.as_str() == value
    })
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingShapeError {
    #[error("pairing mode is not enabled")]
    UnsupportedMode,
    #[error("pairing session id must not be zero")]
    ZeroSessionId,
    #[error("pairing expiry must be nonzero")]
    ZeroExpiry,
    #[error("pairing initiator EndpointId must not be zero")]
    ZeroEndpointId,
    #[error("pairing initiator device id must not be zero")]
    ZeroDeviceId,
    #[error("pairing device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("pairing signing key must not be zero")]
    ZeroSigningKey,
    #[error("pairing encryption key must not be zero")]
    ZeroEncryptionKey,
    #[error("pairing nonce must not be zero")]
    ZeroNonce,
    #[error("pairing session secret must not be zero")]
    ZeroSessionSecret,
    #[error("pairing offer must contain at least one route")]
    MissingRoute,
    #[error("pairing direct addresses must be nonempty, sorted, and unique")]
    InvalidDirectAddresses,
    #[error("pairing relay URLs must be nonempty, sorted, and unique")]
    InvalidRelayUrls,
}

impl private::Sealed for PairingSessionOffer {}

impl CanonicalBody for PairingSessionOffer {
    const BODY_NAME: &'static str = "pairing-session-offer-v1";
    const MAX_BODY_BYTES: usize = PAIRING_SESSION_OFFER_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing session offer"))
    }
}

impl private::Sealed for PairingQrPayload {}

impl CanonicalBody for PairingQrPayload {
    const BODY_NAME: &'static str = "pairing-qr-payload-v1";
    const MAX_BODY_BYTES: usize = PAIRING_QR_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing QR payload"))
    }
}
