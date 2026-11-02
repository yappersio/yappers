//! The complete 4,128-active/65,536-retired ledger fits its fixed forward ceiling.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    tests::{state, update},
    *,
};
use crate::{
    codec::{ExtensionRegion, decode_canonical_body, encode_canonical_body},
    mailbox::grants::Grant,
};

#[test]
fn full_retirement_and_active_boundary_retains_each_exact_full_extension_policy() {
    // Construct the 69,664-entry largest legal ledger once. Every scalar is at
    // its largest understood value and both per-decision extension regions are E64.
    let full = state(
        (1..=69_664)
            .map(|id| update(id, u32::MAX, if id <= 4_128 { 0 } else { 1 }, true))
            .collect(),
    );
    assert_eq!(StoreGrantState::STRUCTURAL_MAX_BYTES, 15_395_827);
    assert_eq!(
        StoreGrantState::MAX_BODY_BYTES,
        StoreGrantState::STRUCTURAL_MAX_BYTES
    );
    assert_eq!(full.ext.encoded_len(), 64);
    let first = full.updates.as_slice()[0].decode().unwrap();
    assert_eq!(first.ext.encoded_len(), 64);
    let policy = decode_canonical_body::<Grant>(first.payload.as_slice()).unwrap();
    assert_eq!(policy.ext.encoded_len(), 64);
    let encoded = encode_canonical_body(&full).unwrap();
    // Known kind/state codes each take one byte, reserving four further bytes
    // per entry at the fixed structural ceiling for future three-byte Codes.
    assert_eq!(encoded.len(), 15_117_171);
    assert_eq!(StoreGrantState::MAX_BODY_BYTES - encoded.len(), 4 * 69_664);
    drop(encoded);
    let merged = merge_grant_updates(&full, full.store_id, &[]).unwrap();
    assert_eq!(merged.updates.len(), 69_664);
    assert_eq!(
        merged.updates.as_slice()[69_663].as_bytes(),
        full.updates.as_slice()[69_663].as_bytes()
    );
    drop(merged);

    let retired = state(full.updates.as_slice()[4_128..].to_vec());
    assert_eq!(retired.updates.len(), 65_536);
    assert!(retired.updates.len() > 4_096);
    let merged = merge_grant_updates(&retired, retired.store_id, &[]).unwrap();
    assert_eq!(merged.updates.len(), 65_536);
    drop(merged);
    let extra = update(70_000, u32::MAX, 1, true);
    assert!(matches!(
        merge_grant_updates(&retired, retired.store_id, std::slice::from_ref(&extra)),
        Err(GrantMergeError::Capacity {
            active: 0,
            retired: 65_537
        })
    ));
    assert!(matches!(
        merge_grant_updates(&full, full.store_id, std::slice::from_ref(&extra)),
        Err(GrantMergeError::DecisionLimit)
    ));

    let mut too_many = retired.updates.into_inner();
    too_many.push(extra);
    let over_retired = state(too_many);
    assert!(encode_canonical_body(&over_retired).is_err());
}
