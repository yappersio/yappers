//! Deterministic control refusal leaves the independent floor usable; real I/O fences.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{tests::signed_mutation, *};
use crate::{capacity::BackendEvent, test_hooks::CommitPoint, test_support::Fixture};
use hub_core::{bounded::BoundedVec, mailbox::provisioning::RosterSlot};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

fn growing_roster(f: &Fixture) -> RootSlotRoster {
    let mut roster = f.roster.clone();
    roster.revision += 1;
    let key = MailboxSigningKey::from_seed([93; 32].into());
    let mut slots = roster.slots.as_slice().to_vec();
    slots.push(
        CanonicalBytes::from_value(&RosterSlot {
            slot: slot_id(key.public_key(), roster.store_id).unwrap(),
            slot_key: key.public_key().into_bytes(),
            pending: false,
            activation_rule: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    slots.sort_by_key(|bytes| bytes.decode().unwrap().slot);
    roster.slots = BoundedVec::new(slots).unwrap();
    roster
}

fn floor_revision(f: &Fixture) -> u64 {
    let ledger = f.store.ledger.begin_read().unwrap();
    let floor: AdmissionLedger =
        tables::get(&ledger, schema::ADMISSION_LEDGER, f.allocation.as_bytes())
            .unwrap()
            .unwrap();
    floor.roster_revision
}

fn assert_usable(f: &Fixture) {
    assert!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31)))
            .is_ok()
    );
}

#[test]
fn budget_refusal_keeps_the_floor_unchanged_and_allocation_usable() {
    for per_allocation in [false, true] {
        let mut f = Fixture::new(1);
        let request = signed_mutation(&f, growing_roster(&f), 0, FrameKind::SLOT_SET);
        let before = f
            .store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap();
        if per_allocation {
            f.store.config.control_bytes_per_allocation = 0;
        } else {
            // Other allocations hold the whole store-wide control budget.
            let budget = f.store.config.control_bytes;
            f.store
                .write(f.clock, false, |tx, _| {
                    let mut global = counters::global(tx)?;
                    global.control_bytes += budget;
                    counters::put_global(tx, &global)
                })
                .unwrap()
                .into_outcome();
        }
        let error = f
            .store
            .slot_set(&f.context(0, 30), &request, f.clock)
            .err()
            .unwrap();
        assert!(matches!(error, StoreError::Quota | StoreError::Full));
        assert_eq!(floor_revision(&f), 1);
        assert_usable(&f);
        assert!(
            f.store
                .read(|tx| counters::allocation_usage(tx, f.allocation))
                .unwrap()
                == before
        );
        let f = f.reopen();
        assert_eq!(floor_revision(&f), 1);
        assert_usable(&f);
    }
}

#[test]
fn physical_headroom_refusal_happens_before_the_floor_advances() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = Arc::clone(&free);
    let f = Fixture::with_config(1, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    let request = signed_mutation(&f, growing_roster(&f), 0, FrameKind::SLOT_SET);
    free.store(1024, Ordering::SeqCst);
    let error = f
        .store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .err()
        .unwrap();
    assert_eq!(error.code(), hub_core::mailbox::error::STORE_FULL);
    assert_eq!(floor_revision(&f), 1);
    assert_usable(&f);
}

#[test]
fn nongrowing_root_control_survives_existing_control_and_reserve_overages() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = Arc::clone(&free);
    let mut f = Fixture::with_config(2, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .as_slice()
            .iter()
            .filter(|bytes| bytes.decode().unwrap().slot == f.slots[0])
            .cloned()
            .collect(),
    )
    .unwrap();
    let request = signed_mutation(&f, roster, 0, FrameKind::SLOT_SET);
    f.store.config.control_bytes = 0;
    f.store.config.control_bytes_per_allocation = 0;
    free.store(1024, Ordering::SeqCst);
    f.store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(floor_revision(&f), 2);
    assert_usable(&f);
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[1], &f.context(1, 31))),
        Err(StoreError::Auth)
    ));
}

#[test]
fn true_io_between_commits_fences_until_exact_replay_repairs_the_image() {
    let mut f = Fixture::new(1);
    let mut newer = f.roster.clone();
    newer.revision += 1;
    let request = signed_mutation(&f, newer, 0, FrameKind::SLOT_SET);
    let message_disk = Arc::clone(&f.store.message_disk);
    f.store.test_hook = Some(Arc::new(move |point| {
        if point == CommitPoint::AfterLedger {
            message_disk.set_fault_hook(Some(Arc::new(|event| {
                if event == BackendEvent::BeforeWrite {
                    return Err(io::Error::other("injected message file I/O failure"));
                }
                Ok(())
            })))?;
        }
        Ok(())
    }));
    let error = f
        .store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .err()
        .unwrap();
    assert!(error.is_storage_failure());
    f.store.message_disk.set_fault_hook(None).unwrap();
    assert_eq!(floor_revision(&f), 2);
    assert!(matches!(
        f.store
            .read(|tx| f.store.current_slot(tx, &f.actors[0], &f.context(0, 31))),
        Err(StoreError::Rebuild)
    ));
    let f = f.reopen();
    assert_eq!(
        f.store
            .slot_set(&f.context(0, 30), &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::APPLIED
    );
    assert_usable(&f);
    assert_eq!(
        f.store
            .slot_set(&f.context(0, 30), &request, f.clock)
            .unwrap()
            .into_outcome()
            .state,
        ControlState::REPLAY
    );
}

#[test]
fn revision_varint_growth_keeps_reserved_control_charge_and_emergency_access() {
    let free = Arc::new(AtomicU64::new(64 * 1024 * 1024 * 1024));
    let probe = Arc::clone(&free);
    let mut f = Fixture::with_config(1, |config| {
        config.capacity_probe = Some(Arc::new(move |_| Ok(probe.load(Ordering::SeqCst))));
    });
    let mut roster = f.roster.clone();
    roster.revision = 127;
    let request = signed_mutation(&f, roster.clone(), 0, FrameKind::SLOT_SET);
    f.store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    let before = f
        .store
        .read(|tx| counters::allocation_usage(tx, f.allocation))
        .unwrap()
        .control_bytes;
    roster.revision = 128;
    let request = signed_mutation(&f, roster, 0, FrameKind::SLOT_SET);
    f.store.config.control_bytes = 0;
    f.store.config.control_bytes_per_allocation = 0;
    free.store(1024, Ordering::SeqCst);
    f.store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(floor_revision(&f), 128);
    assert_eq!(
        f.store
            .read(|tx| counters::allocation_usage(tx, f.allocation))
            .unwrap()
            .control_bytes,
        before
    );
    assert_usable(&f);
}
