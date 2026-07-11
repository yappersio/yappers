use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBodyV2, encode_canonical_body, encode_canonical_body_v2},
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlockedV2, ContactUnblockedV2, PrivateRelationshipPolicyPayloadV2,
        RelationshipLaneAuthorSelectorV1, RelationshipLaneOverflowWitnessBodyV1,
        RelationshipLaneOverflowedV2, RelationshipSelectorOverflowWitnessBodyV1,
        RelationshipSelectorOverflowedV2, RequestExpiredV2, RequestIgnoredV2,
        derive_relationship_lane_overflow_witness_hash,
        derive_relationship_selector_overflow_witness_hash,
    },
    wire::{PrivateRelationshipPolicyKindV2, WireVersionV2},
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v2/relationship-policy-vectors.txt");

#[test]
fn checked_in_relationship_policy_vectors_are_exact() {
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
#[ignore = "manual relationship policy fixture regeneration"]
fn print_relationship_policy_vectors() {
    let mut output = String::from("# Hub private relationship policy vectors.\n");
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
    let mut output = Vec::new();
    add(
        "ignore-body",
        "ignore-payload",
        PrivateRelationshipPolicyKindV2::IGNORE,
        &RequestIgnoredV2 {
            version: WireVersionV2::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: account(2),
            requested_event_id: event(4),
        },
        vec![],
        vec![event(4)],
        &mut output,
    );
    add(
        "block-body",
        "block-payload",
        PrivateRelationshipPolicyKindV2::BLOCK,
        &ContactBlockedV2 {
            version: WireVersionV2::new(),
            peer_account: account(2),
            request_id: Some(FriendRequestId::from_bytes([3; 16])),
        },
        vec![],
        vec![],
        &mut output,
    );
    add(
        "unblock-body",
        "unblock-payload",
        PrivateRelationshipPolicyKindV2::UNBLOCK,
        &ContactUnblockedV2 {
            version: WireVersionV2::new(),
            peer_account: account(2),
            blocked_operation_id: operation(5),
        },
        vec![operation(5)],
        vec![],
        &mut output,
    );
    add(
        "expire-body",
        "expire-payload",
        PrivateRelationshipPolicyKindV2::EXPIRE,
        &RequestExpiredV2 {
            version: WireVersionV2::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: account(2),
            requested_event_id: event(4),
            ignored_operation_id: Some(operation(5)),
        },
        vec![operation(5)],
        vec![event(4)],
        &mut output,
    );

    let lane_witness = RelationshipLaneOverflowWitnessBodyV1::from_candidate(
        account(1),
        account(2),
        DeviceId::from_bytes([6; 32]),
        7,
        &(1..=70).map(event).collect::<Vec<_>>(),
    )
    .unwrap();
    let lane_hash = derive_relationship_lane_overflow_witness_hash(&lane_witness).unwrap();
    add(
        "lane-overflow-body",
        "lane-overflow-payload",
        PrivateRelationshipPolicyKindV2::LANE_OVERFLOW,
        &RelationshipLaneOverflowedV2 {
            version: WireVersionV2::new(),
            event_account: account(1),
            peer_account: account(2),
            device_id: DeviceId::from_bytes([6; 32]),
            device_generation: 7,
            witness_hash: lane_hash,
        },
        vec![],
        vec![],
        &mut output,
    );

    let selector_witness = RelationshipSelectorOverflowWitnessBodyV1::from_candidate(
        account(1),
        account(2),
        &(1..=40)
            .map(|marker| RelationshipLaneAuthorSelectorV1 {
                device_id: DeviceId::from_bytes([marker; 32]),
                device_generation: 1,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let selector_hash =
        derive_relationship_selector_overflow_witness_hash(&selector_witness).unwrap();
    add(
        "selector-overflow-body",
        "selector-overflow-payload",
        PrivateRelationshipPolicyKindV2::SELECTOR_OVERFLOW,
        &RelationshipSelectorOverflowedV2 {
            version: WireVersionV2::new(),
            event_account: account(1),
            peer_account: account(2),
            witness_hash: selector_hash,
        },
        vec![],
        vec![],
        &mut output,
    );
    output.extend([
        (
            "lane-witness-body",
            encode_canonical_body(&lane_witness).unwrap(),
        ),
        ("lane-witness-hash", lane_hash.as_bytes().to_vec()),
        (
            "selector-witness-body",
            encode_canonical_body(&selector_witness).unwrap(),
        ),
        ("selector-witness-hash", selector_hash.as_bytes().to_vec()),
    ]);
    output
}

#[allow(clippy::too_many_arguments)]
fn add<T: CanonicalBodyV2>(
    body_name: &'static str,
    payload_name: &'static str,
    kind: PrivateRelationshipPolicyKindV2,
    body: &T,
    operations: Vec<OperationId>,
    relationships: Vec<RelationshipEventId>,
    output: &mut Vec<(&'static str, Vec<u8>)>,
) {
    let body_bytes = encode_canonical_body_v2(body).unwrap();
    let payload = PrivateRelationshipPolicyPayloadV2 {
        version: WireVersionV2::new(),
        policy_kind: kind,
        operation_parents: BoundedVec::new(operations).unwrap(),
        relationship_parents: BoundedVec::new(relationships).unwrap(),
        body: BoundedBytes::new(body_bytes.clone()).unwrap(),
    };
    output.push((body_name, body_bytes));
    output.push((payload_name, encode_canonical_body_v2(&payload).unwrap()));
}

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn operation(marker: u8) -> OperationId {
    OperationId::from_bytes([marker; 32])
}

fn event(marker: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([marker; 32])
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
