//! The governance every read goes through (ADR 0055 plan slice S46m):
//! [`GovernanceState`], built from the evaluator's current verdicts in one
//! pass and shared until the next change, answers what today's fold's
//! `ScopedSpaceState` answered -- membership, permissions, roles, channels
//! and their access, epochs, pins, settings, routes, losses -- without
//! judging a record again or folding a scope. It also carries the
//! [`GovernanceSnapshot`] the content judge reads, as its
//! [`GovernanceView`].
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

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    ids::{
        AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomCategoryId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::ROOM_WORD_FILTER_PAGES,
    room::RoomName,
    room_category::derive_room_category_id,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomChannelType, RoomScopedDenialKind, RoomScopedJoinPolicy, RoomWordFilterEntry,
        RoomWordFilterSetAction,
    },
    room_scoped_governance::{ChannelField, SpaceField, SubjectKey},
};

use super::{
    GovernanceEvaluator, GovernanceSnapshot, GovernanceVerdict,
    cuts::{Precedence, named_precedence, ownership_of},
    graph::{NodeId, Watch},
    rules::Ctx,
    subject::{SubjectId, conflict_class},
};
use crate::{
    AccessSource, GovernanceView, GrantLosses, ScopedAuthorization, ScopedChainCutoffs,
    ScopedChannelHistory, ScopedChannelKeyEpoch, ScopedHistoryAnchor, ScopedRejectReason,
    ScopedSpaceAvatarState, ScopedSpaceChannel, ScopedSpaceGenesis, ScopedSpaceInvite,
    ScopedSpaceMailboxRoute, ScopedSpaceRole, ScopedVoiceStanding,
    scoped_space::{ScopedChannelPlacement, ScopedSpaceCategory},
};

/// One effective denial as the reads see it: a kick, ban or leave of
/// `subject_account_id`, its Space-scope cutoffs -- those it states, and the
/// tops of every other Space-scope chain of the subject its frontier holds
/// (P-SPACE-AUTHZ slice AZ0) -- and the incarnations it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceDenial {
    pub kind: RoomScopedDenialKind,
    pub subject_account_id: AccountId,
    pub cutoffs: ScopedChainCutoffs,
    /// The kick's or leave's named incarnation; for a ban, every incarnation
    /// of its subject in its frontier that no denial there ended.
    pub ended: BTreeSet<RoomOperationId>,
}

/// One effective device loss: the device of `subject_account_id` its
/// account revoked, at its generation, the manifest it names and the
/// Space-scope cutoff it states.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceDeviceLoss {
    pub subject_account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub revoking_manifest_id: ManifestId,
    pub cutoffs: ScopedChainCutoffs,
}

/// One channel's effective records of one loss for one subject: their ids
/// and their cutoffs, intersected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceLossRecord {
    pub record_operation_ids: BTreeSet<RoomOperationId>,
    pub cutoffs: ScopedChainCutoffs,
}

/// One effective record of the Space's word filter (test round 1, T34): its
/// id, when it was signed, and what it sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceWordFilterVersion {
    pub operation_id: RoomOperationId,
    pub created_at_ms: u64,
    pub part: GovernanceWordFilterPart,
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

/// One live access grant of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LiveGrant {
    grantee: RoomChannelAccessGrantee,
    mode: RoomChannelAccessMode,
    history: RoomHistoryEntitlement,
    created_at_ms: u64,
}

/// What one loss takes: from each account, the incarnations whose standing
/// it takes, and, for a channel access revocation, the one channel it
/// takes them in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Takes {
    channel: Option<RoomChannelId>,
    accounts: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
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

/// The governance every read goes through (see the module documentation).
pub struct GovernanceState {
    room_id: RoomId,
    view: Arc<GovernanceSnapshot>,
    genesis: Option<ScopedSpaceGenesis>,
    owner: Option<AccountId>,
    name: Option<RoomName>,
    archived: bool,
    /// Whether a stored record this build cannot apply is critical
    /// (P-FORWARD-COMPAT slice 4): this build then writes no governance here.
    update_required: bool,
    /// Every account with an effective incarnation, to its incarnations.
    incarnations: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    /// Every admitted incarnation-founding record, with effect or without,
    /// to its account.
    founders: BTreeMap<RoomOperationId, AccountId>,
    members: BTreeMap<AccountId, Member>,
    bans: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    denials: BTreeMap<RoomOperationId, GovernanceDenial>,
    /// Each account an effective denial names, to those denials.
    account_denials: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    device_losses: BTreeMap<RoomOperationId, GovernanceDeviceLoss>,
    records: BTreeMap<(RoomOperationId, RoomChannelId, AccountId), GovernanceLossRecord>,
    takes: BTreeMap<RoomOperationId, Takes>,
    roles: BTreeMap<RoomOperationId, ScopedSpaceRole>,
    invites: BTreeMap<RoomOperationId, ScopedSpaceInvite>,
    /// Each account to the effective invites to it, neither accepted nor
    /// cancelled, a join through which stands against its denials.
    open_invites: BTreeMap<AccountId, BTreeSet<RoomOperationId>>,
    channels: BTreeMap<RoomChannelId, ScopedSpaceChannel>,
    live_grants: BTreeMap<RoomChannelId, BTreeMap<RoomOperationId, LiveGrant>>,
    /// Each (channel, account) to the incarnations its effective member
    /// grants there name, revoked or not.
    member_grants: BTreeMap<(RoomChannelId, AccountId), BTreeSet<RoomOperationId>>,
    /// Each channel to every account with a record in its authority scope,
    /// whatever its verdict: each holds a chain there.
    channel_authors: BTreeMap<RoomChannelId, BTreeSet<AccountId>>,
    epochs: BTreeMap<ChannelKeyEpochId, ScopedChannelKeyEpoch>,
    /// Each epoch only an announcement without effect announced, to the
    /// channel it names.
    ineffective_epochs: BTreeMap<ChannelKeyEpochId, RoomChannelId>,
    current_epochs: BTreeMap<RoomChannelId, ChannelKeyEpochId>,
    categories: BTreeMap<RoomCategoryId, ScopedSpaceCategory>,
    placements: BTreeMap<RoomChannelId, ScopedChannelPlacement>,
    avatar: Option<ScopedSpaceAvatarState>,
    join_policy: Option<(RoomOperationId, RoomScopedJoinPolicy)>,
    history_policy: Option<(RoomOperationId, RoomHistoryEntitlement)>,
    /// Each effective join to the history its invite read.
    join_histories: BTreeMap<RoomOperationId, RoomHistoryEntitlement>,
    routes: BTreeMap<(AccountId, RoomOperationId), ScopedSpaceMailboxRoute>,
    pins: BTreeMap<RoomChannelId, BTreeMap<RoomOperationId, RoomOperationId>>,
    /// The word filter's current settings and pages (test round 1, T34).
    word_filter_settings: Option<GovernanceWordFilterVersion>,
    word_filter_pages: BTreeMap<u8, GovernanceWordFilterVersion>,
    /// Every effective word-filter record, ascending by (creation time, id).
    word_filter_versions: Vec<GovernanceWordFilterVersion>,
    /// Each channel to the message revisions an effective approval names.
    approvals: BTreeMap<RoomChannelId, BTreeSet<RoomOperationId>>,
    /// Every stored record's creation time, with or without effect: a
    /// history anchor's.
    created: BTreeMap<RoomOperationId, u64>,
    /// Every admitted record, to why it has no effect, `None` for one with.
    admitted: BTreeMap<RoomOperationId, Option<ScopedRejectReason>>,
}

/// A record's place in the conflict order (design section 3.1.4): class,
/// named precedence, time, then id.
fn conflict_key(ctx: &Ctx<'_>, node: NodeId) -> (u8, Precedence, u64, RoomOperationId) {
    let record = ctx.record(node);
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
    let graph = ctx.graph();
    let effective: Vec<NodeId> = ctx
        .subject(subject)
        .iter()
        .copied()
        .filter(|node| {
            let record = &graph.nodes[*node];
            record.verdict.is_effective() && sets(&record.action)
        })
        .collect();
    effective
        .iter()
        .copied()
        .filter(|node| {
            !effective
                .iter()
                .any(|other| other != node && ctx.dominates(*other, subject, *node))
        })
        .max_by_key(|node| conflict_key(ctx, *node))
}

/// `subject`'s chains in the loss or record `node`'s own scope -- only
/// `device`'s, for a device loss -- at their tops in its frontier, each as
/// (device, generation, `author_seq`, tip): the cut it states there
/// (P-SPACE-AUTHZ slice AZ0).
fn frontier_held(
    ctx: &Ctx<'_>,
    node: NodeId,
    subject: AccountId,
    device: Option<(DeviceId, u32)>,
) -> Vec<(DeviceId, u32, u64, RoomOperationId)> {
    let graph = ctx.graph();
    let Some(frontier) = &graph.nodes[node].frontier else {
        return Vec::new();
    };
    frontier
        .maxima
        .iter()
        .filter_map(|(chain, maxima)| {
            let chain = &graph.chains[*chain];
            let other_device =
                device.is_some_and(|device| device != (chain.device, chain.generation));
            if chain.account != subject || other_device {
                return None;
            }
            let top = maxima
                .iter()
                .map(|maximal| &graph.nodes[*maximal])
                .max_by_key(|maximal| (maximal.seq(), maximal.id()))?;
            Some((chain.device, chain.generation, top.seq(), top.id()))
        })
        .collect()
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

/// The word-filter record `node` as a version: `None` for a record of
/// another kind.
fn word_filter_version(ctx: &Ctx<'_>, node: NodeId) -> Option<GovernanceWordFilterVersion> {
    let record = ctx.record(node);
    let part = match &record.action {
        Action::WordFilterSet(set) => GovernanceWordFilterPart::Settings(set.clone()),
        Action::WordFilterEntriesSet(set) => GovernanceWordFilterPart::Page {
            page: set.page,
            entries: set.entries.as_slice().to_vec(),
        },
        _ => return None,
    };
    Some(GovernanceWordFilterVersion {
        operation_id: record.id(),
        created_at_ms: record.body().created_at_ms,
        part,
    })
}

/// Whether the effective `grant`, an assignment or appointment, stands: no
/// valid removal ended it.
fn grant_stands(ctx: &Ctx<'_>, grant: NodeId) -> bool {
    ctx.record(grant).verdict.is_effective() && ctx.removals(grant).is_empty()
}

/// Whether the effective denial `denial` ends `incarnation`: a kick or leave
/// naming it, or a ban whose frontier holds it while no denial there ended
/// it.
fn ends(ctx: &Ctx<'_>, denial: NodeId, incarnation: NodeId) -> bool {
    let Action::Denial(action) = &ctx.record(denial).action else {
        return false;
    };
    if let Some(membership) = action.grant_operation_id {
        return membership == ctx.record(incarnation).id();
    }
    if !ctx.frontier_contains(denial, incarnation) {
        return false;
    }
    let account = action.subject_account_id;
    !effective_of(ctx, SubjectId::Member(account))
        .into_iter()
        .any(|other| {
            other != denial
                && matches!(ctx.record(other).action, Action::Denial(_))
                && ctx.frontier_contains(denial, other)
                && ends(ctx, other, incarnation)
        })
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
    /// The governance every read goes through, from the current verdicts
    /// (see the `state` module documentation): built in one pass over the
    /// stored records, O(stored records), which the caller shares until
    /// the next change.
    #[must_use]
    pub fn state(&self) -> GovernanceState {
        GovernanceState::build(self)
    }
}

impl GovernanceState {
    fn build(evaluator: &GovernanceEvaluator) -> Self {
        let ctx = evaluator.quiet();
        let graph = ctx.graph();
        let chain = ctx.ownership_chain();
        let genesis = chain.first().and_then(|node| {
            let record = &graph.nodes[*node];
            match &record.action {
                Action::SpaceCreated(created) => Some(ScopedSpaceGenesis {
                    founder_account_id: created.genesis.creator_account_id,
                    name: created.name.clone(),
                    default_member_permissions: created.default_member_permissions,
                    operation_id: record.id(),
                }),
                _ => None,
            }
        });
        let mut state = Self {
            room_id: evaluator.room_id,
            view: evaluator.snapshot(),
            owner: ctx.owner(),
            name: None,
            archived: !effective_of(&ctx, SubjectId::SpaceArchived).is_empty(),
            update_required: evaluator.update_required(),
            genesis,
            incarnations: BTreeMap::new(),
            founders: BTreeMap::new(),
            members: BTreeMap::new(),
            bans: BTreeMap::new(),
            denials: BTreeMap::new(),
            account_denials: BTreeMap::new(),
            device_losses: BTreeMap::new(),
            records: BTreeMap::new(),
            takes: BTreeMap::new(),
            roles: BTreeMap::new(),
            invites: BTreeMap::new(),
            open_invites: BTreeMap::new(),
            channels: BTreeMap::new(),
            live_grants: BTreeMap::new(),
            member_grants: BTreeMap::new(),
            channel_authors: BTreeMap::new(),
            epochs: BTreeMap::new(),
            ineffective_epochs: BTreeMap::new(),
            current_epochs: BTreeMap::new(),
            categories: BTreeMap::new(),
            placements: BTreeMap::new(),
            avatar: None,
            join_policy: None,
            history_policy: None,
            join_histories: BTreeMap::new(),
            routes: BTreeMap::new(),
            pins: BTreeMap::new(),
            word_filter_settings: None,
            word_filter_pages: BTreeMap::new(),
            word_filter_versions: Vec::new(),
            approvals: BTreeMap::new(),
            created: BTreeMap::new(),
            admitted: BTreeMap::new(),
        };
        state.name = state.genesis.as_ref().map(|genesis| genesis.name.clone());
        let space_field = |field| SubjectId::of(&SubjectKey::SpaceField(field));
        if let Some(node) = current(&ctx, space_field(SpaceField::Name), |_| true)
            && let Action::SpaceUpdated(update) = &graph.nodes[node].action
        {
            state.name = Some(update.name.clone());
        }
        if let Some(node) = current(&ctx, space_field(SpaceField::Avatar), |_| true)
            && let Action::SpaceAvatarSet(set) = &graph.nodes[node].action
        {
            let operation_id = graph.nodes[node].id();
            state.avatar = set.avatar.clone().map(|avatar| ScopedSpaceAvatarState {
                operation_id,
                avatar,
            });
        }
        if let Some(node) = current(&ctx, space_field(SpaceField::JoinPolicy), |_| true)
            && let Action::SpaceJoinPolicySet(set) = &graph.nodes[node].action
        {
            state.join_policy = Some((graph.nodes[node].id(), set.policy));
        }
        if let Some(node) = current(&ctx, space_field(SpaceField::HistoryPolicy), |_| true)
            && let Action::SpaceHistoryPolicySet(set) = &graph.nodes[node].action
        {
            state.history_policy = Some((graph.nodes[node].id(), set.history));
        }
        state.word_filter_settings = current(&ctx, space_field(SpaceField::WordFilter), |_| true)
            .and_then(|node| word_filter_version(&ctx, node));
        for page in 0..ROOM_WORD_FILTER_PAGES {
            let Ok(page) = u8::try_from(page) else {
                continue;
            };
            let current_page = current(&ctx, SubjectId::WordFilterPage(page), |_| true)
                .and_then(|node| word_filter_version(&ctx, node));
            if let Some(version) = current_page {
                state.word_filter_pages.insert(page, version);
            }
        }
        if let Some(genesis) = &state.genesis {
            state
                .founders
                .insert(genesis.operation_id, genesis.founder_account_id);
        }
        for (node, record) in graph.nodes.iter().enumerate() {
            if record.removed {
                continue;
            }
            state
                .created
                .insert(record.id(), record.body().created_at_ms);
            if let Some(channel) = record.channel()
                && record.is_present()
            {
                state
                    .channel_authors
                    .entry(channel)
                    .or_default()
                    .insert(record.author());
            }
            match &record.verdict {
                GovernanceVerdict::Effective => {
                    state.admitted.insert(record.id(), None);
                }
                GovernanceVerdict::NoEffect(reason) => {
                    state.admitted.insert(record.id(), Some(*reason));
                }
                _ => continue,
            }
            if let Action::TargetInviteAccepted(acceptance) = &record.action
                && record.author() == acceptance.target_account_id
            {
                state
                    .founders
                    .insert(record.id(), acceptance.target_account_id);
            }
            if let Action::ChannelKeyEpoch(announcement) = &record.action
                && !record.verdict.is_effective()
                && let Ok(epoch_id) = derive_channel_key_epoch_id(&announcement.epoch)
            {
                state
                    .ineffective_epochs
                    .insert(epoch_id, announcement.epoch.channel_id);
            }
            if record.verdict.is_effective() {
                state.add_effective(&ctx, node);
            }
        }
        let epochs = &state.epochs;
        state
            .ineffective_epochs
            .retain(|epoch_id, _| !epochs.contains_key(epoch_id));
        state
            .word_filter_versions
            .sort_by_key(|version| (version.created_at_ms, version.operation_id));
        state.add_accounts(&ctx);
        state.add_open_invites(&ctx);
        state.add_channels(&ctx);
        state.add_takes(&ctx, &chain);
        state
    }

    /// Records one effective record's own facts, those no other record
    /// changes: genesis-like records, invites, epochs, key grants, losses,
    /// records of losses, roles and pins.
    fn add_effective(&mut self, ctx: &Ctx<'_>, node: NodeId) {
        let graph = ctx.graph();
        let record = &graph.nodes[node];
        let operation_id = record.id();
        let channel = record.channel();
        match (&record.action, channel) {
            (Action::TargetInviteCreated(invite), _) => {
                let subject = SubjectId::Invite(operation_id);
                let members = effective_of(ctx, subject);
                let accepted_by = members
                    .iter()
                    .copied()
                    .filter(|member| {
                        matches!(graph.nodes[*member].action, Action::TargetInviteAccepted(_))
                    })
                    .map(|member| graph.nodes[member].id())
                    .min();
                let cancelled = members.iter().any(|member| {
                    matches!(
                        graph.nodes[*member].action,
                        Action::TargetInviteCancelled(_)
                    )
                });
                self.invites.insert(
                    operation_id,
                    ScopedSpaceInvite {
                        issuer_account_id: record.author(),
                        target_account_id: invite.target_account_id,
                        issued_at_ms: record.body().created_at_ms,
                        expires_at_ms: invite.expires_at_ms,
                        accepted_by,
                        cancelled,
                    },
                );
            }
            (Action::TargetInviteAccepted(acceptance), _) => {
                let history = self.invite_history(ctx, acceptance.invite_operation_id);
                self.join_histories.insert(operation_id, history);
            }
            (Action::ChannelKeyEpoch(announcement), Some(channel)) => {
                if let Ok(epoch_id) = derive_channel_key_epoch_id(&announcement.epoch) {
                    self.epochs.insert(
                        epoch_id,
                        ScopedChannelKeyEpoch {
                            epoch_id,
                            epoch_id_body: announcement.epoch,
                            epoch: announcement.epoch.epoch,
                            key_commitment: announcement.key_commitment,
                            operation_id,
                        },
                    );
                    let current = self.current_epochs.get(&channel).and_then(|current| {
                        let epoch = self.epochs.get(current)?;
                        Some((epoch.epoch, epoch.operation_id))
                    });
                    let later = (announcement.epoch.epoch, operation_id);
                    if current.is_none_or(|current| later > current) {
                        self.current_epochs.insert(channel, epoch_id);
                    }
                }
            }
            (Action::Denial(denial), _) => {
                let ended = match denial.grant_operation_id {
                    Some(membership) => BTreeSet::from([membership]),
                    None => ctx
                        .incarnations(denial.subject_account_id)
                        .into_iter()
                        .filter(|incarnation| ends(ctx, node, *incarnation))
                        .map(|incarnation| graph.nodes[incarnation].id())
                        .collect(),
                };
                self.account_denials
                    .entry(denial.subject_account_id)
                    .or_default()
                    .insert(operation_id);
                self.denials.insert(
                    operation_id,
                    GovernanceDenial {
                        kind: denial.kind,
                        subject_account_id: denial.subject_account_id,
                        cutoffs: ScopedChainCutoffs::from_list(&denial.cutoffs).with_scope_chains(
                            frontier_held(ctx, node, denial.subject_account_id, None),
                        ),
                        ended,
                    },
                );
            }
            (Action::DeviceRevoked(loss), _) => {
                self.device_losses.insert(
                    operation_id,
                    GovernanceDeviceLoss {
                        subject_account_id: loss.subject_account_id,
                        device_id: loss.device_id,
                        device_generation: loss.device_generation,
                        revoking_manifest_id: loss.revoking_manifest_id,
                        cutoffs: ScopedChainCutoffs::from_list(&loss.cutoffs).with_scope_chains(
                            frontier_held(
                                ctx,
                                node,
                                loss.subject_account_id,
                                Some((loss.device_id, loss.device_generation)),
                            ),
                        ),
                    },
                );
            }
            (Action::RevocationCutoff(cutoff), Some(channel)) => {
                let key = (cutoff.revocation_id, channel, cutoff.subject_account_id);
                let device = ctx.lookup(cutoff.revocation_id).and_then(|loss| {
                    match &graph.nodes[loss].action {
                        Action::DeviceRevoked(revoked) => {
                            Some((revoked.device_id, revoked.device_generation))
                        }
                        _ => None,
                    }
                });
                let stated = ScopedChainCutoffs::from_list(&cutoff.cutoffs)
                    .with_scope_chains(frontier_held(ctx, node, cutoff.subject_account_id, device));
                let merged = match self.records.remove(&key) {
                    Some(mut earlier) => {
                        earlier.cutoffs = earlier.cutoffs.intersect(&stated);
                        earlier.record_operation_ids.insert(operation_id);
                        earlier
                    }
                    None => GovernanceLossRecord {
                        record_operation_ids: BTreeSet::from([operation_id]),
                        cutoffs: stated,
                    },
                };
                self.records.insert(key, merged);
            }
            (Action::RoleDefined(_), _) => {
                let subject = SubjectId::Role(operation_id);
                let deleted = effective_of(ctx, subject)
                    .into_iter()
                    .any(|write| matches!(graph.nodes[write].action, Action::RoleDeleted(_)));
                if deleted {
                    return;
                }
                // The write that names the role also sets its look: the two
                // travel together, so one never mixes with another's.
                let namer = current(ctx, subject, |action| {
                    matches!(action, Action::RoleDefined(_) | Action::RoleUpdated(_))
                });
                let named = namer.and_then(|namer| match &graph.nodes[namer].action {
                    Action::RoleDefined(definition) => Some((
                        definition.name.clone(),
                        definition.color,
                        definition.badge.clone(),
                        definition.hoist,
                    )),
                    Action::RoleUpdated(update) => Some((
                        update.name.clone(),
                        update.color,
                        update.badge.clone(),
                        update.hoist,
                    )),
                    _ => None,
                });
                if let Some((name, color, badge, hoist)) = named {
                    self.roles.insert(
                        operation_id,
                        ScopedSpaceRole {
                            role_id: operation_id,
                            name,
                            permissions: ctx.role_mask(operation_id),
                            color,
                            badge,
                            hoist,
                        },
                    );
                }
            }
            (Action::WordFilterSet(_) | Action::WordFilterEntriesSet(_), _) => {
                if let Some(version) = word_filter_version(ctx, node) {
                    self.word_filter_versions.push(version);
                }
            }
            (Action::MessageApproved(approval), Some(channel)) => {
                self.approvals
                    .entry(channel)
                    .or_default()
                    .insert(approval.revision_operation_id);
            }
            (Action::MessagePinned(pin), Some(channel)) => {
                let unpinned = effective_of(
                    ctx,
                    SubjectId::of(&SubjectKey::Pin {
                        channel_id: channel,
                        message_create_operation_id: pin.message_create_operation_id,
                    }),
                )
                .into_iter()
                .any(|other| {
                    matches!(
                        &graph.nodes[other].action,
                        Action::MessageUnpinned(unpin) if unpin.pin_operation_id == operation_id
                    )
                });
                if !unpinned {
                    self.pins
                        .entry(channel)
                        .or_default()
                        .insert(operation_id, pin.message_create_operation_id);
                }
            }
            (Action::CategoryCreated(creation), _) => {
                let Ok(category_id) = derive_room_category_id(&creation.category) else {
                    return;
                };
                let subject = SubjectId::Category(category_id);
                let name = current(ctx, subject, |action| match action {
                    Action::CategoryCreated(_) => true,
                    Action::CategoryUpdated(update) => update.name.is_some(),
                    _ => false,
                })
                .and_then(|node| match &graph.nodes[node].action {
                    Action::CategoryCreated(creation) => Some(creation.name.clone()),
                    Action::CategoryUpdated(update) => update.name.clone(),
                    _ => None,
                })
                .unwrap_or_else(|| creation.name.clone());
                let order_key = current(ctx, subject, |action| match action {
                    Action::CategoryCreated(_) => true,
                    Action::CategoryUpdated(update) => update.order_key.is_some(),
                    _ => false,
                })
                .and_then(|node| match &graph.nodes[node].action {
                    Action::CategoryCreated(creation) => Some(creation.order_key.clone()),
                    Action::CategoryUpdated(update) => update.order_key.clone(),
                    _ => None,
                })
                .unwrap_or_else(|| creation.order_key.clone());
                let archived = effective_of(ctx, subject)
                    .into_iter()
                    .any(|other| matches!(graph.nodes[other].action, Action::CategoryArchived(_)));
                self.categories.insert(
                    category_id,
                    ScopedSpaceCategory {
                        operation_id,
                        name,
                        order_key,
                        archived,
                    },
                );
            }
            _ => {}
        }
    }

    /// The history policy the invite `invite_id` read: of the policy records
    /// its read of the Space's history policy names as seen, the current one
    /// by the conflict order; `ALL_RETAINED` when it names none with effect.
    fn invite_history(&self, ctx: &Ctx<'_>, invite_id: RoomOperationId) -> RoomHistoryEntitlement {
        let graph = ctx.graph();
        let policy = SubjectKey::SpaceField(SpaceField::HistoryPolicy);
        let subject = SubjectId::of(&policy);
        let seen: Vec<NodeId> = ctx
            .lookup(invite_id)
            .map(|invite| &graph.nodes[invite].header)
            .into_iter()
            .flat_map(|header| header.reads.as_slice())
            .filter(|read| read.subject == policy)
            .flat_map(|read| read.seen.as_slice())
            .filter_map(|seen| ctx.lookup(*seen))
            .filter(|seen| graph.nodes[*seen].verdict.is_effective())
            .collect();
        seen.iter()
            .copied()
            .filter(|node| {
                !seen
                    .iter()
                    .any(|other| other != node && ctx.dominates(*other, subject, *node))
            })
            .max_by_key(|node| conflict_key(ctx, *node))
            .and_then(|node| match &graph.nodes[node].action {
                Action::SpaceHistoryPolicySet(set) => Some(set.history),
                _ => None,
            })
            .unwrap_or(RoomHistoryEntitlement::ALL_RETAINED)
    }

    /// Every account's incarnations, current membership and standing, bans
    /// -- of every account a denial names, joined or not -- and mailbox
    /// route.
    fn add_accounts(&mut self, ctx: &Ctx<'_>) {
        let graph = ctx.graph();
        let mut accounts: BTreeSet<AccountId> = self.founders.values().copied().collect();
        accounts.extend(self.owner);
        // A ban need not name an account that ever joined.
        accounts.extend(self.account_denials.keys().copied());
        for account in accounts {
            let incarnations: BTreeSet<RoomOperationId> = ctx
                .incarnations(account)
                .into_iter()
                .map(|node| graph.nodes[node].id())
                .collect();
            if !incarnations.is_empty() {
                self.incarnations.insert(account, incarnations);
            }
            let bans: BTreeSet<RoomOperationId> = self
                .account_denials
                .get(&account)
                .into_iter()
                .flatten()
                .copied()
                .filter(|denial_id| {
                    self.denials
                        .get(denial_id)
                        .is_some_and(|denial| denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED)
                })
                .filter(|ban| !self.lifted(ctx, account, *ban))
                .collect();
            if !bans.is_empty() {
                self.bans.insert(account, bans);
            }
            let Some(incarnation) = ctx.current_membership(account) else {
                continue;
            };
            let membership = graph.nodes[incarnation].id();
            let appointments: BTreeSet<RoomOperationId> = ctx
                .subject(SubjectId::Admin(membership))
                .iter()
                .copied()
                .filter(|grant| {
                    matches!(graph.nodes[*grant].action, Action::AdminAppointed(_))
                        && grant_stands(ctx, *grant)
                })
                .map(|grant| graph.nodes[grant].id())
                .collect();
            let mut roles: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = BTreeMap::new();
            for assignment in ctx.bucket(Watch::AssignOf(membership)) {
                if let Action::RoleAssigned(action) = &graph.nodes[*assignment].action
                    && grant_stands(ctx, *assignment)
                    && self.roles.contains_key(&action.role_id)
                {
                    roles
                        .entry(action.role_id)
                        .or_default()
                        .insert(graph.nodes[*assignment].id());
                }
            }
            let route = current(ctx, SubjectId::Route(account, membership), |_| true);
            if let Some(route) = route
                && let Action::SpaceMailboxRoute(action) = &graph.nodes[route].action
            {
                self.routes.insert(
                    (account, membership),
                    ScopedSpaceMailboxRoute {
                        operation_id: graph.nodes[route].id(),
                        membership_operation_id: membership,
                        route: action.clone(),
                    },
                );
            }
            self.members.insert(
                account,
                Member {
                    membership,
                    permissions: ctx.permission_of(account).unwrap_or(RoomPermissions::NONE),
                    admin: ctx.is_admin(account),
                    appointments,
                    roles,
                },
            );
        }
    }

    /// Every open invite: effective, neither accepted nor cancelled, and one
    /// a join through would stand against its target's denials -- its read
    /// of the target's membership had seen each, and for a ban an unban of
    /// it (the rules' `join_standing`). An invite predating a kick, ban or
    /// leave of its target is none it joins through.
    fn add_open_invites(&mut self, ctx: &Ctx<'_>) {
        let graph = ctx.graph();
        let mut open = Vec::new();
        for (invite_id, invite) in &self.invites {
            if invite.accepted_by.is_some() || invite.cancelled {
                continue;
            }
            let Some(node) = ctx.lookup(*invite_id) else {
                continue;
            };
            let account = invite.target_account_id;
            let subject = SubjectId::Member(account);
            let unbans: Vec<NodeId> = effective_of(ctx, subject)
                .into_iter()
                .filter(|other| matches!(graph.nodes[*other].action, Action::ObservedUnban(_)))
                .collect();
            let lifted_here = |ban: RoomOperationId| {
                unbans.iter().any(|unban| {
                    matches!(
                        &graph.nodes[*unban].action,
                        Action::ObservedUnban(action)
                            if action.observed_ban_ids.as_slice().contains(&ban)
                    ) && ctx.dominates(node, subject, *unban)
                })
            };
            let stands =
                self.account_denials
                    .get(&account)
                    .into_iter()
                    .flatten()
                    .all(|denial_id| {
                        let Some(denial) = ctx.lookup(*denial_id) else {
                            return false;
                        };
                        let banned = self.denials.get(denial_id).is_some_and(|denial| {
                            denial.kind == RoomScopedDenialKind::ACCOUNT_BANNED
                        });
                        ctx.dominates(node, subject, denial) && (!banned || lifted_here(*denial_id))
                    });
            if stands {
                open.push((account, *invite_id));
            }
        }
        for (account, invite_id) in open {
            self.open_invites
                .entry(account)
                .or_default()
                .insert(invite_id);
        }
    }

    /// Whether an effective unban lifts the ban `ban` of `account`.
    fn lifted(&self, ctx: &Ctx<'_>, account: AccountId, ban: RoomOperationId) -> bool {
        effective_of(ctx, SubjectId::Member(account))
            .into_iter()
            .any(|node| {
                matches!(
                    &ctx.record(node).action,
                    Action::ObservedUnban(unban) if unban.observed_ban_ids.as_slice().contains(&ban)
                )
            })
    }

    /// Every channel, its settings and its access grants.
    fn add_channels(&mut self, ctx: &Ctx<'_>) {
        let graph = ctx.graph();
        let created: Vec<(RoomChannelId, NodeId)> = graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, record)| {
                record.verdict.is_effective() && matches!(record.action, Action::ChannelCreated(_))
            })
            .filter_map(|(node, record)| Some((record.channel()?, node)))
            .collect();
        for (channel, node) in created {
            let Action::ChannelCreated(creation) = &graph.nodes[node].action else {
                continue;
            };
            if self.channels.contains_key(&channel) {
                continue;
            }
            let field = |field| {
                SubjectId::of(&SubjectKey::ChannelField {
                    channel_id: channel,
                    field,
                })
            };
            let name = current(
                ctx,
                field(ChannelField::Name),
                |action| matches!(action, Action::ChannelUpdated(update) if update.name.is_some()),
            )
            .and_then(|node| match &graph.nodes[node].action {
                Action::ChannelUpdated(update) => update.name.clone(),
                _ => None,
            })
            .unwrap_or_else(|| creation.name.clone());
            let topic = current(
                ctx,
                field(ChannelField::Topic),
                |action| matches!(action, Action::ChannelUpdated(update) if update.topic.is_some()),
            )
            .and_then(|node| match &graph.nodes[node].action {
                Action::ChannelUpdated(update) => update.topic.clone(),
                _ => None,
            })
            .filter(|topic| !topic.as_str().is_empty());
            // Test round 1, T10: the creation's icon until an update sets or
            // clears it.
            let icon_update = current(
                ctx,
                field(ChannelField::Icon),
                |action| matches!(action, Action::ChannelUpdated(update) if update.icon.is_some()),
            );
            let icon = match icon_update.map(|node| &graph.nodes[node].action) {
                Some(Action::ChannelUpdated(update)) => update.icon.clone().flatten(),
                _ => creation.icon.clone(),
            };
            if let Some(placement) = current(ctx, field(ChannelField::Placement), |_| true)
                && let Action::ChannelPlacementSet(set) = &graph.nodes[placement].action
            {
                self.placements.insert(
                    channel,
                    ScopedChannelPlacement {
                        category_id: set.category_id,
                        order_key: set.order_key.clone(),
                    },
                );
            }
            let archived = effective_of(ctx, SubjectId::ChannelArchived(channel))
                .into_iter()
                .map(|archive| graph.nodes[archive].id())
                .min();
            self.channels.insert(
                channel,
                ScopedSpaceChannel {
                    operation_id: graph.nodes[node].id(),
                    name,
                    topic,
                    icon,
                    channel_type: creation.channel_type,
                    archived,
                },
            );
            for grant in ctx.bucket(Watch::AccessOf(channel)) {
                let record = &graph.nodes[*grant];
                let Action::ChannelAccessGranted(action) = &record.action else {
                    continue;
                };
                if !record.verdict.is_effective() {
                    continue;
                }
                if let RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } = action.grantee
                {
                    self.member_grants
                        .entry((channel, account_id))
                        .or_default()
                        .insert(membership_operation_id);
                }
                if ctx.access_live(channel, *grant) {
                    self.live_grants.entry(channel).or_default().insert(
                        record.id(),
                        LiveGrant {
                            grantee: action.grantee,
                            mode: action.mode,
                            history: action.history,
                            created_at_ms: record.body().created_at_ms,
                        },
                    );
                }
            }
        }
    }

    /// What every effective loss takes (today's `ScopedLossIndex`): a
    /// denial the incarnations it takes, a removal, deletion or reduction
    /// the incarnation of the grant it takes from, an access revocation, in
    /// its channel, the incarnations its grant reached -- never the
    /// owner's, which reads every channel whatever a grant says -- a device
    /// loss every incarnation of its account, and a transfer of the
    /// Space's ownership the incarnation it was owned under (plan slice
    /// S38). A role loss that takes no bit any channel judges, from a role
    /// no access grant names, takes nothing in a channel and is left out
    /// (P-SPACE-AUTHZ slice AZ1, [`Ctx::loss_reaches_channels`]): no channel
    /// waits on a record of it.
    fn add_takes(&mut self, ctx: &Ctx<'_>, chain: &[NodeId]) {
        let graph = ctx.graph();
        let grants_by_channel = self.live_grants_all(ctx);
        // A role an access grant names, revoked or not, gives its holders
        // access its loss takes.
        let access_roles: BTreeSet<RoomOperationId> = grants_by_channel
            .values()
            .flatten()
            .filter_map(|(_, grantee)| match grantee {
                RoomChannelAccessGrantee::Role { role_id } => Some(*role_id),
                _ => None,
            })
            .collect();
        let mut takes: BTreeMap<RoomOperationId, Takes> = BTreeMap::new();
        let mut take = |loss: NodeId, account: AccountId, incarnation: RoomOperationId| {
            takes
                .entry(graph.nodes[loss].id())
                .or_default()
                .accounts
                .entry(account)
                .or_default()
                .insert(incarnation);
        };
        for (account, incarnations) in &self.incarnations {
            for incarnation_id in incarnations {
                let Some(incarnation) = ctx.lookup(*incarnation_id) else {
                    continue;
                };
                for denial in ctx.lane_takers(*account, incarnation) {
                    take(denial, *account, *incarnation_id);
                }
                let assigned = ctx.bucket(Watch::AssignOf(*incarnation_id)).iter();
                let appointed = ctx.subject(SubjectId::Admin(*incarnation_id)).iter();
                for grant in assigned.chain(appointed).copied() {
                    let record = &graph.nodes[grant];
                    if !record.verdict.is_effective() {
                        continue;
                    }
                    let role = match &record.action {
                        Action::RoleAssigned(assignment)
                            if assignment.subject_account_id == *account =>
                        {
                            Some(assignment.role_id)
                        }
                        Action::AdminAppointed(appointment)
                            if appointment.subject_account_id == *account =>
                        {
                            None
                        }
                        _ => continue,
                    };
                    let reductions = role.map(|role| ctx.reductions(role)).unwrap_or_default();
                    let losses = ctx.grant_losses(grant, role, *account, incarnation, reductions);
                    for (loss, bits, _) in losses {
                        if ctx.loss_reaches_channels(role, bits, &access_roles) {
                            take(loss, *account, *incarnation_id);
                        }
                    }
                }
                for loss in ctx.bucket(Watch::DevicesOf(*account)) {
                    if graph.nodes[*loss].verdict.is_effective()
                        && matches!(graph.nodes[*loss].action, Action::DeviceRevoked(_))
                    {
                        take(*loss, *account, *incarnation_id);
                    }
                }
            }
        }
        for pair in chain.windows(2) {
            if let Some((account, membership)) = ownership_of(graph, pair[0]) {
                take(pair[1], account, membership);
            }
        }
        for (channel, grants) in &grants_by_channel {
            for (grant, grantee) in grants {
                let revocations = ctx.access_revocations(*channel, *grant);
                if revocations.is_empty() {
                    continue;
                }
                for (account, member) in &self.members {
                    if self.owner == Some(*account) {
                        continue;
                    }
                    let reached = match grantee {
                        RoomChannelAccessGrantee::Member {
                            account_id,
                            membership_operation_id,
                        } => (*account_id == *account).then_some(*membership_operation_id),
                        RoomChannelAccessGrantee::Role { role_id } => member
                            .roles
                            .contains_key(role_id)
                            .then_some(member.membership),
                        RoomChannelAccessGrantee::Everyone => Some(member.membership),
                    };
                    if let Some(incarnation) = reached {
                        for revocation in &revocations {
                            let entry = takes.entry(graph.nodes[*revocation].id()).or_default();
                            entry.channel = Some(*channel);
                            entry
                                .accounts
                                .entry(*account)
                                .or_default()
                                .insert(incarnation);
                        }
                    }
                }
            }
        }
        self.takes = takes;
    }

    /// Every effective access grant of every channel, revoked or not, with
    /// its grantee.
    fn live_grants_all(
        &self,
        ctx: &Ctx<'_>,
    ) -> BTreeMap<RoomChannelId, Vec<(NodeId, RoomChannelAccessGrantee)>> {
        let graph = ctx.graph();
        let mut grants: BTreeMap<RoomChannelId, Vec<(NodeId, RoomChannelAccessGrantee)>> =
            BTreeMap::new();
        for channel in self.channels.keys() {
            for grant in ctx.bucket(Watch::AccessOf(*channel)) {
                let record = &graph.nodes[*grant];
                if let Action::ChannelAccessGranted(action) = &record.action
                    && record.verdict.is_effective()
                {
                    grants
                        .entry(*channel)
                        .or_default()
                        .push((*grant, action.grantee));
                }
            }
        }
        grants
    }
}

/// Today's reads, from the subject model (see the module documentation):
/// each method answers as `ScopedSpaceState`'s namesake did.
impl GovernanceState {
    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    /// The Space's owner now: its founder, or the new owner the chain of
    /// transfers ends with (plan slice S38). `None` before genesis.
    #[must_use]
    pub fn owner_account_id(&self) -> Option<AccountId> {
        self.owner
    }

    /// The Space's current name, its genesis name while no rename stands.
    #[must_use]
    pub fn name(&self) -> Option<&RoomName> {
        self.name.as_ref()
    }

    /// Whether an effective `SPACE_ARCHIVED` deleted the Space, for good.
    #[must_use]
    pub fn is_archived(&self) -> bool {
        self.archived
    }

    /// Whether the Space holds a critical record this build cannot apply
    /// (P-FORWARD-COMPAT slice 4): it shows "Update to manage this Space" and
    /// writes no governance here beyond its own membership, while reading and
    /// posting go on under the state it knows.
    #[must_use]
    pub fn update_required(&self) -> bool {
        self.update_required
    }

    #[must_use]
    pub fn default_member_permissions(&self) -> Option<RoomPermissions> {
        self.genesis
            .as_ref()
            .map(|genesis| genesis.default_member_permissions)
    }

    #[must_use]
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

    /// Every account that ever joined: the founder, and every account an
    /// admitted acceptance of its own names, with effect or without, ended
    /// or not -- what tells a removed member from an account this device
    /// never saw join.
    #[must_use]
    pub fn joined_accounts(&self) -> BTreeSet<AccountId> {
        self.founders.values().copied().collect()
    }

    /// Every current member and its current incarnation, ascending by
    /// account.
    pub fn members(&self) -> impl Iterator<Item = (AccountId, RoomOperationId)> + '_ {
        self.members
            .iter()
            .map(|(account_id, member)| (*account_id, member.membership))
    }

    /// Whether an effective ban no effective unban lifted holds the account.
    #[must_use]
    pub fn is_banned(&self, account_id: AccountId) -> bool {
        self.bans.contains_key(&account_id)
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

    /// The effective device loss `loss_operation_id` names, if any.
    #[must_use]
    pub fn device_loss(&self, loss_operation_id: RoomOperationId) -> Option<&GovernanceDeviceLoss> {
        self.device_losses.get(&loss_operation_id)
    }

    /// Every effective device loss, ascending by id.
    pub fn device_losses(
        &self,
    ) -> impl Iterator<Item = (RoomOperationId, &GovernanceDeviceLoss)> + '_ {
        self.device_losses
            .iter()
            .map(|(loss_id, loss)| (*loss_id, loss))
    }

    /// Whether an effective loss revoked `account_id`'s device `device_id`
    /// at `device_generation`.
    #[must_use]
    pub fn device_lost(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> bool {
        self.device_losses.values().any(|loss| {
            loss.subject_account_id == account_id
                && loss.device_id == device_id
                && loss.device_generation == device_generation
        })
    }

    /// `channel_id`'s effective records of the loss `revocation_id` for
    /// `subject_account_id`, intersected, once one stands.
    #[must_use]
    pub fn revocation_record(
        &self,
        revocation_id: RoomOperationId,
        channel_id: RoomChannelId,
        subject_account_id: AccountId,
    ) -> Option<&GovernanceLossRecord> {
        self.records
            .get(&(revocation_id, channel_id, subject_account_id))
    }

    /// Every loss that takes something of a subject holding a chain in
    /// `channel_id` but has no effective record there yet, as (loss,
    /// subject) pairs ascending (today's `unrecorded_losses_among`): a lane
    /// of an incarnation it takes that an effective member grant there
    /// names or that `content_lanes` lists, or the subject's own chain in
    /// the channel's authority scope. An access revocation is a loss in its
    /// own channel only.
    #[must_use]
    pub fn unrecorded_losses_among(
        &self,
        channel_id: RoomChannelId,
        content_lanes: &BTreeSet<(AccountId, RoomOperationId)>,
    ) -> BTreeSet<(RoomOperationId, AccountId)> {
        let mut unrecorded = BTreeSet::new();
        for (loss_id, takes) in &self.takes {
            // A statement-free loss takes from a channel's operations by
            // their anchors, and waits on no record (P-SPACE-AUTHZ).
            if takes.channel.is_some_and(|channel| channel != channel_id)
                || self.view.statement_free(*loss_id)
            {
                continue;
            }
            for (account_id, taken) in &takes.accounts {
                if taken.is_empty()
                    || self
                        .records
                        .contains_key(&(*loss_id, channel_id, *account_id))
                {
                    continue;
                }
                let granted = self.member_grants.get(&(channel_id, *account_id));
                let cuts_lane = taken.iter().any(|incarnation| {
                    granted.is_some_and(|granted| granted.contains(incarnation))
                        || content_lanes.contains(&(*account_id, *incarnation))
                });
                let authors = self
                    .channel_authors
                    .get(&channel_id)
                    .is_some_and(|authors| authors.contains(account_id));
                if cuts_lane || authors {
                    unrecorded.insert((*loss_id, *account_id));
                }
            }
        }
        unrecorded
    }

    /// Every account the effective loss `revocation_id` takes something
    /// from.
    #[must_use]
    pub fn loss_subjects(&self, revocation_id: RoomOperationId) -> BTreeSet<AccountId> {
        self.takes
            .get(&revocation_id)
            .into_iter()
            .flat_map(|takes| takes.accounts.iter())
            .filter(|(_, taken)| !taken.is_empty())
            .map(|(account_id, _)| *account_id)
            .collect()
    }

    /// The incarnations of `subject_account_id` whose standing the loss
    /// `revocation_id` takes; empty when it takes nothing of it.
    #[must_use]
    pub fn loss_incarnations(
        &self,
        revocation_id: RoomOperationId,
        subject_account_id: AccountId,
    ) -> BTreeSet<RoomOperationId> {
        self.takes
            .get(&revocation_id)
            .and_then(|takes| takes.accounts.get(&subject_account_id))
            .cloned()
            .unwrap_or_default()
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
        self.takes
            .iter()
            .filter(move |(_, takes)| {
                takes.channel.is_none_or(|channel| channel == channel_id)
                    && takes
                        .accounts
                        .get(&account_id)
                        .is_some_and(|taken| !taken.is_empty())
            })
            .map(|(loss_id, _)| *loss_id)
    }

    /// The account's current permission mask: every assignable bit for the
    /// owner and an Admin, else the default mask with its roles' masks.
    #[must_use]
    pub fn permission_of(&self, account_id: AccountId) -> Option<RoomPermissions> {
        self.genesis.as_ref()?;
        self.members
            .get(&account_id)
            .map(|member| member.permissions)
    }

    /// Whether the account is a current member with a standing Admin
    /// appointment of its current incarnation.
    #[must_use]
    pub fn is_admin(&self, account_id: AccountId) -> bool {
        self.members
            .get(&account_id)
            .is_some_and(|member| member.admin)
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
    /// predating a denial of it its read had not seen (`add_open_invites`).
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

    #[must_use]
    pub fn channel_type(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channels
            .get(&channel_id)
            .map(|channel| channel.channel_type)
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
    /// deleted Space, and an account without access or `join_voice`.
    #[must_use]
    pub fn voice_standing(
        &self,
        account_id: AccountId,
        channel_id: RoomChannelId,
    ) -> Option<ScopedVoiceStanding> {
        if self.channel_type(channel_id)? != RoomChannelType::VOICE
            || self.is_archived()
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

    /// Every current member with access to the channel now.
    #[must_use]
    pub fn channel_readers(&self, channel_id: RoomChannelId) -> BTreeSet<AccountId> {
        self.members
            .keys()
            .copied()
            .filter(|account_id| self.channel_access(*account_id, channel_id).is_some())
            .collect()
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

    /// The channel's current epoch: of its effective announcements, the
    /// highest number, then the greatest operation id.
    #[must_use]
    pub fn channel_key_epoch(&self, channel_id: RoomChannelId) -> Option<&ScopedChannelKeyEpoch> {
        let epoch_id = self.current_epochs.get(&channel_id)?;
        self.epochs.get(epoch_id)
    }

    /// One effective epoch of `channel_id` by its id, current or not.
    #[must_use]
    pub fn channel_key_epoch_by_id(
        &self,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Option<&ScopedChannelKeyEpoch> {
        self.epochs
            .get(&epoch_id)
            .filter(|epoch| epoch.epoch_id_body.channel_id == channel_id)
    }

    /// How `epoch_id` stands for content of `channel_id` binding it: `Admit`
    /// for an effective epoch of the channel, `Reject(ChannelKeyEpochMismatch)`
    /// for another channel's, `NoEffect(IneffectiveReference)` when only an
    /// announcement without effect announced it, `Pending` while none did.
    #[must_use]
    pub fn channel_key_epoch_verdict(
        &self,
        channel_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> ScopedAuthorization {
        let mismatch = ScopedAuthorization::Reject(ScopedRejectReason::ChannelKeyEpochMismatch);
        if let Some(epoch) = self.epochs.get(&epoch_id) {
            return if epoch.epoch_id_body.channel_id == channel_id {
                ScopedAuthorization::Admit
            } else {
                mismatch
            };
        }
        match self.ineffective_epochs.get(&epoch_id) {
            Some(channel) if *channel != channel_id => mismatch,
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
        self.epochs
            .values()
            .filter(move |epoch| epoch.epoch_id_body.channel_id == channel_id)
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

    /// The Space's current join policy, `INVITE_ONLY` until one is set.
    #[must_use]
    pub fn join_policy(&self) -> RoomScopedJoinPolicy {
        self.join_policy
            .map_or(RoomScopedJoinPolicy::INVITE_ONLY, |(_, policy)| policy)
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

    /// The account's live mailbox route: its current incarnation's current
    /// route.
    #[must_use]
    pub fn mailbox_route(&self, account_id: AccountId) -> Option<&ScopedSpaceMailboxRoute> {
        let membership = self.membership(account_id)?;
        self.routes.get(&(account_id, membership))
    }

    /// Every current member's live mailbox route, ascending by account.
    pub fn mailbox_routes(
        &self,
    ) -> impl Iterator<Item = (AccountId, &ScopedSpaceMailboxRoute)> + '_ {
        self.members.iter().filter_map(|(account_id, member)| {
            let route = self.routes.get(&(*account_id, member.membership))?;
            Some((*account_id, route))
        })
    }

    /// Every live pin of the channel, as (pin, pinned message create),
    /// ascending by pin: an effective pin no effective unpin names.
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
            .is_some_and(|approved| approved.contains(&revision_operation_id))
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

    fn default_mask(&self) -> RoomPermissions {
        self.view.default_mask()
    }

    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.view.channel_kind(channel_id)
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

    fn account_device_losses(
        &self,
        account_id: AccountId,
    ) -> impl Iterator<Item = (RoomOperationId, DeviceId, u32)> {
        self.view.account_device_losses(account_id)
    }

    fn statement(
        &self,
        loss_id: RoomOperationId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<&ScopedChainCutoffs> {
        self.view.statement(loss_id, channel_id, account_id)
    }

    fn statement_free(&self, loss_id: RoomOperationId) -> bool {
        self.view.statement_free(loss_id)
    }
}
