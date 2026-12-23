//! Adapter policy from docs/design/mailbox/abuse-and-capacity.md, Server work and Argon2 under load.

use std::{num::NonZeroUsize, time::Duration};

/// Store-wide concurrency, sized from the host's cores or the operator's
/// configured count (decision 2026-11-22: no fixed single-lane
/// signups). Signups, stranger requests and invitations run in parallel; only
/// Argon2 verification is bounded by cores, per purpose so an attack on one
/// purpose leaves the other its share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Limits {
    /// Executing operations at once, and the writer queue's depth.
    pub(super) operations: usize,
    pub(super) ordinary: usize,
    pub(super) control: usize,
    pub(super) public: usize,
    pub(super) invitation: usize,
    pub(super) signup: usize,
    /// Argon2 verifications at once for each purpose (signup, request).
    pub(super) verifications: usize,
    /// Unauthenticated operations one direct source may start per minute
    /// (a PUBLIC mailbox's in-memory IP rate limit); zero turns it off.
    pub(super) source_per_minute: u32,
}

impl Limits {
    /// The profile for `cores` cores: a 4-core VPS runs 32 operations, 8 of
    /// each stranger class and 2 verifications per purpose; 8 cores double it.
    pub(super) fn for_cores(cores: usize) -> Self {
        let cores = cores.clamp(1, 512);
        let operations = cores.saturating_mul(8).max(32);
        let strangers = cores.saturating_mul(2).max(4);
        Self {
            operations,
            ordinary: operations / 4 * 3,
            // Sign-ins, acknowledgements and grants: a restart brings every client back at once.
            control: (operations / 4).max(16),
            public: strangers,
            invitation: strangers,
            signup: strangers,
            verifications: cores.div_ceil(2),
            source_per_minute: SOURCE_OPERATIONS_PER_MINUTE,
        }
    }

    /// The operator's `HUB_MAILBOX_CORES`, else the host's available parallelism.
    pub(super) fn host() -> Self {
        Self::configured(
            std::env::var(CORES_ENV)
                .ok()
                .and_then(|value| value.trim().parse().ok()),
        )
    }

    /// `configured` cores, else the host's available parallelism.
    pub(super) fn configured(configured: Option<NonZeroUsize>) -> Self {
        Self::for_cores(
            configured
                .or_else(|| std::thread::available_parallelism().ok())
                .map_or(4, NonZeroUsize::get),
        )
    }
}

/// Environment variable naming the cores to size concurrency for.
pub(super) const CORES_ENV: &str = "HUB_MAILBOX_CORES";

impl Default for Limits {
    /// The 4-core reference profile.
    fn default() -> Self {
        Self::for_cores(4)
    }
}

/// Unauthenticated operations one direct source (an IPv4 address or an IPv6 /64)
/// runs at once. Relayed connections share one bucket, so it never applies
/// to them; the store charges each relayed endpoint its own cost instead.
pub(super) const MAX_SOURCE_OPERATIONS: usize = 4;
/// How many sources' shares the IPv4 addresses of one /24 hold together
/// ([`hub_net::SourceAddress::block`]): keying a carrier-grade NAT's users by their /24 made them
/// one source, so each address has its own share and the /24 only a looser ceiling.
pub(super) const BLOCK_SOURCES: usize = 4;
/// Decision 2026-11-29: a PUBLIC mailbox rate-limits unauthenticated
/// operations per direct source (IPv4 address, IPv6 /64) in memory only: never
/// stored, never a lasting block, and never for relayed connections, whose
/// IP the mailbox cannot see. Generous, because a carrier NAT puts many real
/// people behind one address; signed-in sessions are never counted. An IPv4
/// /24 together gets [`BLOCK_SOURCES`] times this.
pub(super) const SOURCE_OPERATIONS_PER_MINUTE: u32 = 1_200;
/// Direct sources tracked in one minute. Past this a new IPv6 source is
/// charged to its /48 (a /64 spray shares one budget) and a new IPv4 address
/// only to its /24's budget, and any other new source is refused until the
/// minute rolls over: the limit fails closed for that new prefix, never open
/// for everyone. Relayed connections are never counted (no address); signup
/// work and the store's per-endpoint costs are their defence.
pub(super) const MAX_RATE_SOURCES: usize = 65_536;
pub(super) const MAX_ALLOCATION_OPERATIONS: usize = 3;
/// MS-5: requests not yet authorized (strangers, grant writes before their
/// signature is checked) take at most this many of an allocation's slots, so
/// the account's own authenticated session always finds one free.
pub(super) const MAX_ALLOCATION_UNAUTHENTICATED: usize = MAX_ALLOCATION_OPERATIONS - 1;
pub(super) const MAX_ALLOCATION_STRANGERS: usize = 1;
/// MBX-02: unsigned sign-in, roster and signup mutations that only name an allocation hold at
/// most this many places for it at once, apart from its own [`MAX_ALLOCATION_OPERATIONS`], so
/// naming an allocation never refuses its own sessions or its friends.
pub(super) const MAX_ALLOCATION_CLAIMED: usize = 2;
pub(super) const RETRY_AFTER_MS: u32 = 1_000;
/// The most work bits a signup offer ever asks.
pub(super) const SIGNUP_MAX_BITS: u8 = 14;
/// Unauthenticated operations one remote endpoint runs at once, relayed
/// connections included, so one client cannot hold every stranger lane.
pub(super) const MAX_ENDPOINT_OPERATIONS: usize = 2;
pub(super) const MAINTENANCE_BACKOFF: Duration = Duration::from_secs(1);
pub(super) const DESCRIPTOR_REFRESH_MARGIN_MS: u64 = 300_000;
pub(super) const WORK_OFFER_LIFETIME_MS: u64 = 120_000;
// Disposable refusal state is bounded per endpoint and evicts the oldest failed
// entry instead of letting one sender refuse every new nonce.
pub(super) const MAX_WORK_ATTEMPTS: usize = 4_096;
// Preserve each isolated verification lane's share when the other purpose is attacked.
pub(super) const MAX_WORK_ATTEMPTS_PER_PURPOSE: usize = MAX_WORK_ATTEMPTS / 2;
pub(super) const MAX_WORK_ATTEMPTS_PER_ENDPOINT: usize = 64;
pub(super) const MAX_INVALID_SOLUTIONS: u8 = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_grow_with_cores_from_a_sane_floor() {
        let one = Limits::for_cores(1);
        assert_eq!((one.operations, one.signup, one.verifications), (32, 4, 1));
        let four = Limits::for_cores(4);
        assert_eq!(
            (four.operations, four.ordinary, four.control, four.signup),
            (32, 24, 16, 8)
        );
        assert_eq!(four.verifications, 2);
        let eight = Limits::for_cores(8);
        assert_eq!(
            (
                eight.operations,
                eight.control,
                eight.public,
                eight.verifications
            ),
            (64, 16, 16, 4)
        );
        assert!(Limits::configured(None).operations >= 32);
        assert_eq!(Limits::configured(NonZeroUsize::new(8)), eight);
    }
}
