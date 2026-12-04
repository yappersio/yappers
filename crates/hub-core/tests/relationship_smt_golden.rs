#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    ids::{AccountId, DeviceId, FriendRequestId, GovernanceOpId, ManifestId, RelationshipEventId},
    relationship::{
        RelationshipContactRemoved, RelationshipEventIdBody, RelationshipEventUnsigned,
        RelationshipLaneEvents, SignedRelationshipEvent, derive_relationship_event_id,
    },
    relationship_smt::{
        FrozenRelationshipLaneProof, RelationshipLaneFreezeOpening, RelationshipLaneFreezeOpenings,
        RelationshipLaneHead, RelationshipLaneMap, derive_relationship_lane_map_key,
        derive_relationship_lane_map_value,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v1/relationship-smt-vectors.txt");

#[test]
fn checked_in_relationship_smt_vectors_are_exact() {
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
#[ignore = "manual sparse-Merkle fixture regeneration"]
fn print_relationship_smt_vectors() {
    let mut output = String::from("# Hub relationship sparse-Merkle V1 vectors.\n");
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
    let first = head(1);
    let first_key = derive_relationship_lane_map_key(&first.key_body()).unwrap();
    let first_value = derive_relationship_lane_map_value(&first).unwrap();
    let missing_key = derive_relationship_lane_map_key(&head(10_001).key_body()).unwrap();
    let empty = RelationshipLaneMap::from_heads(&[]).unwrap();
    let one = RelationshipLaneMap::from_heads(std::slice::from_ref(&first)).unwrap();
    let many_heads = (0..10_000).map(head).collect::<Vec<_>>();
    let many = RelationshipLaneMap::from_heads(&many_heads).unwrap();

    let mut output = vec![
        (
            "first-key-body",
            encode_canonical_body(&first.key_body()).unwrap(),
        ),
        ("first-key", first_key.as_bytes().to_vec()),
        ("first-head", encode_canonical_body(&first).unwrap()),
        ("first-value", first_value.as_bytes().to_vec()),
        ("empty-root", empty.root().as_bytes().to_vec()),
        ("one-root", one.root().as_bytes().to_vec()),
        (
            "one-inclusion-proof",
            encode_canonical_body(&one.opening(first_key).unwrap()).unwrap(),
        ),
        (
            "one-non-inclusion-proof",
            encode_canonical_body(&one.opening(missing_key).unwrap()).unwrap(),
        ),
        ("ten-thousand-root", many.root().as_bytes().to_vec()),
        (
            "ten-thousand-inclusion-proof",
            encode_canonical_body(&many.opening(first_key).unwrap()).unwrap(),
        ),
    ];
    output.extend(frozen_vectors());
    output
}

fn frozen_vectors() -> Vec<(&'static str, Vec<u8>)> {
    let first = event(1, None, 10);
    let second = event(2, Some(first.unsigned.event_id), 11);
    let lane_head = head_from_event(&second);
    let map = RelationshipLaneMap::from_heads(std::slice::from_ref(&lane_head)).unwrap();
    let map_key = derive_relationship_lane_map_key(&lane_head.key_body()).unwrap();
    let opening = RelationshipLaneFreezeOpening {
        version: WireVersion::new(),
        revoke_governance_op_id: GovernanceOpId::from_bytes([9; 32]),
        map_key,
        lane_head,
        proof: map.opening(map_key).unwrap(),
    };
    let frozen = FrozenRelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id: first.unsigned.event_id,
        events: RelationshipLaneEvents::new(vec![first, second]).unwrap(),
        freeze_openings: RelationshipLaneFreezeOpenings::new(vec![opening.clone()]).unwrap(),
    };
    vec![
        ("freeze-opening", encode_canonical_body(&opening).unwrap()),
        ("frozen-lane-proof", encode_canonical_body(&frozen).unwrap()),
    ]
}

fn event(
    lane_seq: u32,
    previous_event_id: Option<RelationshipEventId>,
    created_at_ms: u64,
) -> SignedRelationshipEvent {
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([6; 16]),
        peer_account: AccountId::from_bytes([2; 32]),
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([99; 32]),
    };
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
        causal_parents: BoundedVec::new(vec![hub_core::ids::RelationshipEventId::from_bytes(
            [99; 32],
        )])
        .unwrap(),
        created_at_ms,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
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
        device_signature: Ed25519Signature::from_bytes([0x5a; 64]),
    }
}

fn head_from_event(event: &SignedRelationshipEvent) -> RelationshipLaneHead {
    let body = &event.unsigned.id_body;
    RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: body.account_id,
        device_id: body.author_device_id,
        device_generation: body.author_device_generation,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: body.peer_account,
        lane_seq: body.lane_seq,
        event_id: event.unsigned.event_id,
    }
}

fn head(index: u32) -> RelationshipLaneHead {
    let mut device = [0x5a; 32];
    device[..4].copy_from_slice(&index.to_le_bytes());
    let mut event = [0xa5; 32];
    event[..4].copy_from_slice(&index.to_le_bytes());
    RelationshipLaneHead {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes(device),
        device_generation: 1,
        incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        peer_account: AccountId::from_bytes([2; 32]),
        lane_seq: index % 64 + 1,
        event_id: RelationshipEventId::from_bytes(event),
    }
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
