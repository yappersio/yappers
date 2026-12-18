//! Typed device issuers pin exact preimages and reject other actors or critical fields.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::ids::DeliveryId;
use hub_core::mailbox::receipt::DeviceReceipt;
use hub_core::mailbox::receipt::ReceiptEntry;
use hub_core::mailbox::receipt::ReceiptState;
use hub_core::mailbox::request::TicketExchange;
use hub_core::wire::Ed25519Signature;

#[test]
fn direct_request_without_signup_keeps_signature_and_current_device_checks() {
    let (_, device, _, _) = verification_tests::fixture();
    let (mut request, current, _) = contact_tests::fixture();
    let entry = current.id_body.active_devices.as_slice().first().unwrap();
    let card = device
        .sign_hub_card(hub_core::hub_card::HubCardUnsigned {
            version: hub_core::wire::WireVersion::new(),
            account_id: request.sender,
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: entry.iroh_endpoint_id,
            route: None,
            manifest_id: current.manifest_id,
            manifest_generation: current.id_body.generation,
            inline_manifest_proof: None,
            ext: Default::default(),
        })
        .unwrap();
    request.ext.direct_card = Some(
        hub_core::bounded::BoundedBytes::new(
            hub_core::codec::encode_canonical_body(&card).unwrap(),
        )
        .unwrap(),
    );
    assert!(
        device.sign_mailbox_request(request.clone()).is_err(),
        "ambiguous carrier"
    );
    request.ext.mailbox = None;
    request.ext.author_manifest_id = Some(current.manifest_id.into_bytes());
    let request = device.sign_mailbox_request(request).unwrap();
    verify_request_for_current_manifest(&request, request.recipient, &current, |_| None).unwrap();
    assert!(verify_live_request_signature(&request, request.sender).is_err());
    let mut changed = request.clone();
    changed.created_at += 1;
    assert!(verify_live_request_signature(&changed, changed.recipient).is_err());
    let mut revoked = current;
    revoked.id_body.active_devices = BoundedVec::new(Vec::new()).unwrap();
    assert!(
        verify_request_for_current_manifest(&request, request.recipient, &revoked, |_| None)
            .is_err()
    );
}

#[test]
fn request_and_exchange_issuance_match_independent_vectors() {
    let (root, device, _, _) = verification_tests::fixture();
    let (request, current, pin) = contact_tests::fixture();
    let request = device.sign_mailbox_request(request).unwrap();
    let (seed, _) = device.secret_parts();
    typed_vectors::check(
        "request",
        &seed,
        &[root.account_id().as_bytes()],
        &request.unsigned_bytes().unwrap(),
        request.signature,
    );
    verify_request_for_current_manifest(&request, request.recipient, &current, |_| Some(pin))
        .unwrap();
    let mut unanchored = request.clone();
    unanchored.ext.author_manifest_id = None;
    assert!(device.sign_mailbox_request(unanchored.clone()).is_err());
    // Even a correctly signed unsigned body without field 1 confers no first-contact rights.
    unanchored.signature = MailboxSigningKey::from_seed(seed.clone())
        .sign_persistent(
            PersistentDomain::Request,
            &[root.account_id().as_bytes()],
            &unanchored.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(
        verify_request_for_current_manifest(&unanchored, unanchored.recipient, &current, |_| Some(
            pin
        ))
        .is_err()
    );
    let exchange = device
        .sign_mailbox_ticket_exchange(TicketExchange {
            logical_id: DeliveryId::from_bytes([0x31; 16]),
            sender: request.sender,
            recipient: request.recipient,
            certificate: request.mailbox().unwrap().certificate.clone(),
            ticket: request.mailbox().unwrap().reply_ticket.clone(),
            authority: request.mailbox().unwrap().authority.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: postcard::from_bytes(&[3, 2, 1, 5]).unwrap(),
        })
        .unwrap();
    typed_vectors::check(
        "ticket-exchange",
        &seed,
        &[exchange.sender.as_bytes(), exchange.recipient.as_bytes()],
        &exchange.unsigned_bytes().unwrap(),
        exchange.signature,
    );
    verify_exchange_for_current_manifest(&exchange, exchange.recipient, &current, |_| Some(pin))
        .unwrap();
    let mut wrong_request = request.clone();
    wrong_request.sender = hub_core::ids::AccountId::from_bytes([0x32; 32]);
    assert!(device.sign_mailbox_request(wrong_request).is_err());
    let mut wrong_exchange = exchange.clone();
    wrong_exchange.recipient = hub_core::ids::AccountId::from_bytes([0x32; 32]);
    assert!(device.sign_mailbox_ticket_exchange(wrong_exchange).is_err());
    let mut critical_request = request;
    // Tag 9 carries a 32-byte incarnation. The one-byte value is
    // malformed there, but is opaque at an unassigned critical tag.
    let mut malformed = critical_request.clone();
    malformed.ext.unknown =
        postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 9, 1, 5])
            .unwrap()
            .unknown;
    assert!(matches!(
        device.sign_mailbox_request(malformed),
        Err(CryptoError::InvalidProtocolBody)
    ));
    critical_request.ext.unknown =
        postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 11, 1, 5])
            .unwrap()
            .unknown;
    assert!(matches!(
        device.sign_mailbox_request(critical_request),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    let mut critical_exchange = exchange;
    critical_exchange.ext = postcard::from_bytes(&[3, 3, 1, 5]).unwrap();
    assert!(matches!(
        device.sign_mailbox_ticket_exchange(critical_exchange),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn offline_and_receipt_issuance_match_independent_vectors() {
    let (root, device, certificate, activation) = verification_tests::fixture();
    let evidence = verification_tests::evidence(
        &root,
        &device,
        &certificate,
        Some(&activation),
        b"typed artifact",
    );
    let evidence = device
        .sign_mailbox_offline_authority(root.account_id(), evidence, b"typed artifact")
        .unwrap();
    let (seed, _) = device.secret_parts();
    typed_vectors::check(
        "artifact-authority",
        &seed,
        &[root.account_id().as_bytes()],
        &evidence.unsigned_bytes().unwrap(),
        evidence.signature,
    );
    verify_offline_authority(
        root.account_id(),
        device.device_id(),
        device.generation(),
        &evidence,
        b"typed artifact",
        |_, _| false,
    )
    .unwrap();
    let receipt = device
        .sign_mailbox_device_receipt(
            &certificate,
            DeviceReceipt {
                sender: hub_core::ids::AccountId::from_bytes([0x32; 32]),
                recipient: root.account_id(),
                device: device.device_id(),
                device_generation: device.generation(),
                entries: BoundedVec::new(vec![
                    CanonicalBytes::from_value(&ReceiptEntry {
                        logical_id: DeliveryId::from_bytes([0x33; 16]),
                        revision: 129,
                        state: ReceiptState::READ,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: postcard::from_bytes(&[3, 2, 1, 4]).unwrap(),
            },
        )
        .unwrap();
    typed_vectors::check(
        "device-receipt",
        &seed,
        &[],
        &receipt.unsigned_bytes().unwrap(),
        receipt.signature,
    );
    verify_persistent(
        device.signing_key().public_key(),
        PersistentDomain::DeviceReceipt,
        &[],
        &receipt.unsigned_bytes().unwrap(),
        receipt.signature,
    )
    .unwrap();
    assert!(
        device
            .sign_mailbox_offline_authority(
                root.account_id(),
                evidence.clone(),
                b"changed artifact"
            )
            .is_err()
    );
    let mut wrong_receipt = receipt.clone();
    wrong_receipt.device_generation += 1;
    assert!(
        device
            .sign_mailbox_device_receipt(&certificate, wrong_receipt)
            .is_err()
    );
    let mut critical_evidence = evidence;
    critical_evidence.ext = postcard::from_bytes(&[3, 3, 1, 4]).unwrap();
    assert!(matches!(
        device.sign_mailbox_offline_authority(
            root.account_id(),
            critical_evidence,
            b"typed artifact"
        ),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
    let mut critical_receipt = receipt;
    critical_receipt.ext = postcard::from_bytes(&[3, 3, 1, 4]).unwrap();
    assert!(matches!(
        device.sign_mailbox_device_receipt(&certificate, critical_receipt),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}
