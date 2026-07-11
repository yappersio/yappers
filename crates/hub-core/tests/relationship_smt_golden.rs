use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, RelationshipEventId},
    relationship_smt::{
        RelationshipLaneHeadV1, RelationshipLaneMapV1, derive_relationship_lane_map_key,
        derive_relationship_lane_map_value,
    },
    wire::WireVersionV1,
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
    let empty = RelationshipLaneMapV1::from_heads(&[]).unwrap();
    let one = RelationshipLaneMapV1::from_heads(std::slice::from_ref(&first)).unwrap();
    let many_heads = (0..10_000).map(head).collect::<Vec<_>>();
    let many = RelationshipLaneMapV1::from_heads(&many_heads).unwrap();

    vec![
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
    ]
}

fn head(index: u32) -> RelationshipLaneHeadV1 {
    let mut device = [0x5a; 32];
    device[..4].copy_from_slice(&index.to_le_bytes());
    let mut event = [0xa5; 32];
    event[..4].copy_from_slice(&index.to_le_bytes());
    RelationshipLaneHeadV1 {
        version: WireVersionV1::new(),
        account_id: AccountId::from_bytes([1; 32]),
        device_id: DeviceId::from_bytes(device),
        device_generation: 1,
        peer_account: AccountId::from_bytes([2; 32]),
        lane_seq: u16::try_from(index % 64 + 1).unwrap(),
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
