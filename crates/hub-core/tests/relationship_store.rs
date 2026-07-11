use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, ManifestId, RelationshipEventId},
    relationship::{
        RelationshipCausalParentsV1, RelationshipEventIdBodyV1, RelationshipEventUnsignedV1,
        SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_store::{
        RelationshipLaneEventSetEntriesV1, RelationshipLaneEventSetEntryV1,
        RelationshipLaneEventSetHashBodyV1, RelationshipLaneEventSetHashV1,
        RelationshipLaneRawHeadsV1, RelationshipLaneReductionOutcomeV1,
        RelationshipLaneReductionV1, RelationshipStoreShapeError,
        derive_relationship_lane_event_set_hash, derive_relationship_signed_event_digest,
    },
    wire::{Ed25519SignatureV1, RelationshipEventKindV1, WireVersionV1},
};

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn event_id(byte: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([byte; 32])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signed_event() -> SignedRelationshipEventV1 {
    let selected = hub_core::relationship::RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: hub_core::ids::FriendRequestId::from_bytes([7; 16]),
        peer_account: account(2),
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 4,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParentsV1::new(Vec::new()).unwrap(),
        created_at_ms: 6,
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    SignedRelationshipEventV1 {
        version: WireVersionV1::new(),
        unsigned: RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id: derive_relationship_event_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([8; 64]),
    }
}

#[test]
fn digest_and_event_set_hash_vectors_are_stable() {
    let event = signed_event();
    let digest = derive_relationship_signed_event_digest(&event).unwrap();
    assert_eq!(
        hex(digest.as_bytes()),
        "f1d5b3cb192f311437d19066960e8ea0b0f35723a3fa995ea6ef137150de8d0c"
    );

    let body = RelationshipLaneEventSetHashBodyV1::from_events(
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
        "c57f6b0e3b436c49a9ba9ae5dd92ea57f792000e493643d06eca7c7352293c13"
    );

    let encoded = encode_canonical_body(&body).unwrap();
    assert_eq!(
        decode_canonical_body::<RelationshipLaneEventSetHashBodyV1>(&encoded).unwrap(),
        body
    );
}

#[test]
fn event_set_rejects_unsorted_and_duplicate_ids() {
    let entry = |byte| RelationshipLaneEventSetEntryV1 {
        event_id: event_id(byte),
        event_digest: derive_relationship_signed_event_digest(&signed_event()).unwrap(),
    };
    for entries in [vec![entry(2), entry(1)], vec![entry(1), entry(1)]] {
        let result = RelationshipLaneEventSetHashBodyV1::new(
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneEventSetEntriesV1::new(entries).unwrap(),
        );
        assert_eq!(
            result.unwrap_err(),
            RelationshipStoreShapeError::EventSetNotSortedUnique
        );
    }
}

#[test]
fn event_set_constructor_rejects_wrong_selector() {
    let result = RelationshipLaneEventSetHashBodyV1::from_events(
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
        RelationshipLaneReductionV1::new(
            local_account,
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneEventSetHashV1::from_bytes([4; 32]),
            RelationshipLaneReductionOutcomeV1::LINEAR,
            common_seq,
            common_head,
            RelationshipLaneRawHeadsV1::new(heads).unwrap(),
        )
    };

    let valid = make(account(2), 1, Some(event_id(1)), vec![event_id(2)]).unwrap();
    assert_eq!(
        decode_canonical_body::<RelationshipLaneReductionV1>(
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
    assert_eq!(RelationshipLaneReductionOutcomeV1::LINEAR.code(), 1);
    assert_eq!(RelationshipLaneReductionOutcomeV1::FORKED.code(), 2);
    assert_eq!(RelationshipLaneReductionOutcomeV1::GAPPED.code(), 3);
    assert_eq!(
        RelationshipLaneReductionOutcomeV1::from_code(4)
            .unwrap_err()
            .code(),
        4
    );

    let unknown = postcard::to_allocvec(&4_u16).unwrap();
    assert!(postcard::from_bytes::<RelationshipLaneReductionOutcomeV1>(&unknown).is_err());
}

#[test]
fn bounded_event_set_rejects_sixty_five_entries() {
    let entries = (0..65)
        .map(|value| RelationshipLaneEventSetEntryV1 {
            event_id: RelationshipEventId::from_bytes([value; 32]),
            event_digest: derive_relationship_signed_event_digest(&signed_event()).unwrap(),
        })
        .collect();
    assert!(RelationshipLaneEventSetEntriesV1::new(entries).is_err());
}
