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

pub(super) fn global_budget(
    config: &StoreConfig,
    plan: &Plan,
    kind: RecordKind,
    added: u64,
    replaced: u64,
    global: &GlobalUsage,
    allocation: &AllocationUsage,
) -> Result<()> {
    let total = global
        .record_bytes
        .checked_add(added)
        .ok_or(StoreError::Full)?;
    if total > config.record_bytes {
        return Err(StoreError::Full);
    }
    let growth = added.saturating_sub(replaced);
    if growth == 0 {
        return Ok(());
    }
    let ordinary = config
        .record_bytes
        .saturating_sub(config.replacement_reserve);
    if global
        .record_bytes
        .checked_add(growth)
        .ok_or(StoreError::Full)?
        > ordinary
    {
        return Err(StoreError::Full);
    }
    let pressure = config.record_bytes / 4 * 3;
    // Only allocations with records share the budget; empty Sybil allocations
    // must not dilute an active account's publication share.
    let holders = global
        .record_allocations
        .saturating_add(u32::from(allocation.record_bytes == 0));
    let share = (config.record_bytes / u64::from(holders.max(1)))
        .max(256 * 1024)
        .min(plan_budget(config, plan, kind));
    let default = Plan::DEFAULT_CERTIFICATE;
    let approved_larger = (kind == RecordKind::RECOVERY
        && plan.recovery_budget_bytes > default.recovery_budget_bytes)
        || (kind == RecordKind::ACCOUNT_AUTHORITY
            && (plan.authority_budget_bytes > default.authority_budget_bytes
                || plan.authority_max_snapshots > default.authority_max_snapshots));
    if global.record_bytes >= pressure
        && !approved_larger
        && allocation
            .record_steady_bytes
            .checked_add(growth)
            .ok_or(StoreError::Full)?
            > share
    {
        return Err(StoreError::RetryLater);
    }
    Ok(())
}
