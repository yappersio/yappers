use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    sticker::{STICKER_MAX_BYTES, StickerPackId, StickerTitle},
    sticker_pack::{
        STICKER_PACK_MANIFEST_BYTES, STICKER_PACK_MAX_STICKERS, STICKER_PACK_MAX_TOTAL_BYTES,
        StickerPackEntry, StickerPackManifest, StickerPackManifestUnsigned, StickerPackShapeError,
    },
    wire::{Ed25519Signature, WireVersion},
};

fn entry(seed: u8, bytes: u32) -> StickerPackEntry {
    StickerPackEntry {
        sticker_id: [seed; 32],
        title: StickerTitle::sanitized(&"t".repeat(64)),
        keywords: BoundedString::new("k".repeat(32)).unwrap(),
        width: 320,
        height: 320,
        bytes,
    }
}

fn unsigned(stickers: Vec<StickerPackEntry>) -> StickerPackManifestUnsigned {
    StickerPackManifestUnsigned {
        version: WireVersion::new(),
        author_account_id: AccountId::from_bytes([1; 32]),
        author_device_id: DeviceId::from_bytes([2; 32]),
        author_device_generation: u32::MAX,
        pack_id: StickerPackId([3; 16]),
        revision: u64::MAX,
        title: BoundedString::new("p".repeat(64)).unwrap(),
        cover: stickers.first().map(|entry| entry.sticker_id),
        stickers: BoundedVec::new(stickers).unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

fn signed(unsigned: StickerPackManifestUnsigned) -> StickerPackManifest {
    StickerPackManifest {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    }
}

#[test]
fn a_full_manifest_fits_its_byte_bound_and_round_trips() {
    let stickers = (1..=STICKER_PACK_MAX_STICKERS as u8)
        .map(|seed| entry(seed, 200_000))
        .collect();
    let full = signed(unsigned(stickers));
    assert_eq!(full.validate_shape(), Ok(()));
    let bytes = encode_canonical_body(&full).unwrap();
    assert!(bytes.len() <= STICKER_PACK_MANIFEST_BYTES);
    assert_eq!(
        decode_canonical_body::<StickerPackManifest>(&bytes).unwrap(),
        full
    );
}

#[test]
fn a_manifest_refuses_too_many_duplicate_oversized_or_unlisted_stickers() {
    let too_many: Vec<_> = (0..=STICKER_PACK_MAX_STICKERS)
        .map(|seed| entry(seed as u8, 1))
        .collect();
    assert!(BoundedVec::<StickerPackEntry, STICKER_PACK_MAX_STICKERS>::new(too_many).is_err());

    assert_eq!(
        unsigned(vec![entry(1, 10), entry(1, 10)]).validate_shape(),
        Err(StickerPackShapeError::Duplicate)
    );
    assert_eq!(
        unsigned(vec![entry(1, STICKER_MAX_BYTES as u32 + 1)]).validate_shape(),
        Err(StickerPackShapeError::StickerBounds)
    );
    let per = STICKER_MAX_BYTES as u32;
    let over: Vec<_> = (1..=(STICKER_PACK_MAX_TOTAL_BYTES / u64::from(per)) as u8 + 1)
        .map(|seed| entry(seed, per))
        .collect();
    assert_eq!(
        unsigned(over).validate_shape(),
        Err(StickerPackShapeError::TotalBytes)
    );
    let mut stranger_cover = unsigned(vec![entry(1, 10)]);
    stranger_cover.cover = Some([7; 32]);
    assert_eq!(
        stranger_cover.validate_shape(),
        Err(StickerPackShapeError::Cover)
    );
    assert_eq!(
        unsigned(Vec::new()).validate_shape(),
        Err(StickerPackShapeError::Empty)
    );
}

#[test]
fn a_tampered_or_truncated_manifest_does_not_decode_as_the_same_one() {
    let manifest = signed(unsigned(vec![entry(1, 10)]));
    let bytes = encode_canonical_body(&manifest).unwrap();
    assert!(decode_canonical_body::<StickerPackManifest>(&bytes[..bytes.len() - 1]).is_err());
    let mut zero_signature = manifest.clone();
    zero_signature.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(encode_canonical_body(&zero_signature).is_err());
    let mut renamed = manifest.clone();
    renamed.unsigned.title = BoundedString::new("other".to_owned()).unwrap();
    assert_ne!(renamed.hash().unwrap(), manifest.hash().unwrap());
}
