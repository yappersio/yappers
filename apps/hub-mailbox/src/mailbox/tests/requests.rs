//! Invitation and public proof admission traverse isolated verification and durable custody.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use hub_core::mailbox_next::{
    inbox::Pending,
    records::{RecordHead, RecordKind, RecoveryEnabled, RequestPolicy},
    request::{RequestBootstrap, RequestEntry},
    work::{Admission, AdmissionKind, WorkProof},
};

#[tokio::test]
async fn invitation_and_verified_public_request_commit_once_through_memory_transport() {
    let f = Fixture::new(50).await;
    let entry = allocation_binding::request_entry_id(f.roster.allocation, &[9; 32]).unwrap();
    let policy = RequestPolicy {
        entry_id: entry,
        bootstrap: CanonicalBytes::from_value(&RequestBootstrap {
            epoch: 1,
            request_key: [2; 32],
            copy_key: [3; 32],
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&RequestEntry {
                    store_id: f.roster.store_id,
                    entry_id: entry,
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            invitation_token: [4; 32],
            authority_access_hash: [5; 32],
            root_signature: zero(),
            ext: Default::default(),
        })
        .unwrap(),
        enabled: RecoveryEnabled::ENABLED,
        stranger_per_hour: 6,
        invitation_per_hour: 32,
        ext: AllocationBindingExtensions::new([9; 32]),
    };
    let page = encode_canonical_body(&policy).unwrap();
    let head = f.keys[0]
        .sign_record_head(
            f.roster.store_id,
            f.roster.allocation,
            RecordHead {
                kind: RecordKind::REQUEST_POLICY,
                revision: 1,
                record_id: [9; 32],
                page_count: 1,
                total_bytes: u32::try_from(page.len()).unwrap(),
                digest: hub_crypto::mailbox_next::record_digest([page.as_slice()]).unwrap(),
                plaintext_hash: *blake3::hash(&page).as_bytes(),
                publisher_slot: f.slots[0],
                expected_current: None,
                signature: zero(),
                ext: Default::default(),
            },
        )
        .unwrap();
    let _: RecordPutReply = call(
        &f.session,
        FrameKind::RECORD_PUT,
        63,
        &RecordPut {
            head: CanonicalBytes::from_value(&head).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(page).unwrap(),
            retire_previous_day: 0,
            ext: Default::default(),
        },
    )
    .await;
    let copy = |id| {
        let mut copy = f.copy(id, SizeClass::KIB_4);
        let mut header = copy.header.decode().unwrap();
        header.grant_id = GrantId::from_bytes(entry);
        copy.header = CanonicalBytes::from_value(&header).unwrap();
        CanonicalBytes::from_value(&copy).unwrap()
    };
    let invitation = RequestPut {
        copy: copy(64),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![4; 32]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    };
    let _: PutReply = call(&f.session, FrameKind::REQUEST_PUT, 64, &invitation).await;
    let public_copy = copy(65);
    let binding = hub_crypto::mailbox_next::request_work_binding(public_copy.as_bytes()).unwrap();
    let challenge: WorkChallengeReply = call(
        &f.session,
        FrameKind::WORK_CHALLENGE,
        65,
        binding.challenge(),
    )
    .await;
    assert_eq!(challenge.offer.decode().unwrap().bits, 0);
    let proof = WorkProof {
        offer: challenge.offer,
        solution: [0; 16],
        ext: Default::default(),
    };
    let public = RequestPut {
        copy: public_copy,
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::WORK,
            payload: BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    };
    let _: PutReply = call(&f.session, FrameKind::REQUEST_PUT, 66, &public).await;
    let _: PutReply = call(&f.session, FrameKind::REQUEST_PUT, 67, &public).await;
    let pending: PendingReply = call(
        &f.session,
        FrameKind::PENDING,
        68,
        &Pending {
            after_seq: 0,
            limit: 64,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(pending.items.len(), 2);
    f.close().await;
}
