//! A public sticker pack manifest: its author device's signature verifies,
//! any change to the signed body or the signature fails, another device's
//! key fails, and the manifest hash names exactly one signed body.

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    sticker::{StickerPackId, StickerTitle},
    sticker_pack::{StickerPackEntry, StickerPackManifestUnsigned},
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_sticker_pack_manifest_signature,
};

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

fn manifest(device: &DeviceKeyBundle) -> StickerPackManifestUnsigned {
    StickerPackManifestUnsigned {
        version: WireVersion::new(),
        author_account_id: AccountId::from_bytes([3; 32]),
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        pack_id: StickerPackId([4; 16]),
        revision: 1,
        title: BoundedString::new("Dots".to_owned()).unwrap(),
        cover: Some([5; 32]),
        stickers: BoundedVec::new(vec![StickerPackEntry {
            sticker_id: [5; 32],
            title: StickerTitle::sanitized("Bounce"),
            keywords: BoundedString::new("⬆️🏀".to_owned()).unwrap(),
            width: 128,
            height: 128,
            bytes: 3_848,
        }])
        .unwrap(),
        ext: OpaqueExtensions::default(),
    }
}

#[test]
fn a_signed_manifest_verifies_and_round_trips_with_its_hash() {
    let author = device(1);
    let signed = author
        .sign_sticker_pack_manifest(manifest(&author))
        .unwrap();
    verify_sticker_pack_manifest_signature(author.signing_key().public_key(), &signed).unwrap();
    let bytes = encode_canonical_body(&signed).unwrap();
    let decoded: hub_core::sticker_pack::StickerPackManifest =
        decode_canonical_body(&bytes).unwrap();
    assert_eq!(decoded, signed);
    assert_eq!(signed.hash().unwrap(), *blake3::hash(&bytes).as_bytes());
}

#[test]
fn a_tampered_manifest_or_another_key_fails() {
    let author = device(1);
    let signed = author
        .sign_sticker_pack_manifest(manifest(&author))
        .unwrap();

    let mut retitled = signed.clone();
    retitled.unsigned.title = BoundedString::new("Other".to_owned()).unwrap();
    assert!(
        verify_sticker_pack_manifest_signature(author.signing_key().public_key(), &retitled)
            .is_err()
    );

    let mut swapped = signed.clone();
    let mut stickers = swapped.unsigned.stickers.as_slice().to_vec();
    stickers[0].sticker_id = [6; 32];
    swapped.unsigned.stickers = BoundedVec::new(stickers).unwrap();
    swapped.unsigned.cover = None;
    assert!(
        verify_sticker_pack_manifest_signature(author.signing_key().public_key(), &swapped)
            .is_err()
    );
    assert_ne!(swapped.hash().unwrap(), signed.hash().unwrap());

    assert!(
        verify_sticker_pack_manifest_signature(device(2).signing_key().public_key(), &signed)
            .is_err()
    );
}

#[test]
fn a_device_signs_only_its_own_manifest() {
    let author = device(1);
    assert_eq!(
        device(2).sign_sticker_pack_manifest(manifest(&author)),
        Err(CryptoError::SigningIdentityMismatch)
    );
}
