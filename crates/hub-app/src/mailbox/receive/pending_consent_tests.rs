//! Ordinary encrypted copies wait for consent without ACK, receipt or visible history.
//! These exercise actual production receive modules against explicit isolated projection inputs.
#![allow(clippy::indexing_slicing)]
#![allow(clippy::unwrap_used)]
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{copy::Copy, inbox::AckDisposition},
};
use hub_store::mailbox::test_support::Fixture;

use super::processing;
use crate::{HubApp, mailbox::fetch::tests::production as copies};
use hub_store::mailbox::test_support::PeerAcceptance;
use std::sync::Arc;

struct ReceiveFixture {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    acceptance: PeerAcceptance,
}
impl ReceiveFixture {
    fn from(f: Fixture) -> Self {
        let account = f.local.account();
        let peer = f.peer.account();
        let acceptance = f.peer_acceptance();
        Self {
            _directory: f.directory,
            app: Arc::new(HubApp::from_shared_store(Arc::new(f.store))),
            account,
            peer,
            device: Arc::new(f.local.device),
            acceptance,
        }
    }
}

fn ordinary(
    f: &ReceiveFixture,
    copy: CanonicalBytes<Copy, 278762>,
    now: u64,
) -> processing::Action {
    processing::receive(
        &f.app,
        f.account,
        &f.device,
        &[],
        Fixture::stores()[0],
        copy,
        processing::ReceiveTimes {
            observed_at: 2000,
            now,
        },
    )
    .unwrap()
}

fn no_visible_effect(f: &ReceiveFixture, copy: &CanonicalBytes<Copy, 278762>) {
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = f
        .app
        .store()
        .mailbox()
        .plan_receive(f.account, Fixture::stores()[0], &[id])
        .unwrap();
    assert!(
        plan.missing.is_empty(),
        "the held ciphertext needs no second body download"
    );
    assert!(
        plan.acknowledgements.is_empty(),
        "pending consent grants no positive or terminal ACK"
    );
    assert!(
        f.app
            .store()
            .message_archive()
            .page_at(f.account, f.peer, None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(
        f.app
            .store()
            .mailbox()
            .receipt_intent_page(f.account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn pending_consent_retains_exact_copy_then_acceptance_admits_it_once() {
    let f = Fixture::new();
    copies::install(&f);
    f.pending_peer();
    let copy = copies::copies(&f, 1).remove(0);
    let f = ReceiveFixture::from(f);
    assert!(matches!(
        ordinary(&f, copy.clone(), 2000),
        processing::Action::Done
    ));
    no_visible_effect(&f, &copy);
    assert!(matches!(
        ordinary(&f, copy.clone(), 2500),
        processing::Action::Done
    ));
    no_visible_effect(&f, &copy);
    let held = f
        .app
        .store()
        .mailbox()
        .quarantine_due(f.account, 32500, 64)
        .unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].copy.as_bytes(), copy.as_bytes());
    assert_eq!(
        held[0].copy.decode().unwrap().header.as_bytes(),
        copy.decode().unwrap().header.as_bytes()
    );
    // Only the explicit fixture projection changes here. No ticket or ACK creates consent.
    f.acceptance.accept_peer(f.app.store());
    assert!(matches!(
        ordinary(&f, copy.clone(), 3000),
        processing::Action::Committed { .. }
    ));
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = f
        .app
        .store()
        .mailbox()
        .plan_receive(f.account, Fixture::stores()[0], &[id])
        .unwrap();
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::STORED
    );
    let _ = ordinary(&f, copy, 3500);
    assert_eq!(
        f.app
            .store()
            .message_archive()
            .page_at(f.account, f.peer, None, 64, 3000)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        f.app
            .store()
            .mailbox()
            .receipt_intent_page(f.account, None, 64)
            .unwrap()
            .entries
            .len(),
        1
    );
}

#[test]
fn missing_projection_retains_ciphertext_without_terminal_acknowledgement() {
    let f = Fixture::with_accounts(51, 62, false);
    copies::install(&f);
    let copy = copies::copies(&f, 1).remove(0);
    let f = ReceiveFixture::from(f);
    assert!(matches!(
        ordinary(&f, copy.clone(), 2000),
        processing::Action::Done
    ));
    no_visible_effect(&f, &copy);
}

#[test]
fn removed_contact_is_terminally_rejected_instead_of_waiting_for_consent() {
    let f = Fixture::new();
    copies::install(&f);
    f.remove_peer_acceptance();
    let copy = copies::copies(&f, 1).remove(0);
    let f = ReceiveFixture::from(f);
    assert!(matches!(
        ordinary(&f, copy.clone(), 2000),
        processing::Action::Done
    ));
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = f
        .app
        .store()
        .mailbox()
        .plan_receive(f.account, Fixture::stores()[0], &[id])
        .unwrap();
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::REJECTED
    );
    assert!(
        f.app
            .store()
            .message_archive()
            .page_at(f.account, f.peer, None, 64, 2000)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(
        f.app
            .store()
            .mailbox()
            .receipt_intent_page(f.account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}
