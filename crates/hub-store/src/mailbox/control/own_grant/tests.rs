//! Current device keys and MRS suffice for issue/rotation/revocation; no root material is passed.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::test_support::{Fixture, owner_image, owner_service};

fn fixture() -> Fixture {
    let f = Fixture::new();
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
fn policy() -> OwnGrantPolicy {
    OwnGrantPolicy {
        max_items: 23,
        max_bytes: 9000,
        message_wakes_per_hour: 7,
        call_wakes_per_hour: 2,
    }
}
fn grant(batch: &GrantBatch) -> Grant {
    decode_canonical_body(
        batch.grants.as_slice()[0]
            .decode()
            .unwrap()
            .payload
            .as_slice(),
    )
    .unwrap()
}

#[test]
fn automatic_grant_creation_preserves_existing_policy_and_revocation() {
    let f = fixture();
    let repo = f.store.mailbox();
    let store = Fixture::stores()[0];
    let apply = |change| {
        repo.prepare_own_grant(
            &f.local.device,
            f.local.account(),
            f.peer.account(),
            store,
            change,
        )
    };
    let first = apply(OwnGrantChange::EnsureActive(policy())).unwrap();
    let mut wider = policy();
    wider.max_items += 1;
    let same = apply(OwnGrantChange::EnsureActive(wider)).unwrap();
    assert!(first.grants == same.grants);
    let revoked = apply(OwnGrantChange::Revoke).unwrap();
    assert!(apply(OwnGrantChange::EnsureActive(wider)).is_err());
    let current = repo
        .own_grant_decision(
            f.local.account(),
            store,
            GrantKind::WRITE,
            grant(&revoked).id,
        )
        .unwrap()
        .unwrap();
    assert!(revoked.grants.as_slice().contains(&current));
}

#[test]
fn active_device_issues_rotates_revokes_and_reactivates_with_the_root_absent() {
    let f = fixture();
    let account = f.local.account();
    let peer = f.peer.account();
    let store = Fixture::stores()[0];
    drop(f.local.root);
    drop(f.local.mnemonic);
    let batch = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy()),
        )
        .unwrap();
    let first = grant(&batch);
    assert_eq!(first.revision, 1);
    assert_eq!(first.state, GrantState::ACTIVE);
    let ticket = f
        .store
        .mailbox()
        .owned_contact_ticket(account, peer, store)
        .unwrap();
    assert_eq!(ticket.grant_revision, 1);
    assert_eq!(
        f.store
            .mailbox()
            .receive_key_candidates(account, store, ticket.grant_id, 1)
            .unwrap()[0]
            .peer(),
        peer
    );
    let same = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy()),
        )
        .unwrap();
    assert!(same.grants == batch.grants);
    let rotated = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Rotate,
        )
        .unwrap();
    let second = grant(&rotated);
    assert_eq!(second.revision, 2);
    assert_eq!(second.max_bytes, first.max_bytes);
    assert_ne!(second.write_key, first.write_key);
    let revoked = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Revoke,
        )
        .unwrap();
    assert_eq!(grant(&revoked).revision, 3);
    assert_eq!(grant(&revoked).state, GrantState::REVOKED);
    assert!(
        f.store
            .mailbox()
            .owned_contact_ticket(account, peer, store)
            .is_err()
    );
    let same = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Revoke,
        )
        .unwrap();
    assert!(same.grants == revoked.grants);
    assert!(
        f.store
            .mailbox()
            .prepare_own_grant(
                &f.local.device,
                account,
                peer,
                store,
                OwnGrantChange::Rotate
            )
            .is_err()
    );
    let activated = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy()),
        )
        .unwrap();
    assert_eq!(grant(&activated).revision, 4);
    assert_eq!(grant(&activated).state, GrantState::ACTIVE);
    assert_eq!(
        f.store
            .mailbox()
            .owned_contact_ticket(account, peer, store)
            .unwrap()
            .grant_revision,
        4
    );
}

#[test]
fn rotation_and_revocation_preserve_exact_policy_and_future_optional_fields() {
    let f = fixture();
    let account = f.local.account();
    let peer = f.peer.account();
    let store = Fixture::stores()[0];
    let batch = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy()),
        )
        .unwrap();
    let mut current = grant(&batch);
    current.revision = 2;
    let secret = MailboxSecret::from_bytes([37; 32].into());
    current.write_key = secret
        .grant_write_key(store, peer, 2)
        .unwrap()
        .public_key()
        .into_bytes();
    let mut bytes = encode_canonical_body(&current).unwrap();
    bytes.extend_from_slice(&[3, 8, 1, 99]);
    let future: Grant = decode_canonical_body(&bytes).unwrap();
    let mut update = batch.grants.as_slice()[0].decode().unwrap();
    update.payload = BoundedBytes::new(bytes).unwrap();
    f.store
        .mailbox()
        .bind_owned_grant(
            account,
            peer,
            store,
            CanonicalBytes::from_value(&update).unwrap(),
        )
        .unwrap();
    for change in [OwnGrantChange::Rotate, OwnGrantChange::Revoke] {
        let batch = f
            .store
            .mailbox()
            .prepare_own_grant(&f.local.device, account, peer, store, change)
            .unwrap();
        let next = grant(&batch);
        assert_eq!(next.max_items, future.max_items);
        assert_eq!(next.max_bytes, future.max_bytes);
        assert_eq!(next.message_wakes_per_hour, future.message_wakes_per_hour);
        assert_eq!(next.call_wakes_per_hour, future.call_wakes_per_hour);
        assert_eq!(next.ext, future.ext);
    }
}

#[test]
fn an_old_binding_cannot_override_the_current_decision_or_return_a_stale_capability() {
    let f = fixture();
    let account = f.local.account();
    let peer = f.peer.account();
    let store = Fixture::stores()[0];
    let first = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy()),
        )
        .unwrap();
    let rotated = f
        .store
        .mailbox()
        .prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Rotate,
        )
        .unwrap();
    let id = grant(&rotated).id;
    assert!(matches!(
        f.store.mailbox().bind_owned_grant(
            account,
            peer,
            store,
            first.grants.as_slice()[0].clone()
        ),
        Err(MailboxError::StateChanged)
    ));
    assert!(
        f.store
            .mailbox()
            .own_grant_decision(account, store, GrantKind::WRITE, id)
            .unwrap()
            .unwrap()
            == rotated.grants.as_slice()[0]
    );
    assert_eq!(
        f.store
            .mailbox()
            .owned_contact_ticket(account, peer, store)
            .unwrap()
            .grant_revision,
        2
    );
}

#[test]
fn a_different_local_device_cannot_mutate_grants_and_missing_revocation_is_not_synthesized() {
    let f = fixture();
    let account = f.local.account();
    let peer = f.peer.account();
    let store = Fixture::stores()[0];
    assert!(matches!(
        f.store.mailbox().prepare_own_grant(
            &f.sibling,
            account,
            peer,
            store,
            OwnGrantChange::Activate(policy())
        ),
        Err(MailboxError::StateChanged)
    ));
    assert!(matches!(
        f.store.mailbox().prepare_own_grant(
            &f.local.device,
            account,
            peer,
            store,
            OwnGrantChange::Revoke
        ),
        Err(MailboxError::NotFound)
    ));
    assert!(
        f.store
            .mailbox()
            .own_grant_page(account, store, None, 64)
            .unwrap()
            .updates
            .is_empty()
    );
}
