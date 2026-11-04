//! Request encryption fixed fixtures, immutable retries and accepted epoch variants.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::mailbox::ids::StoreId;
use hub_core::mailbox::request::RequestBootstrap;
use hub_core::mailbox::request::RequestEntry;
use hub_core::mailbox::request::RequestPlain;
use hub_core::wire::Ed25519Signature;
use zeroize::Zeroizing;

use super::*;
use crate::RootSigningKey;

pub(super) fn store() -> StoreId {
    StoreId::from_bytes([0x11; 16])
}

pub(super) fn fixture(epoch: u32) -> (RequestPlain, RequestBootstrap, MailboxSecret) {
    let (mut request, _, _) = super::contact_tests::fixture();
    let root = RootSigningKey::from_seed(Zeroizing::new([0x44; 32]));
    let secret = MailboxSecret::from_bytes(Zeroizing::new([0x55; 32]));
    request.recipient = root.account_id();
    let sender = MailboxSigningKey::from_seed(Zeroizing::new([7; 32]));
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.signature = sender
        .sign_persistent(
            PersistentDomain::Ticket,
            &[request.sender.as_bytes(), request.recipient.as_bytes()],
            &ticket.unsigned_bytes().unwrap(),
        )
        .unwrap();
    request.ext.mailbox.as_mut().unwrap().reply_ticket =
        CanonicalBytes::from_value(&ticket).unwrap();
    request.signature = sender
        .sign_persistent(
            PersistentDomain::Request,
            &[request.sender.as_bytes()],
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let bootstrap = root
        .sign_mailbox_request_bootstrap(RequestBootstrap {
            epoch,
            request_key: secret.request_key(epoch).unwrap().public_key().into_bytes(),
            copy_key: *secret.request_copy_key(epoch).unwrap(),
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&RequestEntry {
                    store_id: store(),
                    entry_id: secret
                        .request_entry(
                            store(),
                            hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
                            epoch,
                        )
                        .unwrap(),
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            invitation_token: *secret.invitation(epoch).unwrap(),
            authority_access_hash: [8; 32],
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap();
    (request, bootstrap, secret)
}

#[test]
fn request_retry_is_exact_and_epoch_variants_preserve_signed_plaintext() {
    let (request, bootstrap, secret) = fixture(300);
    let exact = encode_canonical_body(&request).unwrap();
    let header = request_header(&bootstrap, store(), &request).unwrap();
    let header_bytes = encode_canonical_body(&header).unwrap();
    let first = seal_request(&bootstrap, store(), &header_bytes, &exact, &[0x66; 32]).unwrap();
    let retry = seal_request(&bootstrap, store(), &header_bytes, &exact, &[0x66; 32]).unwrap();
    assert_eq!(
        encode_canonical_body(&first).unwrap(),
        encode_canonical_body(&retry).unwrap()
    );
    assert_eq!(first.ciphertext.len(), 4096);
    assert!(first.ext.unknown.is_empty());
    assert_eq!(header.not_after, request.created_at + REQUEST_LIFETIME_MS);
    let receiver = RequestReceiver::derive(
        &secret,
        store(),
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        300,
        request.recipient,
    )
    .unwrap();
    assert_eq!(receiver.open(&first).unwrap().as_slice(), exact);
    let mut untrusted_extension = first.clone();
    untrusted_extension.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    assert_eq!(
        receiver.open(&untrusted_extension).unwrap().as_slice(),
        exact
    );
    untrusted_extension.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    assert_eq!(
        receiver.open(&untrusted_extension),
        Err(crate::CryptoError::UnsupportedMailboxBody)
    );
    let (same_request, later, _) = fixture(301);
    assert_eq!(encode_canonical_body(&same_request).unwrap(), exact);
    let later_header = request_header(&later, store(), &request).unwrap();
    assert_eq!(later_header.not_after, header.not_after);
    assert_ne!(later_header.copy_id, header.copy_id);
    let variant = seal_request(
        &later,
        store(),
        &encode_canonical_body(&later_header).unwrap(),
        &exact,
        &[0x66; 32],
    )
    .unwrap();
    assert_ne!(first.enc, variant.enc);
    assert!(receiver.open(&variant).is_err());
    let later_receiver = RequestReceiver::derive(
        &secret,
        store(),
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        301,
        request.recipient,
    )
    .unwrap();
    assert_eq!(later_receiver.open(&variant).unwrap().as_slice(), exact);
}

#[test]
fn request_header_rejects_zero_identity_overflow_and_unverified_bootstrap() {
    let (mut request, mut bootstrap, _) = fixture(300);
    request.request_id = [0; 16];
    assert!(request_header(&bootstrap, store(), &request).is_err());
    request.request_id = [12; 16];
    request.created_at = u64::MAX;
    assert!(request_header(&bootstrap, store(), &request).is_err());
    request.created_at = 5000;
    bootstrap.root_signature = Ed25519Signature::from_bytes([0; 64]);
    assert!(request_header(&bootstrap, store(), &request).is_err());
}
