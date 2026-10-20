#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalBody,
    ids::{AccountId, DeviceId, FriendRequestId, OperationId, RelationshipEventId},
    relationship_policy::{
        ContactBlocked, ContactUnblocked, PrivateRelationshipPolicyPayload,
        RelationshipLaneAuthorSelector, RelationshipLaneOverflowWitnessBody,
        RelationshipLaneOverflowed, RelationshipSelectorOverflowWitnessBody,
        RelationshipSelectorOverflowed, RequestExpired, RequestIgnored,
        derive_relationship_lane_overflow_witness_hash,
        derive_relationship_selector_overflow_witness_hash,
    },
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

const GOLDEN: &str =
    include_str!("../../../testdata/wire-protocol/relationship-policy-vectors.txt");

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
        PrivateRelationshipPolicyCode::IGNORE,
        &RequestIgnored {
            ext: Default::default(),
            version: WireVersion::new(),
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
        PrivateRelationshipPolicyCode::BLOCK,
        &ContactBlocked {
            ext: Default::default(),
            version: WireVersion::new(),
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
        PrivateRelationshipPolicyCode::UNBLOCK,
        &ContactUnblocked {
            ext: Default::default(),
            version: WireVersion::new(),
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
        PrivateRelationshipPolicyCode::EXPIRE,
        &RequestExpired {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([3; 16]),
            peer_account: account(2),
            requested_event_id: event(4),
            ignored_operation_id: Some(operation(5)),
        },
        vec![operation(5)],
        vec![event(4)],
        &mut output,
    );

    let lane_witness = RelationshipLaneOverflowWitnessBody::from_candidate(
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
        PrivateRelationshipPolicyCode::LANE_OVERFLOW,
        &RelationshipLaneOverflowed {
            ext: Default::default(),
            version: WireVersion::new(),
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

    let selector_witness = RelationshipSelectorOverflowWitnessBody::from_candidate(
        account(1),
        account(2),
        &(1..=40)
            .map(|marker| RelationshipLaneAuthorSelector {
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
        PrivateRelationshipPolicyCode::SELECTOR_OVERFLOW,
        &RelationshipSelectorOverflowed {
            ext: Default::default(),
            version: WireVersion::new(),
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
fn add<T: CanonicalBody>(
    body_name: &'static str,
    payload_name: &'static str,
    kind: PrivateRelationshipPolicyCode,
    body: &T,
    operations: Vec<OperationId>,
    relationships: Vec<RelationshipEventId>,
    output: &mut Vec<(&'static str, Vec<u8>)>,
) {
    let body_bytes = encode_canonical_body(body).unwrap();
    let payload = PrivateRelationshipPolicyPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        policy_kind: kind,
        operation_parents: BoundedVec::new(operations).unwrap(),
        relationship_parents: BoundedVec::new(relationships).unwrap(),
        body: BoundedBytes::new(body_bytes.clone()).unwrap(),
    };
    output.push((body_name, body_bytes));
    output.push((payload_name, encode_canonical_body(&payload).unwrap()));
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
