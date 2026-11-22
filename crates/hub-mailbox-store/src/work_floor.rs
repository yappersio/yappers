//! The work a signup or a stranger request pays (MS-4; owner decision
//! 2026-11-22: rising cost per source, never a shared wall).
//!
//! Nothing here refuses a real user for load. Load only raises the Argon2
//! bits an entry must carry:
//!
//! - **Signups.** The store's signups of this hour are a soft signal: free
//!   while quiet, then 4, 8 and 12 bits past a quarter, half and all of
//!   [`SIGNUP_LOAD_PER_HOUR`], one more bit per doubling past it, never more
//!   than [`SIGNUP_LOAD_MAX_BITS`]. A source (transport endpoint) that signed
//!   up earlier today pays [`REPEAT_SIGNUP_BITS`] more per earlier signup, and
//!   keeps its own hard [`SIGNUPS_PER_ENDPOINT_PER_DAY`].
//! - **Stranger requests** (owner decision 2026-11-22). The budget sits on
//!   the sender, never on the receiver: a popular target has none of its own.
//!   A request is sealed, so the target's store cannot see the sender's
//!   account; the sender is its transport endpoint. Each sender has
//!   [`SENDER_REQUESTS_PER_HOUR`] store-wide, a free share that starts at
//!   [`FRESH_FREE_PER_HOUR`] for an endpoint never seen before and grows with
//!   its age (Sybil resistance: new endpoints are free to make), and rising
//!   work past it, solved by the sender. Per sender and target, the target's
//!   own request policy (`stranger_per_hour`, `invitation_per_hour`) applies.
//!   Per-IP-prefix and refusal signals live in memory in the service adapter,
//!   never in this store.
//!
//! Every counter row is keyed `tag || bucket (u64 BE) || subject`, with tags
//! outside ASCII so no other key in either table shares them, so the
//! rows of one tag sort oldest first and [`sweep`] reclaims past buckets
//! with a bounded front scan: storage stays bounded by the sources active in
//! the current hour or day. The offer carries its bits signed, and the store
//! checks them again when the entry commits, so an offer fetched while quiet
//! is no way around a later floor.

use crate::transaction::WriteTransaction;
use crate::{
    Result, StoreError, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId, storage_types::control_rows::ControlCounter, work::WorkProof,
};

pub(crate) const HOUR_MS: u64 = 3_600_000;
pub(crate) const DAY_MS: u64 = 86_400_000;
/// The wire ceiling of a work offer (`hub_core::mailbox::work`).
pub(crate) const MAX_BITS: u8 = 20;

/// Store-wide signups in one hour at which the signup floor reaches 12 bits.
pub(crate) const SIGNUP_LOAD_PER_HOUR: u32 = 256;
/// The most bits store-wide signup load alone asks (a burst raises the cost
/// moderately; it never locks everyone out).
pub(crate) const SIGNUP_LOAD_MAX_BITS: u8 = 14;
/// Extra bits per earlier signup from the same endpoint today.
pub(crate) const REPEAT_SIGNUP_BITS: u8 = 4;
/// Signups one transport endpoint may make in one UTC day.
pub(crate) const SIGNUPS_PER_ENDPOINT_PER_DAY: u32 = 2;
/// Stranger requests one sender (endpoint) may send per hour, store-wide.
pub(crate) const SENDER_REQUESTS_PER_HOUR: u32 = 200;
/// Free requests per hour for a sender first seen today.
pub(crate) const FRESH_FREE_PER_HOUR: u32 = 20;
/// Free requests per hour gained per day of a sender's age.
pub(crate) const FREE_PER_DAY_OF_AGE: u32 = 10;
/// The most free requests per hour an old sender earns.
pub(crate) const MAX_FREE_PER_HOUR: u32 = 100;
/// Days a sender's first-seen row outlives its last request.
pub(crate) const SENDER_AGE_RETENTION_DAYS: u64 = 30;

/// Store-wide signups of one hour (`SIGNUP_COUNTS`, empty subject).
const STORE_HOUR: u8 = 0xa1;
/// One endpoint's signups of one day (`SIGNUP_COUNTS`, endpoint subject).
const ENDPOINT_DAY: u8 = 0xa2;
/// Fresh enrollments of one day, awaiting activation (`SIGNUP_COUNTS`,
/// allocation subject), read by `orphans.rs`.
pub(crate) const ENROLLED_DAY: u8 = 0xa3;
/// One sender's stranger requests of one hour (`RATES`).
const SENDER_HOUR: u8 = 0xb1;
/// One sender's requests to one target of one hour (`RATES`).
const PAIR_HOUR: u8 = 0xb3;
/// One sender's first and last day seen (`RATES`, keyed `tag || endpoint`,
/// row bucket = first day, count = last day), swept by `orphans.rs`.
pub(crate) const SENDER_AGE: u8 = 0xb4;

/// The rows a sweep turn reclaims at most.
pub(crate) const SWEEP_ROWS: usize = 64;

pub(crate) fn counter_key(tag: u8, bucket: u64, subject: &[&[u8]]) -> Vec<u8> {
    let mut key = Vec::with_capacity(9 + subject.iter().map(|part| part.len()).sum::<usize>());
    key.push(tag);
    key.extend_from_slice(&bucket.to_be_bytes());
    for part in subject {
        key.extend_from_slice(part);
    }
    key
}

/// The bucket of a counter key, or `Integrity` for a malformed key.
pub(crate) fn key_bucket(key: &[u8]) -> Result<u64> {
    tables::u64_value(key.get(1..9).ok_or(StoreError::Integrity)?)
}

fn count(tx: &impl ReadTables, table: schema::BytesTable, key: &[u8]) -> Result<u32> {
    Ok(tables::get::<ControlCounter>(tx, table, key)?.map_or(0, |row| row.count))
}

fn increment(
    tx: &impl ReadTables,
    table: schema::BytesTable,
    key: Vec<u8>,
    bucket: u64,
    limit: Option<u32>,
) -> Result<(Vec<u8>, ControlCounter)> {
    let mut row = tables::get::<ControlCounter>(tx, table, &key)?.unwrap_or(ControlCounter {
        bucket,
        count: 0,
        ext: Default::default(),
    });
    if limit.is_some_and(|limit| row.count >= limit) {
        return Err(StoreError::RetryLater);
    }
    row.count = row.count.checked_add(1).ok_or(StoreError::Integrity)?;
    Ok((key, row))
}

/// The bits a load of `used` against `reference` asks: free below a quarter,
/// 4 and 8 bits past a quarter and half, 12 at `reference`, then one more bit
/// per doubling, never more than `max`.
pub(crate) fn load_bits(used: u32, reference: u32, max: u8) -> u8 {
    let (used, reference) = (u64::from(used), u64::from(reference.max(1)));
    let bits = if used * 4 < reference {
        0
    } else if used * 2 < reference {
        4
    } else if used < reference {
        8
    } else {
        12_u32.saturating_add((used / reference).ilog2())
    };
    u8::try_from(bits).unwrap_or(u8::MAX).min(max)
}

/// The floor for a signup from `endpoint` now.
pub(crate) fn signup(tx: &impl ReadTables, endpoint: &[u8; 32], now: u64) -> Result<u8> {
    let store = count(
        tx,
        schema::SIGNUP_COUNTS,
        &counter_key(STORE_HOUR, now / HOUR_MS, &[]),
    )?;
    let repeats = count(
        tx,
        schema::SIGNUP_COUNTS,
        &counter_key(ENDPOINT_DAY, now / DAY_MS, &[endpoint]),
    )?;
    let repeat_bits = u8::try_from(repeats)
        .unwrap_or(u8::MAX)
        .saturating_mul(REPEAT_SIGNUP_BITS);
    Ok(load_bits(store, SIGNUP_LOAD_PER_HOUR, SIGNUP_LOAD_MAX_BITS)
        .saturating_add(repeat_bits)
        .min(MAX_BITS))
}

/// The counter rows one admitted signup from `endpoint` writes. Only the
/// endpoint's own day is a hard limit; `enrollment` also records the fresh
/// allocation for the never-activated reclaim (`orphans.rs`).
pub(crate) fn signup_counts(
    tx: &impl ReadTables,
    endpoint: &[u8; 32],
    allocation: AllocationId,
    enrollment: bool,
    now: u64,
) -> Result<Vec<(Vec<u8>, ControlCounter)>> {
    let (hour, day) = (now / HOUR_MS, now / DAY_MS);
    let mut rows = vec![
        increment(
            tx,
            schema::SIGNUP_COUNTS,
            counter_key(ENDPOINT_DAY, day, &[endpoint]),
            day,
            Some(SIGNUPS_PER_ENDPOINT_PER_DAY),
        )?,
        increment(
            tx,
            schema::SIGNUP_COUNTS,
            counter_key(STORE_HOUR, hour, &[]),
            hour,
            None,
        )?,
    ];
    if enrollment {
        rows.push((
            counter_key(ENROLLED_DAY, day, &[allocation.as_bytes()]),
            ControlCounter {
                bucket: day,
                count: 1,
                ext: Default::default(),
            },
        ));
    }
    Ok(rows)
}

/// One stranger request's identity for its counters.
#[derive(Clone, Copy)]
pub(crate) struct Stranger<'a> {
    pub(crate) target: AllocationId,
    pub(crate) requester: &'a [u8; 32],
    /// The pool's request-policy budget per requester and hour.
    pub(crate) per_hour: u16,
    /// Public (work) requests pay work and count store-wide; invitation
    /// requests carry the target's own token and count per pair only.
    pub(crate) public: bool,
}

impl Stranger<'_> {
    fn pair_key(&self, hour: u64) -> Vec<u8> {
        counter_key(
            PAIR_HOUR,
            hour,
            &[
                self.target.as_bytes(),
                &[u8::from(self.public)],
                self.requester,
            ],
        )
    }
}

fn age_key(sender: &[u8; 32]) -> Vec<u8> {
    [&[SENDER_AGE][..], sender].concat()
}

/// A sender's free requests per hour: small when new, growing with age.
fn free_share(tx: &impl ReadTables, sender: &[u8; 32], now: u64) -> Result<u32> {
    let today = now / DAY_MS;
    let age = tables::get::<ControlCounter>(tx, schema::RATES, &age_key(sender))?
        .map_or(0, |row| today.saturating_sub(row.bucket));
    let earned = u32::try_from(age)
        .unwrap_or(u32::MAX)
        .saturating_mul(FREE_PER_DAY_OF_AGE);
    Ok(FRESH_FREE_PER_HOUR
        .saturating_add(earned)
        .min(MAX_FREE_PER_HOUR))
}

/// The bits a sender with `sent` requests this hour and a free share of
/// `free` pays: none within the share, then 8 bits and two more per
/// doubling, up to the wire ceiling.
pub(crate) fn sender_bits(sent: u32, free: u32) -> u8 {
    let free = free.max(1);
    if sent < free {
        return 0;
    }
    let bits = 8_u32.saturating_add((sent / free).ilog2().saturating_mul(2));
    u8::try_from(bits).unwrap_or(u8::MAX).min(MAX_BITS)
}

/// The floor for a public request from `sender` now.
pub(crate) fn request(tx: &impl ReadTables, sender: &[u8; 32], now: u64) -> Result<u8> {
    let sent = count(
        tx,
        schema::RATES,
        &counter_key(SENDER_HOUR, now / HOUR_MS, &[sender]),
    )?;
    Ok(sender_bits(sent, free_share(tx, sender, now)?))
}

/// Whether `stranger` still has room in its own budgets.
pub(crate) fn request_available(
    tx: &impl ReadTables,
    stranger: Stranger<'_>,
    now: u64,
) -> Result<bool> {
    let hour = now / HOUR_MS;
    Ok(
        count(tx, schema::RATES, &stranger.pair_key(hour))? < u32::from(stranger.per_hour)
            && count(
                tx,
                schema::RATES,
                &counter_key(SENDER_HOUR, hour, &[stranger.requester]),
            )? < SENDER_REQUESTS_PER_HOUR,
    )
}

/// Counts one admitted request of `stranger`; `RetryLater` past its budgets.
pub(crate) fn take_request(tx: &WriteTransaction, stranger: Stranger<'_>, now: u64) -> Result<()> {
    let (hour, today) = (now / HOUR_MS, now / DAY_MS);
    let rows = [
        increment(
            tx,
            schema::RATES,
            stranger.pair_key(hour),
            hour,
            Some(u32::from(stranger.per_hour)),
        )?,
        increment(
            tx,
            schema::RATES,
            counter_key(SENDER_HOUR, hour, &[stranger.requester]),
            hour,
            Some(SENDER_REQUESTS_PER_HOUR),
        )?,
    ];
    for (key, row) in rows {
        tables::put(tx, schema::RATES, &key, &row)?;
    }
    let key = age_key(stranger.requester);
    let last = u32::try_from(today).map_err(|_| StoreError::Clock)?;
    match tables::get::<ControlCounter>(tx, schema::RATES, &key)? {
        Some(age) if age.count == last => Ok(()),
        Some(mut age) => {
            age.count = last;
            tables::put(tx, schema::RATES, &key, &age)
        }
        None => tables::put(
            tx,
            schema::RATES,
            &key,
            &ControlCounter {
                bucket: today,
                count: last,
                ext: Default::default(),
            },
        ),
    }
}

/// The floor for a stranger request from `requester` to the entry
/// `entry_id`; 0 for an entry that names no open request policy (the
/// request is refused later anyway).
pub(crate) fn request_entry(
    tx: &impl ReadTables,
    entry_id: [u8; 16],
    requester: &[u8; 32],
    now: u64,
) -> Result<u8> {
    if tables::raw_get(tx, schema::REQUEST_INDEX, &entry_id)?.is_none() {
        return Ok(0);
    }
    request(tx, requester, now)
}

/// Refuses `proof` when it is missing or asks for less than `floor` bits.
pub(crate) fn check(proof: Option<&WorkProof>, floor: u8) -> Result<()> {
    if floor == 0 {
        return Ok(());
    }
    let bits = proof
        .map(|proof| proof.offer.decode().map(|offer| offer.bits))
        .transpose()?;
    if bits.is_some_and(|bits| bits >= floor) {
        Ok(())
    } else {
        Err(StoreError::WorkRequired)
    }
}

/// Reclaims at most `budget` counter rows of past buckets from the front of
/// each `(tag, current bucket)` in `table`. Returns the rows removed and
/// whether stale rows remain.
pub(crate) fn sweep(
    tx: &WriteTransaction,
    table: schema::BytesTable,
    tags: &[(u8, u64)],
    budget: usize,
) -> Result<(usize, bool)> {
    let mut removed = 0;
    let mut more = false;
    for &(tag, current) in tags {
        let left = budget.saturating_sub(removed);
        if left == 0 {
            more = true;
            break;
        }
        let rows = tables::scan_prefix(tx, table, &[tag], None, left + 1, 64 * 1024)?;
        for (key, _) in rows {
            if key_bucket(&key)? >= current {
                break;
            }
            if removed == budget {
                more = true;
                break;
            }
            tables::delete(tx, table, &key)?;
            removed += 1;
        }
    }
    Ok((removed, more))
}

/// The signup counter tags and their current buckets.
pub(crate) fn signup_tags(now: u64) -> [(u8, u64); 2] {
    [(STORE_HOUR, now / HOUR_MS), (ENDPOINT_DAY, now / DAY_MS)]
}

/// The stranger counter tags and their current bucket.
pub(crate) fn request_tags(now: u64) -> [(u8, u64); 2] {
    let hour = now / HOUR_MS;
    [(SENDER_HOUR, hour), (PAIR_HOUR, hour)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_raises_work_past_the_reference_without_refusing() {
        assert_eq!(load_bits(0, 1_000, 20), 0);
        assert_eq!(load_bits(249, 1_000, 20), 0);
        assert_eq!(load_bits(250, 1_000, 20), 4);
        assert_eq!(load_bits(500, 1_000, 20), 8);
        assert_eq!(load_bits(999, 1_000, 20), 8);
        assert_eq!(load_bits(1_000, 1_000, 20), 12);
        assert_eq!(load_bits(2_000, 1_000, 20), 13);
        assert_eq!(load_bits(4_000, 1_000, 20), 14);
        assert_eq!(load_bits(u32::MAX, 1_000, 20), 20);
        assert_eq!(load_bits(u32::MAX, 1_000, 14), 14);
        assert_eq!(load_bits(0, 0, 20), 0);
        assert!(check(None, 0).is_ok());
        assert!(matches!(check(None, 4), Err(StoreError::WorkRequired)));
    }

    #[test]
    fn a_sender_pays_rising_work_past_its_free_share() {
        assert_eq!(sender_bits(0, 20), 0);
        assert_eq!(sender_bits(19, 20), 0);
        assert_eq!(sender_bits(20, 20), 8);
        assert_eq!(sender_bits(40, 20), 10);
        assert_eq!(sender_bits(80, 20), 12);
        assert_eq!(sender_bits(199, 20), 14);
        assert_eq!(sender_bits(199, 100), 8);
        assert_eq!(sender_bits(u32::MAX, 1), MAX_BITS);
    }

    #[test]
    fn counter_keys_sort_by_bucket_first() {
        let old = counter_key(SENDER_HOUR, 7, &[&[0xff; 32]]);
        let new = counter_key(SENDER_HOUR, 8, &[&[0; 32]]);
        assert!(old < new);
        assert_eq!(key_bucket(&new).ok(), Some(8));
    }
}
