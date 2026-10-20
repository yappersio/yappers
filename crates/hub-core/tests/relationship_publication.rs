#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, decode_canonical_body},
    document::{RelationshipDocumentIdBody, derive_relationship_document_id},
    ids::{
        AccountId, DeliveryId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, PacketId,
        RelationshipFreezeEvidenceId,
    },
    relationship::{
        RelationshipContactRequested, RelationshipEventIdBody, RelationshipEventUnsigned,
        RelationshipLaneEvents, RelationshipLaneProof, SignedRelationshipEvent,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_publication::{
        RelationshipDocumentRecord, RelationshipDocumentRecordKind, RelationshipDocumentRecords,
        RelationshipEventPublication, RelationshipGovernanceEvidence, RelationshipPublication,
        RelationshipPublicationState, RelationshipStaging, RelationshipStagingHashBody,
        derive_relationship_proof_hash, derive_relationship_staging_hash,
    },
    relationship_smt::{
        FrozenRelationshipLaneProof, RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings,
        RelationshipLaneHead, RelationshipLaneMap, derive_relationship_lane_map_key,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};

const GOLDEN: &str =
    include_str!("../../../testdata/wire-protocol/relationship-publication-vectors.txt");

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn event() -> SignedRelationshipEvent {
    let selected = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([3; 16]),
        peer_account: account(2),
        display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account(1),
        peer_account: account(2),
        author_device_id: DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: BoundedVec::new(Vec::new()).unwrap(),
        created_at_ms: 1_700_000_000_000,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([6; 64]),
    }
}

fn staging() -> RelationshipStaging {
    let event = event();
    let target_event_id = event.unsigned.event_id;
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account(1),
        peer_account: account(2),
        generation: 1,
    };
    let proof = RelationshipLaneProofCarrier::active(RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id,
        events: RelationshipLaneEvents::new(vec![event.clone()]).unwrap(),
    });
    let records = RelationshipDocumentRecords::new(vec![
        RelationshipDocumentRecord::relationship_event(&event).unwrap(),
    ])
    .unwrap();
    let body = RelationshipStagingHashBody {
        version: WireVersion::new(),
        local_account: account(1),
        packet_id: PacketId::from_bytes([7; 32]),
        delivery_id: DeliveryId::from_bytes([8; 16]),
        delivery_revision: 0,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidence::new(Vec::new()).unwrap(),
        records,
    };
    let staging_hash = derive_relationship_staging_hash(&body).unwrap();
    RelationshipStaging {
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

fn frozen_staging() -> RelationshipStaging {
    let event = event();
    let target_event_id = event.unsigned.event_id;
    let descriptor = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account(1),
        peer_account: account(2),
        generation: 1,
    };
    let head = RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: account(1),
        device_id: event.unsigned.id_body.author_device_id,
        device_generation: 1,
        peer_account: account(2),
        lane_seq: 1,
        event_id: target_event_id,
    };
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&head)).unwrap();
    let map_key = derive_relationship_lane_map_key(&head.key_body()).unwrap();
    let opening = RelationshipLaneFreezeOpening {
        version: WireVersion::new(),
        revoke_governance_op_id: GovernanceOpId::from_bytes([9; 32]),
        map_key,
        lane_head: head,
        proof: map.opening(map_key).unwrap(),
    };
    let proof = RelationshipLaneProofCarrier::frozen(FrozenRelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id,
        events: RelationshipLaneEvents::new(vec![event.clone()]).unwrap(),
        freeze_openings: RelationshipLaneFreezeOpenings::new(vec![opening.clone()]).unwrap(),
    });
    let records = RelationshipDocumentRecords::new(vec![
        RelationshipDocumentRecord::relationship_event(&event).unwrap(),
        RelationshipDocumentRecord::freeze_opening(&descriptor, &opening).unwrap(),
    ])
    .unwrap();
    let body = RelationshipStagingHashBody {
        version: WireVersion::new(),
        local_account: account(1),
        packet_id: PacketId::from_bytes([10; 32]),
        delivery_id: DeliveryId::from_bytes([11; 16]),
        delivery_revision: 0,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidence::new(Vec::new()).unwrap(),
        records,
    };
    let staging_hash = derive_relationship_staging_hash(&body).unwrap();
    RelationshipStaging {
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
        decode_canonical_body::<RelationshipStaging>(&encoded).unwrap(),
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
    record_tampered.records = RelationshipDocumentRecords::new(vec![RelationshipDocumentRecord {
        version: WireVersion::new(),
        record_kind: RelationshipDocumentRecordKind::RELATIONSHIP_EVENT,
        event_id: Some(record_tampered.target_event_id),
        freeze_evidence_id: None,
        value: BoundedBytes::new(Vec::new()).unwrap(),
    }])
    .unwrap();
    assert!(derive_relationship_staging_hash(&record_tampered.hash_body()).is_err());

    let mut signature_tampered = staging();
    let mut different_signature = event();
    different_signature.device_signature = Ed25519Signature::from_bytes([9; 64]);
    signature_tampered.records = RelationshipDocumentRecords::new(vec![
        RelationshipDocumentRecord::relationship_event(&different_signature).unwrap(),
    ])
    .unwrap();
    assert!(derive_relationship_staging_hash(&signature_tampered.hash_body()).is_err());
}

#[test]
fn publication_states_are_closed_and_revision_bound() {
    let staged = staging();
    let proof_hash = derive_relationship_proof_hash(&staged.proof).unwrap();
    let document_id = derive_relationship_document_id(&staged.relationship_descriptor).unwrap();
    let mut marker = RelationshipPublication {
        version: WireVersion::new(),
        local_account: staged.local_account,
        packet_id: staged.packet_id,
        delivery_id: staged.delivery_id,
        delivery_revision: staged.delivery_revision,
        target_event_id: staged.target_event_id,
        document_id,
        proof_hash,
        state: RelationshipPublicationState::STAGED,
        published_document_revision: 0,
    };
    assert!(encode_canonical_body(&marker).is_ok());
    marker.state = RelationshipPublicationState::PUBLISHED;
    assert!(encode_canonical_body(&marker).is_err());
    marker.published_document_revision = 1;
    assert!(encode_canonical_body(&marker).is_ok());
    assert!(RelationshipPublicationState::from_code(3).is_err());

    let provenance = RelationshipEventPublication {
        version: WireVersion::new(),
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
        RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
    );
    assert_eq!(
        value.records.as_slice()[1].record_kind,
        RelationshipDocumentRecordKind::FREEZE_OPENING
    );
    assert!(encode_canonical_body(&value).is_ok());

    let mut bad_id = value.clone();
    let mut records = bad_id.records.into_inner();
    records[1].freeze_evidence_id = Some(RelationshipFreezeEvidenceId::from_bytes([0; 32]));
    bad_id.records = RelationshipDocumentRecords::new(records).unwrap();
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
        .freeze_openings = RelationshipLaneFreezeOpenings::new(openings).unwrap();
    assert!(derive_relationship_staging_hash(&mismatched_opening.hash_body()).is_err());
}

#[test]
fn staging_decoder_rejects_bytes_beyond_hard_cap() {
    let oversized = vec![0; 524_289];
    assert!(matches!(
        decode_canonical_body::<RelationshipStaging>(&oversized),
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
            0x18, 0x14, 0x86, 0xad, 0xda, 0xd9, 0x81, 0xf7, 0x3e, 0x48, 0x83, 0x9a, 0x01, 0xc7,
            0x09, 0x14, 0x97, 0xf4, 0xac, 0xb3, 0xe8, 0xaf, 0x1e, 0x9a, 0x67, 0x63, 0x43, 0xda,
            0x06, 0xa8, 0xf4, 0x4c,
        ]
    );
    assert_eq!(
        value.staging_hash.into_bytes(),
        [
            12, 79, 157, 106, 25, 163, 117, 8, 155, 79, 221, 207, 80, 128, 100, 155, 171, 37, 113,
            69, 231, 211, 116, 216, 14, 231, 176, 116, 229, 49, 64, 178,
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
    let mut output = String::from("# Hub relationship publication persisted vectors.\n");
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
    let marker = RelationshipPublication {
        version: WireVersion::new(),
        local_account: staged.local_account,
        packet_id: staged.packet_id,
        delivery_id: staged.delivery_id,
        delivery_revision: staged.delivery_revision,
        target_event_id: staged.target_event_id,
        document_id: derive_relationship_document_id(&staged.relationship_descriptor).unwrap(),
        proof_hash: derive_relationship_proof_hash(&staged.proof).unwrap(),
        state: RelationshipPublicationState::STAGED,
        published_document_revision: 0,
    };
    let provenance = RelationshipEventPublication {
        version: WireVersion::new(),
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
