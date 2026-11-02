//! Future-field and exact structural bounds for non-authorizing local evidence.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::codec::{
    CanonicalBody, CanonicalWireError, decode_canonical_body, encode_canonical_body,
};

#[test]
fn fetch_rows_reserve_exact_e64_structural_bounds() {
    assert_eq!(
        ClientFetchHint::MAX_BODY_BYTES,
        ClientFetchHint::STRUCTURAL_MAX_BYTES
    );
    assert_eq!(
        ClientFetchEvidence::MAX_BODY_BYTES,
        ClientFetchEvidence::STRUCTURAL_MAX_BYTES
    );
    assert_eq!(ClientFetchHint::MAX_EXTENSION_BYTES, 64);
    assert_eq!(ClientFetchEvidence::MAX_EXTENSION_BYTES, 64);
}

#[test]
fn a_hint_rewrite_keeps_future_fields_and_critical_fields_are_unknown() {
    let mut hint = ClientFetchHint {
        account: AccountId::from_bytes([1; 32]),
        store: StoreId::from_bytes([2; 16]),
        after_seq: 20,
        more: true,
        format_level: crate::FORMAT_LEVEL,
        ext: Default::default(),
    };
    hint.ext.unknown.push(2, vec![7, 8, 9]);
    let bytes = encode_canonical_body(&hint).unwrap();
    let mut restored: ClientFetchHint = decode_canonical_body(&bytes).unwrap();
    restored.after_seq = 40;
    let rewritten = encode_canonical_body(&restored).unwrap();
    let restored: ClientFetchHint = decode_canonical_body(&rewritten).unwrap();
    assert_eq!(restored.ext, hint.ext);
    hint.ext.unknown.push(3, vec![1]);
    let bytes = encode_canonical_body(&hint).unwrap();
    assert!(matches!(
        decode_canonical_body::<ClientFetchHint>(&bytes),
        Err(CanonicalWireError::Unknown(_))
    ));
}
