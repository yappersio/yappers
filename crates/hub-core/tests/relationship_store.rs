#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::BoundedBytes,
    codec::decode_canonical_body,
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{AccountId, DeviceId, DocumentId, ManifestId, OperationId, RelationshipEventId},
    relationship::{
        RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_policy::{
        RelationshipLaneOverflowWitnessHash, RelationshipSelectorOverflowWitnessHash,
    },
    relationship_store::{
        RELATIONSHIP_LANE_QUARANTINE_ENTRIES, RELATIONSHIP_PEER_GATE_ENTRIES,
        RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES, RelationshipLaneEventSetEntries,
        RelationshipLaneEventSetEntry, RelationshipLaneEventSetHash,
        RelationshipLaneEventSetHashBody, RelationshipLaneQuarantineState,
        RelationshipLaneRawHeads, RelationshipLaneReductionOutcome, RelationshipPeerHold,
        RelationshipPeerHoldReason, RelationshipPeerSafetyGate, RelationshipQuarantineEntries,
        RelationshipQuarantineEntry, RelationshipQuarantineEntryKind,
        RelationshipQuarantineFrontier, RelationshipQuarantineSetHash,
        RelationshipQuarantineSetHashBody, RelationshipSelectorQuarantine,
        RelationshipStoreShapeError, StoredRelationshipLaneQuarantine,
        StoredRelationshipLaneReduction, derive_relationship_lane_event_set_hash,
        derive_relationship_quarantine_set_hash, derive_relationship_signed_event_digest,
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

fn signed_event() -> SignedRelationshipEvent {
    let selected = hub_core::relationship::RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: hub_core::ids::FriendRequestId::from_bytes([7; 16]),
        peer_account: account(2),
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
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

fn lane_quarantine(
    device_byte: u8,
    state: RelationshipLaneQuarantineState,
) -> StoredRelationshipLaneQuarantine {
    StoredRelationshipLaneQuarantine::new(
        account(1),
        account(1),
        account(2),
        DeviceId::from_bytes([device_byte; 32]),
        1,
        RelationshipLaneOverflowWitnessHash::from_bytes([5; 32]),
        state,
        (state == RelationshipLaneQuarantineState::PUBLISHED).then(|| operation_id(6)),
    )
    .unwrap()
}

fn selector_quarantine() -> RelationshipSelectorQuarantine {
    RelationshipSelectorQuarantine::new(
        account(1),
        account(1),
        account(2),
        RelationshipSelectorOverflowWitnessHash::from_bytes([7; 32]),
        RelationshipLaneQuarantineState::UNPUBLISHED,
        None,
    )
    .unwrap()
}

fn peer_gate() -> RelationshipPeerSafetyGate {
    let document_id = relationship_document_id(account(1), account(2));
    let hold = RelationshipPeerHold::new(
        account(1),
        document_id,
        account(2),
        RelationshipPeerHoldReason::AUTHORITY_CHANGED,
    )
    .unwrap();
    RelationshipPeerSafetyGate::new(account(1), document_id, account(2), 3, Some(hold)).unwrap()
}

fn lane_quarantine_entries(count: usize) -> Vec<RelationshipQuarantineEntry> {
    (0..count)
        .map(|index| {
            RelationshipQuarantineEntry::lane(
                StoredRelationshipLaneQuarantine::new(
                    account(1),
                    account(1),
                    account(2),
                    DeviceId::from_bytes(indexed_bytes(index)),
                    1,
                    RelationshipLaneOverflowWitnessHash::from_bytes([5; 32]),
                    RelationshipLaneQuarantineState::UNPUBLISHED,
                    None,
                )
                .unwrap(),
            )
        })
        .collect()
}

fn selector_quarantine_entries(count: usize) -> Vec<RelationshipQuarantineEntry> {
    (0..count)
        .map(|index| {
            RelationshipQuarantineEntry::selector(
                RelationshipSelectorQuarantine::new(
                    account(1),
                    account(1),
                    AccountId::from_bytes(indexed_bytes(index)),
                    RelationshipSelectorOverflowWitnessHash::from_bytes([7; 32]),
                    RelationshipLaneQuarantineState::UNPUBLISHED,
                    None,
                )
                .unwrap(),
            )
        })
        .collect()
}

fn peer_gate_entries(count: usize) -> Vec<RelationshipQuarantineEntry> {
    let mut entries: Vec<_> = (0..count)
        .map(|index| {
            let peer_account = AccountId::from_bytes(indexed_bytes(index));
            RelationshipQuarantineEntry::peer_gate(
                RelationshipPeerSafetyGate::new(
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
        "4c6eeeedc332ca49ca0646fec46d44e48d4737e84b9c258c3fb9b93b9a824cba"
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
        "b52a0eb1cf027ff5d505be1328f05c4a0478e81685c3df71b5cdee87c9a2c285"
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
fn quarantine_closed_codes_reject_unknown_values() {
    assert_eq!(RelationshipLaneQuarantineState::UNPUBLISHED.code(), 1);
    assert_eq!(RelationshipLaneQuarantineState::PUBLISHED.code(), 2);
    assert_eq!(RelationshipQuarantineEntryKind::LANE.code(), 1);
    assert_eq!(RelationshipQuarantineEntryKind::SELECTOR.code(), 2);
    assert_eq!(RelationshipQuarantineEntryKind::PEER_GATE.code(), 3);
    assert_eq!(RelationshipPeerHoldReason::GOVERNANCE_CAPACITY.code(), 1);
    assert_eq!(RelationshipPeerHoldReason::DOCUMENT_CAPACITY.code(), 2);
    assert_eq!(RelationshipPeerHoldReason::RELATIONSHIP_CAPACITY.code(), 3);
    assert_eq!(RelationshipPeerHoldReason::AUTHORITY_CHANGED.code(), 4);

    assert_eq!(
        RelationshipLaneQuarantineState::from_code(3)
            .unwrap_err()
            .code(),
        3
    );
    assert_eq!(
        RelationshipQuarantineEntryKind::from_code(4)
            .unwrap_err()
            .code(),
        4
    );
    assert_eq!(
        RelationshipPeerHoldReason::from_code(5).unwrap_err().code(),
        5
    );
    let unknown = postcard::to_allocvec(&9_u16).unwrap();
    assert!(postcard::from_bytes::<RelationshipLaneQuarantineState>(&unknown).is_err());
    assert!(postcard::from_bytes::<RelationshipQuarantineEntryKind>(&unknown).is_err());
    assert!(postcard::from_bytes::<RelationshipPeerHoldReason>(&unknown).is_err());
}

#[test]
fn quarantine_state_and_selectors_are_strict() {
    assert_eq!(
        StoredRelationshipLaneQuarantine::new(
            account(1),
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            1,
            RelationshipLaneOverflowWitnessHash::from_bytes([4; 32]),
            RelationshipLaneQuarantineState::UNPUBLISHED,
            Some(operation_id(5)),
        )
        .unwrap_err(),
        RelationshipStoreShapeError::QuarantineStateOperationMismatch
    );
    assert_eq!(
        RelationshipSelectorQuarantine::new(
            account(9),
            account(1),
            account(2),
            RelationshipSelectorOverflowWitnessHash::from_bytes([4; 32]),
            RelationshipLaneQuarantineState::PUBLISHED,
            None,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::LocalAccountOutsideSelector
    );
    assert_eq!(
        StoredRelationshipLaneQuarantine::new(
            account(1),
            account(1),
            account(2),
            DeviceId::from_bytes([3; 32]),
            0,
            RelationshipLaneOverflowWitnessHash::from_bytes([4; 32]),
            RelationshipLaneQuarantineState::UNPUBLISHED,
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

#[test]
fn quarantine_entry_requires_exactly_one_matching_value() {
    let lane = lane_quarantine(3, RelationshipLaneQuarantineState::UNPUBLISHED);
    let mut entry = RelationshipQuarantineEntry::lane(lane.clone());
    assert_eq!(entry.lane_value(), Some(&lane));
    assert!(entry.selector_value().is_none());
    assert!(entry.peer_gate_value().is_none());

    entry.selector = Some(selector_quarantine());
    assert_eq!(
        entry.validate_shape().unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryKindMismatch
    );
    entry.selector = None;
    entry.kind = RelationshipQuarantineEntryKind::SELECTOR;
    assert_eq!(
        entry.validate_shape().unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryKindMismatch
    );
}

#[test]
fn quarantine_set_sorts_by_kind_and_exact_raw_key() {
    let lane_one = RelationshipQuarantineEntry::lane(lane_quarantine(
        3,
        RelationshipLaneQuarantineState::UNPUBLISHED,
    ));
    let lane_two = RelationshipQuarantineEntry::lane(lane_quarantine(
        4,
        RelationshipLaneQuarantineState::PUBLISHED,
    ));
    let selector = RelationshipQuarantineEntry::selector(selector_quarantine());
    let gate = RelationshipQuarantineEntry::peer_gate(peer_gate());
    let body = RelationshipQuarantineSetHashBody::from_entries(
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

    let unsorted = RelationshipQuarantineSetHashBody::new(
        account(1),
        RelationshipQuarantineEntries::new(vec![lane_two.clone(), lane_one.clone()]).unwrap(),
    );
    assert_eq!(
        unsorted.unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntriesNotSortedUnique
    );
    let duplicate = RelationshipQuarantineSetHashBody::new(
        account(1),
        RelationshipQuarantineEntries::new(vec![lane_one.clone(), lane_one]).unwrap(),
    );
    assert_eq!(
        duplicate.unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntriesNotSortedUnique
    );
}

#[test]
fn quarantine_set_rejects_wrong_account_and_over_limit() {
    let entry = RelationshipQuarantineEntry::lane(lane_quarantine(
        3,
        RelationshipLaneQuarantineState::UNPUBLISHED,
    ));
    assert_eq!(
        RelationshipQuarantineSetHashBody::new(
            account(9),
            RelationshipQuarantineEntries::new(vec![entry.clone()]).unwrap(),
        )
        .unwrap_err(),
        RelationshipStoreShapeError::QuarantineEntryAccountMismatch
    );
    assert!(
        RelationshipQuarantineEntries::new(vec![entry; 34_305]).is_err(),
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
        RelationshipQuarantineSetHashBody::new(
            account(1),
            RelationshipQuarantineEntries::new(entries).unwrap(),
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
            RelationshipQuarantineSetHashBody::new(
                account(1),
                RelationshipQuarantineEntries::new(entries).unwrap(),
            )
            .unwrap_err(),
            expected
        );
    }
}

#[test]
fn quarantine_frontier_enforces_each_per_kind_boundary() {
    let hash = RelationshipQuarantineSetHash::from_bytes([9; 32]);
    for (lane_count, selector_count, peer_gate_count) in [
        (RELATIONSHIP_LANE_QUARANTINE_ENTRIES as u32, 0, 0),
        (0, RELATIONSHIP_SELECTOR_QUARANTINE_ENTRIES as u32, 0),
        (0, 0, RELATIONSHIP_PEER_GATE_ENTRIES as u32),
    ] {
        RelationshipQuarantineFrontier::new(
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
            RelationshipQuarantineFrontier::new(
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
    let empty = RelationshipQuarantineFrontier::empty(account(1)).unwrap();
    assert_eq!(empty.revision, 0);
    assert_eq!(empty.lane_count, 0);

    let advanced_empty =
        RelationshipQuarantineFrontier::new(account(1), 7, empty.set_hash, 0, 0, 0).unwrap();
    assert_eq!(advanced_empty.revision, 7);
    assert_eq!(
        RelationshipQuarantineFrontier::new(
            account(1),
            7,
            RelationshipQuarantineSetHash::from_bytes([9; 32]),
            0,
            0,
            0,
        )
        .unwrap_err(),
        RelationshipStoreShapeError::InvalidEmptyQuarantineFrontier
    );
    assert_eq!(
        RelationshipQuarantineFrontier::new(account(1), 0, empty.set_hash, 1, 0, 0).unwrap_err(),
        RelationshipStoreShapeError::NonemptyQuarantineFrontierRevision
    );
    assert_eq!(
        RelationshipQuarantineFrontier::new(account(1), 1, empty.set_hash, 1, 0, 0).unwrap_err(),
        RelationshipStoreShapeError::NonemptyQuarantineFrontierHash
    );
    assert_eq!(
        RelationshipQuarantineFrontier::new(
            account(1),
            1,
            RelationshipQuarantineSetHash::from_bytes([9; 32]),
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
    let body = RelationshipQuarantineSetHashBody::from_entries(
        account(1),
        vec![
            RelationshipQuarantineEntry::lane(lane_quarantine(
                3,
                RelationshipLaneQuarantineState::PUBLISHED,
            )),
            RelationshipQuarantineEntry::selector(selector_quarantine()),
            RelationshipQuarantineEntry::peer_gate(peer_gate()),
        ],
    )
    .unwrap();
    let hash = derive_relationship_quarantine_set_hash(&body).unwrap();
    let frontier = RelationshipQuarantineFrontier::new(account(1), 4, hash, 1, 1, 1).unwrap();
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
        decode_canonical_body::<RelationshipQuarantineSetHashBody>(
            &encode_canonical_body(&body).unwrap()
        )
        .unwrap(),
        body
    );
}
