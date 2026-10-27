//! Exact retained own-history retries remain authenticated slot activity.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    put::tests::{copy_request, meta},
    test_support::Fixture,
};
use hub_core::{
    codec::CanonicalBytes,
    mailbox_next::{ids::GrantId, inbox::Pending},
};

#[test]
fn retained_own_history_retry_reactivates_the_author_without_changing_custody() {
    let mut f = Fixture::new(2);
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    let mut request = copy_request(&f, 73, Wake::NONE);
    let mut copy = request.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes([0; 16]);
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    request.copy = CanonicalBytes::from_value(&copy).unwrap();
    let context = f.context(0, 83);
    request.signature = f.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store
        .put(f.clock, Some(&f.actors[0]), &context, &request)
        .unwrap()
        .into_outcome();
    let original = meta(&f, 73).unwrap();
    f.clock.wall_ms += 15 * 86_400_000;
    f.clock.monotonic_ms += 15 * 86_400_000;
    let _ = f
        .store
        .pending(
            f.clock,
            &f.actors[1],
            &f.context(1, 84),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    for _ in 0..2 {
        let _ = f.store.maintain_slots(f.clock, f.allocation).unwrap();
    }
    let key = schema::slot_key(f.allocation, f.slots[0]);
    let row = f
        .store
        .read(|tx| {
            Ok(
                tables::get::<hub_core::mailbox_next::storage_types::slots::SlotRecord>(
                    tx,
                    schema::SLOTS,
                    &key,
                )?
                .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(row.state, SlotState::DORMANT);
    f.store
        .put(f.clock, Some(&f.actors[0]), &context, &request)
        .unwrap()
        .into_outcome();
    let row = f
        .store
        .read(|tx| {
            Ok(
                tables::get::<hub_core::mailbox_next::storage_types::slots::SlotRecord>(
                    tx,
                    schema::SLOTS,
                    &key,
                )?
                .unwrap(),
            )
        })
        .unwrap();
    assert_eq!(row.state, SlotState::REACTIVATING);
    assert_eq!(u64::from(row.last_seen_day), f.clock.wall_ms / 86_400_000);
    let retained = meta(&f, 73).unwrap();
    assert_eq!(retained.header.as_bytes(), original.header.as_bytes());
    assert_eq!(retained.pending_bitmap, original.pending_bitmap);
    assert_eq!(retained.charged_bytes, original.charged_bytes);
}
