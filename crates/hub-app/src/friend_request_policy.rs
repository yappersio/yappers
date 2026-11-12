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
//!   shared Spaces hold 64 or 96 requests wait in all (F3, so the last 32 slots only take
//!   work); past that a member's request is a stranger's, which work still lets in.
//!
//! A request the setting does not allow is dropped on receipt the way a block or a full
//! pending window drops one (`friend_ingress`): acknowledged, nothing of it kept, so the
//! sender's outcome never tells the setting from any other refusal. The setting is kept on
//! this device in `friend-request-sources.v1`; a missing or unreadable file reads as both on,
//! so startup never depends on it.
//!
//! ## Proof of work
//!
//! A stranger is an account with no pending or accepted contact here that shares no Space
//! with this account. While more than half of the pending window
//! ([`crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS`]) is full, this device asks a
//! stranger's request for Argon2id work ([`target_work_bits`], `hub_crypto::work`): from
//! [`BASE_WORK_BITS`] (about a second) just past half to [`MAX_WORK_BITS`] (about half a
//! minute) at full, and nothing while calm. The friend codes publish the level in their
//! tickets' extension region (`short_codes`), which is what a sender resolves before it
//! sends; the republisher checks the level as requests arrive and, while work is asked, as
//! the account's projection changes, so it falls back as the window empties.
//!
//! A request is held to the level last published, never to one no sender could have read:
//! a raised level applies [`RAISE_GRACE_MS`] after it was published, so a sender that resolved
//! the code just before still gets in, and a lowered one at once. Nothing published, nothing is
//! asked. Only the recipient verifies, after a cheap rate check: each sender account gets
//! [`VERIFICATIONS_PER_SENDER`] verifications a minute and all of them together
//! [`VERIFICATIONS_PER_WINDOW`]; past either the request is dropped unverified. Requests with
//! too little work, or work bound to another sender, recipient or request, or to a UTC day more
//! than one away from the request's own (L-05), are dropped.
//!
//! ## Newcomer probation
//!
//! Item 6e's newcomer probation is the same rule as for DMs: a member on probation in a Space
//! cannot send friend requests to its members who are not already friends, and a request from
//! one does not count as from a Space we share
//! (`scoped_room::member_profiles::on_newcomer_probation`).

use std::{
    collections::BTreeMap,
    io::Write,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use hub_core::ids::AccountId;

use crate::HubApp;

/// The work asked just past half the pending window: about a second.
pub const BASE_WORK_BITS: u8 = 9;
/// The work asked of a full pending window: about half a minute.
pub const MAX_WORK_BITS: u8 = 14;
/// How long after a raised level is published it applies.
pub const RAISE_GRACE_MS: u64 = 10 * 60 * 1_000;
/// Verifications one sender account gets per window.
pub const VERIFICATIONS_PER_SENDER: u8 = 4;
/// Verifications all senders together get per window.
pub const VERIFICATIONS_PER_WINDOW: usize = 120;
const VERIFICATION_WINDOW_MS: u64 = 60_000;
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
/// window, then [`BASE_WORK_BITS`] rising evenly to [`MAX_WORK_BITS`] at the full window.
#[must_use]
pub fn target_work_bits(pending: usize) -> u8 {
    let window = crate::friend_ingress::MAX_PENDING_INBOUND_REQUESTS;
    let half = window / 2;
    if pending <= half {
        return 0;
    }
    let past_half = (pending - half - 1).min(window - half - 1);
    let span = usize::from(MAX_WORK_BITS - BASE_WORK_BITS) + 1;
    let step = past_half * span / (window - half);
    BASE_WORK_BITS
        + u8::try_from(step)
            .unwrap_or(u8::MAX)
            .min(MAX_WORK_BITS - BASE_WORK_BITS)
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

/// The verifications left in the current window (see the module doc). Bounded: at most
/// [`VERIFICATIONS_PER_WINDOW`] senders are counted in one window.
#[derive(Debug, Default)]
pub(crate) struct VerificationBudget {
    window_start_ms: u64,
    total: usize,
    per_sender: BTreeMap<AccountId, u8>,
}

impl VerificationBudget {
    /// Takes one verification for `sender` at `now_ms`; whether one was left.
    pub(crate) fn take(&mut self, sender: AccountId, now_ms: u64) -> bool {
        let window_start_ms = now_ms - now_ms % VERIFICATION_WINDOW_MS;
        if window_start_ms != self.window_start_ms {
            self.window_start_ms = window_start_ms;
            self.total = 0;
            self.per_sender.clear();
        }
        if self.total >= VERIFICATIONS_PER_WINDOW {
            return false;
        }
        let taken = self.per_sender.entry(sender).or_insert(0);
        if *taken >= VERIFICATIONS_PER_SENDER {
            return false;
        }
        *taken += 1;
        self.total += 1;
        true
    }
}

/// This app's request setting, read from disk once, and the work state.
#[derive(Default)]
pub(crate) struct FriendRequestPolicyState {
    sources: Mutex<Option<FriendRequestSources>>,
    published: Mutex<PublishedWork>,
    verifications: Mutex<VerificationBudget>,
    level_changed: tokio::sync::Notify,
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

    /// The work a stranger's request received at `now_ms` is held to.
    pub(crate) fn required_friend_request_work_bits(&self, now_ms: u64) -> u8 {
        lock(&self.friend_request_policy.published).required(now_ms)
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

    /// Takes one work verification for `sender` at `now_ms`; whether one was left.
    pub(crate) fn take_friend_request_verification(&self, sender: AccountId, now_ms: u64) -> bool {
        lock(&self.friend_request_policy.verifications).take(sender, now_ms)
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
        assert_eq!(target_work_bits(0), 0);
        assert_eq!(target_work_bits(64), 0);
        assert_eq!(target_work_bits(65), BASE_WORK_BITS);
        assert_eq!(target_work_bits(128), MAX_WORK_BITS);
        assert_eq!(target_work_bits(1_000), MAX_WORK_BITS);
        let mut previous = 0;
        for pending in 0..=128 {
            let bits = target_work_bits(pending);
            assert!(
                bits >= previous,
                "the level never falls as the window fills"
            );
            previous = bits;
        }
        // Each step up is one bit at most.
        for pending in 65..128 {
            assert!(target_work_bits(pending + 1) - target_work_bits(pending) <= 1);
        }
    }

    /// The required test: the difficulty rises under pressure and falls back. The level
    /// published follows the window; a raised one applies after its grace, a lowered one at
    /// once.
    #[test]
    fn the_level_rises_under_pressure_and_falls_back() {
        let mut published = PublishedWork::default();
        assert_eq!(published.required(NOW_MS), 0);

        published.published(target_work_bits(100), NOW_MS);
        let raised = target_work_bits(100);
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
        published.published(target_work_bits(128), later);
        assert_eq!(
            published.required(later),
            raised,
            "the last level still applies"
        );
        assert_eq!(
            published.required(later + RAISE_GRACE_MS),
            target_work_bits(128)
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

    #[test]
    fn verifications_are_rate_limited_per_sender_and_in_all() {
        let mut budget = VerificationBudget::default();
        let sender = AccountId::from_bytes([1; 32]);
        for _ in 0..VERIFICATIONS_PER_SENDER {
            assert!(budget.take(sender, NOW_MS));
        }
        assert!(!budget.take(sender, NOW_MS));
        assert!(budget.take(sender, NOW_MS + VERIFICATION_WINDOW_MS));

        let mut budget = VerificationBudget::default();
        let mut marker = 0_u32;
        while budget.total < VERIFICATIONS_PER_WINDOW {
            marker += 1;
            let mut bytes = [0_u8; 32];
            bytes[..4].copy_from_slice(&marker.to_le_bytes());
            assert!(budget.take(AccountId::from_bytes(bytes), NOW_MS));
        }
        assert!(!budget.take(AccountId::from_bytes([0xee; 32]), NOW_MS));
        assert!(budget.per_sender.len() <= VERIFICATIONS_PER_WINDOW);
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
