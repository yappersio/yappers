//! Request receiver rejects authenticated but inconsistent metadata and malformed padding.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedBytes;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::ids::AccountId;
use hub_core::mailbox::copy::Copy;
use hub_core::mailbox::copy::CopyHeader;
use hub_core::mailbox::ids::CopyId;
use hub_core::mailbox::ids::GrantId;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::request::RequestBootstrap;
use hub_core::wire::X25519PublicKey;
use zeroize::Zeroizing;

use super::*;
use crate::{CryptoError, provider};

fn raw_seal(bootstrap: &RequestBootstrap, header: &CopyHeader, plaintext: &[u8]) -> Copy {
    let store = super::request_seal_tests::store();
    let bytes = encode_canonical_body(header).unwrap();
    let mut seed = blake3::Hasher::new();
    seed.update(&bytes);
    seed.update(plaintext);
    let mut entropy = super::seal::RetryEntropy::new(Zeroizing::new(*seed.finalize().as_bytes()));
    let aad = tx("hub.mailbox.request-seal.v1", &[store.as_bytes(), &bytes]).unwrap();
    let (enc, ciphertext) = provider::seal_pairing_recovery_payload(
        X25519PublicKey::from_bytes(bootstrap.request_key),
        b"hub.mailbox.request-seal.v1",
        plaintext,
        &mut entropy,
        |_| Ok(aad),
    )
    .unwrap();
    Copy {
        header: CanonicalBytes::from_value(header).unwrap(),
        enc,
        ciphertext: BoundedBytes::new(ciphertext).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn request_rejects_wrong_store_entry_epoch_header_and_ciphertext_size() {
    let (request, bootstrap, secret) = super::request_seal_tests::fixture(300);
    let store = super::request_seal_tests::store();
    let header = request_header(&bootstrap, store, &request).unwrap();
    let exact = encode_canonical_body(&request).unwrap();
    let copy = seal_request(
        &bootstrap,
        store,
        &encode_canonical_body(&header).unwrap(),
        &exact,
        &[0x66; 32],
    )
    .unwrap();
    let receiver = RequestReceiver::derive(
        &secret,
        store,
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        300,
        request.recipient,
    )
    .unwrap();
    let other_store = RequestReceiver::derive(
        &secret,
        StoreId::from_bytes([0x12; 16]),
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        300,
        request.recipient,
    )
    .unwrap();
    assert!(other_store.open(&copy).is_err());
    let other_epoch = RequestReceiver::derive(
        &secret,
        store,
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        301,
        request.recipient,
    )
    .unwrap();
    assert!(other_epoch.open(&copy).is_err());
    let mut changed = copy.clone();
    let mut edited = header.clone();
    edited.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    assert!(matches!(
        seal_request(
            &bootstrap,
            store,
            &encode_canonical_body(&edited).unwrap(),
            &exact,
            &[0x66; 32],
        ),
        Err(CryptoError::SelectorMismatch)
    ));
    changed.header = CanonicalBytes::from_value(&edited).unwrap();
    assert!(matches!(
        receiver.open(&changed),
        Err(CryptoError::MailboxOpenFailed)
    ));
    edited = header.clone();
    edited.epoch += 1;
    changed.header = CanonicalBytes::from_value(&edited).unwrap();
    assert!(receiver.open(&changed).is_err());
    edited = header.clone();
    edited.grant_id = GrantId::from_bytes([9; 16]);
    changed.header = CanonicalBytes::from_value(&edited).unwrap();
    assert!(receiver.open(&changed).is_err());
    edited = header;
    edited.size_class = hub_core::mailbox::copy::SizeClass::KIB_1;
    changed.header = CanonicalBytes::from_value(&edited).unwrap();
    assert!(receiver.open(&changed).is_err());
    changed = copy;
    let mut ciphertext = changed.ciphertext.as_slice().to_vec();
    ciphertext.pop();
    changed.ciphertext = BoundedBytes::new(ciphertext).unwrap();
    assert!(receiver.open(&changed).is_err());
}

#[test]
fn authenticated_wrong_copy_id_deadline_recipient_and_wake_are_rejected() {
    let (mut request, bootstrap, secret) = super::request_seal_tests::fixture(300);
    let store = super::request_seal_tests::store();
    let header = request_header(&bootstrap, store, &request).unwrap();
    let receiver = RequestReceiver::derive(
        &secret,
        store,
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        300,
        request.recipient,
    )
    .unwrap();
    let plaintext =
        super::request_seal::frame_request(&encode_canonical_body(&request).unwrap()).unwrap();
    let mut changed = header.clone();
    changed.copy_id = CopyId::from_bytes([9; 32]);
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &changed, &plaintext))
            .is_err()
    );
    changed = header.clone();
    changed.not_after += 1;
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &changed, &plaintext))
            .is_err()
    );
    changed = header.clone();
    changed.wake = hub_core::mailbox::copy::Wake::NONE;
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &changed, &plaintext))
            .is_err()
    );
    request.recipient = AccountId::from_bytes([9; 32]);
    let wrong_recipient =
        super::request_seal::frame_request(&encode_canonical_body(&request).unwrap()).unwrap();
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &header, &wrong_recipient))
            .is_err()
    );
}

#[test]
fn authenticated_padding_length_and_unknown_critical_plaintext_are_safe_failures() {
    let (request, bootstrap, secret) = super::request_seal_tests::fixture(300);
    let store = super::request_seal_tests::store();
    let header = request_header(&bootstrap, store, &request).unwrap();
    let receiver = RequestReceiver::derive(
        &secret,
        store,
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        300,
        request.recipient,
    )
    .unwrap();
    let exact = encode_canonical_body(&request).unwrap();
    let mut plaintext = super::request_seal::frame_request(&exact).unwrap();
    *plaintext.last_mut().unwrap() = 1;
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &header, &plaintext))
            .is_err()
    );
    plaintext = super::request_seal::frame_request(&exact).unwrap();
    plaintext
        .get_mut(..4)
        .unwrap()
        .copy_from_slice(&3639_u32.to_be_bytes());
    assert!(
        receiver
            .open(&raw_seal(&bootstrap, &header, &plaintext))
            .is_err()
    );
    // Field 1 now occupies the existing final region. Add unknown critical field 11 inside that
    // region rather than appending a second region (which is malformed).
    let mut future_request = request;
    future_request.ext.unknown =
        postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 11, 1, 9])
            .unwrap()
            .unknown;
    let future = encode_canonical_body(&future_request).unwrap();
    let plaintext = super::request_seal::frame_request(&future).unwrap();
    assert_eq!(
        receiver.open(&raw_seal(&bootstrap, &header, &plaintext)),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}
