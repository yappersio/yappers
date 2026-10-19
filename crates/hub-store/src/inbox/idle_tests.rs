//! A-4: an idle compaction pass reads and commits nothing.

use super::persistence::durable_writes_for_test;
use crate::Store;

#[test]
fn idle_compaction_commits_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let before = durable_writes_for_test();
    for _ in 0..3 {
        assert_eq!(store.inbox().compact_processed_payloads(32).unwrap(), 0);
    }
    assert_eq!(durable_writes_for_test(), before);
}
