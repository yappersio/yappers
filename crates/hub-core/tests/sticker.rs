use hub_core::{
    ids::RoomOperationId,
    sticker::{
        STICKER_MAX_BYTES, STICKER_MAX_DIMENSION, STICKER_MAX_DURATION_MS, STICKER_MAX_FRAMES,
        STICKER_MIN_FRAME_MS, StickerMarker, StickerMarkerError, StickerTitle,
    },
};

fn marker() -> StickerMarker {
    StickerMarker {
        title: StickerTitle::sanitized("Party"),
        width: 160,
        height: 160,
        sticker_id: [7; 32],
        pack_item: Some(RoomOperationId::from_bytes([8; 32])),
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
        ..marker()
    };
    assert_eq!(personal.validate(), Ok(()));
}
