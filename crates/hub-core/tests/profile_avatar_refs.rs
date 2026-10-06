use hub_core::{
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    domain::{
        OperationCausalParents, ProfileBannerKey, ProfileDisplayName, ProfileSet, ProfileSetExt,
        ProfileSmallAvatar, ProfileText,
    },
    ids::{AccountId, CiphertextBlobHash, DeviceId, ManifestId},
    limits::PROFILE_SMALL_AVATAR_BYTES,
    profile_avatar::ProfileAvatarBlobRef,
    profile_card::{ProfileCardExt, ProfileCardUnsigned},
    wire::{Ed25519PublicKey, WireVersion},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct LegacyProfileSet {
    version: WireVersion,
    revision: u64,
    profile_parents: OperationCausalParents,
    display_name: ProfileDisplayName,
    about: Option<ProfileText>,
    status: Option<ProfileText>,
    small_avatar: Option<ProfileSmallAvatar>,
    banner: Option<ProfileBannerKey>,
    ext: OpaqueExtensions,
}

#[derive(Serialize, Deserialize)]
struct LegacyProfileCardUnsigned {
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
    ext: OpaqueExtensions,
}

fn profile() -> ProfileSet {
    ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        small_avatar: None,
        banner: None,
        ext: ProfileSetExt::default(),
    }
}

#[test]
fn legacy_profile_bytes_stay_exact_and_optional_avatar_ref_roundtrips_for_old_readers() {
    let legacy = [1, 1, 0, 3, b'A', b'd', b'a', 0, 0, 0, 0];
    let decoded = decode_canonical_body::<ProfileSet>(&legacy).unwrap();
    assert_eq!(decoded, profile());
    assert_eq!(encode_canonical_body(&decoded).unwrap(), legacy);

    let mut referenced = profile();
    referenced.ext.small_avatar_ref = ProfileAvatarBlobRef::of(&[9; 400]);
    // An unknown even field must survive alongside the newly understood photo reference.
    let opaque: OpaqueExtensions = postcard::from_bytes(&[3, 6, 1, 9]).unwrap();
    referenced.ext.unknown = opaque.unknown;
    let encoded = encode_canonical_body(&referenced).unwrap();
    let old_reader: LegacyProfileSet = postcard::from_bytes(&encoded).unwrap();
    assert!(old_reader.small_avatar.is_none());
    assert_eq!(
        old_reader
            .ext
            .unknown
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>(),
        vec![2, 6]
    );
    assert_eq!(postcard::to_allocvec(&old_reader).unwrap(), encoded);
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
            hash: CiphertextBlobHash::from_bytes([0; 32]),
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
fn old_card_reader_preserves_optional_photo_reference_without_inline_photo() {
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
        small_avatar: None,
        issued_at_ms: 1,
        ext: ProfileCardExt {
            small_avatar_ref: Some(reference),
            ..ProfileCardExt::default()
        },
    };
    let encoded = encode_canonical_body(&card).unwrap();
    let old_reader: LegacyProfileCardUnsigned = postcard::from_bytes(&encoded).unwrap();
    assert!(old_reader.small_avatar.is_none());
    assert_eq!(
        old_reader
            .ext
            .unknown
            .iter()
            .map(|(field, _)| field)
            .collect::<Vec<_>>(),
        vec![4]
    );
    assert_eq!(postcard::to_allocvec(&old_reader).unwrap(), encoded);
    assert_eq!(
        decode_canonical_body::<ProfileCardUnsigned>(&encoded).unwrap(),
        card
    );
}
