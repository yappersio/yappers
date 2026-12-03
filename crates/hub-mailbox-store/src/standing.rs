//! An allocation's standing on a public mailbox (owner direction 2026-11-29,
//! reviews 2026-11-30).
//!
//! Every installed allocation has one fixed-size row: the service day it was
//! installed, the last service day of its own **real use** and on how many
//! distinct service days that happened, and up to [`INBOUND_ENTRIES`] grants
//! that delivered copies, each with its first and last delivery day and on
//! how many distinct service days it delivered. Days are counted on the
//! store's accumulated uptime (`Store::service_day`), so a wall-clock step
//! never ages anyone.
//!
//! Real use is what costs the owner something and a person using the app
//! does anyway: an own-history copy or a record written. A bare sign-in
//! (reading the inbox, a control round trip) is **not** real use: it never
//! counts toward standing, and it keeps an allocation seen for reclaim only
//! while the store has room (`reclaim.rs`), so a quiet new user who opens
//! the app daily is never reclaimed on an empty store, while a fleet that
//! only signs in is reclaimed once the store is filling. Deliveries through
//! the allocation's grants keep it seen as well. The row also keeps the last
//! sign-in day for that.
//!
//! Faked real use (say one tiny record every 20 days) is accepted: it keeps
//! an allocation seen and can, over 30 days and several distinct days, make
//! it established. What such an allocation holds stays bounded by its plan
//! limits, by the refusal of unestablished growth past the pressure line and
//! by the fair share once established (`fair.rs`); it costs the attacker real
//! writes on distinct days for every member of the fleet.
//!
//! An allocation is **established** when either holds:
//! - it was installed at least [`ESTABLISHED_AGE_DAYS`] ago, had real use on
//!   at least [`ACTIVE_DAY_COUNT`] distinct service days, the last of them at
//!   least [`ESTABLISHED_AGE_DAYS`] after installing and within
//!   [`ACTIVE_DAYS`];
//! - at least [`INBOUND_SOURCES`] distinct grants each delivered over at
//!   least [`ESTABLISHED_AGE_DAYS`], on at least [`ACTIVE_DAY_COUNT`]
//!   distinct service days, and still within [`ACTIVE_DAYS`].
//!
//! A blind mailbox cannot see who stands behind a grant, so the sender's own
//! standing is checked where it can be and bounded where it cannot:
//! - a copy written by a signed-in device of an allocation on this store
//!   counts only when that allocation is another one and is established
//!   itself (a self-pair or a young local sender never counts);
//! - any grant counts only after it has delivered over 30 service days on
//!   several distinct days, and two distinct ones are needed, so traffic
//!   never establishes anyone sooner than real use over 30 days does; a grant
//!   alone, or a mutual-grant pair (one grant each way), never counts.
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
/// Service days before real use or a grant's traffic counts.
pub(crate) const ESTABLISHED_AGE_DAYS: u64 = 30;
/// Service days real use or traffic keeps counting.
pub(crate) const ACTIVE_DAYS: u64 = 90;
/// Distinct service days of real use, or of one grant's deliveries, needed.
pub(crate) const ACTIVE_DAY_COUNT: u64 = 4;
/// Delivering grants remembered per allocation.
pub(crate) const INBOUND_ENTRIES: usize = 4;
/// Distinct aged grants needed to be established by traffic.
pub(crate) const INBOUND_SOURCES: usize = 2;
const ENTRY_BYTES: usize = 40;
const HEAD_BYTES: usize = 32;
const ROW_BYTES: usize = HEAD_BYTES + INBOUND_ENTRIES * ENTRY_BYTES;

/// One grant that delivered: its id, the first and last delivery days and
/// the distinct days it delivered on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Inbound {
    pub(crate) grant: [u8; 16],
    pub(crate) first: u64,
    pub(crate) last: u64,
    pub(crate) days: u64,
}

impl Inbound {
    /// Delivered over the full age on enough distinct days.
    fn aged(self) -> bool {
        self.last >= self.first.saturating_add(ESTABLISHED_AGE_DAYS)
            && self.days >= ACTIVE_DAY_COUNT
    }

    /// Aged and still delivering on `today`.
    fn counts(self, today: u64) -> bool {
        self.aged() && self.last.saturating_add(ACTIVE_DAYS) > today
    }
}

/// One allocation's standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Standing {
    pub(crate) installed: u64,
    /// The last service day of real use (the install day before any).
    pub(crate) active: u64,
    /// Distinct service days of real use.
    pub(crate) active_days: u64,
    /// The last service day a device signed in (no real use needed).
    pub(crate) signed_in: u64,
    pub(crate) inbound: [Option<Inbound>; INBOUND_ENTRIES],
}

impl Standing {
    pub(crate) const fn new(installed: u64) -> Self {
        Self {
            installed,
            active: installed,
            active_days: 0,
            signed_in: installed,
            inbound: [None; INBOUND_ENTRIES],
        }
    }

    fn encode(self) -> [u8; ROW_BYTES] {
        let mut words: Vec<u8> = Vec::with_capacity(ROW_BYTES);
        words.extend_from_slice(&self.installed.to_be_bytes());
        words.extend_from_slice(&self.active.to_be_bytes());
        words.extend_from_slice(&self.active_days.to_be_bytes());
        words.extend_from_slice(&self.signed_in.to_be_bytes());
        for entry in self.inbound {
            match entry {
                // First days are stored plus one, so an all-zero entry is empty.
                Some(entry) => {
                    words.extend_from_slice(&entry.grant);
                    words.extend_from_slice(&entry.first.saturating_add(1).to_be_bytes());
                    words.extend_from_slice(&entry.last.to_be_bytes());
                    words.extend_from_slice(&entry.days.to_be_bytes());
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
        standing.active_days = word(16)?;
        standing.signed_in = word(24)?;
        for (index, slot) in standing.inbound.iter_mut().enumerate() {
            let at = HEAD_BYTES + index * ENTRY_BYTES;
            if let Some(first) = word(at + 16)?.checked_sub(1) {
                *slot = Some(Inbound {
                    grant: bytes
                        .get(at..at + 16)
                        .and_then(|grant| grant.try_into().ok())
                        .ok_or(StoreError::Integrity)?,
                    first,
                    last: word(at + 24)?,
                    days: word(at + 32)?,
                });
            }
        }
        Ok(standing)
    }

    fn entries(self) -> impl Iterator<Item = Inbound> {
        self.inbound.into_iter().flatten()
    }

    /// The last service day of real use or of a delivery.
    pub(crate) fn last_seen(self) -> u64 {
        self.entries()
            .map(|entry| entry.last)
            .fold(self.active, u64::max)
    }

    /// The last service day the allocation was seen for reclaim: with room
    /// a sign-in counts, under pressure only real use and deliveries do.
    pub(crate) fn seen(self, pressure: bool) -> u64 {
        if pressure {
            self.last_seen()
        } else {
            self.last_seen().max(self.signed_in)
        }
    }

    /// Real use on enough distinct days, the last of them the full age after
    /// installing.
    fn used_long_enough(self) -> bool {
        self.active_days >= ACTIVE_DAY_COUNT
            && self.active >= self.installed.saturating_add(ESTABLISHED_AGE_DAYS)
    }

    /// Whether the allocation was ever established: by its own real use, or
    /// by enough grants that delivered over the full age.
    pub(crate) fn ever_established(self) -> bool {
        self.used_long_enough()
            || self.entries().filter(|entry| entry.aged()).count() >= INBOUND_SOURCES
    }

    /// Whether the allocation is established on `today` (see the module).
    pub(crate) fn established(self, today: u64) -> bool {
        (self.used_long_enough() && self.active.saturating_add(ACTIVE_DAYS) > today)
            || self.entries().filter(|entry| entry.counts(today)).count() >= INBOUND_SOURCES
    }

    /// Notes real use on `today`; `None` when it was already noted.
    fn use_on(self, today: u64) -> Option<Self> {
        (self.active < today || self.active_days == 0).then_some(Self {
            active: today.max(self.active),
            active_days: self.active_days.saturating_add(1),
            ..self
        })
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
            entry.days = entry.days.saturating_add(1);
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
            days: 1,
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

/// A device of the allocation signed in today. Writes at most once per
/// service day; never counts toward standing (see the module).
pub(crate) fn mark_sign_in(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    mark(tx, allocation, |standing, today| {
        (standing.signed_in < today).then_some(Standing {
            signed_in: today,
            ..standing
        })
    })
}

/// The allocation had real use today (an own-history copy or a record
/// written; a bare sign-in is not, see the module). Writes at most once per
/// service day.
pub(crate) fn mark_use(tx: &WriteTransaction, allocation: AllocationId) -> Result<()> {
    mark(tx, allocation, Standing::use_on)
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
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn grant(tag: u8) -> [u8; 16] {
        [tag; 16]
    }

    fn used_on(mut standing: Standing, days: impl IntoIterator<Item = u64>) -> Standing {
        for day in days {
            standing = standing.use_on(day).unwrap_or(standing);
        }
        standing
    }

    #[test]
    fn established_by_use_needs_age_and_several_distinct_days() {
        let fresh = Standing::new(100);
        assert!(!fresh.established(100));
        assert!(
            !fresh.established(130),
            "signing up and waiting is not enough"
        );
        // Real use on one day past the age is not enough either.
        let once = used_on(fresh, [131]);
        assert!(!once.established(135), "one day of use");
        let aged = used_on(fresh, [100, 110, 120, 131]);
        assert!(aged.established(135));
        assert!(!aged.established(221), "no real use for 90 days");
        assert!(aged.ever_established());
        assert!(!once.ever_established());
        // Many uses on one day count once.
        assert_eq!(used_on(fresh, [131, 131, 131]).active_days, 1);
    }

    #[test]
    fn established_by_traffic_needs_two_aged_grants_on_several_days() {
        let fresh = Standing::new(100);
        // One grant delivering every day never counts, however long.
        let mut single = fresh;
        for day in 100..200 {
            single = single.deliver(grant(1), day).unwrap_or(single);
        }
        assert!(!single.established(199), "a grant alone never counts");
        assert!(!single.ever_established());
        // Two grants delivering only on their first and 30th day: too few days.
        let mut sparse = fresh;
        for day in [100, 130] {
            sparse = sparse.deliver(grant(1), day).unwrap();
            sparse = sparse.deliver(grant(2), day).unwrap();
        }
        assert!(!sparse.established(130), "two delivery days per grant");
        // Two grants on four distinct days over 30 days count.
        let mut two = fresh;
        for day in [100, 110, 120, 130] {
            two = two.deliver(grant(1), day).unwrap();
        }
        for day in [110, 120, 130, 135] {
            two = two.deliver(grant(2), day).unwrap();
        }
        assert!(!two.established(135), "the second grant is still young");
        assert!(!two.ever_established());
        two = two.deliver(grant(2), 140).unwrap();
        assert!(two.established(140));
        assert!(two.ever_established());
        assert!(!two.established(225), "no traffic for 90 days");
        for standing in [fresh, single, sparse, two] {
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
        for day in [10, 20, 30, 40] {
            standing = standing.deliver(grant(1), day).unwrap();
            standing = standing.deliver(grant(2), day + 1).unwrap();
        }
        // Grants 1 and 2 count on day 41; a flood of new grants rotates
        // through the other two entries and never displaces them.
        for tag in 10..40 {
            standing = standing.deliver(grant(tag), 41 + u64::from(tag)).unwrap();
            assert!(standing.established(41 + u64::from(tag)));
        }
    }
}
