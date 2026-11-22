//! Exact CB prefixes share Postcard bytes and reject malformed lengths before allocation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    mailbox::{
        authority::{AccountAuthorityStart, GovernancePage},
        records::RecoveryStart,
    },
};

fn page() -> GovernancePage {
    GovernancePage {
        index: 0,
        operations: BoundedVec::new(vec![]).unwrap(),
        last: true,
        ext: Default::default(),
    }
}

#[test]
fn complete_cb_matches_house_postcard_and_leaves_the_following_child() {
    let child = CanonicalBytes::<GovernancePage, 262000>::from_value(&page()).unwrap();
    let mut encoded = Vec::new();
    assert_eq!(write_canonical_child(&mut encoded, &child).unwrap(), 4);
    assert_eq!(encoded, [3, 0, 0, 1]);
    assert_eq!(encoded, postcard::to_allocvec(&child).unwrap());
    encoded.push(99);
    let mut reader = encoded.as_slice();
    let decoded = read_canonical_child::<GovernancePage, 262000>(&mut reader).unwrap();
    assert_eq!(decoded.as_bytes(), child.as_bytes());
    assert_eq!(reader, [99]);
}

fn boundary<T: CanonicalBody, const N: usize>(exact: &[u8], over: &[u8]) {
    assert_eq!(read_length::<T, N>(&mut &exact[..]).unwrap(), N);
    assert!(matches!(read_canonical_child::<T, N>(&mut &over[..]),
        Err(CanonicalChildIoError::Canonical(CanonicalWireError::BodyTooLarge { actual, max, .. })) if actual == N + 1 && max == N));
}

#[test]
fn exact_and_one_byte_over_child_prefixes_are_bounded_before_body_allocation() {
    boundary::<GovernancePage, 262000>(&[0xf0, 0xfe, 0x0f], &[0xf1, 0xfe, 0x0f]);
    boundary::<AccountAuthorityStart, 328162>(&[0xe2, 0x83, 0x14], &[0xe3, 0x83, 0x14]);
    const START: usize = crate::mailbox::records::RECOVERY_START_BYTES;
    boundary::<RecoveryStart, START>(
        &postcard::to_allocvec(&(START as u64)).unwrap(),
        &postcard::to_allocvec(&(START as u64 + 1)).unwrap(),
    );
}

#[test]
fn nonminimal_overflow_and_truncated_prefixes_or_bodies_are_rejected() {
    for bytes in [
        vec![0x83, 0, 0, 0, 1],
        vec![0xff; 10],
        vec![0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 3],
    ] {
        assert!(matches!(
            read_canonical_child::<GovernancePage, 262000>(&mut bytes.as_slice()),
            Err(CanonicalChildIoError::Canonical(
                CanonicalWireError::NonCanonical
            ))
        ));
    }
    for bytes in [vec![], vec![0x80], vec![3, 0], vec![3, 0, 0]] {
        assert!(
            matches!(read_canonical_child::<GovernancePage, 262000>(&mut bytes.as_slice()), Err(CanonicalChildIoError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof)
        );
    }
    assert!(matches!(
        read_canonical_child::<GovernancePage, 262000>(&mut &[1, 0][..]),
        Err(CanonicalChildIoError::Canonical(_))
    ));
}

#[test]
fn optional_and_critical_fields_remain_exact_and_critical_use_stays_unknown() {
    for field in [2, 3] {
        let mut value = page();
        value.ext.unknown.push(field, vec![7, 8, 9]);
        let original = encode_canonical_body(&value).unwrap();
        let child = CanonicalBytes::<GovernancePage, 262000>::from_bytes_preserving_unknown(
            original.clone(),
        )
        .unwrap();
        let mut encoded = Vec::new();
        write_canonical_child(&mut encoded, &child).unwrap();
        assert_eq!(encoded, postcard::to_allocvec(&child).unwrap());
        let decoded =
            read_canonical_child::<GovernancePage, 262000>(&mut encoded.as_slice()).unwrap();
        assert_eq!(decoded.as_bytes(), original);
        if field == 3 {
            assert!(matches!(
                decoded.decode(),
                Err(CanonicalWireError::Unknown(_))
            ));
        } else {
            assert_eq!(
                encode_canonical_body(&decoded.decode().unwrap()).unwrap(),
                original
            );
        }
    }
}
