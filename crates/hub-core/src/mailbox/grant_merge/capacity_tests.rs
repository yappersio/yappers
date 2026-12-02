//! The complete 32,768-active/65,536-pending-revoked ledger fits its fixed forward ceiling.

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
    // Construct the 98,304-entry largest legal ledger once. Every scalar is at
    // its largest understood value and both per-decision extension regions are E64.
    let full = state(
        (1..=98_304)
            .map(|id| update(id, u32::MAX, if id <= 32_768 { 0 } else { 1 }, true))
            .collect(),
    );
    assert_eq!(StoreGrantState::STRUCTURAL_MAX_BYTES, 21_725_267);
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
    assert_eq!(encoded.len(), 21_332_051);
    assert_eq!(StoreGrantState::MAX_BODY_BYTES - encoded.len(), 4 * 98_304);
    drop(encoded);
    let merged = merge_pending_grant_updates(&full, full.store_id, &[]).unwrap();
    assert_eq!(merged.updates.len(), 98_304);
    assert_eq!(
        merged.updates.as_slice()[98_303].as_bytes(),
        full.updates.as_slice()[98_303].as_bytes()
    );
    drop(merged);

    let retired = state(full.updates.as_slice()[32_768..].to_vec());
    assert_eq!(retired.updates.len(), 65_536);
    assert!(retired.updates.len() > 4_096);
    let merged = merge_pending_grant_updates(&retired, retired.store_id, &[]).unwrap();
    assert_eq!(merged.updates.len(), 65_536);
    drop(merged);
    let extra = update(200_000, u32::MAX, 1, true);
    assert!(matches!(
        merge_pending_grant_updates(&retired, retired.store_id, std::slice::from_ref(&extra)),
        Err(GrantMergeError::Capacity {
            active: 0,
            retired: 65_537
        })
    ));
    assert!(matches!(
        merge_pending_grant_updates(&full, full.store_id, std::slice::from_ref(&extra)),
        Err(GrantMergeError::DecisionLimit)
    ));

    let mut too_many = retired.updates.into_inner();
    too_many.push(extra);
    let over_retired = state(too_many);
    assert!(encode_canonical_body(&over_retired).is_err());
}
