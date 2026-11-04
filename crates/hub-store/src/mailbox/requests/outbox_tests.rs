//! Immutable first-contact retry and explicit root-authenticated request epoch changes.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, owner_image, owner_service};
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        request::{FriendDiscovery, RequestPlain},
        storage_types::client_request::RequestIntentPhase,
        work::{Admission, AdmissionKind},
    },
};
mod acceptance;
mod admission;
mod decision;
#[path = "outbox_tests/document.rs"]
mod document;
pub(super) fn outgoing() -> (Fixture, RequestPlain, FriendDiscovery) {
    let (f, local_bootstrap, mut request) = super::tests::fixture();
    let recipient = FriendDiscovery {
        account_id: f.peer.account(),
        name: BoundedBytes::new(Vec::new()).unwrap(),
        ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(hub_core::mailbox::request::MailboxDiscovery {
                bootstrap: request.mailbox().unwrap().sender_bootstrap.clone(),
                authority: request.mailbox().unwrap().authority.clone(),
                ext: Default::default(),
            }),
            ..Default::default()
        },
    };
    let mut ticket = request.mailbox().unwrap().reply_ticket.decode().unwrap();
    ticket.issuer_device = f.local.device.device_id();
    ticket.issuer_generation = f.local.device.generation();
    let ticket = f
        .local
        .device
        .sign_mailbox_ticket(f.local.account(), f.peer.account(), ticket)
        .unwrap();
    request.sender = f.local.account();
    request.ext.author_manifest_id = Some(
        f.store
            .mailbox()
            .canonical_request_anchor(f.local.account(), &f.local.certificate)
            .unwrap()
            .into_bytes(),
    );
    request.recipient = f.peer.account();
    request.ext.mailbox.as_mut().unwrap().certificate =
        CanonicalBytes::from_value(&f.local.certificate).unwrap();
    request.ext.mailbox.as_mut().unwrap().reply_ticket =
        CanonicalBytes::from_value(&ticket).unwrap();
    request.ext.mailbox.as_mut().unwrap().sender_bootstrap =
        CanonicalBytes::from_value(&local_bootstrap).unwrap();
    request.ext.mailbox.as_mut().unwrap().authority = f
        .store
        .mailbox()
        .current_control_image(f.local.account())
        .unwrap()
        .unwrap()
        .row()
        .own_authority
        .clone();
    let request = f.local.device.sign_mailbox_request(request).unwrap();
    (f, request, recipient)
}
#[test]
fn repeated_preparation_and_admission_refresh_preserve_seed_ciphertext_and_deadline() {
    let (f, request, recipient) = outgoing();
    let prepare = |seed| {
        f.store
            .mailbox()
            .prepare_request_intent(
                request.clone(),
                &recipient,
                1100,
                |_| Some(owner_service().public_key()),
                &mut Entropy(seed),
            )
            .unwrap()
    };
    let first = f
        .store
        .mailbox()
        .persist_request_intent(prepare(41))
        .unwrap();
    let retry = f
        .store
        .mailbox()
        .persist_request_intent(prepare(42))
        .unwrap();
    assert_eq!(
        encode_canonical_body(&first).unwrap(),
        encode_canonical_body(&retry).unwrap()
    );
    let original = first.destinations.as_slice()[0].decode().unwrap();
    let admission = CanonicalBytes::from_value(&Admission {
        kind: AdmissionKind::INVITATION,
        payload: BoundedBytes::new(vec![55; 32]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    f.store
        .mailbox()
        .set_request_admission(
            f.local.account(),
            request.request_id,
            original.store,
            admission,
        )
        .unwrap();
    let changed = f
        .store
        .mailbox()
        .request_intent(f.local.account(), request.request_id)
        .unwrap()
        .unwrap();
    let changed_copy = changed.destinations.as_slice()[0].decode().unwrap();
    assert_eq!(changed_copy.copy.as_bytes(), original.copy.as_bytes());
    assert_eq!(changed.seed, first.seed);
    assert_eq!(changed.not_after, first.not_after);
    assert_eq!(changed.request.as_bytes(), first.request.as_bytes());
}
#[test]
fn explicit_higher_root_request_epoch_retains_old_copies_and_signed_logical_identity() {
    let (mut f, request, recipient) = outgoing();
    let prepared = f
        .store
        .mailbox()
        .prepare_request_intent(
            request.clone(),
            &recipient,
            1100,
            |_| Some(owner_service().public_key()),
            &mut Entropy(41),
        )
        .unwrap();
    let first = f.store.mailbox().persist_request_intent(prepared).unwrap();
    std::mem::swap(&mut f.local, &mut f.peer);
    let peer = owner_image(&f, 1, 1, 2);
    std::mem::swap(&mut f.local, &mut f.peer);
    let mut next = recipient;
    next.ext.mailbox.as_mut().unwrap().bootstrap = peer.root_bootstrap;
    next.ext.mailbox.as_mut().unwrap().authority = peer.own_authority;
    f.store
        .mailbox()
        .refresh_request_epoch(f.local.account(), request.request_id, &next, 1200, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    let changed = f
        .store
        .mailbox()
        .request_intent(f.local.account(), request.request_id)
        .unwrap()
        .unwrap();
    assert_eq!(changed.destinations.len(), 4);
    assert_eq!(
        changed.destinations.as_slice()[0].as_bytes(),
        first.destinations.as_slice()[0].as_bytes()
    );
    assert_eq!(changed.seed, first.seed);
    assert_eq!(changed.not_after, first.not_after);
    assert_eq!(changed.request.as_bytes(), first.request.as_bytes());
    f.store
        .mailbox()
        .cancel_request_intent(f.local.account(), request.request_id)
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .request_intent(f.local.account(), request.request_id)
            .unwrap()
            .unwrap()
            .phase,
        RequestIntentPhase::CANCELLED
    );
}
