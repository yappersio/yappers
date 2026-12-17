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

fn wake_request(
    f: &Fixture,
    active: bool,
    not_after_ms: u64,
    renew_before_ms: u64,
) -> SpaceWakeGrantRequest {
    SpaceWakeGrantRequest {
        store: Fixture::stores()[0],
        room: RoomId::from_bytes([41; 32]),
        waker: IrohEndpointId::from_bytes([42; 32]),
        member_device: f.local.device.device_id(),
        active,
        wakes_per_hour: 30,
        not_after_ms,
        renew_before_ms,
        revision: 0,
    }
}

fn wake_grant(prepared: &PreparedSpaceWakeGrant) -> WakeGrant {
    decode_canonical_body(prepared.update.decode().unwrap().payload.as_slice()).unwrap()
}

/// M1/M2: one exact ledger line, revision floor across a revoke and an
/// immediate re-activation, and an identical retry after a lost reply never
/// composes conflicting bytes.
#[test]
fn a_wake_grant_keeps_its_ledger_revision_across_revoke_and_a_lost_reply() {
    let f = fixture();
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let now = 1_800_000_000_000;
    let prepare = |request: SpaceWakeGrantRequest| {
        f.store
            .mailbox()
            .prepare_space_wake_grant(&f.local.device, account, &request)
            .unwrap()
    };
    let first = prepare(wake_request(&f, true, now + 30 * 86_400_000, now));
    assert!(first.changed);
    assert_eq!(first.revision, 1);
    assert_eq!(wake_grant(&first).state, GrantState::ACTIVE);
    let id = wake_grant(&first).id;
    assert_eq!(
        f.store
            .mailbox()
            .own_grant_decision(account, store, GrantKind::WAKE, id)
            .unwrap()
            .unwrap()
            .as_bytes(),
        first.update.as_bytes()
    );

    // The same request, a day later: the ledger expiry still satisfies the
    // renewal floor, so the exact bytes stand and a lost reply cannot conflict.
    let retry = prepare(wake_request(
        &f,
        true,
        now + 2 * 86_400_000,
        now + 86_400_000,
    ));
    assert!(!retry.changed);
    assert_eq!(retry.update.as_bytes(), first.update.as_bytes());
    assert_eq!(retry.revision, 1);

    let revoked = prepare(wake_request(&f, false, now + 30 * 86_400_000, now));
    assert!(revoked.changed);
    assert_eq!(revoked.revision, 2);
    assert_eq!(wake_grant(&revoked).state, GrantState::REVOKED);

    // A revoked grant returns ACTIVE at a higher revision, never back at 1.
    let again = prepare(wake_request(&f, true, now + 31 * 86_400_000, now));
    assert!(again.changed);
    assert_eq!(again.revision, 3);
    assert_eq!(wake_grant(&again).state, GrantState::ACTIVE);
    assert_eq!(wake_grant(&again).id, id);

    // A revoke is idempotent and keeps the exact bytes.
    let revoked = prepare(wake_request(&f, false, now + 31 * 86_400_000, now));
    let repeated = prepare(wake_request(&f, false, now + 31 * 86_400_000, now));
    assert!(!repeated.changed);
    assert_eq!(repeated.update.as_bytes(), revoked.update.as_bytes());
}

/// S12: once the store acknowledged the revoke, the local revoked WAKE row
/// retires; the active row before it is untouched, and a second call is a
/// no-op.
#[test]
fn an_acknowledged_revoked_wake_row_retires() {
    let f = fixture();
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let now = 1_800_000_000_000;
    let prepare = |request: SpaceWakeGrantRequest| {
        f.store
            .mailbox()
            .prepare_space_wake_grant(&f.local.device, account, &request)
            .unwrap()
    };
    let active = prepare(wake_request(&f, true, now + 30 * 86_400_000, now));
    let id = wake_grant(&active).id;
    let revoked = prepare(wake_request(&f, false, now + 30 * 86_400_000, now));
    assert_eq!(revoked.revision, 2);
    assert!(
        f.store
            .mailbox()
            .own_grant_decision(account, store, GrantKind::WAKE, id)
            .unwrap()
            .is_some()
    );
    assert!(
        f.store
            .mailbox()
            .retire_acknowledged_grant(
                account,
                store,
                GrantKind::WAKE,
                id,
                GrantAcknowledgement::Applied(2)
            )
            .unwrap()
    );
    assert!(
        f.store
            .mailbox()
            .own_grant_decision(account, store, GrantKind::WAKE, id)
            .unwrap()
            .is_none()
    );
    assert!(
        !f.store
            .mailbox()
            .retire_acknowledged_grant(
                account,
                store,
                GrantKind::WAKE,
                id,
                GrantAcknowledgement::Applied(2)
            )
            .unwrap()
    );
}

/// Item 3: a re-activation after the revoked row retired starts above the
/// revoked revision, never back at 1.
#[test]
fn a_wake_grant_reactivated_after_retirement_continues_above_the_revoked_revision() {
    let f = fixture();
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let now = 1_800_000_000_000;
    let prepare = |request: SpaceWakeGrantRequest| {
        f.store
            .mailbox()
            .prepare_space_wake_grant(&f.local.device, account, &request)
            .unwrap()
    };
    let active = prepare(wake_request(&f, true, now + 30 * 86_400_000, now));
    assert_eq!(active.revision, 1);
    let id = wake_grant(&active).id;
    let revoked = prepare(wake_request(&f, false, now + 30 * 86_400_000, now));
    assert_eq!(revoked.revision, 2);
    assert!(
        f.store
            .mailbox()
            .retire_acknowledged_grant(
                account,
                store,
                GrantKind::WAKE,
                id,
                GrantAcknowledgement::Applied(revoked.revision)
            )
            .unwrap()
    );

    let mut request = wake_request(&f, true, now + 31 * 86_400_000, now);
    request.revision = revoked.revision + 1;
    let again = prepare(request);
    assert_eq!(again.revision, 3);
    assert!(again.revision > revoked.revision);
    assert_eq!(wake_grant(&again).state, GrantState::ACTIVE);
    assert_eq!(wake_grant(&again).id, id);
}

/// M3/M4: the tag is keyed by the account secret and names the member device;
/// only that device, holding its slot key, may install the grant.
#[test]
fn a_wake_grant_names_only_the_installing_member_device_and_slot() {
    let f = fixture();
    let account = f.local.account();
    let now = 1_800_000_000_000;
    let one = f
        .store
        .mailbox()
        .prepare_space_wake_grant(
            &f.local.device,
            account,
            &wake_request(&f, true, now + 30 * 86_400_000, now),
        )
        .unwrap();
    let store = Fixture::stores()[0];
    let allocation = f
        .local
        .mnemonic
        .derive_mailbox_root(store)
        .unwrap()
        .allocation();
    let key = f
        .local
        .device
        .derive_mailbox_slot(store, allocation)
        .unwrap();
    assert_eq!(
        wake_grant(&one).slot,
        hub_crypto::mailbox::slot_id(key.public_key(), store).unwrap()
    );
    let mut other = wake_request(&f, true, now + 30 * 86_400_000, now);
    other.member_device = DeviceId::from_bytes([44; 32]);
    assert!(matches!(
        f.store
            .mailbox()
            .prepare_space_wake_grant(&f.local.device, account, &other),
        Err(MailboxError::Integrity("wake grant member device"))
    ));
}

#[test]
fn a_legacy_wake_grant_is_repaired_in_place_and_unknown_slots_are_preserved() {
    let f = fixture();
    let account = f.local.account();
    let repo = f.store.mailbox();
    let mut request = wake_request(&f, true, 1_000_000, 100);
    let prepare =
        |req: &SpaceWakeGrantRequest| repo.prepare_space_wake_grant(&f.local.device, account, req);
    let first = prepare(&request).unwrap();
    let mut old = wake_grant(&first);
    let mut update = first.update.decode().unwrap();
    let mut seed = |grant: &WakeGrant| {
        update.payload = BoundedBytes::new(encode_canonical_body(grant).unwrap()).unwrap();
        let bytes = CanonicalBytes::from_value(&update).unwrap();
        let database = f.store.database();
        let tx = crate::durable_write(&database).unwrap();
        owner::merge_grant_decisions(
            &tx,
            account,
            &StoreGrantState {
                store_id: Fixture::stores()[0],
                updates: BoundedVec::new(vec![bytes.clone()]).unwrap(),
                ext: Default::default(),
            },
        )
        .unwrap();
        tx.commit().unwrap();
        bytes
    };
    old.slot =
        hub_crypto::mailbox::slot_id(f.local.device.signing_key().public_key(), request.store)
            .unwrap();
    old.revision = 8;
    seed(&old);
    let fixed = prepare(&request).unwrap();
    assert!(fixed.changed);
    assert_eq!(fixed.revision, 9);
    assert_eq!(wake_grant(&fixed).id, old.id);
    assert_ne!(wake_grant(&fixed).slot, old.slot);
    assert!(!prepare(&request).unwrap().changed);
    old.revision = 10;
    seed(&old);
    request.active = false;
    let revoked = prepare(&request).unwrap();
    assert_eq!(wake_grant(&revoked).state, GrantState::REVOKED);
    assert_eq!(wake_grant(&revoked).slot, wake_grant(&fixed).slot);
    old.revision = 12;
    old.slot = hub_core::mailbox::ids::SlotId::from_bytes([19; 16]);
    let foreign = seed(&old);
    assert!(matches!(prepare(&request), Err(MailboxError::Integrity(_))));
    assert_eq!(
        repo.own_grant_decision(account, request.store, GrantKind::WAKE, old.id)
            .unwrap()
            .unwrap()
            .as_bytes(),
        foreign.as_bytes()
    );
}

/// Lifetime caps audit 2026-11-29 (L12): a revoked contact decision leaves the owner's ledger
/// once its store applies it and raises the revision floor, so the ledger holds the live grants
/// however many contacts were ever revoked; a new or re-activated grant starts above the floor,
/// and a stale sibling row the store answers RETIRED leaves too.
#[test]
fn seventy_thousand_revoked_contacts_leave_the_ledger_and_grants_keep_working() {
    use hub_core::mailbox::allocation_binding::AllocationBindingExtensions;
    let f = fixture();
    let account = f.local.account();
    let store = Fixture::stores()[0];
    let repo = f.store.mailbox();
    let current = repo.current_control_image(account).unwrap().unwrap();
    let control = repo.store_control(account, store).unwrap().unwrap();
    let allocation = control.roster.decode().unwrap().allocation;
    let secret = MailboxSecret::from_bytes(current.row().mrs.into());
    let peer = |index: u32| {
        let mut bytes = [0x6d; 32];
        bytes[..4].copy_from_slice(&index.to_be_bytes());
        AccountId::from_bytes(bytes)
    };
    let decision = |peer: AccountId, revision: u32, state: GrantState| {
        let id = secret.grant_id(store, allocation, peer).unwrap();
        let grant = Grant {
            id,
            write_key: secret
                .grant_write_key(store, peer, revision)
                .unwrap()
                .public_key()
                .into_bytes(),
            revision,
            max_items: 23,
            max_bytes: 9000,
            message_wakes_per_hour: 7,
            call_wakes_per_hour: 2,
            state,
            ext: Default::default(),
        };
        let update = CanonicalBytes::from_value(&GrantUpdate {
            kind: GrantKind::WRITE,
            id,
            payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
            ext: AllocationBindingExtensions::new(*secret.grant_tag(store, peer).unwrap()),
        })
        .unwrap();
        (id, update)
    };
    let ledger = |update| StoreGrantState {
        store_id: store,
        updates: BoundedVec::new(vec![update]).unwrap(),
        ext: Default::default(),
    };
    let indexes = (0..70_000_u32).collect::<Vec<_>>();
    for chunk in indexes.chunks(2_000) {
        let tx = crate::durable_write(&f.store.database()).unwrap();
        for index in chunk {
            let (id, active) = decision(peer(*index), 1, GrantState::ACTIVE);
            owner::merge_grant_decisions(&tx, account, &ledger(active)).unwrap();
            let (_, revoked) = decision(peer(*index), 2, GrantState::REVOKED);
            owner::merge_grant_decisions(&tx, account, &ledger(revoked)).unwrap();
            // The revocation is held until its store applies it, then leaves.
            assert!(
                !owner::retire_acknowledged_grant(
                    &tx,
                    account,
                    store,
                    GrantKind::WRITE,
                    id,
                    GrantAcknowledgement::Applied(1),
                )
                .unwrap()
            );
            assert!(
                owner::retire_acknowledged_grant(
                    &tx,
                    account,
                    store,
                    GrantKind::WRITE,
                    id,
                    GrantAcknowledgement::Applied(2),
                )
                .unwrap()
            );
        }
        tx.commit().unwrap();
    }
    assert!(
        repo.own_grant_page(account, store, None, 64)
            .unwrap()
            .updates
            .is_empty()
    );
    let floor = |f: &Fixture| {
        owner::grant_revision_floor(&f.store.database().begin_read().unwrap(), account, store)
            .unwrap()
    };
    assert_eq!(floor(&f), 2);

    // A stale sibling's active row of a dropped grant: the store answers RETIRED and it leaves.
    let (stale_id, stale) = decision(peer(9), 1, GrantState::ACTIVE);
    let tx = crate::durable_write(&f.store.database()).unwrap();
    owner::merge_grant_decisions(&tx, account, &ledger(stale)).unwrap();
    assert!(
        !owner::retire_acknowledged_grant(
            &tx,
            account,
            store,
            GrantKind::WRITE,
            stale_id,
            GrantAcknowledgement::Applied(1),
        )
        .unwrap(),
        "an applied active decision never leaves"
    );
    assert!(
        owner::retire_acknowledged_grant(
            &tx,
            account,
            store,
            GrantKind::WRITE,
            stale_id,
            GrantAcknowledgement::Retired(2),
        )
        .unwrap()
    );
    tx.commit().unwrap();

    // New and re-activated grants start above the floor, and revoking still works.
    for peer in [peer(70_000), peer(5)] {
        let batch = repo
            .prepare_own_grant(
                &f.local.device,
                account,
                peer,
                store,
                OwnGrantChange::Activate(policy()),
            )
            .unwrap();
        assert_eq!(grant(&batch).revision, 3);
        assert_eq!(grant(&batch).state, GrantState::ACTIVE);
        let revoked = repo
            .prepare_own_grant(
                &f.local.device,
                account,
                peer,
                store,
                OwnGrantChange::Revoke,
            )
            .unwrap();
        assert_eq!(grant(&revoked).revision, 4);
        assert_eq!(grant(&revoked).state, GrantState::REVOKED);
    }
}
