//! The scoped protocol's shared Space types and its content judge (ADR
//! 0055).
//!
//! The types here are what the subject-model governance
//! (`crate::governance`) reports a Space's state in -- its genesis,
//! invites, channels, categories, roles, epochs and mailbox routes -- and
//! every scoped verdict ([`ScopedAuthorization`],
//! [`ScopedRejectReason`]).
//!
//! # Content judge
//!
//! How a writer-lane position stands against final governance (plan slice
//! S46b) lives in the `judge` module, which reads governance through the
//! [`GovernanceView`] trait the governance snapshot implements;
//! [`lane_standing_at`] judges one position. The `profile` module turns
//! those judgments into a lane chain's segments ([`lane_profile`]) and
//! gives a forked chain's fork verdict ([`LaneChainOperations::forks`]), and
//! the `fingerprint` module digests what a (channel, account) pair's lanes
//! are judged against ([`content_fingerprint`]).
//!
//! # The joint fold
//!
//! The `fold` module is the pure authority reducer that once folded a
//! Space's whole history. Since plan slice S46h nothing in production runs
//! it: it stays as the oracle the subject model and the content index are
//! tested against, compiled only for tests and under the `fold-oracle`
//! feature, which this crate's integration tests and hub-app's tests enable.

use hub_core::{
    channel_key_epoch::ChannelKeyEpochIdBody,
    fractional_index::OrderKey,
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomOperationId},
    room::RoomName,
    room_channel::{RoomChannelName, RoomChannelTopic},
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        ForumTag, RoomChannelCreatedAction, RoomChannelType, RoomIconId, RoomRoleColor,
        RoomScopedCover, RoomScopedSpaceAvatar, RoomSoundClipRef, RoomSoundEmoji, RoomSoundName,
        ThreadAutoArchive, ThreadTitle,
    },
};

/// Whether a channel creation marks the Space's hidden expressions channel
/// (review M2): only a text channel holds the sticker pack.
pub(crate) fn marks_expressions_channel(created: &RoomChannelCreatedAction) -> bool {
    created.ext.expressions.is_some() && created.channel_type == RoomChannelType::TEXT
}

mod fingerprint;
#[cfg(any(test, feature = "fold-oracle"))]
mod fold;
pub(crate) mod judge;
#[cfg(test)]
mod judge_tests;
mod profile;

pub use fingerprint::content_fingerprint;

/// Why a pin following `current` (the app pin it had seen) is refused, if it
/// is: an epoch below the current one (HUNT-apps-7), or another app mode within
/// the same epoch (HUNT-apps-10/11): a mode changes only with a new epoch. The
/// fold and the subject model (`governance::rules`) both apply exactly this rule.
#[must_use]
pub fn app_pin_refusal(
    current: &hub_core::room_app_controls::RoomChannelAppSetAction,
    pin: &hub_core::room_app_controls::RoomChannelAppSetAction,
) -> Option<ScopedRejectReason> {
    if pin.state_epoch < current.state_epoch {
        Some(ScopedRejectReason::AppEpochMovesBack)
    } else if pin.state_epoch == current.state_epoch && pin.mode != current.mode {
        Some(ScopedRejectReason::AppModeChangeDenied)
    } else {
        None
    }
}

#[cfg(any(test, feature = "fold-oracle"))]
pub use fold::{
    MAX_SCOPED_SPACE_OPERATIONS, ScopedAttachmentOrigin, ScopedSpaceDenial, ScopedSpaceError,
    ScopedSpaceJoinPolicyState, ScopedSpaceReduction, ScopedSpaceState, authorize_scoped_operation,
    extend_scoped_space, reduce_scoped_space, reduce_scoped_space_extensible,
};
pub use judge::{
    AccessLevel, AccessSource, ChainAnchors, ContentNeed, GovernanceView, GrantLoss, GrantLosses,
    LaneChainId, LanePosition, LaneStanding, PermissionLayer, PermissionOverrideLayer,
    PermissionOverrideLoss, lane_holds_at, lane_role_holds_at, lane_standing_at,
    lane_time_thresholds, loss_refuses, loss_takes,
};
pub use profile::{
    LaneChainOperations, LaneForks, LaneProfile, LaneSegment, LaneVerdict, lane_losses,
    lane_profile, lane_restores,
};

/// The Space's immutable founding facts: its founder -- its first owner,
/// which a transfer may hand the Space on from (ADR 0055 plan slice S38) --
/// display name and the permission mask every current member holds beside
/// its roles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceGenesis {
    pub identity: hub_core::room_scoped_control::RoomScopedGenesisIdBody,
    pub founder_account_id: AccountId,
    pub name: RoomName,
    pub default_member_permissions: RoomPermissions,
    pub operation_id: RoomOperationId,
}

/// One open or resolved target invitation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceInvite {
    pub issuer_account_id: AccountId,
    /// The device that signed the invite: the one that cancels it once it
    /// expired (adversarial review 2026-11-12, G6).
    pub issuer_device_id: DeviceId,
    pub target_account_id: AccountId,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    /// The acceptance operation ID, once consumed.
    pub accepted_by: Option<RoomOperationId>,
    pub cancelled: bool,
}

/// One created channel's authority-scope record. Its type is the one its
/// `CHANNEL_CREATED` names, which no later operation changes; its name,
/// topic and icon (test round 1, T10) are the ones the fold applied last,
/// and `archived` names the first `CHANNEL_ARCHIVED` it applied, which
/// deletes the channel for good (ADR 0055 plan slice S41b; see "Channel and
/// Space settings" in the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceChannel {
    pub operation_id: RoomOperationId,
    pub name: RoomChannelName,
    pub topic: Option<RoomChannelTopic>,
    /// The icon shown before its name; `None` for none.
    pub icon: Option<RoomIconId>,
    /// #214: the text channel this voice or app channel names as its own
    /// chat, declared; `None` for none. Whether it is effective for a reader
    /// is [`GovernanceState::channel_chat`]'s answer.
    pub chat: Option<RoomChannelId>,
    /// 2026-11-29 covers: the channel's cover and the `CHANNEL_UPDATED`
    /// that set it; `None` for none.
    pub cover: Option<ScopedCoverState>,
    pub channel_type: RoomChannelType,
    /// The channel is the hidden expressions channel that holds the Space
    /// sticker pack: new clients keep it out of the channel list, unread
    /// counts, search and notifications. Its messages still sync and read.
    pub expressions: bool,
    pub archived: Option<RoomOperationId>,
}

/// How an account may take part in a voice channel (plan milestone M12; see
/// `ScopedSpaceState::voice_standing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedVoiceStanding {
    /// Joins the channel and hears it, and nothing it sends is played.
    Listen,
    /// Joins the channel, hears it and is heard.
    Speak,
}

/// How much of a channel's history an account reads (ADR 0055 plan slice
/// S35; see `ScopedSpaceState::channel_history` and "History entitlement"
/// in the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopedChannelHistory {
    /// Every epoch and every message the channel retains.
    AllRetained,
    /// Only what its anchor's epoch and later ones carry, and of their
    /// content only what [`ScopedChannelHistory::shows`] shows.
    FromAnchor(ScopedHistoryAnchor),
}

impl ScopedChannelHistory {
    /// Whether channel content signed at `created_at_ms` shows: always for
    /// `AllRetained`, from the anchor's floor on for `FromAnchor`
    /// ([`ScopedHistoryAnchor::floor_ms`]). A content operation names no
    /// operation outside its own writer lane, so no causal fact places it
    /// against a join or a grant, and the signed times decide; an author
    /// misstating its clock only moves its own content, which it could hand
    /// on anyway.
    #[must_use]
    pub fn shows(&self, created_at_ms: u64) -> bool {
        match self {
            Self::AllRetained => true,
            Self::FromAnchor(anchor) => created_at_ms >= anchor.floor_ms(),
        }
    }
}

/// Where a `FROM_GRANT` reader's history of a channel starts (ADR 0055 plan
/// slice S35): the join acceptance or access grant it reads under, and that
/// operation's signed creation time. Of two anchors the earlier one, by
/// `(created_at_ms, operation_id)`, shows more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopedHistoryAnchor {
    pub created_at_ms: u64,
    pub operation_id: RoomOperationId,
}

impl ScopedHistoryAnchor {
    /// The earliest signed content time this anchor shows: its own signed
    /// time less [`hub_core::limits::ALLOWED_CLOCK_SKEW_MS`] (HUNT-sync-3 and
    /// -4). The anchor's time is the joiner's or granter's clock and a
    /// message's time its author's, so without the margin a joiner whose
    /// clock runs ahead, or a writer whose clock runs behind, hides messages
    /// written after the join for good. The margin shows at most that much
    /// history signed before the anchor.
    #[must_use]
    pub const fn floor_ms(&self) -> u64 {
        self.created_at_ms
            .saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
    }
}

/// One admitted channel key epoch (ADR 0055 owner decision 20): no key
/// material, just its identity, number, key commitment and announcement --
/// enough for a caller to know which epoch to encrypt with, which one an
/// object was encrypted under, which sealed key is the announced one (plan
/// slice S46a), and to detect a rotation. A channel keeps every epoch it
/// admits (plan slice S32; see "Channel key epochs" in the module
/// documentation), and `ScopedSpaceState::channel_key_epoch` names its
/// current one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelKeyEpoch {
    pub epoch_id: ChannelKeyEpochId,
    pub audience: Option<hub_core::audience_key::AudienceChannelBinding>,
    pub audience_root: Option<std::sync::Arc<hub_core::audience_key::AudienceRootContext>>,
    pub epoch_id_body: ChannelKeyEpochIdBody,
    pub epoch: u32,
    /// The announcement's commitment to the epoch's key
    /// (`hub_crypto::derive_channel_epoch_key_commitment`).
    pub key_commitment: [u8; 32],
    /// The announcement's key-bundle commitment, when its seals travel as a
    /// bundle rather than inline (P-KEY-BUNDLE). Kept in the epoch state so a
    /// reader that got this epoch from a checkpoint or stub can still request
    /// its own part by hash.
    pub key_bundle: Option<hub_core::room_scoped_control::ChannelKeyBundleCommitment>,
    pub operation_id: RoomOperationId,
}

/// One Space channel category's current record (ADR 0055 plan slice S20):
/// display name, its fractional-index order key among sibling categories
/// (`hub_core::fractional_index`; total order is `(order_key, category_id)`,
/// never the key alone -- see that module's doc comment), and whether it
/// has been archived.
///
/// `CATEGORY_UPDATED` folds by plain field overwrite in
/// `apply_admitted_governance`: it carries no reference to "the state it
/// expected to update", so two concurrent updates to the same category
/// simply both apply in `reduce_scoped_space`'s canonical operation
/// order, and whichever is last to apply wins for the field(s) it touched.
/// That order is a pure function of the admitted operation *set* (see the
/// module documentation), never of the caller's input order, so the result
/// is still deterministic without this module inventing a second
/// tie-break mechanism on top of the one `reduce_scoped_space` already
/// guarantees.
///
/// Archiving only ever sets `archived`; it never touches `name` or
/// `order_key`, and -- more importantly -- it never touches any channel's
/// [`ScopedChannelPlacement`]. A category disappearing from the active set
/// must never make a channel disappear too, so an archived category's
/// name/order stay exactly as last admitted (in case something still wants
/// to show "archived: Old Category") and every existing placement into it
/// is left alone; the read side is responsible for treating a placement
/// naming an archived category as uncategorised (see
/// `ScopedSpaceState::category` and `ScopedSpaceState::channel_placement`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceCategory {
    pub operation_id: RoomOperationId,
    pub name: RoomChannelName,
    pub order_key: OrderKey,
    pub archived: bool,
}

/// A channel's placement among its Space's categories (ADR 0055 plan slice
/// S20): `category_id` absent means uncategorised, and `order_key` places
/// the channel among its category's (or the uncategorised group's)
/// siblings, again as `(order_key, channel_id)`.
///
/// `category_id` is deliberately never validated against
/// `ScopedSpaceState::category` anywhere in this reducer -- see
/// `authorize_channel_placement_set`'s doc comment for why a channel's
/// visibility must not depend on unrelated Space-governance timing. A
/// caller reading this value back must itself treat a `category_id` that
/// `ScopedSpaceState::category` does not resolve, or resolves to an
/// archived category, as uncategorised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelPlacement {
    pub category_id: Option<RoomCategoryId>,
    pub order_key: OrderKey,
}

/// The Space's current members-only avatar (ADR 0055 plan slice S24a, owner
/// decision 22): the exact `SPACE_AVATAR_SET` operation id that set it,
/// alongside the carried image reference, content key and ciphertext
/// binding. `SPACE_AVATAR_SET` folds by the same plain-overwrite rule as
/// `CategoryUpdated`/`ChannelPlacementSet` (see `apply_admitted_governance`):
/// it carries no reference to "the state it expected to update", so two
/// concurrent sets simply both apply in `reduce_scoped_space`'s canonical
/// operation order, and whichever is last to apply wins. A cleared avatar
/// (`avatar: None` on the action) is an ordinary overwrite to "no avatar" --
/// see `ScopedSpaceState::space_avatar`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceAvatarState {
    pub operation_id: RoomOperationId,
    pub avatar: RoomScopedSpaceAvatar,
}

/// A channel's current cover or the Space's current banner (2026-11-29
/// covers): the record that set it -- a `CHANNEL_UPDATED` or `SPACE_UPDATED`
/// carrying the cover -- and the cover itself. Latest-state, like the
/// avatar: the latest set or clear of the subject decides it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedCoverState {
    pub operation_id: RoomOperationId,
    pub cover: RoomScopedCover,
}

/// One Space role as it stands (ADR 0055 plan slice S33a, owner decision
/// 30): its id, which is its `ROLE_DEFINED` operation's, and the name, mask
/// and look its writes resolve to -- of its definition and updates, those no
/// other one covers intersect their masks, and the one of them with the
/// greatest `(created_at_ms, operation_id)` names it and sets its colour,
/// badge and hoist (test round 1, T10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceRole {
    pub role_id: RoomOperationId,
    pub name: RoomChannelName,
    pub permissions: RoomPermissions,
    /// The colour its holders' names show; `None` for the default.
    pub color: Option<RoomRoleColor>,
    /// The icon its holders' names show; `None` for none.
    pub badge: Option<RoomIconId>,
    /// Whether the member list shows its holders as a group of their own.
    pub hoist: bool,
}

/// One live sound of a Space's pack (soundboard design 2.3): its id, which
/// is its `SPACE_SOUND_ADDED` operation's, the name and emoji its latest
/// write gives it, its immutable clip, and the add's author and signed time.
/// A removed sound is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceSound {
    pub sound_id: RoomOperationId,
    pub name: RoomSoundName,
    pub emoji: Option<RoomSoundEmoji>,
    pub clip: RoomSoundClipRef,
    /// The add's author: no field of the record can disagree with it.
    pub uploader: AccountId,
    pub created_at_ms: u64,
}

/// One thread of a channel as its settings records resolve it
/// (docs/design/threads.md): its `THREAD_CREATED` id, the anchor its
/// messages name, its creator and start time, and each setting's latest
/// write. Whether it reads as archived after inactivity is the reader's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceThread {
    pub thread_id: RoomOperationId,
    pub channel_id: RoomChannelId,
    pub anchor: RoomOperationId,
    pub creator: AccountId,
    pub created_at_ms: u64,
    pub title: ThreadTitle,
    pub archived: bool,
    pub locked: bool,
    pub hidden: bool,
    pub auto_archive: ThreadAutoArchive,
    pub tags: Vec<u16>,
}

/// A forum channel's tag list as its latest `FORUM_TAGS_SET` gives it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedForumTags {
    pub tags: Vec<ForumTag>,
    pub require_tag: bool,
}

/// The outcome of evaluating one scoped operation against admitted state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedAuthorization {
    Admit,
    /// Admitted as causal evidence without any effect (ADR 0055 owner
    /// decision 28): signed and well-formed, but a denial took away the
    /// permission it needed, or it rests on an admitted operation that has
    /// no effect itself. It stays admitted so every operation naming it
    /// still resolves, and nothing reads it as having happened.
    NoEffect(ScopedRejectReason),
    /// Evidence this operation needs is absent from the state evaluated so
    /// far but may simply not have arrived yet: each pair names the scope the
    /// missing operation belongs to and its exact operation ID.
    Pending {
        missing: Vec<(RoomScopeIdBody, RoomOperationId)>,
    },
    Reject(ScopedRejectReason),
}

impl From<hub_core::room_scoped_control::GroupRestriction> for ScopedRejectReason {
    fn from(value: hub_core::room_scoped_control::GroupRestriction) -> Self {
        use hub_core::room_scoped_control::GroupRestriction as R;
        match value {
            R::StructureFixed => Self::GroupStructureFixed,
            R::RolesFixed => Self::GroupRolesFixed,
            R::SettingsInvalid => Self::GroupSettingsInvalid,
            R::InviteRequired => Self::GroupInviteRequired,
        }
    }
}

/// A permanent, typed reason a scoped operation cannot be admitted to a
/// `ScopedSpaceState`, or, carried by [`ScopedAuthorization::NoEffect`],
/// why an admitted operation has no effect. Distinct from
/// [`ScopedAuthorization::Pending`], which names evidence that could still
/// arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedRejectReason {
    #[error("group admission requires owner or admin approval")]
    GroupApprovalRequired,
    #[error("group channel structure is fixed by genesis")]
    GroupStructureFixed,
    #[error("groups have only owner, admin and member roles")]
    GroupRolesFixed,
    #[error("group member permissions may vary only invite and edit_info")]
    GroupSettingsInvalid,
    #[error("group admission requires an invitation or possessed link")]
    GroupInviteRequired,
    #[error("this Space is full")]
    SpaceFull,
    #[error("scoped operation belongs to a different room")]
    WrongRoom,
    #[error("scoped operation kind or action is outside this slice's genesis-generation model")]
    Unsupported,
    #[error("scoped control action could not be decoded")]
    InvalidPayload,
    #[error("SPACE_CREATED context does not bind this operation as a valid genesis")]
    InvalidSpaceCreatedContext,
    #[error("a Space genesis has already been admitted for this room")]
    DuplicateSpaceGenesis,
    #[error("CHANNEL_CREATED context does not bind this operation as a valid channel genesis")]
    InvalidChannelCreatedContext,
    #[error("a channel with this identity already exists")]
    ChannelAlreadyExists,
    #[error("issuer lacks manage_channels permission")]
    ChannelCreatePermissionDenied,
    /// Review M2: marking a channel as the Space's hidden expressions
    /// channel takes `manage_expressions` beside `manage_channels`.
    #[error("issuer lacks manage_expressions permission for the expressions channel")]
    ExpressionsChannelCreatePermissionDenied,
    #[error("issuer lacks invite permission")]
    InvitePermissionDenied,
    #[error("target invite acceptance or cancellation context is invalid")]
    InvalidTargetInviteContext,
    #[error("target invite has already been cancelled")]
    TargetInviteAlreadyCancelled,
    #[error("target invite has already been accepted")]
    TargetInviteAlreadyAccepted,
    #[error("the grant's membership reference does not match its subject")]
    MembershipMismatch,
    #[error("channel access grant targets a channel absent from this reduction")]
    UnknownChannel,
    #[error("the grant follows a live channel access grant to the same grantee")]
    ChannelAccessAlreadyGranted,
    #[error("issuer lacks manage_channels permission for channel access grants")]
    ChannelAccessGrantPermissionDenied,
    #[error("writer lane scope selectors are invalid")]
    InvalidWriterLaneScope,
    #[error("writer lane's membership incarnation is not one of its author's")]
    WriterMembershipMismatch,
    #[error("direct dependency resolves outside this operation's own scope")]
    CrossScopeDependency,
    #[error("writer lane operation's predecessor or causal sequence is invalid")]
    InvalidWriterLanePredecessor,
    #[error("the channel already has its first key epoch, or this epoch is already announced")]
    ChannelKeyEpochAlreadyInitialized,
    #[error("the named channel key epoch belongs to another channel")]
    ChannelKeyEpochMismatch,
    #[error("channel key epoch announcement context is invalid")]
    InvalidChannelKeyEpochContext,
    #[error("issuer lacks manage_channels permission for channel key epoch announcements")]
    ChannelKeyEpochPermissionDenied,
    #[error("sealed channel epoch keys are malformed or not the author's own")]
    InvalidChannelKeyEpochSealedContext,
    #[error("CATEGORY_CREATED context does not bind this operation to its claimed room")]
    InvalidCategoryCreatedContext,
    #[error("a category with this identity already exists")]
    CategoryAlreadyExists,
    #[error("issuer lacks manage_channels permission for category creation")]
    CategoryCreatePermissionDenied,
    #[error("category update or archive targets a category absent from this reduction")]
    UnknownCategory,
    #[error("issuer lacks manage_channels permission for category updates")]
    CategoryUpdatePermissionDenied,
    #[error("category has already been archived")]
    CategoryAlreadyArchived,
    #[error("issuer lacks manage_channels permission for category archival")]
    CategoryArchivePermissionDenied,
    #[error("issuer lacks manage_channels permission for channel placement")]
    ChannelPlacementPermissionDenied,
    #[error("issuer lacks manage_space permission for the Space avatar")]
    SpaceAvatarPermissionDenied,
    #[error("issuer lacks manage_space permission for the Space join policy")]
    SpaceJoinPolicyPermissionDenied,
    #[error("issuer lacks manage_space permission for Space infrastructure")]
    SpaceInfrastructurePermissionDenied,
    #[error("issuer lacks manage_space permission for the Space history policy")]
    SpaceHistoryPolicyPermissionDenied,
    #[error("message edit does not bind its exact original create, or the create is not a message")]
    InvalidMessageEditContext,
    #[error("message edit's author does not match the original message's author")]
    MessageEditAuthorMismatch,
    #[error(
        "message tombstone does not bind its exact original create, or the create is not a message"
    )]
    InvalidMessageTombstoneContext,
    #[error("issuer is neither the message's author nor a delete_others_messages holder")]
    MessageDeletePermissionDenied,
    #[error("issuer lacks send_message permission")]
    SendMessagePermissionDenied,
    #[error("the owner the denial had seen can be neither kicked nor banned, nor leave")]
    OwnerCannotBeDenied,
    #[error("denial author and subject do not bind as a kick, ban or leave")]
    InvalidDenialContext,
    #[error("kick or leave names no membership incarnation of its subject")]
    DenialMembershipMismatch,
    #[error("issuer lacks kick permission")]
    KickPermissionDenied,
    #[error("issuer lacks ban permission")]
    BanPermissionDenied,
    #[error("issuer lacks unban permission")]
    UnbanPermissionDenied,
    #[error("unban names an operation that is not a ban of its subject")]
    InvalidUnbanContext,
    #[error("unban does not causally cover a ban it names")]
    UnbanDoesNotCoverBan,
    #[error("a denial of the operation's author took away the permission it needed")]
    AfterDenialCutoff,
    #[error("a join after a denial of the joining account uses an invite that predates it")]
    StaleInviteAfterDenial,
    #[error("the joining account is banned and its invite follows no unban of that ban")]
    BannedAccountJoin,
    #[error("the joining account already holds a membership its join had seen")]
    TargetAlreadyMember,
    #[error("the operation rests on an admitted operation that has no effect")]
    IneffectiveReference,
    #[error("issuer lacks manage_roles permission")]
    RolePermissionDenied,
    #[error("only the Space owner appoints and removes Admins")]
    AdminPermissionDenied,
    #[error("role, assignment or appointment reference does not bind a matching operation")]
    InvalidRoleContext,
    #[error("the operation does not causally follow the role, assignment or appointment it names")]
    RoleReferenceNotCovered,
    #[error("the operation follows its role's deletion")]
    RoleDeleted,
    #[error("the operation would grant a permission its author does not hold")]
    RoleGrantExceedsAuthor,
    #[error("the operation touches its author's own roles to raise its own permissions")]
    RoleSelfEscalation,
    #[error("the operation assigns to or alters an Admin or the owner")]
    PrivilegedSubject,
    #[error("a removal concurrent with this role, Admin or channel access grant beats it")]
    ConcurrentRemoval,
    #[error("a role or Admin revocation took away the permission the operation needed")]
    PermissionRevoked,
    #[error("the author holds no access to the channel")]
    ChannelAccessDenied,
    #[error("the author's access to the channel is read-only")]
    ChannelReadOnly,
    #[error("a revocation took away the channel access the operation needed")]
    ChannelAccessRevoked,
    #[error("channel access revocation does not bind an access grant of its own channel")]
    InvalidChannelAccessRevocationContext,
    #[error("channel access revocation does not causally follow the grant it names")]
    ChannelAccessGrantNotCovered,
    #[error("issuer lacks manage_channels permission for channel access revocations")]
    ChannelAccessRevokePermissionDenied,
    #[error("a voice channel carries no messages, attachments, reactions or tombstones")]
    VoiceChannelContent,
    #[error("issuer lacks manage_channels permission for channel updates")]
    ChannelUpdatePermissionDenied,
    #[error("issuer lacks manage_channels permission for channel deletion")]
    ChannelArchivePermissionDenied,
    #[error("issuer lacks manage_space permission for Space updates")]
    SpaceUpdatePermissionDenied,
    #[error("only the Space owner deletes the Space")]
    SpaceArchiveNotOwner,
    /// ADR 0066 section 7: the Space owner voided this loss.
    #[error("the Space owner voided this loss")]
    LossVoided,
    #[error("only the Space owner voids a loss")]
    LossVoidNotOwner,
    #[error("the void names no loss the owner may void")]
    LossNotVoidable,
    #[error("issuer lacks pin_messages permission for pins")]
    PinPermissionDenied,
    #[error("unpin names no pin of its own channel in its causal past")]
    UnknownPin,
    #[error("the pin follows a live pin of the same message")]
    PinAlreadyLive,
    #[error("issuer lacks add_reactions permission")]
    ReactionPermissionDenied,
    #[error("issuer lacks manage_expressions permission in the expressions channel")]
    ExpressionsPermissionDenied,
    #[error("author lacks attach_files permission")]
    AttachPermissionDenied,
    #[error("reaction does not name a message create of its own channel")]
    InvalidReactionTarget,
    #[error("the author device forked its lane chain")]
    Equivocation,
    /// ADR 0062 R4: dated before a causal parent or its lane predecessor, beyond the future-dated
    /// slack.
    #[error("the operation is dated before a parent it names")]
    ClockBeforeParent,
    /// ADR 0062 R3: a removed device's record outside every fix of its past.
    #[error("the operation's author device was removed and no fix of its past keeps it")]
    DeviceRevoked,
    /// ADR 0062 R3: a past fix that is not a sibling's fix of a removed device.
    #[error("a device's past is fixed only by another active device of its account")]
    InvalidDevicePastFix,
    #[error("an ownership offer names its own author as the heir, or no incarnation of it")]
    InvalidOwnershipOfferContext,
    #[error("only the Space owner offers its ownership")]
    OwnershipOfferNotOwner,
    /// ADR 0063: a kick, ban or leave of the heir's named incarnation lies in
    /// the acceptance's frontier.
    #[error("the heir's named membership had ended when it accepted")]
    OwnershipTargetNotMember,
    /// ADR 0063: an acceptance that does not bind its offer, heir or room.
    #[error("an ownership acceptance does not bind its offer")]
    InvalidOwnershipAcceptanceContext,
    /// ADR 0063: a close by neither the offering account nor the heir.
    #[error("an ownership offer is closed only by its author or its heir")]
    InvalidOwnershipClosureContext,
    /// ADR 0063: the acceptance had seen a close of its offer, or its heir
    /// stepped back from a dispute.
    #[error("the ownership offer was closed")]
    OwnershipOfferClosed,
    /// ADR 0063: the acceptance had seen another standing acceptance of the
    /// same ownership.
    #[error("the Space's ownership was already handed over")]
    OwnershipAlreadyHandedOver,
    /// ADR 0063: several acceptances of one ownership stand and none had seen
    /// another; the Space has no owner until all but one step back.
    #[error("the Space's ownership is disputed")]
    OwnershipDisputed,
    #[error("the invite's issuer lost the right to invite before or while it was accepted")]
    InviteIssuerLostRight,
    #[error("issuer lacks moderate_messages permission for the word filter")]
    WordFilterPermissionDenied,
    #[error("issuer lacks moderate_messages permission for approving held messages")]
    MessageApprovalPermissionDenied,
    /// P-MODERATION-SCALE: a purge needs `delete_others_messages`.
    #[error("issuer lacks delete_others_messages permission for a purge")]
    PurgePermissionDenied,
    #[error("the owner the purge had seen cannot be purged")]
    OwnerCannotBePurged,
    /// P-MODERATION-SCALE: a prune needs `manage_channels` and
    /// `delete_others_messages` in its channel.
    #[error("issuer lacks manage_channels or delete_others_messages permission for a prune")]
    PrunePermissionDenied,
    /// Space red team (data loss #2): a prune's cutoff may not be later than its own signed
    /// time plus the allowed clock skew, so no prune covers the channel's future.
    #[error("prune cutoff is later than the prune itself")]
    PruneCutoffAfterSigning,
    /// Space red team #3: the author device already created the most channels that count.
    #[error("the author device already created the most channels that count")]
    ChannelCreationsFull,
    /// Space red team #2: the removed device already has the most fixes that count.
    #[error("the removed device already has the most fixes that count")]
    DevicePastFixesFull,
    #[error("issuer lacks manage_channels permission for slow mode")]
    SlowModePermissionDenied,
    #[error("issuer lacks install_app permission for an app-room pin")]
    InstallAppPermissionDenied,
    /// Plan slice S1: only a channel created as an app room carries a
    /// `CHANNEL_APP_SET`; a text or voice channel's type never changes.
    #[error("the channel is not an app room")]
    NotAnAppChannel,
    /// HUNT-apps-7: an app room's state epoch never moves back; a pin naming
    /// an epoch below the current pin's is refused.
    #[error("the app pin names a state epoch below the current one")]
    AppEpochMovesBack,
    /// HUNT-apps-10/11: an app's mode is fixed for the life of a state epoch;
    /// another mode takes a new epoch.
    #[error("the app mode changes only with a new state epoch")]
    AppModeChangeDenied,
    #[error("issuer lacks manage_space permission for the new-member wait")]
    NewMemberWaitPermissionDenied,
    /// Moderation pack (2026-11-27): a timeout needs `moderate_members`.
    #[error("issuer lacks moderate_members permission for a timeout")]
    TimeoutPermissionDenied,
    #[error("the owner the timeout had seen cannot be timed out")]
    OwnerCannotBeTimedOut,
    /// A timeout may end no later than `MEMBER_TIMEOUT_MAX_MS` after its own
    /// signed time plus the allowed clock skew.
    #[error("the timeout ends later than the longest timeout after it was signed")]
    TimeoutTooLong,
    /// A thread record whose author was in timeout when it was signed, by
    /// the timeout version in force at its signed time.
    #[error("the record's author was in timeout when it signed it")]
    AuthorTimedOut,
    #[error("issuer lacks manage_space permission for the join guard")]
    JoinGuardPermissionDenied,
    /// Moderation pack: an invite whose issuer had seen the Space's lockdown
    /// admits nobody.
    #[error("the invite was signed while the Space was not accepting new members")]
    SpaceLockedDown,
    /// Moderation pack: the invite or its join link was minted under an
    /// older invite generation than the join guard in force: a lockdown
    /// since voided it.
    #[error("the invite was minted before the Space's latest lockdown")]
    InviteFromBeforeLockdown,
    /// 6e E1: a link invite or revocation names no join link of this room
    /// its record had seen.
    #[error("the join link the record names is no link its record had seen")]
    InvalidJoinLinkContext,
    #[error("the invite was signed at or after its join link's expiry")]
    JoinLinkExpired,
    #[error("the invite's join link was revoked before it was signed")]
    JoinLinkRevoked,
    #[error("the invite's join link had no use left")]
    JoinLinkUsedUp,
    #[error("the join link's creator lost the right to invite before the invite")]
    JoinLinkCreatorLostRight,
    /// The link carries the server-mirror role field. Until the mirror
    /// feature defines that role, every join through the link is refused so
    /// this build and a later one cannot reduce the same record differently.
    #[error("a join through a server-mirror link is not supported yet")]
    MirrorRoleUnsupported,
    /// Soundboard design 3.3: adding, renaming or removing a sound of the
    /// Space's pack needs `manage_sounds`, which `manage_space` does not
    /// imply.
    #[error("issuer lacks manage_sounds permission for the Space's sound pack")]
    SoundPermissionDenied,
    /// A sound update or removal names no `SPACE_SOUND_ADDED` its record had
    /// seen.
    #[error("the sound the record names is no sound its record had seen")]
    UnknownSound,
    /// A sound update or removal had seen a removal of the sound, which is
    /// terminal.
    #[error("the sound was removed")]
    SoundRemoved,
    /// docs/design/threads.md: starting a thread needs `create_threads`;
    /// locking or hiding one, or changing another member's, `manage_threads`.
    #[error("issuer lacks the thread permission the record needs")]
    ThreadPermissionDenied,
    /// A thread update names no `THREAD_CREATED` of its channel its record
    /// had seen.
    #[error("the thread the record names is no thread its record had seen")]
    UnknownThread,
    /// A forum's tag list needs `manage_channels`, and only a forum has one.
    #[error("issuer lacks manage_channels for the forum's tags, or the channel is no forum")]
    ForumTagsPermissionDenied,
    /// Space onboarding: setting the Space's onboarding needs
    /// `manage_space`.
    #[error("issuer lacks manage_space permission for the Space's onboarding")]
    OnboardingPermissionDenied,
    /// Space onboarding: an acceptance names a membership incarnation that
    /// is not its author's own.
    #[error("the onboarding acceptance names a membership that is not its author's")]
    OnboardingMembershipMismatch,
    /// Space onboarding: the author had not finished the Space's onboarding
    /// when it signed the record.
    #[error("the record's author had not finished the Space's onboarding")]
    OnboardingPending,
    /// Space onboarding: an acceptance naming no higher version than one of
    /// the same membership in its causal past.
    #[error("the membership already accepted this onboarding version")]
    OnboardingAlreadyAccepted,
    /// P-FORWARD-COMPAT slice 4: the record's kind, a value or critical field
    /// of it, or a subject it names is unknown to this build, which stores it
    /// without effect.
    #[error("the record is of a kind this build does not know")]
    UnknownToThisBuild,
    /// P-SPACE-AUTHZ rule 4: content encrypted under an epoch whose
    /// announcement's anchor its own does not hold.
    #[error("the content's anchor does not hold the anchor of its epoch's announcement")]
    AnchorBehindEpoch,
    /// P-SPACE-AUTHZ section 1: a writer-lane operation at a position no
    /// anchor covers, below its chain's first `OPENED` or `ANCHORED` anchor.
    #[error("the writer-lane operation was written under no anchor")]
    Unanchored,
    /// P-SPACE-CHECKPOINTS section 3: fewer than
    /// `GOVERNANCE_CHECKPOINT_DUE_RECORDS` records and
    /// `GOVERNANCE_CHECKPOINT_DUE_BYTES` lie above the previous checkpoint,
    /// or the previous one has no effect.
    #[error("the governance checkpoint is not due")]
    CheckpointNotDue,
    /// Security review 2026-11-12 (verified-6 H3): the checkpoint names a
    /// `previous` older than an effective checkpoint of its scope it had
    /// seen (or none while it had seen one), or its author had another
    /// checkpoint naming the same `previous`.
    #[error(
        "a checkpoint names a previous checkpoint older than one it had seen, or repeats its author's"
    )]
    CheckpointNotLatest,
    /// P-SPACE-CHECKPOINTS section 2: a committed count or root differs from
    /// this device's recomputation at the checkpoint's causal frontier.
    #[error("the governance checkpoint differs from the governance it covers")]
    CheckpointMismatch,
    /// The previous checkpoint it names is no checkpoint of its scope in its
    /// causal past.
    #[error("the governance checkpoint does not follow the checkpoint it names")]
    InvalidCheckpoint,
    /// The checkpoint was computed under another version of the governance
    /// rules (`GOVERNANCE_RULES_VERSION`): this build cannot check its roots.
    #[error("the governance checkpoint was computed under other rules")]
    CheckpointRulesVersion,
}

impl ScopedRejectReason {
    /// Whether the reason is only a permission, a channel access or the
    /// Space's ownership the author lacks: what a rule this build cannot read
    /// may give it (P-FORWARD-COMPAT slice 4).
    #[must_use]
    pub const fn is_permission_denial(self) -> bool {
        matches!(
            self,
            Self::ChannelCreatePermissionDenied
                | Self::ExpressionsChannelCreatePermissionDenied
                | Self::InvitePermissionDenied
                | Self::ChannelAccessGrantPermissionDenied
                | Self::ChannelKeyEpochPermissionDenied
                | Self::CategoryCreatePermissionDenied
                | Self::CategoryUpdatePermissionDenied
                | Self::CategoryArchivePermissionDenied
                | Self::ChannelPlacementPermissionDenied
                | Self::SpaceAvatarPermissionDenied
                | Self::SpaceJoinPolicyPermissionDenied
                | Self::SpaceInfrastructurePermissionDenied
                | Self::SpaceHistoryPolicyPermissionDenied
                | Self::MessageDeletePermissionDenied
                | Self::SendMessagePermissionDenied
                | Self::KickPermissionDenied
                | Self::BanPermissionDenied
                | Self::UnbanPermissionDenied
                | Self::RolePermissionDenied
                | Self::AdminPermissionDenied
                | Self::ChannelAccessDenied
                | Self::ChannelReadOnly
                | Self::ChannelAccessRevokePermissionDenied
                | Self::ChannelUpdatePermissionDenied
                | Self::ChannelArchivePermissionDenied
                | Self::SpaceUpdatePermissionDenied
                | Self::SpaceArchiveNotOwner
                | Self::LossVoidNotOwner
                | Self::PinPermissionDenied
                | Self::ReactionPermissionDenied
                | Self::AttachPermissionDenied
                | Self::OwnershipOfferNotOwner
                | Self::WordFilterPermissionDenied
                | Self::MessageApprovalPermissionDenied
                | Self::PurgePermissionDenied
                | Self::PrunePermissionDenied
                | Self::SlowModePermissionDenied
                | Self::InstallAppPermissionDenied
                | Self::NewMemberWaitPermissionDenied
                | Self::TimeoutPermissionDenied
                | Self::JoinGuardPermissionDenied
                | Self::SoundPermissionDenied
                | Self::ThreadPermissionDenied
                | Self::ForumTagsPermissionDenied
                | Self::OnboardingPermissionDenied
        )
    }
}
