//! An allocation's standing on a public mailbox (owner direction 2026-11-29).
//!
//! Every installed allocation has one row: the service day it was installed,
//! the last service day one of its own devices was active (a signed-in
//! operation or an own-history copy), and the last service day a copy
//! arrived through one of its grants. Days are counted on the store's
//! accumulated uptime (`Store::service_day`), so a wall-clock step never ages
//! anyone.
//!
//! An allocation is **established** when it is at least
//! [`ESTABLISHED_AGE_DAYS`] old and active within [`ACTIVE_DAYS`], or when a
//! copy arrived through a grant within [`ACTIVE_DAYS`]. A delivered copy is
//! the only evidence a blind mailbox has that a grant's counterpart is a live
//! device with real traffic, so a grant alone never counts. When a budget is
//! nearly full, established allocations keep their share and unestablished
//! ones are refused first (`fair.rs`) and reclaimed first (`reclaim.rs`).
//! Bound label: one fixed-size row per installed allocation, removed with it.

use crate::{
    Result, StoreError, schema,
    tables::{self, ReadTables},
    transaction::WriteTransaction,
};
use hub_core::mailbox::ids::AllocationId;

pub(crate) const DAY_MS: u64 = 86_400_000;
/// Service days before an active allocation counts as established.
pub(crate) const ESTABLISHED_AGE_DAYS: u64 = 30;
/// Service days activity or traffic keeps counting.
pub(crate) const ACTIVE_DAYS: u64 = 90;

/// One allocation's standing; days are stored plus one, zero meaning never.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    pub(crate) installed: u64,
    pub(crate) active: u64,
    pub(crate) inbound: Option<u64>,
}

impl Standing {
    fn encode(self) -> [u8; 24] {
        let mut bytes = [0; 24];
        for (to, from) in bytes.iter_mut().zip(
            self.installed
                .to_be_bytes()
                .into_iter()
                .chain(self.active.to_be_bytes())
                .chain(
                    self.inbound
                        .map_or(0, |day| day.saturating_add(1))
                        .to_be_bytes(),
                ),
        ) {
            *to = from;
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let at = |index: usize| -> Result<u64> {
            tables::u64_value(
                bytes
                    .get(index * 8..index * 8 + 8)
                    .ok_or(StoreError::Integrity)?,
            )
        };
        if bytes.len() != 24 {
            return Err(StoreError::Integrity);
        }
        let inbound = at(2)?;
        Ok(Self {
            installed: at(0)?,
            active: at(1)?,
            inbound: inbound.checked_sub(1),
        })
    }

    /// The last service day anything happened for this allocation.
    pub(crate) fn last_seen(self) -> u64 {
        self.active.max(self.inbound.unwrap_or(0))
    }

    /// Whether the allocation is established on `today` (see the module):
    /// its own devices were active at least [`ESTABLISHED_AGE_DAYS`] after it
    /// was installed and within the last [`ACTIVE_DAYS`] (signing up and
    /// waiting is not enough), or real traffic arrived within them.
    pub(crate) fn established(self, today: u64) -> bool {
        let recent = |day: u64| day.saturating_add(ACTIVE_DAYS) > today;
        (recent(self.active) && self.active >= self.installed.saturating_add(ESTABLISHED_AGE_DAYS))
            || self.inbound.is_some_and(recent)
    }
}

pub(crate) fn load(tx: &impl ReadTables, allocation: AllocationId) -> Result<Option<Standing>> {
    tables::raw_get(tx, schema::STANDING, allocation.as_bytes())?
        .map(|bytes| Standing::decode(&bytes))
        .transpose()
}

fn save(tx: &WriteTransaction, allocation: AllocationId, standing: Standing) -> Result<()> {
    tables::raw_put(
        tx,
        schema::STANDING,
        allocation.as_bytes(),
        &standing.encode(),
    )
}

/// Records a fresh installation on this transaction's service day.
pub(crate) fn install(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    let Some(today) = tx.service_day() else {
        return Ok(());
    };
    if load(tx, allocation)?.is_none() {
        save(
            tx,
            allocation,
            Standing {
                installed: today,
                active: today,
                inbound: None,
            },
        )?;
    }
    Ok(())
}

/// One of the allocation's own devices was active today. Writes at most once
/// per service day.
pub(crate) fn mark_active(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    mark(tx, allocation, |standing, today| {
        (standing.active < today).then_some(Standing {
            active: today,
            ..standing
        })
    })
}

/// A copy arrived through one of the allocation's grants today.
pub(crate) fn mark_inbound(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    mark(tx, allocation, |standing, today| {
        (standing.inbound.is_none_or(|day| day < today)).then_some(Standing {
            inbound: Some(today),
            ..standing
        })
    })
}

fn mark(
    tx: &WriteTransaction,
    allocation: AllocationId,
    change: impl FnOnce(Standing, u64) -> Option<Standing>,
) -> Result<()> {
    let Some(today) = tx.service_day() else {
        return Ok(());
    };
    if let Some(standing) = load(tx, allocation)?
        && let Some(changed) = change(standing, today)
    {
        save(tx, allocation, changed)?;
    }
    Ok(())
}

/// Whether `allocation` is established. Outside a message transaction (no
/// service day) every allocation counts as established, so nothing is
/// refused for want of a day; an allocation without a row (not yet
/// installed) is not.
pub(crate) fn established(tx: &WriteTransaction, allocation: AllocationId) -> Result<bool> {
    let Some(today) = tx.service_day() else {
        return Ok(true);
    };
    Ok(load(tx, allocation)?.is_some_and(|standing| standing.established(today)))
}

impl crate::Store {
    /// Whether `allocation` is established now; every allocation of a private
    /// mailbox is (MB-2: the service reserves lanes for established users).
    pub fn is_established(
        &self,
        allocation: AllocationId,
        sample: crate::ClockSample,
    ) -> Result<bool> {
        if !self.config.is_public() {
            return Ok(true);
        }
        let today = self.service_day(sample);
        self.read(
            |tx| Ok(load(tx, allocation)?.is_some_and(|standing| standing.established(today))),
        )
    }
}

#[cfg(test)]
mod size_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn established_needs_age_and_activity_or_real_traffic() {
        let fresh = Standing {
            installed: 100,
            active: 100,
            inbound: None,
        };
        assert!(!fresh.established(100));
        assert!(
            !fresh.established(130),
            "signing up and waiting is not enough"
        );
        let aged = Standing {
            active: 131,
            ..fresh
        };
        assert!(aged.established(135));
        assert!(!aged.established(221), "idle for 90 days");
        let befriended = Standing {
            inbound: Some(120),
            ..fresh
        };
        assert!(befriended.established(121), "real traffic counts at once");
        assert!(!befriended.established(210));
        for standing in [fresh, aged, befriended] {
            assert_eq!(Standing::decode(&standing.encode()).unwrap(), standing);
        }
    }
}
