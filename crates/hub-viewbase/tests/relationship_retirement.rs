use std::collections::BTreeMap;

use hub_core::{
    account_view::{AccountDocumentFrontier, AccountEvidenceFrontier, AccountViewCheckpoint},
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{
        DomainOperationPayload, GovernanceRefs, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{
        AccountId, DocumentId, FriendRequestId, IrohEndpointId, OperationId,
        PeerGovernanceEvidenceSetHash, RelationshipEventId, ScopeId,
    },
    peer_governance::PeerGovernanceFrontier,
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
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

#[path = "../../hub-core/tests/support/mailbox_request.rs"]
mod canonical_fixture;

#[derive(Clone)]
enum Event {
    Request(hub_core::mailbox::request::RequestPlain),
    Lane(SignedRelationshipEvent),
}
impl Event {
    fn id(&self) -> RelationshipEventId {
        match self {
            Self::Request(r) => {
                hub_core::relationship_publication::derive_relationship_mailbox_request_id(r)
                    .unwrap()
            }
            Self::Lane(e) => e.unsigned.event_id,
        }
    }
}

struct Actor {
    root: hub_crypto::RootSigningKey,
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
            root,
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
    ) -> Event {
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
        Event::Lane(
            self.device
                .sign_relationship_event(RelationshipEventUnsigned {
                    version: WireVersion::new(),
                    event_id: derive_relationship_event_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap(),
        )
    }
}

fn pair(
    local: &Actor,
    peer: &Actor,
    local_events: &[Event],
    peer_events: &[Event],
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
    pair.retirement_frontier()
}

fn unknown_kind() -> PrivateRelationshipPolicyCode {
    postcard::from_bytes(&postcard::to_allocvec(&99_u16).unwrap()).unwrap()
}

fn friendship(local: &Actor, peer: &Actor) -> (Event, Event, Event) {
    let request = peer.request(local.account, 1);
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
            requested_event_id: request.id(),
        })
        .unwrap(),
        vec![request.id()],
    );
    let removed = local.event(
        peer.account,
        2,
        Some(accepted.id()),
        RelationshipEventKind::CONTACT_REMOVED,
        encode_canonical_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id,
            peer_account: peer.account,
            accepted_event_id: accepted.id(),
        })
        .unwrap(),
        vec![accepted.id()],
    );
    (request, accepted, removed)
}

#[path = "relationship_retirement/checkpoint.rs"]
mod checkpoint;
#[path = "relationship_retirement/lifecycle.rs"]
mod lifecycle;
#[path = "relationship_retirement/policy.rs"]
mod policy;
#[path = "relationship_retirement/requests.rs"]
mod requests;
