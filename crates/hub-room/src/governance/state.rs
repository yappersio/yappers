//! The governance every read goes through (ADR 0055 plan slice S46m):
//! [`GovernanceState`], built from the evaluator's current verdicts and
//! shared until the next change, answers what today's fold's
//! `ScopedSpaceState` answered -- membership, permissions, roles, channels
//! and their access, epochs, pins, settings, losses -- without
//! judging a record again or folding a scope. It also carries the
//! [`GovernanceSnapshot`] the content judge reads, as its
//! [`GovernanceView`].
//!
//! Since P-SPACE-CHECKPOINTS slice SC1 the state is kept one change at a
//! time (`tracker`): it is split into parts -- one per record, category,
//! channel and account, and the Space's own settings -- each computed alone
//! with what it read logged, as the evaluator logs a judgment's reads, so a
//! change recomputes exactly the parts that read what it changed. Its maps
//! are [`Sharded`], so the version a reader still holds and the next one
//! share everything a change did not touch. A full build is the same parts
//! computed from nothing, so the two always agree.
//!
//! A setting -- the Space's name, avatar, join and history policies, a
//! channel's name, topic and placement, a category's name and order, a
//! mailbox route -- reads its subject's current record: of its effective
//! records setting the field, those no other one had seen, the greatest by
//! the conflict order (design section 3.1.4). Pins keep today's set
//! semantics and a deletion is final (erratum E12). A join's history is
//! the Space's history policy its invite read (design section 3.1.12,
//! difference 2), `ALL_RETAINED` when it read none.
//!
//! The word filter (test round 1, T34) reads the same way -- its settings
//! and each page of its entries are subjects of their own -- and keeps every
//! effective version besides, since a hold judges a message by the filter in
//! force when it was written. Approvals are a set, as pins are, and final.
//!
//! The moderation records (P-MODERATION-SCALE) -- purges, prunes, slow mode
//! and the new-member wait -- are kept whole, every effective one, as
//! [`SpaceModeration`]; the content rules read them with each incarnation's
//! join time.
//!
//! The join links (6e E1) are kept one per link: its creation, and how many
//! effective revocations and effective invites name it, each record giving
//! its own count, so a join through a link touches only that link.

use hub_core::space_infrastructure::RoomSpaceInfrastructureSetAction;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::BoundedString,
    governance_checkpoint::CheckpointEntry,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId, RoomScopeId,
    },
    limits::ROOM_AUTOMOD_DOMAIN_BYTES,
    room::RoomName,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomAutoModSetAction, RoomChannelAccessGrantee,
        RoomChannelAccessMode, RoomChannelAppSetAction, RoomChannelType, RoomScopedDenialKind,
        RoomScopedJoinPolicy, RoomWordFilterEntry, RoomWordFilterSetAction,
        derive_space_key_line_id,
    },
    room_scoped_governance::SubjectKey,
    wire::Ed25519PublicKey,
};

use crate::SpaceModeration;

use super::{
    GovernanceEvaluator, GovernanceSnapshot,
    cuts::{Precedence, named_precedence},
    graph::NodeId,
    rules::Ctx,
    sharded::Sharded,
    subject::{SubjectId, conflict_class},
};
use crate::{
    AccessSource, GovernanceView, GrantLosses, ScopedAuthorization, ScopedChannelHistory,
    ScopedChannelKeyEpoch, ScopedCoverState, ScopedForumTags, ScopedHistoryAnchor,
    ScopedRejectReason, ScopedSpaceAvatarState, ScopedSpaceChannel, ScopedSpaceGenesis,
    ScopedSpaceInvite, ScopedSpaceRole, ScopedSpaceSound, ScopedSpaceThread, ScopedVoiceStanding,
    scoped_space::{ScopedChannelPlacement, ScopedSpaceCategory},
};

mod lines;
mod tracker;
#[cfg(test)]
pub(crate) use tracker::{without_incarnation_parts, without_kept_space_rows};

pub use lines::BundleEpochStanding;
pub(super) use tracker::StateTracker;
pub(super) use tracker::invite_history;

/// One effective denial as the reads see it: a kick, ban or leave of
/// `subject_account_id` and the incarnations it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceDenial {
    pub kind: RoomScopedDenialKind,
    pub subject_account_id: AccountId,
    /// The kick's or leave's named incarnation; for a ban, every incarnation
    /// of its subject in its frontier that no denial there ended.
    pub ended: BTreeSet<RoomOperationId>,
    /// #93: the account that signed it, for the bans list.
    pub issuer_account_id: AccountId,
}

impl Member {
    fn grants_report_moderation(&self) -> bool {
        self.admin || self.permissions.grants_report_moderation()
    }
}

/// A fix of a removed device's past: the device, its generation and the fix's own id.
type DeviceFixKey = (DeviceId, u32, RoomOperationId);

/// One effective fix of a removed device's past (ADR 0062 R3): the device that authored it,
/// whether it is a first fix -- one that had seen no other fix of the device, the only kind that
/// keeps anything (C1) -- and the top it names per chain scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeviceFixRecord {
    pub(super) author: (DeviceId, u32),
    pub(super) first: bool,
    pub(super) tops: BTreeMap<RoomScopeId, (u64, RoomOperationId)>,
}

/// One effective join link (6e E1): its creation's id and author, the key a
/// requester proves, when it was signed, and its policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceJoinLink {
    pub operation_id: RoomOperationId,
    pub creator_account_id: AccountId,
    pub link_key: Ed25519PublicKey,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub max_uses: Option<u16>,
    pub requires_approval: bool,
    /// The server-mirror role the link names, when it carries one. This build
    /// refuses every join through such a link until the mirror feature defines
    /// the role, so the record's meaning cannot differ between builds.
    pub mirror_role: Option<RoomOperationId>,
    /// The invite generation the link was created under (moderation pack):
    /// once a lockdown raises it, the link admits nobody.
    pub generation: u32,
    /// The highest invite generation of the join guards in the link's causal
    /// past: with those signed by its time, how far [`Self::generation`]
    /// stands ([`GovernanceState::join_link_admits`]).
    pub seen_generation: u32,
}

/// An open offer of the Space's ownership (ADR 0063): its id, the account
/// that offered it, the heir and the heir's incarnation it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernanceOwnershipOffer {
    pub operation_id: RoomOperationId,
    pub offering_account_id: AccountId,
    pub heir_account_id: AccountId,
    pub heir_membership_operation_id: RoomOperationId,
}

/// One effective record of the Space's word filter (test round 1, T34): its
/// id, when it was signed, and what it sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceWordFilterVersion {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub part: GovernanceWordFilterPart,
    /// The earliest signing time of another record of the same part that had
    /// seen this one, `None` while none has: from then on it gives way to its
    /// successor whatever their clocks said (R5-D-02).
    pub seen_at_ms: Option<u64>,
    /// Its place among the records of its part in the conflict order, the
    /// greater winning, as [`GovernanceState::word_filter_settings`] and
    /// [`GovernanceState::word_filter_pages`] choose.
    pub rank: u32,
}

/// What one word-filter record sets: the settings, or one page's entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceWordFilterPart {
    Settings(RoomWordFilterSetAction),
    Page {
        page: u8,
        entries: Vec<RoomWordFilterEntry>,
    },
}

/// One effective record of the Space's AutoMod rules (2026-11-27): its id,
/// when it was signed, and what it sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceAutoModVersion {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub part: GovernanceAutoModPart,
    /// The earliest signing time of another record of the same part that had
    /// seen this one (R5-D-02), as the word filter's versions carry.
    pub seen_at_ms: Option<u64>,
    /// Its place among the records of its part in the conflict order.
    pub rank: u32,
}

/// What one AutoMod record sets: the rules, or one page of link domains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceAutoModPart {
    Settings(RoomAutoModSetAction),
    LinkDomains {
        page: u8,
        domains: Vec<BoundedString<ROOM_AUTOMOD_DOMAIN_BYTES>>,
    },
}

/// One live access grant of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LiveGrant {
    grantee: RoomChannelAccessGrantee,
    mode: RoomChannelAccessMode,
    history: RoomHistoryEntitlement,
    created_at_ms: u64,
}

/// What one loss takes: from each account, the incarnations whose standing
/// it takes -- each with how many parts of the state found it so -- and,
/// for a channel access revocation, the one channel it takes them in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Takes {
    channel: Option<RoomChannelId>,
    accounts: BTreeMap<AccountId, BTreeMap<RoomOperationId, u32>>,
}

/// One current member's standing now.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Member {
    membership: RoomOperationId,
    permissions: RoomPermissions,
    admin: bool,
    appointments: BTreeSet<RoomOperationId>,
    /// Each role it holds, to its standing assignments of it.
    roles: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
}

#[cfg(any(test, feature = "fold-oracle"))]
thread_local! { static MEMBER_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(any(test, feature = "fold-oracle"))]
thread_local! { static CHANNEL_READER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// The governance every read goes through (see the module documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceState {
    room_id: RoomId,
    pub(super) view: Arc<GovernanceSnapshot>,
    // One descriptor per shared permission loss; never a per-account row.
    permission_losses: Sharded<
        RoomOperationId,
        (
            Option<RoomChannelId>,
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        ),
    >,
    // The Space's own settings, computed whole on every change.
    genesis: Option<ScopedSpaceGenesis>,
    group_pending_closed: Sharded<RoomOperationId, u32>,
    group_pending:
        Sharded<RoomOperationId, Arc<hub_core::room_scoped_operation::SignedRoomScopedOperation>>,
    owner: Option<AccountId>,
    /// The open offers of the Space's ownership (ADR 0063).
    ownership_offers: Vec<GovernanceOwnershipOffer>,
    /// The heirs contending for a disputed handover (ADR 0063 F4), whose
    /// acceptances each stand and had seen no other: while two or more do,
    /// the Space has no owner.
    ownership_dispute: Vec<AccountId>,
    /// ADR 0063 F7: each device chain's highest Space-scope title record,
    /// by (account, device, generation): what lies at or below it there no
    /// device removal takes.
    title_tops: BTreeMap<(AccountId, DeviceId, u32), (u64, RoomOperationId)>,
    name: Option<RoomName>,
    description: Option<hub_core::room_scoped_control::RoomDescription>,
    /// The Space-wide GIPHY rating the current `SPACE_UPDATED` sets, `None`
    /// while no update carries one (the default is `pg-13`).
    giphy_rating: Option<hub_core::giphy::GiphyRating>,
    archived: bool,
    /// The authors of every admitted critical record this build cannot
    /// apply: while one of them holds `MANAGE_SPACE` now, this build signs no
    /// key management here but the owner's ([`Self::keys_held_back_for`]).
    critical_unknown_authors: BTreeSet<AccountId>,
    avatar: Option<ScopedSpaceAvatarState>,
    /// 2026-11-29 covers: the Space's banner and the record that set it.
    banner: Option<ScopedCoverState>,
    join_policy: Option<(RoomOperationId, RoomScopedJoinPolicy)>,
    infrastructure: Option<(RoomOperationId, RoomSpaceInfrastructureSetAction)>,
    /// Space onboarding: the current `ONBOARDING_SET`, whole.
    onboarding: Option<(
        RoomOperationId,
        Arc<hub_core::room_onboarding::RoomOnboardingSetAction>,
    )>,
    history_policy: Option<(RoomOperationId, RoomHistoryEntitlement)>,
    /// The word filter's current settings and pages (test round 1, T34).
    word_filter_settings: Option<GovernanceWordFilterVersion>,
    word_filter_pages: BTreeMap<u8, GovernanceWordFilterVersion>,
    /// AutoMod's current settings and link-domain pages (2026-11-27).
    automod_settings: Option<GovernanceAutoModVersion>,
    automod_domain_pages: BTreeMap<u8, GovernanceAutoModVersion>,
    // What each record gives on its own.
    /// Every admitted incarnation-founding record, with effect or without,
    /// to its account.
    founders: Sharded<RoomOperationId, AccountId>,
    /// External findings 5, C16: each account [`Self::founders`] names, to how many of its
    /// records it founds, so [`Self::founded_here`] is one lookup, never a roster scan.
    founder_accounts: Sharded<AccountId, u32>,
    /// Every stored record's creation time, with or without effect: a
    /// history anchor's.
    created: Sharded<RoomOperationId, u64>,
    /// Every admitted record, to why it has no effect, `None` for one with.
    admitted: Sharded<RoomOperationId, Option<ScopedRejectReason>>,
    invites: Sharded<RoomOperationId, ScopedSpaceInvite>,
    /// Each effective join to the history its invite read.
    join_histories: Sharded<RoomOperationId, RoomHistoryEntitlement>,
    denials: Sharded<RoomOperationId, GovernanceDenial>,
    /// Each account an effective denial names, to those denials.
    account_denials: Sharded<AccountId, BTreeSet<RoomOperationId>>,
    /// ADR 0062 R3: each account's effective fixes of its removed devices' pasts, by (device,
    /// generation, fix) to the position each names per chain scope.
    device_fixes: Sharded<AccountId, BTreeMap<DeviceFixKey, DeviceFixRecord>>,
    roles: Sharded<RoomOperationId, ScopedSpaceRole>,
    /// Each effective epoch, to its effective announcements.
    epochs: Sharded<ChannelKeyEpochId, BTreeMap<RoomOperationId, ScopedChannelKeyEpoch>>,
    /// Each channel's effective announcements, by (epoch, id): the highest
    /// epoch number, and within it the smallest id, is its current epoch.
    channel_epochs: Sharded<RoomChannelId, BTreeMap<(u32, RoomOperationId), ChannelKeyEpochId>>,
    audience_successors: Sharded<[u8; 32], BTreeSet<RoomOperationId>>,
    #[expect(
        clippy::type_complexity,
        reason = "Each audience root indexes channel-specific operation commitments."
    )]
    audience_channels:
        Sharded<[u8; 32], BTreeMap<RoomChannelId, BTreeMap<RoomOperationId, [u8; 32]>>>,
    /// Each epoch an admitted announcement without effect announced, to
    /// those announcements and the channel each names.
    ineffective_epochs: Sharded<ChannelKeyEpochId, BTreeMap<RoomOperationId, RoomChannelId>>,
    /// Each channel to every account with a present record in its authority
    /// scope, whatever its verdict, with how many: each holds a chain there.
    channel_authors: Sharded<RoomChannelId, BTreeMap<AccountId, u32>>,
    pins: Sharded<RoomChannelId, BTreeMap<RoomOperationId, RoomOperationId>>,
    /// Each channel's current app pin (plan slice S1): the latest effective
    /// `CHANNEL_APP_SET` and its action.
    channel_apps: Sharded<RoomChannelId, (RoomOperationId, RoomChannelAppSetAction)>,
    /// Each channel's threads by their `THREAD_CREATED` id
    /// (docs/design/threads.md), each as its settings records resolve it.
    threads: Sharded<RoomChannelId, BTreeMap<RoomOperationId, ScopedSpaceThread>>,
    /// Each forum channel's current tag list: its latest effective
    /// `FORUM_TAGS_SET` and what it sets.
    forum_tags: Sharded<RoomChannelId, (RoomOperationId, ScopedForumTags)>,
    /// Each channel to the message revisions an effective approval names,
    /// with those approvals.
    approvals: Sharded<RoomChannelId, BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>>,
    /// Every effective word-filter record, ascending by (creation time, id).
    word_filter_versions: Arc<Vec<GovernanceWordFilterVersion>>,
    /// Every effective AutoMod record, ascending by (creation time, id).
    automod_versions: Arc<Vec<GovernanceAutoModVersion>>,
    /// Every effective moderation record (P-MODERATION-SCALE).
    moderation: Arc<SpaceModeration>,
    /// Every effective join link (6e E1), by its creation's id.
    join_links: Sharded<RoomOperationId, GovernanceJoinLink>,
    /// Each join link to how many effective revocations name it.
    join_link_revocations: Sharded<RoomOperationId, u32>,
    /// Each join link to how many effective invites were minted through it.
    join_link_uses: Sharded<RoomOperationId, u32>,
    /// Every live sound of the Space's pack (soundboard design 2.3), by its
    /// add's id: one row per sound, gone once a removal has effect.
    space_sounds: Sharded<RoomOperationId, ScopedSpaceSound>,
    /// Each effective acceptance to when its incarnation joined: the later
    /// of its own and its invite's signed times.
    joined_at: Sharded<RoomOperationId, u64>,
    /// Each channel to its live access grants.
    live_grants: Sharded<RoomChannelId, BTreeMap<RoomOperationId, LiveGrant>>,
    /// Each channel to each account to the incarnations its effective member
    /// grants there name, revoked or not, with those grants.
    member_grants: Sharded<
        RoomChannelId,
        BTreeMap<AccountId, BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>>,
    >,
    // What each category and channel gives.
    categories: Sharded<RoomCategoryId, ScopedSpaceCategory>,
    channels: Sharded<RoomChannelId, ScopedSpaceChannel>,
    placements: Sharded<RoomChannelId, ScopedChannelPlacement>,
    /// ADR 0061: each channel's own overrides, which a channel checkpoint
    /// commits to; the view holds the ones that apply.
    own_overrides: Sharded<
        RoomChannelId,
        BTreeMap<
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
            crate::PermissionOverrideLayer,
        >,
    >,
    /// ADR 0061: each category's overrides.
    category_overrides: Sharded<
        RoomCategoryId,
        BTreeMap<
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
            crate::PermissionOverrideLayer,
        >,
    >,
    /// ADR 0061: each channel synced with a category, to that category.
    permission_sources: Sharded<RoomChannelId, RoomCategoryId>,
    /// ADR 0061: each channel's latest sync record's category, `None` for
    /// one keeping its own overrides; absent without a sync record.
    permission_syncs: Sharded<RoomChannelId, Option<RoomCategoryId>>,
    // What each account gives.
    /// Every account with an effective incarnation, to its incarnations.
    incarnations: Sharded<AccountId, BTreeSet<RoomOperationId>>,
    members: Sharded<AccountId, Member>,
    /// Distinct current incarnations holding each role, maintained with member replacement.
    role_member_counts: Sharded<RoomOperationId, usize>,
    report_moderators: usize,
    bans: Sharded<AccountId, BTreeSet<RoomOperationId>>,
    /// Each account to the effective invites to it, neither accepted nor
    /// cancelled, a join through which stands against its denials.
    open_invites: Sharded<AccountId, BTreeSet<RoomOperationId>>,
    /// The count and root of the Space's current-state rows
    /// ([`Self::space_checkpoint_entries`]), as the tracker that built this
    /// state kept them one key at a time (round 11); `None` when no tracker
    /// did, and the rows are then committed whole.
    space_rows: KeptRowsCommitment,
    /// Each effective channel access revocation, to the channel and grantee
    /// of the grant it revoked: one descriptor per revocation, never one
    /// take per member it reaches (rules lane R2, D1).
    access_revocations: Sharded<RoomOperationId, (RoomChannelId, RoomChannelAccessGrantee)>,
    /// Each effective role reduction or deletion that reaches a channel, to
    /// its role: one descriptor per loss, never one take per holder (rules
    /// lane R2, D2).
    role_losses: Sharded<RoomOperationId, RoomOperationId>,
    /// Each role one of whose losses reaches a channel: what a role removal
    /// takes from every holder there.
    role_channels: Sharded<RoomOperationId, ()>,
    /// What every effective loss takes, from the accounts' parts and the
    /// chain of ownership.
    takes: Sharded<RoomOperationId, Takes>,
}

impl GovernanceState {
    /// The state of a room holding no record.
    fn empty(room_id: RoomId) -> Self {
        Self {
            room_id,
            view: Arc::new(GovernanceSnapshot::empty()),
            genesis: None,
            group_pending_closed: Sharded::default(),
            group_pending: Sharded::default(),
            owner: None,
            ownership_offers: Vec::new(),
            ownership_dispute: Vec::new(),
            title_tops: BTreeMap::new(),
            name: None,
            description: None,
            giphy_rating: None,
            archived: false,
            critical_unknown_authors: BTreeSet::new(),
            avatar: None,
            banner: None,
            join_policy: None,
            infrastructure: None,
            onboarding: None,
            history_policy: None,
            word_filter_settings: None,
            word_filter_pages: BTreeMap::new(),
            automod_settings: None,
            automod_domain_pages: BTreeMap::new(),
            founders: Sharded::default(),
            founder_accounts: Sharded::default(),
            created: Sharded::default(),
            admitted: Sharded::default(),
            invites: Sharded::default(),
            join_histories: Sharded::default(),
            denials: Sharded::default(),
            account_denials: Sharded::default(),
            device_fixes: Sharded::default(),
            roles: Sharded::default(),
            epochs: Sharded::default(),
            channel_epochs: Sharded::default(),
            audience_channels: Sharded::default(),
            audience_successors: Sharded::default(),
            ineffective_epochs: Sharded::default(),
            channel_authors: Sharded::default(),
            pins: Sharded::default(),
            channel_apps: Sharded::default(),
            threads: Sharded::default(),
            forum_tags: Sharded::default(),
            approvals: Sharded::default(),
            word_filter_versions: Arc::new(Vec::new()),
            automod_versions: Arc::new(Vec::new()),
            moderation: Arc::new(SpaceModeration::default()),
            join_links: Sharded::default(),
            join_link_revocations: Sharded::default(),
            join_link_uses: Sharded::default(),
            space_sounds: Sharded::default(),
            joined_at: Sharded::default(),
            live_grants: Sharded::default(),
            member_grants: Sharded::default(),
            categories: Sharded::default(),
            channels: Sharded::default(),
            placements: Sharded::default(),
            own_overrides: Sharded::default(),
            category_overrides: Sharded::default(),
            permission_sources: Sharded::default(),
            permission_syncs: Sharded::default(),
            incarnations: Sharded::default(),
            members: Sharded::default(),
            space_rows: KeptRowsCommitment(None),
            role_member_counts: Sharded::default(),
            report_moderators: 0,
            bans: Sharded::default(),
            open_invites: Sharded::default(),
            access_revocations: Sharded::default(),
            role_losses: Sharded::default(),
            role_channels: Sharded::default(),
            takes: Sharded::default(),
            permission_losses: Sharded::default(),
        }
    }

    /// Test-only: turns the rules memo cross-check off while the returned
    /// guard lives, for the growth measurements.
    #[cfg(test)]
    pub fn without_rule_memo_cross_check_for_test() -> impl Drop {
        super::rules::without_rule_memo_cross_check()
    }

    /// Test-only: the shared access-revocation and role-loss descriptors, and
    /// the per-member takes they replaced.
    #[cfg(test)]
    pub fn shared_loss_counts(&self) -> (usize, usize, usize) {
        (
            self.access_revocations.iter().count(),
            self.role_losses.iter().count(),
            self.takes.iter().count(),
        )
    }

    #[cfg(test)]
    pub(crate) fn permission_storage_counts(&self) -> (usize, usize) {
        (
            self.permission_losses.iter().count(),
            self.takes.iter().count(),
        )
    }

    /// The first part in which `self` and `other` differ, by name, `None`
    /// when they are equal: what a check of the kept state against a full
    /// build names when they part.
    #[must_use]
    pub fn first_difference(&self, other: &Self) -> Option<&'static str> {
        macro_rules! compare {
            ($($field:ident),* $(,)?) => {
                $(
                    if self.$field != other.$field {
                        return Some(stringify!($field));
                    }
                )*
            };
        }
        compare!(
            room_id,
            genesis,
            group_pending_closed,
            group_pending,
            owner,
            ownership_offers,
            ownership_dispute,
            title_tops,
            name,
            description,
            archived,
            critical_unknown_authors,
            avatar,
            join_policy,
            infrastructure,
            onboarding,
            history_policy,
            word_filter_settings,
            word_filter_pages,
            automod_settings,
            automod_domain_pages,
            automod_versions,
            founders,
            founder_accounts,
            created,
            admitted,
            invites,
            join_histories,
            denials,
            account_denials,
            device_fixes,
            roles,
            epochs,
            channel_epochs,
            audience_channels,
            audience_successors,
            ineffective_epochs,
            channel_authors,
            pins,
            channel_apps,
            threads,
            forum_tags,
            approvals,
            word_filter_versions,
            moderation,
            join_links,
            join_link_revocations,
            join_link_uses,
            space_sounds,
            joined_at,
            live_grants,
            member_grants,
            categories,
            channels,
            placements,
            own_overrides,
            category_overrides,
            permission_sources,
            permission_syncs,
            incarnations,
            members,
            role_member_counts,
            report_moderators,
            bans,
            open_invites,
            access_revocations,
            role_losses,
            role_channels,
            takes,
            permission_losses,
        );
        self.view.first_difference(&other.view)
    }
}

/// The tags of the Space's current-state rows a checkpoint commits to
/// (P-SPACE-CHECKPOINTS section 2), one per subject kind.
mod row {
    pub(super) const GENESIS: u8 = 1;
    pub(super) const OWNER: u8 = 2;
    pub(super) const NAME: u8 = 3;
    pub(super) const ARCHIVED: u8 = 4;
    pub(super) const AVATAR: u8 = 5;
    pub(super) const JOIN_POLICY: u8 = 6;
    pub(super) const HISTORY_POLICY: u8 = 7;
    pub(super) const WORD_FILTER: u8 = 8;
    pub(super) const WORD_FILTER_PAGE: u8 = 9;
    pub(super) const MEMBER: u8 = 10;
    pub(super) const INCARNATIONS: u8 = 11;
    pub(super) const BAN: u8 = 12;
    pub(super) const DENIAL: u8 = 13;
    // 14 was DEVICE_LOSS, the retired room-level device loss's row (ADR 0062): never reused.
    pub(super) const ROLE: u8 = 15;
    pub(super) const OPEN_INVITE: u8 = 16;
    pub(super) const CATEGORY: u8 = 17;
    // 18 was ROUTE, the retired Space mailbox route's row: never reused.
    pub(super) const EVERYONE: u8 = 19;
    pub(super) const DESCRIPTION: u8 = 21;
    pub(super) const INFRASTRUCTURE: u8 = 22;
    pub(super) const JOIN_LINK: u8 = 20;
    pub(super) const AUTOMOD_SETTINGS: u8 = 25;
    pub(super) const AUTOMOD_DOMAIN_PAGE: u8 = 26;
    // A channel checkpoint's rows (slice SC5).
    pub(super) const CHANNEL: u8 = 32;
    pub(super) const PLACEMENT: u8 = 33;
    pub(super) const LIVE_GRANT: u8 = 34;
    pub(super) const MEMBER_GRANT: u8 = 35;
    pub(super) const EPOCH: u8 = 36;
    pub(super) const PIN: u8 = 37;
    pub(super) const APPROVAL: u8 = 38;
    // 39 (LOSS_RECORD, a channel's record of a loss) is retired with the
    // record kind (ADR 0066).
    pub(super) const PERMISSION_OVERRIDE: u8 = 40;
    // ADR 0061.
    pub(super) const PERMISSION_SYNC: u8 = 41;
    /// ADR 0062 R3: one effective fix of a removed device's past.
    pub(super) const DEVICE_FIX: u8 = 42;
    /// #214: the declared text chat of a voice channel, in its own row.
    pub(super) const CHANNEL_CHAT: u8 = 43;
    /// Plan slice S1: a channel's current app pin.
    pub(super) const CHANNEL_APP: u8 = 44;
    /// Soundboard design 2.3: one live sound of the Space's pack.
    pub(super) const SOUND: u8 = 45;
    /// docs/design/threads.md: one thread's resolved settings.
    pub(super) const THREAD: u8 = 46;
    /// docs/design/threads.md: a forum channel's current tag list.
    pub(super) const FORUM_TAGS: u8 = 47;
    /// 2026-11-29 covers: a channel's current cover, in its own row.
    pub(super) const CHANNEL_COVER: u8 = 48;
    /// 2026-11-29 covers: the Space's current banner.
    pub(super) const BANNER: u8 = 27;
    pub(super) const CATEGORY_OVERRIDE: u8 = 23;
}

/// A grantee as a checkpoint row writes it: its kind, then its ids.
fn grantee_entry(entry: CheckpointEntry, grantee: RoomChannelAccessGrantee) -> CheckpointEntry {
    match grantee {
        RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id,
        } => entry
            .u32(1)
            .id(account_id.as_bytes())
            .id(membership_operation_id.as_bytes()),
        RoomChannelAccessGrantee::Role { role_id } => entry.u32(2).id(role_id.as_bytes()),
        RoomChannelAccessGrantee::Everyone => entry.u32(3),
    }
}

/// The count and root of the Space's current-state rows as a tracker kept
/// them (round 11). It is a cache of what the rows commit to, so it compares
/// equal to any other: two states are equal when their rows are, and those
/// are compared field by field.
#[derive(Clone, Copy, Debug)]
struct KeptRowsCommitment(Option<(u32, [u8; 32])>);

impl PartialEq for KeptRowsCommitment {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for KeptRowsCommitment {}

/// What one group of the Space's current-state rows is keyed by (round 11):
/// the settings, or one member, account, denial, role, category, join link
/// or sound. A change to the state reaches the rows of the keys it touched
/// only, so the Space's row set is kept one key at a time
/// ([`super::state::tracker`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum SpaceRowKey {
    /// The genesis, the Everyone mask, the owner and the Space's settings.
    Settings,
    Member(AccountId),
    Incarnations(AccountId),
    Bans(AccountId),
    Denial(RoomOperationId),
    DeviceFixes(AccountId),
    Role(RoomOperationId),
    OpenInvites(AccountId),
    Category(RoomCategoryId),
    CategoryOverrides(RoomCategoryId),
    JoinLink(RoomOperationId),
    Sound(RoomOperationId),
}

impl GovernanceState {
    /// Narrow test oracle available to the reused fold test module.
    #[cfg(test)]
    pub(crate) fn canonical_checkpoint_state_entries(
        &self,
        channel: Option<RoomChannelId>,
    ) -> Vec<Vec<u8>> {
        match channel {
            Some(channel) => self.channel_checkpoint_entries(channel),
            None => self.space_checkpoint_entries(),
        }
    }

    /// The count and root the Space's current-state rows commit to: the
    /// kept ones when this state's tracker kept them (round 11), else every
    /// row committed afresh. Both are the same set root.
    pub(super) fn space_rows_commitment(&self) -> (u32, [u8; 32]) {
        self.space_rows.0.unwrap_or_else(|| {
            hub_core::governance_checkpoint::checkpoint_set_root(
                hub_core::governance_checkpoint::CheckpointList::State,
                self.space_checkpoint_entries().iter().map(Vec::as_slice),
            )
        })
    }

    /// The Space's current-state rows a Space checkpoint commits to
    /// (P-SPACE-CHECKPOINTS section 2): one per subject -- the genesis,
    /// owner and settings, each member, each account's incarnations and
    /// bans, each denial and device loss, each role, open invite, category
    /// and route -- each with what authority reads of it, in ascending byte
    /// order. Nothing per record: the rows grow with the Space's subjects,
    /// never its history.
    pub(super) fn space_checkpoint_entries(&self) -> Vec<Vec<u8>> {
        self.space_row_keys()
            .flat_map(|key| self.space_rows_of(key))
            .collect()
    }

    /// Every key of the Space's current-state rows ([`SpaceRowKey`]).
    pub(super) fn space_row_keys(&self) -> impl Iterator<Item = SpaceRowKey> + '_ {
        std::iter::once(SpaceRowKey::Settings)
            .chain(
                self.members
                    .keys()
                    .map(|account| SpaceRowKey::Member(*account)),
            )
            .chain(
                self.incarnations
                    .keys()
                    .map(|account| SpaceRowKey::Incarnations(*account)),
            )
            .chain(self.bans.keys().map(|account| SpaceRowKey::Bans(*account)))
            .chain(
                self.denials
                    .keys()
                    .map(|denial| SpaceRowKey::Denial(*denial)),
            )
            .chain(
                self.device_fixes
                    .keys()
                    .map(|account| SpaceRowKey::DeviceFixes(*account)),
            )
            .chain(self.roles.keys().map(|role| SpaceRowKey::Role(*role)))
            .chain(
                self.open_invites
                    .keys()
                    .map(|account| SpaceRowKey::OpenInvites(*account)),
            )
            .chain(
                self.categories
                    .keys()
                    .map(|category| SpaceRowKey::Category(*category)),
            )
            .chain(
                self.category_overrides
                    .keys()
                    .map(|category| SpaceRowKey::CategoryOverrides(*category)),
            )
            .chain(
                self.join_links
                    .keys()
                    .map(|link| SpaceRowKey::JoinLink(*link)),
            )
            .chain(
                self.space_sounds
                    .keys()
                    .map(|sound| SpaceRowKey::Sound(*sound)),
            )
    }

    /// The Space's current-state rows under one key: none when the state
    /// holds nothing there.
    pub(super) fn space_rows_of(&self, key: SpaceRowKey) -> Vec<Vec<u8>> {
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let mut push = |entry: CheckpointEntry| rows.push(entry.into_bytes());
        match key {
            SpaceRowKey::Settings => {
                if let Some(genesis) = &self.genesis {
                    push(
                        CheckpointEntry::new(row::GENESIS)
                            .id(genesis.operation_id.as_bytes())
                            .id(genesis.founder_account_id.as_bytes())
                            .u64(genesis.default_member_permissions.bits())
                            .bytes(
                                &hub_core::codec::encode_canonical_body(&genesis.identity)
                                    .expect("validated genesis"),
                            ),
                    );
                }
                // The everyone row is needed only when an effective update changes the founding mask.
                if self.genesis.as_ref().is_some_and(|genesis| {
                    genesis.default_member_permissions != self.view.default_mask
                }) {
                    push(CheckpointEntry::new(row::EVERYONE).u64(self.view.default_mask.bits()));
                }
                if let Some(owner) = self.owner {
                    push(CheckpointEntry::new(row::OWNER).id(owner.as_bytes()));
                }
                if let Some(name) = &self.name {
                    push(CheckpointEntry::new(row::NAME).bytes(name.as_str().as_bytes()));
                }
                if let Some(description) = &self.description {
                    push(
                        CheckpointEntry::new(row::DESCRIPTION)
                            .bytes(description.as_str().as_bytes()),
                    );
                }
                if self.archived {
                    push(CheckpointEntry::new(row::ARCHIVED));
                }
                if let Some(avatar) = &self.avatar {
                    push(CheckpointEntry::new(row::AVATAR).id(avatar.operation_id.as_bytes()));
                }
                if let Some(banner) = &self.banner {
                    push(CheckpointEntry::new(row::BANNER).id(banner.operation_id.as_bytes()));
                }
                if let Some((operation_id, policy)) = self.join_policy {
                    push(
                        CheckpointEntry::new(row::JOIN_POLICY)
                            .id(operation_id.as_bytes())
                            .u32(u32::from(policy.code())),
                    );
                }
                if let Some((operation_id, _)) = &self.infrastructure {
                    push(CheckpointEntry::new(row::INFRASTRUCTURE).id(operation_id.as_bytes()));
                }
                if let Some((operation_id, history)) = self.history_policy {
                    push(
                        CheckpointEntry::new(row::HISTORY_POLICY)
                            .id(operation_id.as_bytes())
                            .u32(u32::from(history.code())),
                    );
                }
                if let Some(settings) = &self.word_filter_settings {
                    push(
                        CheckpointEntry::new(row::WORD_FILTER).id(settings.operation_id.as_bytes()),
                    );
                }
                for (page, version) in &self.word_filter_pages {
                    push(
                        CheckpointEntry::new(row::WORD_FILTER_PAGE)
                            .u32(u32::from(*page))
                            .id(version.operation_id.as_bytes()),
                    );
                }
                if let Some(settings) = &self.automod_settings {
                    push(
                        CheckpointEntry::new(row::AUTOMOD_SETTINGS)
                            .id(settings.operation_id.as_bytes()),
                    );
                }
                for (page, version) in &self.automod_domain_pages {
                    push(
                        CheckpointEntry::new(row::AUTOMOD_DOMAIN_PAGE)
                            .u32(u32::from(*page))
                            .id(version.operation_id.as_bytes()),
                    );
                }
            }
            SpaceRowKey::Member(account) => {
                if let Some(member) = self.members.get(&account) {
                    let mut entry = CheckpointEntry::new(row::MEMBER)
                        .id(account.as_bytes())
                        .id(member.membership.as_bytes())
                        .u64(
                            self.permission_of(account)
                                .unwrap_or(RoomPermissions::NONE)
                                .bits(),
                        )
                        .flag(member.admin)
                        .ids(member.appointments.iter())
                        .u32(u32::try_from(member.roles.len()).unwrap_or(u32::MAX));
                    for (role, assignments) in &member.roles {
                        entry = entry.id(role.as_bytes()).ids(assignments.iter());
                    }
                    push(entry);
                }
            }
            SpaceRowKey::Incarnations(account) => {
                if let Some(incarnations) = self.incarnations.get(&account) {
                    push(
                        CheckpointEntry::new(row::INCARNATIONS)
                            .id(account.as_bytes())
                            .ids(incarnations.iter()),
                    );
                }
            }
            SpaceRowKey::Bans(account) => {
                if let Some(bans) = self.bans.get(&account) {
                    push(
                        CheckpointEntry::new(row::BAN)
                            .id(account.as_bytes())
                            .ids(bans.iter()),
                    );
                }
            }
            SpaceRowKey::Denial(denial_id) => {
                if let Some(denial) = self.denials.get(&denial_id) {
                    push(
                        CheckpointEntry::new(row::DENIAL)
                            .id(denial_id.as_bytes())
                            .u32(u32::from(denial.kind.code()))
                            .id(denial.subject_account_id.as_bytes())
                            .ids(denial.ended.iter()),
                    );
                }
            }
            SpaceRowKey::DeviceFixes(account_id) => {
                let account_id = &account_id;
                if let Some(fixes) = self.device_fixes.get(account_id) {
                    for ((device_id, generation, fix_id), fix) in fixes {
                        let mut entry = CheckpointEntry::new(row::DEVICE_FIX)
                            .id(fix_id.as_bytes())
                            .id(account_id.as_bytes())
                            .id(device_id.as_bytes())
                            .u32(*generation)
                            .id(fix.author.0.as_bytes())
                            .u32(fix.author.1)
                            .u32(u32::from(fix.first));
                        for (scope_id, (seq, top)) in &fix.tops {
                            entry = entry
                                .bytes(scope_id.as_bytes())
                                .u64(*seq)
                                .id(top.as_bytes());
                        }
                        push(entry);
                    }
                }
            }
            SpaceRowKey::Role(role_id) => {
                if let Some(role) = self.roles.get(&role_id) {
                    push(
                        CheckpointEntry::new(row::ROLE)
                            .id(role_id.as_bytes())
                            .u64(role.permissions.bits())
                            .bytes(role.name.as_str().as_bytes())
                            .flag(role.hoist),
                    );
                }
            }
            SpaceRowKey::OpenInvites(account) => {
                for invite_id in self.open_invites.get(&account).into_iter().flatten() {
                    let Some(invite) = self.invites.get(invite_id) else {
                        continue;
                    };
                    push(
                        CheckpointEntry::new(row::OPEN_INVITE)
                            .id(invite_id.as_bytes())
                            .id(account.as_bytes())
                            .id(invite.issuer_account_id.as_bytes())
                            .u64(invite.expires_at_ms),
                    );
                }
            }
            SpaceRowKey::Category(category_id) => {
                if let Some(category) = self.categories.get(&category_id) {
                    push(
                        CheckpointEntry::new(row::CATEGORY)
                            .id(category_id.as_bytes())
                            .id(category.operation_id.as_bytes())
                            .bytes(category.name.as_str().as_bytes())
                            .bytes(category.order_key.as_bytes())
                            .flag(category.archived),
                    );
                }
            }
            SpaceRowKey::CategoryOverrides(category_id) => {
                if let Some(overrides) = self.category_overrides.get(&category_id) {
                    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
                    for (target, layer) in overrides {
                        if !layer.active {
                            continue;
                        }
                        let entry =
                            CheckpointEntry::new(row::CATEGORY_OVERRIDE).id(category_id.as_bytes());
                        let entry = match target {
                            Target::Everyone => entry.u32(1),
                            Target::Role { role_id } => entry.u32(2).id(role_id.as_bytes()),
                            Target::Unknown { .. } => continue,
                        };
                        push(entry.u64(layer.allow.bits()).u64(layer.deny.bits()));
                    }
                }
            }
            SpaceRowKey::JoinLink(link_id) => {
                if let Some(link) = self.join_links.get(&link_id) {
                    push(
                        CheckpointEntry::new(row::JOIN_LINK)
                            .id(link_id.as_bytes())
                            .id(link.creator_account_id.as_bytes())
                            .id(link.link_key.as_bytes())
                            .u64(link.expires_at_ms.unwrap_or(0))
                            .u32(u32::from(link.max_uses.unwrap_or(0)))
                            .flag(link.requires_approval)
                            .flag(self.join_link_revoked(link_id))
                            .u32(self.join_link_uses(link_id)),
                    );
                }
            }
            SpaceRowKey::Sound(sound_id) => {
                if let Some(sound) = self.space_sounds.get(&sound_id) {
                    let mut entry = CheckpointEntry::new(row::SOUND)
                        .id(sound_id.as_bytes())
                        .id(sound.uploader.as_bytes())
                        .u64(sound.created_at_ms)
                        .bytes(sound.name.as_str().as_bytes())
                        .flag(sound.emoji.is_some());
                    if let Some(emoji) = &sound.emoji {
                        entry = entry.bytes(emoji.as_str().as_bytes());
                    }
                    push(
                        entry
                            .u32(u32::from(sound.clip.format.code()))
                            .id(&sound.clip.blob_hash)
                            .u32(sound.clip.bytes)
                            .u32(u32::from(sound.clip.duration_ms)),
                    );
                }
            }
        }
        rows
    }
}

impl GovernanceState {
    /// The current-state rows of `channel` a channel checkpoint commits to
    /// (P-SPACE-CHECKPOINTS slice SC5): its settings and placement, each
    /// live access grant and member grant, each epoch, pin and approval, and
    /// each loss's records there for each subject. One per subject, never
    /// per record.
    pub(super) fn channel_checkpoint_entries(&self, channel: RoomChannelId) -> Vec<Vec<u8>> {
        let mut rows: Vec<Vec<u8>> = Vec::new();
        let mut push = |entry: CheckpointEntry| rows.push(entry.into_bytes());
        let id = channel.as_bytes();
        if let Some(synced) = self.permission_syncs.get(&channel) {
            let entry = CheckpointEntry::new(row::PERMISSION_SYNC)
                .id(id)
                .flag(synced.is_some());
            push(match synced {
                Some(category) => entry.id(category.as_bytes()),
                None => entry,
            });
        }
        if let Some(overrides) = self.own_overrides.get(&channel) {
            use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
            for (target, layer) in overrides {
                if !layer.active {
                    continue;
                }
                let entry = CheckpointEntry::new(row::PERMISSION_OVERRIDE).id(id);
                let entry = match target {
                    Target::Everyone => entry.u32(1),
                    Target::Role { role_id } => entry.u32(2).id(role_id.as_bytes()),
                    Target::Unknown { .. } => continue,
                };
                push(entry.u64(layer.allow.bits()).u64(layer.deny.bits()));
            }
        }
        if let Some(settings) = self.channels.get(&channel) {
            let mut entry = CheckpointEntry::new(row::CHANNEL)
                .id(id)
                .id(settings.operation_id.as_bytes())
                .bytes(settings.name.as_str().as_bytes())
                .bytes(
                    settings
                        .topic
                        .as_ref()
                        .map_or("", |topic| topic.as_str())
                        .as_bytes(),
                )
                .bytes(
                    settings
                        .icon
                        .as_ref()
                        .map_or("", |icon| icon.as_str())
                        .as_bytes(),
                )
                .u32(u32::from(settings.channel_type.code()))
                .flag(settings.archived.is_some());
            if let Some(archive) = settings.archived {
                entry = entry.id(archive.as_bytes());
            }
            push(entry);
            // #214: the declared chat, a pure function of the records. The
            // CHANNEL row above is unchanged, so a Space without a pairing
            // keeps its root.
            if let Some(chat) = settings.chat {
                push(
                    CheckpointEntry::new(row::CHANNEL_CHAT)
                        .id(id)
                        .id(chat.as_bytes()),
                );
            }
            // 2026-11-29 covers: the cover by the record that set it, in its
            // own row, so a channel without one keeps its root.
            if let Some(cover) = &settings.cover {
                push(
                    CheckpointEntry::new(row::CHANNEL_COVER)
                        .id(id)
                        .id(cover.operation_id.as_bytes()),
                );
            }
        }
        if let Some(placement) = self.placements.get(&channel) {
            let mut entry = CheckpointEntry::new(row::PLACEMENT)
                .id(id)
                .flag(placement.category_id.is_some());
            if let Some(category_id) = placement.category_id {
                entry = entry.id(category_id.as_bytes());
            }
            push(entry.bytes(placement.order_key.as_bytes()));
        }
        for (grant_id, grant) in self.live_grants.get(&channel).into_iter().flatten() {
            let entry = CheckpointEntry::new(row::LIVE_GRANT)
                .id(id)
                .id(grant_id.as_bytes());
            push(
                grantee_entry(entry, grant.grantee)
                    .u32(u32::from(grant.mode.code()))
                    .u32(u32::from(grant.history.code()))
                    .u64(grant.created_at_ms),
            );
        }
        for (account, memberships) in self.member_grants.get(&channel).into_iter().flatten() {
            for membership in memberships.keys() {
                push(
                    CheckpointEntry::new(row::MEMBER_GRANT)
                        .id(id)
                        .id(account.as_bytes())
                        .id(membership.as_bytes()),
                );
            }
        }
        for ((number, announcement), epoch_id) in
            self.channel_epochs.get(&channel).into_iter().flatten()
        {
            push(
                CheckpointEntry::new(row::EPOCH)
                    .id(id)
                    .u32(*number)
                    .id(announcement.as_bytes())
                    .id(epoch_id.as_bytes()),
            );
        }
        for (pin_id, message) in self.pins.get(&channel).into_iter().flatten() {
            push(
                CheckpointEntry::new(row::PIN)
                    .id(id)
                    .id(pin_id.as_bytes())
                    .id(message.as_bytes()),
            );
        }
        if let Some((operation_id, app)) = self.channel_apps.get(&channel) {
            let mut entry = CheckpointEntry::new(row::CHANNEL_APP)
                .id(id)
                .id(operation_id.as_bytes())
                .id(app.bundle.as_bytes())
                .u64(app.size)
                .u32(app.state_epoch)
                .byte(app.mode.code())
                .bytes(app.name.as_str().as_bytes())
                .flag(app.icon_hash.is_some());
            if let Some(icon) = app.icon_hash {
                entry = entry.id(icon.as_bytes());
            }
            // Compaction: the carry decides what every member starts from, so a checkpoint
            // commits to it.
            entry = entry.flag(app.ext.carry.is_some());
            if let Some(carry) = &app.ext.carry {
                entry = entry
                    .id(carry.message.as_bytes())
                    .id(&carry.hash)
                    .u64(carry.size);
            }
            push(entry);
        }
        for (thread_id, thread) in self.threads.get(&channel).into_iter().flatten() {
            let mut entry = CheckpointEntry::new(row::THREAD)
                .id(id)
                .id(thread_id.as_bytes())
                .id(thread.anchor.as_bytes())
                .id(thread.creator.as_bytes())
                .u64(thread.created_at_ms)
                .bytes(thread.title.as_str().as_bytes())
                .flag(thread.archived)
                .flag(thread.locked)
                .flag(thread.hidden)
                .u32(u32::from(thread.auto_archive.code()))
                .u32(u32::try_from(thread.tags.len()).unwrap_or(u32::MAX));
            for tag in &thread.tags {
                entry = entry.u32(u32::from(*tag));
            }
            push(entry);
        }
        if let Some((operation_id, tags)) = self.forum_tags.get(&channel) {
            let mut entry = CheckpointEntry::new(row::FORUM_TAGS)
                .id(id)
                .id(operation_id.as_bytes())
                .flag(tags.require_tag)
                .u32(u32::try_from(tags.tags.len()).unwrap_or(u32::MAX));
            for tag in &tags.tags {
                entry = entry
                    .u32(u32::from(tag.id))
                    .bytes(tag.name.as_str().as_bytes())
                    .flag(tag.emoji.is_some());
                if let Some(emoji) = &tag.emoji {
                    entry = entry.bytes(emoji.as_str().as_bytes());
                }
            }
            push(entry);
        }
        for revision in self
            .approvals
            .get(&channel)
            .into_iter()
            .flat_map(BTreeMap::keys)
        {
            push(
                CheckpointEntry::new(row::APPROVAL)
                    .id(id)
                    .id(revision.as_bytes()),
            );
        }
        rows
    }
}

/// A record's place in the conflict order (design section 3.1.4): class,
/// named precedence, time, then id. The precedence reads the verdicts of the
/// records its named authority lists, read here by id so a change to one
/// recomputes the part reading it.
fn conflict_key(ctx: &Ctx<'_>, node: NodeId) -> (u8, Precedence, u64, RoomOperationId) {
    let record = ctx.record(node);
    for named in record.header.authority.as_slice() {
        ctx.lookup(*named);
    }
    (
        conflict_class(&record.action),
        named_precedence(ctx.graph(), node),
        record.body().created_at_ms,
        record.id(),
    )
}

/// Of `subject`'s effective records that `sets`, the current one: of those
/// no other one had seen, the greatest by the conflict order.
fn current(ctx: &Ctx<'_>, subject: SubjectId, sets: impl Fn(&Action) -> bool) -> Option<NodeId> {
    current_among(ctx, subject, |node| sets(&ctx.graph().nodes[node].action))
}

fn current_among(
    ctx: &Ctx<'_>,
    subject: SubjectId,
    includes: impl Fn(NodeId) -> bool,
) -> Option<NodeId> {
    heads_among(ctx, subject, includes)
        .into_iter()
        .max_by_key(|node| conflict_key(ctx, *node))
}

/// HUNT-apps-7: a channel's current app pin: of its effective
/// `CHANNEL_APP_SET`s no other one had seen, the one of the highest state
/// epoch, then the greatest by the conflict order, so a concurrent pin never
/// moves the epoch back.
fn current_app(ctx: &Ctx<'_>, subject: SubjectId) -> Option<NodeId> {
    let epoch = |node: NodeId| match &ctx.graph().nodes[node].action {
        Action::ChannelAppSet(app) => app.state_epoch,
        _ => 0,
    };
    heads_among(ctx, subject, |node| {
        matches!(ctx.graph().nodes[node].action, Action::ChannelAppSet(_))
    })
    .into_iter()
    .max_by_key(|node| (epoch(*node), conflict_key(ctx, *node)))
}

/// Of `subject`'s effective records that `includes`, those no other one had
/// seen.
fn heads_among(
    ctx: &Ctx<'_>,
    subject: SubjectId,
    includes: impl Fn(NodeId) -> bool,
) -> Vec<NodeId> {
    let graph = ctx.graph();
    let effective: Vec<NodeId> = ctx
        .subject(subject)
        .iter()
        .copied()
        .filter(|node| {
            let record = &graph.nodes[*node];
            record.verdict.is_effective() && includes(*node)
        })
        .collect();
    let effective_set: BTreeSet<NodeId> = effective.iter().copied().collect();
    // A record a direct namer dominates needs no pairwise scan (the same
    // fast path `subject_heads` takes): a sequential setting history, every
    // version named by the next, stays linear instead of quadratic.
    let dominated = |node: NodeId| {
        let named_by_a_dominant = graph
            .namers
            .get(&graph.nodes[node].id())
            .is_some_and(|namers| {
                namers.iter().any(|namer| {
                    effective_set.contains(namer) && ctx.dominates(*namer, subject, node)
                })
            });
        named_by_a_dominant
            || effective
                .iter()
                .any(|other| *other != node && ctx.dominates(*other, subject, node))
    };
    effective
        .iter()
        .copied()
        .filter(|node| !dominated(*node))
        .collect()
}

/// ADR 0061: the category `category_id` names, when it was created: a bogus
/// or never-created one applies nothing. An archived one still applies to
/// the channels synced with it until they are synced again.
fn created_category(ctx: &Ctx<'_>, category_id: Option<RoomCategoryId>) -> Option<RoomCategoryId> {
    let category = category_id?;
    let created = ctx
        .subject(SubjectId::Category(category))
        .iter()
        .any(|node| {
            let record = &ctx.graph().nodes[*node];
            record.verdict.is_effective() && matches!(record.action, Action::CategoryCreated(_))
        });
    created.then_some(category)
}

/// ADR 0061: a channel's latest effective sync record, if any.
pub(in crate::governance) fn permission_sync(
    ctx: &Ctx<'_>,
    channel: RoomChannelId,
) -> Option<NodeId> {
    use hub_core::room_scoped_governance::ChannelField;
    let sync = SubjectId::ChannelField(channel, ChannelField::PermissionSync.code());
    current(ctx, sync, |action| {
        matches!(action, Action::ChannelPermissionSyncSet(_))
    })
}

fn synced_to(ctx: &Ctx<'_>, sync: NodeId) -> Option<RoomCategoryId> {
    match &ctx.graph().nodes[sync].action {
        Action::ChannelPermissionSyncSet(set) => created_category(ctx, set.category_id),
        _ => None,
    }
}

/// ADR 0061: the category whose overrides apply in `channel` now: the one
/// its latest sync record names. Placement plays no part, so a move never
/// changes a channel's permissions; with no sync record its own apply.
pub(in crate::governance) fn inherited_category(
    ctx: &Ctx<'_>,
    channel: RoomChannelId,
) -> Option<RoomCategoryId> {
    synced_to(ctx, permission_sync(ctx, channel)?)
}

/// ADR 0061: the category whose overrides applied in `channel` as of
/// `node`: the one named by the latest effective sync record strictly in
/// `node`'s causal past (review G3: a concurrent sync never counts, so two
/// concurrent syncs never judge each other). The walk stops below each
/// sync's depth (review H2), and an honest record names the channel's
/// latest sync, so it is found at the first step.
pub(in crate::governance) fn inherited_category_at(
    ctx: &Ctx<'_>,
    node: NodeId,
    channel: RoomChannelId,
) -> Option<RoomCategoryId> {
    use hub_core::room_scoped_governance::ChannelField;
    let subject = SubjectId::ChannelField(channel, ChannelField::PermissionSync.code());
    let graph = ctx.graph();
    // Newest first (review I1): once a sync is found in the past, every sync
    // it dominates is there too, by transitivity, with no walk; only one
    // concurrent with every found sync is looked for.
    let mut candidates: Vec<NodeId> = ctx
        .subject(subject)
        .iter()
        .copied()
        .filter(|sync| {
            let record = &graph.nodes[*sync];
            record.verdict.is_effective()
                && matches!(record.action, Action::ChannelPermissionSyncSet(_))
        })
        .collect();
    candidates.sort_unstable_by_key(|sync| std::cmp::Reverse(graph.nodes[*sync].depth));
    let record = &graph.nodes[node];
    let mut found: BTreeSet<NodeId> = BTreeSet::new();
    for sync in candidates {
        let in_past = found.iter().any(|seen| ctx.dominates(*seen, subject, sync)) || {
            // An honest record names the latest sync (or follows it).
            let id = graph.nodes[sync].id();
            record.header.authority.as_slice().contains(&id)
                    || record.parents().contains(&id)
                    // A record never rests on one as deep as itself or deeper.
                    || (graph.nodes[sync].depth < record.depth && graph.reaches(node, sync))
        };
        if in_past {
            found.insert(sync);
        }
    }
    let seen = current_among(ctx, subject, |sync| found.contains(&sync))?;
    synced_to(ctx, seen)
}

/// The effective records of `subject`.
fn effective_of(ctx: &Ctx<'_>, subject: SubjectId) -> Vec<NodeId> {
    let graph = ctx.graph();
    ctx.subject(subject)
        .iter()
        .copied()
        .filter(|node| graph.nodes[*node].verdict.is_effective())
        .collect()
}

/// What an access grant's mode gives, as a level to compare.
fn level_of(mode: RoomChannelAccessMode) -> u8 {
    if mode == RoomChannelAccessMode::READ_WRITE {
        2
    } else {
        1
    }
}

impl GovernanceEvaluator {
    /// Current records of selected subjects at the writer's signed anchor.
    #[must_use]
    pub fn records_at(
        &self,
        heads: &[RoomOperationId],
        subjects: &[SubjectKey],
    ) -> Vec<RoomOperationId> {
        let ctx = self.quiet();
        subjects
            .iter()
            .filter_map(|key| {
                current_among(&ctx, SubjectId::of(key), |node| {
                    self.anchor_holds(heads, ctx.graph().nodes[node].id())
                })
            })
            .map(|node| ctx.graph().nodes[node].id())
            .collect()
    }

    /// The governance every read goes through, from the current verdicts
    /// (see the `state` module documentation), built from nothing:
    /// O(stored records). [`GovernanceEvaluator::current_state`] keeps it
    /// instead.
    #[must_use]
    pub fn state(&self) -> GovernanceState {
        let mut tracker = StateTracker::new(self.room_id, &self.graph);
        tracker.apply(&self.graph, &self.cuts, self.now_ms);
        tracker.into_state()
    }
}

/// Today's reads, from the subject model (see the module documentation):
/// each method answers as `ScopedSpaceState`'s namesake did.
impl GovernanceState {
    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    /// The Space's owner now: its founder, or the heir the chain of
    /// handovers ends with (ADR 0063). `None` before genesis and while a
    /// handover is disputed or its heir was out.
    #[must_use]
    pub fn owner_account_id(&self) -> Option<AccountId> {
        self.owner
    }

    /// The open offers of the Space's ownership (ADR 0063): what the owner
    /// can withdraw and the heir accept or decline.
    #[must_use]
    pub fn ownership_offers(&self) -> &[GovernanceOwnershipOffer] {
        &self.ownership_offers
    }

    /// The heirs contending for a disputed handover (ADR 0063), empty when
    /// none is: each can step back by closing its offer.
    #[must_use]
    pub fn ownership_dispute(&self) -> &[AccountId] {
        &self.ownership_dispute
    }

    /// ADR 0063 F7: the position and id of the highest title record the
    /// device chain (account, device, generation) signed in the Space scope,
    /// which vouches for its own chain at and below it against any device
    /// removal.
    #[must_use]
    pub fn title_top(
        &self,
        account: AccountId,
        device: DeviceId,
        generation: u32,
    ) -> Option<(u64, RoomOperationId)> {
        self.title_tops.get(&(account, device, generation)).copied()
    }

    /// The Space's current name, its genesis name while no rename stands.
    #[must_use]
    pub fn name(&self) -> Option<&RoomName> {
        self.name.as_ref()
    }

    /// Review of never-brick SP-3: whether an admitted critical record this
    /// build cannot apply stands whose author holds `MANAGE_SPACE` now. Such
    /// a record may narrow who reads the channels under a rule this build
    /// cannot read. Read off the current state, so the owner lifts it by
    /// taking that author's management away.
    #[must_use]
    pub fn keys_need_update(&self) -> bool {
        self.critical_unknown_authors.iter().any(|author| {
            self.permission_of(*author)
                .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE))
        })
    }

    /// Whether `account_id` signs no key rotation, access grant or owed
    /// rotation here ([`Self::keys_need_update`]): never the owner, who
    /// always may, and, while the Space has no owner (a spent or disputed
    /// handover), no current `MANAGE_SPACE` holder either, so the Space is
    /// never held back for good. Everything else goes on.
    #[must_use]
    pub fn keys_held_back_for(&self, account_id: AccountId) -> bool {
        let exempt = match self.owner {
            Some(owner) => owner == account_id,
            None => self
                .permission_of(account_id)
                .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE)),
        };
        !exempt && self.keys_need_update()
    }

    /// Whether an effective `SPACE_ARCHIVED` deleted the Space, for good.
    #[must_use]
    pub fn is_archived(&self) -> bool {
        self.archived
    }

    #[must_use]
    pub fn default_member_permissions(&self) -> Option<RoomPermissions> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.default_member_permissions)
    }

    #[must_use]
    pub fn space_kind(&self) -> Option<hub_core::room_scoped_control::SpaceKind> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.identity.space_kind)
    }
    pub fn group_pending_approvals(
        &self,
    ) -> impl Iterator<
        Item = (
            RoomOperationId,
            &Arc<hub_core::room_scoped_operation::SignedRoomScopedOperation>,
        ),
    > + '_ {
        self.group_pending
            .iter()
            .filter(|(id, _)| !self.group_pending_closed.contains_key(id))
            .map(|(id, record)| (*id, record))
    }
    pub fn group_channels(&self) -> Option<hub_core::room_scoped_control::GroupChannelSeeds> {
        self.genesis.as_ref()?.identity.group_channels
    }
    pub fn description(&self) -> Option<&str> {
        self.description.as_ref().map(|text| text.as_str())
    }

    /// The Space's GIPHY content rating (test round 1, GIFs, design slice
    /// D2), `pg-13` unless a `SPACE_UPDATED` set one.
    #[must_use]
    pub fn giphy_rating(&self) -> hub_core::giphy::GiphyRating {
        self.giphy_rating
            .unwrap_or(hub_core::giphy::GiphyRating::PG_13)
            .effective()
    }
    pub fn genesis_operation_id(&self) -> Option<RoomOperationId> {
        self.genesis.as_ref().map(|genesis| genesis.operation_id)
    }

    /// The account's current membership incarnation: the one it owns the
    /// Space under, else its latest effective one, unless a denial ended it
    /// or a ban holds the account.
    #[must_use]
    pub fn membership(&self, account_id: AccountId) -> Option<RoomOperationId> {
        self.members
            .get(&account_id)
            .map(|member| member.membership)
    }

    #[must_use]
    pub fn is_member(&self, account_id: AccountId) -> bool {
        self.members.contains_key(&account_id)
    }

    /// Whether the account ever held an effective incarnation, ended or not.
    #[must_use]
    pub fn has_joined(&self, account_id: AccountId) -> bool {
        self.incarnations.contains_key(&account_id)
    }

    /// Whether the account ever held an effective incarnation.
    #[must_use]
    pub fn ever_member(&self, account_id: AccountId) -> bool {
        self.has_joined(account_id)
    }

    /// Whether `account_id` ever joined: the founder, or an account an
    /// admitted acceptance of its own names, with effect or without, ended
    /// or not -- what tells a removed member from an account this device
    /// never saw join. One lookup, whatever the Space's size.
    #[must_use]
    pub fn founded_here(&self, account_id: AccountId) -> bool {
        self.founder_accounts.contains_key(&account_id)
    }

    /// Roster-only scale fixture for cross-crate unit tests. It is never admitted,
    /// checkpointed or available without the existing test oracle feature.
    #[cfg(feature = "fold-oracle")]
    pub fn with_member_roster_for_test(
        &self,
        accounts: impl IntoIterator<Item = AccountId>,
    ) -> Self {
        let mut state = self.clone();
        for account in accounts {
            if !state.members.contains_key(&account) {
                state.report_moderators +=
                    usize::from(state.view.default_mask.grants_report_moderation());
                state.members.insert(
                    account,
                    Member {
                        membership: RoomOperationId::from_bytes(*account.as_bytes()),
                        permissions: state.view.default_mask,
                        admin: false,
                        appointments: BTreeSet::new(),
                        roles: BTreeMap::new(),
                    },
                );
            }
        }
        state
    }

    /// Scales an already judged role loss for index cost tests only. No signed
    /// record is invented or admitted by this fixture.
    #[cfg(feature = "fold-oracle")]
    pub fn with_loss_subjects_for_test(
        &self,
        loss: RoomOperationId,
        template: AccountId,
        accounts: impl IntoIterator<Item = AccountId>,
    ) -> Self {
        let mut state = self.clone();
        let member = state.members.get(&template).expect("role holder").clone();
        let grants = state
            .view
            .grants
            .get(&template)
            .cloned()
            .unwrap_or_default();
        if let Some(mut takes) = state.takes.get(&loss).cloned() {
            let taken = takes
                .accounts
                .get(&template)
                .expect("loss takes the holder")
                .clone();
            for account in accounts {
                state.replace_member(account, Some(member.clone()));
                takes.accounts.insert(account, taken.clone());
            }
            state.takes.insert(loss, takes);
            return state;
        }
        // A shared role loss keeps no take per holder: shape its descriptors
        // instead, so the index price test still sees every holder.
        assert!(
            self.role_losses.contains_key(&loss),
            "an effective loss the state expands"
        );
        for account in accounts {
            state.replace_member(account, Some(member.clone()));
            Arc::make_mut(&mut state.view)
                .grants
                .set(account, Some(grants.clone()));
        }
        state
    }

    /// Every current member and its current incarnation, ascending by
    /// account.
    pub fn members(&self) -> impl Iterator<Item = (AccountId, RoomOperationId)> + '_ {
        self.members.iter().map(|(account_id, member)| {
            #[cfg(any(test, feature = "fold-oracle"))]
            MEMBER_VISITS.with(|visits| visits.set(visits.get() + 1));
            (*account_id, member.membership)
        })
    }
    #[cfg(any(test, feature = "fold-oracle"))]
    pub fn take_member_visits_for_test() -> usize {
        MEMBER_VISITS.with(|visits| visits.replace(0))
    }

    /// Exact ascending continuation used by bounded source discovery.
    pub fn members_after(
        &self,
        after: Option<AccountId>,
    ) -> impl Iterator<Item = (AccountId, RoomOperationId)> + '_ {
        self.members
            .range_after(after)
            .map(|(account, member)| (*account, member.membership))
    }

    /// Unchanged membership/incarnation sources, even when a role changes.
    /// Shared shard roots skip all unchanged entries.
    pub fn same_membership_sources(&self, other: &Self) -> bool {
        self.room_id == other.room_id
            && self.members.same_values_by(&other.members, |left, right| {
                left.membership == right.membership
            })
    }

    /// The accounts whose membership incarnation differs from `other`'s --
    /// joined, left or rejoined -- with the incarnation they hold here
    /// (`None` for no member), in account order; parts both share are
    /// skipped unread. `None` once more than `limit` differ.
    #[must_use]
    pub fn membership_source_changes(
        &self,
        other: &Self,
        limit: usize,
    ) -> Option<Vec<(AccountId, Option<RoomOperationId>)>> {
        if self.room_id != other.room_id {
            return None;
        }
        Some(
            self.members
                .changes_by(&other.members, limit, |left, right| {
                    left.membership == right.membership
                })?
                .into_iter()
                .map(|(account, member)| (*account, member.map(|member| member.membership)))
                .collect(),
        )
    }

    /// Samples current members in AccountId order from an inclusive start, wrapping once.
    /// The examined-member budget applies before a caller filters busy/self/cooldown entries,
    /// so even an entirely rejected sample cannot turn into a full member walk.
    pub fn members_from_wrapping(
        &self,
        start: AccountId,
        examined_budget: usize,
    ) -> impl Iterator<Item = (AccountId, RoomOperationId)> + '_ {
        self.members
            .range_from_wrapping(start, examined_budget)
            .map(|(account, member)| (*account, member.membership))
    }

    /// Maintained role/Admin grants, with owner/default-mask membership handled separately.
    #[must_use]
    pub fn report_moderator_count(&self) -> usize {
        if self.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
            return 0;
        }
        if self.view.default_mask.grants_report_moderation() {
            return self.member_count();
        }
        let owner = self.owner.and_then(|owner| self.members.get(&owner));
        self.report_moderators + usize::from(owner.is_some_and(|m| !m.grants_report_moderation()))
    }

    /// Current live accounts, from fixed-size shard metadata rather than a member walk.
    #[must_use]
    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    /// Whether an effective ban no effective unban lifted holds the account.
    #[must_use]
    pub fn is_banned(&self, account_id: AccountId) -> bool {
        self.bans.contains_key(&account_id)
    }

    /// Whether both states ban the same accounts.
    #[must_use]
    pub fn same_banned_accounts(&self, other: &Self) -> bool {
        self.bans.same_values_by(&other.bans, |_, _| true)
    }

    /// How many accounts an effective ban holds.
    #[must_use]
    pub fn banned_account_count(&self) -> usize {
        self.bans.len()
    }

    /// Every account an effective ban no effective unban lifted holds,
    /// ascending: a ban need not name a member.
    pub fn banned_accounts(&self) -> impl Iterator<Item = AccountId> + '_ {
        self.bans.keys().copied()
    }

    /// Every effective ban of the account no unban lifted: what an unban of
    /// it names.
    pub fn effective_bans(
        &self,
        account_id: AccountId,
    ) -> impl Iterator<Item = RoomOperationId> + '_ {
        self.bans.get(&account_id).into_iter().flatten().copied()
    }

    /// ADR 0062 R3: the highest position any effective first fix of the past of `account_id`'s
    /// removed `device_id` at `device_generation` names for its chain in `scope_id`: `None`
    /// while no fix of that device has effect, `Some(0)` when fixes have effect but none names
    /// the chain (fail-closed). A later fix keeps nothing new (C1).
    #[must_use]
    pub fn device_fixed_top(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        scope_id: RoomScopeId,
    ) -> Option<u64> {
        let fixes = self.device_fixes.get(&account_id)?;
        let mut fixed = false;
        let mut top = 0;
        for ((device, generation, _), fix) in fixes {
            if (*device, *generation) != (device_id, device_generation) {
                continue;
            }
            fixed = true;
            if fix.first {
                top = top.max(fix.tops.get(&scope_id).map_or(0, |(seq, _)| *seq));
            }
        }
        fixed.then_some(top)
    }

    /// Whether an effective fix of `account_id`'s removed `device_id` at `device_generation` --
    /// a first one when `first_only` -- names `operation_id` as a chain top (ADR 0062 H5): such
    /// a record is never refused.
    #[must_use]
    pub fn device_fix_names(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        operation_id: RoomOperationId,
        first_only: bool,
    ) -> bool {
        self.device_fixes.get(&account_id).is_some_and(|fixes| {
            fixes.iter().any(|((device, generation, _), fix)| {
                (*device, *generation) == (device_id, device_generation)
                    && (fix.first || !first_only)
                    && fix.tops.values().any(|(_, top)| *top == operation_id)
            })
        })
    }

    /// Whether `author` (a device and generation) authored an effective fix of
    /// `account_id`'s removed `device_id` at `device_generation`: the persistent memo of fix
    /// authoring (ADR 0062 C1).
    #[must_use]
    pub fn device_fixed_by(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        author: (DeviceId, u32),
    ) -> bool {
        self.device_fixes.get(&account_id).is_some_and(|fixes| {
            fixes.iter().any(|((device, generation, _), fix)| {
                (*device, *generation) == (device_id, device_generation) && fix.author == author
            })
        })
    }

    /// Whether an effective fix of the past of `account_id`'s removed `device_id` at
    /// `device_generation` exists (ADR 0062 R3).
    #[must_use]
    pub fn device_fixed(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> bool {
        self.device_fixes.get(&account_id).is_some_and(|fixes| {
            fixes.keys().any(|(device, generation, _)| {
                (*device, *generation) == (device_id, device_generation)
            })
        })
    }

    /// The effective denial `denial_operation_id` names, if any.
    #[must_use]
    pub fn denial(&self, denial_operation_id: RoomOperationId) -> Option<&GovernanceDenial> {
        self.denials.get(&denial_operation_id)
    }

    /// Every effective denial of the account, ascending by id.
    pub fn denials_of(
        &self,
        account_id: AccountId,
    ) -> impl Iterator<Item = (RoomOperationId, &GovernanceDenial)> + '_ {
        self.account_denials
            .get(&account_id)
            .into_iter()
            .flatten()
            .filter_map(|denial_id| Some((*denial_id, self.denials.get(denial_id)?)))
    }

    /// When the stored record `operation_id` was signed, its
    /// `created_at_ms`, if it is stored.
    #[must_use]
    pub fn created_at(&self, operation_id: RoomOperationId) -> Option<u64> {
        self.created.get(&operation_id).copied()
    }

    /// ADR 0066 key custody: the signed time of the latest loss of
    /// `account_id`'s standing this governance holds -- an effective denial
    /// of it, or a role or Admin loss of one of its grants that no later
    /// write gave back. A device reads it once per record it stores, to mark
    /// one of the account's that claims a time before it.
    #[must_use]
    pub fn latest_standing_loss_at(&self, account_id: AccountId) -> Option<u64> {
        let denials = self.denials_of(account_id).map(|(denial_id, _)| denial_id);
        let grant_losses = self
            .view
            .grants
            .get(&account_id)
            .into_iter()
            .flatten()
            .flat_map(|grant| grant.losses.iter())
            .filter(|loss| loss.restored_by.is_none())
            .map(|loss| loss.revocation_id);
        denials
            .chain(grant_losses)
            .filter_map(|loss| self.created_at(loss))
            .max()
    }

    /// ADR 0066 key custody: whether `account_id` has access to `channel_id`
    /// and every source of it rests on a record `marked` says -- an Admin's
    /// appointment, a member or everyone grant, or a role grant or its role
    /// assignment. The owner's access rests on no record. Stops at the first
    /// source resting on no marked record, and allocates nothing.
    pub fn access_only_through(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
        marked: impl Fn(RoomOperationId) -> bool,
    ) -> bool {
        if self.channel_access(account_id, channel_id).is_none() || self.owner == Some(account_id) {
            return false;
        }
        let Some(member) = self.members.get(&account_id) else {
            return false;
        };
        if member.admin && member.appointments.iter().any(|id| !marked(*id)) {
            return false;
        }
        self.reaching(channel_id, account_id, member)
            .all(|(grant_id, grant)| match grant.grantee {
                RoomChannelAccessGrantee::Role { role_id } => {
                    marked(grant_id)
                        || member
                            .roles
                            .get(&role_id)
                            .into_iter()
                            .flatten()
                            .all(|assignment| marked(*assignment))
                }
                _ => marked(grant_id),
            })
    }

    /// Shared permission losses relevant to one account and one channel. The
    /// Everyone layer and per-target overrides are kept once; no per-member loss
    /// rows, account invalidation or channel scan is needed on an ordinary event.
    pub fn permission_losses_for(
        &self,
        account: AccountId,
        channel: RoomChannelId,
    ) -> BTreeSet<RoomOperationId> {
        if self.owner == Some(account) || !self.incarnations.contains_key(&account) {
            return BTreeSet::new();
        }
        let mut losses: BTreeSet<_> = self
            .view
            .everyone_losses
            .iter()
            .filter(|loss| {
                loss.bits.intersection(super::rules::CHANNEL_JUDGED) != RoomPermissions::NONE
            })
            .map(|loss| loss.revocation_id)
            .collect();
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        let mut targets = BTreeSet::from([Target::Everyone]);
        for membership in self.account_incarnations(account) {
            targets.extend(
                self.incarnation_grants(account, membership)
                    .filter_map(|grant| grant.role_id)
                    .map(|role_id| Target::Role { role_id }),
            );
        }
        for target in targets {
            if let Some(layer) = self.view.channel_permission_override(channel, target) {
                losses.extend(
                    layer
                        .losses
                        .iter()
                        .filter(|loss| {
                            loss.dropped_allow.union(loss.added_deny) != RoomPermissions::NONE
                        })
                        .map(|loss| loss.revocation_id),
                );
            }
        }
        losses
    }

    /// Direct coverage query for a deferred chain snapshot; no incarnation
    /// list or channel directory is copied.
    pub fn permission_loss_covers(
        &self,
        loss: RoomOperationId,
        account: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        if self.owner == Some(account)
            || !self
                .incarnations
                .get(&account)
                .is_some_and(|ids| ids.contains(&membership))
        {
            return false;
        }
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        match self.permission_losses.get(&loss).map(|(_, target)| target) {
            Some(Target::Everyone) => true,
            Some(Target::Role { role_id }) => self
                .incarnation_grants(account, membership)
                .any(|grant| grant.role_id == Some(*role_id)),
            _ => false,
        }
    }

    fn shared_loss_incarnations(
        &self,
        loss: RoomOperationId,
        account: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        if self.owner == Some(account) {
            return BTreeSet::new();
        }
        let Some(incarnations) = self.incarnations.get(&account) else {
            return BTreeSet::new();
        };
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        match self.permission_losses.get(&loss).map(|(_, target)| target) {
            Some(Target::Everyone) => incarnations.clone(),
            Some(Target::Role { role_id }) => incarnations
                .iter()
                .copied()
                .filter(|membership| {
                    self.incarnation_grants(account, *membership)
                        .any(|grant| grant.role_id == Some(*role_id))
                })
                .collect(),
            _ => BTreeSet::new(),
        }
    }

    /// The incarnations an access revocation takes from `account`: the
    /// grant's own incarnation for a member grant, else the account's current
    /// one while it holds a role grant or the grant was to everyone.
    fn access_loss_incarnations(
        &self,
        loss: RoomOperationId,
        account: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        let Some((_, grantee)) = self.access_revocations.get(&loss) else {
            return BTreeSet::new();
        };
        if self.owner == Some(account) {
            return BTreeSet::new();
        }
        let Some(member) = self.members.get(&account) else {
            return BTreeSet::new();
        };
        match grantee {
            RoomChannelAccessGrantee::Member {
                account_id,
                membership_operation_id,
            } if *account_id == account => BTreeSet::from([*membership_operation_id]),
            RoomChannelAccessGrantee::Role { role_id } if member.roles.contains_key(role_id) => {
                BTreeSet::from([member.membership])
            }
            RoomChannelAccessGrantee::Everyone => BTreeSet::from([member.membership]),
            _ => BTreeSet::new(),
        }
    }

    /// The incarnations a shared role reduction or deletion takes from
    /// `account`: each of its grants whose loss list holds it.
    fn role_loss_incarnations(
        &self,
        loss: RoomOperationId,
        account: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        if !self.role_losses.contains_key(&loss) {
            return BTreeSet::new();
        }
        self.view
            .grants
            .get(&account)
            .into_iter()
            .flatten()
            .filter(|grant| grant.losses.iter().any(|taken| taken.revocation_id == loss))
            .map(|grant| grant.membership_operation_id)
            .collect()
    }

    /// Every shared role loss taking one of `account`'s incarnations, to the
    /// incarnations it takes: one walk of the account's own grants, where a
    /// walk of every role loss would scan that grant list once per loss.
    fn role_loss_takes_of(
        &self,
        account: AccountId,
    ) -> BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> {
        let mut takes: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = BTreeMap::new();
        for grant in self.view.grants.get(&account).into_iter().flatten() {
            for loss in &grant.losses {
                if self.role_losses.contains_key(&loss.revocation_id) {
                    takes
                        .entry(loss.revocation_id)
                        .or_default()
                        .insert(grant.membership_operation_id);
                }
            }
        }
        takes
    }

    /// Every account an access revocation reaches now.
    fn access_loss_subjects(&self, loss: RoomOperationId) -> BTreeSet<AccountId> {
        let Some((_, grantee)) = self.access_revocations.get(&loss) else {
            return BTreeSet::new();
        };
        match grantee {
            RoomChannelAccessGrantee::Member { account_id, .. } => self
                .members
                .contains_key(account_id)
                .then_some(*account_id)
                .into_iter()
                .collect(),
            RoomChannelAccessGrantee::Role { role_id } => self
                .members
                .iter()
                .filter(|(account, member)| {
                    self.owner != Some(**account) && member.roles.contains_key(role_id)
                })
                .map(|(account, _)| *account)
                .collect(),
            RoomChannelAccessGrantee::Everyone => self
                .members
                .iter()
                .filter(|(account, _)| self.owner != Some(**account))
                .map(|(account, _)| *account)
                .collect(),
        }
    }

    /// Every account a shared role loss takes something from now.
    fn role_loss_subjects(&self, loss: RoomOperationId) -> BTreeSet<AccountId> {
        if !self.role_losses.contains_key(&loss) {
            return BTreeSet::new();
        }
        self.view
            .grants
            .iter()
            .filter(|(_, grants)| {
                grants
                    .iter()
                    .any(|grant| grant.losses.iter().any(|taken| taken.revocation_id == loss))
            })
            .map(|(account, _)| *account)
            .collect()
    }

    /// Whether an access revocation after the announcement takes an
    /// incarnation inside it, lazily: a bundle's exposed query stops at the
    /// first hit instead of expanding every member.
    pub(super) fn access_loss_exposes(
        &self,
        line: RoomChannelId,
        before: impl Fn(RoomOperationId) -> bool,
    ) -> bool {
        self.access_revocations
            .iter()
            .any(|(loss, (channel, grantee))| {
                *channel == line
                    && !before(*loss)
                    && match grantee {
                        RoomChannelAccessGrantee::Member {
                            account_id,
                            membership_operation_id,
                        } => {
                            self.owner != Some(*account_id)
                                && self.members.contains_key(account_id)
                                && before(*membership_operation_id)
                        }
                        RoomChannelAccessGrantee::Role { role_id } => {
                            self.members.iter().any(|(account, member)| {
                                self.owner != Some(*account)
                                    && member.roles.contains_key(role_id)
                                    && before(member.membership)
                            })
                        }
                        RoomChannelAccessGrantee::Everyone => {
                            self.members.iter().any(|(account, member)| {
                                self.owner != Some(*account) && before(member.membership)
                            })
                        }
                    }
            })
    }

    /// Whether a shared role loss after the announcement takes an incarnation
    /// inside it, lazily over the accounts' grants.
    pub(super) fn role_loss_exposes(&self, before: impl Fn(RoomOperationId) -> bool) -> bool {
        self.view.grants.iter().any(|(_, grants)| {
            grants.iter().any(|grant| {
                before(grant.membership_operation_id)
                    && grant.losses.iter().any(|loss| {
                        self.role_losses.contains_key(&loss.revocation_id)
                            && !before(loss.revocation_id)
                    })
            })
        })
    }

    /// Every account the effective loss `revocation_id` takes something
    /// from.
    #[must_use]
    pub fn loss_subjects(&self, revocation_id: RoomOperationId) -> BTreeSet<AccountId> {
        let mut subjects: BTreeSet<_> = self
            .takes
            .get(&revocation_id)
            .into_iter()
            .flat_map(|takes| takes.accounts.iter())
            .filter(|(_, taken)| !taken.is_empty())
            .map(|(account_id, _)| *account_id)
            .collect();
        // Explicit loss expansion is used when an authored loss updates lane
        // anchors; ordinary message judging reads its cached shared layer.
        subjects.extend(self.incarnations.keys().copied().filter(|account| {
            !self
                .shared_loss_incarnations(revocation_id, *account)
                .is_empty()
        }));
        subjects.extend(self.access_loss_subjects(revocation_id));
        subjects.extend(self.role_loss_subjects(revocation_id));
        subjects
    }

    /// The incarnations of `subject_account_id` whose standing the loss
    /// `revocation_id` takes; empty when it takes nothing of it.
    #[must_use]
    pub fn loss_incarnations(
        &self,
        revocation_id: RoomOperationId,
        subject_account_id: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        let mut incarnations: BTreeSet<_> = self
            .takes
            .get(&revocation_id)
            .and_then(|takes| takes.accounts.get(&subject_account_id))
            .map(|taken| taken.keys().copied().collect())
            .unwrap_or_default();
        incarnations.extend(self.shared_loss_incarnations(revocation_id, subject_account_id));
        incarnations.extend(self.access_loss_incarnations(revocation_id, subject_account_id));
        incarnations.extend(self.role_loss_incarnations(revocation_id, subject_account_id));
        incarnations
    }

    /// Every effective loss that takes something of `account_id`'s standing
    /// in `channel_id`, ascending by id: an access revocation in that
    /// channel, or a loss bound to no one channel -- a denial, a role or
    /// Admin removal, a device loss, an ownership transfer.
    pub fn channel_losses_of(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> impl Iterator<Item = RoomOperationId> + '_ {
        let mut losses = self.permission_losses_for(account_id, channel_id);
        losses.extend(
            self.takes
                .iter()
                .filter(|(_, takes)| {
                    takes.channel.is_none_or(|channel| channel == channel_id)
                        && takes
                            .accounts
                            .get(&account_id)
                            .is_some_and(|taken| !taken.is_empty())
                })
                .map(|(loss_id, _)| *loss_id),
        );
        losses.extend(
            self.access_revocations
                .iter()
                .filter_map(|(loss, (channel, _))| {
                    (*channel == channel_id
                        && !self.access_loss_incarnations(*loss, account_id).is_empty())
                    .then_some(*loss)
                }),
        );
        losses.extend(self.role_loss_takes_of(account_id).into_keys());
        losses.into_iter()
    }

    /// The account's current permission mask: every assignable bit for the
    /// owner and an Admin, else the default mask with its roles' masks.
    #[must_use]
    pub fn permission_of(&self, account_id: AccountId) -> Option<RoomPermissions> {
        self.genesis.as_ref()?;
        let member = self.members.get(&account_id)?;
        Some(if self.owner == Some(account_id) || member.admin {
            RoomPermissions::ALL_ASSIGNABLE
        } else {
            self.view.default_mask.union(member.permissions)
        })
    }

    /// Whether the account may mirror the Space on its devices: the owner, or a
    /// current member whose mask holds MANAGE_SPACE or MIRROR_SPACE (an Admin
    /// holds both). Space-level: no channel override reaches it. One member
    /// lookup, so a reader may ask it of every account it is about to trust.
    #[must_use]
    pub fn may_mirror(&self, account_id: AccountId) -> bool {
        self.permission_of(account_id)
            .is_some_and(RoomPermissions::grants_mirror)
    }

    /// Current per-channel powers. Access remains an independent decision.
    pub fn channel_permissions(
        &self,
        account: AccountId,
        channel: RoomChannelId,
    ) -> Option<RoomPermissions> {
        self.channel_type(channel)?;
        let mut mask = self.permission_of(account)?;
        if self.owner().is_some_and(|(owner, _)| owner == account) || self.is_admin(account) {
            return Some(mask);
        }
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        if let Some(layer) = self
            .view
            .channel_permission_override(channel, Target::Everyone)
        {
            mask = mask.difference(layer.deny).union(layer.allow);
        }
        let (mut allow, mut deny) = (RoomPermissions::NONE, RoomPermissions::NONE);
        for role_id in self.member_roles(account) {
            if let Some(layer) = self
                .view
                .channel_permission_override(channel, Target::Role { role_id })
            {
                allow = allow.union(layer.allow);
                deny = deny.union(layer.deny);
            }
        }
        Some(mask.difference(deny).union(allow))
    }

    /// Exact current overrides for channel readers; the role-deleted target
    /// has already been removed by the shared channel part.
    pub fn permission_overrides(
        &self,
        channel: RoomChannelId,
    ) -> impl Iterator<
        Item = (
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
            RoomPermissions,
            RoomPermissions,
        ),
    > + '_ {
        self.view
            .channel_overrides
            .get(&channel)
            .into_iter()
            .flat_map(|overrides| overrides.iter())
            .filter(|(_, layer)| layer.active)
            .map(|(target, layer)| (*target, layer.allow, layer.deny))
    }

    pub fn stream_standing(&self, account: AccountId, channel: RoomChannelId) -> bool {
        self.voice_standing(account, channel) == Some(ScopedVoiceStanding::Speak)
            && self
                .channel_permissions(account, channel)
                .is_some_and(|mask| mask.contains(RoomPermissions::STREAM))
    }

    /// Whether the account is a current member with a standing Admin
    /// appointment of its current incarnation.
    #[must_use]
    pub fn is_admin(&self, account_id: AccountId) -> bool {
        self.members
            .get(&account_id)
            .is_some_and(|member| member.admin)
    }

    /// Hostile audit GV-1 (purge preview): whether a prune `pruner` signed now -- at this
    /// state's frontier, having seen every record -- would spare `author`'s content. It is the
    /// rule the evaluator applies to an effective prune (`Ctx::prune_spared`) for a record that
    /// has seen everything: nobody for the owner's prune; otherwise the owner it faces (the
    /// owner now; a record that saw every handover races none) and every Admin now (no
    /// appointment races it), never `pruner` itself.
    #[must_use]
    pub fn prune_spares(&self, pruner: AccountId, author: AccountId) -> bool {
        self.owner != Some(pruner)
            && author != pruner
            && (self.owner == Some(author) || self.is_admin(author))
    }

    /// Every standing role the account holds through its current
    /// incarnation.
    #[must_use]
    pub fn member_roles(&self, account_id: AccountId) -> BTreeSet<RoomOperationId> {
        self.members
            .get(&account_id)
            .map(|member| member.roles.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Constant-time keyed read; Roles queries never enumerate the member roster.
    #[must_use]
    pub fn role_member_count(&self, role_id: RoomOperationId) -> usize {
        self.role_member_counts.get(&role_id).copied().unwrap_or(0)
    }

    fn replace_member(&mut self, account: AccountId, member: Option<Member>) {
        let before = self.members.get(&account);
        let old_roles: BTreeSet<_> = before
            .into_iter()
            .flat_map(|m| m.roles.keys().copied())
            .collect();
        let new_roles: BTreeSet<_> = member
            .iter()
            .flat_map(|m| m.roles.keys().copied())
            .collect();
        for role in old_roles.difference(&new_roles) {
            let count = self.role_member_count(*role) - 1;
            self.role_member_counts
                .set(*role, (count != 0).then_some(count));
        }
        for role in new_roles.difference(&old_roles) {
            self.role_member_counts
                .insert(*role, self.role_member_count(*role) + 1);
        }
        self.members.set(account, member);
    }

    /// One standing role: its current name and mask. `None` for an id no
    /// effective definition founded, and for a deleted role.
    #[must_use]
    pub fn role(&self, role_id: RoomOperationId) -> Option<ScopedSpaceRole> {
        self.roles.get(&role_id).cloned()
    }

    /// Every standing role, ascending by id.
    pub fn roles(&self) -> impl Iterator<Item = ScopedSpaceRole> + '_ {
        self.roles.values().cloned()
    }

    /// Every standing assignment of `role_id` to the account's current
    /// incarnation: what an unassignment of it names.
    #[must_use]
    pub fn role_assignments(
        &self,
        account_id: AccountId,
        role_id: RoomOperationId,
    ) -> BTreeSet<RoomOperationId> {
        self.members
            .get(&account_id)
            .and_then(|member| member.roles.get(&role_id))
            .cloned()
            .unwrap_or_default()
    }

    /// Every standing Admin appointment of the account's current
    /// incarnation: what a removal of its Admin standing names.
    #[must_use]
    pub fn admin_appointments(&self, account_id: AccountId) -> BTreeSet<RoomOperationId> {
        self.members
            .get(&account_id)
            .map(|member| member.appointments.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn invite(&self, invite_operation_id: RoomOperationId) -> Option<&ScopedSpaceInvite> {
        self.invites.get(&invite_operation_id)
    }

    /// The invites the account may join through as of `now_ms`, ascending
    /// by id: effective, neither accepted nor cancelled, unexpired, and none
    /// predating a denial of it its read had not seen.
    pub fn open_invites_to(
        &self,
        account_id: AccountId,
        now_ms: u64,
    ) -> impl Iterator<Item = (RoomOperationId, &ScopedSpaceInvite)> + '_ {
        self.open_invites
            .get(&account_id)
            .into_iter()
            .flatten()
            .filter_map(move |invite_id| {
                let invite = self.invites.get(invite_id)?;
                (now_ms < invite.expires_at_ms).then_some((*invite_id, invite))
            })
    }

    /// The open invites `issuer` issued, expired or not: effective, neither
    /// accepted nor cancelled, and ones a join through would stand by. What
    /// the issuer's own devices cancel once expired; a walk of the open
    /// invites alone, never of the members.
    pub fn open_invites_by(
        &self,
        issuer: AccountId,
    ) -> impl Iterator<Item = (RoomOperationId, &ScopedSpaceInvite)> + '_ {
        self.open_invites
            .values()
            .flatten()
            .filter_map(move |invite_id| {
                let invite = self.invites.get(invite_id)?;
                (invite.issuer_account_id == issuer).then_some((*invite_id, invite))
            })
    }

    #[must_use]
    pub fn channel(&self, channel_id: RoomChannelId) -> Option<&ScopedSpaceChannel> {
        self.channels.get(&channel_id)
    }

    /// Every channel with an effective creation, ascending by id.
    pub fn channels(&self) -> impl Iterator<Item = (RoomChannelId, &ScopedSpaceChannel)> + '_ {
        self.channels
            .iter()
            .map(|(channel_id, channel)| (*channel_id, channel))
    }

    /// Ascending channel point range, excluding an already inspected id.
    /// Used by bounded local work continuations, never as an authority cache.
    pub fn channels_after(
        &self,
        after: Option<RoomChannelId>,
    ) -> impl Iterator<Item = (RoomChannelId, &ScopedSpaceChannel)> + '_ {
        self.channels
            .range_after(after)
            .map(|(id, channel)| (*id, channel))
    }

    #[must_use]
    pub fn channel_type(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channels
            .get(&channel_id)
            .map(|channel| channel.channel_type)
    }

    /// The channel's current app pin (plan slice S1): the latest effective
    /// `CHANNEL_APP_SET` and the record that wrote it.
    #[must_use]
    pub fn channel_app(
        &self,
        channel_id: RoomChannelId,
    ) -> Option<(RoomOperationId, &RoomChannelAppSetAction)> {
        self.channel_apps
            .get(&channel_id)
            .map(|(operation_id, app)| (*operation_id, app))
    }

    /// Whether an effective `CHANNEL_ARCHIVED` deleted the channel.
    #[must_use]
    pub fn is_channel_archived(&self, channel_id: RoomChannelId) -> bool {
        self.channels
            .get(&channel_id)
            .is_some_and(|channel| channel.archived.is_some())
    }

    /// How the account may take part in the voice channel now: `Speak` with
    /// read-write access, `join_voice` and `speak`, `Listen` with access and
    /// `join_voice` alone; `None` for a text, unknown or deleted channel, a
    /// deleted Space, and an account without access or `join_voice`. An app
    /// room's live session reuses this rule (plan slice S1): `VOICE || APP`.
    #[must_use]
    pub fn voice_standing(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<ScopedVoiceStanding> {
        if !matches!(
            self.channel_type(channel_id)?,
            RoomChannelType::VOICE | RoomChannelType::APP
        ) || self.is_archived()
            || self.is_channel_archived(channel_id)
        {
            return None;
        }
        let access = self.channel_access(account_id, channel_id)?;
        let permissions = self.permission_of(account_id)?;
        if !permissions.contains(RoomPermissions::JOIN_VOICE) {
            return None;
        }
        let speaks = access == RoomChannelAccessMode::READ_WRITE
            && permissions.contains(RoomPermissions::SPEAK);
        Some(if speaks {
            ScopedVoiceStanding::Speak
        } else {
            ScopedVoiceStanding::Listen
        })
    }

    /// #214: the text channel that is `channel_id`'s own chat for `reader`,
    /// if any: the channel's declared chat, only while the declaring channel
    /// is a live voice or app channel and the named channel is a live text
    /// channel of this Space that `reader` reads. `None` when the channel is
    /// neither, names none (an app channel's chat is off), or names a channel
    /// that is unknown, archived, text-less or unreadable to `reader`.
    #[must_use]
    pub fn channel_chat(
        &self,
        reader: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<RoomChannelId> {
        if self.is_archived() {
            return None;
        }
        let owner = self.channel(channel_id)?;
        if !matches!(
            owner.channel_type,
            RoomChannelType::VOICE | RoomChannelType::APP
        ) || owner.archived.is_some()
        {
            return None;
        }
        let chat = owner.chat?;
        let text = self.channel(chat)?;
        if text.channel_type != RoomChannelType::TEXT || text.archived.is_some() {
            return None;
        }
        self.channel_access(reader, chat)?;
        Some(chat)
    }

    /// Whether the account's typing signals in the text channel count now:
    /// neither it nor its Space is deleted, and the account reads and
    /// writes it.
    #[must_use]
    pub fn typing_standing(&self, account_id: AccountId, channel_id: RoomChannelId) -> bool {
        if self.channel_type(channel_id) != Some(RoomChannelType::TEXT)
            || self.is_archived()
            || self.is_channel_archived(channel_id)
        {
            return false;
        }
        self.channel_access(account_id, channel_id) == Some(RoomChannelAccessMode::READ_WRITE)
    }

    /// Whether the account's frames in a Yapp's live session of the text
    /// channel count now: it has [`Self::typing_standing`] there and may send
    /// messages in it. A reader without it may still listen.
    #[must_use]
    pub fn app_live_standing(&self, account_id: AccountId, channel_id: RoomChannelId) -> bool {
        self.typing_standing(account_id, channel_id)
            && self
                .channel_permissions(account_id, channel_id)
                .is_some_and(|mask| mask.contains(RoomPermissions::SEND_MESSAGE))
    }

    /// The incarnation the account writes under in the channel now: its
    /// current one, while any source gives it access there.
    #[must_use]
    pub fn channel_lane_basis(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.channel_access(account_id, channel_id)?;
        self.membership(account_id)
    }

    /// Every live access grant of the channel -- effective, no valid
    /// revocation naming it -- with its grantee and mode.
    #[must_use]
    pub fn live_access_grants(
        &self,
        channel_id: RoomChannelId,
    ) -> BTreeMap<RoomOperationId, (RoomChannelAccessGrantee, RoomChannelAccessMode)> {
        self.live_grants
            .get(&channel_id)
            .into_iter()
            .flatten()
            .map(|(grant_id, grant)| (*grant_id, (grant.grantee, grant.mode)))
            .collect()
    }

    /// The live grants of the channel reaching `member`, the current member
    /// `account_id`.
    fn reaching<'a>(
        &'a self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        member: &'a Member,
    ) -> impl Iterator<Item = (RoomOperationId, &'a LiveGrant)> + 'a {
        self.live_grants
            .get(&channel_id)
            .into_iter()
            .flatten()
            .filter(move |(_, grant)| match grant.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id: grantee,
                    membership_operation_id,
                } => grantee == account_id && membership_operation_id == member.membership,
                RoomChannelAccessGrantee::Role { role_id } => member.roles.contains_key(&role_id),
                RoomChannelAccessGrantee::Everyone => true,
            })
            .map(|(grant_id, grant)| (*grant_id, grant))
    }

    /// How the account may use the channel now: `READ_WRITE` for the owner
    /// and an Admin, else the strongest mode of the live grants reaching its
    /// current incarnation. `None` for a non-member, an unknown channel and
    /// a member none reaches.
    #[must_use]
    pub fn channel_access(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<RoomChannelAccessMode> {
        if !self.channels.contains_key(&channel_id) {
            return None;
        }
        let member = self.members.get(&account_id)?;
        if self.owner == Some(account_id) || member.admin {
            return Some(RoomChannelAccessMode::READ_WRITE);
        }
        self.reaching(channel_id, account_id, member)
            .map(|(_, grant)| grant.mode)
            .max_by_key(|mode| level_of(*mode))
    }

    /// How much of the channel's history the account reads now: all of it
    /// for the owner and an Admin; else the most any live grant reaching it
    /// gives -- a grant to everyone no more than the member's join gives
    /// too. `None` exactly when [`Self::channel_access`] is.
    #[must_use]
    pub fn channel_history(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<ScopedChannelHistory> {
        if !self.channels.contains_key(&channel_id) {
            return None;
        }
        let member = self.members.get(&account_id)?;
        if self.owner == Some(account_id) || member.admin {
            return Some(ScopedChannelHistory::AllRetained);
        }
        let mut earliest: Option<ScopedHistoryAnchor> = None;
        for (grant_id, grant) in self.reaching(channel_id, account_id, member) {
            let granted = (grant.history == RoomHistoryEntitlement::FROM_GRANT).then_some(
                ScopedHistoryAnchor {
                    created_at_ms: grant.created_at_ms,
                    operation_id: grant_id,
                },
            );
            let anchor = if grant.grantee == RoomChannelAccessGrantee::Everyone {
                let from_join = self.join_history(member.membership)
                    == Some(RoomHistoryEntitlement::FROM_GRANT);
                let joined = from_join.then(|| self.history_anchor(member.membership));
                joined.max(granted)
            } else {
                granted
            };
            let Some(anchor) = anchor else {
                return Some(ScopedChannelHistory::AllRetained);
            };
            earliest = Some(earliest.map_or(anchor, |current| current.min(anchor)));
        }
        earliest.map(ScopedChannelHistory::FromAnchor)
    }

    /// `operation_id`'s anchor: its signed creation time, or the latest
    /// time there is for a record not stored here, failing closed.
    fn history_anchor(&self, operation_id: RoomOperationId) -> ScopedHistoryAnchor {
        ScopedHistoryAnchor {
            created_at_ms: self.created.get(&operation_id).copied().unwrap_or(u64::MAX),
            operation_id,
        }
    }

    fn audience_grants(
        &self,
        channel: RoomChannelId,
    ) -> Vec<(
        RoomChannelAccessGrantee,
        RoomHistoryEntitlement,
        RoomOperationId,
    )> {
        let grants = self.live_grants.get(&channel);
        let open = grants.is_some_and(|grants| {
            grants.values().any(|g| {
                g.grantee == RoomChannelAccessGrantee::Everyone
                    && g.history == RoomHistoryEntitlement::ALL_RETAINED
            })
        });
        grants.into_iter().flatten().filter(|(_, grant)| !matches!(grant.grantee,
            RoomChannelAccessGrantee::Member { membership_operation_id, .. }
                if open && self.join_history(membership_operation_id) == Some(RoomHistoryEntitlement::ALL_RETAINED)))
            .map(|(id, grant)| (grant.grantee, grant.history, *id)).collect()
    }

    /// Only the public Space line shares roots. Private predicates never enter it.
    pub fn channel_audience(&self, channel: RoomChannelId) -> Option<[u8; 32]> {
        (channel == self.space_line() || self.channel_line(channel) == Some(self.space_line()))
            .then(|| hub_core::audience_key::space_audience_id(self.room_id).ok())
            .flatten()
    }

    /// Every current member with access to the channel now.
    #[must_use]
    pub fn channel_readers(&self, channel_id: RoomChannelId) -> BTreeSet<AccountId> {
        #[cfg(any(test, feature = "fold-oracle"))]
        CHANNEL_READER_CALLS.with(|calls| calls.set(calls.get() + 1));
        self.members
            .keys()
            .copied()
            .filter(|account_id| self.channel_access(*account_id, channel_id).is_some())
            .collect()
    }

    #[cfg(any(test, feature = "fold-oracle"))]
    pub fn take_channel_reader_calls_for_test() -> usize {
        CHANNEL_READER_CALLS.with(|calls| calls.replace(0))
    }

    /// Whether the channel exists and no live grant to everyone stands in
    /// it.
    #[must_use]
    pub fn is_private(&self, channel_id: RoomChannelId) -> bool {
        let open = self
            .live_grants
            .get(&channel_id)
            .into_iter()
            .flatten()
            .any(|(_, grant)| grant.grantee == RoomChannelAccessGrantee::Everyone);
        self.channels.contains_key(&channel_id) && !open
    }

    /// One effective epoch by its id: of its effective announcements, the
    /// smallest by id (the fold's canonical order).
    fn epoch(&self, epoch_id: &ChannelKeyEpochId) -> Option<&ScopedChannelKeyEpoch> {
        self.epochs
            .get(epoch_id)?
            .first_key_value()
            .map(|(_, epoch)| epoch)
    }

    /// A policy split permanently retires a root's distribution to new readers.
    /// Historical bindings are retained: a channel moving away cannot erase its reach.
    pub fn audience_active(&self, root: [u8; 32], audience: [u8; 32]) -> bool {
        !self.audience_successors.contains_key(&root)
            && self.audience_channels.get(&root).is_some_and(|channels| {
                channels.iter().all(|(channel, stamps)| {
                    self.channel_audience(*channel) == Some(audience)
                        && (*channel == self.space_line()
                            || stamps
                                .values()
                                .all(|stamp| *stamp == self.channel_policy_stamp(*channel)))
                })
            })
    }

    /// Archived channels are not granted to new readers. Keep the existing epoch
    /// without a new rotation trigger and deliver only derived keys for live channels.
    pub fn audience_grantable(&self, root: [u8; 32], audience: [u8; 32]) -> bool {
        self.audience_active(root, audience)
            && self.audience_channels.get(&root).is_some_and(|channels| {
                channels.keys().all(|channel| {
                    *channel == self.space_line() || !self.is_channel_archived(*channel)
                })
            })
    }

    pub fn channel_policy_stamp(&self, channel: RoomChannelId) -> [u8; 32] {
        hub_core::audience_key::audience_policy_stamp(
            self.room_id,
            channel,
            self.audience_grants(channel)
                .into_iter()
                .map(|grant| grant.2),
        )
    }

    pub fn audience_binding(
        &self,
        epoch: ChannelKeyEpochId,
    ) -> Option<hub_core::audience_key::AudienceChannelBinding> {
        self.epoch(&epoch)?.audience
    }

    /// The channel's current epoch: of its effective announcements, the
    /// highest number, then the smallest operation id, exactly the first one
    /// canonical order admits in the fold.
    #[must_use]
    pub fn channel_key_epoch(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelKeyEpoch> {
        let epochs = self.channel_epochs.get(&channel_id)?;
        let (number, _) = *epochs.last_key_value()?.0;
        let (_, epoch_id) = epochs.iter().find(|((epoch, _), _)| *epoch == number)?;
        self.epoch(epoch_id)
    }

    /// One effective epoch that may key `channel_id`, by its id, current or
    /// not: of the channel's own line, or of the Space's, which keyed it
    /// whenever it was everyone's -- what opens its history.
    #[must_use]
    pub fn channel_key_epoch_by_id(
        &self,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<&ScopedChannelKeyEpoch> {
        self.epoch(&epoch_id).filter(|epoch| {
            let line = epoch.epoch_id_body.channel_id;
            line == channel_id || line == self.space_line()
        })
    }

    /// Whether `epoch_id` is an effective epoch of the Space's line.
    #[must_use]
    pub fn is_space_line_epoch(&self, epoch_id: ChannelKeyEpochId) -> bool {
        self.epoch(&epoch_id)
            .is_some_and(|epoch| epoch.epoch_id_body.channel_id == self.space_line())
    }

    /// The reserved id of the Space's key line (P-KEY-BUNDLE section 1),
    /// which keys every everyone-readable channel; its epochs are announced
    /// in the Space scope.
    #[must_use]
    pub fn space_line(&self) -> RoomChannelId {
        derive_space_key_line_id(self.room_id)
    }

    /// The key line keying `channel_id` now (P-KEY-BUNDLE section 1): the
    /// Space's for a channel everyone reads, the channel's own for a private
    /// or role-gated one; `None` for a channel with no effective creation.
    #[must_use]
    pub fn channel_line(&self, channel_id: RoomChannelId) -> Option<RoomChannelId> {
        if !self.channels.contains_key(&channel_id) {
            return None;
        }
        Some(if self.is_private(channel_id) {
            channel_id
        } else {
            self.space_line()
        })
    }

    /// The current epoch of the line keying `channel_id` now
    /// ([`Self::channel_line`]).
    #[must_use]
    pub fn line_key_epoch(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelKeyEpoch> {
        self.channel_key_epoch(self.channel_line(channel_id)?)
    }

    /// Whether an epoch of `line` keys content of `channel_id` whose
    /// channel was on `at_line` at its anchor: the channel's own line
    /// always, the Space's when the channel was on it.
    fn line_keys(
        &self,
        line: RoomChannelId,
        channel_id: RoomChannelId,
        at_line: RoomChannelId,
    ) -> bool {
        line == channel_id || (line == self.space_line() && at_line == line)
    }

    /// How `epoch_id` stands for content of `channel_id` binding it, the
    /// channel having been on `at_line` at the content's anchor
    /// ([`GovernanceEvaluator::channel_line_at`]): `Admit` for an
    /// effective epoch of the channel's own line, or of the Space's when the
    /// channel was on it there, so history written while a channel was
    /// everyone's stays readable once it is not; `Reject(ChannelKeyEpochMismatch)`
    /// for another line's, `NoEffect(IneffectiveReference)` when only an
    /// announcement without effect announced it, `Pending` while none did.
    #[must_use]
    pub fn channel_key_epoch_verdict(
        &self,
        channel_id: RoomChannelId,
        at_line: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> ScopedAuthorization {
        let mismatch = ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch);
        if let Some(epoch) = self.epoch(&epoch_id) {
            return if self.line_keys(epoch.epoch_id_body.channel_id, channel_id, at_line) {
                ScopedAuthorization::Admit
            } else {
                mismatch
            };
        }
        let ineffective = self
            .ineffective_epochs
            .get(&epoch_id)
            .and_then(|announcements| announcements.values().next());
        match ineffective {
            Some(line) if !self.line_keys(*line, channel_id, at_line) => mismatch,
            Some(_) => ScopedAuthorization::NoEffect(ScopedRejectReason::IneffectiveReference),
            None => ScopedAuthorization::Pending {
                missing: Vec::new(),
            },
        }
    }

    /// Whether `membership` founds an incarnation of `account_id`, ended or
    /// not, with effect or without: what a writer lane of the account names.
    #[must_use]
    pub fn founds_incarnation(&self, membership: RoomOperationId, account_id: AccountId) -> bool {
        self.founders.get(&membership) == Some(&account_id)
    }

    /// Every effective epoch of `channel_id`, current or not, ascending by
    /// id.
    pub fn channel_key_epochs(
        &self,
        channel_id: RoomChannelId,
    ) -> impl Iterator<Item = &ScopedChannelKeyEpoch> + '_ {
        let epoch_ids: BTreeSet<ChannelKeyEpochId> = self
            .channel_epochs
            .get(&channel_id)
            .into_iter()
            .flat_map(|epochs| epochs.values().copied())
            .collect();
        epoch_ids
            .into_iter()
            .filter_map(move |epoch_id| self.epoch(&epoch_id))
            .filter(move |epoch| epoch.epoch_id_body.channel_id == channel_id)
    }

    /// ADR 0061: the category whose overrides apply in `channel_id`, while
    /// the channel is synced with one; `None` when it keeps its own or sits
    /// in no category.
    #[must_use]
    pub fn channel_permission_source(&self, channel_id: RoomChannelId) -> Option<RoomCategoryId> {
        self.permission_sources.get(&channel_id).copied()
    }

    /// ADR 0061: what the channel's latest sync record names: `Some(None)`
    /// keeping its own overrides, `Some(Some(category))` following that
    /// category (applied only once it was created), `None` without one.
    #[must_use]
    pub fn channel_permission_sync(
        &self,
        channel_id: RoomChannelId,
    ) -> Option<Option<RoomCategoryId>> {
        self.permission_syncs.get(&channel_id).copied()
    }

    /// What `role_id` carries beyond its mask now (hostile audit of land/c2,
    /// onboarding): the allows of every current channel and category override
    /// targeting it, joined, and whether a live access grant names it. Reads
    /// every channel and category once: for authoring an onboarding or an
    /// acceptance, never for a judgment.
    #[must_use]
    pub fn role_channel_extras(&self, role_id: RoomOperationId) -> (RoomPermissions, bool) {
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        let target = Target::Role { role_id };
        let channels: Vec<RoomChannelId> = self.channels().map(|(id, _)| id).collect();
        let categories: Vec<RoomCategoryId> = self.categories().map(|(id, _)| id).collect();
        let own = channels
            .iter()
            .flat_map(|channel| self.own_permission_overrides(*channel).collect::<Vec<_>>());
        let inherited = categories.iter().flat_map(|category| {
            self.category_permission_overrides(*category)
                .collect::<Vec<_>>()
        });
        let allow = own
            .chain(inherited)
            .filter(|(overridden, _, _)| *overridden == target)
            .fold(RoomPermissions::NONE, |allow, (_, bits, _)| {
                allow.union(bits)
            });
        let access = channels.iter().any(|channel| {
            self.live_access_grants(*channel)
                .values()
                .any(|(grantee, _)| *grantee == RoomChannelAccessGrantee::Role { role_id })
        });
        (allow, access)
    }

    /// ADR 0061: a category's current overrides, active targets only.
    pub fn category_permission_overrides(
        &self,
        category_id: RoomCategoryId,
    ) -> impl Iterator<
        Item = (
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
            RoomPermissions,
            RoomPermissions,
        ),
    > + '_ {
        self.category_overrides
            .get(&category_id)
            .into_iter()
            .flat_map(|overrides| overrides.iter())
            .filter(|(_, layer)| layer.active)
            .map(|(target, layer)| (*target, layer.allow, layer.deny))
    }

    /// ADR 0061: a channel's own current overrides, whatever its sync.
    pub fn own_permission_overrides(
        &self,
        channel: RoomChannelId,
    ) -> impl Iterator<
        Item = (
            hub_core::room_permission_controls::RoomPermissionOverrideTarget,
            RoomPermissions,
            RoomPermissions,
        ),
    > + '_ {
        self.own_overrides
            .get(&channel)
            .into_iter()
            .flat_map(|overrides| overrides.iter())
            .filter(|(_, layer)| layer.active)
            .map(|(target, layer)| (*target, layer.allow, layer.deny))
    }

    /// One category's current record, active or archived.
    #[must_use]
    pub fn category(&self, category_id: RoomCategoryId) -> Option<&ScopedSpaceCategory> {
        self.categories.get(&category_id)
    }

    /// Every category, active and archived, ascending by id.
    pub fn categories(&self) -> impl Iterator<Item = (RoomCategoryId, &ScopedSpaceCategory)> {
        self.categories
            .iter()
            .map(|(category_id, category)| (*category_id, category))
    }

    /// A channel's current placement, once one is set.
    #[must_use]
    pub fn channel_placement(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelPlacement> {
        self.placements.get(&channel_id)
    }

    /// The Space's current members-only avatar; `None` for never set and
    /// cleared alike.
    #[must_use]
    pub fn space_avatar(&self) -> Option<&ScopedSpaceAvatarState> {
        self.avatar.as_ref()
    }

    /// 2026-11-29 covers: the Space's current banner; `None` for never set
    /// and cleared alike.
    #[must_use]
    pub fn space_banner(&self) -> Option<&ScopedCoverState> {
        self.banner.as_ref()
    }

    /// 2026-11-29 covers: the channel's current cover, `None` for none or
    /// for a channel that is unknown or deleted.
    #[must_use]
    pub fn channel_cover(&self, channel_id: RoomChannelId) -> Option<&ScopedCoverState> {
        self.channel(channel_id)
            .filter(|channel| channel.archived.is_none())
            .and_then(|channel| channel.cover.as_ref())
    }

    /// 2026-11-29 covers: the live channel whose current cover the record
    /// `operation_id` set, if any -- what a peer's permit request for a
    /// cover names. Linear in the Space's channels, once per request.
    #[must_use]
    pub fn channel_with_cover(&self, operation_id: RoomOperationId) -> Option<RoomChannelId> {
        self.channels().find_map(|(channel_id, channel)| {
            (channel.archived.is_none()
                && channel
                    .cover
                    .as_ref()
                    .is_some_and(|cover| cover.operation_id == operation_id))
            .then_some(channel_id)
        })
    }

    /// The latest authorized relay pin; an empty list explicitly clears it.
    #[must_use]
    pub fn onboarding(
        &self,
    ) -> Option<(
        RoomOperationId,
        &hub_core::room_onboarding::RoomOnboardingSetAction,
    )> {
        self.onboarding
            .as_ref()
            .map(|(operation_id, set)| (*operation_id, set.as_ref()))
    }

    /// Space onboarding: whether `account_id`'s current membership is held
    /// by the onboarding gate at `at_ms` -- by the version in force then and
    /// the incarnation's acceptances -- and is not exempt: the owner, an
    /// Admin and holders of `manage_space` never are.
    #[must_use]
    pub fn onboarding_pending(&self, account_id: AccountId, at_ms: u64) -> bool {
        if self.moderation.onboarding().is_none() {
            return false;
        }
        let Some(membership) = self.membership(account_id) else {
            return false;
        };
        let Some(joined_at_ms) = self.joined_at(membership) else {
            return false;
        };
        if !self
            .moderation
            .onboarding_pending_at(membership, joined_at_ms, at_ms)
        {
            return false;
        }
        !self
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE))
    }

    pub fn infrastructure(&self) -> Option<&RoomSpaceInfrastructureSetAction> {
        self.infrastructure.as_ref().map(|(_, value)| value)
    }

    /// The Space's current join policy, `INVITE_ONLY` until one is set.
    #[must_use]
    pub fn join_policy(&self) -> RoomScopedJoinPolicy {
        self.join_policy
            .map_or(RoomScopedJoinPolicy::INVITE_ONLY, |(_, policy)| policy)
    }

    /// P-KEY-BUNDLE D2: whether `account` is out of an OPEN Space only by its
    /// own leaves: it is no member, at least one denial names it, and every
    /// denial naming it is a voluntary leave. Such an account does not expose
    /// the Space root.
    #[must_use]
    pub fn left_open_space_by_choice(&self, account: AccountId) -> bool {
        if self.join_policy() != RoomScopedJoinPolicy::OPEN || self.membership(account).is_some() {
            return false;
        }
        let mut denials = self.denials_of(account).peekable();
        denials.peek().is_some()
            && denials.all(|(_, denial)| {
                denial.kind == hub_core::room_scoped_control::RoomScopedDenialKind::MEMBER_LEFT
            })
    }

    /// The record that set [`Self::join_policy`], once one did.
    #[must_use]
    pub fn join_policy_operation_id(&self) -> Option<RoomOperationId> {
        self.join_policy.map(|(operation_id, _)| operation_id)
    }

    /// The history a member joining now reads: the current history policy,
    /// `ALL_RETAINED` until one is set.
    #[must_use]
    pub fn history_policy(&self) -> RoomHistoryEntitlement {
        self.history_policy
            .map_or(RoomHistoryEntitlement::ALL_RETAINED, |(_, history)| history)
    }

    /// The record that set [`Self::history_policy`], once one did.
    #[must_use]
    pub fn history_policy_operation_id(&self) -> Option<RoomOperationId> {
        self.history_policy.map(|(operation_id, _)| operation_id)
    }

    /// The history the incarnation `membership_operation_id` founds a reader
    /// of an open channel with: `ALL_RETAINED` for the genesis, and for a
    /// join the policy its invite read. `None` for no effective incarnation.
    #[must_use]
    pub fn join_history(
        &self,
        membership_operation_id: RoomOperationId,
    ) -> Option<RoomHistoryEntitlement> {
        if self.genesis_operation_id() == Some(membership_operation_id) {
            return Some(RoomHistoryEntitlement::ALL_RETAINED);
        }
        self.join_histories.get(&membership_operation_id).copied()
    }

    /// Number of live pins, available without enumerating the pin collection.
    #[must_use]
    pub fn live_pin_count(&self, channel_id: RoomChannelId) -> usize {
        self.pins.get(&channel_id).map_or(0, BTreeMap::len)
    }

    /// Every live pin of the channel, as (pin, pinned message create), ascending by pin.
    pub fn live_pins(
        &self,
        channel_id: RoomChannelId,
    ) -> impl Iterator<Item = (RoomOperationId, RoomOperationId)> + '_ {
        self.pins
            .get(&channel_id)
            .into_iter()
            .flatten()
            .map(|(pin_id, message)| (*pin_id, *message))
    }

    /// The word filter's current settings (test round 1, T34), once a
    /// record set them.
    #[must_use]
    pub fn word_filter_settings(&self) -> Option<&GovernanceWordFilterVersion> {
        self.word_filter_settings.as_ref()
    }

    /// The word filter's current page records, ascending by page: its
    /// entries are theirs, in page order.
    pub fn word_filter_pages(&self) -> impl Iterator<Item = &GovernanceWordFilterVersion> + '_ {
        self.word_filter_pages.values()
    }

    /// Every effective word-filter record, current or not, ascending by
    /// (creation time, id): what the filter was when a message was written.
    #[must_use]
    pub fn word_filter_versions(&self) -> &[GovernanceWordFilterVersion] {
        &self.word_filter_versions
    }

    /// The word filter in force for what was signed no later than
    /// `bound_ms` (R5-D-02): of each part, among its records signed by then,
    /// the current one as of those alone -- of those no other one had seen,
    /// the greatest in the conflict order. Once `bound_ms` passes every
    /// record, it is [`Self::word_filter_settings`] and
    /// [`Self::word_filter_pages`]. Returns the settings, then the pages
    /// ascending.
    #[must_use]
    pub fn word_filter_at(
        &self,
        bound_ms: u64,
    ) -> (
        Option<&GovernanceWordFilterVersion>,
        Vec<&GovernanceWordFilterVersion>,
    ) {
        let mut settings: Option<&GovernanceWordFilterVersion> = None;
        let mut pages: BTreeMap<u8, &GovernanceWordFilterVersion> = BTreeMap::new();
        for version in self.word_filter_versions.iter() {
            if version.created_at_ms > bound_ms {
                break;
            }
            if version.seen_at_ms.is_some_and(|seen| seen <= bound_ms) {
                continue;
            }
            let slot = match &version.part {
                GovernanceWordFilterPart::Settings(_) => &mut settings,
                GovernanceWordFilterPart::Page { page, .. } => {
                    let held = pages.get(page).copied();
                    if held.is_none_or(|held| held.rank < version.rank) {
                        pages.insert(*page, version);
                    }
                    continue;
                }
            };
            if slot.is_none_or(|held| held.rank < version.rank) {
                *slot = Some(version);
            }
        }
        (settings, pages.into_values().collect())
    }

    /// AutoMod's current settings (2026-11-27), once a record set them; a
    /// Space with none reads every rule as off.
    #[must_use]
    pub fn automod_settings(&self) -> Option<&GovernanceAutoModVersion> {
        self.automod_settings.as_ref()
    }

    /// AutoMod's current link-domain page records, ascending by page.
    pub fn automod_domain_pages(&self) -> impl Iterator<Item = &GovernanceAutoModVersion> + '_ {
        self.automod_domain_pages.values()
    }

    /// Every effective AutoMod record, current or not, ascending by
    /// (creation time, id): what the rules were when a message was written.
    #[must_use]
    pub fn automod_versions(&self) -> &[GovernanceAutoModVersion] {
        &self.automod_versions
    }

    /// AutoMod in force for what was signed no later than `bound_ms`, the
    /// word filter's own rule (R5-D-02): returns the settings, then the
    /// domain pages ascending.
    #[must_use]
    pub fn automod_at(
        &self,
        bound_ms: u64,
    ) -> (
        Option<&GovernanceAutoModVersion>,
        Vec<&GovernanceAutoModVersion>,
    ) {
        let mut settings: Option<&GovernanceAutoModVersion> = None;
        let mut pages: BTreeMap<u8, &GovernanceAutoModVersion> = BTreeMap::new();
        for version in self.automod_versions.iter() {
            if version.created_at_ms > bound_ms {
                break;
            }
            if version.seen_at_ms.is_some_and(|seen| seen <= bound_ms) {
                continue;
            }
            let slot = match &version.part {
                GovernanceAutoModPart::Settings(_) => &mut settings,
                GovernanceAutoModPart::LinkDomains { page, .. } => {
                    let held = pages.get(page).copied();
                    if held.is_none_or(|held| held.rank < version.rank) {
                        pages.insert(*page, version);
                    }
                    continue;
                }
            };
            if slot.is_none_or(|held| held.rank < version.rank) {
                *slot = Some(version);
            }
        }
        (settings, pages.into_values().collect())
    }

    /// Every effective moderation record (P-MODERATION-SCALE).
    #[must_use]
    pub fn moderation(&self) -> &SpaceModeration {
        &self.moderation
    }

    /// The effective join link `link_operation_id` creates (6e E1).
    #[must_use]
    pub fn join_link(&self, link_operation_id: RoomOperationId) -> Option<&GovernanceJoinLink> {
        self.join_links.get(&link_operation_id)
    }

    /// The live sound `sound_id` of the Space's pack (soundboard design 2.3):
    /// its add has effect and no removal of it does.
    #[must_use]
    pub fn space_sound(&self, sound_id: RoomOperationId) -> Option<&ScopedSpaceSound> {
        self.space_sounds.get(&sound_id)
    }

    /// Every live sound of the Space's pack, ascending by id: each permitted
    /// add stands, however many there are.
    pub fn space_sounds(&self) -> impl Iterator<Item = &ScopedSpaceSound> + '_ {
        self.space_sounds.values()
    }

    /// The sounds a call plays: the [`SPACE_SOUND_PACK_MAX`] live ones with
    /// the lowest ids. The bound is the reader's, so a peer holding every
    /// record and one starting from a checkpoint play the same pack.
    ///
    /// [`SPACE_SOUND_PACK_MAX`]: hub_core::limits::SPACE_SOUND_PACK_MAX
    pub fn playable_space_sounds(&self) -> impl Iterator<Item = &ScopedSpaceSound> + '_ {
        self.space_sounds()
            .take(hub_core::limits::SPACE_SOUND_PACK_MAX)
    }

    /// The thread `thread_id` of `channel` (docs/design/threads.md): its
    /// `THREAD_CREATED` has effect.
    #[must_use]
    pub fn thread(
        &self,
        channel: RoomChannelId,
        thread_id: RoomOperationId,
    ) -> Option<&ScopedSpaceThread> {
        self.threads.get(&channel)?.get(&thread_id)
    }

    /// Every thread of `channel`, ascending by `THREAD_CREATED` id.
    pub fn threads(&self, channel: RoomChannelId) -> impl Iterator<Item = &ScopedSpaceThread> + '_ {
        self.threads
            .get(&channel)
            .into_iter()
            .flat_map(BTreeMap::values)
    }

    /// The thread whose messages name `anchor` in `channel`: of the threads
    /// started on it, the one with the lowest `(signed time, id)`.
    #[must_use]
    pub fn thread_of_anchor(
        &self,
        channel: RoomChannelId,
        anchor: RoomOperationId,
    ) -> Option<&ScopedSpaceThread> {
        self.threads(channel)
            .filter(|thread| thread.anchor == anchor)
            .min_by_key(|thread| (thread.created_at_ms, thread.thread_id))
    }

    /// A forum channel's current tag list; the empty list for a channel
    /// that set none.
    #[must_use]
    pub fn forum_tags(&self, channel: RoomChannelId) -> ScopedForumTags {
        self.forum_tags
            .get(&channel)
            .map(|(_, tags)| tags.clone())
            .unwrap_or_default()
    }

    /// Every effective join link, ascending by id, revoked, expired or used up
    /// included.
    pub fn join_links(&self) -> impl Iterator<Item = &GovernanceJoinLink> + '_ {
        self.join_links.iter().map(|(_, link)| link)
    }

    /// Whether an effective revocation names the join link.
    #[must_use]
    pub fn join_link_revoked(&self, link_operation_id: RoomOperationId) -> bool {
        self.join_link_revocations
            .get(&link_operation_id)
            .is_some_and(|revocations| *revocations > 0)
    }

    /// How many effective invites were minted through the join link.
    #[must_use]
    pub fn join_link_uses(&self, link_operation_id: RoomOperationId) -> u32 {
        self.join_link_uses
            .get(&link_operation_id)
            .copied()
            .unwrap_or(0)
    }

    /// Whether the join link would admit one more join now, by what this
    /// device holds: unrevoked, unexpired at `now_ms`, a use left, and its
    /// creator a current member holding `invite`. The verdict of an invite
    /// minted through it decides for every device; this only keeps a device
    /// from minting one that would have none.
    #[must_use]
    pub fn join_link_admits(&self, link_operation_id: RoomOperationId, now_ms: u64) -> bool {
        let Some(link) = self.join_link(link_operation_id) else {
            return false;
        };
        let used_up = link
            .max_uses
            .is_some_and(|max_uses| self.join_link_uses(link_operation_id) >= u32::from(max_uses));
        // A link's claimed generation stands up to the one in force for it --
        // the guards signed by its time and those in its causal past -- as
        // governance judges its joins.
        let generation = link.generation.min(
            self.moderation
                .join_guard_at(link.created_at_ms)
                .map_or(0, |guard| guard.invite_generation)
                .max(link.seen_generation),
        );
        link.mirror_role.is_none()
            && generation
                >= self
                    .moderation
                    .join_guard()
                    .map_or(0, |guard| guard.invite_generation)
            && !self
                .moderation
                .join_guard()
                .is_some_and(|guard| guard.lockdown)
            && !self.join_link_revoked(link_operation_id)
            && link
                .expires_at_ms
                .is_none_or(|expires_at_ms| now_ms < expires_at_ms)
            && !used_up
            && self
                .permission_of(link.creator_account_id)
                .is_some_and(|permissions| permissions.contains(RoomPermissions::INVITE))
    }

    /// When the incarnation `membership` joined, the later of its
    /// acceptance's and its invite's signed times (P-MODERATION-SCALE
    /// section 6); `None` for the founder's genesis and a join without
    /// effect.
    #[must_use]
    pub fn joined_at(&self, membership: RoomOperationId) -> Option<u64> {
        self.joined_at.get(&membership).copied()
    }

    /// How many incarnations joined at or after `since_ms`, counting no
    /// further than `cap` (moderation pack, the join rate): a link device's
    /// read before it admits a join, never per event.
    #[must_use]
    pub fn joins_since(&self, since_ms: u64, cap: usize) -> usize {
        self.joined_at
            .values()
            .filter(|joined| **joined >= since_ms)
            .take(cap)
            .count()
    }

    /// Whether an effective approval in `channel_id` names the message
    /// revision `revision_operation_id` (test round 1, T34).
    #[must_use]
    pub fn is_approved(
        &self,
        channel_id: RoomChannelId,
        revision_operation_id: RoomOperationId,
    ) -> bool {
        self.approvals
            .get(&channel_id)
            .is_some_and(|approved| approved.contains_key(&revision_operation_id))
    }

    /// Whether the governance record `operation_id` is admitted, with
    /// effect or without.
    #[must_use]
    pub fn is_admitted(&self, operation_id: RoomOperationId) -> bool {
        self.admitted.contains_key(&operation_id)
    }

    /// Whether the governance record `operation_id` has effect.
    #[must_use]
    pub fn is_effective(&self, operation_id: RoomOperationId) -> bool {
        self.admitted.get(&operation_id) == Some(&None)
    }

    /// Why an admitted governance record has no effect, if it has none.
    #[must_use]
    pub fn ineffective_reason(&self, operation_id: RoomOperationId) -> Option<ScopedRejectReason> {
        self.admitted.get(&operation_id).copied().flatten()
    }
}

/// The content judge reads the snapshot this state was built with.
impl GovernanceView for GovernanceState {
    fn owner(&self) -> Option<(AccountId, RoomOperationId)> {
        self.view.owner()
    }

    fn owner_record(&self) -> Option<RoomOperationId> {
        self.view.owner_record()
    }

    fn default_mask(&self) -> RoomPermissions {
        self.view.default_mask()
    }
    fn everyone_permissions(&self) -> crate::PermissionLayer<'_> {
        self.view.everyone_permissions()
    }

    fn channel_permission_override(
        &self,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
    ) -> Option<&crate::PermissionOverrideLayer> {
        self.view.channel_permission_override(channel, target)
    }
    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.view.channel_kind(channel_id)
    }

    fn channel_expressions(&self, channel_id: RoomChannelId) -> bool {
        self.channel(channel_id)
            .is_some_and(|channel| channel.expressions)
    }

    fn account_incarnations(&self, account_id: AccountId) -> impl Iterator<Item = RoomOperationId> {
        self.view.account_incarnations(account_id)
    }

    fn incarnation_effective(&self, account_id: AccountId, membership: RoomOperationId) -> bool {
        self.view.incarnation_effective(account_id, membership)
    }

    fn incarnation_denials(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = RoomOperationId> {
        self.view.incarnation_denials(account_id, membership)
    }

    fn incarnation_grants(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = &GrantLosses> {
        self.view.incarnation_grants(account_id, membership)
    }

    fn access_sources(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> Vec<AccessSource> {
        self.view.access_sources(channel_id, account_id, membership)
    }

    fn ineffective_access_grant(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        self.view
            .ineffective_access_grant(channel_id, account_id, membership)
    }

    fn record_created_at(&self, operation_id: RoomOperationId) -> Option<u64> {
        self.created_at(operation_id)
    }
}

#[cfg(test)]
mod member_range_tests {
    use super::*;
    use std::cell::Cell;

    fn account(first: u8, last: u8) -> AccountId {
        let mut bytes = [0; 32];
        bytes[0] = first;
        bytes[31] = last;
        AccountId::from_bytes(bytes)
    }

    fn member(account: AccountId) -> Member {
        Member {
            membership: RoomOperationId::from_bytes(*account.as_bytes()),
            permissions: RoomPermissions::NONE,
            admin: false,
            appointments: BTreeSet::new(),
            roles: BTreeMap::new(),
        }
    }

    #[test]
    fn role_counts_track_distinct_members_incarnations_and_removal_without_query_walks() {
        let role = RoomOperationId::from_bytes([42; 32]);
        let mut state = GovernanceState::empty(RoomId::from_bytes([9; 32]));
        for n in 1..=20_000_u32 {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&n.to_be_bytes());
            let key = AccountId::from_bytes(bytes);
            let mut m = member(key);
            m.roles.insert(
                role,
                BTreeSet::from([role, RoomOperationId::from_bytes([43; 32])]),
            );
            state.replace_member(key, Some(m));
            if n == 5_000 || n == 20_000 {
                GovernanceState::take_member_visits_for_test();
                let start = std::time::Instant::now();
                let old_count = state
                    .members()
                    .filter(|(id, _)| state.member_roles(*id).contains(&role))
                    .count();
                let before = start.elapsed();
                assert_eq!(GovernanceState::take_member_visits_for_test(), n as usize);
                let start = std::time::Instant::now();
                assert_eq!(state.role_member_count(role), old_count);
                let after = start.elapsed();
                assert_eq!(GovernanceState::take_member_visits_for_test(), 0);
                eprintln!(
                    "LIMIT-04 members={n} old_member_visits={n} new_member_visits=0 before={before:?} after={after:?}"
                );
            }
        }
        let key = AccountId::from_bytes({
            let mut b = [0; 32];
            b[..4].copy_from_slice(&1_u32.to_be_bytes());
            b
        });
        let snapshot = state.clone();
        let same_member = state.members.get(&key).unwrap().clone();
        state.replace_member(key, Some(same_member));
        assert_eq!(state.role_member_count(role), 20_000);
        state.replace_member(key, None);
        assert_eq!(state.role_member_count(role), 19_999);
        state.replace_member(key, Some(member(key))); // rejoin without old roles
        assert_eq!(state.role_member_count(role), 19_999);
        assert_eq!(snapshot.role_member_count(role), 20_000);
    }

    #[test]
    fn public_member_range_wraps_once_and_budgets_before_idle_filtering() {
        let mut state = GovernanceState::empty(RoomId::from_bytes([9; 32]));
        let keys = [
            account(1, 1),
            account(3, 1),
            account(4, 1),
            account(128, 1),
            account(255, 1),
        ];
        for key in keys {
            state.members.insert(key, member(key));
        }
        let snapshot = state.clone();
        let expected = [keys[3], keys[4], keys[0], keys[1], keys[2]];
        assert_eq!(
            state
                .members_from_wrapping(account(127, 255), 100)
                .map(|(key, incarnation)| {
                    assert_eq!(incarnation, RoomOperationId::from_bytes(*key.as_bytes()));
                    key
                })
                .collect::<Vec<_>>(),
            expected
        );
        for budget in [0, 1, 3, 100] {
            let examined = Cell::new(0);
            assert_eq!(
                state
                    .members_from_wrapping(account(128, 1), budget)
                    .filter(|_| {
                        examined.set(examined.get() + 1);
                        false
                    })
                    .take(2)
                    .count(),
                0
            );
            assert_eq!(examined.get(), budget.min(keys.len()));
        }
        state.members.remove(&keys[3]);
        let added = account(129, 1);
        state.members.insert(added, member(added));
        assert_eq!(snapshot.member_count(), keys.len());
        assert_eq!(
            snapshot
                .members_from_wrapping(keys[3], 2)
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            vec![keys[3], keys[4]]
        );
        assert_eq!(
            state
                .members_from_wrapping(keys[3], 2)
                .map(|(key, _)| key)
                .collect::<Vec<_>>(),
            vec![added, keys[4]]
        );
    }

    /// Soundboard design section 9: in a 5,000-member Space holding a full
    /// pack, a sound lookup, the playable pack and a member's
    /// `manage_sounds` check each read their own keyed map and visit no
    /// member, so their cost does not grow with the member list.
    #[test]
    fn a_sound_lookup_and_its_permission_check_visit_no_member() {
        use hub_core::room_scoped_control::{
            RoomScopedGenesisIdBody, RoomSoundClipRef, RoomSoundFormat, RoomSoundName, SpaceKind,
        };
        let founder = account(0xff, 1);
        let mut state = GovernanceState::empty(RoomId::from_bytes([9; 32]));
        state.genesis = Some(ScopedSpaceGenesis {
            identity: RoomScopedGenesisIdBody {
                version: hub_core::wire::WireVersion::new(),
                space_kind: SpaceKind::SPACE,
                group_channels: None,
                creator_account_id: founder,
                creator_device_id: DeviceId::from_bytes([3; 32]),
                creator_device_generation: 1,
                nonce: [5; 32],
            },
            founder_account_id: founder,
            name: RoomName::new("Scale".to_owned()).unwrap(),
            default_member_permissions: RoomPermissions::VIEW_CHANNEL,
            operation_id: RoomOperationId::from_bytes([6; 32]),
        });
        for n in 1..=5_000_u32 {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&n.to_be_bytes());
            let key = AccountId::from_bytes(bytes);
            state.replace_member(key, Some(member(key)));
        }
        let manager = account(0xfe, 1);
        let mut managing = member(manager);
        managing.permissions = RoomPermissions::MANAGE_SOUNDS;
        state.replace_member(manager, Some(managing));
        let pack = hub_core::limits::SPACE_SOUND_PACK_MAX;
        for index in 0..pack {
            let byte = u8::try_from(index + 1).expect("a small pack");
            let sound_id = RoomOperationId::from_bytes([byte; 32]);
            state.space_sounds.insert(
                sound_id,
                ScopedSpaceSound {
                    sound_id,
                    name: RoomSoundName::new(format!("Sound {index}")).unwrap(),
                    emoji: None,
                    clip: RoomSoundClipRef {
                        version: hub_core::wire::WireVersion::new(),
                        format: RoomSoundFormat::OGG_OPUS,
                        blob_hash: [byte; 32],
                        bytes: 4_096,
                        duration_ms: 1_500,
                    },
                    uploader: manager,
                    created_at_ms: 1_000,
                },
            );
        }
        GovernanceState::take_member_visits_for_test();
        let sound_id = RoomOperationId::from_bytes([1; 32]);
        assert_eq!(
            state.space_sound(sound_id).map(|sound| sound.sound_id),
            Some(sound_id)
        );
        assert_eq!(state.playable_space_sounds().count(), pack);
        assert!(
            state
                .permission_of(manager)
                .is_some_and(|mask| mask.contains(RoomPermissions::MANAGE_SOUNDS))
        );
        let plain = AccountId::from_bytes({
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&1_u32.to_be_bytes());
            bytes
        });
        assert!(
            state
                .permission_of(plain)
                .is_some_and(|mask| !mask.contains(RoomPermissions::MANAGE_SOUNDS))
        );
        assert_eq!(GovernanceState::take_member_visits_for_test(), 0);
    }
}
