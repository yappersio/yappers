//! The work a signup or a stranger request pays (MS-4; decision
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
//! - **Stranger requests** (decision 2026-11-22). The budget sits on
//!   the sender, never on the receiver: a popular target has none of its own.
//!   A request is sealed, so the target's store cannot see the sender's
//!   account; the sender is its transport endpoint. Each sender has
//!   [`SENDER_REQUESTS_PER_HOUR`] public requests store-wide (and a separate
//!   invitation budget of the same size), a free share that starts at
//!   [`FRESH_FREE_PER_HOUR`] and grows with its age once it has been active on
//!   two days (Sybil resistance: new endpoints are free to make), and rising
//!   work past it, solved by the sender. A sender younger than
//!   [`YOUNG_SENDER_DAYS`] also pays for a target's admitted requests this
//!   hour past [`TARGET_FREE_PER_HOUR`]; established senders never do. Per
//!   sender and target, the target's request policy (`stranger_per_hour`,
//!   `invitation_per_hour`) applies.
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
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
pub(crate) const MAX_BITS: u8 = hub_core::mailbox::work::MAX_WORK_BITS;

/// Store-wide signups in one hour at which the signup floor reaches 12 bits.
/// A launch day's rate, which asks no more than the least floor.
pub(crate) const SIGNUP_LOAD_PER_HOUR: u32 = 4_096;
/// The most bits store-wide signup load alone asks (a burst raises the cost
/// moderately; it never locks everyone out).
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
/// 11 bits is about 4 s of one desktop core, and some 25 s of a slow phone.
pub(crate) const SIGNUP_LOAD_MAX_BITS: u8 = 11;
/// Extra bits per earlier signup from the same endpoint today.
pub(crate) const REPEAT_SIGNUP_BITS: u8 = 4;
/// Signups one transport endpoint may make in one UTC day.
pub(crate) const SIGNUPS_PER_ENDPOINT_PER_DAY: u32 = 2;
/// The most bits a signup ever asks in total, however its parts add up, so
/// a phone still finishes in reasonable time.
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
pub(crate) const SIGNUP_MAX_BITS: u8 = 14;
/// Public stranger requests one sender (endpoint) may send per hour,
/// store-wide; invitation requests have their own budget of the same size.
pub(crate) const SENDER_REQUESTS_PER_HOUR: u32 = 200;
/// Free requests per hour for a sender not yet active on two days.
pub(crate) const FRESH_FREE_PER_HOUR: u32 = 5;
/// Free requests per hour gained per day of a sender's age.
pub(crate) const FREE_PER_DAY_OF_AGE: u32 = 10;
/// The most free requests per hour an old sender earns.
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
pub(crate) const MAX_FREE_PER_HOUR: u32 = 100;
/// Senders younger than this many days also pay a target's load.
pub(crate) const YOUNG_SENDER_DAYS: u64 = 3;
/// Admitted public requests to one target per hour before young senders pay.
pub(crate) const TARGET_FREE_PER_HOUR: u32 = 32;
/// The most bits a target's load asks of a young sender.
///
/// bound: stranger -- proof-of-work or rate defence against floods; nothing is stored.
pub(crate) const TARGET_LOAD_MAX_BITS: u8 = 16;
/// Days a first activity marker waits for a second active day.
pub(crate) const SEEN_DAYS: u64 = 7;
/// Days a sender's age row outlives its last admitted request.
pub(crate) const SENDER_AGE_RETENTION_DAYS: u64 = 30;

/// Store-wide signups of one hour (`SIGNUP_COUNTS`, empty subject).
const STORE_HOUR: u8 = 0xa1;
/// One endpoint's signups of one day (`SIGNUP_COUNTS`, endpoint subject).
const ENDPOINT_DAY: u8 = 0xa2;
/// Store-wide signups of one five-minute window (`SIGNUP_COUNTS`, empty
/// subject), for the signup-wave term.
const STORE_WINDOW: u8 = 0xa4;
/// Fresh enrollments of one day, awaiting activation (`SIGNUP_COUNTS`,
/// allocation subject), read by `orphans.rs`.
pub(crate) const ENROLLED_DAY: u8 = 0xa3;
/// One sender's public stranger requests of one hour (`RATES`).
const SENDER_HOUR: u8 = 0xb1;
/// One target's admitted public requests of one hour (`RATES`).
const TARGET_HOUR: u8 = 0xb2;
/// One sender's requests to one target of one hour (`RATES`).
const PAIR_HOUR: u8 = 0xb3;
/// One aged sender's first and last active day (`RATES`, keyed
/// `tag || endpoint`, row bucket = first day, count = last day).
pub(crate) const SENDER_AGE: u8 = 0xb4;
/// One sender's invitation requests of one hour (`RATES`).
const INVITE_HOUR: u8 = 0xb5;
/// A not-yet-aged sender's active day (`RATES`, `tag || day || endpoint`).
const SEEN_DAY: u8 = 0xb6;
/// The last-day index of aged senders (`RATES`, `tag || day || endpoint`).
const AGE_INDEX: u8 = 0xb7;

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

/// The bucket a sweep sees: a malformed counter key reads as the oldest
/// bucket, so the sweep removes it (a counter is disposable) instead of
/// failing every cleanup turn on it (SRV-07).
pub(crate) fn sweep_bucket(key: &[u8]) -> u64 {
    key_bucket(key).unwrap_or(0)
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

/// The least a signup to a PUBLIC mailbox costs in the reference profile
/// (decision 2026-11-29: signup work always, never zero): about half a
/// second of one desktop core, a few seconds on a phone.
pub(crate) const SIGNUP_MIN_BITS: u8 = 8;
const _: () = assert!(SIGNUP_MIN_BITS > 0, "public signup work is never zero");

/// The signup bits a public mailbox's fill asks: none of its own below half full, then up to
/// what a slow phone still solves, and more only for the last tenth. Filling the store must not
/// close it to newcomers: past the pressure line each holds little (`fair.rs`).
pub(crate) const fn fill_bits(percent: u64) -> u8 {
    match percent {
        0..50 => 0,
        50..70 => 10,
        70..90 => SIGNUP_LOAD_MAX_BITS,
        _ => SIGNUP_MAX_BITS,
    }
}

/// One signup-wave window.
pub(crate) const WINDOW_MS: u64 = 5 * 60_000;
/// Windows the wave term looks back over (the current one first).
const WAVE_WINDOWS: u64 = 6;
/// Windows after those that make the normal-rate baseline (one hour).
const BASELINE_WINDOWS: u64 = 12;
/// The least baseline: a quiet store's first signups, or the visitors one post brings, are
/// no wave.
const BASELINE_FLOOR: u64 = 200;
/// The most bits a signup wave adds.
///
/// bound: object -- a value range of one field, not a count.
const WAVE_MAX_BITS: u8 = 12;

/// The signup-wave term (decision 2026-11-29): a window with at least
/// twice the baseline rate adds 2 bits, and 2 more per further doubling, up
/// to [`WAVE_MAX_BITS`]. The term decays by one bit per window after the
/// wave, so it falls back slowly instead of snapping off.
pub(crate) fn wave_bits(tx: &impl ReadTables, now: u64) -> Result<u8> {
    let window = now / WINDOW_MS;
    let at = |back: u64| -> Result<u64> {
        Ok(u64::from(count(
            tx,
            schema::SIGNUP_COUNTS,
            &counter_key(STORE_WINDOW, window.saturating_sub(back), &[]),
        )?))
    };
    let mut baseline = 0;
    for back in WAVE_WINDOWS..WAVE_WINDOWS + BASELINE_WINDOWS {
        baseline += at(back)?;
    }
    let baseline = (baseline / BASELINE_WINDOWS).max(BASELINE_FLOOR);
    let mut bits = 0;
    for back in 0..WAVE_WINDOWS.min(window + 1) {
        let ratio = at(back)? / baseline;
        if ratio >= 2 {
            let step = u8::try_from(ratio.ilog2().saturating_mul(2))
                .unwrap_or(u8::MAX)
                .min(WAVE_MAX_BITS);
            bits = bits.max(step.saturating_sub(u8::try_from(back).unwrap_or(u8::MAX)));
        }
    }
    Ok(bits)
}

/// The counter key of one signup-wave window, for tests.
#[cfg(test)]
pub(crate) fn wave_key(window: u64) -> Vec<u8> {
    counter_key(STORE_WINDOW, window, &[])
}

/// How full a public mailbox is: its fullest budget, in percent. A private
/// mailbox has no public defences and passes None.
#[derive(Clone, Copy)]
pub(crate) struct Fill {
    pub(crate) percent: u64,
    /// The configured least signup work ([`SIGNUP_MIN_BITS`] by default).
    pub(crate) min_bits: u8,
}

/// The floor for a signup from `endpoint` now. A public mailbox asks at least
/// [`SIGNUP_MIN_BITS`], more as this hour's signups and the store's fill
/// rise; a private one (only allowlisted owners) asks nothing.
pub(crate) fn signup(
    tx: &impl ReadTables,
    endpoint: &[u8; 32],
    now: u64,
    public: Option<Fill>,
) -> Result<u8> {
    let Some(fill) = public else {
        return Ok(0);
    };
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
    // Load, repeats and a signup wave stay within what a phone finishes
    // (MBX-13: a burst of signups must never lock newcomers out); only the
    // fill floor may go past it, so the last room costs a Sybil the most, up
    // to the published ceiling.
    Ok(load_bits(store, SIGNUP_LOAD_PER_HOUR, SIGNUP_LOAD_MAX_BITS)
        .max(fill.min_bits)
        .saturating_add(wave_bits(tx, now)?)
        // What everyone together causes, a slow phone still solves; only a source's own
        // repeats and the fill ask more.
        .min(SIGNUP_LOAD_MAX_BITS.max(fill.min_bits))
        .saturating_add(repeat_bits)
        .min(SIGNUP_MAX_BITS)
        .max(fill_bits(fill.percent))
        .min(MAX_BITS))
}

/// The counter rows one admitted signup from `endpoint` writes. Only the
/// endpoint's own day is a hard limit, and only on a public mailbox;
/// `enrollment` also records the fresh allocation for the never-activated
/// reclaim (`orphans.rs`).
pub(crate) fn signup_counts(
    tx: &impl ReadTables,
    endpoint: &[u8; 32],
    allocation: AllocationId,
    enrollment: bool,
    now: u64,
    public: bool,
) -> Result<Vec<(Vec<u8>, ControlCounter)>> {
    let (hour, day) = (now / HOUR_MS, now / DAY_MS);
    let mut rows = vec![
        increment(
            tx,
            schema::SIGNUP_COUNTS,
            counter_key(ENDPOINT_DAY, day, &[endpoint]),
            day,
            public.then_some(SIGNUPS_PER_ENDPOINT_PER_DAY),
        )?,
        increment(
            tx,
            schema::SIGNUP_COUNTS,
            counter_key(STORE_HOUR, hour, &[]),
            hour,
            None,
        )?,
        increment(
            tx,
            schema::SIGNUP_COUNTS,
            counter_key(STORE_WINDOW, now / WINDOW_MS, &[]),
            now / WINDOW_MS,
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
    /// Public (work) requests pay work and count in the sender's public
    /// budget; invitation requests carry the target's own token, pay no work
    /// and count in a separate invitation budget.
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
    fn hour_key(&self, hour: u64) -> Vec<u8> {
        counter_key(
            if self.public {
                SENDER_HOUR
            } else {
                INVITE_HOUR
            },
            hour,
            &[self.requester],
        )
    }
}

fn age_key(sender: &[u8; 32]) -> Vec<u8> {
    [&[SENDER_AGE][..], sender].concat()
}

/// A sender's age in whole days: 0 until it has been active on two days.
pub(crate) fn sender_age(tx: &impl ReadTables, sender: &[u8; 32], now: u64) -> Result<u64> {
    let today = now / DAY_MS;
    Ok(
        tables::get::<ControlCounter>(tx, schema::RATES, &age_key(sender))?
            .map_or(0, |row| today.saturating_sub(row.bucket)),
    )
}

/// A sender's free requests per hour: small when new, growing with age.
fn free_share(age: u64) -> u32 {
    let earned = u32::try_from(age)
        .unwrap_or(u32::MAX)
        .saturating_mul(FREE_PER_DAY_OF_AGE);
    FRESH_FREE_PER_HOUR
        .saturating_add(earned)
        .min(MAX_FREE_PER_HOUR)
}

/// None within `free`, then 8 bits and two more per doubling, up to `max`.
fn rising_bits(count: u32, free: u32, max: u8) -> u8 {
    let free = free.max(1);
    if count < free {
        return 0;
    }
    let bits = 8_u32.saturating_add((count / free).ilog2().saturating_mul(2));
    u8::try_from(bits).unwrap_or(u8::MAX).min(max)
}

/// The bits a sender with `sent` requests this hour and a free share of
/// `free` pays: none within the share, then 8 bits and two more per
/// doubling, up to the wire ceiling.
pub(crate) fn sender_bits(sent: u32, free: u32) -> u8 {
    rising_bits(sent, free, MAX_BITS)
}

/// The floor for a public request from `sender` to `target` now: the
/// sender's own volume past its free share, and for a young sender also the
/// target's admitted requests this hour, so a flood of fresh endpoints pays
/// for filling a popular target's pool while established senders do not.
pub(crate) fn request(
    tx: &impl ReadTables,
    target: AllocationId,
    sender: &[u8; 32],
    now: u64,
) -> Result<u8> {
    let hour = now / HOUR_MS;
    let age = sender_age(tx, sender, now)?;
    let sent = count(
        tx,
        schema::RATES,
        &counter_key(SENDER_HOUR, hour, &[sender]),
    )?;
    let own = sender_bits(sent, free_share(age));
    if age >= YOUNG_SENDER_DAYS {
        return Ok(own);
    }
    let drawn = count(
        tx,
        schema::RATES,
        &counter_key(TARGET_HOUR, hour, &[target.as_bytes()]),
    )?;
    Ok(own.max(rising_bits(
        drawn,
        TARGET_FREE_PER_HOUR,
        TARGET_LOAD_MAX_BITS,
    )))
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
            && count(tx, schema::RATES, &stranger.hour_key(hour))? < SENDER_REQUESTS_PER_HOUR,
    )
}

/// Counts one admitted request of `stranger`; `RetryLater` past its budgets.
pub(crate) fn take_request(tx: &WriteTransaction, stranger: Stranger<'_>, now: u64) -> Result<()> {
    let hour = now / HOUR_MS;
    let mut rows = vec![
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
            stranger.hour_key(hour),
            hour,
            Some(SENDER_REQUESTS_PER_HOUR),
        )?,
    ];
    if stranger.public {
        rows.push(increment(
            tx,
            schema::RATES,
            counter_key(TARGET_HOUR, hour, &[stranger.target.as_bytes()]),
            hour,
            None,
        )?);
    }
    for (key, row) in rows {
        tables::put(tx, schema::RATES, &key, &row)?;
    }
    note_seen(tx, stranger.requester, now / DAY_MS)
}

fn marker(bucket: u64) -> ControlCounter {
    ControlCounter {
        bucket,
        count: 0,
        ext: Default::default(),
    }
}

/// Records an admitted sender's activity today. A sender earns an age row
/// only on its second active day within [`SEEN_DAYS`]: one-shot endpoints
/// leave a single day-keyed marker that the hourly sweep drops after a week.
/// The age row is indexed by its last day, so expiry is a front scan.
fn note_seen(tx: &WriteTransaction, sender: &[u8; 32], today: u64) -> Result<()> {
    let key = age_key(sender);
    let last = u32::try_from(today).map_err(|_| StoreError::Clock)?;
    if let Some(mut row) = tables::get::<ControlCounter>(tx, schema::RATES, &key)? {
        if row.count == last {
            return Ok(());
        }
        tables::delete(
            tx,
            schema::RATES,
            &counter_key(AGE_INDEX, u64::from(row.count), &[sender]),
        )?;
        row.count = last;
        tables::put(tx, schema::RATES, &key, &row)?;
        return tables::put(
            tx,
            schema::RATES,
            &counter_key(AGE_INDEX, today, &[sender]),
            &marker(today),
        );
    }
    for day in today.saturating_sub(SEEN_DAYS)..today {
        if tables::raw_get(tx, schema::RATES, &counter_key(SEEN_DAY, day, &[sender]))?.is_some() {
            tables::put(
                tx,
                schema::RATES,
                &key,
                &ControlCounter {
                    bucket: day,
                    count: last,
                    ext: Default::default(),
                },
            )?;
            return tables::put(
                tx,
                schema::RATES,
                &counter_key(AGE_INDEX, today, &[sender]),
                &marker(today),
            );
        }
    }
    let seen = counter_key(SEEN_DAY, today, &[sender]);
    if tables::raw_get(tx, schema::RATES, &seen)?.is_none() {
        tables::put(tx, schema::RATES, &seen, &marker(today))?;
    }
    Ok(())
}

/// Drops at most `budget` senders unseen for [`SENDER_AGE_RETENTION_DAYS`],
/// in a front scan of the last-day index.
pub(crate) fn sweep_ages(tx: &WriteTransaction, now: u64, budget: usize) -> Result<(usize, bool)> {
    let cutoff = (now / DAY_MS).saturating_sub(SENDER_AGE_RETENTION_DAYS);
    let rows = tables::scan_prefix(tx, schema::RATES, &[AGE_INDEX], None, budget + 1, 64 * 1024)?;
    let mut removed = 0;
    for (key, _) in rows {
        let last = sweep_bucket(&key);
        if last >= cutoff {
            return Ok((removed, false));
        }
        if removed == budget {
            return Ok((removed, true));
        }
        // A malformed index key names no sender: it alone goes.
        if let Some(sender) = key
            .get(9..)
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        {
            let row_key = age_key(&sender);
            if tables::get::<ControlCounter>(tx, schema::RATES, &row_key)
                .ok()
                .flatten()
                .is_some_and(|row| u64::from(row.count) == last)
            {
                tables::delete(tx, schema::RATES, &row_key)?;
            }
        }
        tables::delete(tx, schema::RATES, &key)?;
        removed += 1;
    }
    Ok((removed, false))
}

/// The age index tag and the first last-day that is kept.
pub(crate) fn age_tags(now: u64) -> [(u8, u64); 1] {
    [(
        AGE_INDEX,
        (now / DAY_MS).saturating_sub(SENDER_AGE_RETENTION_DAYS),
    )]
}

/// The target allocation of the request entry `entry_id`, if any.
pub(crate) fn entry_target(
    tx: &impl ReadTables,
    entry_id: [u8; 16],
) -> Result<Option<AllocationId>> {
    tables::raw_get(tx, schema::REQUEST_INDEX, &entry_id)?
        .map(|owner| {
            owner
                .as_slice()
                .try_into()
                .map(AllocationId::from_bytes)
                .map_err(|_| StoreError::Integrity)
        })
        .transpose()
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
    match entry_target(tx, entry_id)? {
        Some(target) => request(tx, target, requester, now),
        None => Ok(0),
    }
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
            if sweep_bucket(&key) >= current {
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
pub(crate) fn signup_tags(now: u64) -> [(u8, u64); 3] {
    [
        (STORE_HOUR, now / HOUR_MS),
        (ENDPOINT_DAY, now / DAY_MS),
        (
            STORE_WINDOW,
            (now / WINDOW_MS).saturating_sub(WAVE_WINDOWS + BASELINE_WINDOWS),
        ),
    ]
}

/// The stranger counter tags and their current buckets.
pub(crate) fn request_tags(now: u64) -> [(u8, u64); 5] {
    let hour = now / HOUR_MS;
    [
        (SENDER_HOUR, hour),
        (TARGET_HOUR, hour),
        (PAIR_HOUR, hour),
        (INVITE_HOUR, hour),
        (SEEN_DAY, (now / DAY_MS).saturating_sub(SEEN_DAYS)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signup_work_rises_steeply_as_the_store_fills() {
        assert_eq!(fill_bits(0), 0);
        assert_eq!(fill_bits(49), 0);
        assert_eq!(fill_bits(50), 10);
        assert_eq!(fill_bits(70), SIGNUP_LOAD_MAX_BITS);
        assert_eq!(fill_bits(89), SIGNUP_LOAD_MAX_BITS);
        assert_eq!(fill_bits(90), SIGNUP_MAX_BITS);
        assert_eq!(fill_bits(u64::MAX), SIGNUP_MAX_BITS);
    }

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
