//! A-4: an idle processing pass reads and commits nothing.

use super::persistence::durable_writes_for_test;
use crate::Store;

#[test]
fn idle_processing_and_compaction_commit_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let before = durable_writes_for_test();
    for now_ms in [1_000, 2_000, 3_000] {
        assert!(
            store
                .inbox()
                .claim_pending_processing(now_ms, now_ms + 30_000, 32)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.inbox().compact_processed_payloads(32).unwrap(), 0);
    }
    assert_eq!(durable_writes_for_test(), before);
}
