//! The extension region on real wire bodies: unknown ignorable fields kept
//! byte for byte, critical fields reported as unknown, per-body caps. The
//! older/newer reader matrix lives beside the codec (`hub_core::codec`'s unit
//! tests), which alone may declare test bodies.

use hub_core::{
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body,
    },
    direct_message::{DirectMessageDelete, DirectMessageEdit},
    profile_photo::{ProfilePhotoRequest, ProfilePhotoResponse},
    relationship_policy::RelationshipRetired,
    room_scoped_control::RoomChannelUpdatedAction,
};

const TARGET: [u8; 16] = [0x05; 16];

#[test]
fn retirement_preserves_even_fields_and_reports_critical_fields() {
    let body = RelationshipRetired::new(
        hub_core::ids::AccountId::from_bytes([2; 32]),
        [hub_core::ids::RelationshipEventId::from_bytes([7; 32])],
    )
    .unwrap();
    let known = encode_canonical_body(&body).unwrap();
    // The region: its length, then field 1 (one incarnation: count and 32 bytes).
    assert_eq!(known.len(), 33 + 1 + 2 + 33);
    let with_field = |field: u8| {
        let mut bytes = known[..33].to_vec();
        bytes.push(35 + 3);
        bytes.extend(&known[34..]);
        bytes.extend([field, 1, 0xaa]);
        bytes
    };
    let even = with_field(2);
    let decoded = decode_canonical_body::<RelationshipRetired>(&even).unwrap();
    assert_eq!(
        decoded.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), even);
    assert!(matches!(
        decode_canonical_body::<RelationshipRetired>(&with_field(3)),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    // L11: a RETIRE names the incarnations it retires; one without is refused.
    let mut none = body.clone();
    none.ext.incarnations = None;
    assert!(encode_canonical_body(&none).is_err());
    assert_eq!(RelationshipRetired::MAX_BODY_BYTES, 512);
    assert_eq!(
        RelationshipRetired::MAX_EXTENSION_BYTES,
        hub_core::limits::SMALL_EXTENSION_BYTES
    );
}

#[test]
fn retirement_extension_region_keeps_the_small_extension_bound() {
    fn varint(mut value: usize, bytes: &mut Vec<u8>) {
        while value >= 128 {
            bytes.push((value as u8 & 127) | 128);
            value >>= 7;
        }
        bytes.push(value as u8);
    }
    // Field 1 (one incarnation) takes 35 bytes of the region.
    for (length, valid) in [(216, true), (217, false)] {
        let mut region = vec![1, 33, 1];
        region.extend([7; 32]);
        region.push(2);
        varint(length, &mut region);
        region.extend(vec![0xaa; length]);
        let mut bytes = vec![1];
        bytes.extend([2; 32]);
        varint(region.len(), &mut bytes);
        bytes.extend(region);
        let result = decode_canonical_body::<RelationshipRetired>(&bytes);
        if valid {
            let read = result.unwrap();
            assert_eq!(encode_canonical_body(&read).unwrap(), bytes);
        } else {
            assert!(matches!(
                result,
                Err(CanonicalWireError::ExtensionTooLarge { .. })
            ));
        }
    }
}

/// A `DirectMessageDelete` -- version 1 and the 16-byte target -- followed by
/// `tail`.
fn delete(tail: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0x01];
    bytes.extend(TARGET);
    bytes.extend(tail);
    bytes
}

fn photo_vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../../testdata/wire-v1/profile-photo-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn photo_frames_preserve_unknown_ignorable_fields_and_reject_unknown_critical_fields() {
    let bytes = photo_vector("request_unknown_even_body");
    let request: ProfilePhotoRequest = decode_canonical_body(&bytes).unwrap();
    assert_eq!(
        request.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&request).unwrap(), bytes);
    for name in [
        "response_none_unknown_even_body",
        "response_some_unknown_even_body",
    ] {
        let bytes = photo_vector(name);
        let response: ProfilePhotoResponse = decode_canonical_body(&bytes).unwrap();
        assert_eq!(
            response.ext.unknown.iter().collect::<Vec<_>>(),
            vec![(2, [0xaa].as_slice())]
        );
        assert_eq!(encode_canonical_body(&response).unwrap(), bytes);
    }
    let mut request = photo_vector("request_body");
    request.extend([3, 3, 1, 0xaa]);
    assert!(matches!(
        decode_canonical_body::<ProfilePhotoRequest>(&request),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    for name in ["response_none_body", "response_some_body"] {
        let mut bytes = photo_vector(name);
        bytes.extend([3, 3, 1, 0xaa]);
        assert!(matches!(
            decode_canonical_body::<ProfilePhotoResponse>(&bytes),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
        ));
    }
}

#[test]
fn valid_regions_decode_and_re_encode_byte_for_byte() {
    for (name, bytes, unknown) in [
        (
            "an empty region is absent",
            delete(&[]),
            Vec::<(u16, Vec<u8>)>::new(),
        ),
        (
            "one ignorable field",
            delete(&[0x03, 0x02, 0x01, 0xaa]),
            vec![(2_u16, vec![0xaa])],
        ),
        (
            "a unit flag with an empty value",
            delete(&[0x02, 0x04, 0x00]),
            vec![(4_u16, Vec::new())],
        ),
        (
            "two ignorable fields in order",
            delete(&[0x06, 0x02, 0x01, 0xaa, 0x04, 0x01, 0xbb]),
            vec![(2_u16, vec![0xaa]), (4, vec![0xbb])],
        ),
    ] {
        let read = decode_canonical_body::<DirectMessageDelete>(&bytes).unwrap();
        assert_eq!(read.target.as_bytes(), &TARGET, "{name}");
        assert_eq!(
            read.ext
                .unknown
                .iter()
                .map(|(field, value)| (field, value.to_vec()))
                .collect::<Vec<_>>(),
            unknown,
            "{name}"
        );
        assert_eq!(encode_canonical_body(&read).unwrap(), bytes, "{name}");
    }

    // The icon field, then a region: a channel update naming "a", no
    // topic, no icon change, and an ignorable unit flag.
    let bytes = [0x01, 0x01, 0x01, b'a', 0x00, 0x00, 0x02, 0x02, 0x00];
    let read = decode_canonical_body::<RoomChannelUpdatedAction>(&bytes).unwrap();
    assert_eq!(read.icon, None);
    assert_eq!(read.ext.unknown.len(), 1);
    assert_eq!(encode_canonical_body(&read).unwrap(), bytes);
}

/// A critical field makes the body unknown even when an ignorable field follows it
/// (the codec's own tests cover a critical field alone and after an ignorable one).
#[test]
fn a_critical_field_before_an_ignorable_one_makes_the_body_unknown() {
    assert!(matches!(
        decode_canonical_body::<DirectMessageDelete>(&delete(&[0x04, 0x03, 0x00, 0x05, 0x00])),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}

/// A DM content body allows 1,024 region bytes. An edit of "x" whose region is
/// one unknown field 4 (field 2 is the edit's known `revision`) is held to it:
/// a 1,019-byte value fills the region to exactly 1,024 bytes (2 length, 1
/// field, 2 value length, 1,019 value) and is read; a 1,020-byte value makes
/// 1,025 region bytes and is refused.
#[test]
fn a_dm_edit_region_is_held_to_its_byte_cap() {
    let edit = |region_len: [u8; 2], value_len: [u8; 2], value: usize| {
        let mut edit = vec![0x01];
        edit.extend(TARGET);
        edit.extend([0x01, b'x']);
        edit.extend(region_len);
        edit.push(0x04);
        edit.extend(value_len);
        edit.extend(std::iter::repeat_n(0xcc, value));
        edit
    };
    let at_cap = edit([0xfe, 0x07], [0xfb, 0x07], 1_019);
    let read = decode_canonical_body::<DirectMessageEdit>(&at_cap).unwrap();
    assert_eq!(read.ext.unknown.len(), 1);
    assert_eq!(encode_canonical_body(&read).unwrap(), at_cap);
    assert!(matches!(
        decode_canonical_body::<DirectMessageEdit>(&edit([0xff, 0x07], [0xfc, 0x07], 1_020)),
        Err(CanonicalWireError::ExtensionTooLarge { bytes: 1_025, .. })
    ));
}
