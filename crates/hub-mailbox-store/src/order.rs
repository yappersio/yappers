//! One bounded decoder for allocation-ordered sequence and CopyId index rows.

use crate::{
    Result, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox_next::ids::{AllocationId, CopyId};

pub(crate) struct OrderRow {
    pub(crate) sequence: u64,
    pub(crate) id: CopyId,
}

pub(crate) fn rows(
    tx: &impl ReadTables,
    allocation: AllocationId,
    after: u64,
    limit: usize,
    budget: usize,
) -> Result<Vec<OrderRow>> {
    let after = schema::order_key(allocation, after);
    tables::scan_prefix(
        tx,
        schema::ORDER,
        allocation.as_bytes(),
        Some(&after),
        limit,
        budget,
    )?
    .into_iter()
    .map(|(key, value)| {
        let sequence = tables::u64_value(key.get(32..).ok_or(StoreError::Integrity)?)?;
        if sequence == 0 {
            return Err(StoreError::Integrity);
        }
        let id = CopyId::from_bytes(
            value
                .as_slice()
                .try_into()
                .map_err(|_| StoreError::Integrity)?,
        );
        Ok(OrderRow { sequence, id })
    })
    .collect()
}
