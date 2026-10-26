//! Small page commitments published through the real store and slot signature APIs.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{StoreError, test_support::Fixture};
use hub_core::{
    bounded::BoundedBytes,
    codec::CanonicalBytes,
    mailbox_next::{
        records::{RecordHead, RecordKind},
        requests::{RecordGet, RecordPut},
    },
    wire::Ed25519Signature,
};

pub(crate) fn publication(
    fixture: &Fixture,
    kind: RecordKind,
    id: u8,
    revision: u64,
    previous: Option<[u8; 32]>,
    pages: &[Vec<u8>],
) -> Vec<RecordPut> {
    let head = fixture.slot_keys[0]
        .sign_record_head(
            fixture.store.config().store_id,
            fixture.allocation,
            RecordHead {
                kind,
                revision,
                record_id: [id; 32],
                page_count: u32::try_from(pages.len()).unwrap(),
                total_bytes: u32::try_from(pages.iter().map(Vec::len).sum::<usize>()).unwrap(),
                digest: hub_crypto::mailbox_next::record_digest(pages.iter().map(Vec::as_slice))
                    .unwrap(),
                plaintext_hash: if kind == RecordKind::REQUEST_POLICY {
                    *blake3::hash(&pages[0]).as_bytes()
                } else {
                    [19; 32]
                },
                publisher_slot: fixture.slots[0],
                expected_current: previous,
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    pages
        .iter()
        .enumerate()
        .map(|(index, page)| RecordPut {
            head: CanonicalBytes::from_value(&head).unwrap(),
            page_index: u32::try_from(index).unwrap(),
            page: BoundedBytes::new(page.clone()).unwrap(),
            retire_previous_day: 0,
            ext: Default::default(),
        })
        .collect()
}

pub(crate) fn publish(fixture: &Fixture, requests: &[RecordPut]) {
    for request in requests {
        let reply = fixture
            .store
            .record_put(
                fixture.clock,
                &fixture.actors[0],
                &fixture.context(0, 40),
                request,
            )
            .unwrap();
        assert_eq!(
            reply.outcome().complete,
            request.page_index + 1 == request.head.decode().unwrap().page_count
        );
    }
}

pub(crate) fn get(
    fixture: &Fixture,
    kind: RecordKind,
    id: Option<[u8; 32]>,
    page: u32,
) -> Result<hub_core::mailbox_next::replies::RecordGetReply, StoreError> {
    fixture
        .store
        .record_get(
            fixture.clock,
            Some(&fixture.actors[0]),
            &fixture.context(0, 41),
            &RecordGet {
                kind,
                record_id: id,
                page_index: page,
                read_proof: None,
                ext: Default::default(),
            },
        )
        .map(|committed| committed.into_outcome())
}
