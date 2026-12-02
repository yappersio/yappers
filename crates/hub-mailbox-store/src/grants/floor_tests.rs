//! Lifetime caps audit 2026-11-29 (L12): a revoked contact grant leaves the store's table and
//! raises the allocation's revision floor, so the table and its byte charge hold the live
//! grants however many contacts were ever revoked, and a stale decision below the floor never
//! applies again.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        allocation_binding::{AllocationBindingExtensions, grant_id},
        grant_digest::grant_digest,
        grant_merge::merge_grant_updates,
        grants::StoreGrantState,
    },
};

/// More distinct contacts than the old 65,536 retained-revocation bound.
const CONTACTS: u32 = 70_000;

fn tag(contact: u32) -> [u8; 32] {
    let mut tag = [0x5c; 32];
    tag[..4].copy_from_slice(&contact.to_be_bytes());
    tag
}

fn contact(
    f: &Fixture,
    contact: u32,
    revision: u32,
    state: GrantState,
) -> CanonicalBytes<GrantUpdate, 219> {
    let tag = tag(contact);
    let id = grant_id(f.allocation, &tag).unwrap();
    let grant = Grant {
        id,
        write_key: f.writer.public_key().into_bytes(),
        revision,
        max_items: 100,
        max_bytes: 65_536,
        message_wakes_per_hour: 2,
        call_wakes_per_hour: 1,
        state,
        ext: Default::default(),
    };
    CanonicalBytes::from_value(&GrantUpdate {
        kind: GrantKind::WRITE,
        id,
        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new(tag),
    })
    .unwrap()
}

struct Batches<'a> {
    f: &'a Fixture,
    sent: u64,
}

impl Batches<'_> {
    fn apply(&mut self, mut updates: Vec<CanonicalBytes<GrantUpdate, 219>>) -> GrantBatchReply {
        updates.sort_by_key(|bytes| {
            let update = bytes.decode().unwrap();
            (update.kind, update.id)
        });
        self.sent += 1;
        // A hundred batches a minute stays under the per-slot control rate.
        let clock = ClockSample {
            wall_ms: self.f.clock.wall_ms + self.sent * 600,
            monotonic_ms: self.f.clock.monotonic_ms + self.sent * 600,
        };
        let mut context = self.f.context(0, 0);
        context.request_id[..8].copy_from_slice(&self.sent.to_be_bytes());
        self.f
            .store
            .grant_batch(
                &self.f.actors[0],
                &context,
                &GrantBatch {
                    grants: BoundedVec::new(updates).unwrap(),
                    ext: Default::default(),
                },
                clock,
            )
            .unwrap()
            .into_outcome()
    }
}

fn usage(f: &Fixture) -> ControlUsage {
    f.store
        .read(|tx| Ok(tables::get(tx, schema::USAGE, &usage_key(f.allocation))?.unwrap()))
        .unwrap()
}

fn states(reply: &GrantBatchReply) -> Vec<(GrantResultState, u32)> {
    reply
        .results
        .as_slice()
        .iter()
        .map(|result| {
            let result = result.decode().unwrap();
            (result.state, result.revision)
        })
        .collect()
}

#[test]
fn seventy_thousand_revoked_contacts_leave_no_rows_and_grants_keep_working() {
    let f = Fixture::new(1);
    // The fixture's own seeded contact grant stays live throughout.
    let seeded: StoredGrant = f
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::GRANTS,
                &schema::grant_key(GrantKind::WRITE, f.grant_id),
            )?
            .unwrap())
        })
        .unwrap();
    let mut batches = Batches { f: &f, sent: 0 };
    let chunks = (0..CONTACTS).collect::<Vec<_>>();
    // Every new grant starts above the floor the previous revocations raised, as the owner's
    // ledger composes it.
    let mut floor = 0;
    for chunk in chunks.chunks(64) {
        let active = chunk
            .iter()
            .map(|index| contact(&f, *index, floor + 1, GrantState::ACTIVE))
            .collect();
        assert!(
            states(&batches.apply(active))
                .iter()
                .all(|state| *state == (GrantResultState::APPLIED, floor + 1))
        );
        let revoked = chunk
            .iter()
            .map(|index| contact(&f, *index, floor + 2, GrantState::REVOKED))
            .collect();
        assert!(
            states(&batches.apply(revoked))
                .iter()
                .all(|state| *state == (GrantResultState::APPLIED, floor + 2))
        );
        floor += 2;
        assert_eq!(usage(&f).ext.grant_floor, Some(floor));
    }
    let after = usage(&f);
    assert_eq!((after.active, after.retired), (1, 0));
    let rows = f
        .store
        .read(|tx| tables::scan_prefix(tx, schema::GRANTS, &[], None, 16, 1 << 20))
        .unwrap();
    assert_eq!(
        rows.len(),
        1,
        "only the seeded live grant stays; no revoked contact does"
    );

    // A stale sibling replaying an old decision of a dropped grant, or a new grant composed
    // below the floor, is answered RETIRED with the floor; nothing applies.
    let stale = batches.apply(vec![
        contact(&f, 7, 1, GrantState::ACTIVE),
        contact(&f, 8, floor, GrantState::ACTIVE),
        contact(&f, 9, floor, GrantState::REVOKED),
        contact(&f, CONTACTS + 1, 1, GrantState::ACTIVE),
    ]);
    assert!(
        states(&stale)
            .iter()
            .all(|state| *state == (GrantResultState::RETIRED, floor))
    );
    assert_eq!(usage(&f).active, 1);

    // A new grant above the floor applies, as does a re-activation of a former contact; a
    // later revoke of it raises the floor again.
    let fresh = batches.apply(vec![
        contact(&f, CONTACTS, floor + 1, GrantState::ACTIVE),
        contact(&f, 7, floor + 1, GrantState::ACTIVE),
    ]);
    assert!(
        states(&fresh)
            .iter()
            .all(|state| *state == (GrantResultState::APPLIED, floor + 1))
    );
    assert_eq!(usage(&f).active, 3);
    let revoked = batches.apply(vec![contact(&f, 7, floor + 2, GrantState::REVOKED)]);
    assert_eq!(states(&revoked), [(GrantResultState::APPLIED, floor + 2)]);
    assert_eq!(usage(&f).ext.grant_floor, Some(floor + 2));

    // The owner's settled ledger after the same decisions holds the live grants and
    // commits to the store's digest.
    let ledger = merge_grant_updates(
        &StoreGrantState {
            store_id: f.store.config.store_id,
            updates: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        },
        f.store.config.store_id,
        &[
            seeded.update.clone(),
            contact(&f, CONTACTS, floor + 1, GrantState::ACTIVE),
            contact(&f, 7, floor + 2, GrantState::REVOKED),
        ],
    )
    .unwrap();
    assert_eq!(ledger.updates.len(), 2);
    assert_eq!(
        hub_core::mailbox::grants::revision_floor(&ledger),
        floor + 2
    );
    assert_eq!(revoked.digest, grant_digest(&ledger, f.allocation).unwrap());
}
