//! Pure deterministic validation and trusted-view reduction.

pub mod domain;
pub mod error;
pub mod governance;
pub mod manifest_catalog;
pub mod source;

pub use domain::{
    BufferedDomainOperation, DecodedDomainBody, DecodedDomainOperation, DocumentCatalog,
    DocumentCatalogError, DomainDecodeResult, DomainOperationBufferReason,
    DomainOperationRejectionReason, MAX_DOCUMENT_DESCRIPTORS, RejectedDomainOperation,
    decode_domain_operations,
};
pub use error::{
    GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
};
pub use governance::{
    AcceptedGovernanceNode, BufferedGovernanceNode, CompleteGovernance, CompleteGovernanceError,
    DeviceGenerationState, DeviceGovernanceState, FreezeConstraint, GovernanceReduction,
    RejectedGovernanceNode, reduce_governance, validate_complete_governance,
};
pub use manifest_catalog::{
    MAX_MANIFEST_GOVERNANCE_BYTES, MAX_MANIFEST_GOVERNANCE_OPERATIONS, MAX_TRUSTED_MANIFESTS,
    ManifestCatalog, ManifestCatalogError,
};
pub use source::{
    AcceptedSourceOperation, BufferedSourceOperation, MAX_SOURCE_OPERATIONS,
    MAX_SOURCE_TRAVERSAL_STEPS, RejectedSourceOperation, SourceBufferReason, SourceReduceError,
    SourceReduction, SourceRejectionReason, reduce_source_generation,
};

pub const CRATE_ROLE: &str = "deterministic validation, reducers, and materialized views";
