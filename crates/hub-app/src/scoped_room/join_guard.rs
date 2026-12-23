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
//! on a mid-range phone), and one bit more for each doubling of the asks one
//! requester account (or one endpoint) made past [`WORK_TRIGGER_ASKS`] in the
//! last ten minutes, up to [`MAX_JOIN_WORK_BITS`] (about a minute). The level
//! is mostly the requester's own (decision 2026-11-22): only a requester that
//! keeps asking pays its full rise. A Space-wide part stays, so a flood of
//! fresh accounts still costs: the Space's level counts every ask past
//! [`SPACE_WORK_TRIGGER_ASKS`] the same way, and a requester pays at least that
//! level less [`SPACE_LEVEL_DISCOUNT`] bits, so a joiner holding a member's link
//! pays a quarter of the flood's work. A request without work is
//! answered with the difficulty and a seed (`WorkRequired`); the requester
//! solves it and asks again. The seed is this device's keyed hash of the
//! room and the hour, so it rotates by itself and a solve cannot be
//! stockpiled past the next hour; the work binds it to the room, the link
//! and the requester's account. Work for the seed of this hour or the last
//! is checked; a stale seed is answered with a fresh one. Before it runs
//! Argon2 the device spends a cheap rate check: each requester account gets
//! [`VERIFICATIONS_PER_REQUESTER`] verifications a minute in each Space, each
//! source network (a /24, a /48, or every relayed link together) a part of the
//! Space's share, so one network's fresh junk accounts never spend all of it, and
//! the whole device may start [`VERIFICATIONS_PER_WINDOW`] a minute across
//! every Space; past either the session closes `BUSY`. F2/G3: every Space
//! with live join links reserves a share of the device's minute -- `ceil(window /
//! active Spaces)`, at least [`MIN_SPACE_RESERVED`] where that fits -- so a
//! Space flooded with garbage proofs spends its own share and the leftover
//! capacity beyond every Space's reservation, never another Space's reserved
//! share. One Space may spend at most `window / (active + 1)`
//! ([`space_cap`]), at least [`MIN_SPACE_RESERVED`], so one share always
//! stays free for a Space touched later. As a known limit, a flooded Space
//! slows its own honest joiners: its cap falls as more Spaces become active,
//! and its used starts do not fall with it. A proof that fails verification
//! refuses that requester and the
//! endpoint it came from for the rest of the minute, never the Space: an
//! honest joiner of the same Space still verifies, and because a failed
//! requester or source is refused, the device's remaining starts stay for
//! requesters with no recent failure. A proof that fails only because the
//! work level rose since it was asked keeps one retry at the calm level: it
//! is answered with the fresh level, not counted as garbage, the same proof
//! gets no second such retry, and the retry costs no second device-window
//! verification. The level a requester was asked a moment before is still
//! accepted after its own retry raised it by one.
//!
//! ## Surge mode
//!
//! More than [`surge_short_joins`] joins admitted through this device's
//! links in ten minutes, or more than [`surge_long_joins`] in an hour, turn
//! surge mode on for the Space. Both grow slowly with the Space:
//! [`SURGE_SHORT_JOINS`] plus one per 250 members, and [`SURGE_LONG_JOINS`]
//! plus one per 50, so a 5,000-member Space takes 30 joins in ten minutes and
//! 150 in an hour (3% growth an hour through one device's links, a large
//! organic burst) before it queues them; a bigger wave is the shape of a leaked
//! link, and approval is the right answer to it. For an hour after the last
//! such join, every
//! link join waits for approval like a request under the approval policy,
//! and the Space's settings show the surge. A surge only queues joins; it
//! removes nobody.
//!
//! Everything is in memory and bounded: per Space at most [`ASKS_KEPT`] asks,
//! [`JOINS_KEPT`] join times and a verification book of one minute, at
//! most [`ROOMS_KEPT`] Spaces, and a device-wide verification book of one
//! minute.

use std::{
    collections::{BTreeMap, VecDeque},
    net::IpAddr,
    sync::{
        Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_core::{
    ids::{AccountId, IrohEndpointId, RoomId, RoomOperationId},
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
/// The asks one requester (or one endpoint) makes in the last ten minutes past
/// which its work rises: an honest joiner asks once, and again after a stale
/// seed or a dropped connection.
pub const WORK_TRIGGER_ASKS: usize = 3;
/// The asks of every requester together in the last ten minutes past which the
/// Space's level rises.
pub const SPACE_WORK_TRIGGER_ASKS: usize = 10;
/// The bits a requester's floor sits below the Space's level.
pub const SPACE_LEVEL_DISCOUNT: u8 = 2;
/// The least link joins in ten minutes past which surge mode turns on.
pub const SURGE_SHORT_JOINS: usize = 10;
/// The least link joins in an hour past which surge mode turns on.
pub const SURGE_LONG_JOINS: usize = 50;
/// How long surge mode lasts after the last join that turned it on.
pub const SURGE_MS: u64 = 60 * 60 * 1_000;
/// Verifications one requester account gets per minute in one Space.
pub const VERIFICATIONS_PER_REQUESTER: u8 = 4;
/// Verifications all Spaces together may start per minute: the device-wide
/// Argon2 ceiling.
pub const VERIFICATIONS_PER_WINDOW: usize = 120;
/// F2: the least share of a window a Space with live join links reserves,
/// where the active Spaces leave room for it.
const MIN_SPACE_RESERVED: usize = 8;
const SHORT_WINDOW_MS: u64 = 10 * 60 * 1_000;
const LONG_WINDOW_MS: u64 = 60 * 60 * 1_000;
const SEED_PERIOD_MS: u64 = 60 * 60 * 1_000;
const VERIFICATION_WINDOW_MS: u64 = 60_000;
const SEED_CONTEXT: &str = "hub.join-link-work-seed.v1";
/// Asks kept per Space: more than any level counts.
const ASKS_KEPT: usize = 256;
/// Join times kept per Space: enough to see the hour's trigger of the largest Space.
const JOINS_KEPT: usize = SURGE_LONG_JOINS + hub_core::limits::MAX_SPACE_MEMBERS / 50 + 1;

/// Link joins in ten minutes past which surge mode turns on in a Space of
/// `members`: [`SURGE_SHORT_JOINS`] plus one per 250 members (see the module doc).
#[must_use]
pub fn surge_short_joins(members: usize) -> usize {
    SURGE_SHORT_JOINS + members.min(hub_core::limits::MAX_SPACE_MEMBERS) / 250
}

/// Link joins in an hour past which surge mode turns on in a Space of
/// `members`: [`SURGE_LONG_JOINS`] plus one per 50 members (see the module doc).
#[must_use]
pub fn surge_long_joins(members: usize) -> usize {
    SURGE_LONG_JOINS + members.min(hub_core::limits::MAX_SPACE_MEMBERS) / 50
}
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
    /// Verifications started this minute, all Spaces together.
    verifications: Window,
    /// Of those, the starts beyond their Space's reserved share.
    shared_used: usize,
    /// Requesters whose proof failed this minute; their next request is
    /// refused until it ends.
    failed_requesters: BTreeMap<AccountId, u64>,
    /// Endpoints whose proof failed this minute, likewise.
    failed_sources: BTreeMap<IrohEndpointId, u64>,
    /// The proofs that used their one level-rise retry, and when it ends.
    level_retries: BTreeMap<LevelRetryKey, u64>,
    verified: BTreeMap<(RoomId, RoomOperationId, AccountId, RoomJoinLinkWorkSeed), VerifiedWork>,
}

/// One proof that used its one retry after the work level rose.
type LevelRetryKey = (
    RoomId,
    RoomOperationId,
    AccountId,
    RoomJoinLinkWorkSeed,
    [u8; 16],
);

/// One ask: when, by which requester, from which endpoint.
type Ask = (u64, AccountId, IrohEndpointId);

#[derive(Default)]
struct RoomGuard {
    asks: VecDeque<Ask>,
    joins: VecDeque<u64>,
    surge_until_ms: u64,
    touched_ms: u64,
    verifications: Verifications,
}

/// F2: the share of [`VERIFICATIONS_PER_WINDOW`] each of `active` Spaces
/// reserves, at least [`MIN_SPACE_RESERVED`] where the shares fit together.
fn space_reserve(active: usize) -> usize {
    let active = active.max(1);
    let fair = VERIFICATIONS_PER_WINDOW
        .div_ceil(active)
        .max(MIN_SPACE_RESERVED);
    if fair.saturating_mul(active) <= VERIFICATIONS_PER_WINDOW {
        fair
    } else {
        (VERIFICATIONS_PER_WINDOW / active).max(1)
    }
}

/// G3: the most one Space may spend in a window, `VERIFICATIONS_PER_WINDOW /
/// (active + 1)`, at least [`MIN_SPACE_RESERVED`]; the extra share always
/// stays free for a Space touched later.
fn space_cap(active: usize) -> usize {
    (VERIFICATIONS_PER_WINDOW / active.saturating_add(1)).max(MIN_SPACE_RESERVED)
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
    by_requester: BTreeMap<AccountId, u8>,
    /// What each source group spent of the Space's share (see [`SourceGroup`]).
    by_group: BTreeMap<SourceGroup, usize>,
}

/// Where a join came from, for the Space's verification share: fresh accounts and endpoint
/// keys cost nothing, so one network's junk proofs spend its own part of the Space's share,
/// never the whole of it, and honest joiners from elsewhere still verify. A direct link groups
/// by its address's /24 (IPv4) or /48 (IPv6); relayed links carry no address of their own and
/// share one group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SourceGroup {
    V4([u8; 3]),
    V6([u8; 6]),
    Relayed,
}

impl SourceGroup {
    fn of(source_ip: Option<IpAddr>) -> Self {
        match source_ip {
            Some(IpAddr::V4(address)) => {
                let [a, b, c, _] = address.octets();
                Self::V4([a, b, c])
            }
            Some(IpAddr::V6(address)) => {
                let octets = address.octets();
                match address.to_ipv4_mapped() {
                    Some(mapped) => Self::of(Some(IpAddr::V4(mapped))),
                    None => Self::V6(octets[..6].try_into().expect("fixed prefix")),
                }
            }
            None => Self::Relayed,
        }
    }

    /// The most of a Space's `cap` verifications this group may spend in one window: a
    /// quarter for one network, half for every relayed link together, and never less than
    /// one requester's own rate.
    fn share(self, cap: usize) -> usize {
        let part = match self {
            Self::Relayed => cap / 2,
            Self::V4(_) | Self::V6(_) => cap / 4,
        };
        part.max(usize::from(VERIFICATIONS_PER_REQUESTER))
    }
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
    /// Run one evaluation: the work holds when it makes `bits`. R4: when
    /// `retry_bits` is set, a failure may also be checked there -- the calm
    /// level it was asked before the level rose -- for its one retry.
    Verify {
        challenge: WorkChallenge,
        work: RoomJoinLinkWork,
        bits: u8,
        retry_bits: Option<u8>,
    },
}

/// What the Space's settings show of the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedJoinGuardStatus {
    /// The most work a link join through this device is asked now: the calm
    /// level, or the level of the requester that asked most.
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
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        requester: AccountId,
        source: IrohEndpointId,
        source_ip: Option<IpAddr>,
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
        state.prune_refusals(now_ms);
        let Some(work) = accepted_seed else {
            let room = state.room(room_id, now_ms);
            push_bounded(&mut room.asks, (now_ms, requester, source), ASKS_KEPT);
            let bits = room.work_bits(requester, source, now_ms);
            return Ok(WorkCheck::Ask(RoomJoinLinkWorkAsk {
                bits,
                seed: current,
            }));
        };
        let asked = state
            .room(room_id, now_ms)
            .work_bits(requester, source, now_ms);
        let bits = asked.saturating_sub(1).max(CALM_JOIN_WORK_BITS);
        if state
            .verified
            .get(&(room_id, link_operation_id, requester, work.seed))
            .is_some_and(|entry| entry.nonce == work.work.nonce && entry.bits >= bits)
        {
            return Ok(WorkCheck::Verified);
        }
        if state.refuses(requester, source) {
            return Ok(WorkCheck::Busy);
        }
        if state.verifications.roll(now_ms) {
            state.shared_used = 0;
        }
        if state.verifications.count >= VERIFICATIONS_PER_WINDOW {
            return Ok(WorkCheck::Busy);
        }
        // F2: the Space may spend its own reservation, then only the global
        // leftover capacity beyond every active Space's reservation -- never
        // another Space's reserved share.
        let active = state.active_spaces(now_ms).max(1);
        let cap = space_cap(active);
        let reserve = space_reserve(active).min(cap);
        let shared = VERIFICATIONS_PER_WINDOW.saturating_sub(reserve.saturating_mul(active));
        let shared_used = state.shared_used;
        let room = state.room(room_id, now_ms);
        room.verifications.roll(now_ms);
        if room.verifications.window.count >= cap {
            return Ok(WorkCheck::Busy);
        }
        let within_reserve = room.verifications.window.count < reserve;
        if !within_reserve && shared_used >= shared {
            return Ok(WorkCheck::Busy);
        }
        // The Space's share is charged by source group before any Argon2 runs, so one
        // network's junk proofs never spend the whole of it.
        let group = SourceGroup::of(source_ip);
        if !room
            .verifications
            .take(requester, group, group.share(cap), now_ms)
        {
            return Ok(WorkCheck::Busy);
        }
        if !within_reserve {
            state.shared_used += 1;
        }
        state.verifications.count += 1;
        Ok(WorkCheck::Verify {
            challenge: join_link_work_challenge(&work.seed, room_id, link_operation_id, requester),
            work,
            bits,
            retry_bits: (bits > CALM_JOIN_WORK_BITS).then_some(CALM_JOIN_WORK_BITS),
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
    /// failed: that requester and the endpoint it came from are refused for
    /// the rest of the minute, never the Space.
    pub(super) fn note_failed(&self, requester: AccountId, source: IrohEndpointId, now_ms: u64) {
        let mut state = self.lock();
        state.prune_refusals(now_ms);
        let until = now_ms.saturating_add(VERIFICATION_WINDOW_MS);
        state.failed_requesters.insert(requester, until);
        state.failed_sources.insert(source, until);
    }

    /// R4/F6: reserves the one level-rise retry for `work`, false when this
    /// proof used it already. The retry is part of the one verification this
    /// request already spent, so it costs no second device-window start.
    pub(super) fn reserve_level_retry(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        requester: AccountId,
        work: &RoomJoinLinkWork,
        now_ms: u64,
    ) -> bool {
        let mut state = self.lock();
        state.prune_refusals(now_ms);
        let key = (
            room_id,
            link_operation_id,
            requester,
            work.seed,
            work.work.nonce,
        );
        if state.level_retries.contains_key(&key) {
            return false;
        }
        let until = now_ms.saturating_add(VERIFICATION_WINDOW_MS);
        while state.level_retries.len() >= VERIFICATIONS_PER_WINDOW
            && let Some(oldest) = state
                .level_retries
                .iter()
                .min_by_key(|(_, until)| **until)
                .map(|(key, _)| *key)
        {
            state.level_retries.remove(&oldest);
        }
        state.level_retries.insert(key, until);
        true
    }

    /// Notes one join admitted through a link of this device in `room_id`, a
    /// Space of `members` live members; true when it turned surge mode on.
    pub(super) fn note_link_join(&self, room_id: RoomId, members: usize, now_ms: u64) -> bool {
        let mut state = self.lock();
        let room = state.room(room_id, now_ms);
        push_bounded(&mut room.joins, now_ms, JOINS_KEPT);
        let was_on = room.surge_until_ms > now_ms;
        let short = count_since(&room.joins, now_ms.saturating_sub(SHORT_WINDOW_MS));
        let long = count_since(&room.joins, now_ms.saturating_sub(LONG_WINDOW_MS));
        if short > surge_short_joins(members) || long > surge_long_joins(members) {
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

    /// Test-only: the verifications started in the current minute, all
    /// Spaces together.
    #[cfg(test)]
    pub(super) fn verifications(&self) -> usize {
        self.lock().verifications.count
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
            work_bits: room.highest_work_bits(now_ms),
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
    /// F2: the Spaces touched in the current verification window -- those
    /// with live join links -- each holding a reserved share.
    fn active_spaces(&self, now_ms: u64) -> usize {
        self.rooms
            .values()
            .filter(|room| now_ms.saturating_sub(room.touched_ms) < VERIFICATION_WINDOW_MS)
            .count()
    }

    /// Forgets failure refusals and level retries whose minute ended.
    fn prune_refusals(&mut self, now_ms: u64) {
        self.failed_requesters.retain(|_, until| now_ms < *until);
        self.failed_sources.retain(|_, until| now_ms < *until);
        self.level_retries.retain(|_, until| now_ms < *until);
    }

    /// Whether this requester or source failed a proof this minute.
    fn refuses(&self, requester: AccountId, source: IrohEndpointId) -> bool {
        self.failed_requesters.contains_key(&requester) || self.failed_sources.contains_key(&source)
    }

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
    /// The asks of the last ten minutes, newest first.
    fn recent_asks(&self, now_ms: u64) -> impl Iterator<Item = &Ask> {
        let since = now_ms.saturating_sub(SHORT_WINDOW_MS);
        self.asks.iter().rev().take_while(move |ask| ask.0 >= since)
    }

    /// The Space-wide level: every ask of the last ten minutes past
    /// [`SPACE_WORK_TRIGGER_ASKS`].
    fn space_bits(&self, now_ms: u64) -> u8 {
        level(self.recent_asks(now_ms).count(), SPACE_WORK_TRIGGER_ASKS)
    }

    /// The floor every requester pays: the Space's level less
    /// [`SPACE_LEVEL_DISCOUNT`], at least calm.
    fn space_floor(&self, now_ms: u64) -> u8 {
        self.space_bits(now_ms)
            .saturating_sub(SPACE_LEVEL_DISCOUNT)
            .max(CALM_JOIN_WORK_BITS)
    }

    /// The work `requester` at `source` is asked now: calm, then a bit per
    /// doubling of its own asks (by account or endpoint) past the trigger, and
    /// never below the Space's floor.
    fn work_bits(&self, requester: AccountId, source: IrohEndpointId, now_ms: u64) -> u8 {
        let asks = self
            .recent_asks(now_ms)
            .filter(|(_, account, endpoint)| *account == requester || *endpoint == source)
            .count();
        level(asks, WORK_TRIGGER_ASKS).max(self.space_floor(now_ms))
    }

    /// The level of the requester or endpoint that asked most in the last ten
    /// minutes; calm without asks.
    fn highest_work_bits(&self, now_ms: u64) -> u8 {
        let mut by_requester = BTreeMap::<AccountId, usize>::new();
        let mut by_source = BTreeMap::<IrohEndpointId, usize>::new();
        for (_, requester, source) in self.recent_asks(now_ms) {
            *by_requester.entry(*requester).or_default() += 1;
            *by_source.entry(*source).or_default() += 1;
        }
        let most = by_requester
            .values()
            .chain(by_source.values())
            .copied()
            .max()
            .unwrap_or(0);
        level(most, WORK_TRIGGER_ASKS).max(self.space_floor(now_ms))
    }
}

/// The work asked after `asks` asks in ten minutes: calm up to `trigger`,
/// then a bit per doubling of the excess, never past the cap.
fn level(asks: usize, trigger: usize) -> u8 {
    let Some(excess) = asks.checked_sub(trigger).filter(|excess| *excess > 0) else {
        return CALM_JOIN_WORK_BITS;
    };
    let doublings = usize::BITS - excess.leading_zeros();
    let raised = u32::from(CALM_JOIN_WORK_BITS).saturating_add(doublings);
    u8::try_from(raised)
        .unwrap_or(MAX_JOIN_WORK_BITS)
        .min(MAX_JOIN_WORK_BITS)
}

impl Verifications {
    /// Starts a new window at `now_ms` once the last one ended.
    fn roll(&mut self, now_ms: u64) {
        if self.window.roll(now_ms) {
            self.by_requester.clear();
            self.by_group.clear();
        }
    }

    /// Spends one verification of `requester` from `group`, false past the requester's rate
    /// in this Space or past the group's `share`. A requester or group enters the book only
    /// with a verification, so each holds at most [`VERIFICATIONS_PER_WINDOW`] entries.
    fn take(
        &mut self,
        requester: AccountId,
        group: SourceGroup,
        share: usize,
        now_ms: u64,
    ) -> bool {
        self.roll(now_ms);
        if self
            .by_group
            .get(&group)
            .is_some_and(|spent| *spent >= share)
            || self
                .by_requester
                .get(&requester)
                .is_some_and(|spent| *spent >= VERIFICATIONS_PER_REQUESTER)
        {
            return false;
        }
        *self.by_requester.entry(requester).or_default() += 1;
        *self.by_group.entry(group).or_default() += 1;
        self.window.count += 1;
        true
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

/// Appends `entry`, dropping the oldest past `kept`.
fn push_bounded<T>(entries: &mut VecDeque<T>, entry: T, kept: usize) {
    if entries.len() >= kept {
        entries.pop_front();
    }
    entries.push_back(entry);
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

    fn source(byte: u8) -> IrohEndpointId {
        IrohEndpointId::from_bytes([byte; 32])
    }

    impl JoinGuard {
        /// [`JoinGuard::check`] for a join from `source`'s own network: each test endpoint
        /// dials from a /24 of its own.
        fn check_test(
            &self,
            room_id: RoomId,
            link_operation_id: RoomOperationId,
            requester: AccountId,
            source: IrohEndpointId,
            work: Option<RoomJoinLinkWork>,
            now_ms: u64,
        ) -> Result<WorkCheck, JoinGuardEntropyError> {
            let network = source.as_bytes()[0];
            self.check(
                room_id,
                link_operation_id,
                requester,
                source,
                Some(IpAddr::from([10, network, 0, 1])),
                work,
                now_ms,
            )
        }
    }

    fn ask(guard: &JoinGuard, byte: u8, now_ms: u64) -> RoomJoinLinkWorkAsk {
        match guard
            .check_test(room(), link(), requester(byte), source(byte), None, now_ms)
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
                .check_test(room(), link(), requester(3), source(3), Some(work), now_ms)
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
            .check_test(
                RoomId::from_bytes([9; 32]),
                link(),
                requester(3),
                source(3),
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
            ..
        } = guard
            .check_test(room(), link(), requester(3), source(3), Some(solved), now)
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
                    .check_test(
                        room(),
                        link(),
                        requester(3),
                        source(3),
                        Some(solved),
                        now + 1
                    )
                    .unwrap(),
                WorkCheck::Verified
            );
        }
        assert_eq!(guard.verifications(), 1);
        let mut changed = solved;
        changed.work.nonce[0] ^= 1;
        assert!(matches!(
            guard
                .check_test(
                    room(),
                    link(),
                    requester(3),
                    source(3),
                    Some(changed),
                    now + 2
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        assert!(matches!(
            guard
                .check_test(
                    room(),
                    RoomOperationId::from_bytes([9; 32]),
                    requester(3),
                    source(3),
                    Some(solved),
                    now + 2
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        assert!(matches!(
            guard
                .check_test(
                    room(),
                    link(),
                    requester(4),
                    source(4),
                    Some(solved),
                    now + 2
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
        for _ in 0..WORK_TRIGGER_ASKS + 2 {
            ask(&guard, 3, now + 3);
        }
        assert!(
            matches!(guard.check_test(room(), link(), requester(3), source(3), Some(solved), now + 4).unwrap(), WorkCheck::Verify { bits: needed, .. } if needed > bits)
        );
        assert!(matches!(
            guard
                .check_test(
                    room(),
                    link(),
                    requester(3),
                    source(3),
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
            .check_test(
                room(),
                link(),
                requester(3),
                source(3),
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
        let check = |byte, now_ms| {
            guard.check_test(room(), link(), requester(byte), source(byte), work, now_ms)
        };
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
        assert_eq!(spent, space_cap(1), "one Space may spend only its cap");
    }

    /// R3: garbage proofs refuse the requester and the source they came
    /// from, never the Space. A clean joiner of the flooded Space still
    /// verifies, another Space still verifies, and the failed requester is
    /// back the next minute.
    #[test]
    fn garbage_proofs_refuse_only_their_requester_and_source() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let flooded = room();
        let clean = RoomId::from_bytes([4; 32]);
        let work = |room_id| {
            let seed = match guard
                .check_test(room_id, link(), requester(1), source(1), None, start)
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
        let check = |room_id, byte, work| {
            guard
                .check_test(room_id, link(), requester(byte), source(byte), work, start)
                .unwrap()
        };
        // Thirty failing accounts spend their own minutes, leaving room in
        // the same Space and the rest of the device's minute for requesters
        // with no failure.
        for attackers in 1..=30_u8 {
            assert!(matches!(
                check(flooded, attackers, flooded_work),
                WorkCheck::Verify { .. }
            ));
            guard.note_failed(requester(attackers), source(attackers), start);
            assert_eq!(check(flooded, attackers, flooded_work), WorkCheck::Busy);
        }
        // An honest joiner of the flooded Space still verifies, and so does
        // another Space.
        assert!(matches!(
            check(flooded, 250, flooded_work),
            WorkCheck::Verify { .. }
        ));
        let clean_work = work(clean);
        assert!(matches!(
            check(clean, 251, clean_work),
            WorkCheck::Verify { .. }
        ));
        // The next minute the failed requester verifies again.
        assert!(matches!(
            guard
                .check_test(
                    flooded,
                    link(),
                    requester(1),
                    source(1),
                    flooded_work,
                    start + MINUTE_MS
                )
                .unwrap(),
            WorkCheck::Verify { .. }
        ));
    }

    /// Junk proofs from one network -- fresh accounts and endpoint keys cost nothing -- spend
    /// only that network's part of the Space's share before Argon2 runs, so an honest joiner
    /// from elsewhere still verifies in the same minute.
    #[test]
    fn one_networks_junk_accounts_never_busy_honest_joiners() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let flooded = room();
        let seed = match guard
            .check_test(flooded, link(), requester(1), source(1), None, start)
            .unwrap()
        {
            WorkCheck::Ask(ask) => ask.seed,
            other => panic!("expected an ask, got {other:?}"),
        };
        let junk = Some(RoomJoinLinkWork {
            seed,
            work: RequestWork { nonce: [7; 16] },
        });
        let host = Some(IpAddr::from([203, 0, 113, 9]));
        let mut verified = 0;
        for byte in 10..130_u8 {
            let address = [203, 0, 113, byte];
            match guard
                .check(
                    flooded,
                    link(),
                    requester(byte),
                    source(byte),
                    Some(IpAddr::from(address)),
                    junk,
                    start,
                )
                .unwrap()
            {
                WorkCheck::Verify { .. } => {
                    guard.note_failed(requester(byte), source(byte), start);
                    verified += 1;
                }
                WorkCheck::Busy => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(verified, SourceGroup::of(host).share(space_cap(1)));
        assert!(verified < space_cap(1));
        assert!(
            matches!(
                guard
                    .check(
                        flooded,
                        link(),
                        requester(250),
                        source(250),
                        Some(IpAddr::from([198, 51, 100, 7])),
                        junk,
                        start,
                    )
                    .unwrap(),
                WorkCheck::Verify { .. }
            ),
            "an honest joiner from another network was refused"
        );
    }

    /// F2: a Space flooded from fresh requester/source pairs can spend only
    /// its own reserved share of the device's minute; an honest joiner of
    /// another Space still verifies in the same minute.
    #[test]
    fn a_flooded_space_cannot_use_another_spaces_reservation() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let flooded = room();
        let clean = RoomId::from_bytes([4; 32]);
        let work = |room_id| {
            let seed = match guard
                .check_test(room_id, link(), requester(1), source(1), None, start)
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
        // The clean Space has a live join link too: both Spaces are active
        // and each holds half the window.
        assert!(matches!(
            guard
                .check_test(clean, link(), requester(2), source(2), None, start)
                .unwrap(),
            WorkCheck::Ask(_)
        ));
        let check = |room_id, byte, work| {
            guard
                .check_test(room_id, link(), requester(byte), source(byte), work, start)
                .unwrap()
        };
        let mut verified = 0;
        for byte in 10..130_u8 {
            match check(flooded, byte, flooded_work) {
                WorkCheck::Verify { .. } => {
                    guard.note_failed(requester(byte), source(byte), start);
                    verified += 1;
                }
                WorkCheck::Busy => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(verified, space_cap(2));
        assert!(
            matches!(check(clean, 250, clean_work), WorkCheck::Verify { .. }),
            "the clean Space lost its reserved share"
        );
        assert_eq!(guard.verifications(), space_cap(2) + 1);
    }

    /// G3: a Space alone when it is flooded may spend only its cap
    /// (`window / 2`); a first honest joiner of another Space, touched later
    /// in the same minute, still verifies.
    #[test]
    fn a_lone_flooded_space_spends_at_most_its_cap() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let flooded = room();
        let later = RoomId::from_bytes([4; 32]);
        let seed = match guard
            .check_test(flooded, link(), requester(1), source(1), None, start)
            .unwrap()
        {
            WorkCheck::Ask(ask) => ask.seed,
            other => panic!("expected an ask, got {other:?}"),
        };
        let flooded_work = Some(RoomJoinLinkWork {
            seed,
            work: RequestWork { nonce: [7; 16] },
        });
        let mut verified = 0;
        for byte in 10..130_u8 {
            match guard
                .check_test(
                    flooded,
                    link(),
                    requester(byte),
                    source(byte),
                    flooded_work,
                    start,
                )
                .unwrap()
            {
                WorkCheck::Verify { .. } => {
                    guard.note_failed(requester(byte), source(byte), start);
                    verified += 1;
                }
                WorkCheck::Busy => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(verified, space_cap(1));
        // Space B is touched only now, after the flood.
        let seed = match guard
            .check_test(later, link(), requester(250), source(250), None, start)
            .unwrap()
        {
            WorkCheck::Ask(ask) => ask.seed,
            other => panic!("expected an ask, got {other:?}"),
        };
        assert!(
            matches!(
                guard
                    .check_test(
                        later,
                        link(),
                        requester(251),
                        source(251),
                        Some(RoomJoinLinkWork {
                            seed,
                            work: RequestWork { nonce: [8; 16] },
                        }),
                        start,
                    )
                    .unwrap(),
                WorkCheck::Verify { .. }
            ),
            "a Space touched later got no share"
        );
    }

    /// G3: two Spaces flooded in the same minute each spend only their cap;
    /// a third Space first touched afterwards still verifies an honest joiner.
    #[test]
    fn two_flooded_spaces_leave_a_share_for_a_third() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let first = room();
        let second = RoomId::from_bytes([4; 32]);
        let third = RoomId::from_bytes([5; 32]);
        let work = |room_id| {
            let seed = match guard
                .check_test(room_id, link(), requester(1), source(1), None, start)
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
        let first_work = work(first);
        let second_work = work(second);
        let check = |room_id, byte, work| {
            guard
                .check_test(room_id, link(), requester(byte), source(byte), work, start)
                .unwrap()
        };
        for (room_id, bytes, promised) in [
            (first, 10..=60_u8, first_work),
            (second, 61..=120_u8, second_work),
        ] {
            let mut verified = 0;
            for byte in bytes {
                match check(room_id, byte, promised) {
                    WorkCheck::Verify { .. } => {
                        guard.note_failed(requester(byte), source(byte), start);
                        verified += 1;
                    }
                    WorkCheck::Busy => break,
                    other => panic!("unexpected {other:?}"),
                }
            }
            assert_eq!(verified, space_cap(2));
        }
        // The third Space arrives after both floods.
        let third_work = work(third);
        assert!(matches!(
            check(third, 250, third_work),
            WorkCheck::Verify { .. }
        ));
    }

    /// R3: the Argon2 ceiling is the device's, across every Space.
    #[test]
    fn verifications_stop_at_the_device_wide_ceiling() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let mut spent = 0;
        for room_index in 0..3_u8 {
            let room_id = RoomId::from_bytes([room_index + 1; 32]);
            let work = match guard
                .check_test(room_id, link(), requester(1), source(1), None, start)
                .unwrap()
            {
                WorkCheck::Ask(ask) => Some(RoomJoinLinkWork {
                    seed: ask.seed,
                    work: RequestWork { nonce: [7; 16] },
                }),
                other => panic!("expected an ask, got {other:?}"),
            };
            for byte in 10..=80 {
                if matches!(
                    guard
                        .check_test(room_id, link(), requester(byte), source(byte), work, start)
                        .unwrap(),
                    WorkCheck::Verify { .. }
                ) {
                    spent += 1;
                }
            }
        }
        assert_eq!(spent, VERIFICATIONS_PER_WINDOW);
    }

    /// R4: a proof that only fails because the level rose keeps one retry
    /// and is not counted as garbage.
    #[tokio::test]
    async fn a_level_rise_failure_keeps_one_retry_and_is_not_garbage() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        let asked = RoomJoinLinkWorkAsk {
            bits: CALM_JOIN_WORK_BITS,
            ..ask(&guard, 3, start)
        };
        let work = solve_join_work(room(), link(), requester(3), asked)
            .await
            .unwrap();
        for _ in 0..WORK_TRIGGER_ASKS + 4 {
            ask(&guard, 3, start + 1);
        }
        let WorkCheck::Verify {
            bits, retry_bits, ..
        } = guard
            .check_test(
                room(),
                link(),
                requester(3),
                source(3),
                Some(work),
                start + 2,
            )
            .unwrap()
        else {
            panic!("the proof must be verified");
        };
        assert!(bits > CALM_JOIN_WORK_BITS);
        assert_eq!(retry_bits, Some(CALM_JOIN_WORK_BITS));
        assert!(
            hub_crypto::verify_work(
                JoinGuard::params(),
                &join_link_work_challenge(&work.seed, room(), link(), requester(3)),
                &work.work,
                CALM_JOIN_WORK_BITS,
            )
            .unwrap(),
            "the proof made the level it was asked"
        );
        assert!(guard.reserve_level_retry(room(), link(), requester(3), &work, start + 2));
        assert_eq!(
            guard.verifications(),
            1,
            "the retry costs no second device-window verification"
        );
        assert!(
            !guard.reserve_level_retry(room(), link(), requester(3), &work, start + 2),
            "one retry only"
        );
        // No failure was noted: the requester may ask again at once.
        assert!(matches!(
            guard
                .check_test(room(), link(), requester(3), source(3), None, start + 3)
                .unwrap(),
            WorkCheck::Ask(_)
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
            .check_test(
                room(),
                link(),
                requester(byte),
                source(byte),
                Some(work),
                start,
            )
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

    /// Decision 2026-11-22: a flood of other requesters raises the work an honest
    /// joiner holding a member's link pays only to the Space's level less two
    /// bits; its own asks take it to the most.
    #[test]
    fn join_work_rises_per_requester_with_a_space_floor() {
        let start = 10 * SEED_PERIOD_MS;
        let calm = JoinGuard::default();
        assert_eq!(ask(&calm, 3, start).bits, CALM_JOIN_WORK_BITS);
        let guard = JoinGuard::default();
        for index in 0..200_u8 {
            ask(&guard, index.wrapping_add(10), start + u64::from(index));
        }
        let space = guard.lock().rooms[&room()].space_bits(start + 300);
        assert_eq!(space, MAX_JOIN_WORK_BITS);
        let honest = ask(&guard, 3, start + 300).bits;
        assert_eq!(honest, MAX_JOIN_WORK_BITS - SPACE_LEVEL_DISCOUNT);
        // The requester that keeps asking pays the most.
        for _ in 0..40 {
            ask(&guard, 4, start + 301);
        }
        assert_eq!(ask(&guard, 4, start + 302).bits, MAX_JOIN_WORK_BITS);
        // One endpoint cycling accounts is one asker.
        for index in 0..WORK_TRIGGER_ASKS as u8 + 2 {
            let check = guard
                .check_test(
                    room(),
                    link(),
                    requester(240 - index),
                    source(7),
                    None,
                    start + 400,
                )
                .unwrap();
            assert!(matches!(check, WorkCheck::Ask(_)));
        }
        let WorkCheck::Ask(cycled) = guard
            .check_test(room(), link(), requester(99), source(7), None, start + 401)
            .unwrap()
        else {
            panic!("expected an ask");
        };
        assert!(cycled.bits > CALM_JOIN_WORK_BITS);
        assert!(guard.status(room(), start + 402).work_bits > CALM_JOIN_WORK_BITS);
    }

    #[test]
    fn surge_thresholds_grow_slowly_with_the_space() {
        assert_eq!(surge_short_joins(0), SURGE_SHORT_JOINS);
        assert_eq!(surge_long_joins(0), SURGE_LONG_JOINS);
        assert_eq!(surge_short_joins(5_000), 30);
        assert_eq!(surge_long_joins(5_000), 150);
        assert_eq!(surge_long_joins(1_000_000), 150, "bounded by the Space cap");
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        // A 5,000-member Space takes 30 joins in ten minutes without a surge.
        for index in 0..30_u64 {
            assert!(!guard.note_link_join(room(), 5_000, start + index));
        }
        assert!(!guard.in_surge(room(), start + 30));
        assert!(guard.note_link_join(room(), 5_000, start + 31));
    }

    #[test]
    fn surge_turns_on_past_either_rate_and_ends_an_hour_after() {
        let guard = JoinGuard::default();
        let start = 10 * SEED_PERIOD_MS;
        for index in 0..SURGE_SHORT_JOINS {
            assert!(!guard.note_link_join(room(), 0, start + index as u64));
        }
        assert!(!guard.in_surge(room(), start + 100));
        assert!(guard.note_link_join(room(), 0, start + 100));
        assert!(guard.in_surge(room(), start + 100));
        // Already on: a later join extends it without turning it on again.
        assert!(!guard.note_link_join(room(), 0, start + 200));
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
            turned_on |= guard.note_link_join(other, 0, start + index * spread);
        }
        assert!(turned_on);
        assert!(guard.in_surge(other, start + SURGE_LONG_JOINS as u64 * spread));
    }
}
