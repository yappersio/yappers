//! Resident quota scopes and checked accounting, independent of storage effects.
//! I01/I08: request pools remain distinct from contact grants; terminal metadata
//! is reserved separately and never consumes a recipient's resident allowance.

use hub_core::mailbox::{
    ids::{AllocationId, GrantId, SlotId},
    storage_types::data_rows::{CopyMetaRow, PoolKind, UsageRow},
};

use crate::{Result, StoreError};

/// Modeled per-resident metadata charge, including mutable row and indexes.
pub(crate) const RESIDENT_OVERHEAD: u64 = 512;
/// Reserved bytes for each accepted identity's eventual tombstone and expiry index.
pub(crate) const TERMINAL_BYTES: u64 = 113; // CopyId32 + allocation32 + deadline8 + expiry-index41

/// An unambiguous resident-accounting namespace; no contact AccountId is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Ordinary and own-history bytes share the allocation's advertised plan.
    Allocation(AllocationId),
    /// One contact writer's exact policy ceiling.
    Grant(GrantId),
    /// One authenticated own-history author's minute-rate budget only.
    Own(AllocationId, SlotId),
    /// Public stranger storage, never borrowed from the invitation reserve.
    Public(AllocationId),
    /// Invitation storage, separate from public stranger admission.
    Invitation(AllocationId),
    /// Combined public and invitation request storage.
    Requests(AllocationId),
}

impl Scope {
    /// Fixed discriminant followed by raw identities; no ambiguous concatenation.
    pub(crate) fn key(self) -> Vec<u8> {
        let mut key = Vec::with_capacity(49);
        match self {
            Self::Allocation(id) => {
                key.push(0);
                key.extend_from_slice(id.as_bytes());
            }
            Self::Grant(id) => {
                key.push(1);
                key.extend_from_slice(id.as_bytes());
            }
            Self::Own(allocation, slot) => {
                key.push(2);
                key.extend_from_slice(allocation.as_bytes());
                key.extend_from_slice(slot.as_bytes());
            }
            Self::Public(id) => {
                key.push(3);
                key.extend_from_slice(id.as_bytes());
            }
            Self::Invitation(id) => {
                key.push(4);
                key.extend_from_slice(id.as_bytes());
            }
            Self::Requests(id) => {
                key.push(5);
                key.extend_from_slice(id.as_bytes());
            }
        }
        key
    }
}

/// Exact stored scopes debited when an immutable body becomes terminal.
pub(crate) fn resident_scopes(row: &CopyMetaRow) -> Result<Vec<Scope>> {
    match row.pool {
        PoolKind::ORDINARY => {
            let mut scopes = vec![Scope::Allocation(row.allocation)];
            // storage.md assigns own history the allocation resident quota;
            // abuse-and-capacity.md adds per-slot rates, not a resident share.
            if row.author_slot.is_none() {
                scopes.push(Scope::Grant(row.header.decode()?.grant_id));
            }
            Ok(scopes)
        }
        PoolKind::PUBLIC => Ok(vec![
            Scope::Requests(row.allocation),
            Scope::Public(row.allocation),
        ]),
        PoolKind::INVITATION => Ok(vec![
            Scope::Requests(row.allocation),
            Scope::Invitation(row.allocation),
        ]),
        _ => Err(StoreError::Unsupported),
    }
}

/// Whether a prospective resident charge fits both exact limits without overflow.
pub(crate) fn fits(usage: &UsageRow, max_items: u32, max_bytes: u64, charge: u64) -> bool {
    usage.items.checked_add(1).is_some_and(|n| n <= max_items)
        && usage
            .bytes
            .checked_add(charge)
            .is_some_and(|n| n <= max_bytes)
}

/// Adds one resident charge while preserving all future ignorable usage fields.
pub(crate) fn add(usage: &mut UsageRow, charge: u64) -> Result<()> {
    let items = usage.items.checked_add(1).ok_or(StoreError::Integrity)?;
    let bytes = usage
        .bytes
        .checked_add(charge)
        .ok_or(StoreError::Integrity)?;
    usage.items = items;
    usage.bytes = bytes;
    Ok(())
}

/// Releases exactly one resident charge; inconsistent counters require repair, not underflow.
pub(crate) fn release(usage: &mut UsageRow, charge: u64) -> Result<()> {
    let items = usage.items.checked_sub(1).ok_or(StoreError::Integrity)?;
    let bytes = usage
        .bytes
        .checked_sub(charge)
        .ok_or(StoreError::Integrity)?;
    usage.items = items;
    usage.bytes = bytes;
    Ok(())
}

/// An empty new usage row; existing rows are always updated in place.
pub(crate) fn empty_usage() -> UsageRow {
    UsageRow {
        items: 0,
        bytes: 0,
        ext: Default::default(),
    }
}
