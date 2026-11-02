//! Canonical maxima bound real envelopes and outer padding at every class boundary.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, OpaqueExtensions, encode_canonical_body},
    mailbox::{
        copy::*,
        ids::{CopyId, GrantId},
        inbox::PendingEntry,
        ops::{FrameKind, MailboxFrame},
        replies::{GetReply, GetState, PendingReply},
    },
};

fn full_ext(bytes: usize) -> OpaqueExtensions {
    let mut ext = OpaqueExtensions::default();
    ext.unknown.push(2, vec![7; bytes - 3]);
    ext
}
fn header(id: u8) -> CopyHeader {
    CopyHeader {
        copy_id: CopyId::from_bytes([id; 32]),
        grant_id: GrantId::from_bytes([1; 16]),
        epoch: u32::MAX,
        not_after: u64::MAX,
        wake: Wake::CALL,
        size_class: SizeClass::KIB_272,
        ext: full_ext(64),
    }
}
fn wire<T: CanonicalBody>(kind: FrameKind, value: &T) -> usize {
    let frame = MailboxFrame {
        kind,
        request_id: [1; 16],
        payload: BoundedBytes::new(encode_canonical_body(value).unwrap()).unwrap(),
        ext: full_ext(64),
    };
    encode_canonical_body(&frame).unwrap().len() + crate::frame::FRAME_HEADER_LEN
}

#[test]
fn every_padding_boundary_uses_the_shared_length_and_tag_overhead() {
    for (index, size) in SIZE_CLASSES.iter().copied().enumerate() {
        let length =
            (size - INNER_LENGTH_PREFIX_BYTES - OUTER_TAG_BYTES).min(Inner::MAX_BODY_BYTES);
        assert_eq!(
            ciphertext_size(size_class_for_inner(length).unwrap()).unwrap(),
            size
        );
        if length < Inner::MAX_BODY_BYTES && index + 1 < SIZE_CLASSES.len() {
            assert_eq!(
                ciphertext_size(size_class_for_inner(length + 1).unwrap()).unwrap(),
                SIZE_CLASSES[index + 1]
            );
        }
    }
    assert!(size_class_for_inner(usize::MAX).is_err());
    assert!(size_class_for_inner(Inner::MAX_BODY_BYTES + 1).is_err());
}

#[test]
fn pending_budget_covers_full_child_and_parent_extension_regions() {
    for count in [0, 1, inbox::MAX_BATCH_ITEMS] {
        let entries = (1..=count)
            .map(|index| {
                crate::codec::CanonicalBytes::from_value(&PendingEntry {
                    seq: u64::MAX - count as u64 + index as u64,
                    header: crate::codec::CanonicalBytes::from_value(&header(index as u8)).unwrap(),
                    ext: full_ext(64),
                })
                .unwrap()
            })
            .collect();
        let reply = PendingReply {
            items: BoundedVec::new(entries).unwrap(),
            next_after: u64::MAX,
            more: false,
            ext: full_ext(32),
        };
        assert!(
            wire(FrameKind::PENDING_REPLY, &reply) <= PendingReply::wire_bound_for(count).unwrap()
        );
    }
    assert!(PendingReply::wire_bound_for(inbox::MAX_BATCH_ITEMS + 1).is_none());
}

#[test]
fn get_budget_covers_a_maximum_copy_and_both_framing_regions() {
    let copy = Copy {
        header: crate::codec::CanonicalBytes::from_value(&header(1)).unwrap(),
        enc: [2; 32],
        ciphertext: BoundedBytes::new(vec![3; ciphertext_size(SizeClass::KIB_272).unwrap()])
            .unwrap(),
        ext: full_ext(64),
    };
    let copy = crate::codec::CanonicalBytes::from_value(&copy).unwrap();
    let reply = GetReply {
        index: 63,
        last: true,
        state: GetState::BODY,
        id: CopyId::from_bytes([1; 32]),
        copy: Some(copy.clone()),
        ext: full_ext(32),
    };
    assert!(
        wire(FrameKind::GET_REPLY, &reply)
            <= copy.as_bytes().len() + GetReply::COPY_WIRE_OVERHEAD_BYTES
    );
}
