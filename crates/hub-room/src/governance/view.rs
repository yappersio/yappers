//! The governance a content judgment reads, from the subject model (ADR 0055
//! plan slices S46b and S46k): [`GovernanceSnapshot`] implements
//! [`GovernanceView`] over the evaluator's verdicts. The view hands out
//! references to fold-shaped aggregates (a grant's losses, a channel's
//! intersected statement), so a snapshot builds them once from the current
//! verdicts and the evaluator shares it until its next change. It is rebuilt
//! whole, O(stored records), on the first read after a change (see "Costs"
//! in the parent module).

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scoped_control::{
        DecodedRoomScopedControlAction as Action, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomChannelType,
    },
};

use super::{
    GovernanceVerdict,
    cuts::ownership_of,
    graph::{Graph, NodeId, Watch},
    rules::Ctx,
    subject::SubjectId,
};
use crate::{
    AccessLevel, AccessSource, GovernanceView, GrantLoss, GrantLosses, ScopedChainCutoffs,
};

/// One effective access grant of a channel, with the valid revocations of
/// it.
struct AccessGrant {
    grantee: RoomChannelAccessGrantee,
    level: AccessLevel,
    revocations: Vec<RoomOperationId>,
}

/// The evaluator's governance as the content judge reads it (see the module
/// documentation), built from one set of verdicts.
pub struct GovernanceSnapshot {
    /// The owner now and the membership incarnation it owns the Space under.
    owner: Option<(AccountId, RoomOperationId)>,
    default_mask: RoomPermissions,
    channels: BTreeMap<RoomChannelId, RoomChannelType>,
    /// Each account's effective incarnations, to the valid denials taking
    /// each.
    incarnations: BTreeMap<AccountId, BTreeMap<RoomOperationId, Vec<RoomOperationId>>>,
    /// Each account's effective role assignments and Admin appointments,
    /// and each ownership a transfer took from it (plan slice S38).
    grants: BTreeMap<AccountId, Vec<GrantLosses>>,
    access: BTreeMap<RoomChannelId, Vec<AccessGrant>>,
    /// Every member access grant without effect, as (channel, account,
    /// incarnation).
    ineffective_member_grants: BTreeSet<(RoomChannelId, AccountId, RoomOperationId)>,
    device_losses: BTreeMap<AccountId, Vec<(RoomOperationId, DeviceId, u32)>>,
    /// Each (loss, channel, account) to its valid records' intersected
    /// cutoffs.
    statements: BTreeMap<(RoomOperationId, RoomChannelId, AccountId), ScopedChainCutoffs>,
    /// Every admitted loss that states nothing in channels (P-SPACE-AUTHZ).
    statement_free: BTreeSet<RoomOperationId>,
}

impl GovernanceSnapshot {
    pub(super) fn build(ctx: &Ctx<'_>) -> Self {
        let graph = ctx.graph();
        let owner_incarnation = ctx.owner_incarnation().map(|node| graph.nodes[node].id());
        let chain = ctx.ownership_chain();
        let mut snapshot = Self {
            owner: ctx.owner().zip(owner_incarnation),
            default_mask: ctx.default_mask(),
            channels: BTreeMap::new(),
            incarnations: BTreeMap::new(),
            grants: BTreeMap::new(),
            access: BTreeMap::new(),
            ineffective_member_grants: BTreeSet::new(),
            device_losses: BTreeMap::new(),
            statements: BTreeMap::new(),
            statement_free: BTreeSet::new(),
        };
        let mut accounts: BTreeSet<AccountId> = chain
            .iter()
            .filter_map(|link| ownership_of(graph, *link))
            .map(|(owner, _)| owner)
            .collect();
        for (node, record) in graph.nodes.iter().enumerate() {
            if record.removed {
                continue;
            }
            if record.statement_free && record.verdict.is_admitted() {
                snapshot.statement_free.insert(record.id());
            }
            let effective = record.verdict.is_effective();
            let channel = record.channel();
            match (&record.action, channel) {
                (Action::TargetInviteAccepted(acceptance), _) if effective => {
                    accounts.insert(acceptance.target_account_id);
                }
                (Action::ChannelCreated(creation), Some(channel)) if effective => {
                    snapshot.channels.insert(channel, creation.channel_type);
                }
                (Action::ChannelAccessGranted(grant), Some(channel)) if effective => {
                    let revocations = ctx
                        .access_revocations(channel, node)
                        .into_iter()
                        .map(|revocation| graph.nodes[revocation].id())
                        .collect();
                    snapshot
                        .access
                        .entry(channel)
                        .or_default()
                        .push(AccessGrant {
                            grantee: grant.grantee,
                            level: level_of(grant.mode),
                            revocations,
                        });
                }
                (Action::ChannelAccessGranted(grant), Some(channel)) => {
                    if let RoomChannelAccessGrantee::Member {
                        account_id,
                        membership_operation_id,
                    } = grant.grantee
                        && matches!(record.verdict, GovernanceVerdict::NoEffect(_))
                    {
                        snapshot.ineffective_member_grants.insert((
                            channel,
                            account_id,
                            membership_operation_id,
                        ));
                    }
                }
                (Action::DeviceRevoked(loss), _) if effective => {
                    snapshot
                        .device_losses
                        .entry(loss.subject_account_id)
                        .or_default()
                        .push((record.id(), loss.device_id, loss.device_generation));
                }
                (Action::RevocationCutoff(cutoff), Some(channel)) if effective => {
                    let key = (cutoff.revocation_id, channel, cutoff.subject_account_id);
                    let stated = ScopedChainCutoffs::from_list(&cutoff.cutoffs);
                    let statement = match snapshot.statements.remove(&key) {
                        Some(earlier) => earlier.intersect(&stated),
                        None => stated,
                    };
                    snapshot.statements.insert(key, statement);
                }
                _ => {}
            }
        }
        for account in accounts {
            let mut incarnations = BTreeMap::new();
            for incarnation in ctx.incarnations(account) {
                let takers = ctx
                    .lane_takers(account, incarnation)
                    .into_iter()
                    .map(|denial| graph.nodes[denial].id())
                    .collect();
                incarnations.insert(graph.nodes[incarnation].id(), takers);
                snapshot.add_grants(ctx, account, incarnation);
            }
            snapshot.incarnations.insert(account, incarnations);
        }
        snapshot.add_lost_ownerships(graph, &chain);
        snapshot
    }

    /// Every ownership a transfer took, as an Admin appointment of the
    /// incarnation it was held under that the transfer removed (plan slice
    /// S38): until a channel's record of the transfer cuts them, the old
    /// owner's lanes of that incarnation there hold everything, as they did.
    fn add_lost_ownerships(&mut self, graph: &Graph, chain: &[NodeId]) {
        for pair in chain.windows(2) {
            let Some((account, membership)) = ownership_of(graph, pair[0]) else {
                continue;
            };
            self.grants.entry(account).or_default().push(GrantLosses {
                role_id: None,
                membership_operation_id: membership,
                standing: RoomPermissions::ALL_ASSIGNABLE,
                had: RoomPermissions::ALL_ASSIGNABLE,
                losses: vec![GrantLoss {
                    revocation_id: graph.nodes[pair[1]].id(),
                    bits: RoomPermissions::ALL_ASSIGNABLE,
                    reduction: false,
                }],
            });
        }
    }

    /// Every effective role assignment and Admin appointment of one
    /// incarnation, with the losses that take from it (today's
    /// `ScopedLossIndex`): a role's grant gives its mask now, and every
    /// removal, deletion and reduction standing at it takes from it.
    fn add_grants(&mut self, ctx: &Ctx<'_>, account: AccountId, incarnation: NodeId) {
        let graph = ctx.graph();
        let membership = graph.nodes[incarnation].id();
        let assigned = ctx.bucket(Watch::AssignOf(membership)).iter();
        let appointed = ctx.subject(SubjectId::Admin(membership)).iter();
        for grant in assigned.chain(appointed).copied() {
            let record = &graph.nodes[grant];
            if !record.verdict.is_effective() {
                continue;
            }
            let (role_id, standing, had, reductions) = match &record.action {
                Action::RoleAssigned(assignment) if assignment.subject_account_id == account => {
                    let role = assignment.role_id;
                    let defined = ctx
                        .lookup(role)
                        .is_some_and(|definition| graph.nodes[definition].verdict.is_effective());
                    if !defined {
                        continue;
                    }
                    (
                        Some(role),
                        ctx.role_mask(role),
                        ctx.role_had(role),
                        ctx.reductions(role),
                    )
                }
                Action::AdminAppointed(appointment)
                    if appointment.subject_account_id == account =>
                {
                    (
                        None,
                        RoomPermissions::ALL_ASSIGNABLE,
                        RoomPermissions::ALL_ASSIGNABLE,
                        Vec::new(),
                    )
                }
                _ => continue,
            };
            let losses = ctx
                .grant_losses(grant, role_id, account, incarnation, reductions)
                .into_iter()
                .map(|(loss, bits, reduction)| GrantLoss {
                    revocation_id: graph.nodes[loss].id(),
                    bits,
                    reduction,
                })
                .collect();
            self.grants.entry(account).or_default().push(GrantLosses {
                role_id,
                membership_operation_id: membership,
                standing,
                had,
                losses,
            });
        }
    }
}

fn level_of(mode: RoomChannelAccessMode) -> AccessLevel {
    if mode == RoomChannelAccessMode::READ_WRITE {
        AccessLevel::Write
    } else {
        AccessLevel::Read
    }
}

/// The subject model as the content judge reads it (ADR 0055 plan slice
/// S46k): the same reads as today's fold's view, from the evaluator's
/// verdicts.
impl GovernanceView for GovernanceSnapshot {
    fn owner(&self) -> Option<(AccountId, RoomOperationId)> {
        self.owner
    }

    fn default_mask(&self) -> RoomPermissions {
        self.default_mask
    }

    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channels.get(&channel_id).copied()
    }

    fn account_incarnations(&self, account_id: AccountId) -> impl Iterator<Item = RoomOperationId> {
        self.incarnations
            .get(&account_id)
            .into_iter()
            .flat_map(|incarnations| incarnations.keys().copied())
    }

    fn incarnation_effective(&self, account_id: AccountId, membership: RoomOperationId) -> bool {
        self.incarnations
            .get(&account_id)
            .is_some_and(|incarnations| incarnations.contains_key(&membership))
    }

    fn incarnation_denials(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = RoomOperationId> {
        self.incarnations
            .get(&account_id)
            .and_then(|incarnations| incarnations.get(&membership))
            .into_iter()
            .flatten()
            .copied()
    }

    fn incarnation_grants(
        &self,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> impl Iterator<Item = &GrantLosses> {
        self.grants
            .get(&account_id)
            .into_iter()
            .flatten()
            .filter(move |grant| grant.membership_operation_id == membership)
    }

    /// As today's fold's view: an Admin appointment, a member grant naming
    /// the incarnation, a role grant for each assignment of its role, and a
    /// grant to everyone, each with the losses that take it.
    fn access_sources(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> Vec<AccessSource> {
        let assignments: Vec<&GrantLosses> =
            self.incarnation_grants(account_id, membership).collect();
        let mut sources: Vec<AccessSource> = assignments
            .iter()
            .filter(|grant| grant.role_id.is_none())
            .map(|appointment| AccessSource {
                level: AccessLevel::Write,
                losses: appointment
                    .losses
                    .iter()
                    .map(|loss| loss.revocation_id)
                    .collect(),
            })
            .collect();
        let member = RoomChannelAccessGrantee::Member {
            account_id,
            membership_operation_id: membership,
        };
        for grant in self.access.get(&channel_id).into_iter().flatten() {
            match grant.grantee {
                RoomChannelAccessGrantee::Role { role_id } => {
                    let holders = assignments
                        .iter()
                        .filter(|assignment| assignment.role_id == Some(role_id));
                    for assignment in holders {
                        let mut losses = grant.revocations.clone();
                        let removals = assignment.losses.iter().filter(|loss| !loss.reduction);
                        losses.extend(removals.map(|loss| loss.revocation_id));
                        sources.push(AccessSource {
                            level: grant.level,
                            losses,
                        });
                    }
                }
                RoomChannelAccessGrantee::Everyone => sources.push(AccessSource {
                    level: grant.level,
                    losses: grant.revocations.clone(),
                }),
                grantee if grantee == member => sources.push(AccessSource {
                    level: grant.level,
                    losses: grant.revocations.clone(),
                }),
                RoomChannelAccessGrantee::Member { .. } => {}
            }
        }
        sources
    }

    fn ineffective_access_grant(
        &self,
        channel_id: RoomChannelId,
        account_id: AccountId,
        membership: RoomOperationId,
    ) -> bool {
        self.ineffective_member_grants
            .contains(&(channel_id, account_id, membership))
    }

    fn account_device_losses(
        &self,
        account_id: AccountId,
    ) -> impl Iterator<Item = (RoomOperationId, DeviceId, u32)> {
        self.device_losses
            .get(&account_id)
            .into_iter()
            .flatten()
            .copied()
    }

    fn statement(
        &self,
        loss_id: RoomOperationId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<&ScopedChainCutoffs> {
        self.statements.get(&(loss_id, channel_id, account_id))
    }

    fn statement_free(&self, loss_id: RoomOperationId) -> bool {
        self.statement_free.contains(&loss_id)
    }
}
