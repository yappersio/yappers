//! Public request staging authenticates before fetching; pending replies stay inert.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::{
        inbox::AckDisposition,
        request::RequestPlain,
        ticket::{ContactTicket, StoreTicket},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{request_header, seal_request};
mod lifecycle;

pub(super) fn fixture() -> (
    Fixture,
    hub_core::mailbox::request::RequestBootstrap,
    RequestPlain,
) {
    fixture_with(Fixture::new())
}

pub(super) fn fixture_with(
    mut f: Fixture,
) -> (
    Fixture,
    hub_core::mailbox::request::RequestBootstrap,
    RequestPlain,
) {
    let local = owner_image(&f, 1, 1, 1);
    let recipient = local.root_bootstrap.decode().unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), local, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    std::mem::swap(&mut f.local, &mut f.peer);
    let peer = owner_image(&f, 1, 1, 1);
    std::mem::swap(&mut f.local, &mut f.peer);
    let zero = Ed25519Signature::from_bytes([0; 64]);
    let ticket = f
        .peer
        .device
        .sign_mailbox_ticket(
            f.peer.account(),
            f.local.account(),
            ContactTicket {
                stores: BoundedVec::new(
                    Fixture::stores()
                        .into_iter()
                        .map(|store_id| {
                            CanonicalBytes::from_value(&StoreTicket {
                                store_id,
                                grant_id: GrantId::from_bytes([5; 16]),
                                grant_revision: 1,
                                write_seed: [6; 32],
                                outer_key: f.peer.device.encryption_key().public_key().into_bytes(),
                                epoch: 1,
                                copy_key: [7; 32],
                                retention_seconds: 86400,
                                ext: Default::default(),
                            })
                            .unwrap()
                        })
                        .collect(),
                )
                .unwrap(),
                issuer_device: f.peer.device.device_id(),
                issuer_generation: 1,
                signature: zero,
                ext: Default::default(),
            },
        )
        .unwrap();
    let request = f
        .peer
        .device
        .sign_mailbox_request(RequestPlain {
            request_id: [8; 16],
            sender: f.peer.account(),
            name: BoundedBytes::new(b"Peer".to_vec()).unwrap(),
            recipient: f.local.account(),
            greeting: BoundedBytes::new(b"Hello".to_vec()).unwrap(),
            created_at: 1000,
            signature: zero,
            ext: hub_core::mailbox::request::RequestPlainExtensions {
                mailbox: Some(hub_core::mailbox::request::RequestMailbox {
                    certificate: CanonicalBytes::from_value(&f.peer.certificate).unwrap(),
                    reply_ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                    sender_bootstrap: peer.root_bootstrap,
                    authority: peer.own_authority,
                    ext: Default::default(),
                }),
                author_manifest_id: Some(
                    f.peer
                        .authority
                        .manifest()
                        .unwrap()
                        .manifest_id
                        .into_bytes(),
                ),
                ..Default::default()
            },
        })
        .unwrap();
    (f, recipient, request)
}
pub(super) fn sealed(
    bootstrap: &hub_core::mailbox::request::RequestBootstrap,
    request: &RequestPlain,
) -> CanonicalBytes<Copy, 278762> {
    sealed_at(bootstrap, request, Fixture::stores()[0])
}
fn sealed_at(
    bootstrap: &hub_core::mailbox::request::RequestBootstrap,
    request: &RequestPlain,
    store: StoreId,
) -> CanonicalBytes<Copy, 278762> {
    let header = request_header(bootstrap, store, request).unwrap();
    CanonicalBytes::from_value(
        &seal_request(
            bootstrap,
            store,
            &encode_canonical_body(&header).unwrap(),
            &encode_canonical_body(request).unwrap(),
            &[9; 32],
        )
        .unwrap(),
    )
    .unwrap()
}
#[test]
fn same_request_at_both_stores_has_one_semantic_event_and_no_second_ticket_install() {
    let (f, recipient, request) = fixture();
    let account = f.local.account();
    for store in Fixture::stores() {
        let copy = sealed_at(&recipient, &request, store);
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        f.store
            .mailbox()
            .try_stage_control(account, store, &copy, 1100)
            .unwrap();
        let prepared = f
            .store
            .mailbox()
            .prepare_staged_control(account, store, id, f.peer.authority.clone(), 1100, |_| {
                Some(owner_service().public_key())
            })
            .unwrap();
        f.store.mailbox().commit_staged_control(prepared).unwrap();
        assert!(
            f.store
                .mailbox()
                .load_ticket(account, f.peer.account())
                .unwrap()
                .is_none()
        );
        let events = f.store.mailbox().control_events(account, None, 64).unwrap();
        assert_eq!(events.events.len(), 1);
        f.store
            .mailbox()
            .mark_control_handled(&events.events[0])
            .unwrap();
        assert_eq!(
            f.store
                .mailbox()
                .held_disposition(account, store, id)
                .unwrap(),
            Some(AckDisposition::STORED)
        );
    }
    assert!(
        f.store
            .mailbox()
            .control_events(account, None, 64)
            .unwrap()
            .events[0]
            .handled
    );
}
#[test]
fn invalid_sender_signature_never_queues_authority_work() {
    let (f, recipient, mut request) = fixture();
    request.signature = Ed25519Signature::from_bytes([0; 64]);
    let copy = sealed(&recipient, &request);
    assert!(
        f.store
            .mailbox()
            .try_stage_control(f.local.account(), Fixture::stores()[0], &copy, 1100)
            .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .claim_control_due(f.local.account(), 1100, 64)
            .unwrap()
            .jobs
            .is_empty()
    );
}
#[test]
fn staging_has_no_ack_and_latest_authority_keeps_pending_reply_ticket_inert() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let account = f.local.account();
    let store = Fixture::stores()[0];
    assert!(
        f.store
            .mailbox()
            .try_stage_control(account, store, &copy, 1100)
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .held_disposition(account, store, id)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, f.peer.account())
            .unwrap()
            .is_none()
    );
    let page = f
        .store
        .mailbox()
        .claim_control_due(account, 1100, 64)
        .unwrap();
    assert_eq!(page.jobs.len(), 1);
    let prepared = f
        .store
        .mailbox()
        .prepare_staged_control(account, store, id, f.peer.authority.clone(), 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().commit_staged_control(prepared).unwrap();
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, f.peer.account())
            .unwrap()
            .is_none()
    );
    let events = f.store.mailbox().control_events(account, None, 64).unwrap();
    assert_eq!(events.events.len(), 1);
    assert_eq!(
        events.events[0].body.as_slice(),
        encode_canonical_body(&request).unwrap()
    );
    assert!(!events.events[0].handled);
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(account, store, id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
    assert_eq!(
        f.store
            .mailbox()
            .pending_acks(account, store, 64)
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn changed_staged_identity_aborts_ticket_and_ack_installation_together() {
    let (f, recipient, request) = fixture();
    let copy = sealed(&recipient, &request);
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let account = f.local.account();
    let store = Fixture::stores()[0];
    f.store
        .mailbox()
        .try_stage_control(account, store, &copy, 1100)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_staged_control(account, store, id, f.peer.authority.clone(), 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store
        .mailbox()
        .retain_control_unknown(account, store, id)
        .unwrap();
    assert!(matches!(
        f.store.mailbox().commit_staged_control(prepared),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, f.peer.account())
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .held_disposition(account, store, id)
            .unwrap()
            .is_none()
    );
}

mod claim;
