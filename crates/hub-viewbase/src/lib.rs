//! Pure deterministic validation and trusted-view reduction.

pub mod account;
pub mod account_document;
pub mod checkpoint;
pub mod contacts;
pub mod domain;
pub mod error;
pub mod external_evidence;
pub mod governance;
pub mod governance_cas;
pub mod hub_card_governance_bootstrap;
pub mod manifest_catalog;
pub mod profile;
pub mod reducer;
pub mod relationship_direction;
pub mod relationship_document;
pub mod relationship_lane;
pub mod relationship_pair;
pub mod relationship_private;
pub mod relationship_projection;
pub mod relationship_retirement;
pub mod sender_authority;
pub mod served_devices;
pub mod source;
pub mod space_directory;
mod validated_governance;

#[cfg(test)]
mod relationship_private_tests;
#[cfg(test)]
mod relationship_projection_tests;
pub use account::{
    AccountRelationshipView, AccountViewBuildError, BuiltAccountView,
    ValidatedAccountViewCheckpoint, build_account_view, prepare_account_view_checkpoint,
    prepare_account_view_checkpoint_with_intervals, project_account_relationship,
};
pub use account_document::{
    AccountDocumentDescriptor, DocumentError, DocumentLimits, ExtractedDocument,
    RejectedDocumentOperation, RejectedDocumentOperationReason, account_document_operation_key,
    ensure_no_account_document_schema_rejections, extract_account_document_history,
    extract_saved_account_document, parse_account_document_operation_key,
};
pub use checkpoint::{
    AccountSourceReductions, AppliedAccountCheckpoint, SourceSelectorKey,
    is_prunable_activity_operation, prepare_account_checkpoint, reduce_account_sources,
    uncovered_activity_operations,
};
pub use contacts::{
    AcceptedContactEvidence, BufferedContactEvidence, ContactBufferReason, ContactEvidenceKind,
    ContactProjection, ContactProjectionError, ContactRejectionReason, MAX_CONTACT_OPERATIONS,
    MAX_CONTACT_VIEWS, RejectedContactEvidence, project_contacts,
};
pub use domain::{
    CausalDomainNode, DecodedDomainBody, DecodedDomainOperation, DocumentCatalog,
    DocumentCatalogError, DomainDecodeResult, DomainOperationRejectionReason,
    MAX_DOCUMENT_DESCRIPTORS, RejectedDomainOperation, decode_domain_operations,
};
pub use error::{
    GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
};
pub use external_evidence::{
    ExternalContactEvidenceCatalog, ExternalEvidenceCatalogError, ExternalEvidenceProvenance,
    MAX_EXTERNAL_CONTACT_OPERATIONS, MAX_EXTERNAL_EVIDENCE_ACCOUNTS,
};
pub use governance::{
    AcceptedGovernanceNode, BufferedGovernanceNode, CompleteGovernance, CompleteGovernanceError,
    DeviceGenerationState, DeviceGovernanceState, FreezeConstraint, GovernanceAuthoritySnapshot,
    GovernanceReduction, MAX_DERIVED_MANIFESTS, RejectedGovernanceNode, historical_manifests,
    reduce_governance, validate_complete_governance,
};
pub use governance_cas::{GovernanceCas, GovernanceCasSnapshot};
pub use hub_card_governance_bootstrap::{
    HubCardGovernanceBootstrapAuthorityError, ValidatedHubCardGovernanceBootstrap,
    validate_hub_card_governance_bootstrap,
};
pub use manifest_catalog::{
    HistoricalPacketAuthorError, MAX_MANIFEST_GOVERNANCE_BYTES, MAX_MANIFEST_GOVERNANCE_OPERATIONS,
    MAX_TRUSTED_MANIFESTS, ManifestCatalog, ManifestCatalogError, TrustedHistoricalManifest,
    TrustedManifestAnchor, ValidatedManifest, evaluate_historical_packet_author,
};
pub use profile::{
    AcceptedProfileOperation, BufferedProfileOperation, ProfileBufferReason, ProfileReduction,
    ProfileRejectionReason, RejectedProfileOperation, reduce_profile,
};
pub use reducer::{
    AccountReduceError, AccountReducerInput, AccountReduction, MAX_ACCOUNT_SOURCE_OPERATIONS,
    reduce_account,
};
pub use relationship_direction::{
    AcceptedRelationshipEvent, RelationshipDirectionInput, RelationshipDirectionQuarantine,
    RelationshipDirectionReduceError, RelationshipDirectionReduction,
    reduce_relationship_direction,
};
pub use relationship_document::{
    MAX_RELATIONSHIP_DOCUMENT_BYTES, MAX_RELATIONSHIP_EVENT_BYTES, MAX_RELATIONSHIP_EVENTS,
    MAX_RELATIONSHIP_FREEZE_BYTES, RelationshipDocument, RelationshipDocumentBaseline,
    RelationshipDocumentError, RelationshipDocumentMetrics, RelationshipDocumentSnapshot,
    RelationshipRecordApply, RelationshipRecordChange, ValidatedRelationshipDocumentPublication,
    prepare_relationship_document_publication,
};
pub use relationship_lane::{
    BufferedRelationshipEvent, EffectiveRelationshipFreeze, RejectedRelationshipEvent,
    RelationshipFreezeProvenance, RelationshipLaneBufferReason, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneReduceError, RelationshipLaneReduction,
    RelationshipLaneRejectionReason, RelationshipLaneSelector, reduce_relationship_lane,
};
pub use relationship_pair::{
    AcceptedPairRelationshipEvent, BufferedPairRelationshipEvent, PublicRelationshipEventKind,
    RejectedPairRelationshipEvent, RelationshipPairBufferReason, RelationshipPairInput,
    RelationshipPairReduceError, RelationshipPairReduction, RelationshipPairRejectionReason,
    reduce_relationship_pair,
};
pub use relationship_private::{
    AcceptedPrivateRelationshipPolicy, BlockInterval, BufferedPrivateRelationshipPolicy,
    MAX_PRIVATE_RELATIONSHIP_POLICIES, MAX_PRIVATE_RELATIONSHIP_POLICY_EDGES,
    MAX_PRIVATE_RELATIONSHIP_POLICY_TRAVERSAL_STEPS, MAX_UNSCOPED_PRIVATE_POLICY_REJECTIONS,
    PrivateRelationshipOverflowPolicy, PrivateRelationshipPolicyBufferReason,
    PrivateRelationshipPolicyInput, PrivateRelationshipPolicyKind,
    PrivateRelationshipPolicyReduceError, PrivateRelationshipPolicyReduction,
    PrivateRelationshipPolicyRejectionReason, PrivateRelationshipRetirement,
    RejectedPrivateRelationshipPolicy, blocked_policy_peers, reduce_private_relationship_policies,
};
pub use relationship_projection::{
    DeniedRelationshipDirection, DeniedRelationshipLane,
    MAX_RELATIONSHIP_CONTACT_PROJECTION_TRAVERSAL_STEPS, RelationshipContactProjection,
    RelationshipContactProjectionError, RelationshipContactProjectionInput,
    project_relationship_contact,
};
pub use relationship_retirement::{
    JudgedRelationshipRetirement, RelationshipRetirementReduction, RelationshipRetirementVerdict,
    retirement_verdict,
};
pub use sender_authority::{
    ArtifactAuthorityEvaluationError, PacketCarriagePolicy, PreparedArtifactAuthorityEvaluation,
    ValidatedArtifactGovernance, ValidatedArtifactGovernanceError,
    ValidatedHistoricalArtifactGovernance, ValidatedHistoricalArtifactGovernanceError,
    evaluate_historical_packet_artifact_authority, evaluate_packet_artifact_authority,
    evaluate_standalone_receipt_authorship,
};
pub use served_devices::served_devices;
pub use source::{
    AcceptedSourceOperation, BufferedSourceOperation, MAX_SOURCE_CANONICAL_BYTES,
    MAX_SOURCE_OPERATIONS, MAX_SOURCE_TRAVERSAL_STEPS, RejectedSourceOperation, SourceBufferReason,
    SourceReduceError, SourceReduction, SourceRejectionReason, VerifiedSignatures,
    reduce_source_generation, verified_signature_digest,
};
pub use space_directory::{SpaceDirectoryReduction, reduce_space_directory};
pub use validated_governance::{
    ValidatedGovernanceClosure, ValidatedGovernanceClosureError,
    ValidatedGovernanceClosureUnionError,
};

pub const CRATE_ROLE: &str = "deterministic validation, reducers, and materialized views";
