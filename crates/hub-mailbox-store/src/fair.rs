//! Per-allocation fair share of every store-wide budget (SRV-01..04,
//! owner decision 2026-11-29).
//!
//! Each budget (control metadata, records, replay fences, resident inbox
//! bytes) is split in two halves:
//!
//! - **Floors.** One equal floor per admitted allocation,
//!   `budget / (2 * admitted)`. Growth up to an allocation's floor never
//!   fails for store-wide reasons: activation refuses a new allocation once
//!   `admitted` are installed, so the floors always fit.
//! - **Pool.** What is left above the floors. An allocation may grow past its
//!   floor while the pool has room; once half the pool is held, no allocation
//!   may hold more of it than `pool / holders`.
//!
//! So one allocation, or a Sybil group of them, only ever exhausts its own
//! floors and its own pool shares; every other allocation keeps its floor.
//! Bound labels: every budget is a live-state bound (freed by the owner
//! deleting, by expiry, or by idle reclaim).
//!
//! The shares are derived from the configuration and recorded in the image
//! when it opens, so every transaction reads the same shares the counts were
//! kept with; opening under another configuration recounts them.

use crate::{
    Result, StoreConfig, StoreError, counters, schema, tables, transaction::WriteTransaction,
};
use hub_core::mailbox::storage_types::counters::{AllocationUsage, GlobalUsage};

/// One store-wide budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Budget {
    Control,
    Records,
    Terminal,
    Bodies,
}

/// The total, floor and pool of one budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Share {
    pub(crate) total: u64,
    pub(crate) floor: u64,
    pub(crate) pool: u64,
}

const SHARES: &[u8] = b"fair_shares";

impl Budget {
    pub(crate) const ALL: [Self; 4] = [Self::Control, Self::Records, Self::Terminal, Self::Bodies];

    fn total(self, config: &StoreConfig) -> u64 {
        match self {
            Self::Control => config.control_bytes,
            // Stranger request pools have their own reserve inside the record budget.
            Self::Records => config
                .record_bytes
                .saturating_sub(config.request_pool_bytes),
            Self::Terminal => config
                .terminal_entries
                .min(config.terminal_bytes / crate::quota::TERMINAL_BYTES),
            Self::Bodies => config.resident_body_bytes,
        }
    }

    pub(crate) fn share(self, config: &StoreConfig) -> Share {
        let total = self.total(config);
        let admitted = config.admitted_allocations().max(1);
        let floor = total / admitted.saturating_mul(2);
        Share {
            total,
            floor,
            pool: total.saturating_sub(floor.saturating_mul(admitted)),
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Control => 0,
            Self::Records => 1,
            Self::Terminal => 2,
            Self::Bodies => 3,
        }
    }

    fn excess(self, global: &mut GlobalUsage) -> (&mut u64, &mut u32) {
        match self {
            Self::Control => (&mut global.control_excess, &mut global.control_holders),
            Self::Records => (&mut global.record_excess, &mut global.record_holders),
            Self::Terminal => (&mut global.terminal_excess, &mut global.terminal_holders),
            Self::Bodies => (&mut global.body_excess, &mut global.body_holders),
        }
    }

    /// How a share refusal is reported: records keep their retryable code.
    const fn refusal(self) -> StoreError {
        match self {
            Self::Records => StoreError::RetryLater,
            _ => StoreError::Full,
        }
    }
}

fn encode(config: &StoreConfig) -> Vec<u8> {
    Budget::ALL
        .iter()
        .flat_map(|budget| {
            let share = budget.share(config);
            [share.total, share.floor, share.pool]
        })
        .flat_map(u64::to_be_bytes)
        .collect()
}

/// The recorded share of `budget` in this image.
pub(crate) fn share(tx: &impl tables::ReadTables, budget: Budget) -> Result<Share> {
    let recorded = tables::raw_get(tx, schema::META, SHARES)?.ok_or(StoreError::Integrity)?;
    let at = |field: usize| -> Result<u64> {
        let start = (budget.index() * 3 + field) * 8;
        tables::u64_value(
            recorded
                .get(start..start + 8)
                .ok_or(StoreError::Integrity)?,
        )
    };
    Ok(Share {
        total: at(0)?,
        floor: at(1)?,
        pool: at(2)?,
    })
}

/// Moves one allocation's holding of `budget` from `old` to `new`, keeping
/// the global excess and holder counts exact. `used` is the store-wide total
/// after the change. Shrinking is always admitted; growth must pass [`check`].
pub(crate) fn admit(
    tx: &impl tables::ReadTables,
    budget: Budget,
    global: &mut GlobalUsage,
    used: u64,
    old: u64,
    new: u64,
) -> Result<()> {
    if new > old {
        check(tx, budget, global, used, old, new, 0)?;
    }
    track(tx, budget, global, old, new)
}

/// Keeps the excess and holder counts exact for a holding moving from `old`
/// to `new`, without any admission check.
pub(crate) fn track(
    tx: &impl tables::ReadTables,
    budget: Budget,
    global: &mut GlobalUsage,
    old: u64,
    new: u64,
) -> Result<()> {
    let floor = share(tx, budget)?.floor;
    let (old_excess, new_excess) = (old.saturating_sub(floor), new.saturating_sub(floor));
    let (excess, holders) = budget.excess(global);
    *excess = excess
        .checked_sub(old_excess)
        .and_then(|value| value.checked_add(new_excess))
        .ok_or(StoreError::Integrity)?;
    *holders = holders
        .checked_sub(u32::from(old_excess > 0))
        .and_then(|value| value.checked_add(u32::from(new_excess > 0)))
        .ok_or(StoreError::Integrity)?;
    Ok(())
}

/// Whether one allocation may grow its holding of `budget` from `old` to
/// `new` with the store-wide total reaching `used`: it must fit the budget,
/// growth above the floor must fit the pool, and once half the pool is held
/// the allocation's own excess may not pass `pool / holders`. `credit` is
/// held only until a replacement completes; the fair share does not count it.
pub(crate) fn check(
    tx: &impl tables::ReadTables,
    budget: Budget,
    global: &GlobalUsage,
    used: u64,
    old: u64,
    new: u64,
    credit: u64,
) -> Result<()> {
    let share = share(tx, budget)?;
    if used > share.total {
        return Err(StoreError::Full);
    }
    let (old_excess, new_excess) = (
        old.saturating_sub(share.floor),
        new.saturating_sub(share.floor),
    );
    if new_excess <= old_excess {
        return Ok(());
    }
    let mut after = global.clone();
    let (excess, holders) = budget.excess(&mut after);
    let total_excess = excess
        .checked_sub(old_excess)
        .and_then(|value| value.checked_add(new_excess))
        .ok_or(StoreError::Integrity)?;
    let total_holders = holders
        .checked_sub(u32::from(old_excess > 0))
        .and_then(|value| value.checked_add(1))
        .ok_or(StoreError::Integrity)?;
    if total_excess > share.pool {
        return Err(StoreError::Full);
    }
    let counted = new.saturating_sub(credit).saturating_sub(share.floor);
    if total_excess > share.pool / 2 && counted > share.pool / u64::from(total_holders) {
        return Err(budget.refusal());
    }
    Ok(())
}

/// One allocation's holding of every budget.
pub(crate) const fn holdings(usage: &AllocationUsage) -> [(Budget, u64); 4] {
    [
        (Budget::Control, usage.control_bytes),
        (Budget::Records, usage.record_bytes),
        (Budget::Terminal, usage.terminal_entries),
        (Budget::Bodies, usage.resident_bytes),
    ]
}

/// Removes one allocation's holdings from the excess counts (idle reclaim);
/// the totals themselves are released by their own paths.
pub(crate) fn forget(
    tx: &impl tables::ReadTables,
    global: &mut GlobalUsage,
    usage: &AllocationUsage,
) -> Result<()> {
    for (budget, held) in holdings(usage) {
        admit(tx, budget, global, 0, held, 0)?;
    }
    Ok(())
}

/// Recomputes every excess count from the allocations' own usage rows.
pub(crate) fn recount<'a>(
    config: &StoreConfig,
    global: &mut GlobalUsage,
    allocations: impl Iterator<Item = &'a AllocationUsage>,
) -> Result<()> {
    for budget in Budget::ALL {
        let (excess, holders) = budget.excess(global);
        *excess = 0;
        *holders = 0;
    }
    for usage in allocations {
        for (budget, held) in holdings(usage) {
            let held = held.saturating_sub(budget.share(config).floor);
            let (excess, holders) = budget.excess(global);
            *excess = excess.checked_add(held).ok_or(StoreError::Integrity)?;
            *holders = holders
                .checked_add(u32::from(held > 0))
                .ok_or(StoreError::Integrity)?;
        }
    }
    Ok(())
}

/// Opens an image under this configuration: when its recorded shares differ
/// from the configured ones (or none are recorded yet), every excess count
/// is recounted from the allocation usage rows in one linear pass.
pub(crate) fn ensure_shares(db: &redb::Database, config: &StoreConfig) -> Result<()> {
    use redb::ReadableDatabase;
    let current = encode(config);
    if tables::raw_get(&db.begin_read()?, schema::META, SHARES)?.as_deref()
        == Some(current.as_slice())
    {
        return Ok(());
    }
    let mut tx = db.begin_write()?;
    tx.set_durability(redb::Durability::Immediate)?;
    let tx = WriteTransaction::new(tx)?;
    let mut usages = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let rows = tables::scan_prefix(
            &tx,
            schema::ALLOCATION_USAGE,
            b"",
            after.as_deref(),
            4096,
            4 * 1024 * 1024,
        )?;
        let Some((last, _)) = rows.last() else {
            break;
        };
        after = Some(last.clone());
        for (_, bytes) in &rows {
            usages.push(hub_core::codec::decode_canonical_body::<AllocationUsage>(
                bytes,
            )?);
        }
    }
    let mut global = counters::global(&tx)?;
    recount(config, &mut global, usages.iter())?;
    counters::put_global(&tx, &global)?;
    tables::raw_put(&tx, schema::META, SHARES, &current)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
