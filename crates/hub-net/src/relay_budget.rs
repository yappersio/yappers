//! P-08: one relay budget shared by every protocol that sends through a
//! relay. The relay admits [`RELAY_CLIENT_BYTES_PER_SECOND`] per client
//! connection (`deploy/selfhost/relay-node.sh`); a device's voice, video,
//! sync and blobs all cross that one WebSocket.
//!
//! Priorities are voice, video, sync, blobs, in that order. A protocol claims
//! the rate it needs while it runs; blobs take what the higher priorities
//! leave, up to [`RELAY_BLOB_SHARE_PERCENT`] of the relay's limit. With no
//! call or share running, a relayed file therefore uses
//! [`RELAY_BLOB_IDLE_BYTES_PER_SECOND`] instead of the old fixed 70 %.
//!
//! The budget lives in hub-net so voice, video and the blob protocol read the
//! same one. This lane wires the blob side; the media lane owns the voice and
//! video claim sites.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

/// The relay's per-client receive limit: what one device can send through its
/// relay at all.
pub const RELAY_CLIENT_BYTES_PER_SECOND: u64 = 2 * 1024 * 1024;
/// The most of the relay a file transfer may take.
pub const RELAY_BLOB_SHARE_PERCENT: u64 = 90;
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
}

/// One protocol's claim, released when it drops.
#[derive(Debug)]
pub struct RelayBudgetClaim {
    budget: RelayBudget,
    id: u64,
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

    /// What blobs may send now: the relay limit less every voice, video and
    /// sync claim, capped at [`RELAY_BLOB_SHARE_PERCENT`].
    #[must_use]
    pub fn blob_bytes_per_second(&self) -> u64 {
        let claims = self.0.claims.lock().unwrap_or_else(PoisonError::into_inner);
        let reserved: u64 = claims
            .values()
            .filter(|(priority, _)| *priority != RelayPriority::Blobs)
            .map(|(_, rate)| *rate)
            .sum();
        RELAY_CLIENT_BYTES_PER_SECOND
            .saturating_sub(reserved)
            .min(RELAY_BLOB_IDLE_BYTES_PER_SECOND)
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
    fn a_relay_full_of_calls_leaves_files_nothing() {
        let budget = RelayBudget::default();
        let _voice = budget.claim(RelayPriority::Voice, RELAY_CLIENT_BYTES_PER_SECOND);
        assert_eq!(budget.blob_bytes_per_second(), 0);
    }
}
