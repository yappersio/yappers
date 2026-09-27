//! Space governance, documents, moderation, and durability boundary.

mod account_authority;
#[cfg(test)]
mod account_authority_tests;
mod governance;
mod scoped_log_staging;
mod scoped_space;
mod scoped_support_dependency;
mod scoped_support_signature;
mod scoped_writer_index;
mod scoped_writer_segment;
mod staging_document;

pub use account_authority::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};
pub use governance::{
    FUTURE_DATED_MS, Frontier, GovernanceDenial, GovernanceDeviceLoss, GovernanceDraft,
    GovernanceDraftError, GovernanceEvaluator, GovernanceInput, GovernanceLossRecord,
    GovernanceReference, GovernanceRefusal, GovernanceRejectReason, GovernanceSnapshot,
    GovernanceState, GovernanceVerdict, GovernanceWait, HEADER_CLOCK_ENTRY_BUDGET, InsertReport,
    MAX_VERDICT_CHANGES, REMOVED_CHAIN_BOUND, RemoveReport, SubjectHeads, acceptance_header,
    governance_chain_ref,
};
pub use scoped_log_staging::{
    MAX_SCOPED_LOG_ACTIONS, RoomScopedLogStagingDocument, RoomScopedLogStagingError,
    RoomScopedLogStagingSnapshot,
};
pub use scoped_space::{
    AccessLevel, AccessSource, ContentNeed, GovernanceView, GrantLoss, GrantLosses, LaneChainId,
    LaneChainOperations, LaneForks, LaneOverlay, LanePosition, LaneProfile, LaneSegment,
    LaneStanding, LaneVerdict, MAX_SCOPED_SPACE_OPERATIONS, ScopedAttachmentOrigin,
    ScopedAuthorization, ScopedChainCutoffs, ScopedChannelHistory, ScopedChannelKeyEpoch,
    ScopedDeviceLoss, ScopedHistoryAnchor, ScopedRejectReason, ScopedRevocationRecord,
    ScopedSpaceAvatarState, ScopedSpaceChannel, ScopedSpaceDenial, ScopedSpaceError,
    ScopedSpaceGenesis, ScopedSpaceInvite, ScopedSpaceJoinPolicyState, ScopedSpaceMailboxRoute,
    ScopedSpaceReduction, ScopedSpaceRole, ScopedSpaceState, ScopedVoiceStanding, StatementReading,
    StatementTip, authorize_scoped_operation, content_fingerprint, extend_scoped_space,
    extend_scoped_space_owned, lane_profile, lane_standing_at, reduce_scoped_space,
    reduce_scoped_space_extensible, retract_unadmitted,
};
pub use scoped_support_dependency::{
    ScopedSupportDependencyError, required_scoped_support_dependencies,
    validate_scoped_support_dependency,
};
pub use scoped_support_signature::{
    ScopedSupportSignatureError, VerifiedRoomScopedOperation, VerifiedScopedSupportSignature,
    verify_device_loss_provenance, verify_scoped_support_signature,
};
pub use scoped_writer_index::{
    MAX_ROOM_CHANNEL_INDEX_DOCUMENT_BYTES, RoomScopedWriterFrontier, RoomScopedWriterFrontierTip,
    RoomScopedWriterIndexError, RoomScopedWriterIndexSnapshot,
    RoomScopedWriterIndexStagingDocument,
};
pub use scoped_writer_segment::{
    MAX_SCOPED_WRITER_SEGMENT_ACTIONS, RoomScopedWriterSegmentError,
    RoomScopedWriterSegmentSnapshot, RoomScopedWriterSegmentStagingDocument,
};

pub const CRATE_ROLE: &str = "room authority, convergent history, and durability";
