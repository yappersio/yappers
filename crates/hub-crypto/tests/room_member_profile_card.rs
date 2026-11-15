use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    domain::ProfileDisplayName,
    domains::{SignatureDomain, signature_preimage},
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, ManifestId, RoomId},
    manifest::{ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody},
    room_member_profile_card::{
        MemberCardExt, MemberInvite, MemberPhoto, RoomMemberProfileCard,
        RoomMemberProfileCardUnsigned,
    },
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
            ext: Default::default(),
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
        },
    }
}

/// #150: prints the card with its photo and its member invite, to append to
/// `room-member-profile-card-vectors.txt` as the `invite.*` vector.
#[test]
#[ignore = "manual golden fixture regeneration"]
fn print_member_invite_card_vector() {
    let author = DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap();
    let photo = MemberPhoto::of(&vector("avatar_png")).unwrap();
    let card = author
        .sign_room_member_profile_card(RoomMemberProfileCardUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            account_id: AccountId::from_bytes([3; 32]),
            manifest_id: ManifestId::from_bytes([4; 32]),
            manifest_generation: 2,
            signer_device_id: author.device_id(),
            signer_device_generation: author.generation(),
            signer_public_key: author.signing_key().public_key(),
            profile_revision: 10,
            display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
            issued_at_ms: 1_790_000_000_000 + 90_000,
            ext: MemberCardExt {
                photo: Some(photo),
                invite: Some(MemberInvite {
                    sealed_at_ms: 1_790_000_100_000,
                    code: [0x12; 16],
                }),
                ..MemberCardExt::default()
            },
        })
        .unwrap();
    let unsigned = encode_canonical_body(&card.unsigned).unwrap();
    let signature = card.device_signature.as_bytes();
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    println!("invite.unsigned={}", hex(&unsigned));
    println!(
        "invite.preimage={}",
        hex(&signature_preimage(SignatureDomain::RoomMemberProfileCard, &unsigned).unwrap())
    );
    println!("invite.signature={}", hex(signature));
    println!(
        "invite.signed={}",
        hex(&encode_canonical_body(&card).unwrap())
    );
}

#[test]
fn room_member_profile_card_matches_independent_vectors() {
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());
    // Device 0x05 x32 generation 1, whose signing seed is 0x05 x32 too.
    let author = DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap();
    assert_eq!(author.signing_key().public_key(), public_key);
    let manifest = named_manifest(&author);

    for name in ["card", "renamed", "photo"] {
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

/// #150: the device signature covers the member invite; changing the code or
/// its seal time breaks the signature.
#[test]
fn a_signed_member_card_covers_its_invite() {
    let author = DeviceKeyBundle::generate(1, &mut FixedEntropy(5)).unwrap();
    let manifest = named_manifest(&author);
    let signed = author
        .sign_room_member_profile_card(RoomMemberProfileCardUnsigned {
            ext: MemberCardExt {
                invite: Some(MemberInvite {
                    sealed_at_ms: 1_790_000_100_000,
                    code: [0x12; 16],
                }),
                ..MemberCardExt::default()
            },
            ..decode_canonical_body::<RoomMemberProfileCard>(&vector("invite.signed"))
                .unwrap()
                .unsigned
        })
        .unwrap();
    verify_room_member_profile_card(&signed, &manifest).unwrap();
    for changed in [
        MemberInvite {
            code: [0x13; 16],
            ..signed.unsigned.ext.invite.unwrap()
        },
        MemberInvite {
            sealed_at_ms: signed.unsigned.ext.invite.unwrap().sealed_at_ms + 1,
            ..signed.unsigned.ext.invite.unwrap()
        },
    ] {
        let mut forged = signed.clone();
        forged.unsigned.ext.invite = Some(changed);
        assert!(matches!(
            verify_room_member_profile_card(&forged, &manifest),
            Err(CryptoError::InvalidSignature)
        ));
    }
}
