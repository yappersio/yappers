#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    codec::decode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId, RoomChannelId, RoomId},
    media_admission::MediaAdmissionLeaseUnsigned,
    wire::Ed25519Signature,
};
use hub_crypto::{CryptoError, MediaAdmissionSigningKey, verify_media_admission_lease_signature};
use zeroize::Zeroizing;

fn vector(name: &str) -> Vec<u8> {
    let value = include_str!("../../hub-core/tests/support/media_admission_vectors.txt")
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
fn key(seed: u8) -> MediaAdmissionSigningKey {
    MediaAdmissionSigningKey::from_seed(Zeroizing::new([seed; 32]))
}
fn unsigned() -> MediaAdmissionLeaseUnsigned {
    decode_canonical_body(&vector("unsigned")).unwrap()
}

#[test]
fn media_lease_signature_matches_independent_hubsig_and_ed25519_vector() {
    let signer = key(5);
    assert_eq!(
        signer.public_key().as_bytes().as_slice(),
        vector("public_key")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::MediaAdmissionLease,
            &encode_canonical_body(&unsigned()).unwrap()
        )
        .unwrap(),
        vector("transcript")
    );
    let signed = signer.sign_lease(unsigned()).unwrap();
    assert_eq!(
        signed.server_signature.as_bytes().as_slice(),
        vector("signature")
    );
    verify_media_admission_lease_signature(signer.public_key(), &signed).unwrap();
}

#[test]
fn media_lease_rejects_untrusted_issuer_wrong_signature_and_live_audio_proof_domain() {
    let signer = key(5);
    let other = key(9);
    let signed = signer.sign_lease(unsigned()).unwrap();
    assert_eq!(
        verify_media_admission_lease_signature(other.public_key(), &signed),
        Err(CryptoError::SigningIdentityMismatch)
    );
    let mut changed = signed.clone();
    changed.unsigned.issuer_public_key = other.public_key();
    assert_eq!(
        verify_media_admission_lease_signature(signer.public_key(), &changed),
        Err(CryptoError::SigningIdentityMismatch)
    );
    assert_eq!(
        verify_media_admission_lease_signature(other.public_key(), &changed),
        Err(CryptoError::InvalidSignature)
    );
    for signature in [
        Ed25519Signature::from_bytes([0; 64]),
        Ed25519Signature::from_bytes(vector("wrong_audio_domain_signature").try_into().unwrap()),
    ] {
        let mut changed = signed.clone();
        changed.server_signature = signature;
        assert_eq!(
            verify_media_admission_lease_signature(signer.public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        );
    }
}

#[test]
fn media_lease_signature_binds_each_subject_scope_session_policy_time_and_budget_field() {
    let signer = key(5);
    let signed = signer.sign_lease(unsigned()).unwrap();
    for field in 0..10 {
        let mut changed = signed.clone();
        let body = &mut changed.unsigned;
        match field {
            0 => body.subject.account_id = AccountId::from_bytes([9; 32]),
            1 => body.subject.device_id = DeviceId::from_bytes([9; 32]),
            2 => body.subject.device_generation += 1,
            3 => body.subject.manifest_id = ManifestId::from_bytes([9; 32]),
            4 => body.room_id = RoomId::from_bytes([9; 32]),
            5 => body.channel_id = RoomChannelId::from_bytes([9; 32]),
            6 => body.session_id = AudioSessionId::from_bytes([9; 16]),
            7 => body.policy_revision += 1,
            8 => {
                body.issued_at_ms += 1;
                body.expires_at_ms += 1;
            }
            _ => body.byte_budget += 1,
        }
        body.validate_shape().unwrap();
        assert_eq!(
            verify_media_admission_lease_signature(signer.public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        );
    }
}

#[test]
fn media_lease_signer_is_issuer_bound_and_redacts_seed() {
    let signer = key(5);
    assert_eq!(
        format!("{signer:?}"),
        "MediaAdmissionSigningKey([REDACTED])"
    );
    assert!(!format!("{signer:?}").contains(&"05".repeat(32)));
    let mut body = unsigned();
    body.issuer_public_key = key(9).public_key();
    assert!(matches!(
        signer.sign_lease(body),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    body = unsigned();
    body.byte_budget = 0;
    assert!(matches!(
        signer.sign_lease(body),
        Err(CryptoError::InvalidProtocolBody)
    ));
    let mut signed = signer.sign_lease(unsigned()).unwrap();
    signed.unsigned.byte_budget = 0;
    assert_eq!(
        verify_media_admission_lease_signature(signer.public_key(), &signed),
        Err(CryptoError::InvalidProtocolBody)
    );
}
