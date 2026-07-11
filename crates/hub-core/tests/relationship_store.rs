use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    document_v2::{RelationshipDocumentIdBodyV1, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, RelationshipEventId},
    relationship::{
        RelationshipCausalParentsV1, RelationshipEventIdBodyV1, RelationshipEventUnsignedV1,
        SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_policy::{
        RelationshipLaneOverflowWitnessHashV1, RelationshipSelectorOverflowWitnessHashV1,
    },
    relationship_store::{
        RELATIONSHIP_LANE_QUARANTINE_ENTRIES, RELATIONSHIP_PEER_GATE_ENTRIES,
        RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES, RelationshipLaneEventSetEntriesV1,
        RelationshipLaneEventSetEntryV1, RelationshipLaneEventSetHashBodyV1,
        RelationshipLaneEventSetHashV1, RelationshipLaneQuarantineStateV1,
        RelationshipLaneQuarantineV1, RelationshipLaneRawHeadsV1,
        RelationshipLaneReductionOutcomeV1, RelationshipLaneReductionV1,
        RelationshipPeerHoldReasonV1, RelationshipPeerHoldV1, RelationshipPeerSafetyGateV1,
        RelationshipQuarantineEntriesV1, RelationshipQuarantineEntryKindV1,
        RelationshipQuarantineEntryV1, RelationshipQuarantineFrontierV1,
        RelationshipQuarantineSetHashBodyV1, RelationshipQuarantineSetHashV1,
        RelationshipSelectorQuarantineV1, RelationshipStoreShapeError,
        derive_relationship_lane_event_set_hash, derive_relationship_quarantine_set_hash,
        derive_relationship_signed_event_digest,
    },
    wire::{Ed25519SignatureV1, RelationshipEventKindV1, WireVersionV1},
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
    derive_relationship_document_id(&RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    })
    .unwrap()
}

fn operation_id(byte: u8) -> OperationId {
    OperationId::from_bytes([byte; 32])
}

fn indexed_bytes(index: usize) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[24..].copy_from_slice(&(index as u64).to_be_bytes());
    bytes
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

fn lane_quarantine(
    device_byte: u8,
    state: RelationshipLaneQuarantineStateV1,
) -> RelationshipLaneQuarantineV1 {
    RelationshipLaneQuarantineV1::new(
        account(1),
        account(1),
        account(2),
        DeviceId::from_bytes([device_byte; 32]),
        1,
        RelationshipLaneOverflowWitnessHashV1::from_bytes([5; 32]),
        state,
        (state == RelationshipLaneQuarantineStateV1::PUBLISHED).then(|| operation_id(6)),
    )
    .unwrap()
}

fn selector_quarantine() -> RelationshipSelectorQuarantineV1 {
    RelationshipSelectorQuarantineV1::new(
        account(1),
        account(1),
        account(2),
        RelationshipSelectorOverflowWitnessHashV1::from_bytes([7; 32]),
        RelationshipLaneQuarantineStateV1::UNPUBLISHED,
        None,
    )
    .unwrap()
}

fn peer_gate() -> RelationshipPeerSafetyGateV1 {
    let document_id = relationship_document_id(account(1), account(2));
    let hold = RelationshipPeerHoldV1::new(
        account(1),
        document_id,
        account(2),
        RelationshipPeerHoldReasonV1::AUTHORITY_CHANGED,
    )
    .unwrap();
    RelationshipPeerSafetyGateV1::new(account(1), document_id, account(2), 3, Some(hold)).unwrap()
}

fn lane_quarantine_entries(count: usize) -> Vec<RelationshipQuarantineEntryV1> {
    (0..count)
        .map(|index| {
            RelationshipQuarantineEntryV1::lane(
                RelationshipLaneQuarantineV1::new(
                    account(1),
                    account(1),
                    account(2),
                    DeviceId::from_bytes(indexed_bytes(index)),
                    1,
                    RelationshipLaneOverflowWitnessHashV1::from_bytes([5; 32]),
                    RelationshipLaneQuarantineStateV1::UNPUBLISHED,
                    None,
                )
                .unwrap(),
            )
        })
        .collect()
}

fn selector_quarantine_entries(count: usize) -> Vec<RelationshipQuarantineEntryV1> {
    (0..count)
        .map(|index| {
            RelationshipQuarantineEntryV1::selector(
                RelationshipSelectorQuarantineV1::new(
                    account(1),
                    account(1),
                    AccountId::from_bytes(indexed_bytes(index)),
                    RelationshipSelectorOverflowWitnessHashV1::from_bytes([7; 32]),
                    RelationshipLaneQuarantineStateV1::UNPUBLISHED,
                    None,
                )
                .unwrap(),
            )
        })
        .collect()
}

fn peer_gate_entries(count: usize) -> Vec<RelationshipQuarantineEntryV1> {
    let mut entries: Vec<_> = (0..count)
        .map(|index| {
            let peer_account = AccountId::from_bytes(indexed_bytes(index));
            RelationshipQuarantineEntryV1::peer_gate(
                RelationshipPeerSafetyGateV1::new(
                    account(1),
                    relationship_document_id(account(1), peer_account),
                    peer_account,
                    1,
                    None,
                )
                .unwrap(),
            )
        })
        .collect();
    entries.sort_unstable_by_key(|entry| entry.peer_gate.as_ref().unwrap().document_id);
    entries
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

#[test]
fn quarantine_closed_codes_reject_unknown_values() {
    assert_eq!(RelationshipLaneQuarantineStateV1::UNPUBLISHED.code(), 1);
    assert_eq!(RelationshipLaneQuarantineStateV1::PUBLISHED.code(), 2);
    assert_eq!(RelationshipQuarantineEntryKindV1::LANE.code(), 1);
    assert_eq!(RelationshipQuarantineEntryKindV1::SELECTOR.code(), 2);
    assert_eq!(RelationshipQuarantineEntryKindV1::PEER_GATE.code(), 3);
    assert_eq!(RelationshipPeerHoldReasonV1::GOVERNANCE_CAPACITY.code(), 1);
    assert_eq!(RelationshipPeerHoldReasonV1::DOCUMENT_CAPACITY.code(), 2);
    assert_eq!(
        RelationshipPeerHoldReasonV1::RELATIONSHIP_CAPACITY.code(),
        3
    );
    assert_eq!(RelationshipPeerHoldReasonV1::AUTHORITY_CHANGED.code(), 4);

    assert_eq!(
        RelationshipLaneQuarantineStateV1::from_code(3)
            .unwrap_err()
            .code(),
        3
    );
    assert_eq!(
        RelationshipQuarantineEntryKindV1::from_code(4)
            .unwrap_err()
            .code(),
        4
    );
    assert_eq!(
        RelationshipPeerHoldReasonV1::from_code(5)
            .unwrap_err()
            .code(),
        5
    );
    let unknown = postcard::to_allocvec(&9_u16).unwrap();
    assert!(postcard::from_bytes::<RelationshipLaneQuarantineStateV1>(&unknown).is_err());
    assert!(postcard::from_bytes::<RelationshipQuarantineEntryKindV1>(&unknown).is_err());
    assert!(postcard::from_bytes::<RelationshipPeerHoldReasonV1>(&unknown).is_err());
}

#[test]
fn quarantine_state_and_selectors_are_strict() {
    assert_eq!(
        RelationshipLaneQuarantineV1::new(
            account(1),
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneOverflowWitnessHashV1::from_bytes([4; 32]),
            RelationshipLaneQuarantineStateV1::UNPUBLISHED,
            Some(operation_id(5)),
        )
        .unwrap_err(),
        RelationshipStoreShapeError::QuarantineStateOperationMismatch
    );
    assert_eq!(
        RelationshipSelectorQuarantineV1::new(
            account(9),
            account(1),
            account(2),
            RelationshipSelectorOverflowWitnessHashV1::from_bytes([4; 32]),
            RelationshipLaneQuarantineStateV1::PUBLISHED,
            None,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::LocalAccountOutsideSelector
    );
    assert_eq!(
        RelationshipLaneQuarantineV1::new(
            account(1),
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            0,
            RelationshipLaneOverflowWitnessHashV1::from_bytes([4; 32]),
            RelationshipLaneQuarantineStateV1::UNPUBLISHED,
            None,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::InvalidDeviceGeneration
    );
}

#[test]
fn peer_gate_requires_active_state_and_matching_hold_provenance() {
    let gate_document_id = relationship_document_id(account(1), account(3));
    assert_eq!(
        RelationshipPeerSafetyGateV1::new(account(1), gate_document_id, account(3), 0, None)
            .unwrap_err(),
        RelationshipStoreShapeError::InactivePeerSafetyGate
    );

    let wrong_hold = RelationshipPeerHoldV1::new(
        account(1),
        relationship_document_id(account(1), account(4)),
        account(4),
        RelationshipPeerHoldReasonV1::DOCUMENT_CAPACITY,
    )
    .unwrap();
    assert_eq!(
        RelationshipPeerSafetyGateV1::new(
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
        RelationshipPeerHoldV1::new(
            account(1),
            raw_document_id(9),
            account(2),
            RelationshipPeerHoldReasonV1::AUTHORITY_CHANGED,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::InvalidRelationshipDocumentId
    );
    assert_eq!(
        RelationshipPeerSafetyGateV1::new(account(1), raw_document_id(9), account(2), 1, None,)
            .unwrap_err(),
        RelationshipStoreShapeError::InvalidRelationshipDocumentId
    );

    let document_id = relationship_document_id(account(1), account(2));
    RelationshipPeerHoldV1::new(
        account(1),
        document_id,
        account(2),
        RelationshipPeerHoldReasonV1::AUTHORITY_CHANGED,
    )
    .unwrap();
    RelationshipPeerSafetyGateV1::new(account(1), document_id, account(2), 1, None).unwrap();
}

#[test]
fn quarantine_entry_requires_exactly_one_matching_value() {
    let lane = lane_quarantine(3, RelationshipLaneQuarantineStateV1::UNPUBLISHED);
    let mut entry = RelationshipQuarantineEntryV1::lane(lane.clone());
    assert_eq!(entry.lane_value(), Some(&lane));
    assert!(entry.selector_value().is_none());
    assert!(entry.peer_gate_value().is_none());

    entry.selector = Some(selector_quarantine());
    assert_eq!(
        entry.validate_shape().unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryKindMismatch
    );
    entry.selector = None;
    entry.kind = RelationshipQuarantineEntryKindV1::SELECTOR;
    assert_eq!(
        entry.validate_shape().unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryKindMismatch
    );
}

#[test]
fn quarantine_set_sorts_by_kind_and_exact_raw_key() {
    let lane_one = RelationshipQuarantineEntryV1::lane(lane_quarantine(
        3,
        RelationshipLaneQuarantineStateV1::UNPUBLISHED,
    ));
    let lane_two = RelationshipQuarantineEntryV1::lane(lane_quarantine(
        4,
        RelationshipLaneQuarantineStateV1::PUBLISHED,
    ));
    let selector = RelationshipQuarantineEntryV1::selector(selector_quarantine());
    let gate = RelationshipQuarantineEntryV1::peer_gate(peer_gate());
    let body = RelationshipQuarantineSetHashBodyV1::from_entries(
        account(1),
        vec![
            gate.clone(),
            lane_two.clone(),
            selector.clone(),
            lane_one.clone(),
        ],
    )
    .unwrap();
    assert_eq!(
        body.entries.as_slice(),
        &[lane_one.clone(), lane_two.clone(), selector, gate]
    );

    let unsorted = RelationshipQuarantineSetHashBodyV1::new(
        account(1),
        RelationshipQuarantineEntriesV1::new(vec![lane_two.clone(), lane_one.clone()]).unwrap(),
    );
    assert_eq!(
        unsorted.unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntriesNotSortedUnique
    );
    let duplicate = RelationshipQuarantineSetHashBodyV1::new(
        account(1),
        RelationshipQuarantineEntriesV1::new(vec![lane_one.clone(), lane_one]).unwrap(),
    );
    assert_eq!(
        duplicate.unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntriesNotSortedUnique
    );
}

#[test]
fn quarantine_set_rejects_wrong_account_and_over_limit() {
    let entry = RelationshipQuarantineEntryV1::lane(lane_quarantine(
        3,
        RelationshipLaneQuarantineStateV1::UNPUBLISHED,
    ));
    assert_eq!(
        RelationshipQuarantineSetHashBodyV1::new(
            account(9),
            RelationshipQuarantineEntriesV1::new(vec![entry.clone()]).unwrap(),
        )
        .unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryAccountMismatch
    );
    assert!(
        RelationshipQuarantineEntriesV1::new(vec![entry; 34_305]).is_err(),
        "34,305 entries must exceed the persisted quarantine-set bound"
    );
}

#[test]
fn quarantine_set_enforces_each_per_kind_boundary() {
    for entries in [
        lane_quarantine_entries(RELATIONSHIP_LANE_QUARANTINE_ENTRIES),
        selector_quarantine_entries(RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES),
        peer_gate_entries(RELATIONSHIP_PEER_GATE_ENTRIES),
    ] {
        RelationshipQuarantineSetHashBodyV1::new(
            account(1),
            RelationshipQuarantineEntriesV1::new(entries).unwrap(),
        )
        .unwrap();
    }

    let cases = [
        (
            lane_quarantine_entries(RELATIONSHIP_LANE_QUARANTINE_ENTRIES + 1),
            RelationshipStoreShapeError::LaneQuarantineCountOverflow,
        ),
        (
            selector_quarantine_entries(RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES + 1),
            RelationshipStoreShapeError::SelectorQuarantineCountOverflow,
        ),
        (
            peer_gate_entries(RELATIONSHIP_PEER_GATE_ENTRIES + 1),
            RelationshipStoreShapeError::PeerGateCountOverflow,
        ),
    ];
    for (entries, expected) in cases {
        assert_eq!(
            RelationshipQuarantineSetHashBodyV1::new(
                account(1),
                RelationshipQuarantineEntriesV1::new(entries).unwrap(),
            )
            .unwrap_err(),
            expected
        );
    }
}

#[test]
fn quarantine_frontier_enforces_each_per_kind_boundary() {
    let hash = RelationshipQuarantineSetHashV1::from_bytes([9; 32]);
    for (lane_count, selector_count, peer_gate_count) in [
        (RELATIONSHIP_LANE_QUARANTINE_ENTRIES as u32, 0, 0),
        (0, RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES as u32, 0),
        (0, 0, RELATIONSHIP_PEER_GATE_ENTRIES as u32),
    ] {
        RelationshipQuarantineFrontierV1::new(
            account(1),
            1,
            hash,
            lane_count,
            selector_count,
            peer_gate_count,
        )
        .unwrap();
    }

    for (lane_count, selector_count, peer_gate_count, expected) in [
        (
            RELATIONSHIP_LANE_QUARANTINE_ENTRIES as u32 + 1,
            0,
            0,
            RelationshipStoreShapeError::LaneQuarantineCountOverflow,
        ),
        (
            0,
            RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES as u32 + 1,
            0,
            RelationshipStoreShapeError::SelectorQuarantineCountOverflow,
        ),
        (
            0,
            0,
            RELATIONSHIP_PEER_GATE_ENTRIES as u32 + 1,
            RelationshipStoreShapeError::PeerGateCountOverflow,
        ),
    ] {
        assert_eq!(
            RelationshipQuarantineFrontierV1::new(
                account(1),
                1,
                hash,
                lane_count,
                selector_count,
                peer_gate_count,
            )
            .unwrap_err(),
            expected
        );
    }
}

#[test]
fn quarantine_frontier_preserves_empty_set_revision_aba() {
    let empty = RelationshipQuarantineFrontierV1::empty(account(1)).unwrap();
    assert_eq!(empty.revision, 0);
    assert_eq!(empty.lane_count, 0);

    let advanced_empty =
        RelationshipQuarantineFrontierV1::new(account(1), 7, empty.set_hash, 0, 0, 0).unwrap();
    assert_eq!(advanced_empty.revision, 7);
    assert_eq!(
        RelationshipQuarantineFrontierV1::new(
            account(1),
            7,
            RelationshipQuarantineSetHashV1::from_bytes([9; 32]),
            0,
            0,
            0,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::InvalidEmptyQuarantineFrontier
    );
    assert_eq!(
        RelationshipQuarantineFrontierV1::new(account(1), 0, empty.set_hash, 1, 0, 0).unwrap_err(),
        RelationshipStoreShapeError::NonemptyQuarantineFrontierRevision
    );
    assert_eq!(
        RelationshipQuarantineFrontierV1::new(account(1), 1, empty.set_hash, 1, 0, 0).unwrap_err(),
        RelationshipStoreShapeError::NonemptyQuarantineFrontierHash
    );
    assert_eq!(
        RelationshipQuarantineFrontierV1::new(
            account(1),
            1,
            RelationshipQuarantineSetHashV1::from_bytes([9; 32]),
            34_305,
            0,
            0,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::LaneQuarantineCountOverflow
    );
}

#[test]
fn quarantine_hash_and_frontier_vectors_are_stable() {
    let body = RelationshipQuarantineSetHashBodyV1::from_entries(
        account(1),
        vec![
            RelationshipQuarantineEntryV1::lane(lane_quarantine(
                3,
                RelationshipLaneQuarantineStateV1::PUBLISHED,
            )),
            RelationshipQuarantineEntryV1::selector(selector_quarantine()),
            RelationshipQuarantineEntryV1::peer_gate(peer_gate()),
        ],
    )
    .unwrap();
    let hash = derive_relationship_quarantine_set_hash(&body).unwrap();
    let frontier = RelationshipQuarantineFrontierV1::new(account(1), 4, hash, 1, 1, 1).unwrap();
    assert_eq!(
        hash.as_bytes(),
        &blake3::derive_key(
            "hub.relationship-quarantine-set.v1",
            &encode_canonical_body(&body).unwrap(),
        )
    );

    assert_eq!(
        hex(&encode_canonical_body(&body).unwrap()),
        "0101010101010101010101010101010101010101010101010101010101010101010301010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030301050505050505050505050505050505050505050505050505050505050505050502010606060606060606060606060606060606060606060606060606060606060606000001020001010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010101010102020202020202020202020202020202020202020202020202020202020202020707070707070707070707070707070707070707070707070707070707070707010000010300000101010101010101010101010101010101010101010101010101010101010101010103fc59e0c7a63698b574cc25dbbc4a782a67c54d97bfe8d16a03b9e4c9dd481d0202020202020202020202020202020202020202020202020202020202020202030101010101010101010101010101010101010101010101010101010101010101010103fc59e0c7a63698b574cc25dbbc4a782a67c54d97bfe8d16a03b9e4c9dd481d020202020202020202020202020202020202020202020202020202020202020204"
    );
    assert_eq!(
        hex(hash.as_bytes()),
        "7b8e3e96bfebbd8a74f1ee886bbb22a0c4ecf83a5314b81ebe46e4bed10e5621"
    );
    assert_eq!(
        hex(&encode_canonical_body(&frontier).unwrap()),
        "010101010101010101010101010101010101010101010101010101010101010101047b8e3e96bfebbd8a74f1ee886bbb22a0c4ecf83a5314b81ebe46e4bed10e5621010101"
    );
    assert_eq!(
        decode_canonical_body::<RelationshipQuarantineSetHashBodyV1>(
            &encode_canonical_body(&body).unwrap()
        )
        .unwrap(),
        body
    );
}
