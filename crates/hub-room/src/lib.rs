//! Space governance, documents, moderation, and durability boundary.

mod account_authority;
#[cfg(test)]
mod account_authority_tests;
mod content_moderation;
mod governance;
mod scoped_log_staging;
mod scoped_space;
mod scoped_support_dependency;
mod scoped_support_signature;
mod scoped_writer_index;
mod scoped_writer_segment;
mod staging_document;

pub use account_authority::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};
pub use content_moderation::{
    MODERATION_EXEMPT, ModerationCover, ModerationPrune, ModerationPurge, ModerationRecord,
    ModerationSetting, NEWCOMER_MENTIONS, NEWCOMER_PROBATION_MS, SpaceModeration,
    new_member_wait_free_at, over_rate_limit, rate_limit_free_at, slow_mode_free_at,
    within_new_member_wait, within_newcomer_probation, within_slow_mode,
};
pub use governance::{
    BundleEpochStanding, CheckpointDigest, FUTURE_DATED_MS, Frontier, GovernanceDenial,
    GovernanceDeviceLoss, GovernanceDraft, GovernanceDraftError, GovernanceEvaluator,
    GovernanceInput, GovernanceJoinLink, GovernanceLossRecord, GovernanceReference,
    GovernanceRefusal, GovernanceRejectReason, GovernanceSnapshot, GovernanceState, GovernanceStub,
    GovernanceVerdict, GovernanceWait, GovernanceWordFilterPart, GovernanceWordFilterVersion,
    HEADER_CLOCK_ENTRY_BUDGET, InsertReport, MAX_VERDICT_CHANGES, MEMBER_COUNT_CACHE_BYTES,
    MemberCountCache, REMOVED_CHAIN_BOUND, RemoveReport, SubjectHeads, acceptance_header,
    governance_chain_ref, has_frontier,
};
pub use scoped_log_staging::{
    MAX_SCOPED_LOG_ACTIONS, RoomScopedLogStagingDocument, RoomScopedLogStagingError,
    RoomScopedLogStagingSnapshot,
};
pub use scoped_space::{
    AccessLevel, AccessSource, ChainAnchors, ContentNeed, GovernanceView, GrantLoss, GrantLosses,
    LaneChainId, LaneChainOperations, LaneForks, LaneOverlay, LanePosition, LaneProfile,
    LaneSegment, LaneStanding, LaneVerdict, PermissionLayer, PermissionOverrideLayer,
    PermissionOverrideLoss, ScopedAuthorization, ScopedChainCutoffs, ScopedChannelHistory,
    ScopedChannelKeyEpoch, ScopedHistoryAnchor, ScopedRejectReason, ScopedSpaceAvatarState,
    ScopedSpaceChannel, ScopedSpaceGenesis, ScopedSpaceInvite, ScopedSpaceMailboxRoute,
    ScopedSpaceRole, ScopedVoiceStanding, StatementReading, StatementTip, content_fingerprint,
    lane_holds_at, lane_losses, lane_profile, lane_standing_at,
};
/// The joint fold (plan slice S46h): the oracle the subject model and the
/// content index are tested against, for tests and the `fold-oracle` feature
/// only.
#[cfg(any(test, feature = "fold-oracle"))]
pub use scoped_space::{
    MAX_SCOPED_SPACE_OPERATIONS, ScopedAttachmentOrigin, ScopedDeviceLoss, ScopedRevocationRecord,
    ScopedSpaceDenial, ScopedSpaceError, ScopedSpaceJoinPolicyState, ScopedSpaceReduction,
    ScopedSpaceState, authorize_scoped_operation, extend_scoped_space, reduce_scoped_space,
    reduce_scoped_space_extensible,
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
