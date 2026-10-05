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
        codec::{decode_canonical_body, encode_canonical_body},
        domain::{ProfileBannerKey, ProfileDisplayName, ProfileSmallAvatar, ProfileText},
        governance::GovernanceRefs,
        ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        profile_card::ProfileCardUnsigned,
        wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
    };
    use serde::{Deserialize, Serialize};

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
            banner: None,
        };
        (device, manifest, unsigned)
    }

    fn banner(key: &str) -> Option<ProfileBannerKey> {
        Some(ProfileBannerKey::new(key.to_owned()).unwrap())
    }

    /// C25: a profile card's shape as the build before the banner wrote and
    /// read it, and as a minimal client that writes only the core fields
    /// still does.
    #[derive(Serialize, Deserialize)]
    struct LegacyUnsigned {
        version: WireVersion,
        account_id: AccountId,
        manifest_id: ManifestId,
        manifest_generation: u32,
        signer_device_id: DeviceId,
        signer_device_generation: u32,
        signer_public_key: Ed25519PublicKey,
        profile_revision: u64,
        display_name: ProfileDisplayName,
        about: Option<ProfileText>,
        status: Option<ProfileText>,
        small_avatar: Option<ProfileSmallAvatar>,
        issued_at_ms: u64,
    }

    #[derive(Serialize, Deserialize)]
    struct LegacyCard {
        version: WireVersion,
        unsigned: LegacyUnsigned,
        device_signature: Ed25519Signature,
    }

    fn legacy(unsigned: &ProfileCardUnsigned) -> LegacyUnsigned {
        LegacyUnsigned {
            version: unsigned.version,
            account_id: unsigned.account_id,
            manifest_id: unsigned.manifest_id,
            manifest_generation: unsigned.manifest_generation,
            signer_device_id: unsigned.signer_device_id,
            signer_device_generation: unsigned.signer_device_generation,
            signer_public_key: unsigned.signer_public_key,
            profile_revision: unsigned.profile_revision,
            display_name: unsigned.display_name.clone(),
            about: unsigned.about.clone(),
            status: unsigned.status.clone(),
            small_avatar: unsigned.small_avatar.clone(),
            issued_at_ms: unsigned.issued_at_ms,
        }
    }

    /// How the build before the banner decodes a card: every byte, no field
    /// more.
    fn legacy_decode(bytes: &[u8]) -> Result<LegacyCard, postcard::Error> {
        match postcard::take_from_bytes::<LegacyCard>(bytes)? {
            (card, []) => Ok(card),
            _ => Err(postcard::Error::DeserializeBadEncoding),
        }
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

    /// C25: a card naming a banner signs it, round-trips, verifies, and no
    /// other banner, nor none, verifies under its signature.
    #[test]
    fn a_banner_card_signs_verifies_and_binds_its_banner() {
        let (device, manifest, mut unsigned) = fixture();
        unsigned.banner = banner("region-anatolia");
        let card = device.sign_profile_card(unsigned).unwrap();
        let bytes = encode_canonical_body(&card).unwrap();
        let decoded = decode_canonical_body::<ProfileCard>(&bytes).unwrap();
        assert_eq!(decoded, card);
        verify_profile_card(&decoded, &manifest).unwrap();
        for other in [None, banner("region-europe"), banner("no-such-backdrop")] {
            let mut tampered = card.clone();
            tampered.unsigned.banner = other;
            assert!(matches!(
                verify_profile_card(&tampered, &manifest),
                Err(CryptoError::InvalidSignature)
            ));
        }
    }

    /// C25: a card with only the core fields -- stored before the banner, or
    /// written by a minimal client -- decodes with no banner and verifies over
    /// the bytes as signed, which are the ones a full client signs without a
    /// banner.
    #[test]
    fn a_core_only_card_verifies_over_its_bytes_as_signed_and_reads_no_banner() {
        let (device, manifest, unsigned) = fixture();
        let legacy_unsigned = postcard::to_allocvec(&legacy(&unsigned)).unwrap();
        assert_eq!(encode_canonical_body(&unsigned).unwrap(), legacy_unsigned);

        let signed = device.sign_profile_card(unsigned.clone()).unwrap();
        let stored = postcard::to_allocvec(&LegacyCard {
            version: WireVersion::new(),
            unsigned: legacy(&unsigned),
            device_signature: signed.device_signature,
        })
        .unwrap();
        assert_eq!(encode_canonical_body(&signed).unwrap(), stored);
        let decoded = decode_canonical_body::<ProfileCard>(&stored).unwrap();
        assert_eq!(decoded.unsigned.banner, None);
        assert_eq!(decoded, signed);
        verify_profile_card(&decoded, &manifest).unwrap();

        // The empty banner written out before the signature is no card.
        let mut explicit = stored.clone();
        explicit.insert(stored.len() - Ed25519Signature::BYTE_LEN, 0);
        assert!(decode_canonical_body::<ProfileCard>(&explicit).is_err());
    }

    /// C25: a build from before the banner reads a card without one as it
    /// always did, and refuses only a card that names one, as an ordinary
    /// decode error.
    #[test]
    fn an_older_reader_reads_a_core_only_card_and_refuses_only_a_banner_card() {
        let (device, _manifest, mut unsigned) = fixture();
        let core_only = device.sign_profile_card(unsigned.clone()).unwrap();
        let read = legacy_decode(&encode_canonical_body(&core_only).unwrap()).unwrap();
        assert_eq!(read.device_signature, core_only.device_signature);
        assert_eq!(read.unsigned.display_name, core_only.unsigned.display_name);

        unsigned.banner = banner("region-anatolia");
        let banner_card = device.sign_profile_card(unsigned).unwrap();
        assert!(legacy_decode(&encode_canonical_body(&banner_card).unwrap()).is_err());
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
