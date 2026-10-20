#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedVec, channel_object_grant::*, codec::decode_canonical_body, ids::*, wire::*,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/channel-object-grant-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}
fn grant(generation: u32, sequence: u64) -> ChannelObjectKeyGrant {
    ChannelObjectKeyGrant {
        version: WireVersion::new(),
        unsigned: ChannelObjectKeyGrantUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            aad: ChannelObjectKeyGrantAad {
                version: WireVersion::new(),
                object_commitment_digest: ChannelObjectCommitmentDigest::from_bytes([1; 32]),
                origin_publication_operation_id: RoomOperationId::from_bytes([2; 32]),
                reference_publication_operation_id: RoomOperationId::from_bytes([3; 32]),
                grantor_account_id: AccountId::from_bytes([4; 32]),
                grantor_device_id: DeviceId::from_bytes([5; 32]),
                grantor_device_generation: generation,
                grantor_manifest_id: ManifestId::from_bytes([6; 32]),
                target_account_id: AccountId::from_bytes([7; 32]),
                target_device_id: DeviceId::from_bytes([8; 32]),
                target_device_generation: generation,
                target_manifest_id: ManifestId::from_bytes([9; 32]),
                target_encryption_key_id: EncryptionKeyId::from_bytes([10; 32]),
                recipient_access_grant_operation_id: RoomOperationId::from_bytes([11; 32]),
                grant_sequence: sequence,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([12; 32]),
            wrapped_content_key: ContentKeyCiphertext::from_bytes([13; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([14; 64]),
    }
}

#[test]
fn channel_grant_shape_vectors_and_maximum_bounds_are_exact() {
    for (label, g, s) in [("basic", 1, 1), ("maximum", u32::MAX, u64::MAX)] {
        let value = grant(g, s);
        let aad = encode_canonical_body(&value.unsigned.aad).unwrap();
        let unsigned = encode_canonical_body(&value.unsigned).unwrap();
        let signed = encode_canonical_body(&value).unwrap();
        assert_eq!(aad, vector(&format!("{label}.aad")));
        assert_eq!(unsigned, vector(&format!("{label}.unsigned")));
        assert_eq!(signed, vector(&format!("{label}.signed")));
        assert_eq!(
            decode_canonical_body::<ChannelObjectKeyGrantAad>(&aad).unwrap(),
            value.unsigned.aad
        );
        assert_eq!(
            decode_canonical_body::<ChannelObjectKeyGrantUnsigned>(&unsigned).unwrap(),
            value.unsigned
        );
        assert_eq!(
            decode_canonical_body::<ChannelObjectKeyGrant>(&signed).unwrap(),
            value
        );
        if label == "maximum" {
            assert_eq!((aad.len(), unsigned.len(), signed.len()), (373, 454, 520));
        }
    }
}

#[test]
fn channel_grant_rejects_each_zero_selector_generation_and_crypto_placeholder() {
    let original = grant(1, 1);
    macro_rules! zero {
        ($field:ident,$ty:ident) => {{
            let mut value = original.clone();
            value.unsigned.aad.$field = $ty::from_bytes([0; 32]);
            assert!(encode_canonical_body(&value).is_err());
        }};
    }
    zero!(object_commitment_digest, ChannelObjectCommitmentDigest);
    zero!(origin_publication_operation_id, RoomOperationId);
    zero!(reference_publication_operation_id, RoomOperationId);
    zero!(grantor_account_id, AccountId);
    zero!(grantor_device_id, DeviceId);
    zero!(grantor_manifest_id, ManifestId);
    zero!(target_account_id, AccountId);
    zero!(target_device_id, DeviceId);
    zero!(target_manifest_id, ManifestId);
    zero!(target_encryption_key_id, EncryptionKeyId);
    zero!(recipient_access_grant_operation_id, RoomOperationId);
    let mut cases = Vec::new();
    let mut value = original.clone();
    value.unsigned.aad.grantor_device_generation = 0;
    cases.push(value);
    let mut value = original.clone();
    value.unsigned.aad.target_device_generation = 0;
    cases.push(value);
    let mut value = original.clone();
    value.unsigned.aad.grant_sequence = 0;
    cases.push(value);
    let mut value = original.clone();
    value.unsigned.hpke_enc = HpkeEncapsulation::from_bytes([0; 32]);
    cases.push(value);
    let mut value = original.clone();
    value.unsigned.wrapped_content_key = ContentKeyCiphertext::from_bytes([0; 48]);
    cases.push(value);
    let mut value = original;
    value.device_signature = Ed25519Signature::from_bytes([0; 64]);
    cases.push(value);
    for value in cases {
        assert!(encode_canonical_body(&value).is_err());
    }
}

#[test]
fn channel_grant_nested_versions_and_noncanonical_bytes_fail_closed() {
    let canonical = vector("basic.signed");
    for offset in [0, 1, 2] {
        let mut bytes = canonical.clone();
        bytes[offset] = 2;
        assert!(decode_canonical_body::<ChannelObjectKeyGrant>(&bytes).is_err());
    }
    let mut overlong = canonical.clone();
    overlong.splice(0..1, [0x81, 0]);
    assert!(decode_canonical_body::<ChannelObjectKeyGrant>(&overlong).is_err());
    let mut trailing = canonical.clone();
    trailing.push(0);
    assert!(decode_canonical_body::<ChannelObjectKeyGrant>(&trailing).is_err());
    for end in 0..canonical.len() {
        assert!(decode_canonical_body::<ChannelObjectKeyGrant>(&canonical[..end]).is_err());
    }
}

#[test]
fn channel_grant_pages_allow_32_and_reject_33_without_completeness_claim() {
    let value = grant(u32::MAX, u64::MAX);
    let page = ChannelObjectKeyGrantPage {
        ext: Default::default(),
        version: WireVersion::new(),
        grants: BoundedVec::new(vec![value.clone(); 32]).unwrap(),
    };
    let bytes = encode_canonical_body(&page).unwrap();
    assert_eq!(bytes.len(), 2 + 32 * 520);
    assert!(bytes.len() <= CHANNEL_OBJECT_KEY_GRANT_PAGE_BYTES);
    assert_eq!(
        decode_canonical_body::<ChannelObjectKeyGrantPage>(&bytes).unwrap(),
        page
    );
    assert!(BoundedVec::<ChannelObjectKeyGrant, 32>::new(vec![value; 33]).is_err());
    let mut oversized = vec![1, 33];
    for _ in 0..33 {
        oversized.extend(vector("maximum.signed"));
    }
    assert!(decode_canonical_body::<ChannelObjectKeyGrantPage>(&oversized).is_err());
    let mut wrong_nested = bytes;
    wrong_nested[4] = 2;
    assert!(decode_canonical_body::<ChannelObjectKeyGrantPage>(&wrong_nested).is_err());
}
