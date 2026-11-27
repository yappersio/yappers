//! Test-only callers. Session construction here is confined to the vault test
//! module: production callers can obtain RootVaultSession only by vault unlock.
//! Fixed vectors were generated independently with Python hashlib/HMAC-SHA256,
//! PyNaCl Ed25519/XChaCha20-Poly1305 and BLAKE3, not the implementation under test.
use super::RootVaultSession;
use crate::{
    AccountMnemonic, CryptoError, EntropyError, EntropySource,
    account_backup::{
        ACCOUNT_BACKUP_PAD_BUCKET_BYTES, AccountBackupCryptoError, PAD_HEADER_BYTES,
        verify_account_backup,
    },
};
use data_encoding::HEXLOWER;
use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_AAD_DOMAIN, ACCOUNT_BACKUP_FRAMING_VERSION, ACCOUNT_BACKUP_HEADER_BYTES,
        ACCOUNT_BACKUP_TAG_BYTES, AccountBackupFormatError, AccountBackupVersion,
        MAX_ACCOUNT_BACKUP_BYTES, decode_account_backup, encode_account_backup,
    },
    codec::encode_canonical_body,
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, DeviceId},
    wire::Ed25519PublicKey,
};
use std::time::Instant;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const OTHER_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const KEY_HEX: &str = "174c416ddad2a7e7b25bc46d1e61f503aa429687c6c10cbb264177cfb9d25da5";
const AAD_HEX: &str = "6875622e6163636f756e742d6261636b75702d6161642e763101482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f1011121314151617908004";
const TRANSCRIPT_HEX: &str = "4855425349470000001f6875622e6163636f756e742d6261636b75702d7369676e61747572652e76310001002a0000007f01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516179080040c7f56b3fd31a6b477b17a06bf02df82774d55513363e254f96b3ad8a7a285b8";
const CIPHERTEXT_HASH_HEX: &str =
    "0c7f56b3fd31a6b477b17a06bf02df82774d55513363e254f96b3ad8a7a285b8";
/// Fixed whole-file vector of the current framing, header and padding included. Any deliberate
/// format change updates this vector in the same commit.
const CURRENT_FORMAT_HEX: &str =
    include_str!("../../../testdata/wire-v1/account-backup-framed-v1.hex");

fn session(words: &str) -> RootVaultSession {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    RootVaultSession {
        mnemonic,
        root,
        unlocked_at: Instant::now(),
    }
}
fn version(counter: u64, device: u8) -> AccountBackupVersion {
    AccountBackupVersion {
        counter,
        author_device_id: DeviceId::from_bytes([device; 32]),
    }
}
fn sealed(root: &RootVaultSession) -> Vec<u8> {
    root.seal_account_backup(version(9, 33), 7, b"account-state", &mut VectorNonce)
        .unwrap()
}
struct VectorNonce;
impl EntropySource for VectorNonce {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        assert_eq!(destination.len(), 24);
        for (index, byte) in destination.iter_mut().enumerate() {
            *byte = index as u8;
        }
        Ok(())
    }
}
struct NoEntropy;
impl EntropySource for NoEntropy {
    fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
        panic!("oversize must be refused before entropy or ciphertext allocation");
    }
}

#[test]
fn a_padded_export_pins_domains_codec_aead_and_root_signature() {
    let root = session(WORDS);
    assert_eq!(
        HEXLOWER.encode(&root.account_backup_key().unwrap()[..]),
        KEY_HEX
    );
    let blob = root
        .seal_account_backup(version(9, 33), 7, b"account-state", &mut VectorNonce)
        .unwrap();
    let verified = verify_account_backup(&blob, root.root().account_id()).unwrap();
    // SEC-8: the owner stays in the clear before decryption, because the
    // restore path selects the account and pending vault from it; the
    // payload length is a bucket, not the exact snapshot size.
    assert_eq!(
        verified.envelope().unsigned.metadata.owner,
        root.root().account_id()
    );
    assert_eq!(
        verified.envelope().unsigned.metadata.ciphertext_len as usize,
        ACCOUNT_BACKUP_PAD_BUCKET_BYTES + ACCOUNT_BACKUP_TAG_BYTES
    );
    assert_eq!(
        HEXLOWER.encode(blake3::hash(verified.ciphertext()).as_bytes()),
        CIPHERTEXT_HASH_HEX,
    );
    assert_eq!(
        HEXLOWER.encode(
            &signature_preimage(
                SignatureDomain::AccountBackup,
                &encode_canonical_body(&verified.envelope().unsigned).unwrap()
            )
            .unwrap()
        ),
        TRANSCRIPT_HEX,
    );
    let mut aad = ACCOUNT_BACKUP_AAD_DOMAIN.to_vec();
    aad.extend(encode_canonical_body(&verified.envelope().unsigned.metadata).unwrap());
    assert_eq!(HEXLOWER.encode(&aad), AAD_HEX);
    assert_eq!(
        &root.open_account_backup(&blob).unwrap()[..],
        b"account-state"
    );
    assert_ne!(
        &root.account_backup_key().unwrap()[..],
        root.mnemonic
            .derive_recovery_material()
            .unwrap()
            .capability()
            .as_bytes(),
    );
}

/// The whole current file is pinned: the magic's framing version, the signed envelope and the
/// padded ciphertext cannot change without breaking this test.
#[test]
fn the_current_framed_backup_is_pinned_by_a_fixed_vector() {
    let root = session(WORDS);
    let fixed = HEXLOWER
        .decode(CURRENT_FORMAT_HEX.trim().as_bytes())
        .unwrap();
    let blob = sealed(&root);
    assert_eq!(blob, fixed);
    assert_eq!(blob[7], ACCOUNT_BACKUP_FRAMING_VERSION);
    assert_eq!(
        &root.open_account_backup(&fixed).unwrap()[..],
        b"account-state"
    );
}

#[test]
#[ignore = "manual account backup vector regeneration"]
fn print_current_framed_backup_vector() {
    std::fs::write(
        std::env::var_os("HUB_GOLDEN_OUTPUT").unwrap(),
        HEXLOWER.encode(&sealed(&session(WORDS))),
    )
    .unwrap();
}

/// Any plaintext framing other than this build's is refused. A past build's byte is not a
/// special historical case; it is simply another version this build does not read.
#[test]
fn any_other_plaintext_framing_is_refused() {
    let root = session(WORDS);
    let mut other = sealed(&root);
    other[7] = 0;
    assert_eq!(
        decode_account_backup(&other).err().unwrap(),
        AccountBackupFormatError::Invalid
    );
}

/// A framing byte past this build's is a newer app's file, not damage.
#[test]
fn a_newer_plaintext_framing_asks_for_an_update() {
    let root = session(WORDS);
    let mut newer = sealed(&root);
    newer[7] = ACCOUNT_BACKUP_FRAMING_VERSION + 1;
    assert_eq!(
        decode_account_backup(&newer).err().unwrap(),
        AccountBackupFormatError::NeedsNewerApp
    );
}

/// An AEAD this build does not know is a newer app's backup, not a corrupt one.
#[test]
fn an_unknown_aead_asks_for_an_update() {
    let root = session(WORDS);
    let blob = sealed(&root);
    let parts = decode_account_backup(&blob).unwrap();
    let mut unknown = parts.envelope.unsigned.metadata.clone();
    unknown.aead = 2;
    let original = postcard::to_allocvec(&parts.envelope.unsigned.metadata).unwrap();
    let altered = postcard::to_allocvec(&unknown).unwrap();
    assert_eq!(original.len(), altered.len());
    let offset = original
        .iter()
        .zip(altered.iter())
        .position(|(original, altered)| original != altered)
        .unwrap();
    let mut file = blob.clone();
    file[ACCOUNT_BACKUP_HEADER_BYTES + offset] = 2;
    assert_eq!(
        decode_account_backup(&file).err().unwrap(),
        AccountBackupFormatError::NeedsNewerApp
    );
}

#[test]
fn wrong_owner_wrong_words_and_typed_signer_identity_are_rejected() {
    let root = session(WORDS);
    let blob = sealed(&root);
    assert!(matches!(
        verify_account_backup(&blob, AccountId::from_bytes([9; 32])),
        Err(AccountBackupCryptoError::OwnerMismatch),
    ));
    let other = session(OTHER_WORDS);
    assert!(matches!(
        other.open_account_backup(&blob),
        Err(AccountBackupCryptoError::OwnerMismatch)
    ));
    let mut unsigned = decode_account_backup(&blob).unwrap().envelope.unsigned;
    unsigned.metadata.owner = other.root().account_id();
    assert!(matches!(
        root.root().sign_account_backup(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    // A valid signature cannot make a different seed-derived encryption key open it.
    let admitted = verify_account_backup(&blob, root.root().account_id()).unwrap();
    let mut aad = ACCOUNT_BACKUP_AAD_DOMAIN.to_vec();
    aad.extend(encode_canonical_body(&admitted.envelope().unsigned.metadata).unwrap());
    assert!(
        crate::provider::open_payload(
            &other.account_backup_key().unwrap(),
            &admitted.envelope().unsigned.metadata.nonce,
            admitted.ciphertext(),
            &aad,
        )
        .is_err()
    );
}

#[test]
fn tampering_and_wrong_signature_domain_fail_public_verification() {
    let root = session(WORDS);
    let blob = sealed(&root);
    let owner = root.root().account_id();
    let parts = decode_account_backup(&blob).unwrap();
    for offset in [ACCOUNT_BACKUP_HEADER_BYTES + 1, blob.len() - 1] {
        let mut altered = blob.clone();
        altered[offset] ^= 1;
        assert!(verify_account_backup(&altered, owner).is_err());
    }
    let mut envelope = parts.envelope.clone();
    envelope.unsigned.metadata.backup_version.counter += 1;
    let altered = encode_account_backup(&envelope, parts.ciphertext).unwrap();
    assert!(verify_account_backup(&altered, owner).is_err());
    let wrong_domain = signature_preimage(
        SignatureDomain::FriendRecoveryRead,
        &encode_canonical_body(&parts.envelope.unsigned).unwrap(),
    )
    .unwrap();
    assert!(
        crate::provider::verify_strict(
            Ed25519PublicKey::from_bytes(*owner.as_bytes()),
            &wrong_domain,
            parts.envelope.root_signature,
        )
        .is_err()
    );
}

#[test]
fn root_resigned_nonce_version_and_schema_still_require_the_exact_original_aad() {
    let root = session(WORDS);
    let blob = sealed(&root);
    let parts = decode_account_backup(&blob).unwrap();
    for field in 0..3 {
        let mut unsigned = parts.envelope.unsigned.clone();
        match field {
            0 => unsigned.metadata.nonce[0] ^= 1,
            1 => unsigned.metadata.backup_version.counter += 1,
            _ => unsigned.metadata.payload_schema += 1,
        }
        let envelope = root.root().sign_account_backup(unsigned).unwrap();
        let altered = encode_account_backup(&envelope, parts.ciphertext).unwrap();
        verify_account_backup(&altered, root.root().account_id()).unwrap();
        assert!(matches!(
            root.open_account_backup(&altered),
            Err(AccountBackupCryptoError::Crypto(
                CryptoError::PayloadDecryptionFailed
            )),
        ));
    }
}

#[test]
fn fresh_entropy_changes_export_and_entropy_failure_does_not_produce_a_blob() {
    struct Nonce(u8);
    impl EntropySource for Nonce {
        fn fill(&mut self, out: &mut [u8]) -> Result<(), EntropyError> {
            out.fill(self.0);
            Ok(())
        }
    }
    struct Failed;
    impl EntropySource for Failed {
        fn fill(&mut self, _: &mut [u8]) -> Result<(), EntropyError> {
            Err(EntropyError::Unavailable)
        }
    }
    let root = session(WORDS);
    let a = root
        .seal_account_backup(version(9, 33), 7, b"state", &mut Nonce(1))
        .unwrap();
    let b = root
        .seal_account_backup(version(9, 33), 7, b"state", &mut Nonce(2))
        .unwrap();
    assert_ne!(a, b);
    assert_eq!(&root.open_account_backup(&a).unwrap()[..], b"state");
    assert!(matches!(
        root.seal_account_backup(version(10, 33), 7, b"state", &mut Failed),
        Err(AccountBackupCryptoError::Crypto(
            CryptoError::EntropyUnavailable
        )),
    ));
}

/// SEC-8: two snapshots in one size bucket produce files of one ciphertext
/// length, and each opens to exactly its own bytes.
#[test]
fn snapshots_in_one_bucket_have_one_length_and_open_exactly() {
    let root = session(WORDS);
    let short = b"state";
    let long = vec![0x5a; 1_000];
    let mut lengths = Vec::new();
    for payload in [short.as_slice(), long.as_slice()] {
        let blob = root
            .seal_account_backup(version(9, 33), 7, payload, &mut VectorNonce)
            .unwrap();
        let parts = decode_account_backup(&blob).unwrap();
        assert_eq!(
            parts.envelope.unsigned.metadata.ciphertext_len as usize,
            ACCOUNT_BACKUP_PAD_BUCKET_BYTES + ACCOUNT_BACKUP_TAG_BYTES
        );
        assert_eq!(&root.open_account_backup(&blob).unwrap()[..], payload);
        lengths.push(blob.len());
    }
    assert_eq!(lengths[0], lengths[1]);
}

#[test]
fn entire_encoded_file_boundary_is_exact_and_oversize_precedes_allocation() {
    let root = session(WORDS);
    let fixed = sealed(&root);
    let mut envelope = decode_account_backup(&fixed).unwrap().envelope;
    // Near the maximum, ciphertext_len has a four-byte Postcard varint.
    envelope.unsigned.metadata.ciphertext_len = (MAX_ACCOUNT_BACKUP_BYTES - 512) as u32;
    let envelope_len = encode_canonical_body(&envelope).unwrap().len();
    let plaintext_len = MAX_ACCOUNT_BACKUP_BYTES
        - ACCOUNT_BACKUP_HEADER_BYTES
        - envelope_len
        - ACCOUNT_BACKUP_TAG_BYTES
        - PAD_HEADER_BYTES;
    let plaintext = vec![0x42; plaintext_len];
    let blob = root
        .seal_account_backup(version(9, 33), 7, &plaintext, &mut VectorNonce)
        .unwrap();
    assert_eq!(blob.len(), MAX_ACCOUNT_BACKUP_BYTES);
    assert_eq!(
        &root.open_account_backup(&blob).unwrap()[..],
        &plaintext[..]
    );
    let oversized = vec![0x42; plaintext_len + 1];
    assert!(
        root.seal_account_backup(version(9, 33), 7, &oversized, &mut NoEntropy)
            .is_err()
    );
    let oversized_file = vec![0; MAX_ACCOUNT_BACKUP_BYTES + 1];
    assert!(decode_account_backup(&oversized_file).is_err());
}

#[test]
fn malformed_length_noncanonical_and_newer_file_version_are_typed() {
    let root = session(WORDS);
    let blob = sealed(&root);
    let mut short = blob.clone();
    short.pop();
    assert!(decode_account_backup(&short).is_err());
    let mut trailing = blob.clone();
    trailing.push(0);
    assert!(decode_account_backup(&trailing).is_err());
    let mut malicious = blob.clone();
    malicious[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode_account_backup(&malicious).is_err());
    let mut newer = blob.clone();
    newer[7] = ACCOUNT_BACKUP_FRAMING_VERSION + 1;
    assert_eq!(
        decode_account_backup(&newer).err().unwrap(),
        AccountBackupFormatError::NeedsNewerApp
    );
    let mut noncanonical = blob.clone();
    // WireVersion 1 overlong varint, with a consistent framing length.
    noncanonical[12] = 0x81;
    noncanonical.insert(13, 0);
    noncanonical[8..12].copy_from_slice(&190u32.to_be_bytes());
    assert!(decode_account_backup(&noncanonical).is_err());
    let parts = decode_account_backup(&blob).unwrap();
    let mut unsigned = parts.envelope.unsigned;
    unsigned.metadata.ciphertext_len += 1;
    let resigned = root.root().sign_account_backup(unsigned).unwrap();
    assert!(encode_account_backup(&resigned, parts.ciphertext).is_err());
}

#[test]
fn approved_version_order_uses_counter_then_device_bytes() {
    assert!(version(10, 0) > version(9, 255));
    assert!(version(10, 2) > version(10, 1));
    assert_eq!(version(10, 2), version(10, 2));
}

#[test]
fn trust_statements_verify_only_under_the_grantors_root_and_exact_body() {
    use crate::account_backup::verify_backup_trust;
    use hub_core::{
        account_backup_buddy::BackupTrustUnsigned, codec::OpaqueExtensions, wire::WireVersion,
    };
    let owner = session(WORDS);
    let friend = session(OTHER_WORDS);
    let unsigned = BackupTrustUnsigned {
        version: WireVersion::new(),
        grantor: owner.root().account_id(),
        grantee: friend.root().account_id(),
        sequence: 1,
        granted: true,
        ext: OpaqueExtensions::default(),
    };
    let signed = owner.root().sign_backup_trust(unsigned.clone()).unwrap();
    verify_backup_trust(&signed).unwrap();
    // Nobody signs a statement in another account's name.
    assert!(matches!(
        friend.root().sign_backup_trust(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    ));
    for field in 0..3 {
        let mut altered = signed.clone();
        match field {
            0 => altered.unsigned.sequence += 1,
            1 => altered.unsigned.granted = false,
            _ => altered.unsigned.grantee = AccountId::from_bytes([7; 32]),
        }
        assert!(verify_backup_trust(&altered).is_err());
    }
}

#[test]
fn retrieve_freshness_allows_clock_skew() {
    use crate::account_backup::verify_backup_retrieve;
    use hub_core::{
        account_backup_buddy::{BACKUP_RETRIEVE_WINDOW_MS, BackupRetrieveUnsigned},
        ids::IrohEndpointId,
        limits::ALLOWED_CLOCK_SKEW_MS,
        wire::WireVersion,
    };
    let owner = session(WORDS);
    let holder = IrohEndpointId::from_bytes([2; 32]);
    let claimant = IrohEndpointId::from_bytes([3; 32]);
    let now = hub_core::time::unix_now_ms_saturating();
    let request = |expiry: u64| {
        owner
            .root()
            .sign_backup_retrieve(BackupRetrieveUnsigned {
                version: WireVersion::new(),
                owner: owner.root().account_id(),
                holder_endpoint_id: holder,
                claimant_endpoint_id: claimant,
                nonce: [5; 32],
                ext: hub_core::account_backup_buddy::BackupRetrieveExt {
                    expires_at_ms: Some(expiry),
                    ..Default::default()
                },
            })
            .unwrap()
    };
    let fast = request(now + ALLOWED_CLOCK_SKEW_MS / 2 + BACKUP_RETRIEVE_WINDOW_MS);
    verify_backup_retrieve(&fast, claimant, holder, now).unwrap();
    let slow = request(now.saturating_sub(ALLOWED_CLOCK_SKEW_MS / 2) + BACKUP_RETRIEVE_WINDOW_MS);
    verify_backup_retrieve(&slow, claimant, holder, now).unwrap();
    assert!(
        verify_backup_retrieve(
            &fast,
            claimant,
            holder,
            fast.unsigned.ext.expires_at_ms.unwrap() + ALLOWED_CLOCK_SKEW_MS + 1,
        )
        .is_err()
    );
}

#[test]
fn retrieve_requests_bind_the_owner_root_claimant_endpoint_and_holder() {
    use crate::account_backup::verify_backup_retrieve;
    use hub_core::{
        account_backup_buddy::BackupRetrieveUnsigned, ids::IrohEndpointId, wire::WireVersion,
    };
    let owner = session(WORDS);
    let holder = IrohEndpointId::from_bytes([2; 32]);
    let claimant = IrohEndpointId::from_bytes([3; 32]);
    let request = owner
        .root()
        .sign_backup_retrieve(BackupRetrieveUnsigned {
            version: WireVersion::new(),
            owner: owner.root().account_id(),
            holder_endpoint_id: holder,
            claimant_endpoint_id: claimant,
            nonce: [5; 32],
            ext: hub_core::account_backup_buddy::BackupRetrieveExt {
                expires_at_ms: Some(
                    hub_core::time::unix_now_ms_saturating()
                        + hub_core::account_backup_buddy::BACKUP_RETRIEVE_WINDOW_MS,
                ),
                ..Default::default()
            },
        })
        .unwrap();
    verify_backup_retrieve(
        &request,
        claimant,
        holder,
        hub_core::time::unix_now_ms_saturating(),
    )
    .unwrap();
    assert!(
        verify_backup_retrieve(
            &request,
            IrohEndpointId::from_bytes([4; 32]),
            holder,
            hub_core::time::unix_now_ms_saturating(),
        )
        .is_err()
    );
    assert!(
        verify_backup_retrieve(
            &request,
            claimant,
            IrohEndpointId::from_bytes([4; 32]),
            hub_core::time::unix_now_ms_saturating(),
        )
        .is_err()
    );
    // Only the owner's own root asks for its backup.
    assert!(
        verify_backup_retrieve(
            &request,
            claimant,
            holder,
            request.unsigned.ext.expires_at_ms.unwrap()
                + hub_core::limits::ALLOWED_CLOCK_SKEW_MS
                + 1,
        )
        .is_err(),
        "an old root-signed retrieve is not replayable once its window and the skew pass"
    );
    let other = session(OTHER_WORDS);
    let mut stolen = request.clone();
    stolen.unsigned.owner = other.root().account_id();
    assert!(
        verify_backup_retrieve(
            &stolen,
            claimant,
            holder,
            hub_core::time::unix_now_ms_saturating(),
        )
        .is_err()
    );
    let mut replayed = request.clone();
    replayed.unsigned.nonce = [6; 32];
    assert!(
        verify_backup_retrieve(
            &replayed,
            claimant,
            holder,
            hub_core::time::unix_now_ms_saturating(),
        )
        .is_err()
    );
}
