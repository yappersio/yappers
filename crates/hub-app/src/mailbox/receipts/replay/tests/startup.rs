//! Real inbox startup reinterprets retained signed receipts without a reciprocal signal.
use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        ids::GrantId,
        inspect::inspect_inner,
        receipt::{DeviceReceipt, ReceiptEntry, ReceiptState},
    },
    wire::Ed25519Signature,
};
use hub_store::mailbox::{
    inbox_state::{ReceiveContent, ReceiveInput},
    test_support::{evidence, lower_receipt_format},
};

#[tokio::test]
async fn inbox_startup_retries_prior_format_receipt_evidence_once() {
    let f = Fixture::new();
    let account = f.local.account();
    let entry = ReceiptEntry {
        logical_id: DeliveryId::from_bytes([81; 16]),
        revision: 0,
        state: ReceiptState::READ,
        ext: Default::default(),
    };
    let mut future = encode_canonical_body(&entry).unwrap();
    future.extend_from_slice(&[3, 3, 1, 99]);
    let receipt = f
        .peer
        .device
        .sign_mailbox_device_receipt(
            &f.peer.certificate,
            DeviceReceipt {
                sender: account,
                recipient: f.peer.account(),
                device: f.peer.device.device_id(),
                device_generation: f.peer.device.generation(),
                entries: BoundedVec::new(vec![
                    CanonicalBytes::from_bytes_preserving_unknown(future).unwrap(),
                ])
                .unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let logical = DeliveryId::from_bytes(
        hub_crypto::mailbox::receipt_logical_id(&receipt.unsigned_bytes().unwrap()).unwrap(),
    );
    let artifact = encode_canonical_body(&receipt).unwrap();
    let proof = evidence(
        f.peer.account(),
        &f.peer.device,
        &f.peer.certificate,
        f.peer.manifest(),
        &artifact,
    );
    let source = Fixture::stores()[0];
    let header = CopyHeader {
        copy_id: hub_crypto::mailbox::copy_id(
            &[40; 32],
            source,
            logical.as_bytes(),
            0,
            InnerKind::RECEIPT.code(),
        )
        .unwrap(),
        grant_id: GrantId::from_bytes([3; 16]),
        epoch: 1,
        not_after: 500_000,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_4,
        ext: Default::default(),
    };
    let inner = inspect_inner(
        &encode_canonical_body(&Inner {
            kind: InnerKind::RECEIPT,
            not_after: header.not_after,
            authority: Some(CanonicalBytes::from_value(&proof).unwrap()),
            artifact: BoundedBytes::new(artifact).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    )
    .unwrap();
    let keys = Fixture::copy_keys(false);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_receive(
            ReceiveInput {
                account,
                peer: f.peer.account(),
                store: source,
                header: &header,
                inner: &inner,
                copy_keys: &keys,
                now_ms: 2000,
                receipt_delay_ms: 5000,
                content: ReceiveContent::UnknownContent,
            },
            &f.local.device,
        )
        .unwrap();
    assert!(
        f.store
            .mailbox()
            .commit_receipt_receive(prepared)
            .unwrap()
            .retained_unknown
    );
    lower_receipt_format(&f.store, account, logical).unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .claim_receipt_evidence(account, None)
            .unwrap()
            .entries
            .len(),
        1
    );
    let endpoint = hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&f.local.endpoint.to_bytes()),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let inbox = crate::MailboxInbox::new(Arc::clone(&app), account, Arc::new(f.local.device));
    let report = inbox.fetch(&endpoint).await.unwrap();
    assert_eq!(report.items, 1);
    let after = app
        .store()
        .mailbox()
        .claim_receipt_evidence(account, None)
        .unwrap();
    assert_eq!(after.scanned, 1, "future signed evidence remains retained");
    assert!(
        after.entries.is_empty(),
        "the account worker advanced its interpretation marker"
    );
    assert!(
        app.store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
    assert_eq!(inbox.fetch(&endpoint).await.unwrap().items, 0);
    endpoint.close().await;
}
