//! P7 5.1-5.3: one ciphertext fetched from several holders as spans.
//!
//! A **span** is one GET under one permit: missing data in file order, at most
//! [`SWARM_SPAN_MAX_BYTES`] and 64 intervals, chunk-group aligned. The first
//! span is 1 MiB; after a delivered span the holder's next span is its measured
//! payload rate times [`SWARM_SPAN_SECONDS`], rounded down to a power of two
//! between 1 and 16 MiB. A file of at most 1 MiB is one span.
//!
//! The scheduler is continuous, not round based: whenever a holder has a free
//! slot and data is missing that is not in flight, the next span in file order
//! goes to it. A holder starts with one slot under 4 MiB, else two; two spans
//! delivered at 1 MiB/s or more raise it to four, under 256 KiB/s lower it to
//! one, a relayed path holds it at two, and a cut stream lowers it by one
//! (never below one). Two on a relay are not for more of the relay: the
//! provider paces all its relayed serving together. They are staggered: a
//! relayed holder's next span starts only once each of its running spans is
//! half delivered, so one span streams while the other's permit and GET make
//! their round trips, and the relay is not idle between spans. Two spans
//! started together would share the relay, end together and wait out those
//! round trips together; with one slot, or two in step, a 300 ms round trip
//! cost the fake relay a sixth of a download.
//! At most [`SWARM_PARALLEL_HOLDERS`] holders are active and [`SWARM_MAX_GETS`]
//! GETs run at once; when an active holder is dropped, the next holder that has
//! not been asked takes its place, as the old engine did.
//!
//! A delivered span updates the holder's rate, span size and slots. A failed
//! span frees its remainder for another holder and drops the holder, except a
//! busy answer and a cut stream, which only lower its slots. A cut stream drops
//! the holder at the third in a row; a busy answer never does. The busy holder
//! rests with jitter, longer each time ([`HolderRests`]), for every download of
//! this device that asks it, and gives its active place to the next holder
//! meanwhile. A delivered span clears both counts. A fetch that hears nothing
//! but busy for its patience ([`SwarmSource::busy_patience`]) ends as exhausted,
//! so its caller may reach another holder or try again later. An idle fast holder steals a span from a
//! slow one when the span's measured rate has stayed under a floor for
//! [`SWARM_STEAL_MIN_SLOW`] and its estimated remainder is over 3 s and over
//! three times what the fast holder needs; an idle holder with no measured
//! rate yet may steal a span whose measured rate is under the floor, since a
//! single-span file gives it no span of its own to measure. That thief must be
//! a different holder, and a holder whose own span was stolen does not steal
//! in this fetch, so one slow span is moved at most once. The stolen GET is
//! cancelled and its remainder planned again, so no byte is fetched twice.
//!
//! The only progress deadline is the store's own 30 s no-progress timeout on
//! one GET. Three plans in a row that find nothing to hand out end the fetch as
//! exhausted. The engine knows holders and spans only through [`SwarmSource`],
//! so it runs on the test clock without a network.

use std::{
    collections::BTreeMap,
    future::Future,
    ops::Range,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tokio::{task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

/// The first span, and the smallest later one: 1 MiB.
pub(crate) const SWARM_SPAN_MIN_BYTES: u64 = 1024 * 1024;
/// The largest span: 16 MiB.
pub(crate) const SWARM_SPAN_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// A file under this many bytes gets one GET per holder; above it, two.
pub(crate) const SWARM_MANY_GETS_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// The seconds of measured rate one span aims to carry.
pub(crate) const SWARM_SPAN_SECONDS: u64 = 4;
/// The most holders active at once. A dropped holder makes room for the next
/// holder that has not been asked.
pub(crate) const SWARM_PARALLEL_HOLDERS: usize = 4;
/// The most GETs one fetch runs at once (4 holders x 4 slots).
pub(crate) const SWARM_MAX_GETS: usize = 16;
/// The shortest rest of a busy holder, and how long one waiting on this device's
/// own connection pool rests before it is asked again.
pub(crate) const SWARM_BUSY_PAUSE: Duration = Duration::from_secs(2);
/// A busy holder's rest doubles with each busy answer in a row up to this, before
/// its jitter.
const SWARM_BUSY_PAUSE_MAX: Duration = Duration::from_secs(8);
/// How long after its rest a busy holder's count is kept when nothing asks it.
const SWARM_BUSY_FORGET: Duration = Duration::from_secs(60);
/// How long a fetch goes on while every holder it has left answers busy.
pub(crate) const SWARM_BUSY_PATIENCE: Duration = Duration::from_secs(30);
/// The cut streams in a row that drop a holder.
const SWARM_CUT_STREAMS: u8 = 3;
/// The rate at which a holder's slots are raised to four.
const SWARM_FAST_RATE_BYTES_PER_SECOND: u64 = 1024 * 1024;
/// The total rate under which a holder's slots are lowered to one.
const SWARM_SLOW_RATE_BYTES_PER_SECOND: u64 = 256 * 1024;
/// A relayed holder's slots: one span streaming while the next one's permit
/// and request make their round trips (see the module doc).
const SWARM_RELAYED_SLOTS: usize = 2;
/// A span is only stolen when its estimated remainder is over this.
const SWARM_STEAL_MIN_REMAINING: Duration = Duration::from_secs(3);
/// ... and over this many times what the idle holder would need.
const SWARM_STEAL_RATIO: u32 = 3;
/// A span measured under this rate is slow whatever the other holders do.
const SWARM_STEAL_FLOOR_BYTES_PER_SECOND: u64 = 32 * 1024;
/// A span must have delivered under the floor for this long before it is
/// stolen, so a healthy slow start is not cut short.
const SWARM_STEAL_MIN_SLOW: Duration = Duration::from_secs(5);
/// How long a holder rests after its span was stolen, so the span goes to
/// the faster holder instead of straight back to it.
const SWARM_STOLEN_PAUSE: Duration = Duration::from_secs(2);
/// Plans in a row that find nothing to hand out end the fetch.
const SWARM_NO_PROGRESS_PLANS: u8 = 3;
/// How often the scheduler looks for a steal.
const SWARM_STEAL_CHECK: Duration = Duration::from_secs(1);
/// How long a plan that found nothing waits before asking the store again.
const SWARM_PLAN_RETRY: Duration = Duration::from_secs(1);

pub(crate) type SwarmFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One span handed to a holder, with the exact bytes it covers.
pub(crate) struct PlannedSpan<Span> {
    pub span: Span,
    pub ranges: Vec<Range<u64>>,
    pub bytes: u64,
}

/// What a fresh plan found.
pub(crate) enum SwarmPlan<Done, Span> {
    /// The ciphertext is whole and verified.
    Whole(Done),
    /// The next span, or nothing while every missing byte is in flight.
    Missing(Option<PlannedSpan<Span>>),
}

/// What one delivered span took on the wire.
pub(crate) struct SpanDelivered {
    /// The payload bytes the span carried.
    pub bytes: u64,
    /// The GET's own time, from its request to its last verified byte; the
    /// permit and the dial are not part of it.
    pub took: Duration,
    /// Whether the holder's selected path was a relay.
    pub relayed: bool,
}

/// The holders that answered busy, and until when each rests. Shared by every
/// download that may ask them, so one busy answer keeps all of them away and none
/// counts it again.
pub(crate) struct HolderRests<K>(Mutex<BTreeMap<K, HolderRest>>);

struct HolderRest {
    /// The busy answers in a row, each after the rest of the one before.
    answers: u32,
    until: Instant,
}

impl<K> Default for HolderRests<K> {
    fn default() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }
}

impl<K: Ord + Copy> HolderRests<K> {
    fn rests(&self) -> std::sync::MutexGuard<'_, BTreeMap<K, HolderRest>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Until when `holder` rests, `None` once it may be asked.
    pub(crate) fn until(&self, holder: K, now: Instant) -> Option<Instant> {
        self.rests()
            .get(&holder)
            .map(|rest| rest.until)
            .filter(|until| *until > now)
    }

    /// `holder` answered busy: it rests from `now`, its jitter drawn from `draw`.
    /// An answer to a request sent before the current rest began changes nothing.
    pub(crate) fn note_busy(&self, holder: K, now: Instant, draw: u64) {
        let mut rests = self.rests();
        rests.retain(|_, rest| rest.until + SWARM_BUSY_FORGET > now);
        let answers = match rests.get(&holder) {
            Some(rest) if rest.until > now => return,
            Some(rest) => rest.answers.saturating_add(1),
            None => 1,
        };
        let until = now + busy_rest(answers, draw);
        rests.insert(holder, HolderRest { answers, until });
    }

    /// `holder` delivered: it has room again, and its count starts over.
    pub(crate) fn note_served(&self, holder: K) {
        self.rests().remove(&holder);
    }
}

/// The rest after the `answers`th busy answer in a row: [`SWARM_BUSY_PAUSE`]
/// doubled for each one before, up to [`SWARM_BUSY_PAUSE_MAX`], and up to half of
/// it again by `draw`, so the devices one holder refused together do not return
/// together.
fn busy_rest(answers: u32, draw: u64) -> Duration {
    let base = SWARM_BUSY_PAUSE
        .saturating_mul(2_u32.saturating_pow(answers.saturating_sub(1)))
        .min(SWARM_BUSY_PAUSE_MAX);
    base + base / 2 * u32::try_from(draw % 1_000).unwrap_or(0) / 1_000
}

/// Where [`fetch_from_holders`] plans and fetches.
pub(crate) trait SwarmSource: Send + Sync + 'static {
    type Holder: Copy + Send + 'static;
    type Span: Send + 'static;
    type Done;
    /// Why a holder could not deliver a span.
    type Failure: Send + 'static;
    type Error;

    /// The whole ciphertext's size.
    fn file_bytes(&self) -> u64;

    /// The next span of at most `max_bytes`, skipping `in_flight`, or the
    /// whole ciphertext.
    #[expect(
        clippy::type_complexity,
        reason = "The plan keeps the provider's distinct completion, span and error types."
    )]
    fn plan<'a>(
        &'a self,
        max_bytes: u64,
        in_flight: &'a [Range<u64>],
    ) -> SwarmFuture<'a, Result<SwarmPlan<Self::Done, Self::Span>, Self::Error>>;

    /// Fetches one planned span from `holder`.
    fn fetch(
        self: Arc<Self>,
        holder: Self::Holder,
        span: PlannedSpan<Self::Span>,
        progress: Arc<SpanProgress>,
    ) -> SwarmFuture<'static, Result<SpanDelivered, Self::Failure>>;

    /// Whether `failure` is a busy answer: the holder has the file but cannot
    /// serve it now, so it is asked again later instead of dropped.
    fn busy(failure: &Self::Failure) -> bool;

    /// Until when `holder` rests after a busy answer to any download of this
    /// device ([`HolderRests::until`]).
    fn resting_until(&self, holder: Self::Holder, now: Instant) -> Option<Instant>;

    /// `holder` answered busy ([`HolderRests::note_busy`]).
    fn note_busy(&self, holder: Self::Holder, now: Instant);

    /// `holder` delivered a span ([`HolderRests::note_served`]).
    fn note_served(&self, holder: Self::Holder);

    /// How long the fetch goes on while every holder left answers busy.
    fn busy_patience(&self) -> Duration {
        SWARM_BUSY_PATIENCE
    }

    /// Whether `failure` is this device's own connection pool being full. The
    /// holder is fine, so it waits for a local slot without spending either
    /// its busy or its cut-stream answers.
    fn waits_for_local_slot(_failure: &Self::Failure) -> bool {
        false
    }

    /// Whether `failure` was the stream breaking, which lowers the holder's slots
    /// and drops it only when it repeats.
    fn cut(failure: &Self::Failure) -> bool;

    /// Whether `failure` was a GET that stopped making progress.
    fn stalled(_failure: &Self::Failure) -> bool {
        false
    }

    /// One attempt ended without delivering and is planned again (P7
    /// measurement).
    fn note_retry(&self) {}

    /// One attempt stopped making progress (P7 measurement).
    fn note_stall(&self) {}

    /// `holder` was asked for a span. A holder that never got an attempt is
    /// not marked asked.
    fn note_asked(&self, _holder: Self::Holder) {}
}

/// Why one holder was dropped from a fetch.
#[derive(Debug)]
pub(crate) enum SwarmFailure<F> {
    Source(F),
}

/// How a fetch ended.
pub(crate) enum SwarmOutcome<Done, Holder, F> {
    /// The ciphertext is whole; `served_by` is the first holder that
    /// delivered a span, `None` when nothing had to be fetched.
    Whole {
        done: Done,
        served_by: Option<Holder>,
    },
    /// Every holder was dropped, each for the failure listed, in order, or those
    /// left only answered busy, the last such answer listed last.
    Exhausted(Vec<SwarmFailure<F>>),
}

struct HolderState<H> {
    holder: H,
    /// Whether this holder holds one of the [`SWARM_PARALLEL_HOLDERS`]
    /// active places. A resting busy holder gives its place up.
    started: bool,
    slots: usize,
    active: usize,
    rate_bytes_per_second: Option<u64>,
    span_bytes: u64,
    /// The cut streams since the last delivered span.
    cut_streams: u8,
    /// The spans delivered since the last busy answer or cut stream.
    delivered_spans: u32,
    relayed: bool,
    dropped: bool,
    /// Until when the holder rests after a busy answer ([`HolderRests`]).
    busy_until: Option<Instant>,
    rest_until: Option<Instant>,
    /// Whether a span was stolen from this holder in this fetch. Such a
    /// holder does not steal another span while it has no measured rate.
    span_stolen: bool,
}

impl<H> HolderState<H> {
    fn new(holder: H, slots: usize, span_bytes: u64) -> Self {
        Self {
            holder,
            started: false,
            slots,
            active: 0,
            rate_bytes_per_second: None,
            span_bytes,
            cut_streams: 0,
            delivered_spans: 0,
            relayed: false,
            dropped: false,
            busy_until: None,
            rest_until: None,
            span_stolen: false,
        }
    }

    fn has_a_free_slot(&self, now: Instant) -> bool {
        self.started
            && !self.dropped
            && self.active < self.slots
            && self.rest_until.is_none_or(|until| until <= now)
            && self.busy_until.is_none_or(|until| until <= now)
    }

    /// The holder had no room for a span, or cut one: it gets one fewer at once,
    /// and its slots rise again only after further deliveries.
    fn lower_slots(&mut self) {
        self.slots = self.slots.saturating_sub(1).max(1);
        self.delivered_spans = 0;
    }

    /// The next span size: the measured payload rate times
    /// [`SWARM_SPAN_SECONDS`], rounded down to a power of two, bounded.
    fn note_delivery(&mut self, delivered: &SpanDelivered) {
        let nanos = delivered.took.as_nanos().max(1);
        let rate = u64::try_from(u128::from(delivered.bytes).saturating_mul(1_000_000_000) / nanos)
            .unwrap_or(u64::MAX)
            .max(1);
        self.rate_bytes_per_second = Some(rate);
        self.span_bytes = span_for_rate(rate);
        self.cut_streams = 0;
        self.delivered_spans = self.delivered_spans.saturating_add(1);
        if delivered.relayed {
            self.relayed = true;
        }
        if self.relayed {
            self.slots = SWARM_RELAYED_SLOTS;
        } else if rate < SWARM_SLOW_RATE_BYTES_PER_SECOND {
            self.slots = 1;
        } else if self.delivered_spans >= 2 && rate >= SWARM_FAST_RATE_BYTES_PER_SECOND {
            self.slots = 4;
        }
    }
}

/// Takes the active places of the resting busy holders and gives every free one
/// to the next holder in order that is neither dropped nor resting. At most
/// [`SWARM_PARALLEL_HOLDERS`] holders hold a place at once.
fn fill_places<H>(states: &mut [HolderState<H>]) {
    for state in states.iter_mut() {
        if state.busy_until.is_some() {
            state.started = false;
        }
    }
    let held = states
        .iter()
        .filter(|state| state.started && !state.dropped)
        .count();
    for state in states
        .iter_mut()
        .filter(|state| !state.started && !state.dropped && state.busy_until.is_none())
        .take(SWARM_PARALLEL_HOLDERS.saturating_sub(held))
    {
        state.started = true;
    }
}

fn span_for_rate(rate_bytes_per_second: u64) -> u64 {
    let target = rate_bytes_per_second.saturating_mul(SWARM_SPAN_SECONDS);
    let power = if target == 0 {
        0
    } else {
        1_u64 << (63 - target.leading_zeros())
    };
    power.clamp(SWARM_SPAN_MIN_BYTES, SWARM_SPAN_MAX_BYTES)
}

fn duration_for(bytes: u64, rate_bytes_per_second: u64) -> Duration {
    let rate = rate_bytes_per_second.max(1);
    let nanos = u128::from(bytes).saturating_mul(1_000_000_000) / u128::from(rate);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// One running GET's verified-byte progress: `bytes` of its span are stored,
/// measured from the first one that arrived.
pub(crate) struct SpanProgress {
    bytes: AtomicU64,
    first_byte: Mutex<Option<Instant>>,
}

impl SpanProgress {
    fn new() -> Self {
        Self {
            bytes: AtomicU64::new(0),
            first_byte: Mutex::new(None),
        }
    }

    /// Records that `bytes` of the span are stored now.
    pub(crate) fn delivered(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let mut first = self
            .first_byte
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if first.is_none() {
            *first = Some(Instant::now());
        }
        self.bytes.store(bytes, Ordering::Relaxed);
    }

    /// The span's bytes stored so far.
    fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    /// Bytes per second since the first stored byte; `None` before any.
    fn rate(&self, now: Instant) -> Option<u64> {
        let first = (*self
            .first_byte
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))?;
        let elapsed = now.saturating_duration_since(first);
        let nanos = elapsed.as_nanos().max(1);
        Some(
            u64::try_from(u128::from(self.bytes()).saturating_mul(1_000_000_000) / nanos)
                .unwrap_or(u64::MAX),
        )
    }

    /// How long the span has been delivering bytes.
    fn slow_for(&self, now: Instant) -> Option<Duration> {
        let first = (*self
            .first_byte
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))?;
        Some(now.saturating_duration_since(first))
    }
}

#[derive(Clone)]
struct Attempt<H> {
    holder_index: usize,
    holder: H,
    bytes: u64,
    ranges: Vec<Range<u64>>,
    progress: Arc<SpanProgress>,
    cancel: CancellationToken,
    cancelled: bool,
}

enum AttemptResult<F> {
    Delivered(SpanDelivered),
    Failed(F),
    Cancelled,
}

struct AttemptOutcome<H, F> {
    id: u64,
    attempt: Attempt<H>,
    result: AttemptResult<F>,
}

/// Bytes still outstanding in the running GETs: each attempt's planned bytes
/// minus the verified bytes its progress has already stored. The `in_flight`
/// ranges keep the whole planned span until the GET ends, so they overstate
/// what has not arrived yet.
#[cfg(feature = "swarm-hooks")]
fn outstanding_bytes<H>(attempts: &BTreeMap<u64, Attempt<H>>) -> u64 {
    attempts
        .values()
        .map(|attempt| attempt.bytes.saturating_sub(attempt.progress.bytes()))
        .sum()
}

/// Fetches from `holders`, best first (see the module doc).
pub(crate) async fn fetch_from_holders<S: SwarmSource>(
    source: Arc<S>,
    holders: Vec<S::Holder>,
) -> Result<SwarmOutcome<S::Done, S::Holder, S::Failure>, S::Error> {
    #[cfg(feature = "swarm-hooks")]
    let traced_from = Instant::now();
    let file_bytes = source.file_bytes();
    let first_span = SWARM_SPAN_MIN_BYTES.min(file_bytes.max(1));
    let initial_slots = if file_bytes < SWARM_MANY_GETS_FILE_BYTES {
        1
    } else {
        2
    };
    let mut states: Vec<HolderState<S::Holder>> = holders
        .into_iter()
        .map(|holder| HolderState::new(holder, initial_slots, first_span))
        .collect();
    let mut running: JoinSet<AttemptOutcome<S::Holder, S::Failure>> = JoinSet::new();
    let mut attempts: BTreeMap<u64, Attempt<S::Holder>> = BTreeMap::new();
    let mut in_flight: Vec<Range<u64>> = Vec::new();
    let mut failures = Vec::new();
    // The last busy answer, and since when nothing but busy answers came.
    let mut last_busy = None;
    let mut busy_since: Option<Instant> = None;
    let mut served_by = None;
    let mut next_attempt = 0_u64;
    let mut empty_plans = 0_u8;
    let mut nothing_to_hand_out = false;
    let mut steal_check =
        tokio::time::interval_at(Instant::now() + SWARM_STEAL_CHECK, SWARM_STEAL_CHECK);
    steal_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let now = Instant::now();
        for state in &mut states {
            state.busy_until = source.resting_until(state.holder, now);
        }
        fill_places(&mut states);
        // Hand out every span a free slot can take.
        let mut whole = None;
        while running.len() < SWARM_MAX_GETS {
            let now = Instant::now();
            let Some(index) = states.iter().enumerate().position(|(index, state)| {
                state.has_a_free_slot(now) && (!state.relayed || staggered(&attempts, index))
            }) else {
                break;
            };
            match source.plan(states[index].span_bytes, &in_flight).await? {
                SwarmPlan::Whole(done) => {
                    whole = Some(done);
                    break;
                }
                SwarmPlan::Missing(None) => {
                    if running.is_empty() {
                        empty_plans = empty_plans.saturating_add(1);
                        if empty_plans >= SWARM_NO_PROGRESS_PLANS {
                            return Ok(SwarmOutcome::Exhausted(failures));
                        }
                    }
                    nothing_to_hand_out = true;
                    break;
                }
                SwarmPlan::Missing(Some(planned)) => {
                    empty_plans = 0;
                    nothing_to_hand_out = false;
                    let id = next_attempt;
                    next_attempt = next_attempt.saturating_add(1);
                    let cancel = CancellationToken::new();
                    let progress = Arc::new(SpanProgress::new());
                    let attempt = Attempt {
                        holder_index: index,
                        holder: states[index].holder,
                        bytes: planned.bytes,
                        ranges: planned.ranges.clone(),
                        progress: Arc::clone(&progress),
                        cancel: cancel.clone(),
                        cancelled: false,
                    };
                    states[index].active += 1;
                    in_flight.extend(planned.ranges.iter().cloned());
                    let task_attempt = attempt.clone();
                    attempts.insert(id, attempt);
                    let source = Arc::clone(&source);
                    source.note_asked(states[index].holder);
                    running.spawn(run_attempt(
                        id,
                        planned,
                        cancel,
                        source,
                        task_attempt,
                        progress,
                    ));
                }
            }
        }
        if let Some(done) = whole {
            running.abort_all();
            return Ok(SwarmOutcome::Whole { done, served_by });
        }
        #[cfg(feature = "swarm-hooks")]
        crate::swarm_hooks::note_swarm_state(
            traced_from.elapsed(),
            running.len(),
            outstanding_bytes(&attempts),
        );
        if running.is_empty() {
            if states.iter().all(|state| state.dropped) {
                return Ok(SwarmOutcome::Exhausted(failures));
            }
            let now = Instant::now();
            let mut wake = states
                .iter()
                .filter(|state| !state.dropped)
                .filter_map(|state| state.rest_until.max(state.busy_until))
                .filter(|until| *until > now)
                .min()
                .unwrap_or(now + SWARM_PLAN_RETRY);
            if states
                .iter()
                .all(|state| state.dropped || state.busy_until.is_some_and(|until| until > now))
            {
                let gives_up = *busy_since.get_or_insert(now) + source.busy_patience();
                if now >= gives_up {
                    failures.extend(last_busy.map(SwarmFailure::Source));
                    return Ok(SwarmOutcome::Exhausted(failures));
                }
                wake = wake.min(gives_up);
            }
            tokio::time::sleep_until(wake).await;
            continue;
        }

        tokio::select! {
            joined = running.join_next() => {
                let Some(Ok(outcome)) = joined else {
                    continue;
                };
                let AttemptOutcome { id, attempt, result } = outcome;
                attempts.remove(&id);
                in_flight.retain(|held| !attempt.ranges.contains(held));
                let state = &mut states[attempt.holder_index];
                state.active = state.active.saturating_sub(1);
                match result {
                    AttemptResult::Delivered(delivered) => {
                        empty_plans = 0;
                        busy_since = None;
                        served_by.get_or_insert(attempt.holder);
                        source.note_served(attempt.holder);
                        state.note_delivery(&delivered);
                    }
                    AttemptResult::Failed(failure) => {
                        source.note_retry();
                        if S::stalled(&failure) {
                            source.note_stall();
                        }
                        if S::waits_for_local_slot(&failure) {
                            state.rest_until = Some(Instant::now() + SWARM_BUSY_PAUSE);
                        } else if S::busy(&failure) {
                            source.note_busy(attempt.holder, Instant::now());
                            state.lower_slots();
                            last_busy = Some(failure);
                        } else if S::cut(&failure) {
                            state.lower_slots();
                            state.cut_streams = state.cut_streams.saturating_add(1);
                            if state.cut_streams >= SWARM_CUT_STREAMS {
                                state.dropped = true;
                                failures.push(SwarmFailure::Source(failure));
                            }
                        } else {
                            state.dropped = true;
                            failures.push(SwarmFailure::Source(failure));
                        }
                    }
                    AttemptResult::Cancelled => {
                        source.note_retry();
                    }
                }
            }
            _ = steal_check.tick() => {
                if nothing_to_hand_out {
                    steal(&mut states, &mut attempts, Instant::now());
                }
            }
        }
    }
}

/// Whether every running span of the holder at `index` is half delivered,
/// so a relayed holder's next span overlaps its last one's second half (see
/// the module doc).
fn staggered<H>(attempts: &BTreeMap<u64, Attempt<H>>, index: usize) -> bool {
    attempts
        .values()
        .filter(|attempt| attempt.holder_index == index && !attempt.cancelled)
        .all(|attempt| attempt.progress.bytes().saturating_mul(2) >= attempt.bytes)
}

async fn run_attempt<S: SwarmSource>(
    id: u64,
    planned: PlannedSpan<S::Span>,
    cancel: CancellationToken,
    source: Arc<S>,
    attempt: Attempt<S::Holder>,
    progress: Arc<SpanProgress>,
) -> AttemptOutcome<S::Holder, S::Failure> {
    let holder = attempt.holder;
    let result = tokio::select! {
        _ = cancel.cancelled() => AttemptResult::Cancelled,
        result = source.fetch(holder, planned, progress) => match result {
            Ok(delivered) => AttemptResult::Delivered(delivered),
            Err(failure) => AttemptResult::Failed(failure),
        },
    };
    AttemptOutcome {
        id,
        attempt,
        result,
    }
}

/// Whether some holder other than `victim` can take a span without a measured
/// rate yet: it has a free slot, no rate, and has not had a span stolen from
/// it in this fetch.
fn unmeasured_thief<H>(states: &[HolderState<H>], now: Instant, victim: usize) -> bool {
    states.iter().enumerate().any(|(index, state)| {
        index != victim
            && state.has_a_free_slot(now)
            && state.rate_bytes_per_second.is_none()
            && !state.span_stolen
    })
}

/// Cancels the slowest running span when an idle fast holder would finish it
/// far sooner. See the module doc.
fn steal<H>(states: &mut [HolderState<H>], attempts: &mut BTreeMap<u64, Attempt<H>>, now: Instant) {
    let fast_rate = states
        .iter()
        .filter(|state| state.has_a_free_slot(now))
        .filter_map(|state| state.rate_bytes_per_second)
        .max();
    let mut rates: Vec<u64> = states
        .iter()
        .filter_map(|state| state.rate_bytes_per_second)
        .collect();
    rates.sort_unstable();
    let median_rate = rates.get(rates.len() / 2).copied();
    let mut best: Option<(u64, Duration, usize)> = None;
    for (id, attempt) in attempts.iter() {
        if attempt.cancelled {
            continue;
        }
        let Some(rate) = attempt.progress.rate(now) else {
            continue;
        };
        let Some(slow_for) = attempt.progress.slow_for(now) else {
            continue;
        };
        if slow_for < SWARM_STEAL_MIN_SLOW {
            continue;
        }
        let below_floor = rate < SWARM_STEAL_FLOOR_BYTES_PER_SECOND;
        let under_floor =
            below_floor || median_rate.is_some_and(|median| rate.saturating_mul(4) < median);
        if !under_floor {
            continue;
        }
        let remaining_bytes = attempt.bytes.saturating_sub(attempt.progress.bytes());
        if remaining_bytes == 0 {
            continue;
        }
        let remaining = duration_for(remaining_bytes, rate);
        let worth_stealing = match fast_rate {
            Some(fast_rate) => {
                remaining > SWARM_STEAL_MIN_REMAINING
                    && remaining
                        > duration_for(remaining_bytes, fast_rate).saturating_mul(SWARM_STEAL_RATIO)
            }
            // Nothing has a measured rate yet: only a span under the floor
            // is clearly worth moving, and another unmeasured holder must be
            // able to take it. A holder that has already lost a span does not
            // take one back, so two slow holders cannot trade it forever.
            None => {
                below_floor
                    && remaining > SWARM_STEAL_MIN_REMAINING
                    && unmeasured_thief(states, now, attempt.holder_index)
            }
        };
        if worth_stealing && best.is_none_or(|(_, longest, _)| remaining > longest) {
            best = Some((*id, remaining, attempt.holder_index));
        }
    }
    if let Some((id, _, holder_index)) = best {
        if let Some(attempt) = attempts.get_mut(&id) {
            attempt.cancelled = true;
            attempt.cancel.cancel();
        }
        states[holder_index].rest_until = Some(now + SWARM_STOLEN_PAUSE);
        states[holder_index].span_stolen = true;
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Mutex, time::Duration};

    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[derive(Clone, Copy, Debug)]
    enum Behaviour {
        /// Delivers the span at this many bytes per second.
        Delivers(u64),
        /// Delivers one `chunk` every `every`, keeping a GET alive forever.
        Trickles {
            chunk: u64,
            every: Duration,
        },
        /// Stops making progress and fails after 30 s, as the store does.
        Stalls,
        Refuses,
        /// Answers busy this many times, then delivers.
        BusyFor(u8),
        /// Answers pool full until this long after its first attempt, then
        /// delivers at 8 MiB/s.
        PoolFullFor(Duration),
        /// Delivers over a relayed path of this many bytes per second, which
        /// every running span of the holder shares.
        Relayed(u64),
    }

    /// How one test fetch delivers its span.
    enum Delivery {
        Rate(u64),
        /// Steps of 256 KiB, each waiting for the holder's one shared link.
        Shared(u64),
        Trickle {
            chunk: u64,
            every: Duration,
        },
    }

    #[derive(Default)]
    struct TestState {
        held: Vec<Range<u64>>,
        served: Vec<(u8, Range<u64>)>,
        asked: Vec<(u8, Range<u64>, Instant)>,
        cancelled: Vec<(u8, Range<u64>)>,
        busy_answers: BTreeMap<u8, u8>,
        pool_full_since: BTreeMap<u8, Instant>,
        active: BTreeMap<u8, usize>,
        peak_per_holder: BTreeMap<u8, usize>,
        peak: usize,
        /// When the shared relayed link is free again.
        link_free: Option<Instant>,
    }

    struct TestSource {
        file_bytes: u64,
        holders: BTreeMap<u8, Behaviour>,
        rtt: Duration,
        plan_nothing: bool,
        rests: Arc<HolderRests<u8>>,
        state: Mutex<TestState>,
    }

    impl TestSource {
        fn new(file_bytes: u64, holders: &[(u8, Behaviour)], rtt: Duration) -> Arc<Self> {
            Arc::new(Self {
                file_bytes,
                holders: holders.iter().copied().collect(),
                rtt,
                plan_nothing: false,
                rests: Arc::default(),
                state: Mutex::new(TestState::default()),
            })
        }

        /// The same source, sharing `rests` with the device's other downloads.
        fn sharing(self: Arc<Self>, rests: &Arc<HolderRests<u8>>) -> Arc<Self> {
            let mut source = Arc::try_unwrap(self).ok().unwrap();
            source.rests = Arc::clone(rests);
            Arc::new(source)
        }

        /// When `holder` was asked, each time.
        fn asked_at(&self, holder: u8) -> Vec<Instant> {
            self.state()
                .asked
                .iter()
                .filter(|(asked, _, _)| *asked == holder)
                .map(|(_, _, at)| *at)
                .collect()
        }

        fn state(&self) -> std::sync::MutexGuard<'_, TestState> {
            self.state.lock().unwrap()
        }
    }

    fn merge(ranges: &mut Vec<Range<u64>>) {
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<u64>> = Vec::with_capacity(ranges.len());
        for range in ranges.drain(..) {
            match merged.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        *ranges = merged;
    }

    fn subtract(range: Range<u64>, hole: &Range<u64>) -> Vec<Range<u64>> {
        if hole.end <= range.start || hole.start >= range.end {
            return vec![range];
        }
        let mut parts = Vec::new();
        if hole.start > range.start {
            parts.push(range.start..hole.start);
        }
        if hole.end < range.end {
            parts.push(hole.end..range.end);
        }
        parts
    }

    fn missing_ranges(
        file_bytes: u64,
        held: &[Range<u64>],
        in_flight: &[Range<u64>],
    ) -> Vec<Range<u64>> {
        let mut held = held.to_vec();
        merge(&mut held);
        let mut gaps = Vec::new();
        let mut at = 0;
        for range in held {
            if range.start > at {
                gaps.push(at..range.start.min(file_bytes));
            }
            at = at.max(range.end);
        }
        if at < file_bytes {
            gaps.push(at..file_bytes);
        }
        for hole in in_flight {
            gaps = gaps
                .into_iter()
                .flat_map(|gap| subtract(gap, hole))
                .collect();
        }
        gaps
    }

    /// Records a span's delivered `from..to` as held and served.
    fn record_chunk(state: &mut TestState, holder: u8, span: &Range<u64>, from: u64, to: u64) {
        let range = span.start + from..span.start + to;
        state.held.push(range.clone());
        state.served.push((holder, range));
    }

    /// Marks a delivery attempt that was cancelled before its last chunk.
    struct CancelMark {
        source: Arc<TestSource>,
        holder: u8,
        span: Range<u64>,
        complete: bool,
    }

    impl Drop for CancelMark {
        fn drop(&mut self) {
            if !self.complete {
                self.source
                    .state()
                    .cancelled
                    .push((self.holder, self.span.clone()));
            }
        }
    }

    impl SwarmSource for TestSource {
        type Holder = u8;
        type Span = Range<u64>;
        type Done = ();
        type Failure = &'static str;
        type Error = ();

        fn file_bytes(&self) -> u64 {
            self.file_bytes
        }

        fn plan<'a>(
            &'a self,
            max_bytes: u64,
            in_flight: &'a [Range<u64>],
        ) -> SwarmFuture<'a, Result<SwarmPlan<(), Range<u64>>, ()>> {
            Box::pin(async move {
                if self.plan_nothing {
                    return Ok(SwarmPlan::Missing(None));
                }
                let (complete, missing) = {
                    let state = self.state();
                    (
                        missing_ranges(self.file_bytes, &state.held, &[]).is_empty(),
                        missing_ranges(self.file_bytes, &state.held, in_flight),
                    )
                };
                if complete {
                    return Ok(SwarmPlan::Whole(()));
                }
                let Some(first) = missing.first() else {
                    return Ok(SwarmPlan::Missing(None));
                };
                let bytes = (first.end - first.start).min(max_bytes.max(16 * 1024));
                let span = first.start..first.start + bytes;
                Ok(SwarmPlan::Missing(Some(PlannedSpan {
                    bytes,
                    ranges: vec![span.clone()],
                    span,
                })))
            })
        }

        fn fetch(
            self: Arc<Self>,
            holder: u8,
            planned: PlannedSpan<Range<u64>>,
            progress: Arc<SpanProgress>,
        ) -> SwarmFuture<'static, Result<SpanDelivered, &'static str>> {
            Box::pin(async move {
                {
                    let mut state = self.state();
                    state
                        .asked
                        .push((holder, planned.span.clone(), tokio::time::Instant::now()));
                    let active = {
                        let active = state.active.entry(holder).or_default();
                        *active += 1;
                        *active
                    };
                    let peak = state.peak_per_holder.entry(holder).or_default();
                    *peak = (*peak).max(active);
                    state.peak = state.peak.max(state.active.values().sum::<usize>());
                }
                let behaviour = self.holders[&holder];
                let bytes = planned.bytes;
                let span = planned.span.clone();
                let delivery = match behaviour {
                    Behaviour::Delivers(rate) => Delivery::Rate(rate),
                    Behaviour::Relayed(rate) => Delivery::Shared(rate),
                    Behaviour::Trickles { chunk, every } => Delivery::Trickle { chunk, every },
                    Behaviour::BusyFor(times) => {
                        let busy = {
                            let mut state = self.state();
                            let count = state.busy_answers.entry(holder).or_default();
                            *count += 1;
                            *count <= times
                        };
                        if busy {
                            let mut state = self.state();
                            let active = state.active.get_mut(&holder).unwrap();
                            *active -= 1;
                            return Err("busy");
                        }
                        Delivery::Rate(8 * MIB)
                    }
                    Behaviour::PoolFullFor(after) => {
                        let elapsed = {
                            let mut state = self.state();
                            let since = *state
                                .pool_full_since
                                .entry(holder)
                                .or_insert_with(Instant::now);
                            Instant::now().saturating_duration_since(since)
                        };
                        if elapsed < after {
                            let mut state = self.state();
                            let active = state.active.get_mut(&holder).unwrap();
                            *active -= 1;
                            return Err("pool full");
                        }
                        Delivery::Rate(8 * MIB)
                    }
                    Behaviour::Stalls => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        let mut state = self.state();
                        let active = state.active.get_mut(&holder).unwrap();
                        *active -= 1;
                        return Err("stalled");
                    }
                    Behaviour::Refuses => {
                        let mut state = self.state();
                        let active = state.active.get_mut(&holder).unwrap();
                        *active -= 1;
                        return Err("refused");
                    }
                };
                let mut mark = CancelMark {
                    source: Arc::clone(&self),
                    holder,
                    span: span.clone(),
                    complete: false,
                };
                tokio::time::sleep(self.rtt).await;
                let data_started = Instant::now();
                let mut delivered = 0_u64;
                match delivery {
                    Delivery::Rate(rate) => {
                        let step_bytes = (256 * 1024).min(bytes.max(1));
                        while delivered < bytes {
                            let step = step_bytes.min(bytes - delivered);
                            tokio::time::sleep(duration_for(step, rate)).await;
                            let from = delivered;
                            delivered += step;
                            record_chunk(&mut self.state(), holder, &span, from, delivered);
                            progress.delivered(delivered);
                        }
                    }
                    Delivery::Shared(rate) => {
                        let step_bytes = (256 * 1024).min(bytes.max(1));
                        while delivered < bytes {
                            let step = step_bytes.min(bytes - delivered);
                            let done = {
                                let mut state = self.state();
                                let starts = state
                                    .link_free
                                    .map_or(Instant::now(), |free| free.max(Instant::now()));
                                let done = starts + duration_for(step, rate);
                                state.link_free = Some(done);
                                done
                            };
                            tokio::time::sleep_until(done).await;
                            let from = delivered;
                            delivered += step;
                            record_chunk(&mut self.state(), holder, &span, from, delivered);
                            progress.delivered(delivered);
                        }
                    }
                    Delivery::Trickle { chunk, every } => {
                        while delivered < bytes {
                            tokio::time::sleep(every).await;
                            let step = chunk.min(bytes - delivered);
                            let from = delivered;
                            delivered += step;
                            record_chunk(&mut self.state(), holder, &span, from, delivered);
                            progress.delivered(delivered);
                        }
                    }
                }
                let data = data_started.elapsed();
                tokio::time::sleep(self.rtt).await;
                mark.complete = true;
                {
                    let mut state = self.state();
                    let active = state.active.get_mut(&holder).unwrap();
                    *active -= 1;
                }
                Ok(SpanDelivered {
                    bytes,
                    took: data,
                    relayed: matches!(behaviour, Behaviour::Relayed(_)),
                })
            })
        }

        fn busy(failure: &&'static str) -> bool {
            *failure == "busy"
        }

        fn waits_for_local_slot(failure: &&'static str) -> bool {
            *failure == "pool full"
        }

        fn cut(_failure: &&'static str) -> bool {
            false
        }

        fn resting_until(&self, holder: u8, now: Instant) -> Option<Instant> {
            self.rests.until(holder, now)
        }

        fn note_busy(&self, holder: u8, now: Instant) {
            self.rests.note_busy(holder, now, 0);
        }

        fn note_served(&self, holder: u8) {
            self.rests.note_served(holder);
        }
    }

    fn no_progress_source() -> Arc<TestSource> {
        let mut source = Arc::try_unwrap(TestSource::new(
            MIB,
            &[(1, Behaviour::Delivers(MIB))],
            Duration::ZERO,
        ))
        .ok()
        .unwrap();
        source.plan_nothing = true;
        Arc::new(source)
    }

    fn assert_served_once(state: &TestState, file_bytes: u64) {
        let mut served: Vec<Range<u64>> = state
            .served
            .iter()
            .map(|(_, range)| range.clone())
            .collect();
        served.sort_by_key(|range| range.start);
        let mut at = 0;
        for range in served {
            assert_eq!(range.start, at, "a byte was fetched twice or skipped");
            at = range.end;
        }
        assert_eq!(at, file_bytes);
    }

    #[cfg(feature = "swarm-hooks")]
    #[test]
    fn outstanding_bytes_excludes_bytes_the_get_already_stored() {
        let progress = Arc::new(SpanProgress::new());
        progress.delivered(3 * MIB);
        let attempt = Attempt {
            holder_index: 0,
            holder: 1_u8,
            bytes: 8 * MIB,
            ranges: std::iter::once(0..8 * MIB).collect(),
            progress,
            cancel: CancellationToken::new(),
            cancelled: false,
        };
        let attempts = BTreeMap::from([(1, attempt)]);
        assert_eq!(
            outstanding_bytes(&attempts),
            5 * MIB,
            "only the bytes still missing count, not the whole planned span"
        );
    }

    /// The plan's own model: one holder, 100 MiB, 150 ms, 8 MiB/s, within
    /// 1.1 x the pure transfer time.
    #[tokio::test(start_paused = true)]
    async fn one_holder_at_eight_mib_a_second_finishes_near_the_link_time() {
        let source = TestSource::new(
            100 * MIB,
            &[(1, Behaviour::Delivers(8 * MIB))],
            Duration::from_millis(150),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        assert!(
            elapsed <= Duration::from_millis(13_750),
            "100 MiB at 8 MiB/s took {elapsed:?} (1.1 x 12.5 s)"
        );
        assert_served_once(&source.state(), 100 * MIB);
    }

    /// The same at 50 ms and a 1 MiB/s holder: slower than the old fixed
    /// deadline per range, and still whole.
    #[tokio::test(start_paused = true)]
    async fn one_slow_holder_at_fifty_ms_still_finishes() {
        let source = TestSource::new(
            20 * MIB,
            &[(1, Behaviour::Delivers(MIB))],
            Duration::from_millis(50),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        assert!(
            started.elapsed() <= Duration::from_secs(24),
            "20 MiB at 1 MiB/s took {:?}",
            started.elapsed()
        );
    }

    /// One holder over a 2 MiB/s relay at a stable 300 ms round trip: the
    /// permit's and the GET's round trips before each span overlap the span
    /// still streaming, so the round trip costs nearly nothing over the link
    /// time (32 s). With one slot it took 38 s, with two in step 36.4 s.
    #[tokio::test(start_paused = true)]
    async fn a_relayed_holder_at_a_300_ms_round_trip_keeps_the_relay_busy() {
        let source = TestSource::new(
            64 * MIB,
            &[(1, Behaviour::Relayed(2 * MIB))],
            Duration::from_millis(300),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        let elapsed = started.elapsed();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        assert!(
            elapsed <= Duration::from_millis(33_600),
            "64 MiB over a 2 MiB/s relay at 300 ms took {elapsed:?} (1.05 x 32 s)"
        );
        assert_eq!(source.state().peak_per_holder[&1], SWARM_RELAYED_SLOTS);
        assert_served_once(&source.state(), 64 * MIB);
    }

    /// Four holders at 1 MiB/s each finish in about a quarter of one
    /// holder's time.
    #[tokio::test(start_paused = true)]
    async fn four_holders_divide_the_time() {
        let source = TestSource::new(
            40 * MIB,
            &[
                (1, Behaviour::Delivers(MIB)),
                (2, Behaviour::Delivers(MIB)),
                (3, Behaviour::Delivers(MIB)),
                (4, Behaviour::Delivers(MIB)),
            ],
            Duration::from_millis(50),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2, 3, 4])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        assert!(
            started.elapsed() <= Duration::from_secs(15),
            "40 MiB over four 1 MiB/s holders took {:?}",
            started.elapsed()
        );
        assert_served_once(&source.state(), 40 * MIB);
    }

    /// The first span is 1 MiB; a fast holder's later spans grow to 16 MiB
    /// and its slots to four, never past the limits.
    #[tokio::test(start_paused = true)]
    async fn spans_and_slots_follow_the_rate_rules() {
        let source = TestSource::new(
            100 * MIB,
            &[(1, Behaviour::Delivers(8 * MIB))],
            Duration::from_millis(10),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        let spans: Vec<u64> = state
            .asked
            .iter()
            .filter(|(holder, _, _)| *holder == 1)
            .map(|(_, range, _)| range.end - range.start)
            .collect();
        assert_eq!(spans[0], MIB);
        assert!(spans.iter().skip(1).all(|bytes| *bytes <= 16 * MIB));
        assert!(spans.contains(&(16 * MIB)));
        assert!(
            state.peak_per_holder.values().all(|peak| *peak <= 4),
            "a holder ran more than four GETs"
        );
        assert!(state.peak <= SWARM_MAX_GETS);
    }

    /// Six holders never exceed the four-holder limit, and no holder runs
    /// more than four GETs at once.
    #[tokio::test(start_paused = true)]
    async fn holder_and_get_limits_hold() {
        let holders: Vec<(u8, Behaviour)> = (1..=6)
            .map(|holder| (holder, Behaviour::Delivers(4 * MIB)))
            .collect();
        let source = TestSource::new(60 * MIB, &holders, Duration::from_millis(20));
        let outcome = fetch_from_holders(Arc::clone(&source), (1..=6).collect())
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        let holders_used: std::collections::BTreeSet<u8> =
            state.asked.iter().map(|(holder, _, _)| *holder).collect();
        assert_eq!(holders_used.len(), SWARM_PARALLEL_HOLDERS);
        assert!(state.peak <= SWARM_MAX_GETS);
        assert!(state.peak_per_holder.values().all(|peak| *peak <= 4));
        assert_served_once(&state, 60 * MIB);
    }

    /// One holder stalls and is dropped; the other finishes its span.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_holder_is_replaced_and_its_span_finished() {
        let source = TestSource::new(
            8 * MIB,
            &[(1, Behaviour::Stalls), (2, Behaviour::Delivers(2 * MIB))],
            Duration::from_millis(20),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(2),
                ..
            }
        ));
        let state = source.state();
        assert_served_once(&state, 8 * MIB);
        assert_eq!(
            state
                .asked
                .iter()
                .filter(|(holder, _, _)| *holder == 1)
                .count(),
            2,
            "the stalled holder had one slot until its GET failed"
        );
    }

    /// An idle fast holder steals a slow holder's span, and no byte is
    /// fetched twice.
    #[tokio::test(start_paused = true)]
    async fn an_idle_fast_holder_steals_from_a_slow_one() {
        let source = TestSource::new(
            7 * MIB,
            &[
                (1, Behaviour::Delivers(MIB)),
                (2, Behaviour::Delivers(8 * MIB)),
            ],
            Duration::from_millis(50),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        assert_served_once(&state, 7 * MIB);
        assert!(
            state
                .asked
                .iter()
                .any(|(holder, range, _)| *holder == 2 && range.end - range.start > MIB),
            "the fast holder never took over a large span"
        );
    }

    /// A holder sending 16 KiB every 29 s keeps the 30 s idle timeout from
    /// firing, but its measured rate is far under the floor: the idle fast
    /// holder steals the span and the file finishes with no byte fetched
    /// twice.
    #[tokio::test(start_paused = true)]
    async fn a_trickling_holders_span_is_stolen() {
        let source = TestSource::new(
            6 * MIB,
            &[
                (
                    1,
                    Behaviour::Trickles {
                        chunk: 16 * 1024,
                        every: Duration::from_secs(29),
                    },
                ),
                (2, Behaviour::Delivers(8 * MIB)),
            ],
            Duration::from_millis(50),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        assert_served_once(&state, 6 * MIB);
        assert!(
            state
                .cancelled
                .iter()
                .any(|(holder, span)| *holder == 1 && *span == (0..MIB)),
            "the trickling holder's first span was stolen: {:?}",
            state.cancelled
        );
    }

    /// A file under 1 MiB is one span, so an idle holder never gets a span of
    /// its own to measure. When the only holder trickles under the floor,
    /// the idle holder with no measured rate steals the span after the stall
    /// window, and the file finishes with no byte fetched twice.
    #[tokio::test(start_paused = true)]
    async fn a_single_span_file_is_stolen_by_an_unmeasured_holder() {
        let file_bytes = 512 * 1024;
        let source = TestSource::new(
            file_bytes,
            &[
                (
                    1,
                    Behaviour::Trickles {
                        chunk: 16 * 1024,
                        every: Duration::from_secs(29),
                    },
                ),
                (2, Behaviour::Delivers(8 * MIB)),
            ],
            Duration::from_millis(50),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        assert_served_once(&state, file_bytes);
        assert!(
            state
                .cancelled
                .iter()
                .any(|(holder, span)| *holder == 1 && *span == (0..file_bytes)),
            "the trickling holder's only span was stolen: {:?}",
            state.cancelled
        );
        assert!(
            state.asked.iter().any(|(holder, _, _)| *holder == 2),
            "the holder with no measured rate took the span over"
        );
    }

    /// A file of 4 MiB or more gives its only holder two slots. A resumed
    /// fetch can have one span in flight with the second slot free and no
    /// delivery yet: the holder must not be treated as its own unmeasured
    /// thief, or it would cancel and re-plan its own span every rest.
    #[tokio::test(start_paused = true)]
    async fn an_unmeasured_holder_does_not_steal_its_own_span() {
        let mut states = vec![HolderState::new(1_u8, 2, MIB)];
        states[0].started = true;
        states[0].active = 1;
        let progress = Arc::new(SpanProgress::new());
        progress.delivered(16 * 1024);
        let cancel = CancellationToken::new();
        let attempt = Attempt {
            holder_index: 0,
            holder: 1,
            bytes: MIB,
            ranges: std::iter::once(0..MIB).collect(),
            progress,
            cancel: cancel.clone(),
            cancelled: false,
        };
        let mut attempts = BTreeMap::from([(0, attempt)]);
        tokio::time::advance(Duration::from_secs(6)).await;

        steal(&mut states, &mut attempts, Instant::now());

        assert!(!cancel.is_cancelled(), "the holder stole its own span");
        assert!(!attempts[&0].cancelled);
        assert!(states[0].rest_until.is_none());
        assert!(!states[0].span_stolen);
    }

    /// After a holder loses its span it does not take the same span back, so
    /// two unmeasured holders cannot trade one span forever.
    #[tokio::test(start_paused = true)]
    async fn a_holder_whose_span_was_stolen_does_not_steal_it_back() {
        let mut states = vec![
            HolderState::new(1_u8, 1, MIB),
            HolderState::new(2_u8, 1, MIB),
        ];
        for state in &mut states {
            state.started = true;
        }
        states[0].active = 1;
        let first_progress = Arc::new(SpanProgress::new());
        first_progress.delivered(16 * 1024);
        let first_cancel = CancellationToken::new();
        let first = Attempt {
            holder_index: 0,
            holder: 1,
            bytes: MIB,
            ranges: std::iter::once(0..MIB).collect(),
            progress: first_progress,
            cancel: first_cancel.clone(),
            cancelled: false,
        };
        let mut attempts = BTreeMap::from([(0, first)]);
        tokio::time::advance(Duration::from_secs(6)).await;
        steal(&mut states, &mut attempts, Instant::now());
        assert!(first_cancel.is_cancelled(), "the first unmeasured steal");
        assert!(states[0].span_stolen);
        assert!(states[0].rest_until.is_some());

        states[1].active = 1;
        let second_progress = Arc::new(SpanProgress::new());
        second_progress.delivered(16 * 1024);
        let second_cancel = CancellationToken::new();
        let second = Attempt {
            holder_index: 1,
            holder: 2,
            bytes: MIB,
            ranges: std::iter::once(0..MIB).collect(),
            progress: second_progress,
            cancel: second_cancel.clone(),
            cancelled: false,
        };
        attempts.insert(1, second);
        tokio::time::advance(Duration::from_secs(6)).await;

        steal(&mut states, &mut attempts, Instant::now());

        assert!(
            !second_cancel.is_cancelled(),
            "the holder whose span was stolen took it back"
        );
        assert!(!attempts[&1].cancelled);
        assert!(!states[1].span_stolen);
    }

    /// A single-span file whose two holders both trickle under the floor: the
    /// idle holder takes the span once, then neither steals again. Exactly one
    /// GET is cancelled, the second holder is asked once, and every byte is
    /// served once.
    #[tokio::test(start_paused = true)]
    async fn two_trickling_holders_do_not_trade_one_span() {
        let file_bytes = 512 * 1024;
        let trickle = Behaviour::Trickles {
            chunk: 16 * 1024,
            every: Duration::from_secs(29),
        };
        let source = TestSource::new(
            file_bytes,
            &[(1, trickle), (2, trickle)],
            Duration::from_millis(50),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Whole { .. }));
        let state = source.state();
        assert_served_once(&state, file_bytes);
        assert_eq!(
            state.cancelled.len(),
            1,
            "the span was stolen more than once: {:?}",
            state.cancelled
        );
        assert!(
            state.asked.iter().any(|(holder, _, _)| *holder == 2),
            "the idle unmeasured holder never took the span"
        );
        assert_eq!(
            state
                .asked
                .iter()
                .filter(|(holder, _, _)| *holder == 2)
                .count(),
            1,
            "the second holder was asked more than once"
        );
    }

    /// A busy holder is asked again after [`SWARM_BUSY_PAUSE`] and serves on
    /// its third answer.
    #[tokio::test(start_paused = true)]
    async fn a_busy_holder_is_asked_again_later() {
        let source = TestSource::new(
            MIB,
            &[(1, Behaviour::BusyFor(2))],
            Duration::from_millis(10),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(1),
                ..
            }
        ));
        let state = source.state();
        assert_eq!(state.asked.len(), 3);
        assert!(state.asked[1].2 - started >= SWARM_BUSY_PAUSE);
        assert!(state.asked[2].2 - state.asked[1].2 >= SWARM_BUSY_PAUSE);
    }

    /// A holder that stays busy past three answers is not spent: each rest is
    /// longer, and it serves once it has room.
    #[tokio::test(start_paused = true)]
    async fn a_holder_busy_past_three_answers_still_serves() {
        let source = TestSource::new(
            MIB,
            &[(1, Behaviour::BusyFor(4))],
            Duration::from_millis(10),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(1),
                ..
            }
        ));
        let asked = source.asked_at(1);
        let rests: Vec<u64> = asked
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_secs())
            .collect();
        assert_eq!(rests, [2, 4, 8, 8]);
        assert!(
            source.rests.rests().is_empty(),
            "the delivered span cleared its count"
        );
    }

    /// One busy answer keeps every download of this device away from the holder
    /// until its rest is over.
    #[tokio::test(start_paused = true)]
    async fn a_busy_holders_rest_is_shared_by_this_devices_downloads() {
        let rests = Arc::default();
        let rtt = Duration::from_millis(10);
        let first = TestSource::new(MIB, &[(1, Behaviour::BusyFor(1))], rtt).sharing(&rests);
        let second =
            TestSource::new(MIB, &[(1, Behaviour::Delivers(8 * MIB))], rtt).sharing(&rests);
        let started = Instant::now();
        let later = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            fetch_from_holders(Arc::clone(&second), vec![1]).await
        };
        let (one, two) = tokio::join!(fetch_from_holders(Arc::clone(&first), vec![1]), later);
        assert!(matches!(one.unwrap(), SwarmOutcome::Whole { .. }));
        assert!(matches!(two.unwrap(), SwarmOutcome::Whole { .. }));
        let asked = second.asked_at(1);
        assert_eq!(asked.len(), 1);
        assert!(
            asked[0] - started >= SWARM_BUSY_PAUSE,
            "the second download asked a resting holder after {:?}",
            asked[0] - started
        );
    }

    /// The spans one crowded holder refuses together count as one busy answer,
    /// a later one counts further, and a delivery starts the count over. The
    /// jitter adds at most half a rest.
    #[tokio::test(start_paused = true)]
    async fn refusals_during_a_rest_count_once_and_a_delivery_clears_them() {
        let rests = HolderRests::default();
        let now = Instant::now();
        for _ in 0..4 {
            rests.note_busy(1_u8, now, 0);
        }
        assert_eq!(rests.until(1, now), Some(now + Duration::from_secs(2)));
        assert_eq!(rests.until(2, now), None);

        let later = now + Duration::from_secs(2);
        assert_eq!(rests.until(1, later), None);
        rests.note_busy(1, later, 0);
        assert_eq!(rests.until(1, later), Some(later + Duration::from_secs(4)));
        rests.note_served(1);
        assert_eq!(rests.until(1, later), None);
        rests.note_busy(1, later, 999);
        let rest = rests.until(1, later).unwrap() - later;
        assert!(rest > Duration::from_secs(2) && rest < Duration::from_secs(3));

        rests.note_busy(2, later + Duration::from_secs(120), 0);
        assert_eq!(rests.rests().len(), 1, "a holder nothing asks is forgotten");
    }

    /// Four busy holders give their places up, so the fifth is asked at once.
    #[tokio::test(start_paused = true)]
    async fn busy_holders_leave_their_places_to_the_next_holder() {
        let busy = Behaviour::BusyFor(u8::MAX);
        let source = TestSource::new(
            MIB,
            &[
                (1, busy),
                (2, busy),
                (3, busy),
                (4, busy),
                (5, Behaviour::Delivers(8 * MIB)),
            ],
            Duration::from_millis(10),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2, 3, 4, 5])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(5),
                ..
            }
        ));
        assert!(started.elapsed() < SWARM_BUSY_PAUSE);
    }

    /// A fetch whose only holder stays busy ends after its patience, with the
    /// busy answer as its reason, so its caller can try elsewhere or later.
    #[tokio::test(start_paused = true)]
    async fn a_fetch_that_only_hears_busy_ends_after_its_patience() {
        let source = TestSource::new(
            MIB,
            &[(1, Behaviour::BusyFor(u8::MAX))],
            Duration::from_millis(10),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Exhausted(failures)
                if matches!(failures.as_slice(), [SwarmFailure::Source("busy")])
        ));
        assert_eq!(started.elapsed(), SWARM_BUSY_PATIENCE);
        assert_eq!(source.asked_at(1).len(), 6);
    }

    /// A full local connection pool is not a busy holder: it waits for a
    /// slot for ten seconds, asking again after each pause, and still
    /// completes instead of being dropped.
    #[tokio::test(start_paused = true)]
    async fn a_pool_full_holder_waits_ten_seconds_and_completes() {
        let source = TestSource::new(
            MIB,
            &[(1, Behaviour::PoolFullFor(Duration::from_secs(10)))],
            Duration::from_millis(10),
        );
        let started = Instant::now();
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(1),
                ..
            }
        ));
        let state = source.state();
        assert!(
            state.asked.len() > 3,
            "the holder was dropped after {} answers",
            state.asked.len()
        );
        assert!(started.elapsed() >= Duration::from_secs(10));
        assert_served_once(&state, MIB);
    }

    /// Refusals drop each holder in turn and the fetch says so.
    #[tokio::test(start_paused = true)]
    async fn refusals_exhaust_the_holders() {
        let source = TestSource::new(
            MIB,
            &[(1, Behaviour::Refuses), (2, Behaviour::Refuses)],
            Duration::from_millis(10),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2])
            .await
            .unwrap();
        let SwarmOutcome::Exhausted(failures) = outcome else {
            panic!("refusing holders delivered");
        };
        assert!(matches!(
            failures.as_slice(),
            [
                SwarmFailure::Source("refused"),
                SwarmFailure::Source("refused")
            ]
        ));
    }

    /// Four holders without the file are replaced one at a time; the fifth
    /// holder, which has it, completes the fetch. Before the holder cap fix
    /// the fifth was never asked and the fetch ended exhausted.
    #[tokio::test(start_paused = true)]
    async fn four_non_holders_are_replaced_by_the_next_holder() {
        let source = TestSource::new(
            MIB,
            &[
                (1, Behaviour::Refuses),
                (2, Behaviour::Refuses),
                (3, Behaviour::Refuses),
                (4, Behaviour::Refuses),
                (5, Behaviour::Delivers(2 * MIB)),
            ],
            Duration::from_millis(10),
        );
        let outcome = fetch_from_holders(Arc::clone(&source), vec![1, 2, 3, 4, 5])
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SwarmOutcome::Whole {
                served_by: Some(5),
                ..
            }
        ));
        let state = source.state();
        assert_served_once(&state, MIB);
        let asked: std::collections::BTreeSet<u8> =
            state.asked.iter().map(|(holder, _, _)| *holder).collect();
        assert_eq!(asked, std::collections::BTreeSet::from([1, 2, 3, 4, 5]));
    }

    /// Three empty plans in a row that find nothing to hand out end the fetch.
    #[tokio::test(start_paused = true)]
    async fn three_empty_plans_end_the_fetch() {
        let outcome = fetch_from_holders(no_progress_source(), vec![1])
            .await
            .unwrap();
        assert!(matches!(outcome, SwarmOutcome::Exhausted(failures) if failures.is_empty()));
    }
}
