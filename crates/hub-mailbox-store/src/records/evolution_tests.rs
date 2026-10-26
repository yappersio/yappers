//! Unknown bookkeeping is preserved while a bounded pass cleans understood siblings.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{fixtures::publication, policy};
use crate::{ClockSample, counters, schema, tables, test_support::Fixture};
use hub_core::mailbox_next::{
    records::{MAX_RECORD_PAGE_BYTES, RecordKind},
    storage_types::record_rows::CandidateRecordRow,
};

#[test]
fn unknown_candidate_entry_does_not_block_other_expired_candidates() {
    let fixture = Fixture::new(1);
    let recovery = publication(
        &fixture,
        RecordKind::RECOVERY,
        1,
        1,
        None,
        &[vec![1; MAX_RECORD_PAGE_BYTES], vec![2; 49]],
    );
    let authority = publication(
        &fixture,
        RecordKind::ACCOUNT_AUTHORITY,
        2,
        1,
        None,
        &[vec![3; 40], vec![4; 40]],
    );
    for request in [&recovery[0], &authority[0]] {
        let committed = fixture
            .store
            .record_put(
                fixture.clock,
                &fixture.actors[0],
                &fixture.context(0, 30),
                request,
            )
            .unwrap();
        assert!(!committed.outcome().complete);
    }
    let key = schema::record_key(fixture.allocation, RecordKind::RECOVERY, &[1; 32]);
    let injected = fixture
        .store
        .write(fixture.clock, false, |tx, _| {
            let candidate: CandidateRecordRow =
                tables::get(tx, schema::RECORD_CANDIDATES, &key)?.unwrap();
            let mut bytes = hub_core::codec::encode_canonical_body(&candidate)?;
            bytes.extend_from_slice(&[3, 3, 1, 9]);
            tables::raw_put(tx, schema::RECORD_CANDIDATES, &key, &bytes)
        })
        .unwrap();
    injected.into_outcome();
    let later = ClockSample {
        wall_ms: fixture.clock.wall_ms + policy::DAY_MS,
        monotonic_ms: fixture.clock.monotonic_ms + policy::DAY_MS,
    };
    let cleaned = fixture.store.cleanup_records(later).unwrap();
    assert!(*cleaned.outcome() > 0);
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.record_candidates, 1);
    assert_eq!(usage.authority_snapshots, 0);
    assert!(
        fixture
            .store
            .read(|tx| Ok(tables::raw_get(tx, schema::RECORD_CANDIDATES, &key)?.is_some()))
            .unwrap()
    );
}
