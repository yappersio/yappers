//! 6e E2 and E3: what a link device asks of the joins through its links --
//! proof of work, and the surge mode that sends link joins to approval.
//!
//! Both are this device's own policy over the joins it answers, never a
//! verdict: no record carries the work, and every other device judges a
//! link join by the link's record and the invite's signer alone. The times
//! below are this device's own clock, which the join flow passes in; they
//! only decide what this device asks, never whether a record has effect.
//!
//! ## Proof of work
//!
//! Every join through a link pays Argon2id work (`hub_crypto::work`), like
//! Tor's onion services under load: [`CALM_JOIN_WORK_BITS`] (about a second
//! on a mid-range phone) while calm, and one bit more for each doubling of
//! the asks past [`WORK_TRIGGER_ASKS`] in the last ten minutes, up to
//! [`MAX_JOIN_WORK_BITS`] (about a minute). A request without work is
//! answered with the difficulty and a seed (`WorkRequired`); the requester
//! solves it and asks again. The seed is this device's keyed hash of the
//! room and the hour, so it rotates by itself and a solve cannot be
//! stockpiled past the next hour; the work binds it to the room, the link
//! and the requester's account. Work for the seed of this hour or the last
//! is checked; a stale seed is answered with a fresh one. Before it runs
//! Argon2 the device spends a cheap rate check, per Space so a flood at one
//! Space never refuses joins at another: in each Space a requester account
//! gets [`VERIFICATIONS_PER_REQUESTER`] verifications a minute and all of
//! them together [`VERIFICATIONS_PER_WINDOW`]; past either the session
//! closes `BUSY`. A proof that fails verification spends its requester's
//! whole minute in that Space, and counts against
//! [`FAILED_VERIFICATIONS_PER_WINDOW`], the failures all Spaces together may
//! cost a minute: once that is spent, a Space whose requesters failed this
//! minute verifies nothing more until the next, while a Space with no failed
//! proof keeps verifying. Garbage therefore bounds this device's work and
//! starves at most the Space it is sent to; a valid proof costs its sender
//! the work, so valid ones are bounded by that. The level a requester was
//! asked a moment before is still accepted after its own retry raised it by
//! one.
//!
//! ## Surge mode
//!
//! More than [`SURGE_SHORT_JOINS`] joins admitted through this device's
//! links in ten minutes, or more than [`SURGE_LONG_JOINS`] in an hour, turn
//! surge mode on for the Space: for an hour after the last such join, every
//! link join waits for approval like a request under the approval policy,
//! and the Space's settings show the surge. A surge only queues joins; it
//! removes nobody.
//!
//! Everything is in memory and bounded: per Space at most [`ASKS_KEPT`] ask
//! times, [`JOINS_KEPT`] join times and a verification book of one minute, at
//! most [`ROOMS_KEPT`] Spaces.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    room_join_link::{RoomJoinLinkWork, RoomJoinLinkWorkAsk, RoomJoinLinkWorkSeed},
};
use hub_crypto::{
    EntropySource, OsEntropy, WorkChallenge, WorkParams, join_link_work_challenge, solve_work,
};

/// The work every link join pays while calm: about a second on a mid-range
/// phone.
pub const CALM_JOIN_WORK_BITS: u8 = 8;
/// The most work a link join is asked: about a minute on a mid-range phone.
pub const MAX_JOIN_WORK_BITS: u8 = 13;
/// The asks in the last ten minutes past which the work rises.
pub const WORK_TRIGGER_ASKS: usize = 10;
/// Link joins in ten minutes past which surge mode turns on.
pub const SURGE_SHORT_JOINS: usize = 10;
/// Link joins in an hour past which surge mode turns on.
pub const SURGE_LONG_JOINS: usize = 50;
/// How long surge mode lasts after the last join that turned it on.
pub const SURGE_MS: u64 = 60 * 60 * 1_000;
/// Verifications one requester account gets per minute in one Space.
pub const VERIFICATIONS_PER_REQUESTER: u8 = 4;
/// Verifications all requesters together get per minute in one Space.
pub const VERIFICATIONS_PER_WINDOW: usize = 120;
/// Failed verifications all Spaces together may cost per minute before a
/// Space with failures verifies nothing more that minute.
pub const FAILED_VERIFICATIONS_PER_WINDOW: usize = 60;
const SHORT_WINDOW_MS: u64 = 10 * 60 * 1_000;
const LONG_WINDOW_MS: u64 = 60 * 60 * 1_000;
const SEED_PERIOD_MS: u64 = 60 * 60 * 1_000;
const VERIFICATION_WINDOW_MS: u64 = 60_000;
const SEED_CONTEXT: &str = "hub.join-link-work-seed.v1";
/// Ask times kept per Space: more than any level counts.
const ASKS_KEPT: usize = 256;
/// Join times kept per Space: enough to see the hour's trigger.
const JOINS_KEPT: usize = SURGE_LONG_JOINS + 1;
/// Spaces kept; the one touched longest ago, out of surge, makes room.
const ROOMS_KEPT: usize = 256;

/// This app's join guard (see the module doc).
#[derive(Default)]
pub(crate) struct JoinGuard {
    state: Mutex<GuardState>,
    secret: OnceLock<[u8; 32]>,
}

#[derive(Default)]
struct GuardState {
    rooms: BTreeMap<RoomId, RoomGuard>,
    /// Failed verifications this minute, all Spaces together.
    failures: Window,
    verified: BTreeMap<(RoomId, RoomOperationId, AccountId, RoomJoinLinkWorkSeed), VerifiedWork>,
}

#[derive(Default)]
struct RoomGuard {
    asks: VecDeque<u64>,
    joins: VecDeque<u64>,
    surge_until_ms: u64,
    touched_ms: u64,
    verifications: Verifications,
}

/// A count over one verification window.
#[derive(Default)]
struct Window {
    start_ms: u64,
    count: usize,
}

impl Window {
    /// Starts a new window at `now_ms` once the last one ended; true when it
    /// did.
    fn roll(&mut self, now_ms: u64) -> bool {
        let ended = now_ms.saturating_sub(self.start_ms) >= VERIFICATION_WINDOW_MS
            || now_ms < self.start_ms;
        if ended {
            *self = Self {
                start_ms: now_ms,
                count: 0,
            };
        }
        ended
    }
}

/// One Space's verifications in the current window.
#[derive(Default)]
struct Verifications {
    window: Window,
    failed: usize,
    by_requester: BTreeMap<AccountId, u8>,
}

struct VerifiedWork {
    nonce: [u8; 16],
    bits: u8,
    expires_at_ms: u64,
}

/// What a link join's work makes of its request.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WorkCheck {
    /// This exact proof already passed at sufficient difficulty in the verification window.
    Verified,
    /// Answer `WorkRequired` with this.
    Ask(RoomJoinLinkWorkAsk),
    /// Over the verification rate: close the session `BUSY`.
    Busy,
    /// Run one evaluation: the work holds when it makes `bits`.
    Verify {
        challenge: WorkChallenge,
        work: RoomJoinLinkWork,
        bits: u8,
    },
}

/// What the Space's settings show of the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedJoinGuardStatus {
    /// The work a link join through this device is asked now.
    pub work_bits: u8,
    /// While surge mode is on, when it ends.
    pub surge_until_ms: Option<u64>,
    /// Link joins this device admitted in the last hour.
    pub recent_joins: u32,
}

#[derive(Debug, thiserror::Error)]
#[error("entropy for the join work seed is unavailable")]
pub(super) struct JoinGuardEntropyError;

impl JoinGuard {
    /// The evaluation every join's work uses; the tests' smallest one keeps
    /// them fast.
    pub(super) const fn params() -> WorkParams {
        #[cfg(test)]
        {
            WorkParams::new(8, 1)
        }
        #[cfg(not(test))]
        {
            WorkParams::STANDARD
        }
    }

    /// What a request through `link_operation_id` by `requester` carrying
    /// `work` must do next (see the module doc). A request without work, or
    /// with work for a seed no longer accepted, counts as an ask.
    pub(super) fn check(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        requester: AccountId,
        work: Option<RoomJoinLinkWork>,
        now_ms: u64,
    ) -> Result<WorkCheck, JoinGuardEntropyError> {
        let epoch = now_ms / SEED_PERIOD_MS;
        let current = self.seed(room_id, epoch)?;
        let accepted_seed = work.filter(|work| {
            work.seed == current
                || epoch
                    .checked_sub(1)
                    .and_then(|previous| self.seed(room_id, previous).ok())
                    .is_some_and(|previous| work.seed == previous)
        });
        let mut state = self.lock();
        state
            .verified
            .retain(|_, entry| now_ms < entry.expires_at_ms);
        let Some(work) = accepted_seed else {
            let room = state.room(room_id, now_ms);
            push_bounded(&mut room.asks, now_ms, ASKS_KEPT);
            let bits = room.work_bits(now_ms);
            return Ok(WorkCheck::Ask(RoomJoinLinkWorkAsk {
                bits,
                seed: current,
            }));
        };
        let asked = state.room(room_id, now_ms).work_bits(now_ms);
        let bits = asked.saturating_sub(1).max(CALM_JOIN_WORK_BITS);
        if state
            .verified
            .get(&(room_id, link_operation_id, requester, work.seed))
            .is_some_and(|entry| entry.nonce == work.work.nonce && entry.bits >= bits)
        {
            return Ok(WorkCheck::Verified);
        }
        state.failures.roll(now_ms);
        let failures_spent = state.failures.count >= FAILED_VERIFICATIONS_PER_WINDOW;
        if !state
            .room(room_id, now_ms)
            .verifications
            .take(requester, failures_spent, now_ms)
        {
            return Ok(WorkCheck::Busy);
        }
        Ok(WorkCheck::Verify {
            challenge: join_link_work_challenge(&work.seed, room_id, link_operation_id, requester),
            work,
            bits,
        })
    }

    /// Called only after Argon2 verification succeeded. An invalid proof is never cached.
    pub(super) fn remember_verified(
        &self,
        room: RoomId,
        link: RoomOperationId,
        requester: AccountId,
        work: RoomJoinLinkWork,
        bits: u8,
        now_ms: u64,
    ) {
        let mut state = self.lock();
        state
            .verified
            .retain(|_, entry| now_ms < entry.expires_at_ms);
        let key = (room, link, requester, work.seed);
        if !state.verified.contains_key(&key) && state.verified.len() >= VERIFICATIONS_PER_WINDOW {
            let oldest = state
                .verified
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at_ms)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                state.verified.remove(&oldest);
            }
        }
        state.verified.insert(
            key,
            VerifiedWork {
                nonce: work.work.nonce,
                bits,
                expires_at_ms: now_ms.saturating_add(VERIFICATION_WINDOW_MS),
            },
        );
    }

    /// Called after Argon2 verification of `requester`'s proof in `room_id`
    /// failed: the requester's minute there is spent, and the failure counts
    /// against the Space and against [`FAILED_VERIFICATIONS_PER_WINDOW`].
    pub(super) fn note_failed(&self, room_id: RoomId, requester: AccountId, now_ms: u64) {
        let mut state = self.lock();
        state.failures.roll(now_ms);
        state.failures.count = state.failures.count.saturating_add(1);
        state
            .room(room_id, now_ms)
            .verifications
            .fail(requester, now_ms);
    }

    /// Notes one join admitted through a link of this device in `room_id`;
    /// true when it turned surge mode on.
    pub(super) fn note_link_join(&self, room_id: RoomId, now_ms: u64) -> bool {
        let mut state = self.lock();
        let room = state.room(room_id, now_ms);
        push_bounded(&mut room.joins, now_ms, JOINS_KEPT);
        let was_on = room.surge_until_ms > now_ms;
        let short = count_since(&room.joins, now_ms.saturating_sub(SHORT_WINDOW_MS));
        let long = count_since(&room.joins, now_ms.saturating_sub(LONG_WINDOW_MS));
        if short > SURGE_SHORT_JOINS || long > SURGE_LONG_JOINS {
            room.surge_until_ms = now_ms.saturating_add(SURGE_MS);
            return !was_on;
        }
        false
    }

    /// Whether surge mode is on in `room_id`.
    pub(super) fn in_surge(&self, room_id: RoomId, now_ms: u64) -> bool {
        self.lock()
            .rooms
            .get(&room_id)
            .is_some_and(|room| room.surge_until_ms > now_ms)
    }

    /// Test-only: the verifications spent in the current minute, all Spaces
    /// together.
    #[cfg(test)]
    pub(super) fn verifications(&self) -> usize {
        self.lock()
            .rooms
            .values()
            .map(|room| room.verifications.window.count)
            .sum()
    }

    pub(super) fn status(&self, room_id: RoomId, now_ms: u64) -> ScopedJoinGuardStatus {
        let state = self.lock();
        let Some(room) = state.rooms.get(&room_id) else {
            return ScopedJoinGuardStatus {
                work_bits: CALM_JOIN_WORK_BITS,
                surge_until_ms: None,
                recent_joins: 0,
            };
        };
        ScopedJoinGuardStatus {
            work_bits: room.work_bits(now_ms),
            surge_until_ms: (room.surge_until_ms > now_ms).then_some(room.surge_until_ms),
            recent_joins: u32::try_from(count_since(
                &room.joins,
                now_ms.saturating_sub(LONG_WINDOW_MS),
            ))
            .unwrap_or(u32::MAX),
        }
    }

    fn seed(
        &self,
        room_id: RoomId,
        epoch: u64,
    ) -> Result<RoomJoinLinkWorkSeed, JoinGuardEntropyError> {
        let secret = match self.secret.get() {
            Some(secret) => secret,
            None => {
                let mut fresh = [0_u8; 32];
                OsEntropy
                    .fill(&mut fresh)
                    .map_err(|_| JoinGuardEntropyError)?;
                self.secret.get_or_init(|| fresh)
            }
        };
        let key = blake3::derive_key(SEED_CONTEXT, secret);
        let mut hasher = blake3::Hasher::new_keyed(&key);
        hasher.update(room_id.as_bytes());
        hasher.update(&epoch.to_be_bytes());
        Ok(*hasher.finalize().as_bytes())
    }

    fn lock(&self) -> MutexGuard<'_, GuardState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GuardState {
    fn room(&mut self, room_id: RoomId, now_ms: u64) -> &mut RoomGuard {
        if !self.rooms.contains_key(&room_id) && self.rooms.len() >= ROOMS_KEPT {
            let oldest = self
                .rooms
                .iter()
                .filter(|(_, room)| room.surge_until_ms <= now_ms)
                .min_by_key(|(_, room)| room.touched_ms)
                .map(|(room_id, _)| *room_id);
            if let Some(oldest) = oldest {
                self.rooms.remove(&oldest);
            }
        }
        let room = self.rooms.entry(room_id).or_default();
        room.touched_ms = now_ms;
        room
    }
}

impl RoomGuard {
    /// The work asked now: calm, then a bit per doubling past the trigger.
    fn work_bits(&self, now_ms: u64) -> u8 {
        let asks = count_since(&self.asks, now_ms.saturating_sub(SHORT_WINDOW_MS));
        let Some(excess) = asks
            .checked_sub(WORK_TRIGGER_ASKS)
            .filter(|excess| *excess > 0)
        else {
            return CALM_JOIN_WORK_BITS;
        };
        let doublings = usize::BITS - excess.leading_zeros();
        let raised = u32::from(CALM_JOIN_WORK_BITS).saturating_add(doublings);
        u8::try_from(raised)
            .unwrap_or(MAX_JOIN_WORK_BITS)
            .min(MAX_JOIN_WORK_BITS)
    }
}

impl Verifications {
    /// Starts a new window at `now_ms` once the last one ended.
    fn roll(&mut self, now_ms: u64) {
        if self.window.roll(now_ms) {
            self.failed = 0;
            self.by_requester.clear();
        }
    }

    /// Spends one verification of `requester`, false past either rate, or
    /// when `failures_spent` and this Space had a failed proof this window.
    /// A requester enters the book only with a verification, so it holds at
    /// most [`VERIFICATIONS_PER_WINDOW`] requesters.
    fn take(&mut self, requester: AccountId, failures_spent: bool, now_ms: u64) -> bool {
        self.roll(now_ms);
        if self.window.count >= VERIFICATIONS_PER_WINDOW || (failures_spent && self.failed > 0) {
            return false;
        }
        let spent = self.by_requester.entry(requester).or_default();
        if *spent >= VERIFICATIONS_PER_REQUESTER {
            return false;
        }
        *spent += 1;
        self.window.count += 1;
        true
    }

    /// `requester`'s proof failed: its window here is spent.
    fn fail(&mut self, requester: AccountId, now_ms: u64) {
        self.roll(now_ms);
        self.failed = self.failed.saturating_add(1);
        self.by_requester
            .insert(requester, VERIFICATIONS_PER_REQUESTER);
    }
}

/// Why a requester has no work for an ask (6e E2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JoinWorkError {
    /// The link device asked more than [`MAX_JOIN_WORK_BITS`]: no device
    /// asks that much, and a phone would work for hours.
    #[error("the link device asks {bits} bits of work, more than any join pays")]
    TooHard { bits: u8 },
    /// No work was found, or the evaluation is unavailable.
    #[error("the join work could not be made")]
    Unavailable,
}

/// Solves the work `ask` asks of `requester`'s join of `room_id` through
/// `link_operation_id`, on a blocking thread; dropping the future stops it.
pub(super) async fn solve_join_work(
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    requester: AccountId,
    ask: RoomJoinLinkWorkAsk,
) -> Result<RoomJoinLinkWork, JoinWorkError> {
    struct CancelOnDrop(std::sync::Arc<AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    if ask.bits > MAX_JOIN_WORK_BITS {
        return Err(JoinWorkError::TooHard { bits: ask.bits });
    }
    let challenge = join_link_work_challenge(&ask.seed, room_id, link_operation_id, requester);
    let cancel = CancelOnDrop(std::sync::Arc::new(AtomicBool::new(false)));
    let solver_cancel = std::sync::Arc::clone(&cancel.0);
    let solved = tokio::task::spawn_blocking(move || {
        solve_work(
            JoinGuard::params(),
            &challenge,
            ask.bits,
            &mut OsEntropy,
            &solver_cancel,
        )
    })
    .await;
    match solved {
        Ok(Ok(Some(work))) => Ok(RoomJoinLinkWork {
            seed: ask.seed,
            work,
        }),
        _ => Err(JoinWorkError::Unavailable),
    }
}

/// Appends `time`, dropping the oldest past `kept`.
fn push_bounded(times: &mut VecDeque<u64>, time: u64, kept: usize) {
    if times.len() >= kept {
        times.pop_front();
    }
    times.push_back(time);
}

/// How many of `times` lie at or after `since`. Times arrive in this
/// device's clock order, so the count runs from the newest back.
fn count_since(times: &VecDeque<u64>, since: u64) -> usize {
    times
        .iter()
        .rev()
        .take_while(|time| **time >= since)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::request_work::RequestWork;

    const MINUTE_MS: u64 = 60_000;

    fn room() -> RoomId {
        RoomId::from_bytes([1; 32])
    }

    fn link() -> RoomOperationId {
        RoomOperationId::from_bytes([2; 32])
    }

    fn requester(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn ask(guard: &JoinGuard, byte: u8, now_ms: u64) -> RoomJoinLinkWorkAsk {
        match guard
            .check(room(), link(), requester(byte), None, now_ms)
            .unwrap()
        {
            WorkCheck::Ask(ask) => ask,
            other => panic!("expected an ask, got {other:?}"),
        }
    }

    #[test]
    fn join_work_rises_with_asks_and_falls_back_when_calm() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        for index in 0..WORK_TRIGGER_ASKS {
            let at = start + index as u64;
            assert_eq!(ask(&guard, 3, at).bits, CALM_JOIN_WORK_BITS);
        }
        // One ask past the trigger is the first doubling; each doubling of
        // the excess is one bit more, never past the cap.
        assert_eq!(ask(&guard, 3, start + 100).bits, CALM_JOIN_WORK_BITS + 1);
        assert_eq!(ask(&guard, 3, start + 101).bits, CALM_JOIN_WORK_BITS + 2);
        for index in 0..200 {
            ask(&guard, 3, start + 200 + index);
        }
        assert_eq!(ask(&guard, 3, start + 500).bits, MAX_JOIN_WORK_BITS);
        // Ten minutes later the asks have left the window.
        assert_eq!(
            ask(&guard, 3, start + 500 + 10 * MINUTE_MS).bits,
            CALM_JOIN_WORK_BITS
        );
    }

    #[test]
    fn join_work_is_bound_to_a_seed_of_this_hour_or_the_last() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let asked = ask(&guard, 3, start);
        let work = RoomJoinLinkWork {
            seed: asked.seed,
            work: RequestWork { nonce: [7; 16] },
        };
        let verify = |now_ms| {
            guard
                .check(room(), link(), requester(3), Some(work), now_ms)
                .unwrap()
        };
        assert!(matches!(
            verify(start + SEED_PERIOD_MS),
            WorkCheck::Verify { bits, .. } if bits == CALM_JOIN_WORK_BITS
        ));
        // Two hours on, the seed is stale and a fresh one is asked.
        match verify(start + 2 * SEED_PERIOD_MS) {
            WorkCheck::Ask(fresh) => assert_ne!(fresh.seed, asked.seed),
            other => panic!("expected a fresh ask, got {other:?}"),
        }
        // Another Space's seed differs.
        let other = guard
            .check(
                RoomId::from_bytes([9; 32]),
                link(),
                requester(3),
                None,
                start,
            )
            .unwrap();
        assert!(matches!(other, WorkCheck::Ask(other) if other.seed != asked.seed));
    }

    #[tokio::test]
    async fn verified_retries_keep_the_verification_budget_but_require_the_same_proof_and_difficulty()
     {
        let guard = JoinGuard::default();
        let now = 10 * SEED_PERIOD_MS;
        let asked = ask(&guard, 3, now);
        let solved = solve_join_work(room(), link(), requester(3), asked)
            .await
            .unwrap();
        let WorkCheck::Verify {
            challenge,
            work,
            bits,
        } = guard
            .check(room(), link(), requester(3), Some(solved), now)
            .unwrap()
        else {
            panic!("first proof must be checked");
        };
        assert!(
            hub_crypto::verify_work(JoinGuard::params(), &challenge, &work.work, bits).unwrap()
        );
        guard.remember_verified(room(), link(), requester(3), solved, bits, now);
        for _ in 0..12 {
            assert_eq!(
                guard
                    .check(room(), link(), requester(3), Some(solved), now + 1)
                    .unwrap(),
                WorkCheck::Verified
            );
        }
        assert_eq!(guard.verifications(), 1);
        let mut changed = solved;
        changed.work.nonce[0] ^= 1;
        assert!(matches!(
            guard
                .check(room(), link(), requester(3), Some(changed), now + 2)
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        assert!(matches!(
            guard
                .check(
                    room(),
                    RoomOperationId::from_bytes([9; 32]),
                    requester(3),
                    Some(solved),
                    now + 2
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        assert!(matches!(
            guard
                .check(room(), link(), requester(4), Some(solved), now + 2)
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        for _ in 0..WORK_TRIGGER_ASKS + 2 {
            ask(&guard, 3, now + 3);
        }
        assert!(
            matches!(guard.check(room(), link(), requester(3), Some(solved), now + 4).unwrap(), WorkCheck::Verify { bits: needed, .. } if needed > bits)
        );
        assert!(matches!(
            guard
                .check(
                    room(),
                    link(),
                    requester(3),
                    Some(solved),
                    now + VERIFICATION_WINDOW_MS
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        assert!(guard.lock().verified.is_empty());
    }

    #[test]
    fn verified_work_cache_is_bounded_and_expires_at_the_window_edge() {
        let guard = JoinGuard::default();
        let now = 10 * SEED_PERIOD_MS;
        let seed = ask(&guard, 3, now).seed;
        let solved = RoomJoinLinkWork {
            seed,
            work: RequestWork { nonce: [3; 16] },
        };
        for n in 0..=VERIFICATIONS_PER_WINDOW {
            let mut id = [7; 32];
            id[..8].copy_from_slice(&(n as u64).to_le_bytes());
            guard.remember_verified(
                room(),
                link(),
                AccountId::from_bytes(id),
                solved,
                CALM_JOIN_WORK_BITS,
                now,
            );
        }
        assert_eq!(guard.lock().verified.len(), VERIFICATIONS_PER_WINDOW);
        guard
            .check(
                room(),
                link(),
                requester(3),
                None,
                now + VERIFICATION_WINDOW_MS,
            )
            .unwrap();
        assert!(guard.lock().verified.is_empty());
    }

    #[test]
    fn verifications_are_rate_limited_per_requester_and_in_all() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let seed = ask(&guard, 3, start).seed;
        let work = Some(RoomJoinLinkWork {
            seed,
            work: RequestWork { nonce: [7; 16] },
        });
        let check = |byte, now_ms| guard.check(room(), link(), requester(byte), work, now_ms);
        for _ in 0..VERIFICATIONS_PER_REQUESTER {
            assert!(matches!(check(3, start).unwrap(), WorkCheck::Verify { .. }));
        }
        assert_eq!(check(3, start).unwrap(), WorkCheck::Busy);
        assert!(matches!(
            check(3, start + MINUTE_MS).unwrap(),
            WorkCheck::Verify { .. }
        ));
        let later = start + 2 * MINUTE_MS;
        let mut spent = 0;
        for byte in 10..=u8::MAX {
            for _ in 0..VERIFICATIONS_PER_REQUESTER {
                if matches!(check(byte, later).unwrap(), WorkCheck::Verify { .. }) {
                    spent += 1;
                }
            }
        }
        assert_eq!(spent, VERIFICATIONS_PER_WINDOW);
    }

    /// M12: garbage proofs flood one Space from many accounts. Each failing
    /// account loses its minute there; once the failures all Spaces may cost
    /// are spent, the flooded Space verifies nothing more, while another
    /// Space, with no failed proof, still verifies its joiner. The next
    /// minute the flooded Space verifies again.
    #[test]
    fn garbage_proofs_starve_only_the_space_they_are_sent_to() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let flooded = room();
        let clean = RoomId::from_bytes([4; 32]);
        let work = |room_id| {
            let seed = match guard
                .check(room_id, link(), requester(1), None, start)
                .unwrap()
            {
                WorkCheck::Ask(ask) => ask.seed,
                other => panic!("expected an ask, got {other:?}"),
            };
            Some(RoomJoinLinkWork {
                seed,
                work: RequestWork { nonce: [7; 16] },
            })
        };
        let flooded_work = work(flooded);
        let clean_work = work(clean);
        let check = |room_id, byte, work| {
            guard
                .check(room_id, link(), requester(byte), work, start)
                .unwrap()
        };
        let mut attackers = 0_u8;
        loop {
            attackers += 1;
            match check(flooded, attackers, flooded_work) {
                WorkCheck::Verify { .. } => guard.note_failed(flooded, requester(attackers), start),
                WorkCheck::Busy => break,
                other => panic!("unexpected {other:?}"),
            }
            // A failing account gets no second try this minute.
            assert_eq!(check(flooded, attackers, flooded_work), WorkCheck::Busy);
            assert!(usize::from(attackers) <= FAILED_VERIFICATIONS_PER_WINDOW + 1);
        }
        assert_eq!(usize::from(attackers) - 1, FAILED_VERIFICATIONS_PER_WINDOW);
        // An honest joiner of the flooded Space waits for the next minute.
        assert_eq!(check(flooded, 250, flooded_work), WorkCheck::Busy);
        // The clean Space still verifies.
        assert!(matches!(
            check(clean, 251, clean_work),
            WorkCheck::Verify { .. }
        ));
        assert!(matches!(
            guard
                .check(
                    flooded,
                    link(),
                    requester(250),
                    flooded_work,
                    start + MINUTE_MS
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
    }

    #[tokio::test]
    async fn solved_join_work_holds_for_its_requester_only() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let asked = RoomJoinLinkWorkAsk {
            bits: MAX_JOIN_WORK_BITS,
            ..ask(&guard, 3, start)
        };
        let work = solve_join_work(room(), link(), requester(3), asked)
            .await
            .unwrap();
        let verifies = |byte| match guard
            .check(room(), link(), requester(byte), Some(work), start)
            .unwrap()
        {
            WorkCheck::Verify {
                challenge, work, ..
            } => hub_crypto::verify_work(
                JoinGuard::params(),
                &challenge,
                &work.work,
                MAX_JOIN_WORK_BITS,
            )
            .unwrap(),
            other => panic!("expected a verification, got {other:?}"),
        };
        assert!(verifies(3));
        // One in 8,192 nonces makes the bits for another account by chance.
        assert!(!verifies(4));
        assert_eq!(
            solve_join_work(
                room(),
                link(),
                requester(3),
                RoomJoinLinkWorkAsk {
                    bits: MAX_JOIN_WORK_BITS + 1,
                    ..asked
                },
            )
            .await,
            Err(JoinWorkError::TooHard {
                bits: MAX_JOIN_WORK_BITS + 1
            })
        );
    }

    #[test]
    fn surge_turns_on_past_either_rate_and_ends_an_hour_after() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        for index in 0..SURGE_SHORT_JOINS {
            assert!(!guard.note_link_join(room(), start + index as u64));
        }
        assert!(!guard.in_surge(room(), start + 100));
        assert!(guard.note_link_join(room(), start + 100));
        assert!(guard.in_surge(room(), start + 100));
        // Already on: a later join extends it without turning it on again.
        assert!(!guard.note_link_join(room(), start + 200));
        assert!(guard.in_surge(room(), start + 200 + SURGE_MS - 1));
        assert!(!guard.in_surge(room(), start + 200 + SURGE_MS));
        let status = guard.status(room(), start + 300);
        assert_eq!(status.surge_until_ms, Some(start + 200 + SURGE_MS));
        assert_eq!(status.recent_joins, 12);

        // Spread out: at most ten in any ten minutes, over fifty in the hour.
        let other = RoomId::from_bytes([4; 32]);
        let spread = 6 * MINUTE_MS / 5;
        let mut turned_on = false;
        for index in 0..=SURGE_LONG_JOINS as u64 {
            turned_on |= guard.note_link_join(other, start + index * spread);
        }
        assert!(turned_on);
        assert!(guard.in_surge(other, start + SURGE_LONG_JOINS as u64 * spread));
    }
}
