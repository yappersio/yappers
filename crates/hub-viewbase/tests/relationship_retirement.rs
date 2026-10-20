use std::collections::BTreeMap;

use hub_core::{
    account_view::{AccountDocumentFrontier, AccountEvidenceFrontier, AccountViewCheckpoint},
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{
        DomainOperationPayload, GovernanceRefs, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{
        AccountId, DocumentId, FriendRequestId, IrohEndpointId, MailboxInboxId, OperationId,
        PeerGovernanceEvidenceSetHash, RelationshipEventId, ScopeId,
    },
    peer_governance::PeerGovernanceFrontier,
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipContactRequested, RelationshipEventIdBody, RelationshipEventUnsigned,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_policy::{
        ContactBlocked, PrivateOperationParents, PrivateRelationshipParents,
        PrivateRelationshipPolicyBody, PrivateRelationshipPolicyPayload, RelationshipRetired,
        RequestIgnored,
    },
    relationship_store::RelationshipQuarantineFrontier,
    wire::{
        ContactState, DeviceOperationKind, PrivateRelationshipPolicyCode, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_viewbase::{
    AccountReducerInput, CompleteGovernance, DocumentCatalog, ManifestCatalog,
    PrivateRelationshipPolicyBufferReason, PrivateRelationshipPolicyInput,
    PrivateRelationshipPolicyReduction, PrivateRelationshipPolicyRejectionReason,
    RelationshipDirectionInput, RelationshipDirectionReduction, RelationshipLaneInput,
    RelationshipLaneSelector, RelationshipPairInput, RelationshipPairReduction,
    RelationshipRetirementVerdict, SourceReduction, build_account_view,
    prepare_account_view_checkpoint, project_account_relationship, reduce_account,
    reduce_private_relationship_policies, reduce_relationship_direction, reduce_relationship_lane,
    reduce_relationship_pair, reduce_source_generation, retirement_verdict,
    validate_complete_governance,
};

struct Entropy(u8);
impl EntropySource for Entropy {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyError> {
        output.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Actor {
    account: AccountId,
    device: DeviceKeyBundle,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
}
impl Actor {
    fn new(marker: u8) -> Self {
        let mut entropy = Entropy(marker);
        let root = AccountMnemonic::generate(&mut entropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker; 32]),
                MailboxInboxId::from_bytes([marker; 32]),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let mut manifests = ManifestCatalog::new();
        manifests
            .validate_and_insert(
                governance.reduction().manifest.as_ref().unwrap(),
                &[authorize],
            )
            .unwrap();
        Self {
            account: root.account_id(),
            device,
            governance,
            manifests,
        }
    }

    fn source(&self, seq: u64, previous: Option<OperationId>, payload: Vec<u8>) -> SignedOp {
        let manifest = self.governance.reduction().manifest.as_ref().unwrap();
        let body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account,
            scope_id: ScopeId::from_bytes([10; 32]),
            document_id: DocumentId::from_bytes([11; 32]),
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest.manifest_id,
            source_seq: seq,
            previous_operation_id: previous,
            created_at_ms: seq,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(payload).unwrap(),
        };
        self.device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap()
    }

    fn policy(
        &self,
        seq: u64,
        previous: Option<OperationId>,
        kind: PrivateRelationshipPolicyCode,
        body: Vec<u8>,
        mut operation_parents: Vec<OperationId>,
        mut relationship_parents: Vec<RelationshipEventId>,
    ) -> SignedOp {
        operation_parents.sort_unstable();
        relationship_parents.sort_unstable();
        let payload = PrivateRelationshipPolicyPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            policy_kind: kind,
            operation_parents: PrivateOperationParents::new(operation_parents).unwrap(),
            relationship_parents: PrivateRelationshipParents::new(relationship_parents).unwrap(),
            body: PrivateRelationshipPolicyBody::new(body).unwrap(),
        };
        // Unknown kinds are signed canonical source links even though their selected body is unknown.
        let bytes = if kind == unknown_kind() {
            let mut bytes = postcard::to_allocvec(&payload).unwrap();
            assert_eq!(bytes.pop(), Some(0));
            bytes
        } else {
            encode_canonical_body(&payload).unwrap()
        };
        self.source(seq, previous, bytes)
    }

    fn retire(
        &self,
        peer: AccountId,
        seq: u64,
        previous: Option<OperationId>,
        heads: Vec<RelationshipEventId>,
    ) -> SignedOp {
        self.policy(
            seq,
            previous,
            PrivateRelationshipPolicyCode::RETIRE,
            encode_canonical_body(&RelationshipRetired {
                version: WireVersion::new(),
                peer_account: peer,
                ext: Default::default(),
            })
            .unwrap(),
            vec![],
            heads,
        )
    }

    fn sources(&self, ops: &[SignedOp]) -> SourceReduction {
        reduce_source_generation(
            self.account,
            self.device.device_id(),
            1,
            &self.governance,
            ops,
            &self.manifests,
        )
        .unwrap()
    }

    fn event(
        &self,
        peer: AccountId,
        seq: u16,
        previous: Option<RelationshipEventId>,
        kind: RelationshipEventKind,
        body: Vec<u8>,
        mut parents: Vec<RelationshipEventId>,
    ) -> SignedRelationshipEvent {
        parents.sort_unstable();
        let id_body = RelationshipEventIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account,
            peer_account: peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: self
                .governance
                .reduction()
                .manifest
                .as_ref()
                .unwrap()
                .manifest_id,
            lane_seq: seq,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParents::new(parents).unwrap(),
            created_at_ms: u64::from(seq),
            event_kind: kind,
            event_body: BoundedBytes::new(body).unwrap(),
        };
        self.device
            .sign_relationship_event(RelationshipEventUnsigned {
                version: WireVersion::new(),
                event_id: derive_relationship_event_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap()
    }

    fn request(
        &self,
        peer: AccountId,
        seq: u16,
        previous: Option<RelationshipEventId>,
    ) -> SignedRelationshipEvent {
        self.event(
            peer,
            seq,
            previous,
            RelationshipEventKind::CONTACT_REQUESTED,
            encode_canonical_body(&RelationshipContactRequested {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: FriendRequestId::from_bytes([seq as u8; 16]),
                peer_account: peer,
                display_name: BoundedString::new("Peer".to_owned()).unwrap(),
                avatar_included: false,
            })
            .unwrap(),
            vec![],
        )
    }

    fn direction(
        &self,
        peer: AccountId,
        events: &[SignedRelationshipEvent],
    ) -> RelationshipDirectionReduction {
        let lane = reduce_relationship_lane(RelationshipLaneInput {
            selector: RelationshipLaneSelector {
                event_account: self.account,
                peer_account: peer,
                device_id: self.device.device_id(),
                device_generation: 1,
            },
            governance: &self.governance,
            events,
            freeze_openings: &[],
            manifests: &self.manifests,
            quarantine: Default::default(),
        })
        .unwrap();
        assert!(lane.rejected().is_empty());
        assert!(lane.buffered().is_empty());
        reduce_relationship_direction(RelationshipDirectionInput {
            event_account: self.account,
            peer_account: peer,
            lanes: &[lane],
            quarantine: Default::default(),
        })
        .unwrap()
    }
}

fn pair(
    local: &Actor,
    peer: &Actor,
    local_events: &[SignedRelationshipEvent],
    peer_events: &[SignedRelationshipEvent],
) -> RelationshipPairReduction {
    let local_direction = local.direction(peer.account, local_events);
    let peer_direction = peer.direction(local.account, peer_events);
    reduce_relationship_pair(RelationshipPairInput {
        local_account: local.account,
        peer_account: peer.account,
        local_direction: &local_direction,
        peer_direction: &peer_direction,
    })
    .unwrap()
}

fn policies(
    local: &Actor,
    pair: &RelationshipPairReduction,
    ops: &[SignedOp],
) -> PrivateRelationshipPolicyReduction {
    let source = local.sources(ops);
    assert_eq!(source.accepted().len(), ops.len());
    assert!(source.rejected().is_empty());
    assert!(source.buffered().is_empty());
    let references = source.accepted().iter().collect::<Vec<_>>();
    reduce_private_relationship_policies(PrivateRelationshipPolicyInput {
        local_account: local.account,
        peer_account: pair.peer_account(),
        source_operations: &references,
        public_pair: pair,
    })
    .unwrap()
}

fn heads(pair: &RelationshipPairReduction) -> Vec<RelationshipEventId> {
    pair.relationship_heads()
        .iter()
        .map(|head| head.event_id)
        .collect()
}

fn unknown_kind() -> PrivateRelationshipPolicyCode {
    postcard::from_bytes(&postcard::to_allocvec(&99_u16).unwrap()).unwrap()
}

fn friendship(
    local: &Actor,
    peer: &Actor,
) -> (
    SignedRelationshipEvent,
    SignedRelationshipEvent,
    SignedRelationshipEvent,
) {
    let request = peer.request(local.account, 1, None);
    let request_id = FriendRequestId::from_bytes([1; 16]);
    let accepted = local.event(
        peer.account,
        1,
        None,
        RelationshipEventKind::CONTACT_ACCEPTED,
        encode_canonical_body(&RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id,
            peer_account: peer.account,
            requested_event_id: request.unsigned.event_id,
        })
        .unwrap(),
        vec![request.unsigned.event_id],
    );
    let removed = local.event(
        peer.account,
        2,
        Some(accepted.unsigned.event_id),
        RelationshipEventKind::CONTACT_REMOVED,
        encode_canonical_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id,
            peer_account: peer.account,
            accepted_event_id: accepted.unsigned.event_id,
        })
        .unwrap(),
        vec![accepted.unsigned.event_id],
    );
    (request, accepted, removed)
}

#[test]
fn unknown_signed_policy_preserves_its_source_chain_and_known_descendant_in_all_orders() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let pair = pair(&local, &peer, &[], &[]);
    let block_body = encode_canonical_body(&ContactBlocked {
        ext: Default::default(),
        version: WireVersion::new(),
        peer_account: peer.account,
        request_id: None,
    })
    .unwrap();
    let a = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        block_body.clone(),
        vec![],
        vec![],
    );
    let unknown = local.policy(
        2,
        Some(a.unsigned.operation_id),
        unknown_kind(),
        vec![99],
        vec![],
        vec![],
    );
    let b = local.policy(
        3,
        Some(unknown.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        block_body,
        vec![],
        vec![],
    );
    let expected = policies(&local, &pair, &[a.clone(), unknown.clone(), b.clone()]);
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let ops = [&a, &unknown, &b];
        let ordered = order.map(|index| ops[index].clone());
        let source = local.sources(&ordered);
        assert_eq!(source.accepted().len(), 3);
        assert!(
            source
                .accepted()
                .iter()
                .any(|op| op.operation() == &unknown)
        );
        let reduction = policies(&local, &pair, &ordered);
        assert_eq!(reduction, expected);
        assert_eq!(reduction.accepted().len(), 2);
        assert!(reduction.unscoped_rejected().is_empty());
        assert!(reduction.retirements().is_empty());
        assert_eq!(
            reduction
                .accepted()
                .iter()
                .find(|policy| policy.operation_id == b.unsigned.operation_id)
                .unwrap()
                .source_policy_parent_id,
            Some(a.unsigned.operation_id)
        );
        assert_eq!(
            project_account_relationship(&pair, &reduction)
                .unwrap()
                .contact()
                .unwrap()
                .private_policy_operation_id,
            Some(b.unsigned.operation_id)
        );
    }
}

#[test]
fn retirement_after_remove_is_exact_and_ties_choose_smallest_operation() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    assert_eq!(heads(&ended).len(), 2);
    let first = local.retire(peer.account, 1, None, heads(&ended));
    let second = local.retire(
        peer.account,
        2,
        Some(first.unsigned.operation_id),
        heads(&ended),
    );
    let expected = first
        .unsigned
        .operation_id
        .min(second.unsigned.operation_id);
    for ops in [
        [first.clone(), second.clone()],
        [second.clone(), first.clone()],
    ] {
        let reduction = policies(&local, &ended, &ops);
        assert!(reduction.accepted().is_empty());
        assert_eq!(reduction.retirements().len(), 2);
        let projected = project_account_relationship(&ended, &reduction).unwrap();
        assert!(projected.contact().is_none());
        assert_eq!(projected.retired(), Some(expected));
        let verdict = retirement_verdict(&ended, projected.contact(), &reduction).unwrap();
        assert_eq!(
            verdict
                .verdicts()
                .iter()
                .filter(|v| v.verdict == RelationshipRetirementVerdict::Effective)
                .count(),
            1
        );
        assert_eq!(
            verdict
                .verdicts()
                .iter()
                .filter(|v| v.verdict == RelationshipRetirementVerdict::Superseded)
                .count(),
            1
        );
    }
}

#[test]
fn retirement_of_live_pair_is_no_effect_and_new_public_head_supersedes_old_retirement() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let live = pair(
        &local,
        &peer,
        std::slice::from_ref(&accepted),
        std::slice::from_ref(&request),
    );
    let retire_live = local.retire(peer.account, 1, None, heads(&live));
    let reduction = policies(&local, &live, &[retire_live]);
    let view = project_account_relationship(&live, &reduction).unwrap();
    assert_eq!(view.contact().unwrap().state, ContactState::ACCEPTED);
    assert_eq!(view.retired(), None);
    assert_eq!(
        retirement_verdict(&live, view.contact(), &reduction)
            .unwrap()
            .verdicts()[0]
            .verdict,
        RelationshipRetirementVerdict::RetireOfLivePair
    );
    let ended = pair(
        &local,
        &peer,
        &[accepted.clone(), removed.clone()],
        std::slice::from_ref(&request),
    );
    let old_retire = local.retire(peer.account, 1, None, heads(&ended));
    let new_request = peer.request(local.account, 2, Some(request.unsigned.event_id));
    for events in [
        [request.clone(), new_request.clone()],
        [new_request.clone(), request.clone()],
    ] {
        let newer = pair(&local, &peer, &[removed.clone(), accepted.clone()], &events);
        let reduction = policies(&local, &newer, std::slice::from_ref(&old_retire));
        let view = project_account_relationship(&newer, &reduction).unwrap();
        assert_eq!(view.contact().unwrap().state, ContactState::PENDING);
        assert_eq!(view.retired(), None);
        assert_eq!(
            retirement_verdict(&newer, view.contact(), &reduction)
                .unwrap()
                .verdicts()[0]
                .verdict,
            RelationshipRetirementVerdict::Superseded
        );
    }
}

#[test]
fn retirement_buffers_missing_head_until_the_real_signed_event_arrives() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let live = pair(
        &local,
        &peer,
        std::slice::from_ref(&accepted),
        std::slice::from_ref(&request),
    );
    let ended = pair(&local, &peer, &[accepted, removed.clone()], &[request]);
    let retire = local.retire(peer.account, 1, None, heads(&ended));
    let pending = policies(&local, &live, std::slice::from_ref(&retire));
    assert!(pending.retirements().is_empty());
    assert_eq!(
        pending.buffered()[0].reason,
        PrivateRelationshipPolicyBufferReason::MissingRelationshipParent {
            event_id: removed.unsigned.event_id
        }
    );
    assert_eq!(
        project_account_relationship(&live, &pending)
            .unwrap()
            .retired(),
        None
    );
    let admitted = policies(&local, &ended, &[retire.clone()]);
    assert!(admitted.buffered().is_empty());
    assert_eq!(
        project_account_relationship(&ended, &admitted)
            .unwrap()
            .retired(),
        Some(retire.unsigned.operation_id)
    );
}

#[test]
fn ignore_and_parentless_block_allow_retirement_but_former_contact_block_does_not() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let request = peer.request(local.account, 1, None);
    let pending = pair(&local, &peer, &[], std::slice::from_ref(&request));
    for (kind, body, parents, state) in [
        (
            PrivateRelationshipPolicyCode::IGNORE,
            encode_canonical_body(&RequestIgnored {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: FriendRequestId::from_bytes([1; 16]),
                peer_account: peer.account,
                requested_event_id: request.unsigned.event_id,
            })
            .unwrap(),
            vec![request.unsigned.event_id],
            ContactState::IGNORED,
        ),
        (
            PrivateRelationshipPolicyCode::BLOCK,
            encode_canonical_body(&ContactBlocked {
                ext: Default::default(),
                version: WireVersion::new(),
                peer_account: peer.account,
                request_id: None,
            })
            .unwrap(),
            vec![],
            ContactState::BLOCKED,
        ),
    ] {
        let policy = local.policy(1, None, kind, body, vec![], parents);
        let retire = local.retire(
            peer.account,
            2,
            Some(policy.unsigned.operation_id),
            heads(&pending),
        );
        let reduction = policies(&local, &pending, &[retire.clone(), policy]);
        let view = project_account_relationship(&pending, &reduction).unwrap();
        assert_eq!(view.contact().unwrap().state, state);
        assert_eq!(view.retired(), Some(retire.unsigned.operation_id));
    }
    let (request, accepted, _) = friendship(&local, &peer);
    let live = pair(&local, &peer, &[accepted], &[request]);
    let block = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer.account,
            request_id: None,
        })
        .unwrap(),
        vec![],
        heads(&live),
    );
    let retire = local.retire(
        peer.account,
        2,
        Some(block.unsigned.operation_id),
        heads(&live),
    );
    let reduction = policies(&local, &live, &[retire, block]);
    let view = project_account_relationship(&live, &reduction).unwrap();
    assert_eq!(view.contact().unwrap().state, ContactState::BLOCKED);
    assert_eq!(view.retired(), None);
    assert_eq!(
        retirement_verdict(&live, view.contact(), &reduction)
            .unwrap()
            .verdicts()[0]
            .verdict,
        RelationshipRetirementVerdict::RetireOfLivePair
    );
}

#[test]
fn retirement_is_never_a_contact_policy_parent() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    let retire = local.retire(peer.account, 1, None, heads(&ended));
    let block = local.policy(
        2,
        Some(retire.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer.account,
            request_id: None,
        })
        .unwrap(),
        vec![retire.unsigned.operation_id],
        vec![],
    );
    let reduction = policies(&local, &ended, &[block.clone(), retire]);
    assert_eq!(reduction.retirements().len(), 1);
    assert!(reduction.accepted().is_empty());
    assert_eq!(
        reduction.rejected()[0].reason,
        PrivateRelationshipPolicyRejectionReason::WrongOperationReference {
            operation_id: block.unsigned.id_body.previous_operation_id.unwrap()
        }
    );
}

#[test]
fn retirement_source_link_does_not_replace_the_previous_contact_policy_parent() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    let body = encode_canonical_body(&ContactBlocked {
        ext: Default::default(),
        version: WireVersion::new(),
        peer_account: peer.account,
        request_id: None,
    })
    .unwrap();
    let first = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        body.clone(),
        vec![],
        vec![],
    );
    let retire = local.retire(
        peer.account,
        2,
        Some(first.unsigned.operation_id),
        heads(&ended),
    );
    let last = local.policy(
        3,
        Some(retire.unsigned.operation_id),
        PrivateRelationshipPolicyCode::BLOCK,
        body,
        vec![],
        vec![],
    );
    let reduction = policies(&local, &ended, &[last.clone(), retire, first.clone()]);
    assert_eq!(reduction.accepted().len(), 2);
    assert_eq!(reduction.retirements().len(), 1);
    assert_eq!(
        reduction
            .accepted()
            .iter()
            .find(|policy| policy.operation_id == last.unsigned.operation_id)
            .unwrap()
            .source_policy_parent_id,
        Some(first.unsigned.operation_id)
    );
    assert_eq!(
        project_account_relationship(&ended, &reduction)
            .unwrap()
            .contact()
            .unwrap()
            .private_policy_operation_id,
        Some(last.unsigned.operation_id)
    );
}

#[test]
fn retirement_of_a_rejected_relationship_head_stays_rejected() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let own_request = local.request(peer.account, 1, None);
    // The signed lane is valid, but an acceptance cannot accept its own direction's request.
    let invalid_acceptance = local.event(
        peer.account,
        2,
        Some(own_request.unsigned.event_id),
        RelationshipEventKind::CONTACT_ACCEPTED,
        encode_canonical_body(&RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: peer.account,
            requested_event_id: own_request.unsigned.event_id,
        })
        .unwrap(),
        vec![own_request.unsigned.event_id],
    );
    let rejected_head = invalid_acceptance.unsigned.event_id;
    let rejected_pair = pair(&local, &peer, &[invalid_acceptance, own_request], &[]);
    assert!(rejected_pair.rejected_event(rejected_head).is_some());
    let retire = local.retire(peer.account, 1, None, heads(&rejected_pair));
    let reduction = policies(&local, &rejected_pair, &[retire]);
    assert!(reduction.retirements().is_empty());
    assert_eq!(
        reduction.rejected()[0].reason,
        PrivateRelationshipPolicyRejectionReason::RelationshipParentRejected {
            event_id: rejected_head
        }
    );
    assert_eq!(
        project_account_relationship(&rejected_pair, &reduction)
            .unwrap()
            .retired(),
        None
    );
}

#[test]
fn retirement_maps_survive_build_and_checkpoint_without_changing_checkpoint_bytes() {
    let local = Actor::new(10);
    let peer = Actor::new(30);
    let (request, accepted, removed) = friendship(&local, &peer);
    let ended = pair(&local, &peer, &[accepted, removed], &[request]);
    let retire = local.retire(peer.account, 1, None, heads(&ended));
    let policies_with = policies(&local, &ended, std::slice::from_ref(&retire));
    let policies_without = policies(&local, &ended, &[]);
    let documents = DocumentCatalog::new(local.account, &[]).unwrap();
    let sources = [local.sources(std::slice::from_ref(&retire))];
    let base = reduce_account(AccountReducerInput {
        account_id: local.account,
        governance: &local.governance,
        sources: &sources,
        documents: &documents,
    })
    .unwrap();
    let with = build_account_view(
        &base,
        &[project_account_relationship(&ended, &policies_with).unwrap()],
        [42; 32],
    )
    .unwrap();
    let without = build_account_view(
        &base,
        &[project_account_relationship(&ended, &policies_without).unwrap()],
        [42; 32],
    )
    .unwrap();
    assert!(with.snapshot().id_body.contacts.is_empty());
    assert!(with.snapshot().id_body.relationship_heads.is_empty());
    assert_eq!(
        with.snapshot().id_body.source_heads,
        without.snapshot().id_body.source_heads
    );
    assert_eq!(
        with.snapshot().id_body.manifest,
        without.snapshot().id_body.manifest
    );
    assert_eq!(
        with.retirements(),
        &BTreeMap::from([(peer.account, retire.unsigned.operation_id)])
    );
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local.account,
        peer_account: peer.account,
        generation: 1,
    });
    let frontier = AccountEvidenceFrontier {
        version: WireVersion::new(),
        account_id: local.account,
        governance_heads: with
            .snapshot()
            .id_body
            .manifest
            .id_body
            .governance_heads
            .clone(),
        source_heads: with.snapshot().id_body.source_heads.clone(),
        quarantine: RelationshipQuarantineFrontier::empty(local.account).unwrap(),
        documents: BoundedVec::new(vec![AccountDocumentFrontier {
            document_id: descriptor.derive_document_id().unwrap(),
            descriptor,
            revision: 1,
            heads: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap(),
        peer_governance: BoundedVec::new(vec![PeerGovernanceFrontier {
            version: WireVersion::new(),
            local_account: local.account,
            peer_account: peer.account,
            revision: 1,
            evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([7; 32]),
            record_count: 1,
            canonical_bytes: 1,
            refresh_required: false,
        }])
        .unwrap(),
    };
    let checkpoint =
        prepare_account_view_checkpoint(&with, frontier.clone(), BTreeMap::new()).unwrap();
    let legacy = prepare_account_view_checkpoint(&without, frontier, BTreeMap::new()).unwrap();
    assert_eq!(checkpoint.retirements(), with.retirements());
    let bytes = encode_canonical_body(checkpoint.checkpoint()).unwrap();
    assert_eq!(
        checkpoint.checkpoint().frontier,
        legacy.checkpoint().frontier
    );
    let legacy_bytes = encode_canonical_body(legacy.checkpoint()).unwrap();
    let decoded_legacy: AccountViewCheckpoint = decode_canonical_body(&legacy_bytes).unwrap();
    assert_eq!(
        encode_canonical_body(&decoded_legacy).unwrap(),
        legacy_bytes
    );
    let restored: AccountViewCheckpoint = decode_canonical_body(&bytes).unwrap();
    assert_eq!(encode_canonical_body(&restored).unwrap(), bytes);
    let rebuilt_policies = policies(&local, &ended, &[retire.clone()]);
    assert_eq!(
        project_account_relationship(&ended, &rebuilt_policies)
            .unwrap()
            .retired(),
        Some(retire.unsigned.operation_id)
    );

    // Retirement of a parentless block preserves the independently required block index.
    let block = local.policy(
        1,
        None,
        PrivateRelationshipPolicyCode::BLOCK,
        encode_canonical_body(&ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
            peer_account: peer.account,
            request_id: None,
        })
        .unwrap(),
        vec![],
        vec![],
    );
    let retire = local.retire(
        peer.account,
        2,
        Some(block.unsigned.operation_id),
        heads(&ended),
    );
    let reduction = policies(&local, &ended, &[retire.clone(), block.clone()]);
    let blocked = build_account_view(
        &base,
        &[project_account_relationship(&ended, &reduction).unwrap()],
        [42; 32],
    )
    .unwrap();
    let blocked_checkpoint = prepare_account_view_checkpoint(
        &blocked,
        checkpoint.checkpoint().frontier.clone(),
        BTreeMap::new(),
    )
    .unwrap();
    assert_eq!(
        blocked_checkpoint.blocks().get(&peer.account),
        Some(&block.unsigned.operation_id)
    );
    assert_eq!(
        blocked_checkpoint.retirements().get(&peer.account),
        Some(&retire.unsigned.operation_id)
    );
}
