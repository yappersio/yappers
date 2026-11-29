//! Tests for members-only Space avatar encryption (ADR 0055 plan slice
//! S24a, owner decision 22).

use hub_core::{
    ids::{RoomBrandingBlobHash, RoomId},
    room_metadata::{
        RoomAvatarContentRef, RoomAvatarMediaType, derive_room_branding_blob_hash,
        derive_room_branding_id,
    },
    room_scoped_control::RoomScopedSpaceAvatarKey,
    wire::WireVersion,
};
use hub_crypto::{
    EntropyError, EntropySource, SpaceAvatarCryptoError, encrypt_space_avatar, open_space_avatar,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn image_and_bytes(fill: u8, len: usize) -> (RoomAvatarContentRef, Vec<u8>) {
    let encoded = vec![fill; len];
    let image = RoomAvatarContentRef {
        version: WireVersion::new(),
        branding_id: derive_room_branding_id(&encoded),
        blob_hash: derive_room_branding_blob_hash(&encoded),
        encoded_bytes: encoded.len() as u32,
        media_type: RoomAvatarMediaType::PNG,
        pixel_width: 4,
        pixel_height: 4,
    };
    (image, encoded)
}

#[test]
fn space_avatar_round_trips_through_encrypt_and_open() {
    let room_id = RoomId::from_bytes([1; 32]);
    let (image, encoded) = image_and_bytes(7, 4096);

    let encrypted =
        encrypt_space_avatar(room_id, &image, &encoded, &mut PatternEntropy(1)).unwrap();
    assert_eq!(encrypted.avatar.image, image);

    let opened = open_space_avatar(room_id, &encrypted.avatar, &encrypted.ciphertext).unwrap();
    assert_eq!(opened, encoded);
}

#[test]
fn space_avatar_open_rejects_tampering_wrong_key_and_size_mismatches() {
    let room_id = RoomId::from_bytes([2; 32]);
    let (image, encoded) = image_and_bytes(9, 2048);
    let encrypted =
        encrypt_space_avatar(room_id, &image, &encoded, &mut PatternEntropy(10)).unwrap();

    // A tampered ciphertext byte changes its hash before decryption ever runs.
    let mut tampered = encrypted.ciphertext.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    assert!(matches!(
        open_space_avatar(room_id, &encrypted.avatar, &tampered),
        Err(SpaceAvatarCryptoError::CiphertextHashMismatch)
    ));

    // A wrong key passes the hash/length checks but fails AEAD authentication.
    let mut wrong_key = encrypted.avatar.clone();
    wrong_key.content_key = RoomScopedSpaceAvatarKey::from_bytes([0xEE; 32]);
    assert!(matches!(
        open_space_avatar(room_id, &wrong_key, &encrypted.ciphertext),
        Err(SpaceAvatarCryptoError::Content(_))
    ));

    // A truncated ciphertext fails the length check first.
    let mut short = encrypted.ciphertext.clone();
    let _ = short.pop();
    assert!(matches!(
        open_space_avatar(room_id, &encrypted.avatar, &short),
        Err(SpaceAvatarCryptoError::CiphertextLengthMismatch)
    ));

    // A reference whose recorded hash does not match its image is also rejected.
    let mut bad_hash = encrypted.avatar.clone();
    bad_hash.image.blob_hash = RoomBrandingBlobHash::from_bytes([0xFF; 32]);
    assert!(matches!(
        open_space_avatar(room_id, &bad_hash, &encrypted.ciphertext),
        Err(SpaceAvatarCryptoError::PlaintextHashMismatch)
    ));
}

#[test]
fn space_avatar_encryptions_of_the_same_image_use_fresh_keys_and_ciphertexts() {
    let room_id = RoomId::from_bytes([3; 32]);
    let (image, encoded) = image_and_bytes(13, 1024);

    let first = encrypt_space_avatar(room_id, &image, &encoded, &mut PatternEntropy(30)).unwrap();
    let second = encrypt_space_avatar(room_id, &image, &encoded, &mut PatternEntropy(80)).unwrap();

    assert_ne!(
        first.avatar.content_key.as_bytes(),
        second.avatar.content_key.as_bytes()
    );
    assert_ne!(first.ciphertext, second.ciphertext);
    assert_eq!(
        open_space_avatar(room_id, &first.avatar, &first.ciphertext).unwrap(),
        encoded
    );
    assert_eq!(
        open_space_avatar(room_id, &second.avatar, &second.ciphertext).unwrap(),
        encoded
    );
}

#[test]
fn space_avatar_ciphertext_is_bound_to_its_room() {
    let room_a = RoomId::from_bytes([4; 32]);
    let room_b = RoomId::from_bytes([5; 32]);
    let (image, encoded) = image_and_bytes(11, 1024);

    let encrypted =
        encrypt_space_avatar(room_a, &image, &encoded, &mut PatternEntropy(40)).unwrap();
    open_space_avatar(room_a, &encrypted.avatar, &encrypted.ciphertext).unwrap();
    assert!(matches!(
        open_space_avatar(room_b, &encrypted.avatar, &encrypted.ciphertext),
        Err(SpaceAvatarCryptoError::RoomMismatch)
    ));
}

// 2026-11-29 covers: a cover rides the avatar's encryption under its own
// content id, bound to its Space and its slot, and to the cover bounds.
#[test]
fn a_cover_opens_only_in_its_own_slot_and_takes_a_wide_image() {
    use hub_core::ids::RoomChannelId;
    use hub_crypto::{CoverSlot, encrypt_space_cover, open_space_cover};

    let room_id = RoomId::from_bytes([7; 32]);
    let (mut image, encoded) = image_and_bytes(9, 300);
    image.pixel_width = 1_600;
    image.pixel_height = 400;
    // Too wide for an avatar, fine for a cover.
    assert!(matches!(
        encrypt_space_avatar(room_id, &image, &encoded, &mut PatternEntropy(1)),
        Err(SpaceAvatarCryptoError::InvalidReference)
    ));
    let channel = CoverSlot::Channel(RoomChannelId::from_bytes([3; 32]));
    let encrypted = encrypt_space_cover(room_id, channel, &image, &encoded, &mut PatternEntropy(1))
        .expect("encrypt cover");
    assert_eq!(
        open_space_cover(room_id, channel, &encrypted.avatar, &encrypted.ciphertext)
            .expect("open cover"),
        encoded
    );
    for other in [
        CoverSlot::SpaceBanner,
        CoverSlot::Channel(RoomChannelId::from_bytes([4; 32])),
    ] {
        assert!(matches!(
            open_space_cover(room_id, other, &encrypted.avatar, &encrypted.ciphertext),
            Err(SpaceAvatarCryptoError::RoomMismatch)
        ));
    }
    assert!(
        open_space_cover(
            RoomId::from_bytes([8; 32]),
            channel,
            &encrypted.avatar,
            &encrypted.ciphertext
        )
        .is_err()
    );
}
