//! Narrow test fixture mutation through the existing signed block-interval index writer.
use hub_core::ids::{AccountId, OperationId};

/// Records one deterministic block interval in an isolated fixture database.
pub fn record_block_interval(
    store: &crate::Store,
    local: AccountId,
    peer: AccountId,
    blocked_at_ms: u64,
    unblocked_at_ms: Option<u64>,
) -> crate::StoreResult<()> {
    let tx = crate::durable_write(&store.database())?;
    crate::account_blocks::record_intervals_in_write(
        &tx,
        local,
        &std::collections::BTreeMap::from([(
            peer,
            vec![hub_viewbase::BlockInterval {
                block_operation_id: OperationId::from_bytes([77; 32]),
                blocked_at_ms,
                unblocked_at_ms,
            }],
        )]),
    )?;
    tx.commit()?;
    Ok(())
}
