//! Shared declared-frame admission for bounded history exchanges; no mailbox semantics.
//! Reserving a complete declared frame precedes body allocation and never rolls
//! back successful prior reservations while an exchange remains alive.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::ProtocolResourceError;

/// Per-exchange complete-wire byte allowance, including every frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameByteBudget {
    limit: usize,
    used: usize,
}
impl FrameByteBudget {
    /// Creates a fixed byte allowance; zero permits no nonempty frame.
    #[must_use]
    pub const fn new(limit: usize) -> Self {
        Self { limit, used: 0 }
    }

    /// Complete declared wire bytes reserved by this exchange so far.
    #[must_use]
    pub const fn used_bytes(self) -> usize {
        self.used
    }

    /// Reserves before allocation; overflow or exhaustion leaves the prior total unchanged.
    pub fn reserve_frame_bytes(&mut self, bytes: usize) -> Result<(), ProtocolResourceError> {
        self.used = self
            .used
            .checked_add(bytes)
            .filter(|total| *total <= self.limit)
            .ok_or(ProtocolResourceError::FrameByteLimit)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_cumulative_limit_accepts_and_excess_preserves_prior_usage() {
        let mut budget = FrameByteBudget::new(100);
        assert!(budget.reserve_frame_bytes(60).is_ok());
        assert!(budget.reserve_frame_bytes(40).is_ok());
        assert!(matches!(
            budget.reserve_frame_bytes(1),
            Err(ProtocolResourceError::FrameByteLimit)
        ));
        assert_eq!(budget.used_bytes(), 100);
    }
    #[test]
    fn arithmetic_overflow_cannot_reopen_the_allowance() {
        let mut budget = FrameByteBudget::new(usize::MAX);
        assert!(budget.reserve_frame_bytes(usize::MAX).is_ok());
        assert!(matches!(
            budget.reserve_frame_bytes(1),
            Err(ProtocolResourceError::FrameByteLimit)
        ));
        assert_eq!(budget.used_bytes(), usize::MAX);
    }
}
