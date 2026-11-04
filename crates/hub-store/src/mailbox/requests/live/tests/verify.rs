//! Real live verification transitions retain extensions and reject stale/foreign authority.
use super::*;
use crate::mailbox::test_support::owner_service;

#[test]
fn live_latest_verification_moves_one_event_without_installing_a_ticket_or_contact() {
    let (f, _, request) = super::super::super::tests::fixture();
    let account = f.local.account();
    let mut prepared = f
        .store
        .mailbox()
        .prepare_live_request(account, &f.local.device, &request, 1100)
        .unwrap();
    prepared.row.ext = postcard::from_bytes(&[3, 8, 1, 7]).unwrap();
    f.store
        .mailbox()
        .stage_live_request(prepared, true)
        .unwrap();
    let event = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap()
        .events
        .remove(0);
    let before = f.store.relationships().usage(account).unwrap();
    let verified = f
        .store
        .mailbox()
        .prepare_live_control(&event, f.peer.authority.clone(), 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().commit_live_control(verified).unwrap();
    assert!(
        f.store
            .mailbox()
            .live_request_authority_job(&event)
            .unwrap()
            .is_none()
    );
    assert!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
    let events = f
        .store
        .mailbox()
        .control_events(account, None, 64)
        .unwrap()
        .events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].body, event.body);
    assert_eq!(
        postcard::to_allocvec(&events[0].ext).unwrap(),
        vec![3, 8, 1, 7]
    );
    assert!(!events[0].handled);
    assert_eq!(f.store.relationships().usage(account).unwrap(), before);
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, request.sender)
            .unwrap()
            .is_none()
    );
    for service in Fixture::stores() {
        assert!(
            f.store
                .mailbox()
                .pending_acks(account, service, 64)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn a_live_policy_or_body_race_aborts_the_authority_and_semantic_transition() {
    let (f, _, request) = super::super::super::tests::fixture();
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
    let event = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap()
        .events
        .remove(0);
    let verified = f
        .store
        .mailbox()
        .prepare_live_control(&event, f.peer.authority.clone(), 1100, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().mark_live_request_handled(&event).unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(matches!(
        f.store.mailbox().commit_live_control(verified),
        Err(MailboxError::StateChanged)
    ));
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
    assert!(
        f.store
            .mailbox()
            .control_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn a_fresh_revocation_or_wrong_service_pin_cannot_verify_a_live_request() {
    let (f, _, request) = super::super::super::tests::fixture();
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
    let event = f
        .store
        .mailbox()
        .live_request_events(account, None, 64)
        .unwrap()
        .events
        .remove(0);
    assert!(
        f.store
            .mailbox()
            .prepare_live_control(&event, f.peer.authority.clone(), 1100, |_| Some(
                hub_core::wire::Ed25519PublicKey::from_bytes([91; 32])
            ))
            .is_err()
    );
    let mut operations = f.peer.authority.operations().to_vec();
    operations.push(
        f.peer
            .root
            .revoke_device(
                f.peer.device.device_id(),
                1,
                0,
                None,
                hub_core::governance::GovernanceRefs::new(
                    f.peer.authority.governance_heads().to_vec(),
                )
                .unwrap(),
                1,
            )
            .unwrap(),
    );
    let latest =
        hub_viewbase::ValidatedMailboxAuthority::validate(f.peer.account(), operations).unwrap();
    assert!(
        f.store
            .mailbox()
            .prepare_live_control(&event, latest, 1100, |_| Some(owner_service().public_key()))
            .is_err()
    );
    assert_eq!(
        f.store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .len(),
        1
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(account, request.sender)
            .unwrap()
            .is_none()
    );
}
