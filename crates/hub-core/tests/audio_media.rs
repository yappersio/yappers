#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audio_media::{MediaFrameAad, MediaKeyGrantAad, MediaKeyGrantUnsigned, SignedMediaKeyGrant},
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::{
        MEDIA_FRAME_AAD_BYTES, MEDIA_KEY_GRANT_AAD_BYTES, MEDIA_KEY_GRANT_LIFETIME_MS,
        MEDIA_KEY_GRANT_SIGNED_BYTES, MEDIA_KEY_GRANT_UNSIGNED_BYTES,
    },
    wire::{
        AudioCodecProfile, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion,
    },
};

fn aad_fixture() -> MediaKeyGrantAad {
    MediaKeyGrantAad {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        session_id: AudioSessionId::from_bytes([3; 16]),
        sender_account_id: AccountId::from_bytes([4; 32]),
        sender_device_id: DeviceId::from_bytes([5; 32]),
        sender_device_generation: 1,
        receiver_account_id: AccountId::from_bytes([6; 32]),
        receiver_device_id: DeviceId::from_bytes([7; 32]),
        receiver_device_generation: 1,
        receiver_encryption_key_id: EncryptionKeyId::from_bytes([8; 32]),
        key_epoch: 1,
        grant_sequence: 1,
        issued_at_ms: 1_000,
        expires_at_ms: 1_000 + MEDIA_KEY_GRANT_LIFETIME_MS,
    }
}

fn unsigned_fixture() -> MediaKeyGrantUnsigned {
    MediaKeyGrantUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        aad: aad_fixture(),
        hpke_enc: HpkeEncapsulation::from_bytes([9; 32]),
        wrapped_key: ContentKeyCiphertext::from_bytes([10; 48]),
    }
}

fn signed_fixture() -> SignedMediaKeyGrant {
    SignedMediaKeyGrant {
        version: WireVersion::new(),
        unsigned: unsigned_fixture(),
        device_signature: Ed25519Signature::from_bytes([11; 64]),
    }
}

fn frame_aad_fixture() -> MediaFrameAad {
    MediaFrameAad {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        session_id: AudioSessionId::from_bytes([3; 16]),
        sender_device_id: DeviceId::from_bytes([5; 32]),
        receiver_device_id: DeviceId::from_bytes([7; 32]),
        key_epoch: 1,
        sequence: 0,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
    }
}

#[test]
fn media_key_grant_round_trips_through_canonical_encoding() {
    let aad = aad_fixture();
    let bytes = encode_canonical_body(&aad).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaKeyGrantAad>(&bytes).unwrap(),
        aad
    );

    let unsigned = unsigned_fixture();
    let bytes = encode_canonical_body(&unsigned).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaKeyGrantUnsigned>(&bytes).unwrap(),
        unsigned
    );
    let signed = signed_fixture();
    let bytes = encode_canonical_body(&signed).unwrap();
    assert_eq!(
        decode_canonical_body::<SignedMediaKeyGrant>(&bytes).unwrap(),
        signed
    );
}

#[test]
fn media_frame_aad_round_trips_through_canonical_encoding() {
    let aad = frame_aad_fixture();
    let bytes = encode_canonical_body(&aad).unwrap();
    assert_eq!(decode_canonical_body::<MediaFrameAad>(&bytes).unwrap(), aad);

    // Reordering within a session only changes the sequence field.
    let reordered = MediaFrameAad {
        sequence: 41,
        ..aad
    };
    let bytes = encode_canonical_body(&reordered).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaFrameAad>(&bytes).unwrap(),
        reordered
    );
}

#[test]
fn media_key_grant_rejects_zero_selectors_and_generations() {
    for field in 0..13 {
        let mut aad = aad_fixture();
        match field {
            0 => aad.room_id = RoomId::from_bytes([0; 32]),
            1 => aad.channel_id = RoomChannelId::from_bytes([0; 32]),
            2 => aad.session_id = AudioSessionId::from_bytes([0; 16]),
            3 => aad.sender_account_id = AccountId::from_bytes([0; 32]),
            4 => aad.sender_device_id = DeviceId::from_bytes([0; 32]),
            5 => aad.sender_device_generation = 0,
            6 => aad.receiver_account_id = AccountId::from_bytes([0; 32]),
            7 => aad.receiver_device_id = DeviceId::from_bytes([0; 32]),
            8 => aad.receiver_device_generation = 0,
            9 => aad.receiver_encryption_key_id = EncryptionKeyId::from_bytes([0; 32]),
            10 => aad.key_epoch = 0,
            11 => aad.grant_sequence = 0,
            _ => aad.issued_at_ms = 0,
        }
        assert!(encode_canonical_body(&aad).is_err(), "field {field}");
        assert!(
            decode_canonical_body::<MediaKeyGrantAad>(&postcard::to_allocvec(&aad).unwrap())
                .is_err(),
            "field {field}"
        );
    }

    let mut unsigned = unsigned_fixture();
    unsigned.hpke_enc = HpkeEncapsulation::from_bytes([0; 32]);
    assert!(encode_canonical_body(&unsigned).is_err());
    let mut unsigned = unsigned_fixture();
    unsigned.wrapped_key = ContentKeyCiphertext::from_bytes([0; 48]);
    assert!(encode_canonical_body(&unsigned).is_err());

    let mut signed = signed_fixture();
    signed.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(encode_canonical_body(&signed).is_err());
}

#[test]
fn media_frame_aad_rejects_zero_selectors() {
    for field in 0..6 {
        let mut aad = frame_aad_fixture();
        match field {
            0 => aad.room_id = RoomId::from_bytes([0; 32]),
            1 => aad.channel_id = RoomChannelId::from_bytes([0; 32]),
            2 => aad.session_id = AudioSessionId::from_bytes([0; 16]),
            3 => aad.sender_device_id = DeviceId::from_bytes([0; 32]),
            4 => aad.receiver_device_id = DeviceId::from_bytes([0; 32]),
            _ => aad.key_epoch = 0,
        }
        assert!(encode_canonical_body(&aad).is_err(), "field {field}");
        assert!(
            decode_canonical_body::<MediaFrameAad>(&postcard::to_allocvec(&aad).unwrap()).is_err(),
            "field {field}"
        );
    }
}

#[test]
fn media_frame_aad_binds_an_unknown_codec_code() {
    let aad = frame_aad_fixture();
    let mut bytes = encode_canonical_body(&aad).unwrap();
    // `codec` is the trailing field and Opus's code (1) encodes to one byte.
    let last = bytes.len() - 1;
    assert_eq!(bytes[last], 1);
    bytes[last] = 0;
    // The codec registry is open on purpose: the AAD binds the code so a later
    // codec's frame seals and opens at every hop. It is not a decode decision;
    // a consumer that cannot play the codec drops the frame.
    let decoded =
        decode_canonical_body::<MediaFrameAad>(&bytes).expect("an unknown codec is bound");
    let unknown = decoded.codec;
    assert_eq!(unknown.code(), 0);
    assert!(!unknown.is_known(), "code 0 reads as an unknown codec");
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}

#[test]
fn media_key_grant_lifetime_is_exact_and_never_wraps() {
    assert_eq!(MEDIA_KEY_GRANT_LIFETIME_MS, 90_000);
    // A zero issue time is itself rejected by shape validation, so the lower bound is 1.
    for start in [1, 1_000, u64::MAX - MEDIA_KEY_GRANT_LIFETIME_MS] {
        let aad = MediaKeyGrantAad {
            issued_at_ms: start,
            expires_at_ms: start + MEDIA_KEY_GRANT_LIFETIME_MS,
            ..aad_fixture()
        };
        assert!(encode_canonical_body(&aad).is_ok());
        assert!(
            encode_canonical_body(&MediaKeyGrantAad {
                expires_at_ms: aad.expires_at_ms - 1,
                ..aad
            })
            .is_err()
        );
        if aad.expires_at_ms < u64::MAX {
            assert!(
                encode_canonical_body(&MediaKeyGrantAad {
                    expires_at_ms: aad.expires_at_ms + 1,
                    ..aad
                })
                .is_err()
            );
        }
    }
}

fn reject_bad_encoding<T: CanonicalBody>(body: T) {
    let bytes = encode_canonical_body(&body).unwrap();
    let mut unknown_version = bytes.clone();
    unknown_version[0] = 2;
    assert!(decode_canonical_body::<T>(&unknown_version).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    if body.extensions().is_some_and(|region| region.is_empty()) {
        assert!(matches!(
            decode_canonical_body::<T>(&trailing),
            Err(CanonicalWireError::NonCanonical)
        ));
        trailing.push(0);
    }
    assert!(matches!(
        decode_canonical_body::<T>(&trailing),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    let mut overlong = vec![0x81, 0];
    overlong.extend_from_slice(&bytes[1..]);
    assert!(matches!(
        decode_canonical_body::<T>(&overlong),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<T>(&vec![0; T::MAX_BODY_BYTES + 1]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(decode_canonical_body::<T>(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn media_key_grant_encoding_is_bounded_and_rejects_noncanonical_forms() {
    reject_bad_encoding(aad_fixture());
    reject_bad_encoding(unsigned_fixture());
    reject_bad_encoding(signed_fixture());
    reject_bad_encoding(frame_aad_fixture());

    let mut aad = aad_fixture();
    aad.sender_device_generation = u32::MAX;
    aad.receiver_device_generation = u32::MAX;
    aad.key_epoch = u32::MAX;
    aad.grant_sequence = u64::MAX;
    aad.issued_at_ms = u64::MAX - MEDIA_KEY_GRANT_LIFETIME_MS;
    aad.expires_at_ms = u64::MAX;
    assert_eq!(
        encode_canonical_body(&aad).unwrap().len(),
        MEDIA_KEY_GRANT_AAD_BYTES
    );

    let unsigned = MediaKeyGrantUnsigned {
        aad,
        ..unsigned_fixture()
    };
    assert_eq!(
        encode_canonical_body(&unsigned).unwrap().len(),
        MEDIA_KEY_GRANT_UNSIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );

    let signed = SignedMediaKeyGrant {
        unsigned,
        ..signed_fixture()
    };
    assert_eq!(
        encode_canonical_body(&signed).unwrap().len(),
        MEDIA_KEY_GRANT_SIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );

    let mut frame_aad = frame_aad_fixture();
    frame_aad.key_epoch = u32::MAX;
    frame_aad.sequence = u64::MAX;
    assert!(encode_canonical_body(&frame_aad).unwrap().len() <= MEDIA_FRAME_AAD_BYTES);
}
