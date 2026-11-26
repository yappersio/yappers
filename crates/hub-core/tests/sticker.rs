use hub_core::{
    ids::{AccountId, RoomOperationId},
    sticker::{
        STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, STICKER_MAX_DURATION_MS, STICKER_MAX_FRAMES,
        STICKER_MIN_FRAME_MS, StickerMarker, StickerMarkerError, StickerPackId, StickerPackRef,
        StickerTitle,
    },
};

fn marker() -> StickerMarker {
    StickerMarker {
        title: StickerTitle::sanitized("Party"),
        width: 160,
        height: 160,
        sticker_id: [7; 32],
        pack_item: Some(RoomOperationId::from_bytes([8; 32])),
        ext: Default::default(),
    }
}

#[test]
fn a_sticker_marker_keeps_its_identity_and_provenance() {
    assert_eq!(marker().validate(), Ok(()));
    let encoded = postcard::to_allocvec(&marker()).unwrap();
    assert_eq!(
        postcard::from_bytes::<StickerMarker>(&encoded).unwrap(),
        marker()
    );
    assert_eq!(STICKER_MAX_DIMENSION, 320);
    assert_eq!(STICKER_MAX_BYTES, 512 * 1024);
    assert_eq!(STICKER_MAX_FRAMES, 60);
    assert_eq!(STICKER_MAX_DURATION_MS, 3_000);
    assert_eq!(STICKER_MIN_FRAME_MS, 20);
}

#[test]
fn a_sticker_marker_refuses_bad_dimensions_and_zero_selectors() {
    let mut bad = marker();
    bad.width = 0;
    assert_eq!(bad.validate(), Err(StickerMarkerError::Dimensions));

    let mut bad = marker();
    bad.height = STICKER_MAX_DIMENSION + 1;
    assert_eq!(bad.validate(), Err(StickerMarkerError::Dimensions));

    let mut bad = marker();
    bad.sticker_id = [0; 32];
    assert_eq!(bad.validate(), Err(StickerMarkerError::Identity));

    let mut bad = marker();
    bad.pack_item = Some(RoomOperationId::from_bytes([0; 32]));
    assert_eq!(bad.validate(), Err(StickerMarkerError::PackItem));

    let mut bad = marker();
    bad.title = postcard::from_bytes(&postcard::to_allocvec("bad\u{7}title").unwrap()).unwrap();
    assert_eq!(bad.validate(), Err(StickerMarkerError::Title));
}

#[test]
fn a_sticker_title_is_sanitized_and_bounded() {
    assert_eq!(StickerTitle::sanitized("a\u{7}b\nc").as_str(), "a b c");
    let long = StickerTitle::sanitized(&"\u{1f980}".repeat(30));
    assert!(long.as_str().len() <= 64);
}

#[test]
fn a_personal_sticker_has_no_pack_item() {
    let personal = StickerMarker {
        pack_item: None,
        ext: Default::default(),
        ..marker()
    };
    assert_eq!(personal.validate(), Ok(()));
}

fn pack_ref() -> StickerPackRef {
    StickerPackRef {
        author: AccountId::from_bytes([1; 32]),
        pack_id: StickerPackId([2; 16]),
        manifest: [3; 32],
    }
}

/// Golden vector: a marker with a pack reference in its extension region.
/// The region is the marker's last field, so an empty one is one zero byte.
#[test]
fn a_marker_with_a_pack_reference_has_a_fixed_encoding() {
    let mut with_pack = marker();
    with_pack.ext.pack = Some(pack_ref());
    assert_eq!(with_pack.validate(), Ok(()));
    let encoded = postcard::to_allocvec(&with_pack).unwrap();
    let plain = postcard::to_allocvec(&marker()).unwrap();
    assert_eq!(plain.last(), Some(&0));
    let mut expected = plain[..plain.len() - 1].to_vec();
    // Region length 82, field 2, value length 80, then author, pack id, manifest.
    expected.extend_from_slice(&[82, 2, 80]);
    expected.extend_from_slice(&[1; 32]);
    expected.extend_from_slice(&[2; 16]);
    expected.extend_from_slice(&[3; 32]);
    assert_eq!(encoded, expected);
    assert_eq!(
        postcard::from_bytes::<StickerMarker>(&encoded).unwrap(),
        with_pack
    );
}

#[test]
fn a_marker_refuses_a_zero_pack_reference_and_an_unknown_critical_field() {
    for bad in [
        StickerPackRef {
            author: AccountId::from_bytes([0; 32]),
            ..pack_ref()
        },
        StickerPackRef {
            pack_id: StickerPackId([0; 16]),
            ..pack_ref()
        },
        StickerPackRef {
            manifest: [0; 32],
            ..pack_ref()
        },
    ] {
        let mut marker = marker();
        marker.ext.pack = Some(bad);
        assert_eq!(marker.validate(), Err(StickerMarkerError::PackRef));
    }
    // A newer build's critical field: the marker is unusable here, the
    // message shows its normal attachment, and nothing fails to decode.
    let mut plain = postcard::to_allocvec(&marker()).unwrap();
    plain.pop();
    plain.extend_from_slice(&[3, 3, 1, 9]);
    let decoded = postcard::from_bytes::<StickerMarker>(&plain).unwrap();
    assert_eq!(decoded.validate(), Err(StickerMarkerError::Unknown(3)));
    // An ignorable one is kept and the marker stays usable.
    let mut plain = postcard::to_allocvec(&marker()).unwrap();
    plain.pop();
    plain.extend_from_slice(&[3, 4, 1, 9]);
    let decoded = postcard::from_bytes::<StickerMarker>(&plain).unwrap();
    assert_eq!(decoded.validate(), Ok(()));
    assert_eq!(postcard::to_allocvec(&decoded).unwrap(), plain);
}
