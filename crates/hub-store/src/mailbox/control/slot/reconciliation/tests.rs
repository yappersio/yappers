//! Real owner ledger, source races and authenticated reconciliation hint transitions.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::control::slot::tests::{install, prepare};
use crate::mailbox::{
    control::{OwnGrantChange, OwnGrantPolicy},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    mailbox::{grant_digest::grant_digest, grants::StoreGrantState},
};

pub(super) fn reply(prepared: &PreparedSlot, snapshot: &OwnGrantSnapshot) -> AuthReply {
    let roster = prepared.roster.decode().unwrap();
    AuthReply {
        incarnation: [201; 16],
        grant_digest: snapshot.digest(),
        roster_hash: prepared.roster_hash,
        control_revision: roster.revision,
        plan: roster.plan,
        state: AuthState::READY,
        server_time_ms: Some(1000),
        ext: Default::default(),
    }
}

pub(super) fn activate(
    f: &Fixture,
    prepared: &PreparedSlot,
) -> hub_core::mailbox::requests::GrantBatch {
    f.store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            f.local.account(),
            f.peer.account(),
            prepared.store_id(),
            OwnGrantChange::Activate(OwnGrantPolicy {
                max_items: 32,
                max_bytes: 1024 * 1024,
                message_wakes_per_hour: 20,
                call_wakes_per_hour: 4,
            }),
        )
        .unwrap()
}

#[test]
fn grant_replay_page_keeps_exact_decisions_and_refuses_a_changed_source() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let activated = activate(&f, &prepared);
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    let page = prepared
        .grant_page(&f.store, &f.local.device, &snapshot, None)
        .unwrap();
    assert!(!page.updates.is_empty());
    assert!(page.updates.len() <= 64);
    assert!(
        page.updates
            .contains(activated.grants.as_slice().first().unwrap())
    );
    assert_eq!(before, f.store.persisted_rows_fingerprint().unwrap());
    let revoked = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            f.local.account(),
            f.peer.account(),
            prepared.store_id(),
            OwnGrantChange::Revoke,
        )
        .unwrap();
    assert!(matches!(
        prepared.grant_page(&f.store, &f.local.device, &snapshot, None),
        Err(MailboxError::StateChanged)
    ));
    let latest = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    assert_ne!(latest.digest(), snapshot.digest());
    let current = prepared
        .grant_page(&f.store, &f.local.device, &latest, None)
        .unwrap();
    assert_eq!(current.updates.len(), page.updates.len());
    assert!(
        current
            .updates
            .contains(revoked.grants.as_slice().first().unwrap())
    );
}

#[test]
fn exact_local_digest_matches_protocol_for_empty_active_and_revoked_sets() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    for state in 0..3 {
        if state == 1 {
            activate(&f, &prepared);
            assert!(
                !f.store
                    .mailbox()
                    .store_control(f.local.account(), prepared.store_id())
                    .unwrap()
                    .unwrap()
                    .ready
            );
        }
        if state == 2 {
            f.store
                .mailbox()
                .prepare_own_grant(
                    &f.local.device,
                    f.local.account(),
                    f.peer.account(),
                    prepared.store_id(),
                    OwnGrantChange::Revoke,
                )
                .unwrap();
            assert!(
                !f.store
                    .mailbox()
                    .store_control(f.local.account(), prepared.store_id())
                    .unwrap()
                    .unwrap()
                    .ready
            );
        }
        let snapshot = prepared
            .own_grant_snapshot(&f.store, &f.local.device)
            .unwrap();
        let page = f
            .store
            .mailbox()
            .own_grant_page(f.local.account(), prepared.store_id(), None, 64)
            .unwrap();
        assert!(page.after.is_none());
        let state = StoreGrantState {
            store_id: prepared.store_id(),
            updates: BoundedVec::new(page.updates).unwrap(),
            ext: Default::default(),
        };
        assert_eq!(
            snapshot.digest(),
            grant_digest(&state, prepared.allocation()).unwrap()
        );
        assert_eq!(
            prepared
                .observe_auth(
                    &f.store,
                    &f.local.device,
                    &snapshot,
                    &reply(&prepared, &snapshot)
                )
                .unwrap(),
            OwnerReconciliation::Ready
        );
        assert!(
            f.store
                .mailbox()
                .store_control(f.local.account(), prepared.store_id())
                .unwrap()
                .unwrap()
                .ready
        );
    }
}

#[test]
fn stale_snapshot_cannot_mark_a_changed_grant_ledger_ready() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    activate(&f, &prepared);
    let before = f
        .store
        .mailbox()
        .store_control(f.local.account(), prepared.store_id())
        .unwrap();
    assert!(matches!(
        prepared.observe_auth(
            &f.store,
            &f.local.device,
            &snapshot,
            &reply(&prepared, &snapshot)
        ),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        f.store
            .mailbox()
            .store_control(f.local.account(), prepared.store_id())
            .unwrap()
            == before
    );
}

#[test]
fn every_roster_plan_digest_and_rebuilding_mismatch_stays_unready() {
    for case in 0..6 {
        let f = Fixture::new();
        install(&f, true, 2);
        let prepared = prepare(&f).unwrap();
        let snapshot = prepared
            .own_grant_snapshot(&f.store, &f.local.device)
            .unwrap();
        let mut response = reply(&prepared, &snapshot);
        let expected = match case {
            0 => {
                response.grant_digest = [202; 32];
                OwnerReconciliation::ReplayGrants
            }
            1 => {
                response.state = AuthState::REBUILDING;
                OwnerReconciliation::Rebuilding
            }
            2 => {
                response.control_revision = 1;
                OwnerReconciliation::ReplayRoster
            }
            3 => {
                response.control_revision = 3;
                OwnerReconciliation::RefreshControl
            }
            4 => {
                response.roster_hash = [203; 32];
                OwnerReconciliation::RefreshControl
            }
            _ => {
                let mut plan = response.plan.decode().unwrap();
                plan.retention_days = 2;
                response.plan = CanonicalBytes::from_value(&plan).unwrap();
                OwnerReconciliation::RefreshControl
            }
        };
        assert_eq!(
            prepared
                .observe_auth(&f.store, &f.local.device, &snapshot, &response)
                .unwrap(),
            expected
        );
        let current = f
            .store
            .mailbox()
            .store_control(f.local.account(), prepared.store_id())
            .unwrap()
            .unwrap();
        assert!(!current.ready);
        assert_eq!(current.incarnation, response.incarnation);
        assert_eq!(current.grant_digest, response.grant_digest);
    }
}

#[test]
fn an_incarnation_change_cannot_lower_a_retained_control_floor() {
    let f = Fixture::new();
    install(&f, true, 2);
    let prepared = prepare(&f).unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let mut response = reply(&prepared, &snapshot);
    assert_eq!(
        prepared
            .observe_auth(&f.store, &f.local.device, &snapshot, &response)
            .unwrap(),
        OwnerReconciliation::Ready
    );
    response.incarnation = [204; 16];
    response.control_revision = 1;
    assert_eq!(
        prepared
            .observe_auth(&f.store, &f.local.device, &snapshot, &response)
            .unwrap(),
        OwnerReconciliation::RefreshControl
    );
    let current = f
        .store
        .mailbox()
        .store_control(f.local.account(), prepared.store_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.control_revision, 2);
    assert!(!current.ready);
}

#[test]
fn another_store_or_changed_roster_cannot_reuse_the_commitment() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let other = Fixture::stores()
        .into_iter()
        .find(|id| *id != prepared.store_id())
        .unwrap();
    let other = f
        .store
        .mailbox()
        .prepare_slot(
            f.local.account(),
            &f.local.device,
            other,
            crate::mailbox::test_support::owner_service().public_key(),
            None,
        )
        .unwrap();
    assert!(matches!(
        other.observe_auth(
            &f.store,
            &f.local.device,
            &snapshot,
            &reply(&other, &snapshot)
        ),
        Err(MailboxError::InvalidInput(_))
    ));
    install(&f, true, 2);
    assert!(matches!(
        prepared.observe_auth(
            &f.store,
            &f.local.device,
            &snapshot,
            &reply(&prepared, &snapshot)
        ),
        Err(MailboxError::StateChanged)
    ));
}
