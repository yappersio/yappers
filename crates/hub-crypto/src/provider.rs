//! Private bindings to selected cryptographic implementations.

use std::{convert::Infallible, fmt};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use ed25519_dalek::{Signer, SigningKey, VerifyingKey, ed25519::Signature};
use hpke::{
    Deserializable, Kem, OpModeR, OpModeS, Serializable,
    aead::ChaCha20Poly1305 as HpkeChaCha20Poly1305, kdf::HkdfSha256, kem::X25519HkdfSha256,
};
use hub_core::wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, X25519PublicKeyV1};
use rand_core::{CryptoRng, TryCryptoRng, TryRng};
use zeroize::{Zeroize, Zeroizing};

use crate::{CryptoError, EntropySource};

const HPKE_KEY_SLOT_INFO: &[u8] = b"hub.hpke-key-slot.v1";

pub(crate) struct SigningSecret(SigningKey);

impl SigningSecret {
    pub(crate) fn from_seed(seed: Zeroizing<[u8; 32]>) -> Self {
        Self(SigningKey::from_bytes(&seed))
    }

    pub(crate) fn public_key(&self) -> Ed25519PublicKeyV1 {
        Ed25519PublicKeyV1::from_bytes(self.0.verifying_key().to_bytes())
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Ed25519SignatureV1 {
        Ed25519SignatureV1::from_bytes(self.0.sign(message).to_bytes())
    }

    pub(crate) fn seed_bytes(&self) -> Zeroizing<[u8; 32]> {
        let mut output = Zeroizing::new([0_u8; 32]);
        output.copy_from_slice(self.0.as_bytes());
        output
    }
}

impl fmt::Debug for SigningSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SigningSecret([REDACTED])")
    }
}

pub(crate) fn verify_strict(
    public_key: Ed25519PublicKeyV1,
    message: &[u8],
    signature: Ed25519SignatureV1,
) -> Result<(), CryptoError> {
    let verifying_key = VerifyingKey::from_bytes(public_key.as_bytes())
        .map_err(|_| CryptoError::InvalidPublicKey)?;
    let signature = Signature::from_bytes(signature.as_bytes());
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| CryptoError::InvalidSignature)
}

pub(crate) struct HpkeRecipientSecret {
    secret_key: Zeroizing<[u8; 32]>,
    public_key: X25519PublicKeyV1,
}

impl HpkeRecipientSecret {
    pub(crate) fn from_ikm(ikm: Zeroizing<[u8; 32]>) -> Self {
        let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm[..]);

        let mut secret_bytes = Zeroizing::new([0_u8; 32]);
        secret_key.write_exact(&mut secret_bytes[..]);

        let mut public_bytes = [0_u8; 32];
        public_key.write_exact(&mut public_bytes);

        Self {
            secret_key: secret_bytes,
            public_key: X25519PublicKeyV1::from_bytes(public_bytes),
        }
    }

    pub(crate) fn public_key(&self) -> X25519PublicKeyV1 {
        self.public_key
    }

    pub(crate) fn from_secret_bytes(secret_key: Zeroizing<[u8; 32]>) -> Result<Self, CryptoError> {
        let secret = <X25519HkdfSha256 as Kem>::PrivateKey::from_bytes(&secret_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)?;
        let public = X25519HkdfSha256::sk_to_pk(&secret);
        let mut public_bytes = [0_u8; 32];
        public.write_exact(&mut public_bytes);
        let value = Self {
            secret_key,
            public_key: X25519PublicKeyV1::from_bytes(public_bytes),
        };
        value.validate_keypair()?;
        Ok(value)
    }

    pub(crate) fn secret_bytes(&self) -> Zeroizing<[u8; 32]> {
        let mut output = Zeroizing::new([0_u8; 32]);
        output.copy_from_slice(&self.secret_key[..]);
        output
    }

    pub(crate) fn deserialize_secret(
        &self,
    ) -> Result<<X25519HkdfSha256 as Kem>::PrivateKey, CryptoError> {
        <X25519HkdfSha256 as Kem>::PrivateKey::from_bytes(&self.secret_key[..])
            .map_err(|_| CryptoError::EncryptionKeyConstructionFailed)
    }

    pub(crate) fn validate_keypair(&self) -> Result<(), CryptoError> {
        let secret_key = self.deserialize_secret()?;
        let public_key = X25519HkdfSha256::sk_to_pk(&secret_key);
        let mut public_bytes = [0_u8; 32];
        public_key.write_exact(&mut public_bytes);
        if public_bytes == *self.public_key.as_bytes() {
            Ok(())
        } else {
            Err(CryptoError::EncryptionKeyConstructionFailed)
        }
    }

    pub(crate) fn secret_key(&self) -> Result<<X25519HkdfSha256 as Kem>::PrivateKey, CryptoError> {
        self.deserialize_secret()
    }
}

impl fmt::Debug for HpkeRecipientSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HpkeRecipientSecret([REDACTED])")
    }
}

pub(crate) fn wrap_content_key(
    recipient_public_key: X25519PublicKeyV1,
    content_key: &[u8; 32],
    aad: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<([u8; 32], [u8; 48]), CryptoError> {
    let mut rng_seed = Zeroizing::new([0_u8; 32]);
    entropy.fill(&mut rng_seed[..])?;
    let mut rng = PreseededHpkeRng::new(rng_seed);
    let result = hpke_seal_with_rng(
        recipient_public_key,
        HPKE_KEY_SLOT_INFO,
        content_key,
        aad,
        &mut rng,
    );
    if rng.cursor != rng.bytes.len() {
        return Err(CryptoError::KeyWrapFailed);
    }
    let (encapsulated_key, ciphertext) = result?;
    let ciphertext = ciphertext
        .try_into()
        .map_err(|_| CryptoError::KeyWrapFailed)?;
    Ok((encapsulated_key, ciphertext))
}

struct PreseededHpkeRng {
    bytes: Zeroizing<[u8; 32]>,
    cursor: usize,
}

impl PreseededHpkeRng {
    fn new(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self { bytes, cursor: 0 }
    }
}

impl TryRng for PreseededHpkeRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut bytes = [0_u8; 4];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut bytes = [0_u8; 8];
        self.try_fill_bytes(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
        let end = self
            .cursor
            .checked_add(destination.len())
            .expect("fixed HPKE RNG request length cannot overflow");
        assert!(
            end <= self.bytes.len(),
            "hpke 0.14 X25519 requested more than its pinned 32-byte Nsk"
        );
        destination.copy_from_slice(&self.bytes[self.cursor..end]);
        self.bytes[self.cursor..end].zeroize();
        self.cursor = end;
        Ok(())
    }
}

impl TryCryptoRng for PreseededHpkeRng {}

pub(crate) fn unwrap_content_key(
    recipient_secret: &HpkeRecipientSecret,
    encapsulated_key: &[u8; 32],
    wrapped_key: &[u8; 48],
    aad: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let secret_key = recipient_secret.secret_key()?;
    let encapsulated_key = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(encapsulated_key)
        .map_err(|_| CryptoError::KeyUnwrapFailed)?;
    let plaintext = Zeroizing::new(
        hpke::single_shot_open::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &secret_key,
            &encapsulated_key,
            HPKE_KEY_SLOT_INFO,
            wrapped_key,
            aad,
        )
        .map_err(|_| CryptoError::KeyUnwrapFailed)?,
    );
    if plaintext.len() != 32 {
        return Err(CryptoError::KeyUnwrapFailed);
    }
    let mut content_key = [0_u8; 32];
    content_key.copy_from_slice(&plaintext);
    Ok(Zeroizing::new(content_key))
}

pub(crate) fn validate_hpke_public_key(public_key: X25519PublicKeyV1) -> Result<(), CryptoError> {
    let encapsulated_key =
        <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(public_key.as_bytes())
            .map_err(|_| CryptoError::InvalidPublicKey)?;
    let (validation_secret, _) = X25519HkdfSha256::derive_keypair(&[0x42_u8; 32]);
    X25519HkdfSha256::decap(&validation_secret, None, &encapsulated_key)
        .map(|_| ())
        .map_err(|_| CryptoError::InvalidPublicKey)
}

fn hpke_seal_with_rng(
    recipient_public_key: X25519PublicKeyV1,
    info: &[u8],
    plaintext: &[u8],
    aad: &[u8],
    rng: &mut impl CryptoRng,
) -> Result<([u8; 32], Vec<u8>), CryptoError> {
    let public_key =
        <X25519HkdfSha256 as Kem>::PublicKey::from_bytes(recipient_public_key.as_bytes())
            .map_err(|_| CryptoError::KeyWrapFailed)?;
    let (encapsulated_key, ciphertext) = hpke::single_shot_seal_with_rng::<
        HpkeChaCha20Poly1305,
        HkdfSha256,
        X25519HkdfSha256,
    >(
        &OpModeS::Base, &public_key, info, plaintext, aad, rng
    )
    .map_err(|_| CryptoError::KeyWrapFailed)?;

    let mut encapsulated_bytes = [0_u8; 32];
    encapsulated_key.write_exact(&mut encapsulated_bytes);
    Ok((encapsulated_bytes, ciphertext))
}

pub(crate) fn seal_payload(
    content_key: &[u8; 32],
    nonce: &[u8; 24],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new_from_slice(content_key)
        .map_err(|_| CryptoError::PayloadEncryptionFailed)?;
    cipher
        .encrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CryptoError::PayloadEncryptionFailed)
}

pub(crate) fn open_payload(
    content_key: &[u8; 32],
    nonce: &[u8; 24],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    let cipher = XChaCha20Poly1305::new_from_slice(content_key)
        .map_err(|_| CryptoError::PayloadDecryptionFailed)?;
    cipher
        .decrypt(
            &XNonce::from(*nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| CryptoError::PayloadDecryptionFailed)
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::{
        HkdfSha256, HpkeChaCha20Poly1305, HpkeRecipientSecret, SigningSecret, X25519HkdfSha256,
        open_payload, seal_payload, unwrap_content_key, verify_strict, wrap_content_key,
    };
    use hpke::{Kem, OpModeR, OpModeS, Serializable, setup_receiver, setup_sender_with_rng};
    use hub_core::wire::{Ed25519PublicKeyV1, Ed25519SignatureV1};
    use rand_core::{TryCryptoRng, TryRng};
    use zeroize::Zeroizing;

    use crate::{EntropyError, EntropySource};

    const HPKE_VECTOR: &str =
        include_str!("../../../testdata/crypto-v1/rfc9180-base-x25519-sha256-chacha.txt");

    #[test]
    fn rfc8032_test_one_and_strict_tamper_rejection() {
        let seed = Zeroizing::new([
            0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec,
            0x2c, 0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03,
            0x1c, 0xae, 0x7f, 0x60,
        ]);
        let expected_public = Ed25519PublicKeyV1::from_bytes([
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ]);
        let expected_signature = Ed25519SignatureV1::from_bytes([
            0xe5, 0x56, 0x43, 0x00, 0xc3, 0x60, 0xac, 0x72, 0x90, 0x86, 0xe2, 0xcc, 0x80, 0x6e,
            0x82, 0x8a, 0x84, 0x87, 0x7f, 0x1e, 0xb8, 0xe5, 0xd9, 0x74, 0xd8, 0x73, 0xe0, 0x65,
            0x22, 0x49, 0x01, 0x55, 0x5f, 0xb8, 0x82, 0x15, 0x90, 0xa3, 0x3b, 0xac, 0xc6, 0x1e,
            0x39, 0x70, 0x1c, 0xf9, 0xb4, 0x6b, 0xd2, 0x5b, 0xf5, 0xf0, 0x59, 0x5b, 0xbe, 0x24,
            0x65, 0x51, 0x41, 0x43, 0x8e, 0x7a, 0x10, 0x0b,
        ]);

        let signing_key = SigningSecret::from_seed(seed);
        assert_eq!(signing_key.public_key(), expected_public);
        assert_eq!(signing_key.sign(b""), expected_signature);
        verify_strict(expected_public, b"", expected_signature).unwrap();

        let mut tampered = expected_signature.into_bytes();
        tampered[63] ^= 1;
        assert!(
            verify_strict(
                expected_public,
                b"",
                Ed25519SignatureV1::from_bytes(tampered)
            )
            .is_err()
        );

        let weak_public = Ed25519PublicKeyV1::from_bytes([
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ]);
        assert!(verify_strict(weak_public, b"", expected_signature).is_err());

        let mut non_canonical = expected_signature.into_bytes();
        non_canonical[32..].fill(0xff);
        assert!(
            verify_strict(
                expected_public,
                b"",
                Ed25519SignatureV1::from_bytes(non_canonical)
            )
            .is_err()
        );
    }

    #[test]
    fn rfc9180_base_mode_vector_matches_setup_seal_open_and_export() {
        let ikm_r = decode_hex_field("ikm_r");
        let ikm_e = decode_hex_field("ikm_e");
        let info = decode_hex_field("info");
        let aad = decode_hex_field("aad");
        let plaintext = decode_hex_field("plaintext");
        let (secret_key, public_key) = X25519HkdfSha256::derive_keypair(&ikm_r);
        assert_eq!(public_key.to_bytes().as_slice(), decode_hex_field("pk_r"));

        let mut rng = ExactRng::new(ikm_e);
        let (encapsulated_key, mut sender) = setup_sender_with_rng::<
            HpkeChaCha20Poly1305,
            HkdfSha256,
            X25519HkdfSha256,
        >(&OpModeS::Base, &public_key, &info, &mut rng)
        .unwrap();
        assert_eq!(
            encapsulated_key.to_bytes().as_slice(),
            decode_hex_field("enc")
        );

        let ciphertext = sender.seal(&plaintext, &aad).unwrap();
        assert_eq!(ciphertext, decode_hex_field("ciphertext"));
        let mut sender_export = [0_u8; 32];
        sender.export(&[], &mut sender_export).unwrap();
        assert_eq!(sender_export.as_slice(), decode_hex_field("exported_value"));

        let mut receiver = setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &secret_key,
            &encapsulated_key,
            &info,
        )
        .unwrap();
        assert_eq!(receiver.open(&ciphertext, &aad).unwrap(), plaintext);
        let mut receiver_export = [0_u8; 32];
        receiver.export(&[], &mut receiver_export).unwrap();
        assert_eq!(receiver_export, sender_export);

        let mut wrong_info_receiver =
            setup_receiver::<HpkeChaCha20Poly1305, HkdfSha256, X25519HkdfSha256>(
                &OpModeR::Base,
                &secret_key,
                &encapsulated_key,
                b"wrong info",
            )
            .unwrap();
        assert!(wrong_info_receiver.open(&ciphertext, &aad).is_err());
        assert_eq!(rng.remaining(), 0);
    }

    #[test]
    fn hub_hpke_and_xchacha_boundaries_reject_wrong_keys_aad_and_tamper() {
        let recipient = HpkeRecipientSecret::from_ikm(Zeroizing::new([1_u8; 32]));
        let other = HpkeRecipientSecret::from_ikm(Zeroizing::new([2_u8; 32]));
        let content_key = [3_u8; 32];
        let mut entropy = FillEntropy(4);
        let (encapsulated_key, wrapped_key) = wrap_content_key(
            recipient.public_key(),
            &content_key,
            b"slot aad",
            &mut entropy,
        )
        .unwrap();
        assert_eq!(
            &*unwrap_content_key(&recipient, &encapsulated_key, &wrapped_key, b"slot aad").unwrap(),
            &content_key
        );
        assert!(
            unwrap_content_key(&recipient, &encapsulated_key, &wrapped_key, b"wrong aad").is_err()
        );
        assert!(unwrap_content_key(&other, &encapsulated_key, &wrapped_key, b"slot aad").is_err());

        let nonce = [5_u8; 24];
        let ciphertext = seal_payload(&content_key, &nonce, b"payload", b"payload aad").unwrap();
        assert_eq!(
            open_payload(&content_key, &nonce, &ciphertext, b"payload aad").unwrap(),
            b"payload"
        );
        assert!(open_payload(&content_key, &nonce, &ciphertext, b"wrong aad").is_err());
        let mut tampered = ciphertext;
        tampered[0] ^= 1;
        assert!(open_payload(&content_key, &nonce, &tampered, b"payload aad").is_err());
    }

    struct ExactRng {
        bytes: Vec<u8>,
        cursor: usize,
    }

    impl ExactRng {
        fn new(bytes: Vec<u8>) -> Self {
            Self { bytes, cursor: 0 }
        }

        fn remaining(&self) -> usize {
            self.bytes.len() - self.cursor
        }
    }

    impl TryRng for ExactRng {
        type Error = Infallible;

        fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
            let mut bytes = [0_u8; 4];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u32::from_le_bytes(bytes))
        }

        fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
            let mut bytes = [0_u8; 8];
            self.try_fill_bytes(&mut bytes)?;
            Ok(u64::from_le_bytes(bytes))
        }

        fn try_fill_bytes(&mut self, destination: &mut [u8]) -> Result<(), Self::Error> {
            let end = self.cursor + destination.len();
            assert!(end <= self.bytes.len());
            destination.copy_from_slice(&self.bytes[self.cursor..end]);
            self.cursor = end;
            Ok(())
        }
    }

    impl TryCryptoRng for ExactRng {}

    struct FillEntropy(u8);

    impl EntropySource for FillEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn field(name: &str) -> &str {
        HPKE_VECTOR
            .lines()
            .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
            .map(|(_, value)| value)
            .unwrap()
    }

    fn decode_hex_field(name: &str) -> Vec<u8> {
        data_encoding::HEXLOWER
            .decode(field(name).as_bytes())
            .unwrap()
    }
}
