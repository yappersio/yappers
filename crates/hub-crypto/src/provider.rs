//! Private bindings to selected cryptographic implementations.

use std::fmt;

use ed25519_dalek::{Signer, SigningKey, VerifyingKey, ed25519::Signature};
use hpke::{Deserializable, Kem, Serializable, kem::X25519HkdfSha256};
use hub_core::wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, X25519PublicKeyV1};
use zeroize::Zeroizing;

use crate::CryptoError;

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
}

impl fmt::Debug for HpkeRecipientSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HpkeRecipientSecret([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::{SigningSecret, verify_strict};
    use hub_core::wire::{Ed25519PublicKeyV1, Ed25519SignatureV1};
    use zeroize::Zeroizing;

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
}
