//! Waiting replacements do not inherit a removed slot's sole pending bit.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{ack, copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    mailbox::{copy::Wake, inbox::AckDisposition, provisioning::RosterSlot},
};
use hub_crypto::mailbox::{MailboxSigningKey, slot_id};

#[test]
fn full_position_sole_reader_removal_terminalizes_before_waiting_slot_installs() {
    let f = Fixture::new(32);
    submit(&f, &copy_request(&f, 92, Wake::NONE));
    let sole = *f.slots.iter().min().unwrap();
    for (index, slot) in f.slots.iter().enumerate() {
        if *slot != sole {
            ack(&f, index, 92, AckDisposition::NOT_ADDRESSED);
        }
    }
    assert_eq!(meta(&f, 92).unwrap().pending_bitmap.count_ones(), 1);
    assert!(!meta(&f, 92).unwrap().holder_evidence);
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
        .map(|(key, slot)| {
            CanonicalBytes::from_value(&RosterSlot {
                slot: *slot,
                slot_key: key.public_key().into_bytes(),
                pending: false,
                activation_rule: None,
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect::<Vec<_>>();
    slots.sort_by_key(|slot| slot.decode().unwrap().slot);
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(slots).unwrap();
    roster = f
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(f.service.public_key(), roster)
        .unwrap();
    let context = f.context(0, 54);
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: ids[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::SLOT_SET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store
        .slot_set(&context, &request, f.clock)
        .unwrap()
        .into_outcome();
    assert!(
        f.store
            .read(|tx| tables::scan_prefix(
                tx,
                schema::SLOTS,
                f.allocation.as_bytes(),
                None,
                33,
                65536
            ))
            .unwrap()
            .is_empty()
    );
    // Every position remains reserved to a predecessor. Clearing the sole bit
    // ends this original custody before any replacement has a position/right.
    f.store
        .maintain_slots(f.clock, f.allocation)
        .unwrap()
        .into_outcome();
    assert!(meta(&f, 92).is_none());
    assert!(
        f.store
            .read(|tx| tables::raw_get(
                tx,
                schema::TOMBSTONES,
                &crate::data::tombstone_key(
                    hub_core::mailbox::ids::CopyId::from_bytes([92; 32]),
                    f.allocation
                )
            ))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.store
            .read(|tx| tables::scan_prefix(
                tx,
                schema::SLOTS,
                f.allocation.as_bytes(),
                None,
                33,
                65536
            ))
            .unwrap()
            .len(),
        1
    );
    for _ in 0..3 {
        f.store
            .maintain_slots(f.clock, f.allocation)
            .unwrap()
            .into_outcome();
    }
    assert!(meta(&f, 92).is_none());
    assert!(
        f.store
            .read(|tx| tables::raw_get(tx, schema::COPY_BODIES, &[92; 32]))
            .unwrap()
            .is_none()
    );
}
