//! An allocation's standing on a public mailbox (owner direction 2026-11-29).
//!
//! Every installed allocation has one fixed-size row: the service day it was
//! installed, the last service day one of its own devices was active (a
//! signed-in operation or an own-history copy), and up to
//! [`INBOUND_ENTRIES`] grants that delivered copies, each with the first and
//! the last service day a copy arrived through it. Days are counted on the
//! store's accumulated uptime (`Store::service_day`), so a wall-clock step
//! never ages anyone.
//!
//! An allocation is **established** when it is at least
//! [`ESTABLISHED_AGE_DAYS`] old and active within [`ACTIVE_DAYS`], or when
//! at least [`INBOUND_SOURCES`] distinct grants have delivered for
//! [`ESTABLISHED_AGE_DAYS`] and still delivered within [`ACTIVE_DAYS`].
//!
//! A blind mailbox cannot see who stands behind a grant, so the sender's own
//! standing is checked where it can be and bounded where it cannot:
//! - a copy written by a signed-in device of an allocation on this store
//!   counts only when that allocation is another one and is established
//!   itself (a self-pair or a young local sender never counts);
//! - any grant counts only after it has delivered for 30 service days, and
//!   two distinct ones are needed, so traffic never establishes anyone
//!   sooner than waiting 30 days does; a grant alone, or a mutual-grant pair
//!   (one grant each way), never counts.
//!
//! When a budget is nearly full, established allocations keep a fair share
//! and unestablished ones are refused first (`fair.rs`) and lose their data
//! first (`reclaim.rs`). Bound label: one fixed-size row per installed
//! allocation, removed with it.

use crate::{
    Result, StoreError, schema,
    tables::{self, ReadTables},
    transaction::WriteTransaction,
};
use hub_core::mailbox::ids::{AllocationId, GrantId};

pub(crate) const DAY_MS: u64 = 86_400_000;
/// Service days before activity or a grant's traffic counts.
pub(crate) const ESTABLISHED_AGE_DAYS: u64 = 30;
/// Service days activity or traffic keeps counting.
pub(crate) const ACTIVE_DAYS: u64 = 90;
/// Delivering grants remembered per allocation.
pub(crate) const INBOUND_ENTRIES: usize = 4;
/// Distinct aged grants needed to be established by traffic.
pub(crate) const INBOUND_SOURCES: usize = 2;
const ENTRY_BYTES: usize = 32;
const ROW_BYTES: usize = 16 + INBOUND_ENTRIES * ENTRY_BYTES;

/// One grant that delivered: its id and the first and last delivery days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Inbound {
    pub(crate) grant: [u8; 16],
    pub(crate) first: u64,
    pub(crate) last: u64,
}

impl Inbound {
    /// Delivered for the full age and still delivering on `today`.
    fn counts(self, today: u64) -> bool {
        self.first.saturating_add(ESTABLISHED_AGE_DAYS) <= today
            && self.last.saturating_add(ACTIVE_DAYS) > today
    }
}

/// One allocation's standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    pub(crate) installed: u64,
    pub(crate) active: u64,
    pub(crate) inbound: [Option<Inbound>; INBOUND_ENTRIES],
}

impl Standing {
    pub(crate) const fn new(installed: u64) -> Self {
        Self {
            installed,
            active: installed,
            inbound: [None; INBOUND_ENTRIES],
        }
    }

    fn encode(self) -> [u8; ROW_BYTES] {
        let mut words: Vec<u8> = Vec::with_capacity(ROW_BYTES);
        words.extend_from_slice(&self.installed.to_be_bytes());
        words.extend_from_slice(&self.active.to_be_bytes());
        for entry in self.inbound {
            match entry {
                // First days are stored plus one, so an all-zero entry is empty.
                Some(entry) => {
                    words.extend_from_slice(&entry.grant);
                    words.extend_from_slice(&entry.first.saturating_add(1).to_be_bytes());
                    words.extend_from_slice(&entry.last.to_be_bytes());
                }
                None => words.extend_from_slice(&[0; ENTRY_BYTES]),
            }
        }
        let mut bytes = [0; ROW_BYTES];
        for (to, from) in bytes.iter_mut().zip(words) {
            *to = from;
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != ROW_BYTES {
            return Err(StoreError::Integrity);
        }
        let word = |at: usize| -> Result<u64> {
            tables::u64_value(bytes.get(at..at + 8).ok_or(StoreError::Integrity)?)
        };
        let mut standing = Self::new(word(0)?);
        standing.active = word(8)?;
        for (index, slot) in standing.inbound.iter_mut().enumerate() {
            let at = 16 + index * ENTRY_BYTES;
            if let Some(first) = word(at + 16)?.checked_sub(1) {
                *slot = Some(Inbound {
                    grant: bytes
                        .get(at..at + 16)
                        .and_then(|grant| grant.try_into().ok())
                        .ok_or(StoreError::Integrity)?,
                    first,
                    last: word(at + 24)?,
                });
            }
        }
        Ok(standing)
    }

    fn entries(self) -> impl Iterator<Item = Inbound> {
        self.inbound.into_iter().flatten()
    }

    /// The last service day anything happened for this allocation.
    pub(crate) fn last_seen(self) -> u64 {
        self.entries()
            .map(|entry| entry.last)
            .fold(self.active, u64::max)
    }

    /// Whether the allocation was ever established: by its own activity, or
    /// by enough grants that delivered for the full age.
    pub(crate) fn ever_established(self) -> bool {
        self.active >= self.installed.saturating_add(ESTABLISHED_AGE_DAYS)
            || self
                .entries()
                .filter(|entry| entry.last >= entry.first.saturating_add(ESTABLISHED_AGE_DAYS))
                .count()
                >= INBOUND_SOURCES
    }

    /// Whether the allocation is established on `today` (see the module):
    /// its own devices were active at least [`ESTABLISHED_AGE_DAYS`] after it
    /// was installed and within the last [`ACTIVE_DAYS`] (signing up and
    /// waiting is not enough), or [`INBOUND_SOURCES`] aged grants still
    /// deliver.
    pub(crate) fn established(self, today: u64) -> bool {
        let recent = |day: u64| day.saturating_add(ACTIVE_DAYS) > today;
        (recent(self.active) && self.active >= self.installed.saturating_add(ESTABLISHED_AGE_DAYS))
            || self.entries().filter(|entry| entry.counts(today)).count() >= INBOUND_SOURCES
    }

    /// Notes a delivery through `grant` on `today`; `None` when nothing
    /// changes. A new grant takes a free entry, else the entry that counts
    /// least (not aged first, then the one that delivered longest ago); an
    /// entry that delivered today is never displaced.
    fn deliver(mut self, grant: [u8; 16], today: u64) -> Option<Self> {
        if let Some(entry) = self
            .inbound
            .iter_mut()
            .flatten()
            .find(|entry| entry.grant == grant)
        {
            if entry.last >= today {
                return None;
            }
            entry.last = today;
            return Some(self);
        }
        let slot = match self.inbound.iter().position(Option::is_none) {
            Some(free) => free,
            None => self
                .inbound
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| entry.map(|entry| (index, entry)))
                .filter(|(_, entry)| entry.last < today)
                .min_by_key(|(_, entry)| (entry.counts(today), entry.last))
                .map(|(index, _)| index)?,
        };
        *self.inbound.get_mut(slot)? = Some(Inbound {
            grant,
            first: today,
            last: today,
        });
        Some(self)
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
        save(tx, allocation, Standing::new(today))?;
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

/// A copy arrived through `grant` today. `writer` is the sending device's
/// allocation when it is signed in to this store: then it counts only when it
/// is another allocation and established itself (see the module). Writes at
/// most once per grant and service day.
pub(crate) fn mark_inbound(
    tx: &WriteTransaction,
    allocation: AllocationId,
    grant: GrantId,
    writer: Option<AllocationId>,
) -> Result<()> {
    if let Some(writer) = writer
        && (writer == allocation || !established(tx, writer)?)
    {
        return Ok(());
    }
    mark(tx, allocation, |standing, today| {
        standing.deliver(grant.into_bytes(), today)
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
pub(crate) fn set_for_test(
    tx: &WriteTransaction,
    allocation: AllocationId,
    standing: Standing,
) -> Result<()> {
    save(tx, allocation, standing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(tag: u8) -> [u8; 16] {
        [tag; 16]
    }

    #[test]
    fn established_needs_age_and_activity_or_aged_traffic_from_two_grants() {
        let fresh = Standing::new(100);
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
        // One grant delivering every day never counts, however long.
        let mut single = fresh;
        for day in 100..200 {
            single = single.deliver(grant(1), day).unwrap_or(single);
        }
        assert!(!single.established(199), "a grant alone never counts");
        // Two grants count once both delivered for 30 days.
        let mut two = fresh.deliver(grant(1), 100).unwrap();
        two = two.deliver(grant(2), 110).unwrap();
        two = two.deliver(grant(1), 135).unwrap();
        two = two.deliver(grant(2), 135).unwrap();
        assert!(!two.established(135), "the second grant is still young");
        assert!(two.established(140));
        assert!(!two.established(225), "no traffic for 90 days");
        assert!(
            !two.ever_established(),
            "the second grant never delivered for 30 days"
        );
        two = two.deliver(grant(2), 140).unwrap();
        assert!(two.ever_established());
        assert!(!single.ever_established() || single.active >= 130);
        for standing in [fresh, aged, single, two] {
            assert_eq!(Standing::decode(&standing.encode()).unwrap(), standing);
        }
    }

    #[test]
    fn a_new_grant_displaces_only_the_entry_that_counts_least() {
        let mut standing = Standing::new(0);
        for tag in 1..=4 {
            standing = standing.deliver(grant(tag), 0).unwrap();
        }
        assert_eq!(standing.deliver(grant(5), 0), None, "all delivered today");
        standing = standing.deliver(grant(1), 40).unwrap();
        standing = standing.deliver(grant(2), 41).unwrap();
        // Grants 1 and 2 count on day 41; a flood of new grants rotates
        // through the other two entries and never displaces them.
        for tag in 10..40 {
            standing = standing.deliver(grant(tag), 41 + u64::from(tag)).unwrap();
            assert!(standing.established(41 + u64::from(tag)));
        }
    }
}
