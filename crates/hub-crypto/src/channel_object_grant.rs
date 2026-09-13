//! Per-device HPKE key grants for accepted Space channel objects.

use hub_core::{
    channel_object_grant::{
        CHANNEL_OBJECT_KEY_GRANT_INFO, ChannelObjectKeyGrant, ChannelObjectKeyGrantAad,
        ChannelObjectKeyGrantUnsigned,
    },
    codec::encode_canonical_body,
    domains::{AadDomain, aad_transcript},
    wire::{ContentKeyCiphertext, Ed25519PublicKey, HpkeEncapsulation, WireVersion},
};

use crate::{
    ContentKey, CryptoError, DeviceKeyBundle, EntropySource,
    provider::{unwrap_key_with_info, wrap_key_with_info},
    signing::verify_channel_object_key_grant_signature,
};

/// Wraps one channel object content key to one exact target device and signs the grant.
///
/// Room membership, manifest freshness, delegation, object publication acceptance, and
/// retention authority must be checked by the caller immediately before sealing.
pub fn seal_channel_object_key_grant(
    grantor: &DeviceKeyBundle,
    target_encryption_public_key: hub_core::wire::X25519PublicKey,
    aad: ChannelObjectKeyGrantAad,
    content_key: &ContentKey,
    entropy: &mut impl EntropySource,
) -> Result<ChannelObjectKeyGrant, CryptoError> {
    aad.validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if aad.grantor_device_id != grantor.device_id()
        || aad.grantor_device_generation != grantor.generation()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if aad.target_encryption_key_id
        != hub_core::wire::derive_encryption_key_id(&target_encryption_public_key)
    {
        return Err(CryptoError::SelectorMismatch);
    }

    let hpke_aad = canonical_aad(&aad)?;
    let (hpke_enc, wrapped_content_key) = wrap_key_with_info(
        target_encryption_public_key,
        content_key.as_bytes(),
        CHANNEL_OBJECT_KEY_GRANT_INFO,
        &hpke_aad,
        entropy,
    )?;
    grantor.sign_channel_object_key_grant(ChannelObjectKeyGrantUnsigned {
        version: WireVersion::new(),
        aad,
        hpke_enc: HpkeEncapsulation::from_bytes(hpke_enc),
        wrapped_content_key: ContentKeyCiphertext::from_bytes(wrapped_content_key),
    })
}

/// Verifies a grant and opens it for the exact target device.
///
/// This proves cryptographic authenticity and selector binding only. Current
/// room/account authority, replay high-water, expiry, and object publication state must
/// be checked separately before accepting the returned key.
pub fn open_channel_object_key_grant(
    target: &DeviceKeyBundle,
    grantor_signing_public_key: Ed25519PublicKey,
    grant: &ChannelObjectKeyGrant,
) -> Result<ContentKey, CryptoError> {
    grant
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let aad = grant.unsigned.aad;
    if aad.target_device_id != target.device_id()
        || aad.target_device_generation != target.generation()
        || aad.target_encryption_key_id != target.encryption_key().key_id()
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_channel_object_key_grant_signature(grantor_signing_public_key, grant)?;
    let hpke_aad = canonical_aad(&aad)?;
    let content_key = unwrap_key_with_info(
        target.encryption_key().recipient_secret(),
        grant.unsigned.hpke_enc.as_bytes(),
        grant.unsigned.wrapped_content_key.as_bytes(),
        CHANNEL_OBJECT_KEY_GRANT_INFO,
        &hpke_aad,
    )?;
    Ok(ContentKey::from_secret_bytes(content_key))
}

fn canonical_aad(aad: &ChannelObjectKeyGrantAad) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(aad).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    aad_transcript(AadDomain::ChannelObjectKeyGrant, &canonical)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntropyError;
    use ed25519_dalek::{Signer, SigningKey};
    use hub_core::{
        domains::{SignatureDomain, signature_preimage},
        ids::*,
    };
    use zeroize::Zeroizing;

    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }
    fn device(seed: u8, generation: u32) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(generation, &mut Entropy(seed)).unwrap()
    }
    fn aad(grantor: &DeviceKeyBundle, target: &DeviceKeyBundle) -> ChannelObjectKeyGrantAad {
        ChannelObjectKeyGrantAad {
            version: WireVersion::new(),
            object_commitment_digest: ChannelObjectCommitmentDigest::from_bytes([1; 32]),
            origin_publication_operation_id: RoomOperationId::from_bytes([2; 32]),
            reference_publication_operation_id: RoomOperationId::from_bytes([3; 32]),
            grantor_account_id: AccountId::from_bytes([4; 32]),
            grantor_device_id: grantor.device_id(),
            grantor_device_generation: grantor.generation(),
            grantor_manifest_id: ManifestId::from_bytes([6; 32]),
            target_account_id: AccountId::from_bytes([7; 32]),
            target_device_id: target.device_id(),
            target_device_generation: target.generation(),
            target_manifest_id: ManifestId::from_bytes([9; 32]),
            target_encryption_key_id: target.encryption_key().key_id(),
            recipient_access_grant_operation_id: RoomOperationId::from_bytes([11; 32]),
            grant_sequence: 1,
        }
    }
    fn key() -> ContentKey {
        ContentKey::from_secret_bytes(Zeroizing::new([70; 32]))
    }

    #[test]
    fn exact_target_roundtrip_and_fresh_encapsulation() {
        let grantor = device(5, 1);
        let target = device(8, 1);
        let content = key();
        let seal = |seed| {
            seal_channel_object_key_grant(
                &grantor,
                target.encryption_key().public_key(),
                aad(&grantor, &target),
                &content,
                &mut Entropy(seed),
            )
            .unwrap()
        };
        let first = seal(90);
        let second = seal(91);
        assert_ne!(first.unsigned.hpke_enc, second.unsigned.hpke_enc);
        verify_channel_object_key_grant_signature(grantor.signing_key().public_key(), &first)
            .unwrap();
        assert_eq!(
            open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &first)
                .unwrap()
                .as_bytes(),
            content.as_bytes()
        );
    }

    #[test]
    fn every_aad_selector_is_signed_and_resigning_does_not_rebind_hpke() {
        let grantor = device(5, 1);
        let target = device(8, 1);
        let original = seal_channel_object_key_grant(
            &grantor,
            target.encryption_key().public_key(),
            aad(&grantor, &target),
            &key(),
            &mut Entropy(90),
        )
        .unwrap();
        let mut variants = Vec::new();
        macro_rules! mutate {
            ($field:ident,$value:expr) => {{
                let mut value = original.clone();
                value.unsigned.aad.$field = $value;
                variants.push(value);
            }};
        }
        mutate!(
            object_commitment_digest,
            ChannelObjectCommitmentDigest::from_bytes([20; 32])
        );
        mutate!(
            origin_publication_operation_id,
            RoomOperationId::from_bytes([20; 32])
        );
        mutate!(
            reference_publication_operation_id,
            RoomOperationId::from_bytes([20; 32])
        );
        mutate!(grantor_account_id, AccountId::from_bytes([20; 32]));
        mutate!(grantor_device_id, DeviceId::from_bytes([20; 32]));
        mutate!(grantor_device_generation, 2);
        mutate!(grantor_manifest_id, ManifestId::from_bytes([20; 32]));
        mutate!(target_account_id, AccountId::from_bytes([20; 32]));
        mutate!(target_device_id, DeviceId::from_bytes([20; 32]));
        mutate!(target_device_generation, 2);
        mutate!(target_manifest_id, ManifestId::from_bytes([20; 32]));
        mutate!(
            target_encryption_key_id,
            EncryptionKeyId::from_bytes([20; 32])
        );
        mutate!(
            recipient_access_grant_operation_id,
            RoomOperationId::from_bytes([20; 32])
        );
        mutate!(grant_sequence, 2);
        for changed in &variants {
            assert!(matches!(
                verify_channel_object_key_grant_signature(
                    grantor.signing_key().public_key(),
                    changed
                ),
                Err(CryptoError::InvalidSignature)
            ));
        }
        let resigned = grantor
            .sign_channel_object_key_grant(variants.remove(0).unsigned)
            .unwrap();
        verify_channel_object_key_grant_signature(grantor.signing_key().public_key(), &resigned)
            .unwrap();
        assert!(matches!(
            open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &resigned),
            Err(CryptoError::KeyUnwrapFailed)
        ));
    }

    #[test]
    fn wrong_devices_ciphertexts_and_legacy_domains_fail_closed() {
        let grantor = device(5, 1);
        let target = device(8, 1);
        let outsider = device(9, 1);
        let binding = aad(&grantor, &target);
        assert!(matches!(
            seal_channel_object_key_grant(
                &grantor,
                outsider.encryption_key().public_key(),
                binding,
                &key(),
                &mut Entropy(90)
            ),
            Err(CryptoError::SelectorMismatch)
        ));
        assert!(matches!(
            seal_channel_object_key_grant(
                &device(5, 2),
                target.encryption_key().public_key(),
                binding,
                &key(),
                &mut Entropy(90)
            ),
            Err(CryptoError::SigningIdentityMismatch)
        ));
        let original = seal_channel_object_key_grant(
            &grantor,
            target.encryption_key().public_key(),
            binding,
            &key(),
            &mut Entropy(90),
        )
        .unwrap();
        for wrong in [outsider, device(8, 2)] {
            assert!(matches!(
                open_channel_object_key_grant(
                    &wrong,
                    grantor.signing_key().public_key(),
                    &original
                ),
                Err(CryptoError::SelectorMismatch)
            ));
        }
        assert!(matches!(
            open_channel_object_key_grant(
                &target,
                device(9, 1).signing_key().public_key(),
                &original
            ),
            Err(CryptoError::InvalidSignature)
        ));
        let mut changed = original.clone();
        changed.unsigned.hpke_enc = HpkeEncapsulation::from_bytes([21; 32]);
        assert!(matches!(
            open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        ));
        let mut changed = original.clone();
        changed.unsigned.wrapped_content_key = ContentKeyCiphertext::from_bytes([22; 48]);
        assert!(matches!(
            open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &changed),
            Err(CryptoError::InvalidSignature)
        ));
        let old_aad = aad_transcript(
            AadDomain::SpaceAttachmentKeyGrant,
            &encode_canonical_body(&binding).unwrap(),
        )
        .unwrap();
        let (enc, wrapped) = wrap_key_with_info(
            target.encryption_key().public_key(),
            key().as_bytes(),
            hub_core::space_attachment_grant::SPACE_ATTACHMENT_KEY_GRANT_INFO,
            &old_aad,
            &mut Entropy(92),
        )
        .unwrap();
        let legacy = grantor
            .sign_channel_object_key_grant(ChannelObjectKeyGrantUnsigned {
                version: WireVersion::new(),
                aad: binding,
                hpke_enc: HpkeEncapsulation::from_bytes(enc),
                wrapped_content_key: ContentKeyCiphertext::from_bytes(wrapped),
            })
            .unwrap();
        assert!(matches!(
            open_channel_object_key_grant(&target, grantor.signing_key().public_key(), &legacy),
            Err(CryptoError::KeyUnwrapFailed)
        ));
        let bytes = signature_preimage(
            SignatureDomain::SpaceAttachmentKeyGrant,
            &encode_canonical_body(&original.unsigned).unwrap(),
        )
        .unwrap();
        let mut legacy_signature = original;
        legacy_signature.device_signature = hub_core::wire::Ed25519Signature::from_bytes(
            SigningKey::from_bytes(&[5; 32]).sign(&bytes).to_bytes(),
        );
        assert!(matches!(
            verify_channel_object_key_grant_signature(
                grantor.signing_key().public_key(),
                &legacy_signature
            ),
            Err(CryptoError::InvalidSignature)
        ));
    }
}
