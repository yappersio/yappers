//! P-08: one relay budget shared by every protocol that sends through a
//! relay. The relay admits [`RELAY_CLIENT_BYTES_PER_SECOND`] per client
//! connection (`deploy/selfhost/relay-node.sh`); a device's voice, video,
//! sync and blobs all cross that one WebSocket.
//!
//! Priorities are voice, video, sync, blobs, in that order. A protocol claims
//! the rate it needs while it runs; blobs take what the higher priorities
//! leave, up to [`RELAY_BLOB_SHARE_PERCENT`] of the relay's limit. With no
//! call or share running, a relayed file therefore uses
//! [`RELAY_BLOB_IDLE_BYTES_PER_SECOND`].
//!
//! A live call or voice session ([`crate::live_audio::LiveAudioSession`],
//! shared by DM calls and Space voice links) holds files to
//! [`RELAY_BLOB_CALL_SHARE_PERCENT`] until its last session ends, because the
//! media lane does not claim its own relay rate yet. Even a relay full of
//! calls leaves [`RELAY_BLOB_MIN_BYTES_PER_SECOND`], so a GET keeps making
//! progress inside the fetcher's 30 s idle timeout.
//!
//! The budget lives in hub-net so voice, video and the blob protocol read the
//! same one. This lane wires the blob side; the media lane owns the voice and
//! video claim sites.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

/// The relay's per-client receive limit: what one device can send through its
/// relay at all.
pub const RELAY_CLIENT_BYTES_PER_SECOND: u64 = 2 * 1024 * 1024;
/// The most of the relay a file transfer may take.
pub const RELAY_BLOB_SHARE_PERCENT: u64 = 90;
/// The most of the relay a file transfer may take while a call or voice
/// session is active: the share files had before the one budget, restored
/// until the media lane claims its own rate.
pub const RELAY_BLOB_CALL_SHARE_PERCENT: u64 = 70;
/// The least a relayed file gets, even when calls claim the whole relay: a
/// GET below this trips the fetcher's 30 s idle timeout.
pub const RELAY_BLOB_MIN_BYTES_PER_SECOND: u64 = 64 * 1024;
/// What a relayed file may use when nothing higher priority runs.
pub const RELAY_BLOB_IDLE_BYTES_PER_SECOND: u64 =
    RELAY_CLIENT_BYTES_PER_SECOND * RELAY_BLOB_SHARE_PERCENT / 100;

/// Who a relay budget claim belongs to, highest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelayPriority {
    Voice,
    Video,
    Sync,
    Blobs,
}

/// The one process-wide budget every relayed protocol reads.
#[derive(Clone, Debug, Default)]
pub struct RelayBudget(Arc<BudgetState>);

#[derive(Debug, Default)]
struct BudgetState {
    claims: Mutex<BTreeMap<u64, (RelayPriority, u64)>>,
    next_id: AtomicU64,
    /// Live call or voice sessions on this device.
    audio_sessions: AtomicUsize,
}

/// One protocol's claim, released when it drops.
#[derive(Debug)]
pub struct RelayBudgetClaim {
    budget: RelayBudget,
    id: u64,
}

/// An active call or voice session's hold on this budget: files stay at the
/// call share until it drops. See [`RelayBudget::enter_audio_session`].
#[derive(Debug)]
pub struct RelayAudioSessionClaim {
    budget: RelayBudget,
}

impl Drop for RelayAudioSessionClaim {
    fn drop(&mut self) {
        self.budget.0.audio_sessions.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for RelayBudgetClaim {
    fn drop(&mut self) {
        self.budget
            .0
            .claims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl RelayBudget {
    /// The shared budget of this process.
    #[must_use]
    pub fn global() -> &'static RelayBudget {
        static GLOBAL: OnceLock<RelayBudget> = OnceLock::new();
        GLOBAL.get_or_init(RelayBudget::default)
    }

    /// A budget of its own, for an endpoint with its own relay client: an inactive account's
    /// seeder (multi-account Seeder), whose relayed blobs must not eat the open account's share.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a call or voice session runs on this budget now
    /// ([`Self::enter_audio_session`]).
    #[must_use]
    pub fn audio_session_active(&self) -> bool {
        self.0.audio_sessions.load(Ordering::Acquire) > 0
    }

    /// Claims `bytes_per_second` for `priority` until the returned claim
    /// drops. A protocol may hold several claims.
    #[must_use]
    pub fn claim(&self, priority: RelayPriority, bytes_per_second: u64) -> RelayBudgetClaim {
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        self.0
            .claims
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, (priority, bytes_per_second));
        RelayBudgetClaim {
            budget: self.clone(),
            id,
        }
    }

    /// Marks one call or voice session active on this device until the
    /// returned guard drops. Every blob relayed by this budget stays at
    /// [`RELAY_BLOB_CALL_SHARE_PERCENT`] while any is active.
    #[must_use]
    pub fn enter_audio_session(&self) -> RelayAudioSessionClaim {
        self.0.audio_sessions.fetch_add(1, Ordering::AcqRel);
        RelayAudioSessionClaim {
            budget: self.clone(),
        }
    }

    /// What blobs may send now: the relay limit less every voice, video and
    /// sync claim, capped at [`RELAY_BLOB_SHARE_PERCENT`], or at
    /// [`RELAY_BLOB_CALL_SHARE_PERCENT`] while a call or voice session runs,
    /// and never under [`RELAY_BLOB_MIN_BYTES_PER_SECOND`].
    #[must_use]
    pub fn blob_bytes_per_second(&self) -> u64 {
        let claims = self.0.claims.lock().unwrap_or_else(PoisonError::into_inner);
        let reserved: u64 = claims
            .values()
            .filter(|(priority, _)| *priority != RelayPriority::Blobs)
            .map(|(_, rate)| *rate)
            .sum();
        drop(claims);
        let share = if self.0.audio_sessions.load(Ordering::Acquire) > 0 {
            RELAY_BLOB_CALL_SHARE_PERCENT
        } else {
            RELAY_BLOB_SHARE_PERCENT
        };
        RELAY_CLIENT_BYTES_PER_SECOND
            .saturating_sub(reserved)
            .min(RELAY_CLIENT_BYTES_PER_SECOND * share / 100)
            .max(RELAY_BLOB_MIN_BYTES_PER_SECOND)
    }

    /// What `priority` itself may use now: its plausible share after the
    /// higher priorities, never more than the relay limit.
    #[must_use]
    pub fn available_bytes_per_second(&self, priority: RelayPriority) -> u64 {
        let claims = self.0.claims.lock().unwrap_or_else(PoisonError::into_inner);
        let higher: u64 = claims
            .values()
            .filter(|(claimed, _)| *claimed < priority)
            .map(|(_, rate)| *rate)
            .sum();
        RELAY_CLIENT_BYTES_PER_SECOND.saturating_sub(higher)
    }

    /// The pace one claim of `bytes_per_second` costs, for tests and pacing.
    #[must_use]
    pub fn cost(bytes: u64, bytes_per_second: u64) -> Duration {
        let nanos = u128::from(bytes) * 1_000_000_000 / u128::from(bytes_per_second.max(1));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_relay_leaves_files_ninety_percent() {
        let budget = RelayBudget::default();
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND * 9 / 10
        );
    }

    #[test]
    fn voice_and_video_claims_come_out_of_the_file_budget() {
        let budget = RelayBudget::default();
        let _voice = budget.claim(RelayPriority::Voice, 500 * 1024);
        let _video = budget.claim(RelayPriority::Video, 600 * 1024);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND - 1_100 * 1024
        );
        assert_eq!(
            budget.available_bytes_per_second(RelayPriority::Voice),
            RELAY_CLIENT_BYTES_PER_SECOND
        );
        assert_eq!(
            budget.available_bytes_per_second(RelayPriority::Video),
            RELAY_CLIENT_BYTES_PER_SECOND - 500 * 1024
        );
    }

    #[test]
    fn released_claims_restore_the_file_budget() {
        let budget = RelayBudget::default();
        let voice = budget.claim(RelayPriority::Voice, RELAY_CLIENT_BYTES_PER_SECOND / 2);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND / 2
        );
        drop(voice);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_BLOB_IDLE_BYTES_PER_SECOND
        );
    }

    #[test]
    fn an_active_call_holds_files_to_seventy_percent() {
        let budget = RelayBudget::default();
        let call = budget.enter_audio_session();
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND * RELAY_BLOB_CALL_SHARE_PERCENT / 100
        );
        let second = budget.enter_audio_session();
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND * RELAY_BLOB_CALL_SHARE_PERCENT / 100,
            "a second session does not lower it further"
        );
        drop(call);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND * RELAY_BLOB_CALL_SHARE_PERCENT / 100,
            "one session still holds the call share"
        );
        drop(second);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_BLOB_IDLE_BYTES_PER_SECOND,
            "the last session ending restores the idle share"
        );
    }

    #[test]
    fn a_full_relay_still_leaves_files_the_floor() {
        let budget = RelayBudget::default();
        let _voice = budget.claim(RelayPriority::Voice, RELAY_CLIENT_BYTES_PER_SECOND);
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_BLOB_MIN_BYTES_PER_SECOND,
            "a GET must keep making progress inside its idle timeout"
        );
        let _call = budget.enter_audio_session();
        assert_eq!(
            budget.blob_bytes_per_second(),
            RELAY_BLOB_MIN_BYTES_PER_SECOND
        );
    }

    /// Multi-account Seeder: a budget of its own shares nothing with another, and tells whether a
    /// call holds it.
    #[test]
    fn an_own_budget_is_apart_from_the_process_one() {
        let own = RelayBudget::new();
        let _voice = own.claim(RelayPriority::Voice, 500 * 1024);
        assert!(!own.audio_session_active());
        let call = own.enter_audio_session();
        assert!(own.audio_session_active());
        assert_eq!(
            RelayBudget::new().blob_bytes_per_second(),
            RELAY_CLIENT_BYTES_PER_SECOND * RELAY_BLOB_SHARE_PERCENT / 100,
            "another own budget sees neither the claim nor the call"
        );
        drop(call);
        assert!(!own.audio_session_active());
    }
}
