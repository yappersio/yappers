//! Space governance, documents, moderation, and durability boundary.

mod account_authority;
#[cfg(test)]
mod account_authority_tests;
mod content_moderation;
mod governance;
mod scoped_space;
mod scoped_support_dependency;
mod scoped_support_signature;

pub use account_authority::{AcceptedRoomAccountAuthority, RoomAccountAuthorityError};
pub use content_moderation::{
    JoinGuardVersion, MODERATION_EXEMPT, ModerationCover, ModerationPrune, ModerationPurge,
    ModerationRecord, ModerationSetting, ModerationTimeout, NEWCOMER_MENTIONS,
    NEWCOMER_PROBATION_MS, OnboardingAcceptance, OnboardingVersion, SpaceModeration, lane_stamp,
    lane_time_backwards, new_member_wait_free_at, over_rate_limit, prune_cutoff_allowed,
    rate_limit_free_at, slow_mode_free_at, timeout_until_allowed, within_new_member_wait,
    within_newcomer_probation, within_slow_mode,
};
pub use governance::{
    BundleEpochStanding, CheckpointDigest, FUTURE_DATED_MS, Frontier, GovernanceAutoModPart,
    GovernanceAutoModVersion, GovernanceDenial, GovernanceDraft, GovernanceDraftError,
    GovernanceEvaluator, GovernanceInput, GovernanceJoinLink, GovernanceOwnershipOffer,
    GovernanceReference, GovernanceRefusal, GovernanceRejectReason, GovernanceSnapshot,
    GovernanceState, GovernanceStub, GovernanceVerdict, GovernanceWait, GovernanceWordFilterPart,
    GovernanceWordFilterVersion, InsertReport, MAX_VERDICT_CHANGES, OwnCreationStanding,
    REMOVED_CHAIN_BOUND, RemoveReport, SubjectHeads, acceptance_header, governance_chain_ref,
    has_frontier, is_clock_bounded, is_voidable,
};
/// The most operations one scoped admission or fold takes at once.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_SCOPED_LOG_ACTIONS: usize = 10_000;
pub use scoped_space::{
    AccessLevel, AccessSource, ChainAnchors, ContentNeed, GovernanceView, GrantLoss, GrantLosses,
    LaneChainId, LaneChainOperations, LaneForks, LanePosition, LaneProfile, LaneSegment,
    LaneStanding, LaneVerdict, PermissionLayer, PermissionOverrideLayer, PermissionOverrideLoss,
    ScopedAuthorization, ScopedChannelHistory, ScopedChannelKeyEpoch, ScopedCoverState,
    ScopedForumTags, ScopedHistoryAnchor, ScopedRejectReason, ScopedSpaceAvatarState,
    ScopedSpaceChannel, ScopedSpaceGenesis, ScopedSpaceInvite, ScopedSpaceRole, ScopedSpaceSound,
    ScopedSpaceThread, ScopedVoiceStanding, app_pin_refusal, content_fingerprint, lane_holds_at,
    lane_losses, lane_profile, lane_role_holds_at, lane_standing_at, lane_time_thresholds,
    loss_refuses, loss_takes,
};
/// The joint fold (plan slice S46h): the oracle the subject model and the
/// content index are tested against, for tests and the `fold-oracle` feature
/// only.
#[cfg(any(test, feature = "fold-oracle"))]
pub use scoped_space::{
    MAX_SCOPED_SPACE_OPERATIONS, ScopedAttachmentOrigin, ScopedSpaceDenial, ScopedSpaceError,
    ScopedSpaceJoinPolicyState, ScopedSpaceReduction, ScopedSpaceState, authorize_scoped_operation,
    extend_scoped_space, reduce_scoped_space, reduce_scoped_space_extensible,
};
pub use scoped_support_dependency::{
    ScopedSupportDependencyError, required_scoped_support_dependencies,
    validate_scoped_support_dependency,
};
pub use scoped_support_signature::{
    ScopedSupportSignatureError, VerifiedRoomScopedOperation, VerifiedScopedSupportSignature,
    verify_device_past_fix_provenance, verify_scoped_support_signature,
    verify_signed_before_device_removal, verify_space_title_record_provenance,
};
