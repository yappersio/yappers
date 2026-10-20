#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use std::collections::BTreeMap;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{AccountId, RelationshipEventId},
    relationship_policy::{PrivateRelationshipPolicyPayload, RelationshipRetired},
    wire::{PrivateRelationshipPolicyCode, WireVersion},
};

const GOLDEN: &str =
    include_str!("../../../testdata/wire-protocol/relationship-retirement-vectors.txt");

fn vectors() -> BTreeMap<&'static str, Vec<u8>> {
    GOLDEN
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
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

#[test]
fn retirement_vectors_pin_body_and_both_direction_parent_envelopes() {
    let vectors = vectors();
    assert_eq!(vectors.len(), 5);
    let body = RelationshipRetired {
        version: WireVersion::new(),
        peer_account: AccountId::from_bytes([2; 32]),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&body).unwrap();
    assert_eq!(&bytes, &vectors["retire-body"]);
    assert_eq!(
        decode_canonical_body::<RelationshipRetired>(&bytes).unwrap(),
        body
    );
    let even = decode_canonical_body::<RelationshipRetired>(&vectors["retire-even-body"]).unwrap();
    assert_eq!(
        even.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [0xaa].as_slice())]
    );
    assert_eq!(
        encode_canonical_body(&even).unwrap(),
        vectors["retire-even-body"]
    );
    for (name, markers) in [
        ("retire-two-heads-payload", vec![3, 4]),
        ("retire-32-heads-payload", (1..=32).collect()),
    ] {
        let value = PrivateRelationshipPolicyPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            policy_kind: PrivateRelationshipPolicyCode::RETIRE,
            operation_parents: BoundedVec::new(vec![]).unwrap(),
            relationship_parents: BoundedVec::new(
                markers
                    .into_iter()
                    .map(|marker| RelationshipEventId::from_bytes([marker; 32]))
                    .collect(),
            )
            .unwrap(),
            body: BoundedBytes::new(bytes.clone()).unwrap(),
        };
        assert_eq!(
            encode_canonical_body(&value).unwrap(),
            vectors[name],
            "vector changed: {name}"
        );
        assert_eq!(
            decode_canonical_body::<PrivateRelationshipPolicyPayload>(&vectors[name]).unwrap(),
            value
        );
    }
    let unknown: PrivateRelationshipPolicyPayload =
        postcard::from_bytes(&[vectors["unknown-99-payload"].as_slice(), &[0]].concat()).unwrap();
    assert_eq!(unknown.policy_kind.code(), 99);
    assert_eq!(
        postcard::to_allocvec(&unknown).unwrap(),
        [vectors["unknown-99-payload"].as_slice(), &[0]].concat()
    );
    assert!(matches!(
        decode_canonical_body::<PrivateRelationshipPolicyPayload>(&vectors["unknown-99-payload"]),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(99)))
    ));
}
