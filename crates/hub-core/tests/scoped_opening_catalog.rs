use hub_core::{
    bounded::BoundedVec,
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::RoomScopeId,
    room_scoped_session::{
        OpsPushExt, RoomScopedAuthorityRequestNonce, RoomScopedFrame, RoomScopedFrameKind,
        RoomScopedHeadsDigest, RoomScopedObjectBatch, RoomScopedOpeningCatalogPage,
        RoomScopedOpeningEntry, RoomScopedOpsList,
    },
    wire::WireVersion,
};
fn page() -> RoomScopedOpeningCatalogPage {
    RoomScopedOpeningCatalogPage {
        round: RoomScopedAuthorityRequestNonce::from_bytes([1; 32]),
        page: 0,
        last: true,
        entries: BoundedVec::new(vec![RoomScopedOpeningEntry {
            topic: RoomScopeId::from_bytes([2; 32]),
            digest: RoomScopedHeadsDigest::from_bytes([3; 32]),
        }])
        .unwrap(),
    }
}
#[test]
fn opening_catalog_matches_independent_bytes_and_old_ignorable_region_roundtrip() {
    let ext = OpsPushExt {
        opening_catalog: Some(page()),
        ..OpsPushExt::default()
    };
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(Vec::new()).unwrap(),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            ext: ext.clone(),
        },
    };
    // Independent Postcard: version/tag, empty lists, TLV region (101),
    // even field 4 (value 99), nonce/page/end/list and two fixed IDs.
    let mut expected = vec![1, 2, 0, 0, 101, 4, 99];
    expected.extend([1; 32]);
    expected.extend([0, 1, 1]);
    expected.extend([2; 32]);
    expected.extend([3; 32]);
    assert_eq!(encode_canonical_body(&frame).unwrap(), expected);
    let vectors = include_str!("../../../testdata/wire-v1/scoped-opening-catalog-vectors.txt");
    let hex = |key: &str| {
        vectors
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .unwrap()
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(expected, hex("opening_catalog.body="));
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&expected).unwrap(),
        frame
    );
    let region = postcard::to_allocvec(&ext).unwrap();
    let old: OpaqueExtensions = postcard::from_bytes(&region).unwrap();
    assert_eq!(postcard::to_allocvec(&old).unwrap(), region);
    assert_eq!(postcard::from_bytes::<OpsPushExt>(&region).unwrap(), ext);
    let ack = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::OpsPush {
            ops: RoomScopedOpsList::new(Vec::new()).unwrap(),
            objects: RoomScopedObjectBatch::new(Vec::new()).unwrap(),
            ext: OpsPushExt {
                opening_complete: Some(page().round),
                ..OpsPushExt::default()
            },
        },
    };
    let mut ack_bytes = vec![1, 2, 0, 0, 34, 6, 32];
    ack_bytes.extend([1; 32]);
    assert_eq!(ack_bytes, hex("opening_complete.body="));
    assert_eq!(encode_canonical_body(&ack).unwrap(), ack_bytes);
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&ack_bytes).unwrap(),
        ack
    );
    let RoomScopedFrameKind::OpsPush { ext: ack_ext, .. } = ack.kind else {
        unreachable!()
    };
    let ack_region = postcard::to_allocvec(&ack_ext).unwrap();
    assert_eq!(
        postcard::to_allocvec(&postcard::from_bytes::<OpaqueExtensions>(&ack_region).unwrap())
            .unwrap(),
        ack_region
    );
    let mut invalid = page();
    invalid.last = false;
    assert!(invalid.validate_shape().is_err());
    invalid = page();
    invalid.entries = BoundedVec::new(vec![
        invalid.entries.as_slice()[0],
        invalid.entries.as_slice()[0],
    ])
    .unwrap();
    assert!(invalid.validate_shape().is_err());
}
