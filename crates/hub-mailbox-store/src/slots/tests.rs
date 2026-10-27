//! Opaque slot records reserve positions without disabling understood siblings.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    control::tests::signed_mutation,
    put::tests::{ack, copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    codec::decode_canonical_body,
    mailbox_next::{
        copy::Wake,
        inbox::AckDisposition,
        ops::FrameKind,
        provisioning::RosterSlot,
        requests::{Auth, AuthRole},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox_next::{MailboxSigningKey, slot_id};

fn raw(f: &Fixture, index: usize) -> Vec<u8> {
    f.store
        .read(|tx| {
            Ok(tables::raw_get(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[index]),
            )?
            .unwrap())
        })
        .unwrap()
}

fn authenticate(
    f: &Fixture,
    index: usize,
) -> crate::Result<(crate::Actor, hub_core::mailbox_next::replies::AuthReply)> {
    let context = f.context(index, 95);
    let mut request = Auth {
        role: AuthRole::SLOT,
        allocation: f.allocation,
        slot: f.slots[index],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = f.slot_keys[index]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::AUTH.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store.authenticate(&context, &request, f.clock)
}

#[test]
fn opaque_current_slot_keeps_position_without_blocking_other_auth_put_or_rosters() {
    let f = Fixture::new(2);
    let original: SlotRecord = decode_canonical_body(&raw(&f, 1)).unwrap();
    let mut opaque = raw(&f, 1);
    opaque.extend_from_slice(&[3, 3, 1, 9]);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[1]),
                &opaque,
            )
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(authenticate(&f, 1), Err(StoreError::Unsupported)));
    authenticate(&f, 0).unwrap();
    submit(&f, &copy_request(&f, 71, Wake::NONE));
    assert_eq!(meta(&f, 71).unwrap().pending_bitmap.count_ones(), 1);
    assert_eq!(raw(&f, 1), opaque);
    let key = MailboxSigningKey::from_seed([220; 32].into());
    let new_id = slot_id(key.public_key(), f.store.config().store_id).unwrap();
    let mut roster = f.roster.clone();
    roster.revision += 1;
    let mut slots = roster
        .slots
        .into_inner()
        .into_iter()
        .filter(|bytes| bytes.decode().unwrap().slot != f.slots[1])
        .collect::<Vec<_>>();
    slots.push(
        CanonicalBytes::from_value(&RosterSlot {
            slot: new_id,
            slot_key: key.public_key().into_bytes(),
            pending: false,
            activation_rule: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    slots.sort_by_key(|bytes| bytes.decode().unwrap().slot);
    roster.slots = BoundedVec::new(slots).unwrap();
    let request = signed_mutation(&f, roster, 0, FrameKind::SLOT_SET);
    f.store
        .slot_set(&f.context(0, 30), &request, f.clock)
        .unwrap()
        .into_outcome();
    let new: SlotRecord = f
        .store
        .read(|tx| {
            Ok(tables::get(tx, schema::SLOTS, &schema::slot_key(f.allocation, new_id))?.unwrap())
        })
        .unwrap();
    assert_ne!(new.bitmap_position, original.bitmap_position);
    assert_eq!(
        f.store
            .read(|tx| Ok(tables::raw_get(
                tx,
                schema::REMOVED_SLOTS,
                &schema::slot_key(f.allocation, f.slots[1])
            )?
            .unwrap()))
            .unwrap(),
        opaque
    );
    authenticate(&f, 0).unwrap();
    submit(&f, &copy_request(&f, 72, Wake::NONE));
    assert_eq!(meta(&f, 72).unwrap().pending_bitmap.count_ones(), 2);
}

#[test]
fn malformed_slot_is_integrity_error_instead_of_a_no_rights_opaque_entry() {
    let f = Fixture::new(2);
    let mut truncated = raw(&f, 1);
    truncated.truncate(20);
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(
                tx,
                schema::SLOTS,
                &schema::slot_key(f.allocation, f.slots[1]),
                &truncated,
            )
        })
        .unwrap()
        .into_outcome();
    assert!(matches!(authenticate(&f, 1), Err(StoreError::Integrity)));
    let mut roster = f.roster.clone();
    roster.revision += 1;
    let request = signed_mutation(&f, roster, 0, FrameKind::SLOT_SET);
    assert!(matches!(
        f.store.slot_set(&f.context(0, 30), &request, f.clock),
        Err(StoreError::Integrity)
    ));
}

#[test]
fn pending_bit_changes_only_rewrite_small_counter_rows() {
    let f = Fixture::new(2);
    let before = [raw(&f, 0), raw(&f, 1)];
    submit(&f, &copy_request(&f, 73, Wake::NONE));
    ack(&f, 0, 73, AckDisposition::STORED);
    assert_eq!(raw(&f, 0), before[0]);
    assert_eq!(raw(&f, 1), before[1]);
    for (index, bytes) in before.iter().enumerate() {
        let row: SlotRecord = decode_canonical_body(bytes).unwrap();
        assert_eq!(
            f.store
                .read(|tx| crate::slot_counts::count(
                    tx,
                    f.allocation,
                    f.slots[index],
                    row.bitmap_position
                ))
                .unwrap(),
            u32::try_from(index).unwrap()
        );
    }
}
