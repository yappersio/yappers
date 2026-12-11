//! In-memory sender signals the store never persists (owner decision
//! 2026-11-22): per-IP-prefix load and a refusal-ratio spam signal, kept for
//! the current hour only and dropped when it ends. IP-derived state is
//! personal data, so it never reaches disk.
//!
//! - **Source load.** On a direct connection the source is the IPv4 /24 or
//!   IPv6 /56. Admitted stranger requests and committed signups from one
//!   source past a free share cost rising work, at most [`SOURCE_MAX_BITS`]
//!   (many real people share a carrier NAT). Only admitted and committed
//!   entries count, never refused attempts, so one spammer on a shared
//!   prefix cannot raise everyone's cost for free. A relayed connection has
//!   no visible IP: it falls back to the store's endpoint accounting and work
//!   alone, never failing closed.
//! - **Spam signal.** A sender (endpoint) whose stranger requests are mostly
//!   refused (unknown or rotated entries, wrong invitation tokens, a spent
//!   budget) pays 4 more bits, or 8 when refusals outnumber admissions four
//!   to one. It lands on that endpoint only, never on its prefix. Asking for
//!   work is not a refusal here.
//!
//! The maps hold at most [`MAX_TRACKED`] keys each; past that a new key goes
//! untracked (fail open) until the hour rolls over.

use super::scheduler::Source;
use hub_mailbox_store::StoreError;
use std::{collections::HashMap, sync::Mutex};

/// A direct source: an IPv4 address or an IPv6 /48 -- the one hosted source key
/// ([`Source::wide`]) every per-source budget of the mailbox shares. An IPv4 address is also
/// counted under its /24 ([`Source::block`]), which gets [`BLOCK_SOURCES`] times each limit:
/// a carrier-grade NAT's users are not one source, and a /24 is still bounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct SourceKey(Source);

/// How many sources' limits one IPv4 /24 gets together.
const BLOCK_SOURCES: u32 = super::policy::BLOCK_SOURCES as u32;

impl SourceKey {
    /// None for a relayed connection, whose IP the mailbox cannot see.
    pub(super) fn of(source: Source) -> Option<Self> {
        match source {
            Source::Relayed => None,
            direct => Some(Self(direct.wide())),
        }
    }

    /// The keys this source is counted under, each with the multiple of a source's limit it
    /// gets: itself, then its IPv4 /24 when that is another key.
    fn keys(self) -> impl Iterator<Item = (Self, u32)> {
        let block = self.0.block();
        std::iter::once((self, 1)).chain((block != self.0).then_some((Self(block), BLOCK_SOURCES)))
    }
}

/// Counts one more under every key of `source`.
fn bump_all(map: &mut HashMap<SourceKey, u32>, source: Option<SourceKey>) {
    for (key, _) in source.into_iter().flat_map(SourceKey::keys) {
        if let Some(count) = tally(map, key) {
            *count = count.saturating_add(1);
        }
    }
}

/// Whether every key of `source` is still below `limit` (times its multiple).
fn below(map: &HashMap<SourceKey, u32>, source: Option<SourceKey>, limit: u32) -> bool {
    source
        .into_iter()
        .flat_map(SourceKey::keys)
        .all(|(key, times)| map.get(&key).copied().unwrap_or(0) < limit.saturating_mul(times))
}

/// The most bits any key of `source` asks for its count against `free` (times its multiple).
fn load_bits(map: &HashMap<SourceKey, u32>, source: Option<SourceKey>, free: u32) -> u8 {
    source
        .into_iter()
        .flat_map(SourceKey::keys)
        .filter_map(|(key, times)| {
            map.get(&key)
                .map(|count| rising_bits(*count, free.saturating_mul(times), SOURCE_MAX_BITS))
        })
        .max()
        .unwrap_or(0)
}

/// Stranger requests from one source per hour before they cost work.
pub(super) const SOURCE_FREE_REQUESTS_PER_HOUR: u32 = 400;
/// Signups from one source per hour before they cost work.
pub(super) const SOURCE_FREE_SIGNUPS_PER_HOUR: u32 = 64;
/// The most bits source load alone asks.
pub(super) const SOURCE_MAX_BITS: u8 = 12;
/// Keys tracked per map and hour.
pub(super) const MAX_TRACKED: usize = 65_536;
const HOUR_MS: u64 = 3_600_000;
const WIRE_MAX_BITS: u8 = hub_core::mailbox::work::MAX_WORK_BITS;

#[derive(Clone, Copy, Default)]
struct Tally {
    admitted: u32,
    refused: u32,
}

impl Tally {
    fn penalty(self) -> u8 {
        if self.refused < 4 || self.refused <= self.admitted {
            0
        } else if self.refused > self.admitted.saturating_mul(4) {
            8
        } else {
            4
        }
    }
}

#[derive(Default)]
struct Window {
    hour: u64,
    senders: HashMap<[u8; 32], Tally>,
    /// Admitted stranger requests per source.
    sources: HashMap<SourceKey, u32>,
    signups: HashMap<SourceKey, u32>,
    /// MB-13: wrong work solutions and minted offers per endpoint and per
    /// direct source this hour.
    failed: HashMap<[u8; 32], u32>,
    failed_sources: HashMap<SourceKey, u32>,
    offers: HashMap<[u8; 32], u32>,
    offer_sources: HashMap<SourceKey, u32>,
}

/// MB-13: wrong work solutions an endpoint may send per hour before its
/// solutions are no longer evaluated (each costs the server one Argon2 run
/// and the sender nothing), and per direct source prefix.
pub(super) const FAILED_SOLUTIONS_PER_ENDPOINT: u32 = 8;
pub(super) const FAILED_SOLUTIONS_PER_SOURCE: u32 = 64;
/// Work offers an endpoint (or a direct source prefix) may mint per hour.
pub(super) const OFFERS_PER_ENDPOINT: u32 = 30;
pub(super) const OFFERS_PER_SOURCE: u32 = 300;

fn tally<K: std::hash::Hash + Eq, V: Default>(map: &mut HashMap<K, V>, key: K) -> Option<&mut V> {
    if map.len() >= MAX_TRACKED && !map.contains_key(&key) {
        return None;
    }
    Some(map.entry(key).or_default())
}

/// None within `free` an hour, then 8 bits and two more per doubling.
pub(super) fn rising_bits(count: u32, free: u32, max: u8) -> u8 {
    let free = free.max(1);
    if count < free {
        return 0;
    }
    let bits = 8_u32.saturating_add((count / free).ilog2().saturating_mul(2));
    u8::try_from(bits).unwrap_or(u8::MAX).min(max)
}

/// Whether a stranger request refused with `error` counts as a spam signal.
pub(super) fn spam_refusal(error: &StoreError) -> bool {
    matches!(
        error,
        StoreError::Denied
            | StoreError::Auth
            | StoreError::Malformed
            | StoreError::AllocationClosed
            | StoreError::RetryLater
    )
}

#[derive(Default)]
pub(super) struct SenderSignals(Mutex<Window>);

impl SenderSignals {
    pub(super) fn poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    fn window(&self, now: u64) -> Result<std::sync::MutexGuard<'_, Window>, StoreError> {
        let mut window = self.0.lock().map_err(|_| StoreError::Poisoned)?;
        if window.hour != now / HOUR_MS {
            *window = Window {
                hour: now / HOUR_MS,
                ..Window::default()
            };
        }
        Ok(window)
    }

    /// The source-load bits and the spam penalty for a stranger request.
    pub(super) fn request_bits(
        &self,
        sender: &[u8; 32],
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<(u8, u8), StoreError> {
        let window = self.window(now)?;
        let load = load_bits(&window.sources, source, SOURCE_FREE_REQUESTS_PER_HOUR);
        let penalty = window
            .senders
            .get(sender)
            .copied()
            .unwrap_or_default()
            .penalty();
        Ok((load, penalty))
    }

    /// The bits a stranger request must carry beyond the store's own floor.
    pub(super) fn request_floor(
        &self,
        store_floor: u8,
        sender: &[u8; 32],
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<u8, StoreError> {
        let (load, penalty) = self.request_bits(sender, source, now)?;
        Ok(store_floor
            .max(load)
            .saturating_add(penalty)
            .min(WIRE_MAX_BITS))
    }

    /// MB-13: whether a work solution from `endpoint` may still be
    /// evaluated this hour; past its wrong-solution budget it is refused
    /// before any Argon2 run.
    pub(super) fn solution_allowed(
        &self,
        endpoint: &[u8; 32],
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<bool, StoreError> {
        let window = self.window(now)?;
        Ok(
            window.failed.get(endpoint).copied().unwrap_or(0) < FAILED_SOLUTIONS_PER_ENDPOINT
                && below(&window.failed_sources, source, FAILED_SOLUTIONS_PER_SOURCE),
        )
    }

    /// Records one wrong work solution.
    pub(super) fn record_failed_solution(
        &self,
        endpoint: &[u8; 32],
        source: Option<SourceKey>,
        now: u64,
    ) {
        let Ok(mut window) = self.window(now) else {
            return;
        };
        if let Some(count) = tally(&mut window.failed, *endpoint) {
            *count = count.saturating_add(1);
        }
        bump_all(&mut window.failed_sources, source);
    }

    /// MB-13: charges one minted work offer; false past the hour's budget,
    /// so offers are not free to mint for a sender that never solves them.
    pub(super) fn take_offer(
        &self,
        endpoint: &[u8; 32],
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<bool, StoreError> {
        let mut window = self.window(now)?;
        if window.offers.get(endpoint).copied().unwrap_or(0) >= OFFERS_PER_ENDPOINT
            || !below(&window.offer_sources, source, OFFERS_PER_SOURCE)
        {
            return Ok(false);
        }
        if let Some(count) = tally(&mut window.offers, *endpoint) {
            *count = count.saturating_add(1);
        }
        bump_all(&mut window.offer_sources, source);
        Ok(true)
    }

    /// Records one stranger request's outcome.
    pub(super) fn record_request(
        &self,
        sender: &[u8; 32],
        source: Option<SourceKey>,
        admitted: bool,
        now: u64,
    ) {
        let Ok(mut window) = self.window(now) else {
            return;
        };
        let bump = |tally: &mut Tally| {
            if admitted {
                tally.admitted = tally.admitted.saturating_add(1);
            } else {
                tally.refused = tally.refused.saturating_add(1);
            }
        };
        if let Some(tally) = tally(&mut window.senders, *sender) {
            bump(tally);
        }
        if admitted {
            bump_all(&mut window.sources, source);
        }
    }

    /// The source-load bits a signup must carry.
    pub(super) fn signup_bits(
        &self,
        source: Option<SourceKey>,
        now: u64,
    ) -> Result<u8, StoreError> {
        let window = self.window(now)?;
        Ok(load_bits(
            &window.signups,
            source,
            SOURCE_FREE_SIGNUPS_PER_HOUR,
        ))
    }

    /// Records one committed signup from `source`.
    pub(super) fn record_signup(&self, source: Option<SourceKey>, now: u64) {
        if let Ok(mut window) = self.window(now) {
            bump_all(&mut window.signups, source);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn source_keys_group_by_prefix_and_relayed_has_none() {
        let a = SourceKey::of(Source::of(Some("198.51.100.7".parse().unwrap())));
        let b = SourceKey::of(Source::of(Some("198.51.100.200".parse().unwrap())));
        assert!(a.is_some());
        assert_eq!(a, b);
        let v6 = |ip: &str| SourceKey::of(Source::of(Some(ip.parse().unwrap())));
        assert_eq!(v6("2001:db8:0:1::1"), v6("2001:db8:0:ff00::1"), "one /48");
        assert_ne!(v6("2001:db8:1::1"), v6("2001:db8:0:1::1"));
        assert_eq!(SourceKey::of(Source::Relayed), None);
    }

    #[test]
    fn a_busy_source_pays_rising_work_and_a_relayed_one_falls_back() {
        let signals = SenderSignals::default();
        let source = SourceKey::of(Source::of(Some("198.51.100.7".parse().unwrap())));
        for byte in 0..SOURCE_FREE_REQUESTS_PER_HOUR {
            let sender = [u8::try_from(byte % 256).unwrap(); 32];
            signals.record_request(&sender, source, true, NOW);
        }
        assert_eq!(signals.request_bits(&[1; 32], source, NOW).unwrap(), (8, 0));
        for _ in 0..1_000_000 {
            signals.record_request(&[2; 32], source, true, NOW);
        }
        assert_eq!(
            signals.request_bits(&[1; 32], source, NOW).unwrap().0,
            SOURCE_MAX_BITS,
            "a shared prefix never asks more than 12 bits"
        );
        // Relayed: no IP, no source load; never refused for it.
        assert_eq!(signals.request_bits(&[1; 32], None, NOW).unwrap(), (0, 0));
        // The next hour starts clean: nothing IP-derived outlives it.
        assert_eq!(
            signals
                .request_bits(&[1; 32], source, NOW + HOUR_MS)
                .unwrap(),
            (0, 0)
        );
    }

    /// One spammer behind a carrier NAT: its refused requests cost the
    /// prefix nothing, and its penalty stays its own.
    #[test]
    fn a_refused_spammer_cannot_raise_its_neighbours_cost() {
        let signals = SenderSignals::default();
        let source = SourceKey::of(Source::of(Some("100.64.0.9".parse().unwrap())));
        let spammer = [7; 32];
        for _ in 0..100_000 {
            signals.record_request(&spammer, source, false, NOW);
        }
        assert_eq!(signals.request_floor(0, &spammer, source, NOW).unwrap(), 8);
        assert_eq!(signals.request_floor(0, &[8; 32], source, NOW).unwrap(), 0);
    }

    #[test]
    fn mostly_refused_senders_pay_more() {
        let signals = SenderSignals::default();
        let spammer = [7; 32];
        for _ in 0..3 {
            signals.record_request(&spammer, None, false, NOW);
        }
        assert_eq!(signals.request_floor(0, &spammer, None, NOW).unwrap(), 0);
        signals.record_request(&spammer, None, false, NOW);
        assert_eq!(signals.request_floor(0, &spammer, None, NOW).unwrap(), 8);
        signals.record_request(&spammer, None, true, NOW);
        assert_eq!(signals.request_floor(2, &spammer, None, NOW).unwrap(), 6);
        assert_eq!(signals.request_floor(0, &[8; 32], None, NOW).unwrap(), 0);
        assert!(!spam_refusal(&StoreError::WorkRequired));
        assert!(spam_refusal(&StoreError::Denied));
    }

    /// Carrier-grade NAT: the addresses of one IPv4 /24 used to be one source, so one busy
    /// address made every neighbour pay. Each address now has its own share; the /24 only a
    /// looser ceiling of [`BLOCK_SOURCES`] shares.
    #[test]
    fn ipv4_addresses_of_one_block_have_their_own_share_under_a_looser_ceiling() {
        let signals = SenderSignals::default();
        let host = |ip: &str| SourceKey::of(Source::host(Some(ip.parse().unwrap())));
        let busy = host("100.64.0.9");
        for _ in 0..SOURCE_FREE_SIGNUPS_PER_HOUR {
            signals.record_signup(busy, NOW);
        }
        assert_eq!(signals.signup_bits(busy, NOW).unwrap(), 8);
        assert_eq!(
            signals.signup_bits(host("100.64.0.10"), NOW).unwrap(),
            0,
            "a neighbour behind the same /24 pays nothing for it"
        );
        for last in 11..14 {
            for _ in 0..SOURCE_FREE_SIGNUPS_PER_HOUR {
                signals.record_signup(host(&format!("100.64.0.{last}")), NOW);
            }
        }
        assert_eq!(
            signals.signup_bits(host("100.64.0.200"), NOW).unwrap(),
            8,
            "the /24 together still has a ceiling"
        );
        assert_eq!(signals.signup_bits(host("100.64.1.200"), NOW).unwrap(), 0);
    }

    #[test]
    fn signups_from_one_source_cost_work_past_its_share() {
        let signals = SenderSignals::default();
        let source = SourceKey::of(Source::of(Some("203.0.113.9".parse().unwrap())));
        for _ in 0..SOURCE_FREE_SIGNUPS_PER_HOUR {
            assert_eq!(signals.signup_bits(source, NOW).unwrap(), 0);
            signals.record_signup(source, NOW);
        }
        assert_eq!(signals.signup_bits(source, NOW).unwrap(), 8);
        assert_eq!(signals.signup_bits(None, NOW).unwrap(), 0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod work_abuse_tests {
    use super::*;

    /// MB-13: a sender that keeps sending wrong solutions stops getting them
    /// evaluated, and a sender cannot mint unlimited offers.
    #[test]
    fn wrong_solutions_and_offers_are_budgeted_per_sender() {
        let signals = SenderSignals::default();
        let (endpoint, now) = ([7; 32], 1_800_000_000_000);
        for _ in 0..FAILED_SOLUTIONS_PER_ENDPOINT {
            assert!(signals.solution_allowed(&endpoint, None, now).unwrap());
            signals.record_failed_solution(&endpoint, None, now);
        }
        assert!(!signals.solution_allowed(&endpoint, None, now).unwrap());
        assert!(signals.solution_allowed(&[8; 32], None, now).unwrap());
        for _ in 0..OFFERS_PER_ENDPOINT {
            assert!(signals.take_offer(&endpoint, None, now).unwrap());
        }
        assert!(!signals.take_offer(&endpoint, None, now).unwrap());
        // A new hour starts a new budget.
        assert!(
            signals
                .solution_allowed(&endpoint, None, now + HOUR_MS)
                .unwrap()
        );
    }
}
