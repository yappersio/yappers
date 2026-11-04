//! Closure is a signed root decision, keeps the final inbox readable and survives restart.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::test_support::Fixture;
fn close(f: &mut Fixture, closed: bool) {
    control(f, closed, false);
}
fn control(f: &mut Fixture, closed: bool, provisional: bool) {
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.ext.closed = Some(closed);
    roster.ext.provisional = Some(provisional);
    roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 48);
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: f.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::SLOT_SET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _ = f.store.slot_set(&context, &request, f.clock).unwrap();
    f.roster = roster;
}
#[test]
fn old_allocation_refuses_writes_keeps_final_reads_and_reopens_only_at_a_higher_signed_revision() {
    let mut f = Fixture::new(1);
    let accepted = crate::put::tests::copy_request(&f, 70, hub_core::mailbox::copy::Wake::NONE);
    let _ = f
        .store
        .put(f.clock, None, &f.context(0, 50), &accepted)
        .unwrap();
    close(&mut f, true);
    let mut f = f.reopen();
    let refused = crate::put::tests::copy_request(&f, 71, hub_core::mailbox::copy::Wake::NONE);
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &refused),
        Err(StoreError::AllocationClosed)
    ));
    let context = f.context(0, 57);
    let mut status = hub_core::mailbox::requests::Status {
        grant_id: f.grant_id,
        ids: hub_core::bounded::BoundedVec::new(vec![hub_core::mailbox::ids::CopyId::from_bytes(
            [70; 32],
        )])
        .unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    status.signature = f
        .writer
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::STATUS.code(),
            &status.unsigned_bytes().unwrap(),
        )
        .unwrap();
    assert!(matches!(
        f.store.status(f.clock, None, &context, &status),
        Err(StoreError::AllocationClosed)
    ));
    let get = hub_core::mailbox::inbox::Get {
        ids: hub_core::bounded::BoundedVec::new(vec![hub_core::mailbox::ids::CopyId::from_bytes(
            [70; 32],
        )])
        .unwrap(),
        byte_budget: 8192,
        ext: Default::default(),
    };
    let rows = f
        .store
        .get(f.clock, &f.actors[0], &f.context(0, 56), &get)
        .unwrap();
    assert_eq!(
        rows[0].as_ref().unwrap().state,
        hub_core::mailbox::replies::GetState::BODY
    );
    close(&mut f, false);
    let _ = f
        .store
        .put(f.clock, None, &f.context(0, 50), &refused)
        .unwrap();
}

#[test]
fn checking_a_closed_allocation_does_not_reenable_old_grants_and_the_probe_targets_only_its_own_slot()
 {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        mailbox::{
            grants::{Grant, GrantExtensions, GrantKind, GrantState, GrantUpdate},
            requests::{GrantBatch, Put},
        },
    };
    let mut f = Fixture::new(2);
    close(&mut f, true);
    control(&mut f, false, true);
    let old = crate::put::tests::copy_request(&f, 72, hub_core::mailbox::copy::Wake::NONE);
    assert!(matches!(
        f.store.put(f.clock, None, &f.context(0, 50), &old),
        Err(StoreError::AllocationClosed)
    ));
    let tag = [202; 32];
    let grant = hub_core::mailbox::allocation_binding::grant_id(f.allocation, &tag).unwrap();
    let key = hub_crypto::mailbox::MailboxSigningKey::from_seed([203; 32].into());
    let update = GrantUpdate {
        kind: GrantKind::WRITE,
        id: grant,
        payload: BoundedBytes::new(
            hub_core::codec::encode_canonical_body(&Grant {
                id: grant,
                write_key: key.public_key().into_bytes(),
                revision: 1,
                max_items: 1,
                max_bytes: 8192,
                message_wakes_per_hour: 0,
                call_wakes_per_hour: 0,
                state: GrantState::ACTIVE,
                ext: GrantExtensions {
                    probe_slot: Some(f.slots[0]),
                    ..Default::default()
                },
            })
            .unwrap(),
        )
        .unwrap(),
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(tag),
    };
    let _ = f
        .store
        .grant_batch(
            &f.actors[0],
            &f.context(0, 59),
            &GrantBatch {
                grants: BoundedVec::new(vec![CanonicalBytes::from_value(&update).unwrap()])
                    .unwrap(),
                ext: Default::default(),
            },
            f.clock,
        )
        .unwrap();
    let mut copy = old.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.grant_id = grant;
    header.not_after = f.clock.wall_ms + 600_000;
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    let context = f.context(0, 50);
    let mut put = Put {
        copy: CanonicalBytes::from_value(&copy).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    put.signature = key
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &put.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _ = f.store.put(f.clock, None, &context, &put).unwrap();
    let pending = hub_core::mailbox::inbox::Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    };
    assert_eq!(
        f.store
            .pending(f.clock, &f.actors[0], &f.context(0, 60), &pending)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        f.store
            .pending(f.clock, &f.actors[1], &f.context(1, 60), &pending)
            .unwrap()
            .items
            .is_empty()
    );
}
