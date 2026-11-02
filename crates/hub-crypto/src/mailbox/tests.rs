//! Adjacent independent KDF/signature goldens and authenticated retry vectors.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use data_encoding::HEXLOWER;
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        copy::{CopyHeader, Inner},
        ids::{AllocationId, CopyId, GrantId, StoreId},
    },
};
use zeroize::Zeroizing;

use super::*;

fn store() -> StoreId {
    StoreId::from_bytes([0x11; 16])
}

#[test]
fn independent_hkdf_goldens_use_all_64_seed_bytes() {
    // Values independently produced using Python stdlib HMAC-SHA256 and TX framing.
    let seed = std::array::from_fn(|index| index as u8);
    let root = MailboxRootSecrets::derive(&seed, store()).unwrap();
    assert_eq!(
        HEXLOWER.encode(root.allocation().as_bytes()),
        "3563625e3f47cdeae92ac68f17e615a7d07f48295c4fbe9d88db93eb39ea5a51"
    );
    assert_eq!(
        HEXLOWER.encode(root.recovery_signing().export_seed().as_ref()),
        "aa9f18e9fa628d21d3a0e7daefa4daae0cab89f6e487862276b352d99bc2a8af"
    );
    let expected_ikm = HEXLOWER
        .decode(b"c12c1eb21ccf69a9f2c56e0ebe2d0beb2768529e4e4e6c066530196c0c5ad8aa")
        .unwrap();
    let expected_key =
        MailboxRecipientKey::from_ikm(Zeroizing::new(expected_ikm.try_into().unwrap()));
    assert_eq!(
        root.recovery_encryption().public_key(),
        expected_key.public_key()
    );
    let mut changed = seed;
    changed[63] ^= 1;
    assert_ne!(
        root.allocation(),
        MailboxRootSecrets::derive(&changed, store())
            .unwrap()
            .allocation()
    );
    assert_ne!(
        root.allocation(),
        MailboxRootSecrets::derive(&seed, StoreId::from_bytes([0x12; 16]))
            .unwrap()
            .allocation()
    );
    let slot = derive_slot_key(&[0x33; 32], store(), AllocationId::from_bytes([0x44; 32])).unwrap();
    assert_eq!(
        HEXLOWER.encode(slot.export_seed().as_ref()),
        "d5f5930b206d435e0e76b8bd80c60e6e0faf090284c19bfcc89a1691e9596782"
    );
}

mod mrs;

#[test]
fn identity_goldens_keep_u32be_revision_and_multibyte_code() {
    let actual = copy_id(&[0x55; 32], store(), &[0x22; 16], 300, 300).unwrap();
    assert_eq!(
        HEXLOWER.encode(actual.as_bytes()),
        "8faa9fa3f25fdd11c5124e367ecafdd75f988042666cb523dc9a85a8f9817719"
    );
    assert_eq!(
        HEXLOWER.encode(&receipt_logical_id(&[3, 2, 1, 9]).unwrap()),
        "c88e9bf55aa2a51148ffc8e9104715dc"
    );
    assert_ne!(
        actual,
        copy_id(&[0x55; 32], store(), &[0x22; 16], 301, 300).unwrap()
    );
    assert_ne!(
        actual,
        copy_id(&[0x55; 32], store(), &[0x22; 16], 300, 44).unwrap()
    );
}

#[test]
fn command_signature_golden_binds_all_inputs_and_extension_bytes() {
    // Independently signed using Python cryptography Ed25519.
    let key = MailboxSigningKey::from_seed(Zeroizing::new([0x33; 32]));
    let signature = key
        .sign_command(&[0x44; 32], &[0x66; 16], 300, &[3, 2, 1, 9])
        .unwrap();
    assert_eq!(
        HEXLOWER.encode(signature.as_bytes()),
        concat!(
            "5a5a4ff497ae2bf9574dbc96f23d085550389b3137c5f037ac5a2cdb08ff47100e",
            "78a2f4f6659863651c6961e9b601b11dc1f5913233acf12ab6ded4ae1b7302"
        )
    );
    verify_command(
        key.public_key(),
        &[0x44; 32],
        &[0x66; 16],
        300,
        &[3, 2, 1, 9],
        signature,
    )
    .unwrap();
    for (exporter, request, kind, body) in [
        ([0x45; 32], [0x66; 16], 300, vec![3, 2, 1, 9]),
        ([0x44; 32], [0x67; 16], 300, vec![3, 2, 1, 9]),
        ([0x44; 32], [0x66; 16], 44, vec![3, 2, 1, 9]),
        ([0x44; 32], [0x66; 16], 300, vec![3, 2, 1, 8]),
    ] {
        assert!(
            verify_command(
                key.public_key(),
                &exporter,
                &request,
                kind,
                &body,
                signature
            )
            .is_err()
        );
    }
    assert!(
        key.sign_command(
            &[1; 32],
            &[0; 16],
            hub_core::mailbox::ops::FrameKind::DESCRIBE.code(),
            &[]
        )
        .is_err()
    );
}

fn header(class: u16) -> CopyHeader {
    CopyHeader {
        copy_id: CopyId::from_bytes([1; 32]),
        grant_id: GrantId::from_bytes([2; 16]),
        epoch: 300,
        not_after: 9000,
        wake: hub_core::mailbox::copy::Wake::NONE,
        size_class: hub_core::mailbox::copy::SizeClass::from_code(class).unwrap(),
        ext: Default::default(),
    }
}

fn inner(bytes: usize) -> Vec<u8> {
    encode_canonical_body(&Inner {
        kind: hub_core::mailbox::copy::InnerKind::TICKET_EXCHANGE,
        not_after: 9000,
        authority: None,
        artifact: BoundedBytes::new(vec![7; bytes]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

#[test]
fn retry_seal_is_identical_and_header_extensions_are_bound() {
    let key = MailboxRecipientKey::from_ikm(Zeroizing::new([8; 32]));
    let mut encoded = encode_canonical_body(&header(0)).unwrap();
    encoded.extend_from_slice(&[3, 2, 1, 9]);
    let with_ext = decode_canonical_body::<CopyHeader>(&encoded).unwrap();
    assert_eq!(encode_canonical_body(&with_ext).unwrap(), encoded);
    let inner = inner(24);
    let first = seal_outer(key.public_key(), store(), &encoded, &inner, &[4; 32]).unwrap();
    let retry = seal_outer(key.public_key(), store(), &encoded, &inner, &[4; 32]).unwrap();
    assert_eq!(first, retry);
    assert_eq!(first.ciphertext.len(), 1024);
    assert_eq!(
        open_outer(&key, store(), &encoded, &first)
            .unwrap()
            .exact_bytes(),
        inner
    );
    let without_ext = encode_canonical_body(&header(0)).unwrap();
    assert!(open_outer(&key, store(), &without_ext, &first).is_err());
    assert!(open_outer(&key, StoreId::from_bytes([0x12; 16]), &encoded, &first).is_err());
    assert_ne!(
        first,
        seal_outer(key.public_key(), store(), &encoded, &inner, &[5; 32]).unwrap()
    );
    let mut next_header = with_ext;
    next_header.epoch += 1;
    let next_header = encode_canonical_body(&next_header).unwrap();
    let changed = seal_outer(key.public_key(), store(), &next_header, &inner, &[4; 32]).unwrap();
    assert_ne!(first, changed);
    assert_eq!(
        open_outer(&key, store(), &next_header, &changed)
            .unwrap()
            .exact_bytes(),
        inner
    );
}

#[test]
fn largest_artifact_fits_top_class_and_deadline_cannot_change() {
    let key = MailboxRecipientKey::from_ikm(Zeroizing::new([8; 32]));
    let inner = inner(267662);
    let encoded = encode_canonical_body(&header(5)).unwrap();
    let sealed = seal_outer(key.public_key(), store(), &encoded, &inner, &[4; 32]).unwrap();
    assert_eq!(sealed.ciphertext.len(), 278528);
    assert_eq!(
        open_outer(&key, store(), &encoded, &sealed)
            .unwrap()
            .exact_bytes(),
        inner
    );
    let too_small = encode_canonical_body(&header(4)).unwrap();
    assert!(seal_outer(key.public_key(), store(), &too_small, &inner, &[4; 32]).is_err());
    let mut renewed = header(5);
    renewed.not_after += 1;
    assert!(
        seal_outer(
            key.public_key(),
            store(),
            &encode_canonical_body(&renewed).unwrap(),
            &inner,
            &[4; 32]
        )
        .is_err()
    );
}

struct FixedEntropy;
impl crate::EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), crate::EntropyError> {
        destination.fill(9);
        Ok(())
    }
}

#[test]
fn authority_page_authenticates_identity_order_and_plaintext_hash() {
    let context = RecordPageContext {
        store: store(),
        record_id: &[2; 32],
        index: 0,
        count: 2,
        plaintext_hash: &[3; 32],
    };
    let encoded = seal_authority_page(&[1; 32], &context, b"page", &mut FixedEntropy).unwrap();
    let plaintext = open_authority_page(&[1; 32], &context, &encoded).unwrap();
    assert_eq!(plaintext.as_slice(), b"page");
    for changed in [
        RecordPageContext {
            index: 1,
            ..context
        },
        RecordPageContext {
            plaintext_hash: &[4; 32],
            ..context
        },
        RecordPageContext {
            record_id: &[4; 32],
            ..context
        },
    ] {
        assert!(matches!(
            open_authority_page(&[1; 32], &changed, &encoded),
            Err(CryptoError::MailboxOpenFailed)
        ));
    }
    assert_ne!(
        record_digest([b"a".as_slice(), b"bc"]).unwrap(),
        record_digest([b"ab".as_slice(), b"c"]).unwrap()
    );
}

#[test]
fn root_verification_is_account_and_domain_bound() {
    let key = MailboxSigningKey::from_seed(Zeroizing::new([7; 32]));
    let account = AccountId::from_bytes(key.public_key().into_bytes());
    let signature = key
        .sign_persistent(
            PersistentDomain::RequestBootstrap,
            &[account.as_bytes()],
            b"bootstrap",
        )
        .unwrap();
    verify_request_bootstrap(account, b"bootstrap", signature).unwrap();
    assert!(verify_device_certificate(account, b"bootstrap", signature).is_err());
    assert!(
        verify_request_bootstrap(AccountId::from_bytes([8; 32]), b"bootstrap", signature).is_err()
    );
    assert!(
        key.sign_persistent(PersistentDomain::Ticket, &[], b"ticket")
            .is_err()
    );
}

#[test]
fn future_critical_header_returns_unsupported_not_corrupt() {
    let mut encoded = encode_canonical_body(&header(0)).unwrap();
    encoded.extend_from_slice(&[3, 3, 1, 9]);
    assert_eq!(
        retry_entropy(&[4; 32], store(), &encoded, &[5; 32]),
        Err(crate::CryptoError::UnsupportedMailboxBody)
    );
}
