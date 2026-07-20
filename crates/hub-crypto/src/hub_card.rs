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
    signing::{verify_hub_card_signature, verify_transport_binding},
};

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
        if proof.manifest != *resolved_manifest {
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
        || resolved_manifest.id_body.mailbox_inbox_id != unsigned.mailbox_inbox_id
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
    if signer.signing_public_key != unsigned.signer_public_key {
        return Err(CryptoError::SelectorMismatch);
    }

    let baseline = &signer.transport_binding;
    let advertised = &unsigned.transport_binding;
    let baseline_generation = baseline.unsigned.addressing_generation;
    let advertised_generation = advertised.unsigned.addressing_generation;
    if advertised_generation < baseline_generation
        || (advertised_generation == baseline_generation && advertised != baseline)
        || resolved_manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id != unsigned.signer_device_id
                    && entry.transport_binding.unsigned.iroh_endpoint_id
                        == advertised.unsigned.iroh_endpoint_id
            })
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_transport_binding(signer.signing_public_key, advertised)?;
    Ok(signer)
}
