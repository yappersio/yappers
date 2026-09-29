//! The signer device's signature over a redacted room member profile card
//! (plan slice S47b, ADR 0039): Space members relay each other's cards, so
//! the signature and the exact manifest it names are what let a forwarded
//! card be checked against its author account.

use crate::{CryptoError, provider::SigningSecret};
use hub_core::{
    domains::SignatureDomain,
    manifest::DeviceManifest,
    room_member_profile_card::{RoomMemberProfileCard, RoomMemberProfileCardUnsigned},
    wire::WireVersion,
};

pub(crate) fn sign_room_member_profile_card(
    key: &SigningSecret,
    unsigned: RoomMemberProfileCardUnsigned,
) -> Result<RoomMemberProfileCard, CryptoError> {
    unsigned
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        super::sign_canonical(key, SignatureDomain::RoomMemberProfileCard, &unsigned)?;
    Ok(RoomMemberProfileCard {
        version: WireVersion::new(),
        unsigned,
        device_signature,
    })
}

/// Checks shape, that `manifest` is exactly the manifest the card names --
/// same id, account and generation -- that the signer is one of its active
/// devices under the card's generation and key, and the signature. Whether
/// `manifest` is the author's current accepted one, and the author's
/// membership in the card's Space, are the receiver's separate checks.
pub fn verify_room_member_profile_card(
    card: &RoomMemberProfileCard,
    manifest: &DeviceManifest,
) -> Result<(), CryptoError> {
    card.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let unsigned = &card.unsigned;
    if manifest.manifest_id != unsigned.manifest_id
        || manifest.id_body.account_id != unsigned.account_id
        || manifest.id_body.generation != unsigned.manifest_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let signer = manifest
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
    super::verify_canonical(
        unsigned.signer_public_key,
        SignatureDomain::RoomMemberProfileCard,
        unsigned,
        card.device_signature,
    )
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domain::{ProfileDisplayName, ProfileSmallAvatar},
        domains::SignatureDomain,
        governance::GovernanceRefs,
        ids::{AccountId, IrohEndpointId, MailboxInboxId, RoomId},
        manifest::{
            ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
        },
        room_member_profile_card::RoomMemberProfileCardUnsigned,
        wire::WireVersion,
    };
    use zeroize::Zeroizing;

    use super::verify_room_member_profile_card;
    use crate::{
        CryptoError, DeviceKeyBundle, EntropyError, EntropySource, provider::SigningSecret,
    };

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }

    const ACCOUNT: AccountId = AccountId::from_bytes([0x23; 32]);

    fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(generation, &mut FixedEntropy(seed)).unwrap()
    }

    fn manifest(devices: &[&DeviceKeyBundle], generation: u32) -> DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id: ACCOUNT,
            generation,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(
                devices
                    .iter()
                    .map(|device| ActiveDeviceEntry {
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                        signing_public_key: device.signing_key().public_key(),
                        encryption_public_key: device.encryption_key().public_key(),
                        iroh_endpoint_id: IrohEndpointId::from_bytes(
                            *device.device_id().as_bytes(),
                        ),
                    })
                    .collect(),
            )
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([0x25; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).unwrap(),
            id_body,
        }
    }

    fn card(device: &DeviceKeyBundle, manifest: &DeviceManifest) -> RoomMemberProfileCardUnsigned {
        RoomMemberProfileCardUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x21; 32]),
            account_id: ACCOUNT,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            profile_revision: 4,
            display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
            issued_at_ms: 1_790_000_000_000,
            friend_code: None,
            small_avatar: None,
        }
    }

    /// Test round 1, T9: a 1x1 PNG container, as a small avatar's checks
    /// read it (no pixel and no CRC), its one `IDAT` byte `marker`.
    fn avatar(marker: u8) -> ProfileSmallAvatar {
        let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [
            (b"IHDR", vec![0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]),
            (b"IDAT", vec![marker]),
            (b"IEND", Vec::new()),
        ] {
            encoded.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
            encoded.extend_from_slice(kind);
            encoded.extend_from_slice(&data);
            encoded.extend_from_slice(&[0; 4]);
        }
        ProfileSmallAvatar::new(encoded).unwrap()
    }

    #[test]
    fn room_member_profile_card_binds_its_space_and_presentation() {
        let author = device(5, 1);
        let manifest = manifest(&[&author], 1);
        let signed = author
            .sign_room_member_profile_card(card(&author, &manifest))
            .unwrap();
        verify_room_member_profile_card(&signed, &manifest).unwrap();

        // A card replayed into another Space, a tampered name, revision or
        // photo, or a later issue time no longer verifies.
        let base = signed.unsigned.clone();
        for unsigned in [
            RoomMemberProfileCardUnsigned {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..base.clone()
            },
            RoomMemberProfileCardUnsigned {
                display_name: ProfileDisplayName::new("Mallory".to_owned()).unwrap(),
                ..base.clone()
            },
            RoomMemberProfileCardUnsigned {
                profile_revision: 5,
                ..base.clone()
            },
            RoomMemberProfileCardUnsigned {
                issued_at_ms: base.issued_at_ms + 1,
                ..base.clone()
            },
            RoomMemberProfileCardUnsigned {
                small_avatar: Some(avatar(1)),
                ..base.clone()
            },
        ] {
            let mut changed = signed.clone();
            changed.unsigned = unsigned;
            assert!(matches!(
                verify_room_member_profile_card(&changed, &manifest),
                Err(CryptoError::InvalidSignature)
            ));
        }

        // A card with a photo verifies, and swapping the photo breaks it.
        let pictured = author
            .sign_room_member_profile_card(RoomMemberProfileCardUnsigned {
                small_avatar: Some(avatar(1)),
                ..card(&author, &manifest)
            })
            .unwrap();
        verify_room_member_profile_card(&pictured, &manifest).unwrap();
        let mut swapped = pictured;
        swapped.unsigned.small_avatar = Some(avatar(2));
        assert!(matches!(
            verify_room_member_profile_card(&swapped, &manifest),
            Err(CryptoError::InvalidSignature)
        ));

        // Another device's signature over its own card does not carry over.
        let mut forged = signed.clone();
        forged.device_signature = device(6, 1)
            .sign_room_member_profile_card(card(&device(6, 1), &manifest))
            .unwrap()
            .device_signature;
        assert!(matches!(
            verify_room_member_profile_card(&forged, &manifest),
            Err(CryptoError::InvalidSignature)
        ));
    }

    #[test]
    fn room_member_profile_card_requires_its_exact_manifest_and_active_signer() {
        let author = device(5, 1);
        let other = device(6, 1);
        let current = manifest(&[&author], 1);
        let signed = author
            .sign_room_member_profile_card(card(&author, &current))
            .unwrap();

        // Another manifest of the account -- a later generation, or one
        // without the signer -- is not the one the card names.
        let later = manifest(&[&author, &other], 2);
        let without_signer = manifest(&[&other], 1);
        for wrong in [&later, &without_signer] {
            assert!(matches!(
                verify_room_member_profile_card(&signed, wrong),
                Err(CryptoError::SelectorMismatch)
            ));
        }

        // A card naming a manifest in which its signer is not active under
        // the signed generation, or under another key.
        let rotated = device(5, 2);
        let rotated_manifest = manifest(&[&rotated], 1);
        let stale_generation = author
            .sign_room_member_profile_card(card(&author, &rotated_manifest))
            .unwrap();
        assert!(matches!(
            verify_room_member_profile_card(&stale_generation, &rotated_manifest),
            Err(CryptoError::SelectorMismatch)
        ));
        let other_key = super::sign_room_member_profile_card(
            &SigningSecret::from_seed(Zeroizing::new([6; 32])),
            RoomMemberProfileCardUnsigned {
                signer_public_key: other.signing_key().public_key(),
                ..card(&author, &current)
            },
        )
        .unwrap();
        assert!(matches!(
            verify_room_member_profile_card(&other_key, &current),
            Err(CryptoError::SelectorMismatch)
        ));

        // No other device signs as the author.
        assert!(matches!(
            other.sign_room_member_profile_card(card(&author, &current)),
            Err(CryptoError::SigningIdentityMismatch)
        ));
    }

    #[test]
    fn room_member_profile_card_signature_is_under_its_own_domain() {
        // `device(5, 1)` draws its signing seed from the same fixed entropy.
        let author = device(5, 1);
        let key = SigningSecret::from_seed(Zeroizing::new([5; 32]));
        let manifest = manifest(&[&author], 1);
        let mut signed = author
            .sign_room_member_profile_card(card(&author, &manifest))
            .unwrap();
        for (domain, verifies) in [
            (SignatureDomain::ProfileCard, false),
            (SignatureDomain::PresenceState, false),
            (SignatureDomain::RoomMemberProfileCard, true),
        ] {
            signed.device_signature =
                super::super::sign_canonical(&key, domain, &signed.unsigned).unwrap();
            assert_eq!(
                verify_room_member_profile_card(&signed, &manifest).is_ok(),
                verifies,
                "{domain:?}"
            );
        }
    }
}
