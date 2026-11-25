//! The governance a content judgment reads, from the subject model (ADR 0055
//! plan slices S46b and S46k): [`GovernanceSnapshot`] implements
//! [`GovernanceView`] over the evaluator's verdicts. The view hands out
//! references to fold-shaped aggregates (a grant's losses, a channel's
//! intersected statement), so the snapshot holds them built. It is kept with
//! the [`super::GovernanceState`] that carries it, one change at a time
//! (P-SPACE-CHECKPOINTS slice SC1, the state's `tracker`), its maps shared
//! between versions as the state's are.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
};

use super::sharded::Sharded;
use crate::{
    AccessLevel, AccessSource, GovernanceView, GrantLoss, GrantLosses, PermissionLayer,
    PermissionOverrideLayer, ScopedChainCutoffs,
};
use hub_core::room_permission_controls::RoomPermissionOverrideTarget;

/// One effective access grant of a channel, with the valid revocations of
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccessGrant {
    pub(super) grantee: RoomChannelAccessGrantee,
    pub(super) level: AccessLevel,
    pub(super) revocations: Vec<RoomOperationId>,
}

/// One channel's effective records of one loss for one subject, as the
/// content judge reads them: each one's stated cutoffs, and those
/// intersected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Statements {
    pub(super) stated: BTreeMap<RoomOperationId, ScopedChainCutoffs>,
    pub(super) merged: ScopedChainCutoffs,
}

/// The evaluator's governance as the content judge reads it (see the module
/// documentation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceSnapshot {
    /// The owner now and the membership incarnation it owns the Space under.
    pub(super) owner: Option<(AccountId, RoomOperationId)>,
    /// The record the owner holds the Space by: the genesis or its transfer.
    pub(super) owner_record: Option<RoomOperationId>,
    pub(super) default_mask: RoomPermissions,
    pub(super) everyone_had: RoomPermissions,
    pub(super) everyone_losses: Vec<GrantLoss>,
    pub(super) channel_overrides:
        Sharded<RoomChannelId, BTreeMap<RoomPermissionOverrideTarget, PermissionOverrideLayer>>,
    /// Each channel to its effective creations' types.
    pub(super) channels: Sharded<RoomChannelId, BTreeMap<RoomOperationId, RoomChannelType>>,
    /// Each account's effective incarnations, to the valid denials taking
    /// each.
    pub(super) incarnations: Sharded<AccountId, BTreeMap<RoomOperationId, Vec<RoomOperationId>>>,
    /// Each account's effective role assignments and Admin appointments.
    pub(super) grants: Sharded<AccountId, Vec<GrantLosses>>,
    /// Each ownership a transfer took from an account (plan slice S38).
    pub(super) lost_ownerships: BTreeMap<AccountId, Vec<GrantLosses>>,
    /// Each channel's effective access grants, by id.
    pub(super) access: Sharded<RoomChannelId, BTreeMap<RoomOperationId, AccessGrant>>,
    /// Each channel's member access grants without effect, as (account,
    /// incarnation), with those grants.
    pub(super) ineffective_member_grants:
        Sharded<RoomChannelId, BTreeMap<(AccountId, RoomOperationId), BTreeSet<RoomOperationId>>>,
    /// Each (loss, channel, account) to its valid records' cutoffs.
    pub(super) statements: Sharded<(RoomOperationId, RoomChannelId, AccountId), Statements>,
    /// Every admitted loss that states nothing in channels (P-SPACE-AUTHZ).
    pub(super) statement_free: Sharded<RoomOperationId, ()>,
    /// ADR 0066: every admitted loss's immutable cut root, by loss.
    pub(super) automatic_cuts: Sharded<RoomOperationId, hub_core::wire::SparseMerkleRoot>,
    /// The channel each cut root belongs to; `None` for a Space-scope loss.
    pub(super) automatic_cut_scopes: Sharded<RoomOperationId, Option<RoomChannelId>>,
    /// The account that signed each cut loss: the only extra witness a
    /// private channel's readers may ask without reading it.
    pub(super) automatic_cut_authors: Sharded<RoomOperationId, AccountId>,
}

impl GovernanceSnapshot {
    /// The snapshot of a room holding no record.
    pub(super) fn empty() -> Self {
        Self {
            owner: None,
            owner_record: None,
            default_mask: RoomPermissions::NONE,
            everyone_had: RoomPermissions::NONE,
            everyone_losses: Vec::new(),
            channel_overrides: Sharded::default(),
            channels: Sharded::default(),
            incarnations: Sharded::default(),
            grants: Sharded::default(),
            lost_ownerships: BTreeMap::new(),
            access: Sharded::default(),
            ineffective_member_grants: Sharded::default(),
            statements: Sharded::default(),
            statement_free: Sharded::default(),
            automatic_cuts: Sharded::default(),
            automatic_cut_scopes: Sharded::default(),
            automatic_cut_authors: Sharded::default(),
        }
    }

    /// The first part in which `self` and `other` differ, by name, `None`
    /// when they are equal.
    pub(super) fn first_difference(&self, other: &Self) -> Option<&'static str> {
        macro_rules! compare {
            ($($field:ident),* $(,)?) => {
                $(
                    if self.$field != other.$field {
                        return Some(concat!("view.", stringify!($field)));
                    }
                )*
            };
        }
        compare!(
            owner,
            owner_record,
            default_mask,
            everyone_had,
            everyone_losses,
            channel_overrides,
            channels,
            incarnations,
            grants,
            lost_ownerships,
            access,
            ineffective_member_grants,
            statements,
            statement_free,
            automatic_cuts,
            automatic_cut_scopes,
        );
        None
    }
}

/// What an access grant's mode gives, as the content judge compares it.
pub(super) fn access_level(mode: RoomChannelAccessMode) -> AccessLevel {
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

    fn owner_record(&self) -> Option<RoomOperationId> {
        self.owner_record
    }

    fn default_mask(&self) -> RoomPermissions {
        self.default_mask
    }
    fn everyone_permissions(&self) -> PermissionLayer<'_> {
        PermissionLayer {
            standing: self.default_mask,
            had: self.everyone_had,
            losses: &self.everyone_losses,
        }
    }

    fn channel_permission_override(
        &self,
        channel: RoomChannelId,
        target: RoomPermissionOverrideTarget,
    ) -> Option<&PermissionOverrideLayer> {
        self.channel_overrides.get(&channel)?.get(&target)
    }
    fn channel_kind(&self, channel_id: RoomChannelId) -> Option<RoomChannelType> {
        self.channels.get(&channel_id)?.values().next().copied()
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
            .chain(self.lost_ownerships.get(&account_id).into_iter().flatten())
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
        for grant in self
            .access
            .get(&channel_id)
            .into_iter()
            .flat_map(BTreeMap::values)
        {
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
            .get(&channel_id)
            .is_some_and(|grants| grants.contains_key(&(account_id, membership)))
    }

    fn statement(
        &self,
        loss_id: RoomOperationId,
        channel_id: RoomChannelId,
        account_id: AccountId,
    ) -> Option<&ScopedChainCutoffs> {
        self.statements
            .get(&(loss_id, channel_id, account_id))
            .map(|statements| &statements.merged)
    }

    fn automatic_cut(&self, loss_id: RoomOperationId) -> Option<hub_core::wire::SparseMerkleRoot> {
        self.automatic_cuts.get(&loss_id).copied()
    }
    fn statement_free(&self, loss_id: RoomOperationId) -> bool {
        self.statement_free.contains_key(&loss_id)
    }
}
