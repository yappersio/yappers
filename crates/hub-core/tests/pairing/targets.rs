//! Target child/region vectors use the suite's existing current challenge fixture.
use super::{challenge, transcript};
use hub_core::{
    codec::{
        CanonicalBytes, CanonicalWireError, UnknownPart, decode_canonical_body,
        encode_canonical_body as encode,
    },
    mailbox_next::{
        bootstrap::PairingSlotTarget,
        ids::{AllocationId, StoreId},
    },
    pairing::{
        PairingApproverChallenge, PairingPreAuthorizationTranscript, PairingSlotTargets,
        derive_pairing_transcript_digest,
    },
};

pub(super) fn target(store: u8, allocation: u8) -> CanonicalBytes<PairingSlotTarget, 112> {
    CanonicalBytes::from_value(&PairingSlotTarget {
        store_id: StoreId::from_bytes([store; 16]),
        allocation: AllocationId::from_bytes([allocation; 32]),
        ext: Default::default(),
    })
    .unwrap()
}
pub(super) fn with_targets(count: u8) -> PairingPreAuthorizationTranscript {
    let mut value = transcript();
    value.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets((1..=count).map(|id| target(id, id + 20)).collect())
            .unwrap(),
    );
    value
}

fn varint(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 128 {
        bytes.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}
fn field2(value: &[u8]) -> Vec<u8> {
    let mut entry = vec![2];
    entry.extend(varint(value.len()));
    entry.extend(value);
    let mut region = varint(entry.len());
    region.extend(entry);
    region
}

#[test]
fn empty_target_is_48_bytes_and_full_even_region_target_is_112() {
    let golden = super::parse_vectors(include_str!(
        "../../../../testdata/wire-protocol/pairing-target-vectors.txt"
    ));
    let exact = target(1, 21);
    assert_eq!(exact.as_bytes().len(), 48);
    assert_eq!(exact.as_bytes(), golden.get("target-empty").unwrap());
    assert_eq!(exact.as_bytes(), [vec![1; 16], vec![21; 32]].concat());
    let full = [
        exact.as_bytes(),
        super::region_growth::region(2, 61).as_slice(),
    ]
    .concat();
    assert_eq!(full.len(), 112);
    assert_eq!(&full, golden.get("target-full").unwrap());
    let full = CanonicalBytes::<PairingSlotTarget, 112>::from_bytes(full).unwrap();
    assert_eq!(encode(&full.decode().unwrap()).unwrap(), full.as_bytes());
    let too_large = [
        exact.as_bytes(),
        super::region_growth::region(2, 62).as_slice(),
    ]
    .concat();
    assert!(CanonicalBytes::<PairingSlotTarget, 112>::from_bytes(too_large).is_err());
}

#[test]
fn one_and_three_targets_roundtrip_inside_the_single_forwarded_region() {
    let golden = super::parse_vectors(include_str!(
        "../../../../testdata/wire-protocol/pairing-target-vectors.txt"
    ));
    for count in [1, 3] {
        let value = with_targets(count);
        let bytes = encode(&value).unwrap();
        assert_eq!(
            &bytes,
            golden
                .get(format!("transcript-targets{count}").as_str())
                .unwrap()
        );
        assert_eq!(
            &encode(&value.challenge).unwrap(),
            golden
                .get(format!("challenge-targets{count}").as_str())
                .unwrap()
        );
        assert_eq!(
            encode(&value.challenge)
                .unwrap()
                .get(encode(&challenge()).unwrap().len()..)
                .unwrap(),
            golden
                .get(format!("region-targets{count}").as_str())
                .unwrap()
        );
        assert_eq!(
            derive_pairing_transcript_digest(&value)
                .unwrap()
                .as_bytes()
                .as_slice(),
            golden
                .get(format!("digest-targets{count}").as_str())
                .unwrap()
        );
        let restored = decode_canonical_body::<PairingPreAuthorizationTranscript>(&bytes).unwrap();
        assert_eq!(encode(&restored).unwrap(), bytes);
        assert_eq!(
            restored.challenge.known_slot_targets().unwrap().len(),
            usize::from(count)
        );
        assert_eq!(
            restored.challenge.ext.slot_targets.as_ref().unwrap().len(),
            usize::from(count)
        );
    }
    let value = with_targets(3);
    assert_eq!(
        encode(&value).unwrap().len() - encode(&transcript()).unwrap().len(),
        153
    );
    assert_eq!(
        encode(&value.challenge).unwrap().len() - encode(&challenge()).unwrap().len(),
        153
    );
}

#[test]
fn maximum_target_region_is_345_bytes_and_challenge_region_stops_at_512() {
    let golden = super::parse_vectors(include_str!(
        "../../../../testdata/wire-protocol/pairing-target-vectors.txt"
    ));
    let entries = (1..=3)
        .map(|id| {
            let raw = [
                target(id, id + 20).as_bytes(),
                super::region_growth::region(2, 61).as_slice(),
            ]
            .concat();
            CanonicalBytes::<PairingSlotTarget, 112>::from_bytes(raw).unwrap()
        })
        .collect();
    let mut value = challenge();
    value.ext.slot_targets = Some(PairingSlotTargets::from_targets(entries).unwrap());
    let bytes = encode(&value).unwrap();
    assert_eq!(&bytes, golden.get("challenge-max3").unwrap());
    assert_eq!(
        bytes.get(encode(&challenge()).unwrap().len()..).unwrap(),
        golden.get("region-max3").unwrap()
    );
    let mut complete = transcript();
    complete.challenge = value;
    assert_eq!(
        &encode(&complete).unwrap(),
        golden.get("transcript-max3").unwrap()
    );
    assert_eq!(
        derive_pairing_transcript_digest(&complete)
            .unwrap()
            .as_bytes()
            .as_slice(),
        golden.get("digest-max3").unwrap()
    );
    assert_eq!(bytes.len() - encode(&challenge()).unwrap().len(), 345);
    assert_eq!(
        encode(&decode_canonical_body::<PairingApproverChallenge>(&bytes).unwrap()).unwrap(),
        bytes
    );
    let raw = [
        encode(&challenge()).unwrap(),
        super::region_growth::region(4, 508),
    ]
    .concat();
    assert!(matches!(
        decode_canonical_body::<PairingApproverChallenge>(&raw),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
    let tail = super::region_growth::region(4, 507);
    assert_eq!(tail.len(), 512);
    let raw = [encode(&challenge()).unwrap(), tail].concat();
    let future = decode_canonical_body::<PairingApproverChallenge>(&raw).unwrap();
    assert_eq!(encode(&future).unwrap(), raw);
}

#[test]
fn bad_target_vectors_and_child_framing_are_rejected() {
    assert!(PairingSlotTargets::from_targets(Vec::new()).is_err());
    for entries in [
        vec![target(2, 22), target(1, 21)],
        vec![target(1, 21), target(1, 22)],
        vec![target(0, 21)],
        vec![target(1, 0)],
    ] {
        assert!(PairingSlotTargets::from_targets(entries.clone()).is_err());
        let raw = [
            encode(&challenge()).unwrap(),
            field2(&postcard::to_allocvec(&entries).unwrap()),
        ]
        .concat();
        assert!(decode_canonical_body::<PairingApproverChallenge>(&raw).is_err());
    }
    let empty = field2(&[0]);
    let four = field2(
        &postcard::to_allocvec(&(1..=4).map(|id| target(id, id + 20)).collect::<Vec<_>>()).unwrap(),
    );
    let child = target(1, 21);
    let mut truncated = vec![1, 48];
    truncated.extend(child.as_bytes().iter().take(47));
    let mut noncanonical = vec![1, 0xb0, 0];
    noncanonical.extend(child.as_bytes());
    for region in [empty, four, field2(&truncated), field2(&noncanonical)] {
        let raw = [encode(&challenge()).unwrap(), region].concat();
        assert!(decode_canonical_body::<PairingApproverChallenge>(&raw).is_err());
    }
}

#[test]
fn unknown_children_are_retained_and_critical_children_cannot_produce_proposals() {
    let mut raw = target(2, 22).as_bytes().to_vec();
    raw.extend(super::region_growth::region(3, 1));
    let unknown =
        CanonicalBytes::<PairingSlotTarget, 112>::from_bytes_preserving_unknown(raw.clone())
            .unwrap();
    let mut value = transcript();
    value.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets(vec![target(1, 21), unknown, target(3, 23)]).unwrap(),
    );
    let bytes = encode(&value).unwrap();
    let restored = decode_canonical_body::<PairingPreAuthorizationTranscript>(&bytes).unwrap();
    assert_eq!(restored.challenge.known_slot_targets().unwrap().len(), 2);
    assert_eq!(
        restored
            .challenge
            .ext
            .slot_targets
            .unwrap()
            .as_slice()
            .get(1)
            .unwrap()
            .as_bytes(),
        raw
    );
    let mut even = target(1, 21).as_bytes().to_vec();
    even.extend(super::region_growth::region(2, 1));
    let mut future = transcript();
    future.challenge.ext.slot_targets = Some(
        PairingSlotTargets::from_targets(vec![CanonicalBytes::from_bytes(even.clone()).unwrap()])
            .unwrap(),
    );
    let restored =
        decode_canonical_body::<PairingPreAuthorizationTranscript>(&encode(&future).unwrap())
            .unwrap();
    assert_eq!(
        restored
            .challenge
            .ext
            .slot_targets
            .as_ref()
            .unwrap()
            .as_slice()
            .first()
            .unwrap()
            .as_bytes(),
        even
    );
    assert_ne!(
        derive_pairing_transcript_digest(&future).unwrap(),
        derive_pairing_transcript_digest(&with_targets(1)).unwrap()
    );
}

#[test]
fn critical_challenge_region_is_unknown_and_debug_shows_only_the_count() {
    let raw = [
        encode(&challenge()).unwrap(),
        super::region_growth::region(3, 1),
    ]
    .concat();
    assert!(matches!(
        decode_canonical_body::<PairingApproverChallenge>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    let raw = [
        encode(&transcript()).unwrap(),
        super::region_growth::region(3, 1),
    ]
    .concat();
    assert!(matches!(
        decode_canonical_body::<PairingPreAuthorizationTranscript>(&raw),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    let debug = format!("{:?}", with_targets(3).challenge);
    assert!(debug.contains("slot_target_count: 3"));
    assert!(!debug.contains("allocation"));
    assert!(!debug.contains("StoreId"));
}
