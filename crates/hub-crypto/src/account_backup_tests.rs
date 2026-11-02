//! Test-only callers. Session construction here is confined to the vault test
//! module: production callers can obtain RootVaultSession only by vault unlock.
//! Fixed vectors were generated independently with Python hashlib/HMAC-SHA256,
//! PyNaCl Ed25519/XChaCha20-Poly1305 and BLAKE3, not the implementation under test.
use super::RootVaultSession;
use crate::{
    AccountMnemonic, CryptoError, EntropyError, EntropySource,
    account_backup::{AccountBackupCryptoError, verify_account_backup},
};
use data_encoding::HEXLOWER;
use hub_core::{
    account_backup::{
        ACCOUNT_BACKUP_AAD_DOMAIN, ACCOUNT_BACKUP_HEADER_BYTES, AccountBackupVersion,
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
const AAD_HEX: &str = "6875622e6163636f756e742d6261636b75702d6161642e763101482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171d";
const TRANSCRIPT_HEX: &str = "4855425349470000001f6875622e6163636f756e742d6261636b75702d7369676e61747572652e76310001002a0000007d01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171dbb78744b053ba9f890cb867cd2bfa0b60aa5b1987c1327f546557cc0b99d6f10";
const BLOB_HEX: &str = "48554241424b0001000000be01482ae61b521ff1718b53d552e2b8f9cdff820d30caaa9f63f0f1645931cb0b4b0921212121212121212121212121212121212121212121212121212121212121210701000102030405060708090a0b0c0d0e0f10111213141516171dbb78744b053ba9f890cb867cd2bfa0b60aa5b1987c1327f546557cc0b99d6f100059c564e6680bdc418d16cf9fd5acf5fb76bbe4ae0dffd514e1a953d5127e61f0be6d30e91096cc39d51139655dafa06219dd161a50582a8cb55ed92572d4ac05c4bfd17e9fa07f8eb5c67d88e3b72db83c0c62de8ee4b227190c4aa358";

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
fn independently_generated_export_vector_pins_domains_codec_aead_and_root_signature() {
    let root = session(WORDS);
    assert_eq!(
        HEXLOWER.encode(&root.account_backup_key().unwrap()[..]),
        KEY_HEX
    );
    let fixed = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
    let verified = verify_account_backup(&fixed, root.root().account_id()).unwrap();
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
        root.seal_account_backup(version(9, 33), 7, b"account-state", &mut VectorNonce)
            .unwrap(),
        fixed,
    );
    assert_eq!(
        &root.open_account_backup(&fixed).unwrap()[..],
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

#[test]
fn wrong_owner_wrong_words_and_typed_signer_identity_are_rejected() {
    let root = session(WORDS);
    let blob = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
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
    let blob = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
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
    let blob = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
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

#[test]
fn entire_encoded_file_boundary_is_exact_and_oversize_precedes_allocation() {
    let root = session(WORDS);
    let fixed = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
    let mut envelope = decode_account_backup(&fixed).unwrap().envelope;
    // Near the maximum, ciphertext_len has a four-byte Postcard varint.
    envelope.unsigned.metadata.ciphertext_len = (MAX_ACCOUNT_BACKUP_BYTES - 512) as u32;
    let envelope_len = encode_canonical_body(&envelope).unwrap().len();
    let plaintext_len = MAX_ACCOUNT_BACKUP_BYTES - ACCOUNT_BACKUP_HEADER_BYTES - envelope_len - 16;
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
fn malformed_length_noncanonical_and_unknown_file_version_are_rejected() {
    let blob = HEXLOWER.decode(BLOB_HEX.as_bytes()).unwrap();
    let mut short = blob.clone();
    short.pop();
    assert!(decode_account_backup(&short).is_err());
    let mut trailing = blob.clone();
    trailing.push(0);
    assert!(decode_account_backup(&trailing).is_err());
    let mut malicious = blob.clone();
    malicious[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(decode_account_backup(&malicious).is_err());
    let mut unknown = blob.clone();
    unknown[7] = 2;
    assert!(decode_account_backup(&unknown).is_err());
    let mut noncanonical = blob.clone();
    // WireVersion 1 overlong varint, with a consistent framing length.
    noncanonical[12] = 0x81;
    noncanonical.insert(13, 0);
    noncanonical[8..12].copy_from_slice(&190u32.to_be_bytes());
    assert!(decode_account_backup(&noncanonical).is_err());
    let parts = decode_account_backup(&blob).unwrap();
    let mut unsigned = parts.envelope.unsigned;
    unsigned.metadata.ciphertext_len += 1;
    let root = session(WORDS);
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
fn retrieve_requests_bind_the_owner_root_claimant_endpoint_and_holder() {
    use crate::account_backup::verify_backup_retrieve;
    use hub_core::{
        account_backup_buddy::BackupRetrieveUnsigned, codec::OpaqueExtensions, ids::IrohEndpointId,
        wire::WireVersion,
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
            ext: OpaqueExtensions::default(),
        })
        .unwrap();
    verify_backup_retrieve(&request, claimant, holder).unwrap();
    assert!(verify_backup_retrieve(&request, IrohEndpointId::from_bytes([4; 32]), holder).is_err());
    assert!(
        verify_backup_retrieve(&request, claimant, IrohEndpointId::from_bytes([4; 32])).is_err()
    );
    // Only the owner's own root asks for its backup.
    let other = session(OTHER_WORDS);
    let mut stolen = request.clone();
    stolen.unsigned.owner = other.root().account_id();
    assert!(verify_backup_retrieve(&stolen, claimant, holder).is_err());
    let mut replayed = request.clone();
    replayed.unsigned.nonce = [6; 32];
    assert!(verify_backup_retrieve(&replayed, claimant, holder).is_err());
}
