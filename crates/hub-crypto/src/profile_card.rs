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
        codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
        domain::{ProfileBannerKey, ProfileDisplayName, ProfileText},
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, MailboxInboxId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        profile_card::{ProfileCardExt, ProfileCardUnsigned},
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

    fn fixture() -> (DeviceKeyBundle, DeviceManifest, ProfileCardUnsigned) {
        let account_id = AccountId::from_bytes([7; 32]);
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
        let manifest = build_manifest(account_id, &device);
        let unsigned = ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            profile_revision: 3,
            display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
            about: Some(ProfileText::new("notes".to_owned()).unwrap()),
            status: None,
            small_avatar: None,
            issued_at_ms: 50,
            ext: ProfileCardExt::default(),
        };
        (device, manifest, unsigned)
    }

    fn banner(key: &str) -> Option<ProfileBannerKey> {
        Some(ProfileBannerKey::new(key.to_owned()).unwrap())
    }

    #[test]
    fn profile_card_requires_matching_active_manifest_signer() {
        let (device, manifest, unsigned) = fixture();
        let account_id = unsigned.account_id;
        let card = device.sign_profile_card(unsigned).unwrap();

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

    /// A card naming a banner signs it, round-trips, verifies, and no other
    /// banner, nor none, verifies under its signature.
    #[test]
    fn a_banner_card_signs_verifies_and_binds_its_banner() {
        let (device, manifest, mut unsigned) = fixture();
        unsigned.ext.banner = banner("region-anatolia");
        let card = device.sign_profile_card(unsigned).unwrap();
        let bytes = encode_canonical_body(&card).unwrap();
        let decoded = decode_canonical_body::<ProfileCard>(&bytes).unwrap();
        assert_eq!(decoded, card);
        verify_profile_card(&decoded, &manifest).unwrap();
        for other in [None, banner("region-europe"), banner("no-such-backdrop")] {
            let mut tampered = card.clone();
            tampered.unsigned.ext.banner = other;
            assert!(matches!(
                verify_profile_card(&tampered, &manifest),
                Err(CryptoError::InvalidSignature)
            ));
        }
    }

    /// A card without a banner ends without an extension region, and the empty
    /// region written out is no card. The banner is the region's field 2, at
    /// the card's end.
    #[test]
    fn a_card_without_a_banner_ends_without_a_region() {
        let (device, manifest, mut unsigned) = fixture();
        let plain = device.sign_profile_card(unsigned.clone()).unwrap();
        let bytes = encode_canonical_body(&plain).unwrap();
        // The card ends with the unsigned card's last core field, `issued_at_ms` (50).
        assert_eq!(bytes.last(), Some(&50));
        let decoded = decode_canonical_body::<ProfileCard>(&bytes).unwrap();
        assert_eq!(decoded, plain);
        verify_profile_card(&decoded, &manifest).unwrap();
        let mut explicit = bytes.clone();
        explicit.push(0);
        assert!(matches!(
            decode_canonical_body::<ProfileCard>(&explicit),
            Err(CanonicalWireError::NonCanonical)
        ));

        unsigned.ext.banner = banner("dawn");
        let card = device.sign_profile_card(unsigned).unwrap();
        let bytes = encode_canonical_body(&card).unwrap();
        // Region length 7, field 2, value length 5: the string "dawn".
        assert!(bytes.ends_with(&[7, 2, 5, 4, b'd', b'a', b'w', b'n']));
    }

    fn build_manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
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
                iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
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
