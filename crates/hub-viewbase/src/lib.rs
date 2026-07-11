//! Pure deterministic validation and trusted-view reduction.

pub mod error;
pub mod governance;
pub mod manifest_catalog;

pub use error::{
    GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
};
pub use governance::{
    AcceptedGovernanceNode, BufferedGovernanceNode, DeviceGenerationState, DeviceGovernanceState,
    FreezeConstraint, GovernanceReduction, RejectedGovernanceNode, reduce_governance,
};
pub use manifest_catalog::{
    MAX_MANIFEST_GOVERNANCE_OPERATIONS, ManifestCatalog, ManifestCatalogError,
};

pub const CRATE_ROLE: &str = "deterministic validation, reducers, and materialized views";
