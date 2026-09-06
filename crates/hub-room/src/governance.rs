use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    ids::{
        AccountId, RoomApprovalJoinRequestDigest, RoomJoinLinkId, RoomJoinLinkSecretCommitment,
        RoomOperationId,
    },
    room::RoomJoinPolicy,
    room_approval_join::RoomAdminAuthorityWitness,
    room_governance::{
        DecodedRoomGovernanceAction, RoomApprovalMemberJoinAction, RoomBanCutoff,
        RoomJoinLinkCreatedAction, RoomJoinLinkRevokedAction, RoomRole, derive_room_join_link_id,
    },
    room_governance_evidence::{
        RoomGovernanceEvidenceCatalog, RoomGovernanceEvidenceDispositionCode,
        RoomGovernanceEvidenceRecord, RoomGovernanceSemanticReasonCode,
    },
    room_join::{RoomMembershipWitness, RoomMembershipWitnessKind},
    wire::WireVersion,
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
    ApprovalPolicyRequired,
    InvalidLinkGeneration,
    IncompleteLinkFrontier,
    InvalidPriorLinkOperation,
    LinkGenerationOverflow,
    LinkCreateNotWinning,
    LinkGenerationClosed,
    ApprovalRequestAlreadyGranted,
    ApprovalRequestLinkMismatch,
    ApprovalGrantPrecededByLinkClosure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedSemanticRoomGovernance {
    pub operation_id: RoomOperationId,
    pub reason: RoomGovernanceRejectionReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoomGovernanceEvidenceDisposition {
    AcceptedEffect,
    PermissionNoEffect(RoomGovernanceRejectionReason),
    ConcurrentNoEffect(RoomGovernanceRejectionReason),
}

impl RoomGovernanceEvidenceDisposition {
    pub(crate) const fn from_rejection(
        reason: RoomGovernanceRejectionReason,
    ) -> Result<Self, RoomGovernanceEvidenceError> {
        match reason {
            RoomGovernanceRejectionReason::ConcurrentOwnershipTransfer
            | RoomGovernanceRejectionReason::ConcurrentRevocation
            | RoomGovernanceRejectionReason::ConcurrentTargetDenial => {
                Ok(Self::ConcurrentNoEffect(reason))
            }
            RoomGovernanceRejectionReason::AuthorBanned => {
                Err(RoomGovernanceEvidenceError::InvalidRoomSafety)
            }
            RoomGovernanceRejectionReason::OwnerRequired
            | RoomGovernanceRejectionReason::AdminRequired
            | RoomGovernanceRejectionReason::CannotTargetOwner
            | RoomGovernanceRejectionReason::AdminCannotTargetAdmin
            | RoomGovernanceRejectionReason::TargetMustBeMember
            | RoomGovernanceRejectionReason::TargetAlreadyMember
            | RoomGovernanceRejectionReason::TargetBanned
            | RoomGovernanceRejectionReason::OpenMemberJoinPolicyNotOpen
            | RoomGovernanceRejectionReason::OpenMemberJoinTargetMustBeAuthor
            | RoomGovernanceRejectionReason::ApprovalPolicyRequired
            | RoomGovernanceRejectionReason::InvalidLinkGeneration
            | RoomGovernanceRejectionReason::IncompleteLinkFrontier
            | RoomGovernanceRejectionReason::InvalidPriorLinkOperation
            | RoomGovernanceRejectionReason::LinkGenerationOverflow
            | RoomGovernanceRejectionReason::LinkCreateNotWinning
            | RoomGovernanceRejectionReason::LinkGenerationClosed
            | RoomGovernanceRejectionReason::ApprovalRequestAlreadyGranted
            | RoomGovernanceRejectionReason::ApprovalRequestLinkMismatch
            | RoomGovernanceRejectionReason::ApprovalGrantPrecededByLinkClosure => {
                Ok(Self::PermissionNoEffect(reason))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomGovernanceEvidence {
    operation_id: RoomOperationId,
    disposition: RoomGovernanceEvidenceDisposition,
}

impl RoomGovernanceEvidence {
    #[must_use]
    pub const fn operation_id(&self) -> RoomOperationId {
        self.operation_id
    }

    #[must_use]
    pub const fn disposition(&self) -> RoomGovernanceEvidenceDisposition {
        self.disposition
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGovernanceEvidenceSet {
    records: Vec<RoomGovernanceEvidence>,
}

impl RoomGovernanceEvidenceSet {
    #[must_use]
    pub fn records(&self) -> &[RoomGovernanceEvidence] {
        &self.records
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub(crate) fn canonical_catalog(
        &self,
        room_id: hub_core::ids::RoomId,
    ) -> Result<RoomGovernanceEvidenceCatalog, RoomGovernanceEvidenceError> {
        let records = self
            .records
            .iter()
            .map(|record| {
                let (disposition, semantic_reason) = match record.disposition {
                    RoomGovernanceEvidenceDisposition::AcceptedEffect => {
                        (RoomGovernanceEvidenceDispositionCode::ACCEPTED_EFFECT, None)
                    }
                    RoomGovernanceEvidenceDisposition::PermissionNoEffect(reason) => (
                        RoomGovernanceEvidenceDispositionCode::PERMISSION_NO_EFFECT,
                        Some(reason.canonical_code()),
                    ),
                    RoomGovernanceEvidenceDisposition::ConcurrentNoEffect(reason) => (
                        RoomGovernanceEvidenceDispositionCode::CONCURRENT_NO_EFFECT,
                        Some(reason.canonical_code()),
                    ),
                };
                RoomGovernanceEvidenceRecord {
                    version: WireVersion::new(),
                    operation_id: record.operation_id,
                    disposition,
                    semantic_reason,
                }
            })
            .collect();
        Ok(RoomGovernanceEvidenceCatalog {
            version: WireVersion::new(),
            room_id,
            records: BoundedVec::new(records)
                .map_err(|_| RoomGovernanceEvidenceError::CatalogLimit)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomGovernanceEvidenceError {
    #[error("banned-author governance cannot enter installed room evidence")]
    InvalidRoomSafety,
    #[error("one governance operation has conflicting evidence dispositions")]
    ConflictingDisposition,
    #[error("room governance evidence exceeds the canonical catalog bound")]
    CatalogLimit,
}

impl RoomGovernanceRejectionReason {
    const fn canonical_code(self) -> RoomGovernanceSemanticReasonCode {
        match self {
            Self::ConcurrentOwnershipTransfer => {
                RoomGovernanceSemanticReasonCode::CONCURRENT_OWNERSHIP_TRANSFER
            }
            Self::ConcurrentRevocation => RoomGovernanceSemanticReasonCode::CONCURRENT_REVOCATION,
            Self::ConcurrentTargetDenial => {
                RoomGovernanceSemanticReasonCode::CONCURRENT_TARGET_DENIAL
            }
            Self::AuthorBanned => unreachable!(),
            Self::OwnerRequired => RoomGovernanceSemanticReasonCode::OWNER_REQUIRED,
            Self::AdminRequired => RoomGovernanceSemanticReasonCode::ADMIN_REQUIRED,
            Self::CannotTargetOwner => RoomGovernanceSemanticReasonCode::CANNOT_TARGET_OWNER,
            Self::AdminCannotTargetAdmin => {
                RoomGovernanceSemanticReasonCode::ADMIN_CANNOT_TARGET_ADMIN
            }
            Self::TargetMustBeMember => RoomGovernanceSemanticReasonCode::TARGET_MUST_BE_MEMBER,
            Self::TargetAlreadyMember => RoomGovernanceSemanticReasonCode::TARGET_ALREADY_MEMBER,
            Self::TargetBanned => RoomGovernanceSemanticReasonCode::TARGET_BANNED,
            Self::OpenMemberJoinPolicyNotOpen => {
                RoomGovernanceSemanticReasonCode::OPEN_MEMBER_JOIN_POLICY_NOT_OPEN
            }
            Self::OpenMemberJoinTargetMustBeAuthor => {
                RoomGovernanceSemanticReasonCode::OPEN_MEMBER_JOIN_TARGET_MUST_BE_AUTHOR
            }
            Self::ApprovalPolicyRequired => {
                RoomGovernanceSemanticReasonCode::APPROVAL_POLICY_REQUIRED
            }
            Self::InvalidLinkGeneration => {
                RoomGovernanceSemanticReasonCode::INVALID_LINK_GENERATION
            }
            Self::IncompleteLinkFrontier => {
                RoomGovernanceSemanticReasonCode::INCOMPLETE_LINK_FRONTIER
            }
            Self::InvalidPriorLinkOperation => {
                RoomGovernanceSemanticReasonCode::INVALID_PRIOR_LINK_OPERATION
            }
            Self::LinkGenerationOverflow => {
                RoomGovernanceSemanticReasonCode::LINK_GENERATION_OVERFLOW
            }
            Self::LinkCreateNotWinning => RoomGovernanceSemanticReasonCode::LINK_CREATE_NOT_WINNING,
            Self::LinkGenerationClosed => RoomGovernanceSemanticReasonCode::LINK_GENERATION_CLOSED,
            Self::ApprovalRequestAlreadyGranted => {
                RoomGovernanceSemanticReasonCode::APPROVAL_REQUEST_ALREADY_GRANTED
            }
            Self::ApprovalRequestLinkMismatch => {
                RoomGovernanceSemanticReasonCode::APPROVAL_REQUEST_LINK_MISMATCH
            }
            Self::ApprovalGrantPrecededByLinkClosure => {
                RoomGovernanceSemanticReasonCode::APPROVAL_GRANT_PRECEDED_BY_LINK_CLOSURE
            }
        }
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomGovernanceStateJoinLink {
    pub link_id: RoomJoinLinkId,
    pub generation: u64,
    pub secret_commitment: RoomJoinLinkSecretCommitment,
    pub create_operation_id: RoomOperationId,
    pub creator_account_id: AccountId,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptedRoomJoinLinkCreateState {
    Active,
    Revoked,
    Superseded,
    Tombstoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcceptedRoomJoinLinkCreate {
    pub generation: u64,
    pub operation_id: RoomOperationId,
    pub state: AcceptedRoomJoinLinkCreateState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGovernanceState {
    pub owner_account_id: AccountId,
    pub members: Vec<AccountId>,
    pub admins: Vec<AccountId>,
    pub invites: Vec<RoomGovernanceStateInvite>,
    pub bans: Vec<RoomGovernanceStateBan>,
    pub current_join_link: Option<RoomGovernanceStateJoinLink>,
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
    governance_heads: Vec<RoomOperationId>,
    current_member_grants: Vec<(AccountId, RoomOperationId)>,
    current_member_denials: Vec<(AccountId, RoomOperationId)>,
    current_open_member_joins: Vec<(AccountId, RoomOperationId)>,
    current_open_member_join_witnesses: Vec<(AccountId, RoomOperationId)>,
    current_approval_member_joins: Vec<(AccountId, RoomOperationId)>,
    approval_member_join_witnesses: Vec<(AccountId, RoomOperationId)>,
    accepted_invites: Vec<AcceptedRoomInvite>,
    accepted_join_link_creates: Vec<AcceptedRoomJoinLinkCreate>,
    current_admin_authority_witnesses: Vec<(AccountId, RoomAdminAuthorityWitness)>,
    join_link_frontier: Vec<RoomOperationId>,
    accepted: Vec<AcceptedRoomGovernance>,
    rejected: Vec<RejectedSemanticRoomGovernance>,
}

impl RoomGovernanceReduction {
    #[must_use]
    pub const fn state(&self) -> &RoomGovernanceState {
        &self.state
    }

    /// Exact complete head set of the causally admitted governance DAG.
    #[must_use]
    pub fn governance_heads(&self) -> &[RoomOperationId] {
        &self.governance_heads
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedRoomGovernance] {
        &self.accepted
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedSemanticRoomGovernance] {
        &self.rejected
    }

    /// Returns the exact sorted governance evidence eligible for the S13
    /// persistence boundary. This does not change admission or grant authority.
    pub fn installable_evidence(
        &self,
    ) -> Result<RoomGovernanceEvidenceSet, RoomGovernanceEvidenceError> {
        let mut evidence = Vec::with_capacity(self.accepted.len() + self.rejected.len());
        evidence.extend(self.accepted.iter().map(|accepted| RoomGovernanceEvidence {
            operation_id: accepted.operation_id,
            disposition: RoomGovernanceEvidenceDisposition::AcceptedEffect,
        }));
        for rejected in &self.rejected {
            evidence.push(RoomGovernanceEvidence {
                operation_id: rejected.operation_id,
                disposition: RoomGovernanceEvidenceDisposition::from_rejection(rejected.reason)?,
            });
        }
        evidence.sort_by_key(|item| item.operation_id);
        if evidence
            .windows(2)
            .any(|pair| pair[0].operation_id == pair[1].operation_id)
        {
            return Err(RoomGovernanceEvidenceError::ConflictingDisposition);
        }
        Ok(RoomGovernanceEvidenceSet { records: evidence })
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
    pub fn has_current_approval_member_join(
        &self,
        account_id: AccountId,
        operation_id: RoomOperationId,
    ) -> bool {
        self.approval_member_join_witnesses
            .binary_search(&(account_id, operation_id))
            .is_ok()
    }

    #[must_use]
    pub fn current_approval_member_join_operation_id(
        &self,
        account_id: AccountId,
    ) -> Option<RoomOperationId> {
        self.current_approval_member_joins
            .binary_search_by_key(&account_id, |(account_id, _)| *account_id)
            .ok()
            .map(|index| self.current_approval_member_joins[index].1)
    }

    #[must_use]
    pub fn current_membership_witness(
        &self,
        account_id: AccountId,
    ) -> Option<RoomMembershipWitness> {
        self.current_member_grant_operation_id(account_id)
            .map(RoomMembershipWitness::admin_grant)
            .or_else(|| {
                self.current_approval_member_join_operation_id(account_id)
                    .map(RoomMembershipWitness::admin_grant)
            })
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
                || self.has_current_approval_member_join(account_id, witness.operation_id)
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

    #[must_use]
    pub const fn current_join_link(&self) -> Option<&RoomGovernanceStateJoinLink> {
        self.state.current_join_link.as_ref()
    }

    #[must_use]
    pub fn accepted_join_link_create(
        &self,
        operation_id: RoomOperationId,
    ) -> Option<AcceptedRoomJoinLinkCreateState> {
        self.accepted_join_link_creates
            .binary_search_by_key(&operation_id, |link| link.operation_id)
            .ok()
            .map(|index| self.accepted_join_link_creates[index].state)
    }

    /// Returns the highest-generation accepted winning link create, including
    /// a winner whose generation has since been revoked or superseded.
    #[must_use]
    pub fn latest_accepted_join_link_create(&self) -> Option<AcceptedRoomJoinLinkCreate> {
        self.accepted_join_link_creates
            .iter()
            .copied()
            .filter(|link| link.state != AcceptedRoomJoinLinkCreateState::Tombstoned)
            .max_by_key(|link| link.generation)
    }

    /// Returns the exact operation class establishing current non-banned admin authority.
    #[must_use]
    pub fn current_admin_authority_witness(
        &self,
        account_id: AccountId,
    ) -> Option<RoomAdminAuthorityWitness> {
        self.current_admin_authority_witnesses
            .binary_search_by_key(&account_id, |(candidate, _)| *candidate)
            .ok()
            .map(|index| self.current_admin_authority_witnesses[index].1)
    }

    #[must_use]
    pub fn join_link_frontier(&self) -> &[RoomOperationId] {
        &self.join_link_frontier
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
    #[error("room join-link projection is invalid")]
    InvalidLinkProjection,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LinkCreateRecord {
    operation_id: RoomOperationId,
    author_account_id: AccountId,
    action: RoomJoinLinkCreatedAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct LinkGenerationState {
    creates: BTreeMap<RoomOperationId, LinkCreateRecord>,
    revokes: BTreeMap<RoomOperationId, RoomJoinLinkRevokedAction>,
}

impl LinkGenerationState {
    fn winning_create(&self) -> Option<LinkCreateRecord> {
        self.creates.values().next().copied()
    }

    fn is_closed(&self) -> bool {
        !self.revokes.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ApprovalGrantRecord {
    operation_id: RoomOperationId,
    action: RoomApprovalMemberJoinAction,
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
    link_generations: BTreeMap<u64, LinkGenerationState>,
    approval_grants:
        BTreeMap<RoomApprovalJoinRequestDigest, BTreeMap<RoomOperationId, ApprovalGrantRecord>>,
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
            link_generations: BTreeMap::new(),
            approval_grants: BTreeMap::new(),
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

    fn current_link_generation(&self) -> Option<(u64, &LinkGenerationState)> {
        self.link_generations
            .last_key_value()
            .map(|(generation, state)| (*generation, state))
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
    cutoff_is_verified: impl Fn(RoomOperationId, &DecodedRoomGovernanceAction) -> bool,
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    let mut graph = DagGraph::new(dag);
    let concurrent_transfers = concurrent_transfer_rejections(dag, &mut graph)?;
    let mut approval_dependent_transfers = BTreeMap::new();

    loop {
        let mut forced = concurrent_transfers.clone();
        forced.extend(
            approval_dependent_transfers
                .iter()
                .map(|(id, reason)| (*id, *reason)),
        );

        let authority_pass = loop {
            let pass = reduce_once(dag, &forced, &mut graph)?;
            if !add_concurrent_denial_rejections(dag, &pass, &mut forced, &mut graph)? {
                break pass;
            }
        };

        // Link-topology rejections are derived only after non-link authority has
        // settled. Settle one generation at a time so removing an invalid winner
        // recomputes every later generation before any later rejection is kept.
        // Rebuild this layer on every outer pass for authority-driven changes.
        let mut pass = authority_pass;
        loop {
            let rejections = link_action_rejections(dag, &pass, &mut graph)?;
            let Some(generation) = rejections
                .iter()
                .map(|(generation, _, _)| *generation)
                .min()
            else {
                break;
            };
            let mut changed = false;
            for (_, operation_id, reason) in rejections
                .into_iter()
                .filter(|(candidate, _, _)| *candidate == generation)
            {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    forced.entry(operation_id)
                {
                    entry.insert(reason);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            pass = reduce_once(dag, &forced, &mut graph)?;
        }

        let genesis = InternalState::genesis(dag.creator_account_id());
        let final_state = merge_parent_states(dag.heads(), &pass.states, &genesis, &mut graph)?;
        let projection = project_join_links_and_approval(dag, &pass, &final_state, &mut graph)?;
        let changed = add_approval_dependent_transfer_rejections(
            dag,
            &pass,
            &projection,
            &mut approval_dependent_transfers,
            &mut graph,
        )?;
        if changed {
            continue;
        }

        validate_final_ban_cutoffs(dag, &pass, &cutoff_is_verified)?;
        return finish_reduction(dag, pass, &mut graph);
    }
}

fn add_concurrent_denial_rejections(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    forced: &mut BTreeMap<RoomOperationId, RoomGovernanceRejectionReason>,
    graph: &mut DagGraph,
) -> Result<bool, RoomGovernanceReduceError> {
    let mut changed = false;
    for denial in dag.admitted().iter().filter(|node| {
        pass.accepted
            .contains(&node.operation().unsigned.operation_id)
            && matches!(
                node.action(),
                DecodedRoomGovernanceAction::RoleRevoked(_)
                    | DecodedRoomGovernanceAction::AccountBanned(_)
            )
    }) {
        let denial_id = denial.operation().unsigned.operation_id;
        let target = denial
            .action()
            .target_account_id()
            .expect("targeted denial action");
        for operation in dag.admitted() {
            let operation_id = operation.operation().unsigned.operation_id;
            let rejection = if operation.operation().unsigned.id_body.author_account_id == target
                && pass.accepted.contains(&operation_id)
                && graph.concurrent(denial_id, operation_id)?
            {
                Some(RoomGovernanceRejectionReason::ConcurrentRevocation)
            } else if matches!(
                operation.action(),
                DecodedRoomGovernanceAction::OwnershipTransferred(action)
                    | DecodedRoomGovernanceAction::InviteCreated(action)
                    if action.target_account_id == target
            ) && pass.accepted.contains(&operation_id)
                && graph.concurrent(denial_id, operation_id)?
            {
                Some(RoomGovernanceRejectionReason::ConcurrentTargetDenial)
            } else {
                None
            };
            if let Some(reason) = rejection
                && let std::collections::btree_map::Entry::Vacant(entry) =
                    forced.entry(operation_id)
            {
                entry.insert(reason);
                changed = true;
            }
        }
    }
    Ok(changed)
}

fn link_action_rejections(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    graph: &mut DagGraph,
) -> Result<Vec<(u64, RoomOperationId, RoomGovernanceRejectionReason)>, RoomGovernanceReduceError> {
    let accepted = dag
        .admitted()
        .iter()
        .filter(|node| {
            pass.accepted
                .contains(&node.operation().unsigned.operation_id)
        })
        .collect::<Vec<_>>();
    let mut creates = BTreeMap::<u64, Vec<(RoomOperationId, RoomJoinLinkCreatedAction)>>::new();
    let mut link_actions = BTreeMap::<u64, Vec<RoomOperationId>>::new();
    for node in &accepted {
        let operation_id = node.operation().unsigned.operation_id;
        match node.action() {
            DecodedRoomGovernanceAction::JoinLinkCreated(action) => {
                creates
                    .entry(action.generation)
                    .or_default()
                    .push((operation_id, *action));
                link_actions
                    .entry(action.generation)
                    .or_default()
                    .push(operation_id);
            }
            DecodedRoomGovernanceAction::JoinLinkRevoked(action) => {
                link_actions
                    .entry(action.generation)
                    .or_default()
                    .push(operation_id);
            }
            _ => {}
        }
    }
    for values in creates.values_mut() {
        values.sort_unstable_by_key(|(operation_id, _)| *operation_id);
    }
    let mut rejected = Vec::new();
    for node in accepted {
        let operation_id = node.operation().unsigned.operation_id;
        match node.action() {
            DecodedRoomGovernanceAction::JoinLinkCreated(action) if action.generation > 1 => {
                let Some(previous) = creates.get(&(action.generation - 1)) else {
                    rejected.push((
                        action.generation,
                        operation_id,
                        RoomGovernanceRejectionReason::InvalidLinkGeneration,
                    ));
                    continue;
                };
                if action.prior_link_operation_id != Some(previous[0].0) {
                    rejected.push((
                        action.generation,
                        operation_id,
                        RoomGovernanceRejectionReason::InvalidPriorLinkOperation,
                    ));
                    continue;
                }
                let complete = link_actions
                    .get(&(action.generation - 1))
                    .into_iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<_>>();
                let mut missing = false;
                for predecessor in complete {
                    if !graph.is_ancestor(predecessor, operation_id)? {
                        missing = true;
                        break;
                    }
                }
                if missing {
                    rejected.push((
                        action.generation,
                        operation_id,
                        RoomGovernanceRejectionReason::IncompleteLinkFrontier,
                    ));
                }
            }
            DecodedRoomGovernanceAction::JoinLinkRevoked(action) => {
                let target_exists = creates.get(&action.generation).is_some_and(|values| {
                    values
                        .iter()
                        .any(|(create_id, _)| *create_id == action.link_create_operation_id)
                });
                if !target_exists
                    || !graph.is_ancestor(action.link_create_operation_id, operation_id)?
                {
                    rejected.push((
                        action.generation,
                        operation_id,
                        RoomGovernanceRejectionReason::LinkCreateNotWinning,
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(rejected)
}

fn validate_final_ban_cutoffs(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    cutoff_is_verified: &impl Fn(RoomOperationId, &DecodedRoomGovernanceAction) -> bool,
) -> Result<(), RoomGovernanceReduceError> {
    for node in dag.admitted().iter().filter(|node| {
        matches!(node.action(), DecodedRoomGovernanceAction::AccountBanned(_))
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
        .filter(|node| {
            matches!(
                node.action(),
                DecodedRoomGovernanceAction::OwnershipTransferred(_)
            )
        })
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
        let consumed_invite = match node.action() {
            DecodedRoomGovernanceAction::RoleGranted(action) => state
                .invites
                .get(&action.target_account_id)
                .filter(|event| event.granted)
                .map(|event| event.operation_id),
            _ => None,
        };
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
    action: &DecodedRoomGovernanceAction,
    join_policy: RoomJoinPolicy,
) -> Result<Result<(), RoomGovernanceRejectionReason>, RoomGovernanceReduceError> {
    if state.is_banned(author) {
        return Ok(Err(RoomGovernanceRejectionReason::AuthorBanned));
    }
    let author_is_owner = state.owner.account_id == author;
    let author_is_admin = state.is_admin(author);
    let event = |granted| RoleEvent {
        operation_id,
        granted,
    };
    let action_kind = action.kind();

    match *action {
        DecodedRoomGovernanceAction::RoleGranted(action)
        | DecodedRoomGovernanceAction::RoleRevoked(action) => {
            let target = action.target_account_id;
            let target_is_owner = state.owner.account_id == target;
            let target_is_admin = state.is_admin(target);
            let granted =
                action_kind == hub_core::room_governance::RoomGovernanceActionKind::ROLE_GRANTED;
            if target_is_owner {
                return Ok(Err(RoomGovernanceRejectionReason::CannotTargetOwner));
            }
            if action.role == RoomRole::ADMIN {
                if !author_is_owner {
                    return Ok(Err(RoomGovernanceRejectionReason::OwnerRequired));
                }
                if granted {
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
            if granted {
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
        DecodedRoomGovernanceAction::AccountBanned(action) => {
            let target = action.target_account_id;
            let target_is_owner = state.owner.account_id == target;
            let target_is_admin = state.is_admin(target);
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
            state.bans.entry(target).or_insert(BanRecord {
                operation_id,
                cutoff: action.ban_cutoff,
            });
            state.members.insert(target, event(false));
            state.member_grants.insert(target, event(false));
            state.open_member_joins.insert(target, event(false));
            state.admins.insert(target, event(false));
            state.invites.insert(target, event(false));
        }
        DecodedRoomGovernanceAction::OwnershipTransferred(action) => {
            let target = action.target_account_id;
            let target_is_owner = state.owner.account_id == target;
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
        DecodedRoomGovernanceAction::InviteCreated(action) => {
            let target = action.target_account_id;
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
        DecodedRoomGovernanceAction::InviteRevoked(action) => {
            let target = action.target_account_id;
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            state.invites.insert(target, event(false));
        }
        DecodedRoomGovernanceAction::OpenMemberJoin(action) => {
            let target = action.target_account_id;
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
        DecodedRoomGovernanceAction::JoinLinkCreated(action) => {
            if join_policy != RoomJoinPolicy::APPROVAL_REQUIRED {
                return Ok(Err(RoomGovernanceRejectionReason::ApprovalPolicyRequired));
            }
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            match state.current_link_generation() {
                None if action.generation == 1 && action.prior_link_operation_id.is_none() => {}
                None => return Ok(Err(RoomGovernanceRejectionReason::InvalidLinkGeneration)),
                Some((u64::MAX, _)) => {
                    return Ok(Err(RoomGovernanceRejectionReason::LinkGenerationOverflow));
                }
                Some((generation, current)) => {
                    if action.generation != generation + 1 {
                        return Ok(Err(RoomGovernanceRejectionReason::InvalidLinkGeneration));
                    }
                    let Some(winner) = current.winning_create() else {
                        return Ok(Err(
                            RoomGovernanceRejectionReason::InvalidPriorLinkOperation,
                        ));
                    };
                    if action.prior_link_operation_id != Some(winner.operation_id) {
                        return Ok(Err(
                            RoomGovernanceRejectionReason::InvalidPriorLinkOperation,
                        ));
                    }
                }
            }
            state
                .link_generations
                .entry(action.generation)
                .or_default()
                .creates
                .insert(
                    operation_id,
                    LinkCreateRecord {
                        operation_id,
                        author_account_id: author,
                        action,
                    },
                );
        }
        DecodedRoomGovernanceAction::JoinLinkRevoked(action) => {
            if join_policy != RoomJoinPolicy::APPROVAL_REQUIRED {
                return Ok(Err(RoomGovernanceRejectionReason::ApprovalPolicyRequired));
            }
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            let Some(generation) = state.link_generations.get_mut(&action.generation) else {
                return Ok(Err(RoomGovernanceRejectionReason::InvalidLinkGeneration));
            };
            if generation.is_closed() {
                return Ok(Err(RoomGovernanceRejectionReason::LinkGenerationClosed));
            }
            if !generation
                .creates
                .contains_key(&action.link_create_operation_id)
            {
                return Ok(Err(RoomGovernanceRejectionReason::LinkCreateNotWinning));
            }
            generation.revokes.insert(operation_id, action);
        }
        DecodedRoomGovernanceAction::ApprovalMemberJoin(action) => {
            if join_policy != RoomJoinPolicy::APPROVAL_REQUIRED {
                return Ok(Err(RoomGovernanceRejectionReason::ApprovalPolicyRequired));
            }
            if !author_is_admin {
                return Ok(Err(RoomGovernanceRejectionReason::AdminRequired));
            }
            let target = action.target_account_id;
            if state.is_banned(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetBanned));
            }
            if state.is_member(target) {
                return Ok(Err(RoomGovernanceRejectionReason::TargetAlreadyMember));
            }
            if state.approval_grants.contains_key(&action.request_digest) {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalRequestAlreadyGranted,
                ));
            }
            let Some((generation, current)) = state.current_link_generation() else {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalRequestLinkMismatch,
                ));
            };
            if generation != action.link_generation {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalGrantPrecededByLinkClosure,
                ));
            }
            let Some(winner) = current.winning_create() else {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalRequestLinkMismatch,
                ));
            };
            if winner.operation_id != action.link_create_operation_id {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalRequestLinkMismatch,
                ));
            }
            if current.is_closed() {
                return Ok(Err(
                    RoomGovernanceRejectionReason::ApprovalGrantPrecededByLinkClosure,
                ));
            }
            state
                .approval_grants
                .entry(action.request_digest)
                .or_default()
                .insert(
                    operation_id,
                    ApprovalGrantRecord {
                        operation_id,
                        action,
                    },
                );
            state.members.insert(target, event(true));
            state.invites.insert(target, event(false));
        }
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
    for (generation, incoming) in &right.link_generations {
        let current = left.link_generations.entry(*generation).or_default();
        for (operation_id, create) in &incoming.creates {
            current.creates.entry(*operation_id).or_insert(*create);
        }
        for (operation_id, revoke) in &incoming.revokes {
            current.revokes.entry(*operation_id).or_insert(*revoke);
        }
    }
    for (request_digest, incoming) in &right.approval_grants {
        let current = left.approval_grants.entry(*request_digest).or_default();
        for (operation_id, grant) in incoming {
            current.entry(*operation_id).or_insert(*grant);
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

struct JoinApprovalProjection {
    current_join_link: Option<RoomGovernanceStateJoinLink>,
    accepted_join_link_creates: Vec<AcceptedRoomJoinLinkCreate>,
    join_link_frontier: Vec<RoomOperationId>,
    current_approval_member_joins: Vec<(AccountId, RoomOperationId)>,
    approval_member_join_witnesses: Vec<(AccountId, RoomOperationId)>,
    approval_accounts: BTreeSet<AccountId>,
}

fn project_join_links_and_approval(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    final_state: &InternalState,
    graph: &mut DagGraph,
) -> Result<JoinApprovalProjection, RoomGovernanceReduceError> {
    let accepted = dag
        .admitted()
        .iter()
        .filter(|node| {
            pass.accepted
                .contains(&node.operation().unsigned.operation_id)
        })
        .collect::<Vec<_>>();
    let mut creates = BTreeMap::<u64, Vec<LinkCreateRecord>>::new();
    let mut revokes = BTreeMap::<u64, Vec<RoomOperationId>>::new();
    let mut link_actions = BTreeMap::<u64, Vec<RoomOperationId>>::new();
    let mut grants = Vec::<ApprovalGrantRecord>::new();
    let mut denials = BTreeMap::<AccountId, Vec<RoomOperationId>>::new();
    let mut approval_accounts = BTreeSet::new();

    for node in accepted {
        let operation_id = node.operation().unsigned.operation_id;
        let author_account_id = node.operation().unsigned.id_body.author_account_id;
        match node.action() {
            DecodedRoomGovernanceAction::JoinLinkCreated(action) => {
                creates
                    .entry(action.generation)
                    .or_default()
                    .push(LinkCreateRecord {
                        operation_id,
                        author_account_id,
                        action: *action,
                    });
                link_actions
                    .entry(action.generation)
                    .or_default()
                    .push(operation_id);
            }
            DecodedRoomGovernanceAction::JoinLinkRevoked(action) => {
                revokes
                    .entry(action.generation)
                    .or_default()
                    .push(operation_id);
                link_actions
                    .entry(action.generation)
                    .or_default()
                    .push(operation_id);
            }
            DecodedRoomGovernanceAction::ApprovalMemberJoin(action) => {
                approval_accounts.insert(action.target_account_id);
                grants.push(ApprovalGrantRecord {
                    operation_id,
                    action: *action,
                });
            }
            DecodedRoomGovernanceAction::RoleRevoked(action) if action.role == RoomRole::MEMBER => {
                denials
                    .entry(action.target_account_id)
                    .or_default()
                    .push(operation_id);
            }
            DecodedRoomGovernanceAction::AccountBanned(action) => {
                denials
                    .entry(action.target_account_id)
                    .or_default()
                    .push(operation_id);
            }
            _ => {}
        }
    }
    for records in creates.values_mut() {
        records.sort_unstable_by_key(|record| record.operation_id);
    }
    for operation_ids in revokes.values_mut() {
        operation_ids.sort_unstable();
    }
    for operation_ids in link_actions.values_mut() {
        operation_ids.sort_unstable();
    }

    let max_generation = creates.last_key_value().map(|(generation, _)| *generation);
    let current_join_link = match max_generation {
        Some(generation) if !revokes.contains_key(&generation) => {
            let winner = creates[&generation][0];
            Some(RoomGovernanceStateJoinLink {
                link_id: derive_room_join_link_id(winner.operation_id)
                    .map_err(|_| RoomGovernanceReduceError::InvalidLinkProjection)?,
                generation,
                secret_commitment: winner.action.secret_commitment,
                create_operation_id: winner.operation_id,
                creator_account_id: winner.author_account_id,
                issued_at_ms: winner.action.issued_at_ms,
                expires_at_ms: winner.action.expires_at_ms,
            })
        }
        _ => None,
    };

    let mut accepted_join_link_creates = Vec::new();
    for (generation, records) in &creates {
        let winner_id = records[0].operation_id;
        for record in records {
            let state = if record.operation_id != winner_id {
                AcceptedRoomJoinLinkCreateState::Tombstoned
            } else if revokes.contains_key(generation) {
                AcceptedRoomJoinLinkCreateState::Revoked
            } else if Some(*generation) != max_generation {
                AcceptedRoomJoinLinkCreateState::Superseded
            } else {
                AcceptedRoomJoinLinkCreateState::Active
            };
            accepted_join_link_creates.push(AcceptedRoomJoinLinkCreate {
                generation: *generation,
                operation_id: record.operation_id,
                state,
            });
        }
    }
    accepted_join_link_creates.sort_unstable_by_key(|record| record.operation_id);

    let mut join_link_frontier = Vec::new();
    if let Some(generation) = max_generation {
        for candidate in link_actions.get(&generation).into_iter().flatten() {
            let mut covered = false;
            for other in link_actions.get(&generation).into_iter().flatten() {
                if candidate != other && graph.is_ancestor(*candidate, *other)? {
                    covered = true;
                    break;
                }
            }
            if !covered {
                join_link_frontier.push(*candidate);
            }
        }
    }
    join_link_frontier.sort_unstable();

    let mut effective = BTreeMap::<AccountId, Vec<RoomOperationId>>::new();
    for grant in grants {
        let action = grant.action;
        let winning_create = creates
            .get(&action.link_generation)
            .and_then(|records| records.first())
            .map(|record| record.operation_id);
        if winning_create != Some(action.link_create_operation_id)
            || !graph.is_ancestor(action.link_create_operation_id, grant.operation_id)?
            || final_state.is_banned(action.target_account_id)
        {
            continue;
        }
        let mut invalidated = false;
        for closure in revokes
            .get(&action.link_generation)
            .into_iter()
            .flatten()
            .copied()
            .chain(
                creates
                    .iter()
                    .filter(|(generation, _)| **generation > action.link_generation)
                    .flat_map(|(_, records)| records.iter().map(|record| record.operation_id)),
            )
        {
            if !graph.is_ancestor(grant.operation_id, closure)? {
                invalidated = true;
                break;
            }
        }
        if invalidated {
            continue;
        }
        for denial in denials.get(&action.target_account_id).into_iter().flatten() {
            if !graph.is_ancestor(*denial, grant.operation_id)? {
                invalidated = true;
                break;
            }
        }
        if !invalidated {
            effective
                .entry(action.target_account_id)
                .or_default()
                .push(grant.operation_id);
        }
    }
    let mut current_approval_member_joins = Vec::new();
    let mut approval_member_join_witnesses = Vec::new();
    for (account_id, mut operation_ids) in effective {
        operation_ids.sort_unstable();
        operation_ids.dedup();
        if let Some(canonical) = operation_ids.first() {
            current_approval_member_joins.push((account_id, *canonical));
        }
        approval_member_join_witnesses.extend(
            operation_ids
                .into_iter()
                .map(|operation_id| (account_id, operation_id)),
        );
    }
    current_approval_member_joins.sort_unstable();
    approval_member_join_witnesses.sort_unstable();

    Ok(JoinApprovalProjection {
        current_join_link,
        accepted_join_link_creates,
        join_link_frontier,
        current_approval_member_joins,
        approval_member_join_witnesses,
        approval_accounts,
    })
}

fn add_approval_dependent_transfer_rejections(
    dag: &RoomGovernanceDagReduction,
    pass: &PassResult,
    projection: &JoinApprovalProjection,
    forced: &mut BTreeMap<RoomOperationId, RoomGovernanceRejectionReason>,
    graph: &mut DagGraph,
) -> Result<bool, RoomGovernanceReduceError> {
    let genesis = InternalState::genesis(dag.creator_account_id());
    let mut changed = false;
    for node in dag.admitted().iter().filter(|node| {
        pass.accepted
            .contains(&node.operation().unsigned.operation_id)
            && matches!(
                node.action(),
                DecodedRoomGovernanceAction::OwnershipTransferred(_)
            )
    }) {
        let DecodedRoomGovernanceAction::OwnershipTransferred(action) = node.action() else {
            unreachable!("filtered ownership transfer");
        };
        let operation_id = node.operation().unsigned.operation_id;
        let target = action.target_account_id;
        let parent_state = merge_parent_states(
            node.causal_governance_parents(),
            &pass.states,
            &genesis,
            graph,
        )?;
        let has_independent_membership = parent_state.owner.account_id == target
            || parent_state
                .admins
                .get(&target)
                .is_some_and(|event| event.granted)
            || parent_state
                .member_grants
                .get(&target)
                .is_some_and(|event| event.granted)
            || parent_state
                .open_member_joins
                .get(&target)
                .is_some_and(|event| event.granted);
        let has_approval_membership = parent_state.approval_grants.values().any(|grants| {
            grants
                .values()
                .any(|grant| grant.action.target_account_id == target)
        });
        let has_effective_approval = projection
            .current_approval_member_joins
            .binary_search_by_key(&target, |(account_id, _)| *account_id)
            .is_ok();
        if parent_state.is_member(target)
            && has_approval_membership
            && !has_independent_membership
            && !has_effective_approval
            && forced
                .insert(
                    operation_id,
                    RoomGovernanceRejectionReason::ConcurrentTargetDenial,
                )
                .is_none()
        {
            changed = true;
        }
    }
    Ok(changed)
}

fn finish_reduction(
    dag: &RoomGovernanceDagReduction,
    pass: PassResult,
    graph: &mut DagGraph,
) -> Result<RoomGovernanceReduction, RoomGovernanceReduceError> {
    let genesis = InternalState::genesis(dag.creator_account_id());
    let final_state = merge_parent_states(dag.heads(), &pass.states, &genesis, graph)?;
    let projection = project_join_links_and_approval(dag, &pass, &final_state, graph)?;
    let mut state = public_state(&final_state);
    state.current_join_link = projection.current_join_link;
    let mut projected_members = state.members.iter().copied().collect::<BTreeSet<_>>();
    for account_id in &projection.approval_accounts {
        let has_non_approval_membership = state.owner_account_id == *account_id
            || state.admins.binary_search(account_id).is_ok()
            || final_state
                .member_grants
                .get(account_id)
                .is_some_and(|event| event.granted)
            || final_state
                .open_member_joins
                .get(account_id)
                .is_some_and(|event| event.granted);
        let has_effective_approval = projection
            .current_approval_member_joins
            .binary_search_by_key(account_id, |(candidate, _)| *candidate)
            .is_ok();
        if has_non_approval_membership || has_effective_approval {
            projected_members.insert(*account_id);
        } else {
            projected_members.remove(account_id);
        }
    }
    state.members = projected_members.into_iter().collect();
    state.invites = final_state
        .invites
        .iter()
        .filter(|(account_id, event)| {
            event.granted && state.members.binary_search(account_id).is_err()
        })
        .map(|(target_account_id, event)| RoomGovernanceStateInvite {
            target_account_id: *target_account_id,
            operation_id: event.operation_id,
        })
        .collect();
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
            matches!(
                node.action(),
                DecodedRoomGovernanceAction::OpenMemberJoin(action)
                    if action.target_account_id == *account_id
            ) && pass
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
            matches!(node.action(), DecodedRoomGovernanceAction::InviteCreated(_))
                && pass
                    .accepted
                    .contains(&node.operation().unsigned.operation_id)
        })
        .map(|node| {
            let operation_id = node.operation().unsigned.operation_id;
            let DecodedRoomGovernanceAction::InviteCreated(action) = node.action() else {
                unreachable!("filtered invite action");
            };
            let target_account_id = action.target_account_id;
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
    let mut current_admin_authority_witnesses = Vec::new();
    for account_id in &state.admins {
        let witness = if *account_id == dag.creator_account_id() {
            Some(RoomAdminAuthorityWitness::genesis_owner())
        } else {
            final_state
                .admins
                .get(account_id)
                .filter(|event| event.granted)
                .and_then(|event| {
                    dag.admitted().iter().find_map(|node| {
                        if node.operation().unsigned.operation_id != event.operation_id
                            || !pass.accepted.contains(&event.operation_id)
                        {
                            return None;
                        }
                        match node.action() {
                            DecodedRoomGovernanceAction::RoleGranted(action)
                                if action.target_account_id == *account_id
                                    && action.role == RoomRole::ADMIN =>
                            {
                                Some(RoomAdminAuthorityWitness::admin_role_grant(
                                    event.operation_id,
                                ))
                            }
                            DecodedRoomGovernanceAction::OwnershipTransferred(action)
                                if action.target_account_id == *account_id
                                    || node.operation().unsigned.id_body.author_account_id
                                        == *account_id =>
                            {
                                Some(RoomAdminAuthorityWitness::ownership_transfer(
                                    event.operation_id,
                                ))
                            }
                            _ => None,
                        }
                    })
                })
        };
        if let Some(witness) = witness {
            current_admin_authority_witnesses.push((*account_id, witness));
        }
    }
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
        governance_heads: dag.heads().to_vec(),
        current_member_grants,
        current_member_denials,
        current_open_member_joins,
        current_open_member_join_witnesses,
        current_approval_member_joins: projection.current_approval_member_joins,
        approval_member_join_witnesses: projection.approval_member_join_witnesses,
        accepted_invites,
        accepted_join_link_creates: projection.accepted_join_link_creates,
        current_admin_authority_witnesses,
        join_link_frontier: projection.join_link_frontier,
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
        current_join_link: None,
    }
}
