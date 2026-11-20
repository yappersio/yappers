//! Exact durable staging has no ticket/contact/ACK effects and survives restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::test_support::Fixture;
mod intake;
mod verify;

#[test]
fn live_request_staging_is_durable_idempotent_and_confers_no_capability() {
    let (f, _, request) = super::super::tests::fixture();
    let account = f.local.account();
    f.remove_peer_acceptance();
    let projection = f
        .store
        .account_views()
        .materialize_current_checkpoint(account)
        .unwrap();
    let before = f.store.relationships().usage(account).unwrap();
    let prepare = || {
        f.store
            .mailbox()
            .prepare_live_request(account, &f.local.device, &request, 1100)
            .unwrap()
    };
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), true)
            .unwrap(),
        LiveRequestStage::Staged
    );
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), true)
            .unwrap(),
        LiveRequestStage::Duplicate
    );
    let page = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap();
    assert_eq!(page.events.len(), 1);
    assert_eq!(
        page.events[0].body.as_slice(),
        encode_canonical_body(&request).unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, request.sender)
            .unwrap()
            .is_none()
    );
    assert_eq!(f.store.relationships().usage(account).unwrap(), before);
    assert_eq!(
        f.store
            .account_views()
            .materialize_current_checkpoint(account)
            .unwrap(),
        projection
    );
    assert!(
        !f.store
            .account_views()
            .accepted_contact_since_published(account, request.sender)
            .unwrap()
    );
    for store in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(account, store, 64)
                .unwrap()
                .is_empty()
        );
    }
    drop(f.store);
    let reopened = crate::Store::open(Some(f.directory.path())).unwrap();
    let page = reopened
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap();
    assert_eq!(page.events.len(), 1);
    reopened
        .mailbox()
        .mark_live_request_handled(&page.events[0])
        .unwrap();
    assert!(
        reopened
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn a_private_live_refusal_stages_no_consent_and_remains_a_transport_only_no_op() {
    let (f, _, request) = super::super::tests::fixture();
    let account = f.local.account();
    let prepare = || {
        f.store
            .mailbox()
            .prepare_live_request(account, &f.local.device, &request, 1100)
            .unwrap()
    };
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), false)
            .unwrap(),
        LiveRequestStage::Refused
    );
    assert_eq!(
        f.store.persisted_rows_fingerprint().unwrap(),
        before,
        "a private refusal retains no sender-controlled row"
    );
    assert!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), true)
            .unwrap(),
        LiveRequestStage::Staged
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, request.sender)
            .unwrap()
            .is_none()
    );
}

#[test]
fn weaker_replays_cannot_discard_admitted_work_and_consumed_requests_never_reopen() {
    let (f, _, request) = super::super::tests::fixture();
    let account = f.local.account();
    let prepare = || {
        f.store
            .mailbox()
            .prepare_live_request(account, &f.local.device, &request, 1100)
            .unwrap()
    };
    f.store
        .mailbox()
        .stage_live_request(prepare(), true)
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), false)
            .unwrap(),
        LiveRequestStage::Duplicate
    );
    let page = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap();
    assert_eq!(page.events.len(), 1);
    f.store
        .mailbox()
        .mark_live_request_handled(&page.events[0])
        .unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .stage_live_request(prepare(), true)
            .unwrap(),
        LiveRequestStage::Duplicate
    );
    assert!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn live_authorship_clock_and_local_identity_failures_stage_nothing() {
    let (f, _, mut request) = super::super::tests::fixture();
    let account = f.local.account();
    assert!(
        f.store
            .mailbox()
            .prepare_live_request(account, &f.sibling, &request, 1100)
            .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .prepare_live_request(
                account,
                &f.local.device,
                &request,
                request.created_at + hub_crypto::mailbox::REQUEST_LIFETIME_MS
            )
            .is_err()
    );
    request.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(
        f.store
            .mailbox()
            .prepare_live_request(account, &f.local.device, &request, 1100)
            .is_err()
    );
    assert!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn the_same_request_arriving_by_mailbox_after_live_staging_has_one_semantic_event() {
    let (f, bootstrap, request) = super::super::tests::fixture();
    let account = f.local.account();
    let prepared = f
        .store
        .mailbox()
        .prepare_live_request(account, &f.local.device, &request, 1100)
        .unwrap();
    f.store
        .mailbox()
        .stage_live_request(prepared, true)
        .unwrap();
    let copy = super::super::tests::sealed(&bootstrap, &request);
    let store = Fixture::stores()[0];
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    f.store
        .mailbox()
        .try_stage_control(account, store, &copy, 1100)
        .unwrap();
    let prepared = f
        .store
        .mailbox()
        .prepare_staged_control(account, store, id, f.peer.authority.clone(), 1100, |_| {
            Some(crate::mailbox::test_support::owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().commit_staged_control(prepared).unwrap();
    assert!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
    assert_eq!(
        f.store
            .mailbox()
            .control_events(account, None, 64)
            .unwrap()
            .events
            .len(),
        1
    );
    let live = f
        .store
        .mailbox()
        .prepare_live_request(account, &f.local.device, &request, 1100)
        .unwrap();
    assert_eq!(
        f.store.mailbox().stage_live_request(live, true).unwrap(),
        LiveRequestStage::Duplicate
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, request.sender)
            .unwrap()
            .is_none()
    );
}
