//! Backlog item 7h: who may send this account a friend request, and the proof of work asked
//! of strangers (owner decision, 2026-10-07).
//!
//! ## Who may send
//!
//! An account setting of two switches, both on by default, like Discord's "Everyone" and
//! "Server members" ([`FriendRequestSources`]):
//! - people who have my code: an account that shares no Space with this one and reached it
//!   through its friend invite -- a friend code, a link or a QR code;
//! - members of Spaces we share: a current member of a Space this account is a member of.
//!   Its request is judged by this switch alone, whatever route it came by: member cards carry
//!   no friend code (owner decision R-FRIEND-1, 2026-10-06), and a co-member fetches the friend
//!   invite from this account's device over the Space session, which hands it out only while
//!   this switch is on (`account_short_codes::member_friend_invite`). US-01: a Space counts
//!   only while its members hold fewer than 32 of the requests waiting here
//!   (`scoped_room::member_profiles::SPACE_REQUEST_SHARE`), and none once the members of all
//!   shared Spaces hold 64, or all but 32 of the pending window wait in all (F3, so the last
//!   32 slots only take work); past that a member's request is a stranger's, which work still
//!   lets in.
//!
//! A request the setting does not allow is dropped on receipt the way a block drops one
//! (`friend_ingress`): acknowledged, nothing of it kept, so the sender's outcome never tells
//! the setting from any other refusal. A full pending window instead retires its oldest
//! unanswered request and admits the new peer (see `mailbox::request_admission`), so a
//! stranger fleet cannot refuse every later request for a month. The setting is kept on
//! this device in `friend-request-sources.v1`; a missing or unreadable file reads as both on,
//! so startup never depends on it.
//!
//! ## Proof of work
//!
//! A stranger is an account with no pending or accepted contact here that shares no Space
//! with this account. While more than half of the pending window
//! ([`crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS`]) is full, this device asks a
//! stranger's request for Argon2id work ([`target_work_bits`], `hub_crypto::work`): from
//! [`BASE_WORK_BITS`] (about a second) just past half to [`THIRD_QUARTER_WORK_BITS`] (about
//! four seconds) at three quarters, then up to [`MAX_WORK_BITS`] (about half a minute) over the
//! last quarter, and nothing while calm. A popular account whose real requests fill half the
//! window asks each requester a few seconds; only a window filling toward its storage bound
//! asks the most. The friend codes publish the level in their tickets' extension region
//! (`short_codes`), which is what a sender resolves before it sends; the republisher checks the
//! level as requests arrive and, while work is asked, as the account's projection changes, so it
//! falls back as the window empties.
//!
//! A request is held to the level last published, never to one no sender could have read:
//! a raised level applies [`RAISE_GRACE_MS`] after it was published, so a sender that resolved
//! the code just before still gets in, and a lowered one at once. Nothing published, nothing is
//! asked. A sender's client solves exactly the published level, and a dropped request tells the
//! sender nothing, so the level asked is the same for every stranger: a sender is never held to
//! a level it cannot read.
//!
//! Per sender (owner 2026-11-22): a receiver has no request budget of its own, so a popular
//! person receives from any number of distinct senders, and the sender pays the work. Each
//! stranger sender gets [`REQUESTS_PER_SENDER_PER_HOUR`] requests an hour and
//! [`VERIFICATIONS_PER_SENDER`] verifications a minute. A strike is a request with forged work
//! (it misses even [`BASE_WORK_BITS`]) or one over either rate; a request without work, or with
//! honest work for a lower level, is only dropped, never struck. Each strike of the UTC day
//! halves the sender's hourly requests. The counters are fixed arrays indexed by a keyed hash of
//! the sender ([`SenderCounters`]): no sender is evicted and none bypasses them; a collision only
//! makes two senders share a counter.
//!
//! Device-wide, Argon2 verifications start at most [`VERIFICATIONS_PER_MINUTE`] a minute
//! ([`VerificationGate`]); a request with work past that waits its turn instead of being
//! refused. At most [`MAX_QUEUED_VERIFICATIONS`] wait; past that the oldest waiting request of a
//! struck sender is dropped first, then the oldest of any. Free account rotation stays the real
//! Sybil problem: each fresh account still pays the work of the level published.
//!
//! ## Newcomer probation
//!
//! Item 6e's newcomer probation is the same rule as for DMs: a member on probation in a Space
//! cannot send friend requests to its members who are not already friends, and a request from
//! one does not count as from a Space we share
//! (`scoped_room::member_profiles::on_newcomer_probation`).

use std::{
    io::Write,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use hub_core::ids::AccountId;

use crate::HubApp;

/// The work asked just past half the pending window: about a second.
pub const BASE_WORK_BITS: u8 = 9;
/// The work asked at three quarters of the pending window: about four seconds.
pub const THIRD_QUARTER_WORK_BITS: u8 = BASE_WORK_BITS + 2;
/// The work asked of a full pending window: about half a minute.
pub const MAX_WORK_BITS: u8 = 14;
const _: () = assert!(THIRD_QUARTER_WORK_BITS < MAX_WORK_BITS);
/// How long after a raised level is published it applies.
pub const RAISE_GRACE_MS: u64 = 10 * 60 * 1_000;
/// Verifications one sender account gets per window.
pub const VERIFICATIONS_PER_SENDER: u16 = 4;
const VERIFICATION_WINDOW_MS: u64 = 60_000;
/// Requests one stranger sender gets here an hour without strikes (owner 2026-11-22: about 200
/// an hour per sender; the mailbox applies the same rule, with a smaller share for a new
/// account).
pub const REQUESTS_PER_SENDER_PER_HOUR: u16 = 200;
const SENDER_RATE_WINDOW_MS: u64 = 60 * 60 * 1_000;
/// The window strikes count in: one UTC day.
const STRIKE_WINDOW_MS: u64 = 24 * 60 * 60 * 1_000;
/// The counters of each per-sender array (see [`SenderCounters`]).
const COUNTER_SLOTS: usize = 4_096;
/// Argon2 verifications this device starts a minute, all senders together.
pub const VERIFICATIONS_PER_MINUTE: u32 = 120;
/// Requests with work waiting for a verification at most.
pub const MAX_QUEUED_VERIFICATIONS: usize = 256;
/// How often a waiting verification looks for its turn.
const VERIFICATION_POLL: std::time::Duration = std::time::Duration::from_millis(250);
const SOURCES_FILE: &str = "friend-request-sources.v1";
const SOURCES_MAGIC: &[u8; 6] = b"hubfr1";
const WITH_CODE: u8 = 1;
const FROM_SPACES: u8 = 2;

/// Who may send this account a friend request (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendRequestSources {
    /// People who have my code.
    pub with_code: bool,
    /// Members of Spaces we share.
    pub from_spaces: bool,
}

impl Default for FriendRequestSources {
    fn default() -> Self {
        Self {
            with_code: true,
            from_spaces: true,
        }
    }
}

/// What the setting and the level make of a new request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceVerdict {
    Admit,
    Refuse,
    /// Admitted with at least this much work.
    NeedsWork(u8),
}

impl FriendRequestSources {
    /// The verdict on a new request from an account that does (`shares_space`) or does not
    /// share a Space with this one, while `required_bits` of work are asked of strangers.
    pub(crate) const fn verdict(self, shares_space: bool, required_bits: u8) -> SourceVerdict {
        if shares_space {
            return if self.from_spaces {
                SourceVerdict::Admit
            } else {
                SourceVerdict::Refuse
            };
        }
        if !self.with_code {
            SourceVerdict::Refuse
        } else if required_bits == 0 {
            SourceVerdict::Admit
        } else {
            SourceVerdict::NeedsWork(required_bits)
        }
    }

    /// Whether the verdict can depend on a shared Space: not with both switches off (refused
    /// either way), nor with both on while no work is asked (admitted either way).
    pub(crate) const fn needs_space(self, required_bits: u8) -> bool {
        self.with_code != self.from_spaces || (self.with_code && required_bits > 0)
    }

    const fn encode(self) -> u8 {
        (if self.with_code { WITH_CODE } else { 0 })
            | (if self.from_spaces { FROM_SPACES } else { 0 })
    }

    const fn decode(flags: u8) -> Option<Self> {
        if flags & !(WITH_CODE | FROM_SPACES) != 0 {
            return None;
        }
        Some(Self {
            with_code: flags & WITH_CODE != 0,
            from_spaces: flags & FROM_SPACES != 0,
        })
    }
}

/// The work asked of a stranger with `pending` inbound requests waiting: none up to half the
/// window, then [`BASE_WORK_BITS`] rising evenly to [`THIRD_QUARTER_WORK_BITS`] at three
/// quarters, and on to [`MAX_WORK_BITS`] at the full window.
#[must_use]
pub fn target_work_bits(pending: usize) -> u8 {
    let window = crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS;
    let half = window / 2;
    let three_quarters = window - window / 4;
    if pending <= half {
        return 0;
    }
    let rise = |from: u8, to: u8, past: usize, span: usize| {
        let steps = usize::from(to - from) + 1;
        from + u8::try_from(past * steps / span)
            .unwrap_or(u8::MAX)
            .min(to - from)
    };
    if pending <= three_quarters {
        return rise(
            BASE_WORK_BITS,
            THIRD_QUARTER_WORK_BITS,
            pending - half - 1,
            three_quarters - half,
        );
    }
    let past = (pending - three_quarters - 1).min(window - three_quarters - 1);
    rise(
        THIRD_QUARTER_WORK_BITS,
        MAX_WORK_BITS,
        past,
        window - three_quarters,
    )
}

/// One per-sender counter: its window and the count taken in it.
#[derive(Clone, Copy, Debug, Default)]
struct CounterSlot {
    window: u64,
    count: u16,
}

/// Per-sender counts in fixed windows, kept in [`COUNTER_SLOTS`] counters indexed by a keyed
/// hash of the sender: a fixed footprint, no eviction and no bypass whatever the number of
/// senders. Two senders whose hashes collide share a counter, which can only make them stricter.
/// The key is this process's own, so no sender can pick an account that collides on purpose.
pub(crate) struct SenderCounters {
    key: [u8; 32],
    window_ms: u64,
    slots: Box<[CounterSlot]>,
}

impl SenderCounters {
    fn new(window_ms: u64) -> Self {
        let mut key = [0_u8; 32];
        if hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut key).is_err() {
            tracing::warn!("friend request counters: no entropy; an unkeyed hash spreads senders");
        }
        Self {
            key,
            window_ms,
            slots: vec![CounterSlot::default(); COUNTER_SLOTS].into_boxed_slice(),
        }
    }

    fn slot(&mut self, sender: AccountId, now_ms: u64) -> &mut CounterSlot {
        let hash = blake3::keyed_hash(&self.key, sender.as_bytes());
        let mut index = [0_u8; 8];
        index.copy_from_slice(&hash.as_bytes()[..8]);
        let index = (u64::from_le_bytes(index) % COUNTER_SLOTS as u64) as usize;
        let window = now_ms / self.window_ms;
        let slot = &mut self.slots[index];
        if slot.window != window {
            *slot = CounterSlot { window, count: 0 };
        }
        slot
    }

    /// `sender`'s count in the window of `now_ms`.
    fn count(&mut self, sender: AccountId, now_ms: u64) -> u16 {
        self.slot(sender, now_ms).count
    }

    /// Takes one of `limit` for `sender` at `now_ms`; whether one was left.
    fn take(&mut self, sender: AccountId, now_ms: u64, limit: u16) -> bool {
        let slot = self.slot(sender, now_ms);
        if slot.count >= limit {
            return false;
        }
        slot.count += 1;
        true
    }

    /// Counts one more for `sender` at `now_ms`.
    fn add(&mut self, sender: AccountId, now_ms: u64) {
        let slot = self.slot(sender, now_ms);
        slot.count = slot.count.saturating_add(1);
    }
}

/// The requests an hour a stranger sender with `strikes` today gets: halved by each strike, at
/// least one.
#[must_use]
pub fn sender_requests_per_hour(strikes: u16) -> u16 {
    (REQUESTS_PER_SENDER_PER_HOUR >> strikes.min(15)).max(1)
}

/// The device-wide verification rate (see the module doc): a token bucket of
/// [`VERIFICATIONS_PER_MINUTE`] and a bounded queue of the requests waiting for a token.
pub(crate) struct VerificationGate {
    state: Mutex<GateState>,
}

struct GateState {
    tokens: u32,
    refilled_at: tokio::time::Instant,
    next_id: u64,
    /// The waiting requests in arrival order, and whether each one's sender is struck.
    waiting: std::collections::VecDeque<(u64, bool)>,
    /// Waiting requests that were dropped to make room; each learns it on its next look.
    dropped: std::collections::BTreeSet<u64>,
}

impl Default for VerificationGate {
    fn default() -> Self {
        Self {
            state: Mutex::new(GateState {
                tokens: VERIFICATIONS_PER_MINUTE,
                refilled_at: tokio::time::Instant::now(),
                next_id: 0,
                waiting: std::collections::VecDeque::new(),
                dropped: std::collections::BTreeSet::new(),
            }),
        }
    }
}

impl GateState {
    fn refill(&mut self) {
        let now = tokio::time::Instant::now();
        let elapsed = now.saturating_duration_since(self.refilled_at).as_millis();
        let earned = elapsed * u128::from(VERIFICATIONS_PER_MINUTE) / 60_000;
        if earned > 0 {
            self.tokens = self
                .tokens
                .saturating_add(u32::try_from(earned).unwrap_or(u32::MAX))
                .min(VERIFICATIONS_PER_MINUTE);
            self.refilled_at = now;
        }
    }
}

impl VerificationGate {
    /// Waits for one verification start; false when this request was dropped from a full
    /// queue (or, `struck`, never queued past one).
    pub(crate) async fn admit(&self, struck: bool) -> bool {
        let id = {
            let mut state = lock(&self.state);
            state.refill();
            if state.waiting.is_empty() && state.tokens > 0 {
                state.tokens -= 1;
                return true;
            }
            if state.waiting.len() >= MAX_QUEUED_VERIFICATIONS {
                let victim = state
                    .waiting
                    .iter()
                    .position(|(_, waiting_struck)| *waiting_struck)
                    .or((!struck).then_some(0));
                let Some(victim) = victim else {
                    return false;
                };
                if let Some((dropped, _)) = state.waiting.remove(victim) {
                    state.dropped.insert(dropped);
                }
            }
            let id = state.next_id;
            state.next_id = state.next_id.wrapping_add(1);
            state.waiting.push_back((id, struck));
            id
        };
        loop {
            tokio::time::sleep(VERIFICATION_POLL).await;
            let mut state = lock(&self.state);
            if state.dropped.remove(&id) {
                return false;
            }
            state.refill();
            if state.waiting.front().is_some_and(|(front, _)| *front == id) && state.tokens > 0 {
                state.waiting.pop_front();
                state.tokens -= 1;
                return true;
            }
        }
    }
}

/// The levels the friend codes published (see the module doc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PublishedWork {
    current: u8,
    previous: u8,
    raised_at_ms: u64,
}

impl PublishedWork {
    /// The codes now publish `bits`, as of `now_ms`.
    pub(crate) fn published(&mut self, bits: u8, now_ms: u64) {
        if bits == self.current {
            return;
        }
        let required = self.required(now_ms);
        if bits > self.current {
            self.raised_at_ms = now_ms;
            self.previous = required;
        } else {
            self.previous = required.min(bits);
        }
        self.current = bits;
    }

    /// The level a request received at `now_ms` is held to.
    pub(crate) const fn required(&self, now_ms: u64) -> u8 {
        if now_ms < self.raised_at_ms.saturating_add(RAISE_GRACE_MS) {
            self.previous
        } else {
            self.current
        }
    }

    pub(crate) const fn current(&self) -> u8 {
        self.current
    }
}

/// This app's request setting, read from disk once, and the work state.
pub(crate) struct FriendRequestPolicyState {
    sources: Mutex<Option<FriendRequestSources>>,
    published: Mutex<PublishedWork>,
    verifications: Mutex<SenderCounters>,
    requests: Mutex<SenderCounters>,
    strikes: Mutex<SenderCounters>,
    gate: VerificationGate,
    level_changed: tokio::sync::Notify,
}

impl Default for FriendRequestPolicyState {
    fn default() -> Self {
        Self {
            sources: Mutex::default(),
            published: Mutex::default(),
            verifications: Mutex::new(SenderCounters::new(VERIFICATION_WINDOW_MS)),
            requests: Mutex::new(SenderCounters::new(SENDER_RATE_WINDOW_MS)),
            strikes: Mutex::new(SenderCounters::new(STRIKE_WINDOW_MS)),
            gate: VerificationGate::default(),
            level_changed: tokio::sync::Notify::new(),
        }
    }
}

impl HubApp {
    /// Who may send this account a friend request (see the module doc).
    #[must_use]
    pub fn friend_request_sources(&self) -> FriendRequestSources {
        let mut sources = lock(&self.friend_request_policy.sources);
        *sources.get_or_insert_with(|| read_sources(&self.data_dir().join(SOURCES_FILE)))
    }

    /// Keeps `sources` as who may send this account a friend request; it applies to the next
    /// request received.
    pub fn set_friend_request_sources(
        &self,
        sources: FriendRequestSources,
    ) -> Result<(), FriendRequestSourcesError> {
        let mut kept = lock(&self.friend_request_policy.sources);
        write_sources(&self.data_dir().join(SOURCES_FILE), sources)?;
        *kept = Some(sources);
        Ok(())
    }

    /// The friend codes published `bits` of work as of `now_ms`; the friend codes call this as
    /// they publish, and a request is held to it (see the module doc).
    pub fn note_friend_request_work_published(&self, bits: u8, now_ms: u64) {
        lock(&self.friend_request_policy.published).published(bits, now_ms);
    }

    /// The work a stranger's request received at `now_ms` is held to: the level published.
    pub(crate) fn required_friend_request_work_bits(&self, now_ms: u64) -> u8 {
        lock(&self.friend_request_policy.published).required(now_ms)
    }

    /// Counts one strike of `sender` at `now_ms`: forged work or a request over its rate.
    pub(crate) fn strike_friend_request_sender(&self, sender: AccountId, now_ms: u64) {
        lock(&self.friend_request_policy.strikes).add(sender, now_ms);
    }

    /// Whether `sender` has a strike today.
    pub(crate) fn friend_request_sender_struck(&self, sender: AccountId, now_ms: u64) -> bool {
        lock(&self.friend_request_policy.strikes).count(sender, now_ms) > 0
    }

    /// Waits for a device-wide verification start for a request with work from a sender that
    /// is (`struck`) or is not struck; false when it was dropped from the full queue.
    pub(crate) async fn admit_friend_request_verification(&self, struck: bool) -> bool {
        self.friend_request_policy.gate.admit(struck).await
    }

    /// The device-wide verification starts left, as last counted (no refill), for tests.
    #[cfg(test)]
    pub(crate) fn friend_request_verification_starts_left(&self) -> u32 {
        lock(&self.friend_request_policy.gate.state).tokens
    }

    /// The work the friend codes last published.
    pub(crate) fn published_friend_request_work_bits(&self) -> u8 {
        lock(&self.friend_request_policy.published).current()
    }

    /// The work to ask of strangers while `account`'s pending window is as it is now; `None`
    /// when its view cannot be read, which never lowers the level.
    pub(crate) fn friend_request_work_target(&self, account: AccountId) -> Option<u8> {
        match self.friend_view(account, crate::SettleWait::Wait) {
            Ok((view, _)) => Some(target_work_bits(view.pending_inbound_slots())),
            Err(error) => {
                tracing::debug!(%error, "friend request work: the view is unreadable");
                None
            }
        }
    }

    /// The work the friend codes publish for `account`: its target, or the level last
    /// published while the view cannot be read.
    pub(crate) fn friend_request_work_to_publish(&self, account: AccountId) -> u8 {
        self.friend_request_work_target(account)
            .unwrap_or_else(|| self.published_friend_request_work_bits())
    }

    /// Takes one of a stranger `sender`'s hourly requests at `now_ms`, fewer for each of its
    /// strikes today ([`sender_requests_per_hour`]); whether one was left.
    pub(crate) fn take_friend_request_from_sender(&self, sender: AccountId, now_ms: u64) -> bool {
        let strikes = lock(&self.friend_request_policy.strikes).count(sender, now_ms);
        lock(&self.friend_request_policy.requests).take(
            sender,
            now_ms,
            sender_requests_per_hour(strikes),
        )
    }

    /// Takes one work verification for `sender` at `now_ms`; whether one was left.
    pub(crate) fn take_friend_request_verification(&self, sender: AccountId, now_ms: u64) -> bool {
        lock(&self.friend_request_policy.verifications).take(
            sender,
            now_ms,
            VERIFICATIONS_PER_SENDER,
        )
    }

    /// Tells the republisher the pending window changed, so the level may have.
    pub(crate) fn signal_friend_request_window(&self) {
        self.friend_request_policy.level_changed.notify_one();
    }

    /// Fires after [`Self::signal_friend_request_window`].
    pub(crate) async fn friend_request_window_changed(&self) {
        self.friend_request_policy.level_changed.notified().await;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read_sources(path: &Path) -> FriendRequestSources {
    match std::fs::read(path) {
        Ok(bytes) => bytes
            .strip_prefix(SOURCES_MAGIC.as_slice())
            .and_then(|rest| match rest {
                [flags] => FriendRequestSources::decode(*flags),
                _ => None,
            })
            .unwrap_or_else(|| {
                tracing::warn!("friend request setting is unreadable; both sources stay on");
                FriendRequestSources::default()
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            FriendRequestSources::default()
        }
        Err(error) => {
            tracing::warn!(
                ?error,
                "friend request setting was not read; both sources stay on"
            );
            FriendRequestSources::default()
        }
    }
}

fn write_sources(
    path: &Path,
    sources: FriendRequestSources,
) -> Result<(), FriendRequestSourcesError> {
    let directory = path.parent().ok_or(FriendRequestSourcesError)?;
    let mut file =
        tempfile::NamedTempFile::new_in(directory).map_err(|_| FriendRequestSourcesError)?;
    let mut bytes = SOURCES_MAGIC.to_vec();
    bytes.push(sources.encode());
    file.write_all(&bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| FriendRequestSourcesError)?;
    file.persist(path).map_err(|_| FriendRequestSourcesError)?;
    Ok(())
}

/// The friend request setting could not be kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the friend request setting could not be written")]
pub struct FriendRequestSourcesError;

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: u64 = 1_800_000_000_000;

    #[test]
    fn the_level_is_zero_while_calm_and_rises_past_half_the_window_to_its_most() {
        let window = crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS;
        let half = window / 2;
        let three_quarters = window - window / 4;
        assert_eq!(target_work_bits(0), 0);
        assert_eq!(target_work_bits(half), 0);
        assert_eq!(target_work_bits(half + 1), BASE_WORK_BITS);
        assert_eq!(target_work_bits(three_quarters), THIRD_QUARTER_WORK_BITS);
        assert_eq!(target_work_bits(window), MAX_WORK_BITS);
        assert_eq!(target_work_bits(window * 4), MAX_WORK_BITS);
        let mut previous = 0;
        for pending in 0..=window {
            let bits = target_work_bits(pending);
            assert!(
                bits >= previous,
                "the level never falls as the window fills"
            );
            previous = bits;
        }
        // Each step up is one bit at most, and the last quarter alone reaches the most.
        for pending in half + 1..window {
            assert!(target_work_bits(pending + 1) - target_work_bits(pending) <= 1);
        }
        assert!(target_work_bits(three_quarters) < MAX_WORK_BITS);
    }

    /// The required test: the difficulty rises under pressure and falls back. The level
    /// published follows the window; a raised one applies after its grace, a lowered one at
    /// once.
    #[test]
    fn the_level_rises_under_pressure_and_falls_back() {
        let mut published = PublishedWork::default();
        assert_eq!(published.required(NOW_MS), 0);

        let busy = crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS * 3 / 4;
        published.published(target_work_bits(busy), NOW_MS);
        let raised = target_work_bits(busy);
        assert!(raised > 0);
        assert_eq!(
            published.required(NOW_MS),
            0,
            "a sender that resolved before"
        );
        published.published(raised, NOW_MS + 1);
        assert_eq!(
            published.required(NOW_MS + RAISE_GRACE_MS - 1),
            0,
            "a republish keeps the grace"
        );
        assert_eq!(published.required(NOW_MS + RAISE_GRACE_MS), raised);

        let later = NOW_MS + RAISE_GRACE_MS;
        published.published(
            target_work_bits(crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS),
            later,
        );
        assert_eq!(
            published.required(later),
            raised,
            "the last level still applies"
        );
        assert_eq!(
            published.required(later + RAISE_GRACE_MS),
            target_work_bits(crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS)
        );

        let calm = later + 2 * RAISE_GRACE_MS;
        published.published(target_work_bits(10), calm);
        assert_eq!(
            published.required(calm),
            0,
            "a lowered level applies at once"
        );
        assert_eq!(published.current(), 0);
    }

    #[test]
    fn the_setting_decides_who_may_send_and_strangers_owe_work() {
        let both = FriendRequestSources::default();
        let code_only = FriendRequestSources {
            with_code: true,
            from_spaces: false,
        };
        let spaces_only = FriendRequestSources {
            with_code: false,
            from_spaces: true,
        };
        let none = FriendRequestSources {
            with_code: false,
            from_spaces: false,
        };
        assert_eq!(both.verdict(false, 0), SourceVerdict::Admit);
        assert_eq!(both.verdict(false, 9), SourceVerdict::NeedsWork(9));
        assert_eq!(both.verdict(true, 9), SourceVerdict::Admit);
        assert_eq!(code_only.verdict(false, 0), SourceVerdict::Admit);
        assert_eq!(code_only.verdict(false, 9), SourceVerdict::NeedsWork(9));
        assert_eq!(spaces_only.verdict(true, 14), SourceVerdict::Admit);
        assert_eq!(spaces_only.verdict(false, 0), SourceVerdict::Refuse);
        assert_eq!(none.verdict(true, 0), SourceVerdict::Refuse);
        assert_eq!(none.verdict(false, 0), SourceVerdict::Refuse);
    }

    /// R-FRIEND-1: a co-member's request is the Spaces source whatever it carried, so "code
    /// only" refuses it while still letting a stranger in.
    #[test]
    fn code_only_refuses_a_co_member_and_admits_a_stranger() {
        let code_only = FriendRequestSources {
            with_code: true,
            from_spaces: false,
        };
        assert_eq!(code_only.verdict(true, 0), SourceVerdict::Refuse);
        assert_eq!(code_only.verdict(true, 9), SourceVerdict::Refuse);
        assert_eq!(code_only.verdict(false, 0), SourceVerdict::Admit);
    }

    #[test]
    fn spaces_only_admits_a_co_member_and_refuses_a_stranger() {
        let spaces_only = FriendRequestSources {
            with_code: false,
            from_spaces: true,
        };
        assert_eq!(spaces_only.verdict(true, 0), SourceVerdict::Admit);
        assert_eq!(
            spaces_only.verdict(true, MAX_WORK_BITS),
            SourceVerdict::Admit
        );
        assert_eq!(spaces_only.verdict(false, 0), SourceVerdict::Refuse);
        assert_eq!(spaces_only.verdict(false, 9), SourceVerdict::Refuse);
    }

    #[test]
    fn both_on_admits_a_co_member_without_the_work_asked_of_strangers() {
        let both = FriendRequestSources::default();
        assert_eq!(both.verdict(true, 0), SourceVerdict::Admit);
        assert_eq!(both.verdict(true, MAX_WORK_BITS), SourceVerdict::Admit);
        assert_eq!(
            both.verdict(false, MAX_WORK_BITS),
            SourceVerdict::NeedsWork(MAX_WORK_BITS)
        );
    }

    /// `needs_space` is true exactly when the verdict differs between a co-member and a
    /// stranger.
    #[test]
    fn a_shared_space_is_looked_up_only_when_the_verdict_depends_on_it() {
        for with_code in [false, true] {
            for from_spaces in [false, true] {
                for required in [0, BASE_WORK_BITS] {
                    let sources = FriendRequestSources {
                        with_code,
                        from_spaces,
                    };
                    let depends =
                        sources.verdict(true, required) != sources.verdict(false, required);
                    assert_eq!(
                        sources.needs_space(required),
                        depends,
                        "{sources:?} with {required} bits asked"
                    );
                }
            }
        }
        assert!(!FriendRequestSources::default().needs_space(0));
        assert!(FriendRequestSources::default().needs_space(BASE_WORK_BITS));
    }

    /// Owner 2026-11-22: verifications and requests are limited per sender only; any number of
    /// distinct senders are verified in the same minute.
    fn account(marker: u32) -> AccountId {
        let mut bytes = [0_u8; 32];
        bytes[..4].copy_from_slice(&marker.to_le_bytes());
        AccountId::from_bytes(bytes)
    }

    /// Owner 2026-11-22: verifications and requests are limited per sender only; any number of
    /// distinct senders are counted, and none escapes its counter however many there are.
    #[test]
    fn per_sender_counters_never_evict_or_let_a_sender_bypass() {
        let mut counters = SenderCounters::new(VERIFICATION_WINDOW_MS);
        let sender = account(1);
        for _ in 0..VERIFICATIONS_PER_SENDER {
            assert!(counters.take(sender, NOW_MS, VERIFICATIONS_PER_SENDER));
        }
        assert!(!counters.take(sender, NOW_MS, VERIFICATIONS_PER_SENDER));
        // A flood of distinct senders, far past the counters' slots, never frees the sender's
        // counter: no eviction, no bypass.
        let mut admitted = 0;
        for marker in 2..(COUNTER_SLOTS as u32 * 4) {
            admitted +=
                usize::from(counters.take(account(marker), NOW_MS, VERIFICATIONS_PER_SENDER));
        }
        assert!(!counters.take(sender, NOW_MS, VERIFICATIONS_PER_SENDER));
        // Collisions only share a counter: most distinct senders still got theirs.
        assert!(admitted > COUNTER_SLOTS * 4 * 3 / 4);
        assert!(counters.take(
            sender,
            NOW_MS + VERIFICATION_WINDOW_MS,
            VERIFICATIONS_PER_SENDER
        ));
    }

    #[test]
    fn each_strike_halves_a_senders_hourly_requests_and_strikes_end_with_the_day() {
        assert_eq!(sender_requests_per_hour(0), REQUESTS_PER_SENDER_PER_HOUR);
        assert_eq!(
            sender_requests_per_hour(1),
            REQUESTS_PER_SENDER_PER_HOUR / 2
        );
        assert_eq!(sender_requests_per_hour(30), 1);
        let mut strikes = SenderCounters::new(STRIKE_WINDOW_MS);
        let spammer = account(7);
        strikes.add(spammer, NOW_MS);
        strikes.add(spammer, NOW_MS);
        assert_eq!(strikes.count(spammer, NOW_MS), 2);
        let day_end = NOW_MS - NOW_MS % STRIKE_WINDOW_MS + STRIKE_WINDOW_MS;
        assert_eq!(strikes.count(spammer, day_end), 0);
    }

    /// The device-wide Argon2 rate queues work rather than refusing it, and a full queue drops
    /// the oldest waiting request of a struck sender first.
    #[tokio::test(start_paused = true)]
    async fn verifications_past_the_device_rate_wait_and_a_full_queue_drops_struck_work_first() {
        let gate = std::sync::Arc::new(VerificationGate::default());
        for _ in 0..VERIFICATIONS_PER_MINUTE {
            assert!(gate.admit(false).await);
        }
        // The next one waits for a token instead of being refused.
        let waiting = tokio::spawn({
            let gate = std::sync::Arc::clone(&gate);
            async move { gate.admit(false).await }
        });
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert!(waiting.await.unwrap(), "a token came within a second");

        // Fill the queue with one struck request first, then honest ones.
        let gate = std::sync::Arc::new(VerificationGate::default());
        for _ in 0..VERIFICATIONS_PER_MINUTE {
            assert!(gate.admit(false).await);
        }
        let struck = tokio::spawn({
            let gate = std::sync::Arc::clone(&gate);
            async move { gate.admit(true).await }
        });
        tokio::task::yield_now().await;
        let mut honest = Vec::new();
        for _ in 0..MAX_QUEUED_VERIFICATIONS {
            let gate = std::sync::Arc::clone(&gate);
            honest.push(tokio::spawn(async move { gate.admit(false).await }));
            tokio::task::yield_now().await;
        }
        assert!(!struck.await.unwrap(), "the struck request made room");
        // A struck newcomer to a queue full of honest work is refused at once.
        assert!(!gate.admit(true).await);
        tokio::time::sleep(std::time::Duration::from_secs(5 * 60)).await;
        for waiter in honest {
            assert!(waiter.await.unwrap(), "every honest request got its turn");
        }
    }

    #[test]
    fn the_setting_keeps_on_disk_and_reads_as_both_on_when_missing_or_unreadable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(SOURCES_FILE);
        assert_eq!(read_sources(&path), FriendRequestSources::default());
        let spaces_only = FriendRequestSources {
            with_code: false,
            from_spaces: true,
        };
        write_sources(&path, spaces_only).unwrap();
        assert_eq!(read_sources(&path), spaces_only);
        std::fs::write(&path, b"hubfr1\x09").unwrap();
        assert_eq!(read_sources(&path), FriendRequestSources::default());
        std::fs::write(&path, b"garbage").unwrap();
        assert_eq!(read_sources(&path), FriendRequestSources::default());
    }
}
