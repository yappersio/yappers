//! The header an honest author signs (ADR 0055 plan slice S46m): for a
//! GOVERNANCE record about to be signed, the subjects its kind writes and
//! reads by the `subject` module's convention, each superseding or naming
//! as seen the subject's heads this device holds, with the exact join of
//! their clocks, and its named authority -- the author's ownership, or its
//! incarnation and the sources of its bits and, in a channel, its access.
//!
//! Every stored record of the record's scope lies in its causal past, since
//! an author names the scope's heads as its causal parents; so do the
//! records of its own batch authored before it, which its author inserted
//! first. Only records stored here, admitted or held, are named: a record
//! still waiting may never be stored, and naming it would leave every peer
//! waiting on it.

use hub_core::{
    bounded::BoundedVec,
    channel_key_epoch::derive_channel_key_epoch_id,
    codec::OpaqueExtensions,
    ids::{AccountId, ChainRef, DeviceId, RoomOperationId},
    limits::{GOVERNANCE_NAMED_IDS, SUBJECT_CLOCK_ENTRIES},
    room_category::derive_room_category_id,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee, RoomScopedDenialKind,
    },
    room_scoped_governance::{
        ChannelField, GovernanceHeader, RoomScopedChainRefIdBody, SpaceField, SubjectClock,
        SubjectKey, SubjectRead, SubjectWrite, derive_room_scoped_chain_ref,
    },
    room_scoped_operation::RoomScopedOperationIdBody,
    wire::WireVersion,
};

use super::{
    GovernanceEvaluator, GovernanceVerdict,
    cuts::ownership_of,
    graph::{NodeId, Watch},
    input::governance_chain_ref,
    rules::Ctx,
    subject::{SubjectId, is_checkpoint_subject, written_clock},
};

/// How many clock entries one header states at most, over all its writes
/// and reads: about 42 bytes each, so a header stays well inside
/// `GOVERNANCE_HEADER_BODY_BYTES` beside its named ids. A subject written by
/// more device chains than its share keeps its own dot and the chains of
/// highest position, and is marked truncated (erratum E10).
pub const HEADER_CLOCK_ENTRY_BUDGET: usize = 1_280;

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
        Action::RoleDefined(_) | Action::JoinLinkCreated(_) => Vec::new(),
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
        Action::RevocationCutoff(cutoff) => vec![SubjectKey::Record {
            loss_operation_id: cutoff.revocation_id,
            channel_id: in_channel()?,
            subject_account_id: cutoff.subject_account_id,
        }],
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
        Action::MemberPurged(_) | Action::ContentPruned(_) => Vec::new(),
        Action::ChannelSlowModeSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::SlowMode,
        }],
        Action::ChannelAppSet(_) => vec![SubjectKey::ChannelField {
            channel_id: in_channel()?,
            field: ChannelField::App,
        }],
        Action::NewMemberWaitSet(_) => vec![SubjectKey::SpaceField(SpaceField::NewMemberWait)],
        // A build never authors what it does not know.
        Action::Unknown(_) => return Err(GovernanceDraftError::Underivable),
    };
    Ok(writes)
}

/// The heads of `subject` this device holds in `scope`: its present records
/// there that are admitted or held and that no other such record had seen,
/// ascending by id, at most `limit` -- the latest signed when there are
/// more, which a header naming them then leaves concurrent.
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
    let stored_ids: std::collections::BTreeSet<NodeId> = stored.iter().copied().collect();
    let mut heads: Vec<NodeId> = stored
        .iter()
        .copied()
        .filter(|node| {
            // A record that superseded this one names it, so the dominating
            // record is almost always one of its direct namers: try those
            // first, and fall back to the whole bucket only when none is.
            let named_by_a_dominant =
                graph
                    .namers
                    .get(&graph.nodes[*node].id())
                    .is_some_and(|namers| {
                        namers.iter().any(|namer| {
                            stored_ids.contains(namer) && ctx.dominates(*namer, subject, *node)
                        })
                    });
            !named_by_a_dominant
                && !stored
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

/// The pointwise maximum of `heads`' clocks for `subject`, plus `own` when
/// the clock is a write's.
fn joined(
    ctx: &Ctx<'_>,
    heads: &[NodeId],
    subject: SubjectId,
    own: Option<(ChainRef, u64)>,
) -> std::collections::BTreeMap<ChainRef, u64> {
    let mut joined = std::collections::BTreeMap::new();
    for head in heads {
        let Some(clock) = written_clock(ctx.graph(), *head, subject) else {
            continue;
        };
        for (chain, seq) in clock.entries.as_slice() {
            let entry = joined.entry(*chain).or_insert(0);
            *entry = (*entry).max(*seq);
        }
    }
    if let Some((chain, seq)) = own {
        joined.insert(chain, seq);
    }
    joined
}

/// `entries` as a clock of at most `share` entries: every one when they fit,
/// else `own` and the chains of highest position, truncated.
fn clock_of(
    entries: std::collections::BTreeMap<ChainRef, u64>,
    own: Option<ChainRef>,
    share: usize,
) -> SubjectClock {
    let share = share.clamp(1, SUBJECT_CLOCK_ENTRIES);
    if entries.len() <= share {
        let entries = entries.into_iter().collect();
        return SubjectClock {
            entries: BoundedVec::new(entries).expect("a share fits SUBJECT_CLOCK_ENTRIES"),
            truncated: false,
        };
    }
    let mut kept: Vec<(ChainRef, u64)> = Vec::with_capacity(share);
    let mut rest: Vec<(ChainRef, u64)> = Vec::with_capacity(entries.len());
    for (chain, seq) in entries {
        if Some(chain) == own {
            kept.push((chain, seq));
        } else {
            rest.push((chain, seq));
        }
    }
    rest.sort_by_key(|(chain, seq)| std::cmp::Reverse((*seq, *chain)));
    let room = share - kept.len();
    kept.extend(rest.into_iter().take(room));
    kept.sort_by_key(|(chain, _)| *chain);
    SubjectClock {
        entries: BoundedVec::new(kept).expect("a share fits SUBJECT_CLOCK_ENTRIES"),
        truncated: true,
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
    /// The header an honest author signs `draft` with (see the module
    /// documentation): the subjects its kind writes, each superseding the
    /// heads of it this device holds with the exact join of their clocks
    /// plus the record's own dot; the subjects it reads, each naming those
    /// heads as seen with the join of their clocks; and its named authority.
    /// A write the record founds under its own id is left out; the receiver
    /// restores it (`GovernanceInput::from_operation`).
    pub fn draft_header(
        &self,
        draft: &GovernanceDraft<'_>,
    ) -> Result<GovernanceHeader, GovernanceDraftError> {
        let ctx = self.quiet();
        let own = derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
            version: WireVersion::new(),
            scope: draft.scope,
            account_id: draft.author_account_id,
            device_id: draft.author_device_id,
            device_generation: draft.author_device_generation,
        })
        .map_err(|_| GovernanceDraftError::Underivable)?;
        if let Action::TargetInviteAccepted(acceptance) = draft.action {
            let invite = ctx
                .lookup(acceptance.invite_operation_id)
                .ok_or(GovernanceDraftError::UnknownReference)?;
            let invite = ctx.record(invite);
            return acceptance_header(
                acceptance.invite_operation_id,
                &invite.operation.unsigned.id_body,
                &invite.header,
                draft,
            );
        }
        let authority = draft_authority(&ctx, draft);
        let first = authority.first().copied();
        let writes = draft_writes(&ctx, draft)?;
        let reads = draft_reads(&ctx, draft, first)?;
        let clocks = (writes.len() + reads.len()).max(1);
        let share = HEADER_CLOCK_ENTRY_BUDGET / clocks;
        let mut written = Vec::with_capacity(writes.len());
        for subject in writes {
            let id = SubjectId::of(&subject);
            let heads = subject_heads(&ctx, id, &draft.scope, GOVERNANCE_NAMED_IDS);
            let clock = joined(&ctx, &heads, id, Some((own, draft.author_seq)));
            let share = if is_checkpoint_subject(id, draft.scope.channel_id) {
                1
            } else {
                share
            };
            let clock = clock_of(clock, Some(own), share);
            #[cfg(test)]
            {
                use std::sync::atomic::Ordering::Relaxed;
                let entries = clock.entries.as_slice().len() as u64;
                self.graph.max_clock_entries.fetch_max(entries, Relaxed);
                if clock.truncated {
                    self.graph.truncated_clocks.fetch_add(1, Relaxed);
                }
            }
            written.push(SubjectWrite {
                subject,
                supersedes: ids_of(&ctx, &heads),
                clock,
            });
        }
        let mut read = Vec::with_capacity(reads.len());
        for subject in reads {
            let id = SubjectId::of(&subject);
            let heads = subject_heads(&ctx, id, &draft.scope, GOVERNANCE_NAMED_IDS);
            let clock = joined(&ctx, &heads, id, None);
            let clock = clock_of(clock, None, share);
            #[cfg(test)]
            {
                use std::sync::atomic::Ordering::Relaxed;
                let entries = clock.entries.as_slice().len() as u64;
                self.graph.max_clock_entries.fetch_max(entries, Relaxed);
                if clock.truncated {
                    self.graph.truncated_clocks.fetch_add(1, Relaxed);
                }
            }
            read.push(SubjectRead {
                subject,
                seen: ids_of(&ctx, &heads),
                clock,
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

/// The header of an acceptance of the invite `invite_id`, whose body and
/// restored header these are, signed as `draft` (ADR 0055 design section
/// 3.1.9): it names the invite as its authority, the right it acts under;
/// supersedes the invite's creation in `INVITE(invite)`, its clock the
/// invite's dot and its own; and supersedes in `MEMBER(target)` the heads
/// the invite read of it, its clock the invite's read clock and its own
/// dot. A joiner holds the invite before it holds any other record of the
/// Space, and this reads nothing else.
pub fn acceptance_header(
    invite_id: RoomOperationId,
    invite_body: &RoomScopedOperationIdBody,
    invite_header: &GovernanceHeader,
    draft: &GovernanceDraft<'_>,
) -> Result<GovernanceHeader, GovernanceDraftError> {
    let Action::TargetInviteAccepted(acceptance) = draft.action else {
        return Err(GovernanceDraftError::UnknownReference);
    };
    let own = derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: draft.scope,
        account_id: draft.author_account_id,
        device_id: draft.author_device_id,
        device_generation: draft.author_device_generation,
    })
    .map_err(|_| GovernanceDraftError::Underivable)?;
    let invite_chain =
        governance_chain_ref(invite_body).ok_or(GovernanceDraftError::Underivable)?;
    let member = SubjectKey::Member(acceptance.target_account_id);
    let (seen, mut member_clock) = invite_header
        .reads
        .as_slice()
        .iter()
        .find(|read| read.subject == member)
        .map(|read| {
            let clock: std::collections::BTreeMap<ChainRef, u64> =
                read.clock.entries.as_slice().iter().copied().collect();
            (read.seen.as_slice().to_vec(), clock)
        })
        .unwrap_or_default();
    member_clock.insert(own, draft.author_seq);
    let invite_clock = std::collections::BTreeMap::from([
        (invite_chain, invite_body.author_seq),
        (own, draft.author_seq),
    ]);
    let share = HEADER_CLOCK_ENTRY_BUDGET / 2;
    let writes = vec![
        SubjectWrite {
            subject: member,
            supersedes: BoundedVec::new(seen).map_err(|_| GovernanceDraftError::Underivable)?,
            clock: clock_of(member_clock, Some(own), share),
        },
        SubjectWrite {
            subject: SubjectKey::Invite(invite_id),
            supersedes: BoundedVec::new(vec![invite_id])
                .map_err(|_| GovernanceDraftError::Underivable)?,
            clock: clock_of(invite_clock, Some(own), share),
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
/// of a removed device's past (ADR 0062 R3), a close of an ownership offer
/// (ADR 0063), and a subject's own record of its leave or of the
/// acceptance that took its ownership.
fn needs_no_standing(ctx: &Ctx<'_>, draft: &GovernanceDraft<'_>) -> bool {
    match draft.action {
        Action::DevicePastFixed(_) | Action::OwnershipOfferClosed(_) => true,
        Action::RevocationCutoff(record) => {
            let own_chains = ctx.lookup(record.revocation_id).is_some_and(|loss| {
                matches!(
                    &ctx.record(loss).action,
                    Action::Denial(denial) if denial.kind == RoomScopedDenialKind::MEMBER_LEFT
                ) || matches!(ctx.record(loss).action, Action::OwnershipAccepted(_))
            });
            record.subject_account_id == draft.author_account_id && own_chains
        }
        _ => false,
    }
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
    if needs_no_standing(ctx, draft) {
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
