use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    document_v2::{RelationshipDocumentIdBodyV1, derive_relationship_document_id},
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, PacketId,
        RelationshipFreezeEvidenceId,
    },
    relationship::{
        RelationshipContactRequestedV1, RelationshipEventIdBodyV1, RelationshipEventUnsignedV1,
        RelationshipLaneEventsV1, RelationshipLaneProofV1, SignedRelationshipEventV1,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrierV2,
    relationship_publication::{
        RelationshipDocumentRecordKindV1, RelationshipDocumentRecordV1,
        RelationshipDocumentRecordsV1, RelationshipEventPublicationV1,
        RelationshipGovernanceEvidenceV1, RelationshipPublicationStateV1,
        RelationshipPublicationV1, RelationshipStagingHashBodyV1, RelationshipStagingV1,
        derive_relationship_proof_hash, derive_relationship_staging_hash,
    },
    relationship_smt::{
        FrozenRelationshipLaneProofV1, RelationshipLaneFreezeOpeningV1,
        RelationshipLaneFreezeOpeningsV1, RelationshipLaneHeadV1, RelationshipLaneMapV1,
        derive_relationship_lane_map_key,
    },
    wire::{Ed25519SignatureV1, RelationshipEventKindV1, WireVersionV1},
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v2/relationship-publication-vectors.txt");

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn event() -> SignedRelationshipEventV1 {
    let selected = RelationshipContactRequestedV1 {
        version: WireVersionV1::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account: account(2),
    };
    let id_body = RelationshipEventIdBodyV1 {
        version: WireVersionV1::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: 1_700_000_000_000,
        event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEventV1 {
        version: WireVersionV1::new(),
        unsigned: RelationshipEventUnsignedV1 {
            version: WireVersionV1::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519SignatureV1::from_bytes([6; 64]),
    }
}

fn staging() -> RelationshipStagingV1 {
    let event = event();
    let target_event_id = event.unsigned.event_id;
    let descriptor = RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: account(1),
        peer_account: account(2),
        generation: 1,
    };
    let proof = RelationshipLaneProofCarrierV2::active(RelationshipLaneProofV1 {
        version: WireVersionV1::new(),
        target_event_id,
        events: RelationshipLaneEventsV1::new(vec![event.clone()]).unwrap(),
    });
    let records = RelationshipDocumentRecordsV1::new(vec![
        RelationshipDocumentRecordV1::relationship_event(&event).unwrap(),
    ])
    .unwrap();
    let body = RelationshipStagingHashBodyV1 {
        version: WireVersionV1::new(),
        local_account: account(1),
        packet_id: PacketId::from_bytes([7; 32]),
        delivery_id: DeliveryId::from_bytes([8; 16]),
        delivery_revision: 0,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidenceV1::new(Vec::new()).unwrap(),
        records,
    };
    let staging_hash = derive_relationship_staging_hash(&body).unwrap();
    RelationshipStagingV1 {
        version: body.version,
        local_account: body.local_account,
        packet_id: body.packet_id,
        delivery_id: body.delivery_id,
        delivery_revision: body.delivery_revision,
        target_event_id: body.target_event_id,
        relationship_descriptor: body.relationship_descriptor,
        proof: body.proof,
        governance: body.governance,
        records: body.records,
        staging_hash,
    }
}

fn frozen_staging() -> RelationshipStagingV1 {
    let event = event();
    let target_event_id = event.unsigned.event_id;
    let descriptor = RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: account(1),
        peer_account: account(2),
        generation: 1,
    };
    let head = RelationshipLaneHeadV1 {
        version: WireVersionV1::new(),
        account_id: account(1),
        device_id: event.unsigned.id_body.author_device_id,
        device_generation: 1,
        peer_account: account(2),
        lane_seq: 1,
        event_id: target_event_id,
    };
    let map = RelationshipLaneMapV1::from_heads(std::slice::from_ref(&head)).unwrap();
    let map_key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
    let opening = RelationshipLaneFreezeOpeningV1 {
        version: WireVersionV1::new(),
        revoke_governance_op_id: GovernanceOpId::from_bytes([9; 32]),
        map_key,
        lane_head: head,
        proof: map.opening(map_key).unwrap(),
    };
    let proof = RelationshipLaneProofCarrierV2::frozen(FrozenRelationshipLaneProofV1 {
        version: WireVersionV1::new(),
        target_event_id,
        events: RelationshipLaneEventsV1::new(vec![event.clone()]).unwrap(),
        freeze_openings: RelationshipLaneFreezeOpeningsV1::new(vec![opening.clone()]).unwrap(),
    });
    let records = RelationshipDocumentRecordsV1::new(vec![
        RelationshipDocumentRecordV1::relationship_event(&event).unwrap(),
        RelationshipDocumentRecordV1::freeze_opening(&descriptor, &opening).unwrap(),
    ])
    .unwrap();
    let body = RelationshipStagingHashBodyV1 {
        version: WireVersionV1::new(),
        local_account: account(1),
        packet_id: PacketId::from_bytes([10; 32]),
        delivery_id: DeliveryId::from_bytes([11; 16]),
        delivery_revision: 0,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidenceV1::new(Vec::new()).unwrap(),
        records,
    };
    let staging_hash = derive_relationship_staging_hash(&body).unwrap();
    RelationshipStagingV1 {
        version: body.version,
        local_account: body.local_account,
        packet_id: body.packet_id,
        delivery_id: body.delivery_id,
        delivery_revision: body.delivery_revision,
        target_event_id: body.target_event_id,
        relationship_descriptor: body.relationship_descriptor,
        proof: body.proof,
        governance: body.governance,
        records: body.records,
        staging_hash,
    }
}

#[test]
fn staging_round_trips_with_exact_hash_and_records() {
    let value = staging();
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(
        decode_canonical_body::<RelationshipStagingV1>(&encoded).unwrap(),
        value
    );
    assert_eq!(
        value.proof.target_event_id().unwrap(),
        value.target_event_id
    );
    assert_ne!(
        derive_relationship_proof_hash(&value.proof)
            .unwrap()
            .into_bytes(),
        [0; 32]
    );
    assert_ne!(
        derive_relationship_document_id(&value.relationship_descriptor)
            .unwrap()
            .into_bytes(),
        [0; 32]
    );
}

#[test]
fn staging_hash_and_proof_record_mismatch_fail_closed() {
    let mut hash_tampered = staging();
    hash_tampered.delivery_revision = 2;
    assert!(encode_canonical_body(&hash_tampered).is_err());

    let mut record_tampered = staging();
    record_tampered.records =
        RelationshipDocumentRecordsV1::new(vec![RelationshipDocumentRecordV1 {
            version: WireVersionV1::new(),
            record_kind: RelationshipDocumentRecordKindV1::RELATIONSHIP_EVENT,
            event_id: Some(record_tampered.target_event_id),
            freeze_evidence_id: None,
            value: BoundedBytes::new(Vec::new()).unwrap(),
        }])
        .unwrap();
    assert!(derive_relationship_staging_hash(&record_tampered.hash_body()).is_err());

    let mut signature_tampered = staging();
    let mut different_signature = event();
    different_signature.device_signature = Ed25519SignatureV1::from_bytes([9; 64]);
    signature_tampered.records = RelationshipDocumentRecordsV1::new(vec![
        RelationshipDocumentRecordV1::relationship_event(&different_signature).unwrap(),
    ])
    .unwrap();
    assert!(derive_relationship_staging_hash(&signature_tampered.hash_body()).is_err());
}

#[test]
fn publication_states_are_closed_and_revision_bound() {
    let staged = staging();
    let proof_hash = derive_relationship_proof_hash(&staged.proof).unwrap();
    let document_id = derive_relationship_document_id(&staged.relationship_descriptor).unwrap();
    let mut marker = RelationshipPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staged.local_account,
        packet_id: staged.packet_id,
        delivery_id: staged.delivery_id,
        delivery_revision: staged.delivery_revision,
        target_event_id: staged.target_event_id,
        document_id,
        proof_hash,
        state: RelationshipPublicationStateV1::STAGED,
        published_document_revision: 0,
    };
    assert!(encode_canonical_body(&marker).is_ok());
    marker.state = RelationshipPublicationStateV1::PUBLISHED;
    assert!(encode_canonical_body(&marker).is_err());
    marker.published_document_revision = 1;
    assert!(encode_canonical_body(&marker).is_ok());
    assert!(RelationshipPublicationStateV1::from_code(3).is_err());

    let provenance = RelationshipEventPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staged.local_account,
        target_event_id: staged.target_event_id,
        first_packet_id: staged.packet_id,
    };
    assert!(encode_canonical_body(&provenance).is_ok());
}

#[test]
fn frozen_staging_binds_namespace_order_opening_and_freeze_id() {
    let value = frozen_staging();
    assert_eq!(
        value.records.as_slice()[0].record_kind,
        RelationshipDocumentRecordKindV1::RELATIONSHIP_EVENT
    );
    assert_eq!(
        value.records.as_slice()[1].record_kind,
        RelationshipDocumentRecordKindV1::FREEZE_OPENING
    );
    assert!(encode_canonical_body(&value).is_ok());

    let mut bad_id = value.clone();
    let mut records = bad_id.records.into_inner();
    records[1].freeze_evidence_id = Some(RelationshipFreezeEvidenceId::from_bytes([0; 32]));
    bad_id.records = RelationshipDocumentRecordsV1::new(records).unwrap();
    assert!(derive_relationship_staging_hash(&bad_id.hash_body()).is_err());

    let mut mismatched_opening = value;
    let mut openings = mismatched_opening
        .proof
        .frozen
        .as_mut()
        .unwrap()
        .freeze_openings
        .clone()
        .into_inner();
    openings[0].revoke_governance_op_id = GovernanceOpId::from_bytes([12; 32]);
    mismatched_opening
        .proof
        .frozen
        .as_mut()
        .unwrap()
        .freeze_openings = RelationshipLaneFreezeOpeningsV1::new(openings).unwrap();
    assert!(derive_relationship_staging_hash(&mismatched_opening.hash_body()).is_err());
}

#[test]
fn staging_decoder_rejects_bytes_beyond_hard_cap() {
    let oversized = vec![0; 524_289];
    assert!(matches!(
        decode_canonical_body::<RelationshipStagingV1>(&oversized),
        Err(CanonicalWireError::BodyTooLarge {
            actual: 524_289,
            max: 524_288,
            ..
        })
    ));
}

#[test]
fn relationship_publication_hash_vectors_are_exact() {
    let value = frozen_staging();
    assert_eq!(
        derive_relationship_proof_hash(&value.proof)
            .unwrap()
            .into_bytes(),
        [
            46, 68, 107, 203, 94, 122, 64, 23, 248, 185, 184, 136, 115, 252, 198, 58, 243, 107, 74,
            248, 27, 208, 235, 52, 97, 250, 114, 24, 164, 162, 126, 231,
        ]
    );
    assert_eq!(
        value.staging_hash.into_bytes(),
        [
            7, 168, 122, 184, 229, 141, 33, 49, 166, 210, 44, 238, 244, 200, 113, 252, 194, 155, 5,
            116, 251, 176, 101, 32, 61, 211, 111, 225, 141, 243, 17, 87,
        ]
    );
}

#[test]
fn checked_in_relationship_publication_records_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = persisted_vectors();
    assert_eq!(expected.len(), actual.len());
    for (name, bytes) in actual {
        assert_eq!(
            expected.get(name).unwrap(),
            &bytes,
            "vector changed: {name}"
        );
    }
}

#[test]
#[ignore = "manual relationship publication fixture regeneration"]
fn print_relationship_publication_record_vectors() {
    let mut output = String::from("# Hub V2 relationship publication persisted vectors.\n");
    for (name, bytes) in persisted_vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
}

fn persisted_vectors() -> Vec<(&'static str, Vec<u8>)> {
    let staged = frozen_staging();
    let marker = RelationshipPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staged.local_account,
        packet_id: staged.packet_id,
        delivery_id: staged.delivery_id,
        delivery_revision: staged.delivery_revision,
        target_event_id: staged.target_event_id,
        document_id: derive_relationship_document_id(&staged.relationship_descriptor).unwrap(),
        proof_hash: derive_relationship_proof_hash(&staged.proof).unwrap(),
        state: RelationshipPublicationStateV1::STAGED,
        published_document_revision: 0,
    };
    let provenance = RelationshipEventPublicationV1 {
        version: WireVersionV1::new(),
        local_account: staged.local_account,
        target_event_id: staged.target_event_id,
        first_packet_id: staged.packet_id,
    };
    vec![
        (
            "publication-staged",
            encode_canonical_body(&marker).unwrap(),
        ),
        (
            "event-publication",
            encode_canonical_body(&provenance).unwrap(),
        ),
        (
            "relationship-staging",
            encode_canonical_body(&staged).unwrap(),
        ),
    ]
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').unwrap();
            assert_eq!(hex.len() % 2, 0);
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}
