#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedBytes,
    codec::decode_canonical_body,
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, RelationshipEventId},
    relationship::{
        RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_store::{
        RelationshipLaneEventSetEntries, RelationshipLaneEventSetEntry,
        RelationshipLaneEventSetHash, RelationshipLaneEventSetHashBody, RelationshipLaneRawHeads,
        RelationshipLaneReductionOutcome, RelationshipPeerHold, RelationshipPeerHoldReason,
        RelationshipPeerSafetyGate, RelationshipStoreShapeError, StoredRelationshipLaneReduction,
        derive_relationship_lane_event_set_hash, derive_relationship_signed_event_digest,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn event_id(byte: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([byte; 32])
}

fn raw_document_id(byte: u8) -> DocumentId {
    DocumentId::from_bytes([byte; 32])
}

fn relationship_document_id(local_account: AccountId, peer_account: AccountId) -> DocumentId {
    derive_relationship_document_id(&RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    })
    .unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signed_event() -> SignedRelationshipEvent {
    let selected = hub_core::relationship::RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: hub_core::ids::FriendRequestId::from_bytes([7; 16]),
        peer_account: account(2),
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 4,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![
            hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
        ])
        .unwrap(),
        created_at_ms: 6,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([8; 64]),
    }
}

#[test]
fn digest_and_event_set_hash_vectors_are_stable() {
    let event = signed_event();
    let digest = derive_relationship_signed_event_digest(&event).unwrap();
    assert_eq!(
        hex(digest.as_bytes()),
        "72c86157bead8de5adf9518279925f9dbb61bfacf19ea7531256b393d353be44"
    );

    let body = RelationshipLaneEventSetHashBody::from_events(
        account(1),
        account(2),
        DeviceId::from_bytes([3; 32]),
        4,
        &[event],
    )
    .unwrap();
    let hash = derive_relationship_lane_event_set_hash(&body).unwrap();
    assert_eq!(
        hex(hash.as_bytes()),
        "790b5bcabb21cff6cb054f9323333cc0b05df3e121848db2ee0e590d0b622be0"
    );

    let encoded = encode_canonical_body(&body).unwrap();
    assert_eq!(
        decode_canonical_body::<RelationshipLaneEventSetHashBody>(&encoded).unwrap(),
        body
    );
}

#[test]
fn event_set_rejects_unsorted_and_duplicate_ids() {
    let entry = |byte| RelationshipLaneEventSetEntry {
        event_id: event_id(byte),
        event_digest: derive_relationship_signed_event_digest(&signed_event()).unwrap(),
    };
    for entries in [vec![entry(2), entry(1)], vec![entry(1), entry(1)]] {
        let result = RelationshipLaneEventSetHashBody::new(
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneEventSetEntries::new(entries).unwrap(),
        );
        assert_eq!(
            result.unwrap_err(),
            RelationshipStoreShapeError::EventSetNotSortedUnique
        );
    }
}

#[test]
fn event_set_constructor_rejects_wrong_selector() {
    let result = RelationshipLaneEventSetHashBody::from_events(
        account(9),
        account(2),
        DeviceId::from_bytes([3; 32]),
        4,
        &[signed_event()],
    );
    assert!(matches!(
        result,
        Err(
            hub_core::relationship_store::RelationshipStoreBuildError::Shape(
                RelationshipStoreShapeError::EventSelectorMismatch
            )
        )
    ));
}

#[test]
fn reduction_validates_selector_common_head_and_raw_heads() {
    let make = |local_account, common_seq, common_head, heads: Vec<_>| {
        StoredRelationshipLaneReduction::new(
            local_account,
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneEventSetHash::from_bytes([4; 32]),
            RelationshipLaneReductionOutcome::LINEAR,
            common_seq,
            common_head,
            RelationshipLaneRawHeads::new(heads).unwrap(),
        )
    };

    let valid = make(account(2), 1, Some(event_id(1)), vec![event_id(2)]).unwrap();
    assert_eq!(
        decode_canonical_body::<StoredRelationshipLaneReduction>(
            &encode_canonical_body(&valid).unwrap()
        )
        .unwrap(),
        valid
    );
    assert_eq!(
        make(account(9), 1, Some(event_id(1)), vec![]).unwrap_err(),
        RelationshipStoreShapeError::LocalAccountOutsideSelector
    );
    assert_eq!(
        make(account(1), 0, Some(event_id(1)), vec![]).unwrap_err(),
        RelationshipStoreShapeError::UnexpectedCommonHead
    );
    assert_eq!(
        make(account(1), 1, None, vec![]).unwrap_err(),
        RelationshipStoreShapeError::MissingOrInvalidCommonHead
    );
    assert_eq!(
        make(
            account(1),
            1,
            Some(event_id(1)),
            vec![event_id(2), event_id(1)]
        )
        .unwrap_err(),
        RelationshipStoreShapeError::RawHeadsNotSortedUnique
    );
}

#[test]
fn reduction_outcome_is_closed() {
    assert_eq!(RelationshipLaneReductionOutcome::LINEAR.code(), 1);
    assert_eq!(RelationshipLaneReductionOutcome::FORKED.code(), 2);
    assert_eq!(RelationshipLaneReductionOutcome::GAPPED.code(), 3);
    assert_eq!(
        RelationshipLaneReductionOutcome::from_code(4)
            .unwrap_err()
            .code(),
        4
    );

    let unknown = postcard::to_allocvec(&4_u16).unwrap();
    assert!(postcard::from_bytes::<RelationshipLaneReductionOutcome>(&unknown).is_err());
}

#[test]
fn bounded_event_set_rejects_sixty_five_entries() {
    let entries = (0..65)
        .map(|value| RelationshipLaneEventSetEntry {
            event_id: RelationshipEventId::from_bytes([value; 32]),
            event_digest: derive_relationship_signed_event_digest(&signed_event()).unwrap(),
        })
        .collect();
    assert!(RelationshipLaneEventSetEntries::new(entries).is_err());
}

#[test]
fn peer_gate_requires_active_state_and_matching_hold_provenance() {
    let gate_document_id = relationship_document_id(account(1), account(3));
    assert_eq!(
        RelationshipPeerSafetyGate::new(account(1), gate_document_id, account(3), 0, None)
            .unwrap_err(),
        RelationshipStoreShapeError::InactivePeerSafetyGate
    );

    let wrong_hold = RelationshipPeerHold::new(
        account(1),
        relationship_document_id(account(1), account(4)),
        account(4),
        RelationshipPeerHoldReason::DOCUMENT_CAPACITY,
    )
    .unwrap();
    assert_eq!(
        RelationshipPeerSafetyGate::new(
            account(1),
            gate_document_id,
            account(3),
            0,
            Some(wrong_hold),
        )
        .unwrap_err(),
        RelationshipStoreShapeError::PeerHoldSelectorMismatch
    );
}

#[test]
fn peer_hold_and_gate_require_exact_relationship_document_id() {
    assert_eq!(
        RelationshipPeerHold::new(
            account(1),
            raw_document_id(9),
            account(2),
            RelationshipPeerHoldReason::AUTHORITY_CHANGED,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::InvalidRelationshipDocumentId
    );
    assert_eq!(
        RelationshipPeerSafetyGate::new(account(1), raw_document_id(9), account(2), 1, None,)
            .unwrap_err(),
        RelationshipStoreShapeError::InvalidRelationshipDocumentId
    );

    let document_id = relationship_document_id(account(1), account(2));
    RelationshipPeerHold::new(
        account(1),
        document_id,
        account(2),
        RelationshipPeerHoldReason::AUTHORITY_CHANGED,
    )
    .unwrap();
    RelationshipPeerSafetyGate::new(account(1), document_id, account(2), 1, None).unwrap();
}
