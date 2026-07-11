//! Pure deterministic validation and trusted-view reduction.

pub mod error;
pub mod governance;

pub use error::{
    GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
};
pub use governance::{
    AcceptedGovernanceNode, BufferedGovernanceNode, DeviceGenerationState, DeviceGovernanceState,
    FreezeConstraint, GovernanceReduction, RejectedGovernanceNode, reduce_governance,
};

pub const CRATE_ROLE: &str = "deterministic validation, reducers, and materialized views";
