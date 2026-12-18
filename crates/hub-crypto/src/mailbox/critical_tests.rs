//! Correct signatures never grant rights for unknown critical extensions.

#![allow(clippy::unwrap_used)]

use hub_core::codec::CanonicalBytes;
use hub_core::codec::OpaqueExtensions;
use hub_core::mailbox::grants::AuthorityReadGrant;
use hub_core::mailbox::requests::RecordGet;
use hub_core::mailbox::requests::RecordReadProof;
use hub_core::mailbox::work::WorkOffer;
use hub_core::wire::Ed25519Signature;
use zeroize::Zeroizing;

use super::*;
use crate::{CryptoError, RootSigningKey};

fn critical() -> OpaqueExtensions {
    postcard::from_bytes(&[3, 3, 1, 9]).unwrap()
}

#[test]
fn typed_certificate_issue_and_verify_refuse_correctly_root_signed_critical_field() {
    let (root, _, mut certificate, _) = super::verification_tests::fixture();
    certificate.ext = critical();
    let unsigned = certificate.unsigned_bytes().unwrap();
    certificate.root_signature = root.sign_mailbox_bytes(
        &tx(
            "hub.mailbox.device-certificate.v1",
            &[root.account_id().as_bytes(), &unsigned],
        )
        .unwrap(),
    );
    verify_device_certificate(root.account_id(), &unsigned, certificate.root_signature).unwrap();
    assert!(matches!(
        verify_certificate(root.account_id(), &certificate),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    assert!(matches!(
        root.sign_mailbox_device_certificate(certificate),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn bootstrap_and_first_contact_refuse_critical_fields_after_valid_raw_signatures() {
    let (mut request, current, pin) = super::contact_tests::fixture();
    let root = RootSigningKey::from_seed(Zeroizing::new([9; 32]));
    let mut bootstrap = request
        .mailbox()
        .unwrap()
        .sender_bootstrap
        .decode()
        .unwrap();
    let locator = request.mailbox().unwrap().authority.decode().unwrap();
    bootstrap.ext.unknown = critical().unknown;
    let unsigned = bootstrap.unsigned_bytes().unwrap();
    bootstrap.root_signature = root.sign_mailbox_bytes(
        &tx(
            "hub.mailbox.request-bootstrap.v1",
            &[root.account_id().as_bytes(), &unsigned],
        )
        .unwrap(),
    );
    verify_request_bootstrap(root.account_id(), &unsigned, bootstrap.root_signature).unwrap();
    assert_eq!(
        verify_bootstrap_access(root.account_id(), &bootstrap, &locator, |_| Some(pin)),
        Err(CryptoError::UnsupportedMailboxBody)
    );
    assert!(matches!(
        root.sign_mailbox_request_bootstrap(bootstrap),
        Err(CryptoError::UnsupportedMailboxBody)
    ));

    request.ext.unknown = postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 11, 1, 9])
        .unwrap()
        .unknown;
    let unsigned = request.unsigned_bytes().unwrap();
    let device = MailboxSigningKey::from_seed(Zeroizing::new([7; 32]));
    request.signature = device
        .sign_persistent(
            PersistentDomain::Request,
            &[request.sender.as_bytes()],
            &unsigned,
        )
        .unwrap();
    verify_persistent(
        device.public_key(),
        PersistentDomain::Request,
        &[request.sender.as_bytes()],
        &unsigned,
        request.signature,
    )
    .unwrap();
    assert_eq!(
        verify_request_for_current_manifest(&request, request.recipient, &current, |_| Some(pin)),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}

#[test]
fn critical_read_grant_and_command_cannot_authorize_a_valid_signature() {
    let key = MailboxSigningKey::from_seed(Zeroizing::new([2; 32]));
    let id = authority_read_id(
        hub_core::mailbox::ids::AllocationId::from_bytes([0x44; 32]),
        key.public_key(),
    )
    .unwrap();
    let proof = RecordReadProof {
        grant_id: id,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let request = RecordGet {
        kind: hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        record_id: None,
        page_index: 0,
        read_proof: Some(CanonicalBytes::from_value(&proof).unwrap()),
        ext: Default::default(),
    };
    let mut signed = key
        .sign_record_get(id, request, &[4; 32], &[5; 16])
        .unwrap();
    let mut grant = AuthorityReadGrant {
        id,
        read_key: key.public_key().into_bytes(),
        revision: 1,
        state: hub_core::mailbox::grants::GrantState::ACTIVE,
        ext: critical(),
    };
    let proof = signed.read_proof.as_ref().unwrap().decode().unwrap();
    verify_command(
        key.public_key(),
        &[4; 32],
        &[5; 16],
        9,
        &signed.read_unsigned_bytes().unwrap(),
        proof.signature,
    )
    .unwrap();
    assert_eq!(
        verify_record_get(&grant, &signed, &[4; 32], &[5; 16]),
        Err(CryptoError::UnsupportedMailboxBody)
    );
    grant.ext = Default::default();
    signed.ext = critical();
    let mut proof = proof;
    proof.signature = key
        .sign_command(
            &[4; 32],
            &[5; 16],
            hub_core::mailbox::ops::FrameKind::RECORD_GET.code(),
            &signed.read_unsigned_bytes().unwrap(),
        )
        .unwrap();
    signed.read_proof = Some(CanonicalBytes::from_value(&proof).unwrap());
    assert_eq!(
        verify_record_get(&grant, &signed, &[4; 32], &[5; 16]),
        Err(CryptoError::UnsupportedMailboxBody)
    );
    assert!(matches!(
        key.sign_record_get(id, signed, &[4; 32], &[5; 16]),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn shared_authority_guard_rejects_correctly_signed_work_offer_critical_field() {
    let store = hub_core::mailbox::ids::StoreId::from_bytes([1; 16]);
    let key = MailboxSigningKey::from_seed(Zeroizing::new([2; 32]));
    let mut offer = WorkOffer {
        purpose: hub_core::mailbox::work::WorkPurpose::SIGNUP,
        entry_id: [0; 16],
        subject: [3; 32],
        body_hash: [4; 32],
        writer_endpoint: [5; 32],
        expires_at: 120000,
        bits: 0,
        nonce: [6; 16],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: critical(),
    };
    let unsigned = offer.unsigned_bytes().unwrap();
    offer.signature = key
        .sign_persistent(
            PersistentDomain::RequestWork,
            &[store.as_bytes()],
            &unsigned,
        )
        .unwrap();
    verify_persistent(
        key.public_key(),
        PersistentDomain::RequestWork,
        &[store.as_bytes()],
        &unsigned,
        offer.signature,
    )
    .unwrap();
    assert_eq!(
        crate::canonical::understood_body(&offer),
        Err(CryptoError::UnsupportedMailboxBody)
    );
}
