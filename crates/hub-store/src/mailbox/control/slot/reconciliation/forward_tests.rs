//! Opaque decisions remain committed; unsupported parent/Auth semantics grant no readiness.
#![allow(clippy::unwrap_used)]
use super::tests::{activate, reply};
use super::*;
use crate::mailbox::{
    control::slot::tests::{install, prepare},
    test_support::Fixture,
};
use hub_core::codec::CanonicalBody;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalWireError,
    mailbox::{
        grant_digest::grant_digest,
        grants::{GrantKind, StoreGrantState},
    },
};

#[test]
fn oversized_local_decision_is_rejected_before_copying_it() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let batch = activate(&f, &prepared);
    let update = batch.grants.as_slice().first().unwrap().decode().unwrap();
    let key = owner::grant_decision_key(
        f.local.account(),
        prepared.store_id(),
        update.kind,
        update.id,
    );
    let bytes = vec![0; hub_core::mailbox::grants::GrantUpdate::MAX_BODY_BYTES + 1];
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(schema::MAILBOX_OWN_GRANTS)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        prepared.own_grant_snapshot(&f.store, &f.local.device),
        Err(MailboxError::Integrity("grant digest decision bytes"))
    ));
}

#[test]
fn opaque_decisions_participate_in_the_exact_digest_without_granting_rights() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let active = activate(&f, &prepared);
    let mut opaque = active.grants.as_slice().first().unwrap().decode().unwrap();
    opaque.kind = GrantKind::from_code(77).unwrap();
    opaque.payload = BoundedBytes::new(vec![42]).unwrap();
    let exact =
        CanonicalBytes::from_bytes_preserving_unknown(postcard::to_allocvec(&opaque).unwrap())
            .unwrap();
    let state = StoreGrantState {
        store_id: prepared.store_id(),
        updates: BoundedVec::new(vec![exact]).unwrap(),
        ext: Default::default(),
    };
    let tx = crate::durable_write(&f.store.database()).unwrap();
    owner::merge_grant_decisions(&tx, f.local.account(), &state).unwrap();
    tx.commit().unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let page = f
        .store
        .mailbox()
        .own_grant_page(f.local.account(), prepared.store_id(), None, 64)
        .unwrap();
    assert_eq!(page.updates.len(), 2);
    let complete = StoreGrantState {
        updates: BoundedVec::new(page.updates).unwrap(),
        ..state
    };
    assert_eq!(
        snapshot.digest(),
        grant_digest(&complete, prepared.allocation()).unwrap()
    );
}

#[test]
fn a_wake_decision_joins_the_exact_digest_like_a_friend_grant() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let now = 1_800_000_000_000;
    f.store
        .mailbox()
        .prepare_space_wake_grant(
            &f.local.device,
            f.local.account(),
            &crate::mailbox::control::SpaceWakeGrantRequest {
                store: prepared.store_id(),
                room: hub_core::ids::RoomId::from_bytes([31; 32]),
                waker: hub_core::ids::IrohEndpointId::from_bytes([32; 32]),
                member_device: f.local.device.device_id(),
                active: true,
                wakes_per_hour: 30,
                not_after_ms: now + 30 * 86_400_000,
                renew_before_ms: now,
                revision: 0,
            },
        )
        .unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let page = f
        .store
        .mailbox()
        .own_grant_page(f.local.account(), prepared.store_id(), None, 64)
        .unwrap();
    let complete = StoreGrantState {
        store_id: prepared.store_id(),
        updates: BoundedVec::new(page.updates).unwrap(),
        ext: Default::default(),
    };
    assert_eq!(
        snapshot.digest(),
        grant_digest(&complete, prepared.allocation()).unwrap()
    );
}

#[test]
fn critical_ledger_metadata_pauses_only_its_store_and_preserves_bytes() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let state = StoreGrantState {
        store_id: prepared.store_id(),
        updates: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let mut bytes = encode_canonical_body(&state).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 42]);
    let key = owner::ledger_key(f.local.account(), prepared.store_id());
    let tx = crate::durable_write(&f.store.database()).unwrap();
    tx.open_table(schema::MAILBOX_OWN_GRANTS)
        .unwrap()
        .insert(key.as_slice(), bytes.as_slice())
        .unwrap();
    tx.commit().unwrap();
    assert!(matches!(
        prepared.own_grant_snapshot(&f.store, &f.local.device),
        Err(MailboxError::Canonical(CanonicalWireError::Unknown(_)))
    ));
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
    other.own_grant_snapshot(&f.store, &f.local.device).unwrap();
    let read = f.store.database().begin_read().unwrap();
    assert_eq!(
        read.open_table(schema::MAILBOX_OWN_GRANTS)
            .unwrap()
            .get(key.as_slice())
            .unwrap()
            .unwrap()
            .value(),
        bytes
    );
}

#[test]
fn unknown_auth_remains_unsupported_without_changing_observed_hints() {
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let before = f
        .store
        .mailbox()
        .store_control(f.local.account(), prepared.store_id())
        .unwrap();
    let mut bytes = encode_canonical_body(&reply(&prepared, &snapshot)).unwrap();
    bytes.extend_from_slice(&[3, 3, 1, 42]);
    let (response, _) =
        hub_core::codec::decode_canonical_body_preserving_unknown::<AuthReply>(&bytes).unwrap();
    assert!(matches!(
        prepared.observe_auth(&f.store, &f.local.device, &snapshot, &response),
        Err(MailboxError::Canonical(CanonicalWireError::Unknown(_)))
    ));
    assert!(
        f.store
            .mailbox()
            .store_control(f.local.account(), prepared.store_id())
            .unwrap()
            == before
    );
}

/// The grant GC rule on the client: a provider-check grant's revocation removes its row, so the
/// ledger's digest is the one of the remaining decisions, as the store's is.
#[test]
fn a_revoked_probe_grant_leaves_the_ledger_and_its_digest() {
    use hub_core::mailbox::grants::{Grant, GrantExtensions, GrantState, GrantUpdate};
    let f = Fixture::new();
    install(&f, true, 1);
    let prepared = prepare(&f).unwrap();
    activate(&f, &prepared);
    let tag = [202; 32];
    let id = hub_core::mailbox::allocation_binding::grant_id(prepared.allocation(), &tag).unwrap();
    let probe = |revision, state| {
        CanonicalBytes::<GrantUpdate, 219>::from_value(&GrantUpdate {
            kind: GrantKind::WRITE,
            id,
            payload: BoundedBytes::new(
                hub_core::codec::encode_canonical_body(&Grant {
                    id,
                    write_key: [9; 32],
                    revision,
                    max_items: 1,
                    max_bytes: 8192,
                    message_wakes_per_hour: 0,
                    call_wakes_per_hour: 0,
                    state,
                    ext: GrantExtensions {
                        probe_slot: Some(hub_core::mailbox::ids::SlotId::from_bytes([5; 16])),
                        ..Default::default()
                    },
                })
                .unwrap(),
            )
            .unwrap(),
            ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(tag),
        })
        .unwrap()
    };
    let merge = |update| {
        let state = StoreGrantState {
            store_id: prepared.store_id(),
            updates: BoundedVec::new(vec![update]).unwrap(),
            ext: Default::default(),
        };
        let tx = crate::durable_write(&f.store.database()).unwrap();
        owner::merge_grant_decisions(&tx, f.local.account(), &state).unwrap();
        tx.commit().unwrap();
    };
    let page = || {
        f.store
            .mailbox()
            .own_grant_page(f.local.account(), prepared.store_id(), None, 64)
            .unwrap()
            .updates
    };
    let before = page();
    merge(probe(1, GrantState::ACTIVE));
    assert_eq!(page().len(), before.len() + 1);
    merge(probe(2, GrantState::REVOKED));
    assert!(page() == before, "the revoked probe left the ledger");
    let snapshot = prepared
        .own_grant_snapshot(&f.store, &f.local.device)
        .unwrap();
    let complete = StoreGrantState {
        store_id: prepared.store_id(),
        updates: BoundedVec::new(before).unwrap(),
        ext: Default::default(),
    };
    assert_eq!(
        snapshot.digest(),
        grant_digest(&complete, prepared.allocation()).unwrap()
    );
}
