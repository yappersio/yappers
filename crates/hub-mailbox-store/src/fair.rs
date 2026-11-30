//! Store-wide budgets under pressure (SRV-01..04, MB-1/MB-18; owner direction
//! 2026-11-29).
//!
//! Nothing is reserved up front and the number of allocations is not capped
//! (an empty allocation costs only its few rows; see `MAX_ALLOCATIONS` for
//! the sanity bound). Each budget (control metadata, records, replay fences,
//! resident inbox bytes) is consumed only by data actually stored:
//!
//! - **Room** (a budget below [`PRESSURE_PERCENT`] full): any growth that fits
//!   the per-allocation plan limits is admitted.
//! - **Pressure** (at or above it): established allocations (`standing.rs`)
//!   keep growing within their plan limits up to the budget itself;
//!   unestablished ones (new, or idle without real traffic) are refused first
//!   with a polite, retryable code, so a sender retries and nothing is lost
//!   silently. Idle unestablished allocations are also reclaimed first
//!   (`reclaim.rs`).
//!
//! So a Sybil fleet of unestablished allocations can fill a budget only up to
//! the pressure line, and the last fifth of every budget stays for
//! established users; each allocation's own plan (16 MiB inbox, 48 MiB
//! recovery, 8 MiB authority, the control ledger bound) is what keeps one
//! established user from taking it all. A replacement's temporary overlap
//! (`credit`) is allowed past the budget, since it is released when the
//! replacement completes. Bound label: every budget is a live-state bound
//! (freed by the owner deleting, by expiry, or by reclaim). A private mailbox
//! (allowlisted owners only) has no prioritisation: every owner is trusted.

use crate::{
    Result, StoreConfig, StoreError, schema, standing, tables, transaction::WriteTransaction,
};
use hub_core::mailbox::{
    ids::AllocationId,
    storage_types::counters::{AllocationUsage, GlobalUsage},
};

/// Percent of a budget at which admission starts prioritising.
pub(crate) const PRESSURE_PERCENT: u64 = 80;

/// One store-wide budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Budget {
    Control,
    Records,
    Terminal,
    Bodies,
}

const SHARES: &[u8] = b"fair_shares";

impl Budget {
    pub(crate) const ALL: [Self; 4] = [Self::Control, Self::Records, Self::Terminal, Self::Bodies];

    pub(crate) fn total(self, config: &StoreConfig) -> u64 {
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

    /// What is held of this budget store-wide.
    pub(crate) const fn used(self, global: &GlobalUsage) -> u64 {
        match self {
            Self::Control => global.control_bytes,
            Self::Records => global.record_bytes,
            Self::Terminal => global.terminal_entries,
            Self::Bodies => global.resident_body_bytes,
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

    /// How a refusal under pressure is reported: records keep their retryable code.
    const fn refusal(self) -> StoreError {
        match self {
            Self::Records => StoreError::RetryLater,
            _ => StoreError::Full,
        }
    }
}

/// Whether `used` of `total` is at or past the pressure line.
pub(crate) fn under_pressure(used: u64, total: u64) -> bool {
    u128::from(used) * 100 >= u128::from(total) * u128::from(PRESSURE_PERCENT)
}

/// The fullest budget, in percent of its total.
pub(crate) fn fill_percent(config: &StoreConfig, global: &GlobalUsage) -> u64 {
    Budget::ALL
        .iter()
        .map(|budget| {
            let total = u128::from(budget.total(config).max(1));
            u64::try_from(u128::from(budget.used(global)) * 100 / total).unwrap_or(u64::MAX)
        })
        .max()
        .unwrap_or(0)
}

struct Recorded {
    total: u64,
    public: bool,
}

fn encode(config: &StoreConfig) -> Vec<u8> {
    let mut bytes: Vec<u8> = Budget::ALL
        .iter()
        .flat_map(|budget| budget.total(config).to_be_bytes())
        .collect();
    bytes.push(u8::from(config.is_public()));
    bytes
}

fn recorded(tx: &impl tables::ReadTables, budget: Budget) -> Result<Recorded> {
    let bytes = tables::raw_get(tx, schema::META, SHARES)?.ok_or(StoreError::Integrity)?;
    let start = budget.index() * 8;
    Ok(Recorded {
        total: tables::u64_value(bytes.get(start..start + 8).ok_or(StoreError::Integrity)?)?,
        public: bytes.get(32) == Some(&1),
    })
}

/// Admits one allocation's holding of `budget` moving from `old` to `new`
/// with the store-wide total reaching `used`. Shrinking is always admitted.
pub(crate) fn admit(
    tx: &WriteTransaction,
    budget: Budget,
    used: u64,
    allocation: AllocationId,
    old: u64,
    new: u64,
) -> Result<()> {
    check(tx, budget, used, allocation, old, new, 0)
}

/// Whether `allocation` may grow its holding of `budget` from `old` to `new`
/// with the store-wide total reaching `used`. `credit` is held only until a
/// replacement completes, so it may pass the budget for that while.
pub(crate) fn check(
    tx: &WriteTransaction,
    budget: Budget,
    used: u64,
    allocation: AllocationId,
    old: u64,
    new: u64,
    credit: u64,
) -> Result<()> {
    if new <= old {
        return Ok(());
    }
    let recorded = recorded(tx, budget)?;
    if used.saturating_sub(credit) > recorded.total {
        return Err(StoreError::Full);
    }
    if recorded.public
        && under_pressure(used.saturating_sub(credit), recorded.total)
        && !standing::established(tx, allocation)?
    {
        return Err(budget.refusal());
    }
    Ok(())
}

/// Keeps the record holder count exact for a record holding moving from
/// `old` to `new`.
pub(crate) fn track_records(global: &mut GlobalUsage, old: u64, new: u64) -> Result<()> {
    global.record_allocations = global
        .record_allocations
        .checked_sub(u32::from(old > 0))
        .and_then(|value| value.checked_add(u32::from(new > 0)))
        .ok_or(StoreError::Integrity)?;
    Ok(())
}

/// Recomputes the record holder count from the allocations' own usage rows.
pub(crate) fn recount<'a>(
    global: &mut GlobalUsage,
    allocations: impl Iterator<Item = &'a AllocationUsage>,
) -> Result<()> {
    global.record_allocations = 0;
    for usage in allocations {
        track_records(global, 0, usage.record_bytes)?;
    }
    Ok(())
}

/// Records this configuration's totals and mode in the image, so every
/// transaction reads the budgets the store runs with.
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
    tables::raw_put(&tx, schema::META, SHARES, &current)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
