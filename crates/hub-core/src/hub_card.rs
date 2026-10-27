//! Signed live-route cards without mailbox route or submission-secret fields.
//!
//! Pure canonical checks preserve signer, route and inline-proof bindings. A
//! card remains a device-signed account artifact, never mailbox authorization.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::manifest::{DeviceManifest, ManifestGovernanceProof};
use crate::{
    codec::{CanonicalShapeError, OpaqueExtensions, canonical_body, decode_canonical_body},
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    limits::HUB_CARD_NETWORK_BODY_BYTES,
    manifest::{DeviceRouteEnvelope, ManifestProofBytes},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

use std::fmt;

/// Existing account-route card fields after the five mailbox fields are removed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCardUnsigned {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Account root identity certified by governance.
    pub account_id: AccountId,
    /// Existing account discovery rotation counter.
    pub rotation_epoch: u32,
    /// Device signing this card.
    pub signer_device_id: DeviceId,
    /// Signer's current authority generation.
    pub signer_device_generation: u32,
    /// Signer's account-certified Ed25519 key.
    pub signer_public_key: Ed25519PublicKey,
    /// Account-certified stable device endpoint.
    pub iroh_endpoint_id: IrohEndpointId,
    /// Existing signed live transport hints; relays confer no new trust.
    pub route: Option<DeviceRouteEnvelope>,
    /// Current manifest identifier authenticated by account proofs.
    pub manifest_id: ManifestId,
    /// Manifest generation represented by the card.
    pub manifest_generation: u32,
    /// Existing bounded opaque canonical proof boundary, when carried inline.
    pub inline_manifest_proof: Option<ManifestProofBytes>,
    /// Preserved final E256 signed extension region.
    pub ext: OpaqueExtensions,
}

/// Unchanged house signed envelope; its sole region belongs to the unsigned body.
///
/// The unsigned body is serialized in place, including its empty region marker
/// when nested. Its standalone canonical bytes, including nonempty extensions,
/// are signed under the existing `hub.hub-card.v1` signature domain.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubCard {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Account and live-route fields covered by the device signature.
    pub unsigned: HubCardUnsigned,
    /// Strict Ed25519 signature over the house unsigned-body transcript.
    pub device_signature: Ed25519Signature,
}

impl fmt::Debug for HubCardUnsigned {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HubCardUnsigned")
            .field("account_id", &self.account_id)
            .field("rotation_epoch", &self.rotation_epoch)
            .field("signer_device_id", &self.signer_device_id)
            .field("manifest_id", &self.manifest_id)
            .field("has_inline_proof", &self.inline_manifest_proof.is_some())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for HubCard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HubCard")
            .field("unsigned", &self.unsigned)
            .finish_non_exhaustive()
    }
}

impl HubCard {
    /// Checks current card shape without authenticating its signature or account authority.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()
    }

    /// Checks card selectors and signer keys against the supplied manifest.
    ///
    /// This is a pure consistency check. The caller must separately validate
    /// current account governance, the card signature and any signed live route.
    pub fn validate_manifest_binding(
        &self,
        manifest: &DeviceManifest,
    ) -> Result<(), CanonicalShapeError> {
        self.validate_shape()?;
        manifest
            .validate_integrity()
            .map_err(|_| CanonicalShapeError::new("invalid card manifest"))?;
        let card = &self.unsigned;
        if card.account_id != manifest.id_body.account_id
            || card.manifest_id != manifest.manifest_id
            || card.manifest_generation != manifest.id_body.generation
        {
            return Err(CanonicalShapeError::new("card manifest selector mismatch"));
        }
        let signer = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|device| {
                device.device_id == card.signer_device_id
                    && device.device_generation == card.signer_device_generation
            })
            .ok_or_else(|| CanonicalShapeError::new("card signer is not active"))?;
        if signer.signing_public_key != card.signer_public_key
            || signer.iroh_endpoint_id != card.iroh_endpoint_id
        {
            return Err(CanonicalShapeError::new(
                "card signer differs from manifest",
            ));
        }
        Ok(())
    }
}

impl HubCardUnsigned {
    /// Validates live-route and inline-manifest signer selectors without granting authority.
    ///
    /// Unknown canonical proof fields remain Unknown rather than a malformed card.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        crate::validation::validate_device_selector(
            self.account_id,
            self.signer_device_id,
            self.signer_device_generation,
        )
        .map_err(|_| CanonicalShapeError::new("invalid card account/device selector"))?;
        if self.signer_public_key.as_bytes() == &[0; 32]
            || self.iroh_endpoint_id.as_bytes() == &[0; 32]
            || self.manifest_id.as_bytes() == &[0; 32]
            || self.manifest_generation == 0
        {
            return Err(CanonicalShapeError::new(
                "invalid card signer or manifest identity",
            ));
        }
        if let Some(route) = &self.route {
            route
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid card route"))?;
            if route.unsigned.account_id != self.account_id
                || route.unsigned.device_id != self.signer_device_id
                || route.unsigned.device_generation != self.signer_device_generation
            {
                return Err(CanonicalShapeError::new("card route selector mismatch"));
            }
        }
        if let Some(bytes) = &self.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(bytes.as_slice())
                .map_err(crate::codec::child_error)?;
            let manifest = proof.manifest.decode().map_err(crate::codec::child_error)?;
            if manifest.manifest_id != self.manifest_id
                || manifest.id_body.account_id != self.account_id
                || manifest.id_body.generation != self.manifest_generation
            {
                return Err(CanonicalShapeError::new("card manifest selector mismatch"));
            }
            let signer = manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == self.signer_device_id)
                .ok_or_else(|| CanonicalShapeError::new("card signer is not active"))?;
            if signer.device_generation != self.signer_device_generation
                || signer.signing_public_key != self.signer_public_key
                || signer.iroh_endpoint_id != self.iroh_endpoint_id
            {
                return Err(CanonicalShapeError::new("card signer authority mismatch"));
            }
        }
        Ok(())
    }
}

canonical_body!(HubCardUnsigned, "hub-card-unsigned-v1", HUB_CARD_NETWORK_BODY_BYTES,
HubCardUnsigned::validate_shape => |error| error;
ext = 256;
nested = |value: &HubCardUnsigned| {
    if let Some(route) = &value.route { crate::codec::validate_nested_body(route)?; }
    Ok(())
});

canonical_body!(HubCard, "hub-card-v1", HUB_CARD_NETWORK_BODY_BYTES,
    HubCard::validate_shape => |error| error;
    nested = |value: &HubCard| crate::codec::validate_nested_body(&value.unsigned);
    wire = crate::message::MessageType::HubCard);
