//! The capped doubling every retry schedule of this crate starts from; each schedule adds its own
//! spread on top, so devices that failed together do not retry in step.

use std::time::Duration;

/// The wait before the `failures`th retry: `first` for the first, doubled for each failure after
/// it up to `max_doublings` times, and never more than `cap`.
pub(crate) fn capped_doubling(
    failures: u32,
    first: Duration,
    max_doublings: u32,
    cap: Duration,
) -> Duration {
    let doublings = failures.saturating_sub(1).min(max_doublings);
    first
        .saturating_mul(2_u32.saturating_pow(doublings))
        .min(cap)
}

/// A uniform sample in `0..=span` from the OS, so devices that failed together do not retry
/// in step; `span` itself when the OS has no entropy.
fn random_up_to(span: Duration) -> Duration {
    use hub_crypto::{EntropySource, OsEntropy};
    let span_ms = u64::try_from(span.as_millis()).unwrap_or(u64::MAX);
    let mut bytes = [0_u8; 8];
    let sample_ms = if OsEntropy.fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes) % span_ms.saturating_add(1)
    } else {
        span_ms
    };
    Duration::from_millis(sample_ms)
}

/// The wait before the `failures`th retry of every jittered schedule of this crate: the
/// capped doubling from `first` to `cap`, then somewhere from half of it to all of it.
pub(crate) fn jittered(first: Duration, cap: Duration, failures: u32) -> Duration {
    let nominal = capped_doubling(failures, first, 16, cap);
    nominal / 2 + random_up_to(nominal / 2)
}

/// `nominal` lowered by a random part of up to `1/divisor` of it.
pub(crate) fn spread_down(nominal: Duration, divisor: u32) -> Duration {
    let spread = nominal / divisor;
    nominal - spread + random_up_to(spread)
}

/// `nominal` raised by a random part of up to `1/divisor` of it, never past `cap`.
pub(crate) fn spread_up(nominal: Duration, divisor: u32, cap: Duration) -> Duration {
    (nominal + random_up_to(nominal / divisor)).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: Duration = Duration::from_secs(2);
    const CAP: Duration = Duration::from_secs(300);

    #[test]
    fn the_wait_doubles_from_the_first_failure_up_to_the_cap() {
        let waits = [0, 1, 2, 3, 4, 8, 9, 10, 17, u32::MAX]
            .map(|failures| capped_doubling(failures, FIRST, 16, CAP).as_secs());
        assert_eq!(waits, [2, 2, 4, 8, 16, 256, 300, 300, 300, 300]);
    }

    #[test]
    fn the_doublings_stop_where_the_schedule_says() {
        let waits = [1, 4, 5, 6, 100]
            .map(|failures| capped_doubling(failures, Duration::from_secs(1), 3, CAP).as_secs());
        assert_eq!(waits, [1, 8, 8, 8, 8]);
    }

    #[test]
    fn jitter_stays_in_its_range_and_differs_between_draws() {
        let draws = (0..64)
            .map(|_| jittered(FIRST, CAP, 4))
            .collect::<std::collections::BTreeSet<_>>();
        assert!(draws.len() > 1);
        assert!(
            draws
                .iter()
                .all(|wait| (Duration::from_secs(8)..=Duration::from_secs(16)).contains(wait))
        );
        let down = spread_down(Duration::from_secs(10), 5);
        assert!((Duration::from_secs(8)..=Duration::from_secs(10)).contains(&down));
        let up = spread_up(Duration::from_secs(8), 4, CAP);
        assert!((Duration::from_secs(8)..=Duration::from_secs(10)).contains(&up));
        assert_eq!(spread_up(CAP, 4, CAP), CAP);
    }
}
