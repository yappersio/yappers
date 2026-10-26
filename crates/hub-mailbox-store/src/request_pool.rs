//! Request-entry publication and current-policy lookup. Rotation invalidates old
//! admission authority without removing any accepted body, pending bit or fence.

use crate::transaction::WriteTransaction;
use crate::{
    Result, Store, StoreError, records, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox_next::{
    ids::AllocationId,
    records::{RecordKind, RecoveryEnabled, RequestPolicy},
};

impl Store {
    pub(crate) fn install_request_policy_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
        policy: &RequestPolicy,
        _now: u64,
    ) -> Result<()> {
        let tag = policy.ext.allocation_tag.ok_or(StoreError::Conflict)?;
        let bound = hub_core::mailbox_next::allocation_binding::request_entry_id(allocation, &tag)
            .map_err(|_| StoreError::Integrity)?;
        if bound != policy.entry_id {
            return Err(StoreError::Conflict);
        }
        let bootstrap = policy.bootstrap.decode()?;
        let matching = bootstrap
            .entries
            .as_slice()
            .iter()
            .map(|entry| entry.decode())
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .any(|entry| {
                entry.store_id == self.config.store_id && entry.entry_id == policy.entry_id
            });
        if !matching || policy.entry_id == [0; 16] {
            return Err(StoreError::Malformed);
        }
        if let Some(owner) = tables::raw_get(tx, schema::REQUEST_INDEX, &policy.entry_id)?
            && owner != allocation.as_bytes()
        {
            return Err(StoreError::Conflict);
        }
        self.reset_request_policy_tx(tx, allocation)?;
        if policy.enabled == RecoveryEnabled::ENABLED {
            tables::raw_put(
                tx,
                schema::REQUEST_INDEX,
                &policy.entry_id,
                allocation.as_bytes(),
            )?;
        }
        Ok(())
    }

    pub(crate) fn reset_request_policy_tx(
        &self,
        tx: &WriteTransaction,
        allocation: AllocationId,
    ) -> Result<()> {
        if let Some(policy) = current_policy(tx, allocation)?
            && tables::raw_get(tx, schema::REQUEST_INDEX, &policy.entry_id)?.as_deref()
                == Some(allocation.as_bytes().as_slice())
        {
            tables::remove(tx, schema::REQUEST_INDEX, &policy.entry_id)?;
        }
        Ok(())
    }
}

pub(crate) fn current_policy(
    tx: &impl ReadTables,
    allocation: AllocationId,
) -> Result<Option<RequestPolicy>> {
    let Some(id) = records::pointer(tx, allocation, RecordKind::REQUEST_POLICY)?.current else {
        return Ok(None);
    };
    let page = tables::raw_get(
        tx,
        schema::RECORD_PAGES,
        &schema::page_key(allocation, RecordKind::REQUEST_POLICY, &id, 0),
    )?
    .ok_or(StoreError::Integrity)?;
    Ok(Some(hub_core::codec::decode_canonical_body(&page)?))
}
