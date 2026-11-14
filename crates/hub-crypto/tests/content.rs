use std::{
    io::{self, Cursor, Write},
    sync::atomic::{AtomicBool, Ordering},
};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{AeadInOut, KeyInit},
};
use hkdf::Hkdf;
use hub_core::content::{
    CONTENT_CHUNK_PLAINTEXT_BYTES, CONTENT_CONTAINER_HEADER_BYTES, CONTENT_CONTAINER_PREFIX_BYTES,
    ContentManifest,
};
use hub_crypto::{
    ContentCryptoError, ContentKey, EntropyError, EntropySource,
    decrypt_content_container_to_staging, decrypt_content_container_to_staging_cancellable,
    encrypt_content_container, encrypt_content_container_stream, plaintext_content_hash,
};
use sha2::Sha256;
use zeroize::Zeroizing;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn deterministic_container_matches_golden_hash() {
    let plaintext = b"phase-14-golden";
    let (container, encrypted) = encrypt(plaintext);

    assert_eq!(container.header.content_id.as_bytes(), &[1; 32]);
    assert_eq!(container.header.nonce_prefix, [3; 16]);
    assert_eq!(container.ciphertext_bytes, encrypted.len() as u64);
    assert_eq!(
        blake3::hash(&encrypted).to_hex().as_str(),
        "7a4700514e96f804d14dfa28de798965f1db4b32f4bd385174295d3e4caa96ca"
    );

    let mut output = Vec::new();
    let verified = decrypt_content_container_to_staging(
        &mut Cursor::new(encrypted),
        &mut output,
        container.content_key(),
    )
    .unwrap();
    assert_eq!(output, plaintext);
    assert_eq!(
        verified.plaintext_blake3(),
        blake3::hash(plaintext).as_bytes()
    );
}

#[test]
fn a_source_changed_between_the_hash_and_encrypt_passes_is_refused() {
    let original = vec![0x31_u8; CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 17];
    let expected =
        plaintext_content_hash(&mut Cursor::new(&original), original.len() as u64).unwrap();

    let mut changed = original;
    changed[7] ^= 1;
    let changed_bytes = changed.len() as u64;
    let mut output = Vec::new();
    let error = encrypt_content_container_stream(
        &mut Cursor::new(&changed),
        changed_bytes,
        &mut output,
        expected,
        &mut PatternEntropy(1),
    )
    .unwrap_err();
    assert!(matches!(error, ContentCryptoError::PlaintextHashMismatch));
}

#[test]
fn a_source_that_changed_size_between_the_passes_is_refused() {
    let original = vec![0x42_u8; CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 17];
    let declared = original.len() as u64;
    let expected = plaintext_content_hash(&mut Cursor::new(&original), declared).unwrap();
    let shorter = original[..original.len() - 1].to_vec();
    let longer = [original.as_slice(), &[0x43]].concat();

    for changed in [shorter, longer] {
        let mut output = Vec::new();
        let error = encrypt_content_container_stream(
            &mut Cursor::new(changed),
            declared,
            &mut output,
            expected,
            &mut PatternEntropy(1),
        )
        .unwrap_err();
        assert!(matches!(error, ContentCryptoError::PlaintextSizeMismatch));
    }
}

#[test]
fn empty_and_multi_chunk_content_round_trip() {
    for plaintext in [
        Vec::new(),
        vec![0x5a; CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 19],
    ] {
        let (container, encrypted) = encrypt(&plaintext);
        let mut output = Vec::new();
        let verified = decrypt_content_container_to_staging(
            &mut Cursor::new(encrypted),
            &mut output,
            container.content_key(),
        )
        .unwrap();

        assert_eq!(output, plaintext);
        assert_eq!(verified.plaintext_bytes(), plaintext.len() as u64);
    }
}

#[test]
fn authentication_rejects_wrong_key_and_tampering() {
    let plaintext = b"authenticated content";
    let (container, encrypted) = encrypt(plaintext);
    let wrong_key = ContentKey::from_secret_bytes(Zeroizing::new([9; 32]));
    let mut output = Vec::new();
    let error = decrypt_content_container_to_staging(
        &mut Cursor::new(encrypted.clone()),
        &mut output,
        &wrong_key,
    )
    .unwrap_err();
    assert!(matches!(error, ContentCryptoError::AuthenticationFailed));
    assert!(output.is_empty());

    let mut manifest_tampered = encrypted.clone();
    manifest_tampered[CONTENT_CONTAINER_HEADER_BYTES] ^= 1;
    assert_authentication_failure(manifest_tampered, container.content_key(), true);

    let mut chunk_tampered = encrypted;
    chunk_tampered[CONTENT_CONTAINER_PREFIX_BYTES] ^= 1;
    assert_authentication_failure(chunk_tampered, container.content_key(), true);
}

#[test]
fn authentication_rejects_chunk_reordering_and_substitution() {
    let plaintext = vec![0x5a; 2 * CONTENT_CHUNK_PLAINTEXT_BYTES as usize];
    let (container, encrypted) = encrypt(&plaintext);
    let record_bytes = CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 16;

    let mut reordered = encrypted.clone();
    let first = CONTENT_CONTAINER_PREFIX_BYTES;
    let second = first + record_bytes;
    let (prefix_and_first, second_record) = reordered.split_at_mut(second);
    prefix_and_first[first..].swap_with_slice(second_record);
    assert_authentication_failure(reordered, container.content_key(), true);

    let (_, foreign) = encrypt_with_entropy(&plaintext, 9);
    let mut substituted = encrypted;
    substituted[first..second].copy_from_slice(&foreign[first..second]);
    assert_authentication_failure(substituted, container.content_key(), true);
}

#[test]
fn authenticated_wrong_plaintext_hash_never_reports_verified_content() {
    let plaintext = b"plaintext hash mismatch";
    let (container, mut encrypted) = encrypt(plaintext);
    let (_, hkdf) = Hkdf::<Sha256>::extract(Some(container.content_id().as_bytes()), &[2; 32]);
    let mut container_key = [0_u8; 32];
    hkdf.expand(b"hub.content-container-key.v1", &mut container_key)
        .unwrap();
    let cipher = XChaCha20Poly1305::new_from_slice(&container_key).unwrap();
    let mut manifest = ContentManifest::for_header(container.header, [0xff; 32]).encode();
    let tag = cipher
        .encrypt_inout_detached(
            &XNonce::from(container.header.manifest_nonce()),
            &container.header.manifest_aad().unwrap(),
            (&mut manifest[..]).into(),
        )
        .unwrap();
    let manifest_start = CONTENT_CONTAINER_HEADER_BYTES;
    let manifest_end = manifest_start + manifest.len();
    encrypted[manifest_start..manifest_end].copy_from_slice(&manifest);
    encrypted[manifest_end..manifest_end + tag.len()].copy_from_slice(tag.as_slice());

    let mut output = Vec::new();
    let error = decrypt_content_container_to_staging(
        &mut Cursor::new(encrypted),
        &mut output,
        container.content_key(),
    )
    .unwrap_err();
    assert!(matches!(error, ContentCryptoError::PlaintextHashMismatch));
    assert_eq!(output, plaintext);
}

#[test]
fn malformed_lengths_and_output_position_fail_closed() {
    let plaintext = b"length checked";
    let (container, encrypted) = encrypt(plaintext);

    let mut trailing = encrypted.clone();
    trailing.push(0);
    let error = decrypt_error(trailing, container.content_key());
    assert!(matches!(error, ContentCryptoError::TrailingCiphertext));

    let mut truncated = encrypted;
    truncated.pop();
    let error = decrypt_error(truncated, container.content_key());
    assert!(matches!(error, ContentCryptoError::TruncatedCiphertext));

    let mut source = Cursor::new(plaintext);
    let mut destination = Cursor::new(Vec::new());
    let error = encrypt_content_container(
        &mut source,
        plaintext.len() as u64 + 1,
        &mut destination,
        &mut PatternEntropy(1),
    )
    .unwrap_err();
    assert!(matches!(error, ContentCryptoError::PlaintextSizeMismatch));

    let mut source = Cursor::new(plaintext);
    let mut destination = Cursor::new(vec![0]);
    destination.set_position(1);
    let error = encrypt_content_container(
        &mut source,
        plaintext.len() as u64,
        &mut destination,
        &mut PatternEntropy(1),
    )
    .unwrap_err();
    assert!(matches!(error, ContentCryptoError::OutputNotAtStart));
}

#[test]
fn cancellation_stops_before_the_next_authenticated_chunk() {
    let plaintext = vec![0x5a; CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 19];
    let (container, encrypted) = encrypt(&plaintext);
    let cancelled = AtomicBool::new(false);
    let mut output = CancelAfterFirstWrite {
        bytes: Vec::new(),
        cancelled: &cancelled,
    };

    let error = decrypt_content_container_to_staging_cancellable(
        &mut Cursor::new(encrypted),
        &mut output,
        container.content_key(),
        &cancelled,
    )
    .unwrap_err();

    assert!(matches!(error, ContentCryptoError::Cancelled));
    assert_eq!(output.bytes.len(), CONTENT_CHUNK_PLAINTEXT_BYTES as usize);
}

#[test]
fn destination_write_failure_never_reports_verified_content() {
    let plaintext = vec![0x5a; CONTENT_CHUNK_PLAINTEXT_BYTES as usize + 19];
    let (container, encrypted) = encrypt(&plaintext);
    let mut destination = FailAfterBytes {
        remaining: CONTENT_CHUNK_PLAINTEXT_BYTES as usize,
    };

    let error = decrypt_content_container_to_staging(
        &mut Cursor::new(encrypted),
        &mut destination,
        container.content_key(),
    )
    .unwrap_err();

    assert!(matches!(error, ContentCryptoError::Io(_)));
}

struct CancelAfterFirstWrite<'a> {
    bytes: Vec<u8>,
    cancelled: &'a AtomicBool,
}

impl Write for CancelAfterFirstWrite<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.bytes.extend_from_slice(buffer);
        self.cancelled.store(true, Ordering::Release);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct FailAfterBytes {
    remaining: usize,
}

impl Write for FailAfterBytes {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::Error::new(io::ErrorKind::StorageFull, "disk full"));
        }
        let written = self.remaining.min(buffer.len());
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encrypt(plaintext: &[u8]) -> (hub_crypto::EncryptedContent, Vec<u8>) {
    encrypt_with_entropy(plaintext, 1)
}

fn encrypt_with_entropy(
    plaintext: &[u8],
    entropy_marker: u8,
) -> (hub_crypto::EncryptedContent, Vec<u8>) {
    let mut source = Cursor::new(plaintext);
    let mut destination = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container(
        &mut source,
        plaintext.len() as u64,
        &mut destination,
        &mut PatternEntropy(entropy_marker),
    )
    .unwrap();
    (encrypted, destination.into_inner())
}

fn assert_authentication_failure(
    encrypted: Vec<u8>,
    content_key: &ContentKey,
    output_stays_empty: bool,
) {
    let mut output = Vec::new();
    let error =
        decrypt_content_container_to_staging(&mut Cursor::new(encrypted), &mut output, content_key)
            .unwrap_err();
    assert!(matches!(error, ContentCryptoError::AuthenticationFailed));
    if output_stays_empty {
        assert!(output.is_empty());
    }
}

fn decrypt_error(encrypted: Vec<u8>, content_key: &ContentKey) -> ContentCryptoError {
    decrypt_content_container_to_staging(&mut Cursor::new(encrypted), &mut Vec::new(), content_key)
        .unwrap_err()
}
