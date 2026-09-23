//! Space governance, documents, moderation, and durability boundary.

mod account_authority;
mod scoped_support_signature;
pub use scoped_support_signature::{
    ScopedSupportSignatureError, VerifiedScopedSupportSignature, verify_scoped_support_signature,
};
#[cfg(test)]
mod account_authority_tests;
mod admission;
#[cfg(test)]
mod admission_tests;
mod author_lane;
mod authority;
mod ban_cutoff;
#[cfg(test)]
mod ban_cutoff_tests;
mod branding_provider;
#[cfg(test)]
mod branding_provider_tests;
mod channel_catch_up;
mod channel_index_admission;
#[cfg(test)]
mod channel_index_admission_tests;
mod channel_index_staging;
mod channel_metadata;
mod durability;
#[cfg(test)]
mod durability_tests;
mod generated_channel_index;
mod generation_checkpoint;
mod generation_staging;
mod generation_sync;
mod generation_transition;
mod governance;
mod governance_dag;
#[cfg(test)]
mod governance_dag_tests;
#[cfg(test)]
mod governance_tests;
mod lifecycle_directory;
#[cfg(test)]
mod lifecycle_directory_tests;
mod lifecycle_scheduler;
#[cfg(test)]
mod lifecycle_scheduler_tests;
mod lifecycle_sync_planner;
#[cfg(test)]
mod lifecycle_sync_planner_tests;
mod message_reducer;
mod open_join;
#[cfg(test)]
mod open_join_tests;
mod provider;
#[cfg(test)]
mod provider_tests;
mod recovery_document;
#[cfg(test)]
mod recovery_document_tests;
mod retained_recovery;
mod retention_admission;
mod retention_authority;
mod retention_evidence;
mod retention_recovery;
mod room_metadata;
mod scoped_log_staging;
mod scoped_space;
mod scoped_writer_index;
mod scoped_writer_segment;
mod segment_admission;
#[cfg(test)]
mod segment_admission_tests;
mod segment_index;
mod segment_staging;
mod staging_document;
#[cfg(test)]
mod staging_document_tests;
mod sync_document;
#[cfg(test)]
mod sync_document_tests;
mod terminal_governance;

pub use account_authority::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};
pub use admission::{
    AcceptedRoomCoreCandidate, AcceptedRoomLaneCatalog, AcceptedRoomLaneHead,
    AcceptedRoomLaneIndex, AcceptedRoomRecovery, MAX_ROOM_ACCOUNT_AUTHORITIES,
    ReboundRoomAuthority, RoomAccountAuthority, RoomAccountAuthorityBinding,
    RoomApprovalJoinAdmissionVerificationError, RoomApprovalJoinAdmissionVerificationInput,
    RoomApprovalJoinDenialAuthorityBinding, RoomApprovalJoinDenialVerificationError,
    RoomApprovalJoinDenialVerificationInput, RoomAuthorityHead, RoomAuthorityRebindInput,
    RoomCoreAdmissionError, RoomCoreAdmissionInput, RoomCoreCheckpointUpdateAdmissionInput,
    RoomCoreRecoveryInput, RoomCoreRetentionRecoveryInput, RoomCoreUpdateAdmissionInput,
    RoomMetadataRecoveryAuthority, VerifiedRoomApprovalJoinAdmission,
    VerifiedRoomApprovalJoinDenial, admit_room_core_candidate,
    admit_room_core_checkpoint_update_candidate, admit_room_core_update_candidate,
    audit_authority_admitted_room_governance_evidence, rebind_room_authority,
    recover_checkpointed_room_core, recover_room_core, recover_room_core_from_retention,
    reduce_authority_admitted_room_governance, verify_current_room_approval_join_admission,
    verify_current_room_approval_join_denial,
};
pub use author_lane::{
    AccountAuthorizedRoomLaneReduction, BufferedRoomOperation, RejectedRoomOperation,
    RoomAuthorLaneBufferReason, RoomAuthorLaneInput, RoomAuthorLaneReduceError,
    RoomAuthorLaneRejectionReason, RoomAuthorLaneSelector, RoomLaneHeadWitnessError,
    RoomLaneHeadWitnessInput, ScopedSupportDependencyError, reduce_account_authorized_room_lane,
    required_scoped_support_dependencies, validate_scoped_support_dependency,
    verify_room_lane_head_witness,
};
pub use authority::{
    RoomGenesisAuthorityError, VerifiedRoomGenesis, verify_room_genesis_authority,
};
pub use branding_provider::{
    MAX_ROOM_BRANDING_PROVIDER_CANDIDATES, MAX_ROOM_BRANDING_PROVIDER_HIGH_WATER,
    RoomBrandingProviderAccountAuthority, RoomBrandingProviderAdmissionInput,
    RoomBrandingProviderApply, RoomBrandingProviderBook, RoomBrandingProviderBookSnapshot,
    RoomBrandingProviderCandidatesInput, RoomBrandingProviderError, RoomBrandingProviderKey,
    RoomBrandingProviderRecord, RoomBrandingProviderSelectionInput,
};
pub use channel_catch_up::{
    AcceptedRoomChannelCatchUp, RoomChannelCatchUpAdmissionError, RoomChannelCatchUpAdmissionInput,
    admit_room_channel_catch_up, admit_room_channel_catch_up_recovery,
};
pub use channel_index_admission::{
    AcceptedRoomChannelIndexCandidate, RetainedRoomChannelIndexRecoveryInput,
    RoomChannelIndexAdmissionError, RoomChannelIndexAdmissionInput, RoomChannelIndexRecoveryInput,
    admit_generated_room_channel_index_candidate, admit_room_channel_index_candidate,
    recover_persisted_retained_room_channel_index, recover_retained_room_channel_index,
    recover_room_channel_index,
};
pub use channel_index_staging::{
    MAX_ROOM_CHANNEL_INDEX_DOCUMENT_BYTES, MAX_ROOM_CHANNEL_INDEX_OPERATION_BYTES,
    MAX_ROOM_CHANNEL_INDEX_OPERATIONS, RoomChannelIndexCheckpoint, RoomChannelIndexStagingDocument,
    RoomChannelIndexStagingError, RoomChannelIndexStagingSnapshot,
};
pub use channel_metadata::{
    AcceptedRoomChannelMetadataInput, RejectedRoomChannelOperation, RoomCategoryView,
    RoomChannelMetadataError, RoomChannelMetadataReduction, RoomChannelRejectionReason,
    RoomChannelView, reduce_room_channel_metadata,
};
pub use durability::{
    MAX_ROOM_DURABILITY_CANDIDATES, MAX_ROOM_DURABILITY_REPLICAS, RoomDurabilityAccountAuthority,
    RoomDurabilityAdmissionInput, RoomDurabilityApply, RoomDurabilityBook,
    RoomDurabilityBookSnapshot, RoomDurabilityError, RoomDurabilityLaneSnapshot,
    RoomDurabilityProviderKey, RoomDurabilitySelectionInput, RoomDurabilityStatus,
};
pub use generated_channel_index::{
    GeneratedRoomChannelIndexError, GeneratedRoomChannelIndexProjection,
    project_accepted_generated_room_channel_index, project_generated_room_channel_index,
    project_retained_room_segments_after_retention,
};
pub use generation_checkpoint::{
    PreparedRoomCoreGenerationCheckpoint, RoomCoreGenerationCheckpointBuildError,
    StagedRoomCoreGenerationCheckpoint,
};
pub use generation_staging::{
    RoomCoreGenerationApply, RoomCoreGenerationBaseline, RoomCoreGenerationChangeRole,
    RoomCoreGenerationMetrics, RoomCoreGenerationOperationChange, RoomCoreGenerationSnapshot,
    RoomCoreGenerationStagingDocument, RoomCoreGenerationStagingError, ValidatedRoomCoreGeneration,
    validate_room_core_generation_changes, validate_room_core_generation_snapshot,
};
pub use generation_sync::{
    RoomCoreGenerationPreparedReceive, RoomCoreGenerationPreparedSend, RoomCoreGenerationSyncApply,
    RoomCoreGenerationSyncStaging,
};
pub use generation_transition::{
    RoomCoreGenerationAuthoringContext, RoomCoreGenerationChainAccumulator,
    RoomCoreGenerationTransitionError,
};
pub use governance::{
    AcceptedRoomGovernance, AcceptedRoomInvite, AcceptedRoomInviteState,
    AcceptedRoomJoinLinkCreate, AcceptedRoomJoinLinkCreateState, RejectedSemanticRoomGovernance,
    RoomGovernanceEvidence, RoomGovernanceEvidenceDisposition, RoomGovernanceEvidenceError,
    RoomGovernanceEvidenceSet, RoomGovernanceInput, RoomGovernanceReduceError,
    RoomGovernanceReduction, RoomGovernanceRejectionReason, RoomGovernanceState,
    RoomGovernanceStateBan, RoomGovernanceStateInvite, RoomGovernanceStateJoinLink,
    RoomMembershipWitnessError, reduce_room_governance,
};
pub use governance_dag::{
    BufferedRoomGovernance, CausallyAdmittedRoomGovernance, RejectedRoomGovernance,
    RoomGovernanceDagBufferReason, RoomGovernanceDagInput, RoomGovernanceDagReduceError,
    RoomGovernanceDagReduction, RoomGovernanceDagRejectionReason, reduce_room_governance_dag,
};
pub use lifecycle_directory::{
    MAX_ROOM_LIFECYCLE_DIRECTORY_INPUTS, RoomLifecycleDirectoryCandidate,
    RoomLifecycleDirectoryError, RoomLifecycleDirectoryInput, RoomLifecycleDirectoryPeer,
    RoomLifecycleLocalDevice, admit_room_lifecycle_authority_candidate,
    admit_room_lifecycle_provider_candidate, select_room_lifecycle_peers,
};
pub use lifecycle_scheduler::{
    RoomSyncAuthorityProvenance, RoomSyncDeferred, RoomSyncDeferredReason, RoomSyncDispatch,
    RoomSyncDispatchLease, RoomSyncProviderKey, RoomSyncScheduler, RoomSyncSchedulerError,
    RoomSyncSchedulerSnapshot, RoomSyncSchedulerStep, RoomSyncWork, RoomSyncWorkId,
    RoomSyncWorkKind, RoomSyncWorkOutcome, RoomSyncWorkScope,
};
pub use lifecycle_sync_planner::{
    RoomSyncPlanInput, RoomSyncPlannerError, RoomSyncTargetInput, plan_room_sync_work,
};
pub use message_reducer::{
    AdmittedRoomMessageOperationsInput, MAX_REDUCED_MESSAGE_OPERATIONS,
    RejectedRoomMessageOperation, RoomMessageReactionView, RoomMessageReduceError,
    RoomMessageReduceInput, RoomMessageReduction, RoomMessageRejectionReason, RoomMessageView,
    reduce_admitted_room_message_operations, reduce_room_messages,
};
pub use open_join::{RoomOpenJoinBindingError, validate_room_open_join_request_binding};
pub use provider::{
    MAX_ROOM_PROVIDER_CANDIDATES, RoomProviderAdmissionInput, RoomProviderApply, RoomProviderBook,
    RoomProviderBookSnapshot, RoomProviderError, RoomProviderKey, RoomProviderRecord,
    RoomProviderSelectionInput,
};
pub use recovery_document::{
    PreparedRoomRecoveryDocument, PreparedRoomRecoveryDocumentError,
    PreparedRoomRecoveryIndexTransition,
};
pub use retained_recovery::{
    AcceptedExistingRoomUnion, AcceptedRetainedRoomClosure, AcceptedSiblingRetainedRoomClosure,
    ExistingRoomUnionAdmissionInput, ExistingRoomUnionDocuments, RetainedRoomChannelIndexDocument,
    RetainedRoomClosureRecoveryError, RetainedRoomClosureRecoveryInput, RetainedRoomCoreDocument,
    RetainedRoomSegmentDocument, RoomSiblingAuthorityReferenceError, admit_existing_room_union,
    recover_persisted_retained_room_closure, recover_retained_room_closure,
    recover_sibling_retained_room_closure, validate_sibling_authority_reference,
};
#[doc(hidden)]
pub use retained_recovery::{
    RetainedRoomAuthorityAudit, RetainedRoomIndexAudit, RetainedRoomRetentionAudit,
    RetainedRoomSegmentAudit, recover_checkpointed_persisted_retained_room_closure,
};
pub use retention_admission::{
    AcceptedRoomRetentionEvidence, RoomRetentionAdmissionError, RoomRetentionAdmissionInput,
    RoomRetentionRecoveryAdmissionInput, RoomRetentionRecoveryEvidence,
    admit_room_retention_evidence, finalize_persisted_room_retention_recovery_evidence,
    finalize_room_retention_recovery_evidence, verify_room_retention_recovery_evidence,
};
pub use retention_authority::{
    ImportedRoomRetentionAuthorities, ImportedRoomRetentionAuthority, RoomRetentionAuthorityError,
    RoomRetentionAuthorityInput, import_room_retention_authorities,
};
pub use retention_evidence::{
    AssembledRoomRetentionLaneEvidence, CompactRoomRetentionLaneEvidenceInput,
    RoomRetentionLaneEvidenceError, RoomRetentionLaneEvidenceInput,
    assemble_compact_room_retention_lane_evidence, assemble_room_retention_lane_evidence,
};
pub use retention_recovery::{
    AcceptedRoomRetentionRecovery, RoomRetentionBootstrapRecoveryInput, RoomRetentionRecoveryError,
    RoomRetentionRecoveryInput, recover_room_retention_prefix,
    recover_room_retention_prefix_for_bootstrap,
};
pub use room_metadata::{
    AcceptedRoomMetadataInput, RoomMetadataReduction, RoomMetadataReductionError,
    reduce_room_metadata,
};
pub use scoped_log_staging::{
    MAX_SCOPED_LOG_ACTIONS, RoomScopedLogStagingDocument, RoomScopedLogStagingError,
    RoomScopedLogStagingSnapshot,
};
pub use scoped_space::{
    MAX_SCOPED_SPACE_OPERATIONS, ScopedAttachmentOrigin, ScopedAuthorization, ScopedChainCutoffs,
    ScopedChannelKeyEpoch, ScopedRejectReason, ScopedRevocationRecord, ScopedSpaceAvatarState,
    ScopedSpaceChannel, ScopedSpaceDenial, ScopedSpaceError, ScopedSpaceGenesis, ScopedSpaceInvite,
    ScopedSpaceJoinPolicyState, ScopedSpaceReduction, ScopedSpaceRole, ScopedSpaceState,
    authorize_scoped_operation, extend_scoped_space, reduce_scoped_space,
    reduce_scoped_space_extensible,
};
pub use scoped_writer_index::{
    RoomScopedWriterFrontier, RoomScopedWriterFrontierTip, RoomScopedWriterIndexError,
    RoomScopedWriterIndexSnapshot, RoomScopedWriterIndexStagingDocument,
};
pub use scoped_writer_segment::{
    MAX_SCOPED_WRITER_SEGMENT_ACTIONS, RoomScopedWriterSegmentError,
    RoomScopedWriterSegmentSnapshot, RoomScopedWriterSegmentStagingDocument,
};
pub use segment_admission::{
    AcceptedRoomSegmentCandidate, RoomSegmentAdmissionError, RoomSegmentAdmissionInput,
    RoomSegmentRecoveryInput, admit_room_segment_candidate, recover_room_segment,
};
pub use segment_index::{
    GeneratedRoomSegmentIndexInput, RecoveredRoomSegmentIndexInput, RoomSegmentIndexInput,
    RoomSegmentIndexReduceError, RoomSegmentIndexReduction, RoomSegmentIndexState,
    RoomSegmentRecord, reduce_generated_room_segment_index, reduce_recovered_room_segment_index,
    reduce_room_segment_index,
};
pub use segment_staging::{
    RoomSegmentLiveChangeApply, RoomSegmentLiveChangeCandidate, RoomSegmentStagingApply,
    RoomSegmentStagingDocument, RoomSegmentStagingError, RoomSegmentStagingMetrics,
    RoomSegmentStagingSnapshot, derive_room_segment_snapshot_hash,
};
pub use staging_document::{
    MAX_ROOM_CORE_CHANGE_BYTES, MAX_ROOM_CORE_CHANGES, MAX_ROOM_CORE_DOCUMENT_BYTES,
    MAX_ROOM_CORE_HEADS, MAX_ROOM_CORE_INCOMING_CHANGE_BYTES, MAX_ROOM_CORE_OPERATION_BYTES,
    MAX_ROOM_CORE_TOTAL_OPERATION_BYTES, RoomCoreStagingApply, RoomCoreStagingDocument,
    RoomCoreStagingDocumentError, RoomCoreStagingLimits, RoomCoreStagingMetrics,
    RoomCoreStagingSnapshot,
};
pub use sync_document::{
    RoomDocumentSyncApply, RoomDocumentSyncError, RoomDocumentSyncSnapshot, RoomDocumentSyncStaging,
};
pub use terminal_governance::{AcceptedTerminalGovernanceWitness, TerminalGovernanceWitnessError};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";
