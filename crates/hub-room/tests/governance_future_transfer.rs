//! Review R2-01: a record that cannot have effect yet -- dated ahead of the
//! clock, or resting on a record that is not admitted -- takes no part in a
//! race of competing records, so it never voids the one with effect and
//! hands back what that one took. Once its time comes it is judged like any
//! other, the same whatever the arrival order.
use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    ids::{AccountId, ManifestId, RoomId, RoomOperationId},
    room::RoomName,
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        RoomOwnershipTransferredAction, RoomScopedControlAction, RoomScopedGenesisIdBody,
        RoomSpaceCreatedAction, RoomSpaceCreatedKind, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, SpaceKind, default_room_target_invite_expiry,
        derive_room_scoped_room_id,
    },
    room_scoped_governance::GovernanceRecord,
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, verify_room_scoped_operation_signature};
use hub_room::{
    FUTURE_DATED_MS, GovernanceDraft, GovernanceEvaluator, GovernanceInput, GovernanceVerdict,
    GovernanceWait, ScopedRejectReason,
};

const OWNER: AccountId = AccountId::from_bytes([1; 32]);
const MEMBER: AccountId = AccountId::from_bytes([2; 32]);
const NOW: u64 = 1_000_000;
/// When the records dated ahead in these tests fall due: past the skew the
/// clock allows, well inside the invite's lifetime.
const DUE: u64 = NOW + 10 * FUTURE_DATED_MS;

fn scope(room: RoomId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        version: WireVersion::new(),
        kind: RoomScopeKind::SPACE_GOVERNANCE,
        room_id: room,
        channel_id: None,
        subject_account_id: None,
        authority_grant_id: None,
    }
}

/// One Space's history as its founder and a member sign it, with an
/// evaluator holding it that drafts each next record's header.
struct Space {
    owner: DeviceKeyBundle,
    member: DeviceKeyBundle,
    room: RoomId,
    drafts: GovernanceEvaluator,
    history: Vec<SignedRoomScopedOperation>,
    invite: RoomOperationId,
}

impl Space {
    /// A Space with its genesis and an invite of MEMBER.
    fn founded() -> Self {
        let owner = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let member = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let genesis_body = RoomScopedGenesisIdBody {
            version: WireVersion::new(),
            space_kind: SpaceKind::SPACE,
            group_channels: None,
            creator_account_id: OWNER,
            creator_device_id: owner.device_id(),
            creator_device_generation: owner.generation(),
            nonce: [9; 32],
        };
        let room = derive_room_scoped_room_id(&genesis_body).unwrap();
        let mut space = Self {
            owner,
            member,
            room,
            drafts: GovernanceEvaluator::new(room, NOW),
            history: Vec::new(),
            invite: RoomOperationId::from_bytes([0; 32]),
        };
        let genesis = space.sign(
            &space.owner,
            OWNER,
            1,
            None,
            vec![],
            100,
            RoomScopedControlAction::space_created(&RoomSpaceCreatedAction {
                version: WireVersion::new(),
                kind: RoomSpaceCreatedKind::GENESIS,
                genesis: genesis_body,
                name: RoomName::new("Review".to_owned()).unwrap(),
                default_member_permissions: RoomPermissions::VIEW_CHANNEL
                    .union(RoomPermissions::SEND_MESSAGE),
                ext: Default::default(),
            })
            .unwrap(),
        );
        let genesis_id = space.add(genesis);
        assert_eq!(
            space.drafts.verdict(genesis_id),
            Some(&GovernanceVerdict::Effective)
        );
        let invite = space.sign(
            &space.owner,
            OWNER,
            2,
            Some(genesis_id),
            vec![genesis_id],
            200,
            RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: MEMBER,
                invite_nonce: [10; 32],
                expires_at_ms: default_room_target_invite_expiry(200).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
        );
        space.invite = space.add(invite);
        space
    }

    /// [`Space::founded`], joined by MEMBER. Returns its membership.
    fn joined() -> (Self, RoomOperationId) {
        let mut space = Self::founded();
        let acceptance = space.acceptance(11, 300);
        let membership = space.add(acceptance);
        assert_eq!(
            space.drafts.verdict(membership),
            Some(&GovernanceVerdict::Effective)
        );
        (space, membership)
    }

    /// A record signed by `device` of `account`, its header drafted against
    /// the history so far.
    #[allow(clippy::too_many_arguments)]
    fn sign(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        sequence: u64,
        previous: Option<RoomOperationId>,
        parents: Vec<RoomOperationId>,
        at: u64,
        control: RoomScopedControlAction,
    ) -> SignedRoomScopedOperation {
        let scope = scope(self.room);
        let action = control.decode().unwrap();
        let header = self
            .drafts
            .draft_header(&GovernanceDraft {
                scope,
                author_account_id: account,
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                author_seq: sequence,
                action: &action,
            })
            .unwrap();
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope,
            author_account_id: account,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([account.as_bytes()[0] + 10; 32]),
            author_seq: sequence,
            previous_operation_id: previous,
            causal_parents: BoundedVec::new(parents).unwrap(),
            authority: RoomScopedOperationAuthority {
                space_proof: RoomScopeProofReference {
                    scope,
                    generation: RoomScopeGenerationIdBody {
                        version: WireVersion::new(),
                        scope_id: derive_room_scope_id(&scope).unwrap(),
                        frontier_commitment: [7; 32],
                    },
                },
                channel_proof: None,
                authorizing_grant: RoomScopedGrantReference {
                    kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                    operation_id: None,
                },
            },
            created_at_ms: at,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(
                encode_canonical_body(&GovernanceRecord {
                    header,
                    action: control,
                })
                .unwrap(),
            )
            .unwrap(),
        };
        let operation = device
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap();
        verify_room_scoped_operation_signature(device.signing_key().public_key(), &operation)
            .unwrap();
        operation
    }

    /// Adds `operation` to the history, and to the drafting evaluator.
    fn add(&mut self, operation: SignedRoomScopedOperation) -> RoomOperationId {
        let id = insert(&mut self.drafts, operation.clone());
        self.history.push(operation);
        id
    }

    /// MEMBER's acceptance of the invite at its chain's first position,
    /// through a join request with `nonce`, signed at `at`.
    fn acceptance(&self, nonce: u8, at: u64) -> SignedRoomScopedOperation {
        let request = self
            .member
            .sign_room_target_join_request(RoomTargetJoinRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                room_id: self.room,
                invite_operation_id: self.invite,
                requester_account_id: MEMBER,
                requester_device_id: self.member.device_id(),
                requester_device_generation: self.member.generation(),
                requester_manifest_id: ManifestId::from_bytes([12; 32]),
                request_nonce: [nonce; 32],
                requested_at_ms: 300,
            })
            .unwrap();
        self.sign(
            &self.member,
            MEMBER,
            1,
            None,
            vec![self.invite],
            at,
            RoomScopedControlAction::target_invite_accepted(&RoomTargetInviteAcceptanceAction {
                version: WireVersion::new(),
                invite_operation_id: self.invite,
                target_account_id: MEMBER,
                request,
                ext: Default::default(),
            })
            .unwrap(),
        )
    }

    /// The founder's transfer of the Space to MEMBER's `membership`, at its
    /// chain's third position: two of these are forks of one chain at one
    /// position, each naming the genuine prior ownership.
    fn transfer(
        &self,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
        at: u64,
    ) -> SignedRoomScopedOperation {
        self.sign(
            &self.owner,
            OWNER,
            3,
            Some(self.invite),
            parents,
            at,
            RoomScopedControlAction::ownership_transferred(&RoomOwnershipTransferredAction {
                version: WireVersion::new(),
                new_owner_account_id: MEMBER,
                new_owner_membership_operation_id: membership,
                ext: Default::default(),
            })
            .unwrap(),
        )
    }
}

fn insert(
    evaluator: &mut GovernanceEvaluator,
    operation: SignedRoomScopedOperation,
) -> RoomOperationId {
    let id = operation.unsigned.operation_id;
    let report = evaluator.insert(vec![
        GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
    ]);
    assert!(
        report.refused.is_empty(),
        "fixture must be structurally admitted: {:?}",
        report.refused
    );
    id
}

/// A fresh evaluator at `now` holding `operations`, inserted one at a time
/// in the order given.
fn evaluate<'a>(
    room: RoomId,
    now: u64,
    operations: impl IntoIterator<Item = &'a SignedRoomScopedOperation>,
) -> GovernanceEvaluator {
    let mut evaluator = GovernanceEvaluator::new(room, now);
    for operation in operations {
        insert(&mut evaluator, operation.clone());
    }
    evaluator
}

fn verdicts(evaluator: &GovernanceEvaluator) -> Vec<(RoomOperationId, GovernanceVerdict)> {
    evaluator
        .verdicts()
        .map(|(operation_id, verdict)| (operation_id, verdict.clone()))
        .collect()
}

fn verdict(evaluator: &GovernanceEvaluator, operation_id: RoomOperationId) -> GovernanceVerdict {
    evaluator
        .verdict(operation_id)
        .cloned()
        .expect("every record of the history is stored")
}

#[test]
fn future_dated_transfer_must_not_restore_the_previous_owner() {
    let (mut space, membership) = Space::joined();
    // Both records name the genuine prior ownership. The second is a signed fork
    // made from the same pre-transfer state, not a forged identity or header.
    let legitimate = space.transfer(membership, vec![membership], 400);
    let future = space.transfer(membership, vec![membership], NOW + 1_000_000_000_000);
    let legitimate_id = space.add(legitimate);
    assert_eq!(space.drafts.owner(), Some(MEMBER));
    assert_eq!(
        space.drafts.verdict(legitimate_id),
        Some(&GovernanceVerdict::Effective)
    );
    let future_id = space.add(future);
    assert_eq!(
        space.drafts.verdict(future_id),
        Some(&GovernanceVerdict::Pending(GovernanceWait::FutureDated))
    );
    assert_eq!(
        space.drafts.owner(),
        Some(MEMBER),
        "a pending future transfer must not resurrect the founder's owner privileges"
    );
    assert_eq!(
        space.drafts.verdict(legitimate_id),
        Some(&GovernanceVerdict::Effective)
    );
}

/// Once the clock reaches a future-dated fork of the transfer, the fork
/// races the transfer as any concurrent one does, and the conflict order
/// picks it for its later time: two evaluators fed the records in opposite
/// orders whose clocks move to its date, and one that is past it from the
/// start, reach the same verdicts.
#[test]
fn a_future_transfer_once_due_is_judged_in_every_order() {
    let (mut space, membership) = Space::joined();
    let legitimate = space.transfer(membership, vec![membership], 400);
    let future = space.transfer(membership, vec![membership], DUE);
    let legitimate_id = legitimate.unsigned.operation_id;
    let future_id = future.unsigned.operation_id;
    space.history.extend([legitimate, future]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, future_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert_eq!(evaluator.owner(), Some(MEMBER));
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    let changed = forward.set_now(DUE);
    assert!(changed.contains(&future_id) && changed.contains(&legitimate_id));
    backward.set_now(DUE);
    let fresh = evaluate(space.room, DUE, &space.history);
    for evaluator in [&forward, &backward, &fresh] {
        assert_eq!(verdict(evaluator, future_id), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::NoEffect(ScopedRejectReason::ConcurrentOwnershipTransfer)
        );
        assert_eq!(evaluator.owner(), Some(MEMBER));
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
    assert_eq!(verdicts(&forward), verdicts(&fresh));
}

/// A fork of the transfer resting on a record that is not admitted -- one
/// the founder's other device dated ahead -- waits for it, and takes no part
/// in the race meanwhile, in either arrival order; once that record is due,
/// the fork races as any concurrent transfer.
#[test]
fn a_transfer_waiting_for_a_parent_does_not_race() {
    let (mut space, membership) = Space::joined();
    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let waiting = space.sign(
        &second,
        OWNER,
        1,
        None,
        vec![membership],
        DUE,
        RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
            version: WireVersion::new(),
            target_account_id: MEMBER,
            invite_nonce: [13; 32],
            expires_at_ms: default_room_target_invite_expiry(DUE).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
    );
    let waiting_id = space.add(waiting);
    assert_eq!(
        verdict(&space.drafts, waiting_id),
        GovernanceVerdict::Pending(GovernanceWait::FutureDated)
    );
    let legitimate = space.transfer(membership, vec![membership], 400);
    // Causal parents are a strictly ascending id set.
    let mut parents = vec![membership, waiting_id];
    parents.sort_unstable();
    let resting = space.transfer(membership, parents, 401);
    let legitimate_id = legitimate.unsigned.operation_id;
    let resting_id = resting.unsigned.operation_id;
    space.history.extend([legitimate, resting]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, resting_id),
            GovernanceVerdict::Pending(GovernanceWait::Dependency)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert_eq!(
            evaluator.owner(),
            Some(MEMBER),
            "a transfer waiting for a parent must not resurrect the founder's owner privileges"
        );
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    for evaluator in [&forward, &backward] {
        assert!(verdict(evaluator, waiting_id).is_admitted());
        assert_eq!(verdict(evaluator, resting_id), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::NoEffect(ScopedRejectReason::ConcurrentOwnershipTransfer)
        );
        assert_eq!(evaluator.owner(), Some(MEMBER));
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}

/// The same race for an invite: a future-dated fork of the member's
/// acceptance does not void the acceptance with effect, so the member stays
/// one while the fork waits; once it is due, the conflict order picks the
/// fork, the same in either arrival order.
#[test]
fn a_future_acceptance_does_not_void_a_concurrent_one() {
    let mut space = Space::founded();
    let accepted = space.acceptance(11, 300);
    let future = space.acceptance(21, DUE);
    let accepted_id = accepted.unsigned.operation_id;
    let future_id = future.unsigned.operation_id;
    space.history.extend([accepted, future]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, future_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, accepted_id),
            GovernanceVerdict::Effective
        );
        assert_eq!(
            evaluator.membership(MEMBER),
            Some(accepted_id),
            "a pending future acceptance must not end the member's join"
        );
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    for evaluator in [&forward, &backward] {
        assert_eq!(verdict(evaluator, future_id), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(evaluator, accepted_id),
            GovernanceVerdict::NoEffect(ScopedRejectReason::TargetInviteAlreadyAccepted)
        );
        assert_eq!(evaluator.membership(MEMBER), Some(future_id));
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}
