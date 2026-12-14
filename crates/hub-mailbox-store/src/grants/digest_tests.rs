//! Bounded cache rebuilds preserve exact wire digests across mutation and restart.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use super::*;
use crate::test_support::Fixture;
use hub_core::mailbox::{grant_digest::grant_digest, grants::StoreGrantState};

fn batch(f: &Fixture, from: u8, through: u8, revision: u32) -> GrantBatch {
    let mut grants = (from..=through)
        .map(|id| super::tests::known(f, id, revision, GrantState::ACTIVE))
        .collect::<Vec<_>>();
    grants.sort_by_key(|bytes| bytes.decode().unwrap().id);
    GrantBatch {
        grants: BoundedVec::new(grants).unwrap(),
        ext: Default::default(),
    }
}

fn full_digest(f: &Fixture) -> [u8; 32] {
    let rows = f
        .store
        .read(|tx| {
            tables::scan_prefix(
                tx,
                schema::GRANT_ORDER,
                f.allocation.as_bytes(),
                None,
                256,
                64 * 1024,
            )
        })
        .unwrap();
    let updates = f
        .store
        .read(|tx| {
            rows.iter()
                .map(|(key, _)| {
                    let row: StoredGrant = tables::get(tx, schema::GRANTS, &key[32..])?
                        .ok_or(StoreError::Integrity)?;
                    Ok(row.update)
                })
                .collect::<Result<Vec<_>>>()
        })
        .unwrap();
    grant_digest(
        &StoreGrantState {
            store_id: f.store.config.store_id,
            updates: BoundedVec::new(updates).unwrap(),
            ext: Default::default(),
        },
        f.allocation,
    )
    .unwrap()
}

#[test]
fn cache_dirty_generation_restart_and_retry_preserve_exact_digest() {
    let f = Fixture::new(1);
    for (from, through) in [(1, 64), (65, 128)] {
        // Seed77 is already present, so the second batch produces exactly128.
        f.store
            .grant_batch(
                &f.actors[0],
                &f.context(0, 30),
                &batch(&f, from, through, 2),
                f.clock,
            )
            .unwrap()
            .into_outcome();
    }
    let last = batch(&f, 129, 160, 2);
    assert!(matches!(
        f.store
            .grant_batch(&f.actors[0], &f.context(0, 31), &last, f.clock),
        Err(StoreError::RetryLater)
    ));
    assert!(matches!(
        f.store.read(|tx| f.store.grant_digest_tx(tx, f.allocation)),
        Err(StoreError::RetryLater)
    ));
    assert!(
        !f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
    // A later change invalidates the in-flight exact-byte hash before publication.
    let changed = batch(&f, 1, 1, 3);
    assert!(matches!(
        f.store
            .grant_batch(&f.actors[0], &f.context(0, 32), &changed, f.clock),
        Err(StoreError::RetryLater)
    ));
    assert!(
        !f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
    let f = f.reopen();
    assert!(
        !f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
    assert!(
        f.store
            .maintain_grant_digest(f.clock, f.allocation)
            .unwrap()
    );
    let replay = f
        .store
        .grant_batch(&f.actors[0], &f.context(0, 33), &last, f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(replay.digest, full_digest(&f));
    assert!(
        replay
            .results
            .as_slice()
            .iter()
            .all(|row| row.decode().unwrap().state == GrantResultState::STALE)
    );
}

#[test]
fn cached_digest_lookup_does_not_scan_grant_rows() {
    let f = Fixture::new(1);
    let expected = f
        .store
        .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
        .unwrap();
    f.store
        .write(f.clock, false, |tx, _| {
            tables::raw_put(
                tx,
                schema::GRANT_ORDER,
                &[f.allocation.as_bytes().as_slice(), b"invalid"].concat(),
                &[],
            )
        })
        .unwrap()
        .into_outcome();
    assert_eq!(
        f.store
            .read(|tx| f.store.grant_digest_tx(tx, f.allocation))
            .unwrap(),
        expected
    );
}

/// MBX-11: 256 Sybil jobs holding every digest seat used to leave an
/// unestablished owner with more than 128 grants without any digest, so its
/// `Auth` answered `RETRY_LATER`. Auth now answers with the last finished
/// digest while the rebuild waits for a seat.
#[test]
fn auth_keeps_the_last_finished_digest_while_sybil_jobs_hold_every_seat() {
    let f = Fixture::new(1);
    for (from, through) in [(1, 64), (65, 128)] {
        f.store
            .grant_batch(
                &f.actors[0],
                &f.context(0, 30),
                &batch(&f, from, through, 2),
                f.clock,
            )
            .unwrap()
            .into_outcome();
    }
    let settled = full_digest(&f);
    {
        let usage: ControlUsage = f
            .store
            .read(|tx| tables::get(tx, schema::USAGE, &usage_key(f.allocation)))
            .unwrap()
            .unwrap();
        let mut jobs = f.store.grant_digest_jobs.lock().unwrap();
        for n in 0..digest::MAX_DIGEST_JOBS {
            let mut id = [0xee; 32];
            id[..8].copy_from_slice(&(n as u64).to_be_bytes());
            let allocation = AllocationId::from_bytes(id);
            jobs.insert(
                allocation,
                digest::start(f.store.config.store_id, allocation, &usage).unwrap(),
            );
        }
    }
    assert!(matches!(
        f.store.grant_batch(
            &f.actors[0],
            &f.context(0, 31),
            &batch(&f, 129, 129, 2),
            f.clock
        ),
        Err(StoreError::RetryLater)
    ));
    assert!(matches!(
        f.store.maintain_grant_digest(f.clock, f.allocation),
        Err(StoreError::RetryLater)
    ));
    let digest = f
        .store
        .read(|tx| f.store.auth_grant_digest_tx(tx, f.allocation))
        .expect("Auth answers while the rebuild waits for a seat");
    assert_eq!(digest, settled, "the last finished digest");
}
