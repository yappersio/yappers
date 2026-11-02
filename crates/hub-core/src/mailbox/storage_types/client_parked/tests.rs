//! Local parked evidence keeps exact child bytes and the registered E64 headroom.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{
    codec::{
        CanonicalWireError, OpaqueExtensions, decode_canonical_body,
        decode_canonical_body_preserving_unknown, encode_canonical_body,
    },
    mailbox::{
        copy::{SizeClass, Wake},
        ids::{CopyId, GrantId},
    },
};

fn full_ext() -> OpaqueExtensions {
    let mut ext = OpaqueExtensions::default();
    ext.unknown.push(2, vec![7; 61]);
    ext
}

fn maximum() -> ClientParkedMailbox {
    let header = CopyHeader {
        copy_id: CopyId::from_bytes([4; 32]),
        grant_id: GrantId::from_bytes([5; 16]),
        epoch: u32::MAX,
        not_after: u64::MAX,
        wake: Wake::NONE,
        size_class: SizeClass::KIB_272,
        ext: full_ext(),
    };
    ClientParkedMailbox {
        account: AccountId::from_bytes([1; 32]),
        peer: AccountId::from_bytes([2; 32]),
        store: StoreId::from_bytes([3; 16]),
        header: CanonicalBytes::from_value(&header).unwrap(),
        // Inner is deliberately opaque at this local storage boundary. Crypto
        // admission is tested by repository replay tests, not fabricated here.
        inner: BoundedBytes::new(vec![6; 271641]).unwrap(),
        ext: full_ext(),
    }
}

#[test]
fn maximum_preserves_complete_inner_and_child_extension_budget() {
    let row = maximum();
    let bytes = encode_canonical_body(&row).unwrap();
    assert_eq!(ClientParkedMailbox::STRUCTURAL_MAX_BYTES, 271923);
    // Two understood header codes save two bytes apiece from their open-code cap.
    assert_eq!(row.header.as_bytes().len(), 129);
    assert_eq!(bytes.len(), 271919);
    let read: ClientParkedMailbox = decode_canonical_body(&bytes).unwrap();
    assert!(read.header == row.header);
    assert!(read.inner == row.inner);
    assert!(read.ext == row.ext);
    assert_eq!(encode_canonical_body(&read).unwrap(), bytes);
    assert!(matches!(
        decode_canonical_body::<ClientParkedMailbox>(&vec![0; 271924]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    let mut over = row;
    over.ext = Default::default();
    over.ext.unknown.push(2, vec![7; 62]);
    assert!(matches!(
        encode_canonical_body(&over),
        Err(CanonicalWireError::ExtensionTooLarge { .. })
    ));
}

#[test]
fn critical_metadata_fails_closed_without_losing_exact_evidence() {
    let mut row = maximum();
    row.ext = Default::default();
    row.ext.unknown.push(3, vec![9]);
    let bytes = encode_canonical_body(&row).unwrap();
    assert!(matches!(
        decode_canonical_body::<ClientParkedMailbox>(&bytes),
        Err(CanonicalWireError::Unknown(_))
    ));
    let (decoded, unknown) =
        decode_canonical_body_preserving_unknown::<ClientParkedMailbox>(&bytes).unwrap();
    assert!(unknown.is_some());
    assert!(decoded.header == row.header);
    assert!(decoded.inner == row.inner);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
}
