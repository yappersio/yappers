//! Per-bot bounds: a command budget and the output flood meter. Times are passed in, so the
//! tests drive them without sleeping.
use std::time::{Duration, Instant};

/// At most `rate` commands a second, with a burst of the same size.
pub struct TokenBucket {
    rate: f64,
    tokens: f64,
    last: Instant,
}

impl TokenBucket {
    pub fn new(rate: u32, now: Instant) -> Self {
        Self {
            rate: f64::from(rate),
            tokens: f64::from(rate),
            last: now,
        }
    }

    /// Takes one token, or answers `false` when the budget is spent.
    pub fn take(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.rate);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Counts a bot's output bytes per whole second; `flooding` once it wrote more than `limit`
/// bytes in each of `seconds` seconds in a row.
pub struct FloodMeter {
    limit: u64,
    seconds: u32,
    window_start: Instant,
    in_window: u64,
    over: u32,
}

impl FloodMeter {
    pub fn new(limit: u64, seconds: u32, now: Instant) -> Self {
        Self {
            limit,
            seconds,
            window_start: now,
            in_window: 0,
            over: 0,
        }
    }

    /// Records `bytes` written at `now`; answers whether the bot floods.
    pub fn record(&mut self, bytes: usize, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.window_start);
        if elapsed >= Duration::from_secs(1) {
            let whole = elapsed.as_secs();
            if self.in_window > self.limit && whole == 1 {
                self.over += 1;
            } else {
                // A quiet second (or more) breaks the run.
                self.over = 0;
            }
            self.window_start += Duration::from_secs(whole);
            self.in_window = 0;
        }
        self.in_window = self.in_window.saturating_add(bytes as u64);
        self.over + u32::from(self.in_window > self.limit) >= self.seconds
    }
}

/// The restart backoff: 1 s doubling to 60 s; a run that stayed up a minute starts it over.
pub struct Backoff {
    failures: u32,
}

impl Backoff {
    pub const fn new() -> Self {
        Self { failures: 0 }
    }

    pub fn next(&mut self, ran_for: Duration) -> Duration {
        if ran_for >= Duration::from_secs(60) {
            self.failures = 0;
        }
        let wait = Duration::from_secs(1 << self.failures.min(6)).min(Duration::from_secs(60));
        self.failures = self.failures.saturating_add(1);
        wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bucket_allows_a_burst_then_refills_at_its_rate() {
        let start = Instant::now();
        let mut bucket = TokenBucket::new(50, start);
        assert!((0..50).all(|_| bucket.take(start)));
        assert!(!bucket.take(start));
        assert!(bucket.take(start + Duration::from_millis(20)));
        assert!(!bucket.take(start + Duration::from_millis(20)));
        let later = start + Duration::from_secs(10);
        assert_eq!((0..60).filter(|_| bucket.take(later)).count(), 50);
    }

    #[test]
    fn five_loud_seconds_in_a_row_flood_and_a_quiet_one_resets() {
        let start = Instant::now();
        let mut meter = FloodMeter::new(1024, 5, start);
        let mut flooded = false;
        for second in 0..4 {
            flooded |= meter.record(2048, start + Duration::from_secs(second));
        }
        assert!(!flooded);
        // A quiet second breaks the run.
        assert!(!meter.record(10, start + Duration::from_secs(4)));
        for second in 5..9 {
            assert!(!meter.record(2048, start + Duration::from_secs(second)));
        }
        assert!(meter.record(2048, start + Duration::from_secs(9)));
    }

    #[test]
    fn backoff_doubles_to_a_minute_and_resets_after_a_long_run() {
        let mut backoff = Backoff::new();
        let short = Duration::from_secs(1);
        let waits: Vec<u64> = (0..8).map(|_| backoff.next(short).as_secs()).collect();
        assert_eq!(waits, vec![1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(backoff.next(Duration::from_secs(61)).as_secs(), 1);
    }
}
