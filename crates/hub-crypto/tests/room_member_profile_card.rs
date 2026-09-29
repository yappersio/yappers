use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId, ManifestId, RoomId},
    manifest::{ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody},
    room_member_profile_card::RoomMemberProfileCard,
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, verify_room_member_profile_card,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/room-member-profile-card-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

struct FixedEntropy(u8);

impl EntropySource for FixedEntropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        Ok(())
    }
}

/// The manifest the vector cards name, as the receiver's accepted authority
/// holds it: id 0x04 x32, generation 2, device 0x05 x32 generation 1 active.
fn named_manifest(author: &DeviceKeyBundle) -> DeviceManifest {
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: ManifestId::from_bytes([4; 32]),
        id_body: ManifestIdBody {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([3; 32]),
            generation: 2,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
                device_id: author.device_id(),
                device_generation: author.generation(),
                signing_public_key: author.signing_key().public_key(),
                encryption_public_key: author.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([7; 32]),
            }])
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([8; 32]),
        },
    }
}

#[test]
fn room_member_profile_card_matches_independent_vectors() {
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());
    // Device 0x05 x32 generation 1, whose signing seed is 0x05 x32 too.
    let author = DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap();
    assert_eq!(author.signing_key().public_key(), public_key);
    let manifest = named_manifest(&author);

    for name in ["card", "renamed", "avatar"] {
        let signed_bytes = vector(&format!("{name}.signed"));
        let card: RoomMemberProfileCard = decode_canonical_body(&signed_bytes).unwrap();
        verify_room_member_profile_card(&card, &manifest).unwrap();

        // Ed25519 is deterministic: the device signs exactly the vector.
        let resigned = author
            .sign_room_member_profile_card(card.unsigned.clone())
            .unwrap();
        assert_eq!(
            encode_canonical_body(&resigned).unwrap(),
            signed_bytes,
            "{name}"
        );

        // The same card replayed into another Space does not verify.
        let mut replayed = card;
        replayed.unsigned.room_id = RoomId::from_bytes([2; 32]);
        assert!(matches!(
            verify_room_member_profile_card(&replayed, &manifest),
            Err(CryptoError::InvalidSignature)
        ));
    }
}
