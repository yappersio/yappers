//! Cryptographic verification for signed account route cards.

use std::fmt;

use hub_core::{
    codec::decode_canonical_body,
    hub_card::HubCard,
    manifest::{ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof},
};

use crate::{
    CryptoError,
    governance::verify_manifest_governance_proof,
    signing::{verify_device_route_signature, verify_hub_card_signature},
};

impl crate::DeviceKeyBundle {
    /// Keeps the signed live route within the direct invitation budget. Larger inline
    /// proofs use the existing public governance bootstrap; route hints stay exact.
    pub fn encode_direct_friend_card(
        &self,
        card: &HubCard,
    ) -> Result<hub_core::bounded::BoundedBytes<2048>, CryptoError> {
        let mut bytes =
            hub_core::codec::encode_canonical_body(card).map_err(crate::canonical::error)?;
        if bytes.len() > 2048 {
            let compact = self.sign_hub_card(hub_core::hub_card::HubCardUnsigned {
                inline_manifest_proof: None,
                ..card.unsigned.clone()
            })?;
            bytes = hub_core::codec::encode_canonical_body(&compact)
                .map_err(crate::canonical::error)?;
        }
        hub_core::bounded::BoundedBytes::new(bytes).map_err(|_| CryptoError::InvalidProtocolBody)
    }
}

#[derive(Clone)]
pub struct CryptographicallyVerifiedHubCard {
    card: HubCard,
    resolved_manifest: DeviceManifest,
}

impl CryptographicallyVerifiedHubCard {
    #[must_use]
    pub fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub fn resolved_manifest(&self) -> &DeviceManifest {
        &self.resolved_manifest
    }

    #[must_use]
    pub fn into_parts(self) -> (HubCard, DeviceManifest) {
        (self.card, self.resolved_manifest)
    }
}

impl fmt::Debug for CryptographicallyVerifiedHubCard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedHubCard")
            .field("account_id", &self.card.unsigned.account_id)
            .field("manifest_id", &self.card.unsigned.manifest_id)
            .field("signer_device_id", &self.card.unsigned.signer_device_id)
            .field("rotation_epoch", &self.card.unsigned.rotation_epoch)
            .finish_non_exhaustive()
    }
}

pub fn verify_hub_card(
    card: &HubCard,
    resolved_manifest: &DeviceManifest,
) -> Result<CryptographicallyVerifiedHubCard, CryptoError> {
    validate_hub_card_manifest_binding(card, resolved_manifest)?;
    let unsigned = &card.unsigned;
    if let Some(proof_bytes) = &unsigned.inline_manifest_proof {
        let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
            .map_err(|_| CryptoError::InvalidProtocolBody)?;
        verify_manifest_governance_proof(&proof)?;
        if proof
            .manifest
            .decode()
            .map_err(|_| CryptoError::InvalidProtocolBody)?
            != *resolved_manifest
        {
            return Err(CryptoError::SelectorMismatch);
        }
    }
    verify_hub_card_signature(card)?;

    Ok(CryptographicallyVerifiedHubCard {
        card: card.clone(),
        resolved_manifest: resolved_manifest.clone(),
    })
}

pub(crate) fn validate_hub_card_manifest_binding<'a>(
    card: &HubCard,
    resolved_manifest: &'a DeviceManifest,
) -> Result<&'a ActiveDeviceEntry, CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    resolved_manifest
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;

    let unsigned = &card.unsigned;
    if resolved_manifest.manifest_id != unsigned.manifest_id
        || resolved_manifest.id_body.account_id != unsigned.account_id
        || resolved_manifest.id_body.generation != unsigned.manifest_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let signer = resolved_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.signer_device_id
                && entry.device_generation == unsigned.signer_device_generation
        })
        .ok_or(CryptoError::SelectorMismatch)?;
    if signer.signing_public_key != unsigned.signer_public_key
        || signer.iroh_endpoint_id != unsigned.iroh_endpoint_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    if let Some(route) = &unsigned.route {
        verify_device_route_signature(signer.signing_public_key, route)?;
    }
    Ok(signer)
}
