//! Visible record framing and reservation policy; no ciphertext plaintext is inspected.

use crate::{Result, StoreConfig, StoreError};
use hub_core::{
    codec::CanonicalBody,
    mailbox::{
        provisioning::Plan,
        records::{MAX_RECORD_PAGE_BYTES, RecordHead, RecordKind, RequestPolicy},
        storage_types::counters::{AllocationUsage, GlobalUsage},
    },
};

pub(crate) const HEAD_CHARGE: u64 = 1_024;
pub(crate) const PAGE_CHARGE: u64 = 64;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub(super) const MAX_PAGE: usize = MAX_RECORD_PAGE_BYTES;
pub(super) const DAY_MS: u64 = 86_400_000;

pub(crate) fn charge(head: &RecordHead) -> Result<u64> {
    visible_head(head)?;
    u64::from(head.total_bytes)
        .checked_add(HEAD_CHARGE)
        .and_then(|n| n.checked_add(u64::from(head.page_count) * PAGE_CHARGE))
        .ok_or(StoreError::Malformed)
}

pub(super) fn visible_head(head: &RecordHead) -> Result<()> {
    let count = u64::from(head.page_count);
    let total = u64::from(head.total_bytes);
    match head.kind {
        RecordKind::RECOVERY => {
            let prefix = count.checked_sub(1).ok_or(StoreError::Malformed)? * MAX_PAGE as u64;
            if total < prefix + 49 || total > prefix + MAX_PAGE as u64 {
                return Err(StoreError::Malformed);
            }
        }
        RecordKind::REQUEST_POLICY
            if count != 1 || total > RequestPolicy::MAX_BODY_BYTES as u64 =>
        {
            return Err(StoreError::Malformed);
        }
        RecordKind::ACCOUNT_AUTHORITY if total < count * 40 => return Err(StoreError::Malformed),
        RecordKind::REQUEST_POLICY | RecordKind::ACCOUNT_AUTHORITY => {}
        _ => return Err(StoreError::Unsupported),
    }
    Ok(())
}

pub(crate) fn page_shape(head: &RecordHead, index: u32, page: &[u8]) -> Result<()> {
    visible_head(head)?;
    if index >= head.page_count || page.is_empty() || page.len() > MAX_PAGE {
        return Err(StoreError::Malformed);
    }
    if (head.kind == RecordKind::RECOVERY
        && (page.len() < 49 || (index + 1 < head.page_count && page.len() != MAX_PAGE)))
        || (head.kind == RecordKind::ACCOUNT_AUTHORITY && page.len() < 40)
    {
        return Err(StoreError::Malformed);
    }
    Ok(())
}

pub(super) fn plan_budget(config: &StoreConfig, plan: &Plan, kind: RecordKind) -> u64 {
    match kind {
        RecordKind::RECOVERY => u64::from(plan.recovery_budget_bytes),
        RecordKind::ACCOUNT_AUTHORITY => u64::from(plan.authority_budget_bytes),
        _ => config.control_bytes_per_allocation,
    }
}

/// SRV-03: a record growth of `added` bytes must fit the store-wide record
/// budget and, under pressure, come from an established allocation within
/// its fair share (`fair.rs`). `credit` is the current
/// record a completing replacement releases: the share does not count that
/// temporary overlap. A retained authority snapshot is real growth (no
/// credit), but it now draws only on its own allocation's share.
pub(super) fn global_budget(
    tx: &crate::transaction::WriteTransaction,
    id: hub_core::mailbox::ids::AllocationId,
    added: u64,
    credit: u64,
    global: &GlobalUsage,
    allocation: &AllocationUsage,
) -> Result<()> {
    let used = global
        .record_bytes
        .checked_add(added)
        .ok_or(StoreError::Full)?;
    let new = allocation
        .record_bytes
        .checked_add(added)
        .ok_or(StoreError::Full)?;
    crate::fair::check(
        tx,
        crate::fair::Budget::Records,
        used,
        id,
        allocation.record_bytes,
        new,
        credit,
    )
}
