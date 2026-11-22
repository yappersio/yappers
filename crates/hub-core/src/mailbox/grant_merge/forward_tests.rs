//! Opaque grant decisions are committed, bounded and never treated as permissions.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    tests::{state, update},
    *,
};
use crate::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    mailbox::{grant_digest::grant_digest, grants::Grant, ids::AllocationId},
};

fn unknown_kind(id: u32, payload_byte: u8) -> CanonicalBytes<GrantUpdate, 219> {
    let mut carrier = update(id, 1, 0, false).decode().unwrap();
    carrier.payload = BoundedBytes::new(vec![payload_byte]).unwrap();
    carrier.kind = GrantKind::from_code(77).unwrap();
    let mut bytes = postcard::to_allocvec(&carrier).unwrap();
    bytes.pop();
    CanonicalBytes::from_bytes_preserving_unknown(bytes).unwrap()
}

#[test]
fn unknown_kind_commits_exact_bytes_and_only_identical_decisions_merge() {
    let original = unknown_kind(1, 42);
    let current = state(vec![original.clone(), update(2, 1, 0, false)]);
    let before = grant_digest(&current, AllocationId::from_bytes([2; 32])).unwrap();
    let merged = merge_grant_updates(&current, current.store_id, &[original]).unwrap();
    assert_eq!(
        before,
        grant_digest(&merged, AllocationId::from_bytes([2; 32])).unwrap()
    );
    assert!(matches!(
        merge_grant_updates(&current, current.store_id, &[unknown_kind(1, 43)]),
        Err(GrantMergeError::OpaqueConflict { .. })
    ));
    let changed = state(vec![unknown_kind(1, 43), update(2, 1, 0, false)]);
    assert_ne!(
        before,
        grant_digest(&changed, AllocationId::from_bytes([2; 32])).unwrap()
    );
    let bytes = encode_canonical_body(&current).unwrap();
    let round_trip = decode_canonical_body::<StoreGrantState>(&bytes).unwrap();
    assert_eq!(
        round_trip.updates.as_slice()[0].as_bytes(),
        current.updates.as_slice()[0].as_bytes()
    );
}

#[test]
fn unknown_policy_state_or_critical_field_is_an_opaque_no_rights_decision() {
    for critical in [false, true] {
        let mut carrier = update(1, 1, 0, false).decode().unwrap();
        let mut policy = decode_canonical_body::<Grant>(carrier.payload.as_slice()).unwrap();
        if critical {
            policy.ext.unknown.push(9, vec![42]);
            carrier.payload = BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap();
        } else {
            policy.state = GrantState::from_code(77).unwrap();
            let mut bytes = postcard::to_allocvec(&policy).unwrap();
            bytes.pop();
            carrier.payload = BoundedBytes::new(bytes).unwrap();
        }
        let mut raw = postcard::to_allocvec(&carrier).unwrap();
        raw.pop();
        let future = CanonicalBytes::from_bytes_preserving_unknown(raw).unwrap();
        assert!(future.decode().is_err());
        assert!(inspect_decision(&future).unwrap().1.is_none());
        let current = state(vec![future]);
        assert!(encode_canonical_body(&current).is_ok());
        assert!(matches!(
            merge_grant_updates(&current, current.store_id, &[update(1, u32::MAX, 0, false)]),
            Err(GrantMergeError::OpaqueConflict { .. })
        ));
    }
}

#[test]
fn unknown_entries_consume_retired_and_total_capacity() {
    let retired = state((1..=65_536).map(|id| unknown_kind(id, 42)).collect());
    let extra = unknown_kind(70_000, 42);
    assert!(encode_canonical_body(&retired).is_ok());
    assert!(matches!(
        merge_grant_updates(&retired, retired.store_id, std::slice::from_ref(&extra)),
        Err(GrantMergeError::Capacity {
            active: 0,
            retired: 65_537
        })
    ));
    let mut all = retired.updates.into_inner();
    all.extend((80_000..112_768).map(|id| update(id, 1, 0, false)));
    let full = state(all);
    assert!(matches!(
        merge_grant_updates(&full, full.store_id, &[extra]),
        Err(GrantMergeError::DecisionLimit)
    ));
}

#[test]
fn malformed_known_policy_is_never_reclassified_as_opaque() {
    let mut carrier = update(1, 1, 0, false).decode().unwrap();
    carrier.payload = BoundedBytes::new(vec![0]).unwrap();
    let mut raw = postcard::to_allocvec(&carrier).unwrap();
    raw.pop();
    assert!(matches!(
        CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(raw),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}

#[test]
fn unknown_carrier_still_rejects_trailing_and_noncanonical_bytes() {
    let canonical = unknown_kind(1, 42);
    let mut trailing = canonical.as_bytes().to_vec();
    trailing.extend_from_slice(&[3, 3, 1, 9, 0]);
    assert!(matches!(
        CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(trailing),
        Err(CanonicalWireError::TrailingBytes { actual: 1 })
    ));
    let mut overlong = canonical.as_bytes().to_vec();
    overlong.splice(..1, [77 | 0x80, 0]);
    assert!(matches!(
        CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(overlong),
        Err(CanonicalWireError::NonCanonical)
    ));
}

#[test]
fn opaque_policy_does_not_hide_a_mismatched_carrier_identity() {
    let mut carrier = update(1, 1, 0, false).decode().unwrap();
    let mut policy = decode_canonical_body::<Grant>(carrier.payload.as_slice()).unwrap();
    policy.ext.unknown.push(9, vec![42]);
    carrier.payload = BoundedBytes::new(encode_canonical_body(&policy).unwrap()).unwrap();
    carrier.id = GrantId::from_bytes([7; 16]);
    let mut raw = postcard::to_allocvec(&carrier).unwrap();
    raw.pop();
    assert!(matches!(
        CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(raw),
        Err(CanonicalWireError::InvalidShape { .. })
    ));
}
