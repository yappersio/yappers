use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{
        AccountId, FriendRequestId, GovernanceOpId, IrohEndpointId, ManifestId, OperationId,
        RelationshipEventId,
    },
    relationship::{
        RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
        RelationshipEventUnsigned, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_policy::RelationshipLaneOverflowWitnessBody,
    relationship_smt::{
        RelationshipLaneFreezeOpening, RelationshipLaneHead, RelationshipLaneMap,
        derive_relationship_lane_map_key,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog, RelationshipLaneReduction, validate_complete_governance,
};
use hub_viewbase::{
    RelationshipLaneBufferReason, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneReduceError, RelationshipLaneRejectionReason, RelationshipLaneSelector,
    reduce_relationship_lane,
};
#[path = "relationship_lane/request.rs"]
mod request;

#[test]
fn active_lane_replay_gap_validation_and_copy_preference() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let second = fixture.event(2, Some(id(&first)), 2);
    let missing = RelationshipEventId::from_bytes([91; 32]);
    let gap = fixture.event(3, Some(missing), 3);
    let mut bad_copy = second.clone();
    bad_copy.device_signature = tamper(bad_copy.device_signature);

    let reduction = fixture.reduce(
        &[
            gap.clone(),
            bad_copy,
            first.clone(),
            second.clone(),
            first.clone(),
        ],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&reduction), vec![id(&first), id(&second)]);
    assert_eq!(
        reduction.buffered()[0].reason,
        RelationshipLaneBufferReason::MissingPredecessor {
            predecessor: missing
        }
    );

    let wrong = fixture.event_for_peer(AccountId::from_bytes([44; 32]), 1, None, 4);
    let mut bad_signature = fixture.event(1, None, 5);
    bad_signature.device_signature = tamper(bad_signature.device_signature);
    let missing_manifest =
        fixture.event_with_manifest(ManifestId::from_bytes([55; 32]), 1, None, 6);
    let rejected = fixture.reduce(
        &[
            wrong.clone(),
            bad_signature.clone(),
            missing_manifest.clone(),
        ],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(rejected.rejected().iter().any(|item| {
        item.event_id == id(&wrong) && item.reason == RelationshipLaneRejectionReason::WrongSelector
    }));
    assert!(rejected.rejected().iter().any(|item| {
        item.event_id == id(&bad_signature)
            && item.reason == RelationshipLaneRejectionReason::InvalidSignature
    }));
    assert_eq!(rejected.buffered()[0].event_id, id(&missing_manifest));
}

#[test]
fn active_fork_quarantine_permutations_and_count_limit() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let left = fixture.event(2, Some(id(&first)), 2);
    let right = fixture.event(2, Some(id(&first)), 3);
    let descendant = fixture.event(3, Some(id(&left)), 4);
    let events = [first.clone(), left, right, descendant];

    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1]] {
        let permuted: Vec<_> = order
            .into_iter()
            .map(|index| events[index].clone())
            .collect();
        let reduction = fixture.reduce(
            &permuted,
            &[],
            &fixture.governance,
            RelationshipLaneQuarantine::default(),
        );
        assert_eq!(accepted_ids(&reduction), vec![id(&first)]);
        assert!(reduction.rejected().iter().all(|item| {
            item.reason == RelationshipLaneRejectionReason::Fork { divergence_seq: 2 }
        }));
    }

    let overflow_events: Vec<_> = (0..65)
        .map(|marker| fixture.event(1, None, marker))
        .collect();
    let overflow = fixture.reduce(
        &overflow_events,
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    let quarantine = RelationshipLaneQuarantine::from_overflow_reduction(&overflow).unwrap();
    // SAFETY: test models a row authenticated by the durable store.
    let restored = unsafe {
        RelationshipLaneQuarantine::restore_trusted_persisted(quarantine.witness().unwrap().clone())
    }
    .unwrap();
    assert_eq!(restored, quarantine);
    let quarantined = fixture.reduce(&events, &[], &fixture.governance, restored);
    assert!(quarantined.accepted().is_empty());
    assert!(quarantined.selector_evidence_present());
    assert!(
        quarantined
            .rejected()
            .iter()
            .all(|item| { item.reason == RelationshipLaneRejectionReason::LaneOverflowQuarantine })
    );

    // VB-4: more events than a lane may hold deny the lane instead of refusing the input.
    let too_many = vec![first; 66];
    let denied = fixture
        .try_reduce(
            &too_many,
            &[],
            &fixture.governance,
            RelationshipLaneQuarantine::default(),
        )
        .unwrap();
    assert!(denied.overflowed());
    assert!(denied.accepted().is_empty());
    assert!(denied.selector_evidence_present());
}

#[test]
fn overflow_witness_is_smallest_deterministic_and_invalid_sixty_fifth_is_ignored() {
    let fixture = Fixture::new();
    let events: Vec<_> = (0..65)
        .map(|marker| fixture.event(1, None, marker))
        .collect();
    let ids: Vec<_> = events.iter().map(id).collect();
    let expected = RelationshipLaneOverflowWitnessBody::from_candidate(
        fixture.root.account_id(),
        fixture.peer,
        fixture.device.device_id(),
        1,
        &ids,
    )
    .unwrap();
    let forward = fixture.reduce(
        &events,
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    let mut reversed = events.clone();
    reversed.reverse();
    let backward = fixture.reduce(
        &reversed,
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(forward.overflow_witness(), Some(&expected));
    assert_eq!(forward, backward);
    assert!(forward.accepted().is_empty());
    assert!(
        forward
            .rejected()
            .iter()
            .all(|item| { item.reason == RelationshipLaneRejectionReason::OverflowCandidate })
    );

    let mut one_invalid = events;
    one_invalid[64].device_signature = tamper(one_invalid[64].device_signature);
    let reduced = fixture.reduce(
        &one_invalid,
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(reduced.overflow_witness().is_none());
    assert!(
        reduced
            .rejected()
            .iter()
            .any(|item| { item.reason == RelationshipLaneRejectionReason::InvalidSignature })
    );
}

#[test]
fn raw_preflight_counts_duplicates_and_bounds_each_event() {
    let fixture = Fixture::new();
    let bloated = fixture.raw_event_with_sizes(32, 512);
    let one_size = postcard::experimental::serialized_size(&bloated).unwrap();
    assert!(one_size < 2_048);
    assert!(one_size * 65 > 98_304);
    let duplicate_carrier = vec![bloated; 65];
    assert_eq!(
        fixture.try_reduce(
            &duplicate_carrier,
            &[],
            &fixture.governance,
            RelationshipLaneQuarantine::default(),
        ),
        Err(RelationshipLaneReduceError::RawCarrierBytes {
            actual: one_size * 65,
            limit: 98_304,
        })
    );
}

#[test]
fn duplicate_ranking_and_predecessor_state_are_order_independent() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let mut bad_copy = first.clone();
    bad_copy.device_signature = tamper(bad_copy.device_signature);
    let left = fixture.reduce(
        &[bad_copy.clone(), first.clone()],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    let right = fixture.reduce(
        &[first.clone(), bad_copy],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(left, right);
    assert_eq!(accepted_ids(&left), vec![id(&first)]);

    let buffered_parent = fixture.event_with_manifest(ManifestId::from_bytes([55; 32]), 1, None, 2);
    let buffered_child = fixture.event(2, Some(id(&buffered_parent)), 3);
    let buffered = fixture.reduce(
        &[buffered_child.clone(), buffered_parent.clone()],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(buffered.buffered().iter().any(|item| {
        item.event_id == id(&buffered_child)
            && item.reason
                == RelationshipLaneBufferReason::PredecessorBuffered {
                    predecessor: id(&buffered_parent),
                }
    }));

    let mut rejected_parent = fixture.event(1, None, 4);
    rejected_parent.device_signature = tamper(rejected_parent.device_signature);
    let rejected_child = fixture.event(2, Some(id(&rejected_parent)), 5);
    let rejected = fixture.reduce(
        &[rejected_child.clone(), rejected_parent.clone()],
        &[],
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(rejected.rejected().iter().any(|item| {
        item.event_id == id(&rejected_child)
            && item.reason
                == RelationshipLaneRejectionReason::InvalidPredecessor {
                    predecessor: id(&rejected_parent),
                }
    }));
}

/// More than three freezes leave a lane inert; an authorization conflict the revocation resolved
/// leaves no authorization, so the lane waits for governance.
#[test]
fn excess_freezes_are_inert_and_a_resolved_conflict_waits() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let head = fixture.head(&first);
    let (excess, _) = fixture.many_code_three_governance(&head, 4);
    let reduction = fixture.reduce(
        std::slice::from_ref(&first),
        &[],
        &excess,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(
        reduction.rejected()[0].reason,
        RelationshipLaneRejectionReason::TooManyFreezeConstraints
    );
    let conflict_resolved = fixture.conflict_resolved_governance();
    let state = &conflict_resolved.reduction().devices[0].generations[0];
    assert!(state.conflicting_authorizations);
    assert!(state.conflict_resolved);
    assert!(state.authorization.is_none());
    let waiting = fixture.reduce(
        std::slice::from_ref(&first),
        &[],
        &conflict_resolved,
        RelationshipLaneQuarantine::default(),
    );
    assert!(waiting.accepted().is_empty());
    assert_eq!(
        waiting.buffered()[0].reason,
        RelationshipLaneBufferReason::GovernanceUnavailable
    );
}

#[test]
fn code_three_selects_fork_and_missing_or_bad_opening_fails_closed() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let left = fixture.event(2, Some(id(&first)), 2);
    let right = fixture.event(2, Some(id(&first)), 3);
    let events = [first.clone(), left.clone(), right.clone()];
    let (governance, opening) = fixture.code_three_governance(&fixture.head(&left), 10);

    let selected = fixture.reduce(
        &events,
        std::slice::from_ref(&opening),
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&selected), vec![id(&first), id(&left)]);
    assert_eq!(
        selected.rejected()[0].reason,
        RelationshipLaneRejectionReason::FreezeExcluded
    );

    let unexpected_opening = fixture.reduce(
        std::slice::from_ref(&first),
        std::slice::from_ref(&opening),
        &fixture.governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(
        unexpected_opening.rejected()[0].reason,
        RelationshipLaneRejectionReason::InvalidFreezeOpening
    );

    let missing = fixture.reduce(
        &events,
        &[],
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(missing.accepted().is_empty());
    assert!(missing.buffered().iter().all(|item| matches!(
        item.reason,
        RelationshipLaneBufferReason::MissingFreezeOpening { .. }
    )));

    let mut bad = opening.clone();
    bad.lane_head.peer_account = AccountId::from_bytes([88; 32]);
    let invalid = fixture.reduce(
        &events,
        &[bad],
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(
        invalid
            .rejected()
            .iter()
            .all(|item| { item.reason == RelationshipLaneRejectionReason::InvalidFreezeOpening })
    );

    let (divergent_governance, openings) =
        fixture.two_code_three_governance(&fixture.head(&left), &fixture.head(&right));
    let divergent = fixture.reduce(
        &events,
        &openings,
        &divergent_governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&divergent), vec![id(&first)]);

    let mut reversed_openings = openings.clone();
    reversed_openings.reverse();
    assert_eq!(
        fixture.try_reduce(
            &events,
            &reversed_openings,
            &divergent_governance,
            RelationshipLaneQuarantine::default(),
        ),
        Err(RelationshipLaneReduceError::NonCanonicalFreezeOpenings)
    );
    assert_eq!(
        fixture.try_reduce(
            &events,
            &[opening.clone(), opening.clone()],
            &governance,
            RelationshipLaneQuarantine::default(),
        ),
        Err(RelationshipLaneReduceError::NonCanonicalFreezeOpenings)
    );

    assert_eq!(
        fixture.try_reduce(
            &events,
            &[
                opening.clone(),
                opening.clone(),
                opening.clone(),
                opening.clone()
            ],
            &governance,
            RelationshipLaneQuarantine::default(),
        ),
        Err(RelationshipLaneReduceError::FreezeOpeningLimit {
            actual: 4,
            limit: 3,
        })
    );

    let mut rejected_head = left;
    rejected_head.device_signature = tamper(rejected_head.device_signature);
    let rejected_freeze = fixture.reduce(
        &[first.clone(), rejected_head.clone()],
        std::slice::from_ref(&opening),
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(rejected_freeze.rejected().iter().any(|item| {
        item.event_id == id(&first)
            && item.reason
                == RelationshipLaneRejectionReason::FreezeHeadRejected {
                    event_id: id(&rejected_head),
                }
    }));
}

/// A removal restated later (a root-signed removal of the same generation with it in its
/// history) is never replaced: a lane holding the removal's own opening keeps its cutoff, and
/// only a lane without one takes the restatement's.
#[test]
fn a_restatement_cuts_only_lanes_without_the_removals_own_opening() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let second = fixture.event(2, Some(id(&first)), 2);
    let events = [first.clone(), second.clone()];
    let (removal, own) = fixture.code_three(&fixture.head(&second), 1);
    let (restatement, restated) = fixture.restatement(&removal, &fixture.head(&first), 1);
    let governance = validate_complete_governance(
        fixture.root.account_id(),
        &[
            fixture.authorize.clone(),
            removal.clone(),
            restatement.clone(),
        ],
    )
    .unwrap();
    let state = &governance.reduction().devices[0].generations[0];
    assert_eq!(state.freezes.len(), 1);
    assert_eq!(state.freezes[0].governance_op_id, governance_id(&removal));
    assert_eq!(state.restatements.len(), 1);
    assert_eq!(
        state.restatements[0].freeze.governance_op_id,
        governance_id(&restatement)
    );
    assert_eq!(
        state.restatements[0].restates,
        vec![governance_id(&removal)]
    );

    let mut both = vec![own.clone(), restated.clone()];
    both.sort_by_key(|opening| opening.revoke_governance_op_id);
    let kept = fixture.reduce(
        &events,
        &both,
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&kept), vec![id(&first), id(&second)]);
    assert_eq!(kept.verified_freeze_openings().len(), 2);

    let own_only = fixture.reduce(
        &events,
        std::slice::from_ref(&own),
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&own_only), vec![id(&first), id(&second)]);

    let restated_only = fixture.reduce(
        &events,
        std::slice::from_ref(&restated),
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert_eq!(accepted_ids(&restated_only), vec![id(&first)]);
    assert_eq!(
        restated_only.rejected()[0].reason,
        RelationshipLaneRejectionReason::FreezeExcluded
    );

    let missing = fixture.reduce(
        &events,
        &[],
        &governance,
        RelationshipLaneQuarantine::default(),
    );
    assert!(missing.accepted().is_empty());
    assert!(missing.buffered().iter().all(|item| {
        item.reason
            == RelationshipLaneBufferReason::MissingFreezeOpening {
                governance_op_id: governance_id(&removal),
            }
    }));
}

/// A restatement of an old generation signed after the device's next generation was
/// authorized leaves that generation authorized: the earliest removal stays the evidence the
/// next generation must descend from.
#[test]
fn a_restatement_after_a_later_generation_keeps_it_authorized() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let (removal, _) = fixture.code_three(&fixture.head(&first), 1);
    let next = DeviceKeyBundle::generate(
        2,
        &mut ScriptEntropy {
            values: [fixture.device.device_id().into_bytes(), [21; 32], [22; 32]],
            index: 0,
        },
    )
    .unwrap();
    let authorize_next = fixture
        .root
        .authorize_device(
            &next,
            IrohEndpointId::from_bytes([23; 32]),
            refs([governance_id(&removal)]),
            2,
        )
        .unwrap();
    let (restatement, _) = fixture.restatement(&authorize_next, &fixture.head(&first), 1);
    let governance = validate_complete_governance(
        fixture.root.account_id(),
        &[
            fixture.authorize.clone(),
            removal.clone(),
            authorize_next,
            restatement.clone(),
        ],
    )
    .unwrap();
    let device = &governance.reduction().devices[0];
    assert_eq!(device.generations.len(), 2);
    assert_eq!(
        device.generations[0].freezes[0].governance_op_id,
        governance_id(&removal)
    );
    assert_eq!(
        device.generations[0].restatements[0]
            .freeze
            .governance_op_id,
        governance_id(&restatement)
    );
    assert!(device.generations[1].active);
}

#[test]
fn governance_account_mismatch_is_hard_error() {
    let fixture = Fixture::new();
    let event = fixture.event(1, None, 1);
    let mut selector = fixture.selector();
    selector.event_account = AccountId::from_bytes([33; 32]);
    assert_eq!(
        reduce_relationship_lane(RelationshipLaneInput {
            selector,
            governance: &fixture.governance,
            events: &[event],
            freeze_openings: &[],
            manifests: &fixture.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        }),
        Err(RelationshipLaneReduceError::GovernanceAccountMismatch)
    );
}

struct Fixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    peer: AccountId,
    authorize: hub_core::governance::GovernanceEnvelope,
    governance: CompleteGovernance,
    manifest_id: ManifestId,
    catalog: ManifestCatalog,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let authorize = root
            .authorize_device(&device, IrohEndpointId::from_bytes([8; 32]), refs([]), 0)
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = governance.reduction().manifest.clone().unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
            .unwrap();
        Self {
            root,
            device,
            peer: AccountId::from_bytes([77; 32]),
            authorize,
            governance,
            manifest_id: manifest.manifest_id,
            catalog,
        }
    }

    fn selector(&self) -> RelationshipLaneSelector {
        RelationshipLaneSelector {
            event_account: self.root.account_id(),
            peer_account: self.peer,
            device_id: self.device.device_id(),
            device_generation: 1,
        }
    }

    fn event(
        &self,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.event_for_peer(self.peer, sequence, previous, marker)
    }

    fn event_for_peer(
        &self,
        peer: AccountId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.make_event(self.manifest_id, peer, sequence, previous, marker)
    }

    fn event_with_manifest(
        &self,
        manifest_id: ManifestId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        self.make_event(manifest_id, self.peer, sequence, previous, marker)
    }

    fn make_event(
        &self,
        manifest_id: ManifestId,
        peer: AccountId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEvent {
        let selected = RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: peer,
            accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
        };
        let body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            peer_account: peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            lane_seq: sequence,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(vec![
                hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
            ])
            .unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKind::CONTACT_REMOVED,
            event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&body).unwrap();
        self.device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id,
                id_body: body,
            })
            .unwrap()
    }

    fn raw_event_with_sizes(
        &self,
        causal_parent_count: usize,
        body_bytes: usize,
    ) -> SignedRelationshipEvent {
        let mut event = self.event(1, None, 42);
        let parents = (0..causal_parent_count)
            .map(|marker| RelationshipEventId::from_bytes([marker as u8; 32]))
            .collect();
        event.unsigned.id_body.causal_parents = RelationshipCausalParents::new(parents).unwrap();
        event.unsigned.id_body.event_body = BoundedBytes::new(vec![0; body_bytes]).unwrap();
        event
    }

    fn head(&self, event: &SignedRelationshipEvent) -> RelationshipLaneHead {
        RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: self.root.account_id(),
            device_id: self.device.device_id(),
            device_generation: 1,
            peer_account: self.peer,
            lane_seq: event.unsigned.id_body.lane_seq,
            event_id: id(event),
        }
    }

    fn conflict_resolved_governance(&self) -> CompleteGovernance {
        let alternate = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [self.device.device_id().into_bytes(), [15; 32], [16; 32]],
                index: 0,
            },
        )
        .unwrap();
        let alternate_authorize = self
            .root
            .authorize_device(
                &alternate,
                IrohEndpointId::from_bytes([18; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let mut parent_ids = vec![
            governance_id(&self.authorize),
            governance_id(&alternate_authorize),
        ];
        parent_ids.sort_unstable();
        let revoke = self
            .root
            .revoke_device(
                self.device.device_id(),
                1,
                0,
                None,
                GovernanceRefs::new(parent_ids).unwrap(),
                1,
            )
            .unwrap();
        validate_complete_governance(
            self.root.account_id(),
            &[self.authorize.clone(), alternate_authorize, revoke],
        )
        .unwrap()
    }

    fn code_three_governance(
        &self,
        head: &RelationshipLaneHead,
        marker: u64,
    ) -> (CompleteGovernance, RelationshipLaneFreezeOpening) {
        let (revoke, opening) = self.code_three(head, marker);
        let governance =
            validate_complete_governance(self.root.account_id(), &[self.authorize.clone(), revoke])
                .unwrap();
        (governance, opening)
    }

    fn code_three(
        &self,
        head: &RelationshipLaneHead,
        marker: u64,
    ) -> (
        hub_core::governance::GovernanceEnvelope,
        RelationshipLaneFreezeOpening,
    ) {
        let map = RelationshipLaneMap::from_heads(std::slice::from_ref(head)).unwrap();
        let revoke = self
            .root
            .revoke_device_with_lanes(
                self.device.device_id(),
                1,
                marker,
                Some(OperationId::from_bytes([marker as u8; 32])),
                map.root(),
                None,
                refs([governance_id(&self.authorize)]),
                1,
                1,
            )
            .unwrap();
        let key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: governance_id(&revoke),
            map_key: key,
            lane_head: head.clone(),
            proof: map.opening(key).unwrap(),
        };
        (revoke, opening)
    }

    /// A removal of generation one restating the earlier one: signed with `parent` (which has
    /// that removal in its history) as its parent, over a lane map of `head` alone, with the
    /// same account-core cutoff as [`Self::code_three`] at `marker`.
    fn restatement(
        &self,
        parent: &hub_core::governance::GovernanceEnvelope,
        head: &RelationshipLaneHead,
        marker: u64,
    ) -> (
        hub_core::governance::GovernanceEnvelope,
        RelationshipLaneFreezeOpening,
    ) {
        let map = RelationshipLaneMap::from_heads(std::slice::from_ref(head)).unwrap();
        let revoke = self
            .root
            .revoke_device_with_lanes(
                self.device.device_id(),
                1,
                marker,
                Some(OperationId::from_bytes([marker as u8; 32])),
                map.root(),
                None,
                refs([governance_id(parent)]),
                parent.unsigned.id_body.logical_height + 1,
                1,
            )
            .unwrap();
        let key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
        let opening = RelationshipLaneFreezeOpening {
            version: WireVersion::new(),
            revoke_governance_op_id: governance_id(&revoke),
            map_key: key,
            lane_head: head.clone(),
            proof: map.opening(key).unwrap(),
        };
        (revoke, opening)
    }

    fn two_code_three_governance(
        &self,
        first: &RelationshipLaneHead,
        second: &RelationshipLaneHead,
    ) -> (CompleteGovernance, Vec<RelationshipLaneFreezeOpening>) {
        let (left, left_opening) = self.code_three(first, 1);
        let (right, right_opening) = self.code_three(second, 2);
        let governance = validate_complete_governance(
            self.root.account_id(),
            &[self.authorize.clone(), left, right],
        )
        .unwrap();
        let mut openings = vec![left_opening, right_opening];
        openings.sort_by_key(|opening| opening.revoke_governance_op_id);
        (governance, openings)
    }

    fn many_code_three_governance(
        &self,
        head: &RelationshipLaneHead,
        count: usize,
    ) -> (CompleteGovernance, Vec<RelationshipLaneFreezeOpening>) {
        let mut operations = vec![self.authorize.clone()];
        let mut openings = Vec::new();
        for marker in 1..=count {
            let (operation, opening) = self.code_three(head, marker as u64);
            operations.push(operation);
            openings.push(opening);
        }
        openings.sort_by_key(|opening| opening.revoke_governance_op_id);
        let governance = validate_complete_governance(self.root.account_id(), &operations).unwrap();
        (governance, openings)
    }

    fn reduce(
        &self,
        events: &[SignedRelationshipEvent],
        openings: &[RelationshipLaneFreezeOpening],
        governance: &CompleteGovernance,
        quarantine: RelationshipLaneQuarantine,
    ) -> RelationshipLaneReduction {
        self.try_reduce(events, openings, governance, quarantine)
            .unwrap()
    }

    fn try_reduce(
        &self,
        events: &[SignedRelationshipEvent],
        openings: &[RelationshipLaneFreezeOpening],
        governance: &CompleteGovernance,
        quarantine: RelationshipLaneQuarantine,
    ) -> Result<RelationshipLaneReduction, RelationshipLaneReduceError> {
        reduce_relationship_lane(RelationshipLaneInput {
            selector: self.selector(),
            governance,
            events,
            freeze_openings: openings,
            manifests: &self.catalog,
            quarantine,
        })
    }
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl ScriptEntropy {
    fn new() -> Self {
        Self {
            values: [[4; 32], [5; 32], [6; 32]],
            index: 0,
        }
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefs {
    GovernanceRefs::new(ids.into()).unwrap()
}

fn id(event: &SignedRelationshipEvent) -> RelationshipEventId {
    event.unsigned.event_id
}

fn governance_id(operation: &hub_core::governance::GovernanceEnvelope) -> GovernanceOpId {
    operation.unsigned.governance_op_id
}

fn accepted_ids(reduction: &RelationshipLaneReduction) -> Vec<RelationshipEventId> {
    reduction.accepted().iter().map(id).collect()
}

fn tamper(signature: Ed25519Signature) -> Ed25519Signature {
    let mut bytes = signature.into_bytes();
    bytes[0] ^= 1;
    Ed25519Signature::from_bytes(bytes)
}
