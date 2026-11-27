//! Decode the release owner's Ed25519 key and verify a detached signature.

use ed25519_dalek::{Signature, VerifyingKey};

use crate::UpdateError;

/// Decode the base64 raw 32-byte public key compiled into the binary.
pub(crate) fn decode_public_key(public_key: &str) -> Result<VerifyingKey, UpdateError> {
    if public_key.contains("{{") {
        return Err(UpdateError::PlaceholderPublicKey);
    }
    let decoded = data_encoding::BASE64
        .decode(&compact_text(public_key))
        .map_err(|_| UpdateError::InvalidPublicKey)?;
    let bytes: [u8; 32] = decoded
        .try_into()
        .map_err(|_| UpdateError::InvalidPublicKey)?;
    VerifyingKey::from_bytes(&bytes).map_err(|_| UpdateError::InvalidPublicKey)
}

/// Decode the `.sig` asset: padded base64 over the raw 64-byte signature.
pub(crate) fn decode_signature(text: &[u8]) -> Result<Signature, UpdateError> {
    let text = std::str::from_utf8(text).map_err(|_| UpdateError::InvalidSignature)?;
    let decoded = data_encoding::BASE64
        .decode(&compact_text(text))
        .map_err(|_| UpdateError::InvalidSignature)?;
    let bytes: [u8; 64] = decoded
        .try_into()
        .map_err(|_| UpdateError::InvalidSignature)?;
    Ok(Signature::from_bytes(&bytes))
}

/// Release files are often wrapped; base64 itself does not allow whitespace.
fn compact_text(value: &str) -> Vec<u8> {
    value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect()
}

/// Verify a signature over a SHA-256 digest.
pub(crate) fn verify_digest(
    digest: &[u8; 32],
    signature: &Signature,
    public_key: &str,
) -> Result<(), UpdateError> {
    let key = decode_public_key(public_key)?;
    key.verify_strict(digest, signature)
        .map_err(|_| UpdateError::SignatureMismatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    fn test_key() -> (SigningKey, String) {
        let mut seed = [0_u8; 32];
        getrandom::fill(&mut seed).expect("the OS entropy source answers");
        let key = SigningKey::from_bytes(&seed);
        let public = data_encoding::BASE64.encode(key.verifying_key().as_bytes());
        (key, public)
    }

    fn signature_for(key: &SigningKey, message: &[u8]) -> Signature {
        let digest = Sha256::digest(message);
        key.sign(&digest)
    }

    #[test]
    fn accepts_a_matching_signature() {
        let (key, public) = test_key();
        let signature = signature_for(&key, b"the release binary");
        let digest = Sha256::digest(b"the release binary");
        let mut digest_bytes = [0_u8; 32];
        digest_bytes.copy_from_slice(&digest);
        verify_digest(&digest_bytes, &signature, &public).unwrap();
    }

    #[test]
    fn rejects_a_signature_for_different_bytes() {
        let (key, public) = test_key();
        let signature = signature_for(&key, b"the release binary");
        let digest = Sha256::digest(b"a different binary");
        let mut digest_bytes = [0_u8; 32];
        digest_bytes.copy_from_slice(&digest);
        assert!(matches!(
            verify_digest(&digest_bytes, &signature, &public),
            Err(UpdateError::SignatureMismatch)
        ));
    }

    #[test]
    fn placeholder_key_fails_loudly() {
        let signature = Signature::from_bytes(&[0_u8; 64]);
        let error =
            verify_digest(&[0_u8; 32], &signature, "{{YAPPERS_SERVER_UPDATE_PUBKEY}}").unwrap_err();
        assert!(matches!(error, UpdateError::PlaceholderPublicKey));
        assert!(error.to_string().contains("YAPPERS_SERVER_UPDATE_PUBKEY"));
    }

    #[test]
    fn signature_asset_is_padded_base64_of_64_bytes() {
        let (key, _) = test_key();
        let signature = signature_for(&key, b"message");
        let encoded = data_encoding::BASE64.encode(&signature.to_bytes());
        let decoded = decode_signature(encoded.as_bytes()).unwrap();
        assert_eq!(decoded, signature);
        assert_eq!(
            decode_signature(format!("{encoded}\n").as_bytes()).unwrap(),
            signature
        );
        assert!(decode_signature(b"not base64!").is_err());
        assert!(decode_signature(data_encoding::BASE64.encode(&[0_u8; 63]).as_bytes()).is_err());
    }
}
