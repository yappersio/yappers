//! The saved sibling documents and their first sync message are a frozen format: a crate upgrade
//! that changes these bytes must fail here.

use automerge::{ActorId, AutoCommit, ROOT, ScalarValue, sync::State, transaction::Transactable};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    document::RelationshipDocumentIdBody,
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, RelationshipEventId, ScopeId},
    relationship::{
        RelationshipEventIdBody, RelationshipEventUnsigned, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_publication::RelationshipDocumentRecord,
    wire::{DeviceOperationKind, Ed25519Signature, RelationshipEventKind, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};
use hub_viewbase::{RelationshipDocument, account_document_operation_key};

const RELATIONSHIP_DOCUMENT_SAVE: &str =
    "690ea2d5706bc258d7e9897d680e3118efd842822df9738c7b0500042d7b67ed";
const ACCOUNT_DOCUMENT_SAVE: &str =
    "df8859512f8e7085f939558c7f3e7d9145dbf816ba6f2ea968daad42f832e380";
const FIRST_SYNC_MESSAGE: &str = "c13afc9302ffe47079a2a377c2a1cdb4ccb7688a1b1b861a7f8af241b4a84456";

struct FixedEntropy(u8);

impl EntropySource for FixedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn account() -> AccountId {
    AccountId::from_bytes([1; 32])
}

fn peer() -> AccountId {
    AccountId::from_bytes([2; 32])
}

fn descriptor() -> RelationshipDocumentIdBody {
    RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account(),
        peer_account: peer(),
        generation: 1,
    }
}

fn relationship_event(
    marker: u8,
    lane_seq: u32,
    previous_event_id: Option<RelationshipEventId>,
) -> SignedRelationshipEvent {
    let id_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id: account(),
        peer_account: peer(),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([4; 32]),
        lane_seq,
        previous_event_id,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: u64::from(marker),
        event_kind: RelationshipEventKind::from_code(6).unwrap(),
        event_body: BoundedBytes::new(Vec::new()).unwrap(),
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    }
}

fn relationship_document() -> RelationshipDocument {
    let mut document = RelationshipDocument::new(descriptor()).unwrap();
    let first = relationship_event(10, 1, None);
    let second = relationship_event(11, 2, Some(first.unsigned.event_id));
    for event in [&first, &second] {
        document
            .apply_record(&RelationshipDocumentRecord::relationship_event(event).unwrap())
            .unwrap();
    }
    document
}

fn account_document() -> AutoCommit {
    let device = DeviceKeyBundle::generate(1, &mut FixedEntropy(20)).unwrap();
    let mut document = AutoCommit::new();
    document.set_actor(ActorId::from(vec![9; 32]));
    let mut previous_operation_id = None;
    for (index, marker) in [30_u8, 31].into_iter().enumerate() {
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account(),
            scope_id: ScopeId::from_bytes([20; 32]),
            document_id: DocumentId::from_bytes([21; 32]),
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([22; 32]),
            source_seq: index as u64 + 1,
            previous_operation_id,
            created_at_ms: u64::from(marker),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: DomainOperationPayload::new(vec![marker]).unwrap(),
        };
        let operation = device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        previous_operation_id = Some(operation.unsigned.operation_id);
        document
            .put(
                ROOT,
                account_document_operation_key(operation.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&operation).unwrap()),
            )
            .unwrap();
    }
    document
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

#[test]
fn relationship_document_save_is_pinned() {
    let snapshot = relationship_document().save().unwrap();
    let actual = hash(&snapshot.bytes);
    println!("RELATIONSHIP_DOCUMENT_SAVE={actual}");
    assert_eq!(actual, RELATIONSHIP_DOCUMENT_SAVE);
}

#[test]
fn account_document_save_is_pinned() {
    let bytes = account_document().save();
    let actual = hash(&bytes);
    println!("ACCOUNT_DOCUMENT_SAVE={actual}");
    assert_eq!(actual, ACCOUNT_DOCUMENT_SAVE);
}

#[test]
fn first_sync_message_is_pinned() {
    let mut document = relationship_document();
    let mut state = State::new();
    let message = document.generate_sync_message(&mut state).unwrap();
    let actual = hash(&message.encode());
    println!("FIRST_SYNC_MESSAGE={actual}");
    assert_eq!(actual, FIRST_SYNC_MESSAGE);
}

#[test]
fn a_saved_document_loads_and_lists_its_records() {
    let snapshot = relationship_document().save().unwrap();
    let mut loaded = RelationshipDocument::load(descriptor(), &snapshot.bytes).unwrap();
    let mut ids = loaded
        .records()
        .unwrap()
        .into_iter()
        .filter_map(|record| record.event_id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    let mut expected = vec![
        relationship_event(10, 1, None).unsigned.event_id,
        relationship_event(
            11,
            2,
            Some(relationship_event(10, 1, None).unsigned.event_id),
        )
        .unsigned
        .event_id,
    ];
    expected.sort_unstable();
    assert_eq!(ids, expected);
}
