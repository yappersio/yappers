//! Cryptographic verification for device-signed profile projections.

use std::fmt;

use hub_core::{manifest::DeviceManifest, profile_card::ProfileCard};

use crate::{CryptoError, signing::verify_profile_card_signature};

#[derive(Clone)]
pub struct CryptographicallyVerifiedProfileCard {
    card: ProfileCard,
    resolved_manifest: DeviceManifest,
}

impl CryptographicallyVerifiedProfileCard {
    #[must_use]
    pub fn card(&self) -> &ProfileCard {
        &self.card
    }

    #[must_use]
    pub fn resolved_manifest(&self) -> &DeviceManifest {
        &self.resolved_manifest
    }
}

impl fmt::Debug for CryptographicallyVerifiedProfileCard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CryptographicallyVerifiedProfileCard")
            .field("account_id", &self.card.unsigned.account_id)
            .field("manifest_id", &self.card.unsigned.manifest_id)
            .field("profile_revision", &self.card.unsigned.profile_revision)
            .finish_non_exhaustive()
    }
}

pub fn verify_profile_card(
    card: &ProfileCard,
    resolved_manifest: &DeviceManifest,
) -> Result<CryptographicallyVerifiedProfileCard, CryptoError> {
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
    if signer.signing_public_key != unsigned.signer_public_key {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_profile_card_signature(card)?;

    Ok(CryptographicallyVerifiedProfileCard {
        card: card.clone(),
        resolved_manifest: resolved_manifest.clone(),
    })
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domain::ProfileDisplayName,
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, MailboxInboxId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
            RelayUrls, TransportBindingUnsigned, derive_manifest_id,
        },
        profile_card::ProfileCardUnsigned,
        wire::WireVersion,
    };

    use super::*;
    use crate::{DeviceKeyBundle, EntropyError, EntropySource};

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
            for byte in output {
                *byte = self.0;
                self.0 = self.0.wrapping_add(1);
            }
            Ok(())
        }
    }

    #[test]
    fn profile_card_requires_matching_active_manifest_signer() {
        let account_id = AccountId::from_bytes([7; 32]);
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
        let manifest = build_manifest(account_id, &device);
        let card = device
            .sign_profile_card(ProfileCardUnsigned {
                version: WireVersion::new(),
                account_id,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                profile_revision: 3,
                display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
                about: None,
                status: None,
                small_avatar: None,
                issued_at_ms: 50,
            })
            .unwrap();

        assert_eq!(verify_profile_card(&card, &manifest).unwrap().card(), &card);

        let mut tampered = card.clone();
        tampered.unsigned.display_name = ProfileDisplayName::new("Mallory".to_owned()).unwrap();
        assert!(matches!(
            verify_profile_card(&tampered, &manifest),
            Err(CryptoError::InvalidSignature)
        ));

        let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(101)).unwrap();
        let wrong_manifest = build_manifest(account_id, &other);
        assert!(matches!(
            verify_profile_card(&card, &wrong_manifest),
            Err(CryptoError::SelectorMismatch)
        ));
    }

    fn build_manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
        let transport_binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                transport_binding,
            }])
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }
}
