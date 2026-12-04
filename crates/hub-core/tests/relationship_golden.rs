#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBody,
    domains::{SignatureDomain, signature_preimage},
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, OperationId,
        RelationshipEventId,
    },
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        RelationshipRequestWithdrawn, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    relationship_smt::RelationshipLaneHead,
    wire::{
        Ed25519Signature, GovernanceActionKind, RelationshipEventKind, SparseMerkleRoot,
        WireVersion,
    },
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v1/relationship-vectors.txt");

#[test]
fn checked_in_relationship_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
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
#[ignore = "manual relationship fixture regeneration"]
fn print_relationship_vectors() {
    let mut output = String::new();
    output.push_str("# Hub relationship event V1 canonical vectors.\n");
    for (name, bytes) in vectors() {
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

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let request = RelationshipEventId::from_bytes([9; 32]);
    let accepted = event(
        1,
        None,
        vec![request],
        RelationshipEventKind::CONTACT_ACCEPTED,
        &RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([6; 16]),
            peer_account: AccountId::from_bytes([2; 32]),
            requested_event_id: request,
        },
    );
    let withdrawn = event(
        2,
        Some(accepted.unsigned.event_id),
        vec![request],
        RelationshipEventKind::REQUEST_WITHDRAWN,
        &RelationshipRequestWithdrawn {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([6; 16]),
            peer_account: AccountId::from_bytes([2; 32]),
            requested_event_id: request,
        },
    );
    let removed = event(
        3,
        Some(withdrawn.unsigned.event_id),
        vec![accepted.unsigned.event_id],
        RelationshipEventKind::CONTACT_REMOVED,
        &RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([6; 16]),
            peer_account: AccountId::from_bytes([2; 32]),
            accepted_event_id: accepted.unsigned.event_id,
        },
    );
    let mut output = Vec::new();
    append("accepted", &accepted, &mut output);
    append("withdrawn", &withdrawn, &mut output);
    append("removed", &removed, &mut output);
    let active_proof = RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: withdrawn.unsigned.event_id,
        events: RelationshipLaneEvents::new(vec![accepted, withdrawn]).unwrap(),
    };
    output.push((
        "active-lane-proof",
        encode_canonical_body(&active_proof).unwrap(),
    ));
    output.push((
        "active-lane-proof-carrier",
        encode_canonical_body(&RelationshipLaneProofCarrier::active(active_proof)).unwrap(),
    ));
    output.push((
        "lane-head",
        encode_canonical_body(&RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: AccountId::from_bytes([1; 32]),
            device_id: DeviceId::from_bytes([3; 32]),
            device_generation: 4,
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            peer_account: AccountId::from_bytes([2; 32]),
            lane_seq: 64,
            event_id: RelationshipEventId::from_bytes([9; 32]),
        })
        .unwrap(),
    ));
    append_governance_vectors(&mut output);
    output
}

fn append_governance_vectors(output: &mut Vec<(&'static str, Vec<u8>)>) {
    let payload = DeviceRevokedWithLanesPayload {
        revoked_at_ms: 1,
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 4,
        frozen_seq: 5,
        frozen_head: Some(OperationId::from_bytes([6; 32])),
        relationship_lane_map_root: SparseMerkleRoot::from_bytes([7; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        parents: BoundedVec::new(vec![GovernanceOpId::from_bytes([8; 32])]).unwrap(),
        logical_height: 1,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let unsigned = GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&id_body).unwrap(),
        id_body,
    };
    let envelope = GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: unsigned.clone(),
        signature: Ed25519Signature::from_bytes([0xa5; 64]),
    };
    let mut room_payload = payload.clone();
    room_payload.room_lane_map_root = Some(SparseMerkleRoot::from_bytes([9; 32]));
    let room_id_body = GovernanceOpIdBody {
        action_payload: BoundedBytes::new(encode_canonical_body(&room_payload).unwrap()).unwrap(),
        ..unsigned.id_body.clone()
    };
    let room_unsigned = GovernanceUnsigned {
        version: WireVersion::new(),
        governance_op_id: derive_governance_op_id(&room_id_body).unwrap(),
        id_body: room_id_body,
    };
    let room_envelope = GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: room_unsigned.clone(),
        signature: Ed25519Signature::from_bytes([0xa5; 64]),
    };
    output.extend([
        (
            "code-three-payload",
            encode_canonical_body(&payload).unwrap(),
        ),
        (
            "code-three-id-body",
            encode_canonical_body(&unsigned.id_body).unwrap(),
        ),
        (
            "code-three-unsigned",
            encode_canonical_body(&unsigned).unwrap(),
        ),
        (
            "code-three-envelope",
            encode_canonical_body(&envelope).unwrap(),
        ),
        (
            "code-three-room-payload",
            encode_canonical_body(&room_payload).unwrap(),
        ),
        (
            "code-three-room-id-body",
            encode_canonical_body(&room_unsigned.id_body).unwrap(),
        ),
        (
            "code-three-room-unsigned",
            encode_canonical_body(&room_unsigned).unwrap(),
        ),
        (
            "code-three-room-envelope",
            encode_canonical_body(&room_envelope).unwrap(),
        ),
    ]);
}

fn event<T: CanonicalBody>(
    lane_seq: u32,
    previous_event_id: Option<RelationshipEventId>,
    causal_parents: Vec<RelationshipEventId>,
    event_kind: RelationshipEventKind,
    selected: &T,
) -> SignedRelationshipEvent {
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        peer_account: AccountId::from_bytes([2; 32]),
        author_device_id: DeviceId::from_bytes([3; 32]),
        author_device_generation: 4,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        lane_seq,
        previous_event_id,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        created_at_ms: 1_700_000_000_000 + u64::from(lane_seq),
        event_kind,
        event_body: BoundedBytes::new(encode_canonical_body(selected).unwrap()).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([0x5a; 64]),
    }
}

fn append(
    prefix: &'static str,
    event: &SignedRelationshipEvent,
    output: &mut Vec<(&'static str, Vec<u8>)>,
) {
    let names = match prefix {
        "requested" => [
            "requested-body",
            "requested-id-body",
            "requested-id",
            "requested-unsigned",
            "requested-signed",
            "requested-signature-preimage",
        ],
        "accepted" => [
            "accepted-body",
            "accepted-id-body",
            "accepted-id",
            "accepted-unsigned",
            "accepted-signed",
            "accepted-signature-preimage",
        ],
        "withdrawn" => [
            "withdrawn-body",
            "withdrawn-id-body",
            "withdrawn-id",
            "withdrawn-unsigned",
            "withdrawn-signed",
            "withdrawn-signature-preimage",
        ],
        _ => [
            "removed-body",
            "removed-id-body",
            "removed-id",
            "removed-unsigned",
            "removed-signed",
            "removed-signature-preimage",
        ],
    };
    let unsigned = encode_canonical_body(&event.unsigned).unwrap();
    output.extend([
        (
            names[0],
            event.unsigned.id_body.event_body.as_slice().to_vec(),
        ),
        (
            names[1],
            encode_canonical_body(&event.unsigned.id_body).unwrap(),
        ),
        (names[2], event.unsigned.event_id.as_bytes().to_vec()),
        (names[3], unsigned.clone()),
        (names[4], encode_canonical_body(event).unwrap()),
        (
            names[5],
            signature_preimage(SignatureDomain::RelationshipEvent, &unsigned).unwrap(),
        ),
    ]);
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    input
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, hex) = line.split_once('=').expect("NAME=HEX");
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            (name, bytes)
        })
        .collect()
}
