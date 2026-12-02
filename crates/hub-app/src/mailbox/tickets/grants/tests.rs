//! Actual owner ledgers prepare replies without widening retained policies.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use hub_store::mailbox::test_support::{Fixture, owner_image, owner_service};

fn fixture() -> Fixture {
    let f = Fixture::with_accounts(11, 22, false);
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), owner_image(&f, 1, 1, 1), |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    f
}
fn prepare(f: &Fixture) -> Vec<StoreId> {
    prepare_reply_grants(
        true,
        &f.store,
        f.local.account(),
        f.peer.account(),
        &f.local.device,
        |_| Some(owner_service().public_key()),
    )
    .unwrap()
}

#[test]
fn a_new_outgoing_request_prepares_backed_reply_tickets_without_accepting_a_peer() {
    let f = fixture();
    let stores = prepare(&f);
    assert_eq!(stores.len(), 2);
    let ticket = issue_contact_ticket(
        &f.store,
        f.local.account(),
        f.peer.account(),
        &f.local.device,
        &f.local.certificate,
        &stores,
    )
    .unwrap();
    assert_eq!(ticket.stores.len(), 2);
    assert!(
        !f.store
            .account_views()
            .accepted_contact_since_published(f.local.account(), f.peer.account())
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .load_ticket(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
}

#[test]
fn existing_and_reactivated_grants_keep_the_exact_restricted_policy() {
    let f = fixture();
    let policy = OwnGrantPolicy {
        max_items: 7,
        max_bytes: 64000,
        message_wakes_per_hour: 2,
        call_wakes_per_hour: 1,
    };
    for source in Fixture::stores() {
        f.store
            .mailbox()
            .prepare_own_grant(
                &f.local.device,
                f.local.account(),
                f.peer.account(),
                source,
                OwnGrantChange::Activate(policy),
            )
            .unwrap();
    }
    prepare(&f);
    for source in Fixture::stores() {
        let ticket = f
            .store
            .mailbox()
            .owned_contact_ticket(f.local.account(), f.peer.account(), source)
            .unwrap();
        let original = f
            .store
            .mailbox()
            .own_grant_decision(f.local.account(), source, GrantKind::WRITE, ticket.grant_id)
            .unwrap()
            .unwrap();
        let check = |exact: &CanonicalBytes<hub_core::mailbox::grants::GrantUpdate, 219>| {
            let grant = hub_core::codec::decode_canonical_body::<Grant>(
                exact.decode().unwrap().payload.as_slice(),
            )
            .unwrap();
            assert_eq!(
                (
                    grant.max_items,
                    grant.max_bytes,
                    grant.message_wakes_per_hour,
                    grant.call_wakes_per_hour
                ),
                (7, 64000, 2, 1)
            );
        };
        check(&original);
        f.store
            .mailbox()
            .prepare_own_grant(
                &f.local.device,
                f.local.account(),
                f.peer.account(),
                source,
                OwnGrantChange::Revoke,
            )
            .unwrap();
    }
    let before = f
        .store
        .mailbox()
        .own_control_revision(f.local.account())
        .unwrap();
    let refused = prepare_reply_grants(
        false,
        &f.store,
        f.local.account(),
        f.peer.account(),
        &f.local.device,
        |_| Some(owner_service().public_key()),
    )
    .unwrap_err();
    assert!(
        matches!(
            refused,
            TicketIssueError::Repository(hub_store::mailbox::MailboxError::InvalidInput(
                "reply grant is revoked"
            ))
        ),
        "a revoked grant is permanent for this peer, not a pending authority: {refused:?}"
    );
    assert_eq!(
        f.store
            .mailbox()
            .own_control_revision(f.local.account())
            .unwrap(),
        before,
        "automatic authority refresh cannot reactivate revoked grants"
    );
    prepare(&f);
    for source in Fixture::stores() {
        let ticket = f
            .store
            .mailbox()
            .owned_contact_ticket(f.local.account(), f.peer.account(), source)
            .unwrap();
        let exact = f
            .store
            .mailbox()
            .own_grant_decision(f.local.account(), source, GrantKind::WRITE, ticket.grant_id)
            .unwrap()
            .unwrap();
        let grant = hub_core::codec::decode_canonical_body::<Grant>(
            exact.decode().unwrap().payload.as_slice(),
        )
        .unwrap();
        assert_eq!(
            (
                grant.max_items,
                grant.max_bytes,
                grant.message_wakes_per_hour,
                grant.call_wakes_per_hour
            ),
            (7, 64000, 2, 1)
        );
    }
}

#[test]
fn conflicting_service_pins_or_a_self_request_cannot_create_reply_grants() {
    let f = fixture();
    let before = f.store.persisted_rows_fingerprint().unwrap();
    assert!(
        prepare_reply_grants(
            true,
            &f.store,
            f.local.account(),
            f.peer.account(),
            &f.local.device,
            |_| Some(Ed25519PublicKey::from_bytes([92; 32]))
        )
        .is_err()
    );
    assert!(
        prepare_reply_grants(
            true,
            &f.store,
            f.local.account(),
            f.local.account(),
            &f.local.device,
            |_| Some(owner_service().public_key())
        )
        .is_err()
    );
    assert_eq!(f.store.persisted_rows_fingerprint().unwrap(), before);
}

/// US-02: a new contact grant takes an eighth of the store's allocation (1,250 items and 2 MiB
/// of the default 10,000 and 16 MiB), so it takes eight contacts to fill it while every device
/// is offline.
#[test]
fn a_new_contact_grant_takes_an_eighth_of_the_allocation() {
    let plan = Plan::DEFAULT_CERTIFICATE;
    assert_eq!(contact_grant_share(&plan), Some((1_250, 2 * 1024 * 1024)));
    let (items, bytes) = contact_grant_share(&plan).unwrap();
    assert!(u64::from(items) * CONTACT_GRANT_SHARE <= u64::from(plan.max_items));
    assert!(u64::from(bytes) * CONTACT_GRANT_SHARE <= plan.max_bytes);
    assert!(u64::from(items) * (CONTACT_GRANT_SHARE - 1) < u64::from(plan.max_items));

    let f = fixture();
    for source in prepare(&f) {
        let ticket = f
            .store
            .mailbox()
            .owned_contact_ticket(f.local.account(), f.peer.account(), source)
            .unwrap();
        let exact = f
            .store
            .mailbox()
            .own_grant_decision(f.local.account(), source, GrantKind::WRITE, ticket.grant_id)
            .unwrap()
            .unwrap();
        let grant = hub_core::codec::decode_canonical_body::<Grant>(
            exact.decode().unwrap().payload.as_slice(),
        )
        .unwrap();
        assert_eq!((grant.max_items, grant.max_bytes), (1_250, 2 * 1024 * 1024));
    }
}

/// Review of the lifetime caps fix (L12): once a store acknowledges a revocation the ledger
/// keeps no row for the former friend, so its row can no longer refuse a refresh. A refresh
/// for a peer the account view does not list as an accepted or pending contact (here: no view
/// row at all, as after a garbage-collected retirement or on a restored device) is refused and
/// writes nothing.
#[test]
fn a_former_friend_without_a_view_row_gets_no_grant_from_a_refresh() {
    let f = fixture();
    let account = f.local.account();
    let peer = f.peer.account();
    prepare(&f);
    for source in Fixture::stores() {
        let revoked = f
            .store
            .mailbox()
            .prepare_own_grant(
                &f.local.device,
                account,
                peer,
                source,
                OwnGrantChange::Revoke,
            )
            .unwrap();
        let update = revoked.grants.as_slice()[0].decode().unwrap();
        let grant =
            hub_core::codec::decode_canonical_body::<Grant>(update.payload.as_slice()).unwrap();
        assert!(
            f.store
                .mailbox()
                .retire_acknowledged_grant(
                    account,
                    source,
                    GrantKind::WRITE,
                    update.id,
                    hub_store::mailbox::control::GrantAcknowledgement::Applied(grant.revision),
                )
                .unwrap()
        );
        assert!(
            f.store
                .mailbox()
                .own_grant_decision(account, source, GrantKind::WRITE, update.id)
                .unwrap()
                .is_none()
        );
    }
    let before = f.store.mailbox().own_control_revision(account).unwrap();
    assert!(
        prepare_reply_grants(false, &f.store, account, peer, &f.local.device, |_| {
            Some(owner_service().public_key())
        })
        .is_err(),
        "an automatic refresh never re-grants a peer that is not a live contact"
    );
    assert_eq!(
        f.store.mailbox().own_control_revision(account).unwrap(),
        before,
        "the refused refresh wrote nothing"
    );
}
