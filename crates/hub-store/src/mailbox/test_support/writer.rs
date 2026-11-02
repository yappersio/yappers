//! Opaque isolated-test writer contention without exposing mutable database access.

/// Holds a real empty write transaction until drop. It cannot mutate a table or
/// commit fabricated authority; queued production writers proceed after release.
pub struct TestWriterHold {
    _write: redb::WriteTransaction,
}

/// Blocks other writers in an isolated fixture while allowing normal MVCC reads.
/// Available only through the existing test-support module/feature.
pub fn hold_test_writer(store: &crate::Store) -> crate::StoreResult<TestWriterHold> {
    Ok(TestWriterHold {
        _write: crate::durable_write(&store.database())?,
    })
}
