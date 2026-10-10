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
}
