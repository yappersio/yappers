//! Waiting positions remain isolated while maintenance installs the accepted roster.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox_next::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        ids::CopyId,
        provisioning::RosterSlot,
        requests::Put,
        storage_types::slots::SlotRecord,
    },
};
use hub_crypto::mailbox_next::{MailboxSigningKey, slot_id};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[test]
fn all_positions_wait_for_bounded_clear_and_maintenance_installs_without_client_replay() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = Arc::clone(&free);
    let mut f = Fixture::with_config(32, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    for index in 0_u32..129 {
        let mut identity = [1; 32];
        identity
            .get_mut(..4)
            .unwrap()
            .copy_from_slice(&index.to_be_bytes());
        let header = CopyHeader {
            copy_id: CopyId::from_bytes(identity),
            grant_id: f.grant_id,
            epoch: 1,
            not_after: f.clock.wall_ms + 600_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        };
        let copy = Copy {
            header: CanonicalBytes::from_value(&header).unwrap(),
            enc: [1; 32],
            ciphertext: BoundedBytes::new(vec![2; 1024]).unwrap(),
            ext: Default::default(),
        };
        let context = f.context(0, 50);
        let mut request = Put {
            copy: CanonicalBytes::from_value(&copy).unwrap(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature = f
            .writer
            .sign_command(
                &context.exporter,
                &context.request_id,
                FrameKind::PUT.code(),
                &request.unsigned_bytes().unwrap(),
            )
            .unwrap();
        f.store
            .put(f.clock, None, &context, &request)
            .unwrap()
            .into_outcome();
        f.clock.wall_ms += 1_000;
        f.clock.monotonic_ms += 1_000;
    }
    let keys = (120_u8..152)
        .map(|seed| MailboxSigningKey::from_seed([seed; 32].into()))
        .collect::<Vec<_>>();
    let ids = keys
        .iter()
        .map(|key| slot_id(key.public_key(), f.store.config().store_id).unwrap())
        .collect::<Vec<_>>();
    let mut slots = keys
        .iter()
        .zip(&ids)
        .map(|(key, id)| {
            CanonicalBytes::from_value(&RosterSlot {
                slot: *id,
                slot_key: key.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect::<Vec<_>>();
    slots.sort_by_key(|value| value.decode().unwrap().slot);
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(slots).unwrap();
    roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: ids[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let context = f.context(0, 51);
    request.signature = keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::SLOT_SET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    // New SlotIds are growth even when all occupied positions make the
    // immediate control byte reservation unchanged.
    free.store(1024, Ordering::SeqCst);
    assert!(f.store.slot_set(&context, &request, f.clock).is_err());
    assert_eq!(
        f.store
            .read(|tx| Ok(f
                .store
                .current_allocation(tx, f.allocation)?
                .roster
                .decode()?
                .revision))
            .unwrap(),
        1
    );
    free.store(64 * 1024 * 1024 * 1024, Ordering::SeqCst);
    assert_eq!(
        f.store
            .slot_set(&context, &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &context)),
        Err(StoreError::Auth)
    ));
    f.store
        .maintain_slots(f.clock, f.allocation)
        .unwrap()
        .into_outcome();
    assert_eq!(
        f.store
            .read(|tx| Ok(f.store.current_allocation(tx, f.allocation)?.state))
            .unwrap(),
        AllocationState::READY
    );
    let mut f = f.reopen();
    // Already accepted position reservations transfer even if an operator
    // lowers control limits while predecessor maintenance is still running.
    f.store.config.control_bytes = 0;
    f.store.config.control_bytes_per_allocation = 0;
    for _ in 0..140 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    let positions = f
        .store
        .read(|tx| {
            assert!(
                tables::scan_prefix(
                    tx,
                    schema::REMOVED_SLOTS,
                    f.allocation.as_bytes(),
                    None,
                    33,
                    65536
                )?
                .is_empty()
            );
            let rows =
                tables::scan_prefix(tx, schema::SLOTS, f.allocation.as_bytes(), None, 33, 65536)?;
            assert_eq!(rows.len(), 32);
            rows.into_iter()
                .map(|(_, bytes)| {
                    Ok(
                        hub_core::codec::decode_canonical_body::<SlotRecord>(&bytes)?
                            .bitmap_position,
                    )
                })
                .collect::<Result<BTreeSet<_>>>()
        })
        .unwrap();
    assert_eq!(positions.len(), 32);
}
