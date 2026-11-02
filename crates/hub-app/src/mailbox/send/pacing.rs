//! Small bounded own-history submission window; it is not a background timer.
use std::collections::VecDeque;
/// Initial own-history pace retained from the existing sibling carrier.
#[derive(Default)]
pub struct OwnHistoryPacer {
    admitted: VecDeque<u64>,
}
impl OwnHistoryPacer {
    /// Admits at most 30 starts per minute, or returns the earliest next start.
    pub fn admit(&mut self, now_ms: u64) -> Result<(), u64> {
        while self
            .admitted
            .front()
            .is_some_and(|at| at.saturating_add(60_000) <= now_ms)
        {
            self.admitted.pop_front();
        }
        if self.admitted.len() >= 30 {
            return Err(self
                .admitted
                .front()
                .copied()
                .unwrap_or(now_ms)
                .saturating_add(60_000));
        }
        self.admitted.push_back(now_ms);
        Ok(())
    }
}
