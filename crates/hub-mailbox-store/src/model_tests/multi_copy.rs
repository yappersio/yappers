//! Small exhaustive public-API model of cross-copy ACK, eviction and paged Pending.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{
    put::tests::{ack, copy_request, meta, submit},
    test_support::Fixture,
};
use hub_core::mailbox_next::{
    copy::Wake,
    inbox::{AckDisposition, Pending},
    provisioning::Plan,
};
use std::collections::BTreeMap;

struct CopyState {
    sequence: u64,
    pending: u8,
    holder: bool,
    resident: bool,
}

fn assert_model(f: &Fixture, model: &BTreeMap<u8, CopyState>) {
    for (&id, expected) in model {
        let actual = meta(f, id);
        assert_eq!(actual.is_some(), expected.resident, "id {id}");
        if let Some(actual) = actual {
            assert_eq!(actual.sequence, expected.sequence);
            assert_eq!(actual.holder_evidence, expected.holder);
            for slot in 0..3 {
                let position = f
                    .store
                    .read(|tx| {
                        f.store
                            .current_slot(tx, &f.actors[slot], &f.context(slot, 59))
                    })
                    .unwrap()
                    .position;
                assert_eq!(
                    actual.pending_bitmap & (1 << position) != 0,
                    expected.pending & (1 << slot) != 0
                );
            }
        }
    }
    for slot in 0..3 {
        let mut expected = model
            .iter()
            .filter(|(_, state)| state.resident && state.pending & (1 << slot) != 0)
            .map(|(&id, state)| (state.sequence, id))
            .collect::<Vec<_>>();
        expected.sort();
        let mut observed = Vec::new();
        let mut cursor = 0;
        let mut finished = false;
        for _ in 0..5 {
            let page = f
                .store
                .pending(
                    f.clock,
                    &f.actors[slot],
                    &f.context(slot, 60),
                    &Pending {
                        after_seq: cursor,
                        limit: 1,
                        ext: Default::default(),
                    },
                )
                .unwrap();
            for item in page.items.as_slice() {
                let entry = item.decode().unwrap();
                observed.push((
                    entry.seq,
                    entry.header.decode().unwrap().copy_id.into_bytes()[0],
                ));
            }
            if !page.more {
                finished = true;
                break;
            }
            assert!(page.next_after > cursor);
            cursor = page.next_after;
        }
        assert!(finished, "paging must end without duplicate entries");
        assert_eq!(observed, expected);
    }
}

#[test]
fn eighteen_multi_copy_schedules_match_independent_eviction_and_ack_model() {
    for order in [
        [1, 2, 3],
        [1, 3, 2],
        [2, 1, 3],
        [2, 3, 1],
        [3, 1, 2],
        [3, 2, 1],
    ] {
        for holders in 1_u8..=3 {
            let mut plan = Plan::DEFAULT_CERTIFICATE;
            plan.max_items = 3;
            let f = Fixture::with_plan(3, plan);
            let mut model = BTreeMap::new();
            for (index, &id) in order.iter().enumerate() {
                submit(&f, &copy_request(&f, id, Wake::NONE));
                model.insert(
                    id,
                    CopyState {
                        sequence: index as u64 + 1,
                        pending: 7,
                        holder: false,
                        resident: true,
                    },
                );
            }
            assert_model(&f, &model);
            for (index, &id) in order.iter().take(2).enumerate() {
                let held = holders & (1 << index) != 0;
                ack(
                    &f,
                    0,
                    id,
                    if held {
                        AckDisposition::STORED
                    } else {
                        AckDisposition::NOT_ADDRESSED
                    },
                );
                let state = model.get_mut(&id).unwrap();
                state.pending &= !1;
                state.holder = held;
                assert_model(&f, &model);
            }
            let victim = *model
                .iter()
                .filter(|(_, state)| state.holder)
                .min_by_key(|(_, state)| state.sequence)
                .unwrap()
                .0;
            submit(&f, &copy_request(&f, 4, Wake::NONE));
            model.get_mut(&victim).unwrap().resident = false;
            model.insert(
                4,
                CopyState {
                    sequence: 4,
                    pending: 7,
                    holder: false,
                    resident: true,
                },
            );
            assert_model(&f, &model);
            assert!(
                meta(&f, order[2]).is_some(),
                "sole unacknowledged copy survives pressure"
            );
        }
    }
}
