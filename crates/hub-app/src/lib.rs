//! Product use-case and application-state orchestration boundary.
//!
//! Phase 00 exposes baseline metadata only. Real use cases arrive in their
//! owning phases and must not be represented by fake application state.

pub const BASELINE_PHASE: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineStatus {
    pub baseline_phase: u8,
    pub planned_mvp_alpns: usize,
    pub backend_implemented: bool,
}

#[must_use]
pub fn baseline_status() -> BaselineStatus {
    BaselineStatus {
        baseline_phase: BASELINE_PHASE,
        planned_mvp_alpns: hub_net::hub_alpns().len(),
        backend_implemented: false,
    }
}
