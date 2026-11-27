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

/// Verify a release signature over the domain-separated version, target and
/// binary digest.
pub(crate) fn verify_release(
    version: &str,
    target: &str,
    digest: &[u8; 32],
    signature: &Signature,
    public_key: &str,
) -> Result<(), UpdateError> {
    let key = decode_public_key(public_key)?;
    let message = crate::signed_message(version, target, digest);
    key.verify_strict(&message, signature)
        .map_err(|_| UpdateError::SignatureMismatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use sha2::{Digest, Sha256};

    const VERSION: &str = "1.2.3";
    const TARGET: &str = "x86_64-unknown-linux-gnu";

    fn test_key() -> (SigningKey, String) {
        let mut seed = [0_u8; 32];
        getrandom::fill(&mut seed).expect("the OS entropy source answers");
        let key = SigningKey::from_bytes(&seed);
        let public = data_encoding::BASE64.encode(key.verifying_key().as_bytes());
        (key, public)
    }

    fn digest(binary: &[u8]) -> [u8; 32] {
        let digest = Sha256::digest(binary);
        let mut bytes = [0_u8; 32];
        bytes.copy_from_slice(&digest);
        bytes
    }

    fn sign(key: &SigningKey, version: &str, target: &str, binary: &[u8]) -> (Signature, [u8; 32]) {
        let digest = digest(binary);
        let message = crate::signed_message(version, target, &digest);
        (key.sign(&message), digest)
    }

    #[test]
    fn message_binds_domain_version_target_and_digest() {
        let digest = [7_u8; 32];
        let message = crate::signed_message(VERSION, TARGET, &digest);
        let mut expected = Vec::new();
        expected.extend_from_slice(b"yappers-server-update-v1\n");
        expected.extend_from_slice(VERSION.as_bytes());
        expected.push(b'\n');
        expected.extend_from_slice(TARGET.as_bytes());
        expected.push(b'\n');
        expected.extend_from_slice(&digest);
        assert_eq!(message, expected);
    }

    #[test]
    fn accepts_the_correct_message() {
        let (key, public) = test_key();
        let (signature, digest) = sign(&key, VERSION, TARGET, b"the release binary");
        verify_release(VERSION, TARGET, &digest, &signature, &public).unwrap();
    }

    #[test]
    fn refuses_an_old_binary_relabelled_as_a_newer_version() {
        let (key, public) = test_key();
        let (signature, digest) = sign(&key, "1.2.2", TARGET, b"the older binary");
        assert!(matches!(
            verify_release(VERSION, TARGET, &digest, &signature, &public),
            Err(UpdateError::SignatureMismatch)
        ));
    }

    #[test]
    fn refuses_a_signature_made_for_another_target() {
        let (key, public) = test_key();
        let (signature, digest) = sign(
            &key,
            VERSION,
            "aarch64-unknown-linux-gnu",
            b"the release binary",
        );
        assert!(matches!(
            verify_release(VERSION, TARGET, &digest, &signature, &public),
            Err(UpdateError::SignatureMismatch)
        ));
    }

    #[test]
    fn refuses_a_signature_for_different_binary_bytes() {
        let (key, public) = test_key();
        let (signature, _) = sign(&key, VERSION, TARGET, b"the release binary");
        let different = digest(b"a different binary");
        assert!(matches!(
            verify_release(VERSION, TARGET, &different, &signature, &public),
            Err(UpdateError::SignatureMismatch)
        ));
    }

    #[test]
    fn placeholder_key_fails_loudly() {
        let signature = Signature::from_bytes(&[0_u8; 64]);
        let error = verify_release(
            VERSION,
            TARGET,
            &[0_u8; 32],
            &signature,
            "{{YAPPERS_SERVER_UPDATE_PUBKEY}}",
        )
        .unwrap_err();
        assert!(matches!(error, UpdateError::PlaceholderPublicKey));
        assert!(error.to_string().contains("YAPPERS_SERVER_UPDATE_PUBKEY"));
    }

    #[test]
    fn signature_asset_is_padded_base64_of_64_bytes() {
        let (key, _) = test_key();
        let signature = key.sign(b"message");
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
