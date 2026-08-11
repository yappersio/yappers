use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    ids::{AccountId, RoomOperationId},
    room::RoomJoinPolicy,
    room_governance::{RoomBanCutoff, RoomGovernanceActionKind, RoomRole},
    room_join::{RoomMembershipWitness, RoomMembershipWitnessKind},
};

use crate::RoomGovernanceDagReduction;

const MAX_SEMANTIC_ANCESTRY_STEPS: usize = 16_777_216;

pub struct RoomGovernanceInput<'a> {
    pub dag: &'a RoomGovernanceDagReduction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedRoomGovernance {
    pub operation_id: RoomOperationId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoomGovernanceRejectionReason {
    ConcurrentOwnershipTransfer,
    ConcurrentRevocation,
    ConcurrentTargetDenial,
    AuthorBanned,
    OwnerRequired,
    AdminRequired,
    CannotTargetOwner,
    AdminCannotTargetAdmin,
    TargetMustBeMember,
    TargetAlreadyMember,
    TargetBanned,
    OpenMemberJoinPolicyNotOpen,
    OpenMemberJoinTargetMustBeAuthor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedSemanticRoomGovernance {
    pub operation_id: RoomOperationId,
    pub reason: RoomGovernanceRejectionReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptedRoomInviteState {
    Active,
    Consumed {
        member_grant_operation_id: Option<RoomOperationId>,
    },
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcceptedRoomInvite {
    pub target_account_id: AccountId,
    pub operation_id: RoomOperationId,
    pub state: AcceptedRoomInviteState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGovernanceStateBan {
    pub account_id: AccountId,
    pub operation_id: RoomOperationId,
    pub cutoff: RoomBanCutoff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomGovernanceStateInvite {
    pub target_account_id: AccountId,
    pub operation_id: RoomOperationId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGovernanceState {
    pub owner_account_id: AccountId,
    pub members: Vec<AccountId>,
    pub admins: Vec<AccountId>,
    pub invites: Vec<RoomGovernanceStateInvite>,
    pub bans: Vec<RoomGovernanceStateBan>,
}

impl RoomGovernanceState {
    #[must_use]
    pub fn is_member(&self, account_id: AccountId) -> bool {
        self.members.binary_search(&account_id).is_ok()
    }

    #[must_use]
    pub fn is_admin(&self, account_id: AccountId) -> bool {
        self.admins.binary_search(&account_id).is_ok()
    }

    #[must_use]
    pub fn is_banned(&self, account_id: AccountId) -> bool {
        self.bans
            .binary_search_by_key(&account_id, |ban| ban.account_id)
            .is_ok()
    }

    #[must_use]
    pub fn active_invite(&self, account_id: AccountId) -> Option<&RoomGovernanceStateInvite> {
        self.invites
            .binary_search_by_key(&account_id, |invite| invite.target_account_id)
            .ok()
            .map(|index| &self.invites[index])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGovernanceReduction {
    state: RoomGovernanceState,
    current_member_grants: Vec<(AccountId, RoomOperationId)>,
    current_member_denials: Vec<(AccountId, RoomOperationId)>,
    current_open_member_joins: Vec<(AccountId, RoomOperationId)>,
    current_open_member_join_witnesses: Vec<(AccountId, RoomOperationId)>,
    accepted_invites: Vec<AcceptedRoomInvite>,
    accepted: Vec<AcceptedRoomGovernance>,
    rejected: Vec<RejectedSemanticRoomGovernance>,
}

impl RoomGovernanceReduction {
    #[must_use]
    pub const fn state(&self) -> &RoomGovernanceState {
        &self.state
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedRoomGovernance] {
        &self.accepted
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedSemanticRoomGovernance] {
        &self.rejected
    }

    #[must_use]
    pub fn has_current_member_grant(
        &self,
        account_id: AccountId,
        operation_id: RoomOperationId,
    ) -> bool {
        self.current_member_grants
            .binary_search_by_key(&account_id, |(account_id, _)| *account_id)
            .ok()
            .is_some_and(|index| self.current_member_grants[index].1 == operation_id)
    }

    #[must_use]
    pub fn current_member_grant_operation_id(
        &self,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.current_member_grants
            .binary_search_by_key(&account_id, |(account_id, _)| *account_id)
            .ok()
            .map(|index| self.current_member_grants[index].1)
    }

    #[must_use]
    pub fn has_current_open_member_join(
        &self,
        account_id: AccountId,
        operation_id: RoomOperationId,
    ) -> bool {
        self.current_open_member_join_witnesses
            .binary_search(&(account_id, operation_id))
            .is_ok()
    }

    #[must_use]
    pub fn current_open_member_join_operation_id(
        &self,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.current_open_member_joins
            .binary_search_by_key(&account_id, |(account_id, _)| *account_id)
            .ok()
            .map(|index| self.current_open_member_joins[index].1)
    }

    #[must_use]
    pub fn current_membership_witness(
        &self,
        account_id: AccountId,
    ) -> Option<RoomMembershipWitness> {
        self.current_member_grant_operation_id(account_id)
            .map(RoomMembershipWitness::admin_grant)
            .or_else(|| {
                self.current_open_member_join_operation_id(account_id)
                    .map(RoomMembershipWitness::open_self_join)
            })
    }

    /// Verifies that a selector names the exact operation establishing the
    /// account's current non-banned membership. The selector grants no authority.
    pub fn verify_current_membership_witness(
        &self,
        account_id: AccountId,
        witness: &RoomMembershipWitness,
    ) -> Result<(), RoomMembershipWitnessError> {
        witness
            .validate_shape()
            .map_err(|_| RoomMembershipWitnessError::InvalidWitness)?;
        if self.state.is_banned(account_id) || !self.state.is_member(account_id) {
            return Err(RoomMembershipWitnessError::AccountNotCurrentMember);
        }
        let current = if witness.kind == RoomMembershipWitnessKind::ADMIN_GRANT {
            self.has_current_member_grant(account_id, witness.operation_id)
        } else if witness.kind == RoomMembershipWitnessKind::OPEN_SELF_JOIN {
            self.has_current_open_member_join(account_id, witness.operation_id)
        } else {
            return Err(RoomMembershipWitnessError::InvalidWitness);
        };
        current
            .then_some(())
            .ok_or(RoomMembershipWitnessError::WitnessNotCurrent)
    }

    #[must_use]
    pub fn final_effective_member_denial_operation_id(
        &self,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.current_member_denials
            .binary_search_by_key(&account_id, |(account_id, _)| *account_id)
            .ok()
            .map(|index| self.current_member_denials[index].1)
    }

    #[must_use]
    pub fn accepted_invite(
        &self,
        target_account_id: AccountId,
        operation_id: RoomOperationId,
    ) -> Option<AcceptedRoomInviteState> {
        self.accepted_invites
            .binary_search_by_key(&operation_id, |invite| invite.operation_id)
            .ok()
            .and_then(|index| {
                let invite = self.accepted_invites[index];
                (invite.target_account_id == target_account_id).then_some(invite.state)
            })
    }

    #[must_use]
    pub fn accepted_invites(&self) -> &[AcceptedRoomInvite] {
        &self.accepted_invites
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomMembershipWitnessError {
    #[error("room membership witness shape is invalid")]
    InvalidWitness,
    #[error("room membership witness account is not a current non-banned member")]
    AccountNotCurrentMember,
    #[error("room membership witness does not name the account's current membership operation")]
    WitnessNotCurrent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomGovernanceReduceError {
    #[error("authorized room ban lacks exact atomic cutoff evidence: {operation_id:?}")]
    MissingBanCutoff { operation_id: RoomOperationId },
    #[error("room ownership claims cannot be merged safely")]
    OwnershipMergeConflict,
    #[error("room governance semantic ancestry work limit exceeded")]
    AncestryWorkLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RoleEvent {
    operation_id: RoomOperationId,
    granted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OwnerClaim {
    operation_id: Option<RoomOperationId>,
    account_id: AccountId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BanRecord {
    operation_id: RoomOperationId,
    cutoff: RoomBanCutoff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InternalState {
    owner: OwnerClaim,
    members: BTreeMap<AccountId, RoleEvent>,
    member_grants: BTreeMap<AccountId, RoleEvent>,
    open_member_joins: BTreeMap<AccountId, RoleEvent>,
    admins: BTreeMap<AccountId, RoleEvent>,
    invites: BTreeMap<AccountId, RoleEvent>,
    bans: BTreeMap<AccountId, BanRecord>,
}

impl InternalState {
    fn genesis(owner: AccountId) -> Self {
        Self {
            owner: OwnerClaim {
                operation_id: None,
                account_id: owner,
            },
            members: BTreeMap::new(),
            member_grants: BTreeMap::new(),
            open_member_joins: BTreeMap::new(),
            admins: BTreeMap::new(),
            invites: BTreeMap::new(),
            bans: BTreeMap::new(),
        }
    }

    fn is_banned(&self, account_id: AccountId) -> bool {
        self.bans.contains_key(&account_id)
    }

    fn is_admin(&self, account_id: AccountId) -> bool {
        !self.is_banned(account_id)
            && (self.owner.account_id == account_id
                || self
                    .admins
                    .get(&account_id)
                    .is_some_and(|event| event.granted))
    }

    fn is_member(&self, account_id: AccountId) -> bool {
        !self.is_banned(account_id)
            && (self.owner.account_id == account_id
                || self.is_admin(account_id)
                || self
                    .members
                    .get(&account_id)
                    .is_some_and(|event| event.granted))
    }
}

struct DagGraph {
    parents: BTreeMap<RoomOperationId, Vec<RoomOperationId>>,
    ancestry_cache: BTreeMap<(RoomOperationId, RoomOperationId), bool>,
    ancestry_steps: usize,
}

impl DagGraph {
    fn new(dag: &RoomGovernanceDagReduction) -> Self {
        Self {
            parents: dag
                .admitted()
                .iter()
                .map(|node| {
                    (
                        node.operation().unsigned.operation_id,
                        node.causal_governance_parents().to_vec(),
                    )
                })
                .collect(),
            ancestry_cache: BTreeMap::new(),
            ancestry_steps: 0,
        }
    }

    fn is_ancestor(
        &mut self,
        ancestor: RoomOperationId,
        descendant: RoomOperationId,
    ) -> Result<bool, RoomGovernanceReduceError> {
        if ancestor == descendant {
            return Ok(true);
        }
        if let Some(cached) = self.ancestry_cache.get(&(ancestor, descendant)) {
            return Ok(*cached);
        }
        let mut pending = vec![descendant];
        let mut visited = BTreeSet::new();
        let mut found = false;
        while let Some(current) = pending.pop() {
            self.ancestry_steps = self
                .ancestry_steps
                .checked_add(1)
                .ok_or(RoomGovernanceReduceError::AncestryWorkLimit)?;
            if self.ancestry_steps > MAX_SEMANTIC_ANCESTRY_STEPS {
                return Err(RoomGovernanceReduceError::AncestryWorkLimit);
            }
            if !visited.insert(current) {
                continue;
            }
            for parent in self.parents.get(&current).into_iter().flatten() {
                if *parent == ancestor {
                    found = true;
                    break;
                }
                pending.push(*parent);
            }
            if found {
                break;
            }
        }
        self.ancestry_cache.insert((ancestor, descendant), found);
        Ok(found)
    }

    fn concurrent(
        &mut self,
        left: RoomOperationId,
        right: RoomOperationId,
    ) -> Result<bool, RoomGovernanceReduceError> {
        Ok(!self.is_ancestor(left, right)? && !self.is_ancestor(right, left)?)
    }
}

struct PassResult {
    states: BTreeMap<RoomOperationId, InternalState>,
    accepted: BTreeSet<RoomOperationId>,
    consumed_invites: BTreeMap<RoomOperationId, Option<RoomOperationId>>,
    rejected: BTreeMap<RoomOperationId, RoomGovernanceRejectionReason>,
}

pub fn reduce_room_governance(
    input: RoomGovernanceInput<'_>,
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    reduce_room_governance_with_verifier(input.dag, |_, _| false)
}

pub(crate) fn reduce_room_governance_with_cutoffs(
    dag: &RoomGovernanceDagReduction,
    cutoffs: &[crate::ban_cutoff::VerifiedRoomBanCutoff],
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    reduce_room_governance_with_verifier(dag, |operation_id, action| {
        cutoffs
            .iter()
            .any(|verified| verified.matches(operation_id, action))
    })
}

fn reduce_room_governance_with_verifier(
    dag: &RoomGovernanceDagReduction,
    cutoff_is_verified: impl Fn(
        RoomOperationId,
        &hub_core::room_governance::RoomGovernanceAction,
    ) -> bool,
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    let mut graph = DagGraph::new(dag);
    let mut forced = concurrent_transfer_rejections(dag, &mut graph)?;

    loop {
        let pass = reduce_once(dag, &forced, &mut graph)?;
        let mut changed = false;
        for denial in dag.admitted().iter().filter(|node| {
            pass.accepted
                .contains(&node.operation().unsigned.operation_id)
                && matches!(
                    node.action().action_kind,
                    RoomGovernanceActionKind::ROLE_REVOKED
                        | RoomGovernanceActionKind::ACCOUNT_BANNED
                )
        }) {
            let denial_id = denial.operation().unsigned.operation_id;
            let target = denial.action().target_account_id;
            for operation in dag.admitted() {
                let operation_id = operation.operation().unsigned.operation_id;
                if operation.operation().unsigned.id_body.author_account_id == target
                    && pass.accepted.contains(&operation_id)
                    && graph.concurrent(denial_id, operation_id)?
                    && !forced.contains_key(&operation_id)
                {
                    forced.insert(
                        operation_id,
                        RoomGovernanceRejectionReason::ConcurrentRevocation,
                    );
                    changed = true;
                }
                if operation.action().action_kind == RoomGovernanceActionKind::OWNERSHIP_TRANSFERRED
                    && operation.action().target_account_id == target
                    && pass.accepted.contains(&operation_id)
                    && graph.concurrent(denial_id, operation_id)?
                    && !forced.contains_key(&operation_id)
                {
                    forced.insert(
                        operation_id,
                        RoomGovernanceRejectionReason::ConcurrentTargetDenial,
                    );
                    changed = true;
                }
                if operation.action().action_kind == RoomGovernanceActionKind::INVITE_CREATED
                    && operation.action().target_account_id == target
                    && pass.accepted.contains(&operation_id)
                    && graph.concurrent(denial_id, operation_id)?
                    && !forced.contains_key(&operation_id)
                {
                    forced.insert(
                        operation_id,
                        RoomGovernanceRejectionReason::ConcurrentTargetDenial,
                    );
                    changed = true;
                }
            }
        }
        if !changed {
            validate_final_ban_cutoffs(dag, &pass, &cutoff_is_verified)?;
            return finish_reduction(dag, pass, &mut graph);
        }
    }
}

fn validate_final_ban_cutoffs(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    cutoff_is_verified: &impl Fn(
        RoomOperationId,
        &hub_core::room_governance::RoomGovernanceAction,
    ) -> bool,
) -> Result<(), RoomGovernanceReduceError> {
    for node in dag.admitted().iter().filter(|node| {
        node.action().action_kind == RoomGovernanceActionKind::ACCOUNT_BANNED
            && pass
                .accepted
                .contains(&node.operation().unsigned.operation_id)
    }) {
        let operation_id = node.operation().unsigned.operation_id;
        if !cutoff_is_verified(operation_id, node.action()) {
            return Err(RoomGovernanceReduceError::MissingBanCutoff { operation_id });
        }
    }
    Ok(())
}

fn concurrent_transfer_rejections(
    dag: &RoomGovernanceDagReduction,
    graph: &mut DagGraph,
) -> Result<BTreeMap<RoomOperationId, RoomGovernanceRejectionReason>, RoomGovernanceReduceError> {
    let transfers: Vec<_> = dag
        .admitted()
        .iter()
        .filter(|node| node.action().action_kind == RoomGovernanceActionKind::OWNERSHIP_TRANSFERRED)
        .map(|node| {
            (
                node.operation().unsigned.operation_id,
                node.operation().unsigned.id_body.author_account_id,
            )
        })
        .collect();
    let mut rejected = BTreeMap::new();
    for (index, (left, left_author)) in transfers.iter().enumerate() {
        for (right, right_author) in transfers.iter().skip(index + 1) {
            if left_author == right_author && graph.concurrent(*left, *right)? {
                rejected.insert(
                    *left,
                    RoomGovernanceRejectionReason::ConcurrentOwnershipTransfer,
                );
                rejected.insert(
                    *right,
                    RoomGovernanceRejectionReason::ConcurrentOwnershipTransfer,
                );
            }
        }
    }
    Ok(rejected)
}

fn reduce_once(
    dag: &RoomGovernanceDagReduction,
    forced: &BTreeMap<RoomOperationId, RoomGovernanceRejectionReason>,
    graph: &mut DagGraph,
) -> Result<PassResult, RoomGovernanceReduceError> {
    let genesis = InternalState::genesis(dag.creator_account_id());
    let mut output = PassResult {
        states: BTreeMap::new(),
        accepted: BTreeSet::new(),
        consumed_invites: BTreeMap::new(),
        rejected: BTreeMap::new(),
    };
    for node in dag.admitted() {
        let operation = node.operation();
        let operation_id = operation.unsigned.operation_id;
        let parents = node.causal_governance_parents();
        let mut state = merge_parent_states(parents, &output.states, &genesis, graph)?;
        let consumed_invite = (node.action().action_kind == RoomGovernanceActionKind::ROLE_GRANTED)
            .then(|| state.invites.get(&node.action().target_account_id))
            .flatten()
            .filter(|event| event.granted)
            .map(|event| event.operation_id);
        if let Some(reason) = forced.get(&operation_id) {
            output.rejected.insert(operation_id, *reason);
        } else if let Err(reason) = apply_action(
            &mut state,
            operation_id,
            operation.unsigned.id_body.author_account_id,
            node.action(),
            dag.join_policy(),
        )? {
            output.rejected.insert(operation_id, reason);
        } else {
            output.accepted.insert(operation_id);
            if let Some(invite_operation_id) = consumed_invite {
                output
                    .consumed_invites
                    .entry(invite_operation_id)
                    .and_modify(|grant_operation_id| {
                        if *grant_operation_id != Some(operation_id) {
                            *grant_operation_id = None;
                        }
                    })
                    .or_insert(Some(operation_id));
            }
        }
        output.states.insert(operation_id, state);
    }
    Ok(output)
}

fn apply_action(
    state: &mut InternalState,
    operation_id: RoomOperationId,
    author: AccountId,
    action: &hub_core::room_governance::RoomGovernanceAction,
    join_policy: RoomJoinPolicy,
) -> Result<Result<(), RoomGovernanceRejectionReason>, RoomGovernanceReduceError> {
    if state.is_banned(author) {
        return Ok(Err(RoomGovernanceRejectionReason::AuthorBanned));
    }
    let author_is_owner = state.owner.account_id == author;
    let author_is_admin = state.is_admin(author);
    let target = action.target_account_id;
    let target_is_owner = state.owner.account_id == target;
    let target_is_admin = state.is_admin(target);
    let event = |granted| RoleEvent {
        operation_id,
        granted,
    };

    match action.action_kind {
        RoomGovernanceActionKind::ROLE_GRANTED | RoomGovernanceActionKind::ROLE_REVOKED => {
            let role = action.role.expect("validated governance action");
            if target_is_owner {
                return Ok(Err(RoomGovernanceRejectionReason::CannotTargetOwner));
            }
            if role == RoomRole::ADMIN {
                if !author_is_owner {
                    return Ok(Err(RoomGovernanceRejectionReason::OwnerRequired));
                }
                if action.action_kind == RoomGovernanceActionKind::ROLE_GRANTED {
                    if state.is_banned(target) {
                        return Ok(Err(RoomGovernanceRejectionReason::TargetBanned));
                    }
                    state.members.insert(target, event(true));
                    state.admins.insert(target, event(true));
                    state.invites.insert(target, event(false));
                } else {
                    state.admins.insert(target, event(false));
                }
                return Ok(Ok(()));
            }
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            if !author_is_owner && target_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminCannotTargetAdmin));
            }
            if action.action_kind == RoomGovernanceActionKind::ROLE_GRANTED {
                if state.is_banned(target) {
                    return Ok(Err(RoomGovernanceRejectionReason::TargetBanned));
                }
                state.members.insert(target, event(true));
                state.member_grants.insert(target, event(true));
                state.invites.insert(target, event(false));
            } else {
                state.members.insert(target, event(false));
                state.member_grants.insert(target, event(false));
                state.open_member_joins.insert(target, event(false));
                state.admins.insert(target, event(false));
            }
        }
        RoomGovernanceActionKind::ACCOUNT_BANNED => {
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            if target_is_owner {
                return Ok(Err(RoomGovernanceRejectionReason::CannotTargetOwner));
            }
            if !author_is_owner {
                if target_is_admin {
                    return Ok(Err(RoomGovernanceRejectionReason::AdminCannotTargetAdmin));
                }
                if !state.is_member(target) {
                    return Ok(Err(RoomGovernanceRejectionReason::TargetMustBeMember));
                }
            }
            let cutoff = action.ban_cutoff.expect("validated governance action");
            state.bans.entry(target).or_insert(BanRecord {
                operation_id,
                cutoff,
            });
            state.members.insert(target, event(false));
            state.member_grants.insert(target, event(false));
            state.open_member_joins.insert(target, event(false));
            state.admins.insert(target, event(false));
            state.invites.insert(target, event(false));
        }
        RoomGovernanceActionKind::OWNERSHIP_TRANSFERRED => {
            if !author_is_owner {
                return Ok(Err(RoomGovernanceRejectionReason::OwnerRequired));
            }
            if target_is_owner {
                return Ok(Err(RoomGovernanceRejectionReason::CannotTargetOwner));
            }
            if state.is_banned(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetBanned));
            }
            if !state.is_member(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetMustBeMember));
            }
            state.members.insert(author, event(true));
            state.admins.insert(author, event(true));
            state.members.insert(target, event(true));
            state.admins.insert(target, event(true));
            state.invites.insert(target, event(false));
            state.owner = OwnerClaim {
                operation_id: Some(operation_id),
                account_id: target,
            };
        }
        RoomGovernanceActionKind::INVITE_CREATED => {
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            if state.is_banned(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetBanned));
            }
            if state.is_member(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetAlreadyMember));
            }
            state.invites.insert(target, event(true));
        }
        RoomGovernanceActionKind::INVITE_REVOKED => {
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            state.invites.insert(target, event(false));
        }
        RoomGovernanceActionKind::OPEN_MEMBER_JOIN => {
            if target != author {
                return Ok(Err(
                    RoomGovernanceRejectionReason::OpenMemberJoinTargetMustBeAuthor,
                ));
            }
            if join_policy != RoomJoinPolicy::OPEN {
                return Ok(Err(
                    RoomGovernanceRejectionReason::OpenMemberJoinPolicyNotOpen,
                ));
            }
            if state.is_member(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetAlreadyMember));
            }
            state.members.insert(target, event(true));
            state.open_member_joins.insert(target, event(true));
            state.invites.insert(target, event(false));
        }
        _ => unreachable!("closed governance action registry"),
    }
    Ok(Ok(()))
}

fn merge_parent_states(
    parents: &[RoomOperationId],
    states: &BTreeMap<RoomOperationId, InternalState>,
    genesis: &InternalState,
    graph: &mut DagGraph,
) -> Result<InternalState, RoomGovernanceReduceError> {
    let Some((first, rest)) = parents.split_first() else {
        return Ok(genesis.clone());
    };
    let mut merged = states[first].clone();
    for parent in rest {
        merged = merge_states(merged, &states[parent], graph)?;
    }
    Ok(merged)
}

fn merge_states(
    mut left: InternalState,
    right: &InternalState,
    graph: &mut DagGraph,
) -> Result<InternalState, RoomGovernanceReduceError> {
    left.owner = merge_owner(&left.owner, &right.owner, graph)?;
    merge_role_maps(&mut left.members, &right.members, graph)?;
    merge_role_maps(&mut left.member_grants, &right.member_grants, graph)?;
    merge_role_maps(&mut left.open_member_joins, &right.open_member_joins, graph)?;
    merge_role_maps(&mut left.admins, &right.admins, graph)?;
    merge_role_maps(&mut left.invites, &right.invites, graph)?;
    for (account, ban) in &right.bans {
        match left.bans.get(account) {
            None => {
                left.bans.insert(*account, ban.clone());
            }
            Some(current) if current.operation_id == ban.operation_id => {}
            Some(current) => {
                if graph.is_ancestor(ban.operation_id, current.operation_id)? {
                    continue;
                }
                if graph.is_ancestor(current.operation_id, ban.operation_id)?
                    || ban.operation_id < current.operation_id
                {
                    left.bans.insert(*account, ban.clone());
                }
            }
        }
    }
    Ok(left)
}

fn merge_owner(
    left: &OwnerClaim,
    right: &OwnerClaim,
    graph: &mut DagGraph,
) -> Result<OwnerClaim, RoomGovernanceReduceError> {
    if left == right {
        return Ok(left.clone());
    }
    match (left.operation_id, right.operation_id) {
        (None, Some(_)) => Ok(right.clone()),
        (Some(_), None) => Ok(left.clone()),
        (Some(left_id), Some(right_id)) if graph.is_ancestor(left_id, right_id)? => {
            Ok(right.clone())
        }
        (Some(left_id), Some(right_id)) if graph.is_ancestor(right_id, left_id)? => {
            Ok(left.clone())
        }
        _ => Err(RoomGovernanceReduceError::OwnershipMergeConflict),
    }
}

fn merge_role_maps(
    left: &mut BTreeMap<AccountId, RoleEvent>,
    right: &BTreeMap<AccountId, RoleEvent>,
    graph: &mut DagGraph,
) -> Result<(), RoomGovernanceReduceError> {
    for (account, event) in right {
        let Some(current) = left.get(account).copied() else {
            left.insert(*account, *event);
            continue;
        };
        if current.operation_id == event.operation_id {
            continue;
        }
        let selected = if graph.is_ancestor(current.operation_id, event.operation_id)? {
            *event
        } else if graph.is_ancestor(event.operation_id, current.operation_id)? {
            current
        } else if current.granted != event.granted {
            if current.granted { *event } else { current }
        } else if event.operation_id < current.operation_id {
            *event
        } else {
            current
        };
        left.insert(*account, selected);
    }
    Ok(())
}

fn finish_reduction(
    dag: &RoomGovernanceDagReduction,
    pass: PassResult,
    graph: &mut DagGraph,
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    let genesis = InternalState::genesis(dag.creator_account_id());
    let final_state = merge_parent_states(dag.heads(), &pass.states, &genesis, graph)?;
    let state = public_state(&final_state);
    let current_member_grants = final_state
        .member_grants
        .iter()
        .filter(|(account_id, event)| event.granted && !final_state.is_banned(**account_id))
        .map(|(account_id, event)| (*account_id, event.operation_id))
        .collect();
    let current_member_denials = final_state
        .member_grants
        .iter()
        .filter(|(account_id, event)| {
            !event.granted
                && !final_state.is_member(**account_id)
                && !final_state.is_banned(**account_id)
        })
        .map(|(account_id, event)| (*account_id, event.operation_id))
        .collect();
    let current_open_member_joins = final_state
        .open_member_joins
        .iter()
        .filter(|(account_id, event)| {
            event.granted
                && final_state.is_member(**account_id)
                && !final_state.is_banned(**account_id)
        })
        .map(|(account_id, event)| (*account_id, event.operation_id))
        .collect::<Vec<_>>();
    let mut current_open_member_join_witnesses = Vec::new();
    for (account_id, canonical_operation_id) in &current_open_member_joins {
        for node in dag.admitted().iter().filter(|node| {
            node.action().action_kind == RoomGovernanceActionKind::OPEN_MEMBER_JOIN
                && node.action().target_account_id == *account_id
                && pass
                    .accepted
                    .contains(&node.operation().unsigned.operation_id)
        }) {
            let operation_id = node.operation().unsigned.operation_id;
            if operation_id == *canonical_operation_id
                || !graph.is_ancestor(operation_id, *canonical_operation_id)?
            {
                current_open_member_join_witnesses.push((*account_id, operation_id));
            }
        }
    }
    current_open_member_join_witnesses.sort_unstable();
    let mut accepted_invites = dag
        .admitted()
        .iter()
        .filter(|node| {
            node.action().action_kind == RoomGovernanceActionKind::INVITE_CREATED
                && pass
                    .accepted
                    .contains(&node.operation().unsigned.operation_id)
        })
        .map(|node| {
            let operation_id = node.operation().unsigned.operation_id;
            let target_account_id = node.action().target_account_id;
            let state = if final_state
                .invites
                .get(&target_account_id)
                .is_some_and(|event| event.granted && event.operation_id == operation_id)
            {
                AcceptedRoomInviteState::Active
            } else if let Some(member_grant_operation_id) = pass.consumed_invites.get(&operation_id)
            {
                AcceptedRoomInviteState::Consumed {
                    member_grant_operation_id: *member_grant_operation_id,
                }
            } else {
                AcceptedRoomInviteState::Revoked
            };
            AcceptedRoomInvite {
                target_account_id,
                operation_id,
                state,
            }
        })
        .collect::<Vec<_>>();
    accepted_invites.sort_unstable_by_key(|invite| invite.operation_id);
    let accepted = pass
        .accepted
        .into_iter()
        .map(|operation_id| AcceptedRoomGovernance { operation_id })
        .collect();
    let rejected = pass
        .rejected
        .into_iter()
        .map(|(operation_id, reason)| RejectedSemanticRoomGovernance {
            operation_id,
            reason,
        })
        .collect();
    Ok(RoomGovernanceReduction {
        state,
        current_member_grants,
        current_member_denials,
        current_open_member_joins,
        current_open_member_join_witnesses,
        accepted_invites,
        accepted,
        rejected,
    })
}

fn public_state(state: &InternalState) -> RoomGovernanceState {
    let mut accounts: BTreeSet<_> = state
        .members
        .keys()
        .chain(state.admins.keys())
        .copied()
        .collect();
    accounts.insert(state.owner.account_id);
    let members = accounts
        .iter()
        .filter(|account| state.is_member(**account))
        .copied()
        .collect();
    let admins = accounts
        .iter()
        .filter(|account| state.is_admin(**account))
        .copied()
        .collect();
    let bans = state
        .bans
        .iter()
        .map(|(account_id, ban)| RoomGovernanceStateBan {
            account_id: *account_id,
            operation_id: ban.operation_id,
            cutoff: ban.cutoff,
        })
        .collect();
    let invites = state
        .invites
        .iter()
        .filter(|(account_id, event)| event.granted && !state.is_member(**account_id))
        .map(|(target_account_id, event)| RoomGovernanceStateInvite {
            target_account_id: *target_account_id,
            operation_id: event.operation_id,
        })
        .collect();
    RoomGovernanceState {
        owner_account_id: state.owner.account_id,
        members,
        admins,
        invites,
        bans,
    }
}
