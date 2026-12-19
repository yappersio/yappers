//! Tests of the subject-model governance evaluator (ADR 0055 plan slice
//! S46k), against today's fold as the oracle. They live beside the fold's own
//! unit tests (`scoped_space_tests.rs`), whose random history builders they
//! reuse.
//!
//! [`derive`] states, for every governance record of a history, the header an
//! honest author would sign: the subjects its kind writes and reads, each
//! superseding the heads in its own causal past with the exact join of their
//! clocks, and its named authority -- its incarnation and the grants, role
//! versions and access grants it had seen. Every record the subject model
//! judges differently from the fold on purpose is marked with its
//! [`Difference`], and so is everything resting on one; the oracle test
//! compares all the others.
//!
//! Design tests: 1 (`subject_model_order_independence`), 2
//! (`subject_model_matches_fold`), 5
//! (`profile_equals_per_op_judgment_over_the_subject_model`), 12 (the
//! header, clock, frontier and store bound tests), 16
//! (`subject_model_fixed_point`) and 23 (`derived_frontier_is_deterministic`),
//! then the regressions of the r4 check (B1, B2, B3, M1, M2, M5, m1), and
//! last ownership transfers (plan slice S38) and invites whose issuer lost
//! the right to invite (plan slice S39).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    audience_key::{
        AudienceChannelBinding, AudienceRootContext, AudienceRootEpochIdBody,
        audience_policy_stamp, derive_audience_root_epoch_id, space_audience_id,
    },
    bounded::{BoundedString, BoundedVec},
    channel_key_epoch::{ChannelKeyEpochIdBody, derive_channel_key_epoch_id},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChainRef, CiphertextBlobHash, ManifestId, RoomChannelId, RoomId, RoomOperationId,
    },
    room::RoomName,
    room_category::derive_room_category_id,
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        AppMode, ChannelKeyBundleCommitment, ChannelKeyEpochAnnouncementAction,
        ChannelKeyEpochExtensions, ChannelKeyEpochReasonKind,
        DecodedRoomScopedControlAction as Action, RoomAdminAppointedAction, RoomAdminRemovedAction,
        RoomChannelAccessGrantedAction, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomChannelAccessRevokedAction, RoomChannelAppSetAction, RoomChannelArchivedAction,
        RoomChannelCreatedAction, RoomChannelCreatedKind, RoomChannelSlowModeSetAction,
        RoomChannelType, RoomChannelUpdatedAction, RoomContentPrunedAction, RoomIconId,
        RoomMemberPurgedAction, RoomNewMemberWaitSetAction, RoomOwnershipAcceptedAction,
        RoomOwnershipOfferClosedAction, RoomOwnershipOfferedAction, RoomRoleAssignedAction,
        RoomRoleColor, RoomRoleDefinedAction, RoomRoleDeletedAction, RoomRoleUnassignedAction,
        RoomRoleUpdatedAction, RoomScopedControlAction, RoomScopedDenialAction,
        RoomScopedDenialKind, RoomScopedGenesisIdBody, RoomSpaceArchivedAction,
        RoomSpaceCreatedAction, RoomSpaceCreatedKind, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, RoomTargetInviteCancellationAction,
        decode_room_scoped_control_action, default_room_target_invite_expiry,
        derive_room_scoped_room_id, derive_space_key_line_id,
    },
    room_scoped_governance::{
        GovernanceHeader, RoomScopedChainRefIdBody, SpaceField, SubjectKey, SubjectRead,
        SubjectWrite, decode_governance_record_body, derive_room_scoped_chain_ref,
    },
    room_scoped_operation::{
        RoomScopedAnchor, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::WireVersion,
};

use hub_crypto::DeviceKeyBundle;

use super::super::{ScopedSpaceState, reduce_scoped_space};
use super::{
    Author, DENIAL_SEEDS, DEVICE_SEEDS, Draft, Entropy, HistoryBuilder, MEMBER, MIXED_SEEDS, OWNER,
    OWNERSHIP_SEEDS, ROLE_SEEDS, SplitMix64, THIRD, assert_profile_equals_per_op_judgment, cast,
    governance_payload, property_nonce, random_mixed_history,
};
use crate::{
    FUTURE_DATED_MS, Frontier, GovernanceEvaluator, GovernanceInput, GovernanceRefusal,
    GovernanceRejectReason, GovernanceVerdict, GovernanceView, GovernanceWait, REMOVED_CHAIN_BOUND,
    ScopedRejectReason, ScopedSpaceChannel, ScopedSpaceRole,
    governance::{action_references, implied_subject_keys, limited_link},
};

/// The clock every evaluation here judges future dates against: far past
/// every history's own times.
const NOW_MS: u64 = 1_000_000;

/// How a record stands, as the fold and the subject model both tell it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Effective,
    NoEffect,
    NotAdmitted,
}

fn fold_class(state: &ScopedSpaceState, operation_id: RoomOperationId) -> Class {
    if state.is_effective(operation_id) {
        Class::Effective
    } else if state.is_admitted(operation_id) {
        Class::NoEffect
    } else {
        Class::NotAdmitted
    }
}

fn model_class(verdict: Option<&GovernanceVerdict>) -> Class {
    match verdict {
        Some(GovernanceVerdict::Effective) => Class::Effective,
        Some(GovernanceVerdict::NoEffect(_)) => Class::NoEffect,
        _ => Class::NotAdmitted,
    }
}

/// Why the comparison with the fold leaves a record out: each an
/// intentional difference of the subject model (see the `governance` module
/// documentation), or a record resting on one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Difference {
    /// A source the fold counts is one the record could not name: a grant,
    /// role version or access grant outside its causal past (or, across
    /// scopes, signed after it), a role update concurrent with it that adds
    /// bits, or no incarnation it had seen (difference 1).
    Unnamed,
    /// Its chain forked, or it shares a subject with a record of a forked
    /// chain in its causal past: the fold reads that chain by ancestry or by
    /// sequence, a clock by sequence (erratum E1).
    Fork,
    /// The fold refuses it for another record's standing -- an invite
    /// accepted or cancelled already, a live duplicate grant or pin, a
    /// deleted role, a category archived already, another channel's epoch, a
    /// loss that takes nothing from its subject, a device loss record still
    /// owed by the device's account -- which the subject model stores
    /// without effect, so no verdict depends on arrival order.
    Refused,
    /// It is a loss in a cycle of cuts, which ranking settles (difference 3).
    Ranked,
    /// An invite, category archive or initial epoch race canonical order
    /// settles (differences 4 and 5).
    Race,
    /// Its author, or an account whose incarnation it names, joined more
    /// than once: the fold reads every incarnation, or only the latest, where
    /// a record names one.
    Rejoined,
    /// Its header would not fit, or its subjects do not derive.
    Header,
    /// It rests on a record that differs.
    Tainted,
    /// The fold's enforcement ended without settling (difference 3: mutual
    /// losses are ranked here, settled by passes there), and it is, names or
    /// shares a subject with a revocation the fold enforced ahead of its
    /// admission but did not admit with effect: the fold judged it against a
    /// revocation its own result rejects.
    Unsettled,
}

/// A history's governance records with the headers an honest author signs
/// (see the module documentation).
struct Derivation {
    inputs: Vec<GovernanceInput>,
    /// Each governance record's causal past in its own scope.
    pasts: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    differences: BTreeMap<RoomOperationId, Difference>,
}

/// A history's governance records, decoded, in signing order.
struct Records<'h> {
    list: Vec<(&'h SignedRoomScopedOperation, Action)>,
    position: BTreeMap<RoomOperationId, usize>,
}

impl<'h> Records<'h> {
    fn of(history: &'h [SignedRoomScopedOperation]) -> Self {
        let list: Vec<(&SignedRoomScopedOperation, Action)> = history
            .iter()
            .filter(|operation| {
                operation.unsigned.id_body.operation_kind == RoomOperationKind::GOVERNANCE
            })
            .filter_map(|operation| {
                Some((
                    operation,
                    decode_room_scoped_control_action(operation).ok()?,
                ))
            })
            .collect();
        let position = list
            .iter()
            .enumerate()
            .map(|(position, (operation, _))| (operation.unsigned.operation_id, position))
            .collect();
        Self { list, position }
    }

    fn action(&self, operation_id: RoomOperationId) -> Option<&Action> {
        let position = *self.position.get(&operation_id)?;
        Some(&self.list[position].1)
    }

    fn operation(&self, operation_id: RoomOperationId) -> Option<&'h SignedRoomScopedOperation> {
        let position = *self.position.get(&operation_id)?;
        Some(self.list[position].0)
    }

    /// Every acceptance by which `account` joined, in signing order.
    fn acceptances_of(&self, account: AccountId) -> Vec<RoomOperationId> {
        self.list
            .iter()
            .filter(|(operation, action)| {
                operation.unsigned.id_body.author_account_id == account
                    && matches!(
                        action,
                        Action::TargetInviteAccepted(acceptance)
                            if acceptance.target_account_id == account
                    )
            })
            .map(|(operation, _)| operation.unsigned.operation_id)
            .collect()
    }
}

/// The chain reference of an operation's device chain in its scope.
fn chain_ref_of(operation: &SignedRoomScopedOperation) -> ChainRef {
    let body = &operation.unsigned.id_body;
    derive_room_scoped_chain_ref(&RoomScopedChainRefIdBody {
        version: WireVersion::new(),
        scope: body.scope,
        account_id: body.author_account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
    })
    .unwrap()
}

fn parents_of(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut parents = body.causal_parents.as_slice().to_vec();
    parents.extend(body.previous_operation_id);
    parents
}

/// Of `candidates`, one scope's records, those no other one follows.
fn maximal(
    candidates: &[RoomOperationId],
    pasts: &BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
) -> Vec<RoomOperationId> {
    let mut maximal: Vec<RoomOperationId> = candidates
        .iter()
        .copied()
        .filter(|candidate| {
            !candidates.iter().any(|other| {
                other != candidate
                    && pasts
                        .get(other)
                        .is_some_and(|past| past.contains(candidate))
            })
        })
        .collect();
    maximal.sort_unstable();
    maximal
}

/// A role write's mask.
fn role_mask(action: &Action) -> Option<RoomPermissions> {
    match action {
        Action::RoleDefined(definition) => Some(definition.permissions),
        Action::RoleUpdated(update) => Some(update.permissions),
        _ => None,
    }
}

/// Whether `write`, a write of `role`, is one of its writes.
fn writes_role(write: RoomOperationId, action: &Action, role: RoomOperationId) -> bool {
    match action {
        Action::RoleDefined(_) => write == role,
        Action::RoleUpdated(update) => update.role_id == role,
        _ => false,
    }
}

/// The accounts a loss takes something from, as far as a history's records
/// tell: what taints their records when the loss differs. An ownership
/// acceptance takes the ownership of its offer's author and gives it to the
/// heir (ADR 0063), whose records it changes either way.
fn loss_subjects(
    records: &Records<'_>,
    operation: &SignedRoomScopedOperation,
    action: &Action,
) -> BTreeSet<AccountId> {
    let holders = |role: RoomOperationId| -> BTreeSet<AccountId> {
        records
            .list
            .iter()
            .filter_map(|(_, action)| match action {
                Action::RoleAssigned(assignment) if assignment.role_id == role => {
                    Some(assignment.subject_account_id)
                }
                _ => None,
            })
            .collect()
    };
    let grant_account = |grant: RoomOperationId| match records.action(grant) {
        Some(Action::RoleAssigned(assignment)) => Some(assignment.subject_account_id),
        Some(Action::AdminAppointed(appointment)) => Some(appointment.subject_account_id),
        _ => None,
    };
    match action {
        Action::Denial(denial) => BTreeSet::from([denial.subject_account_id]),
        Action::OwnershipAccepted(acceptance) => records
            .operation(acceptance.offer_operation_id)
            .map(|offer| offer.unsigned.id_body.author_account_id)
            .into_iter()
            .chain([operation.unsigned.id_body.author_account_id])
            .collect(),
        Action::RoleUnassigned(unassignment) => grant_account(unassignment.assignment_operation_id)
            .into_iter()
            .collect(),
        Action::AdminRemoved(removal) => grant_account(removal.appointment_operation_id)
            .into_iter()
            .collect(),
        Action::RoleDeleted(deletion) => holders(deletion.role_id),
        Action::RoleUpdated(update) => holders(update.role_id),
        Action::ChannelAccessRevoked(revocation) => {
            match records.action(revocation.grant_operation_id) {
                Some(Action::ChannelAccessGranted(grant)) => match grant.grantee {
                    RoomChannelAccessGrantee::Member { account_id, .. } => {
                        BTreeSet::from([account_id])
                    }
                    RoomChannelAccessGrantee::Role { role_id } => holders(role_id),
                    RoomChannelAccessGrantee::Everyone => [OWNER, MEMBER, THIRD].into(),
                },
                _ => BTreeSet::new(),
            }
        }
        _ => BTreeSet::new(),
    }
}

/// Every operation id a record names: parents, header and action.
fn named_by(input: &GovernanceInput, action: &Action) -> Vec<RoomOperationId> {
    let header = &input.header;
    let mut named = parents_of(&input.operation);
    for write in header.writes.as_slice() {
        named.extend(write.supersedes.as_slice());
    }
    for read in header.reads.as_slice() {
        named.extend(read.seen.as_slice());
    }
    named.extend(header.authority.as_slice());
    named.extend(action_references(action));
    named
}

/// The headers `history`'s governance records state (see the module
/// documentation), and every [`Difference`] the fold `state` of it shows.
fn derive(history: &[SignedRoomScopedOperation], state: &ScopedSpaceState) -> Derivation {
    let records = Records::of(history);
    let (genesis, founder) = records
        .list
        .iter()
        .find_map(|(operation, action)| match action {
            Action::SpaceCreated(created) => Some((
                operation.unsigned.operation_id,
                created.genesis.creator_account_id,
            )),
            _ => None,
        })
        .expect("every history has a genesis");
    // A record's causal past includes the records it names, and a Space
    // record naming no incarnation it had seen names the genesis: the
    // genesis is in the past of every other Space record.
    let mut pasts: BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>> = BTreeMap::new();
    for (operation, _) in &records.list {
        let scope = operation.unsigned.id_body.scope;
        let mut past = BTreeSet::new();
        let space = scope.kind == RoomScopeKind::SPACE_GOVERNANCE;
        if space && operation.unsigned.operation_id != genesis {
            past.insert(genesis);
        }
        for parent in parents_of(operation) {
            let same_scope = records
                .operation(parent)
                .is_some_and(|parent| parent.unsigned.id_body.scope == scope);
            if let Some(parent_past) = pasts.get(&parent).filter(|_| same_scope) {
                past.insert(parent);
                past.extend(parent_past.iter().copied());
            }
        }
        pasts.insert(operation.unsigned.operation_id, past);
    }
    let mut differences: BTreeMap<RoomOperationId, Difference> = BTreeMap::new();
    let mut written_keys: BTreeMap<RoomOperationId, Vec<SubjectKey>> = BTreeMap::new();
    // Each ownership offer to the ownership record it names first (ADR 0063).
    let mut froms: BTreeMap<RoomOperationId, RoomOperationId> = BTreeMap::new();
    let mut inputs = Vec::new();
    for (position, (operation, action)) in records.list.iter().enumerate() {
        let operation_id = operation.unsigned.operation_id;
        let body = &operation.unsigned.id_body;
        let past = &pasts[&operation_id];
        let (authority, unnamed) = authority_of(
            &records,
            &pasts,
            state,
            position,
            (genesis, founder),
            &froms,
        );
        if unnamed {
            differences.insert(operation_id, Difference::Unnamed);
        }
        if matches!(action, Action::OwnershipOffered(_)) {
            froms.insert(operation_id, authority[0]);
        }
        let incarnations = |account: AccountId| {
            records
                .acceptances_of(account)
                .into_iter()
                .filter(|acceptance| state.is_effective(*acceptance))
                .count()
        };
        // The fold takes only an account's latest incarnation, or one a
        // denial ended, as a grant's; a record names any of them.
        let names_rejoined = action_references(action).into_iter().any(|named| {
            matches!(
                records.action(named),
                Some(Action::TargetInviteAccepted(acceptance))
                    if incarnations(acceptance.target_account_id) > 1
            )
        });
        if incarnations(body.author_account_id) > 1 || names_rejoined {
            differences.insert(operation_id, Difference::Rejoined);
        }
        let keys = implied_subject_keys(operation, action, |named| records.action(named));
        let Some(keys) = keys else {
            differences.insert(operation_id, Difference::Header);
            continue;
        };
        let heads = |subject: &SubjectKey| -> Vec<RoomOperationId> {
            let candidates: Vec<RoomOperationId> = past
                .iter()
                .copied()
                .filter(|earlier| {
                    written_keys
                        .get(earlier)
                        .is_some_and(|keys| keys.contains(subject))
                })
                .collect();
            maximal(&candidates, &pasts)
        };
        let mut overflow = false;
        let mut writes = Vec::new();
        for key in &keys {
            let mut supersedes = heads(key);
            overflow |= supersedes.len() > 8;
            supersedes.truncate(8);
            writes.push(SubjectWrite {
                subject: *key,
                supersedes: BoundedVec::new(supersedes).unwrap(),
            });
        }
        let mut reads = Vec::new();
        for key in reads_of(&records, &pasts, operation, action, &authority, genesis) {
            let mut seen = heads(&key);
            overflow |= seen.len() > 8;
            seen.truncate(8);
            reads.push(SubjectRead {
                subject: key,
                seen: BoundedVec::new(seen).unwrap(),
            });
        }
        if overflow {
            differences.insert(operation_id, Difference::Header);
        }
        written_keys.insert(operation_id, keys);
        inputs.push(GovernanceInput {
            operation: Arc::new((*operation).clone()),
            header: GovernanceHeader {
                writes: BoundedVec::new(writes).unwrap(),
                reads: BoundedVec::new(reads).unwrap(),
                authority: BoundedVec::new(authority).unwrap(),
                ext: Default::default(),
            },
        });
    }
    let keys: BTreeMap<RoomOperationId, Vec<SubjectKey>> = inputs
        .iter()
        .map(|input| {
            let header = &input.header;
            let mut keys: Vec<SubjectKey> = header
                .writes
                .as_slice()
                .iter()
                .map(|write| write.subject)
                .collect();
            keys.extend(header.reads.as_slice().iter().map(|read| read.subject));
            (input.operation.unsigned.operation_id, keys)
        })
        .collect();
    mark_differences(&records, &pasts, &keys, &froms, state, &mut differences);
    Derivation {
        inputs,
        pasts,
        differences,
    }
}

/// The subjects a record's kind reads (see `governance::subject`).
fn reads_of(
    records: &Records<'_>,
    pasts: &BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    operation: &SignedRoomScopedOperation,
    action: &Action,
    authority: &[RoomOperationId],
    genesis: RoomOperationId,
) -> Vec<SubjectKey> {
    let past = &pasts[&operation.unsigned.operation_id];
    match action {
        Action::TargetInviteCreated(invite) => {
            let mut reads = vec![SubjectKey::Member(invite.target_account_id)];
            // 6e E1: an invite through an unlimited link reads its subject.
            if let Some(link) = invite.ext.link
                && !records.action(link).is_some_and(limited_link)
            {
                reads.push(SubjectKey::JoinLink(link));
            }
            reads
        }
        Action::Denial(denial) => {
            let membership = denial.grant_operation_id.or_else(|| {
                records
                    .acceptances_of(denial.subject_account_id)
                    .into_iter()
                    .rev()
                    .find(|acceptance| past.contains(acceptance))
            });
            membership.map(SubjectKey::Admin).into_iter().collect()
        }
        Action::MemberPurged(purge) => records
            .acceptances_of(purge.subject_account_id)
            .into_iter()
            .rev()
            .find(|acceptance| past.contains(acceptance))
            .map(SubjectKey::Admin)
            .into_iter()
            .collect(),
        Action::RoleUpdated(update) => authority
            .first()
            .filter(|first| **first != genesis)
            .map(|membership| SubjectKey::Assign {
                membership_operation_id: *membership,
                role_id: update.role_id,
            })
            .into_iter()
            .collect(),
        Action::ChannelPermissionOverrideSet(action) => match action.target {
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
            match records.action(unassignment.assignment_operation_id) {
                Some(Action::RoleAssigned(assignment)) => {
                    vec![SubjectKey::Admin(
                        assignment.subject_membership_operation_id,
                    )]
                }
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    }
}

/// The authority the record at `position` names, and whether a source the
/// fold would count is one it cannot name (difference 1): the ownership its
/// author holds, or held, under its incarnation in the record's view (plan
/// slice S38, see [`ownership_in_view`]) or else that incarnation, then the
/// grants, role versions and access grants of it the record had seen -- in
/// its own scope by causal past, across scopes by signing order.
fn authority_of(
    records: &Records<'_>,
    pasts: &BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    state: &ScopedSpaceState,
    position: usize,
    (genesis, founder): (RoomOperationId, AccountId),
    froms: &BTreeMap<RoomOperationId, RoomOperationId>,
) -> (Vec<RoomOperationId>, bool) {
    let (operation, action) = &records.list[position];
    let operation_id = operation.unsigned.operation_id;
    let body = &operation.unsigned.id_body;
    let author = body.author_account_id;
    // An acceptance proves its right through its invite, and a close of an
    // ownership offer (ADR 0063) needs no standing at all.
    let needs_no_standing = matches!(
        action,
        Action::TargetInviteAccepted(_) | Action::OwnershipOfferClosed(_)
    );
    if needs_no_standing {
        return (vec![genesis], false);
    }
    // An ownership acceptance names the incarnation its offer names, then
    // the offer (ADR 0063).
    if let Action::OwnershipAccepted(acceptance) = action
        && let Some(Action::OwnershipOffered(offer)) = records.action(acceptance.offer_operation_id)
    {
        return (
            vec![
                offer.new_owner_membership_operation_id,
                acceptance.offer_operation_id,
            ],
            false,
        );
    }
    let past = &pasts[&operation_id];
    let channel = body.scope.kind == RoomScopeKind::CHANNEL_AUTHORITY;
    let before = |other: RoomOperationId| records.position.get(&other) < Some(&position);
    let visible = |other: RoomOperationId| {
        let same_scope = records
            .operation(other)
            .is_some_and(|other| other.unsigned.id_body.scope == body.scope);
        if same_scope {
            past.contains(&other)
        } else {
            before(other)
        }
    };
    // The latest incarnation the fold admits, with effect if one has any.
    let acceptances: Vec<RoomOperationId> = records
        .acceptances_of(author)
        .into_iter()
        .filter(|acceptance| state.is_admitted(*acceptance))
        .collect();
    let mut earlier = acceptances
        .iter()
        .copied()
        .filter(|acceptance| before(*acceptance));
    let latest = earlier
        .clone()
        .filter(|acceptance| state.is_effective(*acceptance))
        .next_back()
        .or_else(|| earlier.next_back());
    let incarnation = match latest.filter(|acceptance| visible(*acceptance)) {
        Some(acceptance) => acceptance,
        None if author == founder => genesis,
        None => return (vec![genesis], !acceptances.is_empty()),
    };
    let ownership = ownership_in_view(
        records,
        state,
        froms,
        &visible,
        (genesis, founder),
        (author, incarnation),
    );
    // In a channel the fold reads the owner its last pass enforced, which
    // the record names only if it sees the transfer that made it owner.
    let latest = ownership_in_view(
        records,
        state,
        froms,
        &|_| true,
        (genesis, founder),
        (author, incarnation),
    );
    let mut unnamed = channel && state.owner_account_id() == Some(author) && ownership != latest;
    let first = ownership.unwrap_or(incarnation);
    let mut authority = vec![first];
    let mut roles = Vec::new();
    for (grant, action) in &records.list {
        let grant_id = grant.unsigned.operation_id;
        let (ours, role) = match action {
            Action::RoleAssigned(assignment) => (
                assignment.subject_account_id == author
                    && assignment.subject_membership_operation_id == incarnation,
                Some(assignment.role_id),
            ),
            Action::AdminAppointed(appointment) => (
                appointment.subject_account_id == author
                    && appointment.subject_membership_operation_id == incarnation,
                None,
            ),
            _ => (false, None),
        };
        if !ours {
            continue;
        }
        if visible(grant_id) {
            authority.push(grant_id);
            roles.extend(role);
        } else if state.is_effective(grant_id) {
            unnamed = true;
        }
    }
    let seen_everyone: Vec<_> = records
        .list
        .iter()
        .filter(|(record, action)| {
            matches!(action, Action::SpaceEveryonePermissionsSet(_))
                && visible(record.unsigned.operation_id)
        })
        .map(|(record, _)| record.unsigned.operation_id)
        .collect();
    authority.extend(maximal(&seen_everyone, pasts));
    if channel {
        let targets = std::iter::once(
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Everyone,
        )
        .chain(roles.iter().copied().map(|role_id| {
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role { role_id }
        }));
        for target in targets {
            let seen: Vec<_> = records.list.iter().filter(|(record, action)|
                record.unsigned.id_body.scope == body.scope && visible(record.unsigned.operation_id)
                    && matches!(action, Action::ChannelPermissionOverrideSet(override_) if override_.target == target))
                .map(|(record, _)| record.unsigned.operation_id).collect();
            authority.extend(maximal(&seen, pasts));
        }
    }
    for role in roles.clone() {
        let role_writes: Vec<RoomOperationId> = records
            .list
            .iter()
            .filter(|(write, action)| writes_role(write.unsigned.operation_id, action, role))
            .map(|(write, _)| write.unsigned.operation_id)
            .collect();
        let seen: Vec<RoomOperationId> = role_writes
            .iter()
            .copied()
            .filter(|write| visible(*write))
            .collect();
        authority.extend(maximal(&seen, pasts));
        for write in role_writes {
            let Some(Action::RoleUpdated(update)) = records.action(write) else {
                continue;
            };
            if channel {
                unnamed = true;
                continue;
            }
            let concurrent = !past.contains(&write)
                && !pasts
                    .get(&write)
                    .is_some_and(|later| later.contains(&operation_id));
            let heads = maximal(
                &pasts[&write]
                    .iter()
                    .copied()
                    .filter(|earlier| {
                        records
                            .action(*earlier)
                            .is_some_and(|action| writes_role(*earlier, action, role))
                    })
                    .collect::<Vec<_>>(),
                pasts,
            );
            let had = heads
                .iter()
                .filter_map(|head| records.action(*head).and_then(role_mask))
                .reduce(RoomPermissions::intersection)
                .unwrap_or(RoomPermissions::NONE);
            if concurrent && !had.contains(update.permissions) {
                unnamed = true;
            }
        }
    }
    if channel {
        for (grant, action) in &records.list {
            let Action::ChannelAccessGranted(granted) = action else {
                continue;
            };
            let grant_id = grant.unsigned.operation_id;
            if grant.unsigned.id_body.scope != body.scope {
                continue;
            }
            let reaches = match granted.grantee {
                RoomChannelAccessGrantee::Member {
                    account_id,
                    membership_operation_id,
                } => account_id == author && membership_operation_id == incarnation,
                RoomChannelAccessGrantee::Role { role_id } => roles.contains(&role_id),
                RoomChannelAccessGrantee::Everyone => true,
            };
            if !reaches {
                continue;
            }
            if past.contains(&grant_id) {
                authority.push(grant_id);
            } else if state.is_effective(grant_id) {
                unnamed = true;
            }
        }
    }
    if authority.len() > 8 {
        authority.truncate(8);
        unnamed = true;
    }
    (authority, unnamed)
}

/// The latest link of the chain of ownership a record sees through
/// `visible` that makes `author` owner under `incarnation` (plan slice S38):
/// the genesis for the founder under it, then each transfer handing over
/// the link before, the one the fold admitted with effect. `None` when no
/// link it sees ever made the author owner under that incarnation.
fn ownership_in_view(
    records: &Records<'_>,
    state: &ScopedSpaceState,
    froms: &BTreeMap<RoomOperationId, RoomOperationId>,
    visible: &dyn Fn(RoomOperationId) -> bool,
    (genesis, founder): (RoomOperationId, AccountId),
    (author, incarnation): (AccountId, RoomOperationId),
) -> Option<RoomOperationId> {
    let mut owned = (author == founder && incarnation == genesis).then_some(genesis);
    let mut link = genesis;
    loop {
        let next = records.list.iter().find_map(|(operation, action)| {
            let acceptance_id = operation.unsigned.operation_id;
            let Action::OwnershipAccepted(acceptance) = action else {
                return None;
            };
            let offer_id = acceptance.offer_operation_id;
            match records.action(offer_id) {
                Some(Action::OwnershipOffered(offer))
                    if froms.get(&offer_id) == Some(&link)
                        && visible(acceptance_id)
                        && state.is_effective(acceptance_id) =>
                {
                    Some((acceptance_id, offer))
                }
                _ => None,
            }
        });
        let Some((acceptance_id, offer)) = next else {
            return owned;
        };
        if offer.new_owner_account_id == author
            && offer.new_owner_membership_operation_id == incarnation
        {
            owned = Some(acceptance_id);
        }
        link = acceptance_id;
    }
}

/// Marks the differences the fold's final state `state` shows beside the
/// header's own (see [`Difference`]); [`taint`] then marks what rests on
/// them.
fn mark_differences(
    records: &Records<'_>,
    pasts: &BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    keys: &BTreeMap<RoomOperationId, Vec<SubjectKey>>,
    froms: &BTreeMap<RoomOperationId, RoomOperationId>,
    state: &ScopedSpaceState,
    differences: &mut BTreeMap<RoomOperationId, Difference>,
) {
    let mut mark = |operation_id: RoomOperationId, difference: Difference| {
        differences.entry(operation_id).or_insert(difference);
    };
    let mut positions: BTreeMap<(ChainRef, u64), usize> = BTreeMap::new();
    for (operation, _) in &records.list {
        let key = (
            chain_ref_of(operation),
            operation.unsigned.id_body.author_seq,
        );
        *positions.entry(key).or_default() += 1;
    }
    let forked: BTreeSet<ChainRef> = positions
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|((chain, _), _)| *chain)
        .collect();
    let mut races: BTreeMap<Vec<u8>, Vec<RoomOperationId>> = BTreeMap::new();
    for (operation, action) in &records.list {
        let operation_id = operation.unsigned.operation_id;
        let own_keys = keys.get(&operation_id).map_or(&[][..], Vec::as_slice);
        let shares_forked_subject = pasts[&operation_id].iter().any(|earlier| {
            records
                .operation(*earlier)
                .is_some_and(|earlier| forked.contains(&chain_ref_of(earlier)))
                && keys
                    .get(earlier)
                    .is_some_and(|earlier| earlier.iter().any(|key| own_keys.contains(key)))
        });
        if forked.contains(&chain_ref_of(operation)) || shares_forked_subject {
            mark(operation_id, Difference::Fork);
        }
        let refused = matches!(
            state.rejection_reason(operation_id),
            Some(
                ScopedRejectReason::TargetInviteAlreadyAccepted
                    | ScopedRejectReason::TargetInviteAlreadyCancelled
                    | ScopedRejectReason::ChannelAccessAlreadyGranted
                    | ScopedRejectReason::PinAlreadyLive
                    | ScopedRejectReason::RoleDeleted
                    | ScopedRejectReason::CategoryAlreadyArchived
                    | ScopedRejectReason::ChannelKeyEpochMismatch
            )
        );
        if refused {
            mark(operation_id, Difference::Refused);
        }
        let race = match action {
            Action::TargetInviteAccepted(acceptance) => {
                Some([&[1_u8][..], &acceptance.invite_operation_id.as_bytes()[..]].concat())
            }
            Action::TargetInviteCancelled(cancellation) => Some(
                [
                    &[1_u8][..],
                    &cancellation.invite_operation_id.as_bytes()[..],
                ]
                .concat(),
            ),
            Action::CategoryArchived(archive) => {
                Some([&[2_u8][..], &archive.category_id.as_bytes()[..]].concat())
            }
            Action::ChannelKeyEpoch(announcement)
                if announcement.epoch.previous_epoch_id.is_none() =>
            {
                Some([&[3_u8][..], &announcement.epoch.channel_id.as_bytes()[..]].concat())
            }
            // ADR 0063: the acceptances of one ownership, which canonical
            // order settles in the fold and the dispute rule in the subject
            // model.
            Action::OwnershipAccepted(acceptance) => froms
                .get(&acceptance.offer_operation_id)
                .map(|from| [&[4_u8][..], &from.as_bytes()[..]].concat()),
            _ => None,
        };
        if let Some(race) = race {
            races.entry(race).or_default().push(operation_id);
        }
    }
    for contenders in races.values().filter(|contenders| contenders.len() > 1) {
        for contender in contenders {
            mark(*contender, Difference::Race);
        }
    }
    // Plan slice S39: an acceptance judges its invite's sources again, so it
    // differs wherever they do.
    for (operation, action) in &records.list {
        let Action::TargetInviteAccepted(acceptance) = action else {
            continue;
        };
        if let Some(difference) = differences.get(&acceptance.invite_operation_id).copied() {
            differences
                .entry(operation.unsigned.operation_id)
                .or_insert(difference);
        }
    }
}

/// Taints every record resting on a left-out record whose verdict class
/// actually differs between the fold and `evaluator` -- through its
/// parents, header or action -- and every record of an account such a loss
/// takes something from, and every acceptance of an invite that account
/// issued (plan slice S39). A left-out record both judge alike changes
/// nothing a record resting on it reads, so it taints nothing.
fn taint(
    records: &Records<'_>,
    derivation: &Derivation,
    state: &ScopedSpaceState,
    evaluator: &GovernanceEvaluator,
    differences: &mut BTreeMap<RoomOperationId, Difference>,
) {
    let inputs: BTreeMap<RoomOperationId, &GovernanceInput> = derivation
        .inputs
        .iter()
        .map(|input| (input.operation.unsigned.operation_id, input))
        .collect();
    let differs = |operation_id: RoomOperationId| {
        fold_class(state, operation_id) != model_class(evaluator.verdict(operation_id))
    };
    let subjects: BTreeMap<RoomOperationId, Vec<SubjectKey>> = derivation
        .inputs
        .iter()
        .map(|input| {
            let header = &input.header;
            let mut keys: Vec<SubjectKey> = header
                .writes
                .as_slice()
                .iter()
                .map(|write| write.subject)
                .collect();
            keys.extend(header.reads.as_slice().iter().map(|read| read.subject));
            (input.operation.unsigned.operation_id, keys)
        })
        .collect();
    loop {
        let before = differences.len();
        let mut tainted_accounts = BTreeSet::new();
        let mut joined_apart = BTreeSet::new();
        for (operation, action) in &records.list {
            let operation_id = operation.unsigned.operation_id;
            if differences.contains_key(&operation_id) {
                if differs(operation_id) {
                    tainted_accounts.extend(loss_subjects(records, operation, action));
                    if let Action::TargetInviteAccepted(acceptance) = action {
                        joined_apart.insert(acceptance.target_account_id);
                    }
                }
                continue;
            }
            let mut named = match inputs.get(&operation_id) {
                Some(input) => named_by(input, action),
                None => parents_of(operation),
            };
            named.extend(resting_on(
                records,
                &derivation.pasts,
                &subjects,
                operation,
                action,
            ));
            let rests_on_difference = named
                .iter()
                .any(|named| differences.contains_key(named) && differs(*named));
            if rests_on_difference {
                differences.insert(operation_id, Difference::Tainted);
            }
        }
        for (operation, action) in &records.list {
            let body = &operation.unsigned.id_body;
            // Plan slice S39: an acceptance rests on its invite's issuer's
            // standing at the acceptance, which such a loss changes too.
            let issued_by_tainted = matches!(
                action,
                Action::TargetInviteAccepted(acceptance)
                    if records.operation(acceptance.invite_operation_id).is_some_and(|invite| {
                        tainted_accounts.contains(&invite.unsigned.id_body.author_account_id)
                    })
            );
            // A channel's record of a loss rests on its subject's membership,
            // which an acceptance the two judge apart changes.
            if tainted_accounts.contains(&body.author_account_id) || issued_by_tainted {
                differences
                    .entry(operation.unsigned.operation_id)
                    .or_insert(Difference::Tainted);
            }
        }
        if differences.len() == before {
            return;
        }
    }
}

/// The records a record's verdict reads beyond those it names: every
/// earlier record of a subject it writes or reads in its causal past, its
/// channel's creation, its category's creation, and the announcements of
/// an epoch it names.
fn resting_on(
    records: &Records<'_>,
    pasts: &BTreeMap<RoomOperationId, BTreeSet<RoomOperationId>>,
    subjects: &BTreeMap<RoomOperationId, Vec<SubjectKey>>,
    operation: &SignedRoomScopedOperation,
    action: &Action,
) -> Vec<RoomOperationId> {
    let operation_id = operation.unsigned.operation_id;
    let scope = operation.unsigned.id_body.scope;
    let own = subjects.get(&operation_id);
    let mut resting: Vec<RoomOperationId> = pasts
        .get(&operation_id)
        .into_iter()
        .flatten()
        .copied()
        .filter(|earlier| {
            let keys = subjects.get(earlier).into_iter().flatten();
            own.is_some_and(|own| keys.into_iter().any(|key| own.contains(key)))
        })
        .collect();
    let epoch = match action {
        Action::ChannelKeyEpoch(announcement) => announcement.epoch.previous_epoch_id,
        _ => None,
    };
    let category = match action {
        Action::CategoryUpdated(update) => Some(update.category_id),
        Action::CategoryArchived(archive) => Some(archive.category_id),
        _ => None,
    };
    // An assignment reads every deletion of its role and every unassignment
    // of it from its subject, concurrent ones included: removal beats a
    // concurrent addition.
    let assigned = match action {
        Action::RoleAssigned(assignment) => {
            Some((assignment.role_id, assignment.subject_account_id))
        }
        _ => None,
    };
    for (other, other_action) in &records.list {
        let other_id = other.unsigned.operation_id;
        let rests = match other_action {
            Action::ChannelCreated(_) => {
                scope.kind == RoomScopeKind::CHANNEL_AUTHORITY
                    && other.unsigned.id_body.scope == scope
            }
            Action::ChannelKeyEpoch(announcement) => {
                epoch.is_some() && derive_channel_key_epoch_id(&announcement.epoch).ok() == epoch
            }
            Action::CategoryCreated(creation) => {
                category.is_some() && derive_room_category_id(&creation.category).ok() == category
            }
            Action::RoleDeleted(deletion) => {
                assigned.is_some_and(|(role, _)| role == deletion.role_id)
            }
            Action::RoleUnassigned(unassignment) => assigned.is_some_and(|(role, account)| {
                matches!(
                    records.action(unassignment.assignment_operation_id),
                    Some(Action::RoleAssigned(removed))
                        if removed.role_id == role && removed.subject_account_id == account
                )
            }),
            _ => false,
        };
        if rests && other_id != operation_id {
            resting.push(other_id);
        }
    }
    resting
}

/// Every stored record's verdict, frontier and cut component size.
type Outcome = (
    BTreeMap<RoomOperationId, GovernanceVerdict>,
    BTreeMap<RoomOperationId, Frontier>,
    BTreeMap<RoomOperationId, usize>,
);

fn outcome(evaluator: &GovernanceEvaluator) -> Outcome {
    let verdicts: BTreeMap<RoomOperationId, GovernanceVerdict> = evaluator
        .verdicts()
        .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
        .collect();
    let frontiers = verdicts
        .keys()
        .filter_map(|operation_id| {
            let frontier = evaluator.frontier(*operation_id)?;
            Some((*operation_id, frontier.clone()))
        })
        .collect();
    let components = verdicts
        .keys()
        .map(|operation_id| (*operation_id, evaluator.cut_component_size(*operation_id)))
        .collect();
    (verdicts, frontiers, components)
}

/// One record, briefly: its kind, its author device and position, its id.
fn describe(records: &Records<'_>, operation_id: RoomOperationId) -> String {
    let (Some(operation), Some(action)) = (
        records.operation(operation_id),
        records.action(operation_id),
    ) else {
        return format!("{operation_id:?}");
    };
    let body = &operation.unsigned.id_body;
    let action = format!("{action:?}");
    let kind = action.split('(').next().unwrap_or_default();
    format!(
        "{kind} by device {:02x?} at seq {} ({:02x?})",
        &body.author_device_id.as_bytes()[..2],
        body.author_seq,
        &operation_id.as_bytes()[..4],
    )
}

/// Every record whose verdict, frontier or cut component differs between
/// two outcomes, described with both.
fn outcome_differences(records: &Records<'_>, first: &Outcome, second: &Outcome) -> Vec<String> {
    let ids: BTreeSet<RoomOperationId> = first.0.keys().chain(second.0.keys()).copied().collect();
    ids.into_iter()
        .filter_map(|id| {
            let verdicts = (first.0.get(&id), second.0.get(&id));
            let frontiers_differ = first.1.get(&id) != second.1.get(&id);
            let components = (first.2.get(&id), second.2.get(&id));
            let differs =
                verdicts.0 != verdicts.1 || frontiers_differ || components.0 != components.1;
            differs.then(|| {
                format!(
                    "{}: verdict {:?} then {:?}; frontiers differ: {frontiers_differ}; \
                     cut component {:?} then {:?}",
                    describe(records, id),
                    verdicts.0,
                    verdicts.1,
                    components.0,
                    components.1,
                )
            })
        })
        .collect()
}

/// An evaluator holding `inputs`, inserted in one batch.
fn evaluate(inputs: &[GovernanceInput]) -> GovernanceEvaluator {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let report = evaluator.insert(inputs.to_vec());
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    evaluator
}

/// Every whole-past oracle cross-check off while the returned guards live.
/// The oracles re-derive frontiers, link groups, losses and digests from the
/// whole past by design, so a growth test times production with them off and
/// checks the same history with them on separately.
fn without_oracles() -> Vec<Box<dyn std::any::Any>> {
    vec![
        Box::new(crate::governance::without_digest_cross_check()),
        Box::new(crate::governance::without_stub_cross_check()),
        Box::new(crate::governance::without_coverage_cross_check()),
        Box::new(crate::governance::without_frontier_cross_check()),
        Box::new(crate::governance::without_stub_delta_cross_check()),
        Box::new(crate::governance::without_live_digest_cross_check()),
        Box::new(crate::governance::without_self_denial_cross_check()),
        Box::new(crate::governance::without_frontier_index_cross_check()),
        Box::new(crate::governance::without_reduced_frontier_cross_check()),
        Box::new(crate::governance::without_newest_loss_cross_check()),
        Box::new(crate::governance::without_unseen_skip_cross_check()),
        Box::new(crate::governance::without_space_rows_cross_check()),
        Box::new(crate::governance::without_cut_index_cross_check()),
        Box::new(crate::GovernanceState::without_rule_memo_cross_check_for_test()),
    ]
}

/// The stubs a pruning peer keeps for the first `count` records of `inputs`:
/// the genesis stays, and so do losses with a frontier and checkpoints, which
/// the protocol never prunes. A caller that wants only the actions a
/// checkpoint may prune filters on [`crate::governance::replaceable`] itself.
fn stubs_for_first(
    full: &GovernanceEvaluator,
    inputs: &[GovernanceInput],
    count: usize,
) -> BTreeMap<RoomOperationId, crate::GovernanceStub> {
    let genesis = inputs[0].operation.unsigned.operation_id;
    let mut stubs = BTreeMap::new();
    for input in inputs.iter().take(count) {
        let id = input.operation.unsigned.operation_id;
        if id == genesis {
            continue;
        }
        let Ok(action) = decode_room_scoped_control_action(&input.operation) else {
            continue;
        };
        if crate::has_frontier(&action) || matches!(action, Action::GovernanceCheckpoint(_)) {
            continue;
        }
        if let Some(stub) = full.stub(id) {
            stubs.insert(id, stub);
        }
    }
    stubs
}

/// An evaluator holding `inputs`, shuffled and inserted in random batches of
/// one to eight records.
fn evaluate_shuffled(inputs: &[GovernanceInput], rng: &mut SplitMix64) -> GovernanceEvaluator {
    let mut shuffled = inputs.to_vec();
    for index in (1..shuffled.len()).rev() {
        shuffled.swap(index, rng.below(index + 1));
    }
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    while !shuffled.is_empty() {
        let size = (1 + rng.below(8)).min(shuffled.len());
        let batch: Vec<GovernanceInput> = shuffled.drain(..size).collect();
        let report = evaluator.insert(batch);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    }
    evaluator
}

/// One random history family: its name, its seeds, and whether its steps
/// also deny, use roles, lose devices and transfer the Space.
type Family = (&'static str, u64, bool, bool, bool, bool);

/// The random history families design tests 1 and 2 run over, with their
/// seeds.
fn families() -> Vec<Family> {
    vec![
        ("mixed", MIXED_SEEDS, false, false, false, false),
        ("denials", DENIAL_SEEDS, true, false, false, false),
        ("roles", ROLE_SEEDS, true, true, false, false),
        ("devices", DEVICE_SEEDS, true, true, true, false),
        ("owners", OWNERSHIP_SEEDS, true, true, true, true),
    ]
}

/// Design test 1 (ADR 0055 plan slice S46k): over random histories of every
/// family, with headers derived from each record's own past, inserting the
/// records in random orders and random batch splits gives exactly the
/// verdicts, frontiers and cut components of inserting them at once, and so
/// does inserting them in reverse.
#[test]
fn subject_model_order_independence() {
    let cast = cast();
    for (family, seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=seeds.min(12) {
            // The failing seed shows in the captured output of a panic.
            println!("{family} seed {seed}");
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let records = Records::of(&history);
            let expected = outcome(&evaluate(&derivation.inputs));
            let mut reversed = derivation.inputs.clone();
            reversed.reverse();
            let reversed = outcome(&evaluate(&reversed));
            let differing = outcome_differences(&records, &expected, &reversed);
            assert!(
                differing.is_empty(),
                "{family} seed {seed}: reversed insertion differs (in order, then reversed):\n{}",
                differing.join("\n")
            );
            let mut rng = SplitMix64(seed * 1_000 + 7);
            for round in 0..3 {
                let shuffled = outcome(&evaluate_shuffled(&derivation.inputs, &mut rng));
                let differing = outcome_differences(&records, &expected, &shuffled);
                assert!(
                    differing.is_empty(),
                    "{family} seed {seed} round {round}: shuffled insertion differs \
                     (in order, then shuffled):\n{}",
                    differing.join("\n")
                );
            }
        }
    }
}

/// What the reads of an evaluator's governance answer: the owner, every
/// member, ban, role and channel, and each cast account's membership and
/// permissions.
type GovernanceReads = (
    Option<AccountId>,
    Vec<(AccountId, RoomOperationId)>,
    Vec<AccountId>,
    Vec<ScopedSpaceRole>,
    Vec<(RoomChannelId, ScopedSpaceChannel)>,
    Vec<(Option<RoomOperationId>, Option<RoomPermissions>)>,
);

fn governance_reads(evaluator: &GovernanceEvaluator) -> GovernanceReads {
    let state = evaluator.state();
    (
        evaluator.owner(),
        state.members().collect(),
        state.banned_accounts().collect(),
        state.roles().collect(),
        state
            .channels()
            .map(|(channel_id, channel)| (channel_id, channel.clone()))
            .collect(),
        [OWNER, MEMBER, THIRD]
            .iter()
            .map(|account| {
                (
                    evaluator.membership(*account),
                    evaluator.permission_of(*account),
                )
            })
            .collect(),
    )
}

/// A copy of `input`, a record of a history, signed a random moment from
/// `rng` later, so under its own id: a fork of its chain at its position that
/// no record names. Its id derives from its body, as the evaluator checks.
fn forked_copy(input: &GovernanceInput, rng: &mut SplitMix64) -> GovernanceInput {
    let mut operation = (*input.operation).clone();
    let later = u64::try_from(1 + rng.below(1_000)).unwrap();
    let body = &mut operation.unsigned.id_body;
    body.created_at_ms = body.created_at_ms.saturating_add(later);
    operation.unsigned.operation_id = derive_room_scoped_operation_id(body).unwrap();
    GovernanceInput {
        operation: Arc::new(operation),
        header: input.header.clone(),
    }
}

/// ADR 0055 plan slice S46m (the evaluator's removal): over random
/// histories of every family, a record no other names -- a fork of one of
/// the history's records under a fresh id -- inserted among the history's
/// records in random order and batches, then removed, leaves exactly the
/// evaluator that never saw it: its verdicts, frontiers, cut components and
/// reads.
#[test]
fn removing_a_record_leaves_the_evaluator_that_never_saw_it() {
    let cast = cast();
    for (family, seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=seeds.min(6) {
            // The failing seed shows in the captured output of a panic.
            println!("{family} seed {seed}");
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let records = Records::of(&history);
            let never = evaluate(&derivation.inputs);
            let expected = outcome(&never);
            let candidates: Vec<&GovernanceInput> = derivation
                .inputs
                .iter()
                .filter(|input| {
                    input.operation.unsigned.id_body.author_seq > 1
                        && !input.header.writes.as_slice().is_empty()
                })
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let mut rng = SplitMix64(seed * 1_000 + 11);
            let original = candidates[rng.below(candidates.len())];
            let forked = forked_copy(original, &mut rng);
            let forked_id = forked.operation.unsigned.operation_id;
            let mut inputs = derivation.inputs.clone();
            inputs.push(forked);
            for index in (1..inputs.len()).rev() {
                inputs.swap(index, rng.below(index + 1));
            }
            let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
            let mut refused = Vec::new();
            while !inputs.is_empty() {
                let size = (1 + rng.below(8)).min(inputs.len());
                let batch: Vec<GovernanceInput> = inputs.drain(..size).collect();
                refused.extend(evaluator.insert(batch).refused);
            }
            if !refused.is_empty() {
                // Only the fork may be refused, past its chain's store
                // bound; there is nothing to remove then.
                assert!(
                    refused.iter().all(|(id, refusal)| {
                        *id == forked_id && *refusal == GovernanceRefusal::StoreBound
                    }),
                    "{family} seed {seed}: refused {refused:?}"
                );
                continue;
            }
            // A fork waits exactly as its original does on records that
            // never arrive.
            let original_id = original.operation.unsigned.operation_id;
            let waits = matches!(
                never.verdict(original_id),
                Some(GovernanceVerdict::Pending(GovernanceWait::Missing(_)))
            );
            if waits {
                assert_eq!(
                    evaluator.verdict(forked_id),
                    never.verdict(original_id),
                    "{family} seed {seed}: the fork of a waiting record"
                );
            }
            let report = evaluator.remove(&[forked_id]);
            assert_eq!(report.removed.len(), 1, "{family} seed {seed}");
            assert!(evaluator.verdict(forked_id).is_none());
            assert_eq!(evaluator.verdicts().count(), never.verdicts().count());
            let differing = outcome_differences(&records, &expected, &outcome(&evaluator));
            assert!(
                differing.is_empty(),
                "{family} seed {seed}: removal differs (never seen, then removed):\n{}",
                differing.join("\n")
            );
            assert_eq!(
                governance_reads(&evaluator),
                governance_reads(&never),
                "{family} seed {seed}"
            );
        }
    }
}

/// P-SPACE-CHECKPOINTS slice SC1: over random histories of every family,
/// the state the evaluator keeps one change at a time -- through random
/// insertion orders and batch splits, a forked record inserted and removed
/// again, and the clock moving -- equals a state built from nothing after
/// every step.
#[test]
fn incremental_state_equals_a_full_build() {
    let cast = cast();
    for (family, seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=seeds.min(6) {
            // The failing seed shows in the captured output of a panic.
            println!("{family} seed {seed}");
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let mut rng = SplitMix64(seed * 1_000 + 13);
            let mut inputs = derivation.inputs.clone();
            let fork = inputs
                .iter()
                .find(|input| input.operation.unsigned.id_body.author_seq > 1)
                .map(|original| forked_copy(original, &mut rng));
            inputs.extend(fork.clone());
            for index in (1..inputs.len()).rev() {
                inputs.swap(index, rng.below(index + 1));
            }
            let mut evaluator = GovernanceEvaluator::new(room, NOW_MS - FUTURE_DATED_MS);
            let check = |evaluator: &mut GovernanceEvaluator, step: &str| {
                let kept = evaluator.current_state();
                let full = evaluator.state();
                assert!(
                    kept.first_difference(&full).is_none(),
                    "{family} seed {seed} {step}: the kept state differs in {:?}",
                    kept.first_difference(&full)
                );
            };
            check(&mut evaluator, "empty");
            let mut batch_index = 0;
            while !inputs.is_empty() {
                let size = (1 + rng.below(8)).min(inputs.len());
                let batch: Vec<GovernanceInput> = inputs.drain(..size).collect();
                evaluator.insert(batch);
                batch_index += 1;
                check(&mut evaluator, &format!("after batch {batch_index}"));
            }
            evaluator.set_now(NOW_MS);
            check(&mut evaluator, "after the clock moved");
            if let Some(fork) = fork {
                evaluator.remove(&[fork.operation.unsigned.operation_id]);
                check(&mut evaluator, "after the fork left");
            }
        }
    }
}

/// ADR 0055 plan slice S46m (wave-3 review B2): a removed record's slot is
/// held only until removed slots outnumber half the stored records, when a
/// compaction drops them with their operations, headers and actions. Over
/// many rounds of inserting a rejected record and removing it again, the
/// evaluator never holds more than half again as many slots as records,
/// compacts back to exactly its records, and still equals the evaluator that
/// never saw them.
#[test]
fn removed_slots_are_dropped_once_they_outnumber_half_the_records() {
    let cast = cast();
    let (room, history) = random_mixed_history(&cast, 3, true, true, false, false, false);
    let state = reduce_scoped_space(room, &history).unwrap();
    let derivation = derive(&history, &state);
    let never = evaluate(&derivation.inputs);
    let records = never.len();
    let candidates: Vec<&GovernanceInput> = derivation
        .inputs
        .iter()
        .filter(|input| {
            input.operation.unsigned.id_body.author_seq > 1
                && !input.header.writes.as_slice().is_empty()
        })
        .collect();
    assert!(records >= 4 && !candidates.is_empty(), "a history to fork");
    let mut evaluator = evaluate(&derivation.inputs);
    let mut rng = SplitMix64(77);
    let mut compacted = 0;
    for round in 0..records * 3 {
        let forked = forked_copy(candidates[rng.below(candidates.len())], &mut rng);
        let forked_id = forked.operation.unsigned.operation_id;
        let report = evaluator.insert(vec![forked]);
        assert!(report.refused.is_empty(), "round {round}: {report:?}");
        let removed = evaluator.remove(&[forked_id]);
        assert_eq!(removed.removed.len(), 1, "round {round}");
        assert!(
            evaluator.len() <= records + records / 2,
            "round {round}: {} slots for {records} records",
            evaluator.len()
        );
        if evaluator.len() == records {
            compacted += 1;
        }
    }
    assert!(compacted >= 2, "compacted {compacted} times");
    assert_eq!(evaluator.verdicts().count(), records);
    assert_eq!(outcome(&evaluator), outcome(&never));
}

/// Design test 2 (ADR 0055 plan slice S46k): over random histories of every
/// family, the subject model's verdict of every governance record the fold
/// judges alike -- admitted with effect, without, or not at all -- equals
/// the fold's, but for the records [`Difference`] leaves out. Some records
/// of every family are compared, and records without effect from the random
/// histories and from hand-built ones whose verdicts are known (security
/// hunt 2026-11-12: which records a random seed leaves without effect
/// shifts with every rule change). The owners family is left out whole
/// (difference 9 of the `governance` module): the fold has no ownership
/// chain like the subject model's, and every record of a history with
/// transfers may rest on one; design tests 1, 16 and 23 still run the
/// evaluator over transfers.
#[test]
fn subject_model_matches_fold() {
    let cast = cast();
    let mut mismatches = Vec::new();
    let mut compared_ineffective = 0;
    let compared_families = families()
        .into_iter()
        .filter(|(_, _, _, _, _, transfers)| !transfers);
    for (family, seeds, denials, roles, devices, transfers) in compared_families {
        let mut compared = 0;
        for seed in 1..=seeds {
            // The failing seed shows in the captured output of a panic.
            println!("{family} seed {seed}");
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let (all, ineffective) = compare_with_fold(
                &format!("{family} seed {seed}"),
                room,
                &history,
                &mut mismatches,
            );
            compared += all;
            compared_ineffective += ineffective;
        }
        assert!(compared > 0, "{family}: no record compared");
    }
    // The random histories themselves must compare records without effect,
    // not only the hand-built stories below (adversarial review 2026-11-12,
    // G8).
    assert!(
        compared_ineffective > 0,
        "no record without effect compared in the random histories"
    );
    let cast_four = cast_with_fourth();
    let stories = [
        ("moderator and Admin", moderation_of_an_admin(&cast).0),
        ("lagging ban", lagging_ban(&cast_four).0),
        ("concurrent ban", concurrent_ban(&cast).0),
    ];
    for (label, story) in &stories {
        let (_, ineffective) =
            compare_with_fold(label, story.room(), story.history(), &mut mismatches);
        assert!(
            ineffective > 0,
            "{label}: no record without effect compared"
        );
        compared_ineffective += ineffective;
    }
    assert!(
        compared_ineffective > 0,
        "no record without effect compared"
    );
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

/// Compares the subject model with the fold over `history` (see
/// [`subject_model_matches_fold`]), adding each mismatch to `mismatches`;
/// returns how many records it compared, and how many of them the fold left
/// without effect.
fn compare_with_fold(
    label: &str,
    room: RoomId,
    history: &[SignedRoomScopedOperation],
    mismatches: &mut Vec<String>,
) -> (usize, usize) {
    let state = reduce_scoped_space(room, history).unwrap();
    let derivation = derive(history, &state);
    let evaluator = evaluate(&derivation.inputs);
    let records = Records::of(history);
    let mut differences = derivation.differences.clone();
    for input in &derivation.inputs {
        let operation_id = input.operation.unsigned.operation_id;
        if evaluator.cut_component_size(operation_id) > 1 {
            differences
                .entry(operation_id)
                .or_insert(Difference::Ranked);
        }
    }
    mark_unsettled(&records, &derivation, &state, &mut differences);
    taint(&records, &derivation, &state, &evaluator, &mut differences);
    let (mut compared, mut compared_ineffective) = (0, 0);
    for (operation, _) in &records.list {
        let operation_id = operation.unsigned.operation_id;
        if differences.contains_key(&operation_id) {
            continue;
        }
        let fold = fold_class(&state, operation_id);
        let model = model_class(evaluator.verdict(operation_id));
        compared += 1;
        if fold == Class::NoEffect {
            compared_ineffective += 1;
        }
        if fold != model {
            mismatches.push(format!(
                "{label}: {}: fold {fold:?} ({:?}), model {:?}\n{}",
                describe(&records, operation_id),
                state
                    .ineffective_reason(operation_id)
                    .or(state.rejection_reason(operation_id)),
                evaluator.verdict(operation_id),
                mismatch_context(
                    &records,
                    &derivation,
                    &state,
                    &evaluator,
                    &differences,
                    operation_id
                )
            ));
        }
    }
    (compared, compared_ineffective)
}

/// Marks [`Difference::Unsettled`] every record the fold `state` judged
/// against an unsettled revocation pass: losses missing from enforcement or
/// its result, and every explicit or implicit reader of those losses.
fn mark_unsettled(
    records: &Records<'_>,
    derivation: &Derivation,
    state: &ScopedSpaceState,
    differences: &mut BTreeMap<RoomOperationId, Difference>,
) {
    let unsettled = state.unsettled_revocations();
    if unsettled.is_empty() {
        return;
    }
    let subjects_of = |input: &GovernanceInput| -> Vec<SubjectKey> {
        let header = &input.header;
        let mut keys: Vec<SubjectKey> = header
            .writes
            .as_slice()
            .iter()
            .map(|write| write.subject)
            .collect();
        keys.extend(header.reads.as_slice().iter().map(|read| read.subject));
        keys
    };
    let unsettled_subjects: Vec<SubjectKey> = derivation
        .inputs
        .iter()
        .filter(|input| unsettled.contains(&input.operation.unsigned.operation_id))
        .flat_map(subjects_of)
        .collect();
    for input in &derivation.inputs {
        let operation_id = input.operation.unsigned.operation_id;
        let Some(action) = records.action(operation_id) else {
            continue;
        };
        let reads = unsettled.contains(&operation_id)
            || named_by(input, action)
                .iter()
                .any(|named| unsettled.contains(named))
            || subjects_of(input)
                .iter()
                .any(|subject| unsettled_subjects.contains(subject));
        if reads {
            differences
                .entry(operation_id)
                .or_insert(Difference::Unsettled);
        }
    }
}

/// What a mismatch of `operation_id` is reported with: every record it
/// names, every record sharing a subject with it -- with whether each had
/// seen the other, by the derivation's causal pasts -- and every record of
/// the history the fold and the model tell apart, each with both standings
/// and the difference that left it out of the comparison, if any: what its
/// verdict may have read.
fn mismatch_context(
    records: &Records<'_>,
    derivation: &Derivation,
    state: &ScopedSpaceState,
    evaluator: &GovernanceEvaluator,
    differences: &BTreeMap<RoomOperationId, Difference>,
    operation_id: RoomOperationId,
) -> String {
    let input = derivation
        .inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == operation_id);
    let subjects_of = |input: &GovernanceInput| -> Vec<SubjectKey> {
        let header = &input.header;
        let mut keys: Vec<SubjectKey> = header
            .writes
            .as_slice()
            .iter()
            .map(|write| write.subject)
            .collect();
        keys.extend(header.reads.as_slice().iter().map(|read| read.subject));
        keys
    };
    let own = input.map(subjects_of).unwrap_or_default();
    let seen = |by: RoomOperationId, other: RoomOperationId| {
        derivation
            .pasts
            .get(&by)
            .is_some_and(|past| past.contains(&other))
    };
    let mut related: Vec<(String, RoomOperationId)> = input
        .and_then(|input| {
            let action = records.action(operation_id)?;
            Some(named_by(input, action))
        })
        .unwrap_or_default()
        .into_iter()
        .map(|named| ("named".to_owned(), named))
        .collect();
    for other in &derivation.inputs {
        let other_id = other.operation.unsigned.operation_id;
        if other_id != operation_id
            && subjects_of(other)
                .iter()
                .any(|subject| own.contains(subject))
        {
            let relation = format!(
                "shares a subject (it had seen this: {}, this had seen it: {})",
                seen(other_id, operation_id),
                seen(operation_id, other_id)
            );
            related.push((relation, other_id));
        }
    }
    related.extend(
        records
            .list
            .iter()
            .map(|(operation, _)| operation.unsigned.operation_id)
            .filter(|other| {
                *other != operation_id
                    && fold_class(state, *other) != model_class(evaluator.verdict(*other))
            })
            .map(|other| ("differs".to_owned(), other)),
    );
    related
        .into_iter()
        .map(|(why, other)| {
            format!(
                "    {why} {}: fold {:?} ({:?}), model {:?}, left out as {:?}",
                describe(records, other),
                fold_class(state, other),
                state
                    .ineffective_reason(other)
                    .or(state.rejection_reason(other)),
                evaluator.verdict(other),
                differences.get(&other)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Design test 5 over the subject model (ADR 0055 plan slice S46k): the
/// content judge's lane profiles over the evaluator's view equal judging
/// each position alone, as they do over the fold's.
#[test]
fn profile_equals_per_op_judgment_over_the_subject_model() {
    let cast = cast();
    for seed in 1..=DEVICE_SEEDS {
        // The failing seed shows in the captured output of a panic.
        println!("devices seed {seed}");
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, false, false);
        let state = reduce_scoped_space(room, &history).unwrap();
        let derivation = derive(&history, &state);
        let governed = evaluate(&derivation.inputs).state();
        assert_profile_equals_per_op_judgment(&governed, &state, &history, seed);
    }
}

/// Design test 23 (ADR 0055 plan slice S46k, errata E2 and E3): every loss's
/// frontier holds, for every chain of its causal past in its own scope,
/// exactly that chain's maximal operations there -- computed here straight
/// from the history -- whatever order the records arrived in; and a loss's
/// causal past holds every record of its scope it names (F1(a)). It runs
/// over the devices family and, with ownership transfers among the losses
/// (plan slice S38), the owners family.
#[test]
fn derived_frontier_is_deterministic() {
    let cast = cast();
    let mut frontiers = 0;
    let runs = (1..=DEVICE_SEEDS)
        .map(|seed| ("devices", seed, false))
        .chain((1..=OWNERSHIP_SEEDS).map(|seed| ("owners", seed, true)));
    for (family, seed, transfers) in runs {
        // The failing seed shows in the captured output of a panic.
        println!("{family} seed {seed}");
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, transfers, false);
        let state = reduce_scoped_space(room, &history).unwrap();
        let derivation = derive(&history, &state);
        let records = Records::of(&history);
        let evaluator = evaluate(&derivation.inputs);
        let shuffled = evaluate_shuffled(&derivation.inputs, &mut SplitMix64(seed));
        for input in &derivation.inputs {
            let loss_id = input.operation.unsigned.operation_id;
            let scope = input.operation.unsigned.id_body.scope;
            let past = &derivation.pasts[&loss_id];
            for named in input.header.authority.as_slice() {
                if *named == loss_id {
                    continue;
                }
                let same_scope = records
                    .operation(*named)
                    .is_some_and(|named| named.unsigned.id_body.scope == scope);
                assert!(
                    !same_scope || past.contains(named),
                    "seed {seed}: {loss_id:?} names {named:?} outside its past"
                );
            }
            let Some(frontier) = evaluator.frontier(loss_id) else {
                continue;
            };
            frontiers += 1;
            let mut expected: BTreeMap<ChainRef, Vec<RoomOperationId>> = BTreeMap::new();
            let shadowed: BTreeSet<RoomOperationId> = past
                .iter()
                .filter_map(|member| {
                    records
                        .operation(*member)
                        .and_then(|operation| operation.unsigned.id_body.previous_operation_id)
                })
                .collect();
            for member in past.iter().filter(|member| !shadowed.contains(member)) {
                let operation = records.operation(*member).unwrap();
                expected
                    .entry(chain_ref_of(operation))
                    .or_default()
                    .push(*member);
            }
            let actual: BTreeMap<ChainRef, Vec<RoomOperationId>> = frontier
                .chains()
                .map(|(chain, maxima)| (*chain, maxima.to_vec()))
                .collect();
            for maxima in expected.values_mut() {
                maxima.sort_unstable();
            }
            // A loss of one subject keeps only the chains its rules read by
            // chain (`Graph::reduce_frontier`); each one it keeps is
            // exact.
            let kept: BTreeMap<ChainRef, Vec<RoomOperationId>> = expected
                .iter()
                .filter(|(chain, _)| actual.contains_key(chain))
                .map(|(chain, maxima)| (*chain, maxima.clone()))
                .collect();
            assert_eq!(actual, kept, "seed {seed}: {loss_id:?}");
            assert_eq!(
                shuffled.frontier(loss_id),
                Some(frontier),
                "seed {seed}: {loss_id:?} arrived in another order"
            );
        }
    }
    assert!(frontiers > 0, "no loss had a frontier");
}

/// P-SPACE-CHECKPOINTS SC4b: each admitted record's newest losses seen, built
/// from its parents' as it becomes present, are the losses of its scope in
/// its causal past, itself included if it is one, that no other of them has
/// in its own past, whatever order the records arrived in.
#[test]
fn newest_losses_are_the_maximal_losses_of_the_causal_past() {
    let cast = cast();
    let mut seen = 0;
    let runs = (1..=DEVICE_SEEDS)
        .map(|seed| ("devices", seed, false))
        .chain((1..=OWNERSHIP_SEEDS).map(|seed| ("owners", seed, true)));
    for (family, seed, transfers) in runs {
        println!("{family} seed {seed}");
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, transfers, false);
        let state = reduce_scoped_space(room, &history).unwrap();
        let derivation = derive(&history, &state);
        let records = Records::of(&history);
        let evaluator = evaluate(&derivation.inputs);
        let shuffled = evaluate_shuffled(&derivation.inputs, &mut SplitMix64(seed));
        let is_loss = |operation_id: &RoomOperationId| {
            records
                .position
                .get(operation_id)
                .is_some_and(|position| crate::has_frontier(&records.list[*position].1))
        };
        for input in &derivation.inputs {
            let operation_id = input.operation.unsigned.operation_id;
            if !evaluator
                .verdict(operation_id)
                .is_some_and(GovernanceVerdict::is_admitted)
            {
                continue;
            }
            let mut candidates: Vec<RoomOperationId> = derivation.pasts[&operation_id]
                .iter()
                .copied()
                .filter(is_loss)
                .collect();
            if is_loss(&operation_id) {
                candidates.push(operation_id);
            }
            let expected = maximal(&candidates, &derivation.pasts);
            seen += usize::from(!expected.is_empty());
            assert_eq!(
                evaluator.newest_losses(operation_id),
                expected,
                "seed {seed}: {operation_id:?}"
            );
            assert_eq!(
                shuffled.newest_losses(operation_id),
                expected,
                "seed {seed}: {operation_id:?} arrived in another order"
            );
        }
    }
    assert!(seen > 0, "no record had a loss in its past");
}

/// P-SPACE-CHECKPOINTS SC4b, r5: a loss's frontier in a stubbed graph answers
/// a chain it never keeps through its causal past, so a loss behind a stub
/// still dominates an older loss. A denials seed can hold a
/// `ChannelAccessRevoked` whose only parent is a stub and whose past carries
/// another chain; without that fallback the pruned peer kept both losses
/// where the keeping peer kept only the newest. Every denials seed from 15
/// on with a record to prune is checked.
#[test]
fn a_pruned_loss_frontier_keeps_the_same_newest_losses() {
    let cast = cast();
    let pruned = (15..=45)
        .filter(|seed| pruned_peer_keeps_the_newest_losses(&cast, *seed))
        .count();
    assert!(pruned > 0, "no seed pruned anything");
}

/// One seed of [`a_pruned_loss_frontier_keeps_the_same_newest_losses`]:
/// `false` when it has nothing to prune.
fn pruned_peer_keeps_the_newest_losses(cast: &[Author], seed: u64) -> bool {
    let (room, history) = random_mixed_history(cast, seed, true, false, false, false, false);
    let state = reduce_scoped_space(room, &history).unwrap();
    let derivation = derive(&history, &state);
    let full = evaluate(&derivation.inputs);
    let prune_count = derivation.inputs.len() / 2;
    // A protocol peer's replaceable, admitted, superseded records. Only the
    // loss lists are compared, so a chain that forks below a stub, where the
    // two peers differ on purpose, does not matter here.
    let stubs: BTreeMap<RoomOperationId, crate::GovernanceStub> =
        stubs_for_first(&full, &derivation.inputs, prune_count)
            .into_iter()
            .filter(|(id, _)| {
                let input = derivation
                    .inputs
                    .iter()
                    .find(|input| input.operation.unsigned.operation_id == *id)
                    .expect("a stubbed input");
                let Ok(action) = decode_room_scoped_control_action(&input.operation) else {
                    return false;
                };
                let scope = input.operation.unsigned.id_body.scope;
                full.verdict(*id)
                    .is_some_and(GovernanceVerdict::is_admitted)
                    && crate::governance::replaceable(&action)
                    && input.header.writes.as_slice().iter().all(|write| {
                        !full
                            .subject_heads(&write.subject, &scope)
                            .heads
                            .contains(id)
                    })
            })
            .collect();
    if stubs.is_empty() {
        return false;
    }
    let kept: Vec<GovernanceInput> = derivation
        .inputs
        .iter()
        .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let mut pruned = GovernanceEvaluator::new(room, NOW_MS);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let mut compared = 0;
    for input in &derivation.inputs {
        let id = input.operation.unsigned.operation_id;
        if pruned.verdict(id).is_none() {
            continue;
        }
        compared += 1;
        assert_eq!(
            pruned.newest_losses(id),
            full.newest_losses(id),
            "seed {seed}: the pruned peer carries another newest-loss list for {id:?}"
        );
    }
    assert!(compared > 0, "seed {seed}: no record compared");
    true
}

/// P-SPACE-CHECKPOINTS SC4b: a record pruned to its stub settles. An
/// evaluator holding the stub in its place takes the records resting on it
/// as present, judges them as one holding the record does, keeps their
/// newest losses and stubs, and never stores the pruned record again. A
/// stub reads back from its stored bytes.
#[test]
fn a_pruned_record_settles_into_its_stub() {
    let cast = cast();
    let mut story = Story::new(&cast, 86, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel_with_icon(0, None);
    let renamed = story.rename_channel(0, channel, vec![creation]);
    let crown = RoomIconId::new("crown".to_string()).unwrap();
    let crowned = story.set_channel_icon(0, channel, Some(crown), vec![renamed]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![member, third],
    );
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let stub = full.stub(renamed).expect("the rename is present");
    assert_eq!(
        crate::GovernanceStub::from_bytes(&stub.to_bytes()),
        Some(stub.clone())
    );
    assert_eq!(crate::GovernanceStub::from_bytes(&[0; 3]), None);

    let (kept, settled): (Vec<GovernanceInput>, Vec<GovernanceInput>) = inputs
        .into_iter()
        .partition(|input| input.operation.unsigned.operation_id != renamed);
    let kept_ids: Vec<RoomOperationId> = kept
        .iter()
        .map(|input| input.operation.unsigned.operation_id)
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(renamed, stub)]));
    pruned.insert(kept);
    for id in kept_ids {
        assert_eq!(pruned.verdict(id), full.verdict(id), "{id:?}");
        assert_eq!(pruned.newest_losses(id), full.newest_losses(id), "{id:?}");
        assert_eq!(pruned.stub(id), full.stub(id), "{id:?}");
    }
    assert_eq!(verdict(&pruned, crowned), GovernanceVerdict::Effective);
    assert!(verdict(&pruned, kick).is_admitted());
    let report = pruned.insert(settled);
    assert_eq!(report.refused, vec![(renamed, GovernanceRefusal::Settled)]);
    assert!(pruned.verdict(renamed).is_none());
}

/// P-SPACE-CHECKPOINTS SC4b, r5: every stub keeps every write clock, because
/// a record that arrives after the prune can name a non-head stub. A lagging
/// author saw it as a head, so nothing at the pruning peer proves no future
/// record names it; a dropped clock makes `derive_join` reject the record as
/// `InvalidSupersedes`. The owner renames A, D, B on one device; its other
/// device, which saw only A, renames C and arrives after the prune. A and D
/// are non-head stubs, and no record kept at prune time names A, so an old
/// head-only rule would have dropped A's clock and C would diverge. Both
/// peers must keep C `Effective`.
#[test]
fn a_late_record_keeps_the_clock_of_the_non_head_stub_it_names() {
    let cast = cast();
    let mut story = Story::new(&cast, 4242, member_bits());
    let genesis = story.genesis;
    let a = rename_space(&mut story, 0, "A", vec![genesis]);
    let d = rename_space(&mut story, 0, "D", vec![a]);
    let b = rename_space(&mut story, 0, "B", vec![d]);
    let c = rename_space(&mut story, 1, "C", vec![a]);
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    assert_eq!(verdict(&full, c), GovernanceVerdict::Effective);
    let a_stub = full.stub(a).expect("A is replaceable");
    let d_stub = full.stub(d).expect("D is replaceable");
    assert!(
        !a_stub.writes.is_empty(),
        "the non-head stub keeps its name clock"
    );
    let stubs = BTreeMap::from([(a, a_stub), (d, d_stub)]);
    let early: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| {
            let id = input.operation.unsigned.operation_id;
            id != a && id != d && id != c
        })
        .cloned()
        .collect();
    let late: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id == c)
        .cloned()
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(early);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let report = pruned.insert(late);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    assert_eq!(verdict(&pruned, b), verdict(&full, b));
    assert_eq!(
        verdict(&pruned, c),
        verdict(&full, c),
        "the late record naming a non-head stub"
    );
    assert_eq!(pruned.newest_losses(c), full.newest_losses(c));
    assert_eq!(pruned.self_denials_of(c), full.self_denials_of(c));
}

/// Real signed channel history retains the same cadence after original bodies
/// become stubs. This does not assert digest/fast-forward readiness or activate pruning.
#[test]
fn original_stub_body_sizes_preserve_scope_due_totals_and_reseed_once() {
    let cast = cast();
    let mut story = Story::new(&cast, 90, member_bits());
    let (channel, creation) = story.create_channel(0);
    let mut superseded = Vec::new();
    for _ in 0..254 {
        superseded.push(story.rename_channel(0, channel, Vec::new()));
    }
    let before = evaluate(&story.inputs());
    assert_eq!(before.checkpoint_due(Some(channel), OWNER), None);
    story.rename_channel(0, channel, Vec::new());
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    assert_eq!(full.checkpoint_due(Some(channel), OWNER), Some(None));
    let removed: BTreeSet<_> = superseded.into_iter().take(200).collect();
    let stubs: BTreeMap<_, _> = removed
        .iter()
        .map(|id| (*id, full.stub(*id).unwrap()))
        .collect();
    for (id, stub) in &stubs {
        let original = inputs
            .iter()
            .find(|input| input.operation.unsigned.operation_id == *id)
            .unwrap();
        assert_eq!(
            stub.body_bytes,
            original
                .operation
                .unsigned
                .id_body
                .operation_body
                .as_slice()
                .len() as u32
        );
        assert_eq!(
            crate::GovernanceStub::from_bytes(&stub.to_bytes()),
            Some(stub.clone())
        );
    }
    for reverse in [false, true] {
        let mut kept: Vec<_> = inputs
            .iter()
            .filter(|input| !removed.contains(&input.operation.unsigned.operation_id))
            .cloned()
            .collect();
        if reverse {
            kept.reverse();
        }
        let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
        pruned.seed_stubs(stubs.clone());
        // The loader contract seeds before retained records. Duplicate load must not double count.
        pruned.seed_stubs(stubs.clone());
        for chunk in kept.chunks(7) {
            pruned.insert(chunk.to_vec());
        }
        assert_eq!(
            pruned.cadence_totals_snapshot(),
            full.cadence_totals_snapshot()
        );
        assert!(full.checkpoint_authoring_ready(Some(channel)));
        assert!(
            !pruned.checkpoint_authoring_ready(Some(channel)),
            "cadence is not digest-authoring readiness"
        );
        assert!(
            pruned.checkpoint_authoring_ready(None),
            "a channel stub does not block Space authoring"
        );
        let replay: Vec<_> = inputs
            .iter()
            .filter(|input| removed.contains(&input.operation.unsigned.operation_id))
            .cloned()
            .collect();
        let counted_before = pruned.cadence_totals_snapshot();
        let report = pruned.insert(replay);
        assert_eq!(report.refused.len(), removed.len());
        assert!(
            report
                .refused
                .iter()
                .all(|(_, reason)| *reason == GovernanceRefusal::Settled)
        );
        assert_eq!(
            pruned.cadence_totals_snapshot(),
            counted_before,
            "signed original after stub is settled before graph counting"
        );
        assert_eq!(
            pruned.checkpoint_due(Some(channel), OWNER),
            full.checkpoint_due(Some(channel), OWNER)
        );
        assert_eq!(
            pruned.checkpoint_due(None, OWNER),
            full.checkpoint_due(None, OWNER)
        );
        assert_pruned_current_rows_and_kept_evidence(&full, &pruned, &[Some(channel)]);
        assert_eq!(pruned.verdict(creation), full.verdict(creation));
        for input in kept {
            let id = input.operation.unsigned.operation_id;
            assert_eq!(pruned.verdict(id), full.verdict(id), "{id:?}");
            assert_eq!(pruned.newest_losses(id), full.newest_losses(id), "{id:?}");
        }
    }
}

#[test]
fn stub_measurement_is_required_and_bounded() {
    let cast = cast();
    let mut story = Story::new(&cast, 91, member_bits());
    let (channel, creation) = story.create_channel(0);
    let renamed = story.rename_channel(0, channel, vec![creation]);
    story.rename_channel(0, channel, vec![renamed]);
    for _ in 0..253 {
        story.rename_channel(0, channel, Vec::new());
    }
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    assert_eq!(full.checkpoint_due(Some(channel), OWNER), Some(None));
    let measured = full.stub(renamed).unwrap();
    let bytes = measured.to_bytes();
    assert_eq!(
        crate::GovernanceStub::from_bytes(&bytes),
        Some(measured.clone())
    );
    // A stub without its four-byte measurement is not one.
    assert!(crate::GovernanceStub::from_bytes(&bytes[..bytes.len() - 4]).is_none());
    let mut zero = measured.clone();
    zero.body_bytes = 0;
    assert!(crate::GovernanceStub::from_bytes(&zero.to_bytes()).is_none());
    let mut foreign = measured.clone();
    foreign.scope.room_id = RoomId::from_bytes([201; 32]);
    let mut foreign_seed = GovernanceEvaluator::new(story.room(), NOW_MS);
    foreign_seed.seed_stubs(BTreeMap::from([(renamed, foreign)]));
    assert!(
        foreign_seed.cadence_totals_snapshot().is_empty(),
        "foreign-room metadata is not a local cadence proof"
    );
    let mut oversized = measured.clone();
    oversized.body_bytes = u32::MAX;
    assert!(crate::GovernanceStub::from_bytes(&oversized.to_bytes()).is_none());
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(renamed, measured.clone())]));
    pruned.insert(
        inputs
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != renamed)
            .collect(),
    );
    assert_pruned_current_rows_and_kept_evidence(&full, &pruned, &[Some(channel)]);
    // Seeding the same stub again changes neither count.
    pruned.seed_stubs(BTreeMap::from([(renamed, measured)]));
    assert_eq!(
        pruned.cadence_totals_snapshot(),
        full.cadence_totals_snapshot()
    );
    assert_eq!(
        pruned.checkpoint_due(Some(channel), OWNER),
        full.checkpoint_due(Some(channel), OWNER)
    );
}

/// A role's look as a story's definition or update states it (test round 1,
/// T10); the default is none of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Look {
    color: Option<RoomRoleColor>,
    badge: Option<RoomIconId>,
    hoist: bool,
}

impl Look {
    /// The look role `role_id` stands with in `evaluator`'s governance.
    fn of(evaluator: &GovernanceEvaluator, role_id: RoomOperationId) -> Self {
        let role = evaluator.state().role(role_id).expect("the role stands");
        Self {
            color: role.color,
            badge: role.badge,
            hoist: role.hoist,
        }
    }
}

/// A hand-built history (see the scenario tests below): each step signs one
/// governance record on its author's own chain, one time unit after the
/// last, naming exactly the parents the step names.
struct Story<'a> {
    builder: HistoryBuilder<'a>,
    genesis: RoomOperationId,
}

impl<'a> Story<'a> {
    /// The Space's genesis by `cast[0]`, whose members hold `member_bits`.
    fn new(cast: &'a [Author], seed: u64, member_bits: RoomPermissions) -> Self {
        Self::new_kind(cast, seed, member_bits, false)
    }
    fn new_group(cast: &'a [Author], seed: u64) -> Self {
        Self::new_kind(cast, seed, RoomPermissions::GROUP_MEMBER_DEFAULT, true)
    }
    fn new_kind(cast: &'a [Author], seed: u64, member_bits: RoomPermissions, group: bool) -> Self {
        let owner = &cast[0];
        let genesis = RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            space_kind: if group {
                hub_core::room_scoped_control::SpaceKind::GROUP
            } else {
                hub_core::room_scoped_control::SpaceKind::SPACE
            },
            group_channels: group.then_some(hub_core::room_scoped_control::GroupChannelSeeds {
                text_nonce: [201; 32],
                voice_nonce: [202; 32],
            }),
            creator_account_id: owner.account,
            creator_device_id: owner.key.device_id(),
            creator_device_generation: owner.key.generation(),
            nonce: property_nonce(seed, 0),
        };
        let room = derive_room_scoped_room_id(&genesis).unwrap();
        let mut builder = HistoryBuilder {
            cast,
            rng: SplitMix64(seed),
            seed,
            step: 0,
            room,
            denials: true,
            roles: true,
            devices: true,
            transfers: true,
            apps: false,
            chains: BTreeMap::new(),
            operations: Vec::new(),
            state: ScopedSpaceState::empty(room),
            settled: true,
            invites: Vec::new(),
            messages: Vec::new(),
        };
        let action = RoomSpaceCreatedAction {
            version: WireVersion::new(),
            kind: RoomSpaceCreatedKind::GENESIS,
            genesis,
            name: RoomName::new("Story Space".to_string()).unwrap(),
            default_member_permissions: member_bits,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_created(&action).unwrap();
        let draft = builder.space_draft(&control);
        let (genesis, _) = builder.sign_at(
            0,
            Draft {
                name_heads: false,
                ..draft
            },
            (1, None),
        );
        Self { builder, genesis }
    }

    fn room(&self) -> RoomId {
        self.builder.room
    }

    fn space(&self) -> RoomScopeIdBody {
        super::space_scope(self.builder.room)
    }

    fn history(&self) -> &[SignedRoomScopedOperation] {
        &self.builder.operations
    }

    /// Moves time on, so each step has a time and nonce of its own.
    fn tick(&mut self) {
        self.builder.step += 2;
    }

    /// Where `author`'s next operation in `scope` goes: after its last one
    /// there.
    fn next(&self, author: usize, scope: &RoomScopeIdBody) -> (u64, Option<RoomOperationId>) {
        let scope_id = derive_room_scope_id(scope).unwrap();
        match self.builder.chains.get(&(scope_id, author)) {
            Some((author_seq, last)) => (author_seq + 1, Some(*last)),
            None => (1, None),
        }
    }

    /// Signs `draft` naming exactly `parents`, at `place` or else next on
    /// `author`'s chain.
    fn sign(
        &mut self,
        author: usize,
        draft: Draft,
        parents: Vec<RoomOperationId>,
        place: Option<(u64, Option<RoomOperationId>)>,
    ) -> RoomOperationId {
        let place = place.unwrap_or_else(|| self.next(author, &draft.scope));
        let draft = Draft {
            parents,
            name_heads: false,
            ..draft
        };
        self.builder.sign_at(author, draft, place).0
    }

    fn space_record(
        &mut self,
        author: usize,
        control: &RoomScopedControlAction,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        let draft = self.builder.space_draft(control);
        self.sign(author, draft, parents, None)
    }

    fn invite(
        &mut self,
        author: usize,
        target: AccountId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: target,
            invite_nonce: self.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(self.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `device`'s acceptance of `invite` for its own account.
    fn accept(
        &mut self,
        device: usize,
        invite: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let cast = self.builder.cast;
        let requester = &cast[device];
        let request = requester
            .key
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: self.builder.room,
                invite_operation_id: invite,
                requester_account_id: requester.account,
                requester_device_id: requester.key.device_id(),
                requester_device_generation: requester.key.generation(),
                requester_manifest_id: requester.manifest,
                request_nonce: self.builder.nonce(),
                requested_at_ms: self.builder.clock(),
            })
            .unwrap();
        let action = RoomTargetInviteAcceptanceAction {
            version: WireVersion::new(),
            invite_operation_id: invite,
            target_account_id: requester.account,
            request,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
        self.space_record(device, &control, parents)
    }

    fn cancel(
        &mut self,
        author: usize,
        invite: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomTargetInviteCancellationAction {
            version: WireVersion::new(),
            invite_operation_id: invite,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_cancelled(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn deny(
        &mut self,
        author: usize,
        kind: RoomScopedDenialKind,
        subject: AccountId,
        membership: Option<RoomOperationId>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let scope = self.space();
        let (author_seq, previous) = self.next(author, &scope);
        let mut roots = parents.clone();
        roots.extend(previous);
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id: subject,
            grant_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::denial(&action).unwrap();
        let draft = self.builder.space_draft(&control);
        self.sign(author, draft, parents, Some((author_seq, previous)))
    }

    /// A text channel `author` creates, and the creation's id.
    fn create_channel(&mut self, author: usize) -> (RoomChannelId, RoomOperationId) {
        self.create_channel_with_icon(author, None)
    }

    /// #214: a channel of `channel_type` named `name`, and the creation's id.
    fn create_channel_of_type(
        &mut self,
        author: usize,
        channel_type: RoomChannelType,
        name: &str,
    ) -> (RoomChannelId, RoomOperationId) {
        self.tick();
        let channel = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: self.builder.room,
            nonce: self.builder.nonce(),
        };
        let channel_id = derive_room_channel_id(&channel).unwrap();
        let action = RoomChannelCreatedAction {
            version: WireVersion::new(),
            kind: RoomChannelCreatedKind::GENESIS,
            channel_type,
            channel,
            name: RoomChannelName::new(name.to_string()).unwrap(),
            icon: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_created(&action).unwrap();
        let draft = Draft {
            scope: super::channel_scope(self.builder.room, channel_id),
            authority: super::space_authority(self.builder.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: governance_payload(&control),
            parents: Vec::new(),
            name_heads: false,
        };
        let creation = self.sign(author, draft, Vec::new(), None);
        (channel_id, creation)
    }

    /// #214: `author`'s update of `channel` setting its chat to `chat`, or
    /// clearing it with `None`.
    fn set_channel_chat(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        chat: Option<RoomChannelId>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: None,
            topic: None,
            icon: None,
            ext: hub_core::room_scoped_control::ChannelUpdatedExt {
                chat: Some(chat),
                ..Default::default()
            },
        };
        let control = RoomScopedControlAction::channel_updated(&action).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    /// 2026-11-29 covers: `author`'s set (`Some`) or clear of `channel`'s cover.
    fn set_channel_cover(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        cover: Option<hub_core::room_scoped_control::RoomScopedCover>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: None,
            topic: None,
            icon: None,
            ext: hub_core::room_scoped_control::ChannelUpdatedExt {
                cover: Some(cover),
                ..Default::default()
            },
        };
        let control = RoomScopedControlAction::channel_updated(&action).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    /// 2026-11-29 covers: `author`'s set (`Some`) or clear of the banner.
    fn set_space_banner(
        &mut self,
        author: usize,
        banner: Option<hub_core::room_scoped_control::RoomScopedCover>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = hub_core::room_scoped_control::RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: None,
            description: None,
            ext: hub_core::room_scoped_control::RoomSpaceUpdatedExt {
                banner: Some(banner),
                ..Default::default()
            },
        };
        let control = RoomScopedControlAction::space_updated(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// Plan slice S1: `author`'s pin of `app` in `channel`.
    fn set_channel_app(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        app: RoomChannelAppSetAction,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let control = RoomScopedControlAction::channel_app_set(&app).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    /// Soundboard design 2.3: `author`'s add of a sound named `name`, with
    /// no emoji, whose clip names the blob hash `[blob; 32]`.
    fn add_sound(
        &mut self,
        author: usize,
        name: &str,
        blob: u8,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = hub_core::room_scoped_control::RoomSpaceSoundAddedAction {
            version: WireVersion::new(),
            name: sound_name(name),
            emoji: None,
            clip: sound_clip(blob),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_sound_added(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `author`'s rename of `sound` to `name` with `emoji`.
    fn update_sound(
        &mut self,
        author: usize,
        sound: RoomOperationId,
        name: &str,
        emoji: Option<&str>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = hub_core::room_scoped_control::RoomSpaceSoundUpdatedAction {
            version: WireVersion::new(),
            sound_id: sound,
            name: sound_name(name),
            emoji: emoji.map(sound_emoji),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_sound_updated(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `author`'s removal of `sound`.
    fn remove_sound(
        &mut self,
        author: usize,
        sound: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = hub_core::room_scoped_control::RoomSpaceSoundRemovedAction {
            version: WireVersion::new(),
            sound_id: sound,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_sound_removed(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// "My sounds": `author`'s setting of whether members may play their own
    /// sounds.
    fn set_personal_sounds(
        &mut self,
        author: usize,
        allowed: bool,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = hub_core::room_scoped_control::SpacePersonalSoundsSet {
            version: WireVersion::new(),
            allowed,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::space_personal_sounds_set(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// [`Self::create_channel`] shown with `icon` (test round 1, T10).
    fn create_channel_with_icon(
        &mut self,
        author: usize,
        icon: Option<RoomIconId>,
    ) -> (RoomChannelId, RoomOperationId) {
        self.create_channel_marked(author, icon, false)
    }

    /// Review M2: a text channel `author` creates marked as the Space's
    /// expressions channel, and the creation's id.
    fn create_expressions_channel(&mut self, author: usize) -> (RoomChannelId, RoomOperationId) {
        self.create_channel_marked(author, None, true)
    }

    /// A text channel shown with `icon`, marked as the expressions channel
    /// when `expressions` is set.
    fn create_channel_marked(
        &mut self,
        author: usize,
        icon: Option<RoomIconId>,
        expressions: bool,
    ) -> (RoomChannelId, RoomOperationId) {
        self.tick();
        let channel = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: self.builder.room,
            nonce: self.builder.nonce(),
        };
        let channel_id = derive_room_channel_id(&channel).unwrap();
        let action = RoomChannelCreatedAction {
            version: WireVersion::new(),
            kind: RoomChannelCreatedKind::GENESIS,
            channel_type: RoomChannelType::TEXT,
            channel,
            name: RoomChannelName::new("general".to_string()).unwrap(),
            icon,
            ext: hub_core::room_scoped_control::RoomChannelCreatedExt {
                expressions: expressions.then_some(()),
                ..Default::default()
            },
        };
        let control = RoomScopedControlAction::channel_created(&action).unwrap();
        let draft = Draft {
            scope: super::channel_scope(self.builder.room, channel_id),
            authority: super::space_authority(self.builder.room),
            kind: RoomOperationKind::GOVERNANCE,
            payload: governance_payload(&control),
            parents: Vec::new(),
            name_heads: false,
        };
        let creation = self.sign(author, draft, Vec::new(), None);
        (channel_id, creation)
    }

    fn channel_record(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        control: &RoomScopedControlAction,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        let draft = self.builder.channel_draft(channel, control);
        self.sign(author, draft, parents, None)
    }

    fn grant(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        grantee: RoomChannelAccessGrantee,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee,
            history: RoomHistoryEntitlement::ALL_RETAINED,
            mode: RoomChannelAccessMode::READ_WRITE,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_access_granted(&action).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    fn rename_channel(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new(format!("renamed {}", self.builder.step)).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_updated(&action).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    /// `author`'s update of `channel` setting its icon to `icon`, or
    /// clearing it with `None` (test round 1, T10).
    fn set_channel_icon(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        icon: Option<RoomIconId>,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: None,
            topic: None,
            icon: Some(icon),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::channel_updated(&action).unwrap();
        self.channel_record(author, channel, &control, parents)
    }

    fn define_role(
        &mut self,
        author: usize,
        permissions: RoomPermissions,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.define_role_with(author, permissions, Look::default(), parents)
    }

    /// [`Self::define_role`] with the role's `look` (test round 1, T10).
    fn define_role_with(
        &mut self,
        author: usize,
        permissions: RoomPermissions,
        look: Look,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new(format!("Role {}", self.builder.step)).unwrap(),
            permissions,
            color: look.color,
            badge: look.badge,
            hoist: look.hoist,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_defined(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn assign(
        &mut self,
        author: usize,
        role: RoomOperationId,
        subject: AccountId,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role,
            subject_account_id: subject,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_assigned(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn unassign(
        &mut self,
        author: usize,
        assignment: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomRoleUnassignedAction {
            version: WireVersion::new(),
            assignment_operation_id: assignment,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_unassigned(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn delete_role(
        &mut self,
        author: usize,
        role: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id: role,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_deleted(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn update_role(
        &mut self,
        author: usize,
        role: RoomOperationId,
        permissions: RoomPermissions,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.update_role_with(author, role, permissions, Look::default(), parents)
    }

    /// [`Self::update_role`] with the role's new `look` (test round 1, T10).
    fn update_role_with(
        &mut self,
        author: usize,
        role: RoomOperationId,
        permissions: RoomPermissions,
        look: Look,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomRoleUpdatedAction {
            version: WireVersion::new(),
            role_id: role,
            name: RoomChannelName::new(format!("Role {}", self.builder.step)).unwrap(),
            permissions,
            color: look.color,
            badge: look.badge,
            hoist: look.hoist,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::role_updated(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn appoint(
        &mut self,
        author: usize,
        subject: AccountId,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id: subject,
            subject_membership_operation_id: membership,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::admin_appointed(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    fn remove_admin(
        &mut self,
        author: usize,
        appointment: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomAdminRemovedAction {
            version: WireVersion::new(),
            appointment_operation_id: appointment,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::admin_removed(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `author`'s offer of the Space to `subject` under its incarnation
    /// `membership` (ADR 0063).
    fn offer(
        &mut self,
        author: usize,
        subject: AccountId,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomOwnershipOfferedAction {
            version: WireVersion::new(),
            new_owner_account_id: subject,
            new_owner_membership_operation_id: membership,
            account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_offered(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `author`'s acceptance of `offer` (ADR 0063), naming the offer among
    /// its parents.
    fn accept_offer(
        &mut self,
        author: usize,
        offer: RoomOperationId,
        mut parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        if !parents.contains(&offer) {
            parents.push(offer);
        }
        let action = RoomOwnershipAcceptedAction {
            version: WireVersion::new(),
            offer_operation_id: offer,
            account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_accepted(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// [`Self::accept_offer`] dated at `at` rather than the story's clock.
    fn accept_offer_at(
        &mut self,
        author: usize,
        offer: RoomOperationId,
        parents: Vec<RoomOperationId>,
        at: u64,
    ) -> RoomOperationId {
        // The story clock runs at `1_000 + step / 2`, and `accept_offer`
        // ticks once before it signs.
        let step = self.builder.step;
        self.builder.step = usize::try_from((at - 1_000) * 2 - 2).expect("a story date");
        let acceptance = self.accept_offer(author, offer, parents);
        self.builder.step = step + 2;
        acceptance
    }

    /// `author`'s close of `offer` (ADR 0063).
    fn close_offer(
        &mut self,
        author: usize,
        offer: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        self.tick();
        let action = RoomOwnershipOfferClosedAction {
            version: WireVersion::new(),
            offer_operation_id: offer,
            account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::ownership_offer_closed(&action).unwrap();
        self.space_record(author, &control, parents)
    }

    /// `author`'s offer of the Space to `subject`, accepted at once by the
    /// device `heir` of the subject: the handover (ADR 0063). Returns the
    /// acceptance, the new owner's ownership record.
    fn hand_over(
        &mut self,
        author: usize,
        heir: usize,
        subject: AccountId,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
    ) -> RoomOperationId {
        let offer = self.offer(author, subject, membership, parents);
        self.accept_offer(heir, offer, vec![offer])
    }

    /// The history's records with their derived headers.
    fn inputs(&self) -> Vec<GovernanceInput> {
        let state = reduce_scoped_space(self.room(), self.history()).unwrap();
        derive(self.history(), &state).inputs
    }
}

/// The default member mask of the scenario tests: members invite, kick and
/// manage channels.
fn member_bits() -> RoomPermissions {
    RoomPermissions::VIEW_CHANNEL
        .union(RoomPermissions::SEND_MESSAGE)
        .union(RoomPermissions::INVITE)
        .union(RoomPermissions::KICK)
        .union(RoomPermissions::MANAGE_CHANNELS)
}

/// The member mask of the ROOM-D01 tests: a current reader without the
/// `manage_channels` bit a rotation used to require.
fn reader_bits() -> RoomPermissions {
    RoomPermissions::VIEW_CHANNEL
        .union(RoomPermissions::SEND_MESSAGE)
        .union(RoomPermissions::INVITE)
}

fn verdict(evaluator: &GovernanceEvaluator, operation_id: RoomOperationId) -> GovernanceVerdict {
    evaluator
        .verdict(operation_id)
        .cloned()
        .expect("every record of the story is stored")
}

fn verdicts(evaluator: &GovernanceEvaluator) -> Vec<(RoomOperationId, GovernanceVerdict)> {
    evaluator
        .verdicts()
        .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
        .collect()
}

fn no_effect(reason: ScopedRejectReason) -> GovernanceVerdict {
    GovernanceVerdict::NoEffect(reason)
}

/// MEMBER (devices 2 and 3) and THIRD (device 4) join through the owner's
/// invites, each acceptance naming its invite. Returns the acceptances.
fn join_both(story: &mut Story<'_>) -> (RoomOperationId, RoomOperationId) {
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite_third = story.invite(0, THIRD, vec![member]);
    let third = story.accept(4, invite_third, vec![invite_third, member]);
    (member, third)
}

/// Design test 12 (ADR 0055 plan slice S46k, erratum E2): a record a
/// kicked member forges below the kick's frontier -- a fork at a sequence
/// the kick's author had seen -- is no ancestor of what the kick holds, so
/// it has no effect, where a sequence cutoff would keep it.
#[test]
fn forged_record_below_a_frontier_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 12, member_bits());
    let (member, _) = join_both(&mut story);
    let first = story.invite(2, THIRD, vec![]);
    let second = story.invite(2, THIRD, vec![]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![second],
    );
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let second_seq = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == second)
        .unwrap()
        .unsigned
        .id_body
        .author_seq;
    let forged = story.sign(2, draft, vec![], Some((second_seq, Some(first))));
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, second), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, forged),
        no_effect(ScopedRejectReason::AfterDenialCutoff)
    );
}

/// Design test 12 (ADR 0055 design section 3.1.3): a record that leaves out
/// a head it saw is only concurrent with it. A second access grant to one
/// grantee superseding the first is a duplicate, stored without effect;
/// one that omits it, with the first still in its causal past, is
/// concurrent and stands.
#[test]
fn omitted_head_only_makes_a_record_concurrent() {
    let cast = cast();
    let mut story = Story::new(&cast, 14, member_bits());
    let (member, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: MEMBER,
        membership_operation_id: member,
    };
    let first = story.grant(0, channel, grantee, vec![creation]);
    let naming = story.grant(0, channel, grantee, vec![first]);
    let omitting = story.grant(1, channel, grantee, vec![first]);
    let mut inputs = story.inputs();
    let input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == omitting)
        .unwrap();
    let write = &input.header.writes.as_slice()[0];
    let omitted = SubjectWrite {
        subject: write.subject,
        supersedes: BoundedVec::new(Vec::new()).unwrap(),
    };
    input.header.writes = BoundedVec::new(vec![omitted]).unwrap();
    let evaluator = evaluate(&inputs);
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, naming),
        no_effect(ScopedRejectReason::ChannelAccessAlreadyGranted)
    );
    assert_eq!(verdict(&evaluator, omitting), GovernanceVerdict::Effective);
}

/// Design test 12 (erratum E2): a governance chain is continuous -- a
/// record whose previous operation is not its own chain's operation at
/// `author_seq - 1` is rejected, whether it skips positions or names another
/// device's chain.
#[test]
fn governance_chain_gap_is_rejected() {
    let cast = cast();
    let mut story = Story::new(&cast, 15, member_bits());
    let genesis = story.genesis;
    let first = story.invite(0, MEMBER, vec![genesis]);
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let gap = story.sign(0, draft, vec![], Some((5, Some(first))));
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: MEMBER,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let other_chain = story.sign(1, draft, vec![], Some((3, Some(first))));
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    for rejected in [gap, other_chain] {
        assert_eq!(
            verdict(&evaluator, rejected),
            GovernanceVerdict::Reject(GovernanceRejectReason::ChainGap)
        );
    }
}

/// Design test 12 (ADR 0055 design section 3.1.10, erratum E6): a kicked
/// member's chain stores at most [`REMOVED_CHAIN_BOUND`] records above the
/// kick's frontier, one by one as they arrive; its rejoin lifts the bound.
#[test]
fn removed_member_governance_above_the_bound_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 17, member_bits());
    let (member, _) = join_both(&mut story);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member],
    );
    let mut above = Vec::new();
    for _ in 0..=REMOVED_CHAIN_BOUND {
        above.push(story.invite(2, THIRD, vec![]));
    }
    let rejoin_invite = story.invite(0, MEMBER, vec![kick]);
    let rejoin = story.accept(3, rejoin_invite, vec![rejoin_invite]);
    let inputs = story.inputs();
    let above_ids: BTreeSet<RoomOperationId> = above.iter().copied().collect();
    let (early, later): (Vec<GovernanceInput>, Vec<GovernanceInput>) =
        inputs.into_iter().partition(|input| {
            let operation_id = input.operation.unsigned.operation_id;
            !above_ids.contains(&operation_id)
                && operation_id != rejoin_invite
                && operation_id != rejoin
        });
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    assert!(evaluator.insert(early).refused.is_empty());
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    let by_id: BTreeMap<RoomOperationId, GovernanceInput> = later
        .into_iter()
        .map(|input| (input.operation.unsigned.operation_id, input))
        .collect();
    for (index, operation_id) in above.iter().enumerate() {
        let report = evaluator.insert(vec![by_id[operation_id].clone()]);
        if index < REMOVED_CHAIN_BOUND {
            assert!(report.refused.is_empty(), "record {index} refused");
            assert_eq!(
                verdict(&evaluator, *operation_id),
                no_effect(ScopedRejectReason::AfterDenialCutoff)
            );
        } else {
            assert_eq!(
                report.refused,
                vec![(*operation_id, GovernanceRefusal::StoreBound)]
            );
        }
    }
    let refused = above[REMOVED_CHAIN_BOUND];
    let report = evaluator.insert(vec![by_id[&rejoin_invite].clone(), by_id[&rejoin].clone()]);
    assert!(report.refused.is_empty());
    assert_eq!(verdict(&evaluator, rejoin), GovernanceVerdict::Effective);
    let report = evaluator.insert(vec![by_id[&refused].clone()]);
    assert!(report.refused.is_empty(), "the rejoin lifts the bound");
}

/// The future-dated wait (ADR 0055 design section 3.1.6, erratum E13): a
/// record dated more than five minutes ahead of the supplied clock waits,
/// so does a record resting on it, and both are judged once the clock
/// catches up.
#[test]
fn future_dated_record_waits_for_the_clock() {
    let cast = cast();
    let mut story = Story::new(&cast, 18, member_bits());
    let genesis = story.genesis;
    let early = story.invite(0, MEMBER, vec![genesis]);
    story.builder.step += 1_000_000;
    let late = story.invite(0, THIRD, vec![early]);
    let after = story.invite(1, THIRD, vec![late]);
    let inputs = story.inputs();
    let late_ms = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == late)
        .unwrap()
        .unsigned
        .id_body
        .created_at_ms;
    let mut evaluator = GovernanceEvaluator::new(story.room(), late_ms - FUTURE_DATED_MS - 1);
    assert!(evaluator.insert(inputs).refused.is_empty());
    assert_eq!(verdict(&evaluator, early), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, late),
        GovernanceVerdict::Pending(GovernanceWait::FutureDated)
    );
    assert!(matches!(
        verdict(&evaluator, after),
        GovernanceVerdict::Pending(_)
    ));
    let changed = evaluator.set_now(late_ms);
    assert!(changed.contains(&late) && changed.contains(&after));
    assert_eq!(verdict(&evaluator, late), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
}

/// Regression B1 of the r4 check (erratum E1): a device that forks its own
/// chain voids nothing by that alone -- the invite it signed before the
/// fork stays valid, and so does the join through it.
#[test]
fn forked_old_invite_stays_valid() {
    let cast = cast();
    let mut story = Story::new(&cast, 21, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let after_invite = story.next(0, &story.space());
    let fork_a = story.invite(0, THIRD, vec![]);
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let fork_b = story.sign(0, draft, vec![], Some(after_invite));
    let joined = story.accept(2, invite, vec![invite, fork_b]);
    let evaluator = evaluate(&story.inputs());
    for record in [invite, fork_a, fork_b, joined] {
        assert_eq!(verdict(&evaluator, record), GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), Some(joined));
}

/// Regression B3 of the r4 check (erratum E3): a role deletion concurrent
/// with an unassignment of one of the role's holders gets the same
/// frontier and verdict whatever arrived first, since its chain set comes
/// from its causal past alone.
#[test]
fn role_deletion_frontier_ignores_admission_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 23, member_bits());
    let (member, third) = join_both(&mut story);
    let role = story.define_role(0, RoomPermissions::BAN, vec![third]);
    let to_member = story.assign(0, role, MEMBER, member, vec![role, member]);
    let to_third = story.assign(0, role, THIRD, third, vec![role, third, to_member]);
    let unassignment = story.unassign(0, to_member, vec![to_third]);
    let deletion = story.delete_role(1, role, vec![to_third]);
    let inputs = story.inputs();
    let expected = evaluate(&inputs);
    let frontier = expected.frontier(deletion).cloned().unwrap();
    assert_eq!(verdict(&expected, deletion), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&expected, unassignment),
        GovernanceVerdict::Effective
    );
    let late: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id == unassignment)
        .cloned()
        .collect();
    let early: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id != unassignment)
        .cloned()
        .collect();
    let mut deletion_first = GovernanceEvaluator::new(story.room(), NOW_MS);
    deletion_first.insert(early);
    deletion_first.insert(late);
    assert_eq!(deletion_first.frontier(deletion), Some(&frontier));
    assert!(outcome(&deletion_first) == outcome(&expected));
    let mut rng = SplitMix64(23);
    for _ in 0..4 {
        let shuffled = evaluate_shuffled(&inputs, &mut rng);
        assert_eq!(shuffled.frontier(deletion), Some(&frontier));
    }
}

/// Test round 1, T10: a channel shows the icon its creation names until an
/// update sets or clears it; a rename, which names no icon, keeps it, as the
/// icon is a field of its own. The fold resolves the same icon.
#[test]
fn a_channel_keeps_its_icon_until_an_update_sets_or_clears_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 32, member_bits());
    let icon = |id: &str| Some(RoomIconId::new(id.to_string()).unwrap());
    let (channel, creation) = story.create_channel_with_icon(0, icon("crossed-swords"));
    let icon_of = |story: &Story<'_>| {
        let evaluator = evaluate(&story.inputs());
        let governed = evaluator.state().channel(channel).unwrap().icon.clone();
        let folded = reduce_scoped_space(story.room(), story.history())
            .unwrap()
            .channel(channel)
            .unwrap()
            .icon
            .clone();
        assert_eq!(governed, folded);
        governed
    };
    assert_eq!(icon_of(&story), icon("crossed-swords"));

    let renamed = story.rename_channel(0, channel, vec![creation]);
    assert_eq!(icon_of(&story), icon("crossed-swords"));
    let crowned = story.set_channel_icon(0, channel, icon("crown"), vec![renamed]);
    assert_eq!(icon_of(&story), icon("crown"));
    let cleared = story.set_channel_icon(0, channel, None, vec![crowned]);
    assert_eq!(icon_of(&story), None);
    let evaluator = evaluate(&story.inputs());
    for record in [renamed, crowned, cleared] {
        assert_eq!(verdict(&evaluator, record), GovernanceVerdict::Effective);
    }
    assert!(
        evaluator
            .state()
            .channel(channel)
            .unwrap()
            .name
            .as_str()
            .starts_with("renamed ")
    );
}

/// Test round 1, T10: a role's colour, badge and hoist are what the write
/// naming it states -- of its definition and the updates no other one
/// follows, the one with the greatest `(created_at_ms, operation_id)` --
/// all three together: a definition and an update each set them, and an
/// update leaving one out clears it rather than keeping the one before. The
/// fold resolves the same look.
#[test]
fn a_role_takes_its_look_from_the_write_that_names_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 31, member_bits());
    let genesis = story.genesis;
    let kick = RoomPermissions::KICK;
    let styled = Look {
        color: Some(RoomRoleColor::new(0x3498DB).unwrap()),
        badge: Some(RoomIconId::new("crossed-swords".to_string()).unwrap()),
        hoist: true,
    };
    let role = story.define_role_with(0, kick, styled.clone(), vec![genesis]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, role), GovernanceVerdict::Effective);
    assert_eq!(Look::of(&evaluator, role), styled);

    let recoloured = Look {
        color: Some(RoomRoleColor::new(0xE74C3C).unwrap()),
        ..styled.clone()
    };
    let update = story.update_role_with(0, role, kick, recoloured.clone(), vec![role]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, update), GovernanceVerdict::Effective);
    assert_eq!(Look::of(&evaluator, role), recoloured);

    // A badge alone clears the colour and the hoist the update before set.
    let badge_only = Look {
        badge: Some(RoomIconId::new("crown".to_string()).unwrap()),
        ..Look::default()
    };
    let rebadged = story.update_role_with(0, role, kick, badge_only.clone(), vec![update]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, rebadged), GovernanceVerdict::Effective);
    assert_eq!(Look::of(&evaluator, role), badge_only);

    let cleared = story.update_role(0, role, kick, vec![rebadged]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, cleared), GovernanceVerdict::Effective);
    assert_eq!(Look::of(&evaluator, role), Look::default());
    let named = evaluator.state().role(role).unwrap();
    assert_eq!(named.permissions, kick);

    let folded = reduce_scoped_space(story.room(), story.history())
        .unwrap()
        .role(role)
        .unwrap();
    assert_eq!(folded, named);
}

/// Regression M2 of the r4 check (erratum E5): two members kicking each
/// other concurrently stand equal, so neither kick stands. Today's fold
/// keeps whichever its canonical order admits first (`Difference::Ranked`).
#[test]
fn peers_kicking_each_other_are_both_void() {
    let cast = cast();
    let mut story = Story::new(&cast, 25, member_bits());
    let (member, third) = join_both(&mut story);
    let kick_third = story.deny(
        2,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![member, third],
    );
    let kick_member = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, third],
    );
    let evaluator = evaluate(&story.inputs());
    for kick in [kick_third, kick_member] {
        assert_eq!(
            verdict(&evaluator, kick),
            no_effect(ScopedRejectReason::AfterDenialCutoff)
        );
        assert_eq!(evaluator.cut_component_size(kick), 2);
    }
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert_eq!(evaluator.membership(THIRD), Some(third));
}

/// Regression M5 of the r4 check (erratum E8): an acceptance beats a
/// cancellation of its invite outside its own causal past, and a
/// cancellation after the acceptance has no effect.
#[test]
fn acceptance_beats_a_later_cancellation() {
    let cast = cast();
    let mut story = Story::new(&cast, 26, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let accepted = story.accept(2, invite, vec![invite]);
    let concurrent = story.cancel(1, invite, vec![invite]);
    let after = story.cancel(0, invite, vec![accepted]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, accepted), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, concurrent),
        no_effect(ScopedRejectReason::TargetInviteAlreadyAccepted)
    );
    assert_eq!(
        verdict(&evaluator, after),
        no_effect(ScopedRejectReason::TargetInviteAlreadyAccepted)
    );
    assert_eq!(evaluator.membership(MEMBER), Some(accepted));
}

/// Regression m1 of the r4 check (erratum E9): a leave is a loss of its
/// own author's incarnation, which it never judges itself by, so it
/// stands, and ends the membership.
#[test]
fn leave_does_not_judge_itself() {
    let cast = cast();
    let mut story = Story::new(&cast, 27, member_bits());
    let (member, _) = join_both(&mut story);
    let leave = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![member],
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, leave), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), None);
}

/// Design test 12 (erratum E6) for an author kicked, rejoined and kicked
/// again: the store bound counts from the frontier of the kick that took
/// its latest incarnation, so every record the second kick had seen stays
/// below the floor, and exactly [`REMOVED_CHAIN_BOUND`] records above it
/// are stored.
#[test]
fn removal_floor_follows_the_latest_incarnation() {
    let cast = cast();
    let mut story = Story::new(&cast, 28, member_bits());
    let (member, _) = join_both(&mut story);
    let first_kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member],
    );
    let invite = story.invite(0, MEMBER, vec![first_kick]);
    let rejoin = story.accept(2, invite, vec![invite]);
    let mut seen = Vec::new();
    for _ in 0..10 {
        seen.push(story.invite(2, THIRD, vec![]));
    }
    let second_kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(rejoin),
        vec![seen[seen.len() - 1]],
    );
    let mut above = Vec::new();
    for _ in 0..=REMOVED_CHAIN_BOUND {
        above.push(story.invite(2, THIRD, vec![]));
    }
    let above_ids: BTreeSet<RoomOperationId> = above.iter().copied().collect();
    let (early, later): (Vec<GovernanceInput>, Vec<GovernanceInput>) = story
        .inputs()
        .into_iter()
        .partition(|input| !above_ids.contains(&input.operation.unsigned.operation_id));
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    assert!(evaluator.insert(early).refused.is_empty());
    for record in [rejoin, second_kick] {
        assert_eq!(verdict(&evaluator, record), GovernanceVerdict::Effective);
    }
    let by_id: BTreeMap<RoomOperationId, GovernanceInput> = later
        .into_iter()
        .map(|input| (input.operation.unsigned.operation_id, input))
        .collect();
    for (index, operation_id) in above.iter().enumerate() {
        let report = evaluator.insert(vec![by_id[operation_id].clone()]);
        if index < REMOVED_CHAIN_BOUND {
            assert!(report.refused.is_empty(), "record {index} refused");
        } else {
            assert_eq!(
                report.refused,
                vec![(*operation_id, GovernanceRefusal::StoreBound)]
            );
        }
    }
}

/// Compares the production judgment with the independent fold oracle.
fn assert_verdict_matches_fold(
    evaluator: &GovernanceEvaluator,
    state: &ScopedSpaceState,
    operation: RoomOperationId,
    expected: GovernanceVerdict,
) {
    assert_eq!(verdict(evaluator, operation), expected);
    match expected {
        GovernanceVerdict::Effective => assert!(state.is_effective(operation)),
        GovernanceVerdict::NoEffect(reason) => {
            assert_eq!(state.ineffective_reason(operation), Some(&reason));
        }
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason)) => {
            assert_eq!(state.rejection_reason(operation), Some(&reason));
        }
        _ => panic!("unexpected fixture verdict"),
    }
}

#[test]
fn owner_and_admin_roles_survive_admin_demotion() {
    let cast = cast();
    let mut story = Story::new(&cast, 540, member_bits());
    let (member, third) = join_both(&mut story);
    let look = Look {
        color: Some(RoomRoleColor::new(0xE74C3C).unwrap()),
        badge: Some(RoomIconId::new("crown".to_string()).unwrap()),
        hoist: true,
    };
    let role = story.define_role_with(0, RoomPermissions::BAN, look.clone(), vec![third]);
    let owner_role = story.assign(0, role, OWNER, story.genesis, vec![role]);
    let appointment = story.appoint(0, MEMBER, member, vec![owner_role]);
    let admin_role = story.assign(2, role, MEMBER, member, vec![appointment, role]);
    let removal = story.remove_admin(0, appointment, vec![admin_role]);
    let evaluator = assert_order_independent(&story, 540);
    let state = fold(&story);
    for operation in [role, owner_role, appointment, admin_role, removal] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    assert_eq!(
        evaluator.state().member_roles(OWNER),
        BTreeSet::from([role])
    );
    assert_eq!(
        evaluator.state().member_roles(MEMBER),
        BTreeSet::from([role])
    );
    assert!(!evaluator.state().is_admin(MEMBER));
    assert_eq!(
        evaluator.permission_of(OWNER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    assert_eq!(
        evaluator.permission_of(MEMBER),
        Some(member_bits().union(RoomPermissions::BAN))
    );
    assert_eq!(Look::of(&evaluator, role), look);
    assert_eq!(state.member_roles(MEMBER), BTreeSet::from([role]));
    assert_eq!(state.permission_of(MEMBER), evaluator.permission_of(MEMBER));
}

#[test]
fn role_subject_hierarchy_uses_admin_class_not_a_full_mask() {
    let cast = cast();
    let mut story = Story::new(&cast, 541, member_bits());
    let (member, third) = join_both(&mut story);
    let all = story.define_role(0, RoomPermissions::ALL_ASSIGNABLE, vec![third]);
    let full_mask = story.assign(0, all, MEMBER, member, vec![all]);
    let role = story.define_role(0, RoomPermissions::BAN, vec![full_mask]);
    let owner_role = story.assign(0, role, OWNER, story.genesis, vec![role]);
    let target_admin = story.appoint(0, THIRD, third, vec![owner_role]);
    let target_role = story.assign(0, role, THIRD, third, vec![target_admin]);
    let member_assigns_admin = story.assign(2, role, THIRD, third, vec![target_role, full_mask]);
    let member_removes_admin = story.unassign(2, target_role, vec![member_assigns_admin]);
    let member_assigns_owner =
        story.assign(2, role, OWNER, story.genesis, vec![member_removes_admin]);
    let member_removes_owner = story.unassign(2, owner_role, vec![member_assigns_owner]);
    let issuer_admin = story.appoint(0, MEMBER, member, vec![member_removes_owner]);
    let admin_assigns_admin = story.assign(2, role, THIRD, third, vec![issuer_admin]);
    let admin_assigns_owner =
        story.assign(2, role, OWNER, story.genesis, vec![admin_assigns_admin]);
    let admin_removes_admin = story.unassign(2, target_role, vec![admin_assigns_owner]);
    let admin_removes_owner = story.unassign(2, owner_role, vec![admin_removes_admin]);
    let owner_removes_owner = story.unassign(0, owner_role, vec![admin_removes_owner]);
    let evaluator = assert_order_independent(&story, 541);
    let state = fold(&story);
    for operation in [
        member_assigns_admin,
        member_removes_admin,
        member_assigns_owner,
        member_removes_owner,
        admin_assigns_owner,
        admin_removes_owner,
    ] {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            operation,
            no_effect(ScopedRejectReason::PrivilegedSubject),
        );
    }
    for operation in [
        admin_assigns_admin,
        admin_removes_admin,
        owner_removes_owner,
    ] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    // A malicious full-mask manager cannot hide the target's known Admin
    // class by dropping an optional read from an otherwise valid header.
    let mut inputs = story.inputs();
    for operation in [member_assigns_admin, member_removes_admin] {
        let input = inputs
            .iter_mut()
            .find(|input| input.operation.unsigned.operation_id == operation)
            .unwrap();
        input.header.reads = BoundedVec::new(
            input
                .header
                .reads
                .as_slice()
                .iter()
                .filter(|read| !matches!(read.subject, SubjectKey::Admin(_)))
                .cloned()
                .collect(),
        )
        .unwrap();
    }
    for reversed in [false, true] {
        if reversed {
            inputs.reverse();
        }
        let evaluator = evaluate(&inputs);
        for operation in [member_assigns_admin, member_removes_admin] {
            assert_eq!(
                verdict(&evaluator, operation),
                no_effect(ScopedRejectReason::PrivilegedSubject)
            );
        }
    }
}

/// MEMBER, holding only `kick`, `ban` and `delete_others_messages` through a
/// role, kicks, bans and purges THIRD, an appointed Admin. Returns the story,
/// the role's assignment, THIRD's join and the three attacks.
fn moderation_of_an_admin(
    cast: &[Author],
) -> (
    Story<'_>,
    RoomOperationId,
    RoomOperationId,
    [RoomOperationId; 3],
) {
    let bits = member_bits().difference(RoomPermissions::KICK);
    let mut story = Story::new(cast, 9101, bits);
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, THIRD, third, vec![member, third]);
    let moderator = RoomPermissions::KICK
        .union(RoomPermissions::BAN)
        .union(RoomPermissions::DELETE_OTHERS_MESSAGES);
    let role = story.define_role(0, moderator, vec![appointment]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role]);
    let kick = story.deny(
        2,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![assignment],
    );
    let ban = story.deny(
        2,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        THIRD,
        None,
        vec![assignment],
    );
    let purge = purge_record(&mut story, 2, THIRD, vec![assignment]);
    (story, assignment, third, [kick, ban, purge])
}

/// Security hunt 2026-11-12, #1: a moderator holding only `kick`, `ban` and
/// `delete_others_messages` cannot kick, ban or purge an Admin, even from a
/// modified client that leaves the optional `ADMIN` read out of the header.
/// The Admin class is judged as for a role assignment: from what the record's
/// clock, frontier or causal past had seen. The fold agrees.
#[test]
fn a_moderator_cannot_deny_or_purge_an_admin_by_omitting_the_admin_read() {
    let cast = cast();
    let (story, assignment, third, attacks) = moderation_of_an_admin(&cast);
    let evaluator = assert_order_independent(&story, 9101);
    let state = fold(&story);
    assert_eq!(
        verdict(&evaluator, assignment),
        GovernanceVerdict::Effective
    );
    for attack in attacks {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            attack,
            no_effect(ScopedRejectReason::PrivilegedSubject),
        );
    }
    let mut inputs = story.inputs();
    for attack in attacks {
        let input = inputs
            .iter_mut()
            .find(|input| input.operation.unsigned.operation_id == attack)
            .unwrap();
        input.header.reads = BoundedVec::new(Vec::new()).unwrap();
    }
    for reversed in [false, true] {
        if reversed {
            inputs.reverse();
        }
        let evaluator = evaluate(&inputs);
        for attack in attacks {
            assert_eq!(
                verdict(&evaluator, attack),
                no_effect(ScopedRejectReason::PrivilegedSubject)
            );
        }
        assert_eq!(evaluator.membership(THIRD), Some(third));
    }
}

#[test]
fn self_assignment_and_held_role_update_use_only_current_held_bits() {
    let cast = cast();
    let mut story = Story::new(&cast, 542, member_bits());
    let (member, third) = join_both(&mut story);
    let manager_bits = RoomPermissions::MANAGE_ROLES.union(RoomPermissions::KICK);
    let managers = story.define_role(0, manager_bits, vec![third]);
    let management = story.assign(0, managers, MEMBER, member, vec![managers]);
    let bans = story.define_role(0, RoomPermissions::BAN, vec![management]);
    let source = story.assign(0, bans, MEMBER, member, vec![bans]);
    let target = story.define_role(0, RoomPermissions::BAN, vec![source]);
    let beyond_role = story.define_role(0, RoomPermissions::MANAGE_SPACE, vec![target]);
    let self_assignment = story.assign(2, target, MEMBER, member, vec![beyond_role, source]);
    let within_update = story.update_role(
        2,
        managers,
        manager_bits.union(RoomPermissions::BAN),
        vec![self_assignment],
    );
    let beyond_update = story.update_role(
        2,
        managers,
        manager_bits.union(RoomPermissions::MANAGE_SPACE),
        vec![within_update],
    );
    // A second member device uses the last effective role version, without
    // naming the ineffective beyond-bit update as its authority.
    let beyond_assignment = story.assign(
        3,
        beyond_role,
        MEMBER,
        member,
        vec![beyond_role, within_update],
    );
    let no_management = story.assign(4, target, THIRD, third, vec![target, beyond_assignment]);
    let evaluator = assert_order_independent(&story, 542);
    let state = fold(&story);
    for operation in [self_assignment, within_update] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    for (operation, label) in [
        (beyond_update, "beyond update"),
        (beyond_assignment, "beyond assignment"),
    ] {
        assert_eq!(
            verdict(&evaluator, operation),
            no_effect(ScopedRejectReason::RoleGrantExceedsAuthor),
            "{label}"
        );
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            operation,
            no_effect(ScopedRejectReason::RoleGrantExceedsAuthor),
        );
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        no_management,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::RolePermissionDenied,
        )),
    );
}

/// Hostile audit GV-2: removal is bounded like a grant. A helper holding only
/// `manage_roles` cannot delete a role carrying a bit it lacks, reduce that
/// role's mask, or unassign that role from a moderator; within its own bits it
/// still can, and the owner always can.
#[test]
fn role_removal_needs_every_bit_the_role_carries() {
    let cast = cast();
    let mut story = Story::new(&cast, 545, member_bits());
    let (member, third) = join_both(&mut story);
    let helpers = story.define_role(0, RoomPermissions::MANAGE_ROLES, vec![third]);
    let helper = story.assign(0, helpers, MEMBER, member, vec![helpers]);
    let moderators = story.define_role(0, RoomPermissions::BAN, vec![helper]);
    let moderator = story.assign(0, moderators, THIRD, third, vec![moderators]);
    let cosmetic = story.define_role(0, RoomPermissions::NONE, vec![moderator]);
    let worn = story.assign(0, cosmetic, THIRD, third, vec![cosmetic]);
    // The helper's three attacks on the moderator role, each seeing all of it.
    let reduce = story.update_role(2, moderators, RoomPermissions::NONE, vec![worn]);
    let unassign = story.unassign(2, moderator, vec![reduce]);
    let delete = story.delete_role(2, moderators, vec![unassign]);
    // Within its own bits the helper still manages the cosmetic role.
    let cosmetic_off = story.unassign(2, worn, vec![delete]);
    let cosmetic_gone = story.delete_role(2, cosmetic, vec![cosmetic_off]);
    let evaluator = assert_order_independent(&story, 545);
    let state = fold(&story);
    for (operation, label) in [
        (reduce, "reduce"),
        (unassign, "unassign"),
        (delete, "delete"),
    ] {
        assert_eq!(
            verdict(&evaluator, operation),
            no_effect(ScopedRejectReason::RoleGrantExceedsAuthor),
            "{label}"
        );
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            operation,
            no_effect(ScopedRejectReason::RoleGrantExceedsAuthor),
        );
    }
    for operation in [cosmetic_off, cosmetic_gone] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    assert!(
        evaluator
            .permission_of(THIRD)
            .unwrap()
            .contains(RoomPermissions::BAN)
    );
    // The owner is unaffected: its own removal of the moderator role stands.
    let owner_delete = story.delete_role(0, moderators, vec![cosmetic_gone]);
    let evaluator = assert_order_independent(&story, 545);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        owner_delete,
        GovernanceVerdict::Effective,
    );
    assert!(
        !evaluator
            .permission_of(THIRD)
            .unwrap()
            .contains(RoomPermissions::BAN)
    );
}

#[test]
fn concurrent_revocation_cuts_self_assignment_and_held_role_update() {
    let cast = cast();
    for update in [false, true] {
        let seed = 543 + u64::from(update);
        let mut story = Story::new(&cast, seed, member_bits());
        let (member, third) = join_both(&mut story);
        let manager_bits = RoomPermissions::MANAGE_ROLES.union(RoomPermissions::KICK);
        let managers = story.define_role(0, manager_bits, vec![third]);
        let management = story.assign(0, managers, MEMBER, member, vec![managers]);
        let bans = story.define_role(0, RoomPermissions::BAN, vec![management]);
        let source = story.assign(0, bans, MEMBER, member, vec![bans]);
        let target = story.define_role(0, RoomPermissions::BAN, vec![source]);
        let use_of_bit = if update {
            story.update_role(
                2,
                managers,
                manager_bits.union(RoomPermissions::BAN),
                vec![target],
            )
        } else {
            story.assign(2, target, MEMBER, member, vec![target])
        };
        // Another owner device revokes the only source of BAN without seeing
        // the self assignment/update; neither operation can keep the bit.
        let removal = story.unassign(1, source, vec![target]);
        let evaluator = assert_order_independent(&story, seed);
        let state = fold(&story);
        assert_verdict_matches_fold(&evaluator, &state, removal, GovernanceVerdict::Effective);
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            use_of_bit,
            // Management still stands; only the requested BAN bit was taken.
            no_effect(ScopedRejectReason::RoleGrantExceedsAuthor),
        );
        assert!(
            evaluator
                .permission_of(MEMBER)
                .unwrap()
                .contains(RoomPermissions::MANAGE_ROLES)
        );
        assert!(
            !evaluator
                .permission_of(MEMBER)
                .unwrap()
                .contains(RoomPermissions::BAN)
        );
    }
}

/// A role assignment to the kicked member that another owner device signed
/// without seeing the kick lies on a chain the kick's reduced frontier
/// (`Graph::reduce_frontier`) does not keep: it is judged exactly as
/// with the whole frontier and as the fold judges it, and the kicked member
/// holds nothing.
#[test]
fn a_concurrent_role_assignment_to_a_kicked_member_judges_as_with_the_whole_frontier() {
    let cast = cast();
    let mut story = Story::new(&cast, 547, member_bits());
    let (member, third) = join_both(&mut story);
    let role = story.define_role(1, RoomPermissions::PIN_MESSAGES, vec![third]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let assignment = story.assign(1, role, MEMBER, member, vec![role]);
    let evaluator = assert_order_independent(&story, 547);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, kick, GovernanceVerdict::Effective);
    let assigned = verdict(&evaluator, assignment);
    assert_verdict_matches_fold(&evaluator, &state, assignment, assigned.clone());
    assert!(evaluator.permission_of(MEMBER).is_none());
    let whole = crate::governance::with_whole_loss_frontiers(|| evaluate(&story.inputs()));
    assert_eq!(verdict(&whole, assignment), assigned);
    let kept = evaluator.frontier(kick).unwrap().chains().count();
    let all = whole.frontier(kick).unwrap().chains().count();
    assert!(kept < all, "the kick keeps {kept} of {all} chains");
}

/// The reduced loss frontiers judge every record of random mixed histories
/// (devices, roles, kicks, transfers) exactly as whole frontiers do.
#[test]
fn reduced_and_whole_loss_frontiers_give_the_same_verdicts() {
    let cast = cast();
    for (seed, transfers) in (1..=12)
        .map(|seed| (seed, false))
        .chain((1..=12).map(|seed| (seed, true)))
    {
        let (room, history) = random_mixed_history(&cast, seed, true, true, true, transfers, false);
        let state = reduce_scoped_space(room, &history).unwrap();
        let inputs = derive(&history, &state).inputs;
        let reduced = outcome(&evaluate(&inputs));
        let whole = crate::governance::with_whole_loss_frontiers(|| outcome(&evaluate(&inputs)));
        assert_eq!(reduced.0, whole.0, "seed {seed}: verdicts");
        assert_eq!(reduced.2, whole.2, "seed {seed}: cut components");
    }
}

#[test]
fn concurrent_admin_removal_cuts_class_even_when_role_keeps_every_bit() {
    let cast = cast();
    let mut story = Story::new(&cast, 545, member_bits());
    let (member, third) = join_both(&mut story);
    let all = story.define_role(0, RoomPermissions::ALL_ASSIGNABLE, vec![third]);
    let full_mask = story.assign(0, all, MEMBER, member, vec![all]);
    let target_admin = story.appoint(0, THIRD, third, vec![full_mask]);
    let issuer_admin = story.appoint(0, MEMBER, member, vec![target_admin]);
    let role = story.define_role(0, RoomPermissions::BAN, vec![issuer_admin]);
    let assignment = story.assign(2, role, THIRD, third, vec![role]);
    let removal = story.remove_admin(1, issuer_admin, vec![role]);
    let evaluator = assert_order_independent(&story, 545);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, removal, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        assignment,
        no_effect(ScopedRejectReason::PrivilegedSubject),
    );
    assert_eq!(
        evaluator.permission_of(MEMBER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    assert!(!evaluator.state().is_admin(MEMBER));
}

#[test]
fn unassignment_without_owner_read_is_valid_and_protects_transferred_owner() {
    let cast = cast();
    for transferred in [false, true] {
        let seed = 546 + u64::from(transferred);
        let mut story = Story::new(&cast, seed, member_bits());
        let (member, third) = join_both(&mut story);
        // Hostile audit GV-2: the manager holds every bit of the role it removes.
        let managers = story.define_role(
            0,
            RoomPermissions::MANAGE_ROLES.union(RoomPermissions::BAN),
            vec![third],
        );
        let manager = story.assign(0, managers, THIRD, third, vec![managers]);
        let role = story.define_role(0, RoomPermissions::BAN, vec![manager]);
        let target = story.assign(0, role, MEMBER, member, vec![role]);
        let parent = if transferred {
            story.hand_over(0, 2, MEMBER, member, vec![target])
        } else {
            target
        };
        let unassignment = story.unassign(4, target, vec![parent]);
        let mut inputs = story.inputs();
        let old = inputs
            .iter()
            .find(|input| input.operation.unsigned.operation_id == unassignment)
            .unwrap();
        assert!(
            old.header
                .reads
                .as_slice()
                .iter()
                .all(|read| read.subject != SubjectKey::SpaceField(SpaceField::Owner))
        );
        let expected = if transferred {
            no_effect(ScopedRejectReason::PrivilegedSubject)
        } else {
            GovernanceVerdict::Effective
        };
        let evaluator = evaluate(&inputs);
        assert_eq!(verdict(&evaluator, unassignment), expected);
        inputs.reverse();
        assert_eq!(verdict(&evaluate(&inputs), unassignment), expected);
        assert_verdict_matches_fold(&evaluator, &fold(&story), unassignment, expected);
    }
}

// ---- Plan slices S38 and S39: ownership transfer, and invites whose issuer
// lost the right to invite -------------------------------------------------

/// Evaluates `story` at once, and asserts that reversed and shuffled
/// insertion in random batch splits gives the same verdicts, frontiers and
/// cut components (design test 1 over one story).
fn assert_order_independent(story: &Story<'_>, seed: u64) -> GovernanceEvaluator {
    assert_order_independent_with(story, story.inputs(), seed)
}

/// [`assert_order_independent`] over explicitly derived inputs, for a test
/// whose header authority the fold cannot derive (a later handover naming an
/// acceptance that an earlier same-account fork makes concurrent).
fn assert_order_independent_with(
    story: &Story<'_>,
    inputs: Vec<GovernanceInput>,
    seed: u64,
) -> GovernanceEvaluator {
    let evaluator = evaluate(&inputs);
    let expected = outcome(&evaluator);
    let records = Records::of(story.history());
    let mut reversed = inputs.clone();
    reversed.reverse();
    let differing = outcome_differences(&records, &expected, &outcome(&evaluate(&reversed)));
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    let mut rng = SplitMix64(seed);
    for _ in 0..6 {
        let shuffled = outcome(&evaluate_shuffled(&inputs, &mut rng));
        let differing = outcome_differences(&records, &expected, &shuffled);
        assert!(differing.is_empty(), "{}", differing.join("\n"));
    }
    evaluator
}

/// The fold of `story`'s history.
fn fold(story: &Story<'_>) -> ScopedSpaceState {
    reduce_scoped_space(story.room(), story.history()).unwrap()
}

/// Plan slice S38: the owner hands the Space to a member, which becomes the
/// owner the evaluator and its view report, holding everything under the
/// incarnation the transfer names, while the founder stays a member of its
/// genesis with the default mask. The fold agrees.
#[test]
fn owner_transfers_the_space() {
    let cast = cast();
    let mut story = Story::new(&cast, 40, member_bits());
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let evaluator = assert_order_independent(&story, 40);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert_eq!(
        evaluator.permission_of(MEMBER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    assert_eq!(evaluator.membership(OWNER), Some(story.genesis));
    assert_eq!(evaluator.permission_of(OWNER), Some(member_bits()));
    assert_eq!(evaluator.snapshot().owner(), Some((MEMBER, member)));
    let state = fold(&story);
    assert!(state.is_effective(transfer));
    assert_eq!(state.owner_account_id(), Some(MEMBER));
    assert_eq!(state.permission_of(OWNER), Some(member_bits()));
}

/// ADR 0063: only the owner offers. A member naming its own incarnation
/// claims no ownership, so its offer is refused.
#[test]
fn non_owner_cannot_offer() {
    let cast = cast();
    let mut story = Story::new(&cast, 41, member_bits());
    let (_, third) = join_both(&mut story);
    let by_member = story.offer(2, THIRD, third, vec![third]);
    let evaluator = assert_order_independent(&story, 41);
    assert_eq!(
        verdict(&evaluator, by_member),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::OwnershipOfferNotOwner
        ))
    );
    assert_eq!(evaluator.owner(), Some(OWNER));
    let state = fold(&story);
    assert_eq!(
        state.rejection_reason(by_member),
        Some(&ScopedRejectReason::OwnershipOfferNotOwner)
    );
    assert_eq!(state.owner_account_id(), Some(OWNER));
}

/// ADR 0063 (design test T10): the heir must be a member at its
/// acceptance. An acceptance that had seen the heir kicked has no effect, in
/// the evaluator and in the fold, and the link is spent: nobody owns the
/// Space, the founder included (the fold, an oracle without disputes, keeps
/// its owner). A kick the acceptance had not seen meets the new owner
/// instead (see [`new_owner_cannot_be_denied`]).
#[test]
fn handover_to_a_non_member_fails() {
    let cast = cast();
    let mut story = Story::new(&cast, 42, member_bits());
    let (_, third) = join_both(&mut story);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![third],
    );
    let after_kick = story.hand_over(0, 4, THIRD, third, vec![kick]);
    let evaluator = assert_order_independent(&story, 42);
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, after_kick),
        no_effect(ScopedRejectReason::OwnershipTargetNotMember)
    );
    assert_eq!(evaluator.owner(), None);
    let state = fold(&story);
    assert_eq!(
        state.ineffective_reason(after_kick),
        Some(&ScopedRejectReason::OwnershipTargetNotMember)
    );
}

/// Plan slice S38: the new owner appoints an Admin; the old owner cannot,
/// whether after the transfer or concurrently with it. The fold agrees.
#[test]
fn new_owner_appoints_admins_and_the_old_one_cannot() {
    let cast = cast();
    let mut story = Story::new(&cast, 45, member_bits());
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let by_new = story.appoint(2, THIRD, third, vec![transfer]);
    let by_old = story.appoint(0, THIRD, third, vec![transfer]);
    let concurrent = story.appoint(1, THIRD, third, vec![third]);
    let evaluator = assert_order_independent(&story, 45);
    assert_eq!(verdict(&evaluator, by_new), GovernanceVerdict::Effective);
    for old in [by_old, concurrent] {
        assert_eq!(
            verdict(&evaluator, old),
            no_effect(ScopedRejectReason::AdminPermissionDenied)
        );
    }
    assert_eq!(
        evaluator.permission_of(THIRD),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    let state = fold(&story);
    assert!(state.is_effective(by_new));
    for old in [by_old, concurrent] {
        assert_eq!(
            state.ineffective_reason(old),
            Some(&ScopedRejectReason::AdminPermissionDenied)
        );
    }
    assert!(state.is_admin(THIRD));
}

/// Plan slice S38 (wave-2 review M1): a kick of the new owner has no effect,
/// whether its author had seen the transfer or its chain lagged and never
/// saw it -- the transfer counts only a denial in its own causal past, so
/// the lagging kick meets the new owner -- while the old owner, now a plain
/// member, can be kicked. The fold agrees.
#[test]
fn new_owner_cannot_be_denied() {
    let cast = cast();
    let mut story = Story::new(&cast, 46, member_bits());
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let lagging = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, third],
    );
    let kick_new = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![transfer],
    );
    let genesis = story.genesis;
    let kick_old = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        OWNER,
        Some(genesis),
        vec![kick_new],
    );
    let evaluator = assert_order_independent(&story, 46);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    for kick in [lagging, kick_new] {
        assert_eq!(
            verdict(&evaluator, kick),
            no_effect(ScopedRejectReason::OwnerCannotBeDenied)
        );
    }
    assert_eq!(verdict(&evaluator, kick_old), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(member));
    assert_eq!(evaluator.membership(OWNER), None);
    let state = fold(&story);
    assert!(state.is_effective(transfer));
    for kick in [lagging, kick_new] {
        assert_eq!(
            state.ineffective_reason(kick),
            Some(&ScopedRejectReason::OwnerCannotBeDenied)
        );
    }
    assert!(state.is_effective(kick_old));
    assert_eq!(state.owner_account_id(), Some(MEMBER));
    assert!(state.is_member(MEMBER));
    assert!(!state.is_member(OWNER));
}

/// MEMBER (`member`) and THIRD have joined, and MEMBER has left; the owner
/// invites MEMBER again, having seen the leave, while `kicker` -- its author
/// lagging, having seen THIRD's join only -- kicks MEMBER's first
/// incarnation. MEMBER's other device accepts the new invite, which the kick
/// had not seen, and the owner hands the Space over under that acceptance.
/// (MEMBER leaves first since a member's acceptance that had seen its own
/// live incarnation has no effect, deep audit 2026-11-12, H1.) Returns the
/// kick, the acceptance and the transfer.
fn kick_racing_a_transfer_under_a_rejoin(
    story: &mut Story<'_>,
    kicker: usize,
) -> (RoomOperationId, RoomOperationId, RoomOperationId) {
    let (member, third) = join_both(story);
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![third],
    );
    let invite = story.invite(0, MEMBER, vec![left]);
    let kick = story.deny(
        kicker,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let rejoin = story.accept(3, invite, vec![invite]);
    let transfer = story.hand_over(0, 2, MEMBER, rejoin, vec![rejoin]);
    (kick, rejoin, transfer)
}

/// Inserting each of `late` alone after every other record of `story`
/// settles exactly as inserting the story at once: whichever of two records
/// racing in a cycle arrives last, the same one stands.
fn assert_late_arrivals_settle_alike(story: &Story<'_>, late: &[RoomOperationId]) {
    let inputs = story.inputs();
    let records = Records::of(story.history());
    let expected = outcome(&evaluate(&inputs));
    for last in late {
        let (last, early): (Vec<GovernanceInput>, Vec<GovernanceInput>) = inputs
            .iter()
            .cloned()
            .partition(|input| input.operation.unsigned.operation_id == *last);
        let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
        evaluator.insert(early);
        evaluator.insert(last);
        let differing = outcome_differences(&records, &expected, &outcome(&evaluator));
        assert!(differing.is_empty(), "{}", differing.join("\n"));
    }
}

/// ADR 0055 owner decision 91 (security hunt 2026-11-12, #2): a kick that
/// had not seen the transfer meets its new owner, so it has no effect, even
/// when it had not seen the rejoin the transfer hands the Space over under
/// either. No denial races a handover any more: by causal facts a lagging
/// or backdated kick is one concurrent with it. The transfer keeps the
/// rejoin it rests on from the kick, in every order. (Before, such a kick
/// left the rejoin stale and voided the transfer; this is the intended new
/// outcome, not a weaker test.)
#[test]
fn a_kick_racing_a_rejoin_meets_the_new_owner_in_every_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 47, member_bits());
    let (kick, rejoin, transfer) = kick_racing_a_transfer_under_a_rejoin(&mut story, 4);
    let evaluator = assert_order_independent(&story, 47);
    assert_late_arrivals_settle_alike(&story, &[kick, transfer]);
    assert_eq!(
        verdict(&evaluator, kick),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(verdict(&evaluator, rejoin), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(rejoin));
    let state = fold(&story);
    assert_eq!(
        state.ineffective_reason(kick),
        Some(&ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert!(state.is_effective(transfer));
    assert_eq!(state.owner_account_id(), Some(MEMBER));
}

/// Security hunt 2026-11-12, #2: FOURTH, holding `kick` from before MEMBER
/// joined, kicks MEMBER from a chain that never saw MEMBER's incarnation,
/// signed with a time before it, after the owner handed MEMBER the Space.
/// The kick cannot undo the settled transfer: it meets the new owner and
/// has no effect, in every order, and the fold agrees.
#[test]
fn a_backdated_lagging_kick_cannot_undo_a_settled_transfer() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 9301, member_bits());
    let genesis = story.genesis;
    let invite_fourth = story.invite(0, FOURTH, vec![genesis]);
    let fourth = story.accept(5, invite_fourth, vec![invite_fourth]);
    // Backdated, but not before FOURTH's own previous record (ADR 0066
    // section 7 refuses that outright).
    let after_fourth = story.builder.step;
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    story.builder.step = after_fourth;
    let kick = story.deny(
        5,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![fourth],
    );
    let member_signed_at = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == member)
        .unwrap()
        .unsigned
        .id_body
        .created_at_ms;
    let kick_signed_at = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == kick)
        .unwrap()
        .unsigned
        .id_body
        .created_at_ms;
    assert!(kick_signed_at < member_signed_at, "the kick is backdated");
    let evaluator = assert_order_independent(&story, 9301);
    assert_late_arrivals_settle_alike(&story, &[kick, transfer]);
    assert_eq!(
        verdict(&evaluator, kick),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(verdict(&evaluator, member), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    let state = fold(&story);
    assert_eq!(
        state.ineffective_reason(kick),
        Some(&ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert!(state.is_effective(transfer));
    assert_eq!(state.owner_account_id(), Some(MEMBER));
}

/// Security hunt 2026-11-12, #2: FOURTH, holding `ban` through a role from
/// before MEMBER joined, bans MEMBER from a chain that lags behind MEMBER's
/// join. The ban removes MEMBER from then on, and MEMBER's join keeps its
/// effect: no join of the banned account is voided after the fact. MEMBER's
/// invite of THIRD, signed after the ban's frontier, loses its effect (a
/// revocation beats a concurrent grant, ADR 0055 decision 28), and since the
/// owner decision of 2026-11-20 so does THIRD's join through it, which the
/// ban had not seen: a banned member's earlier invites stop working, so a
/// ban cannot be evaded through an accomplice account. The role THIRD got
/// rests on that join and has no effect either. The fold agrees, in every
/// order.
#[test]
fn a_lagging_ban_removes_the_victim_and_the_join_it_had_not_seen() {
    let cast = cast_with_fourth();
    let (story, [moderator, member, invite_third, third, third_role, ban]) = lagging_ban(&cast);
    let evaluator = assert_order_independent(&story, 9201);
    let state = fold(&story);
    for effective in [moderator, member, ban] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
    assert!(!state.is_member(MEMBER));
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        invite_third,
        no_effect(ScopedRejectReason::AfterDenialCutoff),
    );
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        third,
        no_effect(ScopedRejectReason::InviteIssuerLostRight),
    );
    assert!(!verdict(&evaluator, third_role).is_effective());
    assert!(!state.is_effective(third_role));
    assert_eq!(evaluator.membership(THIRD), None);
    assert!(!state.is_member(THIRD));
}

/// The story of [`a_lagging_ban_removes_the_victim_and_the_join_it_had_not_seen`]:
/// returns FOURTH's role assignment, MEMBER's join, its invite of THIRD,
/// THIRD's join and role assignment, and the ban.
fn lagging_ban(cast: &[Author]) -> (Story<'_>, [RoomOperationId; 6]) {
    let mut story = Story::new(cast, 9201, member_bits());
    let genesis = story.genesis;
    let invite_fourth = story.invite(0, FOURTH, vec![genesis]);
    let fourth = story.accept(5, invite_fourth, vec![invite_fourth]);
    let banning = story.define_role(0, RoomPermissions::BAN, vec![fourth]);
    let moderator = story.assign(0, banning, FOURTH, fourth, vec![banning]);
    let invite_member = story.invite(0, MEMBER, vec![moderator]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite_third = story.invite(2, THIRD, vec![member]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let role = story.define_role(0, RoomPermissions::MANAGE_CHANNELS, vec![third]);
    let third_role = story.assign(0, role, THIRD, third, vec![role]);
    let ban = story.deny(
        5,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![moderator],
    );
    (
        story,
        [moderator, member, invite_third, third, third_role, ban],
    )
}

/// The owner's other device bans MEMBER while MEMBER accepts the owner's
/// invite, neither having seen the other, and MEMBER then invites THIRD.
/// Returns the ban, the join and the invite.
fn concurrent_ban(cast: &[Author]) -> (Story<'_>, [RoomOperationId; 3]) {
    let mut story = Story::new(cast, 9401, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let ban = story.deny(
        1,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![genesis],
    );
    let member = story.accept(2, invite_member, vec![invite_member]);
    let after_join = story.invite(2, THIRD, vec![member]);
    (story, [ban, member, after_join])
}

/// Security hunt 2026-11-12, #2: a ban and a join neither had seen -- the
/// owner's other device bans MEMBER while MEMBER accepts the owner's invite
/// -- and a kick of MEMBER's first incarnation concurrent with its rejoin.
/// Each denial still wins from then on: MEMBER is no member, and a record
/// it signs after its join has no effect. Neither join is voided after the
/// fact. The fold agrees, in every order.
#[test]
fn a_concurrent_denial_still_takes_a_join_going_forward() {
    let cast = cast();
    let (story, [ban, member, after_join]) = concurrent_ban(&cast);
    let evaluator = assert_order_independent(&story, 9401);
    let state = fold(&story);
    for effective in [ban, member] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
    assert!(!state.is_member(MEMBER));
    assert!(!verdict(&evaluator, after_join).is_effective());
    assert!(!state.is_effective(after_join));

    // MEMBER leaves before its rejoin, which has no effect while its first
    // incarnation lives in its past (deep audit 2026-11-12, H1).
    let mut story = Story::new(&cast, 9402, member_bits());
    let (member, third) = join_both(&mut story);
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(member),
        vec![third],
    );
    let invite = story.invite(0, MEMBER, vec![left]);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let rejoin = story.accept(3, invite, vec![invite]);
    let after_rejoin = story.invite(3, FOURTH, vec![rejoin]);
    let evaluator = assert_order_independent(&story, 9402);
    let state = fold(&story);
    for effective in [kick, rejoin] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    assert_eq!(evaluator.membership(MEMBER), None);
    assert!(!state.is_member(MEMBER));
    assert!(!verdict(&evaluator, after_rejoin).is_effective());
    assert!(!state.is_effective(after_rejoin));
}

/// The same race with the kick signed by the owner's other device while
/// members cannot kick: the transfer takes the kick's ownership, so the
/// kick races no handover (security review r2, H3). The transfer keeps the
/// rejoin it rests on from the kick, which meets the new owner instead, in
/// every order -- no cycle of cuts forms, and the ex-owner cannot keep the
/// Space by a concurrent kick.
#[test]
fn an_owner_kick_racing_its_own_transfer_under_a_rejoin_meets_the_new_owner() {
    let cast = cast();
    let bits = member_bits().difference(RoomPermissions::KICK);
    let mut story = Story::new(&cast, 48, bits);
    let (kick, rejoin, transfer) = kick_racing_a_transfer_under_a_rejoin(&mut story, 1);
    let evaluator = assert_order_independent(&story, 48);
    assert_late_arrivals_settle_alike(&story, &[kick, transfer]);
    assert_eq!(evaluator.cut_component_size(kick), 1);
    assert_eq!(evaluator.cut_component_size(transfer), 1);
    assert_eq!(
        verdict(&evaluator, kick),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(verdict(&evaluator, rejoin), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(MEMBER));
}

/// Security review r2, H3: once the Space is handed to MEMBER, the old
/// owner's other device signs a ban of MEMBER naming only the genesis --
/// from before MEMBER's incarnation -- and dated after the transfer. It
/// races no handover: the ex-owner's ownership is the one the transfer
/// took, and it is signed after the incarnation. So it meets the new
/// owner, and the transfer stands, in every order.
#[test]
fn the_ex_owner_cannot_reclaim_the_space_by_a_backdated_denial() {
    let cast = cast();
    let mut story = Story::new(&cast, 49, member_bits());
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let genesis = story.genesis;
    let ban = story.deny(
        1,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![genesis],
    );
    let evaluator = assert_order_independent(&story, 49);
    assert_late_arrivals_settle_alike(&story, &[ban, transfer]);
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, ban),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(verdict(&evaluator, member), GovernanceVerdict::Effective);
    assert_eq!(evaluator.cut_component_size(transfer), 1);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(member));
}

/// Security review r2, H3: an Admin cannot void a settled transfer either.
/// THIRD, appointed before MEMBER joins, bans MEMBER naming only its own
/// appointment -- from before MEMBER's incarnation -- signed after MEMBER's
/// acceptance. Signed later, it raced neither the join nor the handover:
/// the transfer keeps the incarnation from it, and it meets the new owner.
#[test]
fn an_admin_cannot_void_a_settled_transfer_by_a_backdated_denial() {
    let cast = cast();
    let mut story = Story::new(&cast, 50, member_bits());
    let genesis = story.genesis;
    let invite_third = story.invite(0, THIRD, vec![genesis]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let appointment = story.appoint(0, THIRD, third, vec![third]);
    let invite_member = story.invite(0, MEMBER, vec![appointment]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member]);
    let ban = story.deny(
        4,
        RoomScopedDenialKind::ACCOUNT_BANNED,
        MEMBER,
        None,
        vec![appointment],
    );
    let evaluator = assert_order_independent(&story, 50);
    assert_late_arrivals_settle_alike(&story, &[ban, transfer]);
    assert_eq!(
        verdict(&evaluator, appointment),
        GovernanceVerdict::Effective
    );
    assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, ban),
        no_effect(ScopedRejectReason::OwnerCannotBeDenied)
    );
    assert_eq!(verdict(&evaluator, member), GovernanceVerdict::Effective);
    assert_eq!(evaluator.cut_component_size(transfer), 1);
    assert_eq!(evaluator.owner(), Some(MEMBER));
    assert_eq!(evaluator.membership(MEMBER), Some(member));
}

/// The random owners history of seed 10, where a kick raced a transfer
/// under a rejoin it had not seen, settles alike in every order.
#[test]
fn owners_seed_10_settles_alike_in_every_order() {
    let cast = cast();
    let (room, history) = random_mixed_history(&cast, 10, true, true, true, true, false);
    let state = reduce_scoped_space(room, &history).unwrap();
    let derivation = derive(&history, &state);
    let records = Records::of(&history);
    let expected = outcome(&evaluate(&derivation.inputs));
    let mut reversed = derivation.inputs.clone();
    reversed.reverse();
    let differing = outcome_differences(&records, &expected, &outcome(&evaluate(&reversed)));
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    let mut rng = SplitMix64(10 * 1_000 + 7);
    for _ in 0..3 {
        let shuffled = outcome(&evaluate_shuffled(&derivation.inputs, &mut rng));
        let differing = outcome_differences(&records, &expected, &shuffled);
        assert!(differing.is_empty(), "{}", differing.join("\n"));
    }
}

/// Plan slice S38: the Space goes from its founder to MEMBER and on to
/// THIRD. The founder, having handed it over, transfers no more, nor does
/// MEMBER appoint after its own transfer; THIRD owns it and appoints the
/// founder an Admin. The fold agrees.
#[test]
fn chained_transfers_hand_the_space_on() {
    let cast = cast();
    let mut story = Story::new(&cast, 47, member_bits());
    let (member, third) = join_both(&mut story);
    let first = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let second = story.hand_over(2, 4, THIRD, third, vec![first]);
    let again = story.offer(0, THIRD, third, vec![first]);
    let genesis = story.genesis;
    let by_middle = story.appoint(2, OWNER, genesis, vec![second]);
    let by_last = story.appoint(4, OWNER, genesis, vec![second]);
    let evaluator = assert_order_independent(&story, 47);
    for transfer in [first, second] {
        assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
    }
    assert_eq!(
        verdict(&evaluator, again),
        no_effect(ScopedRejectReason::OwnershipOfferNotOwner)
    );
    assert_eq!(
        verdict(&evaluator, by_middle),
        no_effect(ScopedRejectReason::AdminPermissionDenied)
    );
    assert_eq!(verdict(&evaluator, by_last), GovernanceVerdict::Effective);
    assert_eq!(evaluator.owner(), Some(THIRD));
    assert_eq!(
        evaluator.permission_of(OWNER),
        Some(RoomPermissions::ALL_ASSIGNABLE)
    );
    let state = fold(&story);
    for transfer in [first, second, by_last] {
        assert!(state.is_effective(transfer));
    }
    assert_eq!(
        state.ineffective_reason(again),
        Some(&ScopedRejectReason::OwnershipOfferNotOwner)
    );
    assert_eq!(
        state.ineffective_reason(by_middle),
        Some(&ScopedRejectReason::AdminPermissionDenied)
    );
    assert_eq!(state.owner_account_id(), Some(THIRD));
    assert!(state.is_admin(OWNER));
}

/// MEMBER joins through the owner's invite and invites THIRD; returns
/// MEMBER's acceptance and its invite.
fn member_invites_third(story: &mut Story<'_>) -> (RoomOperationId, RoomOperationId) {
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite = story.invite(2, THIRD, vec![member]);
    (member, invite)
}

/// Plan slice S39: an acceptance of an invite whose issuer was kicked
/// before it -- outside the kick's frontier -- has no effect; one the kick
/// had seen keeps its effect. The fold agrees.
#[test]
fn invite_used_after_its_issuers_kick_has_no_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 48, member_bits());
    let (member, invite) = member_invites_third(&mut story);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![invite],
    );
    let used = story.accept(4, invite, vec![invite, kick]);
    let evaluator = assert_order_independent(&story, 48);
    assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, used),
        no_effect(ScopedRejectReason::InviteIssuerLostRight)
    );
    assert_eq!(evaluator.membership(THIRD), None);
    let state = fold(&story);
    assert_eq!(
        state.ineffective_reason(used),
        Some(&ScopedRejectReason::InviteIssuerLostRight)
    );
    assert!(!state.is_member(THIRD));

    let mut story = Story::new(&cast, 49, member_bits());
    let (member, invite) = member_invites_third(&mut story);
    let used = story.accept(4, invite, vec![invite]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![used],
    );
    let evaluator = assert_order_independent(&story, 49);
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, used), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(THIRD), Some(used));
    let state = fold(&story);
    assert!(state.is_effective(used));
    assert_eq!(state.membership(THIRD), Some(used));
}

/// Plan slice S39: MEMBER invites through a role giving `invite`, which the
/// default mask lacks, and the owner then drops `invite` from the role. An
/// acceptance the update had seen keeps its effect, and so does one
/// concurrent with it (ADR 0055 decision 92 as amended 2026-11-12: a loss
/// counts at an acceptance only in its causal past); one after it has none.
/// The fold agrees.
#[test]
fn role_update_dropping_invite_voids_later_uses_only() {
    let cast = cast();
    let bits = member_bits().difference(RoomPermissions::INVITE);
    for (seed, order) in [(50, 0), (51, 1), (52, 2)] {
        let mut story = Story::new(&cast, seed, bits);
        let genesis = story.genesis;
        let invite_member = story.invite(0, MEMBER, vec![genesis]);
        let member = story.accept(2, invite_member, vec![invite_member]);
        let role = story.define_role(0, RoomPermissions::INVITE, vec![member]);
        let assignment = story.assign(0, role, MEMBER, member, vec![role, member]);
        let invite = story.invite(2, THIRD, vec![assignment]);
        let (used, update) = match order {
            // The update had seen the acceptance.
            0 => {
                let used = story.accept(4, invite, vec![invite]);
                let update = story.update_role(0, role, RoomPermissions::NONE, vec![used]);
                (used, update)
            }
            // The acceptance follows the update.
            1 => {
                let update = story.update_role(0, role, RoomPermissions::NONE, vec![invite]);
                (story.accept(4, invite, vec![invite, update]), update)
            }
            // Neither had seen the other.
            _ => {
                let update = story.update_role(0, role, RoomPermissions::NONE, vec![invite]);
                (story.accept(4, invite, vec![invite]), update)
            }
        };
        let evaluator = assert_order_independent(&story, seed);
        assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
        assert_eq!(verdict(&evaluator, update), GovernanceVerdict::Effective);
        let state = fold(&story);
        if order != 1 {
            assert_eq!(
                verdict(&evaluator, used),
                GovernanceVerdict::Effective,
                "order {order}"
            );
            assert!(state.is_effective(used), "order {order}");
        } else {
            assert_eq!(
                verdict(&evaluator, used),
                no_effect(ScopedRejectReason::InviteIssuerLostRight),
                "order {order}"
            );
            assert_eq!(
                state.ineffective_reason(used),
                Some(&ScopedRejectReason::InviteIssuerLostRight),
                "order {order}"
            );
        }
    }
}

/// Plan slice S39, as decided for the owner: its invite loses effect only
/// through a transfer of its ownership that does not keep the acceptance,
/// and then only when the old owner's member standing lacks `invite`. The
/// fold agrees.
#[test]
fn owner_invite_loses_effect_only_through_a_transfer() {
    let cast = cast();
    let lacking = member_bits().difference(RoomPermissions::INVITE);
    for (seed, bits) in [(53, lacking), (54, member_bits())] {
        let mut story = Story::new(&cast, seed, bits);
        let genesis = story.genesis;
        let invite_member = story.invite(0, MEMBER, vec![genesis]);
        let member = story.accept(2, invite_member, vec![invite_member]);
        let invite = story.invite(0, THIRD, vec![member]);
        let transfer = story.hand_over(0, 2, MEMBER, member, vec![invite]);
        let used = story.accept(4, invite, vec![invite, transfer]);
        let evaluator = assert_order_independent(&story, seed);
        assert_eq!(verdict(&evaluator, transfer), GovernanceVerdict::Effective);
        let state = fold(&story);
        if bits.contains(RoomPermissions::INVITE) {
            assert_eq!(verdict(&evaluator, used), GovernanceVerdict::Effective);
            assert!(state.is_effective(used));
        } else {
            assert_eq!(
                verdict(&evaluator, used),
                no_effect(ScopedRejectReason::InviteIssuerLostRight)
            );
            assert_eq!(
                state.ineffective_reason(used),
                Some(&ScopedRejectReason::InviteIssuerLostRight)
            );
        }
    }
}

/// Wave-2 review B1: a loss never judged valid ranks nowhere. THIRD's
/// refused transfer to MEMBER, and MEMBER's kick of the owner naming it as
/// its ownership -- pending for good, since the record it names is refused
/// -- cut the owner's concurrent kick of MEMBER and are cut by it; but only
/// an admitted or held loss joins a component, and only an effective
/// ownership record proves the owner's precedence. The owner's kick stays
/// effective in every order, and every verdict equals a fresh evaluation
/// without the two.
#[test]
fn refused_ownership_claim_suppresses_no_loss() {
    let cast = cast();
    let mut story = Story::new(&cast, 55, member_bits());
    let (member, third) = join_both(&mut story);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let forged = story.offer(4, MEMBER, member, vec![third]);
    let genesis = story.genesis;
    let claim = story.deny(
        2,
        RoomScopedDenialKind::GRANT_REVOKED,
        OWNER,
        Some(genesis),
        vec![forged],
    );
    let mut inputs = story.inputs();
    let input = inputs
        .iter_mut()
        .find(|input| input.operation.unsigned.operation_id == claim)
        .unwrap();
    input.header.authority = BoundedVec::new(vec![forged]).unwrap();
    let evaluator = evaluate(&inputs);
    let expected = outcome(&evaluator);
    let records = Records::of(story.history());
    let mut rng = SplitMix64(55);
    for _ in 0..6 {
        let shuffled = outcome(&evaluate_shuffled(&inputs, &mut rng));
        let differing = outcome_differences(&records, &expected, &shuffled);
        assert!(differing.is_empty(), "{}", differing.join("\n"));
    }
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(evaluator.cut_component_size(kick), 1);
    assert_eq!(
        verdict(&evaluator, forged),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::OwnershipOfferNotOwner
        ))
    );
    assert!(
        evaluator
            .verdict(claim)
            .is_none_or(|verdict| !verdict.is_admitted())
    );
    let without: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| ![forged, claim].contains(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let fresh = evaluate(&without);
    for input in &without {
        let operation_id = input.operation.unsigned.operation_id;
        assert_eq!(
            verdict(&evaluator, operation_id),
            verdict(&fresh, operation_id),
            "{}",
            describe(&records, operation_id)
        );
    }
}

/// Plan slice S39, as amended by ADR 0055 decision 92 (2026-11-12,
/// adversarial review G2, deep audit M3) and the owner decision of
/// 2026-11-20: MEMBER's own leave from its other, stale device voids an
/// acceptance of its invite only in the acceptance's causal past, and keeps
/// one concurrent with it however the two are dated. The owner's kick of
/// MEMBER voids every acceptance the kick had not seen, concurrent or not,
/// signed before or after it: a kicked member's earlier invites stop
/// working. One the kick had seen keeps its effect. The fold agrees.
#[test]
fn issuer_loss_voids_only_acceptances_that_had_seen_it() {
    let cast = cast();
    // (seed, leave, loss signed first, acceptance had seen the loss, the
    // loss had seen the acceptance)
    for (seed, leave, loss_first, seen, loss_saw) in [
        (56, false, true, false, false),
        (57, false, false, false, false),
        (58, true, true, false, false),
        (59, true, false, false, false),
        (61, false, true, true, false),
        (62, true, true, true, false),
        (63, false, false, false, true),
    ] {
        let mut story = Story::new(&cast, seed, member_bits());
        let (member, invite) = member_invites_third(&mut story);
        let (author, kind) = if leave {
            (3, RoomScopedDenialKind::MEMBER_LEFT)
        } else {
            (0, RoomScopedDenialKind::GRANT_REVOKED)
        };
        let (loss, used) = if loss_first {
            let loss = story.deny(author, kind, MEMBER, Some(member), vec![invite]);
            let parents = if seen {
                vec![invite, loss]
            } else {
                vec![invite]
            };
            (loss, story.accept(4, invite, parents))
        } else {
            let used = story.accept(4, invite, vec![invite]);
            let parents = if loss_saw { vec![used] } else { vec![invite] };
            (
                story.deny(author, kind, MEMBER, Some(member), parents),
                used,
            )
        };
        let evaluator = assert_order_independent(&story, seed);
        assert_eq!(verdict(&evaluator, invite), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(&evaluator, loss),
            GovernanceVerdict::Effective,
            "seed {seed}"
        );
        let state = fold(&story);
        assert!(state.is_effective(loss), "seed {seed}");
        if seen || (!leave && !loss_saw) {
            assert_eq!(
                verdict(&evaluator, used),
                no_effect(ScopedRejectReason::InviteIssuerLostRight),
                "seed {seed}"
            );
            assert_eq!(
                state.ineffective_reason(used),
                Some(&ScopedRejectReason::InviteIssuerLostRight),
                "seed {seed}"
            );
        } else {
            assert_eq!(
                verdict(&evaluator, used),
                GovernanceVerdict::Effective,
                "seed {seed}"
            );
            assert_eq!(evaluator.membership(THIRD), Some(used));
            assert_eq!(state.membership(THIRD), Some(used));
        }
    }
}

/// A fourth account beside the random histories' cast, authoring as its
/// sixth device.
const FOURTH: AccountId = AccountId::from_bytes([8; 32]);

/// [`cast`] and FOURTH's device (device 5).
fn cast_with_fourth() -> Vec<Author> {
    let mut cast = cast();
    cast.push(Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(8)).unwrap(),
        account: FOURTH,
        manifest: ManifestId::from_bytes([81; 32]),
    });
    cast
}

/// Owner decision 2026-11-20 (replacing the wave-2 review M2 behaviour): an
/// Admin's kick of an invite's issuer from a lagging chain, signed after an
/// acceptance of the invite it never saw, voids that join: a kicked member's
/// earlier invites stop working unless the kick had seen them used. The fold
/// agrees.
#[test]
fn a_lagging_admins_kick_voids_a_join_it_had_not_seen() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 60, member_bits());
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, THIRD, third, vec![third]);
    let invite = story.invite(2, FOURTH, vec![appointment]);
    let used = story.accept(5, invite, vec![invite]);
    let kick = story.deny(
        4,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![invite],
    );
    let evaluator = assert_order_independent(&story, 60);
    assert_eq!(
        verdict(&evaluator, appointment),
        GovernanceVerdict::Effective
    );
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), None);
    let state = fold(&story);
    assert!(state.is_effective(kick));
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        used,
        no_effect(ScopedRejectReason::InviteIssuerLostRight),
    );
    assert_eq!(evaluator.membership(FOURTH), None);
    assert!(!state.is_member(FOURTH));
}

/// A governance action of `code`, a kind this build does not know
/// (P-FORWARD-COMPAT slice 4), as a newer build signs it: any body, here a
/// Space deletion's.
fn unknown_control(code: u8) -> RoomScopedControlAction {
    let known = RoomScopedControlAction::space_archived(&RoomSpaceArchivedAction {
        version: WireVersion::new(),
        ext: Default::default(),
    })
    .unwrap();
    let mut bytes = encode_canonical_body(&known).unwrap();
    // The version's one varint byte, then the kind's.
    bytes[1] = code;
    let control: RoomScopedControlAction = decode_canonical_body(&bytes).unwrap();
    assert!(!control.kind.is_known());
    control
}

/// The owner's record of the unknown kind `code` resting on `parents`, as
/// the evaluator takes it: the header a newer build signs, naming the
/// owner's genesis as its authority and writing nothing this build knows.
fn unknown_record(
    story: &mut Story<'_>,
    code: u8,
    parents: Vec<RoomOperationId>,
) -> (RoomOperationId, GovernanceInput) {
    story.tick();
    let control = unknown_control(code);
    let operation_id = story.space_record(0, &control, parents);
    let operation = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == operation_id)
        .unwrap()
        .clone();
    assert!(matches!(
        decode_room_scoped_control_action(&operation),
        Ok(Action::Unknown(_))
    ));
    let input = GovernanceInput {
        operation: Arc::new(operation),
        header: GovernanceHeader {
            writes: BoundedVec::new(Vec::new()).unwrap(),
            reads: BoundedVec::new(Vec::new()).unwrap(),
            authority: BoundedVec::new(vec![story.genesis]).unwrap(),
            ext: Default::default(),
        },
    };
    (operation_id, input)
}

#[test]
fn a_critical_unknown_record_lacks_effect_whoever_signs_it() {
    let cast = cast();
    let member_record =
        |story: &mut Story<'_>, author: usize, authority: RoomOperationId, code: u8| {
            story.tick();
            let unknown = story.space_record(author, &unknown_control(code), vec![]);
            let operation = Arc::new(story.history().last().unwrap().clone());
            (
                unknown,
                GovernanceInput {
                    operation,
                    header: GovernanceHeader {
                        writes: BoundedVec::new(vec![]).unwrap(),
                        reads: BoundedVec::new(vec![]).unwrap(),
                        authority: BoundedVec::new(vec![authority]).unwrap(),
                        ext: Default::default(),
                    },
                },
            )
        };
    // A member without MANAGE_SPACE keeps its chain: its critical record is
    // stored without effect (F2).
    for code in [100, 101] {
        let mut story = Story::new(&cast, 73, member_bits());
        let (member, _) = join_both(&mut story);
        let (unknown, input) = member_record(&mut story, 2, member, code);
        let mut inputs = story.inputs();
        inputs.push(input);
        let evaluator = evaluate(&inputs);
        assert_eq!(
            verdict(&evaluator, unknown),
            no_effect(ScopedRejectReason::UnknownToThisBuild),
            "code {code}"
        );
        // A member without MANAGE_SPACE never holds key management back.
        assert!(!evaluator.state().keys_need_update(), "code {code}");
    }
    // An author with no member standing is still refused.
    let mut story = Story::new(&cast, 75, member_bits());
    let genesis = story.genesis;
    let (unknown, input) = member_record(&mut story, 4, genesis, 101);
    let mut inputs = story.inputs();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, unknown),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::UnknownToThisBuild
        ))
    );
    // The owner's is stored without effect too, and, being critical and by a
    // MANAGE_SPACE holder, holds key management back; the existing
    // owner-unknown regression also checks arrival-order convergence.
    let mut story = Story::new(&cast, 74, member_bits());
    let (unknown, input) = unknown_record(&mut story, 101, vec![]);
    let mut inputs = story.inputs();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, unknown),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    assert!(evaluator.state().keys_need_update());
    // The owner's own devices are never held back.
    assert!(!evaluator.state().keys_held_back_for(OWNER));
    assert!(evaluator.state().keys_held_back_for(MEMBER));
}

/// Review of never-brick SP-3: a critical unknown record holds key management
/// back only while its author holds MANAGE_SPACE now. An Admin's holds it back
/// for every member but the owner; once the owner removes the Admin, nothing is
/// held back, whatever the record's own standing when it was signed.
#[test]
fn key_management_waits_only_while_the_critical_records_author_manages() {
    let cast = cast();
    let mut story = Story::new(&cast, 76, member_bits());
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    story.tick();
    let unknown = story.space_record(2, &unknown_control(101), vec![appointment]);
    let operation = Arc::new(
        story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == unknown)
            .unwrap()
            .clone(),
    );
    let input = GovernanceInput {
        operation,
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![member]).unwrap(),
            ext: Default::default(),
        },
    };
    let inputs_with = |story: &Story<'_>| {
        let mut inputs: Vec<GovernanceInput> = story
            .inputs()
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != unknown)
            .collect();
        inputs.push(input.clone());
        inputs
    };
    let evaluator = evaluate(&inputs_with(&story));
    assert_eq!(
        verdict(&evaluator, unknown),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    let state = evaluator.state();
    assert!(state.keys_need_update());
    assert!(state.keys_held_back_for(THIRD));
    assert!(state.keys_held_back_for(MEMBER));
    assert!(!state.keys_held_back_for(OWNER));

    story.remove_admin(0, appointment, vec![unknown]);
    let evaluator = evaluate(&inputs_with(&story));
    let state = evaluator.state();
    assert!(!state.keys_need_update());
    assert!(!state.keys_held_back_for(THIRD));
}

/// Review of never-brick SP-3: a Space can be left with no owner (a handover
/// whose heir was kicked spends the link). Then every current MANAGE_SPACE
/// holder is exempt from the key gate, so the Space is never held back for
/// good; a member without it still is.
#[test]
fn with_no_owner_every_manager_may_manage_keys() {
    let cast = cast();
    let mut story = Story::new(&cast, 77, member_bits());
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    story.tick();
    let unknown = story.space_record(2, &unknown_control(101), vec![appointment]);
    let operation = Arc::new(
        story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == unknown)
            .unwrap()
            .clone(),
    );
    let input = GovernanceInput {
        operation,
        header: GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![member]).unwrap(),
            ext: Default::default(),
        },
    };
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![unknown],
    );
    story.hand_over(0, 4, THIRD, third, vec![kick]);
    let mut inputs: Vec<GovernanceInput> = story
        .inputs()
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != unknown)
        .collect();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(evaluator.owner(), None);
    let state = evaluator.state();
    assert!(state.keys_need_update());
    assert!(!state.keys_held_back_for(MEMBER), "a manager is exempt");
    assert!(
        state.keys_held_back_for(OWNER),
        "the former owner manages nothing"
    );
}

/// P-FORWARD-COMPAT slice 4 (P-MODERATION-SCALE section 7): a record of a
/// critical kind this build does not know is stored without effect, the
/// owner's kick chained after it still takes effect, and every arrival order
/// gives the same verdicts.
#[test]
fn unknown_critical_record_is_kept_and_what_rests_on_it_applies() {
    let cast = cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let (member, third) = join_both(&mut story);
    let (unknown, unknown_input) = unknown_record(&mut story, 101, vec![member, third]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![unknown],
    );
    let mut inputs = story.inputs();
    inputs.push(unknown_input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, unknown),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), None);
    assert_eq!(evaluator.membership(THIRD), Some(third));
    // Review of never-brick SP-3: only key management waits for an update.
    assert!(evaluator.state().keys_need_update());
    let expected: Vec<(RoomOperationId, GovernanceVerdict)> = evaluator
        .verdicts()
        .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
        .collect();
    let mut rng = SplitMix64(71);
    for _ in 0..8 {
        let shuffled = evaluate_shuffled(&inputs, &mut rng);
        let verdicts: Vec<(RoomOperationId, GovernanceVerdict)> = shuffled
            .verdicts()
            .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
            .collect();
        assert_eq!(verdicts, expected);
    }
}

/// Never-brick SP-3 (owner decision 2026-11-29): a record this build cannot
/// apply, critical or not, only lacks effect itself. A record refused for a
/// permission its author lacks stays refused alongside it.
#[test]
fn an_unknown_record_changes_no_other_verdict() {
    let cast = cast();
    for (code, critical) in [(101, true), (100, false)] {
        let mut story = Story::new(&cast, 72, member_bits());
        let (member, third) = join_both(&mut story);
        let (unknown, unknown_input) = unknown_record(&mut story, code, vec![member, third]);
        // Members kick but do not ban.
        let ban = story.deny(
            2,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            THIRD,
            None,
            vec![member, third],
        );
        let inputs = story.inputs();
        let without = evaluate(&inputs);
        assert_eq!(
            verdict(&without, ban),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::BanPermissionDenied
            ))
        );
        let mut with = inputs;
        with.push(unknown_input);
        let evaluator = evaluate(&with);
        assert_eq!(
            verdict(&evaluator, unknown),
            no_effect(ScopedRejectReason::UnknownToThisBuild)
        );
        assert_eq!(
            verdict(&evaluator, ban),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::BanPermissionDenied,
            )),
            "critical {critical}"
        );
        assert_eq!(evaluator.membership(THIRD), Some(third));
    }
}

/// [`cast`] with MEMBER holding 70 devices, more chains than a cutoff list
/// can name (R-SPACE-7): its two, then 68 more from index 5 on.
fn crowded_cast() -> Vec<Author> {
    let mut cast = cast();
    cast.extend((101..=168).map(|seed| Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
        account: MEMBER,
        manifest: super::MEMBER_MANIFEST,
    }));
    cast
}

/// R-SPACE-7: every one of MEMBER's 70 devices of [`crowded_cast`] writes in
/// the Space, one after the other, then the owner states `kind` against MEMBER listing none of
/// its Space chains, as `denial.rs` authors it. Returns the story, the
/// denial and what each device wrote before it.
fn crowded_denial<'a>(
    cast: &'a [Author],
    seed: u64,
    kind: RoomScopedDenialKind,
    with_membership: bool,
) -> (Story<'a>, RoomOperationId, Vec<RoomOperationId>) {
    let mut story = Story::new(cast, seed, member_bits());
    let (member, third) = join_both(&mut story);
    let devices = story.builder.devices_of(MEMBER);
    assert_eq!(devices.len(), 70);
    // Each device names the last one's write, so the last write's past holds
    // them all within the causal-parent bound.
    let mut before: Vec<RoomOperationId> = Vec::new();
    for (index, device) in devices.iter().enumerate() {
        let target = AccountId::from_bytes([u8::try_from(index).unwrap() + 30; 32]);
        let parents = before
            .last()
            .map_or(vec![member, third], |last| vec![*last]);
        before.push(story.invite(*device, target, parents));
    }
    story.tick();
    let action = RoomScopedDenialAction {
        version: WireVersion::new(),
        kind,
        subject_account_id: MEMBER,
        grant_operation_id: with_membership.then_some(member),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::denial(&action).unwrap();
    let denial = story.space_record(0, &control, vec![before[69]]);
    (story, denial, before)
}

/// R-SPACE-7 (P-SPACE-AUTHZ slice AZ0): an account with 70 live Space
/// chains is kicked. The kick stands, cuts every chain at its top in the
/// kick's frontier, keeps what each device wrote before it, and whatever
/// any device writes after it or concurrently with it has no effect.
#[test]
fn account_with_seventy_chains_can_be_kicked() {
    let cast = crowded_cast();
    let (mut story, kick, before) =
        crowded_denial(&cast, 74, RoomScopedDenialKind::GRANT_REVOKED, true);
    let devices = story.builder.devices_of(MEMBER);
    let after: Vec<RoomOperationId> = devices
        .iter()
        .map(|device| story.invite(*device, THIRD, vec![kick]))
        .collect();
    let concurrent = story.invite(devices[69], THIRD, vec![before[69]]);

    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, kick), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), None);
    for kept in &before {
        assert_eq!(verdict(&evaluator, *kept), GovernanceVerdict::Effective);
    }
    for later in &after {
        assert_eq!(
            verdict(&evaluator, *later),
            no_effect(ScopedRejectReason::AfterDenialCutoff)
        );
    }
    assert!(!verdict(&evaluator, concurrent).is_effective());
}

/// R-SPACE-7: an account with 70 live Space chains is banned. The ban
/// stands and ends the membership, nothing any device writes after it has
/// effect, and a fresh invite cannot bring the account back.
#[test]
fn account_with_seventy_chains_can_be_banned() {
    let cast = crowded_cast();
    let (mut story, ban, before) =
        crowded_denial(&cast, 75, RoomScopedDenialKind::ACCOUNT_BANNED, false);
    let devices = story.builder.devices_of(MEMBER);
    let after: Vec<RoomOperationId> = devices
        .iter()
        .map(|device| story.invite(*device, THIRD, vec![ban]))
        .collect();
    let rejoin_invite = story.invite(0, MEMBER, vec![ban]);
    let rejoin = story.accept(devices[69], rejoin_invite, vec![rejoin_invite]);

    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, ban), GovernanceVerdict::Effective);
    assert_eq!(evaluator.membership(MEMBER), None);
    for kept in &before {
        assert_eq!(verdict(&evaluator, *kept), GovernanceVerdict::Effective);
    }
    for later in &after {
        assert!(!verdict(&evaluator, *later).is_effective());
    }
    assert!(!verdict(&evaluator, rejoin).is_effective());
}

/// Members read and write channels, nothing more: what a role gives beyond
/// it is what a loss of the role takes (P-SPACE-AUTHZ tests).
fn plain_member_bits() -> RoomPermissions {
    RoomPermissions::VIEW_CHANNEL.union(RoomPermissions::SEND_MESSAGE)
}

/// An anchor naming the Space heads `space` (P-SPACE-AUTHZ).
fn space_anchor(mut space: Vec<RoomOperationId>) -> RoomScopedAnchor {
    space.sort_unstable();
    RoomScopedAnchor {
        space: BoundedVec::new(space).unwrap(),
        channel: BoundedVec::new(Vec::new()).unwrap(),
    }
}

/// `author`'s rename of `channel` written under `anchor`, or under none, as
/// a client skipping anchors writes it.
fn rename_under(
    story: &mut Story<'_>,
    author: usize,
    channel: RoomChannelId,
    anchor: Option<RoomScopedAnchor>,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomChannelUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomChannelName::new(format!("renamed {}", story.builder.step)).unwrap()),
        topic: None,
        icon: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_updated(&action).unwrap();
    let Some(anchor) = anchor else {
        // Signed exactly as it is: the builder anchors what names none.
        let draft = story.builder.channel_draft(channel, &control);
        let place = story.next(author, &draft.scope);
        let draft = Draft {
            parents,
            name_heads: false,
            ..draft
        };
        return story.builder.sign_exactly_at(author, draft, place).0;
    };
    story.channel_record(author, channel, &control.anchored(anchor), parents)
}

/// MEMBER joined, a channel MEMBER reads, and a role giving MEMBER
/// `manage_channels` there: (member, channel, grant, assignment).
fn channel_crew(
    story: &mut Story<'_>,
) -> (
    RoomOperationId,
    RoomChannelId,
    RoomOperationId,
    RoomOperationId,
) {
    let (member, third) = join_both(story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member,
        },
        vec![creation],
    );
    let role = story.define_role(0, RoomPermissions::MANAGE_CHANNELS, vec![member, third]);
    let assignment = story.assign(0, role, MEMBER, member, vec![role]);
    (member, channel, grant, assignment)
}

/// P-SPACE-AUTHZ rule 3: a channel-scope record's anchor holds the anchors
/// of the records it follows there; one that moves back is refused.
#[test]
fn anchor_must_be_monotonic_along_a_chain() {
    let cast = cast();
    let mut story = Story::new(&cast, 82, plain_member_bits());
    let (_, channel, grant, assignment) = channel_crew(&mut story);
    let later = story.invite(0, AccountId::from_bytes([9; 32]), vec![assignment]);
    let forward = rename_under(
        &mut story,
        2,
        channel,
        Some(space_anchor(vec![later])),
        vec![grant],
    );
    let backward = rename_under(
        &mut story,
        2,
        channel,
        Some(space_anchor(vec![assignment])),
        Vec::new(),
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, forward), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, backward),
        GovernanceVerdict::Reject(GovernanceRejectReason::InvalidAnchor)
    );
}

/// P-SPACE-AUTHZ AZ3: governance by an Admin whose removal is concurrent
/// with it loses its effect -- in the Space scope a record keeps a source a
/// loss takes only inside the loss's frontier -- while what the Admin did
/// before the removal, which the removal had seen, keeps it. Every arrival
/// order agrees.
#[test]
fn governance_by_an_admin_removed_concurrently_loses_its_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 85, plain_member_bits());
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    let before = story.invite(2, AccountId::from_bytes([9; 32]), vec![appointment]);
    story.tick();
    let action = RoomAdminRemovedAction {
        version: WireVersion::new(),
        appointment_operation_id: appointment,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::admin_removed(&action).unwrap();
    let removal = story.space_record(0, &control, vec![before]);
    let kick = story.deny(
        2,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![before],
    );
    let evaluator = assert_order_independent(&story, 85);
    assert_eq!(verdict(&evaluator, removal), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, before), GovernanceVerdict::Effective);
    assert!(!verdict(&evaluator, kick).is_effective());
    assert!(verdict(&evaluator, kick).is_admitted());
    assert_eq!(evaluator.membership(THIRD), Some(third));
}

/// A checkpoint of `story`'s Space at `heads` as `digest` commits, naming
/// `previous`.
fn checkpoint_control(
    digest: &crate::CheckpointDigest,
    previous: Option<RoomOperationId>,
) -> RoomScopedControlAction {
    RoomScopedControlAction::governance_checkpoint(
        &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
            version: WireVersion::new(),
            rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION,
            previous,
            covered_chains: digest.covered_chains,
            covered_root: digest.covered_root,
            state_rows: digest.state_rows,
            state_root: digest.state_root,
            stub_count: digest.stub_count,
            stub_root: digest.stub_root,
            ext: Default::default(),
        },
    )
    .unwrap()
}

/// Signs `control` with the header `evaluator` drafts for it, as an honest
/// author writes a checkpoint, and returns the signed record and its id.
fn sign_drafted_checkpoint(
    story: &mut Story<'_>,
    evaluator: &GovernanceEvaluator,
    author: usize,
    control: &RoomScopedControlAction,
    parents: Vec<RoomOperationId>,
) -> (SignedRoomScopedOperation, RoomOperationId) {
    let mut draft = story.builder.space_draft(control);
    let action = control.decode().unwrap();
    let key = &story.builder.cast[author];
    let (seq, _) = story.next(author, &draft.scope);
    let header = evaluator
        .draft_header(&crate::GovernanceDraft {
            scope: draft.scope,
            author_account_id: key.account,
            author_device_id: key.key.device_id(),
            author_device_generation: key.key.generation(),
            author_seq: seq,
            action: &action,
        })
        .unwrap();
    draft.payload = encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
        header,
        action: control.clone(),
    })
    .unwrap();
    let id = story.sign(author, draft, parents, None);
    (story.history().last().unwrap().clone(), id)
}

/// ADR 0068: a checkpoint whose state or stub root differs from the recomputation still has
/// effect -- no verdict reads its roots, so judging it costs no replay -- and this device's
/// own check finds the roots wrong, so it never attests or drafts from it.
fn assert_wrong_roots(evaluator: &GovernanceEvaluator, checkpoint: RoomOperationId) {
    assert_eq!(verdict(evaluator, checkpoint), GovernanceVerdict::Effective);
    assert_eq!(evaluator.verify_checkpoint(checkpoint), Some(false));
    assert!(evaluator.verified_checkpoint(checkpoint).is_none());
}

#[test]
fn ineffective_checkpoint_candidates_do_not_replay_history() {
    let cast = cast();
    let mut story = Story::new(&cast, 75, member_bits());
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[story.genesis])
        .unwrap();
    story.tick();
    let early = story.space_record(1, &checkpoint_control(&digest, None), vec![]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, early),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::CheckpointNotDue
        ))
    );
    assert!(evaluator.checkpoint_digest(early).is_none());
    for index in 1..=u8::MAX {
        story.invite(0, AccountId::from_bytes([index; 32]), vec![]);
    }
    let mut wrong = digest;
    wrong.covered_root = [0x55; 32];
    story.tick();
    let mismatch = story.space_record(0, &checkpoint_control(&wrong, None), vec![]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, mismatch),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::CheckpointMismatch
        ))
    );
    assert!(evaluator.checkpoint_digest(mismatch).is_none());
}

/// `GOVERNANCE_RULES_VERSION`: a checkpoint computed under other rules -- a
/// newer build's -- is stored without effect, and the author's next record on its chain still
/// has its own.
#[test]
fn a_checkpoint_of_another_rules_version_is_stored_without_effect() {
    for rules in [hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1] {
        let cast = cast();
        let mut story = Story::new(&cast, 71, member_bits());
        let mut last = story.genesis;
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0xb0;
            last = story.invite(0, AccountId::from_bytes(target), vec![]);
        }
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last])
            .unwrap();
        let control = RoomScopedControlAction::governance_checkpoint(
            &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
                version: WireVersion::new(),
                rules,
                previous: None,
                covered_chains: digest.covered_chains,
                covered_root: [0x77; 32],
                state_rows: digest.state_rows,
                state_root: [0x77; 32],
                stub_count: digest.stub_count,
                stub_root: [0x77; 32],
                ext: Default::default(),
            },
        )
        .unwrap();
        story.tick();
        let checkpoint = story.space_record(0, &control, vec![last]);
        let renamed = RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new("Renamed Space".to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap();
        story.tick();
        let after = story.space_record(0, &renamed, vec![checkpoint]);
        let evaluator = evaluate(&story.inputs());
        assert_eq!(
            verdict(&evaluator, checkpoint),
            GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointRulesVersion)
        );
        assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
    }
}

/// One account on both sides of a `GOVERNANCE_RULES_VERSION` raise: its
/// device of another version wrote the Space's first checkpoint, naming no
/// previous one, and a second naming that. Once due again, the account's
/// first checkpoint of this build's version names no previous one either,
/// has effect and is the newest one verified here, in every arrival order.
/// The other version's checkpoints still count toward what it is due above,
/// and a second checkpoint of this version naming none repeats the first.
#[test]
fn an_account_starts_its_checkpoints_again_after_a_rules_version_raise() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_301, member_bits());
    let other = hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1;
    let mut last = story.genesis;
    let mut previous = None;
    let mut before_raise = Vec::new();
    for round in 0..2_u8 {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0x90 + round;
            last = story.invite(0, AccountId::from_bytes(target), vec![last]);
        }
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last])
            .unwrap();
        story.tick();
        let control = checkpoint_control_with_rules(&digest, previous, other);
        last = story.space_record(0, &control, vec![last]);
        previous = Some(last);
        before_raise.push(last);
    }
    // Not due yet, though nothing of this version exists.
    assert_eq!(evaluate(&story.inputs()).checkpoint_due(None, OWNER), None);
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0x92;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let drafting = evaluate(&story.inputs());
    for checkpoint in &before_raise {
        assert_eq!(
            verdict(&drafting, *checkpoint),
            GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointRulesVersion)
        );
    }
    // The account's next one starts the chain again.
    assert_eq!(drafting.checkpoint_due(None, OWNER), Some(None));
    let digest = drafting
        .checkpoint_digest_at_naming(story.space(), &[last], None)
        .unwrap();
    let (_, first) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        0,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    let evaluator = assert_order_independent(&story, 1_301);
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        evaluator.newest_checkpoint(None).map(|(id, _)| id),
        Some(first)
    );
    assert_eq!(
        evaluator.checkpoint_seen_kept(first),
        evaluator.checkpoint_seen_pairwise(first)
    );

    // Of this version, naming the same previous one again is still a repeat.
    last = first;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0x93;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let drafting = evaluate(&story.inputs());
    assert_eq!(drafting.checkpoint_due(None, OWNER), Some(Some(first)));
    let digest = drafting
        .checkpoint_digest_at_naming(story.space(), &[last], None)
        .unwrap();
    let (_, repeat) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        0,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    assert_eq!(
        verdict(&evaluate(&story.inputs()), repeat),
        GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointNotLatest)
    );
}

/// P-SPACE-CHECKPOINTS "Freeze decisions": a checkpoint carrying the
/// reserved finality extension field is unknown to this build, is stored
/// without effect, and the Space needs an update.
#[test]
fn a_checkpoint_carrying_the_finality_field_requires_an_update() {
    let cast = cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let body = hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
        version: WireVersion::new(),
        rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION,
        previous: Some(RoomOperationId::from_bytes([0x41; 32])),
        covered_chains: 2,
        covered_root: [0x42; 32],
        state_rows: 3,
        state_root: [0x43; 32],
        stub_count: 0,
        stub_root: [0x44; 32],
        ext: Default::default(),
    };
    let mut bytes = encode_canonical_body(&body).unwrap();
    bytes.extend([
        0x02,
        hub_core::room_scoped_control::GOVERNANCE_CHECKPOINT_EXT_FINALITY as u8,
        0x00,
    ]);
    let control = RoomScopedControlAction {
        version: WireVersion::new(),
        kind: hub_core::room_scoped_control::RoomScopedControlKind::GOVERNANCE_CHECKPOINT,
        body: hub_core::bounded::BoundedBytes::new(bytes).unwrap(),
        ext: Default::default(),
    };
    story.tick();
    let checkpoint = story.space_record(0, &control, vec![story.genesis]);
    let operation = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == checkpoint)
        .unwrap()
        .clone();
    let input = GovernanceInput {
        operation: Arc::new(operation),
        header: GovernanceHeader {
            writes: BoundedVec::new(Vec::new()).unwrap(),
            reads: BoundedVec::new(Vec::new()).unwrap(),
            authority: BoundedVec::new(vec![story.genesis]).unwrap(),
            ext: Default::default(),
        },
    };
    let mut inputs = story.inputs();
    inputs.push(input);
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::NoEffect(ScopedRejectReason::UnknownToThisBuild)
    );
}

/// An author whose own checkpoint's roots are wrong does not draft another
/// until new due records arrive above it: re-authoring the same coverage
/// every cycle would cost every device a fresh measurement for nothing. Its
/// next one names it, since its account's checkpoints may not be skipped
/// (ADR 0068).
#[test]
fn an_author_waits_after_its_own_ineffective_checkpoint() {
    let cast = cast();
    let mut story = Story::new(&cast, 76, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa5;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let mut wrong = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    wrong.state_root = [0x5a; 32];
    story.tick();
    let checkpoint = story.space_record(0, &checkpoint_control(&wrong, None), vec![last]);
    let evaluator = evaluate(&story.inputs());
    assert_wrong_roots(&evaluator, checkpoint);
    assert_eq!(evaluator.checkpoint_due(None, OWNER), None);
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa6;
        story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        evaluator.checkpoint_due(None, OWNER),
        Some(Some(checkpoint))
    );
}

/// A checkpoint stored without effect still has to cover a due number of
/// records above every checkpoint it had seen: a flood of same-author
/// checkpoints naming no new records is refused as not due, and the author's
/// next normal record still has effect.
#[test]
fn a_checkpoint_flood_without_new_records_is_not_due() {
    let mut cast = cast();
    let manifest = cast[0].manifest;
    for seed in 201..=204 {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: OWNER,
            manifest,
        });
    }
    let mut story = Story::new(&cast, 72, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa2;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let first = story.space_record(0, &checkpoint_control(&digest, None), vec![last]);
    story.tick();
    let flood: Vec<RoomOperationId> = [
        checkpoint_control(&digest, Some(first)),
        checkpoint_control(&digest, None),
        checkpoint_control(&digest, Some(first)),
        checkpoint_control(&digest, None),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, control)| story.space_record(5 + index, &control, vec![first]))
    .collect();
    let renamed = RoomScopedControlAction::space_updated(
        &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new("Renamed after the flood".to_string()).unwrap()),
            description: None,
            ext: Default::default(),
        },
    )
    .unwrap();
    story.tick();
    let after = story.space_record(0, &renamed, vec![]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    for checkpoint in flood {
        assert_eq!(
            verdict(&evaluator, checkpoint),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::CheckpointNotDue
            ))
        );
    }
    assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
}

/// Another member's due but mismatching checkpoint every 256 records raises
/// only its own due base: an honest checkpoint of another member, covering
/// fewer than 256 records above that flood and not naming it, is still due
/// and takes effect, and is the newest checkpoint this device verified. The
/// floods have effect too (ADR 0068: no verdict reads a root) but are never
/// verified here.
#[test]
fn another_members_mismatching_checkpoints_do_not_stop_an_honest_checkpoint() {
    let cast = cast();
    let mut story = Story::new(&cast, 86, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.genesis;
    let mut named = Vec::new();
    let mut floods = Vec::new();
    let mut previous_flood = None;
    for _ in 0..2 {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0xc0;
            last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
        }
        let mut wrong = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last, third])
            .unwrap();
        wrong.state_root = [0x5a; 32];
        story.tick();
        let flood = story.space_record(4, &checkpoint_control(&wrong, previous_flood), vec![last]);
        floods.push(flood);
        named.push(flood);
        previous_flood = Some(flood);
    }
    // Both flood checkpoints raised their own author's base, not MEMBER's.
    let evaluator = evaluate(&story.inputs());
    assert_eq!(evaluator.checkpoint_due(None, MEMBER), Some(None));
    for index in 1..=200_u8 {
        let mut target = [index; 32];
        target[0] = 0xc1;
        last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
    }
    let drafting = evaluate(&story.inputs());
    let digest = drafting
        .checkpoint_digest_at_naming(story.space(), &[last, member], None)
        .unwrap();
    let (_, honest) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    let evaluator = evaluate(&story.inputs());
    for flood in &floods {
        assert_wrong_roots(&evaluator, *flood);
    }
    assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
    assert_eq!(evaluator.verify_checkpoint(honest), Some(true));
    assert_eq!(
        evaluator.newest_checkpoint(None).map(|(id, _)| id),
        Some(honest)
    );
}

/// A checkpoint of another rules version, written every 256 records by
/// another member, likewise raises only that member's due base: it is stored
/// without effect and an honest checkpoint of another member is still due.
#[test]
fn another_members_other_rules_checkpoints_do_not_stop_an_honest_checkpoint() {
    let cast = cast();
    let mut story = Story::new(&cast, 87, member_bits());
    let (member, _) = join_both(&mut story);
    let mut last = story.genesis;
    let mut named = Vec::new();
    let mut floods = Vec::new();
    let mut previous_flood = None;
    for _ in 0..2 {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0xc2;
            last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
        }
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last, member])
            .unwrap();
        let control = RoomScopedControlAction::governance_checkpoint(
            &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
                version: WireVersion::new(),
                rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1,
                previous: previous_flood,
                covered_chains: digest.covered_chains,
                covered_root: [0x77; 32],
                state_rows: digest.state_rows,
                state_root: [0x77; 32],
                stub_count: digest.stub_count,
                stub_root: [0x77; 32],
                ext: Default::default(),
            },
        )
        .unwrap();
        story.tick();
        let flood = story.space_record(4, &control, vec![last]);
        floods.push(flood);
        named.push(flood);
        previous_flood = Some(flood);
    }
    let evaluator = evaluate(&story.inputs());
    assert_eq!(evaluator.checkpoint_due(None, MEMBER), Some(None));
    for index in 1..=200_u8 {
        let mut target = [index; 32];
        target[0] = 0xc3;
        last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
    }
    let drafting = evaluate(&story.inputs());
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, member])
        .unwrap();
    let (_, honest) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    let evaluator = evaluate(&story.inputs());
    for flood in floods {
        assert_eq!(
            verdict(&evaluator, flood),
            GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointRulesVersion)
        );
    }
    assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
}

/// ADR 0068: a checkpoint due above its own account's checkpoints has effect
/// even when it lies fewer than 256 records above another member's effective
/// one. That one's effect no longer says its roots are right, so letting it
/// delay this one would let a member with a wrong root take every due slot
/// before honest writers, who wait their rank. Its author's later record on
/// the chain is admitted.
#[test]
fn a_checkpoint_due_above_its_own_accounts_has_effect_above_another_members() {
    let cast = cast();
    let mut story = Story::new(&cast, 88, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xc4;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last, member, third])
        .unwrap();
    story.tick();
    let owner = story.space_record(
        0,
        &checkpoint_control(&digest, None),
        vec![last, member, third],
    );
    for index in 0..10_u8 {
        let mut target = [index; 32];
        target[0] = 0xc5;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let drafting = evaluate(&story.inputs());
    assert_eq!(verdict(&drafting, owner), GovernanceVerdict::Effective);
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, owner])
        .unwrap();
    let (_, checkpoint) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, Some(owner)),
        vec![last, owner],
    );
    let after = story.invite(2, AccountId::from_bytes([0xc6; 32]), vec![checkpoint]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective
    );
    assert_eq!(evaluator.verify_checkpoint(checkpoint), Some(true));
    assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
}

/// The same checkpoint under another rules version has no effect for that
/// reason, which is checked before the effective due base, and its author's
/// later record on the chain is still admitted.
#[test]
fn an_other_rules_checkpoint_above_an_effective_one_is_stored_without_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 89, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xc7;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last, member, third])
        .unwrap();
    story.tick();
    let owner = story.space_record(
        0,
        &checkpoint_control(&digest, None),
        vec![last, member, third],
    );
    for index in 0..10_u8 {
        let mut target = [index; 32];
        target[0] = 0xc8;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let drafting = evaluate(&story.inputs());
    assert_eq!(verdict(&drafting, owner), GovernanceVerdict::Effective);
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, owner])
        .unwrap();
    let control = RoomScopedControlAction::governance_checkpoint(
        &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
            version: WireVersion::new(),
            rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1,
            previous: Some(owner),
            covered_chains: digest.covered_chains,
            covered_root: [0x77; 32],
            state_rows: digest.state_rows,
            state_root: [0x77; 32],
            stub_count: digest.stub_count,
            stub_root: [0x77; 32],
            ext: Default::default(),
        },
    )
    .unwrap();
    let (_, checkpoint) =
        sign_drafted_checkpoint(&mut story, &drafting, 2, &control, vec![last, owner]);
    let after = story.invite(2, AccountId::from_bytes([0xc9; 32]), vec![checkpoint]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::NoEffect(ScopedRejectReason::CheckpointRulesVersion)
    );
    assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
}

/// The first test's records yield the same verdict for every record whether
/// they arrive forward or in reverse: a checkpoint's verdict reads only its
/// own causal past.
#[test]
fn a_checkpoint_verdict_is_the_same_in_either_arrival_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 88, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xc4;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last, member, third])
        .unwrap();
    story.tick();
    let owner = story.space_record(
        0,
        &checkpoint_control(&digest, None),
        vec![last, member, third],
    );
    for index in 0..10_u8 {
        let mut target = [index; 32];
        target[0] = 0xc5;
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let drafting = evaluate(&story.inputs());
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, owner])
        .unwrap();
    let (_, checkpoint) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, Some(owner)),
        vec![last, owner],
    );
    let after = story.invite(2, AccountId::from_bytes([0xc6; 32]), vec![checkpoint]);
    let inputs = story.inputs();
    let forward = evaluate(&inputs);
    let mut reversed = inputs.clone();
    reversed.reverse();
    let backward = evaluate(&reversed);
    for input in &inputs {
        let id = input.operation.unsigned.operation_id;
        assert_eq!(
            verdict(&forward, id),
            verdict(&backward, id),
            "record {id:?}"
        );
    }
    assert_eq!(verdict(&forward, checkpoint), GovernanceVerdict::Effective);
    assert_eq!(verdict(&forward, after), GovernanceVerdict::Effective);
}

/// ADR 0068: a checkpoint naming a previous whose state root is wrong has
/// effect, and its own roots -- its stub delta taken above that previous's
/// covered set, not its replay -- pass the check while the previous's fail.
/// Knowing the previous is wrong would take its replay on every device.
#[test]
fn a_due_checkpoint_naming_a_previous_with_wrong_roots_verifies_on_its_own() {
    let cast = cast();
    let mut story = Story::new(&cast, 74, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa3;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let mut wrong = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    wrong.state_root = [0x5a; 32];
    story.tick();
    let ineffective = story.space_record(0, &checkpoint_control(&wrong, None), vec![last]);
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa4;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let due = story.space_record(
        0,
        &checkpoint_control(&digest, Some(ineffective)),
        vec![last],
    );
    let evaluator = evaluate(&story.inputs());
    assert_wrong_roots(&evaluator, ineffective);
    assert_eq!(verdict(&evaluator, due), GovernanceVerdict::Effective);
    assert_eq!(evaluator.verify_checkpoint(due), Some(true));
}

/// Step 5 follow-up: a checkpoint's "had seen" answer walks only the depth
/// gap above the other record instead of deriving and keeping a causal
/// frontier for every old checkpoint. Two hundred concurrent checkpoints,
/// then one above them, cost causal tests proportional to the checkpoints,
/// not to their square.
#[test]
fn many_checkpoints_cost_linear_causal_tests() {
    let fixture = concurrent_checkpoints_fixture(200);
    let mut evaluator = evaluate(&fixture.before);
    for id in &fixture.checkpoints {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    let before = evaluator.causal_tests();
    evaluator.insert(vec![
        GovernanceInput::from_operation(Arc::new(fixture.above)).unwrap(),
    ]);
    assert_eq!(
        verdict(&evaluator, fixture.above_id),
        GovernanceVerdict::Effective
    );
    let tested = evaluator.causal_tests() - before;
    assert!(
        tested <= 4 * fixture.checkpoints.len() as u64,
        "{} checkpoints cost {tested} causal tests",
        fixture.checkpoints.len()
    );
}

/// The 200 concurrent checkpoints [`many_checkpoints_cost_linear_causal_tests`]
/// measures, the invites before them, and one checkpoint signed above them
/// afterwards.
struct ConcurrentCheckpoints {
    /// Every record before the checkpoint above them.
    before: Vec<GovernanceInput>,
    /// The checkpoint signed above the 200, with the header drafted at them.
    above: SignedRoomScopedOperation,
    /// The 200 concurrent checkpoints.
    checkpoints: Vec<RoomOperationId>,
    /// The checkpoint above the 200.
    above_id: RoomOperationId,
}

/// Builds `checkpoints` concurrent checkpoints as
/// [`many_checkpoints_cost_linear_causal_tests`] writes 200 of them, and the
/// one above them afterwards.
fn concurrent_checkpoints_fixture(checkpoints: usize) -> ConcurrentCheckpoints {
    let mut cast = cast();
    let manifest = cast[2].manifest;
    for seed in 21_u8..=220 {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: MEMBER,
            manifest,
        });
    }
    let mut story = Story::new(&cast, 78, member_bits());
    join_both(&mut story);
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa7;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    let drafting = evaluate(&story.inputs());
    let control = checkpoint_control(&digest, None);
    let mut written = Vec::with_capacity(checkpoints);
    for author in 5..5 + checkpoints {
        let (_, id) = sign_drafted_checkpoint(&mut story, &drafting, author, &control, vec![last]);
        written.push(id);
    }
    let mut new_records = 0_usize;
    for chunk in written.chunks(25) {
        let mut target = [0xa8; 32];
        target[1] = new_records as u8;
        last = story.invite(0, AccountId::from_bytes(target), chunk.to_vec());
        new_records += 1;
    }
    while new_records < 256 {
        let mut target = [0xa8; 32];
        target[1] = new_records as u8;
        target[2] = (new_records >> 8) as u8;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
        new_records += 1;
    }
    let before = story.inputs();
    let evaluator = evaluate(&before);
    let digest = evaluator
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    let control = checkpoint_control(&digest, Some(written[0]));
    let (above, above_id) =
        sign_drafted_checkpoint(&mut story, &evaluator, 0, &control, vec![last]);
    ConcurrentCheckpoints {
        before,
        above,
        checkpoints: written,
        above_id,
    }
}

/// A checkpoint whose state root differs is not refused, so its author's next
/// record on the chain still has its own; its roots fail this device's check
/// (ADR 0068).
#[test]
fn a_mismatching_checkpoint_keeps_its_authors_chain_usable() {
    let cast = cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xc0;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let mut digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    digest.state_root = [0x5a; 32];
    story.tick();
    let checkpoint = story.space_record(0, &checkpoint_control(&digest, None), vec![last]);
    let renamed = RoomScopedControlAction::space_updated(
        &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new("Renamed after a checkpoint".to_string()).unwrap()),
            description: None,
            ext: Default::default(),
        },
    )
    .unwrap();
    story.tick();
    let after = story.space_record(0, &renamed, vec![checkpoint]);
    let evaluator = evaluate(&story.inputs());
    assert_wrong_roots(&evaluator, checkpoint);
    assert_eq!(verdict(&evaluator, after), GovernanceVerdict::Effective);
}

/// P-SPACE-CHECKPOINTS sections 2 and 3, ADR 0068: a checkpoint has effect
/// only once due, and its state root is checked by its users. One written at
/// the same heads with a state root leaving something out has effect but
/// fails the check, one following an effective checkpoint of its account
/// before 256 more records is refused, and the evaluator inserting the
/// history in any order and batch split judges them alike.
#[test]
fn checkpoint_has_effect_when_due_and_only_with_the_covered_roots() {
    let cast = cast();
    let mut story = Story::new(&cast, 71, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa0;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    assert_eq!(digest.covered_records, 256);
    let mut forged = digest.clone();
    forged.state_root = [0x5a; 32];
    story.tick();
    let mismatch = story.space_record(1, &checkpoint_control(&forged, None), vec![last]);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let first = story.space_record(0, &checkpoint_control(&digest, None), vec![]);
    story.tick();
    let more = story.invite(0, AccountId::from_bytes([0x77; 32]), vec![]);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[more])
        .unwrap();
    story.tick();
    let early = story.space_record(0, &checkpoint_control(&digest, Some(first)), vec![]);

    let inputs = story.inputs();
    let evaluator = evaluate(&inputs);
    assert_wrong_roots(&evaluator, mismatch);
    assert_eq!(evaluator.verify_checkpoint(first), Some(true));
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, early),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::CheckpointNotDue
        ))
    );
    let mut rng = SplitMix64(71);
    let shuffled = evaluate_shuffled(&inputs, &mut rng);
    for checkpoint in [mismatch, first, early] {
        assert_eq!(
            verdict(&shuffled, checkpoint),
            verdict(&evaluator, checkpoint)
        );
    }
}

/// P-SPACE-CHECKPOINTS slice SC2: an evaluator seeded with the frontiers and
/// checkpoint digests another derived -- as a restart reads them from the
/// governance tables -- reaches exactly its verdicts, frontiers and cut
/// components, and a seeded frontier naming a chain it does not hold is
/// derived anew.
#[test]
fn seeded_frontiers_and_digests_equal_derived_ones() {
    let cast = cast();
    for (family, seeds, denials, roles, devices, transfers) in families() {
        for seed in 1..=seeds.min(4) {
            println!("{family} seed {seed}");
            let (room, history) =
                random_mixed_history(&cast, seed, denials, roles, devices, transfers, true);
            let state = reduce_scoped_space(room, &history).unwrap();
            let derivation = derive(&history, &state);
            let records = Records::of(&history);
            let derived = evaluate(&derivation.inputs);
            let expected = outcome(&derived);
            let mut frontiers: BTreeMap<RoomOperationId, Frontier> = expected.1.clone();
            if let Some(frontier) = frontiers.values_mut().next() {
                let bogus = ChainRef::from_bytes([0xee; 32]);
                *frontier = Frontier::from_chains(
                    frontier
                        .chains()
                        .map(|(chain, maxima)| (*chain, maxima.to_vec()))
                        .chain([(bogus, vec![RoomOperationId::from_bytes([0xee; 32])])]),
                );
            }
            let mut seeded = GovernanceEvaluator::new(room, NOW_MS);
            seeded.seed(frontiers, BTreeMap::new());
            seeded.insert(derivation.inputs.clone());
            let differing = outcome_differences(&records, &expected, &outcome(&seeded));
            assert!(
                differing.is_empty(),
                "{family} seed {seed}: seeded differs:
{}",
                differing.join(
                    "
"
                )
            );
        }
    }
}

/// P-SPACE-CHECKPOINTS slice SC2: a checkpoint digest stored and read back
/// is the same digest, and is taken instead of a recomputation.
#[test]
fn a_stored_checkpoint_digest_reads_back_and_is_taken() {
    let cast = cast();
    let mut story = Story::new(&cast, 73, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa1;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    assert_eq!(
        crate::CheckpointDigest::from_bytes(&digest.to_bytes()),
        Some(digest.clone())
    );
    assert_eq!(crate::CheckpointDigest::from_bytes(&[0; 3]), None);
    story.tick();
    let checkpoint = story.space_record(0, &checkpoint_control(&digest, None), vec![]);
    let inputs = story.inputs();
    let evaluator = evaluate(&inputs);
    assert_eq!(evaluator.checkpoint_digest(checkpoint), Some(&digest));
    // A stored digest the record's roots do not match is what this device's
    // check reads (ADR 0068); the verdict reads no root.
    let mut forged = digest.clone();
    forged.state_root = [0x11; 32];
    let mut seeded = GovernanceEvaluator::new(story.room(), NOW_MS);
    seeded.seed(BTreeMap::new(), BTreeMap::from([(checkpoint, forged)]));
    seeded.insert(inputs);
    assert_wrong_roots(&seeded, checkpoint);
}

fn member_cap_cast() -> Vec<Author> {
    let mut cast = cast();
    cast.push(Author {
        key: DeviceKeyBundle::generate(1, &mut Entropy(31)).unwrap(),
        account: AccountId::from_bytes([31; 32]),
        manifest: ManifestId::from_bytes([32; 32]),
    });
    cast
}

/// An epoch of `story`'s Space key line (P-KEY-BUNDLE section 1) announced
/// by `author` in the Space scope, resting on `parents`: its record and its
/// epoch id.
fn space_line_epoch(
    story: &mut Story<'_>,
    author: usize,
    parents: Vec<RoomOperationId>,
) -> (RoomOperationId, hub_core::ids::ChannelKeyEpochId) {
    use hub_core::{
        channel_key_epoch::ChannelKeyEpochIdBody,
        room_scoped_control::{
            ChannelKeyEpochAnnouncementAction, ChannelKeyEpochReasonKind, derive_space_key_line_id,
        },
    };
    story.tick();
    let cast = story.builder.cast;
    let epoch = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: story.room(),
        channel_id: derive_space_key_line_id(story.room()),
        epoch: 1,
        issuer_account_id: cast[author].account,
        issuer_device_id: cast[author].key.device_id(),
        issuer_device_generation: cast[author].key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: None,
        key_commitment: [7; 32],
    };
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch,
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    let record = story.space_record(author, &control, parents);
    (record, derive_channel_key_epoch_id(&epoch).unwrap())
}

/// An epoch of `channel` announced by `author` in the channel's scope, after
/// `previous`, under `anchor` when one is given: its record, its epoch id and
/// its id body.
fn channel_epoch(
    story: &mut Story<'_>,
    author: usize,
    channel: RoomChannelId,
    epoch: u32,
    previous: Option<ChannelKeyEpochIdBody>,
    anchor: Option<RoomScopedAnchor>,
    parents: Vec<RoomOperationId>,
) -> (
    RoomOperationId,
    hub_core::ids::ChannelKeyEpochId,
    ChannelKeyEpochIdBody,
) {
    story.tick();
    let cast = story.builder.cast;
    let body = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: story.room(),
        channel_id: channel,
        epoch,
        issuer_account_id: cast[author].account,
        issuer_device_id: cast[author].key.device_id(),
        issuer_device_generation: cast[author].key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: previous
            .as_ref()
            .map(|previous| derive_channel_key_epoch_id(previous).unwrap()),
        key_commitment: story.builder.nonce(),
    };
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: body,
        reason: if previous.is_some() {
            ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED
        } else {
            ChannelKeyEpochReasonKind::INITIAL
        },
        ext: Default::default(),
    };
    let mut control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    if let Some(anchor) = anchor {
        control = control.anchored(anchor);
    }
    let record = story.channel_record(author, channel, &control, parents);
    (record, derive_channel_key_epoch_id(&body).unwrap(), body)
}

/// A channel-scope loss: revokes `grant` of `channel` as `author`'s record in
/// that channel.
fn revoke_channel_grant(
    story: &mut Story<'_>,
    author: usize,
    channel: RoomChannelId,
    grant: RoomOperationId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomChannelAccessRevokedAction {
        version: WireVersion::new(),
        grant_operation_id: grant,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_access_revoked(&action).unwrap();
    story.channel_record(author, channel, &control, parents)
}

/// An epoch of the Space key line, like [`space_line_epoch`] but naming
/// `previous` and resting on `parents`: the shape a reader's successor uses.
fn space_line_epoch_after(
    story: &mut Story<'_>,
    author: usize,
    previous: Option<ChannelKeyEpochIdBody>,
    parents: Vec<RoomOperationId>,
) -> (
    RoomOperationId,
    hub_core::ids::ChannelKeyEpochId,
    ChannelKeyEpochIdBody,
) {
    story.tick();
    let cast = story.builder.cast;
    let body = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: story.room(),
        channel_id: derive_space_key_line_id(story.room()),
        epoch: previous.map_or(1, |body| body.epoch + 1),
        issuer_account_id: cast[author].account,
        issuer_device_id: cast[author].key.device_id(),
        issuer_device_generation: cast[author].key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: previous
            .as_ref()
            .map(|previous| derive_channel_key_epoch_id(previous).unwrap()),
        key_commitment: story.builder.nonce(),
    };
    let action = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: body,
        reason: if previous.is_some() {
            ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED
        } else {
            ChannelKeyEpochReasonKind::INITIAL
        },
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_key_epoch(&action).unwrap();
    let record = story.space_record(author, &control, parents);
    (record, derive_channel_key_epoch_id(&body).unwrap(), body)
}

/// P-KEY-BUNDLE section 1 (slice KB2): an INITIAL Space-line epoch is
/// announced in the Space scope by a member holding `manage_channels` (D5),
/// and its epoch is the line's current one; a member who never held the bit
/// is refused. A current reader's successor for a Space loss is covered by
/// `a_reader_rotates_the_space_line_for_a_space_loss`.
#[test]
fn space_line_announcement_needs_manage_channels() {
    let cast = cast();
    let bits = RoomPermissions::VIEW_CHANNEL
        .union(RoomPermissions::SEND_MESSAGE)
        .union(RoomPermissions::INVITE);
    let mut story = Story::new(&cast, 81, bits);
    let (member, third) = join_both(&mut story);
    let (owned, owned_epoch) = space_line_epoch(&mut story, 0, vec![member, third]);
    let (denied, _) = space_line_epoch(&mut story, 2, vec![owned]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, owned), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, denied),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        ))
    );
    let state = evaluator.state();
    assert_eq!(
        state
            .channel_key_epoch(state.space_line())
            .map(|epoch| epoch.epoch_id),
        Some(owned_epoch)
    );
}

/// Final red-team finding 6: two announcements of one epoch body -- hence one
/// epoch id -- with different extension regions are one effective epoch, not
/// two. The evaluator and the fold both keep the smaller operation id and
/// reject the other.
#[test]
fn a_same_id_epoch_with_a_different_ext_is_not_a_second_effective_epoch() {
    use hub_core::room_scoped_control::ChannelKeyHistory;

    let cast = cast();
    let mut story = Story::new(&cast, 87, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, first_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let room = story.room();
    let author = &cast[0];
    story.tick();
    let body = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: channel,
        epoch: 2,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: Some(derive_channel_key_epoch_id(&first_body).unwrap()),
        key_commitment: story.builder.nonce(),
    };
    let bare = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: body,
        reason: ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        ext: Default::default(),
    };
    let stripped = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: body,
        reason: ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED,
        ext: ChannelKeyEpochExtensions {
            history: Some(ChannelKeyHistory {
                key_commitment: [44; 32],
                link: None,
            }),
            ..Default::default()
        },
    };
    let draft_bare = story.builder.channel_draft(
        channel,
        &RoomScopedControlAction::channel_key_epoch(&bare).unwrap(),
    );
    let draft_stripped = story.builder.channel_draft(
        channel,
        &RoomScopedControlAction::channel_key_epoch(&stripped).unwrap(),
    );
    let place = story.builder.place(0, &super::channel_scope(room, channel));
    let (first_id, _) = story.builder.sign_at(0, draft_bare, place);
    let (second_id, _) = story.builder.sign_at(0, draft_stripped, place);
    assert_ne!(first_id, second_id);
    assert_eq!(
        derive_channel_key_epoch_id(&body).unwrap(),
        derive_channel_key_epoch_id(&body).unwrap(),
        "the same body is the same epoch id"
    );
    let (winner, loser) = if first_id < second_id {
        (first_id, second_id)
    } else {
        (second_id, first_id)
    };
    let inputs = story.inputs();
    let loser_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == loser)
        .cloned()
        .unwrap();
    let winner_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == winner)
        .cloned()
        .unwrap();
    let rest: Vec<_> = inputs
        .into_iter()
        .filter(|input| {
            !matches!(
                input.operation.unsigned.operation_id,
                id if id == first_id || id == second_id
            )
        })
        .collect();
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let report = evaluator.insert(rest);
    assert!(report.refused.is_empty(), "{report:?}");
    // Insert the larger id first, so the smaller duplicate arriving second
    // must re-judge it and take the line.
    let report = evaluator.insert(vec![loser_input]);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(verdict(&evaluator, loser), GovernanceVerdict::Effective);
    let report = evaluator.insert(vec![winner_input]);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, winner), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, loser),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochAlreadyInitialized
        ))
    );
    let live = evaluator.state();
    assert_eq!(
        live.channel_key_epoch(channel)
            .map(|epoch| epoch.operation_id),
        Some(winner)
    );
    let state = fold(&story);
    assert!(state.is_effective(winner));
    assert_eq!(
        state.rejection_reason(loser),
        Some(&ScopedRejectReason::ChannelKeyEpochAlreadyInitialized)
    );
    let _ = (member, third, first_id);
}

/// ROOM-D01 NEW-2: a rotation of a long line costs the same as one of a
/// short line. Before, every epoch joined a bucket the line's INITIAL read
/// whole, so each rotation re-judged the INITIAL and rescanned the whole
/// line: O(line length) per rotation, O(n^2) over the line's life.
#[test]
fn a_rotation_costs_the_same_on_a_long_line() {
    let short = last_rotation_cost(8);
    let long = last_rotation_cost(48);
    assert_eq!(
        short, long,
        "judgments and ancestry visits of one rotation do not grow with the line"
    );
}

/// The judgments and ancestry visits that inserting the last of `epochs`
/// epochs of one line costs.
fn last_rotation_cost(epochs: u32) -> (u64, u64) {
    let cast = cast();
    let mut story = Story::new(&cast, 88, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (initial, _, mut body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let mut previous = initial;
    for epoch in 2..=epochs {
        let (next, _, next_body) = channel_epoch(
            &mut story,
            0,
            channel,
            epoch,
            Some(body),
            None,
            vec![previous],
        );
        previous = next;
        body = next_body;
    }
    let inputs = story.inputs();
    let (last, prefix) = inputs.split_last().expect("a line of epochs");
    assert_eq!(last.operation.unsigned.operation_id, previous);
    let mut evaluator = evaluate(prefix);
    let (judged, visits) = (evaluator.judgments(), evaluator.ancestry_walk_visits());
    let report = evaluator.insert(vec![last.clone()]);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(verdict(&evaluator, initial), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, previous), GovernanceVerdict::Effective);
    let _ = (member, third);
    (
        evaluator.judgments() - judged,
        evaluator.ancestry_walk_visits() - visits,
    )
}

/// Review R1: a late lower-id concurrent INITIAL never rejects an
/// established line. Both INITIALs stand in every arrival order, the
/// established line's 70 successors keep their effect, and its newest epoch
/// stays current (highest number, then lowest id), on the evaluator and the
/// fold alike.
#[test]
fn a_late_lower_id_initial_is_judged_alike_in_any_arrival_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 89, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    // Two concurrent INITIALs from the owner's two devices.
    let (a, _, a_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let (b, _, b_body) = channel_epoch(&mut story, 1, channel, 1, None, None, vec![grant]);
    let (low, (high, high_body, high_author)) = if a < b {
        (a, (b, b_body, 1))
    } else {
        (b, (a, a_body, 0))
    };
    // 70 successors on the higher-id INITIAL, past the old 64 cap.
    let (mut previous, mut body) = (high, high_body);
    let mut chain = vec![high];
    for epoch in 2..=71 {
        let (next, _, next_body) = channel_epoch(
            &mut story,
            high_author,
            channel,
            epoch,
            Some(body),
            None,
            vec![previous],
        );
        chain.push(next);
        previous = next;
        body = next_body;
    }
    let inputs = story.inputs();
    let (late, rest): (Vec<_>, Vec<_>) = inputs
        .iter()
        .cloned()
        .partition(|input| input.operation.unsigned.operation_id == low);
    // Peer one: the lower-id INITIAL with the rest at once.
    let at_once = evaluate(&inputs);
    // Peer two: the higher-id line first, the lower-id INITIAL last.
    let mut late_peer = evaluate(&rest);
    let report = late_peer.insert(late);
    assert!(report.refused.is_empty(), "{report:?}");
    for input in &inputs {
        let id = input.operation.unsigned.operation_id;
        assert_eq!(
            verdict(&at_once, id),
            verdict(&late_peer, id),
            "every record judged alike in both arrival orders"
        );
    }
    assert_eq!(verdict(&late_peer, low), GovernanceVerdict::Effective);
    for epoch in &chain {
        assert_eq!(verdict(&late_peer, *epoch), GovernanceVerdict::Effective);
    }
    for peer in [&at_once, &late_peer] {
        assert_eq!(
            peer.state()
                .channel_key_epoch(channel)
                .map(|epoch| epoch.operation_id),
            Some(previous),
            "the established line's newest epoch stays current"
        );
    }
    let state = fold(&story);
    assert!(state.is_effective(low));
    for epoch in &chain {
        assert!(state.is_effective(*epoch));
    }
    let _ = (member, third);
}

/// Review R1: two concurrent INITIALs of one line both stand, and the
/// current epoch is the lower operation id of the two, in both arrival
/// orders, on the evaluator and the fold alike.
#[test]
fn concurrent_initials_both_stand_and_the_lower_id_is_current() {
    let cast = cast();
    let mut story = Story::new(&cast, 90, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (a, _, _) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let (b, _, _) = channel_epoch(&mut story, 1, channel, 1, None, None, vec![grant]);
    let low = a.min(b);
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    let last = reversed.len() - 1;
    reversed.swap(last - 1, last);
    for order in [inputs, reversed] {
        let evaluator = evaluate(&order);
        for id in [a, b] {
            assert_eq!(verdict(&evaluator, id), GovernanceVerdict::Effective);
        }
        assert_eq!(
            evaluator
                .state()
                .channel_key_epoch(channel)
                .map(|epoch| epoch.operation_id),
            Some(low)
        );
    }
    let state = fold(&story);
    assert!(state.is_effective(a) && state.is_effective(b));
    let _ = (member, third);
}

/// Holders review finding 5: who may rotate is asked before the line's
/// INITIALs are read, so a refused author's INITIAL scans nothing, while a
/// manager's INITIAL scans the line once.
#[test]
fn a_refused_authors_initial_scans_no_initials() {
    let cast = cast();
    let mut story = Story::new(&cast, 93, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let inputs = story.inputs();
    let mut evaluator = evaluate(&inputs);
    // A plain member (no `manage_channels`) signs an INITIAL.
    let (refused, _, _) = channel_epoch(&mut story, 2, channel, 1, None, None, vec![grant]);
    let refused_input = story
        .inputs()
        .into_iter()
        .find(|input| input.operation.unsigned.operation_id == refused)
        .unwrap();
    crate::governance::take_initial_scans_for_test();
    evaluator.insert(vec![refused_input]);
    assert_ne!(verdict(&evaluator, refused), GovernanceVerdict::Effective);
    assert_eq!(crate::governance::take_initial_scans_for_test(), 0);
    let (honest, _, _) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let honest_input = story
        .inputs()
        .into_iter()
        .find(|input| input.operation.unsigned.operation_id == honest)
        .unwrap();
    evaluator.insert(vec![honest_input]);
    assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
    assert!(crate::governance::take_initial_scans_for_test() >= 1);
    let _ = (member, third);
}

/// Review G1(c): a rotation is never dated before its predecessor's
/// announcement beyond the future-dated slack, even when it does not name
/// the predecessor as a causal parent; one dated after it stands. Alike in
/// both arrival orders.
#[test]
fn a_rotation_dated_before_its_predecessor_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 92, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let saved = story.builder.step;
    // The INITIAL at about 400 s, the backdated rotation at about 1 s.
    story.builder.step = usize::try_from((400_000 - 1_000) * 2).expect("a story date");
    let (initial, _, body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let after = story.builder.step;
    story.builder.step = saved;
    let (backdated, _, _) = channel_epoch(&mut story, 1, channel, 2, Some(body), None, vec![grant]);
    story.builder.step = after;
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    let last = reversed.len() - 1;
    reversed.swap(last - 1, last);
    for order in [inputs, reversed] {
        let evaluator = evaluate(&order);
        assert_eq!(verdict(&evaluator, initial), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(&evaluator, backdated),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::ClockBeforeParent
            ))
        );
    }
    let (honest, _, _) = channel_epoch(&mut story, 0, channel, 2, Some(body), None, vec![initial]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
    let _ = (member, third);
}

/// Review R3: an INITIAL without effect -- by an Admin removed more than the
/// window before it -- blocks nothing: the owner's later
/// INITIAL that has it in its causal past still makes the channel's line,
/// in every arrival order.
#[test]
fn an_ineffective_initial_in_the_past_does_not_block_the_line() {
    let cast = cast();
    let mut story = Story::new(&cast, 91, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let appointment = story.appoint(0, MEMBER, member, vec![third]);
    let removal = story.remove_admin(0, appointment, vec![appointment]);
    // The removed Admin signs an INITIAL past the window: no effect, never a
    // line.
    story.builder.step += usize::try_from(2 * (hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 10_000))
        .expect("a story date");
    let (stray, _, _) = channel_epoch(&mut story, 2, channel, 1, None, None, vec![grant]);
    let _ = removal;
    let (honest, _, _) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![stray]);
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    let last = reversed.len() - 1;
    reversed.swap(last - 1, last);
    for order in [inputs, reversed] {
        let evaluator = evaluate(&order);
        assert!(matches!(
            verdict(&evaluator, stray),
            GovernanceVerdict::NoEffect(_)
        ));
        assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
        assert_eq!(
            evaluator
                .state()
                .channel_key_epoch(channel)
                .map(|epoch| epoch.operation_id),
            Some(honest)
        );
    }
    let state = fold(&story);
    assert!(state.is_effective(honest));
    let _ = (member, third);
}

/// Final red-team finding 4, review R1: an INITIAL that already had the
/// line's INITIAL in its causal past re-initialises nothing -- no effect,
/// never a rejection -- exactly as the fold judges it, so it cannot replace
/// the line and what names it still resolves.
#[test]
fn a_second_initial_epoch_is_refused_by_the_evaluator() {
    let cast = cast();
    let mut story = Story::new(&cast, 86, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, _) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let (second, _, _) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![first]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, second),
        no_effect(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized)
    );
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, first, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        second,
        no_effect(ScopedRejectReason::ChannelKeyEpochAlreadyInitialized),
    );
    let _ = (member, third);
}

/// The deep red-team round: a current reader cannot announce an epoch, even
/// after a real kick, and a confederate's voluntary leave does not help.
#[test]
fn a_reader_cannot_announce_an_epoch() {
    let cast = cast();
    let mut story = Story::new(&cast, 82, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, first_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let (reader, _, _) = channel_epoch(
        &mut story,
        4,
        channel,
        2,
        Some(first_body),
        Some(space_anchor(vec![kick])),
        vec![first],
    );
    let (manager, _, _) = channel_epoch(
        &mut story,
        0,
        channel,
        2,
        Some(first_body),
        None,
        vec![first],
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, reader),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        )),
        "a reader cannot announce an epoch even after a kick"
    );
    assert_eq!(verdict(&evaluator, manager), GovernanceVerdict::Effective);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        reader,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied,
        )),
    );
    assert_verdict_matches_fold(&evaluator, &state, manager, GovernanceVerdict::Effective);
}

/// The red-team's confederate-leave excuse: a voluntary leave is a loss, but
/// it cannot fund a non-manager's rotation.
#[test]
fn a_reader_cannot_use_a_confederate_leave() {
    let cast = cast();
    let mut story = Story::new(&cast, 83, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, first_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let leave = story.deny(
        4,
        RoomScopedDenialKind::MEMBER_LEFT,
        THIRD,
        Some(third),
        vec![third],
    );
    let (reader, _, _) = channel_epoch(
        &mut story,
        2,
        channel,
        2,
        Some(first_body),
        Some(space_anchor(vec![leave])),
        vec![first],
    );
    let (manager, _, _) = channel_epoch(
        &mut story,
        0,
        channel,
        2,
        Some(first_body),
        None,
        vec![first],
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, leave), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, reader),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        )),
        "a confederate's leave is no reader rotation"
    );
    assert_eq!(verdict(&evaluator, manager), GovernanceVerdict::Effective);
    let _ = member;
}

/// Another channel's loss cannot witness a rotation, and a reader cannot
/// answer a real kick in this channel either.
#[test]
fn a_reader_cannot_answer_another_channels_loss() {
    let cast = cast();
    let mut story = Story::new(&cast, 84, reader_bits());
    let (member, third) = join_both(&mut story);
    let (a, a_creation) = story.create_channel(0);
    let (b, b_creation) = story.create_channel(0);
    let a_grant = story.grant(0, a, RoomChannelAccessGrantee::Everyone, vec![a_creation]);
    let b_grant = story.grant(0, b, RoomChannelAccessGrantee::Everyone, vec![b_creation]);
    let (a_epoch, _, _) = channel_epoch(&mut story, 0, a, 1, None, None, vec![a_grant]);
    let (b_epoch, _, b_epoch_body) = channel_epoch(&mut story, 0, b, 1, None, None, vec![b_grant]);
    let a_loss = revoke_channel_grant(&mut story, 0, a, a_grant, vec![a_epoch]);
    let mixed_b = channel_epoch(
        &mut story,
        0,
        b,
        2,
        Some(b_epoch_body),
        Some(space_anchor(vec![third, a_loss])),
        vec![b_epoch],
    );
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let reader_b = channel_epoch(
        &mut story,
        4,
        b,
        2,
        Some(b_epoch_body),
        Some(space_anchor(vec![kick])),
        vec![b_epoch],
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, a_loss), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, mixed_b.0),
        GovernanceVerdict::Reject(GovernanceRejectReason::InvalidAnchor),
        "a channel-scope loss in another channel is no anchor witness"
    );
    assert_eq!(
        verdict(&evaluator, reader_b.0),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        )),
        "a reader cannot answer even a real kick"
    );
}

/// MEDIUM 4: two equal-number epoch announcements, naming the same
/// predecessor, pick the same current epoch in the evaluator and the fold:
/// the smallest operation id, the first one canonical order admits.
#[test]
fn concurrent_epoch_announcements_pick_one_current() {
    let cast = cast();
    let mut story = Story::new(&cast, 86, member_bits());
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, first_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let (left, _, _) = channel_epoch(
        &mut story,
        0,
        channel,
        2,
        Some(first_body),
        None,
        vec![first],
    );
    let (right, _, _) = channel_epoch(
        &mut story,
        1,
        channel,
        2,
        Some(first_body),
        None,
        vec![first],
    );
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, left), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, right), GovernanceVerdict::Effective);
    let expected = left.min(right);
    assert_eq!(
        evaluator
            .state()
            .channel_key_epoch(channel)
            .map(|epoch| epoch.operation_id),
        Some(expected)
    );
    assert_eq!(
        fold(&story)
            .channel_key_epoch(channel)
            .map(|epoch| epoch.operation_id),
        Some(expected),
        "the fold keeps the first canonical announcement, the lower id"
    );
}

/// A manager rotates the Space line after a loss; a current reader cannot.
#[test]
fn a_manager_rotates_the_space_line_and_a_reader_cannot() {
    let cast = cast();
    let mut story = Story::new(&cast, 87, reader_bits());
    let (member, third) = join_both(&mut story);
    let (line, _, line_body) = space_line_epoch_after(&mut story, 0, None, vec![third]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let (manager, _, _) = space_line_epoch_after(&mut story, 0, Some(line_body), vec![kick, line]);
    let (reader, _, _) = space_line_epoch_after(&mut story, 4, Some(line_body), vec![kick, line]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, manager), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, reader),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        )),
        "a reader cannot rotate the Space line"
    );
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, manager, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        reader,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied,
        )),
    );
}

/// A manager's successor still works when its previous epoch is a checkpoint
/// stub; a reader's does not.
#[test]
fn a_manager_rotates_after_a_checkpoint_stub_previous_epoch_and_a_reader_cannot() {
    let cast = cast();
    let mut story = Story::new(&cast, 88, reader_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let (first, _, first_body) = channel_epoch(&mut story, 0, channel, 1, None, None, vec![grant]);
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let (manager, _, _) = channel_epoch(
        &mut story,
        0,
        channel,
        2,
        Some(first_body),
        None,
        vec![first],
    );
    let (reader, _, _) = channel_epoch(
        &mut story,
        4,
        channel,
        2,
        Some(first_body),
        Some(space_anchor(vec![kick])),
        vec![first],
    );
    let full = evaluate(&story.inputs());
    assert_eq!(verdict(&full, manager), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&full, reader),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        ))
    );
    let stub = full.stub(first).expect("the epoch has a stub");
    assert_eq!(stub.ext.epoch, Some(1));

    let inputs: Vec<_> = story
        .inputs()
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != first)
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(first, stub)]));
    let report = pruned.insert(inputs);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(
        verdict(&pruned, manager),
        GovernanceVerdict::Effective,
        "a manager's successor names the stubbed previous epoch"
    );
    assert_eq!(
        verdict(&pruned, reader),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::ChannelKeyEpochPermissionDenied
        )),
        "a reader still cannot announce one"
    );
}

/// P-KEY-BUNDLE: a root carrier that commits to its bundle still stands, and
/// a channel announcement bound to it does too.
#[test]
fn a_root_carrier_committing_to_a_bundle_has_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 83, member_bits());
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let room = story.room();
    let line = derive_space_key_line_id(room);
    let audience = space_audience_id(room).unwrap();
    let author = &cast[0];

    story.tick();
    let epoch = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: line,
        epoch: 1,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: None,
        key_commitment: [9; 32],
    };
    let carrier_id = derive_channel_key_epoch_id(&epoch).unwrap();
    let root_epoch = AudienceRootEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        audience_id: audience,
        epoch: 1,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: epoch.nonce,
    };
    let anchor = space_anchor(vec![story.genesis]);
    let root = AudienceRootContext {
        root_id: derive_audience_root_epoch_id(&root_epoch).unwrap(),
        epoch: root_epoch,
        key_commitment: [7; 32],
        history_commitment: [8; 32],
        anchor: anchor.clone(),
        previous_root_id: None,
        ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
    };
    let carrier = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch,
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: ChannelKeyEpochExtensions {
            key_bundle: Some(ChannelKeyBundleCommitment {
                hash: [7; 32],
                bytes: 1,
                chunks: 1,
            }),
            audience: Some(AudienceChannelBinding {
                root_id: root.root_id,
                policy_stamp: [0; 32],
                audience_id: audience,
                channel: line,
                epoch: carrier_id,
                operation: None,
            }),
            audience_root: Some(root.clone()),
            ..Default::default()
        },
    };
    let control = RoomScopedControlAction::channel_key_epoch(&carrier)
        .unwrap()
        .anchored(anchor);
    let carrier = story.space_record(0, &control, vec![story.genesis]);

    story.tick();
    let channel_epoch = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: channel,
        epoch: 1,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: None,
        key_commitment: [1; 32],
    };
    let announcement = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch: ChannelKeyEpochIdBody {
            previous_epoch_id: None,
            key_commitment: [10; 32],
            ..channel_epoch
        },
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: ChannelKeyEpochExtensions {
            audience: Some(AudienceChannelBinding {
                root_id: root.root_id,
                policy_stamp: audience_policy_stamp(room, channel, [grant]),
                audience_id: audience,
                channel: line,
                epoch: carrier_id,
                operation: Some(carrier),
            }),
            ..Default::default()
        },
    };
    let control = RoomScopedControlAction::channel_key_epoch(&announcement).unwrap();
    let announcement = story.channel_record(0, channel, &control, vec![creation, grant]);

    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, grant), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, carrier), GovernanceVerdict::Effective);
    assert_eq!(
        verdict(&evaluator, announcement),
        GovernanceVerdict::Effective
    );
}

/// ROOM-D01 final round: a Space-scope root carrier names its audience
/// root's Space heads in its anchor. A peer missing one of them waits for it
/// instead of refusing the carrier as an invalid anchor.
#[test]
fn a_space_root_carrier_waits_for_an_unknown_anchor_head() {
    let cast = cast();
    let mut story = Story::new(&cast, 84, member_bits());
    let (channel, creation) = story.create_channel(0);
    let _grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let room = story.room();
    let line = derive_space_key_line_id(room);
    let audience = space_audience_id(room).unwrap();
    let author = &cast[0];
    let head = story.invite(0, THIRD, vec![story.genesis]);

    story.tick();
    let epoch = ChannelKeyEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        channel_id: line,
        epoch: 1,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: story.builder.nonce(),
        previous_epoch_id: None,
        key_commitment: [9; 32],
    };
    let carrier_id = derive_channel_key_epoch_id(&epoch).unwrap();
    let root_epoch = AudienceRootEpochIdBody {
        version: WireVersion::new(),
        room_id: room,
        audience_id: audience,
        epoch: 1,
        issuer_account_id: author.account,
        issuer_device_id: author.key.device_id(),
        issuer_device_generation: author.key.generation(),
        nonce: epoch.nonce,
    };
    let anchor = space_anchor(vec![head]);
    let root = AudienceRootContext {
        root_id: derive_audience_root_epoch_id(&root_epoch).unwrap(),
        epoch: root_epoch,
        key_commitment: [7; 32],
        history_commitment: [8; 32],
        anchor: anchor.clone(),
        previous_root_id: None,
        ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
    };
    let carrier = ChannelKeyEpochAnnouncementAction {
        version: WireVersion::new(),
        epoch,
        reason: ChannelKeyEpochReasonKind::INITIAL,
        ext: ChannelKeyEpochExtensions {
            audience: Some(AudienceChannelBinding {
                root_id: root.root_id,
                policy_stamp: [0; 32],
                audience_id: audience,
                channel: line,
                epoch: carrier_id,
                operation: None,
            }),
            audience_root: Some(root),
            ..Default::default()
        },
    };
    let control = RoomScopedControlAction::channel_key_epoch(&carrier)
        .unwrap()
        .anchored(anchor);
    let carrier = story.space_record(0, &control, vec![story.genesis]);

    let inputs = story.inputs();
    let head_input = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == head)
        .cloned()
        .expect("the anchor head is in the story");
    let rest: Vec<_> = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != head)
        .collect();
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let report = evaluator.insert(rest);
    assert!(report.refused.is_empty(), "{report:?}");
    assert!(
        matches!(
            verdict(&evaluator, carrier),
            GovernanceVerdict::Pending(GovernanceWait::Missing(missing)) if missing == vec![head]
        ),
        "the carrier waits for its missing Space head: {:?}",
        verdict(&evaluator, carrier)
    );
    let report = evaluator.insert(vec![head_input]);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(verdict(&evaluator, carrier), GovernanceVerdict::Effective);
}

/// ROOM-D01 final finding 5: when the previous root carrier is a checkpoint
/// stub, its optional region keeps the root id and root epoch, so a successor
/// root carrier still binds and takes effect.
#[test]
fn a_root_carrier_successor_survives_a_stubbed_previous_carrier() {
    let cast = cast();
    let mut story = Story::new(&cast, 85, member_bits());
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let room = story.room();
    let line = derive_space_key_line_id(room);
    let audience = space_audience_id(room).unwrap();
    let author = &cast[0];
    let anchor = space_anchor(vec![story.genesis]);
    let make_carrier = |story: &mut Story<'_>,
                        epoch: u32,
                        previous_epoch_id: Option<hub_core::ids::ChannelKeyEpochId>,
                        root_epoch: u32,
                        previous_root_id: Option<[u8; 32]>,
                        commitment: [u8; 32]| {
        story.tick();
        let body = ChannelKeyEpochIdBody {
            version: WireVersion::new(),
            room_id: room,
            channel_id: line,
            epoch,
            issuer_account_id: author.account,
            issuer_device_id: author.key.device_id(),
            issuer_device_generation: author.key.generation(),
            nonce: story.builder.nonce(),
            previous_epoch_id,
            key_commitment: commitment,
        };
        let carrier_id = derive_channel_key_epoch_id(&body).unwrap();
        let root_epoch_body = AudienceRootEpochIdBody {
            version: WireVersion::new(),
            room_id: room,
            audience_id: audience,
            epoch: root_epoch,
            issuer_account_id: author.account,
            issuer_device_id: author.key.device_id(),
            issuer_device_generation: author.key.generation(),
            nonce: body.nonce,
        };
        let root = AudienceRootContext {
            root_id: derive_audience_root_epoch_id(&root_epoch_body).unwrap(),
            epoch: root_epoch_body,
            key_commitment: [7; 32],
            history_commitment: [8; 32],
            anchor: anchor.clone(),
            previous_root_id,
            ext: hub_core::audience_key::AudienceRootContextExtensions::default(),
        };
        let action = ChannelKeyEpochAnnouncementAction {
            version: WireVersion::new(),
            epoch: body,
            reason: if previous_epoch_id.is_some() {
                ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED
            } else {
                ChannelKeyEpochReasonKind::INITIAL
            },
            ext: ChannelKeyEpochExtensions {
                audience: Some(AudienceChannelBinding {
                    root_id: root.root_id,
                    policy_stamp: [0; 32],
                    audience_id: audience,
                    channel: line,
                    epoch: carrier_id,
                    operation: None,
                }),
                audience_root: Some(root.clone()),
                ..Default::default()
            },
        };
        let control = RoomScopedControlAction::channel_key_epoch(&action)
            .unwrap()
            .anchored(anchor.clone());
        let record = story.space_record(0, &control, vec![story.genesis]);
        (record, body, root)
    };
    let (first, first_body, first_root) = make_carrier(&mut story, 1, None, 1, None, [9; 32]);
    let first_id = derive_channel_key_epoch_id(&first_body).unwrap();
    let (second, _, second_root) = make_carrier(
        &mut story,
        2,
        Some(first_id),
        2,
        Some(first_root.root_id),
        [10; 32],
    );

    let full = evaluate(&story.inputs());
    assert_eq!(verdict(&full, first), GovernanceVerdict::Effective);
    assert_eq!(verdict(&full, second), GovernanceVerdict::Effective);
    let stub = full.stub(first).expect("the first carrier has a stub");
    assert_eq!(stub.ext.epoch, Some(1));
    assert_eq!(stub.ext.root_id, Some(first_root.root_id));
    assert_eq!(stub.ext.root_epoch, Some(1));

    let inputs: Vec<_> = story
        .inputs()
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != first)
        .collect();
    let mut pruned = GovernanceEvaluator::new(room, NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(first, stub)]));
    let report = pruned.insert(inputs);
    assert!(report.refused.is_empty(), "{report:?}");
    assert_eq!(
        verdict(&pruned, second),
        GovernanceVerdict::Effective,
        "the successor binds through the stub's root context"
    );
    assert_eq!(second_root.previous_root_id, Some(first_root.root_id));
    let _ = grant;
}

/// P-KEY-BUNDLE, amendment 2026-10-06 (slice KB2): a Space-line epoch counts
/// as sealed to every member whose membership lies in its announcement's
/// causal past; a member joining after it is owed a reseal; a kick after it
/// exposes it.
#[test]
fn bundle_epoch_holders_follow_governance_order() {
    let cast = cast();
    let mut story = Story::new(&cast, 82, member_bits());
    let genesis = story.genesis;
    let invite_member = story.invite(0, MEMBER, vec![genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let (announcement, epoch_id) = space_line_epoch(&mut story, 0, vec![member]);
    let invite_third = story.invite(0, THIRD, vec![announcement]);
    let third = story.accept(4, invite_third, vec![invite_third]);

    let evaluator = evaluate(&story.inputs());
    let state = evaluator.state();
    let standing = evaluator
        .bundle_epoch_standing(&state, epoch_id)
        .expect("the epoch has effect");
    assert_eq!(standing.announcement, announcement);
    assert_eq!(standing.line, state.space_line());
    assert_eq!(standing.holders, BTreeSet::from([OWNER, MEMBER]));
    assert_eq!(standing.owed, BTreeSet::from([THIRD]));
    assert!(!standing.exposed);

    story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![third],
    );
    let evaluator = evaluate(&story.inputs());
    let state = evaluator.state();
    let standing = evaluator
        .bundle_epoch_standing(&state, epoch_id)
        .expect("the epoch has effect");
    assert_eq!(standing.holders, BTreeSet::from([OWNER]));
    assert_eq!(standing.owed, BTreeSet::from([THIRD]));
    assert!(
        standing.exposed,
        "the kick after the announcement exposed it"
    );
}

/// P-KEY-BUNDLE section 1 (slice KB2): a channel's line is judged at an
/// anchor: the Space's while its grant to everyone stood among the heads,
/// its own once the anchor holds the grant's revocation, and its own before
/// any grant.
#[test]
fn channel_line_is_judged_at_the_anchor() {
    let cast = cast();
    let mut story = Story::new(&cast, 83, member_bits());
    let (channel, creation) = story.create_channel(0);
    let opened = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    story.tick();
    let action = hub_core::room_scoped_control::RoomChannelAccessRevokedAction {
        version: WireVersion::new(),
        grant_operation_id: opened,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_access_revoked(&action).unwrap();
    let closed = story.channel_record(0, channel, &control, vec![opened]);
    let evaluator = evaluate(&story.inputs());
    let space_line = evaluator.state().space_line();
    assert_eq!(
        evaluator.channel_line_at(channel, space_line, &[creation]),
        channel
    );
    assert_eq!(
        evaluator.channel_line_at(channel, space_line, &[story.genesis, opened]),
        space_line
    );
    assert_eq!(
        evaluator.channel_line_at(channel, space_line, &[closed]),
        channel
    );
}

#[test]
fn an_acceptance_past_the_member_cap_has_effect() {
    let cast = cast();
    let mut story = Story::new(&cast, 76, member_bits());
    let (member, third) = join_both(&mut story);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, member), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, third), GovernanceVerdict::Effective);
}

/// Builds and incrementally evaluates a `members`-member Space, renames a
/// channel `channel_updates` times on one causal chain and records `losses`
/// member leaves, then prints N4's clock-fallback count and N5's frontier
/// memory. Every record is signed under the production-derived header.
fn measure_member_space(members: usize, channel_updates: usize, losses: usize) {
    let _no_self_denial_cross_check = crate::governance::without_self_denial_cross_check();
    let started = std::time::Instant::now();
    let mut cast = cast();
    for index in 0..members - 2 {
        let mut account = [0xe1; 32];
        account[..4].copy_from_slice(&(index as u32).to_be_bytes());
        let mut manifest = [0xe2; 32];
        manifest[..4].copy_from_slice(&(index as u32).to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index % 255 + 1) as u8)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    let joiners: Vec<usize> = [2, 4].into_iter().chain(5..cast.len()).collect();
    assert_eq!(joiners.len(), members);

    let mut story = SignedPermissionStory::new(&cast, 84, member_bits());
    let mut acceptances = Vec::with_capacity(joiners.len());
    for (done, &author) in joiners.iter().enumerate() {
        acceptances.push((author, story.join(author)));
        if (done + 1) % 100 == 0 {
            eprintln!(
                "N4/N5: {}/{members} joins built in {:?}",
                done + 1,
                started.elapsed()
            );
        }
    }
    let channel = story.channel();
    let mut previous_update = None;
    let updates = channel_updates.min(members);
    for (done, &author) in joiners.iter().take(updates).enumerate() {
        let action = RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new(format!("member {} channel", author)).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap();
        // One causal chain of updates, so every later clock joins all the
        // chains before it.
        story.parents = previous_update.map(|id| vec![id]);
        previous_update = Some(story.control(author, Some(channel), action));
        if (done + 1) % 100 == 0 {
            eprintln!(
                "N4/N5: {}/{updates} channel updates built in {:?}",
                done + 1,
                started.elapsed()
            );
        }
    }
    // Every join was admitted, so the fixture really is a live Space with a
    // heavily shared subject.
    let joined = story.evaluator.state().member_count();
    assert!(joined >= members - 1, "only {joined} members joined");
    // The losses: the records that keep a derived frontier for the
    // evaluator's life.
    let losses = losses.min(members);
    for &(author, acceptance) in acceptances.iter().take(losses) {
        let action = RoomScopedControlAction::denial(&RoomScopedDenialAction {
            version: WireVersion::new(),
            kind: RoomScopedDenialKind::MEMBER_LEFT,
            subject_account_id: cast[author].account,
            grant_operation_id: Some(acceptance),
            ext: Default::default(),
        })
        .unwrap();
        story.control(author, None, action);
    }

    // The losses were admitted too, leaving the rest of the Space live.
    assert!(story.evaluator.state().member_count() >= members - 1 - losses);

    let measurement = story.evaluator.measurements();
    eprintln!(
        "N4: {} clock fallbacks to Graph::in_past among {} causal tests in a {members}-member \
         Space with {updates} channel updates ({:.4}%); {} ancestry walk visits in all",
        measurement.causal_fallbacks,
        measurement.causal_tests,
        if measurement.causal_tests == 0 {
            0.0
        } else {
            100.0 * measurement.causal_fallbacks as f64 / measurement.causal_tests as f64
        },
        measurement.ancestry_walk_visits
    );

    let frontier = story.evaluator.frontier_measurement();
    eprintln!(
        "N5: {} of {} records hold a frontier, {} entries and ~{} bytes in all; ~{:.1} bytes \
         per node and ~{:.1} per frontier record; the largest holds {} entries",
        frontier.frontier_nodes,
        frontier.nodes,
        frontier.entries,
        frontier.bytes,
        if frontier.nodes == 0 {
            0.0
        } else {
            frontier.bytes as f64 / frontier.nodes as f64
        },
        if frontier.frontier_nodes == 0 {
            0.0
        } else {
            frontier.bytes as f64 / frontier.frontier_nodes as f64
        },
        frontier.max_entries
    );
    for (kind, (records, entries, bytes)) in frontier.by_kind {
        eprintln!("N5 record kind {kind}: {records} records, {entries} entries, ~{bytes} bytes");
    }
    eprintln!(
        "N4/N5: {members}-member fixture finished in {:?}",
        started.elapsed()
    );
}

/// N4/N5 prerun: the same fixture at 500 members, so a slow fixture is found
/// before the 5,000-member run.
#[test]
#[ignore = "opt-in measurement prerun: signs a 500-member Space and 500 channel updates"]
fn measure_five_hundred_member_fallbacks_and_frontier_memory() {
    measure_member_space(500, 500, 50);
}

/// N4/N5 measurement: a Space at the real member cap, with the owner's invites
/// and every member's acceptance signed under the production-derived header,
/// then a channel member renames. Ignored by default; prints the clock-fallback
/// count and the frontier memory the evaluator keeps.
#[test]
#[ignore = "opt-in measurement: signs a 5,000-member Space and 1,500 channel updates"]
fn measure_five_thousand_member_fallbacks_and_frontier_memory() {
    measure_member_space(hub_core::limits::MAX_SPACE_MEMBERS, 1_500, 100);
}

/// N6 measurement: checkpoints over a Space's life, each one judged by the
/// latest-checkpoint rule, which scans every earlier checkpoint of its subject.
/// The fixture is built through one incremental evaluator, so its construction
/// costs one judgment per record rather than a fresh history replay per
/// checkpoint; the timed evaluation below is still a cold one, once as one
/// batch and once in 32-record batches with a 100 ms presence tick between
/// them. Ignored by default; prints the scan, walk, judgment and replay times
/// at three checkpoint counts and the bytes the kept digest keeps.
#[test]
#[ignore = "opt-in measurement: signs up to 40 checkpoints and 10,240 invites"]
fn measure_checkpoint_scan_cost_over_a_space_life() {
    let _no_cross_check = crate::governance::without_digest_cross_check();
    let _no_stub_cross_check = crate::governance::without_stub_cross_check();
    let _no_coverage_cross_check = crate::governance::without_coverage_cross_check();
    let _no_frontier_cross_check = crate::governance::without_frontier_cross_check();
    for checkpoints in [10_usize, 20, 40, 80] {
        let fixture_started = std::time::Instant::now();
        let (inputs, ids) = checkpoint_life_fixture(checkpoints);
        let fixture_elapsed = fixture_started.elapsed();
        let started = std::time::Instant::now();
        let evaluator = evaluate(&inputs);
        for id in &ids {
            let _ = verdict(&evaluator, *id);
        }
        report_checkpoint_scan_measurement(
            "one batch",
            checkpoints,
            &evaluator,
            started.elapsed(),
            fixture_elapsed,
        );

        let started = std::time::Instant::now();
        let evaluator = evaluate_in_presence_batches(&inputs);
        for id in &ids {
            let _ = verdict(&evaluator, *id);
        }
        report_checkpoint_scan_measurement(
            "32-record batches, 100 ms presence ticks",
            checkpoints,
            &evaluator,
            started.elapsed(),
            fixture_elapsed,
        );
    }
}

/// One Space's life: `checkpoints` rounds of 256 invites and a checkpoint,
/// built through one incremental evaluator, and the checkpoint ids.
fn checkpoint_life_fixture(checkpoints: usize) -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let fixture_started = std::time::Instant::now();
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 86, member_bits());
    let mut last = story.story.genesis;
    let mut previous = None;
    let mut ids = Vec::with_capacity(checkpoints);
    for round in 0..checkpoints {
        for index in 0..256_u32 {
            let mut target = [0xf1; 32];
            target[..4].copy_from_slice(&(round as u32 * 256 + index).to_be_bytes());
            let action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
            story.parents = Some(vec![last]);
            last = story.control(0, None, control);
        }
        let mut heads = vec![last];
        heads.extend(previous);
        let digest = story
            .evaluator
            .checkpoint_digest_at(story.story.space(), &heads)
            .unwrap();
        story.parents = Some(heads);
        let checkpoint = story.control(0, None, checkpoint_control(&digest, previous));
        previous = Some(checkpoint);
        ids.push(checkpoint);
        eprintln!(
            "N6: built {}/{checkpoints} checkpoints in {:?}",
            round + 1,
            fixture_started.elapsed()
        );
    }
    let inputs: Vec<GovernanceInput> = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    (inputs, ids)
}

/// One Space's life with 50 category subjects: `checkpoints` rounds of 50
/// category renames (replaceable settings), 256 invites and a checkpoint, and
/// the checkpoint ids.
fn checkpoint_life_with_setting_updates(
    checkpoints: usize,
) -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let fixture_started = std::time::Instant::now();
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 97, member_bits());
    let categories: Vec<hub_core::ids::RoomCategoryId> =
        (0..50_usize).map(|_| story.category()).collect();
    let mut last = story.story.genesis;
    let mut previous = None;
    let mut ids = Vec::with_capacity(checkpoints);
    for round in 0..checkpoints {
        for (index, category) in categories.iter().enumerate() {
            story.parents = None;
            last = story.control(
                0,
                None,
                RoomScopedControlAction::category_updated(
                    &hub_core::room_scoped_control::RoomCategoryUpdatedAction {
                        version: WireVersion::new(),
                        category_id: *category,
                        name: Some(
                            RoomChannelName::new(format!("category {index} round {round}"))
                                .unwrap(),
                        ),
                        order_key: None,
                        ext: Default::default(),
                    },
                )
                .unwrap(),
            );
        }
        for index in 0..256_u32 {
            let mut target = [0xf2; 32];
            target[..4].copy_from_slice(&(round as u32 * 256 + index).to_be_bytes());
            let action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
            story.parents = Some(vec![last]);
            last = story.control(0, None, control);
        }
        let mut heads = vec![last];
        heads.extend(previous);
        let digest = story
            .evaluator
            .checkpoint_digest_at(story.story.space(), &heads)
            .unwrap();
        story.parents = Some(heads);
        let checkpoint = story.control(0, None, checkpoint_control(&digest, previous));
        previous = Some(checkpoint);
        ids.push(checkpoint);
        eprintln!(
            "N6 replaceable: built {}/{checkpoints} checkpoints in {:?}",
            round + 1,
            fixture_started.elapsed()
        );
    }
    let inputs: Vec<GovernanceInput> = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    (inputs, ids)
}

/// N6 items 4 and 6: the settle split and the `stubs()` cost with replaceable
/// records over 50 category subjects, 50 per checkpoint. Ignored by default;
/// prints each digest's stub scan and the settle sub-steps at 10/20/40/80
/// checkpoints (80 only when the fixture stays under three minutes).
#[test]
#[ignore = "opt-in measurement: signs up to 80 checkpoints, 4,000 category renames and 20,480 invites"]
fn measure_checkpoint_stub_scan_cost_over_replaceable_history() {
    let _no_cross_check = crate::governance::without_digest_cross_check();
    let _no_stub_cross_check = crate::governance::without_stub_cross_check();
    let _no_coverage_cross_check = crate::governance::without_coverage_cross_check();
    let _no_frontier_cross_check = crate::governance::without_frontier_cross_check();
    let _no_stub_delta_cross_check = crate::governance::without_stub_delta_cross_check();
    for checkpoints in [10_usize, 20, 40, 80] {
        let fixture_started = std::time::Instant::now();
        let (inputs, ids) = checkpoint_life_with_setting_updates(checkpoints);
        let fixture_elapsed = fixture_started.elapsed();
        let started = std::time::Instant::now();
        let evaluator = evaluate(&inputs);
        for id in &ids {
            let _ = verdict(&evaluator, *id);
        }
        report_checkpoint_scan_measurement(
            "category renames, one batch",
            checkpoints,
            &evaluator,
            started.elapsed(),
            fixture_elapsed,
        );
        let measured = evaluator.measurements();
        eprintln!(
            "N6 replaceable settle split: {} checks, {} ms in all: check {:.1} ms, make present \
             {:.1} ms (loss frontier {:.1} ms over {} builds, {} base visits, {} bases, {} full \
             walks)",
            measured.settle_checks,
            measured.settle_nanos as f64 / 1_000_000.0,
            measured.settle_check_nanos as f64 / 1_000_000.0,
            measured.settle_present_nanos as f64 / 1_000_000.0,
            measured.settle_frontier_nanos as f64 / 1_000_000.0,
            measured.loss_frontier_builds,
            measured.loss_frontier_visits,
            measured.loss_frontier_bases,
            measured.loss_frontier_full_walks,
        );
    }
}

/// N6 item 5: a restart with every checkpoint's digest and frontier stored.
/// Ignored by default; prints the judging time and the coverage walks (which
/// must be zero).
#[test]
#[ignore = "opt-in measurement: loads a 40-checkpoint history with stored digests"]
fn measure_checkpoint_restart_with_stored_digests() {
    let _no_cross_check = crate::governance::without_digest_cross_check();
    let _no_stub_cross_check = crate::governance::without_stub_cross_check();
    let _no_coverage_cross_check = crate::governance::without_coverage_cross_check();
    let _no_frontier_cross_check = crate::governance::without_frontier_cross_check();
    let fixture_started = std::time::Instant::now();
    let (inputs, ids) = checkpoint_life_fixture(40);
    let full = evaluate(&inputs);
    let mut frontiers = BTreeMap::new();
    let mut digests = BTreeMap::new();
    for id in &ids {
        frontiers.insert(
            *id,
            full.derive_checkpoint_frontier(*id)
                .expect("a checkpoint frontier"),
        );
        digests.insert(
            *id,
            (*full.checkpoint_digest(*id).expect("a checkpoint digest")).clone(),
        );
    }
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed(frontiers, digests);
    let started = std::time::Instant::now();
    evaluator.insert(inputs);
    for id in &ids {
        let _ = verdict(&evaluator, *id);
    }
    let elapsed = started.elapsed();
    let measured = evaluator.measurements();
    assert_eq!(
        measured.coverage_walks, 0,
        "a stored digest needs no full coverage walk"
    );
    assert_eq!(
        measured.incremental_coverage_walks, 0,
        "a stored digest needs no incremental walk"
    );
    assert_eq!(
        measured.digest_replays, 0,
        "a stored digest is not recomputed"
    );
    for id in &ids {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    eprintln!(
        "N6 restart: 40 checkpoints with stored digests judged in {elapsed:?}; {} full-past \
         coverage walks and {} incremental walks ({} visits); {} digests built ({} fresh, {} \
         extended); the fixture took {:?}",
        measured.coverage_walks,
        measured.incremental_coverage_walks,
        measured.incremental_coverage_visits,
        measured.digest_replays,
        measured.digest_fresh_builds,
        measured.digest_extensions,
        fixture_started.elapsed()
    );
}

/// An evaluator of `inputs`, inserted in 32-record batches with a 100 ms
/// clock tick and a presence release after each, as a live sync feeds them.
fn evaluate_in_presence_batches(inputs: &[GovernanceInput]) -> GovernanceEvaluator {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    let mut now = NOW_MS;
    for batch in inputs.chunks(32) {
        let report = evaluator.insert(batch.to_vec());
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        now += 100;
        evaluator.set_now(now);
        evaluator.release_digest_scratch(now);
    }
    evaluator
}

/// Prints one N6 run's scan, walk, digest and memory numbers, splitting the
/// judging time the digest does not spend between its two suspects.
fn report_checkpoint_scan_measurement(
    mode: &str,
    checkpoints: usize,
    evaluator: &GovernanceEvaluator,
    elapsed: std::time::Duration,
    fixture_elapsed: std::time::Duration,
) {
    let measured = evaluator.measurements();
    let frontier = evaluator.frontier_measurement();
    let checkpoint_frontier = frontier
        .by_kind
        .get("GovernanceCheckpoint")
        .copied()
        .unwrap_or_default();
    let kept = evaluator.kept_digest_measurement();
    let pairs = (checkpoints * (checkpoints - 1) / 2) as u64;
    let digest_millis = if measured.digest_replays == 0 {
        0.0
    } else {
        measured.digest_replay_nanos as f64 / measured.digest_replays as f64 / 1_000_000.0
    };
    let millis = |nanos: u64| nanos as f64 / 1_000_000.0;
    let digest_total_millis = millis(measured.digest_replay_nanos);
    let frontier_millis = millis(measured.digest_frontier_nanos);
    let extension_insert_millis = millis(measured.digest_extension_insert_nanos);
    let replay_insert_millis = millis(measured.digest_replay_insert_nanos);
    let nested_coverage_millis = millis(measured.digest_nested_coverage_nanos);
    let current_state_millis = millis(measured.digest_current_state_nanos);
    let row_encode_millis = millis(measured.digest_row_encode_nanos);
    let state_commit_millis = millis(measured.digest_state_commit_nanos);
    let stubs_millis = millis(measured.digest_stubs_nanos);
    let stub_commit_millis = millis(measured.digest_stub_commit_nanos);
    let digest_other_millis = digest_total_millis
        - frontier_millis
        - extension_insert_millis
        - replay_insert_millis
        - current_state_millis
        - row_encode_millis
        - state_commit_millis
        - stubs_millis
        - stub_commit_millis;
    let coverage_millis = millis(measured.coverage_nanos);
    let incremental_coverage_millis = millis(measured.incremental_coverage_nanos);
    let incremental_frontier_millis = millis(measured.incremental_frontier_nanos);
    let seen_millis = millis(measured.checkpoints_seen_nanos);
    let stub_check_millis = millis(measured.stub_check_nanos);
    let stub_covered_millis = millis(measured.stub_covered_nanos);
    let stub_judged_millis = millis(measured.stub_judged_nanos);
    let judgment_millis = millis(measured.judgment_nanos);
    let checkpoint_judgment_millis = millis(measured.checkpoint_judgment_nanos);
    let invite_judgment_millis = millis(measured.invite_judgment_nanos);
    let cut_millis = millis(measured.cut_refresh_nanos);
    let settle_millis = millis(measured.settle_nanos);
    let trim_millis = millis(measured.trim_nanos);
    let total_millis = elapsed.as_secs_f64() * 1_000.0;
    let unaccounted_millis =
        total_millis - judgment_millis - cut_millis - settle_millis - trim_millis;
    let checkpoint_other_millis = checkpoint_judgment_millis
        - digest_total_millis
        - coverage_millis
        - seen_millis
        - stub_check_millis;
    eprintln!(
        "N6 [{mode}]: {checkpoints} checkpoints judged in {elapsed:?} ({total_millis:.1} ms); {} \
         judgments; {} checkpoint records scanned ({} per checkpoint, {:.2}x the {pairs} pairs); \
         coverage: {} full-past walks, {} visits in {coverage_millis:.1} ms; {} incremental walks, \
         {} visits in {incremental_coverage_millis:.1} ms; {} frontier extensions in \
         {incremental_frontier_millis:.1} ms; checkpoints_seen \
         {seen_millis:.1} \
         ms ({} scans, {} reaches visits); stub check {stub_check_millis:.1} ms (covered \
         {stub_covered_millis:.1}, judged {stub_judged_millis:.1}); digests: {} ({digest_millis:.1} \
         ms each, {digest_total_millis:.1} ms in all; {} fresh builds, {} extensions adding {} \
         records); judge: {judgment_millis:.1} ms (checkpoint {checkpoint_judgment_millis:.1}, \
         invite {invite_judgment_millis:.1}, checkpoint other {checkpoint_other_millis:.1}); cuts \
         refresh {cut_millis:.1} ms; settle {settle_millis:.1} ms; trim {trim_millis:.1} ms; \
         propagation overhead {unaccounted_millis:.1} ms; checkpoint frontier: {} records, {} \
         entries, ~{} bytes; the fixture took {:?} in all",
        evaluator.judgments(),
        measured.checkpoint_subject_scans,
        measured.checkpoint_subject_scans / checkpoints as u64,
        if pairs == 0 {
            0.0
        } else {
            measured.checkpoint_subject_scans as f64 / pairs as f64
        },
        measured.coverage_walks,
        measured.coverage_walk_visits,
        measured.incremental_coverage_walks,
        measured.incremental_coverage_visits,
        measured.incremental_frontier_extensions,
        measured.checkpoint_subject_scans,
        measured.checkpoint_reaches_visits,
        measured.digest_replays,
        measured.digest_fresh_builds,
        measured.digest_extensions,
        measured.digest_extended_records,
        checkpoint_frontier.0,
        checkpoint_frontier.1,
        checkpoint_frontier.2,
        fixture_elapsed
    );
    eprintln!(
        "N6 digest split [{mode}]: total {digest_total_millis:.1} ms; frontier \
         {frontier_millis:.1}; extension insert {extension_insert_millis:.1} (nested coverage \
         {nested_coverage_millis:.1}); replay insert {replay_insert_millis:.1}; current_state \
         {current_state_millis:.1}; row encode {row_encode_millis:.1}; state commit \
         {state_commit_millis:.1}; stubs {stubs_millis:.1}; stub commit {stub_commit_millis:.1}; \
         other {digest_other_millis:.1} ms"
    );
    match kept {
        Some(kept) => eprintln!(
            "N6 memory [{mode}]: live {} records, {} graph bytes + {} body bytes, {} frontier \
             bytes; kept digest {} records, {} bytes (graph {}, frontier {}, state {}), {:.1}% of \
             the live graph; kept coverage {} bytes ({:.3}% of the live graph, {:.3}% of graph + \
             bodies)",
            evaluator.len(),
            evaluator.live_graph_bytes(),
            evaluator.live_body_bytes(),
            frontier.bytes,
            kept.records,
            kept.total_bytes(),
            kept.graph_bytes,
            kept.frontier_bytes,
            kept.state_bytes,
            if evaluator.live_graph_bytes() == 0 {
                0.0
            } else {
                100.0 * kept.graph_bytes as f64 / evaluator.live_graph_bytes() as f64
            },
            evaluator.kept_coverage_bytes(),
            if evaluator.live_graph_bytes() == 0 {
                0.0
            } else {
                100.0 * evaluator.kept_coverage_bytes() as f64 / evaluator.live_graph_bytes() as f64
            },
            if evaluator.live_graph_bytes() + evaluator.live_body_bytes() == 0 {
                0.0
            } else {
                100.0 * evaluator.kept_coverage_bytes() as f64
                    / (evaluator.live_graph_bytes() + evaluator.live_body_bytes()) as f64
            }
        ),
        None => eprintln!("N6 memory [{mode}]: no kept digest evaluator"),
    }
}

/// A 20-member Space in which every member writes one channel's name: many
/// device chains on one subject. 60 members took a debug build past 30 s.
fn many_writer_fixture() -> Vec<GovernanceInput> {
    let mut cast = cast();
    for index in 0..18_u32 {
        let mut account = [0xe1; 32];
        account[..4].copy_from_slice(&index.to_be_bytes());
        let mut manifest = [0xe2; 32];
        manifest[..4].copy_from_slice(&index.to_be_bytes());
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy((index % 255 + 1) as u8)).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(manifest),
        });
    }
    let joiners: Vec<usize> = [2, 4].into_iter().chain(5..cast.len()).collect();
    assert_eq!(joiners.len(), 20);
    let mut story = Story::new(&cast, 84, member_bits());
    let mut last = story.genesis;
    for &author in &joiners {
        let invite = story.invite(0, cast[author].account, vec![last]);
        last = story.accept(author, invite, vec![invite]);
    }
    let (channel, creation) = story.create_channel(0);
    let mut previous = creation;
    for &author in &joiners {
        previous = story.rename_channel(author, channel, vec![previous]);
    }
    story.inputs()
}

/// The checkpoint-control action with `rules` instead of the current rules.
fn checkpoint_control_with_rules(
    digest: &crate::CheckpointDigest,
    previous: Option<RoomOperationId>,
    rules: u16,
) -> RoomScopedControlAction {
    RoomScopedControlAction::governance_checkpoint(
        &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
            version: WireVersion::new(),
            rules,
            previous,
            covered_chains: digest.covered_chains,
            covered_root: digest.covered_root,
            state_rows: digest.state_rows,
            state_root: digest.state_root,
            stub_count: digest.stub_count,
            stub_root: digest.stub_root,
            ext: Default::default(),
        },
    )
    .unwrap()
}

/// Twelve checkpoints 256 invites apart, by three authors, one mismatching
/// and one of another rules version.
fn checkpoint_chain_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 86, member_bits());
    let mut last = story.join(2);
    story.join(4);
    let authors = [0_usize, 2, 4];
    let mut previous = None;
    let mut checkpoints = Vec::with_capacity(12);
    for round in 0..12_usize {
        for index in 0..256_u32 {
            let mut target = [0xf1; 32];
            target[..4].copy_from_slice(&(round as u32 * 256 + index).to_be_bytes());
            let action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
            story.parents = Some(vec![last]);
            last = story.control(0, None, control);
        }
        let mut heads = vec![last];
        heads.extend(previous);
        let mut digest = story
            .evaluator
            .checkpoint_digest_at(story.story.space(), &heads)
            .unwrap();
        if round == 3 {
            digest.covered_root = [0x5a; 32];
        }
        let control = if round == 6 {
            checkpoint_control_with_rules(
                &digest,
                previous,
                hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1,
            )
        } else {
            checkpoint_control(&digest, previous)
        };
        let mut parents = vec![last];
        parents.extend(previous);
        story.parents = Some(parents);
        let checkpoint = story.control(authors[round % 3], None, control);
        previous = Some(checkpoint);
        checkpoints.push(checkpoint);
    }
    let inputs = story
        .story
        .history()
        .iter()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation.clone())).unwrap())
        .collect();
    (inputs, checkpoints)
}

/// Six Space checkpoints 256 invites apart in one chain, each naming the one
/// before it, and the frontier each held when its insert finished: the
/// derivations the frontier trim later drops all but four of.
fn six_checkpoint_fixture() -> (
    Vec<GovernanceInput>,
    Vec<(RoomOperationId, crate::Frontier)>,
) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 93, member_bits());
    let mut last = story.story.genesis;
    let mut previous = None;
    let mut checkpoints = Vec::with_capacity(6);
    for round in 0..6_u32 {
        for index in 0..256_u32 {
            let mut target = [0xd1; 32];
            target[..4].copy_from_slice(&(round * 256 + index).to_be_bytes());
            let action = RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            };
            let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
            story.parents = Some(vec![last]);
            last = story.control(0, None, control);
        }
        let mut heads = vec![last];
        heads.extend(previous);
        let digest = story
            .evaluator
            .checkpoint_digest_at(story.story.space(), &heads)
            .unwrap();
        story.parents = Some(heads);
        let checkpoint = story.control(0, None, checkpoint_control(&digest, previous));
        let frontier = story
            .evaluator
            .derive_checkpoint_frontier(checkpoint)
            .expect("a judged checkpoint");
        checkpoints.push((checkpoint, frontier));
        previous = Some(checkpoint);
    }
    let inputs = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    (inputs, checkpoints)
}

/// Store the frontier of every checkpoint a batch digested, even when the
/// trim dropped all but the four deepest before the rows were written: the
/// stored `GovFrontiers` row is the restored boundary (SC2).
#[test]
fn every_digested_checkpoint_writes_its_frontier_rows_after_the_trim() {
    let (inputs, checkpoints) = six_checkpoint_fixture();
    let sequences: BTreeMap<RoomOperationId, u64> = inputs
        .iter()
        .map(|input| {
            (
                input.operation.unsigned.operation_id,
                input.operation.unsigned.id_body.author_seq,
            )
        })
        .collect();
    let evaluator = evaluate(&inputs);
    for (checkpoint, frontier) in &checkpoints {
        assert_eq!(
            verdict(&evaluator, *checkpoint),
            GovernanceVerdict::Effective
        );
        let rows = evaluator.frontier_rows(*checkpoint);
        assert!(
            !rows.is_empty(),
            "checkpoint {checkpoint:?} lost the frontier rows its batch derived"
        );
        let expected: Vec<_> = frontier
            .chains()
            .map(|(chain, maxima)| {
                let highest = maxima
                    .iter()
                    .filter_map(|id| sequences.get(id))
                    .copied()
                    .max()
                    .unwrap_or(0);
                (*chain, highest, maxima.to_vec())
            })
            .collect();
        assert_eq!(rows, expected, "checkpoint {checkpoint:?}");
    }
}

/// Asserts the digest kept path, a fresh replay and a full-state build agree
/// for `checkpoints`; the last one also proves `current_state` equals `state`.
fn assert_checkpoint_digests_agree(
    evaluator: &GovernanceEvaluator,
    checkpoints: &[RoomOperationId],
) -> usize {
    let mut compared = 0;
    for (index, checkpoint) in checkpoints.iter().enumerate() {
        let kept = evaluator
            .checkpoint_digest_kept(*checkpoint)
            .expect("a checkpoint");
        let fresh = evaluator
            .checkpoint_digest_fresh(*checkpoint)
            .expect("a checkpoint");
        assert_eq!(kept, fresh, "kept versus fresh: {checkpoint:?}");
        if index + 1 == checkpoints.len() {
            let full = evaluator
                .checkpoint_digest_from_full_state(*checkpoint)
                .expect("a checkpoint");
            assert_eq!(fresh, full, "current_state versus state: {checkpoint:?}");
        }
        compared += 1;
    }
    compared
}

/// Asserts every checkpoint digest agrees through all three paths, in
/// forward and reversed arrival order, and that at least one digest extended
/// the kept evaluator.
fn assert_extended_digests_agree(inputs: &[GovernanceInput], checkpoints: &[RoomOperationId]) {
    for reverse in [false, true] {
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        let evaluator = evaluate(&arrival);
        assert!(
            assert_checkpoint_digests_agree(&evaluator, checkpoints) > 0,
            "reverse={reverse}: no checkpoint digest was compared"
        );
        assert!(
            evaluator.measurements().digest_extensions > 0,
            "reverse={reverse}: no digest extended the kept evaluator"
        );
    }
}

/// The extended digest equals a fresh replay on the 12-checkpoint chain and
/// the 200 concurrent checkpoints.
#[test]
fn an_extended_digest_equals_a_fresh_one() {
    let (chain, chain_checkpoints) = checkpoint_chain_fixture();
    assert_extended_digests_agree(&chain, &chain_checkpoints);
    let public = 200;
    let concurrent = concurrent_checkpoints_fixture(public);
    let mut inputs = concurrent.before;
    inputs.push(GovernanceInput::from_operation(Arc::new(concurrent.above)).unwrap());
    let mut checkpoints = concurrent.checkpoints;
    checkpoints.push(concurrent.above_id);
    assert_extended_digests_agree(&inputs, &checkpoints);
}

/// Adds `count` invites signed by `author` on one causal chain from `from`.
fn add_invite_chain(
    story: &mut SignedPermissionStory<'_>,
    author: usize,
    from: &mut RoomOperationId,
    count: u32,
    seed: u8,
) {
    for index in 0..count {
        let mut target = [seed; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: AccountId::from_bytes(target),
            invite_nonce: story.story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        story.parents = Some(vec![*from]);
        *from = story.control(author, None, control);
    }
}

/// Two checkpoints on branches that do not contain each other: the later one
/// covers 256 more records, so it is due above the first, but it does not
/// cover its records.
fn non_covering_checkpoints_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 91, member_bits());
    let base = story.join(2);
    story.join(4);
    let mut branch_a = base;
    add_invite_chain(&mut story, 0, &mut branch_a, 256, 0xb1);
    let mut branch_b = base;
    add_invite_chain(&mut story, 2, &mut branch_b, 512, 0xb2);
    // Both headers are drafted at the state before either checkpoint, so
    // neither names the other and their covered sets stay non-covering.
    let drafting = &story.evaluator;
    let digest_a = drafting
        .checkpoint_digest_at(story.story.space(), &[branch_a])
        .unwrap();
    let digest_b = drafting
        .checkpoint_digest_at(story.story.space(), &[branch_b])
        .unwrap();
    let (_, a) = sign_drafted_checkpoint(
        &mut story.story,
        drafting,
        0,
        &checkpoint_control(&digest_a, None),
        vec![branch_a],
    );
    let (_, b) = sign_drafted_checkpoint(
        &mut story.story,
        drafting,
        2,
        &checkpoint_control(&digest_b, None),
        vec![branch_b],
    );
    let inputs = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    (inputs, vec![a, b])
}

/// A new checkpoint that does not cover the kept one replays from scratch:
/// both digests are right and both checkpoints take effect.
#[test]
fn a_non_covering_checkpoint_digest_is_replayed_fresh() {
    let (inputs, checkpoints) = non_covering_checkpoints_fixture();
    let evaluator = evaluate(&inputs);
    for checkpoint in &checkpoints {
        assert_eq!(
            verdict(&evaluator, *checkpoint),
            GovernanceVerdict::Effective
        );
    }
    assert_eq!(assert_checkpoint_digests_agree(&evaluator, &checkpoints), 2);
    let measured = evaluator.measurements();
    assert_eq!(measured.digest_fresh_builds, 2);
    assert_eq!(measured.digest_extensions, 0);
}

/// A Space rename setting the name, as a late concurrent write to the
/// Space's name subject writes it.
fn rename_space(
    story: &mut Story<'_>,
    author: usize,
    name: &str,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    let action = hub_core::room_scoped_control::RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new(name.to_string()).unwrap()),
        description: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_updated(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// Two checkpoints 256 invites apart where records the first covers change
/// verdict before the second: a kick that cuts a held invite lying outside
/// its frontier, and a late write to the Space's name.
struct VerdictFlipExtension {
    before: Vec<GovernanceInput>,
    inputs: Vec<GovernanceInput>,
    held_invite: RoomOperationId,
    kick: RoomOperationId,
    cut_suffix: RoomOperationId,
    checkpoints: Vec<RoomOperationId>,
}

fn verdict_flipping_extension_fixture() -> VerdictFlipExtension {
    let cast = cast();
    let mut story = Story::new(&cast, 95, member_bits());
    let (member, _third) = join_both(&mut story);
    let held_invite = story.invite(2, AccountId::from_bytes([0x31; 32]), vec![member]);
    let first_rename = rename_space(&mut story, 0, "First name", vec![member]);
    let mut head = first_rename;
    for index in 0..256_u32 {
        let mut target = [0x32; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        head = story.invite(0, AccountId::from_bytes(target), vec![head]);
    }
    let heads = vec![head, held_invite];
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &heads)
        .unwrap();
    let first_checkpoint = story.space_record(0, &checkpoint_control(&digest, None), heads);
    let mut last = first_checkpoint;
    for index in 0..256_u32 {
        let mut target = [0x33; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        last = story.invite(0, AccountId::from_bytes(target), vec![last]);
    }
    let before = story.inputs();
    // `held_invite` is authored by the kicked member above `member`, so it
    // lies outside this kick's frontier and the denial cuts it. The kick is
    // on the owner's idle second device: device 0's own chain predecessor is
    // above `held_invite` and would put it back inside the frontier.
    let kick = story.deny(
        1,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member],
    );
    let late = rename_space(&mut story, 0, "Late name", vec![last]);
    let cut_suffix = story.invite(
        2,
        AccountId::from_bytes([0x34; 32]),
        vec![held_invite, kick],
    );
    let heads = vec![kick, late, cut_suffix, last, first_checkpoint];
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &heads)
        .unwrap();
    let second_checkpoint = story.space_record(
        0,
        &checkpoint_control(&digest, Some(first_checkpoint)),
        heads,
    );
    VerdictFlipExtension {
        before,
        inputs: story.inputs(),
        held_invite,
        kick,
        cut_suffix,
        checkpoints: vec![first_checkpoint, second_checkpoint],
    }
}

/// Extending the kept evaluator re-judges the records it already holds when
/// new records flip them: a kick cutting a held invite that lies outside its
/// frontier, and a late concurrent write to one subject. The extended digest
/// equals a fresh replay of the whole covered set and a full-`state()` build.
#[test]
fn an_extension_that_flips_held_verdicts_equals_a_fresh_replay() {
    let fixture = verdict_flipping_extension_fixture();
    let before = evaluate(&fixture.before);
    assert_eq!(
        verdict(&before, fixture.held_invite),
        GovernanceVerdict::Effective
    );
    assert_eq!(before.state().name().unwrap().as_str(), "First name");
    let evaluator = evaluate(&fixture.inputs);
    assert_eq!(
        verdict(&evaluator, fixture.held_invite),
        GovernanceVerdict::NoEffect(ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(
        verdict(&evaluator, fixture.kick),
        GovernanceVerdict::Effective
    );
    assert_eq!(
        verdict(&evaluator, fixture.cut_suffix),
        GovernanceVerdict::NoEffect(ScopedRejectReason::AfterDenialCutoff)
    );
    assert_eq!(evaluator.state().name().unwrap().as_str(), "Late name");
    assert_eq!(
        verdict(&evaluator, fixture.checkpoints[1]),
        GovernanceVerdict::Effective
    );
    assert_eq!(
        assert_checkpoint_digests_agree(&evaluator, &fixture.checkpoints),
        2
    );
    let measured = evaluator.measurements();
    assert_eq!(measured.digest_fresh_builds, 1);
    assert_eq!(measured.digest_extensions, 1);
}

/// A channel-scope checkpoint whose judged set spans the Space scope, and a
/// second channel checkpoint 256 channel records above it.
fn channel_checkpoint_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = Story::new(&cast, 96, member_bits());
    join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let scope = super::channel_scope(story.room(), channel);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let mut last = grant;
    for _ in 0..256 {
        last = story.rename_channel(0, channel, vec![last]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(scope, &[last])
        .unwrap();
    let first = story.channel_record(0, channel, &checkpoint_control(&digest, None), vec![last]);
    last = first;
    for _ in 0..256 {
        last = story.rename_channel(0, channel, vec![last]);
    }
    let heads = vec![last, first];
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(scope, &heads)
        .unwrap();
    let second = story.channel_record(0, channel, &checkpoint_control(&digest, Some(first)), heads);
    (story.inputs(), vec![first, second])
}

/// A channel checkpoint at `head`, with a Space role deletion and a kick of
/// the channel grant's issuer signed after the Space heads `head`'s anchor
/// names. The live state holds both; the channel checkpoint's replay does
/// not. Returns whether the authoring digest came from the live state.
fn channel_checkpoint_with_a_later_space_loss() -> (Vec<GovernanceInput>, RoomOperationId, bool) {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 9611, member_bits());
    let member = story.join(2);
    let third = story.join(4);
    let channel = story.channel();
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("checkpoint role".into()).unwrap(),
            permissions: RoomPermissions::MANAGE_CHANNELS,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    story.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role,
            subject_account_id: THIRD,
            subject_membership_operation_id: third,
            ext: Default::default(),
        })
        .unwrap(),
    );
    // THIRD grants MEMBER access: the kick below takes the grant with it.
    story.control(
        4,
        Some(channel),
        RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
            version: WireVersion::new(),
            grantee: RoomChannelAccessGrantee::Member {
                account_id: MEMBER,
                membership_operation_id: member,
            },
            history: RoomHistoryEntitlement::ALL_RETAINED,
            mode: RoomChannelAccessMode::READ_WRITE,
            ext: Default::default(),
        })
        .unwrap(),
    );
    // The role's deletion flips this override's layer inactive.
    story.override_(
        0,
        channel,
        Target::Role { role_id: role },
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    let mut head = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new("checkpoint head 0".into()).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    // Enough channel records above the last checkpoint for one to be due.
    for index in 1..256_u32 {
        head = story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomChannelName::new(format!("checkpoint head {index}")).unwrap()),
                topic: None,
                icon: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let deletion = story.control(
        0,
        None,
        RoomScopedControlAction::role_deleted(&RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id: role,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let scope = story.story.space();
    let (_, previous) = story.story.next(0, &scope);
    let mut roots = vec![deletion];
    roots.extend(previous);
    story.parents = Some(vec![deletion]);
    story.control(
        0,
        None,
        RoomScopedControlAction::denial(&RoomScopedDenialAction {
            version: WireVersion::new(),
            kind: RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id: THIRD,
            grant_operation_id: Some(third),
            ext: Default::default(),
        })
        .unwrap(),
    );
    let _ = story.evaluator.current_state();
    let uses_before = story.evaluator.measurements().live_digest_uses;
    let scope = super::channel_scope(story.story.room(), channel);
    let digest = story
        .evaluator
        .checkpoint_digest_at(scope, &[head])
        .expect("the channel checkpoint digest");
    let uses = story.evaluator.measurements().live_digest_uses > uses_before;
    story.parents = Some(vec![head]);
    let checkpoint = story.control(0, Some(channel), checkpoint_control(&digest, None));
    (story.inputs(), checkpoint, uses)
}

/// Must-fix 1: a channel checkpoint whose Space anchor predates a role
/// deletion and a kick of the grant's issuer must not commit the live state,
/// which holds both, when its replay judges neither.
#[test]
fn a_channel_checkpoint_does_not_commit_space_records_past_its_anchor() {
    let (inputs, checkpoint, live) = channel_checkpoint_with_a_later_space_loss();
    assert!(
        !live,
        "the authoring digest took the live state over an unseen Space loss"
    );
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "a peer replaying the checkpoint rejects it"
    );
}

/// A Space checkpoint at `head`, with a channel record signed after it: the
/// channel record writes no Space row, so the Space live digest stays exact.
/// Returns whether the authoring digest came from the live state.
fn space_checkpoint_with_a_later_channel_record() -> (Vec<GovernanceInput>, RoomOperationId, bool) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 9612, member_bits());
    let _member = story.join(2);
    let channel = story.channel();
    let mut head = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("checkpoint space head".into()).unwrap(),
            permissions: RoomPermissions::NONE,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    // Enough Space records above the last checkpoint for one to be due.
    for index in 0..256_u32 {
        let mut target = [0xee; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        head = story.control(
            0,
            None,
            RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: story.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    // A valid channel-scope record, present after `head` and outside its
    // past. The scope gate admits no channel-scope action that writes a
    // Space row, so the Space live digest must still match its replay.
    story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new("after the space head".into()).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let _ = story.evaluator.current_state();
    let uses_before = story.evaluator.measurements().live_digest_uses;
    let scope = story.story.space();
    let digest = story
        .evaluator
        .checkpoint_digest_at(scope, &[head])
        .expect("the Space checkpoint digest");
    let uses = story.evaluator.measurements().live_digest_uses > uses_before;
    story.parents = Some(vec![head]);
    let checkpoint = story.control(0, None, checkpoint_control(&digest, None));
    (story.inputs(), checkpoint, uses)
}

/// Must-fix 1 control: an uncovered channel record writes no Space row, so a
/// Space checkpoint still takes the live digest and peers replay it alike.
#[test]
fn a_space_checkpoint_keeps_the_live_digest_over_uncovered_channel_records() {
    let (inputs, checkpoint, live) = space_checkpoint_with_a_later_channel_record();
    assert!(
        live,
        "the Space authoring digest needlessly left the live state"
    );
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "a peer replaying the checkpoint rejects it"
    );
}

/// A Space name update by `author`.
fn space_name(story: &mut SignedPermissionStory<'_>, author: usize, text: &str) -> RoomOperationId {
    story.control(
        author,
        None,
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap(),
    )
}

/// A channel checkpoint whose anchor names the highest branch of a forked
/// Space chain and every other chain's top, but not the fork's other branch:
/// a role deletion there flips a channel row the live state holds and the
/// anchor's replay does not judge. Returns the inputs, the checkpoint, and
/// whether the authoring digest came from the live state.
fn channel_checkpoint_over_a_forked_space_chain() -> (Vec<GovernanceInput>, RoomOperationId, bool) {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 9613, member_bits());
    let member = story.join(2);
    let channel = story.channel();
    let role = story.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("forked role".into()).unwrap(),
            permissions: RoomPermissions::MANAGE_CHANNELS,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    story.override_(
        0,
        channel,
        Target::Role { role_id: role },
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    // The fork: the role deletion and a plain update share a sequence and
    // previous operation, and the plain branch continues one record further.
    // Its head is the chain's highest sequence, so an anchor naming only it
    // passes a chain-top test while the deletion's branch stays unseen.
    let prefix = space_name(&mut story, 0, "fork prefix");
    let (sequence, _) = story.story.next(0, &story.story.space());
    story.parents = Some(vec![prefix]);
    story.place = Some((sequence, Some(prefix)));
    story.control(
        0,
        None,
        RoomScopedControlAction::role_deleted(&RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id: role,
            ext: Default::default(),
        })
        .unwrap(),
    );
    story.parents = Some(vec![prefix]);
    story.place = Some((sequence, Some(prefix)));
    let fork = space_name(&mut story, 0, "fork sibling");
    story.parents = Some(vec![fork]);
    let fork_head = space_name(&mut story, 0, "fork head");
    // Every channel record names the plain branch's head and the member
    // chain's top, never the deletion's branch.
    let anchor = space_anchor(vec![fork_head, member]);
    story.anchor = Some(anchor.clone());
    let mut head = story.control(
        0,
        Some(channel),
        RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomChannelName::new("forked head 0".into()).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap(),
    );
    // Enough channel records above the last checkpoint for one to be due.
    for index in 1..256_u32 {
        story.anchor = Some(anchor.clone());
        head = story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomChannelName::new(format!("forked head {index}")).unwrap()),
                topic: None,
                icon: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let _ = story.evaluator.current_state();
    let uses_before = story.evaluator.measurements().live_digest_uses;
    let scope = super::channel_scope(story.story.room(), channel);
    let digest = story
        .evaluator
        .checkpoint_digest_at(scope, &[head])
        .expect("the channel checkpoint digest");
    let uses = story.evaluator.measurements().live_digest_uses > uses_before;
    story.parents = Some(vec![head]);
    let checkpoint = story.control(0, Some(channel), checkpoint_control(&digest, None));
    (story.inputs(), checkpoint, uses)
}

/// Must-fix 1 (r14): a forked Space chain's other branch is a head, so a
/// channel checkpoint whose anchor names only the highest branch must replay;
/// the live state holds the deletion its anchor's past does not.
#[test]
fn a_forked_space_chain_keeps_a_channel_checkpoint_on_its_replay() {
    let (inputs, checkpoint, live) = channel_checkpoint_over_a_forked_space_chain();
    assert!(
        !live,
        "the authoring digest took the live state over the fork's unseen branch"
    );
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "a peer replaying the checkpoint rejects it"
    );
}

/// A channel checkpoint in a two-chain Space whose anchor names the only
/// present Space head (the owner chain's top is that head's causal parent).
/// Returns the inputs, the checkpoint, and whether the authoring digest came
/// from the live state.
fn channel_checkpoint_over_two_space_chains() -> (Vec<GovernanceInput>, RoomOperationId, bool) {
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 9614, member_bits());
    let _member = story.join(2);
    let owner_record = space_name(&mut story, 0, "two-chain owner");
    story.parents = Some(vec![owner_record]);
    space_name(&mut story, 2, "two-chain member head");
    let channel = story.channel();
    let mut head = story
        .story
        .history()
        .iter()
        .rev()
        .find(|operation| operation.unsigned.id_body.scope.channel_id == Some(channel))
        .map(|operation| operation.unsigned.operation_id)
        .expect("the channel grant");
    // Enough channel records above the last checkpoint for one to be due.
    for index in 0..256_u32 {
        head = story.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomChannelName::new(format!("two-chain head {index}")).unwrap()),
                topic: None,
                icon: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
    }
    let _ = story.evaluator.current_state();
    let uses_before = story.evaluator.measurements().live_digest_uses;
    let scope = super::channel_scope(story.story.room(), channel);
    let digest = story
        .evaluator
        .checkpoint_digest_at(scope, &[head])
        .expect("the channel checkpoint digest");
    let uses = story.evaluator.measurements().live_digest_uses > uses_before;
    story.parents = Some(vec![head]);
    let checkpoint = story.control(0, Some(channel), checkpoint_control(&digest, None));
    (story.inputs(), checkpoint, uses)
}

/// Must-fix 1 control: a two-chain Space whose only present head the anchor
/// names still takes the live digest; the old chain-top comparison treated
/// the superseded owner-chain top as an anchor head and always replayed.
#[test]
fn a_covered_two_chain_space_keeps_a_channel_checkpoint_live() {
    let (inputs, checkpoint, live) = channel_checkpoint_over_two_space_chains();
    assert!(
        live,
        "the authoring digest needlessly left the live state over two covered chains"
    );
    let evaluator = evaluate(&inputs);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "a peer replaying the checkpoint rejects it"
    );
}

/// The kept coverage of a chained checkpoint is one delta walk from its
/// predecessor: a chain of six measures one full past and five deltas. The
/// coverage cross-check is off here so the counters see the production path
/// alone; the chained fixtures elsewhere run with it on.
#[test]
fn checkpoint_coverage_is_measured_from_the_previous_checkpoint() {
    let _no_coverage_cross_check = crate::governance::without_coverage_cross_check();
    let (inputs, checkpoints) = six_checkpoint_fixture();
    let evaluator = evaluate(&inputs);
    let measured = evaluator.measurements();
    assert_eq!(
        measured.coverage_walks, 1,
        "only the first checkpoint needs the full past"
    );
    assert_eq!(
        measured.incremental_coverage_walks,
        checkpoints.len() as u64 - 1,
        "every later checkpoint walks only its delta"
    );
    assert_eq!(
        measured.incremental_frontier_extensions,
        checkpoints.len() as u64 - 1,
        "every later checkpoint frontier extends the previous one"
    );
    for (checkpoint, _) in &checkpoints {
        assert_eq!(
            verdict(&evaluator, *checkpoint),
            GovernanceVerdict::Effective
        );
    }
}

/// A single-chain fork below two chained checkpoints: one fork record lies in
/// the first checkpoint's past and the other in the second's delta, so the
/// second frontier has two maxima on one chain. It must extend the kept
/// frontier, not fall back to a full walk.
#[test]
fn a_single_chain_fork_below_two_chained_checkpoints_extends_the_frontier() {
    let name = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let description = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: None,
                description: Some(
                    hub_core::room_scoped_control::RoomDescription::new(text.to_string()).unwrap(),
                ),
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let invite = |story: &mut SignedPermissionStory<'_>, last: RoomOperationId, index: u32| {
        let mut target = [0xe2; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: AccountId::from_bytes(target),
            invite_nonce: story.story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        story.parents = Some(vec![last]);
        story.control(0, None, control)
    };
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 95, member_bits());
    let parent = story.control(0, None, name("Fork parent"));
    let mut last = parent;
    for index in 0..256_u32 {
        last = invite(&mut story, last, index);
    }
    let fork_place = story.story.next(0, &story.story.space());
    let fork_a = story.control(0, None, name("Fork A"));
    let scope = story.story.space();
    let first_digest = story
        .evaluator
        .checkpoint_digest_at(scope, &[fork_a])
        .unwrap();
    story.parents = Some(vec![fork_a]);
    let first = story.control(0, None, checkpoint_control(&first_digest, None));
    let mut last = first;
    for index in 256..512_u32 {
        last = invite(&mut story, last, index);
    }
    // The other fork record at the first one's place, above the same previous
    // operation, and outside the first checkpoint's past.
    story.parents = Some(vec![parent]);
    story.place = Some(fork_place);
    let fork_b = story.control(0, None, description("Fork B"));
    let heads = vec![last, fork_b, first];
    let second_digest = story.evaluator.checkpoint_digest_at(scope, &heads).unwrap();
    let last_seq = story
        .story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == last)
        .expect("the last invite")
        .unsigned
        .id_body
        .author_seq;
    story.parents = Some(heads);
    story.place = Some((last_seq + 1, Some(last)));
    let second = story.control(0, None, checkpoint_control(&second_digest, Some(first)));
    let inputs: Vec<GovernanceInput> = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    let evaluator = evaluate(&inputs);
    assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, second), GovernanceVerdict::Effective);
    assert_eq!(
        evaluator.measurements().incremental_frontier_extensions,
        1,
        "the second checkpoint must extend the kept frontier"
    );
    let frontier = evaluator
        .derive_checkpoint_frontier(second)
        .expect("a judged checkpoint");
    assert!(
        frontier.chains().any(|(_, maxima)| maxima.len() >= 2
            && maxima.contains(&last)
            && maxima.contains(&fork_b)),
        "the fork record and the chain's tip must be maxima of one chain"
    );
}

/// The fixture of [`a_removal_compaction_or_late_stub_drops_the_kept_coverage`]:
/// one due Space checkpoint and two chained leaf renames that no checkpoint
/// names.
fn kept_coverage_drop_fixture() -> (
    Vec<GovernanceInput>,
    RoomOperationId,
    RoomOperationId,
    RoomOperationId,
) {
    let name = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 96, member_bits());
    let mut last = story.story.genesis;
    for index in 0..256_u32 {
        let mut target = [0xe1; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: AccountId::from_bytes(target),
            invite_nonce: story.story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        story.parents = Some(vec![last]);
        last = story.control(0, None, control);
    }
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[last])
        .unwrap();
    story.parents = Some(vec![last]);
    let checkpoint = story.control(0, None, checkpoint_control(&digest, None));
    let first = story.control(0, None, name("Drop A"));
    let second = story.control(0, None, name("Drop B"));
    let inputs = story
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    (inputs, checkpoint, first, second)
}

/// A real drop in a graph without stubs: a removal that leaves the measured
/// checkpoint stored, a compaction, and a late stub each clear the kept
/// coverage the graph can no longer read.
#[test]
fn a_removal_compaction_or_late_stub_drops_the_kept_coverage() {
    let (inputs, checkpoint, first, second) = kept_coverage_drop_fixture();
    let mut evaluator = evaluate(&inputs);
    assert!(
        evaluator.kept_coverage_bytes() > 0,
        "the fixture must measure a kept set first"
    );
    let report = evaluator.remove(&[first]);
    assert!(
        report
            .removed
            .iter()
            .any(|input| input.operation.unsigned.operation_id == second),
        "the second name names the first"
    );
    assert!(
        !report
            .removed
            .iter()
            .any(|input| input.operation.unsigned.operation_id == checkpoint),
        "the checkpoint names neither name"
    );
    assert_eq!(
        evaluator.kept_coverage_bytes(),
        0,
        "a removal drops the kept set"
    );
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "the measured checkpoint stays stored"
    );

    let mut evaluator = evaluate(&inputs);
    assert!(evaluator.kept_coverage_bytes() > 0);
    evaluator.compact_for_test();
    assert_eq!(
        evaluator.kept_coverage_bytes(),
        0,
        "a compaction renumbers the kept set away"
    );

    let stub = evaluate(&inputs)
        .stub(second)
        .expect("a present replaceable name");
    let before_stub: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id != second)
        .cloned()
        .collect();
    let mut evaluator = evaluate(&before_stub);
    assert!(evaluator.kept_coverage_bytes() > 0);
    evaluator.seed_stubs(BTreeMap::from([(second, stub)]));
    assert_eq!(
        evaluator.kept_coverage_bytes(),
        0,
        "a late stub drops the set a stub graph can never read"
    );
}

/// A channel checkpoint extends from the previous one in the channel scope
/// while its judged set spans the Space scope.
#[test]
fn a_channel_checkpoint_extends_from_the_previous_one() {
    let (inputs, checkpoints) = channel_checkpoint_fixture();
    let evaluator = evaluate(&inputs);
    for checkpoint in &checkpoints {
        assert_eq!(
            verdict(&evaluator, *checkpoint),
            GovernanceVerdict::Effective
        );
    }
    assert_eq!(assert_checkpoint_digests_agree(&evaluator, &checkpoints), 2);
    let measured = evaluator.measurements();
    assert_eq!(measured.digest_fresh_builds, 1);
    assert_eq!(measured.digest_extensions, 1);
}

/// Adds 256 invites by `author` from `from` and a checkpoint naming
/// `previous`, returning the checkpoint and the last invite. Built through
/// `Story`, so the headers are the fold's derived ones.
fn add_checkpoint_round(
    story: &mut Story<'_>,
    author: usize,
    previous: Option<RoomOperationId>,
    from: RoomOperationId,
    seed: u8,
    round: u32,
) -> (RoomOperationId, RoomOperationId) {
    let mut last = from;
    for index in 0..256_u32 {
        let mut target = [seed; 32];
        target[4..8].copy_from_slice(&(round * 256 + index).to_be_bytes());
        last = story.invite(author, AccountId::from_bytes(target), vec![last]);
    }
    let mut heads = vec![last];
    heads.extend(previous);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &heads)
        .unwrap();
    let checkpoint = story.space_record(author, &checkpoint_control(&digest, previous), heads);
    (checkpoint, last)
}

/// Three Space checkpoints 256 invites apart, extending one another, and the
/// story's inputs. The story is returned through a closure so its borrowed
/// cast stays on the test's stack.
fn with_three_checkpoint_story(
    run: impl FnOnce(&mut Story<'_>, &[GovernanceInput], [RoomOperationId; 3]),
) {
    let cast = cast();
    let mut story = Story::new(&cast, 97, member_bits());
    let mut last = story.genesis;
    let mut previous = None;
    let mut checkpoints = [story.genesis; 3];
    for (round, checkpoint) in checkpoints.iter_mut().enumerate() {
        let (written, head) = add_checkpoint_round(
            &mut story,
            0,
            previous,
            last,
            0x41 + round as u8,
            round as u32,
        );
        *checkpoint = written;
        previous = Some(written);
        last = head;
    }
    let inputs = story.inputs();
    run(&mut story, &inputs, checkpoints);
}

/// A presence tick 100 ms after the last digest keeps the kept evaluator
/// across the 32-record batches of the next checkpoint, which extends it.
#[test]
fn a_presence_tick_between_batches_keeps_the_kept_digest() {
    with_three_checkpoint_story(|story, inputs, checkpoints| {
        let mut evaluator = evaluate(inputs);
        assert!(evaluator.has_kept_digest());
        let start = story.history().len();
        let (next, _) =
            add_checkpoint_round(story, 0, Some(checkpoints[2]), checkpoints[2], 0x51, 3);
        let added: Vec<GovernanceInput> = story.inputs()[start..].to_vec();
        let extensions_before = evaluator.measurements().digest_extensions;
        let mut now = NOW_MS;
        for batch in added.chunks(32) {
            evaluator.insert(batch.to_vec());
            now += 100;
            evaluator.set_now(now);
            evaluator.release_digest_scratch(now);
            assert!(
                evaluator.has_kept_digest(),
                "a presence tick at {now} ms dropped a hot kept digest"
            );
        }
        assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
        assert!(
            evaluator.measurements().digest_extensions > extensions_before,
            "the next checkpoint did not extend the kept evaluator"
        );
        assert_eq!(assert_checkpoint_digests_agree(&evaluator, &[next]), 1);
    });
}

/// Releasing the kept evaluator a minute after its last digest drops it; the
/// next checkpoint replays fresh.
#[test]
fn an_idle_kept_digest_is_released_after_a_minute() {
    with_three_checkpoint_story(|story, inputs, checkpoints| {
        let mut evaluator = evaluate(inputs);
        assert!(evaluator.has_kept_digest());
        evaluator.release_digest_scratch(NOW_MS + 59_999);
        assert!(evaluator.has_kept_digest());
        evaluator.release_digest_scratch(NOW_MS + 60_000);
        assert!(!evaluator.has_kept_digest());
        let start = story.history().len();
        let (next, _) =
            add_checkpoint_round(story, 0, Some(checkpoints[2]), checkpoints[2], 0x52, 3);
        let added: Vec<GovernanceInput> = story.inputs()[start..].to_vec();
        evaluator.insert(vec![added[0].clone()]);
        assert!(!evaluator.has_kept_digest());
        let fresh_before = evaluator.measurements().digest_fresh_builds;
        let extensions_before = evaluator.measurements().digest_extensions;
        evaluator.insert(added[1..].to_vec());
        assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
        assert_eq!(
            evaluator.measurements().digest_fresh_builds,
            fresh_before + 1
        );
        assert_eq!(
            evaluator.measurements().digest_extensions,
            extensions_before
        );
        assert_eq!(assert_checkpoint_digests_agree(&evaluator, &[next]), 1);
    });
}

/// A capped insert is neither extended nor kept: the extension drops the kept
/// evaluator, the checkpoint replays fresh, and that replay is not kept for
/// the next checkpoint.
#[test]
fn a_capped_insert_is_neither_extended_nor_kept() {
    with_three_checkpoint_story(|story, inputs, checkpoints| {
        let mut evaluator = evaluate(inputs);
        assert!(evaluator.has_kept_digest());
        let start = story.history().len();
        let (next, _) =
            add_checkpoint_round(story, 0, Some(checkpoints[2]), checkpoints[2], 0x53, 3);
        let added: Vec<GovernanceInput> = story.inputs()[start..].to_vec();
        let fresh_before = evaluator.measurements().digest_fresh_builds;
        let extensions_before = evaluator.measurements().digest_extensions;
        let report = {
            let _capped = crate::governance::force_capped_inserts();
            evaluator.insert(added)
        };
        assert!(report.capped > 0);
        assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
        assert_eq!(
            evaluator.measurements().digest_extensions,
            extensions_before
        );
        assert_eq!(
            evaluator.measurements().digest_fresh_builds,
            fresh_before + 1
        );
        assert!(!evaluator.has_kept_digest());
        assert_eq!(assert_checkpoint_digests_agree(&evaluator, &[next]), 1);
    });
}

/// Removing a record the kept checkpoint covers drops the kept evaluator; the
/// next checkpoint replays fresh and still equals the full-state digest.
#[test]
fn removing_a_covered_record_drops_the_kept_digest() {
    with_three_checkpoint_story(|story, inputs, checkpoints| {
        let mut evaluator = evaluate(inputs);
        assert!(evaluator.has_kept_digest());
        evaluator.remove(&[checkpoints[0]]);
        assert!(!evaluator.has_kept_digest());
        let start = story.history().len();
        let mut last = story.genesis;
        for index in 0..256_u32 {
            let mut target = [0x42; 32];
            target[4..8].copy_from_slice(&index.to_be_bytes());
            last = story.invite(1, AccountId::from_bytes(target), vec![last]);
        }
        let added: Vec<GovernanceInput> = story.inputs()[start..].to_vec();
        evaluator.insert(added);
        let heads = vec![last];
        let digest = evaluator
            .checkpoint_digest_at(story.space(), &heads)
            .unwrap();
        let (operation, next) = sign_drafted_checkpoint(
            story,
            &evaluator,
            1,
            &checkpoint_control(&digest, None),
            heads,
        );
        let fresh_before = evaluator.measurements().digest_fresh_builds;
        let extensions_before = evaluator.measurements().digest_extensions;
        evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
        ]);
        assert_eq!(verdict(&evaluator, next), GovernanceVerdict::Effective);
        // Drafting the digest above cached it by covered root, so the
        // checkpoint may reuse that digest; what must not happen is an
        // extension of the evaluator the removal dropped.
        assert!(evaluator.measurements().digest_fresh_builds <= fresh_before + 1);
        assert_eq!(
            evaluator.measurements().digest_extensions,
            extensions_before
        );
        assert_eq!(assert_checkpoint_digests_agree(&evaluator, &[next]), 1);
    });
}

/// A blake3 over every stored record's operation id and verdict, in verdict
/// order: what a change that moves one verdict changes.
fn verdict_fingerprint(inputs: &[GovernanceInput]) -> String {
    let evaluator = evaluate(inputs);
    let mut hasher = blake3::Hasher::new();
    for (id, verdict) in evaluator.verdicts() {
        hasher.update(id.as_bytes());
        hasher.update(format!("{verdict:?}").as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// A verdict's stable label: its discriminant and, where one applies, its
/// reason. Pending waits name records, whose ids the label-keyed fingerprint
/// must not depend on.
fn verdict_label(verdict: &GovernanceVerdict) -> String {
    match verdict {
        GovernanceVerdict::Effective => "effective".to_string(),
        GovernanceVerdict::NoEffect(reason) => format!("no-effect:{reason:?}"),
        GovernanceVerdict::Held => "held".to_string(),
        GovernanceVerdict::Pending(wait) => match wait {
            GovernanceWait::Missing(ids) => format!("pending:missing:{}", ids.len()),
            GovernanceWait::Dependency => "pending:dependency".to_string(),
            GovernanceWait::FutureDated => "pending:future-dated".to_string(),
            GovernanceWait::Unresolved => "pending:unresolved".to_string(),
        },
        GovernanceVerdict::Reject(reason) => format!("reject:{reason:?}"),
    }
}

/// The record's stable label: the index of its author among the fixture's
/// authors in ascending order, its author sequence, and its action kind code.
/// Unlike an operation id it does not move when the header shape changes.
fn record_labels(inputs: &[GovernanceInput]) -> BTreeMap<RoomOperationId, (usize, u64, u16)> {
    let mut authors = BTreeMap::new();
    for input in inputs {
        let body = &input.operation.unsigned.id_body;
        let key = (
            body.author_account_id,
            body.author_device_id,
            body.author_device_generation,
        );
        let next = authors.len();
        authors.entry(key).or_insert(next);
    }
    inputs
        .iter()
        .map(|input| {
            let body = &input.operation.unsigned.id_body;
            let author = authors[&(
                body.author_account_id,
                body.author_device_id,
                body.author_device_generation,
            )];
            let kind = decode_governance_record_body(body.operation_body.as_slice())
                .expect("a governance record")
                .action
                .kind
                .code();
            (
                input.operation.unsigned.operation_id,
                (author, body.author_seq, kind),
            )
        })
        .collect()
}

/// The label-keyed twin of [`verdict_fingerprint`]: the same verdicts keyed by
/// who wrote what, not by operation id. It stays equal across a header change
/// that moves ids but no verdict.
fn label_verdict_fingerprint(inputs: &[GovernanceInput]) -> String {
    let evaluator = evaluate(inputs);
    let labels = record_labels(inputs);
    let mut rows: Vec<((usize, u64, u16), String)> = evaluator
        .verdicts()
        .map(|(id, verdict)| {
            let label = labels
                .get(&id)
                .copied()
                .unwrap_or_else(|| panic!("no label for {id:?}"));
            (label, verdict_label(verdict))
        })
        .collect();
    rows.sort();
    let mut hasher = blake3::Hasher::new();
    for ((author, seq, kind), verdict) in rows {
        hasher.update(&(author as u64).to_be_bytes());
        hasher.update(&seq.to_be_bytes());
        hasher.update(&kind.to_be_bytes());
        hasher.update(verdict.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Pins the verdicts of the three scale fixtures, so every later commit of
/// the lane can show it moved none of them. The 60-member and 200-checkpoint
/// fixtures are cut to 20 members and 80 checkpoints: each still fits the
/// 30 s debug budget, which the full sizes did not.
#[test]
fn the_scale_fixtures_keep_their_verdicts() {
    let writers = many_writer_fixture();
    let (chain, _) = checkpoint_chain_fixture();
    let concurrent = concurrent_checkpoints_fixture(80);
    let mut concurrent_inputs = concurrent.before;
    concurrent_inputs.push(GovernanceInput::from_operation(Arc::new(concurrent.above)).unwrap());
    // Plan slice S1, the soundboard and the sticker pack: the two checkpoint
    // fixtures' id-keyed pins moved because their ids bind the state root,
    // whose owner MEMBER row now commits INSTALL_APP, the soundboard bits and
    // MANAGE_EXPRESSIONS (and now MODERATE_MEMBERS and the three thread
    // bits), and the governance clocks branch's fixture changes
    // moved the concurrent one again on merge. The label-keyed
    // pins did not move, and the 20-member control, which has no checkpoint,
    // did not move either, so no verdict of a non-checkpoint record changed.
    for (name, inputs, expected, expected_labels) in [
        (
            "20-member many writers",
            &writers,
            "5565595aa8562c8b76297ea9cbe5611e60e7f90d290be7dec08434ce747c6385",
            "b22d0611080edd83522b11a55d0bfe8ba0ee7ed67a85bf00453bf2819114c165",
        ),
        (
            "12 checkpoints",
            &chain,
            "7e2f740d284af7dc8a0c4818949e9bba391ee2a43d4934d64b5c8841afddf2fb",
            "fd7ec1c1442cd4b1f5f1e4d498e615f884cf3219402b779b28d1168bd0d142e4",
        ),
        (
            "80 concurrent checkpoints",
            &concurrent_inputs,
            "d1b31d5a5e455fbad198c977d6ba4a5de96ad97789918b27ca271c637b789468",
            "791d7366a1a9b72c8312c9799fc3cb9005849b988fdf86d8095b4771668512ab",
        ),
    ] {
        let fingerprint = verdict_fingerprint(inputs);
        assert_eq!(fingerprint, expected, "{name}: {fingerprint}");
        let labels = label_verdict_fingerprint(inputs);
        assert_eq!(labels, expected_labels, "{name}: {labels}");
    }
}

/// The ownership `Story` of `t14b`: two handovers and a disputed first link.
fn ownership_story_fixture() -> Vec<GovernanceInput> {
    let cast = cast();
    let mut story = Story::new(&cast, 6320, member_bits());
    let (member, third) = join_both(&mut story);
    let first = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    story.hand_over(2, 4, THIRD, third, vec![first]);
    let forged = story.offer(3, OWNER, story.genesis, vec![first]);
    story.accept_offer(1, forged, vec![forged]);
    story.inputs()
}

/// The seeded-stub story of
/// [`checkpoint_recomputation_through_a_stub_keeps_original_evidence_and_excludes_future`]
/// without the pruned record, and a seeder for that record's stub.
fn seeded_stub_fixture() -> (Vec<GovernanceInput>, impl Fn(&mut GovernanceEvaluator)) {
    let (kept, _, stubs) = seeded_stub_story(false);
    (kept, move |evaluator: &mut GovernanceEvaluator| {
        evaluator.seed_stubs(stubs.clone());
    })
}

/// The same story with a due channel checkpoint 256 records above the pruned
/// record: its kept coverage is the one the unresolved-stub answer reads.
fn seeded_stub_checkpoint_fixture() -> (
    Vec<GovernanceInput>,
    RoomOperationId,
    BTreeMap<RoomOperationId, crate::GovernanceStub>,
) {
    let (kept, checkpoint, stubs) = seeded_stub_story(true);
    (kept, checkpoint.expect("a checkpoint"), stubs)
}

/// The seeded-stub story, with a due channel checkpoint above it when asked.
fn seeded_stub_story(
    with_checkpoint: bool,
) -> (
    Vec<GovernanceInput>,
    Option<RoomOperationId>,
    BTreeMap<RoomOperationId, crate::GovernanceStub>,
) {
    let cast = cast();
    let mut story = Story::new(&cast, 187, member_bits());
    let (_, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel_with_icon(0, None);
    let renamed = story.rename_channel(0, channel, vec![creation]);
    let crown = RoomIconId::new("crown".to_string()).unwrap();
    let crowned = story.set_channel_icon(0, channel, Some(crown), vec![renamed]);
    let renamed_again = story.rename_channel(0, channel, vec![crowned]);
    let mut last = story.set_channel_icon(0, channel, None, vec![renamed_again]);
    let mut checkpoint = None;
    if with_checkpoint {
        for _ in 0..256 {
            last = story.rename_channel(0, channel, vec![last]);
        }
        let scope = super::channel_scope(story.room(), channel);
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(scope, &[last])
            .unwrap();
        checkpoint =
            Some(story.channel_record(0, channel, &checkpoint_control(&digest, None), vec![last]));
    }
    let inputs = story.inputs();
    let stub = evaluate(&inputs).stub(renamed).unwrap();
    let stubs = BTreeMap::from([(renamed, stub)]);
    let kept = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != renamed)
        .collect();
    (kept, checkpoint, stubs)
}

/// Asserts the bounded walk answers as the oracle for every ordered pair of
/// present records, in forward and reversed arrival order.
fn assert_bounded_past_agrees(inputs: &[GovernanceInput], seed: impl Fn(&mut GovernanceEvaluator)) {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        seed(&mut evaluator);
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        let present = evaluator.present_records();
        for &node in &present {
            for &other in &present {
                assert!(
                    evaluator.past_walk_agrees(node, other),
                    "reverse={reverse}: {node} in the past of {other}"
                );
            }
        }
    }
}

/// The bounded past walk answers exactly as the full walk on a seeded-stub
/// story and an ownership story.
#[test]
fn the_bounded_past_walk_answers_as_the_full_walk() {
    let (stubbed, seed_stubs) = seeded_stub_fixture();
    assert_bounded_past_agrees(&stubbed, seed_stubs);
    let ownership = ownership_story_fixture();
    assert_bounded_past_agrees(&ownership, |_| {});
}

/// An owner chain whose third update (its sequence 6) is pruned to a stub: a
/// fork at sequence 5, naming a deep record on a member's chain, has a depth
/// far above the fourth update's (sequence 7). The full walk puts the fork in
/// the fourth update's past through the stub, while the old depth-bounded walk
/// answered false.
fn fork_below_stub_fixture() -> (
    Vec<GovernanceInput>,
    BTreeMap<RoomOperationId, crate::GovernanceStub>,
    RoomOperationId,
    RoomOperationId,
) {
    let name = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let cast = cast();
    let mut story = Story::new(&cast, 92, member_bits());
    let invite_member = story.invite(0, MEMBER, vec![story.genesis]);
    let member = story.accept(2, invite_member, vec![invite_member]);
    let invite_third = story.invite(0, THIRD, vec![member]);
    story.accept(4, invite_third, vec![invite_third, member]);
    let mut updates = Vec::new();
    let mut previous = story.genesis;
    for text in ["First", "Second", "Third", "Fourth", "Fifth"] {
        story.tick();
        let update = story.space_record(0, &name(text), vec![previous]);
        updates.push(update);
        previous = update;
    }
    // A deep record on another member's chain: the fork names it, so its
    // depth is far above the owner chain's fourth update without naming a
    // record ahead of its own chain position.
    let mut deep = member;
    for index in 0..10_u32 {
        story.tick();
        deep = story.space_record(2, &name(&format!("Member {index}")), vec![deep]);
    }
    let draft = story.builder.space_draft(&name("Fork"));
    let fork = story.sign(0, draft, vec![deep], Some((5, Some(updates[0]))));
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let pruned = updates[2];
    let stub = full.stub(pruned).expect("a present replaceable record");
    let kept = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != pruned)
        .collect();
    (kept, BTreeMap::from([(pruned, stub)]), updates[3], fork)
}

/// A chain is linear below a stub only until it forks: a record on the other
/// branch is not in the walking record's past even though its sequence lies
/// below the stub. The full walk and the bounded walk agree on false (r6).
#[test]
fn a_fork_below_a_stub_is_not_in_the_past() {
    let (inputs, stubs, walker, fork) = fork_below_stub_fixture();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed_stubs(stubs);
    evaluator.insert(inputs);
    let (walker_depth, fork_depth, answer, oracle) = evaluator
        .past_walk_answers(walker, fork)
        .expect("both records are present");
    assert!(
        walker_depth <= fork_depth,
        "the fixture must put the fork at or above the walking record's depth: {walker_depth} vs {fork_depth}"
    );
    assert!(
        !oracle,
        "the walk follows the stub's branch, so the fork is not in its past"
    );
    assert!(
        !answer,
        "a chain is linear below a stub only until it forks"
    );
    assert_eq!(answer, oracle);
}

/// A checkpoint 256 invites above a Space name that a second name supersedes,
/// with that first name pruned to a stub: the checkpoint's covered past meets
/// the stub, so its judgment waits for the original.
fn checkpoint_above_stub_fixture() -> (
    Vec<GovernanceInput>,
    Vec<GovernanceInput>,
    BTreeMap<RoomOperationId, crate::GovernanceStub>,
    RoomOperationId,
) {
    let name = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let cast = cast();
    let mut story = Story::new(&cast, 94, member_bits());
    story.tick();
    let first = story.space_record(0, &name("First Space name"), vec![story.genesis]);
    story.tick();
    let second = story.space_record(0, &name("Second Space name"), vec![first]);
    let mut head = second;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa3;
        head = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[head])
        .unwrap();
    story.tick();
    let checkpoint = story.space_record(0, &checkpoint_control(&digest, None), vec![head]);
    let inputs = story.inputs();
    let stub = evaluate(&inputs)
        .stub(first)
        .expect("a superseded replaceable record");
    let kept = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id != first)
        .cloned()
        .collect();
    (inputs, kept, BTreeMap::from([(first, stub)]), checkpoint)
}

/// A pruned-stub fixture: its kept records, the stubs to seed, the checkpoint
/// whose answer is read, and the stub id that answer must be.
type StubReachFixture = (
    Vec<GovernanceInput>,
    BTreeMap<RoomOperationId, crate::GovernanceStub>,
    RoomOperationId,
    RoomOperationId,
);

/// One attempt at [`channel_checkpoint_through_a_stub_loss_fixture`]: a
/// channel record anchored at a stored Space name whose parent is a Space
/// stub, that stub's newest loss resting on a lower-id Space stub.
fn channel_checkpoint_through_a_stub_loss(seed: u64) -> Option<StubReachFixture> {
    let name = |text: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(text.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    let cast = cast();
    let mut story = Story::new(&cast, seed, member_bits());
    let (member, _) = join_both(&mut story);
    story.tick();
    let lower = story.space_record(0, &name("First Space name"), vec![story.genesis]);
    story.tick();
    let upper = story.space_record(0, &name("Second Space name"), vec![lower]);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    // The loss rests on `upper`, so it reaches `lower` through it; `mid` names
    // the loss and is pruned to the stub the covered record rests on.
    let kick = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        MEMBER,
        Some(member),
        vec![member, upper],
    );
    story.tick();
    let mid = story.space_record(0, &name("Third Space name"), vec![kick]);
    story.tick();
    let later = story.space_record(0, &name("Fourth Space name"), vec![mid]);
    let anchor = space_anchor(vec![later]);
    let scope = super::channel_scope(story.room(), channel);
    let renamed = rename_under(&mut story, 0, channel, Some(anchor.clone()), vec![grant]);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(scope, &[renamed])
        .unwrap();
    let checkpoint = story.channel_record(
        0,
        channel,
        &checkpoint_control(&digest, None).anchored(anchor),
        vec![renamed],
    );
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    // The loss branch decides only when the lower stub comes first.
    if lower >= mid {
        return None;
    }
    let lower_stub = full.stub(lower).expect("a superseded Space name");
    let mid_stub = full.stub(mid).expect("a Space name resting on the loss");
    let kept = inputs
        .into_iter()
        .filter(|input| {
            let id = input.operation.unsigned.operation_id;
            id != lower && id != mid
        })
        .collect();
    Some((
        kept,
        BTreeMap::from([(lower, lower_stub), (mid, mid_stub)]),
        checkpoint,
        lower,
    ))
}

/// A covered channel record resting on a stored Space record whose parent is
/// a Space stub, with that stub's newest loss resting on a lower-id Space
/// stub: only the stub's newest-loss reach arrives at the lower stub.
fn channel_checkpoint_through_a_stub_loss_fixture() -> StubReachFixture {
    (200..300)
        .find_map(channel_checkpoint_through_a_stub_loss)
        .expect("a seed whose lower stub id comes first")
}

/// The story of [`a_checkpoint_flood_without_new_records_is_not_due`]: one
/// due checkpoint, then a flood naming no new records.
fn checkpoint_flood_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let mut cast = cast();
    let manifest = cast[0].manifest;
    for seed in 201..=204 {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: OWNER,
            manifest,
        });
    }
    let mut story = Story::new(&cast, 72, member_bits());
    let mut last = story.genesis;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa2;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[last])
        .unwrap();
    story.tick();
    let first = story.space_record(0, &checkpoint_control(&digest, None), vec![last]);
    story.tick();
    let flood: Vec<RoomOperationId> = [
        checkpoint_control(&digest, Some(first)),
        checkpoint_control(&digest, None),
        checkpoint_control(&digest, Some(first)),
        checkpoint_control(&digest, None),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, control)| story.space_record(5 + index, &control, vec![first]))
    .collect();
    let renamed = RoomScopedControlAction::space_updated(
        &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
            version: WireVersion::new(),
            name: Some(RoomName::new("Renamed after the flood".to_string()).unwrap()),
            description: None,
            ext: Default::default(),
        },
    )
    .unwrap();
    story.tick();
    story.space_record(0, &renamed, vec![]);
    let mut checkpoints = vec![first];
    checkpoints.extend(flood);
    (story.inputs(), checkpoints)
}

/// The story of
/// [`another_members_mismatching_checkpoints_do_not_stop_an_honest_checkpoint`].
fn another_members_mismatching_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = Story::new(&cast, 86, member_bits());
    let (member, third) = join_both(&mut story);
    let mut last = story.genesis;
    let mut named = Vec::new();
    let mut floods = Vec::new();
    let mut previous_flood = None;
    for _ in 0..2 {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0xc0;
            last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
        }
        let mut wrong = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last, third])
            .unwrap();
        wrong.state_root = [0x5a; 32];
        story.tick();
        let flood = story.space_record(4, &checkpoint_control(&wrong, previous_flood), vec![last]);
        floods.push(flood);
        named.push(flood);
        previous_flood = Some(flood);
    }
    for index in 1..=200_u8 {
        let mut target = [index; 32];
        target[0] = 0xc1;
        last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
    }
    let drafting = evaluate(&story.inputs());
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, member])
        .unwrap();
    let (_, honest) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    let mut checkpoints = floods;
    checkpoints.push(honest);
    (story.inputs(), checkpoints)
}

/// The story of
/// [`another_members_other_rules_checkpoints_do_not_stop_an_honest_checkpoint`].
fn another_members_other_rules_fixture() -> (Vec<GovernanceInput>, Vec<RoomOperationId>) {
    let cast = cast();
    let mut story = Story::new(&cast, 87, member_bits());
    let (member, _) = join_both(&mut story);
    let mut last = story.genesis;
    let mut named = Vec::new();
    let mut floods = Vec::new();
    let mut previous_flood = None;
    for _ in 0..2 {
        for index in 1..=u8::MAX {
            let mut target = [index; 32];
            target[0] = 0xc2;
            last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
        }
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &[last, member])
            .unwrap();
        let control = RoomScopedControlAction::governance_checkpoint(
            &hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
                version: WireVersion::new(),
                rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION + 1,
                previous: previous_flood,
                covered_chains: digest.covered_chains,
                covered_root: [0x77; 32],
                state_rows: digest.state_rows,
                state_root: [0x77; 32],
                stub_count: digest.stub_count,
                stub_root: [0x77; 32],
                ext: Default::default(),
            },
        )
        .unwrap();
        story.tick();
        let flood = story.space_record(4, &control, vec![last]);
        floods.push(flood);
        named.push(flood);
        previous_flood = Some(flood);
    }
    for index in 1..=200_u8 {
        let mut target = [index; 32];
        target[0] = 0xc3;
        last = story.invite(0, AccountId::from_bytes(target), std::mem::take(&mut named));
    }
    let drafting = evaluate(&story.inputs());
    let digest = drafting
        .checkpoint_digest_at(story.space(), &[last, member])
        .unwrap();
    let (_, honest) = sign_drafted_checkpoint(
        &mut story,
        &drafting,
        2,
        &checkpoint_control(&digest, None),
        vec![last],
    );
    let mut checkpoints = floods;
    checkpoints.push(honest);
    (story.inputs(), checkpoints)
}

/// A restored checkpoint's frontier and digest, handed in before its record.
type RestoredBoundarySeeds = BTreeMap<RoomOperationId, (Frontier, crate::CheckpointDigest)>;

/// Three checkpoints 256 invites apart whose last one is a verified restored
/// boundary: its frontier and digest are handed in before its own record
/// arrives, so its kept coverage has no checkpoint list and reads the pairwise
/// walk for the two it had seen.
fn restored_boundary_fixture() -> (
    Vec<GovernanceInput>,
    Vec<RoomOperationId>,
    RestoredBoundarySeeds,
) {
    let cast = cast();
    let mut story = Story::new(&cast, 73, member_bits());
    let mut last = story.genesis;
    let mut previous = None;
    let mut checkpoints = Vec::with_capacity(3);
    for round in 0..3_u32 {
        for index in 0..256_u32 {
            let mut target = [0xa1; 32];
            target[..4].copy_from_slice(&(round * 256 + index).to_be_bytes());
            last = story.invite(0, AccountId::from_bytes(target), vec![]);
        }
        let mut heads = vec![last];
        heads.extend(previous);
        let digest = evaluate(&story.inputs())
            .checkpoint_digest_at(story.space(), &heads)
            .unwrap();
        story.tick();
        let mut parents = vec![last];
        parents.extend(previous);
        let checkpoint = story.space_record(0, &checkpoint_control(&digest, previous), parents);
        previous = Some(checkpoint);
        checkpoints.push(checkpoint);
    }
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let restored = *checkpoints.last().unwrap();
    let frontier = full
        .frontier(restored)
        .expect("the checkpoint keeps a frontier")
        .clone();
    let digest = (*full
        .checkpoint_digest(restored)
        .expect("the last checkpoint's digest"))
    .clone();
    (
        inputs,
        checkpoints,
        BTreeMap::from([(restored, (frontier, digest))]),
    )
}

/// Asserts the kept checkpoint-past answer equals the pairwise walk for every
/// checkpoint, in forward and reversed arrival order.
fn assert_kept_checkpoint_past_agrees(
    inputs: &[GovernanceInput],
    checkpoints: &[RoomOperationId],
    seed: impl Fn(&mut GovernanceEvaluator),
) {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        seed(&mut evaluator);
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        for &checkpoint in checkpoints {
            assert_eq!(
                evaluator.checkpoint_seen_kept(checkpoint),
                evaluator.checkpoint_seen_pairwise(checkpoint),
                "reverse={reverse}: checkpoint {checkpoint:?}"
            );
        }
    }
}

/// The kept checkpoint past answers exactly as the pairwise walk on the two
/// scale fixtures and every checkpoint story the gates name.
#[test]
fn the_kept_checkpoint_past_answers_as_the_pairwise_walk() {
    let (chain, chain_checkpoints) = checkpoint_chain_fixture();
    assert_kept_checkpoint_past_agrees(&chain, &chain_checkpoints, |_| {});
    let concurrent = concurrent_checkpoints_fixture(80);
    assert_kept_checkpoint_past_agrees(&concurrent.before, &concurrent.checkpoints, |_| {});
    let (flood, flood_checkpoints) = checkpoint_flood_fixture();
    assert_kept_checkpoint_past_agrees(&flood, &flood_checkpoints, |_| {});
    let (mismatching, mismatching_checkpoints) = another_members_mismatching_fixture();
    assert_kept_checkpoint_past_agrees(&mismatching, &mismatching_checkpoints, |_| {});
    let (other_rules, other_rules_checkpoints) = another_members_other_rules_fixture();
    assert_kept_checkpoint_past_agrees(&other_rules, &other_rules_checkpoints, |_| {});
    let (restored, restored_checkpoints, seeds) = restored_boundary_fixture();
    assert_kept_checkpoint_past_agrees(&restored, &restored_checkpoints, |evaluator| {
        evaluator.seed(
            seeds
                .iter()
                .map(|(checkpoint, (frontier, _))| (*checkpoint, frontier.clone()))
                .collect(),
            seeds
                .iter()
                .map(|(checkpoint, (_, digest))| (*checkpoint, digest.clone()))
                .collect(),
        );
    });
}

/// Asserts the kept unresolved-stub answer equals the full walk for every
/// checkpoint, in forward and reversed arrival order.
fn assert_unresolved_stub_agrees(
    inputs: &[GovernanceInput],
    checkpoints: &[RoomOperationId],
    seed: impl Fn(&mut GovernanceEvaluator),
) {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        seed(&mut evaluator);
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        for &checkpoint in checkpoints {
            assert_eq!(
                evaluator.unresolved_stub_kept(checkpoint),
                evaluator.unresolved_stub_oracle(checkpoint),
                "reverse={reverse}: checkpoint {checkpoint:?}"
            );
        }
    }
}

/// The kept unresolved-stub answer equals the full walk on every fixture,
/// including a checkpoint above a stub and every present record of the
/// fork-below-stub and seeded-stub stories.
#[test]
fn the_kept_unresolved_stub_answer_agrees_with_the_full_walk() {
    let (chain, chain_checkpoints) = checkpoint_chain_fixture();
    assert_unresolved_stub_agrees(&chain, &chain_checkpoints, |_| {});
    let concurrent = concurrent_checkpoints_fixture(80);
    assert_unresolved_stub_agrees(&concurrent.before, &concurrent.checkpoints, |_| {});
    let (flood, flood_checkpoints) = checkpoint_flood_fixture();
    assert_unresolved_stub_agrees(&flood, &flood_checkpoints, |_| {});
    let (mismatching, mismatching_checkpoints) = another_members_mismatching_fixture();
    assert_unresolved_stub_agrees(&mismatching, &mismatching_checkpoints, |_| {});
    let (other_rules, other_rules_checkpoints) = another_members_other_rules_fixture();
    assert_unresolved_stub_agrees(&other_rules, &other_rules_checkpoints, |_| {});
    let (restored, restored_checkpoints, seeds) = restored_boundary_fixture();
    assert_unresolved_stub_agrees(&restored, &restored_checkpoints, |evaluator| {
        evaluator.seed(
            seeds
                .iter()
                .map(|(checkpoint, (frontier, _))| (*checkpoint, frontier.clone()))
                .collect(),
            seeds
                .iter()
                .map(|(checkpoint, (_, digest))| (*checkpoint, digest.clone()))
                .collect(),
        );
    });
    let (_, above_stub, stubs, checkpoint) = checkpoint_above_stub_fixture();
    let pruned = *stubs.keys().next().expect("the stub's id");
    assert_unresolved_stub_agrees(&above_stub, &[checkpoint], |evaluator| {
        evaluator.seed_stubs(stubs.clone());
    });
    let room = above_stub[0].operation.unsigned.id_body.scope.room_id;
    let mut fast = GovernanceEvaluator::new(room, NOW_MS);
    fast.seed_stubs(stubs.clone());
    fast.insert(above_stub);
    assert!(
        matches!(
            fast.checkpoint_coverage_stub(checkpoint),
            Some((true, Some(stub))) if stub == pruned
        ),
        "the checkpoint must answer from its kept coverage"
    );
    // The fork-below-stub story itself has no checkpoint whose standing settles:
    // its synthetic owner-chain fork leaves the latest Space settings pending,
    // so every record above it waits. The same-scope stub answer is covered by
    // `checkpoint_above_stub_fixture`; the fork's own bounded walk is covered by
    // `a_fork_below_a_stub_is_in_the_past`, so its two vacuous calls are dropped.
    let (seeded, seeded_checkpoint, seeded_stubs) = seeded_stub_checkpoint_fixture();
    let seeded_pruned = *seeded_stubs.keys().next().expect("the stub's id");
    let seeded_checkpoints: Vec<RoomOperationId> = evaluate(&seeded)
        .verdicts()
        .map(|(operation_id, _)| operation_id)
        .collect();
    assert_unresolved_stub_agrees(&seeded, &seeded_checkpoints, |evaluator| {
        evaluator.seed_stubs(seeded_stubs.clone());
    });
    let room = seeded[0].operation.unsigned.id_body.scope.room_id;
    let mut fast = GovernanceEvaluator::new(room, NOW_MS);
    fast.seed_stubs(seeded_stubs.clone());
    fast.insert(seeded);
    assert!(
        matches!(
            fast.checkpoint_coverage_stub(seeded_checkpoint),
            Some((true, Some(stub))) if stub == seeded_pruned
        ),
        "the checkpoint above the seeded stub must answer from its kept coverage"
    );
}

/// Asserts the kept unresolved-stub answer, and the coverage it reads, on
/// `checkpoint`, in forward and reversed arrival order.
fn assert_checkpoint_stub_answer(
    inputs: &[GovernanceInput],
    stubs: &BTreeMap<RoomOperationId, crate::GovernanceStub>,
    checkpoint: RoomOperationId,
    expected: RoomOperationId,
) {
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        evaluator.seed_stubs(stubs.clone());
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        assert_eq!(
            evaluator.checkpoint_coverage_stub(checkpoint),
            Some((true, Some(expected))),
            "reverse={reverse}: the kept coverage did not meet the expected stub"
        );
        assert_eq!(
            evaluator.unresolved_stub_kept(checkpoint),
            Some(Some(expected)),
            "reverse={reverse}"
        );
        assert_eq!(
            evaluator.unresolved_stub_kept(checkpoint),
            evaluator.unresolved_stub_oracle(checkpoint),
            "reverse={reverse}"
        );
    }
}

/// The loss branch of `derive_stub_reach`: the covered channel record's
/// stored Space parent is pruned to a stub whose newest loss is the only
/// route to the lower-id stub. Without the loss branch the answer is the
/// parent's own stub id.
#[test]
fn the_stub_loss_branch_reaches_a_lower_stub() {
    let (inputs, stubs, checkpoint, expected) = channel_checkpoint_through_a_stub_loss_fixture();
    assert_checkpoint_stub_answer(&inputs, &stubs, checkpoint, expected);
}

/// Removing a record below a checkpoint above a stub, then re-inserting what
/// the removal took with it, remeasures the checkpoint's coverage: the answer
/// and the full-walk oracle agree again.
#[test]
fn removing_and_reinserting_below_a_checkpoint_above_a_stub_keeps_the_answer() {
    let (_, kept, stubs, checkpoint) = checkpoint_above_stub_fixture();
    let pruned = *stubs.keys().next().expect("the stub's id");
    let below = kept
        .iter()
        .find(|input| input.operation.unsigned.operation_id == checkpoint)
        .and_then(|input| input.operation.unsigned.id_body.previous_operation_id)
        .expect("the checkpoint's previous operation");
    let room = kept[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed_stubs(stubs.clone());
    evaluator.insert(kept);
    assert_eq!(
        evaluator.checkpoint_coverage_stub(checkpoint),
        Some((true, Some(pruned)))
    );
    let report = evaluator.remove(&[below]);
    assert!(
        report
            .removed
            .iter()
            .any(|input| input.operation.unsigned.operation_id == checkpoint),
        "the checkpoint names the removed record"
    );
    assert!(evaluator.verdict(checkpoint).is_none());
    let walks_before = evaluator.measurements().coverage_walks;
    let incremental_before = evaluator.measurements().incremental_coverage_walks;
    evaluator.insert(report.removed);
    let measured = evaluator.measurements();
    assert_eq!(
        measured.coverage_walks,
        walks_before + 1,
        "the removal dropped the kept coverage; the re-inserted checkpoint walked its full past"
    );
    assert_eq!(
        measured.incremental_coverage_walks, incremental_before,
        "a removed record cannot leave a kept delta behind"
    );
    assert_eq!(
        evaluator.checkpoint_coverage_stub(checkpoint),
        Some((true, Some(pruned))),
        "the re-inserted checkpoint measured its coverage again"
    );
    assert_eq!(
        evaluator.unresolved_stub_kept(checkpoint),
        Some(Some(pruned))
    );
    assert_eq!(
        evaluator.unresolved_stub_kept(checkpoint),
        evaluator.unresolved_stub_oracle(checkpoint)
    );
}

/// A restored boundary among several checkpoints really takes the pairwise
/// path: its kept coverage has no checkpoint list, and every answer still
/// equals the pairwise oracle.
#[test]
fn a_restored_boundary_with_several_checkpoints_uses_the_pairwise_past() {
    let (inputs, checkpoints, seeds) = restored_boundary_fixture();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed(
        seeds
            .iter()
            .map(|(checkpoint, (frontier, _))| (*checkpoint, frontier.clone()))
            .collect(),
        seeds
            .iter()
            .map(|(checkpoint, (_, digest))| (*checkpoint, digest.clone()))
            .collect(),
    );
    evaluator.insert(inputs);
    let first = checkpoints[0];
    let restored = *checkpoints.last().unwrap();
    assert_eq!(
        evaluator.checkpoint_coverage_has_checkpoint_list(first),
        Some(true)
    );
    assert_eq!(
        evaluator.checkpoint_coverage_has_checkpoint_list(restored),
        Some(false),
        "a restored boundary keeps no checkpoint list"
    );
    for checkpoint in &checkpoints {
        assert_eq!(
            evaluator.checkpoint_seen_kept(*checkpoint),
            evaluator.checkpoint_seen_pairwise(*checkpoint),
            "{checkpoint:?}"
        );
    }
}

/// A restored boundary above a stub: its coverage comes from the stored
/// digest without a walk, the unresolved-stub answer falls back to the full
/// walk, and the verified boundary still takes effect.
#[test]
fn a_restored_boundary_above_a_stub_keeps_its_verdict() {
    let (full_inputs, kept, stubs, checkpoint) = checkpoint_above_stub_fixture();
    let full = evaluate(&full_inputs);
    let frontier = full
        .frontier(checkpoint)
        .expect("the checkpoint keeps a frontier")
        .clone();
    let digest = (*full
        .checkpoint_digest(checkpoint)
        .expect("the checkpoint's digest"))
    .clone();
    let pruned = *stubs.keys().next().expect("the stub's id");
    let room = kept[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        evaluator.seed_stubs(stubs.clone());
        evaluator.seed(
            BTreeMap::from([(checkpoint, frontier.clone())]),
            BTreeMap::from([(checkpoint, digest.clone())]),
        );
        let mut arrival = kept.clone();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        assert_eq!(
            evaluator.checkpoint_coverage_has_checkpoint_list(checkpoint),
            Some(false),
            "reverse={reverse}: a restored boundary keeps no checkpoint list"
        );
        assert!(
            matches!(
                evaluator.checkpoint_coverage_stub(checkpoint),
                Some((false, None))
            ),
            "reverse={reverse}: a restored boundary carries no stub walk"
        );
        assert_eq!(
            evaluator.unresolved_stub_kept(checkpoint),
            Some(Some(pruned)),
            "reverse={reverse}: the restored past still meets the stub"
        );
        assert_eq!(
            evaluator.unresolved_stub_kept(checkpoint),
            evaluator.unresolved_stub_oracle(checkpoint),
            "reverse={reverse}"
        );
        assert_eq!(
            verdict(&evaluator, checkpoint),
            GovernanceVerdict::Effective,
            "reverse={reverse}"
        );
    }
}

/// A frontier the trim drops is derived again equal, after every checkpoint of
/// the 12-checkpoint fixture is held.
#[test]
fn a_dropped_checkpoint_frontier_is_derived_again_equal() {
    let (inputs, checkpoints) = checkpoint_chain_fixture();
    let mut evaluator = evaluate(&inputs);
    let before: Vec<Frontier> = checkpoints
        .iter()
        .map(|checkpoint| {
            evaluator
                .derive_checkpoint_frontier(*checkpoint)
                .expect("a checkpoint frontier")
        })
        .collect();
    assert_eq!(evaluator.checkpoint_frontiers_held(), checkpoints.len());
    evaluator.trim_checkpoint_frontiers();
    assert_eq!(
        evaluator.checkpoint_frontiers_held(),
        GovernanceEvaluator::kept_checkpoint_frontier_limit()
    );
    for (checkpoint, frontier) in checkpoints.iter().zip(before) {
        assert_eq!(
            evaluator.derive_checkpoint_frontier(*checkpoint),
            Some(frontier),
            "{checkpoint:?}"
        );
    }
}

/// A restored checkpoint frontier loaded from the store is never dropped by
/// the trim, even when deeper non-restored frontiers are kept around it.
#[test]
fn a_restored_checkpoint_frontier_is_never_dropped() {
    let (inputs, checkpoints) = checkpoint_chain_fixture();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let full = evaluate(&inputs);
    let restored = checkpoints[0];
    let frontier = full
        .derive_checkpoint_frontier(restored)
        .expect("the first checkpoint's frontier");
    let digest = (*full
        .checkpoint_digest(restored)
        .expect("the first checkpoint's digest"))
    .clone();
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed(
        BTreeMap::from([(restored, frontier.clone())]),
        BTreeMap::from([(restored, digest)]),
    );
    evaluator.insert(inputs);
    for checkpoint in &checkpoints {
        let _ = evaluator.derive_checkpoint_frontier(*checkpoint);
    }
    assert_eq!(evaluator.checkpoint_frontiers_held(), checkpoints.len());
    evaluator.trim_checkpoint_frontiers();
    assert_eq!(
        evaluator.checkpoint_frontier_is_restored(restored),
        Some(true)
    );
    assert_eq!(
        evaluator.derive_checkpoint_frontier(restored),
        Some(frontier)
    );
    assert_eq!(
        evaluator.checkpoint_frontiers_held(),
        GovernanceEvaluator::kept_checkpoint_frontier_limit() + 1
    );
}

/// The kept checkpoint's frontier survives the trim even when deeper channel
/// records would push it out: trimming it would make the next checkpoint walk
/// its whole past again.
#[test]
fn the_trim_keeps_the_kept_checkpoint_frontier() {
    let cast = cast();
    let mut story = Story::new(&cast, 91, member_bits());
    join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let mut last = grant;
    for _ in 0..256 {
        last = story.rename_channel(0, channel, vec![last]);
    }
    let scope = super::channel_scope(story.room(), channel);
    let digest = evaluate(&story.inputs())
        .checkpoint_digest_at(scope, &[last])
        .unwrap();
    let checkpoint =
        story.channel_record(0, channel, &checkpoint_control(&digest, None), vec![last]);
    let mut deeper = Vec::new();
    let mut last = checkpoint;
    for _ in 0..5 {
        last = story.rename_channel(0, channel, vec![last]);
        deeper.push(last);
    }
    let mut evaluator = evaluate(&story.inputs());
    assert!(
        evaluator.kept_coverage_bytes() > 0,
        "the channel checkpoint kept its coverage"
    );
    for record in &deeper {
        let _ = evaluator
            .derive_checkpoint_frontier(*record)
            .expect("a channel record's past frontier");
    }
    evaluator.trim_checkpoint_frontiers();
    assert_eq!(
        evaluator.checkpoint_frontiers_held(),
        GovernanceEvaluator::kept_checkpoint_frontier_limit(),
        "the trim keeps its limit"
    );
    assert!(
        evaluator.checkpoint_frontier_held(checkpoint),
        "the kept checkpoint's frontier must survive though its channel records are deeper"
    );
}

/// A graph holding a stub keeps no checkpoint coverage, even when the
/// checkpoint's own walk meets none: a stub graph never measures coverage
/// incrementally, so the set could never be read.
#[test]
fn a_stub_graph_keeps_no_checkpoint_coverage() {
    let (inputs, checkpoint, _, second) = kept_coverage_drop_fixture();
    let stub = evaluate(&inputs)
        .stub(second)
        .expect("a present replaceable name");
    let kept: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| input.operation.unsigned.operation_id != second)
        .cloned()
        .collect();
    let room = kept[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.seed_stubs(BTreeMap::from([(second, stub)]));
    evaluator.insert(kept);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective,
        "the checkpoint measured its coverage"
    );
    assert!(evaluator.measurements().coverage_walks >= 1);
    assert_eq!(
        evaluator.kept_coverage_bytes(),
        0,
        "a graph with a stub keeps no covered set"
    );
}

/// A concurrent checkpoint's smaller full walk does not replace a larger kept
/// coverage: the next honest checkpoint still extends the larger set instead
/// of walking its whole past.
#[test]
fn a_concurrent_checkpoints_walk_does_not_replace_a_larger_kept_set() {
    let _no_coverage_cross_check = crate::governance::without_coverage_cross_check();
    let invite = |story: &mut SignedPermissionStory<'_>, last: RoomOperationId, index: u32| {
        let mut target = [0xe3; 32];
        target[..4].copy_from_slice(&index.to_be_bytes());
        let action = RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: AccountId::from_bytes(target),
            invite_nonce: story.story.builder.nonce(),
            expires_at_ms: default_room_target_invite_expiry(story.story.builder.clock()).unwrap(),
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
        story.parents = Some(vec![last]);
        story.control(0, None, control)
    };
    let cast = cast();
    let mut story = SignedPermissionStory::new(&cast, 89, member_bits());
    let mut last = story.story.genesis;
    for index in 0..256_u32 {
        last = invite(&mut story, last, index);
    }
    let first_head = last;
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[first_head])
        .unwrap();
    story.parents = Some(vec![first_head]);
    let first = story.control(0, None, checkpoint_control(&digest, None));
    let mut last = first;
    for index in 256..512_u32 {
        last = invite(&mut story, last, index);
    }
    let second_head = last;
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[second_head, first])
        .unwrap();
    story.parents = Some(vec![second_head, first]);
    let second = story.control(0, None, checkpoint_control(&digest, Some(first)));
    let main_end = story.story.history().len();
    // Another member's checkpoint over the first head alone covers fewer
    // records than the second one, and no honest later checkpoint reaches it.
    let older = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[first_head])
        .unwrap();
    let (_, concurrent) = sign_drafted_checkpoint(
        &mut story.story,
        &story.evaluator,
        1,
        &checkpoint_control(&older, None),
        vec![first_head],
    );
    let concurrent_end = story.story.history().len();
    let mut last = second_head;
    for index in 512..768_u32 {
        last = invite(&mut story, last, index);
    }
    let third_head = last;
    let digest = story
        .evaluator
        .checkpoint_digest_at(story.story.space(), &[third_head, second])
        .unwrap();
    story.parents = Some(vec![third_head, second]);
    let third = story.control(0, None, checkpoint_control(&digest, Some(second)));
    let inputs = story.story.inputs();
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
    evaluator.insert(inputs[..main_end].to_vec());
    let after_main = evaluator.measurements();
    evaluator.insert(inputs[main_end..concurrent_end].to_vec());
    let after_concurrent = evaluator.measurements();
    evaluator.insert(inputs[concurrent_end..].to_vec());
    let after_third = evaluator.measurements();
    assert_eq!(
        after_concurrent.coverage_walks,
        after_main.coverage_walks + 1,
        "the concurrent checkpoint walks its own past"
    );
    assert_eq!(
        after_third.coverage_walks, after_concurrent.coverage_walks,
        "the next honest checkpoint must not walk its whole past"
    );
    assert_eq!(
        after_third.incremental_coverage_walks,
        after_concurrent.incremental_coverage_walks + 1,
        "the next honest checkpoint extends the larger kept set"
    );
    assert_eq!(
        verdict(&evaluator, second),
        GovernanceVerdict::Effective,
        "the larger kept checkpoint stays effective"
    );
    assert!(
        !matches!(
            verdict(&evaluator, concurrent),
            GovernanceVerdict::Pending(_)
        ),
        "the concurrent checkpoint is judged too"
    );
    assert!(
        !matches!(verdict(&evaluator, third), GovernanceVerdict::Pending(_)),
        "the third checkpoint is judged"
    );
}

/// Two devices writing one channel field without seeing each other.
fn concurrent_channel_writers_fixture() -> Vec<GovernanceInput> {
    let cast = cast();
    let mut story = Story::new(&cast, 88, member_bits());
    join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    story.rename_channel(2, channel, vec![creation]);
    story.rename_channel(3, channel, vec![creation]);
    story.inputs()
}

/// Two records signed at one chain position, as
/// [`forked_old_invite_stays_valid`] builds them.
fn same_chain_fork_fixture() -> Vec<GovernanceInput> {
    let cast = cast();
    let mut story = Story::new(&cast, 21, member_bits());
    let genesis = story.genesis;
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let after_invite = story.next(0, &story.space());
    story.invite(0, THIRD, vec![]);
    story.tick();
    let action = RoomTargetInviteAction {
        version: WireVersion::new(),
        target_account_id: THIRD,
        invite_nonce: story.builder.nonce(),
        expires_at_ms: default_room_target_invite_expiry(story.builder.clock()).unwrap(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_created(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let fork = story.sign(0, draft, vec![], Some(after_invite));
    story.accept(2, invite, vec![invite, fork]);
    story.inputs()
}

/// Every `(subject, scope)` pair a fixture's headers name.
fn subjects_named_by(inputs: &[GovernanceInput]) -> Vec<(SubjectKey, RoomScopeIdBody)> {
    let mut subjects = Vec::new();
    for input in inputs {
        let scope = input.operation.unsigned.id_body.scope;
        let named = input
            .header
            .writes
            .as_slice()
            .iter()
            .map(|write| write.subject)
            .chain(
                input
                    .header
                    .reads
                    .as_slice()
                    .iter()
                    .map(|read| read.subject),
            );
        for subject in named {
            if !subjects.contains(&(subject, scope)) {
                subjects.push((subject, scope));
            }
        }
    }
    subjects
}

/// Asserts the namer-first heads equal the pairwise heads for every subject
/// of `inputs`, in forward and reversed arrival order.
fn assert_subject_heads_agree(inputs: &[GovernanceInput]) {
    let subjects = subjects_named_by(inputs);
    let room = inputs[0].operation.unsigned.id_body.scope.room_id;
    for reverse in [false, true] {
        let mut evaluator = GovernanceEvaluator::new(room, NOW_MS);
        let mut arrival = inputs.to_vec();
        if reverse {
            arrival.reverse();
        }
        evaluator.insert(arrival);
        for (subject, scope) in &subjects {
            assert_eq!(
                evaluator.subject_heads(subject, scope).heads,
                evaluator.subject_heads_pairwise(subject, scope),
                "reverse={reverse}: {subject:?}"
            );
        }
    }
}

/// The heads found through namers are the pairwise heads on the three scale
/// fixtures, a concurrent-writers story and a same-chain fork.
#[test]
fn the_heads_found_through_namers_are_the_pairwise_heads() {
    let writers = many_writer_fixture();
    assert_subject_heads_agree(&writers);
    let (chain, _) = checkpoint_chain_fixture();
    assert_subject_heads_agree(&chain);
    let concurrent = concurrent_checkpoints_fixture(80);
    let mut concurrent_inputs = concurrent.before;
    concurrent_inputs.push(GovernanceInput::from_operation(Arc::new(concurrent.above)).unwrap());
    assert_subject_heads_agree(&concurrent_inputs);
    let writers = concurrent_channel_writers_fixture();
    assert_subject_heads_agree(&writers);
    let fork = same_chain_fork_fixture();
    assert_subject_heads_agree(&fork);
}

#[path = "stub_order_tests.rs"]
mod stub_order_tests;

#[path = "trim_scope_tests.rs"]
mod trim_scope_tests;

#[path = "frontier_base_tests.rs"]
mod frontier_base_tests;

#[path = "leaves_growth_tests.rs"]
mod leaves_growth_tests;

#[path = "join_link_tests.rs"]
mod join_link_tests;

/// SC4b: unavailable ORIGINAL ancestry cannot become checkpoint authority;
/// keeping the ORIGINAL signed body yields the full-history commitment.
#[test]
fn checkpoint_recomputation_through_a_stub_keeps_original_evidence_and_excludes_future() {
    let cast = cast();
    let mut story = Story::new(&cast, 187, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel_with_icon(0, None);
    let renamed = story.rename_channel(0, channel, vec![creation]);
    let crown = RoomIconId::new("crown".to_string()).unwrap();
    let crowned = story.set_channel_icon(0, channel, Some(crown), vec![renamed]);
    let renamed_again = story.rename_channel(0, channel, vec![crowned]);
    let head = story.set_channel_icon(0, channel, None, vec![renamed_again]);
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let expected = full.checkpoint_digest_at(story.space(), &[head]).unwrap();
    let stub = full.stub(renamed).unwrap();
    let kept: Vec<_> = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != renamed)
        .collect();
    for reverse in [false, true] {
        let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
        pruned.seed_stubs(BTreeMap::from([(renamed, stub.clone())]));
        let mut arrival = kept.clone();
        if reverse {
            arrival.reverse();
        }
        for input in arrival {
            pruned.insert(vec![input]);
        }
        assert_eq!(
            pruned.checkpoint_digest_at(story.space(), &[head]),
            None,
            "stub depth/size do not prove exact ancestry; reverse={reverse}"
        );
        assert_pruned_current_rows_and_kept_evidence(&full, &pruned, &[Some(channel)]);
        for id in [creation, crowned, head, member, third] {
            assert_eq!(pruned.verdict(id), full.verdict(id), "{id:?}");
            assert_eq!(pruned.newest_losses(id), full.newest_losses(id), "{id:?}");
        }
    }
    let mut original = evaluate(&story.inputs());
    original.seed_stubs(BTreeMap::from([(renamed, stub)]));
    assert_eq!(
        original.checkpoint_digest_at(story.space(), &[head]),
        Some(expected.clone())
    );
    let later = story.deny(
        0,
        RoomScopedDenialKind::GRANT_REVOKED,
        THIRD,
        Some(third),
        vec![head],
    );
    let with_future = evaluate(&story.inputs());
    assert_eq!(
        with_future.checkpoint_digest_at(story.space(), &[head]),
        Some(expected)
    );
    assert!(!with_future.anchor_holds(&[head], later));
}

/// A signed same-position sibling is not exact ancestry for a stub. The
/// guarded checkpoint path cannot promote that sibling's unrelated parents.
#[test]
fn a_signed_same_sequence_fork_cannot_fill_a_stub_checkpoint_past() {
    let cast = cast();
    let mut story = Story::new(&cast, 190, member_bits());
    let (channel, creation) = story.create_channel_with_icon(0, None);
    let renamed = story.rename_channel(0, channel, vec![creation]);
    let crown = RoomIconId::new("crown".to_string()).unwrap();
    let head = story.set_channel_icon(0, channel, Some(crown), vec![renamed]);
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let original = inputs
        .iter()
        .find(|input| input.operation.unsigned.operation_id == renamed)
        .unwrap();
    let mut rng = SplitMix64(190);
    let mut sibling = forked_copy(original, &mut rng);
    sibling.operation = Arc::new(
        cast[0]
            .key
            .sign_room_scoped_operation(sibling.operation.unsigned.clone())
            .unwrap(),
    );
    assert_ne!(sibling.operation.unsigned.operation_id, renamed);
    assert_eq!(
        sibling.operation.unsigned.id_body.author_seq,
        original.operation.unsigned.id_body.author_seq
    );
    let mut kept: Vec<_> = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != renamed)
        .collect();
    kept.push(sibling);
    for reverse in [false, true] {
        let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
        pruned.seed_stubs(BTreeMap::from([(renamed, full.stub(renamed).unwrap())]));
        let mut arrival = kept.clone();
        if reverse {
            arrival.reverse();
        }
        pruned.insert(arrival);
        assert_eq!(pruned.checkpoint_digest_at(story.space(), &[head]), None);
    }
}

/// A checkpoint's stub entries bind each pruned record's depth and original
/// body length, and a verified digest is no substitute for missing ORIGINAL
/// links.
#[test]
fn checkpoint_stub_commitments_are_bound_to_the_original_records() {
    let cast = cast();
    let mut story = Story::new(&cast, 188, member_bits());
    // Both eligible versions must be in the checkpoint's SPACE_SCOPE;
    // a Space invite head does not cover channel-authority updates.
    let name_control = |name: &str| {
        RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new(name.to_string()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap()
    };
    story.tick();
    let renamed = story.space_record(0, &name_control("First Space name"), vec![story.genesis]);
    story.tick();
    let renamed_again = story.space_record(0, &name_control("Second Space name"), vec![renamed]);
    let mut head = renamed_again;
    for index in 1..=u8::MAX {
        let mut target = [index; 32];
        target[0] = 0xa1;
        head = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let evaluator = evaluate(&story.inputs());
    let digest = evaluator
        .checkpoint_digest_at(story.space(), &[head])
        .unwrap();
    assert!(digest.stub_count > 0);
    let original = hub_core::room_scoped_control::RoomGovernanceCheckpointAction {
        version: WireVersion::new(),
        rules: hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION,
        previous: None,
        covered_chains: digest.covered_chains,
        covered_root: digest.covered_root,
        state_rows: digest.state_rows,
        state_root: digest.state_root,
        stub_count: digest.stub_count,
        stub_root: digest.stub_root,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::governance_checkpoint(&original).unwrap();
    let checkpoint = story.space_record(0, &control, vec![head]);
    let evaluator = assert_order_independent(&story, 188);
    assert_eq!(
        verdict(&evaluator, checkpoint),
        GovernanceVerdict::Effective
    );
    assert_eq!(evaluator.checkpoint_digest(checkpoint), Some(&digest));
    // A cached verified digest is no substitute for missing ORIGINAL links.
    // The stub binds depth/bytes, but does not bind those causal links.
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed(
        BTreeMap::new(),
        BTreeMap::from([(checkpoint, digest.clone())]),
    );
    pruned.seed_stubs(BTreeMap::from([(
        renamed,
        evaluator.stub(renamed).unwrap(),
    )]));
    pruned.insert(
        story
            .inputs()
            .into_iter()
            .filter(|input| input.operation.unsigned.operation_id != renamed)
            .collect(),
    );
    assert_eq!(
        verdict(&pruned, checkpoint),
        GovernanceVerdict::Pending(GovernanceWait::Missing(vec![renamed]))
    );
}

/// Stubs retain structural/cadence evidence, not a fabricated ORIGINAL
/// created_at/verdict history. Compare every committed current-state byte
/// and every kept verdict/loss, while requiring removed metadata absent.
fn assert_pruned_current_rows_and_kept_evidence(
    full: &GovernanceEvaluator,
    pruned: &GovernanceEvaluator,
    channels: &[Option<RoomChannelId>],
) {
    use hub_core::governance_checkpoint::{CheckpointList, checkpoint_set_root};
    let full_state = full.state();
    let pruned_state = pruned.state();
    for channel in std::iter::once(None).chain(channels.iter().copied()) {
        let expected = full_state.canonical_checkpoint_state_entries(channel);
        let actual = pruned_state.canonical_checkpoint_state_entries(channel);
        assert_eq!(
            actual, expected,
            "exact current-state entry bytes, channel={channel:?}"
        );
        assert_eq!(
            checkpoint_set_root(CheckpointList::State, actual.iter().map(Vec::as_slice)),
            checkpoint_set_root(CheckpointList::State, expected.iter().map(Vec::as_slice)),
            "exact current-state root, channel={channel:?}"
        );
    }
    let mut missing = 0;
    for (id, verdict) in full.verdicts() {
        if pruned.verdict(id).is_some() {
            assert_eq!(pruned.verdict(id), Some(verdict), "kept verdict {id:?}");
            assert_eq!(
                pruned.newest_losses(id),
                full.newest_losses(id),
                "kept losses {id:?}"
            );
            assert_eq!(
                pruned_state.created_at(id),
                full_state.created_at(id),
                "kept ORIGINAL time {id:?}"
            );
            assert_eq!(
                pruned_state.is_admitted(id),
                full_state.is_admitted(id),
                "kept standing {id:?}"
            );
            assert_eq!(
                pruned_state.ineffective_reason(id),
                full_state.ineffective_reason(id),
                "kept reason {id:?}"
            );
        } else {
            missing += 1;
            assert!(
                full_state.created_at(id).is_some(),
                "removed item really had an ORIGINAL time"
            );
            assert_eq!(
                pruned_state.created_at(id),
                None,
                "no fabricated stub timestamp"
            );
            assert!(
                !pruned_state.is_admitted(id),
                "no fabricated ORIGINAL history standing"
            );
            assert_eq!(
                pruned_state.ineffective_reason(id),
                None,
                "no fabricated ORIGINAL reason"
            );
        }
    }
    assert!(missing > 0, "fixture must really omit ORIGINAL bodies");
}

#[test]
fn bundle_membership_proof_rejects_a_signed_same_sequence_alternate_branch() {
    let cast = cast();
    let mut story = Story::new(&cast, 913, member_bits());
    let genesis = story.genesis;
    // Consume each invite once. Distinct genuine invites to the same
    // account allow effective alternate acceptance branches without
    // changing the invite-race winner rule.
    let invite = story.invite(0, MEMBER, vec![genesis]);
    let alternate_invite = story.invite(0, MEMBER, vec![invite]);
    let first = story.accept(2, invite, vec![invite]);
    let first_body = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == first)
        .unwrap()
        .unsigned
        .id_body
        .clone();
    story.tick();
    let requester = &cast[2];
    let request = requester
        .key
        .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: story.room(),
            invite_operation_id: alternate_invite,
            requester_account_id: requester.account,
            requester_device_id: requester.key.device_id(),
            requester_device_generation: requester.key.generation(),
            requester_manifest_id: requester.manifest,
            request_nonce: story.builder.nonce(),
            requested_at_ms: story.builder.clock(),
        })
        .unwrap();
    let action = RoomTargetInviteAcceptanceAction {
        version: WireVersion::new(),
        invite_operation_id: alternate_invite,
        target_account_id: MEMBER,
        request,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::target_invite_accepted(&action).unwrap();
    let draft = story.builder.space_draft(&control);
    let alternate = story.sign(
        2,
        draft,
        vec![alternate_invite],
        Some((first_body.author_seq, first_body.previous_operation_id)),
    );
    let (announcement, epoch) = space_line_epoch(&mut story, 0, vec![first]);
    let inputs = story.inputs();
    let evaluator = evaluate(&inputs);
    let state = evaluator.state();
    assert_eq!(
        evaluator.verdict(first),
        Some(&GovernanceVerdict::Effective)
    );
    assert_eq!(
        evaluator.verdict(alternate),
        Some(&GovernanceVerdict::Effective)
    );
    let alt = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == alternate)
        .unwrap();
    assert_eq!(alt.unsigned.id_body.author_seq, first_body.author_seq);
    assert_eq!(
        alt.unsigned.id_body.previous_operation_id,
        first_body.previous_operation_id
    );
    assert_ne!(alternate, first);
    assert_eq!(
        state
            .channel_key_epoch(state.space_line())
            .unwrap()
            .operation_id,
        announcement
    );
    assert_eq!(
        evaluator.bundle_membership_before(&state, epoch, MEMBER, first),
        Some(true)
    );
    assert_eq!(
        evaluator.bundle_membership_before(&state, epoch, MEMBER, alternate),
        Some(false),
        "same chain/sequence and a current membership row cannot replace the exact signed parent path"
    );
}

/// A dishonest author's rewrite of a record's named authority.
type NameRewrite = Box<dyn Fn(Vec<RoomOperationId>) -> Vec<RoomOperationId>>;

// P-ROLE-PERMISSIONS-2: these fixtures sign the actual drafted header and
// decode it back from the signed bytes; no out-of-band derived header is used.
struct SignedPermissionStory<'a> {
    story: Story<'a>,
    evaluator: GovernanceEvaluator,
    /// ADR 0061 review G1/G2: rewrites the named authority of the next
    /// record, as a dishonest author would.
    names: Option<NameRewrite>,
    /// Review H4: the anchor and parents of the next record, when a test
    /// writes it stale or concurrent on purpose.
    anchor: Option<RoomScopedAnchor>,
    parents: Option<Vec<RoomOperationId>>,
    /// The chain place of the next record, when a test forks the chain.
    place: Option<(u64, Option<RoomOperationId>)>,
}
impl<'a> SignedPermissionStory<'a> {
    fn new(cast: &'a [Author], seed: u64, mask: RoomPermissions) -> Self {
        let mut story = Story::new(cast, seed, mask);
        let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
        let old = story.builder.operations[0].clone();
        let record = hub_core::room_scoped_governance::decode_governance_record(&old).unwrap();
        let action = record.action.decode().unwrap();
        let body = &old.unsigned.id_body;
        let header = evaluator
            .draft_header(&crate::GovernanceDraft {
                scope: body.scope,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                author_device_generation: body.author_device_generation,
                author_seq: body.author_seq,
                action: &action,
            })
            .unwrap();
        let mut unsigned = old.unsigned;
        unsigned.id_body.operation_body = hub_core::bounded::BoundedBytes::new(
            encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
                header,
                action: record.action,
            })
            .unwrap(),
        )
        .unwrap();
        unsigned.operation_id = derive_room_scoped_operation_id(&unsigned.id_body).unwrap();
        let genesis = cast[0].key.sign_room_scoped_operation(unsigned).unwrap();
        hub_crypto::verify_room_scoped_operation_signature(
            cast[0].key.signing_key().public_key(),
            &genesis,
        )
        .unwrap();
        story.genesis = genesis.unsigned.operation_id;
        story.builder.operations = vec![genesis.clone()];
        story.builder.chains.clear();
        story.builder.chains.insert(
            (
                derive_room_scope_id(&genesis.unsigned.id_body.scope).unwrap(),
                0,
            ),
            (1, story.genesis),
        );
        story.builder.state = reduce_scoped_space(story.room(), story.history()).unwrap();
        evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(genesis)).unwrap(),
        ]);
        assert_eq!(
            evaluator.verdict(story.genesis),
            Some(&GovernanceVerdict::Effective)
        );
        Self {
            story,
            evaluator,
            names: None,
            anchor: None,
            parents: None,
            place: None,
        }
    }
    fn control(
        &mut self,
        author: usize,
        channel: Option<RoomChannelId>,
        control: RoomScopedControlAction,
    ) -> RoomOperationId {
        self.story.tick();
        // A channel record is anchored under the Space's current heads, as
        // an honest client anchors them (ADR 0061 reads a category's
        // overrides through the anchor).
        let creation = matches!(
            control.decode().unwrap(),
            hub_core::room_scoped_control::DecodedRoomScopedControlAction::ChannelCreated(_)
        );
        let control = if channel.is_some() && !creation {
            let anchor = self
                .anchor
                .take()
                .unwrap_or_else(|| self.space_heads_anchor());
            control.anchored(anchor)
        } else {
            control
        };
        let mut draft = channel.map_or_else(
            || self.story.builder.space_draft(&control),
            |channel| self.story.builder.channel_draft(channel, &control),
        );
        let action = control.decode().unwrap();
        // A channel's creation is Space authority's record, as
        // `Story::create_channel` signs it; the channel's grants come after.
        if matches!(
            action,
            hub_core::room_scoped_control::DecodedRoomScopedControlAction::ChannelCreated(_)
        ) {
            draft.authority = super::space_authority(self.story.room());
        }
        let author_key = &self.story.builder.cast[author];
        let public_key = author_key.key.signing_key().public_key();
        let place = self.place.take();
        let seq = place.map_or_else(|| self.story.next(author, &draft.scope).0, |(seq, _)| seq);
        let header = self
            .evaluator
            .draft_header(&crate::GovernanceDraft {
                scope: draft.scope,
                author_account_id: author_key.account,
                author_device_id: author_key.key.device_id(),
                author_device_generation: author_key.key.generation(),
                author_seq: seq,
                action: &action,
            })
            .unwrap();
        let mut header = header;
        if let Some(names) = self.names.take() {
            header.authority =
                BoundedVec::new(names(header.authority.as_slice().to_vec())).unwrap();
        }
        draft.payload =
            encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
                header,
                action: control,
            })
            .unwrap();
        let mut heads = BTreeMap::new();
        for operation in self
            .story
            .history()
            .iter()
            .filter(|operation| operation.unsigned.id_body.scope == draft.scope)
        {
            let body = &operation.unsigned.id_body;
            heads.insert(
                (body.author_device_id, body.author_device_generation),
                operation.unsigned.operation_id,
            );
        }
        let parents = self
            .parents
            .take()
            .unwrap_or_else(|| heads.values().copied().take(8).collect());
        let id = self.story.sign(author, draft, parents, place);
        let operation = self.story.history().last().unwrap().clone();
        hub_crypto::verify_room_scoped_operation_signature(public_key, &operation).unwrap();
        self.evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
        ]);
        id
    }
    fn join(&mut self, author: usize) -> RoomOperationId {
        let account = self.story.builder.cast[author].account;
        let invite = self.control(
            0,
            None,
            RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: account,
                invite_nonce: self.story.builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(self.story.builder.clock())
                    .unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
        let key = &self.story.builder.cast[author];
        let request = key
            .key
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: self.story.room(),
                invite_operation_id: invite,
                requester_account_id: key.account,
                requester_device_id: key.key.device_id(),
                requester_device_generation: key.key.generation(),
                requester_manifest_id: key.manifest,
                request_nonce: self.story.builder.nonce(),
                requested_at_ms: self.story.builder.clock(),
            })
            .unwrap();
        self.control(
            author,
            None,
            RoomScopedControlAction::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
                version: WireVersion::new(),
                invite_operation_id: invite,
                target_account_id: account,
                request,
                ext: Default::default(),
            })
            .unwrap(),
        )
    }
    fn channel(&mut self) -> RoomChannelId {
        let channel = RoomChannelIdBody {
            version: WireVersion::new(),
            room_id: self.story.room(),
            nonce: self.story.builder.nonce(),
        };
        let id = derive_room_channel_id(&channel).unwrap();
        self.control(
            0,
            Some(id),
            RoomScopedControlAction::channel_created(&RoomChannelCreatedAction {
                version: WireVersion::new(),
                kind: RoomChannelCreatedKind::GENESIS,
                channel_type: RoomChannelType::TEXT,
                channel,
                name: RoomChannelName::new("permissions".into()).unwrap(),
                icon: None,
                ext: Default::default(),
            })
            .unwrap(),
        );
        self.control(
            0,
            Some(id),
            RoomScopedControlAction::channel_access_granted(&RoomChannelAccessGrantedAction {
                version: WireVersion::new(),
                grantee: RoomChannelAccessGrantee::Everyone,
                mode: RoomChannelAccessMode::READ_WRITE,
                history: RoomHistoryEntitlement::ALL_RETAINED,
                ext: Default::default(),
            })
            .unwrap(),
        );
        id
    }
    fn everyone(&mut self, mask: RoomPermissions) -> RoomOperationId {
        let control = RoomScopedControlAction::space_everyone_permissions_set(
            &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
                version: WireVersion::new(),
                permissions: mask,
                ext: Default::default(),
            },
        )
        .unwrap();
        self.control(0, None, control)
    }
    fn override_(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        allow: RoomPermissions,
        deny: RoomPermissions,
    ) -> RoomOperationId {
        let control = RoomScopedControlAction::channel_permission_override_set(
            &hub_core::room_permission_controls::RoomChannelPermissionOverrideSetAction {
                version: WireVersion::new(),
                target,
                allow,
                deny,
                ext: Default::default(),
            },
        )
        .unwrap();
        self.control(author, Some(channel), control)
    }
    fn parity(&mut self, channels: &[RoomChannelId]) {
        let folded = fold(&self.story);
        let inputs: Vec<_> = self
            .story
            .history()
            .iter()
            .cloned()
            .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
            .collect();
        let expected = outcome(&self.evaluator);
        let mut reversed = inputs.clone();
        reversed.reverse();
        assert!(
            outcome_differences(
                &Records::of(self.story.history()),
                &expected,
                &outcome(&evaluate(&reversed))
            )
            .is_empty()
        );
        for operation in self.story.history() {
            let id = operation.unsigned.operation_id;
            assert_eq!(
                fold_class(&folded, id),
                model_class(self.evaluator.verdict(id)),
                "signed record {id:?}"
            );
        }
        let state = self.evaluator.current_state();
        assert_eq!(state.first_difference(&self.evaluator.state()), None);
        for account in [OWNER, MEMBER, THIRD] {
            assert_eq!(state.permission_of(account), folded.permission_of(account));
            for channel in channels {
                assert_eq!(
                    state.channel_permissions(account, *channel),
                    folded.channel_permissions(account, *channel)
                );
                assert_eq!(
                    crate::scoped_space::content_fingerprint(&*state, *channel, account),
                    crate::scoped_space::content_fingerprint(&folded, *channel, account)
                );
            }
        }
    }
}

#[test]
fn signed_permission_layers_keep_access_separate_and_named_editors_cannot_grant_missing_bits() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits()
        .union(RoomPermissions::ADD_REACTIONS)
        .union(RoomPermissions::ATTACH_FILES)
        .union(RoomPermissions::STREAM);
    let mut history = SignedPermissionStory::new(&cast, 711, mask);
    history.join(2);
    history.join(4);
    let channel = history.channel();
    let unaffected = history.channel();
    let before = crate::scoped_space::content_fingerprint(
        &*history.evaluator.current_state(),
        unaffected,
        MEMBER,
    );
    let deny = history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES.union(RoomPermissions::ADD_REACTIONS),
    );
    assert_eq!(
        history.evaluator.verdict(deny),
        Some(&GovernanceVerdict::Effective)
    );
    let state = history.evaluator.current_state();
    assert!(
        !state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    assert!(state.channel_access(MEMBER, channel).is_some());
    assert!(
        state
            .channel_permissions(OWNER, channel)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    assert_eq!(
        crate::scoped_space::content_fingerprint(&*state, unaffected, MEMBER),
        before
    );
    let refused = history.override_(
        2,
        channel,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    assert_eq!(
        history.evaluator.verdict(refused),
        Some(&GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::RolePermissionDenied
        )))
    );
    history.parity(&[channel, unaffected]);
    let reduced = history.everyone(mask.difference(RoomPermissions::ATTACH_FILES));
    assert_eq!(
        history.evaluator.verdict(reduced),
        Some(&GovernanceVerdict::Effective)
    );
    assert!(
        !history
            .evaluator
            .current_state()
            .permission_of(MEMBER)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    history.parity(&[channel, unaffected]);
}

#[test]
fn signed_role_allow_beats_everyone_deny_and_admin_bypasses_both_then_deleted_role_matches_nobody()
{
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits()
        .union(RoomPermissions::ATTACH_FILES)
        .union(RoomPermissions::ADD_REACTIONS);
    let mut history = SignedPermissionStory::new(&cast, 713, mask);
    let member = history.join(2);
    let third = history.join(4);
    let channel = history.channel();
    let role = history.control(
        0,
        None,
        RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
            version: WireVersion::new(),
            name: RoomChannelName::new("permission editors".into()).unwrap(),
            permissions: RoomPermissions::MANAGE_ROLES,
            color: None,
            badge: None,
            hoist: false,
            ext: Default::default(),
        })
        .unwrap(),
    );
    history.control(
        0,
        None,
        RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
            version: WireVersion::new(),
            role_id: role,
            subject_account_id: MEMBER,
            subject_membership_operation_id: member,
            ext: Default::default(),
        })
        .unwrap(),
    );
    history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES,
    );
    history.override_(
        0,
        channel,
        Target::Role { role_id: role },
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    assert!(
        history
            .evaluator
            .current_state()
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    history.parity(&[channel]);
    history.override_(
        0,
        channel,
        Target::Role { role_id: role },
        RoomPermissions::NONE,
        RoomPermissions::ADD_REACTIONS,
    );
    let state = history.evaluator.current_state();
    assert!(
        !state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ADD_REACTIONS)
    );
    let appointment = history.control(
        0,
        None,
        RoomScopedControlAction::admin_appointed(&RoomAdminAppointedAction {
            version: WireVersion::new(),
            subject_account_id: THIRD,
            subject_membership_operation_id: third,
            ext: Default::default(),
        })
        .unwrap(),
    );
    assert_eq!(
        history.evaluator.verdict(appointment),
        Some(&GovernanceVerdict::Effective)
    );
    assert!(
        history
            .evaluator
            .current_state()
            .channel_permissions(THIRD, channel)
            .unwrap()
            .contains(RoomPermissions::ALL_ASSIGNABLE)
    );
    history.parity(&[channel]);
    history.control(
        0,
        None,
        RoomScopedControlAction::role_deleted(&RoomRoleDeletedAction {
            version: WireVersion::new(),
            role_id: role,
            ext: Default::default(),
        })
        .unwrap(),
    );
    let state = history.evaluator.current_state();
    assert!(
        !state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    assert!(
        state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ADD_REACTIONS)
    );
    history.parity(&[channel]);
}

#[test]
fn signed_concurrent_overrides_intersect_allow_and_union_deny_in_every_arrival_order() {
    use hub_core::room_permission_controls::{
        RoomChannelPermissionOverrideSetAction, RoomPermissionOverrideTarget as Target,
    };
    let cast = cast();
    let mask = plain_member_bits()
        .union(RoomPermissions::ATTACH_FILES)
        .union(RoomPermissions::ADD_REACTIONS);
    let mut history = SignedPermissionStory::new(&cast, 714, mask);
    history.join(2);
    let channel = history.channel();
    let mut drafts = Vec::new();
    for (author, allow, deny) in [
        (
            0,
            RoomPermissions::ATTACH_FILES.union(RoomPermissions::ADD_REACTIONS),
            RoomPermissions::NONE,
        ),
        (
            1,
            RoomPermissions::ATTACH_FILES,
            RoomPermissions::ADD_REACTIONS,
        ),
    ] {
        let control = RoomScopedControlAction::channel_permission_override_set(
            &RoomChannelPermissionOverrideSetAction {
                version: WireVersion::new(),
                target: Target::Everyone,
                allow,
                deny,
                ext: Default::default(),
            },
        )
        .unwrap();
        let control = control.anchored(history.space_heads_anchor());
        let mut draft = history.story.builder.channel_draft(channel, &control);
        let (seq, _) = history.story.next(author, &draft.scope);
        let action = control.decode().unwrap();
        let signer = &cast[author];
        let header = history
            .evaluator
            .draft_header(&crate::GovernanceDraft {
                scope: draft.scope,
                author_account_id: signer.account,
                author_device_id: signer.key.device_id(),
                author_device_generation: signer.key.generation(),
                author_seq: seq,
                action: &action,
            })
            .unwrap();
        draft.payload =
            encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
                header,
                action: control,
            })
            .unwrap();
        let parents = history
            .story
            .history()
            .iter()
            .filter(|operation| operation.unsigned.id_body.scope == draft.scope)
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        drafts.push((author, draft, parents));
    }
    let mut ids = Vec::new();
    for (author, draft, parents) in drafts {
        history.story.tick();
        let id = history.story.sign(author, draft, parents, None);
        let operation = history.story.history().last().unwrap().clone();
        hub_crypto::verify_room_scoped_operation_signature(
            cast[author].key.signing_key().public_key(),
            &operation,
        )
        .unwrap();
        history.evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
        ]);
        ids.push(id);
    }
    assert!(
        ids.iter()
            .all(|id| history.evaluator.verdict(*id) == Some(&GovernanceVerdict::Effective)),
        "{:?}",
        ids.iter()
            .map(|id| history.evaluator.verdict(*id))
            .collect::<Vec<_>>()
    );
    let state = history.evaluator.current_state();
    let merged = state
        .channel_permission_override(channel, Target::Everyone)
        .unwrap();
    assert_eq!(merged.allow, RoomPermissions::ATTACH_FILES);
    assert_eq!(merged.deny, RoomPermissions::ADD_REACTIONS);
    assert!(
        state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ATTACH_FILES)
    );
    assert!(
        !state
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(RoomPermissions::ADD_REACTIONS)
    );
    history.parity(&[channel]);
    let inputs: Vec<_> = history
        .story
        .history()
        .iter()
        .cloned()
        .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
        .collect();
    let expected = outcome(&history.evaluator);
    let records = Records::of(history.story.history());
    for seed in 1..=8 {
        assert!(
            outcome_differences(
                &records,
                &expected,
                &outcome(&evaluate_shuffled(&inputs, &mut SplitMix64(seed)))
            )
            .is_empty()
        );
    }
}

/// `author`'s purge of `subject`'s messages, all of them (P-MODERATION-SCALE).
fn purge_record(
    story: &mut Story<'_>,
    author: usize,
    subject: AccountId,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let action = RoomMemberPurgedAction {
        version: WireVersion::new(),
        subject_account_id: subject,
        since_ms: 0,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::member_purged(&action).unwrap();
    story.space_record(author, &control, parents)
}

/// P-MODERATION-SCALE section 2: a purge follows the role order a ban does
/// -- one of the owner has no effect, and one of an Admin by anyone but the
/// owner neither -- and the fold agrees on every verdict.
#[test]
fn purge_of_the_owner_or_of_an_admin_by_an_admin_has_no_effect() {
    let cast = cast();
    let bits = member_bits().union(RoomPermissions::DELETE_OTHERS_MESSAGES);
    let mut story = Story::new(&cast, 451, bits);
    let (member, third) = join_both(&mut story);
    let appointment = story.appoint(0, MEMBER, member, vec![member, third]);
    let of_owner = purge_record(&mut story, 4, OWNER, vec![appointment]);
    let of_admin = purge_record(&mut story, 4, MEMBER, vec![of_owner]);
    let by_owner = purge_record(&mut story, 0, MEMBER, vec![of_admin]);
    let by_admin = purge_record(&mut story, 2, THIRD, vec![by_owner]);
    let evaluator = assert_order_independent(&story, 451);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        of_owner,
        no_effect(ScopedRejectReason::OwnerCannotBePurged),
    );
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        of_admin,
        no_effect(ScopedRejectReason::PrivilegedSubject),
    );
    assert_verdict_matches_fold(&evaluator, &state, by_owner, GovernanceVerdict::Effective);
    assert_verdict_matches_fold(&evaluator, &state, by_admin, GovernanceVerdict::Effective);
    let governance = evaluator.state();
    let moderation = governance.moderation();
    assert!(moderation.purges_of(OWNER).is_empty());
    let purges: Vec<RoomOperationId> = moderation
        .purges_of(MEMBER)
        .iter()
        .map(|purge| purge.operation_id)
        .collect();
    assert_eq!(purges, [by_owner]);
    assert_eq!(moderation.purges_of(THIRD).len(), 1);
}

/// P-MODERATION-SCALE sections 2, 3, 5 and 6: a purge needs
/// `delete_others_messages`, the new-member wait `manage_space`, slow mode
/// `manage_channels` and a prune both `manage_channels` and
/// `delete_others_messages` in its channel. The effective settings are what
/// the state reads, and the fold agrees on every verdict.
#[test]
fn moderation_records_need_their_permissions() {
    let cast = cast();
    let mut story = Story::new(&cast, 452, member_bits());
    let (member, third) = join_both(&mut story);
    // Each refused record ends its own chain: a record resting on a refused
    // one would wait for it instead.
    let denied_purge = purge_record(&mut story, 2, THIRD, vec![member, third]);
    story.tick();
    let wait = RoomScopedControlAction::new_member_wait_set(&RoomNewMemberWaitSetAction {
        version: WireVersion::new(),
        minutes: 10,
        ext: Default::default(),
    })
    .unwrap();
    let denied_wait = story.space_record(4, &wait, vec![member, third]);
    story.tick();
    let owner_wait = story.space_record(0, &wait, vec![member, third]);
    let (channel, creation) = story.create_channel(0);
    story.tick();
    let slow = RoomScopedControlAction::channel_slow_mode_set(&RoomChannelSlowModeSetAction {
        version: WireVersion::new(),
        seconds: 30,
        ext: Default::default(),
    })
    .unwrap();
    let owner_slow = story.channel_record(0, channel, &slow, vec![creation]);
    story.tick();
    let prune = RoomScopedControlAction::content_pruned(&RoomContentPrunedAction {
        version: WireVersion::new(),
        before_ms: 5,
        kept: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let owner_prune = story.channel_record(0, channel, &prune, vec![owner_slow]);
    story.tick();
    let denied_prune = story.channel_record(3, channel, &prune, vec![owner_prune]);
    let evaluator = assert_order_independent(&story, 452);
    let state = fold(&story);
    let rejected = |reason| GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason));
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        denied_purge,
        rejected(ScopedRejectReason::PurgePermissionDenied),
    );
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        denied_wait,
        rejected(ScopedRejectReason::NewMemberWaitPermissionDenied),
    );
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        denied_prune,
        rejected(ScopedRejectReason::PrunePermissionDenied),
    );
    for effective in [owner_wait, owner_slow, owner_prune] {
        assert_verdict_matches_fold(&evaluator, &state, effective, GovernanceVerdict::Effective);
    }
    let governance = evaluator.state();
    let moderation = governance.moderation();
    assert_eq!(moderation.new_member_wait_minutes(), 10);
    assert_eq!(moderation.slow_mode_seconds(channel), 30);
    assert_eq!(moderation.prune_floor(channel), Some(5));
    assert!(moderation.purges_of(THIRD).is_empty());
}

/// Never-brick SP-1 (owner decision 2026-11-29): one author device's channel creations past
/// `ROOM_CHANNEL_CREATION_BURST` within `ROOM_CHANNEL_CREATION_WINDOW_MS` of signed time have
/// no effect, so a `MANAGE_CHANNELS` holder cannot flood every member's per-channel key cost;
/// every earlier creation keeps its effect, whatever its operation id. The fold agrees on every
/// verdict.
#[test]
fn channel_creations_past_the_rate_have_no_effect_and_take_no_earlier_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 454, member_bits());
    let (member, third) = join_both(&mut story);
    let created: Vec<RoomOperationId> = (0..=hub_core::limits::ROOM_CHANNEL_CREATION_BURST)
        .map(|_| story.create_channel(0).1)
        .collect();
    let evaluator = evaluate(&story.inputs());
    let state = fold(&story);
    let (kept, over) = created.split_at(hub_core::limits::ROOM_CHANNEL_CREATION_BURST);
    for creation in kept {
        assert_verdict_matches_fold(&evaluator, &state, *creation, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        over[0],
        no_effect(ScopedRejectReason::ChannelCreationRate),
    );
    // Another device of the same account has a rate of its own.
    let (_, other) = story.create_channel(1);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(verdict(&evaluator, other), GovernanceVerdict::Effective);
    let _ = (member, third);
}

/// Never-brick SP-1, backdating: a channel creation dated before a record it
/// names -- here its author's own membership, which its authority names --
/// beyond the future-dated slack is refused, so a creation cannot be dated out
/// of the creation rate's window. One dated after it stands, in both arrival
/// orders.
#[test]
fn a_channel_creation_dated_before_what_it_names_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 457, member_bits());
    story.builder.step += 2 * 600_000;
    let (member, third) = join_both(&mut story);
    let joined_step = story.builder.step;
    story.builder.step -= 2 * 400_000;
    let (_, backdated) = story.create_channel(2);
    story.builder.step = joined_step;
    let (_, honest) = story.create_channel(3);
    // The fold oracle reads no header, so the named records are the
    // evaluator's alone (as for review G1's backdated rotation).
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    reversed.reverse();
    for order in [inputs, reversed] {
        let evaluator = evaluate(&order);
        assert_eq!(
            verdict(&evaluator, backdated),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::ClockBeforeParent,
            ))
        );
        assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
    }
    let _ = (member, third);
}

/// Hostile audit of land/c2 (channel-creation backdating): a creation dated,
/// beyond the slack, before the newest record of its author device's own Space
/// chain that its anchor holds is refused -- even where that record is no
/// anchor head because the chain stepped its clock back after it (H4) -- so a
/// device cannot date a burst back out of the creation rate's window while
/// standing on its current Space view. One dated after that record stands.
#[test]
fn a_channel_creation_dated_before_its_devices_own_anchored_record_is_refused() {
    let wait = |minutes| {
        RoomScopedControlAction::new_member_wait_set(&RoomNewMemberWaitSetAction {
            version: WireVersion::new(),
            minutes,
            ext: Default::default(),
        })
        .unwrap()
    };
    let cast = cast();
    let mut story = Story::new(&cast, 458, member_bits());
    let (member, third) = join_both(&mut story);
    let year = 2 * 365 * 24 * 3_600_000_usize;
    story.builder.step += year;
    let late = story.space_record(0, &wait(10), vec![member, third]);
    // The owner's chain steps its clock back a year: its next record, after
    // `late` on the chain, is dated before it.
    story.builder.step -= year;
    let stepped = story.space_record(0, &wait(20), Vec::new());
    let backdated = anchored_creation(&mut story, 0, vec![stepped]);
    story.builder.step += year + 20;
    let honest = anchored_creation(&mut story, 0, vec![stepped]);
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    reversed.reverse();
    for order in [inputs, reversed] {
        let mut evaluator = GovernanceEvaluator::new(story.room(), story.builder.clock() + 1);
        let report = evaluator.insert(order);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        assert_eq!(verdict(&evaluator, late), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(&evaluator, backdated),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::ClockBeforeParent,
            ))
        );
        assert_eq!(verdict(&evaluator, honest), GovernanceVerdict::Effective);
    }
}

/// A text channel `author` creates under an anchor naming the Space heads `heads`, and the
/// creation's id.
fn anchored_creation(
    story: &mut Story<'_>,
    author: usize,
    heads: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let channel = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: story.builder.room,
        nonce: story.builder.nonce(),
    };
    let channel_id = derive_room_channel_id(&channel).unwrap();
    let action = RoomChannelCreatedAction {
        version: WireVersion::new(),
        kind: RoomChannelCreatedKind::GENESIS,
        channel_type: RoomChannelType::TEXT,
        channel,
        name: RoomChannelName::new("backdated".to_string()).unwrap(),
        icon: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::channel_created(&action)
        .unwrap()
        .anchored(space_anchor(heads));
    let draft = Draft {
        scope: super::channel_scope(story.builder.room, channel_id),
        authority: super::space_authority(story.builder.room),
        kind: RoomOperationKind::GOVERNANCE,
        payload: governance_payload(&control),
        parents: Vec::new(),
        name_heads: false,
    };
    story.sign(author, draft, Vec::new(), None)
}

/// B1.3: the record by which `author`'s device leaves its full creation bucket: a
/// `CREATION_BUCKET_OPENED` of its own Space chain.
fn open_creation_bucket(story: &mut Story<'_>, author: usize) -> RoomOperationId {
    open_creation_bucket_over(story, author, Vec::new())
}

/// [`open_creation_bucket`] naming `parents` as its causal parents (GOV-05: what it saw).
fn open_creation_bucket_over(
    story: &mut Story<'_>,
    author: usize,
    parents: Vec<RoomOperationId>,
) -> RoomOperationId {
    story.tick();
    let control = RoomScopedControlAction::creation_bucket_opened(
        &hub_core::room_scoped_control::RoomCreationBucketOpenedAction {
            version: WireVersion::new(),
            ext: Default::default(),
        },
    )
    .unwrap();
    story.space_record(author, &control, parents)
}

/// Each verdict of `records` after inserting `inputs` in their order and reversed, asserting
/// both orders agree.
fn verdicts_in_both_orders(
    story: &Story<'_>,
    records: &[RoomOperationId],
) -> Vec<GovernanceVerdict> {
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    reversed.reverse();
    let now = story.builder.clock() + 1;
    let mut seen = Vec::new();
    for order in [inputs, reversed] {
        let mut evaluator = GovernanceEvaluator::new(story.room(), now);
        let report = evaluator.insert(order);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        seen.push(
            records
                .iter()
                .map(|record| verdict(&evaluator, *record))
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(seen[0], seen[1], "the arrival order changed a verdict");
    seen.swap_remove(0)
}

/// Hostile audit review of land/c2 (B1.3): a member's device spreading creations far apart
/// over an old anchor -- each outside the signed-time rate's window -- gets no more than one
/// burst with effect: creations count in a bucket of the device and the highest record of its
/// own Space chain the anchor holds, whatever the day. Both arrival orders agree.
#[test]
fn a_backdated_spread_over_an_old_anchor_gets_no_more_than_a_burst() {
    let cast = cast();
    let mut story = Story::new(&cast, 459, member_bits());
    let (_, third) = join_both(&mut story);
    let window = usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let mut created = Vec::new();
    for _ in 0..burst + 40 {
        story.builder.step += 2 * (window + 1);
        created.push(anchored_creation(&mut story, 2, vec![third]));
    }
    let verdicts = verdicts_in_both_orders(&story, &created);
    assert_eq!(
        verdicts
            .iter()
            .filter(|verdict| **verdict == GovernanceVerdict::Effective)
            .count(),
        burst
    );
    assert!(
        verdicts[burst..]
            .iter()
            .all(|verdict| *verdict == no_effect(ScopedRejectReason::ChannelCreationRate))
    );
}

/// Hostile audit review of land/c2 (B1.3): the Space's founder is never bucketed: its device
/// creating far more than a burst over one old anchor, outside the signed-time window, keeps
/// every creation, in both arrival orders. An Admin is bucketed like any member.
#[test]
fn the_space_founder_is_never_bucketed() {
    let cast = cast();
    let mut story = Story::new(&cast, 461, member_bits());
    let (_, third) = join_both(&mut story);
    let window = usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let mut created = Vec::new();
    for _ in 0..burst + 40 {
        story.builder.step += 2 * (window + 1);
        created.push(anchored_creation(&mut story, 0, vec![third]));
    }
    assert!(
        verdicts_in_both_orders(&story, &created)
            .iter()
            .all(|verdict| *verdict == GovernanceVerdict::Effective)
    );
}

/// Hostile audit review of land/c2 (B1.3, review MAJOR 4): a holder that pruned a device's
/// own bucket records to stubs keys that device's creations in the buckets a full holder
/// does: a burst each under two bucket records, whichever holds what. GOV-05: each bucket
/// record follows a record of another account (the owner's invite) its previous record had
/// not seen, and a third with nothing new opens no bucket, on either holder.
#[test]
fn a_stub_holder_keys_creation_buckets_as_a_full_holder_does() {
    let cast = cast();
    let mut story = Story::new(&cast, 463, member_bits());
    join_both(&mut story);
    let spacing =
        2 * usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS / 100).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let mut created = Vec::new();
    let mut opened = Vec::new();
    let mut seen = Vec::new();
    for round in 0..3_u8 {
        if round < 2 {
            seen = vec![story.invite(0, AccountId::from_bytes([0xc5 + round; 32]), seen)];
        }
        let bucket = open_creation_bucket_over(&mut story, 2, seen.clone());
        opened.push(bucket);
        for _ in 0..burst + 5 {
            story.builder.step += spacing;
            created.push(anchored_creation(&mut story, 2, vec![bucket]));
        }
    }
    let inputs = story.inputs();
    let now = story.builder.clock() + 1;
    let mut full = GovernanceEvaluator::new(story.room(), now);
    let report = full.insert(inputs.clone());
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let stubs: BTreeMap<RoomOperationId, crate::GovernanceStub> = opened
        .iter()
        .map(|id| (*id, full.stub(*id).expect("a present bucket record")))
        .collect();
    let kept: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), now);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let of = |evaluator: &GovernanceEvaluator| -> Vec<GovernanceVerdict> {
        created
            .iter()
            .map(|creation| verdict(evaluator, *creation))
            .collect()
    };
    let (full_verdicts, pruned_verdicts) = (of(&full), of(&pruned));
    assert_eq!(full_verdicts, pruned_verdicts);
    assert_eq!(
        full_verdicts
            .iter()
            .filter(|verdict| **verdict == GovernanceVerdict::Effective)
            .count(),
        2 * burst,
        "each witnessed bucket record opens its own bucket of a burst, the third none"
    );
}

/// GOV-05: a device's standing says whether a bucket record signed now would open a bucket:
/// not while nobody else signed anything its newest own record had not seen, yes after another
/// account's record.
#[test]
fn the_creation_standing_knows_whether_a_bucket_would_open() {
    let cast = cast();
    let mut story = Story::new(&cast, 465, member_bits());
    let (member, third) = join_both(&mut story);
    let joined = story
        .inputs()
        .into_iter()
        .find(|input| input.operation.unsigned.operation_id == member)
        .unwrap();
    let chain = chain_ref_of(&joined.operation);
    let body = &joined.operation.unsigned.id_body;
    let author = (
        body.author_account_id,
        body.author_device_id,
        body.author_device_generation,
    );
    let at = story.builder.clock() + 1;
    let _ = third;
    let bucket = open_creation_bucket_over(&mut story, 2, vec![third]);
    let quiet = evaluate(&story.inputs());
    assert!(!quiet.own_creation_standing(&chain, author, at).bucket_opens);
    story.invite(0, AccountId::from_bytes([0xc9; 32]), vec![bucket]);
    let after = evaluate(&story.inputs());
    assert!(after.own_creation_standing(&chain, author, at).bucket_opens);
}

/// Review M1 (land/c2): the judgments ten override changes of a role the onboarding offers
/// cost with `members` members who gave themselves the role.
fn self_role_override_judgments(members: usize) -> u64 {
    use hub_core::room_onboarding::{RoomOnboardingAcceptedAction, RoomOnboardingSetAction};
    let mut authors = cast();
    let first = authors.len();
    for index in 0..u64::try_from(members).unwrap() {
        let mut account = [0_u8; 32];
        account[0] = 0xb3;
        account[1..9].copy_from_slice(&(index + 1).to_be_bytes());
        authors.push(Author {
            key: DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(account),
        });
    }
    let mut story = Story::new(&authors, 460, member_bits());
    let role = story.define_role(0, RoomPermissions::NONE, Vec::new());
    let set = RoomScopedControlAction::onboarding_set(&RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: 1,
        applies_from_ms: 0,
        welcome: BoundedString::new("Welcome".to_owned()).unwrap(),
        rules: BoundedVec::new(Vec::new()).unwrap(),
        questions: BoundedVec::new(Vec::new()).unwrap(),
        self_roles: BoundedVec::new(vec![role]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let onboarding = story.space_record(0, &set, Vec::new());
    let (channel, creation) = story.create_channel(0);
    for (author, cast_member) in authors.iter().enumerate().skip(first) {
        let account = cast_member.account;
        let invite = story.invite(0, account, Vec::new());
        let joined = story.accept(author, invite, vec![invite, onboarding]);
        story.tick();
        let accept = RoomScopedControlAction::onboarding_accepted(&RoomOnboardingAcceptedAction {
            version: WireVersion::new(),
            membership_operation_id: joined,
            accepted_version: 1,
            ext: Default::default(),
        })
        .unwrap();
        let accepted = story.space_record(author, &accept, Vec::new());
        story.assign(author, role, account, joined, vec![accepted]);
    }
    let mut last = creation;
    for step in 0..10 {
        story.tick();
        let allow = if step % 2 == 0 {
            RoomPermissions::ADD_REACTIONS
        } else {
            RoomPermissions::NONE
        };
        let control = RoomScopedControlAction::channel_permission_override_set(
            &hub_core::room_permission_controls::RoomChannelPermissionOverrideSetAction {
                version: WireVersion::new(),
                target: hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
                    role_id: role,
                },
                allow,
                deny: RoomPermissions::NONE,
                ext: Default::default(),
            },
        )
        .unwrap();
        last = story.channel_record(0, channel, &control, vec![last]);
    }
    // One derivation of the whole history: the churn is its last ten records.
    let mut inputs = story.inputs();
    let churn = inputs.split_off(inputs.len() - 10);
    let mut evaluator = GovernanceEvaluator::new(story.room(), NOW_MS);
    let report = evaluator.insert(inputs);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    assert_eq!(evaluator.current_state().role_member_count(role), members);
    let before = evaluator.judgments();
    let report = evaluator.insert(churn);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let spent = evaluator.judgments() - before;
    assert_eq!(evaluator.current_state().role_member_count(role), members);
    spent
}

/// Hostile audit review of land/c2 (M1): an override change of a role the onboarding offers
/// costs judgments independent of how many members gave themselves the role: ten override
/// changes cost the same bounded handful with 200 self-assigned members as with 50, where a
/// check per assignment re-judged every holder on each change. (The test builder's history
/// derivation grows faster than linearly, so 5,000 members take most of an hour in a debug run.)
#[test]
fn override_churn_on_a_self_role_costs_no_judgment_per_holder() {
    let small = self_role_override_judgments(50);
    let large = self_role_override_judgments(200);
    assert!(
        large < 500,
        "ten override changes cost {large} judgments at 200 holders"
    );
    assert!(
        large <= small + small / 4 + 10,
        "judgments grew with the holders: {small} at 50, {large} at 200"
    );
}

/// Review MAJOR 2 (land/c2, M1): an override that widens a role past taking part and an
/// onboarding offering that role, signed concurrently, give one answer in either arrival
/// order: the override reads only onboarding versions in its causal past (none here), so it
/// keeps its effect; the onboarding reads every override that had not seen it, this one
/// included, so it has none.
#[test]
fn a_concurrent_wide_override_and_onboarding_judge_alike_in_both_orders() {
    use hub_core::room_onboarding::RoomOnboardingSetAction;
    let cast = cast();
    let mut story = Story::new(&cast, 462, member_bits());
    let role = story.define_role(0, RoomPermissions::NONE, Vec::new());
    let (channel, creation) = story.create_channel(0);
    story.tick();
    let wide = RoomScopedControlAction::channel_permission_override_set(
        &hub_core::room_permission_controls::RoomChannelPermissionOverrideSetAction {
            version: WireVersion::new(),
            target: hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
                role_id: role,
            },
            allow: RoomPermissions::PIN_MESSAGES,
            deny: RoomPermissions::NONE,
            ext: Default::default(),
        },
    )
    .unwrap();
    assert!(
        !hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS
            .contains(RoomPermissions::PIN_MESSAGES)
    );
    let override_id = story.channel_record(0, channel, &wide, vec![creation]);
    story.tick();
    let set = RoomScopedControlAction::onboarding_set(&RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: 1,
        applies_from_ms: 0,
        welcome: BoundedString::new("Welcome".to_owned()).unwrap(),
        rules: BoundedVec::new(Vec::new()).unwrap(),
        questions: BoundedVec::new(Vec::new()).unwrap(),
        self_roles: BoundedVec::new(vec![role]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let onboarding = story.space_record(0, &set, Vec::new());
    let inputs = story.inputs();
    let mut reversed = inputs.clone();
    reversed.reverse();
    let now = story.builder.clock() + 1;
    let mut seen = Vec::new();
    for order in [inputs, reversed] {
        let mut evaluator = GovernanceEvaluator::new(story.room(), now);
        let report = evaluator.insert(order);
        assert!(report.refused.is_empty(), "refused {:?}", report.refused);
        seen.push((
            verdict(&evaluator, override_id),
            verdict(&evaluator, onboarding),
        ));
    }
    assert_eq!(seen[0], seen[1], "the arrival order changed a verdict");
    assert_eq!(
        seen[0],
        (
            GovernanceVerdict::Effective,
            no_effect(ScopedRejectReason::OnboardingSelfRoleTooWide)
        )
    );
}

/// Re-review of fix/security-fixes (B1.3, MAJOR): a bucket record a loss stripped opens no
/// bucket. A member whose `manage_channels` the owner took away signs, on a view that never
/// saw the loss, two `CREATION_BUCKET_OPENED` records and a burst of creations under each,
/// all dated after the loss: the records have no effect, so every creation counts in the one
/// bucket of the member's last effective record, and at most a burst keep their effect, in
/// both arrival orders.
#[test]
fn a_stripped_bucket_record_opens_no_bucket() {
    let cast = cast();
    let mut story = Story::new(&cast, 464, member_bits());
    let (_, third) = join_both(&mut story);
    let window = usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let spacing = 2 * window / 100;
    let revoked_at = story.builder.step + window;
    story.builder.step += 100 * window;
    let mut opened = Vec::new();
    let mut created = Vec::new();
    for _ in 0..2 {
        let bucket = open_creation_bucket(&mut story, 2);
        opened.push(bucket);
        for _ in 0..burst {
            story.builder.step += spacing;
            created.push(anchored_creation(&mut story, 2, vec![bucket]));
        }
    }
    // The owner's loss, dated before every record above and seeing none of them.
    story.builder.step = revoked_at;
    let reduce = RoomScopedControlAction::space_everyone_permissions_set(
        &hub_core::room_permission_controls::RoomSpaceEveryonePermissionsSetAction {
            version: WireVersion::new(),
            permissions: member_bits().difference(RoomPermissions::MANAGE_CHANNELS),
            ext: Default::default(),
        },
    )
    .unwrap();
    story.space_record(0, &reduce, vec![third]);
    let mut records = opened.clone();
    records.extend(created.iter().copied());
    let verdicts = verdicts_in_both_orders(&story, &records);
    assert!(
        verdicts[..opened.len()]
            .iter()
            .all(|verdict| !verdict.is_effective()),
        "the loss strips the bucket records: {:?}",
        &verdicts[..opened.len()]
    );
    let effective = verdicts[opened.len()..]
        .iter()
        .filter(|verdict| verdict.is_effective())
        .count();
    assert!(
        effective <= burst,
        "{effective} creations kept their effect"
    );
}

/// Re-review of fix/security-fixes (B1.3): the exemption follows the Space's owner, not its
/// founder. After the founder hands the Space over, its device is bucketed like any member's
/// -- a burst over one old anchor -- while the heir's is not, in both arrival orders.
#[test]
fn the_owner_after_a_handover_is_exempt_and_the_founder_is_not() {
    let cast = cast();
    let mut story = Story::new(&cast, 465, member_bits());
    let (member, third) = join_both(&mut story);
    let transfer = story.hand_over(0, 2, MEMBER, member, vec![member, third]);
    let window = usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let mut founder = Vec::new();
    let mut heir = Vec::new();
    for _ in 0..burst + 10 {
        story.builder.step += 2 * (window + 1);
        founder.push(anchored_creation(&mut story, 0, vec![transfer]));
        heir.push(anchored_creation(&mut story, 2, vec![transfer]));
    }
    let mut records = founder.clone();
    records.extend(heir.iter().copied());
    let verdicts = verdicts_in_both_orders(&story, &records);
    let (of_founder, of_heir) = verdicts.split_at(founder.len());
    assert_eq!(
        of_founder
            .iter()
            .filter(|verdict| verdict.is_effective())
            .count(),
        burst
    );
    assert!(of_heir.iter().all(GovernanceVerdict::is_effective));
}

/// Re-review of fix/security-fixes (B1.3, review MAJOR 4): the creation floor reads a stubbed
/// own record's signed time as a full holder reads the record: a device that signed a bucket
/// record a year ahead, then stepped its clock back, has a creation dated before that record
/// refused on both, and one dated after it kept on both.
#[test]
fn a_stub_holder_reads_the_creation_floor_as_a_full_holder_does() {
    let cast = cast();
    let mut story = Story::new(&cast, 466, member_bits());
    join_both(&mut story);
    let year = 2 * 365 * 24 * 3_600_000_usize;
    story.builder.step += year;
    let ahead = open_creation_bucket(&mut story, 2);
    story.builder.step -= year;
    let stepped = open_creation_bucket(&mut story, 2);
    let backdated = anchored_creation(&mut story, 2, vec![stepped]);
    story.builder.step += year + 20;
    let honest = anchored_creation(&mut story, 2, vec![stepped]);
    let inputs = story.inputs();
    let now = story.builder.clock() + 1;
    let mut full = GovernanceEvaluator::new(story.room(), now);
    let report = full.insert(inputs.clone());
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    let mut stubs = BTreeMap::new();
    stubs.insert(ahead, full.stub(ahead).expect("a present bucket record"));
    let kept: Vec<GovernanceInput> = inputs
        .into_iter()
        .filter(|input| input.operation.unsigned.operation_id != ahead)
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), now);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    for evaluator in [&full, &pruned] {
        assert_eq!(
            verdict(evaluator, backdated),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::ClockBeforeParent,
            ))
        );
        assert_eq!(verdict(evaluator, honest), GovernanceVerdict::Effective);
    }
}

/// Never-brick SP-1, past 2x the old lifetime bound (1,024 per device), and hostile audit
/// review of land/c2 (B1.3): a member's device creates 2,100 channels spread over time,
/// opening a new creation bucket with a record of its own Space chain whenever its bucket is
/// about to fill, as the client does, and every one keeps its effect, in both arrival orders.
/// GOV-05: a bucket record opens a bucket only after some sign of another account's activity
/// its previous record had not seen (here the owner's invite before each); a quiet Space --
/// nobody else signs anything -- allows no more than one burst per such sign.
#[test]
fn channel_creations_spread_over_time_never_run_out() {
    let cast = cast();
    let mut story = Story::new(&cast, 456, member_bits());
    let (_, third) = join_both(&mut story);
    let spacing =
        2 * usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS / 100).unwrap();
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let mut head = third;
    let mut owner_head = third;
    let mut in_bucket = 0;
    let mut created = Vec::new();
    for _ in 0..2_100 {
        if in_bucket + 1 >= burst {
            let mut target = [0xc7; 32];
            target[1..9].copy_from_slice(&(created.len() as u64).to_be_bytes());
            owner_head = story.invite(0, AccountId::from_bytes(target), vec![owner_head]);
            head = open_creation_bucket_over(&mut story, 2, vec![owner_head]);
            in_bucket = 0;
        }
        story.builder.step += spacing;
        created.push(anchored_creation(&mut story, 2, vec![head]));
        in_bucket += 1;
    }
    assert!(
        verdicts_in_both_orders(&story, &created)
            .iter()
            .all(|verdict| *verdict == GovernanceVerdict::Effective)
    );
}

/// The judgments `creations` channel creations by one author device cost, inserted at once.
fn channel_creation_judgments(creations: usize) -> u64 {
    let cast = cast();
    let mut story = Story::new(&cast, 455, member_bits());
    let (member, third) = join_both(&mut story);
    let base = story.inputs().len();
    for _ in 0..creations {
        story.create_channel(0);
    }
    let mut inputs = story.inputs();
    let created = inputs.split_off(base);
    let mut evaluator = evaluate(&inputs);
    let before = evaluator.judgments();
    let report = evaluator.insert(created);
    assert!(report.refused.is_empty(), "{report:?}");
    let _ = (member, third);
    evaluator.judgments() - before
}

/// Never-brick SP-1, cost: a creation wakes only the next burst's worth of creations of its
/// chain, never the device's whole set, so 4,000 creations cost about twice the judgments of
/// 2,000, not four times.
#[test]
fn channel_creations_past_the_bound_cost_linear_judgments() {
    let half = channel_creation_judgments(2_000);
    let full = channel_creation_judgments(4_000);
    assert!(
        full <= half * 2 + half / 4,
        "judgments grew faster than linear: {half} for 2,000, {full} for 4,000"
    );
}

/// Space red team (data loss #2): a prune whose cutoff lies past its own signed time and the
/// allowed skew is refused by the evaluator and the fold alike, so no moderator can hide a
/// channel's future; one within the skew is effective but covers nothing signed after it.
#[test]
fn a_prune_cutoff_past_its_own_signed_time_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 453, member_bits());
    let (member, third) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    story.tick();
    let prune = |before_ms: u64| {
        RoomScopedControlAction::content_pruned(&RoomContentPrunedAction {
            version: WireVersion::new(),
            before_ms,
            kept: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
    };
    let forever = story.channel_record(0, channel, &prune(u64::MAX), vec![creation]);
    story.tick();
    let signed_at = story.builder.clock();
    // The owner's other device, so its chain does not rest on the refused record.
    let skewed = story.channel_record(
        1,
        channel,
        &prune(signed_at + hub_core::limits::ALLOWED_CLOCK_SKEW_MS),
        vec![creation],
    );
    let evaluator = assert_order_independent(&story, 453);
    let state = fold(&story);
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        forever,
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::PruneCutoffAfterSigning,
        )),
    );
    assert_verdict_matches_fold(&evaluator, &state, skewed, GovernanceVerdict::Effective);
    let governance = evaluator.state();
    let floor = governance
        .moderation()
        .prune_floor(channel)
        .expect("the skewed prune is effective");
    assert!(
        floor <= signed_at,
        "a prune never covers content signed after it: floor {floor}, signed {signed_at}"
    );
    let _ = (member, third);
}

/// Hostile audit GV-1: the owner may void a moderator's prune and purge, like a loss; the voided
/// records remove nothing on any device, and the fold agrees.
#[test]
fn the_owner_voids_a_moderators_prune_and_purge() {
    let cast = cast();
    let mut story = Story::new(&cast, 456, member_bits());
    let (member, third) = join_both(&mut story);
    let moderators = story.define_role(
        0,
        RoomPermissions::DELETE_OTHERS_MESSAGES.union(RoomPermissions::MANAGE_CHANNELS),
        vec![third],
    );
    let moderator = story.assign(0, moderators, MEMBER, member, vec![moderators]);
    let (channel, creation) = story.create_channel(0);
    let creation = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    story.tick();
    let prune = RoomScopedControlAction::content_pruned(&RoomContentPrunedAction {
        version: WireVersion::new(),
        before_ms: story.builder.clock(),
        kept: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    // Causal parents stay within a scope; a channel record reads the Space through its authority.
    let pruned = story.channel_record(2, channel, &prune, vec![creation]);
    let purged = purge_record(&mut story, 2, THIRD, vec![moderator]);
    let void = |target| {
        RoomScopedControlAction::loss_voided(&hub_core::room_scoped_control::RoomLossVoidedAction {
            version: WireVersion::new(),
            loss_operation_id: target,
            ext: Default::default(),
        })
        .unwrap()
    };
    story.tick();
    // A void lives in its loss's scope: the prune's in its channel, the purge's in the Space.
    let void_prune = story.channel_record(0, channel, &void(pruned), vec![pruned]);
    story.tick();
    let void_purge = story.space_record(0, &void(purged), vec![purged]);
    story.tick();
    // A void of the Space's purge signed in the channel's scope is no void.
    let misplaced = story.channel_record(0, channel, &void(purged), vec![void_prune]);
    let evaluator = assert_order_independent(&story, 456);
    let state = fold(&story);
    for void in [void_prune, void_purge] {
        assert_verdict_matches_fold(&evaluator, &state, void, GovernanceVerdict::Effective);
    }
    for voided in [pruned, purged] {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            voided,
            no_effect(ScopedRejectReason::LossVoided),
        );
    }
    assert_ne!(verdict(&evaluator, misplaced), GovernanceVerdict::Effective);
    let governance = evaluator.state();
    assert!(governance.moderation().prunes_of(channel).is_empty());
    assert!(governance.moderation().purges_of(THIRD).is_empty());
}

/// Hostile audit GV-1: a prune follows the role order a purge follows. A moderator's prune
/// spares the owner and every Admin; an Admin's spares the owner and the other Admins; the
/// owner's spares nobody. Its author is never spared from its own prune.
#[test]
fn a_prune_spares_the_owner_and_admins_by_the_purge_role_order() {
    let cast = cast_with_fourth();
    let mut story = Story::new(&cast, 457, member_bits());
    let (member, third) = join_both(&mut story);
    let invite_fourth = story.invite(0, FOURTH, vec![third]);
    let fourth = story.accept(5, invite_fourth, vec![invite_fourth, third]);
    let moderators = story.define_role(
        0,
        RoomPermissions::DELETE_OTHERS_MESSAGES.union(RoomPermissions::MANAGE_CHANNELS),
        vec![fourth],
    );
    let moderator = story.assign(0, moderators, MEMBER, member, vec![moderators]);
    let admin = story.appoint(0, THIRD, third, vec![moderator]);
    story.appoint(0, FOURTH, fourth, vec![admin]);
    let (channel, creation) = story.create_channel(0);
    let creation = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Everyone,
        vec![creation],
    );
    let prune = |story: &mut Story<'_>| {
        story.tick();
        RoomScopedControlAction::content_pruned(&RoomContentPrunedAction {
            version: WireVersion::new(),
            before_ms: story.builder.clock(),
            kept: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        })
        .unwrap()
    };
    let by_moderator = prune(&mut story);
    let by_moderator = story.channel_record(2, channel, &by_moderator, vec![creation]);
    let by_admin = prune(&mut story);
    let by_admin = story.channel_record(4, channel, &by_admin, vec![by_moderator]);
    let by_owner = prune(&mut story);
    let by_owner = story.channel_record(0, channel, &by_owner, vec![by_admin]);
    let evaluator = assert_order_independent(&story, 457);
    for prune in [by_moderator, by_admin, by_owner] {
        assert_eq!(verdict(&evaluator, prune), GovernanceVerdict::Effective);
    }
    let governance = evaluator.state();
    let spared = |prune: RoomOperationId| {
        governance
            .moderation()
            .prunes_of(channel)
            .iter()
            .find(|held| held.operation_id == prune)
            .expect("the prune is effective")
            .spared
            .clone()
    };
    let mut expected = vec![OWNER, THIRD, FOURTH];
    expected.sort_unstable();
    assert_eq!(spared(by_moderator), expected);
    let mut expected = vec![OWNER, FOURTH];
    expected.sort_unstable();
    assert_eq!(spared(by_admin), expected);
    assert!(spared(by_owner).is_empty());
    // The purge preview's rule for a prune signed now gives each effective prune's verdict.
    for (prune, pruner) in [(by_moderator, MEMBER), (by_admin, THIRD), (by_owner, OWNER)] {
        let held = spared(prune);
        for author in [OWNER, MEMBER, THIRD, FOURTH] {
            assert_eq!(
                governance.prune_spares(pruner, author),
                held.contains(&author),
                "{pruner:?} pruning {author:?}"
            );
        }
    }
    let create = RoomOperationId::from_bytes([0xc1; 32]);
    let moderation = governance.moderation();
    let covering = |author| {
        moderation
            .prunes_of(channel)
            .iter()
            .filter(|prune| prune.operation_id != by_owner)
            .any(|prune| prune.covers(create, author, 0))
    };
    assert!(!covering(OWNER), "the owner's content stays");
    assert!(covering(MEMBER), "a moderator's own content goes");
}

/// P-MODERATION-SCALE section 6: an incarnation joins at the later of its
/// acceptance's and its invite's signed times, the issuer's time a joiner
/// cannot move; the founder's genesis has no join time.
#[test]
fn new_member_wait_counts_from_the_later_of_invite_and_acceptance() {
    let cast = cast();
    let mut story = Story::new(&cast, 453, member_bits());
    let invite = story.invite(0, MEMBER, vec![story.genesis]);
    story.tick();
    story.tick();
    let member = story.accept(2, invite, vec![invite]);
    let evaluator = assert_order_independent(&story, 453);
    let time = |id: RoomOperationId| {
        story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == id)
            .unwrap()
            .unsigned
            .id_body
            .created_at_ms
    };
    assert!(time(member) > time(invite));
    let governance = evaluator.state();
    assert_eq!(governance.joined_at(member), Some(time(member)));
    assert_eq!(governance.joined_at(story.genesis), None);
    assert_eq!(governance.joined_at(invite), None);
}

#[path = "group_tests.rs"]
mod group_tests;

#[path = "device_past_tests.rs"]
mod device_past_tests;

#[path = "group_approval_tests.rs"]
mod group_approval_tests;

#[path = "infrastructure_tests.rs"]
mod infrastructure_tests;

#[path = "incarnation_tests.rs"]
mod incarnation_tests;

/// A 500-member Space: an Everyone grant and a reduction each touch one
/// shared layer, no channel part and no member row (ADR 0066: a loss writes
/// nothing per member).
#[test]
fn signed_everyone_edit_keeps_one_shared_layer_with_500_members() {
    let mut authors = cast();
    for index in 0..497_u64 {
        let mut account = [0_u8; 32];
        account[0] = 0xa7;
        account[1..9].copy_from_slice(&(index + 1024).to_be_bytes());
        authors.push(Author {
            key: DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
            account: AccountId::from_bytes(account),
            manifest: ManifestId::from_bytes(account),
        });
    }
    let mask = plain_member_bits().union(RoomPermissions::ATTACH_FILES);
    let mut history = SignedPermissionStory::new(&authors, 712, mask);
    let member = history.join(2);
    let third = history.join(4);
    let mut lanes = BTreeSet::from([
        (OWNER, history.story.genesis),
        (MEMBER, member),
        (THIRD, third),
    ]);
    for (author, cast_member) in authors.iter().enumerate().skip(5) {
        let membership = history.join(author);
        lanes.insert((cast_member.account, membership));
    }
    let channel = history.channel();
    history.story.builder.settle();
    for (account, membership) in &lanes {
        let author = authors
            .iter()
            .position(|author| author.account == *account)
            .unwrap();
        let writer = super::writer_scope(history.story.room(), channel, *account, *membership);
        history.story.tick();
        let draft = Draft {
            scope: writer,
            authority: super::writer_authority(history.story.room(), channel, *membership),
            kind: RoomOperationKind::WRITER_LANE_CONTROL,
            payload: super::opened_payload(
                writer,
                &authors[author],
                history.story.builder.nonce(),
                super::head_anchor(*membership),
            ),
            parents: Vec::new(),
            name_heads: false,
        };
        let (id, admitted) = history.story.builder.sign(author, draft);
        assert!(admitted, "actual signed lane {id:?}");
        let operation = history.story.history().last().unwrap();
        hub_crypto::verify_room_scoped_operation_signature(
            authors[author].key.signing_key().public_key(),
            operation,
        )
        .unwrap();
    }
    assert_eq!(
        history
            .story
            .history()
            .iter()
            .filter(
                |operation| operation.unsigned.id_body.scope.kind == RoomScopeKind::WRITER_LANE
                    && operation.unsigned.id_body.scope.channel_id == Some(channel)
            )
            .count(),
        500
    );
    let before = history.evaluator.current_state();
    assert_eq!(before.member_count(), 500);
    let grant = history.everyone(mask.union(RoomPermissions::ADD_REACTIONS));
    assert_eq!(
        history.evaluator.verdict(grant),
        Some(&GovernanceVerdict::Effective)
    );
    history.evaluator.current_state();
    let grant_work = history
        .evaluator
        .tracker
        .as_ref()
        .unwrap()
        .permission_work();
    assert_eq!(grant_work[1], 1, "one shared Everyone part");
    assert_eq!(grant_work[2], 0, "no channel parts examined");
    assert_eq!(grant_work[3], 0, "no member rows recomputed");
    let reduction = history.everyone(mask.difference(RoomPermissions::ATTACH_FILES));
    assert_eq!(
        history.evaluator.verdict(reduction),
        Some(&GovernanceVerdict::Effective)
    );
    let state = history.evaluator.current_state();
    let reduction_work = history
        .evaluator
        .tracker
        .as_ref()
        .unwrap()
        .permission_work();
    assert_eq!(reduction_work[1], 1);
    assert_eq!(reduction_work[2], 0);
    assert_eq!(
        reduction_work[3], 0,
        "500-member reduction keeps no per-member permission rows"
    );
    assert_eq!(
        state.permission_storage_counts().0,
        1,
        "one shared loss descriptor"
    );
    assert_eq!(
        state.permission_storage_counts().1,
        before.permission_storage_counts().1,
        "no per-member Take expansion"
    );
    assert_eq!(state.first_difference(&history.evaluator.state()), None);
}

#[path = "cutoff_chain_tests.rs"]
mod cutoff_chain_tests;

#[path = "ban_invite_tests.rs"]
mod ban_invite_tests;
#[path = "checkpoint_fork_tests.rs"]
mod checkpoint_fork_tests;
#[path = "moderation_pack_tests.rs"]
mod moderation_pack_tests;
#[path = "ownership_handover_tests.rs"]
mod ownership_handover_tests;
#[path = "ownership_loop_tests.rs"]
mod ownership_loop_tests;
#[path = "personal_sounds_tests.rs"]
mod personal_sounds_tests;
#[path = "rules_table_tests.rs"]
mod rules_table_tests;
#[path = "self_leave_tests.rs"]
mod self_leave_tests;

#[path = "wire_tests.rs"]
mod wire_tests;

/// Review M2: who may mark the Space's expressions channel, and that the
/// Space holds one.
#[path = "expressions_channel_tests.rs"]
mod expressions_channel_tests;

/// Growth fixtures for the rules lane (the 24-governance-growth-audit,
/// G0/R1/R2): ignored measurements of one write at H, 2H and 4H.
#[path = "growth_tests.rs"]
mod growth_tests;

/// Round 9: a change judges no reader again that ignores it.
#[path = "unseen_skip_tests.rs"]
mod unseen_skip_tests;

/// Regressions of the r2 backbone review of the rules memo and state tracker.
#[path = "rules_fix_tests.rs"]
mod rules_fix_tests;

/// R5-D-02: the word filter's records are ranked again only when one of them
/// came, went or changed: a record of anything else leaves their ranking
/// alone, and the next filter record ranks them once.
#[test]
fn word_filter_ranking_runs_only_when_a_filter_record_moves() {
    use hub_core::room_scoped_control::{
        RoomWordFilterAction, RoomWordFilterPreset, RoomWordFilterPresetList,
        RoomWordFilterSetAction,
    };
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 713, plain_member_bits());
    let filter = |action| {
        RoomScopedControlAction::word_filter_set(&RoomWordFilterSetAction {
            version: WireVersion::new(),
            presets: hub_core::bounded::BoundedVec::new(vec![RoomWordFilterPreset {
                list: RoomWordFilterPresetList::ENGLISH,
                action,
            }])
            .unwrap(),
            hold_days: 1,
            ext: Default::default(),
        })
        .unwrap()
    };
    let work = |history: &mut SignedPermissionStory<'_>| {
        let _ = history.evaluator.current_state();
        history
            .evaluator
            .tracker
            .as_ref()
            .unwrap()
            .permission_work()[4]
    };
    let first = history.control(0, None, filter(RoomWordFilterAction::HOLD));
    assert_eq!(work(&mut history), 1, "a new filter record is ranked");
    history.everyone(plain_member_bits().union(RoomPermissions::ADD_REACTIONS));
    assert_eq!(work(&mut history), 0, "another record leaves the ranking");
    history.join(1);
    assert_eq!(work(&mut history), 0, "a join leaves the ranking");
    let second = history.control(0, None, filter(RoomWordFilterAction::MASK));
    assert_eq!(work(&mut history), 1, "the next filter record ranks once");
    let state = history.evaluator.current_state();
    let versions = state.word_filter_versions();
    assert_eq!(versions.len(), 2);
    assert_eq!(
        state
            .word_filter_settings()
            .map(|version| version.operation_id),
        Some(second)
    );
    let (settings, _) = state.word_filter_at(u64::MAX);
    assert_eq!(settings.map(|version| version.operation_id), Some(second));
    assert!(
        versions
            .iter()
            .any(|version| version.operation_id == first && version.seen_at_ms.is_some()),
        "the record the second one saw gives way"
    );
}

impl SignedPermissionStory<'_> {
    fn category(&mut self) -> hub_core::ids::RoomCategoryId {
        let body = hub_core::room_category::RoomCategoryIdBody {
            version: WireVersion::new(),
            room_id: self.story.room(),
            nonce: self.story.builder.nonce(),
        };
        let id = derive_room_category_id(&body).unwrap();
        self.control(
            0,
            None,
            RoomScopedControlAction::category_created(
                &hub_core::room_scoped_control::RoomCategoryCreatedAction {
                    version: WireVersion::new(),
                    kind: hub_core::room_scoped_control::RoomCategoryCreatedKind::GENESIS,
                    category: body,
                    name: RoomChannelName::new("text".into()).unwrap(),
                    order_key: hub_core::fractional_index::OrderKey::first(),
                    ext: Default::default(),
                },
            )
            .unwrap(),
        );
        id
    }
    fn place(
        &mut self,
        channel: RoomChannelId,
        category: Option<hub_core::ids::RoomCategoryId>,
    ) -> RoomOperationId {
        self.control(
            0,
            Some(channel),
            RoomScopedControlAction::channel_placement_set(
                &hub_core::room_scoped_control::RoomChannelPlacementSetAction {
                    version: WireVersion::new(),
                    category_id: category,
                    order_key: hub_core::fractional_index::OrderKey::first(),
                    ext: Default::default(),
                },
            )
            .unwrap(),
        )
    }
    fn sync(
        &mut self,
        author: usize,
        channel: RoomChannelId,
        category: Option<hub_core::ids::RoomCategoryId>,
    ) -> RoomOperationId {
        self.control(
            author,
            Some(channel),
            RoomScopedControlAction::channel_permission_sync_set(
                &hub_core::room_permission_controls::RoomChannelPermissionSyncSetAction {
                    version: WireVersion::new(),
                    category_id: category,
                    ext: Default::default(),
                },
            )
            .unwrap(),
        )
    }
    fn category_override(
        &mut self,
        author: usize,
        category: hub_core::ids::RoomCategoryId,
        target: hub_core::room_permission_controls::RoomPermissionOverrideTarget,
        allow: RoomPermissions,
        deny: RoomPermissions,
    ) -> RoomOperationId {
        let control = RoomScopedControlAction::category_permission_override_set(
            &hub_core::room_permission_controls::RoomCategoryPermissionOverrideSetAction {
                version: WireVersion::new(),
                category_id: category,
                target,
                allow,
                deny,
                ext: Default::default(),
            },
        )
        .unwrap();
        self.control(author, None, control)
    }
    fn pin(&mut self, author: usize, channel: RoomChannelId, nonce: u8) -> RoomOperationId {
        self.control(
            author,
            Some(channel),
            RoomScopedControlAction::message_pinned(
                &hub_core::room_scoped_control::RoomMessagePinnedAction {
                    version: WireVersion::new(),
                    message_create_operation_id: RoomOperationId::from_bytes([nonce; 32]),
                    ext: Default::default(),
                },
            )
            .unwrap(),
        )
    }
    fn member_holds(&mut self, channel: RoomChannelId, bit: RoomPermissions) -> bool {
        self.evaluator
            .current_state()
            .channel_permissions(MEMBER, channel)
            .unwrap()
            .contains(bit)
    }
    fn source(&mut self, channel: RoomChannelId) -> Option<hub_core::ids::RoomCategoryId> {
        self.evaluator
            .current_state()
            .channel_permission_source(channel)
    }
    fn rebuild_matches(&mut self) {
        let state = self.evaluator.current_state();
        assert_eq!(state.first_difference(&self.evaluator.state()), None);
    }
}

/// ADR 0061: a category's override reaches every channel whose latest sync
/// names it, by reference; a channel without a sync keeps its own; a move
/// never changes permissions; a sync does; a bogus category applies nothing.
#[test]
fn category_overrides_follow_the_sync_record_never_the_placement() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits()
        .union(RoomPermissions::ADD_REACTIONS)
        .union(RoomPermissions::ATTACH_FILES)
        .union(RoomPermissions::STREAM);
    let mut history = SignedPermissionStory::new(&cast, 761, mask);
    history.join(2);
    let category = history.category();
    let other = history.category();
    let synced = history.channel();
    history.place(synced, Some(category));
    history.sync(0, synced, Some(category));
    // Placed in the category without a sync: it keeps its own.
    let own = history.channel();
    history.place(own, Some(category));
    let outside = history.channel();
    assert_eq!(history.source(synced), Some(category));
    assert_eq!(history.source(own), None);
    history.override_(
        0,
        own,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ADD_REACTIONS,
    );
    let deny = history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES,
    );
    assert_eq!(
        history.evaluator.verdict(deny),
        Some(&GovernanceVerdict::Effective)
    );
    assert!(!history.member_holds(synced, RoomPermissions::ATTACH_FILES));
    assert!(history.member_holds(synced, RoomPermissions::ADD_REACTIONS));
    assert!(history.member_holds(own, RoomPermissions::ATTACH_FILES));
    assert!(!history.member_holds(own, RoomPermissions::ADD_REACTIONS));
    assert!(history.member_holds(outside, RoomPermissions::ATTACH_FILES));
    history.rebuild_matches();
    // A move alone changes nothing, into or out of a category.
    history.place(synced, Some(other));
    history.place(own, None);
    assert!(!history.member_holds(synced, RoomPermissions::ATTACH_FILES));
    assert!(!history.member_holds(own, RoomPermissions::ADD_REACTIONS));
    assert_eq!(history.source(synced), Some(category));
    // A sync does: the channel's own overrides are set aside.
    history.sync(0, synced, Some(other));
    assert!(history.member_holds(synced, RoomPermissions::ATTACH_FILES));
    history.sync(0, own, Some(category));
    assert!(!history.member_holds(own, RoomPermissions::ATTACH_FILES));
    assert!(history.member_holds(own, RoomPermissions::ADD_REACTIONS));
    // Keeping its own brings the channel's own overrides back.
    history.sync(0, own, None);
    assert!(history.member_holds(own, RoomPermissions::ATTACH_FILES));
    assert!(!history.member_holds(own, RoomPermissions::ADD_REACTIONS));
    {
        let state = history.evaluator.current_state();
        assert_eq!(state.channel_permission_sync(own), Some(None));
        assert_eq!(state.channel_permission_sync(synced), Some(Some(other)));
        assert_eq!(state.channel_permission_sync(outside), None);
    }
    // A bogus category never applies.
    let bogus = history.sync(
        0,
        outside,
        Some(hub_core::ids::RoomCategoryId::from_bytes([7; 32])),
    );
    assert!(
        !history
            .evaluator
            .verdict(bogus)
            .is_some_and(GovernanceVerdict::is_effective)
    );
    assert_eq!(history.source(outside), None);
    history.rebuild_matches();
    // A plain member changes neither a category's overrides nor a sync.
    let refused = history.category_override(
        2,
        other,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    assert!(!history.evaluator.verdict(refused).unwrap().is_effective());
    let refused = history.sync(2, synced, None);
    assert!(!history.evaluator.verdict(refused).unwrap().is_effective());
}

/// ADR 0061 review F4: a category's loss shared by two synced channels stays
/// registered once one of them leaves, as a rebuild registers it.
#[test]
fn a_category_loss_survives_one_holder_leaving() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits().union(RoomPermissions::ATTACH_FILES);
    let mut history = SignedPermissionStory::new(&cast, 762, mask);
    history.join(2);
    let category = history.category();
    let mut channels = [history.channel(), history.channel()];
    channels.sort();
    for channel in channels {
        history.sync(0, channel, Some(category));
    }
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES,
    );
    history.rebuild_matches();
    // The higher-id holder detaches; the lower one still holds the loss.
    history.sync(0, channels[1], None);
    history.rebuild_matches();
    history.sync(0, channels[0], None);
    history.rebuild_matches();
}

/// ADR 0061 review F3: a channel record is judged against the source its
/// author had seen, so a later sync neither revives a refused pin nor voids
/// an allowed one.
#[test]
fn pins_are_judged_against_the_sync_as_of_the_pin() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 763, plain_member_bits());
    history.join(2);
    let category = history.category();
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::PIN_MESSAGES,
        RoomPermissions::NONE,
    );
    let channel = history.channel();
    history.sync(0, channel, Some(category));
    let allowed = history.pin(2, channel, 1);
    assert_eq!(
        history.evaluator.verdict(allowed),
        Some(&GovernanceVerdict::Effective)
    );
    // Keeping its own (no pin allow) voids no earlier pin...
    history.sync(0, channel, None);
    assert_eq!(
        history.evaluator.verdict(allowed),
        Some(&GovernanceVerdict::Effective)
    );
    let refused = history.pin(2, channel, 2);
    assert!(!history.evaluator.verdict(refused).unwrap().is_effective());
    // ...and syncing again revives no pin refused under its own.
    history.sync(0, channel, Some(category));
    assert!(!history.evaluator.verdict(refused).unwrap().is_effective());
    assert_eq!(
        history.evaluator.verdict(allowed),
        Some(&GovernanceVerdict::Effective)
    );
    history.rebuild_matches();
}

impl SignedPermissionStory<'_> {
    fn role_for(
        &mut self,
        permissions: RoomPermissions,
        holders: &[(AccountId, RoomOperationId)],
    ) -> RoomOperationId {
        let role = self.control(
            0,
            None,
            RoomScopedControlAction::role_defined(&RoomRoleDefinedAction {
                version: WireVersion::new(),
                name: RoomChannelName::new("moderators".into()).unwrap(),
                permissions,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            })
            .unwrap(),
        );
        for (account, membership) in holders {
            self.control(
                0,
                None,
                RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
                    version: WireVersion::new(),
                    role_id: role,
                    subject_account_id: *account,
                    subject_membership_operation_id: *membership,
                    ext: Default::default(),
                })
                .unwrap(),
            );
        }
        role
    }
    /// An anchor naming the Space's current heads: its records no other
    /// Space record follows, at most the anchor's bound.
    fn space_heads_anchor(&self) -> RoomScopedAnchor {
        let space = super::space_scope(self.story.room());
        let records: Vec<&SignedRoomScopedOperation> = self
            .story
            .history()
            .iter()
            .filter(|operation| operation.unsigned.id_body.scope == space)
            .collect();
        let followed: BTreeSet<RoomOperationId> = records
            .iter()
            .flat_map(|operation| {
                let body = &operation.unsigned.id_body;
                body.causal_parents
                    .as_slice()
                    .iter()
                    .copied()
                    .chain(body.previous_operation_id)
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut heads: Vec<RoomOperationId> = records
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .filter(|id| !followed.contains(id))
            .collect();
        // The newest heads, as the client keeps them, then in id order.
        let older = heads
            .len()
            .saturating_sub(hub_core::limits::ROOM_SCOPED_ANCHOR_HEADS);
        heads.drain(..older);
        heads.sort_unstable();
        space_anchor(heads)
    }
    fn inputs(&self) -> Vec<GovernanceInput> {
        self.story
            .history()
            .iter()
            .cloned()
            .map(|operation| GovernanceInput::from_operation(Arc::new(operation)).unwrap())
            .collect()
    }
}

/// ADR 0061 review N1: a sync's verdict reads only records it names, so a
/// sync and a later override resting on it settle to one answer whatever
/// order a device receives them in; and a later category edit adding a bit
/// its author lacks does not void the sync.
#[test]
fn a_sync_and_a_later_override_settle_in_every_arrival_order() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits()
        .union(RoomPermissions::STREAM)
        .union(RoomPermissions::ATTACH_FILES);
    let mut history = SignedPermissionStory::new(&cast, 764, mask);
    let member = history.join(2);
    let third = history.join(4);
    history.role_for(
        RoomPermissions::MANAGE_ROLES,
        &[(MEMBER, member), (THIRD, third)],
    );
    let channel = history.channel();
    history.override_(
        0,
        channel,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::STREAM,
    );
    let category = history.category();
    history.sync(0, channel, Some(category));
    // M keeps the channel's own; N then edits that own layer.
    let kept = history.sync(2, channel, None);
    let allowed = history.override_(
        4,
        channel,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::STREAM,
    );
    // A later category edit M could not make voids nothing of M's.
    let other = history.channel();
    let synced = history.sync(2, other, Some(category));
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::PIN_MESSAGES,
        RoomPermissions::NONE,
    );
    let expected: Vec<_> = [kept, allowed, synced]
        .iter()
        .map(|id| history.evaluator.verdict(*id).cloned())
        .collect();
    assert!(
        expected
            .iter()
            .all(|verdict| verdict == &Some(GovernanceVerdict::Effective)),
        "{expected:?}"
    );
    let inputs = history.inputs();
    let mut random = SplitMix64(764);
    for round in 0..8 {
        let mut evaluator = if round == 0 {
            let mut reversed = inputs.clone();
            reversed.reverse();
            let mut evaluator = GovernanceEvaluator::new(history.story.room(), NOW_MS);
            for input in reversed {
                evaluator.insert(vec![input]);
            }
            evaluator
        } else {
            evaluate_shuffled(&inputs, &mut random)
        };
        let got: Vec<_> = [kept, allowed, synced]
            .iter()
            .map(|id| evaluator.verdict(*id).cloned())
            .collect();
        assert_eq!(got, expected, "arrival order {round}");
        assert_eq!(
            evaluator
                .current_state()
                .channel_permissions(THIRD, channel),
            history
                .evaluator
                .current_state()
                .channel_permissions(THIRD, channel)
        );
    }
}

/// ADR 0061 review N2: a moderator who lacks a bit a category gives a role
/// can still keep the channel's own: each copy equals what applies, so it
/// adds nothing, and the sync after them switches to an identical layer.
#[test]
fn a_moderator_without_a_copied_bit_can_keep_a_channel_as_its_own() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 765, plain_member_bits());
    let member = history.join(2);
    let third = history.join(4);
    history.role_for(RoomPermissions::MANAGE_ROLES, &[(MEMBER, member)]);
    let streamers = history.role_for(RoomPermissions::NONE, &[(THIRD, third)]);
    let category = history.category();
    let granted = history.category_override(
        0,
        category,
        Target::Role { role_id: streamers },
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    assert_eq!(
        history.evaluator.verdict(granted),
        Some(&GovernanceVerdict::Effective)
    );
    let channel = history.channel();
    history.sync(0, channel, Some(category));
    let before = history
        .evaluator
        .current_state()
        .channel_permissions(THIRD, channel);
    assert!(
        before.unwrap().contains(RoomPermissions::STREAM),
        "{before:?} {:?} {:?}",
        history.source(channel),
        history
            .evaluator
            .current_state()
            .category_permission_overrides(category)
            .collect::<Vec<_>>()
    );
    // The detach batch as the app signs it: copies first, then the sync.
    let copy = history.override_(
        2,
        channel,
        Target::Role { role_id: streamers },
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    let keep = history.sync(2, channel, None);
    for id in [copy, keep] {
        assert_eq!(
            history.evaluator.verdict(id),
            Some(&GovernanceVerdict::Effective)
        );
    }
    assert_eq!(history.source(channel), None);
    assert_eq!(
        history
            .evaluator
            .current_state()
            .channel_permissions(THIRD, channel),
        before
    );
    // A bit it adds is still its to hold.
    let refused = history.override_(
        2,
        channel,
        Target::Everyone,
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    assert!(!history.evaluator.verdict(refused).unwrap().is_effective());
}

/// ADR 0061 review N3/N4: judging records as of their sync walks no causal
/// past per record, and pruning superseded records below a checkpoint does
/// not change the answer.
#[test]
fn as_of_judging_is_walk_free_and_survives_pruning() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 766, plain_member_bits());
    history.join(2);
    let category = history.category();
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::PIN_MESSAGES,
        RoomPermissions::NONE,
    );
    let channel = history.channel();
    history.sync(0, channel, Some(category));
    let first = history.place(channel, None);
    let second = history.place(channel, Some(category));
    let visits = history.evaluator.ancestry_walk_visits();
    let pins: Vec<_> = (1..=12)
        .map(|nonce| history.pin(2, channel, nonce))
        .collect();
    // Each pin names the channel's sync, so finding it in the pin's past is
    // one step: the walk does not grow with the channel's history.
    let walked = history.evaluator.ancestry_walk_visits() - visits;
    assert!(
        walked <= 4 * pins.len() as u64,
        "as-of judging walked {walked} records for {} pins",
        pins.len()
    );
    let last = history.place(channel, None);
    for pin in &pins {
        assert_eq!(
            history.evaluator.verdict(*pin),
            Some(&GovernanceVerdict::Effective)
        );
    }
    let scope = history
        .story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == last)
        .unwrap()
        .unsigned
        .id_body
        .scope;
    let digest = history
        .evaluator
        .checkpoint_digest_at(scope, &[last])
        .expect("a digest of the channel");
    assert!(digest.stub_count >= 2, "{}", digest.stub_count);
    let mut pruned = GovernanceEvaluator::new(history.story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([
        (first, history.evaluator.stub(first).unwrap()),
        (second, history.evaluator.stub(second).unwrap()),
    ]));
    pruned.insert(
        history
            .inputs()
            .into_iter()
            .filter(|input| ![first, second].contains(&input.operation.unsigned.operation_id))
            .collect(),
    );
    for pin in &pins {
        assert_eq!(pruned.verdict(*pin), history.evaluator.verdict(*pin));
    }
    assert_eq!(
        pruned.current_state().channel_permissions(MEMBER, channel),
        history
            .evaluator
            .current_state()
            .channel_permissions(MEMBER, channel)
    );
}

/// ADR 0061 review G1: a sync naming no override version is still refused
/// for a bit the category gives that its author lacks.
#[test]
fn a_sync_naming_nothing_is_refused_for_a_bit_its_author_lacks() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 767, plain_member_bits());
    let member = history.join(2);
    history.role_for(RoomPermissions::MANAGE_ROLES, &[(MEMBER, member)]);
    let category = history.category();
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    let channel = history.channel();
    let version_ids: Vec<RoomOperationId> = history
        .story
        .history()
        .iter()
        .filter(|operation| {
            matches!(
                decode_room_scoped_control_action(operation),
                Ok(Action::CategoryPermissionOverrideSet(_)
                    | Action::ChannelPermissionOverrideSet(_))
            )
        })
        .map(|operation| operation.unsigned.operation_id)
        .collect();
    history.names = Some(Box::new(move |names: Vec<RoomOperationId>| {
        names
            .into_iter()
            .filter(|id| !version_ids.contains(id))
            .collect()
    }));
    let sync = history.sync(2, channel, Some(category));
    assert_eq!(
        history.evaluator.verdict(sync),
        Some(&GovernanceVerdict::NoEffect(
            ScopedRejectReason::RoleGrantExceedsAuthor
        ))
    );
    assert_eq!(history.source(channel), None);
}

/// ADR 0061 review G3: two moderators syncing one channel concurrently to
/// two categories never judge each other, so every arrival order reaches
/// the same verdicts and the same permissions.
#[test]
fn concurrent_syncs_by_two_moderators_converge_in_every_arrival_order() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mask = plain_member_bits().union(RoomPermissions::ATTACH_FILES);
    let mut history = SignedPermissionStory::new(&cast, 769, mask);
    let member = history.join(2);
    let third = history.join(4);
    history.role_for(
        RoomPermissions::MANAGE_ROLES,
        &[(MEMBER, member), (THIRD, third)],
    );
    let first = history.category();
    let second = history.category();
    history.category_override(
        0,
        first,
        Target::Everyone,
        RoomPermissions::ATTACH_FILES,
        RoomPermissions::NONE,
    );
    history.category_override(
        0,
        second,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES,
    );
    let channel = history.channel();
    // Both drafts are made before either is signed: concurrent.
    let anchor = history.space_heads_anchor();
    let mut drafts = Vec::new();
    for (author, category) in [(2, first), (4, second)] {
        let control = RoomScopedControlAction::channel_permission_sync_set(
            &hub_core::room_permission_controls::RoomChannelPermissionSyncSetAction {
                version: WireVersion::new(),
                category_id: Some(category),
                ext: Default::default(),
            },
        )
        .unwrap()
        .anchored(anchor.clone());
        let mut draft = history.story.builder.channel_draft(channel, &control);
        let (seq, _) = history.story.next(author, &draft.scope);
        let action = control.decode().unwrap();
        let signer = &cast[author];
        let header = history
            .evaluator
            .draft_header(&crate::GovernanceDraft {
                scope: draft.scope,
                author_account_id: signer.account,
                author_device_id: signer.key.device_id(),
                author_device_generation: signer.key.generation(),
                author_seq: seq,
                action: &action,
            })
            .unwrap();
        draft.payload =
            encode_canonical_body(&hub_core::room_scoped_governance::GovernanceRecord {
                header,
                action: control,
            })
            .unwrap();
        let parents = history
            .story
            .history()
            .iter()
            .filter(|operation| operation.unsigned.id_body.scope == draft.scope)
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        drafts.push((author, draft, parents));
    }
    let mut syncs = Vec::new();
    for (author, draft, parents) in drafts {
        history.story.tick();
        let id = history.story.sign(author, draft, parents, None);
        let operation = history.story.history().last().unwrap().clone();
        history.evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
        ]);
        syncs.push(id);
    }
    let expected: Vec<_> = syncs
        .iter()
        .map(|id| history.evaluator.verdict(*id).cloned())
        .collect();
    assert!(
        expected
            .iter()
            .all(|verdict| verdict == &Some(GovernanceVerdict::Effective)),
        "{expected:?}"
    );
    let permissions = history
        .evaluator
        .current_state()
        .channel_permissions(THIRD, channel);
    let inputs = history.inputs();
    let mut random = SplitMix64(769);
    for round in 0..8 {
        let mut evaluator = if round == 0 {
            let mut reversed = inputs.clone();
            reversed.reverse();
            let mut evaluator = GovernanceEvaluator::new(history.story.room(), NOW_MS);
            for input in reversed {
                evaluator.insert(vec![input]);
            }
            evaluator
        } else {
            evaluate_shuffled(&inputs, &mut random)
        };
        let got: Vec<_> = syncs
            .iter()
            .map(|id| evaluator.verdict(*id).cloned())
            .collect();
        assert_eq!(got, expected, "arrival order {round}");
        assert_eq!(
            evaluator
                .current_state()
                .channel_permissions(THIRD, channel),
            permissions
        );
    }
}

/// ADR 0061 review H1: a later honest edit of a category never voids an
/// earlier sync to it, even one adding a bit the sync's author lacks: the
/// sync is judged against the layer as it stood, so the channel keeps
/// following the category (and its deny).
#[test]
fn a_later_category_edit_never_voids_an_earlier_sync() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 770, plain_member_bits());
    let member = history.join(2);
    let third = history.join(4);
    history.role_for(RoomPermissions::MANAGE_ROLES, &[(MEMBER, member)]);
    let streamers = history.role_for(RoomPermissions::NONE, &[(THIRD, third)]);
    let category = history.category();
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES,
    );
    let channel = history.channel();
    let sync = history.sync(2, channel, Some(category));
    assert_eq!(
        history.evaluator.verdict(sync),
        Some(&GovernanceVerdict::Effective)
    );
    history.category_override(
        0,
        category,
        Target::Role { role_id: streamers },
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    assert_eq!(
        history.evaluator.verdict(sync),
        Some(&GovernanceVerdict::Effective)
    );
    assert_eq!(history.source(channel), Some(category));
    assert!(!history.member_holds(channel, RoomPermissions::ATTACH_FILES));
    history.rebuild_matches();
}

/// ADR 0061 review H4: a record anchored under two concurrent Space heads
/// sees a category reduction on either branch; a copy that still claims the
/// reduced bit is refused for a moderator who lacks it.
#[test]
fn a_reduction_on_a_concurrent_space_branch_reaches_the_record() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let cast = cast();
    let mut history = SignedPermissionStory::new(&cast, 771, plain_member_bits());
    let member = history.join(2);
    history.role_for(RoomPermissions::MANAGE_ROLES, &[(MEMBER, member)]);
    let category = history.category();
    history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    let other = history.category();
    let channel = history.channel();
    history.sync(0, channel, Some(category));
    // Two concurrent Space records from the owner's two devices: the
    // reduction on one branch, an edit of another category on the other.
    let base: Vec<RoomOperationId> = history.space_heads_anchor().space.as_slice().to_vec();
    history.parents = Some(base.clone());
    let reduction = history.category_override(
        0,
        category,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
    );
    history.parents = Some(base);
    history.category_override(
        1,
        other,
        Target::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::NONE,
    );
    let heads = history.space_heads_anchor();
    assert_eq!(heads.space.as_slice().len(), 2, "two concurrent heads");
    assert!(heads.space.as_slice().contains(&reduction));
    // M's copy still claiming stream is refused: the anchor holds the
    // reduction through one of its heads.
    let copy = history.override_(
        2,
        channel,
        Target::Everyone,
        RoomPermissions::STREAM,
        RoomPermissions::NONE,
    );
    assert!(!history.evaluator.verdict(copy).unwrap().is_effective());
}

/// ADR 0061 review H2/I1 (cost): rebuilding a Space with many categorised
/// channels, each synced once, twice or three times with pins after each
/// sync, finds every pin's source without a walk: the latest sync is named,
/// and every older one it dominates is in the past by transitivity. Prints
/// the rebuild time and walk count for each.
#[test]
fn rebuilding_many_synced_channels_walks_nothing_for_their_source() {
    use hub_core::room_permission_controls::RoomPermissionOverrideTarget as Target;
    let rebuild = |syncs: u8| -> u64 {
        let cast = cast();
        let mut history = SignedPermissionStory::new(&cast, 773, plain_member_bits());
        history.join(2);
        let category = history.category();
        history.category_override(
            0,
            category,
            Target::Everyone,
            RoomPermissions::PIN_MESSAGES,
            RoomPermissions::NONE,
        );
        let channels = 24_u8;
        let pins = 8_u8;
        let mut nonce = 0_u8;
        for _ in 0..channels {
            let channel = history.channel();
            for _ in 0..syncs {
                history.sync(0, channel, Some(category));
                for _ in 0..pins / syncs {
                    nonce = nonce.wrapping_add(1);
                    history.pin(2, channel, nonce);
                }
            }
        }
        let inputs = history.inputs();
        let started = std::time::Instant::now();
        let mut rebuilt = evaluate(&inputs);
        let elapsed = started.elapsed();
        let walked = rebuilt.ancestry_walk_visits();
        eprintln!(
            "ADR 0061 rebuild: {} records, {channels} channels x {syncs} sync(s), {pins} pins each: {elapsed:?}, {walked} walk visits",
            inputs.len()
        );
        assert_eq!(
            rebuilt
                .current_state()
                .first_difference(&history.evaluator.state()),
            None
        );
        walked
    };
    let once = rebuild(1);
    let twice = rebuild(2);
    let thrice = rebuild(3);
    assert!(
        twice == once && thrice == once,
        "walks grew with syncs: {once}, {twice}, {thrice}"
    );
}

// ---- #214: a voice channel's own text chat --------------------------------

/// #214: the newest update carrying the chat decides it, set or cleared, the
/// same plain-overwrite rule every channel setting follows.
#[test]
fn the_latest_chat_update_wins_like_any_channel_setting() {
    let cast = cast();
    let mut story = Story::new(&cast, 214, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (first, first_creation) = story.create_channel(0);
    let (second, second_creation) = story.create_channel(0);
    let set_first = story.set_channel_chat(0, voice, Some(first), vec![voice_creation]);
    let _set_second = story.set_channel_chat(0, voice, Some(second), vec![set_first]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert_eq!(state.channel_chat(OWNER, voice), Some(second));
    assert!(first_creation != second_creation);
    let _ = (first_creation, second_creation);
}

/// #214: clearing the chat is a value, not an absent field: the voice
/// channel names no text channel afterwards.
#[test]
fn a_cleared_chat_is_none() {
    let cast = cast();
    let mut story = Story::new(&cast, 215, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, _) = story.create_channel(0);
    let set = story.set_channel_chat(0, voice, Some(text), vec![voice_creation]);
    let clear = story.set_channel_chat(0, voice, None, vec![set]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert_eq!(state.channel(voice).unwrap().chat, None);
    assert_eq!(state.channel_chat(OWNER, voice), None);
    assert!(state.is_effective(clear));
}

/// #214: only a live voice channel naming a live text channel has an
/// effective chat; a text channel, an unknown id and an archived text
/// channel do not.
#[test]
fn a_chat_is_effective_only_for_a_voice_channel_naming_a_live_text_channel() {
    let cast = cast();
    let mut story = Story::new(&cast, 216, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, text_creation) = story.create_channel(0);
    let set = story.set_channel_chat(0, voice, Some(text), vec![voice_creation]);
    let mut paired = evaluate(&story.inputs());
    assert_eq!(
        paired.current_state().channel_chat(OWNER, voice),
        Some(text)
    );
    let unknown = RoomChannelId::from_bytes([0x77; 32]);
    let set_unknown = story.set_channel_chat(0, voice, Some(unknown), vec![set]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert_eq!(state.channel_chat(OWNER, voice), None);
    assert_eq!(state.channel_chat(OWNER, text), None);
    assert_eq!(state.channel_chat(OWNER, unknown), None);
    let _ = (set_unknown, text_creation);
}

/// Yapps round C: an app channel names its chat the same way; a text channel
/// cannot, and clearing it turns the app channel's chat off.
#[test]
fn an_app_channel_has_a_chat_only_while_it_names_one() {
    let cast = cast();
    let mut story = Story::new(&cast, 240, member_bits());
    let (app, app_creation) = story.create_channel_of_type(0, RoomChannelType::APP, "games");
    let (text, _) = story.create_channel(0);
    let set = story.set_channel_chat(0, app, Some(text), vec![app_creation]);
    let mut paired = evaluate(&story.inputs());
    assert_eq!(paired.current_state().channel_chat(OWNER, app), Some(text));
    let _cleared = story.set_channel_chat(0, app, None, vec![set]);
    let mut state = evaluate(&story.inputs());
    assert_eq!(state.current_state().channel_chat(OWNER, app), None);
}

/// #214: an archived text channel ends the pairing at read time; the voice
/// channel's declared chat does not change.
#[test]
fn archiving_the_text_channel_ends_the_pairing_without_a_record() {
    let cast = cast();
    let mut story = Story::new(&cast, 217, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, _) = story.create_channel(0);
    let set = story.set_channel_chat(0, voice, Some(text), vec![voice_creation]);
    story.tick();
    let archive = story.channel_record(
        0,
        text,
        &RoomScopedControlAction::channel_archived(&RoomChannelArchivedAction {
            version: WireVersion::new(),
            ext: Default::default(),
        })
        .unwrap(),
        vec![],
    );
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert_eq!(state.channel(voice).unwrap().chat, Some(text));
    assert_eq!(state.channel_chat(OWNER, voice), None);
    assert!(state.is_channel_archived(text));
    let _ = (set, archive);
}

/// #214: a chat naming an unknown channel folds without a refusal and is
/// not effective.
#[test]
fn a_chat_naming_an_unknown_channel_is_folded_and_not_effective() {
    let cast = cast();
    let mut story = Story::new(&cast, 218, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let unknown = RoomChannelId::from_bytes([0x66; 32]);
    let set = story.set_channel_chat(0, voice, Some(unknown), vec![voice_creation]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert!(state.is_effective(set));
    assert_eq!(state.channel(voice).unwrap().chat, Some(unknown));
    assert_eq!(state.channel_chat(OWNER, voice), None);
}

/// #214: a reader who cannot read the named text channel has no voice chat;
/// a grant of that channel gives it one.
#[test]
fn a_reader_who_cannot_read_the_text_channel_has_no_voice_chat() {
    let cast = cast();
    let mut story = Story::new(&cast, 219, member_bits());
    let (member_incarnation, _) = join_both(&mut story);
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, text_creation) = story.create_channel(0);
    let voice_grant = story.grant(
        0,
        voice,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![voice_creation],
    );
    let set = story.set_channel_chat(0, voice, Some(text), vec![voice_grant]);
    let mut state = evaluate(&story.inputs());
    assert_eq!(state.current_state().channel_chat(MEMBER, voice), None);
    let text_grant = story.grant(
        0,
        text,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![text_creation],
    );
    let mut state = evaluate(&story.inputs());
    assert_eq!(
        state.current_state().channel_chat(MEMBER, voice),
        Some(text)
    );
    let _ = (set, text_grant);
}

/// #214: a channel checkpoint commits the declared chat in row 43, after the
/// CHANNEL row and in addition to it.
#[test]
fn the_checkpoint_commits_the_declared_chat_in_its_own_row() {
    let cast = cast();
    let mut story = Story::new(&cast, 220, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, _) = story.create_channel(0);
    let set = story.set_channel_chat(0, voice, Some(text), vec![voice_creation]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    let rows = state.canonical_checkpoint_state_entries(Some(voice));
    let chat_rows: Vec<_> = rows.iter().filter(|row| row.first() == Some(&43)).collect();
    assert_eq!(chat_rows.len(), 1);
    let mut expected = vec![43];
    expected.extend_from_slice(voice.as_bytes());
    expected.extend_from_slice(text.as_bytes());
    assert_eq!(chat_rows[0].as_slice(), expected.as_slice());
    assert!(rows.iter().any(|row| row.first() == Some(&32)));
    let _ = set;
}

/// #214: a voice channel without a chat adds no row, so its checkpoint root
/// is the one the pre-change rows give.
#[test]
fn a_space_without_a_chat_keeps_its_checkpoint_root() {
    let cast = cast();
    let mut story = Story::new(&cast, 221, member_bits());
    let (voice, _) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    let rows = state.canonical_checkpoint_state_entries(Some(voice));
    assert!(rows.iter().all(|row| row.first() != Some(&43)));
}

/// #214: the checkpoint row is the declared pairing a joiner reads, without
/// any record of who may read the named channel.
#[test]
fn a_joiner_from_a_checkpoint_reads_the_chat() {
    let cast = cast();
    let mut story = Story::new(&cast, 222, member_bits());
    let (voice, voice_creation) = story.create_channel_of_type(0, RoomChannelType::VOICE, "lounge");
    let (text, _) = story.create_channel(0);
    story.set_channel_chat(0, voice, Some(text), vec![voice_creation]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    let row = state
        .canonical_checkpoint_state_entries(Some(voice))
        .into_iter()
        .find(|row| row.first() == Some(&43))
        .expect("the checkpoint names the chat");
    assert_eq!(row[1..33], *voice.as_bytes());
    assert_eq!(row[33..65], *text.as_bytes());
}

// ---- Plan slice S1: app rooms -------------------------------------------

/// An app-room pin naming the bundle hash `bundle`, state epoch `epoch` and
/// compressed `size`.
fn app_pin(bundle: u8, epoch: u32, size: u64) -> RoomChannelAppSetAction {
    RoomChannelAppSetAction {
        version: WireVersion::new(),
        bundle: CiphertextBlobHash::from_bytes([bundle; 32]),
        size,
        state_epoch: epoch,
        mode: AppMode::SHARED,
        name: RoomChannelName::new("Game".to_owned()).unwrap(),
        icon_hash: None,
        ext: Default::default(),
    }
}

/// [`app_pin`] in the mode numbered `code` (0.0.2 runs only mode 0; any
/// other is kept and judged like every pin).
fn mode_app_pin(bundle: u8, epoch: u32, size: u64, code: u8) -> RoomChannelAppSetAction {
    let mut pin = app_pin(bundle, epoch, size);
    pin.mode = AppMode::from_code(code);
    pin
}

/// A role granting `install_app` is within the owner's reach (the note's
/// verify item), a member without the bit is refused, and the bit lets it pin
/// an app room.
#[test]
fn an_app_pin_needs_install_app_and_the_owners_reach_includes_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 230, RoomPermissions::NONE);
    let (member_incarnation, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![creation],
    );
    let refused = story.set_channel_app(2, channel, app_pin(1, 1, 1_000), vec![grant]);
    let role = story.define_role(0, RoomPermissions::INSTALL_APP, vec![]);
    let assign = story.assign(0, role, MEMBER, member_incarnation, vec![role]);
    let owner = story.set_channel_app(0, channel, app_pin(2, 1, 2_000), vec![creation]);
    let mut evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, refused),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::InstallAppPermissionDenied
        ))
    );
    for (name, effective) in [("role", role), ("assign", assign), ("owner", owner)] {
        assert_eq!(
            verdict(&evaluator, effective),
            GovernanceVerdict::Effective,
            "{name}"
        );
    }
    let state = evaluator.current_state();
    assert!(
        state
            .permission_of(MEMBER)
            .is_some_and(|mask| mask.contains(RoomPermissions::INSTALL_APP)),
        "the role's install_app bit reaches its holder"
    );
    assert_eq!(
        state.channel_app(channel).map(|(id, _)| id),
        Some(owner),
        "the latest effective pin is current"
    );
}

/// The pin is one latest-state row in the channel's checkpoint: the row
/// carries its hash, size, epoch, name and icon flag, and adding it changes
/// the state root without adding any per-record growth elsewhere.
#[test]
fn the_app_pin_is_one_latest_state_row_in_the_channel_checkpoint() {
    let cast = cast();
    let mut story = Story::new(&cast, 231, member_bits());
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let before = evaluate(&story.inputs())
        .checkpoint_digest_at(super::channel_scope(story.room(), channel), &[creation])
        .expect("a checkpoint digest over the channel's creation");
    let first = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![creation]);
    let mut pinned = mode_app_pin(2, 2, 2_000, 1);
    pinned.icon_hash = Some(CiphertextBlobHash::from_bytes([9; 32]));
    let second = story.set_channel_app(0, channel, pinned.clone(), vec![first]);
    let mut evaluator = evaluate(&story.inputs());
    let after = evaluator
        .checkpoint_digest_at(
            super::channel_scope(story.room(), channel),
            &[creation, first, second],
        )
        .expect("a checkpoint digest over the channel's pin");
    assert_eq!(after.state_rows, before.state_rows + 1);
    assert_ne!(after.state_root, before.state_root);
    let state = evaluator.current_state();
    let rows = state.canonical_checkpoint_state_entries(Some(channel));
    let app_rows: Vec<_> = rows.iter().filter(|row| row.first() == Some(&44)).collect();
    assert_eq!(app_rows.len(), 1);
    let mut expected = vec![44];
    expected.extend_from_slice(channel.as_bytes());
    expected.extend_from_slice(second.as_bytes());
    expected.extend_from_slice(pinned.bundle.as_bytes());
    expected.extend_from_slice(&pinned.size.to_be_bytes());
    expected.extend_from_slice(&pinned.state_epoch.to_be_bytes());
    expected.push(pinned.mode.code());
    let name = pinned.name.as_str().as_bytes();
    expected.extend_from_slice(&(name.len() as u32).to_be_bytes());
    expected.extend_from_slice(name);
    expected.push(1);
    expected.extend_from_slice(pinned.icon_hash.unwrap().as_bytes());
    // No carry.
    expected.push(0);
    assert_eq!(app_rows[0].as_slice(), expected.as_slice());
    assert_eq!(state.channel_app(channel).map(|(id, _)| id), Some(second));
}

/// HUNT-apps-7: the pinned state epoch never moves back. A pin that had seen
/// epoch 3 and names epoch 1 is refused; pins keeping the epoch (an upgrade)
/// or naming the next one (a reset) are not. (A refused record stalls its
/// author's chain after it, so it is the last here.)
#[test]
fn a_pin_below_the_current_epoch_is_refused() {
    let cast = cast();
    let mut story = Story::new(&cast, 237, member_bits());
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let one = story.set_channel_app(0, channel, app_pin(5, 1, 1_000), vec![creation]);
    let two = story.set_channel_app(0, channel, app_pin(1, 2, 1_000), vec![one]);
    let upgrade = story.set_channel_app(0, channel, app_pin(3, 2, 1_000), vec![two]);
    let reset = story.set_channel_app(0, channel, app_pin(4, 3, 1_000), vec![upgrade]);
    let back = story.set_channel_app(0, channel, app_pin(2, 1, 1_000), vec![reset]);
    let mut evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, back),
        GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
            ScopedRejectReason::AppEpochMovesBack
        ))
    );
    for pin in [one, two, upgrade, reset] {
        assert_eq!(verdict(&evaluator, pin), GovernanceVerdict::Effective);
    }
    let state = evaluator.current_state();
    assert_eq!(state.channel_app(channel).map(|(id, _)| id), Some(reset));
}

/// Never-brick SP-19: a pin names at most the next state epoch -- a room's
/// first pin epoch 1 at most -- so no pin jumps to `u32::MAX` and leaves the
/// room no epoch to reset to. The fold agrees. (A refused record stalls its
/// author's chain after it, so each refused pin is on a chain of its own.)
#[test]
fn a_pin_never_skips_a_state_epoch() {
    let cast = cast();
    let mut story = Story::new(&cast, 239, member_bits());
    let (fresh, fresh_creation) = story.create_channel_of_type(0, RoomChannelType::APP, "fresh");
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let jump = story.set_channel_app(1, fresh, app_pin(1, u32::MAX, 1_000), vec![fresh_creation]);
    let first = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![creation]);
    let skip = story.set_channel_app(1, channel, app_pin(2, 3, 1_000), vec![first]);
    let reset = story.set_channel_app(0, channel, app_pin(3, 2, 1_000), vec![first]);
    let evaluator = evaluate(&story.inputs());
    let state = fold(&story);
    for refused in [jump, skip] {
        assert_verdict_matches_fold(
            &evaluator,
            &state,
            refused,
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::AppEpochSkips,
            )),
        );
    }
    for pin in [first, reset] {
        assert_verdict_matches_fold(&evaluator, &state, pin, GovernanceVerdict::Effective);
    }
}

/// HUNT-apps-10/11: an app's mode is fixed for the life of an epoch. A pin of
/// the current epoch that changes it either way is refused; changing it takes
/// a new epoch. A mode this build does not run is still a valid pin.
#[test]
fn a_same_epoch_pin_never_changes_the_mode() {
    let cast = cast();
    let mut story = Story::new(&cast, 238, member_bits());
    let mut room = |name: &str| story.create_channel_of_type(0, RoomChannelType::APP, name);
    let (other_room, other_creation) = room("other");
    let (plain_room, plain_creation) = room("plain");
    let (reset_room, reset_creation) = room("reset");
    let other = story.set_channel_app(
        0,
        other_room,
        mode_app_pin(1, 1, 1_000, 1),
        vec![other_creation],
    );
    let back = story.set_channel_app(0, other_room, app_pin(2, 1, 1_000), vec![other]);
    let plain = story.set_channel_app(0, plain_room, app_pin(1, 1, 1_000), vec![plain_creation]);
    let away = story.set_channel_app(0, plain_room, mode_app_pin(2, 1, 1_000, 1), vec![plain]);
    let first = story.set_channel_app(0, reset_room, app_pin(1, 1, 1_000), vec![reset_creation]);
    let reset = story.set_channel_app(0, reset_room, mode_app_pin(3, 2, 1_000, 1), vec![first]);
    let mut evaluator = evaluate(&story.inputs());
    let changed = GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
        ScopedRejectReason::AppModeChangeDenied,
    ));
    assert_eq!(verdict(&evaluator, other), GovernanceVerdict::Effective);
    assert_eq!(verdict(&evaluator, back), changed);
    assert_eq!(verdict(&evaluator, away), changed);
    assert_eq!(verdict(&evaluator, reset), GovernanceVerdict::Effective);
    let state = evaluator.current_state();
    assert_eq!(state.channel_app(other_room).map(|(id, _)| id), Some(other));
    assert_eq!(state.channel_app(plain_room).map(|(id, _)| id), Some(plain));
    assert_eq!(state.channel_app(reset_room).map(|(id, _)| id), Some(reset));
    assert!(
        state
            .channel_app(reset_room)
            .is_some_and(|(_, pin)| !pin.mode.is_supported())
    );
}

/// HUNT-apps-7: of two concurrent pins (neither had seen the other), the
/// higher state epoch is current, even against a later pin that time alone
/// would make current, so a concurrent upgrade never moves the room back to an
/// earlier epoch. OWNER's two devices pin concurrently: the first resets to
/// epoch 2, the second, later, upgrades epoch 1. The fold agrees
/// (`subject_model_matches_fold` runs app rooms too).
#[test]
fn of_concurrent_pins_the_higher_epoch_is_current() {
    let cast = cast();
    let mut story = Story::new(&cast, 239, member_bits());
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let first = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![creation]);
    let reset = story.set_channel_app(0, channel, app_pin(2, 2, 1_000), vec![first]);
    story.tick();
    let upgrade = story.set_channel_app(1, channel, app_pin(3, 1, 1_000), vec![first]);
    let mut evaluator = evaluate(&story.inputs());
    for pin in [first, reset, upgrade] {
        assert_eq!(verdict(&evaluator, pin), GovernanceVerdict::Effective);
    }
    let state = evaluator.current_state();
    assert_eq!(
        state
            .channel_app(channel)
            .map(|(id, pin)| (id, pin.state_epoch)),
        Some((reset, 2))
    );
}

/// Plan slice S1, found by the mixed property with app rooms (seeds 4 and
/// 11): a pin is judged by the pin it had seen, so a peer that pruned that
/// pin -- a covered setting, prunable once superseded -- judged a later
/// pin differently from one that kept it. A pin in mode 1, then a pin of the
/// same epoch in mode 0 that had seen it (refused). No pin is ever a stub,
/// and a pruning peer judges every record as the keeping one does.
#[test]
fn a_pruning_peer_keeps_the_pins_the_mode_rule_reads() {
    let cast = cast();
    let mut story = Story::new(&cast, 236, member_bits());
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let first = story.set_channel_app(0, channel, mode_app_pin(1, 1, 1_000, 1), vec![creation]);
    let changed = story.set_channel_app(0, channel, app_pin(2, 1, 2_000), vec![first]);
    let inputs = story.inputs();
    let full = evaluate(&inputs);
    let refused = GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
        ScopedRejectReason::AppModeChangeDenied,
    ));
    assert_eq!(verdict(&full, changed), refused);
    let stubs = growth_tests::pruned_first(&full, &inputs, inputs.len());
    for pin in [first, changed] {
        assert!(!stubs.contains_key(&pin), "an app pin was pruned");
    }
    let kept: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    assert_eq!(pruned.verdict(changed), Some(&refused));
    for input in &inputs {
        let id = input.operation.unsigned.operation_id;
        if let Some(judged) = pruned.verdict(id) {
            assert_eq!(Some(judged), full.verdict(id), "{id:?}");
        }
    }
}

/// Plan slice S1: a pin belongs to an app room (channel type 3) and nowhere
/// else. A text or voice channel refuses it, so gen1 and a later build that
/// adds the app-only check cannot judge the same pin differently.
#[test]
fn an_app_pin_is_refused_outside_an_app_room() {
    let cast = cast();
    let mut story = Story::new(&cast, 235, member_bits());
    let pins: Vec<RoomOperationId> = [RoomChannelType::TEXT, RoomChannelType::VOICE]
        .into_iter()
        .map(|channel_type| {
            let (channel, creation) = story.create_channel_of_type(0, channel_type, "plain");
            story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![creation])
        })
        .collect();
    let evaluator = evaluate(&story.inputs());
    for pin in pins {
        assert_eq!(
            verdict(&evaluator, pin),
            GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
                ScopedRejectReason::NotAnAppChannel
            ))
        );
    }
}

/// Plan slice S1: a group's channel structure is fixed by its genesis, so a
/// pin in a group's text channel has no effect there.
#[test]
fn a_group_refuses_an_app_pin() {
    let cast = cast();
    let mut story = Story::new_group(&cast, 236);
    let channel = derive_room_channel_id(&RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: story.room(),
        nonce: [201; 32],
    })
    .unwrap();
    let pin = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![]);
    let evaluator = evaluate(&story.inputs());
    assert_eq!(
        verdict(&evaluator, pin),
        GovernanceVerdict::NoEffect(ScopedRejectReason::GroupStructureFixed)
    );
}

/// Plan slice S1: pin upgrades are a latest-state subject, so the tracker's
/// rebuild of H sequential pins costs roughly linearly, not H² dominance
/// checks. Doubling the pins must not quadruple the work.
#[test]
fn app_pin_upgrades_cost_linear_causal_tests() {
    fn rebuild_tests(pins: u8) -> u64 {
        let cast = cast();
        let mut story = Story::new(&cast, 240 + u64::from(pins), member_bits());
        let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
        let mut previous = creation;
        for index in 0..pins {
            previous = story.set_channel_app(
                0,
                channel,
                app_pin(index + 1, 1, 1_000 + u64::from(index)),
                vec![previous],
            );
        }
        let mut evaluator = evaluate(&story.inputs());
        let before = evaluator.causal_tests();
        let _ = evaluator.current_state();
        evaluator.causal_tests() - before
    }
    let small = rebuild_tests(100);
    let large = rebuild_tests(200);
    assert!(
        large <= 3 * small.max(1),
        "{small} causal tests for 100 pins, {large} for 200"
    );
}

/// Webxdc S6: two `install_app` holders pin the same app room concurrently.
/// Every arrival order makes the same pin current (the owner's, by the
/// conflict order), and a peer that pruned the superseded first pin into
/// its stub agrees with a keeping peer on every verdict and on the pin.
#[test]
fn concurrent_app_pins_converge_and_a_pruned_peer_agrees() {
    let cast = cast();
    let mut story = Story::new(&cast, 237, RoomPermissions::NONE);
    let (member_incarnation, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![creation],
    );
    let role = story.define_role(0, RoomPermissions::INSTALL_APP, vec![]);
    let assign = story.assign(0, role, MEMBER, member_incarnation, vec![role]);
    let first = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![grant]);
    // Both see `first`, neither sees the other.
    let by_owner = story.set_channel_app(0, channel, app_pin(2, 1, 2_000), vec![first]);
    let by_member = story.set_channel_app(2, channel, app_pin(3, 1, 3_000), vec![first]);
    let inputs = story.inputs();
    let mut forward = evaluate(&inputs);
    let mut reversed_inputs = inputs.clone();
    reversed_inputs[1..].reverse();
    let mut reversed = evaluate(&reversed_inputs);
    for pin in [first, by_owner] {
        assert_eq!(
            verdict(&forward, pin),
            GovernanceVerdict::Effective,
            "{pin:?}"
        );
    }
    assert!(verdict(&forward, assign).is_admitted());
    for pin in [first, by_owner, by_member] {
        assert_eq!(forward.verdict(pin), reversed.verdict(pin), "{pin:?}");
    }
    let current = forward
        .current_state()
        .channel_app(channel)
        .map(|(id, _)| id);
    assert_eq!(current, Some(by_owner));
    assert_eq!(
        reversed
            .current_state()
            .channel_app(channel)
            .map(|(id, _)| id),
        current
    );

    let stub = forward.stub(first).expect("the first pin is present");
    let (kept, settled): (Vec<GovernanceInput>, Vec<GovernanceInput>) = inputs
        .into_iter()
        .partition(|input| input.operation.unsigned.operation_id != first);
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(BTreeMap::from([(first, stub)]));
    pruned.insert(kept);
    for pin in [by_owner, by_member] {
        assert_eq!(pruned.verdict(pin), forward.verdict(pin), "{pin:?}");
    }
    assert_eq!(
        pruned
            .current_state()
            .channel_app(channel)
            .map(|(id, app)| (id, app.clone())),
        forward
            .current_state()
            .channel_app(channel)
            .map(|(id, app)| (id, app.clone()))
    );
    let report = pruned.insert(settled);
    assert_eq!(report.refused, vec![(first, GovernanceRefusal::Settled)]);
}

// ---- Soundboard: the Space's sound pack (design 2.3, 3.3) -----------------

/// A party popper, written as an escape so the source stays ASCII.
const PARTY: &str = "\u{1f389}";

fn sound_name(name: &str) -> hub_core::room_scoped_control::RoomSoundName {
    hub_core::room_scoped_control::RoomSoundName::new(name.to_owned()).unwrap()
}

fn sound_emoji(emoji: &str) -> hub_core::room_scoped_control::RoomSoundEmoji {
    hub_core::room_scoped_control::RoomSoundEmoji::new(emoji.to_owned()).unwrap()
}

/// A clip reference naming the blob hash `[blob; 32]`.
fn sound_clip(blob: u8) -> hub_core::room_scoped_control::RoomSoundClipRef {
    hub_core::room_scoped_control::RoomSoundClipRef {
        version: WireVersion::new(),
        format: hub_core::room_scoped_control::RoomSoundFormat::OGG_OPUS,
        blob_hash: [blob; 32],
        bytes: 4_096,
        duration_ms: 1_500,
    }
}

/// The Space checkpoint's sound rows of `state`.
fn space_sound_rows(state: &crate::GovernanceState) -> Vec<Vec<u8>> {
    state
        .canonical_checkpoint_state_entries(None)
        .into_iter()
        .filter(|row| row.first() == Some(&45))
        .collect()
}

/// The ids of the sounds `sounds` yields, in its order.
fn sound_ids<'a>(
    sounds: impl Iterator<Item = &'a crate::ScopedSpaceSound>,
) -> Vec<RoomOperationId> {
    sounds.map(|sound| sound.sound_id).collect()
}

/// Soundboard design 3.3: every sound record needs `manage_sounds`. A member
/// without it is refused, and so is one holding `manage_space`, which does
/// not imply it; a role granting it lets its holder add, rename and remove,
/// and the owner holds it as every assignable bit. The fold agrees.
#[test]
fn sound_records_need_manage_sounds_which_manage_space_does_not_give() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_180, member_bits());
    let (member, third) = join_both(&mut story);
    let space_role = story.define_role(0, RoomPermissions::MANAGE_SPACE, vec![third]);
    let space_assign = story.assign(0, space_role, THIRD, third, vec![space_role]);
    let sound_role = story.define_role(0, RoomPermissions::MANAGE_SOUNDS, vec![space_assign]);
    // MEMBER's second device, before the role reaches MEMBER.
    let refused = story.add_sound(3, "Airhorn", 1, vec![sound_role]);
    let assign = story.assign(0, sound_role, MEMBER, member, vec![sound_role]);
    let space_refused = story.add_sound(4, "Drum", 2, vec![assign]);
    let added = story.add_sound(2, "Cheer", 3, vec![assign]);
    let renamed = story.update_sound(2, added, "Cheers", Some(PARTY), vec![added]);
    let owner_added = story.add_sound(0, "Bell", 4, vec![assign]);
    let owner_renamed = story.update_sound(0, owner_added, "Gong", None, vec![owner_added]);
    let removed = story.remove_sound(2, owner_added, vec![owner_renamed, renamed]);
    let evaluator = assert_order_independent(&story, 1_180);
    let state = fold(&story);
    let denied = GovernanceVerdict::Reject(GovernanceRejectReason::Rule(
        ScopedRejectReason::SoundPermissionDenied,
    ));
    // The oracle judges a device's standing without its causal position, so
    // the add written before the role reached MEMBER is checked against the
    // production evaluator alone.
    assert_eq!(verdict(&evaluator, refused), denied);
    assert_verdict_matches_fold(&evaluator, &state, space_refused, denied);
    for operation in [
        space_role,
        space_assign,
        sound_role,
        assign,
        added,
        renamed,
        owner_added,
        owner_renamed,
        removed,
    ] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    let governance = evaluator.state();
    let third_mask = governance.permission_of(THIRD).expect("THIRD is a member");
    assert!(third_mask.contains(RoomPermissions::MANAGE_SPACE));
    assert!(!third_mask.contains(RoomPermissions::MANAGE_SOUNDS));
    let sound = governance.space_sound(added).expect("the member's sound");
    assert_eq!(sound.name.as_str(), "Cheers");
    assert_eq!(
        sound.emoji.as_ref().map(|emoji| emoji.as_str()),
        Some(PARTY)
    );
    assert_eq!(sound.clip, sound_clip(3), "an update keeps the clip");
    assert_eq!(sound.uploader, MEMBER);
    assert_eq!(governance.space_sound(owner_added), None);
    assert_eq!(sound_ids(governance.space_sounds()), vec![added]);
    assert_eq!(
        governance.space_sounds().collect::<Vec<_>>(),
        state
            .space_sounds()
            .filter(|sound| sound.sound_id != refused)
            .collect::<Vec<_>>(),
        "the fold agrees on every record it judges causally"
    );
}

/// Soundboard design 2.3: a removal is terminal. An update concurrent with
/// it stands but brings nothing back, whichever of the two arrives first;
/// an update that had seen it has no effect. The fold agrees.
#[test]
fn an_update_never_brings_a_removed_sound_back() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_181, member_bits());
    let genesis = story.genesis;
    let added = story.add_sound(0, "Horn", 1, vec![genesis]);
    let removed = story.remove_sound(0, added, vec![added]);
    let concurrent = story.update_sound(1, added, "Concurrent", None, vec![added]);
    let after = story.update_sound(1, added, "After", None, vec![concurrent, removed]);
    let evaluator = assert_order_independent(&story, 1_181);
    let state = fold(&story);
    for operation in [added, removed, concurrent] {
        assert_verdict_matches_fold(&evaluator, &state, operation, GovernanceVerdict::Effective);
    }
    assert_verdict_matches_fold(
        &evaluator,
        &state,
        after,
        no_effect(ScopedRejectReason::SoundRemoved),
    );
    let inputs = story.inputs();
    let position = |id: RoomOperationId| {
        inputs
            .iter()
            .position(|input| input.operation.unsigned.operation_id == id)
            .expect("a story record")
    };
    let mut update_first = inputs.clone();
    update_first.swap(position(removed), position(concurrent));
    for order in [inputs, update_first] {
        let mut evaluator = evaluate(&order);
        assert_eq!(
            verdict(&evaluator, concurrent),
            GovernanceVerdict::Effective
        );
        let governance = evaluator.current_state();
        assert_eq!(governance.space_sound(added), None);
        assert_eq!(governance.space_sounds().count(), 0);
    }
    assert_eq!(state.space_sound(added), None);
}

/// Soundboard design 2.5, the pack bound as a reader rule: every permitted
/// add stands, so a 49th is effective and kept; the playable pack is the 48
/// live sounds of lowest id, and a removal of one of them promotes the 49th.
/// No count is read at judgment, so a peer starting from a checkpoint keeps
/// the same pack. The fold agrees.
#[test]
fn the_playable_pack_is_the_lowest_ids_and_a_removal_promotes_the_next() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_182, member_bits());
    let mut last = story.genesis;
    let mut sounds = Vec::new();
    let pack = hub_core::limits::SPACE_SOUND_PACK_MAX;
    for index in 0..=pack {
        let blob = u8::try_from(index + 1).expect("a small pack");
        last = story.add_sound(0, &format!("Sound {index}"), blob, vec![last]);
        sounds.push(last);
    }
    sounds.sort_unstable();
    let removed = story.remove_sound(0, sounds[0], vec![last]);
    let inputs = story.inputs();
    let mut before = evaluate(&inputs[..inputs.len() - 1]);
    for sound in &sounds {
        assert_eq!(verdict(&before, *sound), GovernanceVerdict::Effective);
    }
    let held = before.current_state();
    assert_eq!(sound_ids(held.space_sounds()), sounds);
    assert_eq!(
        sound_ids(held.playable_space_sounds()),
        sounds[..pack].to_vec(),
        "the 48 lowest ids play"
    );
    let evaluator = assert_order_independent(&story, 1_182);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, removed, GovernanceVerdict::Effective);
    let governance = evaluator.state();
    assert_eq!(sound_ids(governance.space_sounds()), sounds[1..].to_vec());
    assert_eq!(
        sound_ids(governance.playable_space_sounds()),
        sounds[1..].to_vec(),
        "the removal frees a slot and the 49th plays"
    );
    assert_eq!(
        sound_ids(state.playable_space_sounds()),
        sound_ids(governance.playable_space_sounds())
    );
}

/// Soundboard design 2.3: a sound is one latest-state row of the Space
/// checkpoint, carrying its id, uploader, time, name, emoji and clip; a
/// rename rewrites the row, and a removal takes it out.
#[test]
fn a_sound_is_one_latest_state_row_in_the_space_checkpoint() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_183, member_bits());
    let genesis = story.genesis;
    let before = evaluate(&story.inputs())
        .checkpoint_digest_at(story.space(), &[genesis])
        .expect("a checkpoint digest over the genesis");
    let added = story.add_sound(0, "Horn", 9, vec![genesis]);
    let renamed = story.update_sound(0, added, "Fanfare", Some(PARTY), vec![added]);
    let mut evaluator = evaluate(&story.inputs());
    let after = evaluator
        .checkpoint_digest_at(story.space(), &[renamed])
        .expect("a checkpoint digest over the sound");
    assert_eq!(after.state_rows, before.state_rows + 1);
    assert_ne!(after.state_root, before.state_root);
    let created_at_ms = story
        .history()
        .iter()
        .find(|operation| operation.unsigned.operation_id == added)
        .expect("the add")
        .unsigned
        .id_body
        .created_at_ms;
    let sound_rows = space_sound_rows(&evaluator.current_state());
    assert_eq!(sound_rows.len(), 1);
    let mut expected = vec![45];
    expected.extend_from_slice(added.as_bytes());
    expected.extend_from_slice(OWNER.as_bytes());
    expected.extend_from_slice(&created_at_ms.to_be_bytes());
    expected.extend_from_slice(&7_u32.to_be_bytes());
    expected.extend_from_slice(b"Fanfare");
    expected.push(1);
    expected.extend_from_slice(&(PARTY.len() as u32).to_be_bytes());
    expected.extend_from_slice(PARTY.as_bytes());
    let clip = sound_clip(9);
    expected.extend_from_slice(&u32::from(clip.format.code()).to_be_bytes());
    expected.extend_from_slice(&clip.blob_hash);
    expected.extend_from_slice(&clip.bytes.to_be_bytes());
    expected.extend_from_slice(&u32::from(clip.duration_ms).to_be_bytes());
    assert_eq!(sound_rows[0].as_slice(), expected.as_slice());

    let removed = story.remove_sound(0, added, vec![renamed]);
    let mut evaluator = evaluate(&story.inputs());
    let gone = evaluator
        .checkpoint_digest_at(story.space(), &[removed])
        .expect("a checkpoint digest over the removal");
    assert_eq!(gone.state_rows, before.state_rows);
    assert!(space_sound_rows(&evaluator.current_state()).is_empty());
}

/// Soundboard design 2.3: sound records are kept whole, never pruned to a
/// stub, so a peer that pruned the Space's superseded settings and one that
/// kept every record reach the same verdicts, the same pack and the same
/// sound rows.
#[test]
fn a_pruned_peer_keeps_the_same_sounds_as_a_keeping_peer() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_184, member_bits());
    let genesis = story.genesis;
    let first_name = rename_space(&mut story, 0, "First", vec![genesis]);
    let horn = story.add_sound(0, "Horn", 1, vec![first_name]);
    let bell = story.add_sound(0, "Bell", 2, vec![horn]);
    let second_name = rename_space(&mut story, 0, "Second", vec![bell]);
    let renamed = story.update_sound(0, horn, "Fanfare", Some(PARTY), vec![second_name]);
    let removed = story.remove_sound(1, bell, vec![bell]);
    let concurrent = story.update_sound(0, bell, "Late", None, vec![renamed]);
    let third_name = rename_space(&mut story, 0, "Third", vec![concurrent, removed]);
    let inputs = story.inputs();
    for sound_record in [horn, bell, renamed, removed, concurrent] {
        let input = inputs
            .iter()
            .find(|input| input.operation.unsigned.operation_id == sound_record)
            .expect("a sound record");
        let action = decode_room_scoped_control_action(&input.operation).unwrap();
        assert!(
            !crate::governance::replaceable(&action),
            "a sound record is kept whole"
        );
    }
    let mut full = evaluate(&inputs);
    let stubs: BTreeMap<RoomOperationId, crate::GovernanceStub> = [first_name, second_name]
        .into_iter()
        .map(|id| {
            (
                id,
                full.stub(id).expect("a superseded rename is replaceable"),
            )
        })
        .collect();
    let kept: Vec<GovernanceInput> = inputs
        .iter()
        .filter(|input| !stubs.contains_key(&input.operation.unsigned.operation_id))
        .cloned()
        .collect();
    let kept_ids: Vec<RoomOperationId> = kept
        .iter()
        .map(|input| input.operation.unsigned.operation_id)
        .collect();
    let mut pruned = GovernanceEvaluator::new(story.room(), NOW_MS);
    pruned.seed_stubs(stubs);
    let report = pruned.insert(kept);
    assert!(report.refused.is_empty(), "refused {:?}", report.refused);
    for id in kept_ids {
        assert_eq!(pruned.verdict(id), full.verdict(id), "{id:?}");
    }
    assert_eq!(verdict(&pruned, third_name), GovernanceVerdict::Effective);
    let kept_state = full.current_state();
    let pruned_state = pruned.current_state();
    assert_eq!(
        pruned_state.space_sounds().collect::<Vec<_>>(),
        kept_state.space_sounds().collect::<Vec<_>>()
    );
    assert_eq!(sound_ids(pruned_state.space_sounds()), vec![horn]);
    assert_eq!(
        space_sound_rows(&pruned_state),
        space_sound_rows(&kept_state)
    );
    assert_eq!(space_sound_rows(&kept_state).len(), 1);
}

/// "My sounds": a Space that never set the personal sounds setting allows
/// members' own sounds, so no existing Space needs a record. Turned off and
/// then on again, the newest setting stands.
#[test]
fn personal_sounds_are_allowed_until_the_space_turns_them_off() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_185, member_bits());
    let genesis = story.genesis;
    let evaluator = assert_order_independent(&story, 1_185);
    assert!(evaluator.state().personal_sounds_allowed());

    let off = story.set_personal_sounds(0, false, vec![genesis]);
    let evaluator = assert_order_independent(&story, 1_185);
    assert_eq!(verdict(&evaluator, off), GovernanceVerdict::Effective);
    assert!(!evaluator.state().personal_sounds_allowed());

    let on = story.set_personal_sounds(0, true, vec![off]);
    let evaluator = assert_order_independent(&story, 1_185);
    assert_eq!(verdict(&evaluator, on), GovernanceVerdict::Effective);
    assert!(evaluator.state().personal_sounds_allowed());
}

/// "My sounds": the personal sounds setting needs `manage_sounds`, as the
/// sound pack does. A member's without it has no effect and the Space keeps
/// allowing members' own sounds; a member a role grants it to may turn them
/// off. The fold agrees on the records it judges causally.
#[test]
fn the_personal_sounds_setting_needs_manage_sounds() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_186, member_bits());
    let (member, _third) = join_both(&mut story);
    let sound_role = story.define_role(0, RoomPermissions::MANAGE_SOUNDS, vec![member]);
    // MEMBER's second device, before the role reaches MEMBER.
    let early = story.set_personal_sounds(3, false, vec![sound_role]);
    let assign = story.assign(0, sound_role, MEMBER, member, vec![sound_role]);
    let evaluator = assert_order_independent(&story, 1_186);
    // The oracle judges a device's standing without its causal position, so
    // the setting written before the role reached MEMBER is checked against
    // the production evaluator alone.
    assert_eq!(
        verdict(&evaluator, early),
        no_effect(ScopedRejectReason::SoundPermissionDenied)
    );
    assert!(evaluator.state().personal_sounds_allowed());

    let off = story.set_personal_sounds(2, false, vec![assign]);
    let evaluator = assert_order_independent(&story, 1_186);
    let state = fold(&story);
    assert_verdict_matches_fold(&evaluator, &state, off, GovernanceVerdict::Effective);
    assert!(!evaluator.state().personal_sounds_allowed());
}

/// Forward rule (owner 2026-11-26) in a channel's scope: the owner's record of a kind this
/// build does not know (ignorable 100, critical 101) is kept without effect, the channel and
/// its app pin stay as they were, a later pin resting on it takes effect, and every arrival
/// order gives the same verdicts.
#[test]
fn an_unknown_channel_record_is_kept_without_effect_and_the_channel_goes_on() {
    let cast = cast();
    for code in [100_u8, 101] {
        let mut story = Story::new(&cast, 240, member_bits());
        let (channel, creation) = story.create_channel_of_type(0, RoomChannelType::APP, "app");
        let first = story.set_channel_app(0, channel, app_pin(1, 1, 1_000), vec![creation]);
        story.tick();
        let unknown = story.channel_record(0, channel, &unknown_control(code), vec![first]);
        let later = story.set_channel_app(0, channel, app_pin(2, 1, 2_000), vec![unknown]);
        let mut inputs = story.inputs();
        let pin_header = inputs
            .iter()
            .find(|input| input.operation.unsigned.operation_id == first)
            .expect("the first pin's input")
            .header
            .clone();
        inputs.retain(|input| input.operation.unsigned.operation_id != unknown);
        let operation = story
            .history()
            .iter()
            .find(|operation| operation.unsigned.operation_id == unknown)
            .unwrap()
            .clone();
        assert!(matches!(
            decode_room_scoped_control_action(&operation),
            Ok(Action::Unknown(_))
        ));
        inputs.push(GovernanceInput {
            operation: Arc::new(operation),
            header: GovernanceHeader {
                writes: BoundedVec::new(Vec::new()).unwrap(),
                reads: BoundedVec::new(Vec::new()).unwrap(),
                authority: pin_header.authority,
                ext: Default::default(),
            },
        });
        let mut evaluator = evaluate(&inputs);
        assert_eq!(
            verdict(&evaluator, unknown),
            no_effect(ScopedRejectReason::UnknownToThisBuild),
            "code {code}"
        );
        assert_eq!(verdict(&evaluator, first), GovernanceVerdict::Effective);
        assert_eq!(verdict(&evaluator, later), GovernanceVerdict::Effective);
        let state = evaluator.current_state();
        assert_eq!(state.channel_app(channel).map(|(id, _)| id), Some(later));
        let expected = verdicts(&evaluator);
        let mut rng = SplitMix64(240 + u64::from(code));
        for _ in 0..8 {
            assert_eq!(
                verdicts(&evaluate_shuffled(&inputs, &mut rng)),
                expected,
                "code {code}"
            );
        }
    }
}

// ---- 2026-11-29 covers: a channel's cover and the Space's banner ----------

/// A shape-valid cover whose image is told apart by `seed`.
fn test_cover(
    seed: u8,
    focal_x: u8,
    focal_y: u8,
) -> hub_core::room_scoped_control::RoomScopedCover {
    use hub_core::{
        content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES, content_chunk_count},
        ids::{CiphertextBlobHash, RoomBrandingBlobHash, RoomBrandingId},
        room_metadata::{RoomAvatarContentRef, RoomAvatarMediaType},
        room_scoped_control::{RoomScopedCover, RoomScopedSpaceAvatar, RoomScopedSpaceAvatarKey},
    };
    let encoded_bytes = 1_000_u32;
    let chunks = content_chunk_count(u64::from(encoded_bytes)).unwrap();
    RoomScopedCover {
        version: WireVersion::new(),
        image: RoomScopedSpaceAvatar {
            version: WireVersion::new(),
            image: RoomAvatarContentRef {
                version: WireVersion::new(),
                branding_id: RoomBrandingId::from_bytes([seed; 32]),
                blob_hash: RoomBrandingBlobHash::from_bytes([seed; 32]),
                encoded_bytes,
                media_type: RoomAvatarMediaType::JPEG,
                pixel_width: 1_600,
                pixel_height: 400,
            },
            content_key: RoomScopedSpaceAvatarKey::from_bytes([seed; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([seed; 32]),
            ciphertext_bytes: CONTENT_CONTAINER_PREFIX_BYTES as u64
                + u64::from(encoded_bytes)
                + chunks * CONTENT_AEAD_TAG_BYTES as u64,
        },
        focal_x,
        focal_y,
    }
}

/// The latest record carrying the cover decides it -- a new image, a moved
/// focal point, a clear -- another channel setting leaves it, and the fold
/// oracle agrees at each step.
#[test]
fn the_latest_cover_wins_and_a_clear_removes_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_129, member_bits());
    let (channel, creation) = story.create_channel(0);
    let first = story.set_channel_cover(0, channel, Some(test_cover(1, 10, 20)), vec![creation]);
    let mut state = evaluate(&story.inputs());
    let current = state
        .current_state()
        .channel_cover(channel)
        .cloned()
        .unwrap();
    assert_eq!(current.operation_id, first);
    assert_eq!((current.cover.focal_x, current.cover.focal_y), (10, 20));
    let moved = story.set_channel_cover(0, channel, Some(test_cover(1, 90, 50)), vec![first]);
    let mut state = evaluate(&story.inputs());
    let current = state
        .current_state()
        .channel_cover(channel)
        .cloned()
        .unwrap();
    assert_eq!(current.operation_id, moved);
    assert_eq!(current.cover.focal_x, 90);
    story.tick();
    let renamed = story.channel_record(
        0,
        channel,
        &RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
            version: WireVersion::new(),
            name: Some(hub_core::room_channel::RoomChannelName::new("renamed".to_owned()).unwrap()),
            topic: None,
            icon: None,
            ext: Default::default(),
        })
        .unwrap(),
        vec![moved],
    );
    let mut state = evaluate(&story.inputs());
    assert_eq!(
        state
            .current_state()
            .channel_cover(channel)
            .map(|cover| cover.operation_id),
        Some(moved)
    );
    let clear = story.set_channel_cover(0, channel, None, vec![renamed]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert!(state.is_effective(clear));
    assert_eq!(state.channel_cover(channel), None);
    assert_eq!(state.channel_with_cover(moved), None);
}

/// A member who may not manage the channel sets no cover; one who may does,
/// and the owner's later clear undoes it.
#[test]
fn only_a_channel_manager_sets_a_cover_and_the_owner_undoes_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_130, reader_bits());
    let (member_incarnation, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    // A reader of the channel, without `manage_channels`.
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![creation],
    );
    let refused = story.set_channel_cover(2, channel, Some(test_cover(2, 0, 0)), vec![grant]);
    let mut state = evaluate(&story.inputs());
    assert!(!state.current_state().is_effective(refused));
    assert_eq!(state.current_state().channel_cover(channel), None);

    let mut story = Story::new(&cast, 1_131, member_bits());
    let (member_incarnation, _) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![creation],
    );
    let set = story.set_channel_cover(2, channel, Some(test_cover(3, 0, 0)), vec![grant]);
    let mut state = evaluate(&story.inputs());
    assert!(
        state.current_state().is_effective(set),
        "{:?}",
        verdict(&state, set)
    );
    assert_eq!(state.current_state().channel_with_cover(set), Some(channel));
    let undo = story.set_channel_cover(0, channel, None, vec![set]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    assert!(state.is_effective(undo));
    assert_eq!(state.channel_cover(channel), None);
}

/// The banner needs `edit_info` or `manage_space`, like the avatar; the
/// owner replaces a banner a member set, and a clear removes it.
#[test]
fn the_banner_needs_edit_info_and_the_owner_replaces_it() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_132, member_bits());
    let (member_incarnation, _) = join_both(&mut story);
    let refused = story.set_space_banner(2, Some(test_cover(4, 0, 0)), vec![member_incarnation]);
    let mut state = evaluate(&story.inputs());
    assert!(!state.current_state().is_effective(refused));
    assert_eq!(state.current_state().space_banner(), None);

    let mut story = Story::new(
        &cast,
        1_133,
        member_bits().union(RoomPermissions::EDIT_INFO),
    );
    let (member_incarnation, _) = join_both(&mut story);
    let set = story.set_space_banner(2, Some(test_cover(5, 0, 0)), vec![member_incarnation]);
    let mut state = evaluate(&story.inputs());
    assert_eq!(
        state
            .current_state()
            .space_banner()
            .map(|banner| banner.operation_id),
        Some(set)
    );
    let replaced = story.set_space_banner(0, Some(test_cover(6, 50, 50)), vec![set]);
    let mut state = evaluate(&story.inputs());
    assert_eq!(
        state
            .current_state()
            .space_banner()
            .map(|banner| banner.operation_id),
        Some(replaced)
    );
    let clear = story.set_space_banner(0, None, vec![replaced]);
    let mut state = evaluate(&story.inputs());
    assert!(state.current_state().is_effective(clear));
    assert_eq!(state.current_state().space_banner(), None);
}

/// A checkpoint commits a cover in channel row 48 and the banner in Space row
/// 27, each by the record that set it; without one there is no row.
#[test]
fn the_checkpoint_commits_the_cover_and_the_banner_in_their_own_rows() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_134, member_bits());
    let (channel, creation) = story.create_channel(0);
    let mut state = evaluate(&story.inputs());
    let before = state.current_state();
    assert!(
        !before
            .canonical_checkpoint_state_entries(Some(channel))
            .iter()
            .any(|row| row.first() == Some(&48))
    );
    assert!(
        !before
            .canonical_checkpoint_state_entries(None)
            .iter()
            .any(|row| row.first() == Some(&27))
    );
    let cover = story.set_channel_cover(0, channel, Some(test_cover(7, 1, 2)), vec![creation]);
    let genesis = story.genesis;
    let banner = story.set_space_banner(0, Some(test_cover(8, 3, 4)), vec![genesis]);
    let mut state = evaluate(&story.inputs());
    let state = state.current_state();
    let mut expected = vec![48];
    expected.extend_from_slice(channel.as_bytes());
    expected.extend_from_slice(cover.as_bytes());
    assert!(
        state
            .canonical_checkpoint_state_entries(Some(channel))
            .contains(&expected)
    );
    let mut expected = vec![27];
    expected.extend_from_slice(banner.as_bytes());
    assert!(
        state
            .canonical_checkpoint_state_entries(None)
            .contains(&expected)
    );
}

/// 2026-11-30 review: the fold oracle and the subject model judge every
/// cover and banner record alike -- a member without `edit_info` refused the
/// banner, a channel manager's cover, a member without access refused it,
/// the owner's clear -- and fold to the same cover and banner.
#[test]
fn covers_and_banners_match_the_fold() {
    let cast = cast();
    let mut story = Story::new(&cast, 1_135, member_bits());
    let (member_incarnation, third_incarnation) = join_both(&mut story);
    let (channel, creation) = story.create_channel(0);
    let grant = story.grant(
        0,
        channel,
        RoomChannelAccessGrantee::Member {
            account_id: MEMBER,
            membership_operation_id: member_incarnation,
        },
        vec![creation],
    );
    let refused_banner =
        story.set_space_banner(2, Some(test_cover(9, 0, 0)), vec![member_incarnation]);
    let set = story.set_channel_cover(2, channel, Some(test_cover(10, 1, 1)), vec![grant]);
    let no_access = story.set_channel_cover(4, channel, Some(test_cover(11, 2, 2)), vec![creation]);
    let genesis = story.genesis;
    let banner = story.set_space_banner(0, Some(test_cover(12, 3, 3)), vec![genesis]);
    let clear = story.set_channel_cover(0, channel, None, vec![set]);
    let mut mismatches = Vec::new();
    let (compared, ineffective) =
        compare_with_fold("covers", story.room(), story.history(), &mut mismatches);
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
    assert!(
        compared >= 5,
        "compared {compared}, without effect {ineffective}"
    );
    let fold = reduce_scoped_space(story.room(), story.history()).unwrap();
    for refused in [refused_banner, no_access] {
        assert!(
            fold.ineffective_reason(refused)
                .or(fold.rejection_reason(refused))
                .is_some(),
            "the fold gave a refused cover record effect"
        );
    }
    let mut evaluator = evaluate(&story.inputs());
    let model = evaluator.current_state();
    assert_eq!(
        fold.space_banner().map(|banner| banner.operation_id),
        Some(banner)
    );
    assert_eq!(
        model.space_banner().map(|banner| banner.operation_id),
        Some(banner)
    );
    assert_eq!(fold.channel(channel).unwrap().cover, None);
    assert_eq!(model.channel_cover(channel), None);
    assert!(!model.is_effective(refused_banner));
    assert!(!model.is_effective(no_access));
    assert!(model.is_effective(clear));
    let _ = third_incarnation;
}

/// GOV-09: MEMBER accepted the rules and invited THIRD. Later MEMBER leaves and joins again.
/// The old invite is judged under the incarnation it was signed under, so it and THIRD's join
/// through it keep their effect, in every arrival order.
#[test]
fn an_inviters_rejoin_leaves_its_old_invite_and_the_join_through_it() {
    use hub_core::room_onboarding::{RoomOnboardingAcceptedAction, RoomOnboardingSetAction};
    let cast = cast();
    let mut story = Story::new(&cast, 9_701, member_bits());
    let genesis = story.genesis;
    let set = RoomScopedControlAction::onboarding_set(&RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: 1,
        applies_from_ms: 0,
        welcome: BoundedString::new("Welcome".to_owned()).unwrap(),
        rules: BoundedVec::new(Vec::new()).unwrap(),
        questions: BoundedVec::new(Vec::new()).unwrap(),
        self_roles: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let onboarding = story.space_record(0, &set, vec![genesis]);
    let invite_member = story.invite(0, MEMBER, vec![onboarding]);
    let first = story.accept(2, invite_member, vec![invite_member, onboarding]);
    story.tick();
    let accept = RoomScopedControlAction::onboarding_accepted(&RoomOnboardingAcceptedAction {
        version: WireVersion::new(),
        membership_operation_id: first,
        accepted_version: 1,
        ext: Default::default(),
    })
    .unwrap();
    let accepted = story.space_record(2, &accept, Vec::new());
    let invite_third = story.invite(2, THIRD, vec![accepted]);
    let third = story.accept(4, invite_third, vec![invite_third]);
    let before = evaluate(&story.inputs());
    assert_eq!(verdict(&before, invite_third), GovernanceVerdict::Effective);
    assert_eq!(before.membership(THIRD), Some(third));

    // 310 s later (past the skew) MEMBER leaves and joins again.
    story.builder.step += 620_000;
    let left = story.deny(
        2,
        RoomScopedDenialKind::MEMBER_LEFT,
        MEMBER,
        Some(first),
        vec![third],
    );
    let reinvite = story.invite(0, MEMBER, vec![left]);
    let _second = story.accept(2, reinvite, vec![reinvite]);
    let after = assert_order_independent(&story, 9_701);
    assert_eq!(verdict(&after, invite_third), GovernanceVerdict::Effective);
    assert_eq!(after.membership(THIRD), Some(third));
}

/// GOV-05: a member device signs, in one go, a burst of channels for each hour its own Space
/// chain was quiet: a bucket record dated in the past, then a burst dated inside that hour.
/// Bucket records nobody else witnessed open no bucket beyond the first.
#[test]
fn a_quiet_device_cannot_sign_a_burst_per_past_hour_at_once() {
    let cast = cast();
    let mut story = Story::new(&cast, 9_301, member_bits());
    join_both(&mut story);
    let burst = hub_core::limits::ROOM_CHANNEL_CREATION_BURST;
    let window = usize::try_from(hub_core::limits::ROOM_CHANNEL_CREATION_WINDOW_MS).unwrap();
    // Story steps are half milliseconds: one creation every window / burst ms, rounded up.
    let spacing = 2 * (window / burst + 1);
    let hours = 6;
    let mut created = Vec::new();
    for _ in 0..hours {
        let bucket = open_creation_bucket(&mut story, 2);
        for _ in 0..burst {
            story.builder.step += spacing;
            created.push(anchored_creation(&mut story, 2, vec![bucket]));
        }
    }
    // The evaluator's clock is the story's end: all of it arrives as one batch "now".
    let verdicts = verdicts_in_both_orders(&story, &created);
    assert_eq!(created.len(), hours * burst);
    let effective = verdicts
        .iter()
        .filter(|verdict| **verdict == GovernanceVerdict::Effective)
        .count();
    assert!(effective <= 2 * burst, "{effective} channels had effect");
}

/// GOV-07 (ADR 0068): forty checkpoints by forty chains of one account, each over its own
/// frontier and none having seen another, do not cost forty whole replays. Before the fix every
/// one was judged by a replay of its covered past (40 fresh builds); now no verdict reads a root,
/// and the device's own check extends one kept evaluator along the nested frontiers.
#[test]
fn concurrent_checkpoints_over_distinct_frontiers_do_not_each_cost_a_replay() {
    const CHECKPOINTS: usize = 40;
    let mut cast = cast();
    let manifest = cast[2].manifest;
    for seed in 21_u8..21 + CHECKPOINTS as u8 {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: MEMBER,
            manifest,
        });
    }
    let mut story = Story::new(&cast, 9_501, member_bits());
    join_both(&mut story);
    let mut frontiers = Vec::new();
    for index in 0..255 + CHECKPOINTS {
        let mut target = [0xa9; 32];
        target[1] = index as u8;
        target[2] = (index >> 8) as u8;
        let invite = story.invite(0, AccountId::from_bytes(target), vec![]);
        if index >= 255 {
            frontiers.push(invite);
        }
    }
    let drafting = evaluate(&story.inputs());
    let mut written = Vec::new();
    for (offset, frontier) in frontiers.iter().enumerate() {
        let digest = drafting
            .checkpoint_digest_at(story.space(), &[*frontier])
            .unwrap();
        let control = checkpoint_control(&digest, None);
        let (_, id) =
            sign_drafted_checkpoint(&mut story, &drafting, 5 + offset, &control, vec![*frontier]);
        written.push(id);
    }
    let evaluator = evaluate(&story.inputs());
    for id in &written {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    let fresh = evaluator.measurements().digest_fresh_builds as usize;
    assert!(fresh <= 4, "{fresh} fresh digest builds");
    for id in &written {
        assert_eq!(evaluator.verify_checkpoint(*id), Some(true));
    }
}

/// The records `checkpoints` checkpoints over as many frontiers cost every member to judge
/// and check, none of the frontiers containing another: a shared history of 255 invites,
/// then one record on each of `checkpoints` sibling device chains of one account, and on
/// each chain a checkpoint over the history and that chain's record only. Returns the
/// stored records and the measurements.
fn antichain_checkpoint_cost(
    checkpoints: usize,
) -> (usize, crate::governance::GovernanceMeasurement) {
    let mut cast = cast();
    let manifest = cast[2].manifest;
    for seed in 0..checkpoints {
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(101 + seed as u8)).unwrap(),
            account: MEMBER,
            manifest,
        });
    }
    let mut story = Story::new(&cast, 9_601, member_bits());
    join_both(&mut story);
    let mut last = story.genesis;
    for index in 0..255_usize {
        let mut target = [0xab; 32];
        target[1] = index as u8;
        last = story.invite(0, AccountId::from_bytes(target), vec![]);
    }
    let mut leaves = Vec::new();
    for offset in 0..checkpoints {
        let mut target = [0xac; 32];
        target[1] = offset as u8;
        leaves.push(story.invite(5 + offset, AccountId::from_bytes(target), vec![last]));
    }
    let drafting = evaluate(&story.inputs());
    let mut written = Vec::new();
    for (offset, leaf) in leaves.iter().enumerate() {
        let digest = drafting
            .checkpoint_digest_at_naming(story.space(), &[*leaf], None)
            .unwrap();
        let control = checkpoint_control(&digest, None);
        let (_, id) =
            sign_drafted_checkpoint(&mut story, &drafting, 5 + offset, &control, vec![*leaf]);
        written.push(id);
    }
    let inputs = story.inputs();
    let evaluator = evaluate(&inputs);
    for id in &written {
        assert_eq!(verdict(&evaluator, *id), GovernanceVerdict::Effective);
    }
    (inputs.len(), evaluator.measurements())
}

/// GOV-07 cost scaling (ADR 0068): K checkpoints over K frontiers none of which contains
/// another cost every member a bounded number of replayed records, at most twice the
/// records it stores, whatever K. Before the fix each was judged by its own replay, so the
/// replayed records grew as K x history.
#[test]
fn checkpoint_replay_cost_is_linear_in_history_whatever_the_checkpoints() {
    let _oracles = without_oracles();
    let mut rows = Vec::new();
    for checkpoints in [10, 20, 40] {
        let (stored, measured) = antichain_checkpoint_cost(checkpoints);
        let replayed = measured.digest_replayed_records + measured.digest_extended_records;
        println!(
            "K={checkpoints}: stored {stored}, fresh builds {}, replayed records {}, extended records {}, coverage walks {} visiting {}",
            measured.digest_fresh_builds,
            measured.digest_replayed_records,
            measured.digest_extended_records,
            measured.coverage_walks,
            measured.coverage_walk_visits,
        );
        assert!(
            replayed <= 2 * stored as u64,
            "K={checkpoints}: {replayed} records replayed for {stored} stored"
        );
        rows.push((checkpoints, stored, replayed));
    }
    // Doubling K adds K records to the history; the replay work stays within the same
    // bound instead of doubling with K.
    let (_, _, first) = rows[0];
    let (_, _, last) = rows[rows.len() - 1];
    assert!(
        last <= 2 * first,
        "replayed {first} at K=10 but {last} at K=40"
    );
}
