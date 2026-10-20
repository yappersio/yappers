#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audio::AudioParticipant,
    codec::{CanonicalBody, CanonicalWireError, decode_canonical_body},
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId, RoomChannelId, RoomId},
    limits::{
        MEDIA_ADMISSION_LEASE_LIFETIME_MS, MEDIA_ADMISSION_LEASE_RENEW_AFTER_MS,
        MEDIA_ADMISSION_LEASE_SIGNED_BYTES, MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES,
    },
    media_admission::{MediaAdmissionLeaseUnsigned, SignedMediaAdmissionLease},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
};

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("support/media_admission_vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).unwrap())
        .collect()
}
fn fixture() -> MediaAdmissionLeaseUnsigned {
    MediaAdmissionLeaseUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        issuer_public_key: Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap()),
        subject: AudioParticipant {
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([2; 32]),
            device_generation: 3,
            manifest_id: ManifestId::from_bytes([4; 32]),
        },
        room_id: RoomId::from_bytes([6; 32]),
        channel_id: RoomChannelId::from_bytes([7; 32]),
        session_id: AudioSessionId::from_bytes([8; 16]),
        policy_revision: 0,
        issued_at_ms: 1000,
        expires_at_ms: 61_000,
        byte_budget: 99_999,
    }
}

#[test]
fn media_lease_unsigned_matches_independently_assembled_fixed_vector() {
    let body = fixture();
    let bytes = encode_canonical_body(&body).unwrap();
    assert_eq!(bytes.len(), 219);
    assert_eq!(bytes, vector("unsigned"));
    assert_eq!(
        decode_canonical_body::<MediaAdmissionLeaseUnsigned>(&bytes).unwrap(),
        body
    );
    assert_eq!(
        body.policy_revision, 0,
        "initial operator policy revision is valid"
    );
}

#[test]
fn media_lease_rejects_zero_selectors_generation_and_budget() {
    for field in 0..9 {
        let mut body = fixture();
        match field {
            0 => body.issuer_public_key = Ed25519PublicKey::from_bytes([0; 32]),
            1 => body.subject.account_id = AccountId::from_bytes([0; 32]),
            2 => body.subject.device_id = DeviceId::from_bytes([0; 32]),
            3 => body.subject.device_generation = 0,
            4 => body.subject.manifest_id = ManifestId::from_bytes([0; 32]),
            5 => body.room_id = RoomId::from_bytes([0; 32]),
            6 => body.channel_id = RoomChannelId::from_bytes([0; 32]),
            7 => body.session_id = AudioSessionId::from_bytes([0; 16]),
            _ => body.byte_budget = 0,
        }
        assert!(encode_canonical_body(&body).is_err());
        assert!(
            decode_canonical_body::<MediaAdmissionLeaseUnsigned>(
                &postcard::to_allocvec(&body).unwrap()
            )
            .is_err()
        );
    }
}

#[test]
fn media_lease_lifetime_is_exact_and_never_wraps() {
    assert_eq!(MEDIA_ADMISSION_LEASE_LIFETIME_MS, 60_000);
    assert_eq!(MEDIA_ADMISSION_LEASE_RENEW_AFTER_MS, 30_000);
    for start in [0, 1000, u64::MAX - 60_000] {
        let body = MediaAdmissionLeaseUnsigned {
            issued_at_ms: start,
            expires_at_ms: start + 60_000,
            ..fixture()
        };
        assert!(encode_canonical_body(&body).is_ok());
        assert!(
            encode_canonical_body(&MediaAdmissionLeaseUnsigned {
                expires_at_ms: body.expires_at_ms - 1,
                ..body.clone()
            })
            .is_err()
        );
        if body.expires_at_ms < u64::MAX {
            assert!(
                encode_canonical_body(&MediaAdmissionLeaseUnsigned {
                    expires_at_ms: body.expires_at_ms + 1,
                    ..body.clone()
                })
                .is_err()
            );
        }
    }
    assert!(
        encode_canonical_body(&MediaAdmissionLeaseUnsigned {
            issued_at_ms: u64::MAX - 59_999,
            expires_at_ms: 0,
            ..fixture()
        })
        .is_err()
    );
}

fn reject_bad_encoding<T: CanonicalBody>(body: T) {
    let bytes = encode_canonical_body(&body).unwrap();
    let mut unknown = bytes.clone();
    unknown[0] = 2;
    assert!(decode_canonical_body::<T>(&unknown).is_err());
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
fn media_lease_encoding_is_bounded_and_rejects_noncanonical_forms() {
    reject_bad_encoding(fixture());
    reject_bad_encoding(SignedMediaAdmissionLease {
        version: WireVersion::new(),
        unsigned: fixture(),
        server_signature: Ed25519Signature::from_bytes([0; 64]),
    });
    let mut body = fixture();
    body.subject.device_generation = u32::MAX;
    body.policy_revision = u64::MAX;
    body.issued_at_ms = u64::MAX - 60_000;
    body.expires_at_ms = u64::MAX;
    body.byte_budget = u64::MAX;
    assert_eq!(
        encode_canonical_body(&body).unwrap().len(),
        MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
    let signed = SignedMediaAdmissionLease {
        version: WireVersion::new(),
        unsigned: body,
        server_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    let bytes = encode_canonical_body(&signed).unwrap();
    assert_eq!(
        bytes.len(),
        MEDIA_ADMISSION_LEASE_SIGNED_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        decode_canonical_body::<SignedMediaAdmissionLease>(&bytes).unwrap(),
        signed
    );
}
