use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domain::{OperationCausalParents, ProfileDisplayName, ProfileSet, ProfileSetExt},
    ids::{AccountId, DeviceId, ManifestId, ProfilePhotoHash},
    limits::PROFILE_SMALL_AVATAR_BYTES,
    profile_avatar::ProfileAvatarBlobRef,
    profile_card::{ProfileCardExt, ProfileCardUnsigned},
    wire::{Ed25519PublicKey, WireVersion},
};
fn profile() -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: ProfileSetExt::default(),
    }
}

#[test]
fn profile_bytes_stay_exact_and_the_avatar_ref_roundtrips_beside_unknown_fields() {
    let exact = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0];
    let decoded = decode_canonical_body::<ProfileSet>(&exact).unwrap();
    assert_eq!(decoded, profile());
    assert_eq!(encode_canonical_body(&decoded).unwrap(), exact);

    let mut referenced = profile();
    referenced.ext.small_avatar_ref = ProfileAvatarBlobRef::of(&[9; 400]);
    // An unknown even field must survive alongside the newly understood photo reference.
    let opaque: OpaqueExtensions = postcard::from_bytes(&[3, 6, 1, 9]).unwrap();
    referenced.ext.unknown = opaque.unknown;
    let encoded = encode_canonical_body(&referenced).unwrap();
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&encoded).unwrap(),
        referenced
    );
}

#[test]
fn avatar_references_reject_zero_hash_empty_and_oversized_photos() {
    let reference = ProfileAvatarBlobRef::of(&[9; 400]).unwrap();
    for invalid in [
        ProfileAvatarBlobRef {
            hash: ProfilePhotoHash::from_bytes([0; 32]),
            ..reference
        },
        ProfileAvatarBlobRef {
            bytes: 0,
            ..reference
        },
        ProfileAvatarBlobRef {
            bytes: PROFILE_SMALL_AVATAR_BYTES as u64 + 1,
            ..reference
        },
    ] {
        let mut body = profile();
        body.ext.small_avatar_ref = Some(invalid);
        assert!(encode_canonical_body(&body).is_err());
    }
    assert!(ProfileAvatarBlobRef::of(&[]).is_none());
    assert!(ProfileAvatarBlobRef::of(&vec![9; PROFILE_SMALL_AVATAR_BYTES + 1]).is_none());
}

#[test]
fn card_photo_reference_roundtrips() {
    let reference = ProfileAvatarBlobRef::of(&[9; 400]).unwrap();
    let card = ProfileCardUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        manifest_id: ManifestId::from_bytes([2; 32]),
        manifest_generation: 1,
        signer_device_id: DeviceId::from_bytes([3; 32]),
        signer_device_generation: 1,
        signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
        profile_revision: 1,
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        issued_at_ms: 1,
        ext: ProfileCardExt {
            small_avatar_ref: Some(reference),
            ..ProfileCardExt::default()
        },
    };
    let encoded = encode_canonical_body(&card).unwrap();
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        card
    );
}
