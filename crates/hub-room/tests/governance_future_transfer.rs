//! Reviews R2-01 and S9: a record that cannot have effect -- dated ahead of
//! the clock, resting on a record that is not admitted, or signed without
//! the right it needs -- takes no part in a race of competing records, so
//! it never voids the one with effect: an ownership acceptance (or, once
//! due, disputes it: ADR 0063), an invite acceptance, or the
//! creation of a channel or category whose id any member may copy. Once
//! its time comes it is judged like any other, the same whatever the
//! arrival order.
use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    fractional_index::OrderKey,
    ids::{AccountId, ManifestId, RoomCategoryId, RoomChannelId, RoomId, RoomOperationId},
    room::RoomName,
    room_category::{RoomCategoryIdBody, derive_room_category_id},
    room_channel::RoomChannelName,
    room_document::{RoomChannelIdBody, derive_room_channel_id},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::{RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_control::{
        RoomCategoryCreatedAction, RoomCategoryCreatedKind, RoomChannelCreatedAction,
        RoomChannelCreatedKind, RoomChannelType, RoomOwnershipAcceptedAction,
        RoomOwnershipOfferedAction, RoomScopedControlAction, RoomScopedGenesisIdBody,
        RoomSpaceCreatedAction, RoomSpaceCreatedKind, RoomTargetInviteAcceptanceAction,
        RoomTargetInviteAction, SpaceKind, default_room_target_invite_expiry,
        derive_room_scoped_room_id,
    },
    room_scoped_governance::GovernanceRecord,
    room_scoped_operation::{
        RoomScopeProofReference, RoomScopedAnchor, RoomScopedGrantKind, RoomScopedGrantReference,
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_target_join::RoomTargetJoinRequestUnsigned,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, verify_room_scoped_operation_signature};
use hub_room::{
    FUTURE_DATED_MS, GovernanceDraft, GovernanceEvaluator, GovernanceInput, GovernanceRejectReason,
    GovernanceVerdict, GovernanceWait, ScopedRejectReason,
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

    /// A Space-scope record signed by `device` of `account`, its header
    /// drafted against the history so far.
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
        self.sign_in(
            scope(self.room),
            device,
            account,
            sequence,
            previous,
            parents,
            at,
            control,
        )
    }

    /// [`Space::sign`] in `scope`, under the Space's proof.
    #[allow(clippy::too_many_arguments)]
    fn sign_in(
        &self,
        scope: RoomScopeIdBody,
        device: &DeviceKeyBundle,
        account: AccountId,
        sequence: u64,
        previous: Option<RoomOperationId>,
        parents: Vec<RoomOperationId>,
        at: u64,
        control: RoomScopedControlAction,
    ) -> SignedRoomScopedOperation {
        let space = self::scope(self.room);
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
                    scope: space,
                    generation: RoomScopeGenerationIdBody {
                        version: WireVersion::new(),
                        scope_id: derive_room_scope_id(&space).unwrap(),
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

    /// The founder's offer of the Space to MEMBER's `membership`, at its
    /// chain's third position (ADR 0063).
    fn offer(&self, membership: RoomOperationId, at: u64) -> SignedRoomScopedOperation {
        self.sign(
            &self.owner,
            OWNER,
            3,
            Some(self.invite),
            vec![membership],
            at,
            RoomScopedControlAction::ownership_offered(&RoomOwnershipOfferedAction {
                version: WireVersion::new(),
                new_owner_account_id: MEMBER,
                new_owner_membership_operation_id: membership,
                account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap(),
        )
    }

    /// MEMBER's acceptance of `offer`, at its chain's second position after
    /// `membership`: two of these are forks of one chain at one position,
    /// each naming the genuine offer.
    fn acceptance_of(
        &self,
        offer: RoomOperationId,
        membership: RoomOperationId,
        parents: Vec<RoomOperationId>,
        at: u64,
    ) -> SignedRoomScopedOperation {
        self.sign(
            &self.member,
            MEMBER,
            2,
            Some(membership),
            parents,
            at,
            RoomScopedControlAction::ownership_accepted(&RoomOwnershipAcceptedAction {
                version: WireVersion::new(),
                offer_operation_id: offer,
                account_signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            })
            .unwrap(),
        )
    }

    /// `device`'s creation of the channel `channel`, named `name`: the first
    /// record of its chain in the channel's scope, signed at `at` and
    /// anchored at the Space's genesis (P-SPACE-AUTHZ section 1).
    fn channel_creation(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        channel: RoomChannelIdBody,
        name: &str,
        at: u64,
    ) -> SignedRoomScopedOperation {
        let channel_id = derive_room_channel_id(&channel).unwrap();
        self.sign_in(
            channel_scope(self.room, channel_id),
            device,
            account,
            1,
            None,
            vec![],
            at,
            RoomScopedControlAction::channel_created(&RoomChannelCreatedAction {
                version: WireVersion::new(),
                kind: RoomChannelCreatedKind::GENESIS,
                channel_type: RoomChannelType::TEXT,
                channel,
                name: RoomChannelName::new(name.to_owned()).unwrap(),
                icon: None,
                ext: Default::default(),
            })
            .unwrap()
            .anchored(RoomScopedAnchor {
                space: BoundedVec::new(vec![self.history[0].unsigned.operation_id]).unwrap(),
                channel: BoundedVec::new(Vec::new()).unwrap(),
            }),
        )
    }

    /// `device`'s creation of the category `category`, named `name`, at
    /// `sequence` after `previous` on its chain, signed at `at`.
    #[allow(clippy::too_many_arguments)]
    fn category_creation(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        sequence: u64,
        previous: RoomOperationId,
        parents: Vec<RoomOperationId>,
        category: RoomCategoryIdBody,
        name: &str,
        at: u64,
    ) -> SignedRoomScopedOperation {
        self.sign(
            device,
            account,
            sequence,
            Some(previous),
            parents,
            at,
            RoomScopedControlAction::category_created(&RoomCategoryCreatedAction {
                version: WireVersion::new(),
                kind: RoomCategoryCreatedKind::GENESIS,
                category,
                name: RoomChannelName::new(name.to_owned()).unwrap(),
                order_key: OrderKey::first(),
                ext: Default::default(),
            })
            .unwrap(),
        )
    }
}

fn channel_scope(room: RoomId, channel: RoomChannelId) -> RoomScopeIdBody {
    RoomScopeIdBody {
        kind: RoomScopeKind::CHANNEL_AUTHORITY,
        channel_id: Some(channel),
        ..scope(room)
    }
}

/// A creation and a rival of it the creation race ranks first: of 64
/// records each of `legitimate` and `rival` makes, named apart, the
/// creation with the highest id and the rival with the lowest. The names
/// are part of each record's id body, so the rival's id is lower but for a
/// chance of about 2^-64.
fn ranked(
    legitimate: impl Fn(&str) -> SignedRoomScopedOperation,
    rival: impl Fn(&str) -> SignedRoomScopedOperation,
) -> (SignedRoomScopedOperation, SignedRoomScopedOperation) {
    let id = |operation: &SignedRoomScopedOperation| operation.unsigned.operation_id;
    let legitimate = (0..64)
        .map(|attempt| legitimate(&format!("general {attempt}")))
        .max_by_key(id)
        .expect("64 creations");
    let rival = (0..64)
        .map(|attempt| rival(&format!("rival {attempt}")))
        .min_by_key(id)
        .expect("64 rivals");
    assert!(
        id(&rival) < id(&legitimate),
        "the rival ranks first in the creation race"
    );
    (legitimate, rival)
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
fn future_dated_acceptance_must_not_restore_the_previous_owner() {
    let (mut space, membership) = Space::joined();
    let offer = space.offer(membership, 350);
    let offer_id = space.add(offer);
    // Both acceptances name the genuine offer. The second is a signed fork
    // made from the same state, not a forged identity or header.
    let legitimate = space.acceptance_of(offer_id, membership, vec![offer_id], 400);
    let future = space.acceptance_of(
        offer_id,
        membership,
        vec![offer_id],
        NOW + 1_000_000_000_000,
    );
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
        "a pending future acceptance must not resurrect the founder's owner privileges"
    );
    assert_eq!(
        space.drafts.verdict(legitimate_id),
        Some(&GovernanceVerdict::Effective)
    );
}

/// ADR 0063 test T3: once the clock reaches a future-dated fork of the
/// acceptance, the two stand and neither had seen the other, so ownership is
/// disputed: neither has effect, the Space has no owner, and the founder
/// does not get it back. Two evaluators fed the records in opposite orders
/// whose clocks move to its date, and one that is past it from the start,
/// reach the same verdicts.
#[test]
fn a_future_acceptance_once_due_disputes_the_handover_in_every_order() {
    let (mut space, membership) = Space::joined();
    let offer = space.offer(membership, 350);
    let offer_id = space.add(offer);
    let legitimate = space.acceptance_of(offer_id, membership, vec![offer_id], 400);
    let future = space.acceptance_of(offer_id, membership, vec![offer_id], DUE);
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
        for acceptance in [future_id, legitimate_id] {
            assert_eq!(
                verdict(evaluator, acceptance),
                GovernanceVerdict::NoEffect(ScopedRejectReason::OwnershipDisputed)
            );
        }
        assert_eq!(evaluator.owner(), None);
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
    assert_eq!(verdicts(&forward), verdicts(&fresh));
}

/// A fork of the acceptance resting on a record that is not admitted -- one
/// MEMBER's other device dated ahead, and so dated ahead itself (ADR 0062
/// R4) -- waits, and takes no part in the race meanwhile, in either arrival
/// order; once that record is due, the fork disputes the handover as any
/// concurrent acceptance does.
#[test]
fn an_acceptance_waiting_for_a_parent_does_not_race() {
    let (mut space, membership) = Space::joined();
    let offer = space.offer(membership, 350);
    let offer_id = space.add(offer);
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
    let legitimate = space.acceptance_of(offer_id, membership, vec![offer_id], 400);
    // Causal parents are a strictly ascending id set.
    let mut parents = vec![offer_id, waiting_id];
    parents.sort_unstable();
    // ADR 0062 R4: a record is never dated before a parent it names.
    let resting = space.acceptance_of(offer_id, membership, parents, DUE + 1);
    let legitimate_id = legitimate.unsigned.operation_id;
    let resting_id = resting.unsigned.operation_id;
    space.history.extend([legitimate, resting]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, resting_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert_eq!(
            evaluator.owner(),
            Some(MEMBER),
            "an acceptance waiting for a parent must not resurrect the founder's owner privileges"
        );
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    for evaluator in [&forward, &backward] {
        assert!(verdict(evaluator, waiting_id).is_admitted());
        for acceptance in [resting_id, legitimate_id] {
            assert_eq!(
                verdict(evaluator, acceptance),
                GovernanceVerdict::NoEffect(ScopedRejectReason::OwnershipDisputed)
            );
        }
        assert_eq!(evaluator.owner(), None);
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

fn rejected(reason: ScopedRejectReason) -> GovernanceVerdict {
    GovernanceVerdict::Reject(GovernanceRejectReason::Rule(reason))
}

/// The channel the founder creates in the scenarios below.
fn general(room: RoomId) -> (RoomChannelIdBody, RoomChannelId) {
    let body = RoomChannelIdBody {
        version: WireVersion::new(),
        room_id: room,
        nonce: [30; 32],
    };
    (body, derive_room_channel_id(&body).unwrap())
}

/// Review S9: a member without the right to create channels copies the
/// founder's channel into a creation dated ahead, ranked first by its id.
/// While it waits, and once it is due and refused, the founder's channel
/// stays, in either arrival order.
#[test]
fn a_future_channel_rival_from_a_member_never_hides_the_channel() {
    let (mut space, _) = Space::joined();
    let (body, channel) = general(space.room);
    let (legitimate, rival) = ranked(
        |name| space.channel_creation(&space.owner, OWNER, body, name, 400),
        |name| space.channel_creation(&space.member, MEMBER, body, name, DUE),
    );
    let legitimate_id = legitimate.unsigned.operation_id;
    let rival_id = rival.unsigned.operation_id;
    space.history.extend([legitimate, rival]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective,
            "a pending rival must not hide the channel"
        );
        assert!(evaluator.state().channel(channel).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            rejected(ScopedRejectReason::ChannelCreatePermissionDenied)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert!(evaluator.state().channel(channel).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}

/// Review S9: a member's copy of the founder's channel, due now and ranked
/// first by its id, is refused for want of the right to create channels and
/// never competes, in either arrival order.
#[test]
fn a_channel_rival_without_the_right_to_create_never_competes() {
    let (mut space, _) = Space::joined();
    let (body, channel) = general(space.room);
    let (legitimate, rival) = ranked(
        |name| space.channel_creation(&space.owner, OWNER, body, name, 400),
        |name| space.channel_creation(&space.member, MEMBER, body, name, 401),
    );
    let legitimate_id = legitimate.unsigned.operation_id;
    let rival_id = rival.unsigned.operation_id;
    space.history.extend([legitimate, rival]);

    let forward = evaluate(space.room, NOW, &space.history);
    let backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            rejected(ScopedRejectReason::ChannelCreatePermissionDenied)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert!(evaluator.state().channel(channel).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}

/// Two creations of one channel by the founder's two devices, both allowed:
/// the lower id stands and the other is refused as a duplicate, in either
/// arrival order.
#[test]
fn concurrent_channel_creations_keep_the_lower_id_in_every_order() {
    let (mut space, _) = Space::joined();
    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let (body, channel) = general(space.room);
    let first = space.channel_creation(&space.owner, OWNER, body, "general", 400);
    let other = space.channel_creation(&second, OWNER, body, "general", 401);
    let (lower, higher) = if first.unsigned.operation_id < other.unsigned.operation_id {
        (first.unsigned.operation_id, other.unsigned.operation_id)
    } else {
        (other.unsigned.operation_id, first.unsigned.operation_id)
    };
    space.history.extend([first, other]);

    let forward = evaluate(space.room, NOW, &space.history);
    let backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(verdict(evaluator, lower), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(evaluator, higher),
            rejected(ScopedRejectReason::ChannelAlreadyExists)
        );
        assert!(evaluator.state().channel(channel).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}

/// An allowed creation of the founder's channel from its other device,
/// dated ahead and ranked first by its id, leaves the founder's creation
/// standing while it waits; once it is due it takes the channel, the same in
/// either arrival order and from scratch.
#[test]
fn a_future_allowed_channel_rival_takes_the_channel_once_due() {
    let (mut space, _) = Space::joined();
    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let (body, channel) = general(space.room);
    let (legitimate, rival) = ranked(
        |name| space.channel_creation(&space.owner, OWNER, body, name, 400),
        |name| space.channel_creation(&second, OWNER, body, name, DUE),
    );
    let legitimate_id = legitimate.unsigned.operation_id;
    let rival_id = rival.unsigned.operation_id;
    space.history.extend([legitimate, rival]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    let fresh = evaluate(space.room, DUE, &space.history);
    for evaluator in [&forward, &backward, &fresh] {
        assert_eq!(verdict(evaluator, rival_id), GovernanceVerdict::Effective);
        assert_eq!(
            verdict(evaluator, legitimate_id),
            rejected(ScopedRejectReason::ChannelAlreadyExists)
        );
        assert!(evaluator.state().channel(channel).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
    assert_eq!(verdicts(&forward), verdicts(&fresh));
}

/// The same race for a category: a member's copy of the founder's category,
/// dated ahead and ranked first by its id, never displaces it, while it
/// waits or once it is due and refused, in either arrival order.
#[test]
fn a_future_category_rival_from_a_member_never_displaces_the_category() {
    let (mut space, membership) = Space::joined();
    let body = RoomCategoryIdBody {
        version: WireVersion::new(),
        room_id: space.room,
        nonce: [31; 32],
    };
    let category: RoomCategoryId = derive_room_category_id(&body).unwrap();
    let (legitimate, rival) = ranked(
        |name| {
            space.category_creation(
                &space.owner,
                OWNER,
                3,
                space.invite,
                vec![membership],
                body,
                name,
                400,
            )
        },
        |name| {
            space.category_creation(
                &space.member,
                MEMBER,
                2,
                membership,
                vec![membership],
                body,
                name,
                DUE,
            )
        },
    );
    let legitimate_id = legitimate.unsigned.operation_id;
    let rival_id = rival.unsigned.operation_id;
    space.history.extend([legitimate, rival]);

    let mut forward = evaluate(space.room, NOW, &space.history);
    let mut backward = evaluate(space.room, NOW, space.history.iter().rev());
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            GovernanceVerdict::Pending(GovernanceWait::FutureDated)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert!(evaluator.state().category(category).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));

    forward.set_now(DUE);
    backward.set_now(DUE);
    for evaluator in [&forward, &backward] {
        assert_eq!(
            verdict(evaluator, rival_id),
            rejected(ScopedRejectReason::CategoryCreatePermissionDenied)
        );
        assert_eq!(
            verdict(evaluator, legitimate_id),
            GovernanceVerdict::Effective
        );
        assert!(evaluator.state().category(category).is_some());
    }
    assert_eq!(verdicts(&forward), verdicts(&backward));
}
