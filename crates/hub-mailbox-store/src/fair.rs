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
//! - **Pressure** (at or above it): unestablished allocations (new, or idle
//!   without real traffic; `standing.rs`) are refused first with a polite,
//!   retryable code, so a sender retries and nothing is lost silently, and
//!   idle ones lose their bulk content first (`reclaim.rs`). Established
//!   allocations keep growing, each up to a **fair share**: the budget
//!   divided by the established allocations the last full maintenance pass
//!   counted ([`census`]), never below one normal item ([`Budget::floor`]).
//!   So an established Sybil fleet past the line cannot take what an honest
//!   established user needs: each of its members stops at the same share,
//!   and the honest user's data is never deleted for pressure.
//!
//! The last fifth of every budget therefore stays for established users, and
//! each allocation's own plan (16 MiB inbox, 48 MiB recovery, 8 MiB
//! authority, the control ledger bound) still bounds every allocation at any
//! fill. A replacement's temporary overlap (`credit`) is allowed past the
//! budget and the share, since it is released when the replacement
//! completes. Bound label: every budget is a live-state bound (freed by the
//! owner deleting, by expiry, or by reclaim). A private mailbox (allowlisted
//! owners only) has no prioritisation: every owner is trusted.

use crate::{
    Result, StoreConfig, StoreError, schema, standing, tables, transaction::WriteTransaction,
};
use hub_core::mailbox::{
    ids::AllocationId,
    storage_types::counters::{AllocationUsage, GlobalUsage},
};

/// Percent of a budget at which admission starts prioritising.
pub(crate) const PRESSURE_PERCENT: u64 = 80;

/// The records an allocation that is not established holds at most, many times an average
/// account's, so a few fresh accounts cannot carry the record budget to the pressure line.
const YOUNG_RECORD_BYTES: u64 = 8 * 1024 * 1024;

/// One store-wide budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Budget {
    Control,
    Records,
    Terminal,
    Bodies,
}

const SHARES: &[u8] = b"fair_shares";
/// Established allocations the last full maintenance pass counted.
const CENSUS: &[u8] = b"established_census";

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

    /// The share no established allocation is held below: one normal item
    /// (a large message for bodies, a full record write for records).
    pub(crate) fn floor(self) -> u64 {
        match self {
            Self::Control => crate::slots::control_charge_of_empty().saturating_add(64 * 1024),
            // An average account's recovery and authority records, twice over: a new user can
            // still keep what restores the account while strangers hold the rest.
            Self::Records => 256 * 1024,
            Self::Terminal => 256,
            Self::Bodies => 256 * 1024,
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

/// Whether `budget` alone is at or past the pressure line.
pub(crate) fn budget_under_pressure(
    config: &StoreConfig,
    global: &GlobalUsage,
    budget: Budget,
) -> bool {
    under_pressure(budget.used(global), budget.total(config).max(1))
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
    if !recorded.public {
        return Ok(());
    }
    if !under_pressure(used.saturating_sub(credit), recorded.total) {
        if budget == Budget::Records
            && new.saturating_sub(credit) > YOUNG_RECORD_BYTES
            && !standing::established(tx, allocation)?
        {
            return Err(budget.refusal());
        }
        return Ok(());
    }
    // MBX-01: past the line an allocation that is not established still
    // grows to one normal item of its own (a first record, a message), so
    // strangers who filled the budget never lock a new user out; beyond
    // that it is refused first.
    if !standing::established(tx, allocation)? {
        if new.saturating_sub(credit) <= budget.floor() {
            return Ok(());
        }
        return Err(budget.refusal());
    }
    // Review 2026-11-30: past the line each established allocation grows
    // only up to its fair share.
    let established = census(tx)?.max(1);
    let share = (recorded.total / established).max(budget.floor());
    if new.saturating_sub(credit) > share {
        return Err(budget.refusal());
    }
    Ok(())
}

/// The established allocations the last full maintenance pass counted; every
/// installed allocation until a pass has finished (the smallest share).
pub(crate) fn census(tx: &impl tables::ReadTables) -> Result<u64> {
    match tables::raw_get(tx, schema::META, CENSUS)? {
        Some(bytes) => tables::u64_value(&bytes),
        None => Ok(u64::from(crate::counters::global(tx)?.allocations)),
    }
}

/// Publishes the count of a finished maintenance pass.
pub(crate) fn publish_census(tx: &WriteTransaction, established: u64) -> Result<()> {
    tables::raw_put(tx, schema::META, CENSUS, &established.to_be_bytes())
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
