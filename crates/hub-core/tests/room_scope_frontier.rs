#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, decode_canonical_body},
    ids::{RoomOperationId, RoomScopeId},
    limits::{
        ROOM_SCOPE_FRONTIER_HEADS, ROOM_SCOPE_FRONTIER_MANIFEST_BYTES,
        ROOM_SCOPE_FRONTIER_PAGE_BYTES,
    },
    room_scope_frontier::*,
};

fn scope() -> RoomScopeId {
    RoomScopeId::from_bytes([1; 32])
}

fn heads(count: usize) -> Vec<RoomOperationId> {
    (1..=count)
        .map(|index| {
            let mut bytes = [0; 32];
            bytes[28..].copy_from_slice(&(index as u32).to_be_bytes());
            RoomOperationId::from_bytes(bytes)
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn frontier_bytes_and_hashes_match_separately_assembled_vectors() {
    // Preimages assembled independently; hashes checked with blake3-py 1.0.9.
    let (manifest, pages) = build_room_scope_frontier(
        scope(),
        &[
            RoomOperationId::from_bytes([2; 32]),
            RoomOperationId::from_bytes([3; 32]),
        ],
    )
    .unwrap();
    let page_bytes = encode_canonical_body(&pages[0]).unwrap();
    assert_eq!(
        hex(&page_bytes),
        "01010101010101010101010101010101010101010101010101010101010101010102000202020202020202020202020202020202020202020202020202020202020202020303030303030303030303030303030303030303030303030303030303030303"
    );
    assert_eq!(
        hex(&derive_room_scope_frontier_page_hash(&pages[0]).unwrap()),
        "27eba8dfd4bb142cd3b94e2652d7da298f7d363c866df33ee110b0c0a99f6ec4"
    );
    let manifest_bytes = encode_canonical_body(&manifest).unwrap();
    assert_eq!(
        hex(&manifest_bytes),
        "010101010101010101010101010101010101010101010101010101010101010101020127eba8dfd4bb142cd3b94e2652d7da298f7d363c866df33ee110b0c0a99f6ec4"
    );
    assert_eq!(
        hex(&derive_room_scope_frontier_commitment(&manifest).unwrap()),
        "b2930be5616e978e9d06025459b4b108fc08ba09bb96792d7268266d4a4522ab"
    );
    assert_eq!(
        decode_canonical_body::<RoomScopeFrontierPage>(&page_bytes).unwrap(),
        pages[0]
    );
    assert_eq!(
        decode_canonical_body::<RoomScopeFrontierManifest>(&manifest_bytes).unwrap(),
        manifest
    );
    let (empty, empty_pages) = build_room_scope_frontier(scope(), &[]).unwrap();
    assert!(empty_pages.is_empty());
    assert_eq!(
        hex(&encode_canonical_body(&empty).unwrap()),
        "0101010101010101010101010101010101010101010101010101010101010101010000"
    );
    assert_eq!(
        hex(&derive_room_scope_frontier_commitment(&empty).unwrap()),
        "e7df61508255c5f5d9ee0b48f94f3d67a3296cf11f403035f8fb68bce2cb8d8b"
    );
}

#[test]
fn frontier_paging_covers_boundaries_and_is_delivery_order_independent() {
    for count in [0, 1, 127, 128, 129, 500, ROOM_SCOPE_FRONTIER_HEADS] {
        let expected = heads(count);
        let (manifest, mut pages) = build_room_scope_frontier(scope(), &expected).unwrap();
        assert_eq!(manifest.total_heads as usize, count);
        assert_eq!(pages.len(), count.div_ceil(128));
        assert!(
            encode_canonical_body(&manifest).unwrap().len() <= ROOM_SCOPE_FRONTIER_MANIFEST_BYTES
        );
        for page in &pages {
            let encoded = encode_canonical_body(page).unwrap();
            assert!(encoded.len() <= ROOM_SCOPE_FRONTIER_PAGE_BYTES);
            assert_eq!(
                decode_canonical_body::<RoomScopeFrontierPage>(&encoded).unwrap(),
                *page
            );
        }
        let mut reversed = expected.clone();
        reversed.reverse();
        assert_eq!(
            build_room_scope_frontier(scope(), &reversed).unwrap(),
            (manifest.clone(), pages.clone())
        );
        pages.reverse();
        assert_eq!(
            verify_room_scope_frontier(&manifest, &pages).unwrap(),
            expected
        );
    }
    assert!(matches!(
        build_room_scope_frontier(scope(), &heads(ROOM_SCOPE_FRONTIER_HEADS + 1)),
        Err(RoomScopeFrontierError::TooManyHeads)
    ));
}

#[test]
fn frontier_requires_exact_pages_and_rejects_substitution() {
    let (manifest, pages) = build_room_scope_frontier(scope(), &heads(129)).unwrap();
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &pages[..1]),
        Err(RoomScopeFrontierError::MissingPages)
    ));
    let mut extra = pages.clone();
    extra.push(pages[0].clone());
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &extra),
        Err(RoomScopeFrontierError::InvalidPageSet)
    ));
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &[pages[0].clone(), pages[0].clone()]),
        Err(RoomScopeFrontierError::InvalidPageSet)
    ));
    let mut substituted = pages.clone();
    substituted[1].scope_id = RoomScopeId::from_bytes([9; 32]);
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &substituted),
        Err(RoomScopeFrontierError::InvalidPageSet)
    ));
    substituted = pages.clone();
    substituted[1].heads = BoundedVec::new(vec![heads(999)[998]]).unwrap();
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &substituted),
        Err(RoomScopeFrontierError::PageHashMismatch)
    ));
    substituted = pages.clone();
    substituted[1].page_index = 2;
    assert!(matches!(
        verify_room_scope_frontier(&manifest, &substituted),
        Err(RoomScopeFrontierError::InvalidPage)
    ));
    let (other_manifest, other_pages) =
        build_room_scope_frontier(RoomScopeId::from_bytes([9; 32]), &heads(129)).unwrap();
    assert_ne!(
        derive_room_scope_frontier_commitment(&manifest).unwrap(),
        derive_room_scope_frontier_commitment(&other_manifest).unwrap()
    );
    assert!(verify_room_scope_frontier(&manifest, &other_pages).is_err());
}

#[test]
fn frontier_rejects_cross_page_duplicates_and_order_even_with_matching_hashes() {
    let (mut manifest, mut pages) = build_room_scope_frontier(scope(), &heads(129)).unwrap();
    for replacement in [heads(128)[127], heads(1)[0]] {
        pages[1].heads = BoundedVec::new(vec![replacement]).unwrap();
        let hashes = vec![
            derive_room_scope_frontier_page_hash(&pages[0]).unwrap(),
            derive_room_scope_frontier_page_hash(&pages[1]).unwrap(),
        ];
        manifest.pages = BoundedVec::new(hashes).unwrap();
        assert!(matches!(
            verify_room_scope_frontier(&manifest, &pages),
            Err(RoomScopeFrontierError::InvalidHeadSet)
        ));
    }
}

#[test]
fn frontier_rejects_invalid_shapes_versions_and_noncanonical_encodings() {
    assert!(build_room_scope_frontier(RoomScopeId::from_bytes([0; 32]), &[]).is_err());
    assert!(build_room_scope_frontier(scope(), &[RoomOperationId::from_bytes([0; 32])]).is_err());
    assert!(build_room_scope_frontier(scope(), &[heads(1)[0]; 2]).is_err());
    let (manifest, pages) = build_room_scope_frontier(scope(), &heads(1)).unwrap();
    let mut bad_manifest = manifest.clone();
    bad_manifest.total_heads = 129;
    assert!(bad_manifest.validate_shape().is_err());
    bad_manifest = manifest.clone();
    bad_manifest.pages = BoundedVec::new(vec![[0; 32]]).unwrap();
    assert!(bad_manifest.validate_shape().is_err());
    let mut bad_page = pages[0].clone();
    bad_page.heads = BoundedVec::new(vec![]).unwrap();
    assert!(bad_page.validate_shape().is_err());
    bad_page = pages[0].clone();
    bad_page.total_heads = 0;
    assert!(bad_page.validate_shape().is_err());
    let mut bytes = encode_canonical_body(&manifest).unwrap();
    bytes[0] = 2;
    assert!(decode_canonical_body::<RoomScopeFrontierManifest>(&bytes).is_err());
    bytes = encode_canonical_body(&manifest).unwrap();
    bytes.splice(0..1, [0x81, 0]);
    assert!(matches!(
        decode_canonical_body::<RoomScopeFrontierManifest>(&bytes),
        Err(CanonicalWireError::NonCanonical)
    ));
    bytes = encode_canonical_body(&manifest).unwrap();
    bytes.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopeFrontierManifest>(&bytes),
        Err(CanonicalWireError::NonCanonical)
    ));
    bytes.push(0);
    assert!(matches!(
        decode_canonical_body::<RoomScopeFrontierManifest>(&bytes),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomScopeFrontierManifest>(&vec![
            0;
            ROOM_SCOPE_FRONTIER_MANIFEST_BYTES
                + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomScopeFrontierPage>(&vec![
            0;
            ROOM_SCOPE_FRONTIER_PAGE_BYTES + 1
        ]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
}
