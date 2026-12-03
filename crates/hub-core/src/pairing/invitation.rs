//! The existing device's invitation code body (`hubjoin:`): session id and secret fixed by
//! the approver, so a device without a camera can start a pairing.

use serde::{Deserialize, Serialize};

use super::{
    PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    PairingShapeError, validate_routes,
};
use crate::{
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, OpaqueExtensions, private},
    ids::{IrohEndpointId, PairingSessionId},
    limits::{
        PAIRING_INVITATION_ACCEPTED_BYTES, PAIRING_INVITATION_BYTES, PAIRING_INVITATION_OFFER_BYTES,
    },
    wire::{PairingMode, PairingOfferDigest, WireVersion},
};

/// One invitation code, held in memory by the existing device and shown as `hubjoin:` text.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInvitation {
    pub version: WireVersion,
    pub mode: PairingMode,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub approver_endpoint_id: IrohEndpointId,
    pub direct_addresses: PairingDirectAddresses,
    pub relay_urls: PairingRelayUrls,
    pub session_secret: PairingSessionSecret,
    pub ext: OpaqueExtensions,
}

impl PairingInvitation {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if self.mode != PairingMode::INVITATION {
            return Err(PairingShapeError::UnknownMode(self.mode.code()));
        }
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if self.expires_at_ms == 0 {
            return Err(PairingShapeError::ZeroExpiry);
        }
        if all_zero(self.approver_endpoint_id.as_bytes()) {
            return Err(PairingShapeError::ZeroEndpointId);
        }
        if all_zero(self.session_secret.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionSecret);
        }
        validate_routes(&self.direct_addresses, &self.relay_urls)
    }
}

impl std::fmt::Debug for PairingInvitation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingInvitation")
            .field("mode", &self.mode)
            .field("direct_address_count", &self.direct_addresses.len())
            .field("relay_url_count", &self.relay_urls.len())
            .field("session_secret", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl private::Sealed for PairingInvitation {}

impl CanonicalBody for PairingInvitation {
    const BODY_NAME: &'static str = "pairing-invitation-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PAIRING_INVITATION_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|error| error.into_canonical("invalid pairing invitation"))
    }
}

/// X0's public offer on the joiner-to-approver connection. Carries no secret.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInvitationOffer {
    pub version: WireVersion,
    pub offer: PairingSessionOffer,
    pub ext: OpaqueExtensions,
}

/// X0's acknowledgement: the session id and an application digest of the offer as received.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInvitationAccepted {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub offer_digest: PairingOfferDigest,
    pub ext: OpaqueExtensions,
}

impl PairingInvitationOffer {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if self.offer.mode != PairingMode::INVITATION {
            return Err(PairingShapeError::UnknownMode(self.offer.mode.code()));
        }
        self.offer.validate_shape()
    }
}

impl PairingInvitationAccepted {
    pub fn for_offer(offer: &PairingSessionOffer) -> Result<Self, CanonicalWireError> {
        Ok(Self {
            version: WireVersion::new(),
            session_id: offer.session_id,
            offer_digest: derive_pairing_offer_digest(offer)?,
            ext: Default::default(),
        })
    }

    pub fn validate_for_offer(&self, offer: &PairingSessionOffer) -> Result<(), PairingShapeError> {
        if self.session_id != offer.session_id
            || !matches!(
                derive_pairing_offer_digest(offer),
                Ok(digest) if digest == self.offer_digest
            )
        {
            return Err(PairingShapeError::InvitationAckMismatch);
        }
        Ok(())
    }
}

/// The application acknowledgement digest of the offer exactly as received.
pub fn derive_pairing_offer_digest(
    offer: &PairingSessionOffer,
) -> Result<PairingOfferDigest, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(offer)?;
    Ok(PairingOfferDigest::from_bytes(blake3::derive_key(
        "hub.pairing-invitation-offer-digest.v1",
        &canonical,
    )))
}

impl std::fmt::Debug for PairingInvitationOffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingInvitationOffer")
            .field("mode", &self.offer.mode)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingInvitationAccepted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingInvitationAccepted")
            .field("session_id", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl private::Sealed for PairingInvitationOffer {}

impl CanonicalBody for PairingInvitationOffer {
    const BODY_NAME: &'static str = "pairing-invitation-offer-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PAIRING_INVITATION_OFFER_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        crate::codec::validate_nested_body(&self.offer)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|error| error.into_canonical("invalid pairing invitation offer"))
    }
}

impl private::Sealed for PairingInvitationAccepted {}

impl CanonicalBody for PairingInvitationAccepted {
    const BODY_NAME: &'static str = "pairing-invitation-accepted-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = PAIRING_INVITATION_ACCEPTED_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.session_id.as_bytes().iter().all(|byte| *byte == 0)
            || self.offer_digest.as_bytes().iter().all(|byte| *byte == 0)
        {
            return Err(CanonicalShapeError::new(
                "invalid pairing invitation accepted",
            ));
        }
        Ok(())
    }
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
