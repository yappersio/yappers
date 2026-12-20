//! The header an honest author signs (ADR 0055 plan slice S46m): for a
//! GOVERNANCE record about to be signed, the subjects its kind writes and
//! reads by the `subject` module's convention, each superseding or naming
//! as seen the subject's heads this device holds, and its named authority --
//! the author's ownership, or its incarnation and the sources of its bits
//! and, in a channel, its access. Each device derives the subject's clock
//! from those heads (design note 25, W2).
//!
//! Every stored record of the record's scope lies in its causal past, since
//! an author names the scope's heads as its causal parents; so do the
//! records of its own batch authored before it, which its author inserted
//! first. Only records stored here, admitted or held, are named: a record
//! still waiting may never be stored, and naming it would leave every peer
//! waiting on it.

use std::collections::BTreeMap;

use hub_core::{
    bounded::BoundedVec,
    channel_key_epoch::derive_channel_key_epoch_id,
    codec::OpaqueExtensions,
    ids::{AccountId, ChainRef, DeviceId, RoomOperationId},
    limits::GOVERNANCE_NAMED_IDS,
    room_category::derive_room_category_id,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee},
    room_scoped_governance::{
        ChannelField, GovernanceHeader, SpaceField, SubjectKey, SubjectRead, SubjectWrite,
    },
};

use super::{
    GovernanceEvaluator, GovernanceVerdict,
    cuts::ownership_of,
    graph::{NodeId, Watch},
    rules::Ctx,
    state::conflict_key,
    subject::SubjectId,
};

/// A GOVERNANCE record its author is about to sign (ADR 0055 plan slice
/// S46m): everything [`GovernanceEvaluator::draft_header`] reads of it
/// besides its action.
#[derive(Clone, Copy, Debug)]
pub struct GovernanceDraft<'a> {
    pub scope: RoomScopeIdBody,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
    pub author_seq: u64,
    pub action: &'a Action,
}

/// Why [`GovernanceEvaluator::draft_header`] has no header to give.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceDraftError {
    /// The action names a record this device does not hold, whose subject
    /// its header would have to name.
    #[error("the governance action names a record this device does not hold")]
    UnknownReference,
    /// The author's chain reference, a channel's or an epoch's or
    /// category's id does not derive.
    #[error("the governance record's subjects do not derive")]
    Underivable,
}

/// The subjects `draft` writes by the `subject` module's convention, but
/// for one its own id keys (see `super::input`).
fn draft_writes(
    ctx: &Ctx<'_>,
    draft: &GovernanceDraft<'_>,
) -> Result<Vec<SubjectKey>, GovernanceDraftError> {
    let channel = draft.scope.channel_id;
    let in_channel = || channel.ok_or(GovernanceDraftError::Underivable);
    let named = |operation_id: RoomOperationId| {
        ctx.lookup(operation_id)
            .map(|node| &ctx.record(node).action)
            .ok_or(GovernanceDraftError::UnknownReference)
    };
    let writes = match draft.action {
        Action::SpaceCreated(_) => vec![SubjectKey::Space],
        Action::ChannelCreated(_) => vec![SubjectKey::Channel(in_channel()?)],
        Action::RoleDefined(_)
        | Action::JoinLinkCreated(_)
        | Action::SpaceSoundAdded(_)
        | Action::ThreadCreated(_) => Vec::new(),
        // 6e E1: an invite through a limited link writes the link's subject.
        Action::TargetInviteCreated(invite) => match invite.ext.link {
            Some(link) if super::subject::limited_link(named(link)?) => {
                vec![SubjectKey::JoinLink(link)]
            }
            _ => Vec::new(),
        },
        Action::JoinLinkRevoked(revocation) => {
            vec![SubjectKey::JoinLink(revocation.link_operation_id)]
        }
        Action::TargetInviteAccepted(acceptance) => vec![
            SubjectKey::Member(acceptance.target_account_id),
            SubjectKey::Invite(acceptance.invite_operation_id),
        ],
        Action::TargetInviteCancelled(cancellation) => {
            vec![SubjectKey::Invite(cancellation.invite_operation_id)]
        }
        Action::ChannelAccessGranted(grant) => vec![SubjectKey::Access {
            channel_id: in_channel()?,
            grantee: grant.grantee,
        }],
        Action::ChannelAccessRevoked(revocation) => match named(revocation.grant_operation_id)? {
            Action::ChannelAccessGranted(grant) => vec![SubjectKey::Access {
                channel_id: in_channel()?,
                grantee: grant.grantee,
            }],
            _ => return Err(GovernanceDraftError::UnknownReference),
        },
        // P-KEY-BUNDLE: the epoch's line, a channel's or the Space's.
        Action::ChannelKeyEpoch(announcement) => vec![SubjectKey::Epoch {
            channel_id: announcement.epoch.channel_id,
            epoch_id: derive_channel_key_epoch_id(&announcement.epoch)
                .map_err(|_| GovernanceDraftError::Underivable)?,
        }],
        Action::CategoryCreated(creation) => vec![SubjectKey::Category(
            derive_room_category_id(&creation.category)
                .map_err(|_| GovernanceDraftError::Underivable)?,
        )],
        Action::CategoryUpdated(update) => vec![SubjectKey::Category(update.category_id)],
        Action::CategoryArchived(archive) => vec![SubjectKey::Category(archive.category_id)],
        Action::ChannelPlacementSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::Placement,
        }],
        Action::SpaceAvatarSet(_) => vec![SubjectKey::SpaceField(SpaceField::Avatar)],
        Action::SpaceJoinPolicySet(_) => vec![SubjectKey::SpaceField(SpaceField::JoinPolicy)],
        Action::SpaceInfrastructureSet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::Infrastructure)]
        }
        Action::SpaceHistoryPolicySet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::HistoryPolicy)]
        }
        Action::SpaceUpdated(update) => {
            let mut writes = Vec::new();
            if update.name.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Name));
            }
            if update.description.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Description));
            }
            if update.ext.giphy_rating.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::GiphyRating));
            }
            if update.ext.banner.is_some() {
                writes.push(SubjectKey::SpaceField(SpaceField::Banner));
            }
            writes
        }
        Action::ChannelUpdated(update) => {
            let channel_id = in_channel()?;
            let mut writes = Vec::new();
            if update.name.is_some() {
                writes.push(SubjectKey::ChannelField {
                    channel_id,
                    field: ChannelField::Name,
                });
            }
            if update.topic.is_some() {
                writes.push(SubjectKey::ChannelField {
                    channel_id,
                    field: ChannelField::Topic,
                });
            }
            if update.icon.is_some() {
                writes.push(SubjectKey::ChannelField {
                    channel_id,
                    field: ChannelField::Icon,
                });
            }
            if update.ext.chat.is_some() {
                writes.push(SubjectKey::ChannelField {
                    channel_id,
                    field: ChannelField::Chat,
                });
            }
            if update.ext.cover.is_some() {
                writes.push(SubjectKey::ChannelField {
                    channel_id,
                    field: ChannelField::Cover,
                });
            }
            writes
        }
        Action::ChannelArchived(_) => vec![SubjectKey::ChannelArchived(in_channel()?)],
        Action::SpaceArchived(_) => vec![SubjectKey::SpaceArchived],
        Action::MessagePinned(pin) => vec![SubjectKey::Pin {
            channel_id: in_channel()?,
            message_create_operation_id: pin.message_create_operation_id,
        }],
        Action::MessageUnpinned(unpin) => match named(unpin.pin_operation_id)? {
            Action::MessagePinned(pin) => vec![SubjectKey::Pin {
                channel_id: in_channel()?,
                message_create_operation_id: pin.message_create_operation_id,
            }],
            _ => return Err(GovernanceDraftError::UnknownReference),
        },
        Action::Denial(denial) => vec![SubjectKey::Member(denial.subject_account_id)],
        Action::ObservedUnban(unban) => vec![SubjectKey::Member(unban.subject_account_id)],
        Action::DevicePastFixed(fix) => vec![SubjectKey::DevicePast {
            account_id: fix.subject_account_id,
            device_id: fix.device_id,
            device_generation: fix.device_generation,
        }],
        Action::RoleUpdated(update) => vec![SubjectKey::Role(update.role_id)],
        Action::RoleDeleted(deletion) => vec![SubjectKey::Role(deletion.role_id)],
        Action::RoleAssigned(assignment) => vec![SubjectKey::Assign {
            membership_operation_id: assignment.subject_membership_operation_id,
            role_id: assignment.role_id,
        }],
        Action::RoleUnassigned(unassignment) => {
            match named(unassignment.assignment_operation_id)? {
                Action::RoleAssigned(assignment) => vec![SubjectKey::Assign {
                    membership_operation_id: assignment.subject_membership_operation_id,
                    role_id: assignment.role_id,
                }],
                _ => return Err(GovernanceDraftError::UnknownReference),
            }
        }
        Action::AdminAppointed(appointment) => vec![SubjectKey::Admin(
            appointment.subject_membership_operation_id,
        )],
        Action::AdminRemoved(removal) => match named(removal.appointment_operation_id)? {
            Action::AdminAppointed(appointment) => vec![SubjectKey::Admin(
                appointment.subject_membership_operation_id,
            )],
            _ => return Err(GovernanceDraftError::UnknownReference),
        },
        Action::OwnershipOffered(_)
        | Action::OwnershipAccepted(_)
        | Action::OwnershipOfferClosed(_) => vec![SubjectKey::SpaceField(SpaceField::Owner)],
        Action::WordFilterSet(_) => vec![SubjectKey::SpaceField(SpaceField::WordFilter)],
        Action::WordFilterEntriesSet(set) => vec![SubjectKey::WordFilterPage(set.page)],
        Action::AutoModSet(_) => vec![SubjectKey::SpaceField(SpaceField::AutoMod)],
        Action::AutoModLinkDomainsSet(set) => {
            vec![SubjectKey::AutoModDomainPage(set.page)]
        }
        Action::MessageApproved(approval) => vec![SubjectKey::Approval {
            channel_id: in_channel()?,
            revision_operation_id: approval.revision_operation_id,
        }],
        Action::SpaceEveryonePermissionsSet(_) => vec![SubjectKey::Everyone],
        Action::ChannelPermissionOverrideSet(action) => vec![SubjectKey::PermissionOverride {
            channel_id: in_channel()?,
            target: action.target,
        }],
        Action::CategoryPermissionOverrideSet(action) => {
            vec![SubjectKey::CategoryPermissionOverride {
                category_id: action.category_id,
                target: action.target,
            }]
        }
        Action::ChannelPermissionSyncSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::PermissionSync,
        }],
        Action::GovernanceCheckpoint(_) => vec![super::subject::checkpoint_subject(channel)],
        Action::MemberPurged(_)
        | Action::ContentPruned(_)
        | Action::LossVoided(_)
        | Action::MemberTimedOut(_)
        | Action::CreationBucketOpened(_) => Vec::new(),
        Action::ChannelSlowModeSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::SlowMode,
        }],
        Action::ChannelAppSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::App,
        }],
        Action::NewMemberWaitSet(_) => vec![SubjectKey::SpaceField(SpaceField::NewMemberWait)],
        Action::SpaceJoinGuardSet(_) => vec![SubjectKey::SpaceField(SpaceField::JoinGuard)],
        Action::OnboardingSet(_) => vec![SubjectKey::SpaceField(SpaceField::Onboarding)],
        Action::OnboardingAccepted(accepted) => {
            vec![SubjectKey::Onboarded(accepted.membership_operation_id)]
        }
        Action::SpaceSoundUpdated(update) => vec![SubjectKey::Sound(update.sound_id)],
        Action::SpaceSoundRemoved(removal) => vec![SubjectKey::Sound(removal.sound_id)],
        Action::SpacePersonalSoundsSet(_) => {
            vec![SubjectKey::SpaceField(SpaceField::PersonalSounds)]
        }
        Action::ThreadUpdated(update) => vec![SubjectKey::Thread(update.thread_id)],
        Action::ForumTagsSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::ForumTags,
        }],
        // A build never authors what it does not know.
        Action::Unknown(_) => return Err(GovernanceDraftError::Underivable),
    };
    Ok(writes)
}

/// The heads of `subject` this device holds in `scope`: its present records
/// there that are admitted or held and that no other such record had seen,
/// ascending by id, at most `limit`. When there are more, those in force come
/// first, the one that stands now before the rest, and then the latest
/// signed: a header leaves what it does not name concurrent, and a setting
/// left concurrent may still win over the one that meant to replace it.
/// Records without effect, which any member can sign, thus never push the
/// standing one out.
pub(super) fn subject_heads(
    ctx: &Ctx<'_>,
    subject: SubjectId,
    scope: &RoomScopeIdBody,
    limit: usize,
) -> Vec<NodeId> {
    let graph = ctx.graph();
    let stored: Vec<NodeId> = ctx
        .bucket(Watch::Subject(subject))
        .iter()
        .copied()
        .filter(|node| {
            let record = &graph.nodes[*node];
            let verdict = &record.verdict;
            record.body().scope == *scope
                && (verdict.is_admitted() || *verdict == GovernanceVerdict::Held)
        })
        .collect();
    // A checkpoint's clock is its own dot alone, so a dominator is read from
    // the causal past, not a clock: keep the pairwise scan for it. A write's
    // dominator must hold its dot, so only a version whose clock for the
    // record's chain reaches its sequence can be one: index the stored clocks
    // by chain once per draft instead of comparing every pair.
    if super::subject::is_checkpoint_subject(subject, scope.channel_id) {
        return stored
            .iter()
            .copied()
            .filter(|node| {
                !stored
                    .iter()
                    .any(|other| other != node && ctx.dominates(*other, subject, *node))
            })
            .collect();
    }
    let mut heads = undominated(ctx, subject, &stored);
    if heads.len() > limit {
        heads.sort_by_key(|node| {
            let record = &graph.nodes[*node];
            std::cmp::Reverse((record.body().created_at_ms, record.id()))
        });
        let effective: Vec<NodeId> = stored
            .iter()
            .copied()
            .filter(|node| graph.nodes[*node].verdict.is_effective())
            .collect();
        let mut named = undominated(ctx, subject, &effective);
        named.sort_by_key(|node| std::cmp::Reverse(conflict_key(ctx, *node)));
        named.truncate(limit);
        for head in heads {
            if named.len() == limit {
                break;
            }
            if !named.contains(&head) {
                named.push(head);
            }
        }
        heads = named;
    }
    heads.sort_by_key(|node| graph.nodes[*node].id());
    heads
}

/// Of `records`, which write `subject`, those no other one of them had seen.
fn undominated(ctx: &Ctx<'_>, subject: SubjectId, records: &[NodeId]) -> Vec<NodeId> {
    let graph = ctx.graph();
    let mut by_chain: BTreeMap<ChainRef, Vec<(u64, NodeId)>> = BTreeMap::new();
    for node in records {
        if let Some(clock) = super::subject::derived_clock(graph, *node, subject) {
            for (chain, seq) in clock.entries() {
                by_chain.entry(chain).or_default().push((seq, *node));
            }
        }
    }
    for entries in by_chain.values_mut() {
        entries.sort_unstable_by_key(|(seq, _)| std::cmp::Reverse(*seq));
    }
    records
        .iter()
        .copied()
        .filter(|node| {
            let record = &graph.nodes[*node];
            let chain = graph.chains[record.chain].chain_ref;
            let seq = record.seq();
            !by_chain.get(&chain).is_some_and(|entries| {
                entries.iter().any(|(at, other)| {
                    *at >= seq && other != node && ctx.dominates(*other, subject, *node)
                })
            })
        })
        .collect()
}

/// [`subject_heads`] before it tried the direct namers first: the whole-bucket
/// scan, kept as the test oracle.
#[cfg(test)]
pub(super) fn subject_heads_pairwise(
    ctx: &Ctx<'_>,
    subject: SubjectId,
    scope: &RoomScopeIdBody,
    limit: usize,
) -> Vec<NodeId> {
    let graph = ctx.graph();
    let stored: Vec<NodeId> = ctx
        .bucket(Watch::Subject(subject))
        .iter()
        .copied()
        .filter(|node| {
            let record = &graph.nodes[*node];
            let verdict = &record.verdict;
            record.body().scope == *scope
                && (verdict.is_admitted() || *verdict == GovernanceVerdict::Held)
        })
        .collect();
    let mut heads: Vec<NodeId> = stored
        .iter()
        .copied()
        .filter(|node| {
            !stored
                .iter()
                .any(|other| other != node && ctx.dominates(*other, subject, *node))
        })
        .collect();
    heads.sort_by_key(|node| {
        let record = &graph.nodes[*node];
        std::cmp::Reverse((record.body().created_at_ms, record.id()))
    });
    heads.truncate(limit);
    heads.sort_by_key(|node| graph.nodes[*node].id());
    heads
}

/// Test-only access to the pairwise head answer, for the equality test.
#[cfg(test)]
impl GovernanceEvaluator {
    /// The pairwise heads of `subject` in `scope`, ascending by id.
    pub(crate) fn subject_heads_pairwise(
        &self,
        subject: &SubjectKey,
        scope: &RoomScopeIdBody,
    ) -> Vec<RoomOperationId> {
        let ctx = self.quiet();
        let id = SubjectId::of(subject);
        let mut heads: Vec<RoomOperationId> = subject_heads_pairwise(&ctx, id, scope, usize::MAX)
            .into_iter()
            .map(|node| self.graph.nodes[node].id())
            .collect();
        heads.sort_unstable();
        heads
    }
}

/// The ids of `nodes`, ascending: a header's canonical named set.
fn ids_of(ctx: &Ctx<'_>, nodes: &[NodeId]) -> BoundedVec<RoomOperationId, GOVERNANCE_NAMED_IDS> {
    let mut ids: Vec<RoomOperationId> = nodes.iter().map(|node| ctx.record(*node).id()).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.truncate(GOVERNANCE_NAMED_IDS);
    BoundedVec::new(ids).expect("truncated to GOVERNANCE_NAMED_IDS")
}

impl GovernanceEvaluator {
    /// ADR 0066 section 7 (review G2): the latest signed time among the
    /// records a loss with `header` and `action` names -- the versions it
    /// supersedes, what it read, its named authority, the records its action
    /// references -- and the `anchor` heads, as this device holds them. An
    /// honest author dates the loss no earlier than that, less the slack,
    /// which every member refuses otherwise.
    #[must_use]
    pub fn named_signed_at(
        &self,
        header: &GovernanceHeader,
        action: &Action,
        anchor: &[RoomOperationId],
    ) -> Option<u64> {
        let mut named = super::subject::action_references(action);
        for write in header.writes.as_slice() {
            named.extend(write.supersedes.as_slice().iter().copied());
        }
        for read in header.reads.as_slice() {
            named.extend(read.seen.as_slice().iter().copied());
        }
        named.extend(header.authority.as_slice().iter().copied());
        named.extend(anchor.iter().copied());
        named
            .into_iter()
            .filter_map(|id| match self.graph.get(id) {
                Some(node) => Some(self.graph.nodes[node].body().created_at_ms),
                None => self.graph.stubs.get(&id).map(|stub| stub.created_at_ms),
            })
            .max()
    }

    /// The header an honest author signs `draft` with (see the module
    /// documentation): the subjects its kind writes, each superseding the
    /// heads of it this device holds; the subjects it reads, each naming those
    /// heads as seen; and its named authority. A write the record founds under
    /// its own id is left out; the receiver restores it
    /// (`GovernanceInput::from_operation`).
    pub fn draft_header(
        &self,
        draft: &GovernanceDraft<'_>,
    ) -> Result<GovernanceHeader, GovernanceDraftError> {
        let ctx = self.quiet();
        if let Action::TargetInviteAccepted(acceptance) = draft.action {
            let invite = ctx
                .lookup(acceptance.invite_operation_id)
                .ok_or(GovernanceDraftError::UnknownReference)?;
            let invite = ctx.record(invite);
            return acceptance_header(acceptance.invite_operation_id, &invite.header, draft);
        }
        let authority = draft_authority(&ctx, draft);
        let first = authority.first().copied();
        let writes = draft_writes(&ctx, draft)?;
        let reads = draft_reads(&ctx, draft, first)?;
        let mut written = Vec::with_capacity(writes.len());
        for subject in writes {
            let id = SubjectId::of(&subject);
            let heads = subject_heads(&ctx, id, &draft.scope, GOVERNANCE_NAMED_IDS);
            written.push(SubjectWrite {
                subject,
                supersedes: ids_of(&ctx, &heads),
            });
        }
        let mut read = Vec::with_capacity(reads.len());
        for subject in reads {
            let id = SubjectId::of(&subject);
            let heads = subject_heads(&ctx, id, &draft.scope, GOVERNANCE_NAMED_IDS);
            read.push(SubjectRead {
                subject,
                seen: ids_of(&ctx, &heads),
            });
        }
        Ok(GovernanceHeader {
            writes: BoundedVec::new(written).map_err(|_| GovernanceDraftError::Underivable)?,
            reads: BoundedVec::new(read).map_err(|_| GovernanceDraftError::Underivable)?,
            authority: BoundedVec::new(authority).map_err(|_| GovernanceDraftError::Underivable)?,
            ext: OpaqueExtensions::empty(),
        })
    }
}

/// The subjects `draft`'s kind reads (the `subject` module's convention):
/// an invite its target's membership and the Space's history policy, and
/// an unlimited join link's subject when minted through one; a
/// denial the Admin class of the incarnation it ends, or of its subject's
/// current or latest one, and a purge (P-MODERATION-SCALE) that of its
/// subject's current or latest one; a role update by a member its own assignment of
/// the role; an assignment the role, its subject's Admin class and the
/// Space's owner (plan slice S38); an unassignment its subject's Admin
/// class.
fn draft_reads(
    ctx: &Ctx<'_>,
    draft: &GovernanceDraft<'_>,
    authority: Option<RoomOperationId>,
) -> Result<Vec<SubjectKey>, GovernanceDraftError> {
    let reads = match draft.action {
        Action::ChannelKeyEpoch(epoch) => epoch
            .ext
            .audience
            .filter(|b| b.operation.is_some())
            .map(|b| SubjectKey::Epoch {
                channel_id: b.channel,
                epoch_id: b.epoch,
            })
            .into_iter()
            .collect(),
        Action::TargetInviteCreated(invite) => {
            let mut reads = vec![
                SubjectKey::Member(invite.target_account_id),
                SubjectKey::SpaceField(SpaceField::HistoryPolicy),
            ];
            // 6e E1: an invite through an unlimited link reads the link's
            // subject, its creation and revocations, without writing it.
            if let Some(link) = invite.ext.link {
                let node = ctx
                    .lookup(link)
                    .ok_or(GovernanceDraftError::UnknownReference)?;
                if !super::subject::limited_link(&ctx.record(node).action) {
                    reads.push(SubjectKey::JoinLink(link));
                }
            }
            reads
        }
        Action::Denial(denial) => {
            let membership = denial
                .grant_operation_id
                .or_else(|| latest_membership(ctx, denial.subject_account_id));
            membership.map(SubjectKey::Admin).into_iter().collect()
        }
        Action::MemberPurged(purge) => latest_membership(ctx, purge.subject_account_id)
            .map(SubjectKey::Admin)
            .into_iter()
            .collect(),
        Action::MemberTimedOut(timeout) => latest_membership(ctx, timeout.subject_account_id)
            .map(SubjectKey::Admin)
            .into_iter()
            .collect(),
        Action::RoleUpdated(update) => {
            let incarnation = authority.filter(|first| {
                ctx.lookup(*first)
                    .and_then(|node| ownership_of(ctx.graph(), node))
                    .is_none_or(|(owner, _)| owner != draft.author_account_id)
            });
            incarnation
                .map(|membership_operation_id| SubjectKey::Assign {
                    membership_operation_id,
                    role_id: update.role_id,
                })
                .into_iter()
                .collect()
        }
        Action::ChannelPermissionOverrideSet(action) => match action.target {
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role { role_id } => {
                vec![SubjectKey::Role(role_id)]
            }
            _ => Vec::new(),
        },
        Action::CategoryPermissionOverrideSet(action) => match action.target {
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role { role_id } => {
                vec![SubjectKey::Role(role_id)]
            }
            _ => Vec::new(),
        },
        Action::RoleAssigned(assignment) => vec![
            SubjectKey::Role(assignment.role_id),
            SubjectKey::Admin(assignment.subject_membership_operation_id),
            SubjectKey::SpaceField(SpaceField::Owner),
        ],
        Action::RoleUnassigned(unassignment) => {
            let node = ctx
                .lookup(unassignment.assignment_operation_id)
                .ok_or(GovernanceDraftError::UnknownReference)?;
            match &ctx.record(node).action {
                Action::RoleAssigned(assignment) => vec![SubjectKey::Admin(
                    assignment.subject_membership_operation_id,
                )],
                _ => return Err(GovernanceDraftError::UnknownReference),
            }
        }
        _ => Vec::new(),
    };
    Ok(reads)
}

/// `account`'s current membership incarnation, or else its latest one.
fn latest_membership(ctx: &Ctx<'_>, account: AccountId) -> Option<RoomOperationId> {
    ctx.current_membership(account)
        .or_else(|| {
            ctx.incarnations(account).into_iter().max_by_key(|node| {
                let record = ctx.record(*node);
                (record.body().created_at_ms, record.id())
            })
        })
        .map(|node| ctx.record(node).id())
}

/// The header of an acceptance of the invite `invite_id`, whose restored
/// header this is, signed as `draft` (ADR 0055 design section 3.1.9): it
/// names the invite as its authority, the right it acts under; supersedes the
/// invite's creation in `INVITE(invite)`; and supersedes in `MEMBER(target)`
/// the heads the invite read of it. A joiner holds the invite before it holds
/// any other record of the Space, and this reads nothing else.
pub fn acceptance_header(
    invite_id: RoomOperationId,
    invite_header: &GovernanceHeader,
    draft: &GovernanceDraft<'_>,
) -> Result<GovernanceHeader, GovernanceDraftError> {
    let Action::TargetInviteAccepted(acceptance) = draft.action else {
        return Err(GovernanceDraftError::UnknownReference);
    };
    let member = SubjectKey::Member(acceptance.target_account_id);
    let seen = invite_header
        .reads
        .as_slice()
        .iter()
        .find(|read| read.subject == member)
        .map(|read| read.seen.as_slice().to_vec())
        .unwrap_or_default();
    let writes = vec![
        SubjectWrite {
            subject: member,
            supersedes: BoundedVec::new(seen).map_err(|_| GovernanceDraftError::Underivable)?,
        },
        SubjectWrite {
            subject: SubjectKey::Invite(invite_id),
            supersedes: BoundedVec::new(vec![invite_id])
                .map_err(|_| GovernanceDraftError::Underivable)?,
        },
    ];
    Ok(GovernanceHeader {
        writes: BoundedVec::new(writes).map_err(|_| GovernanceDraftError::Underivable)?,
        reads: BoundedVec::new(Vec::new()).map_err(|_| GovernanceDraftError::Underivable)?,
        authority: BoundedVec::new(vec![invite_id])
            .map_err(|_| GovernanceDraftError::Underivable)?,
        ext: OpaqueExtensions::empty(),
    })
}

/// Whether `draft` needs no standing of its author at all: a sibling's fix
/// of a removed device's past (ADR 0062 R3) and a close of an ownership
/// offer (ADR 0063).
fn needs_no_standing(draft: &GovernanceDraft<'_>) -> bool {
    matches!(
        draft.action,
        Action::DevicePastFixed(_) | Action::OwnershipOfferClosed(_)
    )
}

/// The authority `draft` names: none for the genesis, which names itself
/// (see `super::input`); the genesis for a record that needs no standing;
/// the author's ownership record while it owns the Space;
/// otherwise its current incarnation, then its standing Admin appointments,
/// in a channel the live access grants reaching it there, and each role it
/// holds with the role's current versions -- at most
/// `GOVERNANCE_NAMED_IDS`. An author without a current incarnation names the
/// genesis, which gives it no standing.
fn draft_authority(ctx: &Ctx<'_>, draft: &GovernanceDraft<'_>) -> Vec<RoomOperationId> {
    if matches!(draft.action, Action::SpaceCreated(_)) {
        return Vec::new();
    }
    let graph = ctx.graph();
    let chain = ctx.ownership_chain();
    let genesis: Vec<RoomOperationId> = chain
        .first()
        .map(|genesis| graph.nodes[*genesis].id())
        .into_iter()
        .collect();
    if needs_no_standing(draft) {
        return genesis;
    }
    // ADR 0063: an acceptance names the incarnation its offer names, then
    // the offer.
    if let Action::OwnershipAccepted(acceptance) = draft.action
        && let Some(offer) = ctx.lookup(acceptance.offer_operation_id)
        && let Action::OwnershipOffered(offered) = &ctx.record(offer).action
    {
        return vec![
            offered.new_owner_membership_operation_id,
            acceptance.offer_operation_id,
        ];
    }
    let author = draft.author_account_id;
    if let Some(last) = chain.last()
        && ownership_of(graph, *last).is_some_and(|(owner, _)| owner == author)
    {
        return vec![graph.nodes[*last].id()];
    }
    let Some(incarnation) = ctx.current_membership(author) else {
        return genesis;
    };
    let incarnation_id = graph.nodes[incarnation].id();
    let mut authority = vec![incarnation_id];
    let standing =
        |grant: NodeId| graph.nodes[grant].verdict.is_effective() && ctx.removals(grant).is_empty();
    let appointments: Vec<NodeId> = ctx
        .subject(SubjectId::Admin(incarnation_id))
        .iter()
        .copied()
        .filter(|grant| {
            matches!(graph.nodes[*grant].action, Action::AdminAppointed(_)) && standing(*grant)
        })
        .collect();
    authority.extend(appointments.iter().map(|grant| graph.nodes[*grant].id()));
    let everyone = ctx.everyone_versions();
    authority.extend(
        everyone
            .iter()
            .filter(|node| {
                !everyone.iter().any(|other| {
                    other != *node && ctx.dominates(*other, SubjectId::Everyone, **node)
                })
            })
            .map(|node| graph.nodes[*node].id()),
    );
    let mut roles: Vec<(RoomOperationId, NodeId)> = Vec::new();
    for assignment in ctx.bucket(Watch::AssignOf(incarnation_id)) {
        if let Action::RoleAssigned(action) = &graph.nodes[*assignment].action
            && standing(*assignment)
        {
            roles.push((action.role_id, *assignment));
        }
    }
    if let Some(channel) = draft.scope.channel_id
        && appointments.is_empty()
    {
        let mut grants: Vec<(u8, RoomOperationId)> = Vec::new();
        for grant in ctx.bucket(Watch::AccessOf(channel)) {
            let record = &graph.nodes[*grant];
            let Action::ChannelAccessGranted(action) = &record.action else {
                continue;
            };
            if !record.verdict.is_effective() || !ctx.access_live(channel, *grant) {
                continue;
            }
            let rank = match action.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } if account_id == author && membership_operation_id == incarnation_id => 0,
                RoomChannelAccessGrantee::Everyone => 1,
                RoomChannelAccessGrantee::Role { role_id }
                    if roles.iter().any(|(held, _)| *held == role_id) =>
                {
                    2
                }
                _ => continue,
            };
            grants.push((rank, record.id()));
        }
        grants.sort_unstable();
        authority.extend(grants.into_iter().map(|(_, grant)| grant));
    }
    if let Some(channel) = draft.scope.channel_id {
        use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
        // ADR 0061: the override versions that apply to the author's
        // targets -- the category's while the channel follows one.
        let mut subjects: Vec<SubjectId> = std::iter::once(Target::Everyone)
            .chain(
                roles
                    .iter()
                    .map(|(role_id, _)| Target::Role { role_id: *role_id }),
            )
            .map(|target| ctx.effective_override_subject(channel, target))
            .collect();
        match draft.action {
            // An override names what applies to its own target, so a copy
            // of it adds nothing the author must hold.
            Action::ChannelPermissionOverrideSet(action) => {
                subjects.push(ctx.effective_override_subject(channel, action.target));
            }
            // A sync names both layers, so what it newly allows is read off
            // the records it saw.
            Action::ChannelPermissionSyncSet(sync) => {
                let current = super::state::inherited_category(ctx, channel);
                for source in [current, sync.category_id] {
                    let bucket = match source {
                        Some(category) => Watch::CategoryOverridesOf(category),
                        None => Watch::OverridesOf(channel),
                    };
                    let targets: std::collections::BTreeSet<Target> = ctx
                        .bucket(bucket)
                        .iter()
                        .filter_map(|node| {
                            super::rules::override_pair(&graph.nodes[*node].action)
                                .map(|(target, _, _)| target)
                        })
                        .collect();
                    subjects.extend(targets.into_iter().map(|target| match source {
                        Some(category) => SubjectId::CategoryOverride(category, target),
                        None => SubjectId::Override(channel, target),
                    }));
                }
            }
            _ => {}
        }
        // The channel's latest sync, as a hint: judging finds it in the
        // record's past at the first step.
        if let Some(sync) = super::state::permission_sync(ctx, channel) {
            authority.push(graph.nodes[sync].id());
        }
        for subject in subjects {
            let versions = ctx.override_versions_of(subject);
            authority.extend(
                versions
                    .iter()
                    .filter(|node| {
                        !versions
                            .iter()
                            .any(|other| other != *node && ctx.dominates(*other, subject, **node))
                    })
                    .map(|node| graph.nodes[*node].id()),
            );
        }
    }
    for (role, assignment) in roles {
        authority.push(graph.nodes[assignment].id());
        let role_subject = SubjectId::Role(role);
        let writes: Vec<NodeId> = ctx
            .subject(role_subject)
            .iter()
            .copied()
            .filter(|write| {
                let record = &graph.nodes[*write];
                record.verdict.is_effective()
                    && matches!(
                        record.action,
                        Action::RoleDefined(_) | Action::RoleUpdated(_)
                    )
            })
            .collect();
        for write in &writes {
            let seen = writes
                .iter()
                .any(|other| other != write && ctx.dominates(*other, role_subject, *write));
            if !seen {
                authority.push(graph.nodes[*write].id());
            }
        }
    }
    let mut kept = Vec::with_capacity(GOVERNANCE_NAMED_IDS);
    for id in authority {
        if !kept.contains(&id) && kept.len() < GOVERNANCE_NAMED_IDS {
            kept.push(id);
        }
    }
    kept
}
